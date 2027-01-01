use super::*;
use crate::traffic::Split;

#[test]
#[ignore = "Requires prepared runtime. Only a temporary loopback core, no real capture."]
fn only_a_session_lost_during_background_checks_notifies() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, rx) = mpsc::channel();
    let mut worker = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let local = Settings {
        capture: Capture::System,
        policy: Policy::Direct,
        server: Some(parse_link("hy2://test@127.0.0.1").unwrap()),
        ..Default::default()
    };
    worker.s.settings.capture = Capture::Tun;
    for stop in ["manual", "ownership", "core"] {
        let core = engine::Core::start(dir.path(), &local)?;
        worker.session = Some(Session::detached_tun(core, dir.path()));
        worker.publish();
        worker.next_network = Instant::now();
        match stop {
            "manual" => {
                worker.request(0, Action::Disconnect);
            }
            "core" => worker.session.as_mut().unwrap().core.stop(),
            _ => {}
        }
        worker.tick(false);
        worker.tick(false);
        assert!(!worker.s.connected);
        let mut alerts = rx.try_iter().filter_map(|ev| match ev {
            Event::Interrupted(cause) => Some(cause),
            _ => None,
        });
        assert!(matches!(
            (stop, alerts.next()),
            ("manual", None)
                | ("ownership", Some(Interruption::Capture(Capture::Tun)))
                | ("core", Some(Interruption::Core))
        ));
        assert!(alerts.next().is_none());
    }
    Ok(())
}

#[test]
fn queued_edits_preserve_the_saved_proxy_port_and_reject_conflicts() -> Result<()> {
    let base = Settings::default();
    let current = Settings {
        proxy_port: 7891,
        ..base.clone()
    };
    let other = Settings {
        autostart: true,
        ..base.clone()
    };
    for action in [Action::Save(other.clone()), Action::SaveAndConnect(other)] {
        let resolved = Request::edit(action, &base).resolve(&current, false)?;
        let (Action::Save(saved) | Action::SaveAndConnect(saved)) = resolved else {
            panic!("unexpected action");
        };
        assert!(saved.autostart);
        assert_eq!(saved.proxy_port, 7891);
    }
    let conflicting = Settings {
        proxy_port: 8080,
        ..base.clone()
    };
    assert!(
        Request::edit(Action::Save(conflicting), &base)
            .resolve(&current, false)
            .is_err()
    );
    Ok(())
}

#[test]
fn queued_save_cannot_discard_a_confirmation_or_restore_stale_options() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, _rx) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let base = w.s.settings.clone();
    w.s.settings.policy = Policy::Direct;
    let next = Settings {
        adaptive: false,
        ..base.clone()
    };
    let save = || Request::edit(Action::Save(next.clone()), &base);
    w.ask(
        Action::Save(Settings {
            capture: Capture::Tun,
            ..w.s.settings.clone()
        }),
        "test".into(),
    );
    w.request(0, save());
    assert!(w.s.error && w.s.confirmation.is_some() && w.pending.is_some());
    assert!(w.s.settings.adaptive);
    w.request(0, Action::Confirm);
    assert!(!w.s.error && w.s.confirmation.is_none());
    w.request(0, save());
    let saved = storage::load(dir.path())?;
    assert!(!saved.adaptive);
    assert_eq!(saved.policy, Policy::Direct);
    assert_eq!(saved.capture, Capture::Tun);
    Ok(())
}

#[test]
fn rapid_saves_merge_two_switches_and_reject_a_stale_replacement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, _rx) = mpsc::channel();
    let mut s = Snapshot::default();
    for name in ["a.example.org", "b.example.org"] {
        s.settings.rules.push(Rule {
            value: name.into(),
            exit: Exit::Proxy,
            enabled: false,
            ..Default::default()
        });
    }
    let mut w = Worker::new(
        dir.path().into(),
        s.clone(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let (requests, received) = mpsc::channel();
    let service = Service {
        requests,
        events: mpsc::channel().1,
        flags: Default::default(),
        worker: None,
    };
    // Hold the worker until all edits to this same displayed snapshot are queued.
    for i in [0, 1] {
        let mut next = s.settings.clone();
        next.rules[i].enabled = true;
        service.dispatch(&mut s, Action::Save(next));
    }
    let mut overwrite = s.settings.clone();
    overwrite.rules[0].exit = Exit::Direct;
    service.dispatch(&mut s, Action::Save(overwrite));
    for _ in 0..2 {
        let (epoch, edit) = received.try_recv()?;
        assert!(!w.request(epoch, edit));
        assert!(!w.s.error);
    }
    let saved = storage::load(dir.path())?;
    assert!(saved.rules.iter().all(|r| r.enabled));
    let (epoch, stale) = received.try_recv()?;
    assert!(!w.request(epoch, stale));
    assert!(w.s.error);
    assert_eq!(storage::load(dir.path())?.rules, saved.rules);
    Ok(())
}

fn counts(proxy: u64, direct: u64) -> Split {
    Split::new(proxy + direct, proxy, direct).unwrap()
}
#[test]
fn node_ping_never_invents_a_latency() {
    use platform::PingResult::*;
    let ping = ping_label(Measured {
        median_ms: 0,
        received: 2,
        ipv6: true,
    });
    assert!(
        ping.contains("节点 Ping")
            && ping.contains("<1 ms")
            && ping.contains("2/3")
            && ping.contains("IPv6")
    );
    assert!(ping_label(NoReply).contains("未响应"));
    assert!(!ping_label(Unavailable).contains(" ms"));
}

#[test]
fn website_failures_are_separate_from_node_health() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let scheduled = w.next_probe;
    for (sample, label) in [
        (Ok(123), "出口请求  123 ms  ·  Google"),
        (Err(engine::ExitTestError::Timeout), "出口请求  超时"),
        (Err(engine::ExitTestError::Failed), "出口请求  未通过"),
    ] {
        w.exit_test = Some(thread::spawn(move || sample));
        w.publish();
        assert!(w.s.testing);
        let deadline = Instant::now() + SECOND;
        while w.exit_test.is_some() && Instant::now() < deadline {
            thread::yield_now();
            w.tick(false);
        }
        assert!(w.s.exit_delay.starts_with(label));
        assert!(!w.s.testing && !w.s.error && w.s.message.is_empty());
        assert_eq!(w.retries, 0);
        assert_eq!(w.next_probe, scheduled);
    }
}

#[test]
fn independent_health_preserves_working_sessions_and_reports_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let now = Instant::now();
    w.finish_probe(now, NodeHealth::CurrentOnly);
    assert!(!w.s.node_unhealthy() && !w.s.error && w.retries == 0);
    assert_eq!(w.next_probe, now + SECOND * 90);
    let result = Connectivity {
        health: NodeHealth::CurrentOnly,
        https: [Some(82), Some(44)],
        ..Default::default()
    };
    w.s.diagnosing = true;
    w.diagnosis = Some(thread::spawn(move || result));
    let deadline = Instant::now() + SECOND;
    while w.diagnosis.is_some() && Instant::now() < deadline {
        thread::yield_now();
        w.tick(false);
    }
    let summary = w.s.connectivity.unwrap().summary();
    assert!(summary.contains("新建连接失败") && summary.contains("Google 82 ms"));
    assert_eq!(w.s.node_health, Some(NodeHealth::CurrentOnly));
    assert!(w.s.exit_delay.contains("82 ms"));
    w.finish_probe(now, NodeHealth::Healthy(130));
    assert!(w.s.timeline.back().unwrap().1.contains("新建连接恢复"));
    w.finish_probe(now, NodeHealth::Failed);
    assert!(w.s.node_unhealthy() && w.retries == 1);
    w.finish_probe(now, NodeHealth::Reconnected(208));
    assert!(!w.s.node_unhealthy() && w.retries == 0);
    assert!(w.s.timeline.back().unwrap().1.contains("已自动重连"));
    w.network_changed(now, "another network".into());
    assert!(w.s.node_health.is_none() && w.s.connectivity.is_none());
    w.s.settings.policy = Policy::Direct;
    w.finish_probe(now, NodeHealth::Failed);
    assert!(w.s.node_health.is_none() && w.retries == 0);
    Ok(())
}

#[test]
fn successful_check_after_network_change_clears_only_the_probe_error() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let now = Instant::now();
    w.finish_probe(now, NodeHealth::Failed);
    assert!(w.s.node_unhealthy() && !w.s.error && w.next_probe == now + SECOND * 4);
    w.info("设置已保存");
    assert!(w.s.node_unhealthy() && !w.s.error);
    w.retries = 0;
    w.finish_probe(now, NodeHealth::Healthy(2));
    assert!(!w.s.node_unhealthy() && w.next_probe == now + SECOND * 90);
    assert_eq!(w.s.message, "设置已保存");
    w.fail("暂时无法读取核心统计");
    w.finish_probe(now, NodeHealth::Failed);
    assert!(w.s.node_unhealthy() && w.s.error && w.s.message == "暂时无法读取核心统计");
    w.finish_probe(now, NodeHealth::Healthy(2));
    assert!(!w.s.node_unhealthy() && w.s.error && w.s.message == "暂时无法读取核心统计");
}

#[test]
fn cancelling_a_slow_connection_is_immediate_and_sent_once() {
    let (requests, received) = mpsc::channel();
    let mut state = Snapshot {
        connecting: true,
        busy: true,
        ..Default::default()
    };
    let service = Service {
        requests,
        events: mpsc::channel().1,
        flags: Default::default(),
        worker: None,
    };
    service.dispatch(&mut state, Action::Disconnect);
    assert!(state.cancelling && state.busy);
    service.dispatch(&mut state, Action::Disconnect);
    assert!(
        matches!(received.try_recv(), Ok((1, request)) if matches!(request.action, Action::Disconnect))
    );
    assert!(received.try_recv().is_err());
    assert_eq!(service.flags.epoch.load(Ordering::Acquire), 1);
}

#[test]
fn a_cancelled_start_cannot_request_elevation_or_reopen_the_tray() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, events) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    w.s.settings.server = Some(parse_link("hy2://test@127.0.0.1").unwrap());
    w.s.settings.capture = Capture::Tun;
    w.flags.hidden.store(true, Ordering::Release);
    w.flags.epoch.store(1, Ordering::Release);
    w.request(0, Action::Connect);
    assert!(w.s.confirmation.is_none() && w.session.is_none() && !w.s.error);
    assert!(!events.try_iter().any(|e| matches!(e, Event::Show)));
}

#[test]
fn network_change_allows_a_new_probe_but_keeps_the_dns_reload_barrier() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, _) = mpsc::channel();
    let mut worker = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let (release, wait) = mpsc::channel();
    worker.diagnosis = Some(thread::spawn(move || {
        let _ = wait.recv();
        Connectivity {
            health: NodeHealth::Healthy(82),
            https: [Some(105), None],
            ..Default::default()
        }
    }));
    worker.s.diagnosing = true;
    assert!(!worker.can_start_probe());
    assert!(worker.ensure_diagnosis_idle().is_err());

    let now = Instant::now();
    worker.network_changed(now, "new network".into());
    assert_eq!(worker.next_probe, now);
    assert!(worker.can_start_probe());
    worker.probe = Some(thread::spawn(|| NodeHealth::Reconnected(31)));
    assert!(!worker.can_start_probe());
    let health = worker.probe.take().unwrap().join().unwrap();
    worker.finish_probe(now, health);
    worker.s.exit_delay = "new measurement".into();
    assert!(worker.ensure_diagnosis_idle().is_err());

    release.send(())?;
    let deadline = Instant::now() + SECOND;
    while worker.diagnosis.is_some() && Instant::now() < deadline {
        thread::yield_now();
        worker.tick(false);
    }
    assert!(worker.diagnosis.is_none());
    assert!(worker.s.connectivity.is_none());
    assert_eq!(worker.s.node_health, Some(health));
    assert_eq!(worker.s.exit_delay, "new measurement");
    worker.ensure_diagnosis_idle()
}

#[test]
fn replacing_the_server_discards_its_pending_ping_and_probe() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    w.s.settings.server = Some(parse_link("hy2://test@127.0.0.1").unwrap());
    w.s.node_ping = "old node".into();
    w.s.exit_delay = "old site".into();
    w.s.node_health = Some(NodeHealth::CurrentOnly);
    w.probe = Some(thread::spawn(|| NodeHealth::Reconnected(210)));
    w.exit_test = Some(thread::spawn(|| Ok(321)));
    w.ping = Some(thread::spawn(|| "old result".into()));
    let mut next = w.s.settings.clone();
    next.server = Some(parse_link("hy2://test@127.0.0.2").unwrap());
    w.request(0, Action::Save(next));
    w.tick(false);
    assert!(!w.s.error && w.ping.is_none() && w.s.node_ping.is_empty());
    assert!(w.exit_test.is_none() && w.s.exit_delay.is_empty());
    assert!(w.probe.is_none() && w.s.node_health.is_none());
}

#[test]
fn loading_rules_via_another_setting_only_clears_the_reload_issue() {
    let mut s = Snapshot {
        rules_version: "new".into(),
        active_rules: Some("old".into()),
        update_issue: Some(UpdateIssue::Load),
        update_status: "加载失败".into(),
        ..Default::default()
    };
    s.sync_active_rules(Some("old"));
    assert!(s.pending_rules() && s.update_issue.is_some());
    s.sync_active_rules(Some("new"));
    assert!(!s.pending_rules() && s.update_issue.is_none());
    assert!(!s.update_status.contains("失败"));
    s.update_issue = Some(UpdateIssue::Download);
    s.sync_active_rules(Some("new"));
    assert_eq!(s.update_issue, Some(UpdateIssue::Download));
}

#[test]
fn rule_checks_report_manual_success_briefly_and_failures_separately() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    w.s.rules_version = "last".into();
    w.update = Some(thread::spawn(|| Err(anyhow::anyhow!("offline"))));
    w.finish_update();
    assert!(
        w.s.update_issue == Some(UpdateIssue::Download)
            && !w.s.error
            && w.s.update_feedback.is_none()
    );
    assert_eq!(w.s.rules_version, "last");
    w.manual_update = true;
    w.update = Some(thread::spawn(|| Ok("next".into())));
    w.finish_update();
    assert!(w.s.update_issue.is_none() && w.s.update_feedback.is_some());
    assert_eq!(w.s.rules_version, "next");
    w.update = Some(thread::spawn(|| Ok("next".into())));
    w.finish_update();
    assert!(w.s.update_feedback.is_none());
}

#[test]
fn prompts_describe_the_operation_to_be_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    for (action, label) in [
        (Action::Elevate, "申请权限并重启"),
        (Action::Connect, "临时替换"),
        (Action::Repair, "恢复网络"),
        (
            Action::Save(Settings {
                capture: Capture::Tun,
                ..Default::default()
            }),
            "启用 TUN",
        ),
    ] {
        w.ask(action, "test".into());
        assert_eq!(w.s.confirmation.as_ref().unwrap().accept, label);
        w.request(0, Action::Cancel);
        assert!(w.pending.is_none() && w.s.confirmation.is_none());
    }
}

#[test]
fn stale_rules_are_rechecked_without_a_running_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    w.s.rules_version = "unchanged".into();
    w.update = Some(thread::spawn(|| Ok("unchanged".to_owned())));
    w.finish_update();
    assert!(w.next_update.duration_since(SystemTime::now()).unwrap() <= SECOND * 900);
    assert!(!w.s.connected && !w.s.updating);
}
#[test]
fn rule_checks_follow_upstream_instead_of_local_check_time() {
    // UTC day 1, 22:30 corresponds to day 2 at 06:30 in Beijing.
    let scheduled = SystemTime::UNIX_EPOCH + SECOND * 81000;
    let due = scheduled + SECOND * 300;
    let previous = scheduled - SECOND * 600;
    assert_eq!(rule_check_due(scheduled, Some(previous), None), due);
    assert_eq!(rule_check_due(due, Some(previous), Some(scheduled)), due);
    assert_eq!(
        rule_check_due(due, Some(previous), Some(due)),
        due + SECOND * 900
    );
    let published = scheduled + SECOND * 14400;
    assert_eq!(rule_check_due(published, Some(published), None), due + DAY);
    let resumed = published + DAY;
    assert_eq!(
        rule_check_due(resumed, Some(published), Some(published)),
        resumed
    );
    assert_eq!(rule_check_due(resumed, None, None), resumed);
    assert_eq!(
        rule_check_due(resumed, Some(published), Some(resumed + DAY)),
        resumed
    );
}
#[test]
fn manual_and_login_resume_require_a_successful_start_but_only_login_requires_autostart()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let settings = Settings {
        autostart: true,
        was_running: true,
        adaptive: false,
        proxy_port: 17890,
        server: Some(parse_link("hy2://fixture@example.org")?),
        backups: Vec::new(),
        auto_switch: false,
        capture: Capture::Tun,
        policy: Policy::Global,
        rules: vec![Rule {
            value: "example.org".into(),
            ..Default::default()
        }],
    };
    storage::save(dir.path(), &settings)?;
    let state = initial(dir.path())?;
    assert!(state.settings == settings);
    assert!(!state.connected && !state.connecting && state.recent.is_empty());
    assert!(state.node_ping.is_empty() && state.exit_delay.is_empty());
    assert_eq!((state.traffic.up.total, state.traffic.down.total), (0, 0));
    assert!(state.should_resume(true));
    assert!(state.should_resume(false));
    let mut s = state;
    s.settings.was_running = false;
    assert!(!s.should_resume(true));
    assert!(!s.should_resume(false));
    s.settings.was_running = true;
    s.settings.autostart = false;
    assert!(!s.should_resume(true));
    assert!(s.should_resume(false));
    s.settings.autostart = true;
    s.repair_only = true;
    assert!(!s.should_resume(true));
    assert!(!s.should_resume(false));
    s.repair_only = false;
    s.settings.server = None;
    assert!(!s.should_resume(true));
    assert!(!s.should_resume(false));
    Ok(())
}

#[test]
fn login_intent_survives_exit_and_stale_forms_but_not_stop_or_server_removal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let initial_settings = Settings {
        server: Some(parse_link("hy2://fixture@example.org")?),
        autostart: true,
        ..Default::default()
    };
    storage::save(dir.path(), &initial_settings)?;
    let mut w = Worker::new(
        dir.path().to_owned(),
        initial(dir.path())?,
        cpui::Waker::new(|| {}),
        mpsc::channel().0,
        Default::default(),
    );
    assert!(!w.s.should_resume(true));
    w.remember_running(true)?;
    let mut stale = initial_settings.clone();
    stale.policy = Policy::Direct;
    w.request(0, Action::Save(stale));
    assert!(w.allow_exit());
    assert!(initial(dir.path())?.should_resume(true));
    w.request(0, Action::Disconnect);
    assert!(!initial(dir.path())?.should_resume(true));
    w.remember_running(true)?;
    w.request(
        0,
        Action::Save(Settings {
            server: None,
            ..w.s.settings.clone()
        }),
    );
    w.request(0, Action::Save(initial_settings));
    assert!(!initial(dir.path())?.should_resume(true));
    Ok(())
}

#[test]
fn declined_elevation_only_forgets_explicitly_cancelled_tun_resume() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let settings = Settings {
        capture: Capture::Tun,
        autostart: true,
        was_running: true,
        server: Some(parse_link("hy2://fixture@example.org")?),
        ..Default::default()
    };
    storage::save(dir.path(), &settings)?;
    let mut w = Worker::new(
        dir.path().to_owned(),
        initial(dir.path())?,
        cpui::Waker::new(|| {}),
        mpsc::channel().0,
        Default::default(),
    );
    let cancelled = || Ok(platform::Elevation::Declined);
    assert!(
        w.finish_elevation(true, Err(anyhow::anyhow!("授权进程未就绪")))
            .is_err()
    );
    assert!(initial(dir.path())?.should_resume(true));
    assert!(w.finish_elevation(false, cancelled()).is_err());
    assert!(initial(dir.path())?.should_resume(true));
    assert!(!w.finish_elevation(true, cancelled())?);
    assert!(!initial(dir.path())?.should_resume(true));
    assert!(!initial(dir.path())?.should_resume(false));
    assert!(w.s.settings.autostart);
    Ok(())
}

#[test]
fn unattended_tun_waits_for_consent_and_cancel_does_not_resume() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let settings = Settings {
        capture: Capture::Tun,
        autostart: true,
        was_running: true,
        server: Some(parse_link("hy2://fixture@example.org")?),
        ..Default::default()
    };
    storage::save(dir.path(), &settings)?;
    let mut w = Worker::new(
        dir.path().to_owned(),
        initial(dir.path())?,
        cpui::Waker::new(|| {}),
        mpsc::channel().0,
        Default::default(),
    );
    w.s.admin = false;
    w.request(0, Action::Resume { login: false });
    assert!(matches!(w.pending, Some(Action::Resume { login: false })));
    w.request(0, Action::Resume { login: true });
    assert!(matches!(w.pending, Some(Action::Resume { login: true })));
    assert_eq!(w.s.confirmation.as_ref().unwrap().accept, "申请权限并重启");
    w.request(1, Action::Cancel);
    assert!(!initial(dir.path())?.should_resume(true));
    assert!(w.session.is_none() && w.pending.is_none());
    Ok(())
}
#[test]
fn quick_setup_saves_before_requesting_tun_permission_and_cancels_without_connecting() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let settings = Settings {
        capture: Capture::Tun,
        server: Some(parse_link("hy2://fixture@example.org").unwrap()),
        ..Default::default()
    };
    w.request(0, Action::SaveAndConnect(settings.clone()));
    assert!(storage::load(dir.path()).unwrap() == settings);
    assert!(w.s.confirmation.is_some() && w.session.is_none());
    w.request(1, Action::Cancel);
    assert!(w.s.confirmation.is_none() && w.session.is_none());
    assert!(!platform::recovery_pending(dir.path()));
}
#[test]
fn an_unreadable_profile_cannot_prevent_recovery_or_be_overwritten() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = dir.path().join("settings.dpapi");
    std::fs::write(&profile, b"damaged")?;
    std::fs::write(dir.path().join("network-v1.dpapi"), b"journal")?;
    let state = initial(dir.path())?;
    assert!(state.recovery && state.repair_only && !state.connected);
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        state,
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    w.request(0, Action::Save(Settings::default()));
    assert!(w.s.error);
    assert_eq!(std::fs::read(profile)?, b"damaged");
    w.request(0, Action::Repair);
    assert!(w.s.confirmation.is_some());
    Ok(())
}
#[test]
fn traffic_survives_resets_and_relaunch_without_recounting_samples() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let new_worker = || -> Result<Worker> {
        Ok(Worker::new(
            dir.path().to_owned(),
            initial(dir.path())?,
            cpui::Waker::new(|| {}),
            mpsc::channel().0,
            Default::default(),
        ))
    };
    let mut w = new_worker()?;
    let start = w.last_sample;
    w.record_stats(start + SECOND, Ok((counts(20, 80), counts(0, 400), vec![])));
    w.disconnect()?;
    let mut w = new_worker()?;
    let start = w.last_sample;
    assert_eq!(w.s.cumulative.up, counts(20, 80));
    assert_eq!(w.s.traffic.up.total, 0);
    let sample = |n| Ok((counts(n, 0), Split::new(n * 2, 0, n).unwrap(), vec![]));
    w.record_stats(start + SECOND, sample(10));
    w.record_stats(start + SECOND, sample(10));
    w.record_stats(start + SECOND, Err(anyhow::anyhow!("timeout")));
    w.record_stats(start + SECOND, sample(15));
    w.record_stats(start + SECOND, sample(2));
    w.request(0, Action::Clear);
    assert_eq!(w.s.cumulative.up, counts(37, 80));
    assert_eq!(w.s.cumulative.down, Split::new(434, 0, 417)?);
    w.reset_stats();
    w.record_stats(w.last_sample + SECOND, sample(3));
    assert_eq!(w.s.traffic.up_speed, counts(3, 0));
    w.disconnect()?;
    w.disconnect()?;
    let restored = initial(dir.path())?;
    assert_eq!(restored.cumulative.up.total, 120);
    assert_eq!(restored.monthly.counts.up.total, 120);
    assert_eq!(restored.monthly.counts.down, restored.cumulative.down);
    assert_eq!(restored.cumulative.down.other, 20);
    assert_eq!(restored.cumulative.up_speed.total, 0);
    assert!(restored.recent.is_empty());
    Ok(())
}

#[test]
fn broken_traffic_file_is_preserved_and_never_blocks_other_settings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("traffic-v1.dpapi");
    std::fs::write(&path, b"corrupt")?;
    let mut w = Worker::new(
        dir.path().to_owned(),
        initial(dir.path())?,
        cpui::Waker::new(|| {}),
        mpsc::channel().0,
        Default::default(),
    );
    assert!(w.s.traffic_read_only && !w.s.repair_only);
    w.record_stats(
        w.last_sample + SECOND,
        Ok((counts(10, 50), counts(0, 4), vec![])),
    );
    assert_eq!(w.s.traffic.up.total, 60);
    w.disconnect()?;
    assert_eq!(std::fs::read(path)?, b"corrupt");
    Ok(())
}

#[test]
fn periodic_checkpoints_retry_writes_and_exclude_unobserved_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("traffic-v1.dpapi");
    let mut w = Worker::new(
        dir.path().to_owned(),
        initial(dir.path())?,
        cpui::Waker::new(|| {}),
        mpsc::channel().0,
        Default::default(),
    );
    let start = w.last_sample;
    w.record_stats(start, Ok((counts(12, 4), counts(0, 5), vec![])));
    assert!(w.traffic_dirty && !path.exists());
    std::fs::create_dir(&path)?;
    w.next_traffic_save = Instant::now();
    w.tick(false);
    assert!(w.traffic_dirty && w.s.error);
    std::fs::rename(&path, dir.path().join("original"))?;
    w.next_traffic_save = Instant::now();
    w.tick(false);
    assert!(!w.traffic_dirty && !w.s.error);
    w.record_stats(start + SECOND, Ok((counts(99, 4), counts(0, 5), vec![])));
    drop(w); // No graceful exit. The previous checkpoint still loads.
    let state = initial(dir.path())?;
    assert_eq!(state.cumulative.up, counts(12, 4));
    assert_eq!(state.cumulative.down, counts(0, 5));
    Ok(())
}

#[test]
fn missed_samples_do_not_inflate_the_next_rate() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let start = w.last_sample;
    w.record_stats(
        start + SECOND,
        Ok((counts(250, 0), counts(0, 1000), vec![])),
    );
    w.record_stats(start + SECOND * 2, Err(anyhow::anyhow!("timeout")));
    assert_eq!(
        (w.s.traffic.up_speed.total, w.s.traffic.down_speed.total),
        (0, 0)
    );
    w.record_stats(
        start + SECOND * 3,
        Ok((counts(550, 0), counts(0, 1800), vec![])),
    );
    assert_eq!(
        (w.s.traffic.up_speed.total, w.s.traffic.down_speed.total),
        (150, 400)
    );
    assert!(!w.s.error);
}

#[test]
fn offline_measurement_only_pings_the_node() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    w.s.settings.server = Some(parse_link("hy2://test@198.18.0.1:443").unwrap());
    let scheduled = w.next_probe;
    w.request(0, Action::MeasureLatency);
    assert!(w.ping.is_some() && w.probe.is_none() && w.session.is_none());
    assert!(w.exit_test.is_none() && w.s.exit_delay.is_empty());
    assert_eq!(w.next_probe, scheduled);
    assert!(!w.s.error);
}

#[test]
fn clear_history_keeps_traffic_baseline_and_session_reset_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let start = w.last_sample;
    let conn = Connection {
        id: "one".into(),
        exit: Some(Exit::Proxy),
        uploaded: 50,
        ..Default::default()
    };
    w.record_stats(
        start + SECOND,
        Ok((counts(50, 70), Split::default(), vec![conn.clone()])),
    );
    w.request(0, Action::Clear);
    assert!(w.s.recent.is_empty());
    w.record_stats(
        start + SECOND * 2,
        Ok((counts(50, 90), Split::default(), vec![conn])),
    );
    assert_eq!(w.s.traffic.up.proxy, 50);
    assert_eq!(w.s.traffic.up_speed.proxy, 0);
    w.reset_stats();
    assert_eq!(w.s.traffic.up.total, 0);
    assert!(w.s.recent.is_empty());
}

#[test]
fn persistence_rejects_bad_settings_and_never_promotes_drafts() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().to_owned(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let valid = Settings {
        server: Some(parse_link("hy2://test@host.test").unwrap()),
        ..Default::default()
    };
    w.request(0, Action::Save(valid.clone()));
    assert!(!w.s.error);
    let mut invalid = valid.clone();
    invalid.server.as_mut().unwrap().password.clear();
    w.request(0, Action::Save(invalid));
    assert!(w.s.error && w.session.is_none());
    assert!(w.s.settings == valid && storage::load(dir.path()).unwrap() == valid);
    w.request(0, Action::Elevate);
    assert!(w.s.confirmation.is_some());
    w.request(1, Action::Cancel);
    assert!(w.pending.is_none() && w.s.confirmation.is_none());
}

#[test]
fn last_error_is_classified_without_retaining_the_failure_message() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut worker = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    worker.fail("节点不可达 secret.example.org");
    worker.info("");
    assert!(worker.s.last_error.is_some());
    assert!(worker.s.message.is_empty());
    worker.request(0, Action::Repair);
    assert_eq!(worker.s.last_repair, Some(true));
}

#[test]
fn idle_worker_backs_off_without_delaying_background_results() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    assert_eq!(w.poll_interval(), SECOND);
    w.ping = Some(thread::spawn(|| String::from("done")));
    assert_eq!(w.poll_interval(), POLL);
    w.tick(false);
    w.ping.take();
    assert_eq!(w.poll_interval(), SECOND);
}

#[test]
fn restore_requires_confirmation_and_keeps_startup_and_totals() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let original = w.s.settings.clone();
    let changed = Settings {
        autostart: !original.autostart,
        policy: Policy::Direct,
        ..original.clone()
    };
    w.s.cumulative.down = Split::new(100, 50, 50)?;
    for choice in [Action::Cancel, Action::Confirm] {
        assert!(!w.request(0, Action::Restore(Box::new(changed.clone()))));
        assert!(w.s.confirmation.is_some());
        assert_eq!(w.s.settings.policy, original.policy);
        assert!(!dir.path().join("settings.dpapi").exists());
        assert!(!w.request(0, choice));
        assert!(w.s.confirmation.is_none());
    }
    assert!(!w.s.error, "{}", w.s.message);
    let saved = storage::load(dir.path())?;
    assert_eq!(saved.policy, Policy::Direct);
    assert_eq!(saved.autostart, original.autostart);
    assert_eq!(w.s.cumulative.down.total, 100);
    Ok(())
}

#[test]
fn quiet_core_skips_repaints_but_delivers_short_connections_and_stopped_rates() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let start = w.last_sample;
    let sample = |n, items| Ok((Split::new(n, n, 0).unwrap(), Split::default(), items));
    w.record_stats(start + SECOND, sample(0, vec![]));
    assert!(rx.try_recv().is_err());
    w.record_stats(
        start + SECOND + POLL,
        sample(
            0,
            vec![crate::model::Connection {
                id: "short".into(),
                ..Default::default()
            }],
        ),
    );
    w.record_stats(start + SECOND * 2, sample(0, vec![]));
    assert!(
        matches!(rx.try_recv(),Ok(Event::State(s)) if s.recent.len()==1 && !s.recent[0].active)
    );
    for i in 3..=5 {
        w.record_stats(start + SECOND * i, sample(100, vec![]));
    }
    assert!(matches!(rx.try_recv(),Ok(Event::State(s)) if s.traffic.up_speed.total==100));
    assert!(matches!(rx.try_recv(),Ok(Event::State(s)) if s.traffic.up_speed.total==0));
    assert!(rx.try_recv().is_err());
    Ok(())
}

#[test]
fn resume_rechecks_even_a_successful_cached_transport_before_returning_to_normal_polling() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let now = Instant::now();
    w.s.exit_delay = "stale".into();
    w.retries = 5;
    w.network_changed(now, "new".into());
    assert!(w.s.exit_delay.is_empty());
    assert_eq!(w.next_probe, now);
    assert_eq!(w.retries, 0);
    w.finish_probe(now, NodeHealth::Healthy(2));
    assert_eq!(w.next_probe, now + SECOND * 10);
    w.finish_probe(now + SECOND * 10, NodeHealth::Healthy(3));
    assert_eq!(w.next_probe, now + SECOND * 100);
    w.network_changed(now, "next".into());
    w.finish_probe(now, NodeHealth::Failed);
    assert_eq!(w.next_probe, now + SECOND * 4);
    w.finish_probe(now + SECOND * 4, NodeHealth::Healthy(3));
    assert_eq!(w.next_probe, now + SECOND * 94);
}

#[test]
fn broken_settings_allow_only_explicit_backup_restore_without_network_takeover() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("settings.dpapi");
    std::fs::write(&file, b"damaged")?;
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().into(),
        initial(dir.path())?,
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    assert!(w.s.error && w.s.repair_only && !w.s.recovery);
    w.request(0, Action::Save(Settings::default()));
    assert_eq!(std::fs::read(&file)?, b"damaged");
    w.request(
        0,
        Action::Restore(Box::new(Settings {
            policy: Policy::Direct,
            ..Default::default()
        })),
    );
    assert!(w.s.confirmation.is_some());
    assert_eq!(std::fs::read(&file)?, b"damaged");
    w.request(0, Action::Confirm);
    assert!(
        !w.s.repair_only && !w.s.error && !w.s.settings.was_running,
        "{}",
        w.s.message
    );
    assert_eq!(storage::load(dir.path())?.policy, Policy::Direct);
    Ok(())
}

#[test]
fn partial_cleanup_after_confirmed_restore_refreshes_editors() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join("adaptive-v1.dpapi"))?;
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    assert!(w.s.settings.adaptive);
    w.request(
        0,
        Action::Restore(Box::new(Settings {
            adaptive: false,
            ..Default::default()
        })),
    );
    w.request(0, Action::Confirm);
    assert!(!storage::load(dir.path())?.adaptive);
    assert!(w.s.error && w.s.message.contains("配置已恢复"));
    assert_eq!((w.s.rules_save_id, w.s.restored_id), (1, 1));
    Ok(())
}
#[test]
fn app_handoff_requires_saved_totals_and_blocks_competing_rules() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, _) = mpsc::channel();
    let mut w = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    w.s.app_update = AppUpdate::Preparing;
    w.s.active_rules = Some("old".into());
    w.s.rules_version = "pending".into();
    w.start_update(true);
    assert!(!w.s.updating && w.update.is_none() && w.s.update_status.is_empty());
    let target = dir.path().join("traffic-v1.dpapi");
    std::fs::create_dir(&target)?;
    w.traffic_dirty = true;
    assert!(w.release_for_upgrade().is_err());
    assert!(w.traffic_dirty);
    std::fs::remove_dir(target)?;
    w.release_for_upgrade()?;
    assert!(!w.traffic_dirty);
    Ok(())
}
