use super::*;
use crate::model::{
    Capture, Connection, Exit, NodeHealth, Policy, Rule, RuleKind, Server, Snapshot, UpdateIssue,
};

fn fixture() -> Settings {
    Settings {
        server: Some(Server {
            name: "SecretLabel".into(),
            host: "sensitive.example.org".into(),
            password: "SecretPassword".into(),
            sni: "sni.example.org".into(),
            obfs: "salamander".into(),
            obfs_password: "SecretObfs".into(),
            ..Default::default()
        }),
        rules: vec![Rule {
            kind: RuleKind::ProcessPath,
            value: r"C:\Users\PrivateUser\editor.exe".into(),
            exit: Exit::Proxy,
            enabled: true,
        }],
        capture: Capture::Tun,
        proxy_port: 7891,
        policy: Policy::Global,
        adaptive: false,
        autostart: true,
        was_running: true,
        backups: vec![Server {
            host: "spare.example.org".into(),
            password: "SparePassword".into(),
            ..Default::default()
        }],
        auto_switch: true,
    }
}

#[test]
fn diagnostics_export_only_allowlisted_fields_and_match_preview() -> Result<()> {
    let mut state = Snapshot {
        settings: fixture(),
        message: "无法连接节点 SecretPassword @sensitive.example.org 203.0.113.14".into(),
        error: true,
        last_repair: Some(false),
        admin: true,
        update_issue: Some(UpdateIssue::Load),
        update_status: "SecretUpdate".into(),
        node_ping: "SecretPing".into(),
        exit_delay: "SecretUrl".into(),
        rules_version: "2026-12-25 · 01234567".into(),
        active_rules: Some("内置 2026-12-24 · 8b754943".into()),
        recent: vec![Connection {
            host: "visited.example.org".into(),
            process: "SecretApp".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    state.last_error = Some(classify(&state.message));
    state.error = false;
    state.route_preview = Some(("visited.example.org".into(), "SecretRoute".into()));
    for _ in 0..20 {
        state.record("网络已变化");
        state.record("网络已变化");
        state.record("规则加载成功");
    }
    assert_eq!(state.timeline.len(), 32);
    assert_eq!(state.timeline[0].1, "网络已变化");
    state.connectivity = Some(crate::model::Connectivity {
        health: NodeHealth::Reconnected(123),
        dns: Some([Some(1), None]),
        https: [None, Some(29)],
    });
    let preview = diagnostics(&state);
    for item in [
        "Roxi",
        env!("CARGO_PKG_VERSION"),
        "TUN",
        "全局代理",
        "节点连接",
        "修复失败",
        "01234567",
        "8b754943",
        "加载失败",
        "+0 秒　网络已变化",
        "新建连接认证通过 123 ms，已自动重连",
        "A 1 条 · AAAA 查询失败",
        "Google 未通过 · Cloudflare 29 ms",
    ] {
        assert!(preview.contains(item), "missing {item}");
    }
    for secret in [
        "Secret",
        "example.org",
        "PrivateUser",
        "editor.exe",
        "203.0.113.14",
        "无法连接节点",
    ] {
        assert!(!preview.contains(secret));
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("诊断.txt");
    state.active_rules = Some("内置 2026-12-24 · 8b754943\nSecretHeader".into());
    state.rules_version = "sensitive.example.org".into();
    state.message = "SecretMessage".into();
    state.last_error = Some(classify(&state.message));
    let fresh = diagnostics(&state);
    assert!(!fresh.contains("Secret") && !fresh.contains("example.org"));
    write_file(&path, Kind::Diagnostic, preview.as_bytes())?;
    assert_eq!(fs::read(&path)?, preview.as_bytes());
    Ok(())
}

#[test]
fn backup_protects_credentials_and_preserves_local_startup_and_stats() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("配置.roxi");
    let saved = fixture();
    let current = Settings::default();
    let stats = d.path().join("traffic-v1.dpapi");
    let counts = platform::protect(b"traffic fixture")?;
    fs::write(&stats, &counts)?;
    let data = encrypt(&saved)?;
    for secret in [
        "sensitive.example.org",
        "spare.example.org",
        "SparePassword",
        "SecretPassword",
        "SecretObfs",
        "PrivateUser",
    ] {
        assert!(!data.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
    write_file(&path, Kind::Backup, &data)?;
    let restored = load(&path, &current)?;
    let mut expected = saved.clone();
    expected.autostart = false;
    expected.was_running = false;
    assert!(restored == expected);
    assert!(load(&path, &saved)? == saved);
    let mut legacy: serde_json::Value = serde_json::from_slice(&platform::unprotect(&data)?)?;
    legacy.as_object_mut().unwrap().remove("proxy_port");
    legacy.as_object_mut().unwrap().remove("backups");
    legacy.as_object_mut().unwrap().remove("auto_switch");
    fs::write(&path, platform::protect(&serde_json::to_vec(&legacy)?)?)?;
    assert_eq!(load(&path, &saved)?.proxy_port, saved.proxy_port);
    assert_eq!(load(&path, &current)?.proxy_port, 5678);
    assert!(!load(&path, &saved)?.auto_switch && load(&path, &saved)?.backups.is_empty());
    assert_eq!(fs::read(&stats)?, counts);
    Ok(())
}

#[test]
fn wrong_profile_corrupt_or_oversized_backup_never_restores() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("data.roxi");
    let current = Settings::default();
    let valid = encrypt(&fixture())?;
    let mut tampered = valid.clone();
    tampered[valid.len() / 2] ^= 1;
    let unrelated = platform::protect(&serde_json::to_vec(&fixture())?)?;
    for input in [
        tampered,
        valid[..16].to_vec(),
        unrelated,
        b"SecretPassword".to_vec(),
        vec![0; LIMIT as usize + 1],
    ] {
        fs::write(&path, input)?;
        let error = load(&path, &current)
            .err()
            .expect("invalid backup accepted");
        assert!(!format!("{error:#}").contains("SecretPassword"));
    }
    let mut invalid = fixture();
    invalid.server.as_mut().unwrap().password.clear();
    assert!(encrypt(&invalid).is_err());
    Ok(())
}

#[test]
fn export_never_replaces_existing_files_or_writes_other_types() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("safe.roxi");
    write_file(&path, Kind::Backup, b"first")?;
    assert!(write_file(&path, Kind::Backup, b"second").is_err());
    assert_eq!(fs::read(&path)?, b"first");
    for name in [
        "settings.dpapi",
        "traffic-v1.dpapi",
        "x.exe",
        "a.txt:file.roxi",
        "network-v1.dpapi:foo.txt",
    ] {
        let candidate = dir.path().join(name);
        for kind in [Kind::Backup, Kind::Diagnostic] {
            assert!(write_file(&candidate, kind, b"unexpected").is_err());
        }
    }
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn rejects_unknown_formats_missing_node_and_conflicting_or_invalid_settings() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("config.roxi");
    let config = fixture();
    let plain = platform::unprotect(&encrypt(&config)?)?;
    let original: serde_json::Value = serde_json::from_slice(&plain)?;
    assert_eq!(original["format"], FORMAT);
    assert!(original.get("autostart").is_none() && original.get("was_running").is_none());
    for case in 0..6 {
        let mut edited = original.clone();
        match case {
            0 => edited["format"] = "Roxi/config/unsupported".into(),
            1 => edited["server"]["password"] = "".into(),
            2 => edited["rules"] = serde_json::json!([original["rules"][0], original["rules"][0]]),
            3 => edited["was_running"] = true.into(),
            4 => edited["proxy_port"] = 0.into(),
            _ => {
                edited.as_object_mut().unwrap().remove("server");
            }
        }
        fs::write(&path, platform::protect(&serde_json::to_vec(&edited)?)?)?;
        let error = load(&path, &config)
            .err()
            .expect("accepted a malformed archive");
        assert!(!format!("{error:#}").contains("Secret"));
    }
    let blank = Settings::default();
    fs::write(&path, encrypt(&blank)?)?;
    assert!(load(&path, &blank)? == blank);
    Ok(())
}

#[test]
fn classifies_recovery_and_network_status_without_claiming_probe_success() {
    let mut s = Snapshot {
        last_repair: Some(true),
        recovery: true,
        node_health: Some(NodeHealth::Failed),
        traffic_read_only: true,
        error: true,
        message: "TUN 网卡不存在 PrivateUser".into(),
        ..Default::default()
    };
    let report = diagnostics(&s);
    assert!(report.contains("待恢复") && report.contains("网络接管"));
    assert!(report.contains("只读") && report.contains("修复成功"));
    assert!(!report.contains("PrivateUser"));
    s.recovery = false;
    assert!(diagnostics(&s).contains("节点异常"));
    s.node_health = None;
    assert!(diagnostics(&s).contains("未检测"));
}
