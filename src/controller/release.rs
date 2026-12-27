//! Application upgrades are independent of the daily rule refresh. Network I/O
//! and verification run off the UI thread and never block connection teardown.
use super::*;
use crate::update;

const CHECK_RETRY: Duration = Duration::from_secs(15 * 60);

pub(super) enum Outcome {
    Checked(Option<String>),
    Staged(Box<update::Prepared>),
}

impl Worker {
    pub(super) fn cancel_preparation(&mut self) {
        if self.s.app_update == AppUpdate::Preparing
            && let Some(job) = self.release.take()
        {
            self.cancel_release.store(true, Ordering::Release);
            // A completed but unclaimed package also owns the staging tree.
            drop(job.join());
        }
    }
    pub(super) fn release_for_upgrade(&mut self) -> Result<()> {
        self.disconnect()?;
        ensure!(!platform::recovery_pending(&self.dir), "请先完成网络恢复");
        ensure!(!self.traffic_dirty, "流量未能保存，稍后请重试");
        Ok(())
    }
    fn release_port(&self) -> Option<u16> {
        self.session
            .as_ref()
            .filter(|_| self.s.settings.policy != Policy::Direct)
            .map(|s| s.core.port())
    }

    fn spawn_check(&mut self, check: fn(Option<u16>) -> Result<Option<String>>) -> Result<()> {
        let port = self.release_port();
        self.release = Some(
            thread::Builder::new()
                .name("roxi-check".into())
                .spawn(move || check(port).map(Outcome::Checked))?,
        );
        Ok(())
    }

    pub(super) fn check_app_if_due(
        &mut self,
        now: Instant,
        check: fn(Option<u16>) -> Result<Option<String>>,
    ) {
        if now < self.next_app_check
            || self.release.is_some()
            || self.pending.is_some()
            || self.s.recovery
            || self.s.repair_only
            || self.s.app_update.busy()
        {
            return;
        }
        // Leave the UI and configuration tools available during automatic checks.
        // Back off even if the OS cannot start the worker thread.
        self.next_app_check = now + CHECK_RETRY;
        let _ = self.spawn_check(check);
    }

    pub(super) fn check_app(&mut self) -> Result<()> {
        // A queued "check" click must never install an offer that just arrived.
        if matches!(self.s.app_update, AppUpdate::Available(_)) {
            return Ok(());
        }
        ensure!(!self.s.app_update.busy(), "版本检查正在进行");
        if self.release.is_none() {
            self.spawn_check(update::check)?;
        }
        // A manual check can take over an in-flight background request.
        self.s.app_update = AppUpdate::Checking;
        self.info("");
        Ok(())
    }

    pub(super) fn install_app(&mut self, version: String) -> Result<()> {
        ensure!(!self.s.app_update.busy(), "更新正在进行");
        ensure!(
            matches!(&self.s.app_update, AppUpdate::Available(v) if *v == version),
            "版本已变更，请重新检查"
        );
        ensure!(
            !self.s.admin,
            "请先停止 TUN，使用普通权限重新打开 Roxi 后更新"
        );
        ensure!(
            !self.s.recovery && !self.s.updating,
            "请先完成网络恢复或规则更新"
        );
        let port = self.release_port();
        let cancel = self.cancel_release.clone();
        // Only a read-only background check can overlap an available offer.
        // Discard its result on successful spawn. prepare rechecks the exact version.
        self.release = Some(thread::Builder::new().name("roxi-release".into()).spawn(
            move || {
                let package = update::prepare(&version, port, &cancel)?;
                Ok(Outcome::Staged(Box::new(package)))
            },
        )?);
        self.s.app_update = AppUpdate::Preparing;
        self.info("");
        Ok(())
    }

    pub(super) fn finish_release(&mut self) -> bool {
        if !self.release.as_ref().is_some_and(JoinHandle::is_finished) {
            return false;
        }
        let job = self.release.take().unwrap();
        let result = job
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("版本检查失败")));
        match result {
            Ok(Outcome::Checked(v)) => {
                self.next_app_check = Instant::now() + DAY;
                self.s.app_update = v.map_or(AppUpdate::Current, AppUpdate::Available);
            }
            Ok(Outcome::Staged(package)) => {
                // Never swap binaries under an active capture. A normal exit
                // preserves the previous successful start for the next launch.
                let ready = (|| -> Result<()> {
                    ensure!(
                        self.pending.is_none() && !self.s.updating,
                        "请先完成当前操作后重试"
                    );
                    package.launch(|| self.release_for_upgrade())
                })();
                match ready {
                    Ok(()) => return true,
                    Err(e) => {
                        self.s.app_update = AppUpdate::Failed;
                        self.fail(format!("更新未完成。{e}"));
                    }
                }
            }
            Err(_) => {
                self.next_app_check = Instant::now() + CHECK_RETRY;
                if !self.s.app_update.busy() {
                    // Background failures must not overwrite network or recovery messages.
                    return false;
                }
                let message = if self.s.app_update == AppUpdate::Preparing {
                    "新版下载或校验失败，已保留当前版本"
                } else {
                    "无法检查新版，请稍后重试"
                };
                self.s.app_update = AppUpdate::Failed;
                self.fail(message);
            }
        }
        self.publish();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish_check(w: &mut Worker) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while w.release.is_some() {
            assert!(Instant::now() < deadline);
            assert!(!w.finish_release());
            thread::yield_now();
        }
    }

    #[test]
    fn automatic_checks_are_silent_back_off_and_only_offer_a_version() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut w = Worker::new(
            dir.path().into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            tx,
            Default::default(),
        );
        w.fail("网络需要处理");
        w.tick(false);
        assert!(w.release.is_none(), "self-tests must stay offline");
        w.s.repair_only = true;
        w.check_app_if_due(Instant::now(), |_| panic!("repair only"));
        assert!(w.release.is_none());
        w.s.repair_only = false;
        let start = Instant::now();
        w.check_app_if_due(start, |_| bail!("offline"));
        let first = w.release.as_ref().unwrap().thread().id();
        w.check_app_if_due(start + DAY, |_| panic!("duplicate"));
        assert_eq!(w.release.as_ref().unwrap().thread().id(), first);
        finish_check(&mut w);
        assert!(w.s.error && w.s.message == "网络需要处理");
        assert_eq!(w.s.app_update, AppUpdate::Idle);
        assert!(w.next_app_check >= start + CHECK_RETRY);
        w.check_app_if_due(start + SECOND, |_| panic!("too early"));
        assert!(w.release.is_none());
        w.check_app_if_due(w.next_app_check, |port| {
            assert_eq!(port, None);
            Ok(Some("1.2.3".into()))
        });
        finish_check(&mut w);
        assert!(w.next_app_check >= start + DAY);
        assert!(w.s.error && w.s.message == "网络需要处理");
        assert!(rx.try_iter().all(|e| matches!(e, Event::State(_))));
        assert!(!w.request(0, Action::CheckApp));
        assert_eq!(w.s.app_update, AppUpdate::Available("1.2.3".into()));
        assert!(w.install_app("1.2.2".into()).is_err());
        w.s.admin = true;
        assert!(w.install_app("1.2.3".into()).is_err());
        assert!(w.release.is_none());
        Ok(())
    }

    #[test]
    fn daily_check_refreshes_or_withdraws_an_existing_offer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, _) = mpsc::channel();
        let mut w = Worker::new(
            dir.path().into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            tx,
            Default::default(),
        );
        w.s.app_update = AppUpdate::Available("1.2.3".into());
        w.check_app_if_due(w.next_app_check, |_| Ok(Some("1.2.4".into())));
        w.s.admin = true;
        let denied = w.install_app("1.2.3".into()).unwrap_err();
        assert!(denied.to_string().contains("普通权限"));
        w.s.admin = false;
        finish_check(&mut w);
        assert_eq!(w.s.app_update, AppUpdate::Available("1.2.4".into()));
        assert!(w.install_app("1.2.3".into()).is_err());

        w.check_app_if_due(w.next_app_check, |_| bail!("offline"));
        finish_check(&mut w);
        assert_eq!(w.s.app_update, AppUpdate::Available("1.2.4".into()));
        assert!(!w.s.error);

        w.check_app_if_due(w.next_app_check, |_| Ok(None));
        finish_check(&mut w);
        assert_eq!(w.s.app_update, AppUpdate::Current);
        Ok(())
    }

    #[test]
    fn a_manual_check_reuses_an_automatic_request_and_reports_failure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, _) = mpsc::channel();
        let mut w = Worker::new(
            dir.path().into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            tx,
            Default::default(),
        );
        w.check_app_if_due(Instant::now(), |_| bail!("private transport error"));
        let id = w.release.as_ref().unwrap().thread().id();
        w.check_app()?;
        assert_eq!(w.release.as_ref().unwrap().thread().id(), id);
        assert_eq!(w.s.app_update, AppUpdate::Checking);
        finish_check(&mut w);
        assert_eq!(w.s.app_update, AppUpdate::Failed);
        assert_eq!(w.s.message, "无法检查新版，请稍后重试");
        Ok(())
    }

    #[test]
    fn version_checks_and_failures_leave_rules_and_connections_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _) = mpsc::channel();
        let mut w = Worker::new(
            dir.path().into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            tx,
            Default::default(),
        );
        w.s.update_status = "existing".into();
        w.s.settings.was_running = true;
        for (response, want) in [
            (Ok(Outcome::Checked(None)), AppUpdate::Current),
            (
                Ok(Outcome::Checked(Some("1.0.1".into()))),
                AppUpdate::Available("1.0.1".into()),
            ),
            (Err(anyhow::anyhow!("not-for-ui")), AppUpdate::Failed),
        ] {
            w.s.app_update = AppUpdate::Checking;
            w.release = Some(thread::spawn(move || response));
            assert!(w.check_app().is_err());
            finish_check(&mut w);
            assert_eq!(w.s.app_update, want);
            assert!(!w.s.message.contains("not-for-ui"));
            assert!(w.s.settings.was_running);
            assert_eq!(w.s.update_status, "existing");
        }
    }
}
