//! Application upgrades are independent of the daily rule refresh. Network I/O
//! and verification run off the UI thread and never block connection teardown.
use super::*;
use crate::update;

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
    pub(super) fn start_release(&mut self) -> Result<()> {
        ensure!(self.release.is_none(), "版本检查正在进行");
        let port = self
            .session
            .as_ref()
            .filter(|_| self.s.settings.policy != Policy::Direct)
            .map(|s| s.core.port());
        let version = if let AppUpdate::Available(v) = &self.s.app_update {
            ensure!(
                !self.s.admin,
                "请先停止 TUN，使用普通权限重新打开 Roxi 后更新"
            );
            ensure!(
                !self.s.recovery && !self.s.updating,
                "请先完成网络恢复或规则更新"
            );
            Some(v.clone())
        } else {
            None
        };
        let installing = version.is_some();
        let cancel = self.cancel_release.clone();
        self.release = Some(thread::Builder::new().name("roxi-release".into()).spawn(
            move || match version {
                None => Ok(Outcome::Checked(update::check(port)?)),
                Some(v) => Ok(Outcome::Staged(Box::new(update::prepare(
                    &v, port, &cancel,
                )?))),
            },
        )?);
        self.s.app_update = if installing {
            AppUpdate::Preparing
        } else {
            AppUpdate::Checking
        };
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
            assert!(w.start_release().is_err());
            while w.release.is_some() {
                thread::yield_now();
                assert!(!w.finish_release());
            }
            assert_eq!(w.s.app_update, want);
            assert!(!w.s.message.contains("not-for-ui"));
            assert!(w.s.settings.was_running);
            assert_eq!(w.s.update_status, "existing");
        }
    }
}
