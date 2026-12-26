// Go TestRoxiDownload captured these real transfers with the faster
// handshake on the slower path. Feed the snapshots through the same state
// machine as a live session, without granting individual hosts.
#[test]
fn download_reports_from_both_capture_types_drive_new_choices() {
    let records: [Report; 2] =
        serde_json::from_str(include_str!("../../tests/fixtures/loopback.json")).unwrap();
    let now = Instant::now();
    for (mut report, direct_faster) in records.into_iter().zip([false, true]) {
        report.states[0].slot = 1;
        let mut lab = Lab::default();
        lab.begin();
        let mut baseline = report.clone();
        baseline.samples.truncate(3);
        assert!(!lab.observe(baseline.clone(), now, 3000));
        let times = if direct_faster {
            pairs(180, 60)
        } else {
            pairs(60, 180)
        };
        lab.entries[0].pairs = times.into_iter().map(|p| (now, p)).collect();
        assert!(lab.observe(baseline, now, 3000));
        assert_eq!(lab.choices()[0].mode, Mode::Trial);
        assert!(lab.observe(report.clone(), now, 3000));
        let v = &lab.views(now)[0];
        assert_eq!(v.comparison.stage, Stage::Download);
        assert_eq!(
            v.mode,
            if direct_faster {
                Mode::Direct
            } else {
                Mode::Observe
            }
        );
        assert_eq!(
            v.advice,
            if direct_faster {
                Advice::Direct
            } else {
                Advice::Proxy
            }
        );
        if !direct_faster {
            assert!(!lab.observe(report, now + Duration::from_secs(1), 4000));
            assert!(lab.views(now)[0].cooling);
        }
    }
}

#[test]
fn frequently_used_host_keeps_progress_when_new_domains_keep_arriving() {
    let mut lab = Lab::default();
    lab.begin();
    let at = Instant::now();
    let mut r = discovered();
    let hot = r.states[0].clone();
    let mut first_visits = HashSet::new();
    for n in 0..=120 {
        let now = at + Duration::from_secs(5 * n);
        r.states[0].connection_id = format!("hot-{n}");
        if n > 0 {
            r.states.push(State {
                host: format!("cold-{n}.example.org"),
                slot: 100 + n,
                connection_id: format!("cold-{n}"),
                ..hot.clone()
            });
        }
        lab.observe(r.clone(), now, 0);
        if let Some(job) = lab.schedule(now) {
            if job.target.host != hot.host {
                first_visits.insert(job.target.host.clone());
            }
            lab.finish(&job, pairs(100, 200)[0], now);
        }
    }
    assert!(first_visits.len() >= 100);
    assert_eq!(lab.views(at + Duration::from_secs(600))[0].tested, 5);
}

#[test]
fn changed_cdn_addresses_only_reset_their_own_evidence() {
    let mut lab = Lab::default();
    lab.begin();
    let at = Instant::now();
    let mut r = discovered();
    r.samples = series(8_000_000, 800_000)[..3].to_vec();
    lab.observe(r.clone(), at, 14_000);
    lab.entries[0].pairs = pairs(70, 180).into_iter().map(|p| (at, p)).collect();
    lab.observe(r.clone(), at, 14_000);
    r.samples = series(8_000_000, 800_000);
    lab.observe(r.clone(), at, 14_000);
    r.states[0].mode = Mode::Direct;
    assert_eq!(lab.views(at)[0].mode, Mode::Direct);
    for i in 1..=3 {
        let now = at + Duration::from_secs(i * 5);
        r.states.push(State {
            host: format!("cdn-{i}.example.org"),
            slot: 20 + i,
            connection_id: format!("c{i}"),
            ..discovered().states.remove(0)
        });
        lab.observe(r.clone(), now, 14_000);
        let job = lab.schedule(now).unwrap();
        lab.entries[i as usize]
            .pairs
            .push_back((now, pairs(60, 150)[0]));
        let pair: Pair = serde_json::from_value(serde_json::json!({
            "generation":1, "direct":{"status":"changed"}, "hy2":{"status":"changed"}
        }))
        .unwrap();
        lab.finish(&job, pair, now);
        assert_eq!(lab.views(now)[i as usize].tested, 0);
    }
    let now = at + Duration::from_secs(16);
    lab.observe(r, now, 30_000);
    assert_eq!(lab.views(now)[0].mode, Mode::Direct);
    assert_eq!(lab.views(now)[0].tested, 5);
    assert!(lab.blocked_until.is_none());
}
#[test]
fn single_validated_pair_and_real_transfer_allow_fast_trial() {
    let mut lab = Lab::default();
    lab.begin();
    let at = Instant::now();
    let mut r = discovered();
    r.samples = vec![observation(2000, "HY2", 800_000)];
    assert!(!lab.observe(r.clone(), at, 4000));
    let job = lab.schedule(at).unwrap();
    lab.finish(&job, pairs(70, 180)[0], at);
    assert!(lab.observe(r, at + Duration::from_secs(1), 5000));
    assert_eq!(lab.choices()[0].mode, Mode::Trial);
}

#[test]
fn literal_endpoints_do_not_mix_ports_or_override_rules() {
    let mut c = item();
    c.host.clear();
    c.ip = "8.8.8.8".into();
    c.port = 8443;
    assert_eq!(candidate(Policy::Rule, &c).unwrap().host, "8.8.8.8:8443");
    c.port = 443;
    assert_eq!(candidate(Policy::Rule, &c).unwrap().host, "8.8.8.8");
    c.ip = "2606:4700:4700::1111".into();
    c.port = 80;
    assert_eq!(
        candidate(Policy::Rule, &c).unwrap().host,
        "[2606:4700:4700::1111]:80"
    );
    c.matched_default = false;
    assert!(candidate(Policy::Rule, &c).is_none());
    c.matched_default = true;
    for ip in [
        "127.0.0.1",
        "::1",
        "198.18.0.12",
        "192.168.0.45",
        "fc00::2",
        "::ffff:192.168.0.1",
        "100.64.2.2",
        "203.0.113.1",
    ] {
        c.ip = ip.into();
        assert!(candidate(Policy::Rule, &c).is_none(), "{ip}");
    }
    c.host = "mirror.example.com".into();
    assert_eq!(
        candidate(Policy::Rule, &c).unwrap().host,
        "mirror.example.com:80"
    );
}
#[test]
fn two_clean_transfers_can_confirm_a_large_advantage() {
    let v = series(8_000_000, 800_000);
    assert_eq!(assess(&[v[0].clone(), v[3].clone()]).advice, Advice::Hold);
    assert_eq!(
        assess(&[v[0].clone(), v[1].clone(), v[3].clone(), v[4].clone()]).advice,
        Advice::Direct
    );
}
#[test]
fn confirmed_result_survives_the_sample_window_but_not_a_direct_failure() {
    let mut a = Lab::default();
    a.begin();
    let at = Instant::now();
    let mut r = discovered();
    r.states[0] = serde_json::from_value(serde_json::json!({
        "host":item().host,"process":item().process,"connectionId":"one","slot":11,
        "family":"unknown","pin":"8.8.8.8","mode":"observe","remaining":0,"failed":false
    }))
    .unwrap();
    r.samples = series(8_000_000, 800_000)[..3].to_vec();
    a.observe(r.clone(), at, 14_000);
    a.entries[0].pairs = pairs(70, 180).into_iter().map(|p| (at, p)).collect();
    assert!(a.observe(r.clone(), at, 14_000));
    r.samples = series(8_000_000, 800_000);
    assert!(a.observe(r.clone(), at, 14_000));
    assert_eq!(a.choices()[0].mode, Mode::Direct);
    r.states[0].mode = Mode::Direct;
    r.samples.clear();
    let later = at + Duration::from_secs(86400 * 730);
    assert!(!a.observe(r.clone(), later, 63_072_014_000));
    assert_eq!(a.choices()[0].mode, Mode::Direct);
    assert_eq!(a.choices()[0].ttl_secs, 0);
    r.states[0].failed = true;
    assert!(a.observe(r, later + Duration::from_secs(1), 63_072_015_000));
    assert_eq!(a.choices()[0].mode, Mode::Observe);
}
#[test]
fn small_page_has_its_own_comparison_and_cannot_replace_a_download() {
    let mut r = discovered();
    r.samples = serde_json::from_value(serde_json::json!([
        {"id":"a","exit":"HY2","startMs":1,"endMs":400,"t4Ms":330,"family":"v4","bytes":9000},
        {"id":"b","exit":"DIRECT","startMs":800,"endMs":900,"t4Ms":40,"family":"v4","bytes":8000},
        {"id":"c","exit":"DIRECT","startMs":1200,"endMs":1300,"t4Ms":35,"family":"v4","bytes":8000}
    ]))
    .unwrap();
    assert_eq!(assess(&r.samples).advice, Advice::Direct);
    r.samples.extend(series(800_000, 8_000_000));
    assert_eq!(assess(&r.samples).advice, Advice::Proxy);
}
#[test]
fn passive_ip_uses_application_traffic_and_no_synthetic_handshake() {
    let mut a = Lab::default();
    a.begin();
    let at = Instant::now();
    let mut r = discovered();
    r.states[0] = serde_json::from_value(serde_json::json!({
        "host":"8.8.8.8:8090","process":item().process,"connectionId":"one","slot":11,
        "family":"v4","pin":"8.8.8.8","mode":"observe","remaining":0,"failed":false
    }))
    .unwrap();
    a.observe(r.clone(), at, 4000);
    let job = a.schedule(at).unwrap();
    a.finish(&job,serde_json::from_value(serde_json::json!({"generation":1,"direct":{"status":"passive"},"hy2":{"status":"passive"}})).unwrap(),at);
    assert!(!a.observe(r.clone(), at, 4000));
    let mut data = observation(2000, "HY2", 800_000);
    data.host = "8.8.8.8:8090".into();
    data.family = "v4".into();
    r.samples.push(data);
    assert!(a.observe(r, at, 4000));
    assert_eq!(a.choices()[0].mode, Mode::Trial);
    assert_eq!(a.views(at)[0].tested, 0);
}
fn memory() -> Memory {
    Memory {
        host: item().host,
        process: item().process,
        pin: "8.8.8.8".into(),
        family: "unknown".into(),
        expires_ms: 0,
    }
}

#[test]
fn only_unexpired_legacy_records_migrate_and_stay_direct_without_visits() {
    let now = Instant::now();
    let mut lab = Lab::default();
    lab.begin();
    let mut rows = vec![Memory {
        expires_ms: 600_000,
        ..memory()
    }];
    for pin in ["10.0.0.1", "::1", "::ffff:192.168.1.6", "0.0.0.0", "bad"] {
        rows.push(Memory {
            process: format!("other-{pin}"),
            pin: pin.into(),
            ..memory()
        });
    }
    rows.push(Memory {
        expires_ms: 1000,
        host: "expired.example.org".into(),
        ..memory()
    });
    rows.push(Memory {
        expires_ms: 604_801_001,
        host: "future.example.org".into(),
        ..memory()
    });
    rows.push(Memory {
        host: "8.8.8.8:80".into(),
        pin: "9.9.9.9".into(),
        family: "v4".into(),
        ..memory()
    });
    lab.restore(rows, 1000);
    assert_eq!(lab.seeds(), &[memory()]);
    assert!(lab.choices().is_empty());
    let mut r = discovered();
    r.states[0].mode = Mode::Direct;
    r.states[0].pin = "8.8.8.8".into();
    r.states[0].family = "unknown".into();
    assert!(!lab.observe(r.clone(), now, 2000));
    assert!(lab.seeds().is_empty());
    assert_eq!(lab.choices()[0].ttl_secs, 0);
    assert_eq!(lab.memories(), vec![memory()]);
    assert!(!lab.observe(r, now + Duration::from_secs(86400 * 400), 34_560_002_000));
    assert_eq!(lab.views(now)[0].mode, Mode::Direct);
    assert_eq!(lab.memories(), vec![memory()]);
}

#[test]
fn failed_first_restored_dial_retires_the_existing_issue() {
    let mut lab = Lab::default();
    lab.begin();
    lab.restore(vec![memory()], 1000);
    let mut r = discovered();
    r.revoked.push(Target {
        host: item().host,
        process: item().process,
    });
    r.states[0] = serde_json::from_value(serde_json::json!({
        "host":item().host,"process":item().process,"slot":11,"trialId":1,
        "mode":"observe","remaining":0,"failed":true}))
    .unwrap();
    let now = Instant::now();
    lab.observe(r, now, 2000);
    assert!(lab.memories().is_empty());
    assert_eq!(lab.choices()[0].trial_id, 1);
    assert!(lab.views(now)[0].cooling);
}
#[test]
fn fast_trial_never_becomes_a_persistent_choice_on_tls_alone() {
    let mut a = Lab::default();
    a.begin();
    let now = Instant::now();
    let mut r = discovered();
    r.states[0].pin = "8.8.8.8".into();
    r.states[0].family = "unknown".into();
    a.observe(r.clone(), now, 5000);
    let j = a.schedule(now).unwrap();
    a.finish(&j, pairs(70, 220)[0], now);
    assert!(a.observe(r.clone(), now, 5000));
    assert_eq!(a.choices()[0].mode, Mode::Trial);
    assert!(a.observe(r, now, 6000));
    assert!(a.memories().is_empty());
    assert_eq!(a.choices()[0].mode, Mode::Observe);
}
#[test]
fn next_eligible_target_does_not_wait_for_a_five_second_tick() {
    let mut lab = Lab::default();
    lab.begin();
    let mut r = discovered();
    r.states.push(State {
        host: "rare.example.com".into(),
        slot: 14,
        connection_id: "b".into(),
        ..r.states[0].clone()
    });
    let at = Instant::now();
    lab.observe(r, at, 4000);
    assert_eq!(lab.schedule(at).unwrap().id, "a");
    assert!(lab.schedule(at).is_none());
    assert_eq!(lab.schedule(at + Duration::from_secs(1)).unwrap().id, "b");
}
#[test]
fn new_connection_can_trial_while_earlier_proxy_download_is_open() {
    let mut a = Lab::default();
    a.begin();
    let at = Instant::now();
    let mut r = discovered();
    r.states[0]=serde_json::from_value(serde_json::json!({
        "host":"8.8.8.8:8443","process":item().process,"connectionId":"one","slot":11,
        "family":"v4","pin":"8.8.8.8","mode":"observe","activeData":true,"remaining":0,"failed":false
    })).unwrap();
    assert!(!a.observe(r.clone(), at, 4000));
    let job = a.schedule(at).unwrap();
    a.finish(&job,serde_json::from_value(serde_json::json!({"generation":1,"direct":{"status":"passive"},"hy2":{"status":"passive"}})).unwrap(),at);
    assert!(a.observe(r, at, 5000));
    assert_eq!(a.choices()[0].mode, Mode::Trial);
    assert!(a.memories().is_empty());
}
#[test]
fn raw_ip_can_learn_on_two_fast_trials_and_reconnect_next_year() -> anyhow::Result<()> {
    use crate::{model::Server, storage::RouteCache};
    let dir = tempfile::tempdir()?;
    let node = Server {
        host: "node.example.com".into(),
        ..Default::default()
    };
    let scope = [82; 32];
    let start = Instant::now();
    let mut a = Lab::default();
    a.begin();
    let mut r = discovered();
    let key = "8.8.8.8:8443";
    r.states[0] = State {
        host: key.into(),
        family: "v4".into(),
        pin: "8.8.8.8".into(),
        ..r.states[0].clone()
    };
    let transfer = |t, name, bps| Delivery {
        host: key.into(),
        family: "v4".into(),
        ..observation(t, name, bps)
    };
    r.samples.push(transfer(2000, "HY2", 500_000));
    a.observe(r.clone(), start, 4000);
    let job = a.schedule(start).unwrap();
    let verified = Outcome {
        status: Status::Passive,
        elapsed_ms: 0,
    };
    a.finish(
        &job,
        Pair {
            generation: 1,
            direct: verified,
            hy2: verified,
        },
        start,
    );
    assert!(a.observe(r.clone(), start, 4000));
    assert_eq!(a.choices()[0].mode, Mode::Trial);
    r.states[0].mode = Mode::Trial;
    r.states[0].trial_id = 1;
    r.states[0].remaining = 2;
    r.samples.push(transfer(5000, "DIRECT", 5_000_000));
    assert!(!a.observe(r.clone(), start, 7000));
    assert!(a.memories().is_empty());
    r.states[0].remaining = 1;
    r.samples.push(transfer(8000, "DIRECT", 6_000_000));
    assert!(a.observe(r.clone(), start, 10_000));
    assert_eq!(a.choices()[0].mode, Mode::Direct);
    r.states[0].mode = Mode::Direct;
    r.states[0].trial_id = 2;
    a.observe(r.clone(), start, 11_000);
    let rows = a.memories().to_vec();
    assert_eq!(rows.len(), 1);
    RouteCache::open(dir.path(), scope, &node, 11_000).checkpoint(
        dir.path(),
        rows.clone(),
        11_000,
    )?;
    drop(a);
    let day = 366 * 86_400_000i64;
    let mut next = Lab::default();
    next.begin();
    let cache = RouteCache::open(dir.path(), scope, &node, day);
    next.restore(cache.rows().to_vec(), day);
    assert_eq!(next.seeds(), &rows);
    r.samples.clear();
    r.states[0].trial_id = 1;
    r.states[0].slot = 777;
    next.observe(r.clone(), start, day);
    assert_eq!(next.views(start)[0].mode, Mode::Direct);
    assert_eq!(next.memories(), rows);
    r.states[0].failed = true;
    r.states[0].mode = Mode::Observe;
    assert!(next.observe(r, start, day + 500));
    assert!(next.memories().is_empty());
    Ok(())
}
#[test]
fn unrelated_probe_outages_do_not_revoke_a_healthy_direct_target() {
    let mut lab = Lab::default();
    lab.begin();
    let at = Instant::now();
    let mut r = discovered();
    r.states[0].pin = "8.8.8.8".into();
    r.states[0].family = "unknown".into();
    r.samples = series(8_000_000, 800_000)[..3].to_vec();
    lab.observe(r.clone(), at, 14_000);
    lab.entries[0].pairs = pairs(70, 180).into_iter().map(|p| (at, p)).collect();
    lab.observe(r.clone(), at, 14_000);
    r.samples = series(8_000_000, 800_000);
    lab.observe(r.clone(), at, 14_000);
    r.states[0].mode = Mode::Direct;
    assert_eq!(lab.views(at)[0].mode, Mode::Direct);
    for i in 1..=3 {
        let now = at + Duration::from_secs(5 * i);
        r.states.push(State {
            slot: 100 + i,
            host: format!("outage{i}.example.org"),
            connection_id: format!("id{i}"),
            ..discovered().states.remove(0)
        });
        lab.observe(r.clone(), now, 14_000);
        let job = lab.schedule(now).unwrap();
        let timeout = Outcome {
            status: Status::Timeout,
            elapsed_ms: 0,
        };
        lab.finish(
            &job,
            Pair {
                generation: 1,
                direct: timeout,
                hy2: timeout,
            },
            now,
        );
    }
    assert!(lab.blocked_until.is_some());
    lab.observe(r, at + Duration::from_secs(16), 30_000);
    assert_eq!(lab.views(at)[0].mode, Mode::Direct);
    assert_eq!(lab.memories().len(), 1);
}

#[test]
fn bounded_memory_keeps_new_decisions_and_preserves_order_on_restart() {
    let mut lab = Lab::default();
    lab.begin();
    for i in 1..=65 {
        lab.saved.save(
            Memory {
                host: format!("site{i}.example.org"),
                ..memory()
            },
            1000,
        );
    }
    let rows = lab.memories().to_vec();
    assert_eq!(rows.len(), 64);
    assert_eq!(rows[0].host, "site65.example.org");
    assert_eq!(rows[63].host, "site2.example.org");
    let mut next = Lab::default();
    next.begin();
    next.restore(rows.clone(), 63_072_000_000);
    assert_eq!(next.seeds(), rows);
}
fn discovered() -> Report {
    Report {
        generation: 1,
        states: vec![State {
            host: item().host,
            process: item().process,
            slot: 11,
            connection_id: "a".into(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
fn automatic_discovers_without_clicks_and_ignores_stale_generations() {
    let mut lab = Lab::default();
    let now = Instant::now();
    let mut r = discovered();
    assert!(!lab.observe(r.clone(), now, 0));
    assert!(lab.views(now).is_empty());
    lab.begin();
    assert!(lab.active());
    assert!(lab.choices().is_empty());
    lab.observe(r.clone(), now, 0);
    let job = lab.schedule(now).unwrap();
    assert_eq!(job.id, "a");
    lab.finish(&job, pairs(60, 180)[0], now);
    assert_eq!(lab.views(now)[0].tested, 1);
    assert!(lab.schedule(now + Duration::from_secs(45)).is_none());
    r.states[0].connection_id = "b".into();
    lab.observe(r.clone(), now, 0);
    assert!(lab.schedule(now + Duration::from_secs(25)).is_none());
    let late = lab.schedule(now + Duration::from_secs(31)).unwrap();
    r.states[0].slot = 12;
    lab.observe(r.clone(), now, 0);
    lab.finish(&late, pairs(60, 180)[0], now);
    assert_eq!(lab.views(now)[0].tested, 0);
    lab.reset();
    lab.begin();
    lab.observe(r, now, 0);
    assert!(lab.views(now).is_empty());
}

#[test]
fn repeated_short_connections_collect_evidence_and_trial_once() {
    let at = Instant::now();
    let mut a = Lab::default();
    a.begin();
    let mut r = discovered();
    for (i, pair) in pairs(90, 180).into_iter().enumerate() {
        let now = at + Duration::from_secs(i as u64 * 30);
        r.states[0].connection_id = format!("d{i}");
        assert!(!a.observe(r.clone(), now, 14_000));
        let job = a.schedule(now).unwrap();
        a.finish(&job, pair, now);
    }
    let now = at + Duration::from_secs(121);
    assert!(!a.observe(r.clone(), now, 14_000));
    r.samples = series(8_000_000, 800_000)[..3].to_vec();
    assert!(a.observe(r.clone(), now, 14_000));
    let first = a.choices()[0].clone();
    assert_eq!(
        (first.mode, first.slot, first.ttl_secs),
        (Mode::Trial, 11, 600)
    );
    r.states[0].mode = Mode::Trial;
    r.states[0].remaining = 1;
    assert!(!a.observe(r.clone(), now, 14_000));
    assert_eq!(a.views(now)[0].remaining, 1);
    r.states[0].mode = Mode::Observe;
    r.samples = series(8_000_000, 800_000);
    assert!(a.observe(r.clone(), now, 14_000));
    assert_eq!(a.choices()[0].mode, Mode::Direct);
    r.states[0].mode = Mode::Direct;
    r.samples = series(800_000, 8_000_000);
    assert!(a.observe(r.clone(), now, 14_000));
    assert_eq!(a.choices()[0].mode, Mode::Observe);
    r.states[0].mode = Mode::Observe;
    assert!(!a.observe(r, now + Duration::from_secs(5), 19_000));
    assert_eq!(a.choices()[0].mode, Mode::Observe);
}

use super::*;
use crate::model::{Exit, Policy};
fn item() -> Connection {
    Connection {
        matched_default: true,
        host: "mirror.example.com".into(),
        network: "TCP".into(),
        port: 443,
        active: true,
        process: "dl.exe".into(),
        exit: Some(Exit::Proxy),
        id: "a".into(),
        ..Default::default()
    }
}
#[test]
fn adaptive_candidate_only_default() {
    let c = item();
    assert!(candidate(Policy::Rule, &c).is_some());
    for p in [Policy::Direct, Policy::Global] {
        assert!(candidate(p, &c).is_none())
    }
    for bad in [
        Connection {
            matched_default: false,
            rule: "默认出口".into(),
            ..item()
        },
        Connection {
            host: "10.0.0.1".into(),
            ..item()
        },
        Connection {
            host: "NAS.local.".into(),
            ..item()
        },
        Connection {
            host: "router.home".into(),
            ..item()
        },
        Connection {
            host: "anything.onion".into(),
            ..item()
        },
        Connection {
            host: "mirror.999".into(),
            ..item()
        },
        Connection {
            host: "intranet".into(),
            ..item()
        },
        Connection {
            network: "UDP".into(),
            ..item()
        },
        Connection {
            active: false,
            ..item()
        },
        Connection {
            port: 8443,
            ..item()
        },
        Connection {
            exit: Some(Exit::Direct),
            ..item()
        },
    ] {
        assert!(candidate(Policy::Rule, &bad).is_none());
    }
}
fn ok(n: u32) -> Outcome {
    Outcome {
        status: Status::Ok,
        elapsed_ms: n,
    }
}
fn pairs(d: u32, p: u32) -> Vec<Pair> {
    vec![
        Pair {
            generation: 1,
            direct: ok(d),
            hy2: ok(p)
        };
        5
    ]
}
#[test]
fn adaptive_decision() {
    use Hint::*;
    for (d, p, h) in [
        (80, 180, Direct),
        (200, 250, Direct),
        (60, 100, Hold),
        (350, 400, Hold),
        (220, 75, Proxy),
    ] {
        assert_eq!(hint(&pairs(d, p)), h);
    }
    let mut a = pairs(60, 200);
    assert_eq!(hint(&a[..4]), Hold);
    a[0].direct.status = Status::Timeout;
    assert_eq!(hint(&a), Hold);
    a[1].direct.status = Status::Reset;
    assert_eq!(hint(&a), Unreliable);
    a[0].hy2.status = Status::Timeout;
    assert_eq!(hint(&a), Hold);
}
fn observation(t: i64, exit: &str, bps: u64) -> Delivery {
    Delivery {
        id: t.to_string(),
        host: "mirror.example.com".into(),
        process: "dl.exe".into(),
        exit: exit.into(),
        family: "unknown".into(),
        start_ms: t,
        end_ms: t + 1000,
        bps,
        bytes: bps,
        t64_ms: 40,
        t512_ms: 140,
        trial_id: u64::from(exit == "DIRECT"),
        ..Default::default()
    }
}
fn series(d: u64, p: u64) -> Vec<Delivery> {
    (1..=6)
        .map(|i| {
            if i <= 3 {
                observation(i * 2000, "HY2", p)
            } else {
                observation(i * 2000, "DIRECT", d)
            }
        })
        .collect()
}
#[test]
fn adaptive_delivery_requires_both_routes_and_ignores_handshake_winner() {
    let mut v = series(800_000, 8_000_000);
    assert_eq!(assess(&v[..3]).advice, Advice::Hold);
    assert_eq!(assess(&v).advice, Advice::Proxy);
    assert_eq!(assess(&series(8_000_000, 800_000)).advice, Advice::Direct);
    assert_eq!(assess(&series(5_000_000, 4_000_000)).advice, Advice::Direct);
    assert_eq!(assess(&series(4_999_999, 4_000_000)).advice, Advice::Hold);
    v[4].stalled = true;
    assert_eq!(assess(&v).advice, Advice::Hold);
    v[4].stalled = false;
    v[5].family = "v6".into();
    assert_eq!(assess(&v).advice, Advice::Hold);
}
#[test]
fn adaptive_delivery_parallel_is_one_sample() {
    let mut v = series(8_000_000, 800_000);
    v.truncate(3);
    for i in 10..18 {
        v.push(observation(i, "DIRECT", 1_000_000));
    }
    assert_eq!(assess(&v).advice, Advice::Hold);
    assert_eq!(assess(&v).direct_n, 1);
}
#[test]
fn adaptive_delivery_requires_same_phase() {
    let mut v = series(0, 0);
    for s in &mut v {
        s.t512_ms = if s.exit == "HY2" { 400 } else { 115 };
    }
    assert_eq!(assess(&v).advice, Advice::Direct);
    v[4].t512_ms = 0;
    assert_eq!(assess(&v).advice, Advice::Hold);
}

#[test]
fn tiny_responses_do_not_displace_downloads() {
    let mut v = series(8_000_000, 800_000);
    let mut tiny = observation(15_000, "HY2", 0);
    tiny.bytes = 200;
    tiny.t64_ms = 0;
    tiny.t512_ms = 0;
    v.push(tiny);
    assert_eq!(assess(&v).advice, Advice::Direct);
}

#[test]
fn automatic_trial_cannot_promote_on_old_samples_or_failed_dials() {
    let now = Instant::now();
    for (failed, expired, previous) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut a = Lab::default();
        a.begin();
        let mut r = discovered();
        r.samples = series(8_000_000, 800_000)[..3].to_vec();
        a.observe(r.clone(), now, 14_000);
        a.entries[0].pairs = pairs(60, 180).into_iter().map(|p| (now, p)).collect();
        if previous {
            a.entries[0].issue = 1;
        }
        assert!(a.observe(r.clone(), now, 14_000));
        r.samples = series(8_000_000, 800_000);
        r.states[0].failed = failed;
        // Expire evidence before promotion. A decision already confirmed
        // must not expire when the underlying sample window rolls over.
        let (at, wall) = if expired {
            (now + HISTORY, 1_814_000)
        } else {
            (now, 14_000)
        };
        assert!(a.observe(r, at, wall));
        assert_eq!(a.choices()[0].mode, Mode::Observe);
        assert!(a.views(now + if expired { HISTORY } else { Duration::ZERO })[0].cooling);
    }
}

#[test]
fn probe_selection_is_fair_when_many_targets_arrive() {
    let mut a = Lab::default();
    a.begin();
    let now = Instant::now();
    let mut r = discovered();
    let single = r.states[0].clone();
    r.states = (1..=14)
        .map(|i| State {
            slot: i,
            host: format!("s{i}.example.com"),
            ..single.clone()
        })
        .collect();
    let mut seen = HashSet::new();
    for i in 0..14 {
        let at = now + Duration::from_secs(i * 5);
        for st in &mut r.states {
            st.connection_id = format!("c{i}");
        }
        a.observe(r.clone(), at, 0);
        assert!(seen.insert(a.schedule(at).unwrap().target.host));
        assert!(a.schedule(at).is_none());
    }
    r.states.clear();
    a.observe(r, now, 0);
    assert!(a.views(now).is_empty());
}

#[test]
fn show_real_direct_samples_without_a_proxy_baseline() {
    let c = assess(&[
        observation(1000, "DIRECT", 120_000),
        observation(3000, "DIRECT", 140_000),
    ]);
    assert_eq!(c.direct_n, 2);
    assert_eq!(c.direct, 130_000);
    assert_eq!(c.proxy_n, 0);
    assert_eq!(c.advice, Advice::Hold);
}

#[test]
fn sustained_slow_direct_retires_only_for_a_clear_proxy_win() {
    for (slow, proxy, retire) in [
        (100_000, 0, false),
        (100_000, 190_000, false),
        (8_000, 24_000, false),
        (100_000, 500_000, true),
    ] {
        let mut a = Lab::default();
        let at = Instant::now();
        a.begin();
        a.restore(vec![memory()], 0);
        let r: Report = serde_json::from_value(serde_json::json!({
           "generation":a.generation,"samples":[],
           "states":[{"slot":5,"trialId":1,"host":memory().host,"process":memory().process,
           "mode":"direct","pin":"8.8.8.8","family":"unknown","remaining":0,"failed":false,
           "slowBps":slow,"checkBps":proxy}]
        }))
        .unwrap();
        assert_eq!(a.observe(r, at, 100), retire);
        assert_eq!(a.memories().is_empty(), retire);
        assert_eq!(a.views(at)[0].cooling, retire);
        assert_eq!(
            a.choices()[0].mode,
            if retire { Mode::Observe } else { Mode::Direct }
        );
    }
}

#[test]
fn revoked_target_is_removed_even_if_its_slot_no_longer_exists() {
    let mut lab = Lab::default();
    lab.begin();
    lab.restore(vec![memory()], 0);
    let r:Report=serde_json::from_value(serde_json::json!({"generation":lab.generation,"samples":[],"states":[],"revoked":[{"host":memory().host,"process":memory().process}]})).unwrap();
    lab.observe(r, Instant::now(), 10);
    assert!(lab.memories().is_empty());
}

#[test]
fn unknown_direct_slot_receives_a_withdrawal() {
    let mut a = Lab::default();
    a.begin();
    let mut r = discovered();
    r.states[0].mode = Mode::Direct;
    r.states[0].trial_id = 1;
    r.states[0].pin = "8.8.8.8".into();
    r.states[0].family = "unknown".into();
    assert!(a.observe(r, Instant::now(), 1));
    assert_eq!(a.choices()[0].mode, Mode::Observe);
}

#[test]
fn mixed_page_body_and_download_use_independent_evidence() {
    let mut large = series(8_000_000, 800_000);
    // A later subresource from this domain must not mask a real download.
    large.push(observation(15_000, "HY2", 0));
    large.push(observation(17_000, "DIRECT", 0));
    let measured = assess(&large);
    assert_eq!(measured.stage, Stage::Download);
    assert_eq!(measured.advice, Advice::Direct);

    // A single unpaired download cannot make a page comparison impossible.
    let mut mixed = vec![observation(17_000, "HY2", 9_000_000)];
    for mut page in series(0, 0) {
        page.t512_ms = 0;
        page.t64_ms = 0;
        page.t4_ms = if page.exit == "DIRECT" { 950 } else { 300 };
        mixed.push(page);
    }
    let measured = assess(&mixed);
    assert_eq!(measured.stage, Stage::Page);
    assert_eq!(measured.advice, Advice::Proxy);
}

#[test]
fn natural_recheck_compares_only_a_clear_win_in_the_same_metric() {
    for (slow_bps, check_bps, slow_ms, check_ms, retire, checking) in [
        (1_048_576, 15_728_640, 0, 0, true, false),
        (1_048_576, 1_500_000, 0, 0, false, false),
        (0, 0, 950, 300, true, false),
        (0, 0, 950, 520, false, false),
        (0, 0, 100, 35, false, false),
        (0, 0, 950, 0, false, true),
        (0, 0, 0, 0, false, false),
    ] {
        let mut lab = Lab::default();
        lab.begin();
        lab.restore(vec![memory()], 100);
        let now = Instant::now();
        let report: Report = serde_json::from_value(serde_json::json!({
            "generation":lab.generation, "samples":[],
            "states":[{"slot":1,"host":memory().host,"process":memory().process,
                "mode":"direct","pin":"8.8.8.8","family":"unknown","remaining":0,"failed":false,
                "slowBps":slow_bps,"checkBps":check_bps,"slowMs":slow_ms,"checkMs":check_ms}]
        }))
        .unwrap();
        assert_eq!(lab.observe(report, now, 1000), retire);
        assert_eq!(lab.memories().is_empty(), retire);
        assert_eq!(lab.views(now)[0].rechecking, checking);
    }
}

#[test]
fn proxy_preference_survives_slot_churn_and_expires_on_the_same_network() {
    let at = Instant::now();
    let mut lab = Lab::default();
    lab.begin();
    let mut r = discovered();
    r.samples = series(800_000, 8_000_000)[..3].to_vec();
    lab.observe(r.clone(), at, 14_000);
    let job = lab.schedule(at).unwrap();
    lab.finish(&job, pairs(75, 150)[0], at);
    assert!(lab.observe(r.clone(), at, 14_000));
    r.samples = series(800_000, 8_000_000);
    assert!(lab.observe(r.clone(), at, 14_000));
    assert!(lab.views(at)[0].cooling);
    assert!(lab.memories().is_empty());

    // The core can evict this slot and later allocate a different ID.
    lab.observe(
        Report {
            generation: 1,
            ..Default::default()
        },
        at,
        14_000,
    );
    r.samples.clear();
    r.states[0].slot = 12;
    let later = at + Duration::from_secs(1900);
    lab.observe(r.clone(), later, 1_914_000);
    assert!(lab.views(later)[0].cooling);
    assert!(lab.schedule(later).is_none());
    assert!(lab.choices().is_empty());
    r.states[0].connection_id = "new".into();
    let next = at + Duration::from_secs(3601);
    lab.observe(r, next, 3_615_000);
    assert!(lab.schedule(next).is_some());
}

#[test]
fn retries_distinguish_dns_address_dial_and_insufficient_evidence() {
    for (reason, seconds) in [("address", 30), ("dns", 60), ("dial", 300), ("", 30)] {
        let now = Instant::now();
        let mut lab = Lab::default();
        lab.begin();
        let mut r = discovered();
        r.samples.push(observation(2000, "HY2", 800_000));
        lab.observe(r.clone(), now, 4000);
        let job = lab.schedule(now).unwrap();
        lab.finish(&job, pairs(70, 170)[0], now);
        assert!(lab.observe(r.clone(), now, 4000));
        r.states[0] = serde_json::from_value(serde_json::json!({
            "slot":11,"host":item().host,"process":item().process,
            "connectionId":"two","mode":"observe","remaining":0,"failed":!reason.is_empty(),
            "reason":reason
        }))
        .unwrap();
        assert!(lab.observe(r.clone(), now, 4000));
        assert!(lab.views(now + Duration::from_secs(seconds - 1))[0].cooling);
        let next = now + Duration::from_secs(seconds);
        assert!(!lab.views(next)[0].cooling, "{reason}");
        // No authorization from obsolete TLS or trial evidence after expiry.
        r.states[0].connection_id = "three".into();
        assert!(!lab.observe(r, next, 4000));
        assert!(lab.schedule(next).is_some());
    }
}

#[test]
fn cooldown_cache_is_bounded_scoped_and_does_not_renew_from_replays() {
    let mut lab = Lab::default();
    lab.begin();
    let at = Instant::now();
    let t = candidate(Policy::Rule, &item()).unwrap();
    let mut now = at;
    for expected in [300, 600, 1200, 2400, 4800, 9600, 14400, 14400] {
        let until = lab.backoffs.record(&t, now, Cause::Dial);
        assert_eq!(until.duration_since(now), Duration::from_secs(expected));
        assert_eq!(
            lab.backoffs
                .record(&t, now + Duration::from_secs(1), Cause::Dial),
            until
        );
        now = until;
    }
    for i in 0..640 {
        let other = Target {
            host: format!("h{i}.example.com"),
            process: "browser.exe".into(),
        };
        lab.backoffs.record(&other, now, Cause::Address);
    }
    let mut original = t.clone();
    original.process = "browser.exe".into();
    original.host = "h0.example.com".into();
    assert_eq!(lab.backoffs.deadline(&original, now), None);
    let end = lab.backoffs.record(&t, now, Cause::ProxyFaster);
    for i in 0..640 {
        let other = Target {
            host: format!("s{i}.example.com"),
            process: "browser.exe".into(),
        };
        lab.backoffs.record(&other, now, Cause::Address);
    }
    assert_eq!(lab.backoffs.deadline(&t, now), Some(end));
    assert_eq!(
        lab.backoffs.deadline(
            &Target {
                process: "other.exe".into(),
                ..t.clone()
            },
            now
        ),
        None
    );
    assert!(lab.seeds().is_empty());
    lab.begin();
    assert_eq!(lab.backoffs.deadline(&t, now), None);
}

#[test]
fn old_handshake_does_not_revive_a_retired_trial_after_backoff() {
    let mut lab = Lab::default();
    lab.begin();
    let at = Instant::now();
    let mut r = discovered();
    lab.observe(r.clone(), at, 14_000);
    let job = lab.schedule(at).unwrap();
    let pair = pairs(70, 150)[0];
    lab.finish(&job, pair, at);
    let now = at + Duration::from_secs(31);
    r.states[0].connection_id = "another".into();
    lab.observe(r.clone(), now, 45_000);
    let delayed = lab.schedule(now).unwrap();
    r.samples.push(observation(41_000, "HY2", 7_000_000));
    assert!(lab.observe(r.clone(), now, 45_000));
    assert_eq!(lab.views(now)[0].mode, Mode::Trial);
    assert!(lab.observe(r.clone(), now, 45_000));
    assert!(lab.views(now)[0].cooling);
    lab.finish(&delayed, pair, now + Duration::from_secs(1));
    let later = now + Duration::from_secs(31);
    assert!(!lab.observe(r, later, 76_000));
    assert_eq!(lab.views(later)[0].mode, Mode::Observe);
}

#[test]
fn withdrawal_after_eviction_suppresses_same_target_without_recording_proxy_win() {
    let mut lab = Lab::default();
    lab.begin();
    lab.restore(vec![memory()], 0);
    let now = Instant::now();
    let mut r = discovered();
    r.revoked.push(candidate(Policy::Rule, &item()).unwrap());
    lab.observe(
        Report {
            generation: 1,
            revoked: r.revoked.clone(),
            ..Default::default()
        },
        now,
        100,
    );
    assert!(lab.memories().is_empty());
    lab.observe(r.clone(), now, 200);
    assert!(lab.views(now)[0].cooling);
    assert!(lab.schedule(now).is_none());
    let later = now + Duration::from_secs(31);
    lab.observe(r, later, 31_100);
    assert!(lab.schedule(later).is_some());
}
