use roxi_adaptive::Bridge;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

fn parse(text: String) -> Value {
    serde_json::from_str(&text).expect("JSON response")
}
fn discovery(generation: u64) -> Value {
    json!({"generation":generation,"states":[{"host":"cdn.example.com","process":"org.roxi.player","mode":"observe","remaining":0,"failed":false,"connectionId":"one","slot":11,"pin":"8.8.8.8","family":"v4"}],"samples":[]})
}
fn seed(scope: &str) -> String {
    json!({"scope":scope,"format":1,"rows":[{"host":"cdn.example.com","process":"org.roxi.player","pin":"8.8.8.8","family":"v4","expiresMs":0}]}).to_string()
}
fn receipt(generation: u64) -> String {
    json!({"generation":generation,"revoked":[]}).to_string()
}

#[test]
fn tick_withdrawal_reaches_storage_once_even_after_the_observation_slot_evicted() {
    let mut bridge = Bridge::default();
    bridge.begin("wifi", &seed("wifi"));
    let report = json!({
        "generation":1, "samples":[], "states":[],
        "revoked":[{"host":"cdn.example.com","process":"org.roxi.player"}]
    })
    .to_string();
    let first = parse(bridge.tick(&report, ""));
    assert_eq!(first["memory"], "");
    let next = parse(bridge.tick(&report, ""));
    assert!(next.get("memory").is_none());
    assert_eq!(parse(bridge.close(&receipt(1)))["memory"], "");
}

#[test]
fn invalid_memory_or_unacknowledged_shutdown_never_replays_a_direct_grant() {
    let mut bridge = Bridge::default();
    let invalid = seed("wifi").replace("8.8.8.8", "192.168.0.7");
    let unknown = seed("wifi").replace("\"format\":1", "\"format\":2");
    for bad in [invalid.as_str(), unknown.as_str(), "broken"] {
        let opened = parse(bridge.begin("wifi", bad));
        assert_eq!(opened["publish"]["remembered"], json!([]));
        assert_eq!(parse(bridge.close(""))["memory"], "");
    }
    for invalid in [receipt(100), "{}".to_owned(), String::new()] {
        let opened = parse(bridge.begin("wifi", &seed("wifi")));
        assert_eq!(opened["publish"]["remembered"].as_array().unwrap().len(), 1);
        assert_eq!(parse(bridge.close(&invalid))["memory"], "");
    }
}

#[test]
fn generation_drain_and_switch_keep_only_the_right_networks_decisions() {
    let mut b = Bridge::default();
    let first = parse(b.begin("wifi-nodeA", &seed("wifi-nodeA")));
    assert_eq!(first["generation"], 1);
    assert_eq!(first["publish"]["remembered"].as_array().unwrap().len(), 1);
    assert_eq!(first["publish"]["automatic"], true);
    assert_eq!(first["publish"]["choices"], json!([]));
    assert!(parse(b.begin("mobile", "")).get("error").is_some());
    let closed = parse(b.close(&receipt(1)));
    assert_eq!(closed["scope"], "wifi-nodeA");
    let cached = closed["memory"].as_str().unwrap();
    let second = parse(b.begin("mobile", cached));
    assert_eq!(second["generation"], 3);
    assert_eq!(second["publish"]["remembered"], json!([]));
    assert_eq!(parse(b.close(""))["memory"], "");
    let third = parse(b.begin("wifi-nodeA", cached));
    assert_eq!(third["generation"], 5);
    assert_eq!(third["publish"]["remembered"].as_array().unwrap().len(), 1);
    let drain =
        json!({"generation":5,"revoked":[{"host":"cdn.example.com","process":"org.roxi.player"}]});
    assert_eq!(parse(b.close(&drain.to_string()))["memory"], "");
}
#[test]
fn stale_generation_cannot_drive_choices_or_cancel_a_live_probe() {
    let mut b = Bridge::default();
    b.begin("wifi", "");
    assert!(
        parse(b.tick(&discovery(39).to_string(), ""))
            .get("error")
            .is_some()
    );
    let observed = discovery(1).to_string();
    let first = parse(b.tick(&observed, ""));
    assert_eq!(
        first["probe"],
        json!({"generation":1,"host":"cdn.example.com","connectionId":"one"})
    );
    assert!(first.get("publish").is_none());
    let mut success = json!({"generation":39,"direct":{"status":"ok","elapsedMs":20},"hy2":{"status":"ok","elapsedMs":300}});
    assert!(
        parse(b.tick(&observed, &success.to_string()))
            .get("publish")
            .is_none()
    );
    success["generation"] = 1.into();
    let advance = parse(b.tick(&observed, &success.to_string()));
    assert_eq!(advance["views"][0]["mode"], "trial");
    assert_eq!(advance["views"][0]["directMs"], 20);
    assert_eq!(advance["views"][0]["proxyMs"], 300);
    assert_eq!(advance["publish"]["choices"][0]["mode"], "trial");
    assert!(advance.get("memory").is_none());
    assert_eq!(parse(b.close(&receipt(1)))["memory"], "");
}

#[test]
fn unknown_or_private_targets_never_become_probe_candidates() {
    let mut b = Bridge::default();
    b.begin("wifi", "");
    for (host, app) in [
        ("printer.lan", "com.sample"),
        ("8.8.8.8", "未知"),
        ("192.168.0.3", "com.sample"),
    ] {
        let mut row = discovery(1);
        row["states"][0]["host"] = host.into();
        row["states"][0]["process"] = app.into();
        let v = parse(b.tick(&row.to_string(), ""));
        assert_eq!(v["views"], json!([]));
        assert!(v.get("probe").is_none());
    }
    assert!(parse(b.tick("private-data", "")).get("error").is_some());
    assert!(!b.tick("private-data", "").contains("private-data"));
    assert_eq!(parse(b.close("garbage"))["memory"], "");
    assert!(
        parse(b.tick(&discovery(1).to_string(), ""))
            .get("error")
            .is_some()
    );
}

#[test]
fn confirmed_delivery_survives_restart_and_sustained_slowdown_withdraws_it() {
    let mut b = Bridge::default();
    b.begin("wifi", "");
    let mut host = discovery(1);
    let success = json!({"generation":1,"direct":{"status":"ok","elapsedMs":20},"hy2":{"status":"ok","elapsedMs":300}});
    b.tick(&host.to_string(), "");
    b.tick(&host.to_string(), &success.to_string());
    host["states"][0]["mode"] = "trial".into();
    host["states"][0]["trialId"] = 1.into();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    for i in 0..6 {
        let direct = i >= 3;
        let start = now - 30_000 + i * 4000;
        host["samples"].as_array_mut().unwrap().push(json!({
            "id":i.to_string(),"exit": if direct {"DIRECT"} else {"HY2"},"startMs":start,"endMs":start+1000,"t64Ms":100,"t512Ms":300,
            "bps":if direct {8_000_000} else {800_000},"bytes":5_242_880,"trialId":if direct {1} else {0},
            "host":"cdn.example.com","process":"org.roxi.player","family":"v4"
        }));
    }
    let direct = parse(b.tick(&host.to_string(), ""));
    assert_eq!(direct["publish"]["choices"][0]["mode"], "direct");
    assert_eq!(direct["publish"]["choices"][0]["ttlSecs"], 0);
    assert!(!direct["memory"].as_str().unwrap().is_empty());
    let drained = parse(b.close(&receipt(1)));
    let reopened = parse(b.begin("wifi", drained["memory"].as_str().unwrap()));
    assert_eq!(
        reopened["publish"]["remembered"].as_array().unwrap().len(),
        1
    );
    let mut restored = discovery(3);
    restored["states"][0]["mode"] = "direct".into();
    restored["states"][0]["trialId"] = 2.into();
    restored["states"][0]["slowBps"] = 100_000.into();
    let check = parse(b.tick(&restored.to_string(), ""));
    assert_eq!(check["views"][0]["rechecking"], true);
    assert!(check.get("publish").is_none());
    restored["states"][0]["checkBps"] = 1_000_000.into();
    let fallback = parse(b.tick(&restored.to_string(), ""));
    assert_eq!(fallback["publish"]["choices"][0]["mode"], "observe");
    assert_eq!(fallback["memory"], "");
    assert_eq!(fallback["views"][0]["cooling"], true);
}
