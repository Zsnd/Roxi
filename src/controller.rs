use crate::{
    engine,
    model::*,
    platform,
    session::{self, Session},
    storage,
    traffic::{Stats, Tracker},
};
use anyhow::{Context, Result, bail, ensure};
mod edits;
mod failover;
mod learning;
mod release;
use edits::Request;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};
const DAY: Duration = Duration::from_secs(86400);
const SECOND: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(350);
const TRAFFIC_SAVE_INTERVAL: Duration = Duration::from_secs(10);
const TRAFFIC_SAVE_ERROR: &str = "累计流量保存失败，将自动重试";
const RETRY_RULES: Duration = Duration::from_secs(15 * 60);
const RELEASE_GRACE: Duration = Duration::from_secs(5 * 60);

// The upstream job starts at 22:30 UTC. Wait five minutes, then look for
// a published meta commit from this cycle. Sleeping through a window is OK.
fn rule_check_due(
    now: SystemTime,
    published: Option<SystemTime>,
    checked: Option<SystemTime>,
) -> SystemTime {
    let utc = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let offset = 22 * 3600 + 35 * 60;
    let elapsed = (utc.as_secs() + DAY.as_secs() - offset) % DAY.as_secs();
    let window = now - Duration::new(elapsed, utc.subsec_nanos());
    let next = window + DAY;
    if published.is_some_and(|t| t >= window - RELEASE_GRACE && t <= now) {
        return next;
    }
    match checked {
        Some(t) if t >= window && t <= now => (t + RETRY_RULES).clamp(now, next),
        _ => now,
    }
}
#[derive(Clone, Copy)]
pub enum Interruption {
    Core,
    Capture(Capture),
    Safety,
}

pub enum Event {
    State(Box<Snapshot>),
    Interrupted(Interruption),
    ServerChanged { automatic: bool },
    Show,
    Exit,
}

#[derive(Default)]
struct Signals {
    stopping: AtomicBool,
    epoch: AtomicU64,
    hidden: AtomicBool,
}
pub struct Service {
    requests: Sender<(u64, Request)>,
    pub events: Receiver<Event>,
    flags: Arc<Signals>,
    worker: Option<JoinHandle<()>>,
}
impl Service {
    pub fn spawn(dir: PathBuf, initial: Snapshot, waker: cpui::Waker, allow_updates: bool) -> Self {
        let (requests, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let flags = Arc::new(Signals::default());
        let signals = flags.clone();
        let worker = thread::spawn(move || {
            let mut worker = Worker::new(dir, initial, waker, tx, signals);
            worker.run(rx, allow_updates);
        });
        Self {
            requests,
            events,
            flags,
            worker: Some(worker),
        }
    }
    pub fn dispatch(&self, state: &mut Snapshot, action: Action) {
        // The worker may still be waiting for the handshake. Both UI entry
        // points must acknowledge cancellation before its next snapshot.
        if matches!(action, Action::Disconnect) && state.connecting {
            if state.cancelling {
                return;
            }
            state.cancelling = true;
        }
        if matches!(action, Action::Save(_) | Action::SaveAndConnect(_)) {
            let _ = self.requests.send((
                self.flags.epoch.load(Ordering::Acquire),
                Request::edit(action, &state.settings),
            ));
        } else {
            self.send(action);
        }
    }
    pub fn send(&self, action: Action) {
        if matches!(action, Action::Disconnect | Action::Quit | Action::Cancel) {
            self.flags.epoch.fetch_add(1, Ordering::AcqRel);
        }
        let _ = self
            .requests
            .send((self.flags.epoch.load(Ordering::Acquire), action.into()));
    }
    pub fn visibility(&self, hidden: bool) {
        self.flags.hidden.store(hidden, Ordering::Release);
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.flags.stopping.store(true, Ordering::Release);
        self.send(Action::Quit);
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}

pub fn initial(dir: &Path) -> Result<Snapshot> {
    let recovery = platform::recovery_pending(dir);
    let (settings, repair_only) = match storage::load(dir) {
        Ok(s) => (s, false),
        Err(_) => (Settings::default(), true),
    };
    let totals = storage::load_traffic(dir);
    let traffic_read_only = totals.is_err();
    let (cumulative, mut monthly) = totals.unwrap_or_default();
    monthly.roll(crate::traffic::calendar_month());
    Ok(Snapshot {
        settings,
        cumulative,
        monthly,
        traffic_read_only,
        repair_only,
        recovery,
        error: recovery || traffic_read_only || repair_only,
        admin: platform::is_admin(),
        message: if repair_only && !recovery {
            "配置无法读取，已保留原文件。请从备份恢复。".into()
        } else if repair_only {
            "配置无法读取，请先修复网络。为保护原文件，当前仅允许恢复操作。".into()
        } else if recovery {
            "上次退出时未完成清理，请先检查并恢复网络。".into()
        } else if traffic_read_only {
            "累计流量无法读取，已保留原文件。本次仅显示会话流量。".into()
        } else {
            String::new()
        },
        rules_version: engine::rules_version(dir),
        update_status: last_success(dir),
        ..Default::default()
    })
}
fn last_success(dir: &Path) -> String {
    match engine::last_update(dir).and_then(|t| t.elapsed().ok()) {
        None => "当前使用随包规则".into(),
        Some(age) if age.as_secs() < 60 => "刚刚检查成功".into(),
        Some(age) if age.as_secs() < 3600 => format!("{} 分钟前检查成功", age.as_secs() / 60),
        Some(age) => format!("{} 小时前检查成功", age.as_secs() / 3600),
    }
}
fn ping_label(result: platform::PingResult) -> String {
    use platform::PingResult::*;
    let detail = match result {
        Measured {
            median_ms,
            received,
            ipv6,
        } => {
            let family = if ipv6 { "IPv6" } else { "IPv4" };
            let time = if median_ms == 0 {
                "<1".into()
            } else {
                median_ms.to_string()
            };
            format!("{time} ms  ·  {family}  {received}/3")
        }
        NoReply => "未响应".into(),
        Unavailable => "无法测量".into(),
    };
    format!("节点 Ping  {detail}  ·  {}", clock())
}
fn exit_label(result: Result<u16, engine::ExitTestError>) -> String {
    let detail = match result {
        Ok(ms) => format!("{ms} ms"),
        Err(engine::ExitTestError::Timeout) => "超时".into(),
        Err(engine::ExitTestError::Failed) => "未通过".into(),
    };
    format!("出口请求  {detail}  ·  Google  ·  {}", clock())
}
fn clock() -> String {
    let mut local = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: Windows writes a single SYSTEMTIME to this local value.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut local) };
    format!(
        "{:02}:{:02}:{:02}",
        local.wHour, local.wMinute, local.wSecond
    )
}
struct Worker {
    next_app_check: Instant,
    release: Option<JoinHandle<Result<release::Outcome>>>,
    cancel_release: Arc<AtomicBool>,
    learning: learning::Learning,
    dir: PathBuf,
    s: Snapshot,
    session: Option<Session>,
    pending: Option<Action>,
    waker: cpui::Waker,
    events: Sender<Event>,
    flags: Arc<Signals>,
    tracker: Tracker,
    traffic_dirty: bool,
    rows_changed: bool,
    settling: bool,
    next_traffic_save: Instant,
    next_stats: Instant,
    last_sample: Instant,
    last_tick: SystemTime,
    network: String,
    next_network: Instant,
    next_probe: Instant,
    retries: u8,
    failover: failover::Failover,
    next_update: SystemTime,
    update: Option<JoinHandle<Result<String>>>,
    manual_update: bool,
    probe: Option<JoinHandle<NodeHealth>>,
    ping: Option<JoinHandle<String>>,
    exit_test: Option<JoinHandle<Result<u16, engine::ExitTestError>>>,
    diagnosis: Option<JoinHandle<Connectivity>>,
}

impl Worker {
    fn new(
        dir: PathBuf,
        s: Snapshot,
        waker: cpui::Waker,
        events: Sender<Event>,
        flags: Arc<Signals>,
    ) -> Self {
        let now = Instant::now();
        let due = rule_check_due(
            SystemTime::now(),
            engine::last_publication(&dir),
            engine::last_update(&dir),
        );
        Self {
            dir,
            next_app_check: now,
            release: None,
            cancel_release: Default::default(),
            s,
            learning: Default::default(),
            session: None,
            pending: None,
            waker,
            events,
            flags,
            tracker: Tracker::default(),
            traffic_dirty: false,
            rows_changed: false,
            settling: false,
            next_traffic_save: now + TRAFFIC_SAVE_INTERVAL,
            next_stats: now,
            last_sample: now,
            last_tick: SystemTime::now(),
            network: String::new(),
            next_network: now,
            next_probe: now,
            retries: 0,
            failover: Default::default(),
            next_update: due,
            update: None,
            manual_update: false,
            probe: None,
            ping: None,
            exit_test: None,
            diagnosis: None,
        }
    }
    fn emit(&self, event: Event) {
        if self.events.send(event).is_ok() {
            self.waker.wake();
        }
    }
    fn publish(&mut self) {
        if self.s.connected != self.session.is_some() {
            self.s.record(if self.session.is_some() {
                "网络接管已建立"
            } else {
                "网络接管已停止"
            });
            self.s.route_preview = None;
            if self.session.is_none() {
                self.s.ipv4_only = None
            }
        }
        self.s.connected = self.session.is_some();
        self.s.adaptive_active = self.s.connected && self.learning.published();
        self.s.sync_active_rules(
            self.session
                .as_ref()
                .and_then(|session| session.core.active_rules()),
        );
        self.s.testing = self.ping.is_some()
            || self.exit_test.is_some()
            || self.probe.is_some()
            || self.s.diagnosing;
        self.s.recovery = !self.s.connected && platform::recovery_pending(&self.dir);
        self.emit(Event::State(Box::new(self.s.clone())));
    }
    fn info(&mut self, message: impl Into<String>) {
        self.s.message = message.into();
        self.s.error = false;
    }
    fn fail(&mut self, message: impl Into<String>) {
        self.s.message = message.into();
        self.s.last_error = Some(crate::maintenance::classify(&self.s.message));
        self.s.error = true;
    }
    fn poll_interval(&self) -> Duration {
        // Commands wake recv_timeout immediately. Only results produced by
        // background jobs and live traffic need the shorter polling cadence.
        if self.session.is_none()
            && self.release.is_none()
            && self.update.is_none()
            && self.ping.is_none()
            && self.exit_test.is_none()
            && self.probe.is_none()
        {
            SECOND
        } else {
            POLL
        }
    }
    fn run(&mut self, rx: Receiver<(u64, Request)>, allow_updates: bool) {
        loop {
            match rx.recv_timeout(self.poll_interval()) {
                Err(RecvTimeoutError::Disconnected) => break,
                Ok((_, request)) if matches!(request.action, Action::Quit) => {
                    if self.allow_exit() {
                        break;
                    }
                }
                Ok((generation, action)) => {
                    if self.request(generation, action) && self.allow_exit() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.finish_release() {
                break;
            }
            self.tick(allow_updates);
        }
        if let Err(e) = self.disconnect() {
            self.fail(format!("网络清理未完成，重启后可修复。{e}"));
            self.publish();
        }
        self.cancel_preparation();
        self.emit(Event::Exit);
    }
    fn allow_exit(&mut self) -> bool {
        if let Err(e) = self.disconnect() {
            if self.session.is_some() {
                self.fail(format!("撤销接管失败，请重试断开。{e}"));
            } else {
                self.fail(e.to_string());
            }
            self.publish();
            if self.session.is_some() && !self.flags.stopping.load(Ordering::Acquire) {
                self.emit(Event::Show);
                return false;
            }
        }
        true
    }
    fn start_ping(&mut self) {
        if self.ping.is_some() {
            return;
        }
        if let Some(server) = self.s.settings.server.as_ref() {
            let host = server.host.clone();
            self.s.node_ping = "节点 Ping  检测中…".into();
            self.ping = Some(thread::spawn(move || {
                ping_label(platform::node_ping(&host))
            }));
        }
    }

    fn start_exit_test(&mut self) {
        if self.exit_test.is_some() || self.s.settings.policy == Policy::Direct {
            return;
        }
        if let Some(session) = &self.session {
            self.s.exit_delay = "出口请求  检测中…  ·  Google".into();
            self.exit_test = Some(thread::spawn(session.core.prepare_exit_test()));
        }
    }

    fn can_start_probe(&self) -> bool {
        // A discarded diagnosis still guards DNS reloads while its requests
        // drain, but its HY2 stage finished before those requests started.
        self.probe.is_none() && !self.s.diagnosing
    }

    fn probe_live(&mut self) -> Result<()> {
        if self.can_start_probe() {
            let core = &self.session.as_ref().context("当前未连接")?.core;
            let probe = core.prepare_health_check()?;
            self.probe = Some(thread::spawn(probe));
            self.start_ping();
            self.publish();
        }
        Ok(())
    }

    fn network_changed(&mut self, now: Instant, net: String) {
        self.s.record("网络变化，重新检查连接");
        if let Err(e) = self.clear_learning() {
            self.fail(e.to_string());
        }
        self.network = net;
        self.retries = 0;
        self.next_probe = now;
        self.clear_probes();
        self.settling = self.s.settings.policy != Policy::Direct;
        self.publish();
    }

    fn finish_probe(&mut self, now: Instant, health: NodeHealth) {
        if self.s.settings.policy == Policy::Direct {
            return;
        }
        match health {
            NodeHealth::Reconnected(_) => self.s.record("HY2 原连接失效，已自动重连"),
            NodeHealth::CurrentOnly if self.s.node_health != Some(health) => {
                self.s.record("HY2 新建连接失败，保留当前连接");
            }
            NodeHealth::Healthy(_) if self.s.node_health == Some(NodeHealth::CurrentOnly) => {
                self.s.record("HY2 新建连接恢复");
            }
            NodeHealth::Unavailable => self.s.record("无法读取 HY2 检测结果"),
            NodeHealth::Failed => self.s.record("HY2 当前和新建连接均失败"),
            _ if self.s.node_unhealthy() => self.s.record("HY2 认证恢复"),
            _ => {}
        }
        self.s.node_health = Some(health);
        self.failover.observe(&self.s.settings, health);
        let settling = std::mem::take(&mut self.settling);
        // A manual diagnostic can join a scheduled check. Run its DNS and
        // HTTPS stages only once, using the very same health result.
        if self.s.diagnosing
            && let Some(session) = &self.session
        {
            // Do not display a measurement from before a possible handoff.
            self.exit_test = None;
            self.s.exit_delay.clear();
            self.diagnosis = Some(thread::spawn(session.core.prepare_diagnosis(health)));
        } else if health.usable() {
            self.start_exit_test();
        }
        if health.usable() {
            self.retries = 0;
            // A pooled QUIC stream may still open immediately after wake.
            // Confirm again after the network has settled, without dropping
            // established downloads or re-applying system proxy settings.
            self.next_probe = now + SECOND * if settling { 10 } else { 90 };
        } else {
            self.exit_test = None;
            self.s.exit_delay.clear();
            let wait = [4, 12, 30]
                .get(self.retries as usize)
                .copied()
                .unwrap_or(120);
            self.retries = self.retries.saturating_add(1);
            self.next_probe = now + SECOND * wait;
        }
    }

    fn clear_probes(&mut self) {
        // Invalidate the result but keep the handle until the last request
        // finishes. A network event can arrive while the core remains alive.
        self.s.connectivity = None;
        self.s.diagnosing = false;
        self.s.node_health = None;
        self.failover.reset();
        self.settling = false;
        self.probe = None;
        self.ping = None;
        self.s.node_ping.clear();
        self.exit_test = None;
        self.s.exit_delay.clear();
    }

    // Shutdown, reconnect and rollback also release a session. Only explicit
    // user stops and completed starts change what the next launch will do.
    fn remember_running(&mut self, running: bool) -> Result<()> {
        if self.s.settings.was_running == running {
            return Ok(());
        }
        let mut next = self.s.settings.clone();
        next.was_running = running;
        storage::save(&self.dir, &next).context("无法保存代理启停状态")?;
        self.s.settings = next;
        Ok(())
    }

    fn disconnect(&mut self) -> Result<()> {
        let result = self.release_session();
        // A slow or failed history write must never block network recovery.
        self.flush_traffic(Instant::now());
        result
    }

    fn release_session(&mut self) -> Result<()> {
        self.clear_learning()?;
        self.clear_probes();
        // Never delay restoring Windows for a full stats request.
        if let Some(session) = &self.session
            && let Ok(stats) = session.core.final_stats()
        {
            self.observe_traffic(stats);
        }
        if let Some(session) = self.session.as_mut() {
            self.tracker.report(&mut self.s.traffic, Duration::ZERO);
            let result = session.release();
            if result.is_ok() || !session.core.alive() {
                self.session = None;
                self.diagnosis = None;
                self.tracker = Tracker::default();
                self.s.traffic.stop_rates();
                self.s.recent.clear();
            }
            self.info(result?);
        }
        Ok(())
    }
    fn ask(&mut self, action: Action, note: String) {
        let accept = match &action {
            Action::Elevate => "申请权限并重启",
            Action::Resume { .. } if self.s.settings.capture == Capture::Tun && !self.s.admin => {
                "申请权限并重启"
            }
            Action::Repair => "恢复网络",
            Action::Restore(_) => "恢复配置",
            Action::Connect | Action::Resume { .. } if self.s.settings.capture == Capture::Tun => {
                "启用 TUN"
            }
            Action::Save(next) if next.capture == Capture::Tun => "启用 TUN",
            Action::Connect | Action::Resume { .. } | Action::Save(_) => "临时替换",
            _ => unreachable!("only operations that change network ownership need confirmation"),
        };
        self.pending = Some(action);
        self.s.confirmation = Some(Confirmation { accept, note });
        self.emit(Event::Show);
    }
    fn request(&mut self, epoch: u64, request: impl Into<Request>) -> bool {
        let request = request.into();
        if matches!(
            request.action,
            Action::Save(_)
                | Action::SaveAndConnect(_)
                | Action::Restore(_)
                | Action::Disconnect
                | Action::Cancel
                | Action::Confirm
        ) {
            self.failover.reset();
        }
        let action = match request.resolve(&self.s.settings, self.pending.is_some()) {
            Ok(action) => action,
            Err(error) => {
                self.fail(error.to_string());
                self.publish();
                return false;
            }
        };
        let confirmed = matches!(action, Action::Confirm);
        let action = if confirmed {
            let Some(a) = self.pending.take() else {
                return false;
            };
            a
        } else if matches!(action, Action::Cancel)
            && matches!(self.pending, Some(Action::Resume { .. }))
        {
            self.pending = None;
            Action::Disconnect
        } else {
            self.pending = None;
            action
        };
        self.s.confirmation = None;
        self.s.busy = true;
        self.s.connecting = matches!(
            action,
            Action::Connect | Action::Resume { .. } | Action::SaveAndConnect(_)
        );
        self.publish();
        let result = self.apply(action, epoch, confirmed);
        let cancelled = self.s.connecting && self.flags.epoch.load(Ordering::Acquire) != epoch;
        self.s.busy = false;
        self.s.connecting = false;
        let exit = matches!(result, Ok(true));
        if cancelled && !platform::recovery_pending(&self.dir) {
            self.info("已取消连接");
        } else if let Err(e) = result {
            self.fail(e.to_string());
            if self.flags.hidden.load(Ordering::Acquire) {
                self.emit(Event::Show);
            }
        }
        self.publish();
        exit
    }

    fn finish_elevation(
        &mut self,
        resuming: bool,
        result: Result<platform::Elevation>,
    ) -> Result<bool> {
        match result? {
            platform::Elevation::Ready => Ok(true),
            platform::Elevation::Declined if resuming => {
                self.remember_running(false)?;
                self.info("已取消连接");
                Ok(false)
            }
            platform::Elevation::Declined => bail!("未获得管理员权限，原会话未变更。"),
        }
    }

    fn apply(&mut self, action: Action, epoch: u64, confirmed: bool) -> Result<bool> {
        ensure!(
            !self.s.repair_only
                || matches!(
                    action,
                    Action::Repair
                        | Action::Elevate
                        | Action::Cancel
                        | Action::Quit
                        | Action::Restore(_)
                ),
            "已保留无法读取的配置。请修复网络，再检查用户目录下的 settings.dpapi。"
        );
        match action {
            Action::Cancel => self.info(""),
            Action::Confirm => unreachable!(),
            Action::Disconnect => {
                self.info("已取消连接");
                let saved = self.remember_running(false);
                self.disconnect()?;
                saved?;
            }
            Action::SaveAndConnect(value) => {
                ensure!(
                    self.session.is_none() && !self.s.recovery,
                    "请先停止代理并恢复网络"
                );
                let next = value.normalized()?;
                ensure!(next.server.is_some(), "请先添加服务器");
                self.change(next, epoch, false)?;
                return self.apply(Action::Connect, epoch, false);
            }
            Action::Connect | Action::Resume { .. } => {
                if self.session.is_some() || self.flags.epoch.load(Ordering::Acquire) != epoch {
                    return Ok(false);
                }
                let resume = matches!(action, Action::Resume { .. });
                if let Action::Resume { login } = action {
                    if !self.s.should_resume(login) {
                        return Ok(false);
                    }
                    platform::prepare_login(&self.dir, self.s.settings.capture)?;
                    self.s.recovery = false;
                }
                ensure!(
                    !platform::recovery_pending(&self.dir),
                    "请先修复上次会话的网络设置"
                );
                let s = self.s.settings.clone();
                ensure!(s.server.is_some(), "请先保存服务器");
                if s.capture == Capture::Tun && !self.s.admin {
                    if let Action::Resume { login } = action {
                        if confirmed {
                            return self
                                .finish_elevation(true, platform::launch_admin(Some(login)));
                        }
                        self.ask(action, "上次使用了 TUN。授权重启后将继续启动代理。".into());
                        return Ok(false);
                    }
                    self.ask(
                        Action::Elevate,
                        "TUN 需要管理员权限。授权重启后，请在首页点击启动。".into(),
                    );
                    return Ok(false);
                }
                if !confirmed && let Some(note) = self.capture_warning(s.capture, resume)? {
                    self.ask(action, note);
                    return Ok(false);
                }
                self.clear_probes();
                if s.policy != Policy::Direct {
                    self.start_ping();
                    self.publish();
                }
                let cancel = || self.flags.epoch.load(Ordering::Acquire) != epoch;
                ensure!(!cancel(), "已取消连接");
                let mut trial = session::trial(&self.dir, &s, &cancel);
                // Wi-Fi may still be coming online at sign-in. Retry only the
                // preflight, never the actual takeover or a confirmed override.
                if matches!(action, Action::Resume { login: true })
                    && !confirmed
                    && s.policy != Policy::Direct
                {
                    for delay in [2, 5] {
                        if trial.is_ok() {
                            break;
                        }
                        for _ in 0..delay * 10 {
                            ensure!(!cancel(), "已取消连接");
                            thread::sleep(Duration::from_millis(100));
                        }
                        ensure!(!cancel(), "已取消连接");
                        trial = session::trial(&self.dir, &s, &cancel);
                    }
                }
                let candidate = trial?;
                ensure!(!cancel(), "已取消连接");
                let active = Session::activate(
                    &self.dir,
                    &s,
                    candidate,
                    platform::ProxyAccess::Start(confirmed),
                    cancel,
                )?;
                self.session = Some(active);
                self.reset_stats();
                self.start_exit_test();
                self.info("");
                self.remember_running(true)?;
            }
            Action::MeasureLatency => {
                ensure!(self.s.settings.server.is_some(), "请先保存服务器");
                if self.session.is_none() || self.s.settings.policy == Policy::Direct {
                    self.start_ping();
                } else {
                    self.probe_live()?;
                }
            }
            Action::Diagnose => {
                ensure!(
                    self.s.settings.policy != Policy::Direct,
                    "全部直连模式下不测试代理"
                );
                ensure!(self.session.is_some(), "请先连接代理");
                if self.diagnosis.is_none() {
                    self.probe_live()?;
                    self.s.diagnosing = true;
                    self.s.connectivity = None;
                } else if !self.s.diagnosing {
                    bail!("上一次检测正在结束，请稍后重试");
                }
            }
            Action::Save(value) => {
                let next = value.normalized()?;
                let switching = self.session.is_some() && self.s.settings.capture != next.capture;
                if switching
                    && !confirmed
                    && let Some(note) = self.capture_warning(next.capture, false)?
                {
                    self.ask(Action::Save(next), note);
                    return Ok(false);
                }
                let selected = next.selects_backup_from(&self.s.settings);
                self.change(next, epoch, confirmed)?;
                self.s.rules_save_id = self.s.rules_save_id.wrapping_add(1);
                if selected {
                    self.announce_server(false);
                } else {
                    self.info("");
                }
            }
            Action::Repair => {
                ensure!(self.session.is_none(), "请先断开当前会话");
                if !confirmed && platform::recovery_pending(&self.dir) {
                    self.ask(
                        Action::Repair,
                        "检查上次会话，只撤销仍属于 Roxi 的网络改动。".into(),
                    );
                } else {
                    let result = platform::recover(&self.dir);
                    self.s.last_repair = Some(result.is_ok());
                    self.info(result?);
                }
            }
            Action::Elevate => {
                if !confirmed {
                    self.ask(
                        Action::Elevate,
                        "将请求 Windows 管理员权限。授权后会断开并重启 Roxi，请先保存编辑。".into(),
                    );
                } else {
                    return self.finish_elevation(false, platform::launch_admin(None));
                }
            }
            Action::PreviewRoute(host) => {
                self.s.route_preview = None;
                ensure!(
                    self.s.settings.policy == Policy::Rule,
                    "请先切换到按规则模式"
                );
                let core = &self.session.as_ref().context("请先连接以加载规则")?.core;
                let input = Rule {
                    value: host.clone(),
                    ..Default::default()
                }
                .normalized()?;
                ensure!(input.kind == RuleKind::Domain, "只支持精确域名");
                let result = core
                    .preview_route(&input.value)
                    .context("无法预演，请检查域名和内核版本")?;
                self.s.route_preview = Some((host, result));
            }
            Action::Clear => {
                if let Some(session) = &self.session {
                    let stats = session
                        .core
                        .stats()
                        .context("暂时无法清空连接记录，请重试")?;
                    self.observe_traffic(stats);
                }
                self.s.recent.clear();
            }
            Action::Update => self.start_update(true),
            Action::CheckApp => self.check_app()?,
            Action::UpdateApp(version) => self.install_app(version)?,
            Action::Restore(next) => {
                ensure!(
                    self.session.is_none() && !platform::recovery_pending(&self.dir),
                    "请先停止代理并完成网络恢复"
                );
                ensure!(!self.s.app_update.busy(), "请等待版本检查或更新完成");
                if !confirmed {
                    self.ask(
                        Action::Restore(next),
                        if self.s.repair_only {
                            "保留损坏的原文件，用备份恢复配置？流量和开机启动项保持不变。"
                        } else {
                            "用备份替换服务器、分流规则和代理设置？流量统计与开机启动保持不变。"
                        }
                        .into(),
                    );
                } else {
                    let mut next = next.normalized()?;
                    let mut cleanup_failed = false;
                    if self.s.repair_only {
                        next.autostart = platform::autostart_registered()?;
                        next.was_running = false;
                        storage::restore_damaged(&self.dir, &next)?;
                        self.s.settings = next;
                        self.s.repair_only = false;
                        cleanup_failed =
                            !self.s.settings.adaptive && storage::forget_routes(&self.dir).is_err();
                    } else {
                        next.autostart = self.s.settings.autostart;
                        next.was_running = self.s.settings.was_running;
                        let disabling = self.s.settings.adaptive && !next.adaptive;
                        if let Err(e) = self.change(next, epoch, true) {
                            // change() commits the new settings before clearing
                            // disabled adaptive data. Do not leave stale forms.
                            if disabling && !self.s.settings.adaptive {
                                cleanup_failed = true;
                            } else {
                                return Err(e);
                            }
                        }
                    }
                    self.s.rules_save_id = self.s.rules_save_id.wrapping_add(1);
                    self.s.restored_id = self.s.restored_id.wrapping_add(1);
                    if cleanup_failed {
                        self.fail("配置已恢复，旧自适应记录未能清除");
                    } else {
                        self.info("配置已恢复");
                    }
                }
            }
            Action::Quit => return Ok(true),
        }
        Ok(false)
    }

    fn capture_warning(&self, capture: Capture, resume: bool) -> Result<Option<String>> {
        match capture {
            Capture::Tun => {
                ensure!(
                    self.s.admin,
                    "TUN 需要管理员权限，请先停止系统代理，再在首页选择 TUN"
                );
                let mut note = platform::tun_preflight(&self.dir)?;
                if !note.is_empty() {
                    note.push('\n');
                }
                if self.session.is_some() {
                    if platform::previous_proxy(&self.dir)?.active() {
                        note.push_str("切换后会恢复原 Windows 代理或脚本，可能影响分流。\n");
                    }
                } else if platform::proxy_conflict()? {
                    note.push_str("现有 Windows 代理或脚本仍将生效，可能影响分流。\n");
                }
                if resume && note.is_empty() {
                    return Ok(None);
                }
                note.push_str("将启用 Roxi 虚拟网卡，调整路由与 DNS。可能影响当前 VPN 与已有连接，断开后恢复。");
                Ok(Some(note))
            }
            Capture::System if platform::proxy_conflict()? => Ok(Some(
                "已有系统代理或自动配置脚本。是否临时改用 Roxi？断开后将恢复原有设置。".into(),
            )),
            Capture::System => Ok(None),
        }
    }

    fn reset_stats(&mut self) {
        let now = Instant::now();
        self.s.node_health = None;
        self.last_sample = now;
        self.next_stats = now;
        // A trial core may have started on a different uplink. Reconcile
        // the address family with the very snapshot used as our baseline.
        let (network, ipv4_only) = platform::network_state();
        self.network = network;
        self.s.ipv4_only = self
            .session
            .as_mut()
            .and_then(|session| session.core.sync_direct_stack(ipv4_only));
        self.next_network = now + SECOND * 5;
        self.next_probe = now + SECOND * 90;
        self.retries = 0;
        self.tracker = Tracker::default();
        self.s.traffic = Default::default();
        self.s.recent.clear();
    }

    fn change(&mut self, next: Settings, epoch: u64, confirmed: bool) -> Result<()> {
        self.commit_change(next, epoch, confirmed, false)
    }

    fn commit_change(
        &mut self,
        mut next: Settings,
        epoch: u64,
        confirmed: bool,
        authenticated_backup: bool,
    ) -> Result<()> {
        self.s.route_preview = None;
        let old = self.s.settings.clone();
        let running = self.session.is_some();
        ensure!(
            !running || old.proxy_port == next.proxy_port,
            "请先停止代理，再修改本地端口"
        );
        ensure!(!running || next.server.is_some(), "请先断开，再删除服务器");
        // A form may have been opened before the latest start/stop. Never
        // promote a stale copy or silently start a replacement server.
        next.was_running = running
            || (old.was_running
                && next.server.is_some()
                && old.server == next.server
                && old.proxy_port == next.proxy_port
                && old.capture == next.capture);
        let switching = running && old.capture != next.capture;
        let refresh = running
            && (old.server != next.server || old.policy != next.policy || old.rules != next.rules);
        if !switching && running && (old.server != next.server || old.policy != next.policy) {
            self.ensure_diagnosis_idle()?;
        }
        let check = running
            && (switching
                || old.server != next.server
                || (old.policy == Policy::Direct && next.policy != Policy::Direct));
        let selecting = next.selects_backup_from(&old);
        if authenticated_backup {
            ensure!(
                running
                    && !switching
                    && selecting
                    && self.flags.epoch.load(Ordering::Acquire) == epoch,
                "已取消自动切换"
            );
        }
        let mut tested = if check && !authenticated_backup {
            let cancel = || self.flags.epoch.load(Ordering::Acquire) != epoch;
            Some(session::preview_change(&self.dir, &next, &cancel)?)
        } else {
            None
        };
        ensure!(
            !selecting || self.flags.epoch.load(Ordering::Acquire) == epoch,
            "已取消切换"
        );

        let prior_proxy = if switching && old.capture == Capture::System {
            Some(platform::previous_proxy(&self.dir)?)
        } else {
            None
        };
        let mut changed_live = false;
        let mut changed_login = false;
        let result = (|| -> Result<()> {
            if switching {
                let candidate = tested.take().context("新核心尚未准备好")?;
                ensure!(
                    self.flags.epoch.load(Ordering::Acquire) == epoch,
                    "已取消切换"
                );
                self.session.as_ref().unwrap().check_ownership()?;
                self.disconnect()?;
                changed_live = true;
                if let Some(prior) = &prior_proxy {
                    prior.check_restored()?;
                }
                let cancel = || self.flags.epoch.load(Ordering::Acquire) != epoch;
                let active = Session::activate(
                    &self.dir,
                    &next,
                    candidate,
                    platform::ProxyAccess::Start(confirmed),
                    cancel,
                )?;
                self.session = Some(active);
                self.reset_stats();
            } else if refresh {
                self.clear_learning()?;
                self.traffic_boundary();
                changed_live = true;
                self.session.as_mut().unwrap().reload(&next)?;
            } else if old.adaptive != next.adaptive {
                self.clear_learning()?;
            }
            if old.autostart != next.autostart {
                platform::set_autostart(next.autostart)?;
                changed_login = true;
            }
            if !old.adaptive && next.adaptive {
                // A previously locked archive must not revive old choices.
                storage::forget_routes(&self.dir).context("请先清除上次的自适应分流记录")?;
            }
            // A stop or quit can arrive while the candidate authenticates or
            // while the active core reloads. Reuse the rollback path below.
            ensure!(
                !selecting || self.flags.epoch.load(Ordering::Acquire) == epoch,
                "已取消切换"
            );
            ensure!(
                !authenticated_backup || platform::same_uplink(&self.network),
                "网络已变更"
            );
            storage::save(&self.dir, &next)
        })();
        if let Err(e) = result {
            let revert_login = if changed_login {
                platform::set_autostart(old.autostart)
            } else {
                Ok(())
            };
            if changed_live {
                let restored = if switching {
                    self.disconnect().and_then(|_| {
                        let cancel = || self.flags.epoch.load(Ordering::Acquire) != epoch;
                        ensure!(!cancel(), "已取消切换");
                        let candidate = session::trial(&self.dir, &old, &cancel)?;
                        let access = prior_proxy.map_or(
                            platform::ProxyAccess::Start(false),
                            platform::ProxyAccess::Rollback,
                        );
                        let active = Session::activate(&self.dir, &old, candidate, access, cancel)?;
                        self.session = Some(active);
                        self.reset_stats();
                        if old.policy != Policy::Direct {
                            self.start_ping();
                            self.start_exit_test();
                        }
                        Ok(())
                    })
                } else {
                    self.traffic_boundary();
                    self.session.as_mut().unwrap().reload(&old)
                };
                if let Err(restore) = restored {
                    let _ = self.disconnect();
                    bail!("{e}。无法恢复原接管方式，请检查网络。{restore}")
                }
            }
            revert_login.context("保存失败，开机启动项也未能还原")?;
            return Err(e);
        }
        let invalidate =
            next.server != old.server || switching || (running && next.policy == Policy::Direct);
        self.s.settings = next;
        if invalidate {
            self.clear_probes();
        }
        if check {
            self.probe = None;
            if self.s.settings.policy != Policy::Direct {
                self.start_ping();
                self.start_exit_test();
            }
            self.retries = 0;
            self.next_probe = Instant::now() + SECOND * 90;
        }
        if old.adaptive && !self.s.settings.adaptive {
            // Disabling remains effective even if a file lock delays erasure.
            storage::forget_routes(&self.dir).context("自适应分流已关闭，但旧记录未清除")?;
        }
        Ok(())
    }
    fn start_update(&mut self, manual: bool) {
        if self.update.is_some() || self.s.app_update == AppUpdate::Preparing {
            return;
        }
        self.s.update_feedback = None;
        // A manual retry can load the already verified files even offline.
        if manual && self.s.pending_rules() {
            self.s.updating = true;
            self.publish();
            if self.load_rules() {
                self.s.update_status = format!("已加载 · {}", clock());
                self.s.update_feedback = Some((Instant::now() + SECOND * 3, "已加载"));
            }
            self.s.updating = false;
            self.publish();
            return;
        }
        self.manual_update = manual;
        self.s.record("开始检查规则");
        self.s.updating = true;
        let dir = self.dir.clone();
        let port = self
            .session
            .as_ref()
            .filter(|_| self.s.settings.policy != Policy::Direct)
            .map(|session| session.core.port());
        self.update = Some(thread::spawn(move || engine::update_rules(&dir, port)));
        self.publish();
    }

    fn load_rules(&mut self) -> bool {
        self.s.route_preview = None;
        if self.s.pending_rules()
            && let Err(error) = self.clear_learning()
        {
            self.fail(error.to_string());
            return false;
        }
        if self.s.settings.policy == Policy::Rule
            && self.s.pending_rules()
            && self.session.is_some()
        {
            self.traffic_boundary();
            let session = self.session.as_mut().unwrap();
            if let Err(error) = session.reload(&self.s.settings) {
                self.s.record("规则加载失败，保留旧版");
                self.next_update = self.next_update.min(SystemTime::now() + RETRY_RULES);
                self.s.update_status = format!("加载失败 · {error}");
                self.s.update_issue = Some(UpdateIssue::Load);
                return false;
            }
            self.s.sync_active_rules(session.core.active_rules());
            if self.s.pending_rules() {
                self.next_update = self.next_update.min(SystemTime::now() + RETRY_RULES);
                self.s.update_status = "核心仍在使用旧版规则".into();
                self.s.update_issue = Some(UpdateIssue::Load);
                return false;
            }
        }
        self.s.update_issue = None;
        true
    }

    fn finish_update(&mut self) {
        let Some(job) = self.update.take() else {
            return;
        };
        self.s.updating = false;
        let result = job
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("更新线程已退出")));
        let manual = std::mem::take(&mut self.manual_update);
        self.s.update_feedback = None;
        match result {
            Ok(version) => {
                let changed = self.s.rules_version != version;
                self.s.rules_version = version;
                let now = SystemTime::now();
                self.next_update =
                    rule_check_due(now, engine::last_publication(&self.dir), Some(now));
                let label = if self.next_update <= now + RETRY_RULES && self.next_update > now {
                    "等待上游"
                } else if changed {
                    "已更新"
                } else {
                    "已是最新"
                };
                if self.load_rules() {
                    self.s.record(if changed {
                        "规则更新完成"
                    } else {
                        "规则版本未变"
                    });
                    self.s.update_status = format!("{label} · {}", clock());
                    if manual {
                        self.s.update_feedback = Some((Instant::now() + SECOND * 3, label));
                    }
                }
            }
            Err(e) => {
                let now = SystemTime::now();
                self.s.record("下载或校验规则失败");
                self.next_update = rule_check_due(now, None, Some(now));
                self.s.update_issue = Some(UpdateIssue::Download);
                self.s.update_status = format!("更新失败 · {e}");
            }
        }
        self.publish();
    }

    fn tick(&mut self, allow_updates: bool) {
        // User requests, including stop and quit, run outside this poll.
        // Notify once, only if a background check actually ended a session.
        let running = self.session.is_some();
        let cause = self.poll(allow_updates);
        if running && self.session.is_none() {
            self.emit(Event::Interrupted(cause.unwrap_or(Interruption::Safety)));
        }
    }

    fn poll(&mut self, allow_updates: bool) -> Option<Interruption> {
        if self.diagnosis.as_ref().is_some_and(JoinHandle::is_finished) {
            let result = self.diagnosis.take().and_then(|j| j.join().ok());
            if self.s.diagnosing {
                if let Some(report) = result
                    && report.health.usable()
                {
                    self.s.exit_delay =
                        exit_label(report.https[0].ok_or(engine::ExitTestError::Failed));
                }
                self.s.connectivity = result;
                self.s.record("完成分阶段网络检测");
            }
            self.s.diagnosing = false;
            self.publish();
        }
        if self.s.monthly.roll(crate::traffic::calendar_month()) {
            self.publish();
        }
        let show = self.dir.join("show-window");
        if show.is_file() && std::fs::remove_file(show).is_ok() {
            self.emit(Event::Show);
        }
        let now = Instant::now();
        if self.traffic_dirty && now >= self.next_traffic_save {
            self.flush_traffic(now);
        }
        let resumed = self
            .last_tick
            .elapsed()
            .is_ok_and(|dt| dt > Duration::from_secs(20));
        self.last_tick = SystemTime::now();
        if self.update.as_ref().is_some_and(JoinHandle::is_finished) {
            self.finish_update();
        }
        if allow_updates {
            self.check_app_if_due(now, crate::update::check);
        }
        if allow_updates
            && !self.s.repair_only
            && self.update.is_none()
            && SystemTime::now() >= self.next_update
        {
            self.start_update(false);
        }
        // A manual test can finish after a failed startup or while disconnected.
        if self.ping.as_ref().is_some_and(JoinHandle::is_finished) {
            self.s.node_ping = self
                .ping
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| ping_label(platform::PingResult::Unavailable));
            self.publish();
        }
        // The test site's availability never determines node health.
        if self.exit_test.as_ref().is_some_and(JoinHandle::is_finished) {
            let result = self
                .exit_test
                .take()
                .unwrap()
                .join()
                .unwrap_or(Err(engine::ExitTestError::Failed));
            self.s.exit_delay = exit_label(result);
            self.publish();
        }
        let session = self.session.as_mut()?;
        if !session.core.alive() {
            self.s.record("网络内核意外退出");
            let outcome = self
                .disconnect()
                .err()
                .map_or_else(|| "已撤销本次接管。".to_string(), |e| e.to_string());
            self.fail(format!("代理核心意外停止。{outcome}"));
            self.publish();
            return Some(Interruption::Core);
        }
        if session.network_check_due(now, resumed || now >= self.next_network) {
            if let Err(e) = session.check_ownership() {
                self.s.record("网络接管归属异常");
                let message = match self.disconnect() {
                    Ok(()) => e.to_string(),
                    Err(cleanup) => format!("{e}。{cleanup}"),
                };
                self.fail(message);
                self.publish();
                return Some(Interruption::Capture(self.s.settings.capture));
            }
            self.next_network = now + SECOND * 5;
            let (net, ipv4_only) = platform::network_state();
            self.s.ipv4_only = session.core.sync_direct_stack(ipv4_only);
            if resumed || net != self.network {
                self.network_changed(now, net);
                self.session.as_ref()?;
            }
        }
        if self.probe.as_ref().is_some_and(JoinHandle::is_finished) {
            let result = self.probe.take().unwrap().join().unwrap_or_default();
            self.finish_probe(now, result);
            self.next_stats = now;
            self.publish();
        }
        self.advance_failover();
        self.session.as_ref()?;
        if self.s.settings.policy != Policy::Direct
            && now >= self.next_probe
            && self.probe_live().is_err()
        {
            self.finish_probe(now, NodeHealth::Unavailable);
            self.publish();
        }
        if now >= self.next_stats {
            let hidden = self.flags.hidden.load(Ordering::Acquire);
            self.next_stats = now + if hidden { SECOND } else { POLL };
            let result = self.session.as_ref().unwrap().core.stats();
            self.record_stats(Instant::now(), result);
        }
        self.tick_learning(now);
        None
    }

    fn ensure_diagnosis_idle(&self) -> Result<()> {
        // In-place reconfiguration reuses the controller and its token.
        // Never let a pending DNS probe use a newly selected system resolver.
        ensure!(
            !self.s.diagnosing && self.diagnosis.as_ref().is_none_or(JoinHandle::is_finished),
            "请等待网络检测结束后再切换节点或分流模式，也可以先停止代理"
        );
        Ok(())
    }

    fn traffic_boundary(&mut self) {
        if let Some(session) = &self.session
            && let Ok(stats) = session.core.final_stats()
        {
            self.observe_traffic(stats);
        }
        self.tracker.configuration_changed();
    }

    fn observe_traffic(&mut self, (up, down, items): Stats) {
        let delta = self.tracker.observe(up, down, items, &mut self.s.recent);
        if self.s.traffic_read_only || (delta.0.total == 0 && delta.1.total == 0) {
            return;
        }
        self.s.monthly.roll(crate::traffic::calendar_month());
        let mut total = self.s.cumulative;
        if let Err(e) = total
            .accumulate(delta)
            .and_then(|()| self.s.monthly.counts.accumulate(delta))
        {
            self.s.traffic_read_only = true;
            self.fail(e.to_string());
        } else {
            self.s.cumulative = total;
            self.traffic_dirty = true;
        }
    }

    fn flush_traffic(&mut self, now: Instant) {
        if !self.traffic_dirty {
            return;
        }
        self.next_traffic_save = now + TRAFFIC_SAVE_INTERVAL;
        if storage::save_traffic(&self.dir, &self.s.cumulative, &self.s.monthly).is_ok() {
            self.traffic_dirty = false;
            if self.s.message == TRAFFIC_SAVE_ERROR {
                self.info("");
                self.publish();
            }
        } else if !self.s.error {
            self.fail(TRAFFIC_SAVE_ERROR);
            self.publish();
        }
    }

    fn record_stats(&mut self, now: Instant, result: Result<Stats>) {
        match result {
            Ok(stats) => {
                self.rows_changed |= !stats.2.is_empty()
                    || self.s.recent.first().is_some_and(|r| r.active)
                    || stats.0.total < self.s.traffic.up.total
                    || stats.1.total < self.s.traffic.down.total;
                self.observe_traffic(stats);
                // Sample more often than we repaint, to catch short connections.
                let interval = if self.flags.hidden.load(Ordering::Acquire) {
                    SECOND * 5
                } else {
                    SECOND
                };
                let elapsed = now.duration_since(self.last_sample);
                if elapsed < interval {
                    return;
                }
                let previous = self.s.traffic;
                self.tracker.report(&mut self.s.traffic, elapsed);
                self.last_sample = now;
                let changed = std::mem::take(&mut self.rows_changed);
                if self.s.message == "暂时无法读取核心统计" {
                    self.info("");
                } else if !changed && self.s.traffic == previous && self.s.assessments.is_empty() {
                    return;
                }
            }
            Err(_) => {
                self.s.traffic.stop_rates();
                if !self.s.error {
                    self.fail("暂时无法读取核心统计");
                }
            }
        }
        self.publish();
    }
}

#[cfg(test)]
mod tests;
