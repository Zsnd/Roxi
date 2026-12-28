//! The running EXE cannot be replaced. A copy waits for the exact parent
//! process, checks network restoration and stages a rollback before swapping.
use super::{FILES, Prepared, exists, package::pin, replace, self_test};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{self, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
    System::Threading::{
        CREATE_NO_WINDOW, GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
    },
};

pub(super) const PREFIX: &str = ".Roxi-upgrade-";
pub(super) const HELPER: &str = "Roxi.update.exe";
const APPLY: &str = "--apply-update";
const CLEANUP: &str = "ROXI_FINISH_UPDATE";

pub(super) fn valid_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|s| s.len() == 24 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}
fn digest(path: &Path) -> Result<[u8; 32]> {
    ensure!(exists(path, false)?, "更新文件缺失");
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(hasher.finalize().into())
}

pub(super) fn manifest(dir: &Path) -> Result<String> {
    ensure!(
        exists(dir, true)? && exists(&dir.join("runtime"), true)?,
        "更新包不完整"
    );
    let mut hash = Sha256::new();
    for name in FILES {
        hash.update(digest(&dir.join(name))?);
    }
    Ok(format!("{:x}", hash.finalize()))
}

impl Prepared {
    pub(crate) fn launch(self, release: impl FnOnce() -> Result<()>) -> Result<()> {
        ensure!(!crate::platform::is_admin(), "请以普通权限更新");
        let _dir = pin(self.dir.path(), true)?;
        let path = self.dir.path().join(HELPER);
        let _image = pin(&path, false)?;
        ensure!(
            digest(&path)? == digest(&env::current_exe()?)?,
            "更新助手已变更"
        );
        let mut helper = Command::new(path)
            .arg(APPLY)
            .arg(process::id().to_string())
            .arg(self.version)
            .arg(self.manifest)
            .current_dir(self.dir.path())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("无法运行更新助手")?;
        // Do not let the parent exit until the helper holds a process handle.
        let deadline = Instant::now() + Duration::from_secs(8);
        let result = (|| {
            while Instant::now() < deadline {
                ensure!(helper.try_wait()?.is_none(), "更新助手启动失败");
                if exists(&self.dir.path().join("ready"), false)? {
                    return release();
                }
                thread::sleep(Duration::from_millis(50));
            }
            anyhow::bail!("更新助手超时")
        })();
        if result.is_err() {
            let _ = helper.kill();
            let _ = helper.wait();
        } else {
            let _ = self.dir.keep();
        }
        result
    }
}

pub(crate) fn parent_pid() -> Result<u32> {
    // SAFETY: the snapshot is owned for the duration of the enumeration.
    // PROCESSENTRY32W is initialized with dwSize as required by ToolHelp.
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        ensure!(raw != INVALID_HANDLE_VALUE, "无法读取进程信息");
        let snapshot = OwnedHandle::from_raw_handle(raw);
        let mut info = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = Process32FirstW(snapshot.as_raw_handle(), &mut info);
        while found != 0 {
            if info.th32ProcessID == process::id() {
                return Ok(info.th32ParentProcessID);
            }
            found = Process32NextW(snapshot.as_raw_handle(), &mut info);
        }
    }
    anyhow::bail!("无法确认父进程")
}

fn wait_for_parent(dir: &Path, parent_pid: u32, exe: &Path) -> Result<()> {
    // SAFETY: the owned handle is opened for query + synchronization only.
    // The image buffer is writable for the number of UTF-16 units passed in.
    unsafe {
        let raw = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            parent_pid,
        );
        ensure!(!raw.is_null(), "原程序未运行");
        let parent = OwnedHandle::from_raw_handle(raw);
        let mut path = vec![0u16; 32768];
        let mut count = path.len() as u32;
        ensure!(
            QueryFullProcessImageNameW(parent.as_raw_handle(), 0, path.as_mut_ptr(), &mut count)
                != 0,
            "无法确认原程序"
        );
        let parent_image = OsString::from_wide(&path[..count as usize]);
        ensure!(
            Path::new(&parent_image).canonicalize()? == exe.canonicalize()?
                && digest(&dir.join(HELPER))? == digest(exe)?,
            "更新程序不匹配"
        );
        File::create_new(dir.join("ready"))?;
        let mut code = 1;
        ensure!(
            WaitForSingleObject(parent.as_raw_handle(), 90000) == WAIT_OBJECT_0
                && GetExitCodeProcess(parent.as_raw_handle(), &mut code) != 0
                && code == 0,
            "原程序未正常退出，已取消更新"
        );
    }
    Ok(())
}

fn restart(dest: &Path, id: &str, restored: bool) -> Result<()> {
    let mut cmd = Command::new(dest.join("Roxi.exe"));
    if restored {
        cmd.arg("--update-restored");
    }
    cmd.current_dir(dest)
        .env(CLEANUP, format!("{}:{id}", process::id()))
        .spawn()
        .context("请手动打开 Roxi")?;
    Ok(())
}

fn apply(dir: &Path, id: &str, version: &str, expected: &str) -> Result<()> {
    let dest = dir.parent().context("无法识别安装目录")?;
    let local = env::var_os("LOCALAPPDATA").context("缺少本地用户目录")?;
    let profile = crate::profile::open(Path::new(&local), false, true)?
        .context("其他实例正在运行，已取消更新")?;
    ensure!(
        !crate::platform::recovery_pending(&profile.dir),
        "请先完成网络恢复"
    );
    let next = dir.join("next");
    ensure!(manifest(&next)? == expected, "新版文件已变更");
    replace(&next, dest, || {
        // Check the final location, then migrate only a matching installer entry.
        self_test(dest, expected)?;
        crate::installer::refresh_version(dest, version)?;
        // Keep both profile locks until the transaction has committed or
        // rolled back. The new process waits for this helper during cleanup.
        if let Err(e) = restart(dest, id, false) {
            crate::installer::refresh_version(dest, env!("CARGO_PKG_VERSION"))?;
            return Err(e);
        }
        Ok(())
    })
}

// Only remove known files from the exact staging directory, never recurse
// through paths or links supplied by an external process.
pub(super) fn cleanup(dir: &Path) -> Result<()> {
    let guard = pin(dir, true)?;
    ensure!(
        dir.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(valid_name)
            && exists(dir, true)?
            && exists(&dir.join("ready"), false)?,
        "更新目录无效"
    );
    let helper = dir.join(HELPER);
    if exists(&helper, false)? {
        for _ in 0..40 {
            if fs::remove_file(&helper).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        ensure!(!exists(&helper, false)?, "更新助手未退出");
    }
    let next = dir.join("next");
    if exists(&next, true)? && exists(&next.join("runtime"), true)? {
        let next_guard = pin(&next, true)?;
        let runtime_guard = pin(&next.join("runtime"), true)?;
        for name in FILES {
            let file = next.join(name);
            if exists(&file, false)? {
                fs::remove_file(file)?;
            }
        }
        drop(runtime_guard);
        let _ = fs::remove_dir(next.join("runtime"));
        drop(next_guard);
        let _ = fs::remove_dir(next);
    }
    fs::remove_file(dir.join("ready"))?;
    drop(guard);
    let _ = fs::remove_dir(dir);
    Ok(())
}

pub(crate) fn handle_helper() -> Result<bool> {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() != Some(std::ffi::OsStr::new(APPLY)) {
        if first.as_ref().is_none_or(|a| a == "--update-restored")
            && let Ok(token) = env::var(CLEANUP)
            && let Some((pid, id)) = token.split_once(':')
            && valid_name(id)
            && pid
                .parse::<u32>()
                .ok()
                .is_some_and(|p| Some(p) == parent_pid().ok())
            && !crate::platform::is_admin()
            && let Ok(exe) = env::current_exe()
            && let Some(root) = exe.parent()
        {
            let _ = cleanup(&root.join(id));
        }
        return Ok(false);
    }
    let here = env::current_exe()?;
    let dir = here.parent().context("更新目录无效")?;
    let id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .context("更新目录无效")?;
    ensure!(
        !crate::platform::is_admin()
            && here.file_name().is_some_and(|n| n == HELPER)
            && valid_name(id)
            && exists(dir, true)?,
        "无效的更新助手"
    );
    let mut arg = || {
        args.next()
            .and_then(|v| v.into_string().ok())
            .context("更新参数无效")
    };
    let pid = arg()?.parse::<u32>()?;
    let version = arg()?;
    let hash = arg()?;
    ensure!(
        args.next().is_none()
            && super::release::newer_stable(&version, env!("CARGO_PKG_VERSION"))?
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "更新版本无效"
    );
    let dest = dir.parent().context("安装目录无效")?;
    let _dirs = [pin(dest, true)?, pin(dir, true)?];
    let exe = dest.join("Roxi.exe");
    ensure!(parent_pid()? == pid, "更新父进程无效");
    wait_for_parent(dir, pid, &exe)?;
    if let Err(e) = apply(dir, id, &version, &hash) {
        // A rollback failure must not start a partially replaced release.
        if e.is::<super::package::IncompleteRollback>() {
            return Err(e);
        }
        let _image = pin(&exe, false)?;
        ensure!(digest(&exe)? == digest(&here)?, "原版本未恢复");
        restart(dest, id, true)?;
    }
    Ok(true)
}
