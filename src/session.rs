//! A session owns the core and its Windows recovery journal.
//! Validate the node before taking over the network.
use crate::{
    engine::{Core, Listener},
    model::*,
    platform,
};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub fn trial(dir: &Path, settings: &Settings, cancel: &dyn Fn() -> bool) -> Result<Core> {
    checked_core(dir, settings, Listener::Configured, cancel)
}

// The active session still owns the configured port until the switch commits.
pub fn preview_change(dir: &Path, settings: &Settings, cancel: &dyn Fn() -> bool) -> Result<Core> {
    checked_core(dir, settings, Listener::Temporary, cancel)
}

fn checked_core(
    dir: &Path,
    settings: &Settings,
    listener: Listener,
    cancel: &dyn Fn() -> bool,
) -> Result<Core> {
    let mut local = settings.clone();
    local.capture = Capture::System;
    let core = Core::start_cancellable(dir, &local, listener, cancel)?;
    ensure!(!cancel(), "已取消连接");
    if settings.policy != Policy::Direct {
        core.check_node()?;
    }
    Ok(core)
}

enum ActiveCapture {
    System(Box<platform::ProxySnapshot>, platform::ProxyGuard),
    Tun,
}

pub struct Session {
    pub core: Core,
    capture: ActiveCapture,
    routes: platform::RouteWatch,
    dir: PathBuf,
    released: bool,
}

impl Session {
    #[cfg(test)]
    pub(crate) fn detached_tun(core: Core, dir: &Path) -> Self {
        // No real capture or journal. Ownership will fail on the next
        // poll and release must never touch the machine's network settings.
        Self {
            core,
            capture: ActiveCapture::Tun,
            routes: Default::default(),
            dir: dir.to_owned(),
            released: true,
        }
    }

    pub fn activate(
        dir: &Path,
        settings: &Settings,
        mut checked: Core,
        proxy_access: platform::ProxyAccess,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self> {
        ensure!(
            !platform::recovery_pending(dir),
            "存在未恢复的会话，请先修复网络"
        );
        ensure!(!cancelled(), "已取消连接");
        let activated = (|| -> Result<(Core, ActiveCapture)> {
            match settings.capture {
                Capture::System => {
                    // A switch from TUN was checked on an ephemeral port. Only
                    // publish the user's port after the old core has released it.
                    if checked.port() != settings.proxy_port {
                        checked.stop();
                        checked = trial(dir, settings, &cancelled)?;
                        ensure!(!cancelled(), "已取消连接");
                    }
                    ensure!(checked.alive(), "核心已停止");
                    let (snapshot, guard) =
                        platform::enable_proxy(dir, checked.port(), proxy_access)?;
                    Ok((checked, ActiveCapture::System(Box::new(snapshot), guard)))
                }
                Capture::Tun => {
                    checked.stop();
                    platform::begin_tun(dir)?;
                    ensure!(!cancelled(), "已取消连接");
                    let tun =
                        Core::start_cancellable(dir, settings, Listener::Configured, &cancelled)?;
                    ensure!(!cancelled(), "已取消连接");
                    platform::confirm_tun(dir)?;
                    if settings.policy != Policy::Direct {
                        tun.check_node().context("TUN 接管后无法连接节点")?;
                    }
                    Ok((tun, ActiveCapture::Tun))
                }
            }
        })();
        let (core, capture) = match activated {
            Ok(core) => core,
            Err(e) => {
                // Proxy acquisition rolls itself back with the exact snapshot
                // it wrote. A replacement record cannot authorize recovery.
                if settings.capture == Capture::Tun
                    && platform::recovery_pending(dir)
                    && let Err(err) = platform::recover(dir)
                {
                    bail!("{e}。网络恢复失败，请点修复网络。{err}");
                }
                return Err(e);
            }
        };
        let session = Self {
            core,
            capture,
            routes: platform::RouteWatch::subscribe(),
            dir: dir.to_owned(),
            released: false,
        };
        ensure!(!cancelled(), "已取消连接");
        Ok(session)
    }
    pub fn network_check_due(&mut self, now: Instant, scheduled: bool) -> bool {
        self.routes.due(now, scheduled)
    }
    pub fn check_ownership(&self) -> Result<()> {
        if let ActiveCapture::System(proxy, guard) = &self.capture {
            ensure!(guard.alive(), "代理恢复进程已退出，正在停止接管");
            proxy.check_ownership(&self.dir)?;
        } else {
            ensure!(
                platform::owns_tun(&self.dir)?,
                "TUN 网卡或接管路由发生变化，已停止接管"
            );
        }
        Ok(())
    }
    pub fn reload(&mut self, s: &Settings) -> Result<()> {
        self.check_ownership()?;
        self.core.reload(s)?;
        if matches!(self.capture, ActiveCapture::Tun) {
            platform::confirm_tun(&self.dir)?;
        }
        Ok(())
    }
    pub fn release(&mut self) -> Result<String> {
        if self.released {
            return Ok("已断开".to_owned());
        }
        let mut retire = || {
            self.core.stop();
            self.released = true;
        };
        match &mut self.capture {
            ActiveCapture::System(proxy, guard) => {
                let message = proxy.release(&self.dir, retire)?;
                // Close the helper's executable mapping before an upgrade can start.
                guard.stop()?;
                Ok(message)
            }
            ActiveCapture::Tun => {
                retire();
                platform::recover(&self.dir)
            }
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

#[test]
fn cancelled_preflight_skips_preparing_the_runtime() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("unused");
    let cancelled = std::cell::Cell::new(false);
    let trial = trial(&dir, &Settings::default(), &|| {
        cancelled.set(true);
        true
    });
    assert!(trial.is_err());
    assert!(cancelled.get() && !dir.exists());
    Ok(())
}
