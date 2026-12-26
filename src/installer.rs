//! Offline, per-user setup. The PE overlay is only parsed when present.
//! The portable app and the file installed in Programs have no overlay.

use crate::{
    platform,
    update::{self, exists, pin},
};
use anyhow::{Context, Result, ensure};
pub(crate) use desktop::refresh_version;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{self, Cursor, Read, Seek, SeekFrom},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo,
        SetFileInformationByHandle,
    },
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{
        IDNO, IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_OK, MB_YESNO, MB_YESNOCANCEL,
        MessageBoxW,
    },
};

mod desktop;
#[cfg(test)]
mod tests;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAGIC: &[u8; 10] = b"RoxiSetup1";
const TRAILER: u64 = 8 + 32 + MAGIC.len() as u64;

fn embedded(path: &Path) -> Result<Option<Vec<u8>>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if size < TRAILER {
        return Ok(None);
    }
    file.seek(SeekFrom::End(-(TRAILER as i64)))?;
    let mut tail = [0; TRAILER as usize];
    file.read_exact(&mut tail)?;
    if &tail[40..] != MAGIC {
        return Ok(None);
    }
    let payload = u64::from_le_bytes(tail[..8].try_into()?);
    ensure!(
        (1..=192 << 20).contains(&payload) && payload < size - TRAILER,
        "安装包大小异常"
    );
    file.rewind()?;
    let mut digest = Sha256::new();
    let stub = size - TRAILER - payload;
    ensure!(
        io::copy(&mut (&mut file).take(stub), &mut digest)? == stub,
        "安装包不完整"
    );
    let mut data = vec![0; payload as usize];
    file.read_exact(&mut data)?;
    digest.update(&data);
    digest.update(&tail[..8]);
    ensure!(
        digest.finalize()[..] == tail[8..40],
        "安装包校验失败，请重新下载"
    );
    Ok(Some(data))
}

struct LockedProfile {
    path: PathBuf,
    directory: File,
    instance: File,
}

// Never restore networking in the installer. Only the owning session knows
// which changes belong to it. Pin every existing profile, including a folder
// that has no lock file yet. A temporary lock must not block future migration.
fn offline(local: &Path) -> Result<Vec<LockedProfile>> {
    let mut locks = vec![];
    for name in ["RouteX", "Roxi"] {
        let profile = local.join(name);
        if !exists(&profile, true)? {
            continue;
        }
        let directory = File::options()
            .read(true)
            .access_mode(FILE_GENERIC_READ | DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&profile)?;
        let meta = directory.metadata()?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "用户目录异常"
        );
        let lock = profile.join("instance.lock");
        let new = !exists(&lock, false)?;
        let instance = File::options()
            .read(true)
            .write(true)
            .create_new(new)
            .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
            .custom_flags(
                FILE_FLAG_OPEN_REPARSE_POINT | if new { FILE_FLAG_DELETE_ON_CLOSE } else { 0 },
            )
            .share_mode(0)
            .open(&lock)
            .context("请从托盘退出 Roxi 或旧版 RouteX 后重试。")?;
        let meta = instance.metadata()?;
        ensure!(
            meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "用户锁文件异常"
        );
        instance
            .try_lock()
            .context("请从托盘退出 Roxi 或旧版 RouteX 后重试。")?;
        ensure!(
            !exists(&profile.join("network-v1.dpapi"), false)?,
            "检测到待恢复的网络设置，请打开对应版本完成网络恢复，再从托盘退出。"
        );
        locks.push(LockedProfile {
            path: profile,
            directory,
            instance,
        });
    }
    Ok(locks)
}

fn remove_file(path: &Path) -> Result<()> {
    if exists(path, false)? {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn empty_dir(path: &Path) -> Result<()> {
    if exists(path, true)? && fs::read_dir(path)?.next().transpose()?.is_none() {
        fs::remove_dir(path)?;
    }
    Ok(())
}

// Mark the exact held object for deletion, without reopening a path another
// client could already own. Windows only permits this for empty directories.
fn delete_on_close(file: &File) -> Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the valid handle and fixed-size structure live through this call.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn purge_locked(locks: Vec<LockedProfile>) -> Result<()> {
    for profile in &locks {
        purge(&profile.path)?;
    }
    for profile in locks {
        delete_on_close(&profile.instance)?;
        drop(profile.instance);
        if fs::read_dir(&profile.path)?.next().transpose()?.is_none() {
            delete_on_close(&profile.directory)?;
        }
    }
    Ok(())
}

fn purge(dir: &Path) -> Result<()> {
    let rules = dir.join("rules");
    if exists(&rules, true)? {
        let rules_guard = pin(&rules, true)?;
        let v2 = rules.join("v2");
        for root in [&v2, &rules] {
            if !exists(root, true)? {
                continue;
            }
            let guard = pin(root, true)?;
            remove_file(&root.join("active.json"))?;
            for entry in fs::read_dir(root)? {
                let p = entry?.path();
                // Rule snapshots are content-addressed. A filename by
                // itself is not proof that the installer owns this file.
                if p.extension().is_some_and(|s| s == "mrs")
                    && let Some(hash) = p.file_stem().and_then(|s| s.to_str())
                    && hash.len() == 64
                    && hash.bytes().all(|c| c.is_ascii_hexdigit())
                    && exists(&p, false)?
                    && desktop::digest(&p)? == hash
                {
                    remove_file(&p)?;
                }
            }
            drop(guard);
            if root == &v2 {
                empty_dir(root)?;
            }
        }
        drop(rules_guard);
        empty_dir(&rules)?;
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().and_then(|n| n.strip_suffix(".dpapi")) else {
            continue;
        };
        let ours = if let Some(id) = name.strip_prefix("settings-damaged-") {
            uuid::Uuid::parse_str(id)
                .is_ok_and(|v| v.get_version_num() == 4 && v.simple().to_string() == id)
        } else if let Some(id) = name.strip_prefix("network-v1.migrated-") {
            uuid::Uuid::parse_str(id).is_ok_and(|v| v.get_version_num() == 4 && v.to_string() == id)
        } else {
            false
        };
        if ours {
            remove_file(&entry.path())?;
        }
    }
    for name in [
        "settings.dpapi",
        "traffic-v1.dpapi",
        "adaptive-v1.dpapi",
        "adaptive-pending-v1.dpapi",
        "show-window",
    ] {
        remove_file(&dir.join(name))?;
    }
    Ok(())
}

fn deploy(
    stage: &Path,
    root: &Path,
    upgrade: bool,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let fresh = !exists(root, true)?;
    if fresh {
        fs::create_dir(root)?;
    } else {
        ensure!(
            upgrade || fs::read_dir(root)?.next().transpose()?.is_none(),
            "现有文件夹不属于此安装程序，已保留原文件"
        );
    }
    let result = update::replace(stage, root, commit);
    if result.is_err() && fresh {
        let _ = empty_dir(root);
    }
    result
}

// Move only files on the release allowlist. If deregistration fails, put
// them back so the app and Windows uninstall command still function.
fn remove_owned(root: &Path, commit: impl FnOnce() -> Result<()>) -> Result<()> {
    ensure!(exists(root, true)?, "安装目录不存在");
    let root_guard = pin(root, true)?;
    let runtime = root.join("runtime");
    let runtime_guard = exists(&runtime, true)?
        .then(|| pin(&runtime, true))
        .transpose()?;
    let backup = tempfile::Builder::new()
        .prefix(".Roxi-remove-")
        .tempdir_in(root)?;
    fs::create_dir(backup.path().join("runtime"))?;
    let backup_guard = pin(backup.path(), true)?;
    let backup_runtime = pin(&backup.path().join("runtime"), true)?;
    let mut saved = Vec::new();
    let result = (|| -> Result<()> {
        for &file in update::FILES {
            if runtime_guard.is_none() && file.starts_with("runtime/") {
                continue;
            }
            let source = root.join(file);
            if exists(&source, false)? {
                fs::rename(source, backup.path().join(file))?;
                saved.push(file);
            }
        }
        commit()
    })();
    if let Err(error) = result {
        let mut restored = true;
        for file in saved.into_iter().rev() {
            if fs::rename(backup.path().join(file), root.join(file)).is_err() {
                restored = false;
            }
        }
        if !restored {
            let _saved = backup.keep();
            anyhow::bail!("还原未完成，请检查安装目录中的 .Roxi-remove- 备份");
        }
        return Err(error);
    }
    let backup = backup.keep();
    for file in saved {
        remove_file(&backup.join(file))?;
    }
    drop(backup_runtime);
    empty_dir(&backup.join("runtime"))?;
    drop(backup_guard);
    empty_dir(&backup)?;
    drop(runtime_guard);
    empty_dir(&runtime)?;
    drop(root_guard);
    empty_dir(root)
}

fn prompt(text: &str, style: u32) -> i32 {
    let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: both strings are NUL-terminated for this synchronous dialog.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            windows_sys::w!("Roxi"),
            style,
        )
    }
}

fn installation(local: &Path) -> Result<PathBuf> {
    let programs = local.join("Programs");
    if !exists(&programs, true)? {
        fs::create_dir(&programs)?;
    }
    let root = programs.join("Roxi");
    exists(&root, true)?;
    Ok(root)
}

fn maintenance_lock(root: &Path) -> Result<File> {
    // create_new never adopts an unrelated file already at this path.
    let lock = root
        .parent()
        .context("目录无效")?
        .join(".Roxi-maintenance.lock");
    File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(lock)
        .context("当前有其他安装或卸载操作，请稍后重试")
}

fn unpack(current: &Path, data: Vec<u8>, stage: &Path) -> Result<String> {
    let length = fs::metadata(current)?
        .len()
        .checked_sub(TRAILER + data.len() as u64)
        .context("安装包已损坏")?;
    let manifest = update::extract(Cursor::new(data), VERSION, stage)?;
    let client = stage.join("Roxi.exe");
    let mut digest = Sha256::new();
    io::copy(&mut File::open(current)?.take(length), &mut digest)?;
    ensure!(
        fs::metadata(&client)?.len() == length
            && format!("{:x}", digest.finalize()) == desktop::digest(&client)?,
        "安装器和客户端不匹配"
    );
    update::self_test(stage, &manifest)?;
    Ok(manifest)
}

pub(crate) fn dispatch() -> Result<bool> {
    let current = env::current_exe()?;
    let first = env::args_os().nth(1);
    let arg = first.as_deref().and_then(|s| s.to_str());
    if matches!(arg, Some("--uninstall" | "--remove-installed")) {
        ensure!(!platform::is_admin(), "请使用普通用户权限卸载 Roxi");
        uninstall(&current, arg == Some("--remove-installed"))?;
        return Ok(true);
    }
    let verify = arg == Some("--verify-setup");
    let Some(data) = embedded(&current)? else {
        ensure!(
            !verify
                && !current
                    .file_name()
                    .is_some_and(|v| v.to_string_lossy().ends_with("-setup.exe")),
            "安装包已损坏"
        );
        return Ok(false);
    };
    ensure!(
        verify || !platform::is_admin(),
        "请使用普通用户权限安装 Roxi"
    );
    let stage = if verify {
        tempfile::tempdir()?
    } else {
        let local = desktop::local()?;
        if prompt(
            &format!("为当前用户安装 Roxi {VERSION}？\n升级会保留配置和流量记录。"),
            MB_YESNO,
        ) != IDYES
        {
            return Ok(true);
        }
        tempfile::tempdir_in(local)?
    };
    let manifest = unpack(&current, data, stage.path())?;
    if !verify {
        let local = desktop::local()?;
        let root = installation(&local)?;
        let _programs = pin(root.parent().context("无效的安装目录")?, true)?;
        let _maintenance = maintenance_lock(&root)?;
        let _locks = offline(&local)?;
        let upgrade = desktop::installed(&root)?;
        deploy(stage.path(), &root, upgrade, || {
            update::self_test(&root, &manifest)?;
            desktop::register(&root, upgrade)
        })?;
        if prompt("安装完成。现在打开 Roxi？", MB_YESNO) == IDYES {
            drop(_locks);
            Command::new(root.join("Roxi.exe"))
                .current_dir(root)
                .spawn()?;
        }
    }
    Ok(true)
}

fn uninstall(current: &Path, worker: bool) -> Result<()> {
    let local = desktop::local()?;
    let programs = local.join("Programs");
    let _programs = pin(&programs, true)?;
    let root = programs.join("Roxi");
    ensure!(exists(&root, true)?, "找不到安装目录");
    let exe = root.join("Roxi.exe");
    ensure!(
        exists(&exe, false)? && desktop::installed(&root)?,
        "找不到当前用户的 Roxi 安装记录"
    );
    if !worker {
        ensure!(current == exe, "请从 Windows 已安装的应用中卸载");
        // Windows locks the running EXE. The supervisor owns only a private
        // temporary copy, never a path or delete request supplied by a caller.
        let temp = tempfile::Builder::new()
            .prefix("Roxi-uninstall-")
            .tempdir()?;
        let helper = temp.path().join("Roxi.exe");
        fs::copy(current, &helper)?;
        Command::new(desktop::powershell()?)
            .current_dir(temp.path().parent().context("临时目录无效")?)
            .creation_flags(CREATE_NO_WINDOW)
            .env("ROXI_HELPER", helper)
            .env("ROXI_PARENT", std::process::id().to_string())
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("installer/supervise.ps1"),
            ])
            .spawn()
            .context("无法启动 Windows 卸载助手")?;
        let _ = temp.keep();
        return Ok(());
    }
    ensure!(
        current != exe && desktop::digest(current)? == desktop::digest(&exe)?,
        "卸载程序与当前版本不符"
    );
    let _maintenance = maintenance_lock(&root)?;
    if prompt("卸载 Roxi？", MB_YESNO | MB_DEFBUTTON2) != IDYES {
        return Ok(());
    }
    let choice = prompt(
        "同时删除 Roxi 和旧版 RouteX 的配置、流量与规则？\n选择「否」可保留数据。",
        MB_YESNOCANCEL | MB_DEFBUTTON2,
    );
    if !matches!(choice, IDYES | IDNO) {
        return Ok(());
    }
    // Recheck only after both dialogs. No unprotected path lookup during purge.
    let locks = offline(&local)?;
    remove_owned(&root, || desktop::unregister(&root))?;
    if choice == IDYES {
        purge_locked(locks)?;
    }
    prompt("Roxi 已卸载。", MB_OK | MB_ICONINFORMATION);
    Ok(())
}
