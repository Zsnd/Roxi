use super::*;

#[test]
fn legacy_profiles_and_backup_validation() -> Result<()> {
    let old = parse_link("hy2://test@one.example.org")?;
    let legacy: Settings = serde_json::from_value(serde_json::json!({"server":old}))?;
    let mut settings = legacy.normalize_saved()?;
    assert!(!settings.auto_switch && settings.backups.is_empty());
    assert!(settings.server.as_ref() == Some(&old));
    assert!(settings.select_backup(0).is_err());
    settings.backups.push(Server {
        name: "renamed".into(),
        ..old
    });
    assert!(settings.normalized().is_err());
    settings.backups = (1..Settings::MAX_SERVERS)
        .map(|n| parse_link(&format!("hy2://test@host{n}.example.org")).unwrap())
        .collect();
    settings.validate()?;
    settings
        .backups
        .push(parse_link("hy2://test@extra.example.org")?);
    assert!(settings.validate().is_err());
    settings.backups.pop();
    settings.server = None;
    assert!(settings.validate().is_err());
    Ok(())
}

#[test]
fn proxy_port_defaults_for_legacy_settings_and_round_trips() {
    let old: Settings = serde_json::from_str(r#"{"policy":"Rule","was_running":true}"#).unwrap();
    assert_eq!(old.proxy_port, 5678);
    assert!(old.was_running);
    for port in [1, 10808, 65535] {
        let s: Settings = serde_json::from_value(serde_json::json!({"proxy_port":port})).unwrap();
        assert_eq!(
            serde_json::to_value(s.normalized().unwrap()).unwrap()["proxy_port"],
            port
        );
    }
    for value in [0, -1, 65536] {
        let s = serde_json::from_value::<Settings>(serde_json::json!({"proxy_port":value}));
        assert!(!s.is_ok_and(|s| s.validate().is_ok()));
    }
}

#[test]
fn existing_profiles_enable_adaptive_by_default_but_respect_opt_out() {
    let mut profile: Settings =
        serde_json::from_str(r#"{"policy":"Rule","was_running":true}"#).unwrap();
    assert!(profile.adaptive && profile.was_running);
    profile.adaptive = false;
    let saved: Settings = serde_json::from_slice(&serde_json::to_vec(&profile).unwrap()).unwrap();
    assert!(!saved.adaptive);
    assert!(saved.was_running);
}
#[test]
fn protected_cidrs_never_become_shadowed_manual_rules() {
    for addr in [
        "100.64.0.0/10",
        "100.127.255.255",
        "224.1.2.3",
        "255.255.255.255",
        "::",
        "ff02::1",
    ] {
        let mut r = rule(RuleKind::Cidr, addr);
        r.exit = Exit::Proxy;
        assert!(r.normalized().is_err(), "{addr}");
    }
    for addr in [
        "100.63.255.255",
        "100.128.0.0",
        "100.0.0.0/8",
        "0.0.0.0/0",
        "::/0",
    ] {
        assert!(rule(RuleKind::Cidr, addr).normalized().is_ok(), "{addr}");
    }
}
fn rule(kind: RuleKind, value: &str) -> Rule {
    Rule {
        kind,
        value: value.to_owned(),
        ..Default::default()
    }
}
#[test]
fn verifies_explicit_certificate_pins() {
    let pin = vec!["AB"; 32].join(":");
    let link = format!("hy2://auth@example.test/?insecure=1&pinSHA256={pin}");
    assert_eq!(parse_link(&link).unwrap().fingerprint, "ab".repeat(32));
    assert!(parse_link("hy2://auth@example.test/?pinSHA256=123&insecure=1").is_err());
    assert!(parse_link("hy2://auth@example.test/?pinSHA256=:::&insecure=1").is_err());
}
#[test]
fn links() {
    let s=parse_link("hy2://a%40b%3Ax@[2001:db8::42]/?sni=EXAMPLE.org&obfs=salamander&obfs-password=x%26y#%E6%B5%8B%E8%AF%95").unwrap();
    assert_eq!(
        (&*s.host, s.port, &*s.name, &*s.sni),
        ("2001:db8::42", 443, "测试", "example.org")
    );
    assert_eq!((&*s.password, &*s.obfs_password), ("a@b:x", "x&y"));
    assert_eq!(
        parse_link("hysteria2://user:pass@demo.org:8888")
            .unwrap()
            .password,
        "user:pass"
    );
}
#[test]
fn refuses_lossy_import() {
    for params in [
        "?sni=a&sni=b",
        "?insecure=1",
        "?obfs=salamander",
        "?pinSHA256=test",
        "?future=1",
        "?x=%xx",
    ] {
        let raw = format!("hy2://TOPSECRET@test.org/{params}");
        let e = parse_link(&raw).err().unwrap().to_string();
        assert!(!e.contains("TOPSECRET"));
    }
    for url in [
        "https://host",
        "hy2://host",
        "hy2://x@a:0",
        "hy2://x@a:90000",
        "hy2://x@host/extra",
    ] {
        assert!(parse_link(url).is_err());
    }
}
#[test]
fn renamed_client_rules_cannot_redirect_or_break_the_saved_profile() {
    use RuleKind::*;
    for item in [
        rule(ProcessName, "Roxi.exe"),
        rule(ProcessPath, r"C:\Apps\ROXI.EXE"),
        rule(ProcessName, "mihomo.exe"),
        rule(ProcessPath, r"C:\old\routex.exe"),
    ] {
        assert!(item.validate().is_err(), "{:?}", item.kind);
    }
    let old = Settings {
        rules: vec![
            rule(ProcessName, "Roxi.exe"),
            rule(ProcessPath, r"C:\Tools\roxi.exe"),
            rule(ProcessName, "firefox.exe"),
        ],
        ..Default::default()
    };
    let migrated = old.normalize_saved().unwrap();
    assert_eq!(migrated.rules.len(), 3);
    assert_eq!(
        ordered_rules(&migrated.rules),
        vec![rule(ProcessName, "firefox.exe")]
    );
    assert_eq!(migrated.normalized().unwrap().rules, migrated.rules);
}
#[test]
fn canonical_rules_and_conflicts() {
    use RuleKind::*;
    let mut s = Settings {
        rules: vec![rule(Suffix, ".Example.org"), rule(Suffix, "*.example.org.")],
        ..Default::default()
    };
    assert!(s.validate().is_err());
    s.rules = vec![rule(Cidr, "1.1.1.1"), rule(Cidr, "1.1.1.1/32")];
    assert!(s.validate().is_err());
    for r in [
        rule(Cidr, "::1"),
        rule(Cidr, "10.1.2.3/16"),
        rule(Domain, "localhost"),
        rule(ProcessName, "app.exe,DIRECT"),
        rule(Domain, ".invalid"),
        rule(ProcessPath, "app.exe"),
    ] {
        assert!(r.validate().is_err());
    }
    assert_eq!(
        rule(Cidr, "2001:db8::ff/64").normalized().unwrap().value,
        "2001:db8::/64"
    );
}
#[test]
fn wildcard_names_are_canonical_and_safe() {
    use RuleKind::*;
    let pattern = rule(Wildcard, " IMG-**.CDN?.例子.COM. ")
        .normalized()
        .unwrap();
    assert_eq!(pattern.value, "img-*.cdn?.xn--fsqu00a.com");
    assert_eq!(pattern.normalized().unwrap(), pattern);
    for invalid in [
        "*",
        "*.*",
        "example.com",
        "*.lan",
        "foo.*.home.arpa",
        "*.LOCAL.",
        "https://*.example.com",
        "a*.test:443",
        "**.domain.com,PROXY",
        "*.test\nMATCH",
        "*.bad..com",
        ".?test.com",
        "a*.[bc].com",
        "a*.test/path",
        "bad-.*.test",
    ] {
        assert!(rule(Wildcard, invalid).validate().is_err(), "{invalid}");
    }
    assert!(rule(Domain, "*.example.com").validate().is_err());
    assert!(
        rule(Wildcard, &format!("{}*.test", "a".repeat(63)))
            .validate()
            .is_err()
    );
    assert!(
        Settings {
            rules: vec![
                rule(Wildcard, "*.example.com"),
                rule(Wildcard, "**.Example.com.")
            ],
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    let mut disabled = rule(Wildcard, "off*.example.com");
    disabled.enabled = false;
    let ordered = ordered_rules(&[
        disabled,
        rule(Suffix, "example.com"),
        rule(Wildcard, "*.example.com"),
        rule(Domain, "img1.example.com"),
        rule(Wildcard, "img?.example.com"),
        rule(Wildcard, "im*g.example.com"),
    ]);
    assert_eq!(
        ordered.iter().map(|r| r.value.as_str()).collect::<Vec<_>>(),
        [
            "img1.example.com",
            "img?.example.com",
            "im*g.example.com",
            "*.example.com",
            "example.com"
        ]
    );
}

#[test]
fn specific_rules_first() {
    use RuleKind::*;
    let mut rules = vec![
        rule(Cidr, "1.0.0.0/8"),
        rule(Suffix, "a.net"),
        rule(Cidr, "1.1.0.0/16"),
        rule(Suffix, "b.a.net"),
        rule(Domain, "a.net"),
        rule(ProcessName, "hidden.exe"),
    ];
    rules[5].enabled = false;
    let ordered = ordered_rules(&rules);
    assert_eq!(
        ordered.iter().map(|r| r.value.as_str()).collect::<Vec<_>>(),
        ["a.net", "b.a.net", "a.net", "1.1.0.0/16", "1.0.0.0/8"]
    );
}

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
    assert!(adaptive_candidate(Policy::Rule, &c).is_some());
    for p in [Policy::Direct, Policy::Global] {
        assert!(adaptive_candidate(p, &c).is_none())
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
        assert!(adaptive_candidate(Policy::Rule, &bad).is_none());
    }
}

#[test]
fn literal_endpoints_do_not_mix_ports_or_override_rules() {
    let mut c = item();
    c.host.clear();
    c.ip = "8.8.8.8".into();
    c.port = 8443;
    assert_eq!(
        adaptive_candidate(Policy::Rule, &c).unwrap().host,
        "8.8.8.8:8443"
    );
    c.port = 443;
    assert_eq!(
        adaptive_candidate(Policy::Rule, &c).unwrap().host,
        "8.8.8.8"
    );
    c.ip = "2606:4700:4700::1111".into();
    c.port = 80;
    assert_eq!(
        adaptive_candidate(Policy::Rule, &c).unwrap().host,
        "[2606:4700:4700::1111]:80"
    );
    c.matched_default = false;
    assert!(adaptive_candidate(Policy::Rule, &c).is_none());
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
        assert!(adaptive_candidate(Policy::Rule, &c).is_none(), "{ip}");
    }
    c.host = "mirror.example.com".into();
    assert_eq!(
        adaptive_candidate(Policy::Rule, &c).unwrap().host,
        "mirror.example.com:80"
    );
}
