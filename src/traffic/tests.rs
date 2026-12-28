use super::*;
const SECOND: Duration = Duration::from_secs(1);

#[test]
fn completed_record_wins_and_only_consecutive_identical_failures_merge() {
    let mut tracker = Tracker::default();
    let mut rows = Vec::new();
    let row = |id: &str, failure| Connection {
        id: id.to_string(),
        host: "demo.invalid".into(),
        duration_ms: Some(17),
        failure,
        ..Default::default()
    };
    let timeout = Some("连接超时");
    let stale = Connection {
        duration_ms: None,
        ..row("done", None)
    };
    tracker.observe(
        counts(0, 0),
        counts(0, 0),
        vec![
            stale,
            row("f2", timeout),
            row("f1", timeout),
            row("done", None),
            row("f0", timeout),
        ],
        &mut rows,
    );
    assert_eq!(rows.len(), 3);
    assert!(!rows[1].active && rows[1].duration_ms == Some(17));
    let other = Connection {
        process: "Other".into(),
        ..row("different", timeout)
    };
    tracker.observe(
        counts(0, 0),
        counts(0, 0),
        vec![other, row("f3", timeout)],
        &mut rows,
    );
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1].failure_count, 3);
    assert_eq!(rows[1].id, "f3");
    tracker.configuration_changed();
    let again = Connection {
        process: "Other".into(),
        ..row("changed", timeout)
    };
    tracker.observe(counts(0, 0), counts(0, 0), vec![again], &mut rows);
    assert_eq!(rows.len(), 5);
    assert_ne!(rows[0].config_epoch, rows[1].config_epoch);
    let late = Connection {
        process: "Other".into(),
        dial_epoch: 1,
        ..row("late", timeout)
    };
    tracker.observe(counts(0, 0), counts(0, 0), vec![late], &mut rows);
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0].config_epoch, rows[1].config_epoch);
}
fn counts(proxy: u64, direct: u64) -> Split {
    Split::new(proxy + direct, proxy, direct).unwrap()
}
#[test]
fn closed_between_polls_and_cleared_history_still_count() {
    let mut meter = Tracker::default();
    let mut recent = vec![];
    let mut t = Traffic::default();
    meter.observe(counts(10, 100), counts(800, 200), vec![], &mut recent);
    meter.report(&mut t, SECOND);
    assert_eq!(t.down, counts(800, 200));
    assert_eq!(t.up_speed, counts(10, 100));
    recent.clear();
    meter.observe(counts(20, 100), counts(800, 235), vec![], &mut recent);
    meter.observe(counts(30, 100), counts(800, 300), vec![], &mut recent);
    meter.report(&mut t, SECOND * 2);
    assert_eq!(t.down_speed, counts(0, 50));
    assert_eq!(t.up_speed, counts(10, 0));
    assert!(recent.is_empty());
}
#[test]
fn totals_must_balance_and_unknown_routes_never_become_direct() {
    assert!(Split::new(9, 6, 4).is_err());
    assert!(Split::new(u64::MAX, u64::MAX, 1).is_err());
    assert_eq!(Split::new(70, 40, 10).unwrap().other, 20);
    let speed = counts(5, 5).rate(counts(0, 0), SECOND * 2);
    assert_eq!(speed.proxy + speed.direct, speed.total);
    assert_eq!(speed.other, 0);
}
#[test]
fn cumulative_overflow_never_saves_a_partially_updated_split() {
    let mut totals = Traffic {
        up: counts(1, 2),
        down: counts(u64::MAX, 0),
        ..Default::default()
    };
    assert!(totals.accumulate((counts(2, 3), counts(0, 1))).is_err());
    assert_eq!(totals.up, counts(1, 2));
    assert_eq!(totals.down, counts(u64::MAX, 0));
}
#[test]
fn connection_list_never_supplies_totals_and_rollover_resets_the_session() {
    let mut meter = Tracker::default();
    let mut recent = vec![];
    let mut t = Traffic::default();
    let row = |i: usize| Connection {
        id: i.to_string(),
        uploaded: 1234,
        ..Default::default()
    };
    meter.observe(
        counts(0, 220),
        counts(0, 220),
        (0..220).map(row).collect(),
        &mut recent,
    );
    meter.report(&mut t, SECOND);
    assert_eq!(recent.len(), 220);
    assert_eq!(t.down.direct, 220);
    meter.observe(counts(0, 220), counts(0, 220), vec![row(0)], &mut recent);
    assert_eq!(recent.len(), 1 + RECENT_LIMIT);
    assert!(recent[0].active && !recent[1].active);
    assert_eq!(recent[1].id, "1");
    meter.observe(counts(3, 0), counts(4, 0), vec![row(5)], &mut recent);
    meter.report(&mut t, SECOND);
    assert_eq!(recent.len(), 1);
    assert_eq!((t.up.proxy, t.down.proxy, t.down.direct), (3, 4, 0));
    assert_eq!(t.up_speed.total, 0);
}
