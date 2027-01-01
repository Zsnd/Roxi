use super::*;

fn settings() -> Settings {
    Settings {
        server: Some(parse_link("hy2://test@current.example.org").unwrap()),
        backups: vec![
            parse_link("hy2://test@one.example.org").unwrap(),
            parse_link("hy2://test@two.example.org").unwrap(),
        ],
        ..Default::default()
    }
}

#[test]
fn only_consecutive_confirmed_failures_allow_opted_in_switches() {
    let mut f = Failover::default();
    let mut s = settings();
    for _ in 0..3 {
        f.observe(&s, NodeHealth::Failed);
        assert_eq!(f.failures, 0);
    }
    s.auto_switch = true;
    for status in [
        NodeHealth::Unavailable,
        NodeHealth::CurrentOnly,
        NodeHealth::Reconnected(9),
        NodeHealth::Healthy(3),
    ] {
        f.observe(&s, NodeHealth::Failed);
        assert_eq!(f.failures, 1);
        f.observe(&s, status);
        assert_eq!(f.failures, 0);
    }
    f.observe(&s, NodeHealth::Failed);
    f.observe(&s, NodeHealth::Failed);
    assert_eq!(f.failures, 2);
    let flag = Arc::new(AtomicBool::new(false));
    f.trial = Some(Trial {
        epoch: 4,
        cancel: flag.clone(),
        result: thread::spawn(|| Some(1)),
    });
    f.observe(&s, NodeHealth::Healthy(20));
    assert!(flag.load(Ordering::Acquire));
    assert!(f.trial.is_none());
    s.policy = Policy::Direct;
    f.observe(&s, NodeHealth::Failed);
    assert_eq!(f.failures, 0);
}

#[test]
fn trial_respects_order_and_ignores_late_success() {
    let mut seen = Vec::new();
    let winner = first_available(
        settings(),
        || false,
        |s| {
            seen.push(s.server.as_ref().unwrap().host.clone());
            seen.len() == 2
        },
    );
    assert_eq!(winner, Some(1));
    assert_eq!(seen, ["one.example.org", "two.example.org"]);
    assert_eq!(first_available(settings(), || false, |_| false), None);
    let cancelled = AtomicBool::new(false);
    assert_eq!(
        first_available(
            settings(),
            || cancelled.load(Ordering::Acquire),
            |_| {
                cancelled.store(true, Ordering::Release);
                true
            }
        ),
        None
    );
}

#[test]
fn manual_switch_persists_and_notifies_only_after_a_successful_save() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, rx) = mpsc::channel();
    let mut worker = Worker::new(
        dir.path().into(),
        Snapshot::default(),
        cpui::Waker::new(|| {}),
        tx,
        Default::default(),
    );
    let mut s = settings();
    worker.request(0, Action::Save(s.clone()));
    assert!(
        !rx.try_iter()
            .any(|e| matches!(e, Event::ServerChanged { .. }))
    );
    let previous = s.clone();
    s.select_backup(1)?;
    worker.flags.epoch.store(1, Ordering::Release);
    worker.request(0, Action::Save(s.clone()));
    assert!(worker.s.error && storage::load(dir.path())? == previous);
    assert!(
        !rx.try_iter()
            .any(|e| matches!(e, Event::ServerChanged { .. }))
    );
    worker.request(1, Action::Save(s.clone()));
    assert!(storage::load(dir.path())? == s);
    assert!(s.backups[1] == previous.server.clone().unwrap());
    assert_eq!(
        rx.try_iter()
            .filter(|e| matches!(e, Event::ServerChanged { automatic: false }))
            .count(),
        1
    );
    let mut stale = previous.clone();
    stale.backups.remove(0);
    assert!(
        Request::edit(Action::Save(stale), &previous)
            .resolve(&s, false)
            .is_err()
    );
    let other = Settings {
        adaptive: false,
        ..previous.clone()
    };
    let Action::Save(merged) = Request::edit(Action::Save(other), &previous).resolve(&s, false)?
    else {
        unreachable!()
    };
    assert!(merged.server == s.server && merged.backups == s.backups && !merged.adaptive);
    let mut invalid = previous;
    invalid.backups[0].password.clear();
    worker.request(0, Action::Save(invalid));
    assert!(worker.s.error);
    assert!(
        !rx.try_iter()
            .any(|e| matches!(e, Event::ServerChanged { .. }))
    );
    assert!(storage::load(dir.path())? == s);
    Ok(())
}
