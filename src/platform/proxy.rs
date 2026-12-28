//! Default LAN connection for the current user. VPN dial-up profiles and
//! WinHTTP machine settings are intentionally left untouched.

use super::{ProxyGuard, Session, clear, load, persist, recovery_pending, wide};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{io, path::Path, ptr::null};
use windows_sys::Win32::{Foundation::GlobalFree, Networking::WinInet::*};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proxy {
    flags: u32,
    server: String,
    bypass: String,
    script: String,
}

impl Proxy {
    fn local(port: u16) -> Self {
        Self {
            flags: PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY,
            server: format!("127.0.0.1:{port}"),
            bypass: "localhost;127.*;[::1];<local>".into(),
            script: String::new(),
        }
    }

    pub fn active(&self) -> bool {
        self.flags & (PROXY_TYPE_PROXY | PROXY_TYPE_AUTO_PROXY_URL) != 0
    }

    fn is_roxi_proxy(&self) -> bool {
        self.server
            .strip_prefix("127.0.0.1:")
            .and_then(|port| port.parse::<u16>().ok())
            .is_some_and(|port| port != 0 && *self == Self::local(port))
    }

    pub fn check_restored(&self) -> Result<()> {
        ensure!(WinInet.get()? == *self, "系统代理已更改，已取消切换");
        Ok(())
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub struct Snapshot {
    previous: Proxy,
    applied: Proxy,
}

impl Snapshot {
    fn owns_record(&self, dir: &Path) -> Result<bool> {
        Ok(matches!(load(dir)?, Some(Session::Proxy(ref saved)) if saved == self))
    }

    fn discard_if_owned(&self, dir: &Path) -> Result<()> {
        if self.owns_record(dir)? {
            clear(dir)?;
        }
        Ok(())
    }

    pub fn check_ownership(&self, dir: &Path) -> Result<()> {
        ensure!(self.owns_record(dir)?, "系统代理恢复记录缺失或已变更");
        ensure!(
            WinInet.get()? == self.applied,
            "系统代理已由其他程序修改，Roxi 已停止接管"
        );
        Ok(())
    }

    pub fn release(&self, dir: &Path, retire: impl FnOnce()) -> Result<String> {
        self.release_with(&mut WinInet, dir, retire)
    }

    fn release_with(
        &self,
        os: &mut impl SystemProxy,
        dir: &Path,
        retire: impl FnOnce(),
    ) -> Result<String> {
        // Only the snapshot returned by this acquisition authorizes restoration.
        // Keep serving on a WinINet error, but not on a journal cleanup error.
        let message = restore_with(os, self)?;
        retire();
        match load(dir).context("系统代理已释放，无法读取恢复记录")? {
            None => {}
            Some(Session::Proxy(saved)) if saved == *self => {
                clear(dir).context("系统代理已释放，恢复记录待清理")?;
            }
            _ => bail!("系统代理已释放，已保留其他会话的恢复记录"),
        }
        Ok(message)
    }

    /// Do not overwrite another client's new proxy. If only the bypass list,
    /// auto-detection or PAC changed, remove our dead loopback port anyway.
    fn target(&self, current: &Proxy) -> Option<Proxy> {
        if current.server != self.applied.server || current == &self.previous {
            return None;
        }
        let mut restored = self.previous.clone();
        if current.bypass != self.applied.bypass {
            restored.bypass.clone_from(&current.bypass);
        }
        if current.script != self.applied.script {
            restored.script.clone_from(&current.script);
        }
        let changed = current.flags ^ self.applied.flags;
        restored.flags = (self.previous.flags & !changed) | (current.flags & changed);
        Some(restored)
    }
}

trait SystemProxy {
    fn get(&self) -> Result<Proxy>;
    fn set(&mut self, proxy: &Proxy) -> Result<()>;
}

struct WinInet;

fn options(flags_option: u32) -> [INTERNET_PER_CONN_OPTIONW; 4] {
    [
        flags_option,
        INTERNET_PER_CONN_PROXY_SERVER,
        INTERNET_PER_CONN_PROXY_BYPASS,
        INTERNET_PER_CONN_AUTOCONFIG_URL,
    ]
    .map(|key| INTERNET_PER_CONN_OPTIONW {
        dwOption: key,
        ..Default::default()
    })
}

fn option_list(options: &mut [INTERNET_PER_CONN_OPTIONW]) -> INTERNET_PER_CONN_OPTION_LISTW {
    INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        dwOptionCount: options.len() as u32,
        pOptions: options.as_mut_ptr(),
        ..Default::default()
    }
}

// SAFETY: only use for a string returned by WinINet. Null means unset.
unsafe fn take_string(ptr: *mut u16) -> Result<String> {
    if ptr.is_null() {
        return Ok(String::new());
    }
    unsafe {
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let value = String::from_utf16(std::slice::from_raw_parts(ptr, len));
        GlobalFree(ptr.cast());
        value.context("无法无损保存原代理设置")
    }
}

fn query(flags_option: u32) -> Result<Proxy> {
    let mut opts = options(flags_option);
    let mut list = option_list(&mut opts);
    let mut size = list.dwSize;
    // SAFETY: list and opts remain on the stack. Strings are allocated by
    // WinINet independently of the array and all are freed before any return.
    unsafe {
        let ok = InternetQueryOptionW(
            null(),
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            (&mut list as *mut INTERNET_PER_CONN_OPTION_LISTW).cast(),
            &mut size,
        );
        let error = (ok == 0).then(io::Error::last_os_error);
        let server = take_string(opts[1].Value.pszValue);
        let bypass = take_string(opts[2].Value.pszValue);
        let script = take_string(opts[3].Value.pszValue);
        if let Some(error) = error {
            return Err(error).context("无法读取系统代理");
        }
        Ok(Proxy {
            flags: opts[0].Value.dwValue,
            server: server?,
            bypass: bypass?,
            script: script?,
        })
    }
}

impl SystemProxy for WinInet {
    fn get(&self) -> Result<Proxy> {
        query(INTERNET_PER_CONN_FLAGS_UI).or_else(|_| query(INTERNET_PER_CONN_FLAGS))
    }

    fn set(&mut self, proxy: &Proxy) -> Result<()> {
        let mut opts = options(INTERNET_PER_CONN_FLAGS);
        let mut strings = [&proxy.server, &proxy.bypass, &proxy.script].map(|s| wide(s.as_ref()));
        opts[0].Value.dwValue = proxy.flags;
        for (opt, value) in opts[1..].iter_mut().zip(&mut strings) {
            opt.Value.pszValue = value.as_mut_ptr();
        }
        let list = option_list(&mut opts);
        // SAFETY: the list, options and all three UTF-16 buffers live for the whole call.
        unsafe {
            if InternetSetOptionW(
                null(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                (&list as *const INTERNET_PER_CONN_OPTION_LISTW).cast(),
                list.dwSize,
            ) == 0
            {
                return Err(io::Error::last_os_error()).context("无法修改 Windows 系统代理");
            }
            for event in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
                if InternetSetOptionW(null(), event, null(), 0) == 0 {
                    return Err(io::Error::last_os_error()).context("系统代理刷新失败");
                }
            }
        }
        Ok(())
    }
}

pub fn proxy_conflict() -> Result<bool> {
    Ok(WinInet.get()?.active())
}

// Capture this before relinquishing the loopback proxy. Reusing the user's
// earlier confirmation is valid only for the exact configuration it covered.
pub fn previous_proxy(dir: &Path) -> Result<Proxy> {
    let Some(Session::Proxy(state)) = load(dir)? else {
        bail!("缺少系统代理接管记录");
    };
    ensure!(state.applied.is_roxi_proxy(), "系统代理接管记录无效");
    Ok(state.previous)
}

pub enum ProxyAccess {
    Start(bool),
    Rollback(Proxy),
}

pub fn enable_proxy(dir: &Path, port: u16, access: ProxyAccess) -> Result<(Snapshot, ProxyGuard)> {
    acquire(&mut WinInet, dir, port, access, |snapshot| {
        ProxyGuard::start(dir, snapshot)
    })
}

#[cfg(test)]
fn enable(
    os: &mut impl SystemProxy,
    dir: &Path,
    port: u16,
    access: ProxyAccess,
) -> Result<Snapshot> {
    acquire(os, dir, port, access, |_| Ok(())).map(|(snapshot, ())| snapshot)
}

fn acquire<G>(
    os: &mut impl SystemProxy,
    dir: &Path,
    port: u16,
    access: ProxyAccess,
    arm: impl FnOnce(&Snapshot) -> Result<G>,
) -> Result<(Snapshot, G)> {
    ensure!(port != 0, "无效的本机端口");
    ensure!(!recovery_pending(dir), "有待恢复的网络设置，请先执行修复");
    let previous = os.get()?;
    match access {
        ProxyAccess::Start(confirmed) => ensure!(
            !previous.active() || confirmed,
            "已有手动代理或自动配置脚本，请确认是否临时接管"
        ),
        ProxyAccess::Rollback(expected) => ensure!(
            previous == expected,
            "系统代理在切换期间已更改，已保留新设置"
        ),
    }
    let saved = Session::Proxy(Snapshot {
        previous,
        applied: Proxy::local(port),
    });
    persist(dir, &saved)?;
    let Session::Proxy(state) = saved else {
        unreachable!()
    };
    // Never publish the loopback address until its independent recovery
    // process holds a verified handle to this instance and the same record.
    let prepare = || -> Result<G> {
        let guard = arm(&state).context("无法启动系统代理恢复进程，未接管网络")?;
        ensure!(
            state.owns_record(dir)?,
            "系统代理恢复记录已变更，已取消接管"
        );
        ensure!(os.get()? == state.previous, "系统代理刚被修改，已取消接管");
        Ok(guard)
    };
    let guard = match prepare() {
        Ok(guard) => guard,
        Err(error) => {
            state.discard_if_owned(dir)?;
            return Err(error);
        }
    };
    let result = os.set(&state.applied).and_then(|()| {
        ensure!(os.get()? == state.applied, "系统未采用预期代理配置");
        Ok(())
    });
    if let Err(e) = result {
        restore_with(os, &state).context("接管失败且回退未完成，请重试网络修复")?;
        state.discard_if_owned(dir)?;
        return Err(e);
    }
    Ok((state, guard))
}

pub(super) fn restore_login(state: &Snapshot) -> Result<()> {
    restore_login_with(&mut WinInet, state)
}

fn restore_login_with(os: &mut impl SystemProxy, state: &Snapshot) -> Result<()> {
    ensure!(
        state.applied.is_roxi_proxy(),
        "无法确认上次系统代理记录，请先检查并恢复网络"
    );
    let current = os.get()?;
    if current == state.previous {
        return Ok(());
    }
    // A partial match can be merged during manual repair only.
    ensure!(
        current == state.applied,
        "系统代理已更改，请先检查并恢复网络"
    );
    replace_checked(os, &current, &state.previous)
}

fn replace_checked(os: &mut impl SystemProxy, current: &Proxy, target: &Proxy) -> Result<()> {
    ensure!(
        os.get()? == *current,
        "恢复期间系统代理发生变化，请重新检查"
    );
    os.set(target)?;
    ensure!(
        os.get()? == *target,
        "Windows 未还原预期代理，请重试网络修复"
    );
    Ok(())
}

pub(super) fn restore(state: &Snapshot) -> Result<String> {
    restore_with(&mut WinInet, state)
}

fn restore_with(os: &mut impl SystemProxy, state: &Snapshot) -> Result<String> {
    let current = os.get()?;
    if current == state.previous {
        return Ok("原系统代理已恢复".into());
    }
    let Some(target) = state.target(&current) else {
        return Ok("代理已由其他程序或用户修改，已保留新设置".into());
    };
    replace_checked(os, &current, &target)?;
    Ok(if current == state.applied {
        "已还原原系统代理"
    } else {
        "已移除本机代理，保留用户新设置"
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::Capture,
        platform::{journal, prepare_login_with},
    };
    use ProxyAccess::{Rollback, Start};
    use std::fs;

    struct Mock {
        value: Proxy,
        fail_once: bool,
        writes: usize,
    }
    impl SystemProxy for Mock {
        fn get(&self) -> Result<Proxy> {
            Ok(self.value.clone())
        }
        fn set(&mut self, proxy: &Proxy) -> Result<()> {
            self.value = proxy.clone();
            self.writes += 1;
            ensure!(
                !std::mem::take(&mut self.fail_once),
                "模拟 WinINet 在写入后报错"
            );
            Ok(())
        }
    }

    fn active_proxy(dir: &Path) -> Result<(Mock, Snapshot)> {
        let mut os = Mock {
            value: Proxy::local(8080),
            writes: 0,
            fail_once: false,
        };
        let active = enable(&mut os, dir, 7890, Start(true))?;
        Ok((os, active))
    }

    #[test]
    fn guard_failure_prevents_any_proxy_change() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut os = Mock {
            value: Proxy::local(8080),
            writes: 0,
            fail_once: false,
        };
        let result = acquire(&mut os, tmp.path(), 7890, Start(true), |_| -> Result<()> {
            bail!("模拟恢复进程启动失败")
        });
        assert!(result.is_err());
        assert_eq!(os.writes, 0);
        assert!(!recovery_pending(tmp.path()));
        Ok(())
    }

    #[test]
    fn guard_setup_cannot_claim_or_clear_a_replaced_record() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut os = Mock {
            value: Proxy::local(8080),
            writes: 0,
            fail_once: false,
        };
        let result = acquire(&mut os, tmp.path(), 7890, Start(true), |state| {
            persist(
                tmp.path(),
                &Session::Proxy(Snapshot {
                    previous: state.previous.clone(),
                    applied: Proxy::local(9000),
                }),
            )
        });
        assert!(result.is_err());
        assert_eq!(os.writes, 0);
        assert!(
            matches!(load(tmp.path())?, Some(Session::Proxy(saved)) if saved.applied == Proxy::local(9000))
        );
        Ok(())
    }

    mod guard_process;

    #[test]
    fn active_proxy_restores_even_after_journal_disappears() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (mut os, active) = active_proxy(tmp.path())?;
        fs::remove_file(journal(tmp.path()))?;
        let mut closed = false;
        active.release_with(&mut os, tmp.path(), || closed = true)?;
        assert_eq!(os.value, Proxy::local(8080));
        assert!(closed && !recovery_pending(tmp.path()));
        Ok(())
    }

    #[test]
    fn active_proxy_close_after_restore_does_not_require_deleting_journal() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir()?;
        let (mut os, active) = active_proxy(tmp.path())?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(journal(tmp.path()))?;
        let mut closed = false;
        assert!(
            active
                .release_with(&mut os, tmp.path(), || closed = true)
                .is_err()
        );
        assert_eq!(os.value, Proxy::local(8080));
        assert!(closed && recovery_pending(tmp.path()));
        drop(lock);
        let writes = os.writes;
        prepare_login_with(
            tmp.path(),
            Capture::System,
            |s| restore_login_with(&mut os, s),
            |_| unreachable!(),
        )?;
        assert_eq!(os.writes, writes);
        assert!(!recovery_pending(tmp.path()));
        Ok(())
    }

    #[test]
    fn active_proxy_preserves_external_changes_and_foreign_journal() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (mut os, active) = active_proxy(tmp.path())?;
        os.value = Proxy::local(9090);
        let foreign = Session::Proxy(Snapshot {
            previous: Proxy::local(5050),
            applied: os.value.clone(),
        });
        persist(tmp.path(), &foreign)?;
        let mut closed = false;
        assert!(
            active
                .release_with(&mut os, tmp.path(), || closed = true)
                .is_err()
        );
        assert_eq!(os.value, Proxy::local(9090));
        assert!(closed && recovery_pending(tmp.path()));
        Ok(())
    }

    #[test]
    fn active_proxy_restore_failure_keeps_listener_alive() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (mut os, active) = active_proxy(tmp.path())?;
        os.fail_once = true;
        let mut closed = false;
        assert!(
            active
                .release_with(&mut os, tmp.path(), || closed = true)
                .is_err()
        );
        assert!(!closed && recovery_pending(tmp.path()));
        active.release_with(&mut os, tmp.path(), || closed = true)?;
        assert!(closed && !recovery_pending(tmp.path()));
        Ok(())
    }

    #[test]
    fn switching_rollback_requires_exact_original_proxy_or_pac() -> Result<()> {
        for flags in [
            PROXY_TYPE_PROXY,
            PROXY_TYPE_AUTO_PROXY_URL,
            PROXY_TYPE_DIRECT,
        ] {
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let original = Proxy {
                flags,
                server: "old.example:8080".into(),
                script: "https://old.example/site.pac".into(),
                bypass: "local;*.corp".into(),
            };
            let mut os = Mock {
                value: original.clone(),
                writes: 0,
                fail_once: false,
            };
            enable(&mut os, dir, 7890, Start(true))?;
            let prior = previous_proxy(dir)?;
            assert_eq!(prior, original);
            assert_eq!(prior.active(), flags != PROXY_TYPE_DIRECT);
            let Some(Session::Proxy(state)) = load(dir)? else {
                panic!()
            };
            restore_with(&mut os, &state)?;
            clear(dir)?;
            assert_eq!(os.value, original);
            let writes = os.writes;
            for i in 0..4 {
                os.value = original.clone();
                match i {
                    0 => os.value.flags ^= PROXY_TYPE_AUTO_DETECT,
                    1 => os.value.server.push('1'),
                    2 => os.value.script.push('2'),
                    _ => os.value.bypass.push_str(";corp"),
                }
                assert!(enable(&mut os, dir, 7891, Rollback(prior.clone())).is_err());
                assert_eq!(os.writes, writes);
                assert!(!recovery_pending(dir));
            }
            os.value = original.clone();
            enable(&mut os, dir, 7891, Rollback(prior))?;
            assert_eq!(os.value, Proxy::local(7891));
            let Some(Session::Proxy(session)) = load(dir)? else {
                panic!()
            };
            assert_eq!(session.previous, original);
        }
        Ok(())
    }

    #[test]
    fn transaction_round_trips_and_recovers_when_update_fails() {
        let dir = std::env::temp_dir().join(format!("roxi-proxy-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for flags in [
            PROXY_TYPE_DIRECT,
            PROXY_TYPE_AUTO_DETECT | PROXY_TYPE_DIRECT,
            PROXY_TYPE_PROXY | PROXY_TYPE_DIRECT,
            PROXY_TYPE_AUTO_PROXY_URL | PROXY_TYPE_AUTO_DETECT,
        ] {
            let previous = Proxy {
                flags,
                server: "old.example:8080".into(),
                bypass: "local;*.corp".into(),
                script: "https://pac.example/conf.pac".into(),
            };
            let mut os = Mock {
                value: previous.clone(),
                fail_once: false,
                writes: 0,
            };
            if previous.active() {
                assert!(enable(&mut os, &dir, 7890, Start(false)).is_err());
                assert_eq!(os.writes, 0);
                assert!(!recovery_pending(&dir));
            }
            enable(&mut os, &dir, 7890, Start(previous.active())).unwrap();
            assert_eq!(os.value, Proxy::local(7890));
            assert!(enable(&mut os, &dir, 7891, Start(true)).is_err());
            let Some(Session::Proxy(state)) = load(&dir).unwrap() else {
                panic!()
            };
            restore_with(&mut os, &state).unwrap();
            restore_with(&mut os, &state).unwrap();
            assert_eq!(os.writes, 2);
            assert_eq!(os.value, previous);
            clear(&dir).unwrap();

            os.fail_once = true;
            assert!(enable(&mut os, &dir, 7890, Start(true)).is_err());
            assert_eq!(os.value, previous);
            assert!(!recovery_pending(&dir));
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn login_releases_only_an_unchanged_proxy_and_preserves_the_journal_on_errors() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let previous = Proxy::local(8080);
        let mut os = Mock {
            value: previous.clone(),
            fail_once: false,
            writes: 0,
        };
        let login = |os: &mut Mock, capture| {
            prepare_login_with(
                dir,
                capture,
                |state| restore_login_with(os, state),
                |_| unreachable!(),
            )
        };
        enable(&mut os, dir, 7890, Start(true))?;
        let original = fs::read(journal(dir))?;
        assert!(login(&mut os, Capture::Tun).is_err());
        os.value.bypass.push_str(";changed");
        assert!(login(&mut os, Capture::System).is_err());
        os.value = Proxy::local(9090);
        assert!(login(&mut os, Capture::System).is_err());
        assert_eq!(os.writes, 1);
        assert_eq!(fs::read(journal(dir))?, original);

        os.value = Proxy::local(7890);
        login(&mut os, Capture::System)?;
        assert_eq!(os.value, previous);
        assert!(!recovery_pending(dir));

        // If WinINet reports a late error, retry without writing a second time.
        enable(&mut os, dir, 7890, Start(true))?;
        os.fail_once = true;
        assert!(login(&mut os, Capture::System).is_err());
        assert!(recovery_pending(dir));
        assert_eq!(os.value, previous);
        let writes = os.writes;
        login(&mut os, Capture::System)?;
        assert_eq!(os.writes, writes);
        assert!(!recovery_pending(dir));
        Ok(())
    }

    #[test]
    fn login_rejects_an_invalid_proxy_record_and_a_concurrent_edit() {
        struct Changing(std::cell::Cell<u16>);
        impl SystemProxy for Changing {
            fn get(&self) -> Result<Proxy> {
                Ok(Proxy::local(self.0.replace(9090)))
            }
            fn set(&mut self, _: &Proxy) -> Result<()> {
                panic!("an unverified proxy must never be overwritten")
            }
        }
        let mut os = Changing(7890.into());
        let mut state = Snapshot {
            previous: Proxy::local(8080),
            applied: Proxy::local(0),
        };
        assert!(restore_login_with(&mut os, &state).is_err());
        assert_eq!(os.0.get(), 7890);
        state.applied = Proxy::local(7890);
        assert!(restore_login_with(&mut os, &state).is_err());
        assert_eq!(os.0.get(), 9090);
    }

    #[test]
    fn other_tool_wins_and_partial_user_edits_survive() {
        let session = Snapshot {
            previous: Proxy::local(8080),
            applied: Proxy::local(7890),
        };
        let mut os = Mock {
            value: Proxy::local(9090),
            fail_once: false,
            writes: 0,
        };
        restore_with(&mut os, &session).unwrap();
        assert_eq!(os.writes, 0);
        os.value = session.applied.clone();
        os.value.bypass = "*.changed".into();
        os.value.flags |= PROXY_TYPE_AUTO_DETECT;
        restore_with(&mut os, &session).unwrap();
        assert_eq!(os.value.bypass, "*.changed");
        assert_eq!(os.value.server, "127.0.0.1:8080");
        assert_ne!(os.value.flags & PROXY_TYPE_AUTO_DETECT, 0);
    }

    #[test]
    fn can_read_current_user_proxy_without_writing() {
        query(INTERNET_PER_CONN_FLAGS_UI).unwrap();
    }
}
