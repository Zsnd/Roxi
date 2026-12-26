//! Windows integration is committed last, after testing the replacement.
use super::*;
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile,
        },
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_Programs, FOLDERID_System, IShellLinkW,
            KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
        },
    },
    core::{GUID, HSTRING, Interface},
};
use winreg::{
    RegKey, RegValue,
    enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_CREATED_NEW_KEY, REG_SZ},
    types::FromRegValue,
};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Roxi";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const OWNER: &str = "Zsnd/Roxi";

fn known(folder: &GUID) -> Result<PathBuf> {
    // SAFETY: Windows returns a null-terminated string owned by the COM allocator.
    unsafe {
        let raw = SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        let path = PathBuf::from(path?);
        ensure!(
            path.is_absolute() && exists(&path, true)?,
            "无法确认 Windows 用户目录"
        );
        Ok(path)
    }
}

pub(super) fn local() -> Result<PathBuf> {
    known(&FOLDERID_LocalAppData)
}

pub(super) fn powershell() -> Result<PathBuf> {
    Ok(known(&FOLDERID_System)?.join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

fn link_path() -> Result<PathBuf> {
    Ok(known(&FOLDERID_Programs)?.join("Roxi.lnk"))
}

pub(super) fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn owns_link(path: &Path, hash: &str) -> Result<bool> {
    Ok(!hash.is_empty() && exists(path, false)? && hash == digest(path)?)
}

pub(super) fn create_link(path: &Path, exe: &Path) -> Result<Option<String>> {
    if exists(path, false)? {
        return Ok(None);
    }
    let parent = path.parent().context("开始菜单目录无效")?;
    let tmp = tempfile::tempdir_in(parent)?;
    let file = tmp.path().join("Roxi.lnk");
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: the installer runs on a fresh UI thread. All COM references
    // are released before the matching CoUninitialize.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apt = Apartment;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        link.SetWorkingDirectory(&HSTRING::from(
            exe.parent().context("安装路径无效")?.as_os_str(),
        ))?;
        let persist: IPersistFile = link.cast()?;
        persist.Save(&HSTRING::from(file.as_os_str()), true)?;
    }
    let hash = digest(&file)?;
    // A shortcut created concurrently is not ours to replace.
    fs::hard_link(&file, path)?;
    Ok(Some(hash))
}

fn uninstall_command(root: &Path) -> String {
    format!("\"{}\" --uninstall", root.join("Roxi.exe").display())
}

fn registered(root: &Path) -> Result<Option<RegKey>> {
    let key = match RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(KEY, KEY_QUERY_VALUE | KEY_SET_VALUE)
    {
        Ok(k) => k,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        key.get_value::<String, _>("RoxiOwner").ok().as_deref() == Some(OWNER)
            && key
                .get_value::<String, _>("InstallLocation")
                .is_ok_and(|path| Path::new(&path) == root)
            && key.get_value::<String, _>("UninstallString").ok() == Some(uninstall_command(root)),
        "找到了同名的其他安装记录，已保留"
    );
    Ok(Some(key))
}

pub(super) fn installed(root: &Path) -> Result<bool> {
    Ok(registered(root)?.is_some())
}

pub(crate) fn refresh_version(root: &Path, version: &str) -> Result<()> {
    // The automatic updater can also serve portable directories.
    if root != local()?.join("Programs/Roxi") {
        return Ok(());
    }
    if let Some(key) = registered(root)? {
        key.set_value("DisplayVersion", &version)?;
    }
    Ok(())
}

pub(super) fn register(root: &Path, upgrade: bool) -> Result<()> {
    if upgrade {
        return registered(root)?
            .context("安装记录已变化")?
            .set_value("DisplayVersion", &VERSION)
            .context("无法更新安装记录");
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let link = link_path()?;
    let exe = root.join("Roxi.exe");
    let (key, status) = hkcu.create_subkey_with_flags(KEY, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    ensure!(status == REG_CREATED_NEW_KEY, "同名的卸载项已存在");
    let mut created = None;
    let result = (|| -> Result<()> {
        key.set_value("RoxiOwner", &OWNER)?;
        key.set_value("DisplayName", &"Roxi")?;
        key.set_value("DisplayVersion", &VERSION)?;
        key.set_value("Publisher", &"Zsnd")?;
        key.set_value("InstallLocation", &root.as_os_str())?;
        key.set_value("UninstallString", &uninstall_command(root))?;
        key.set_value("DisplayIcon", &exe.as_os_str())?;
        key.set_value("NoModify", &1u32)?;
        key.set_value("NoRepair", &1u32)?;
        created = create_link(&link, &exe)?;
        if let Some(hash) = &created {
            key.set_value("ShortcutSha256", hash)?;
        }
        Ok(())
    })();
    if result.is_err() {
        drop(key);
        if let Some(hash) = created
            && owns_link(&link, &hash)?
        {
            fs::remove_file(&link)?;
        }
        hkcu.delete_subkey(KEY)?;
    }
    result
}

pub(super) fn owns_startup(root: &Path, value: &RegValue) -> bool {
    let command = format!("\"{}\" --startup", root.join("Roxi.exe").display());
    value.vtype == REG_SZ
        && String::from_reg_value(value).is_ok_and(|v| v.eq_ignore_ascii_case(&command))
}

fn startup(root: &Path) -> Result<Option<(RegKey, RegValue)>> {
    let run = match RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE)
    {
        Ok(k) => k,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    match run.get_raw_value("Roxi") {
        Ok(value) => Ok(owns_startup(root, &value).then_some((run, value))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn unregister(root: &Path) -> Result<()> {
    let key = registered(root)?.context("找不到当前安装记录")?;
    let hash = key
        .get_value::<String, _>("ShortcutSha256")
        .unwrap_or_default();
    drop(key);
    let run = startup(root)?;
    let link = link_path()?;
    let backup = if owns_link(&link, &hash)? {
        let tmp = tempfile::tempdir_in(link.parent().context("找不到开始菜单")?)?;
        fs::rename(&link, tmp.path().join("Roxi.lnk"))?;
        Some(tmp)
    } else {
        None
    };
    let mut removed = false;
    let result = (|| -> Result<()> {
        if let Some((run, command)) = &run {
            ensure!(&run.get_raw_value("Roxi")? == command, "开机启动项已变更");
            run.delete_value("Roxi")?;
            removed = true;
        }
        RegKey::predef(HKEY_CURRENT_USER).delete_subkey(KEY)?;
        Ok(())
    })();
    if result.is_err() {
        let mut restored = true;
        if removed
            && let Some((run, command)) = run
            && run
                .get_raw_value("Roxi")
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            restored = run.set_raw_value("Roxi", &command).is_ok();
        }
        if let Some(tmp) = backup
            && fs::hard_link(tmp.path().join("Roxi.lnk"), &link).is_err()
        {
            let _saved = tmp.keep();
            restored = false;
        }
        ensure!(restored, "卸载已取消。请检查开机启动项和开始菜单快捷方式");
    }
    result
}
