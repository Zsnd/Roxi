//! Rule mode opens one network-scoped observation session. The core sees
//! actual final matches, including connections too short for the UI list.
use super::*;
use crate::platform::{NetworkMonitor, NetworkStamp};
use engine::RouteStep;
use roxi_routing::{Memory, Pair, Target};

#[derive(Default)]
pub(super) struct Learning {
    generation: u64,
    active: bool,
    sequence: u64,
    pending: Option<RouteStep>,
    memory: Vec<Memory>,
    monitor: Option<NetworkMonitor>,
    stamp: Option<NetworkStamp>,
    cache: Option<storage::RouteCache>,
    retry_save: Option<Instant>,
    probe: Option<JoinHandle<Option<Pair>>>,
    next: Option<Instant>,
    errors: u8,
}

impl Learning {
    pub(super) fn published(&self) -> bool {
        self.active && self.sequence > 0
    }

    fn begin(&mut self) {
        self.generation += 1;
        self.active = true;
    }

    fn reset(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Default::default()
        };
    }

    // A missed HTTP reply can hide both a publication and a newly issued probe.
    // Replay the identical request until acknowledged. A probe finishing in the
    // meantime belongs to the next sequence, even if visibility also changed.
    fn request(&mut self, views: bool) -> &RouteStep {
        self.pending.get_or_insert_with(|| {
            let begin = self.sequence == 0;
            let done = self.probe.take_if(|p| p.is_finished());
            let completed = done.is_some();
            let result = done
                .and_then(|p| p.join().ok().flatten())
                .filter(|pair| pair.generation == self.generation);
            RouteStep {
                generation: self.generation,
                sequence: self.sequence,
                begin,
                remembered: if begin {
                    self.memory.clone()
                } else {
                    Vec::new()
                },
                result,
                failed: completed && result.is_none(),
                views,
            }
        })
    }

    fn acknowledge(&mut self, memory: Vec<Memory>) {
        self.memory = memory;
        self.pending = None;
        self.sequence += 1;
        self.errors = 0;
    }

    fn current(&mut self) -> Option<NetworkStamp> {
        self.monitor.get_or_insert_with(NetworkMonitor::new).stamp()
    }

    fn load_cache(&mut self, dir: &Path, network: [u8; 32], server: &Server, wall: i64) {
        let cache = storage::RouteCache::open(dir, network, server, wall);
        self.memory = cache.rows().iter().filter(|m| m.valid()).cloned().collect();
        self.cache = Some(cache);
        self.retry_save = None;
    }

    fn checkpoint(&mut self, dir: &Path, now: Instant, wall: i64) {
        if let Some(cache) = self.cache.as_mut() {
            if self.retry_save.is_some_and(|t| now < t) {
                // Back off disk I/O, not the in-memory withdrawal history.
                cache.defer(&self.memory);
                return;
            }
            self.retry_save = cache
                .checkpoint(dir, self.memory.clone(), wall)
                .is_err()
                .then(|| now + SECOND * 10);
        }
    }

    fn drain(
        &mut self,
        dir: &Path,
        mut revoke: impl FnMut(u64) -> Result<Vec<Target>>,
    ) -> Result<()> {
        // A network event can seal the epoch first, or an acknowledgement
        // can be lost. Only the original generation owns that last receipt.
        let receipt = if self.active {
            let generation = self.generation;
            revoke(generation).or_else(|_| revoke(generation))
        } else {
            Ok(Vec::new())
        };
        if let Some(mut cache) = self.cache.take() {
            // Never let a pending storage retry delay releasing Windows.
            // The cache journals withdrawals if its main file is busy.
            let _ = cache.finish(
                dir,
                &self.memory,
                receipt.as_deref().unwrap_or_default(),
                unix_ms(),
            );
        }
        self.reset();
        receipt.map(drop)
    }
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

impl Worker {
    // A lost reply may mean the change already took effect. Confirm a
    // higher-generation empty publication before claiming it was revoked.
    pub(super) fn clear_learning(&mut self) -> Result<()> {
        self.s.assessments.clear();
        let result = self.learning.drain(&self.dir, |generation| {
            if let Some(session) = self.session.as_mut()
                && session.core.alive()
            {
                return session.core.revoke_choices(generation);
            }
            Ok(Vec::new())
        });
        if result.is_err()
            && let Some(session) = self.session.as_mut()
        {
            // The core cannot confirm cancellation. Do not leave an
            // unverified direct choice on a live local proxy.
            session.core.stop();
            let _ = self.disconnect();
            bail!("无法撤销自适应路线，已停止代理。");
        }
        Ok(())
    }

    fn activate_learning(&mut self, stamp: NetworkStamp) -> Result<()> {
        let core = &self.session.as_ref().context("当前未连接")?.core;
        self.learning.begin();
        let revoke = core.prepare_network_revoke(self.learning.generation);
        // Arm the independent event handler before the first publication.
        // A network switch racing this PUT will always win by generation.
        if self
            .learning
            .monitor
            .as_ref()
            .is_none_or(|m| !m.arm(stamp, revoke))
        {
            self.learning.reset();
            self.learning.next = Some(Instant::now() + SECOND * 5);
            return Ok(());
        }
        self.learning.stamp = Some(stamp);
        let server = self.s.settings.server.as_ref().context("缺少服务器配置")?;
        self.learning
            .load_cache(&self.dir, stamp.scope, server, unix_ms());
        Ok(())
    }

    pub(super) fn tick_learning(&mut self, now: Instant) {
        if self.session.is_none() {
            return;
        }
        if self.settling || !eligible(&self.s, &self.network) {
            if self.learning.active || self.learning.monitor.is_some() {
                if let Err(e) = self.clear_learning() {
                    self.fail(e.to_string())
                }
                self.publish();
            }
            return;
        }
        if self.learning.next.is_some_and(|t| now < t) {
            return;
        }
        self.learning.next = Some(now + SECOND);
        if let Err(err) = self.step_learning(now) {
            // A failed PUT may already have reached the core. Revoke even
            // an apparently empty session, then retry only after a pause.
            if let Err(revoke) = self.clear_learning() {
                self.fail(revoke.to_string());
            } else {
                self.fail(err.to_string());
            }
            self.learning.next = Some(now + SECOND * 15);
            self.publish();
        }
    }

    fn step_learning(&mut self, now: Instant) -> Result<()> {
        let stamp = self.learning.current();
        if self.learning.active && (stamp.is_none() || stamp != self.learning.stamp) {
            self.clear_learning()?;
            self.publish();
            return Ok(());
        }
        let Some(stamp) = stamp else {
            // Retry with a fresh subscription if registration failed or the
            // previous network session was still being torn down.
            self.learning.monitor = None;
            self.learning.next = Some(now + SECOND * 5);
            return Ok(());
        };
        if !self.learning.active {
            if self.network != platform::network_id() {
                return Ok(());
            }
            self.activate_learning(stamp)?;
            if !self.learning.active {
                return Ok(());
            }
        }
        let core = &self.session.as_ref().context("当前未连接")?.core;
        let views = !self.flags.hidden.load(Ordering::Acquire);
        let update = match core.route_step(self.learning.request(views)) {
            Ok(Some(update)) => update,
            Ok(None) => {
                self.clear_learning()?;
                self.publish();
                return Ok(());
            }
            Err(_) => {
                self.learning.errors += 1;
                ensure!(
                    self.learning.errors < 3,
                    "自适应分流暂不可用，已恢复默认出口"
                );
                return Ok(());
            }
        };
        // Record withdrawals even on a failed PUT. RouteCache::finish only keeps
        // previously acknowledged entries and never commits a new grant.
        self.learning.acknowledge(update.memory);
        ensure!(
            self.learning.probe.is_none() || update.probe.is_none(),
            "分流探测重复"
        );
        // A network change can land while the POST is running. Recheck before
        // granting anything, then again after the PUT before persisting it.
        let current = || {
            self.learning
                .monitor
                .as_ref()
                .is_some_and(|m| m.same_epoch(stamp))
        };
        if !current() {
            self.clear_learning()?;
            self.publish();
            return Ok(());
        }
        if let Some(publication) = &update.publish {
            core.publish_choices(publication)
                .context("自适应分流更新失败，已恢复默认出口")?;
            if !current() {
                self.clear_learning()?;
                self.publish();
                return Ok(());
            }
        }
        self.learning.checkpoint(&self.dir, now, unix_ms());
        if let Some(probe) = update.probe {
            self.learning.probe = Some(thread::spawn(core.prepare_route_test(&probe)));
        }
        // Hidden windows have no live view. Drop the previous snapshot once
        // so record_stats can skip idle repaints until the next visible step.
        let rows = update.views.filter(|_| views).unwrap_or_default();
        if update.publish.is_some() || rows != self.s.assessments {
            self.s.assessments = rows;
            self.publish();
        }
        Ok(())
    }
}

fn eligible(s: &Snapshot, network: &str) -> bool {
    s.settings.adaptive
        && s.settings.policy == Policy::Rule
        && s.settings.server.is_some()
        && !s.pending_rules()
        && !s.node_unhealthy()
        && !network.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Model the original decision engine returning a withdrawal immediately
    // before shutdown. The production worker only sees the response memory.
    fn observe_reference_failure(learning: &mut Learning, report: roxi_routing::Report) {
        let mut oracle = roxi_routing::Lab::default();
        oracle.begin();
        let start = learning.request(true);
        assert!(start.begin);
        assert_eq!(start.generation, oracle.generation);
        oracle.restore(start.remembered.clone(), 100);
        learning.acknowledge(oracle.memories().to_vec());
        assert!(!learning.request(true).begin);
        oracle.observe(report, Instant::now(), 200);
        learning.acknowledge(oracle.memories().to_vec());
    }

    #[test]
    fn step_retry_keeps_the_exact_request_until_acknowledged() -> Result<()> {
        let mut learning = Learning::default();
        learning.begin();
        let begin = serde_json::to_value(learning.request(false))?;
        assert_eq!(begin["sequence"], 0);
        assert_eq!(begin["begin"], true);
        assert_eq!(begin["views"], false);
        assert_eq!(serde_json::to_value(learning.request(true))?, begin);
        assert!(!learning.published());
        learning.acknowledge(Vec::new());
        assert!(learning.published());

        // A probe can finish while the previous request is in flight.
        let (send, receive) = mpsc::channel();
        learning.probe = Some(thread::spawn(move || receive.recv().ok()));
        let waiting = serde_json::to_value(learning.request(true))?;
        assert_eq!(waiting["sequence"], 1);
        assert!(waiting.get("result").is_none() && waiting["failed"] == false);
        let pair = serde_json::json!({"generation":1, "direct":{"status":"ok","elapsedMs":50},
            "hy2":{"status":"ok","elapsedMs":100}});
        send.send(serde_json::from_value(pair.clone())?)?;
        wait_for_probe(&learning);
        assert_eq!(serde_json::to_value(learning.request(false))?, waiting);
        learning.acknowledge(Vec::new());
        let completed = serde_json::to_value(learning.request(false))?;
        assert_eq!(completed["sequence"], 2);
        assert_eq!(completed["result"], pair);
        assert_eq!(serde_json::to_value(learning.request(true))?, completed);
        learning.acknowledge(Vec::new());
        assert!(learning.request(true).result.is_none());

        learning.reset();
        learning.begin();
        let next = learning.request(true);
        assert_eq!((next.generation, next.sequence), (3, 0));
        assert!(next.begin && next.result.is_none() && !next.failed);
        Ok(())
    }

    #[test]
    fn transport_failure_is_reported_once_and_never_as_a_measurement() {
        let mut learning = Learning::default();
        learning.begin();
        learning.request(true);
        learning.acknowledge(Vec::new());
        learning.probe = Some(thread::spawn(|| None));
        wait_for_probe(&learning);
        let failed = learning.request(true);
        assert!(failed.failed && failed.result.is_none());
        assert!(learning.request(false).failed);
        learning.acknowledge(Vec::new());
        assert!(!learning.request(false).failed);
    }

    fn wait_for_probe(learning: &Learning) {
        let deadline = Instant::now() + SECOND * 5;
        while !learning.probe.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline, "probe did not finish");
            thread::yield_now();
        }
    }

    #[test]
    fn activation_restores_only_valid_seeds_and_clearing_a_session_keeps_them() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, _rx) = mpsc::channel();
        let mut w = Worker::new(
            dir.path().into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            tx,
            Default::default(),
        );
        let server = Server::default();
        let valid = roxi_routing::Memory {
            host: "cdn.example.org".into(),
            process: "browser.exe".into(),
            family: "unknown".into(),
            pin: "8.8.8.8".into(),
            expires_ms: 0,
        };
        let invalid = roxi_routing::Memory {
            pin: "127.0.0.1".into(),
            host: "stale.example.org".into(),
            ..valid.clone()
        };
        let mut original = storage::RouteCache::open(dir.path(), [7; 32], &server, 100);
        original.checkpoint(dir.path(), vec![valid.clone(), invalid], 100)?;
        let start = Instant::now();
        w.learning.begin();
        w.learning.load_cache(dir.path(), [7; 32], &server, 200);
        assert_eq!(w.learning.memory.as_slice(), std::slice::from_ref(&valid));
        w.learning.checkpoint(dir.path(), start, 210);
        w.clear_learning()?;
        assert!(w.learning.memory.as_slice().is_empty());
        let saved = storage::RouteCache::open(dir.path(), [7; 32], &server, 300);
        assert_eq!(saved.rows(), &[valid]);
        w.learning.begin();
        w.learning.load_cache(dir.path(), [3; 32], &server, 300);
        assert!(w.learning.memory.as_slice().is_empty());
        Ok(())
    }

    #[test]
    fn failed_direct_is_forgotten_even_if_the_session_ends_before_the_next_save() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, _) = mpsc::channel();
        let mut w = Worker::new(
            dir.path().into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            tx,
            Default::default(),
        );
        let node = Server::default();
        let bad = roxi_routing::Memory {
            host: "rare.example.org".into(),
            process: "browser.exe".into(),
            pin: "8.8.8.8".into(),
            family: "unknown".into(),
            expires_ms: 0,
        };
        let healthy = roxi_routing::Memory {
            host: "good.example.org".into(),
            ..bad.clone()
        };
        storage::RouteCache::open(dir.path(), [2; 32], &node, 50).checkpoint(
            dir.path(),
            vec![bad.clone(), healthy.clone()],
            50,
        )?;
        w.learning.begin();
        w.learning.load_cache(dir.path(), [2; 32], &node, 100);
        w.learning.retry_save = Some(Instant::now() + Duration::from_secs(10));
        let report = serde_json::from_value(serde_json::json!({
            "generation":w.learning.generation, "samples":[],
            "states":[{"slot":5,"trialId":1,"host":bad.host,"process":bad.process,
                "mode":"observe","remaining":0,"failed":true}]
        }))?;
        observe_reference_failure(&mut w.learning, report);
        // Simulate a lost controller acknowledgement, followed by teardown.
        w.clear_learning()?;
        let reopened = storage::RouteCache::open(dir.path(), [2; 32], &node, 300);
        assert_eq!(reopened.rows(), &[healthy]);
        Ok(())
    }

    #[test]
    fn retry_delay_does_not_hide_transient_replacement_from_late_read() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir()?;
        let dir = d.path();
        let node = Server::default();
        let mut preference = roxi_routing::Memory {
            host: "rare.example.org".into(),
            process: "browser.exe".into(),
            pin: "8.8.8.8".into(),
            family: "unknown".into(),
            expires_ms: 0,
        };
        storage::RouteCache::open(dir, [1; 32], &node, 100).checkpoint(
            dir,
            vec![preference.clone()],
            100,
        )?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join("adaptive-v1.dpapi"))?;
        let mut learning = Learning::default();
        learning.begin();
        learning.load_cache(dir, [1; 32], &node, 101);
        let start = Instant::now();
        learning.checkpoint(dir, start, 101);
        preference.pin = "9.9.9.9".into();
        learning.acknowledge(vec![preference]);
        learning.checkpoint(dir, start + SECOND, 102);
        learning.acknowledge(vec![]);
        learning.checkpoint(dir, start + SECOND * 2, 103);
        drop(lock);
        learning.checkpoint(dir, start + SECOND * 11, 104);
        assert!(
            storage::RouteCache::open(dir, [1; 32], &node, 300)
                .rows()
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn drain_retires_unpolled_failures_only_for_original_application_and_network() -> Result<()> {
        for lose_reply in [true, false] {
            let d = tempfile::tempdir()?;
            let dir = d.path();
            let node = Server::default();
            let bad = roxi_routing::Memory {
                host: "rare.example.org".into(),
                process: "browser.exe".into(),
                pin: "8.8.8.8".into(),
                family: "unknown".into(),
                expires_ms: 0,
            };
            let good = roxi_routing::Memory {
                process: "other.exe".into(),
                ..bad.clone()
            };
            storage::RouteCache::open(dir, [1; 32], &node, 100).checkpoint(
                dir,
                vec![bad.clone(), good.clone()],
                100,
            )?;
            storage::RouteCache::open(dir, [2; 32], &node, 100).checkpoint(
                dir,
                vec![bad.clone()],
                100,
            )?;
            let mut learning = Learning::default();
            learning.begin();
            learning.load_cache(dir, [1; 32], &node, 101);
            let generation = learning.generation;
            let mut drop_reply = lose_reply;
            // The core marks a failure between the last poll and shutdown.
            // Its acknowledgement is readable only for that exact generation.
            learning.drain(dir, |requested| {
                ensure!(requested == generation, "撤销了错误的会话代次");
                if std::mem::take(&mut drop_reply) {
                    bail!("模拟应用成功后应答丢失");
                }
                Ok(vec![Target {
                    host: bad.host.clone(),
                    process: bad.process.clone(),
                }])
            })?;
            assert!(!learning.active);
            assert_eq!(
                storage::RouteCache::open(dir, [1; 32], &node, 300).rows(),
                &[good]
            );
            assert_eq!(
                storage::RouteCache::open(dir, [2; 32], &node, 300).rows(),
                &[bad]
            );
        }
        Ok(())
    }

    #[test]
    fn locked_cache_cannot_resurrect_a_failure_after_early_exit() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir()?;
        let dir = d.path();
        let node = Server::default();
        let bad = roxi_routing::Memory {
            host: "rare.example.org".into(),
            process: "browser.exe".into(),
            pin: "8.8.8.8".into(),
            family: "unknown".into(),
            expires_ms: 0,
        };
        let good = roxi_routing::Memory {
            host: "other.example.org".into(),
            ..bad.clone()
        };
        storage::RouteCache::open(dir, [1; 32], &node, 100).checkpoint(
            dir,
            vec![bad.clone(), good.clone()],
            100,
        )?;
        let mut w = Worker::new(
            dir.into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            mpsc::channel().0,
            Default::default(),
        );
        w.learning.begin();
        w.learning.load_cache(dir, [1; 32], &node, 101);
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.join("adaptive-v1.dpapi"))?;
        let report = serde_json::from_value(serde_json::json!({
            "generation":w.learning.generation, "samples":[],
            "states":[{"slot":5,"trialId":1,"host":bad.host,"process":bad.process,
                "mode":"observe","remaining":0,"failed":true}]
        }))?;
        observe_reference_failure(&mut w.learning, report);
        w.learning.checkpoint(dir, Instant::now(), 200);
        w.clear_learning()?;
        drop(w);
        let restored = storage::RouteCache::open(dir, [1; 32], &node, 300);
        assert_eq!(restored.rows(), std::slice::from_ref(&good));
        drop(lock);
        let restored = storage::RouteCache::open(dir, [1; 32], &node, 400);
        assert_eq!(restored.rows(), &[good]);
        Ok(())
    }

    #[test]
    fn locked_cache_cannot_prevent_opt_out_or_revive_old_choices() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("adaptive-v1.dpapi");
        std::fs::write(&path, b"old cache")?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)?;
        let (tx, _rx) = mpsc::channel();
        let mut w = Worker::new(
            dir.path().into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            tx,
            Default::default(),
        );
        let enabled = w.s.settings.clone();
        let disabled = Settings {
            adaptive: false,
            ..enabled.clone()
        };
        // A purge error must be surfaced, but the opt-out must be effective.
        assert!(w.change(disabled, 0, false).is_err());
        assert!(!w.s.settings.adaptive && !storage::load(dir.path())?.adaptive);
        assert!(w.change(enabled.clone(), 0, false).is_err());
        assert!(!w.s.settings.adaptive);
        drop(lock);
        w.change(enabled, 0, false)?;
        assert!(w.s.settings.adaptive && !path.exists());
        Ok(())
    }

    #[test]
    fn only_explicit_disable_forgets_remembered_routes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("adaptive-v1.dpapi");
        std::fs::write(&path, b"unreadable old cache")?;
        let (tx, _rx) = mpsc::channel();
        let mut w = Worker::new(
            dir.path().into(),
            Snapshot::default(),
            cpui::Waker::new(|| {}),
            tx,
            Default::default(),
        );
        w.clear_learning()?;
        let mut next = w.s.settings.clone();
        next.policy = Policy::Direct;
        w.change(next.clone(), 0, false)?;
        assert!(path.is_file());
        next.adaptive = false;
        w.change(next, 0, false)?;
        assert!(!path.exists());
        assert!(!storage::load(dir.path())?.adaptive);
        Ok(())
    }

    #[test]
    fn rule_mode_auto_starts_only_when_healthy() {
        let mut s = Snapshot::default();
        s.settings.server = Some(Server::default());
        assert!(eligible(&s, "net"));
        assert!(!eligible(&s, ""));
        for policy in [Policy::Direct, Policy::Global] {
            s.settings.policy = policy;
            assert!(!eligible(&s, "net"));
        }
        s.settings.policy = Policy::Rule;
        s.settings.adaptive = false;
        assert!(!eligible(&s, "net"));
        s.settings.adaptive = true;
        s.node_health = Some(NodeHealth::Failed);
        assert!(!eligible(&s, "net"));
        s.node_health = None;
        s.active_rules = Some("previous".into());
        assert!(!eligible(&s, "net"));
        s.rules_version = "previous".into();
        assert!(eligible(&s, "net"));
    }
}
