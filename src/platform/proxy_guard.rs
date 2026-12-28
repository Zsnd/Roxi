//! A short-lived peer of the GUI, bound to one WinINet acquisition.
//! The child only waits. Recovery is authorized by parent death, the profile
//! lock, the original encrypted journal and an exact match in WinINet.
use super::{Session, elevation, journal, proxy, unprotect, wide};
use crate::update::{parent_pid, pin};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::File,
    io::{self, Read},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{self, Child, Command, Stdio},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_SHARE_READ, FileDispositionInfo, SetFileInformationByHandle,
    },
    System::Threading::{
        CREATE_NO_WINDOW, CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
        SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    },
};

const MAX_RECORD: u64 = 1024 * 1024;

fn read_record(mut file: &File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.by_ref().take(MAX_RECORD + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_RECORD, "代理恢复记录过大");
    Ok(bytes)
}

fn fingerprint(bytes: &[u8]) -> String {
    // DPAPI randomizes each write, even for identical settings and ports.
    format!("{:x}", Sha256::digest(bytes))
}

fn event(pid: u32, record: &str, ready: bool, create: bool) -> Result<OwnedHandle> {
    let kind = if ready { "ready" } else { "stop" };
    let name = wide(format!(r"Local\Roxi-proxy-{pid}-{record}-{kind}").as_ref());
    // SAFETY: names are NUL-terminated. Each successful open creates one
    // non-inheritable handle. Refuse previously created coordination objects.
    unsafe {
        let raw = if create {
            CreateEventW(null(), 1, 0, name.as_ptr())
        } else {
            let access = if ready {
                EVENT_MODIFY_STATE
            } else {
                SYNCHRONIZATION_SYNCHRONIZE
            };
            OpenEventW(access, 0, name.as_ptr())
        };
        let error = GetLastError();
        ensure!(!raw.is_null(), "代理恢复进程同步失败");
        let handle = OwnedHandle::from_raw_handle(raw);
        ensure!(!create || error != ERROR_ALREADY_EXISTS, "代理恢复会话冲突");
        Ok(handle)
    }
}

pub struct ProxyGuard {
    child: Child,
    stop: OwnedHandle,
}

impl ProxyGuard {
    pub(super) fn start(dir: &Path, state: &proxy::Snapshot) -> Result<Self> {
        let exe = env::current_exe()?;
        Self::launch(dir, state, Command::new(exe).arg("--proxy-guard"))
    }

    pub(super) fn launch(
        dir: &Path,
        state: &proxy::Snapshot,
        command: &mut Command,
    ) -> Result<Self> {
        let _image = pin(Path::new(command.get_program()), false)?;
        let file = pin(&journal(dir), false)?;
        let bytes = read_record(&file)?;
        ensure!(
            matches!(serde_json::from_slice(&unprotect(&bytes)?)?, Session::Proxy(ref saved) if saved == state),
            "系统代理恢复记录已更改"
        );
        let record = fingerprint(&bytes);
        let ready = event(process::id(), &record, true, true)?;
        let stop = event(process::id(), &record, false, true)?;
        let child = command
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let guard = Self { child, stop };
        let handles = [guard.child.as_raw_handle(), ready.as_raw_handle()];
        // SAFETY: both handles outlive the wait. Child termination wins a tie.
        let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 5000) };
        ensure!(
            result == WAIT_OBJECT_0 + 1 && guard.alive(),
            "代理恢复进程未就绪"
        );
        Ok(guard)
    }

    pub fn alive(&self) -> bool {
        // SAFETY: a non-blocking query on the process we launched.
        unsafe { WaitForSingleObject(self.child.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    pub fn stop(&mut self) -> Result<()> {
        if self.child.try_wait()?.is_none() {
            // SAFETY: this event and process belong to this acquisition only.
            unsafe {
                ensure!(
                    SetEvent(self.stop.as_raw_handle()) != 0,
                    "无法通知代理恢复进程退出"
                );
                ensure!(
                    WaitForSingleObject(self.child.as_raw_handle(), 3000) == WAIT_OBJECT_0,
                    "代理恢复进程尚未退出，请稍后重试"
                );
            }
        }
        self.child.wait()?;
        Ok(())
    }
}

impl Drop for ProxyGuard {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub fn run_proxy_guard() -> Result<()> {
    let local = PathBuf::from(env::var_os("LOCALAPPDATA").context("缺少本地应用目录")?);
    watch(&local.join("Roxi"), proxy::restore_login)
}

pub(super) fn watch(
    dir: &Path,
    restore: impl FnOnce(&proxy::Snapshot) -> Result<()>,
) -> Result<()> {
    let pid = parent_pid()?;
    // SAFETY: keep a query/synchronize handle to the verified parent through
    // the whole wait. A reused process id cannot trigger restoration.
    let owner = unsafe {
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        ensure!(!raw.is_null(), "未找到原进程");
        OwnedHandle::from_raw_handle(raw)
    };
    elevation::verify_guard_parent(owner.as_raw_handle())?;
    let _profile = pin(dir, true)?;
    let record = fingerprint(&read_record(&pin(&journal(dir), false)?)?);
    let ready = event(pid, &record, true, false)?;
    let stop = event(pid, &record, false, false)?;
    let handles = [stop.as_raw_handle(), owner.as_raw_handle()];
    // SAFETY: stop wins a tie. There is no command channel or restart loop.
    let result = unsafe {
        ensure!(
            SetEvent(ready.as_raw_handle()) != 0,
            "无法确认代理恢复进程就绪"
        );
        WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE)
    };
    match result {
        WAIT_OBJECT_0 => Ok(()),
        value if value == WAIT_OBJECT_0 + 1 => recover_owned(dir, &record, restore),
        _ => bail!("等待原进程退出失败"),
    }
}

fn recover_owned(
    dir: &Path,
    record: &str,
    restore: impl FnOnce(&proxy::Snapshot) -> Result<()>,
) -> Result<()> {
    // A newly launched GUI or updater that already acquired this lock wins.
    // The guard never opens a profile for migration, creates files or starts a core.
    let lock = File::options()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join("instance.lock"))?;
    ensure!(
        lock.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "实例锁异常"
    );
    lock.try_lock()?;
    let file = File::options()
        .access_mode(FILE_GENERIC_READ | DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ)
        .open(journal(dir))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "恢复记录异常"
    );
    let bytes = read_record(&file)?;
    ensure!(fingerprint(&bytes) == record, "恢复记录已更换");
    let Session::Proxy(state) = serde_json::from_slice(&unprotect(&bytes)?)? else {
        bail!("不是系统代理会话");
    };
    restore(&state)?;
    // Delete only the held object, never a path re-opened after restoration.
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the file and fixed-size disposition remain valid during the call.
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

#[test]
fn new_profile_owner_blocks_crash_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let lock = File::create_new(dir.path().join("instance.lock"))?;
    lock.try_lock()?;
    let error = recover_owned(dir.path(), "", |_| panic!("concurrent owner")).unwrap_err();
    assert!(matches!(
        error.downcast_ref::<std::fs::TryLockError>(),
        Some(std::fs::TryLockError::WouldBlock)
    ));
    Ok(())
}
