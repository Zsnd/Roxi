//! Relaunch only this executable from a split-token user. The parent keeps its
//! session and lock until the verified elevated child signals readiness.
use super::wide;
use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    ffi::OsString,
    fs::OpenOptions,
    io,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenElevationType,
        TokenElevationTypeFull, TokenElevationTypeLimited, TokenUser,
    },
    Storage::FileSystem::FILE_SHARE_READ,
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        Threading::*,
    },
    UI::{
        Shell::{
            SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
            ShellExecuteExW,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

#[derive(Clone)]
struct Identity {
    sid: Vec<u8>,
    image: PathBuf,
    elevation: i32,
}

fn identity(process: HANDLE) -> Result<Identity> {
    let mut image = vec![0u16; 32768];
    let mut len = image.len() as u32;
    let mut token = null_mut();
    let mut used = 0;
    let mut elevation = 0i32;
    // The buffer must be pointer-aligned and fit TOKEN_USER and its inline SID.
    let mut user = [0usize; 32];
    // SAFETY: all handles are live for these calls. Windows populates the
    // user SID inside 'user'; copy it while the original buffer remains live.
    let sid = unsafe {
        if QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut len) == 0
            || OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0
        {
            return Err(io::Error::last_os_error()).context("无法验证进程所属账户或程序路径");
        }
        let token = OwnedHandle::from_raw_handle(token);
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenElevationType,
            (&raw mut elevation).cast(),
            size_of::<i32>() as u32,
            &mut used,
        ) == 0
            || GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                user.as_mut_ptr().cast(),
                size_of_val(&user) as u32,
                &mut used,
            ) == 0
        {
            return Err(io::Error::last_os_error()).context("无法检查 Windows 登录身份");
        }
        let ptr = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        std::slice::from_raw_parts(ptr.cast::<u8>(), GetLengthSid(ptr) as usize).to_vec()
    };
    let image = PathBuf::from(OsString::from_wide(&image[..len as usize])).canonicalize()?;
    Ok(Identity {
        sid,
        image,
        elevation,
    })
}

fn verify_pair(parent: &Identity, child: &Identity) -> Result<()> {
    ensure!(
        parent.elevation == TokenElevationTypeLimited && child.elevation == TokenElevationTypeFull,
        "管理员重启需要当前用户的完整管理员令牌"
    );
    ensure!(
        parent.sid == child.sid && parent.image == child.image,
        "账户或程序路径不一致，已取消管理员重启"
    );
    Ok(())
}

pub(super) fn verify_guard_parent(parent: HANDLE) -> Result<()> {
    let owner = identity(parent)?;
    // SAFETY: this is the current process pseudo-handle, borrowed only for the query.
    let helper = identity(unsafe { GetCurrentProcess() })?;
    verify_guard_pair(&owner, &helper)
}

fn verify_guard_pair(owner: &Identity, helper: &Identity) -> Result<()> {
    ensure!(
        owner.sid == helper.sid
            && owner.image == helper.image
            && owner.elevation == helper.elevation,
        "代理恢复进程与主程序的用户、权限或程序路径不一致"
    );
    Ok(())
}

const ELEVATED: &str = "--elevated";
const ELEVATED_STARTUP: &str = "--elevated-startup";
const ELEVATED_MANUAL: &str = "--elevated-manual";

fn request_flag(resume_login: Option<bool>) -> &'static str {
    match resume_login {
        None => ELEVATED,
        Some(true) => ELEVATED_STARTUP,
        Some(false) => ELEVATED_MANUAL,
    }
}

fn event_name(parent: u32, child: u32, id: Uuid, resume_login: Option<bool>) -> Vec<u16> {
    // The event matches only when both processes agree on the original request.
    let flag = request_flag(resume_login);
    wide(format!(r"Local\Roxi-UAC-{parent}-{child}-{}{flag}", id.simple()).as_ref())
}

fn request_args(parent: u32, id: Uuid, resume_login: Option<bool>) -> String {
    let flag = request_flag(resume_login);
    format!("{flag} {parent} {}", id.simple())
}

fn parse_request(args: &[OsString]) -> Result<(u32, Uuid, Option<bool>)> {
    let [flag, pid, id] = args else {
        bail!("管理员重启参数无效");
    };
    let resume_login = match flag.to_str() {
        Some(ELEVATED) => None,
        Some(ELEVATED_STARTUP) => Some(true),
        Some(ELEVATED_MANUAL) => Some(false),
        _ => bail!("管理员重启参数无效"),
    };
    let pid = pid
        .to_str()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|v| *v > 0)
        .context("缺少来源进程")?;
    let id = id
        .to_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| id.get_version_num() == 4)
        .context("管理员重启标识无效")?;
    Ok((pid, id, resume_login))
}

fn start(exe: &Path, id: Uuid, resume_login: Option<bool>) -> Result<Option<OwnedHandle>> {
    let working = wide(exe.parent().context("找不到程序目录")?.as_os_str());
    let exe = wide(exe.as_os_str());
    let args = wide(request_args(std::process::id(), id, resume_login).as_ref());
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::w!("runas"),
        lpFile: exe.as_ptr(),
        lpDirectory: working.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: shell launch runs synchronously on the controller thread. No
    // shell text or user-provided arguments are interpreted as commands.
    unsafe {
        let hr = CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        ensure!(hr >= 0, "无法初始化 Windows 管理员重启服务");
        let ok = ShellExecuteExW(&mut request);
        // Capture the shell status before COM teardown can overwrite it.
        let declined = ok == 0 && GetLastError() == ERROR_CANCELLED;
        CoUninitialize();
        if declined {
            return Ok(None);
        }
        ensure!(
            ok != 0 && !request.hProcess.is_null(),
            "未获得管理员权限，原会话未变更。"
        );
        Ok(Some(OwnedHandle::from_raw_handle(request.hProcess)))
    }
}

pub enum Elevation {
    Ready,
    Declined,
}

/// Pass None for a plain restart, or preserve the login flag of a pending resume.
pub fn launch_admin(resume_login: Option<bool>) -> Result<Elevation> {
    let exe = env::current_exe()?;
    // Hold the image against replacement until both instances verify each other.
    let _image = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&exe)?;
    let parent = identity(unsafe { GetCurrentProcess() })?;
    ensure!(
        parent.elevation == TokenElevationTypeLimited,
        "仅支持当前 Windows 用户授权。请使用具有管理员资格的账户登录。"
    );
    ensure!(
        exe.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
            && exe.canonicalize()? == parent.image,
        "无法确认当前程序路径，已取消管理员重启"
    );
    let id = Uuid::new_v4();
    let Some(child) = start(&exe, id, resume_login)? else {
        return Ok(Elevation::Declined);
    };
    let handle = child.as_raw_handle();
    verify_pair(&parent, &identity(handle)?)?;
    // SAFETY: handle is the process returned directly by ShellExecuteExW. An
    // already-existing event is never accepted as an acknowledgement.
    unsafe {
        let pid = GetProcessId(handle);
        ensure!(pid != 0, "未获取到管理员进程");
        let name = event_name(std::process::id(), pid, id, resume_login);
        let raw = CreateEventW(null(), 0, 0, name.as_ptr());
        let error = GetLastError();
        ensure!(!raw.is_null(), "无法创建重启确认事件");
        let ready = OwnedHandle::from_raw_handle(raw);
        ensure!(error != ERROR_ALREADY_EXISTS, "重启确认事件冲突");
        let handles = [handle, ready.as_raw_handle()];
        let response = WaitForMultipleObjects(2, handles.as_ptr(), 0, 10000);
        ensure!(
            response == WAIT_OBJECT_0 + 1 && WaitForSingleObject(handle, 0) == WAIT_TIMEOUT,
            "管理员进程未确认接管，已保留当前会话"
        );
    }
    Ok(Elevation::Ready)
}

pub fn acknowledge_admin() -> Result<Option<bool>> {
    let (parent_pid, id, resume_login) =
        parse_request(&env::args_os().skip(1).collect::<Vec<_>>())?;
    let name = event_name(parent_pid, std::process::id(), id, resume_login);
    // SAFETY: query-only handle, tied to the parent process throughout the
    // handshake. The event is scoped to this logon session and both PIDs.
    unsafe {
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            parent_pid,
        );
        ensure!(!raw.is_null(), "原 Roxi 进程不可用");
        let parent = OwnedHandle::from_raw_handle(raw);
        let handle = parent.as_raw_handle();
        verify_pair(&identity(handle)?, &identity(GetCurrentProcess())?)?;
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            let raw = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if !raw.is_null() {
                let event = OwnedHandle::from_raw_handle(raw);
                ensure!(
                    WaitForSingleObject(handle, 0) == WAIT_TIMEOUT
                        && SetEvent(event.as_raw_handle()) != 0,
                    "无法确认原进程的重启请求"
                );
                return Ok(resume_login);
            }
            if GetLastError() != ERROR_FILE_NOT_FOUND
                || Instant::now() >= until
                || WaitForSingleObject(handle, 50) != WAIT_TIMEOUT
            {
                bail!("未收到同一用户的 Roxi 重启请求");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_requires_same_user_image_and_privilege_level() {
        let parent = Identity {
            sid: vec![1, 2, 3],
            image: "Roxi.exe".into(),
            elevation: TokenElevationTypeLimited,
        };
        let mut child = parent.clone();
        verify_guard_pair(&parent, &child).unwrap();
        child.sid.push(4);
        assert!(verify_guard_pair(&parent, &child).is_err());
        child = parent.clone();
        child.image = "other.exe".into();
        assert!(verify_guard_pair(&parent, &child).is_err());
        child = parent.clone();
        child.elevation = TokenElevationTypeFull;
        assert!(verify_guard_pair(&parent, &child).is_err());
    }

    #[test]
    fn restart_checks_both_tokens_and_image() {
        let mut parent = identity(unsafe { GetCurrentProcess() }).unwrap();
        assert!(!parent.sid.is_empty());
        assert_eq!(
            parent.image,
            env::current_exe().unwrap().canonicalize().unwrap()
        );
        parent.elevation = TokenElevationTypeLimited;
        let mut child = parent.clone();
        assert!(verify_pair(&parent, &child).is_err());
        child.elevation = TokenElevationTypeFull;
        verify_pair(&parent, &child).unwrap();
        child.sid.push(1);
        assert!(verify_pair(&parent, &child).is_err());
        child.sid = parent.sid.clone();
        child.image = "other.exe".into();
        assert!(verify_pair(&parent, &child).is_err());
    }

    #[test]
    fn restart_request_binds_resume_source_to_the_verified_child() {
        let seed = Uuid::new_v4();
        let requests = [
            ("--elevated", None),
            ("--elevated-startup", Some(true)),
            ("--elevated-manual", Some(false)),
        ];
        for (flag, resume) in requests {
            let args = request_args(1234, seed, resume);
            assert_eq!(args, format!("{flag} 1234 {}", seed.simple()));
            let input = args
                .split_whitespace()
                .map(OsString::from)
                .collect::<Vec<_>>();
            assert_eq!(parse_request(&input).unwrap(), (1234, seed, resume));
            let event = event_name(1234, 2, seed, resume);
            assert_ne!(event, event_name(1234, 3, seed, resume));
            for (_, other) in requests {
                if other != resume {
                    assert_ne!(event, event_name(1234, 2, seed, other));
                }
            }
        }
    }

    #[test]
    fn restart_request_has_no_external_command_or_path() {
        let seed = Uuid::new_v4().simple().to_string();
        for flag in [ELEVATED, ELEVATED_STARTUP, ELEVATED_MANUAL] {
            let mut input = vec![flag.into(), "1234".into(), seed.clone().into()];
            assert!(parse_request(&input[..2]).is_err());
            for extra in ["unrelated.exe", "--startup"] {
                input.push(extra.into());
                assert!(parse_request(&input).is_err());
                input.pop();
            }
            input[1] = "0".into();
            assert!(parse_request(&input).is_err());
            input[1] = "1234".into();
            for invalid in ["bad nonce", "00000000000000000000000000000000"] {
                input[2] = invalid.into();
                assert!(parse_request(&input).is_err());
            }
        }
        assert!(parse_request(&["--startup".into(), "1234".into(), seed.into()]).is_err());
    }
}
