use super::*;

#[test]
fn port_requires_an_unsigned_nonzero_decimal() {
    assert_eq!(port_number(" 1 "), Some(1));
    assert_eq!(port_number("65535"), Some(65535));
    for text in ["", "0", "65536", "-1", "+5678", "0x50", "12 34", "１２３"] {
        assert_eq!(port_number(text), None, "{text}");
    }
}

#[test]
fn ping_is_available_without_proxy_but_diagnosis_requires_a_running_route() {
    let mut state = Snapshot::default();
    assert!(!can_measure(&state));
    state.settings.server = Some(Server::default());
    assert!(can_measure(&state));
    assert!(!can_diagnose(&state));
    state.recovery = true;
    assert!(!can_measure(&state));
    state.recovery = false;
    state.connected = true;
    state.settings.policy = Policy::Direct;
    assert!(can_measure(&state));
    assert!(!can_diagnose(&state));
    state.settings.policy = Policy::Rule;
    assert!(can_diagnose(&state));
    state.diagnosing = true;
    assert!(!can_measure(&state));
    assert!(!can_diagnose(&state));
}

#[test]
fn distinguish_handshake_dns_and_https_results() {
    let state = Snapshot {
        connected: true,
        settings: Settings {
            server: Some(Server::default()),
            ..Settings::default()
        },
        ..Snapshot::default()
    };
    let mut report = Connectivity {
        health: NodeHealth::Healthy(10),
        dns: Some([Some(1), Some(0)]),
        https: [Some(18), Some(19)],
    };
    let result = |r| check_heading(&state, Some(r));
    assert!(!result(report).1);
    report.https[1] = None;
    assert!(result(report).0.contains("部分出口"));
    report.dns = Some([None, Some(0)]);
    assert!(result(report).0.contains("DNS"));
    report.https = [None, None];
    report.health = NodeHealth::CurrentOnly;
    assert!(result(report).0.contains("新建连接"));
    report.health = NodeHealth::Failed;
    assert!(result(report).0.contains("暂时不可用"));
    report.health = NodeHealth::Unavailable;
    assert!(result(report).0.contains("无法读取"));
}

#[test]
fn a_new_probe_can_invalidate_a_manual_report_without_another_manual_check() {
    let state = Snapshot {
        node_health: Some(NodeHealth::Healthy(20)),
        ..Snapshot::default()
    };
    assert!(probe_changed(&state, NodeHealth::Failed));
    assert!(probe_changed(&state, NodeHealth::CurrentOnly));
    assert!(!probe_changed(&state, NodeHealth::Healthy(32)));
    assert!(!probe_changed(&state, NodeHealth::Reconnected(93)));
}
