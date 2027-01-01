//! Check spare nodes in an isolated core. Only the worker can apply a
//! validated selection, after reconciling network and user actions.
use super::*;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Failover {
    failures: u8,
    trial: Option<Trial>,
}

struct Trial {
    epoch: u64,
    cancel: Arc<AtomicBool>,
    result: JoinHandle<Option<usize>>,
}

impl Failover {
    pub(super) fn reset(&mut self) {
        self.failures = 0;
        if let Some(trial) = self.trial.take() {
            trial.cancel.store(true, Ordering::Release);
        }
    }

    pub(super) fn observe(&mut self, settings: &Settings, health: NodeHealth) {
        if !settings.auto_switch
            || settings.backups.is_empty()
            || settings.policy == Policy::Direct
            || health != NodeHealth::Failed
        {
            self.reset();
        } else if self.trial.is_none() {
            self.failures = self.failures.saturating_add(1);
        }
    }
}

fn first_available(
    mut settings: Settings,
    cancel: impl Fn() -> bool,
    mut test: impl FnMut(&Settings) -> bool,
) -> Option<usize> {
    for index in 0..settings.backups.len() {
        if cancel() {
            return None;
        }
        settings.select_backup(index).ok()?;
        if test(&settings) {
            return (!cancel()).then_some(index);
        }
        settings.select_backup(index).ok()?;
    }
    None
}

impl Worker {
    pub(super) fn announce_server(&mut self, automatic: bool) {
        let message = if automatic {
            "当前服务器不可用，已自动切换到备用服务器"
        } else {
            "已手动切换服务器"
        };
        self.s.record(message);
        self.info(message);
        self.emit(Event::ServerChanged { automatic });
    }

    pub(super) fn advance_failover(&mut self) {
        if self.pending.is_some()
            || self.probe.is_some()
            || self.ensure_diagnosis_idle().is_err()
            || self.s.node_health != Some(NodeHealth::Failed)
        {
            return;
        }
        if let Some(trial) = &self.failover.trial {
            if !trial.result.is_finished() {
                return;
            }
            let trial = self.failover.trial.take().unwrap();
            let Some(index) = trial.result.join().ok().flatten() else {
                self.s.record("未找到通过认证的备用服务器");
                self.publish();
                return;
            };
            let mut next = self.s.settings.clone();
            if self.flags.epoch.load(Ordering::Acquire) != trial.epoch
                || !next.auto_switch
                || next.policy == Policy::Direct
                || next.select_backup(index).is_err()
                || !platform::same_uplink(&self.network)
            {
                return;
            }
            if self.commit_change(next, trial.epoch, false, true).is_ok() {
                self.announce_server(true);
                self.next_probe = Instant::now();
            } else {
                self.s.record("自动切换服务器失败");
                self.fail("自动切换失败，请检查当前服务器和网络状态");
            }
            self.publish();
        } else if self.failover.failures >= 2 {
            self.failover.failures = 0;
            if !platform::same_uplink(&self.network) {
                return;
            }
            let network = self.network.clone();
            let settings = self.s.settings.clone();
            let dir = self.dir.clone();
            let flags = Arc::clone(&self.flags);
            let epoch = flags.epoch.load(Ordering::Acquire);
            let cancel = Arc::new(AtomicBool::new(false));
            let cancelled = Arc::clone(&cancel);
            let result = thread::spawn(move || {
                let stop = || {
                    cancelled.load(Ordering::Acquire)
                        || flags.epoch.load(Ordering::Acquire) != epoch
                };
                first_available(settings, stop, |candidate| {
                    if !platform::same_uplink(&network) {
                        cancelled.store(true, Ordering::Release);
                        return false;
                    }
                    session::preview_change(&dir, candidate, &stop).is_ok()
                })
            });
            self.failover.trial = Some(Trial {
                epoch,
                cancel,
                result,
            });
            self.s.record("正在验证备用服务器");
            self.publish();
        }
    }
}
