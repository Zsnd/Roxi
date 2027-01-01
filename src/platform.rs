//! Windows system integration. A durable, per-user recovery record is written
//! before touching the network. Only one form of capture can own it at a time.

use crate::model::Capture;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{self, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{
        Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    },
    Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

mod elevation;
mod monitor;
mod network;
mod ping;
mod proxy;
mod proxy_guard;
mod route_watch;
mod startup;

pub use elevation::{Elevation, acknowledge_admin, launch_admin};
pub use monitor::{NetworkMonitor, NetworkStamp};
pub use network::{
    begin_tun, confirm_tun, network_id, network_state, owns_tun, same_uplink, tun_preflight,
};
pub use ping::{PingResult, node_ping};
pub use proxy::{
    ProxyAccess, Snapshot as ProxySnapshot, enable_proxy, previous_proxy, proxy_conflict,
};
pub use proxy_guard::{ProxyGuard, run_proxy_guard};
pub use route_watch::RouteWatch;
pub use startup::{autostart_registered, refresh_autostart, set_autostart};

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

/// Flush a sibling file before replacing the destination on the same volume.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let dir = path.parent().context("保存路径缺少父目录")?;
    fs::create_dir_all(dir).context("无法创建用户数据目录")?;
    let (tmp, mut file) = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".roxi-{}-{id}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).context("无法创建临时文件"),
        }
    };
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // SAFETY: both buffers are native NUL-terminated paths, valid for this call.
        let ok = unsafe {
            MoveFileExW(
                wide(tmp.as_os_str()).as_ptr(),
                wide(path.as_os_str()).as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error()).context("无法替换原文件");
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi(data, true)
}

pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi(data, false)
}

fn dpapi(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        pbData: data.as_ptr().cast_mut(),
        cbData: data.len().try_into()?,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI reads the input synchronously. We copy the system-owned
    // output before releasing it with LocalFree, including on empty plaintext.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error()).context(if encrypt {
                "无法使用当前 Windows 账户保护数据"
            } else {
                "当前 Windows 账户无法解密数据，请检查文件或用户账户"
            });
        }
        if out.pbData.is_null() {
            ensure!(out.cbData == 0, "Windows 未返回数据");
            return Ok(Vec::new());
        }
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        if !encrypt {
            for i in 0..out.cbData as usize {
                out.pbData.add(i).write_volatile(0);
            }
        }
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}

pub fn is_admin() -> bool {
    // SAFETY: the process pseudo-handle is borrowed. The token returned by
    // OpenProcessToken is ours to close, including on failed queries.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

#[derive(Serialize, Deserialize)]
enum Session {
    Proxy(proxy::Snapshot),
    Tun(network::Snapshot),
}

fn journal(dir: &Path) -> PathBuf {
    dir.join("network-v1.dpapi")
}

pub fn recovery_pending(dir: &Path) -> bool {
    journal(dir).try_exists().unwrap_or(true)
}

fn persist(dir: &Path, session: &Session) -> Result<()> {
    let cipher = protect(&serde_json::to_vec(session)?)?;
    atomic_write(&journal(dir), &cipher).context("网络恢复记录写入失败")
}

fn load(dir: &Path) -> Result<Option<Session>> {
    match fs::read(journal(dir)) {
        Ok(data) => serde_json::from_slice(&unprotect(&data)?)
            .context("网络恢复记录损坏，未修改系统设置")
            .map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("网络恢复记录读取失败"),
    }
}

fn clear(dir: &Path) -> Result<()> {
    fs::remove_file(journal(dir)).context("无法移除已处理的网络恢复记录")
}

/// Windows can end a session before the worker has released its capture.
/// Login may undo an unchanged proxy, but must never remove TUN routes.
pub fn prepare_login(dir: &Path, capture: Capture) -> Result<()> {
    prepare_login_with(dir, capture, proxy::restore_login, network::verify_login)
}

fn prepare_login_with(
    dir: &Path,
    capture: Capture,
    restore_proxy: impl FnOnce(&proxy::Snapshot) -> Result<()>,
    verify_tun: impl FnOnce(&network::Snapshot) -> Result<()>,
) -> Result<()> {
    match (capture, load(dir)?) {
        (_, None) => return Ok(()),
        (Capture::System, Some(Session::Proxy(state))) => restore_proxy(&state)?,
        (Capture::Tun, Some(Session::Tun(state))) => verify_tun(&state)?,
        _ => bail!("上次接管方式与当前设置不符，请先检查并恢复网络"),
    }
    clear(dir)
}

/// Call after stopping a TUN core. On failure keep the journal for retry.
pub fn recover(dir: &Path) -> Result<String> {
    let message = match load(dir)? {
        None => return Ok("没有需要修复的网络设置".into()),
        Some(Session::Proxy(state)) => proxy::restore(&state)?,
        Some(Session::Tun(state)) => network::restore(&state)?,
    };
    clear(dir)?;
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_is_user_scoped_and_detects_corruption() {
        let data = "测试凭据\0🔒".as_bytes();
        let mut cipher = protect(data).unwrap();
        assert_ne!(cipher, data);
        assert_eq!(unprotect(&cipher).unwrap(), data);
        cipher[0] ^= 0x80;
        assert!(unprotect(&cipher).is_err());
    }

    #[test]
    fn corrupted_journal_is_preserved_for_retry() {
        let dir = std::env::temp_dir().join(format!("roxi-journal-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        assert!(!recovery_pending(&dir));
        assert!(prepare_login(&dir, Capture::System).is_ok());
        assert!(recover(&dir).is_ok());
        atomic_write(&journal(&dir), b"invalid").unwrap();
        atomic_write(&journal(&dir), b"again").unwrap();
        assert!(prepare_login(&dir, Capture::System).is_err());
        assert!(recover(&dir).is_err());
        assert_eq!(fs::read(journal(&dir)).unwrap(), b"again");
        clear(&dir).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
