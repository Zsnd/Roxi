use super::*;
use crate::model::{Exit, Rule, RuleKind, Server};
use std::{
    io::Write,
    net::{TcpStream, UdpSocket},
    os::windows::process::CommandExt,
    process::Command,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

// Exercise the original wire contract against the staged core independently
// of its new decision engine. The application never requests raw observations.
impl Core {
    fn apply_choices(&self, lab: &roxi_routing::Lab) -> Result<()> {
        self.publish_choices(&routing::Publication {
            generation: lab.generation,
            automatic: lab.active(),
            choices: lab.choices(),
            remembered: lab.seeds().to_vec(),
        })
    }
    fn observations(&self) -> Result<roxi_routing::Report> {
        Ok(self
            .request(reqwest::Method::GET, "/proxies/HY2/route-observations")
            .timeout(Duration::from_millis(900))
            .send()?
            .error_for_status()?
            .json()?)
    }
}

#[test]
fn health_reply_requires_a_confirmed_handoff() -> Result<()> {
    for (current, fresh, reconnected, expected) in [
        (true, true, false, NodeHealth::Healthy(37)),
        (true, false, false, NodeHealth::CurrentOnly),
        (false, true, true, NodeHealth::Reconnected(37)),
        (false, false, false, NodeHealth::Failed),
        (false, true, false, NodeHealth::Unavailable),
        (false, false, true, NodeHealth::Unavailable),
    ] {
        let reply = serde_json::from_value::<HealthReply>(json!({
            "current":current, "fresh":fresh, "reconnected":reconnected, "fresh_ms":37
        }))?;
        assert_eq!(reply.outcome(), expected);
    }
    assert!(serde_json::from_value::<HealthReply>(json!({"current":true})).is_err());
    Ok(())
}

#[test]
fn direct_ipv4_only_retries_until_acknowledged_and_skips_redundant_updates() {
    let mut stack = DirectIpStack::default();
    let mut sent = Vec::new();
    for (desired, response) in [
        (true, None),
        (true, Some(StatusCode::OK)),
        (true, Some(StatusCode::NO_CONTENT)),
        (true, None),
        (false, None),
        (true, Some(StatusCode::NO_CONTENT)),
        (false, Some(StatusCode::NO_CONTENT)),
        (false, None),
    ] {
        stack.sync(desired, || {
            sent.push(desired);
            response
        });
    }
    assert_eq!(sent, [true, true, true, false, true, false]);
}

#[test]
fn temporary_proxy_port_retries_when_only_udp_is_occupied() -> Result<()> {
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let addr = tcp.local_addr()?;
    let _occupied = UdpSocket::bind(addr)?;
    let (tcp, udp) = Listener::Temporary.pair_udp(tcp)?;
    assert_ne!(tcp.local_addr()?, addr);
    assert_eq!(tcp.local_addr()?, udp.local_addr()?);
    Ok(())
}

#[test]
#[ignore = "Uses only a temporary local listener and the staged core"]
fn proxy_port_is_honored_and_conflicts_never_fall_back() -> Result<()> {
    let dir = TempDir::new()?;
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = tcp.local_addr()?.port();
    let s = Settings {
        proxy_port: port,
        policy: Policy::Direct,
        ..settings()
    };
    let start = || crate::session::trial(dir.path(), &s, &|| false);
    let error = start()
        .err()
        .expect("occupied TCP port must prevent startup");
    assert!(error.to_string().contains(&port.to_string()));
    drop(tcp);
    let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, port))?;
    let error = start()
        .err()
        .expect("occupied UDP port must prevent startup");
    assert!(error.to_string().contains(&port.to_string()));
    drop(udp);
    let mut core = start()?;
    assert_eq!(core.port(), port);
    assert_ne!(core.ctl, port);
    let mut preview = crate::session::preview_change(dir.path(), &s, &|| false)?;
    assert_ne!(preview.port(), port);
    assert!(preview.alive() && core.alive());
    core.reload(&s)?;
    assert_eq!(core.port(), port);
    preview.stop();
    core.stop();
    assert_eq!(start()?.port(), port);
    Ok(())
}

#[test]
#[ignore = "Uses isolated copies of the staged core and Wintun, never starts them"]
fn verified_runtime_stays_pinned_until_the_last_consumer_exits() -> Result<()> {
    let temp = TempDir::new()?;
    let base = temp.path().join("runtime");
    fs::create_dir(&base)?;
    let exe = base.join("mihomo.exe");
    let dll = base.join("wintun.dll");
    fs::copy(runtime().join("mihomo.exe"), &exe)?;
    assert!(verified_exe_in(&base, true).is_err());
    fs::copy(runtime().join("wintun.dll"), &dll)?;
    let active = verified_exe_in(&base, true)?;
    let converter = verified_exe_in(&base, false)?;
    drop(active);
    for path in [&exe, &dll] {
        assert!(
            File::options().write(true).open(path).is_err(),
            "verified payload remained writable"
        );
        assert!(
            fs::rename(path, temp.path().join("other")).is_err(),
            "verified payload could be moved"
        );
    }
    assert!(fs::rename(&base, temp.path().join("other")).is_err());
    drop(converter);
    fs::write(&dll, b"wrong")?;
    assert!(verified_exe_in(&base, false).is_err());
    fs::remove_file(dll)?;
    fs::write(&exe, b"wrong")?;
    assert!(verified_exe_in(&base, false).is_err());
    fs::rename(&base, temp.path().join("other"))?;
    Ok(())
}

#[test]
#[ignore = "Uses a disposable directory junction and the staged core. Requires PowerShell 7"]
fn verified_runtime_rejects_a_junction_even_when_the_payload_is_valid() -> Result<()> {
    let temp = TempDir::new()?;
    let base = temp.path().join("runtime");
    let original = temp.path().join("payload");
    fs::create_dir(&original)?;
    fs::copy(runtime().join("mihomo.exe"), original.join("mihomo.exe"))?;
    drop(verified_exe_in(&original, false)?);
    let created = Command::new("pwsh.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .env("ROXI_TEST_LINK", &base)
        .env("ROXI_TEST_PAYLOAD", &original)
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "New-Item -ItemType Junction -Path $env:ROXI_TEST_LINK -Target $env:ROXI_TEST_PAYLOAD -ErrorAction Stop | Out-Null"])
        .status()?;
    ensure!(created.success() && base.is_dir(), "测试目录联接创建失败");
    assert!(verified_exe_in(&base, false).is_err());
    fs::remove_dir(&base)?;
    assert!(original.join("mihomo.exe").is_file());
    Ok(())
}

#[test]
fn extracts_real_exit_ports_and_bytes_without_counting_inner_dns() {
    let mut item = json!({"id":"a", "metadata":{"destinationPort":"443","type":"Mixed"},
        "chains":["HY2","DIRECT"],"upload":9876543210u64,"download":15});
    let c = connection(&item).unwrap();
    assert_eq!(
        (c.exit, c.port, c.uploaded, c.downloaded),
        (Some(Exit::Proxy), 443, 9876543210, 15)
    );
    assert!(c.active);
    item["chains"] = json!(["DIRECT"]);
    item["metadata"]["destinationPort"] = json!(53);
    let c = connection(&item).unwrap();
    assert_eq!((c.exit, c.port), (Some(Exit::Direct), 53));
    item["chains"] = json!(["OTHER", "HY2"]);
    assert_eq!(connection(&item).unwrap().exit, None);
    item["metadata"]["type"] = json!("Inner");
    assert!(connection(&item).is_none());
}

#[test]
fn interprets_live_connections() {
    let sample = json!({"id":"1","metadata":{"host":"site.example","network":"udp",
        "processPath":"C:\\Programs\\app.exe"},"chains":["DIRECT"],"rule":"RuleSet","rulePayload":"cn-domain"});
    let conn = connection(&sample).unwrap();
    assert_eq!(conn.chain, "直连");
    assert_eq!(conn.rule, "国内域名");
    assert!(!conn.matched_default);
    let google = connection(&json!({
        "id":"2", "rule":"RuleSet", "rulePayload":"google", "chains":["HY2"]
    }))
    .unwrap();
    assert_eq!(google.rule, "Google");
    assert_eq!(google.exit, Some(Exit::Proxy));
    assert!(!google.matched_default);
    let tracked = |kind: &str, payload: &str| {
        connection(&json!({
            "id":"real", "rule":kind, "rulePayload":payload, "chains":["HY2"]
        }))
        .unwrap()
        .matched_default
    };
    assert!(tracked("Match", ""));
    for kind in ["Domain", "ProcessName", "RuleSet", ""] {
        assert!(!tracked(kind, ""));
    }
    assert!(!tracked("Match", "roxi-adaptive"));
    assert_eq!(conn.network, "UDP");
    assert!(connection(&json!({})).is_none());
}

#[test]
#[ignore = "Authenticated loopback only. No system proxy, TUN or external endpoints."]
fn route_step_round_trip_retries_and_revocation_are_generation_scoped() -> Result<()> {
    let dir = TempDir::new()?;
    let core = Core::start(dir.path(), &settings())?;
    let seed = roxi_routing::Memory {
        host: "cdn.example.com".into(),
        process: "browser.exe".into(),
        family: "v4".into(),
        pin: "8.8.8.8".into(),
        expires_ms: 0,
    };
    let mut request = RouteStep {
        generation: 1,
        sequence: 0,
        begin: true,
        views: false,
        remembered: vec![
            seed.clone(),
            roxi_routing::Memory {
                pin: "127.0.0.1".into(),
                ..seed.clone()
            },
        ],
        result: None,
        failed: false,
    };
    let opened = core.route_step(&request)?.context("无法初始化分流")?;
    assert_eq!(opened.memory, std::slice::from_ref(&seed));
    assert!(opened.views.is_none() && opened.probe.is_none());
    // A proposal is not itself permission to use the route.
    assert_ne!(core.observations()?.generation, request.generation);
    let initial = opened.publish.unwrap();
    core.publish_choices(&initial)?;
    assert_eq!(core.observations()?.generation, 1);
    assert!(core.publish_choices(&initial).is_err());

    request.begin = false;
    request.remembered.clear();
    request.sequence = 1;
    request.views = true;
    for _ in 0..2 {
        let step = core.route_step(&request)?.context("重复步进应返回原应答")?;
        assert_eq!(step.memory, std::slice::from_ref(&seed));
        assert_eq!(step.views, Some(Vec::new()));
        assert!(step.publish.is_none() && step.probe.is_none());
    }
    request.sequence = 3;
    assert!(core.route_step(&request)?.is_none());
    request.sequence = 2;
    request.views = false;
    let hidden = core.route_step(&request)?.context("无法后台步进")?;
    assert_eq!(hidden.memory, [seed]);
    assert!(hidden.views.is_none() && hidden.probe.is_none());
    core.prepare_network_revoke(1)();
    assert!(core.route_step(&request)?.is_none());
    assert!(core.revoke_choices(1)?.is_empty());
    assert!(core.publish_choices(&initial).is_err());
    request.begin = true;
    request.generation = 3;
    request.sequence = 0;
    let next = core.route_step(&request)?.context("无法重新初始化分流")?;
    assert!(next.memory.is_empty());
    core.publish_choices(&next.publish.unwrap())?;
    assert_eq!(core.observations()?.generation, 3);
    core.revoke_choices(3)?;
    Ok(())
}

#[test]
#[ignore = "Authenticated loopback only; never changes system settings."]
fn adaptive_choice_loopback() -> Result<()> {
    use roxi_routing::{Lab, Target};
    let dir = TempDir::new()?;
    let mut s = settings();
    let mut core = Core::start(dir.path(), &s)?;
    let mut a = Lab::default();
    a.reset();
    let k = Target {
        host: "cdn.example.com".into(),
        process: "test.exe".into(),
    };
    let api = "/proxies/HY2/route-choices";
    let payload = json!({"generation":1,"choices":[{"host":k.host,"process":k.process,"mode":"trial","family":"unknown","trialId":1,"ttlSecs":600}]});
    let put = |core: &Core| {
        core.request(reqwest::Method::PUT, api)
            .json(&payload)
            .send()
            .map(|r| r.status())
    };
    assert_eq!(put(&core)?, StatusCode::NO_CONTENT);
    let state = core.get("/proxies/HY2/route-observations")?;
    assert_eq!(state["states"][0]["remaining"], 3);
    let invalid = core
        .request(reqwest::Method::POST, "/proxies/HY2/route-test")
        .json(&json!({"connectionId":"missing","host":k.host,"generation":1}))
        .send()?;
    assert!(!invalid.status().is_success());
    s.policy = Policy::Global;
    core.reload(&s)?;
    assert_eq!(put(&core)?, StatusCode::CONFLICT);
    a.begin();
    assert!(core.apply_choices(&a).is_err());
    assert!(
        core.get("/proxies/HY2/route-observations")?["states"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.policy = Policy::Rule;
    core.reload(&s)?;
    assert_eq!(put(&core)?, StatusCode::CONFLICT);
    core.apply_choices(&a)?;
    assert_eq!(core.observations()?.generation, a.generation);
    // A WinRT event must stop trials without waiting for the next worker
    // tick. A delayed event for network A must leave network B alone.
    let old_generation = a.generation;
    let delayed = core.prepare_network_revoke(old_generation);
    core.prepare_network_revoke(old_generation)();
    assert_eq!(core.observations()?.generation, old_generation + 1);
    assert!(core.apply_choices(&a).is_err());
    a.reset();
    a.begin();
    core.apply_choices(&a)?;
    delayed();
    assert_eq!(core.observations()?.generation, a.generation);
    // No target has been visited. Even an empty automatic session must
    // be revoked before old choices can arrive.
    a.reset();
    core.apply_choices(&a)?;
    assert!(
        core.get("/proxies/HY2/route-observations")?["states"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    Ok(())
}
#[test]
#[ignore = "Staged core only. No external connection or Windows proxy changes."]
fn remembered_routes_are_dormant_and_scoped_to_one_automatic_epoch() -> Result<()> {
    let dir = TempDir::new()?;
    let core = Core::start(dir.path(), &settings())?;
    let mut lab = roxi_routing::Lab::default();
    lab.begin();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64;
    lab.restore(
        vec![roxi_routing::Memory {
            host: "mirror.example.com".into(),
            process: "browser.exe".into(),
            pin: "8.8.8.8".into(),
            family: "unknown".into(),
            expires_ms: 0,
        }],
        now,
    );
    assert_eq!(lab.seeds().len(), 1);
    core.apply_choices(&lab)?;
    let state = core.get("/proxies/HY2/route-observations")?;
    assert_eq!(state["states"], json!([]));
    assert!(
        core.apply_choices(&lab).is_err(),
        "must not reload an old snapshot"
    );
    lab.reset();
    core.apply_choices(&lab)?;
    Ok(())
}
fn settings() -> Settings {
    Settings {
        server: Some(Server {
            host: "127.0.0.1".into(),
            password: Uuid::new_v4().to_string(),
            ..Default::default()
        }),
        rules: vec![
            Rule {
                kind: RuleKind::ProcessPath,
                value: r"C:\Program Files\Example\app.exe".into(),
                exit: Exit::Proxy,
                enabled: true,
            },
            Rule {
                kind: RuleKind::Cidr,
                value: "2606:4700::/32".into(),
                exit: Exit::Proxy,
                enabled: true,
            },
        ],
        ..Default::default()
    }
}

#[test]
#[ignore = "Requires prepared runtime. Parse only, no adapter or elevation."]
fn core_can_parse_tun_configuration() -> Result<()> {
    let work = TempDir::new()?;
    let s = Settings {
        capture: Capture::Tun,
        ..settings()
    };
    let (cfg, _) = candidate(&s, work.path(), work.path(), 8901, 8902, "sample")?;
    assert_eq!(cfg["tun"]["device"], "Roxi");
    assert_eq!(cfg["dns"]["ipv6"], true);
    assert_eq!(cfg["proxies"][0]["skip-cert-verify"], false);
    Managed::launch(&verified_exe(true)?.exe, work.path(), &cfg, true)?.expect_success()
}

#[test]
#[ignore = "Prepared Mihomo, synthetic .test names mapped to a loopback listener."]
fn wildcard_matches_live_domains() -> Result<()> {
    let work = TempDir::new()?;
    let mut s = settings();
    for (kind, value) in [
        (RuleKind::Suffix, "example.test"),
        (RuleKind::Wildcard, "*.example.test"),
        (RuleKind::Wildcard, "cdn?.example.test"),
        (RuleKind::Wildcard, "api?x.example.test"),
        (RuleKind::Wildcard, "img-*-api.example.test"),
        (RuleKind::Domain, "cdn2.example.test"),
    ] {
        s.rules.push(Rule {
            kind,
            value: value.into(),
            ..Default::default()
        });
    }
    let core = Core::start(work.path(), &s)?;
    let cases = [
        ("example.test", "DomainSuffix example.test"),
        ("a.example.test", "DomainWildcard *.example.test"),
        ("deep.a.example.test", "DomainWildcard *.example.test"),
        ("cdn.example.test", "DomainWildcard *.example.test"),
        ("cdn1.example.test", "DomainWildcard cdn?.example.test"),
        ("cdn2.example.test", "Domain cdn2.example.test"),
        ("cdn10.example.test", "DomainWildcard *.example.test"),
        ("api.x.example.test", "DomainWildcard api?x.example.test"),
        (
            "img-us-api.example.test",
            "DomainWildcard img-*-api.example.test",
        ),
        (
            "img--api.example.test",
            "DomainWildcard img-*-api.example.test",
        ),
        (
            "img-a.x-api.example.test",
            "DomainWildcard img-*-api.example.test",
        ),
    ];
    let mut cfg = core.config.clone();
    for (host, _) in cases {
        cfg["hosts"][host] = json!("127.0.0.1");
    }
    // Test-only local hosts resolve before rule selection. Keep real domain
    // rules but remove the loopback safety rule that would win all our cases.
    let rules = cfg["rules"].as_array_mut().unwrap();
    rules.retain(|r| r.as_str().unwrap().starts_with("DOMAIN"));
    rules.push(json!("MATCH,REJECT"));
    core.apply(&cfg)?;
    let sink = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = sink.local_addr()?.port();
    for (host, expected) in cases {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, core.port()))?;
        write!(
            stream,
            "CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\nping"
        )?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let live = core.get("/connections")?;
            if let Some(c) = live["connections"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|c| c["metadata"]["host"] == host)
            {
                let (kind, pattern) = expected.split_once(' ').unwrap();
                assert_eq!(c["rule"], kind, "{host}");
                assert_eq!(c["rulePayload"], pattern, "{host}");
                assert_eq!(c["metadata"]["destinationIP"], "127.0.0.1");
                break;
            }
            ensure!(Instant::now() < deadline, "missing {host}");
            sleep(Duration::from_millis(20));
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires prepared runtime. Binds loopback only, no Windows proxy changes."]
fn actual_controller_local_tcp_and_reload() -> Result<()> {
    let work = TempDir::new()?;
    let mut s = settings();
    let mut core = Core::start(work.path(), &s)?;
    let status = core
        .client
        .get(format!("http://127.0.0.1:{}/version", core.ctl))
        .send()?
        .status();
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let status = core
        .client
        .put(format!(
            "http://127.0.0.1:{}/proxies/DIRECT/ip-stack?ipv4-only=true",
            core.ctl
        ))
        .send()?
        .status();
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        core.direct_stack.0.is_some(),
        "bootstrap did not acknowledge stack"
    );
    for enabled in [true, false] {
        assert_eq!(core.sync_direct_stack(enabled), Some(enabled));
        assert_eq!(core.direct_stack.0, Some(enabled));
    }
    let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let addr = target.local_addr()?;
    let proxy = (Ipv4Addr::LOCALHOST, core.port());
    let mut socket = TcpStream::connect(proxy)?;
    socket.set_read_timeout(Some(Duration::from_secs(4)))?;
    write!(
        &mut socket,
        "CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n\r\n"
    )?;
    let mut reply = [0; 256];
    let n = socket.read(&mut reply)?;
    ensure!(
        String::from_utf8_lossy(&reply[..n]).contains("200"),
        "回环请求失败"
    );
    socket.write_all(b"test")?;
    // CONNECT can be acknowledged before Mihomo opens its upstream socket.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (_, _, live) = core.stats()?;
        if live
            .iter()
            .any(|c| c.ip == "127.0.0.1" && c.chain == "直连")
        {
            break;
        }
        ensure!(Instant::now() < deadline, "未观察到预期的本机直连");
        sleep(Duration::from_millis(25));
    }
    let (mut server, _) = target.accept()?;
    server.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut body = [0u8; 4];
    server.read_exact(&mut body)?;
    assert_eq!(&body, b"test");
    server.write_all(b"answer")?;
    let mut result = [0u8; 6];
    socket.read_exact(&mut result)?;
    assert_eq!(&result, b"answer");
    let (up, down, _) = core.stats()?;
    let (final_up, final_down, conns) = core.final_stats()?;
    assert_eq!((final_up, final_down), (up, down));
    assert!(conns.iter().any(|c| c.exit == Some(Exit::Direct)
        && c.port == addr.port()
        && c.uploaded >= 4
        && c.downloaded >= 6));
    assert!(
        up.direct >= 4 && down.direct >= 6,
        "missing totals for local direct traffic: {up:?}/{down:?}"
    );
    for mode in [Policy::Global, Policy::Direct, Policy::Rule] {
        s.policy = mode;
        core.reload(&s)?;
        assert_eq!(
            core.active_rules(),
            (mode == Policy::Rule)
                .then(|| rules_version(&core.dir))
                .as_deref()
        );
        assert_eq!(core.port(), proxy.1);
    }
    let loaded = core.active_rules().map(str::to_string);
    let bad = Settings {
        capture: Capture::Tun,
        ..s
    };
    assert!(core.reload(&bad).is_err());
    assert_eq!(core.active_rules(), loaded.as_deref());
    assert!(core.alive());
    assert!(
        fs::read_dir(core.work.path())?
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().contains("config"))
    );
    core.stop();
    core.stop();
    assert!(!core.alive());
    assert!(TcpStream::connect_timeout(&proxy.into(), Duration::from_millis(100)).is_err());
    Ok(())
}

#[test]
#[ignore = "Requires a prepared runtime and dual-stack loopback. No Windows adapter changes."]
fn mixed_port_udp_roundtrips_over_ipv4_and_ipv6() -> Result<()> {
    use std::net::{IpAddr, Ipv6Addr};
    const REQUEST: &[u8] = b"Roxi";
    const REPLY: &[u8] = b"return";
    let work = TempDir::new()?;
    let core = Core::start(work.path(), &settings())?;
    let timeout = Some(Duration::from_secs(4));
    let addresses = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    for ip in addresses {
        let target = UdpSocket::bind((ip, 0))?;
        target.set_read_timeout(timeout)?;
        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        client.set_read_timeout(timeout)?;
        let mut control = TcpStream::connect((Ipv4Addr::LOCALHOST, core.port()))?;
        control.set_read_timeout(timeout)?;
        control.write_all(&[5, 1, 0])?;
        let mut greet = [0; 2];
        control.read_exact(&mut greet)?;
        assert_eq!(greet, [5, 0]);
        // RFC 1928 UDP ASSOCIATE over the loopback mixed port.
        control.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0])?;
        let mut ack = [0; 10];
        control.read_exact(&mut ack)?;
        assert_eq!(&ack[..4], &[5, 0, 0, 1]);
        let port = u16::from_be_bytes([ack[8], ack[9]]);
        let mut msg = vec![0, 0, 0];
        match ip {
            IpAddr::V4(addr) => {
                msg.push(1);
                msg.extend(addr.octets())
            }
            IpAddr::V6(addr) => {
                msg.push(4);
                msg.extend(addr.octets())
            }
        }
        msg.extend(target.local_addr()?.port().to_be_bytes());
        msg.extend(REQUEST);
        client.send_to(&msg, (Ipv4Addr::LOCALHOST, port))?;
        let mut buf = [0; 256];
        let (n, from) = target.recv_from(&mut buf)?;
        assert_eq!(&buf[..n], REQUEST);
        target.send_to(REPLY, from)?;
        let (n, _) = client.recv_from(&mut buf)?;
        assert!(buf[..n].ends_with(REPLY));
    }
    let (up, down, _) = core.stats()?;
    let expected = |data: &[u8]| (0, (addresses.len() * data.len()) as u64, 0);
    assert_eq!((up.proxy, up.direct, up.other), expected(REQUEST));
    assert_eq!((down.proxy, down.direct, down.other), expected(REPLY));
    Ok(())
}

// Keep both ends open until the same /connections snapshot contains both routes.
fn mixed_tcp_pair(
    core: &Core,
    target: &TcpListener,
    upload: &[u8],
    download: &[u8],
) -> Result<(TcpStream, TcpStream)> {
    let timeout = Some(Duration::from_secs(4));
    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, core.port()))?;
    client.set_read_timeout(timeout)?;
    // SOCKS5 CONNECT to a literal IPv4 address, without DNS.
    client.write_all(&[5, 1, 0])?;
    let mut greeting = [0; 2];
    client.read_exact(&mut greeting)?;
    assert_eq!(greeting, [5, 0]);
    let [hi, lo] = target.local_addr()?.port().to_be_bytes();
    client.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, hi, lo])?;
    let mut ack = [0; 10];
    client.read_exact(&mut ack)?;
    assert_eq!(&ack[..4], &[5, 0, 0, 1]);
    client.write_all(upload)?;

    target.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut peer = loop {
        match target.accept() {
            Ok((peer, _)) => break peer,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e).context("未连接到本地流量测试端口"),
        }
    };
    peer.set_nonblocking(false)?;
    peer.set_read_timeout(timeout)?;
    let mut body = vec![0; upload.len()];
    peer.read_exact(&mut body)?;
    assert_eq!(body, upload);
    peer.write_all(download)?;
    body.resize(download.len(), 0);
    client.read_exact(&mut body)?;
    assert_eq!(body, download);
    Ok((client, peer))
}

fn check_simultaneous_exits(core: &Core) -> Result<()> {
    let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let direct = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let proxy_port = proxy.local_addr()?.port();
    let direct_port = direct.local_addr()?.port();
    // Override the loopback bypass only in this temporary client.
    let mut config = core.config.clone();
    config["rules"] = json!([
        format!("DST-PORT,{proxy_port},HY2"),
        format!("DST-PORT,{direct_port},DIRECT"),
        "MATCH,REJECT"
    ]);
    core.apply(&config)?;
    let (up, down, _) = core.stats()?;
    let _proxy_flow = mixed_tcp_pair(core, &proxy, b"HY2", b"proxy response")?;
    let _direct_flow = mixed_tcp_pair(core, &direct, b"DIRECT", b"ok")?;
    // The I/O callbacks may finish updating the counters just after read_exact.
    let deadline = Instant::now() + Duration::from_secs(2);
    let (total_up, total_down, live) = loop {
        let (sent, received, rows) = core.stats()?;
        if (sent.total >= up.total + 9 && received.total >= down.total + 16)
            || Instant::now() >= deadline
        {
            break (sent, received, rows);
        }
        sleep(Duration::from_millis(10));
    };
    for (port, exit, sent, received) in [
        (proxy_port, Exit::Proxy, 3, 14),
        (direct_port, Exit::Direct, 6, 2),
    ] {
        let c = live
            .iter()
            .find(|c| c.port == port)
            .with_context(|| format!("未观察到目标端口 {port} 的连接"))?;
        assert_eq!(
            (c.exit, c.uploaded, c.downloaded),
            (Some(exit), sent, received)
        );
    }
    assert_eq!(
        (total_up.total, total_down.total),
        (up.total + 9, down.total + 16)
    );
    let mut tracker = crate::traffic::Tracker::default();
    let mut traffic = crate::traffic::Traffic::default();
    tracker.observe(total_up, total_down, live, &mut Vec::new());
    tracker.report(&mut traffic, Duration::from_secs(1));
    assert_eq!((traffic.up.proxy, traffic.up.direct), (3, 6));
    assert_eq!((traffic.down.proxy, traffic.down.direct), (14, 2));
    drop((_proxy_flow, _direct_flow));
    // Both transfers finish between UI polls, and every byte must still count.
    drop(mixed_tcp_pair(core, &proxy, b"ab", b"abcdef")?);
    drop(mixed_tcp_pair(core, &direct, b"123", b"1234")?);
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let json = core.get("/connections")?;
        if json["connections"].as_array().is_none_or(Vec::is_empty) {
            assert_eq!(json["proxyUploadTotal"], 5);
            assert_eq!(json["proxyDownloadTotal"], 20);
            assert_eq!(json["directUploadTotal"], 9);
            assert_eq!(json["directDownloadTotal"], 6);
            assert_eq!(json["uploadTotal"], up.total + 14);
            assert_eq!(json["downloadTotal"], down.total + 26);
            let (u, d, rows) = core.stats()?;
            // The four completed transfers are delivered once, including
            // both requests that never appeared in a live snapshot.
            assert_eq!(rows.len(), 4);
            assert!(
                rows.iter()
                    .all(|row| !row.active && row.failure.is_none() && row.duration_ms.is_some())
            );
            assert!(core.stats()?.2.is_empty());
            assert_eq!((u.proxy, u.direct, u.other), (5, 9, 0));
            assert_eq!((d.proxy, d.direct, d.other), (20, 6, 0));
            break;
        }
        ensure!(Instant::now() < deadline, "短连接未及时关闭");
        sleep(Duration::from_millis(15));
    }
    core.apply(&core.config)
}

fn check_exit_delay(core: &Core) -> Result<()> {
    // A local, controlled 204 endpoint behind the test HY2 relay. The
    // underlying URLTest may return a positive time even for HTTP errors.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let url = format!("http://{}/generate_204", listener.local_addr()?);
    for code in [204, 503] {
        let test = std::thread::spawn(core.exit_test_for(&url));
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut stream = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e.into()),
            }
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut request = [0; 23];
        stream.read_exact(&mut request)?;
        assert!(request.starts_with(b"HEAD /generate_204 "));
        let response =
            format!("HTTP/1.1 {code} Test\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        stream.write_all(response.as_bytes())?;
        let delay = test.join().unwrap();
        if code == 204 {
            assert!(matches!(delay, Ok(1..)), "{delay:?}");
        } else {
            assert!(delay.is_err(), "{delay:?}");
        }
    }
    core.check_node()?;
    Ok(())
}

fn local_hy2(work: &Path) -> Result<(Managed, Settings, String)> {
    // No certificate is installed in Windows or written to disk. Only the
    // test client's private TLS configuration trusts the ephemeral issuer.
    let generated=Command::new("pwsh.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-NoProfile","-NonInteractive","-Command",r#"
        $ErrorActionPreference='Stop'
        $key=[System.Security.Cryptography.RSA]::Create(2048)
        $q=[System.Security.Cryptography.X509Certificates.CertificateRequest]::new(
          'CN=localhost',$key,[System.Security.Cryptography.HashAlgorithmName]::SHA256,
          [System.Security.Cryptography.RSASignaturePadding]::Pkcs1)
        $san=[System.Security.Cryptography.X509Certificates.SubjectAlternativeNameBuilder]::new()
        $san.AddDnsName('localhost')
        $san.AddIpAddress([Net.IPAddress]::Loopback)
        $q.CertificateExtensions.Add($san.Build())
        $q.CertificateExtensions.Add([System.Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]::new($true,$false,0,$true))
        $cert=$q.CreateSelfSigned([DateTimeOffset]::UtcNow.AddMinutes(-1),[DateTimeOffset]::UtcNow.AddHours(1))
        @{cert=$cert.ExportCertificatePem(); key=$key.ExportPkcs8PrivateKeyPem(); pin=$cert.GetCertHashString([System.Security.Cryptography.HashAlgorithmName]::SHA256)} | ConvertTo-Json -Compress
        "#]).output()?;
    ensure!(generated.status.success(), "无法生成临时测试证书");
    let pem: Value = serde_json::from_slice(&generated.stdout)?;
    let port = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port();
    let mut s = settings();
    let server = s.server.as_mut().unwrap();
    server.port = port;
    server.ca_pem = pem["cert"].as_str().unwrap().into();
    server.sni = "localhost".into();
    let inbound = json!({
        "allow-lan":false,"log-level":"silent",
        "hosts":{"services.googleapis.cn":"127.0.0.1","redirector.xn--ngstr-lra8j.com":"127.0.0.1","api.bilibili.com":"127.0.0.1"},
        "listeners":[{"name":"test","type":"hysteria2","listen":"127.0.0.1","port":port,
            "users":{"test-user":server.password},"certificate":pem["cert"],"private-key":pem["key"]}],
        "rules":["MATCH,DIRECT"]
    });
    let relay = Managed::launch(&verified_exe(false)?.exe, work, &inbound, false)?;
    Ok((relay, s, pem["pin"].as_str().unwrap().to_owned()))
}

#[test]
#[ignore = "Requires the official MetaCubeX source, PowerShell 7 and a staged core."]
fn real_update_validates_via_local_hy2() -> Result<()> {
    let work = TempDir::new()?;
    let (mut relay, s, _) = local_hy2(work.path())?;
    assert_eq!(s.policy, Policy::Rule);
    let core = Core::start(work.path(), &s)?;
    ensure!(relay.running(), "本地回环服务未能启动");
    core.check_node()?;
    let version = update_rules(work.path(), Some(core.port()))?;
    assert_eq!(version, rules_version(work.path()));
    let (up, down, _) = core.stats()?;
    assert!(up.proxy > 0 && down.proxy > 0);
    assert_eq!((up.direct, down.direct), (0, 0));
    Ok(())
}

#[test]
#[ignore = "Ephemeral local HY2 servers. Never takes over the system proxy or TUN."]
fn spare_preview_and_handoff_keep_credentials_isolated() -> Result<()> {
    let work = TempDir::new()?;
    let other = TempDir::new()?;
    let (_primary, mut settings, _) = local_hy2(work.path())?;
    let (_spare, spare, _) = local_hy2(other.path())?;
    let mut invalid = spare.server.clone().unwrap();
    invalid.password = "incorrect".into();
    settings.backups = vec![invalid, spare.server.unwrap()];
    settings.auto_switch = true;
    let mut core = Core::start(work.path(), &settings)?;
    core.check_node()?;
    let mut first = settings.clone();
    first.select_backup(0)?;
    assert!(crate::session::preview_change(work.path(), &first, &|| false).is_err());
    core.check_node()?;
    settings.select_backup(1)?;
    drop(crate::session::preview_change(
        work.path(),
        &settings,
        &|| false,
    )?);
    core.reload(&settings)?;
    core.check_node()?;
    assert!(matches!(
        core.prepare_health_check()?(),
        NodeHealth::Healthy(_)
    ));
    Ok(())
}

#[test]
#[ignore = "Ephemeral Hysteria 2 server and in-memory TLS certificate. Requires PowerShell 7."]
fn authenticated_hy2_loopback() -> Result<()> {
    let work = TempDir::new()?;
    let (mut relay, mut s, pin) = local_hy2(work.path())?;
    let mut core = Core::start(work.path(), &s)?;
    ensure!(relay.running(), "本地回环服务未能启动");
    // Removing the CA must not leave the previous trust pool attached to
    // Hysteria 2. Verify this against an ephemeral, otherwise valid endpoint.
    let mut untrusted = s.clone();
    untrusted.server.as_mut().unwrap().ca_pem.clear();
    core.reload(&untrusted)?;
    assert!(core.check_node().is_err());
    let mut pinned = untrusted.clone();
    pinned.server.as_mut().unwrap().fingerprint = "00".repeat(32);
    core.reload(&pinned)?;
    assert!(core.check_node().is_err());
    pinned.server.as_mut().unwrap().fingerprint = pin;
    core.reload(&pinned)?;
    // Node authentication has no URL or destination. It must succeed before
    // any TCP test listener exists, and create no user connection or bytes.
    core.check_node()?;
    assert!(matches!(
        core.prepare_health_check()?(),
        NodeHealth::Healthy(_)
    ));
    core.reload(&s)?;
    core.check_node()?;
    core.check_node()?;
    assert!(matches!(
        core.prepare_health_check()?(),
        NodeHealth::Healthy(_)
    ));
    check_exit_delay(&core)?;
    let (up, down, rows) = core.stats()?;
    assert_eq!((up.total, down.total, rows.len()), (0, 0, 0));
    check_simultaneous_exits(&core)?;
    s.server.as_mut().unwrap().password = "wrong".into();
    core.reload(&s)?;
    assert!(core.check_node().is_err());
    assert_eq!(core.prepare_health_check()?(), NodeHealth::Failed);
    let failed = core.prepare_diagnosis(NodeHealth::Failed)();
    assert_eq!(failed.health, NodeHealth::Failed);
    assert!(failed.dns.is_none() && failed.https == [None, None]);
    Ok(())
}

#[test]
#[ignore = "Offline preview and Play-style two-step transfer with a synthetic HY2 relay and loopback endpoints."]
fn preview_and_two_step_download_keep_the_same_exit() -> Result<()> {
    let dir = TempDir::new()?;
    let (mut relay, mut s, _) = local_hy2(dir.path())?;
    let mut core = Core::start(dir.path(), &s)?;
    ensure!(relay.running(), "测试服务未启动");
    core.check_node()?;
    let api = "services.googleapis.cn";
    let cdn = "redirector.xn--ngstr-lra8j.com";
    let query = core.preview_route(api)?;
    ensure!(
        query.starts_with("代理")
            && query.contains("RULE-SET,google,HY2")
            && query.contains("RULE-SET,cn-domain,DIRECT"),
        "{query}"
    );
    assert!(core.preview_route("api.bilibili.com")?.starts_with("直连"));
    assert!(core.preview_route(cdn)?.starts_with("代理"));
    assert!(core.preview_route("https://invalid.example/").is_err());
    let (up, down, events) = core.stats()?;
    assert_eq!((up.total, down.total, events.len()), (0, 0, 0));

    // A local HTTPS proxy CONNECT plus test bytes. No external DNS or sites.
    // Override only the loopback protection in this isolated core.
    let mut cfg = core.config.clone();
    for name in [api, cdn, "api.bilibili.com"] {
        cfg["hosts"][name] = json!("127.0.0.1");
    }
    let entries = cfg["rules"].as_array_mut().unwrap();
    entries.retain(|r| r.as_str().unwrap().starts_with("RULE-SET,"));
    entries.push(json!("MATCH,REJECT"));
    core.apply(&cfg)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let read = |host: &str, reply: &[u8]| -> Result<Vec<u8>> {
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, core.port()))?;
        client.set_read_timeout(Some(Duration::from_secs(8)))?;
        write!(
            client,
            "CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n"
        )?;
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            client
                .read_exact(&mut b)
                .with_context(|| format!("CONNECT 响应超时 {host}"))?;
            header.push(b[0]);
            ensure!(header.len() < 4096);
        }
        ensure!(
            header.starts_with(b"HTTP/1.1 200") || header.starts_with(b"HTTP/1.0 200"),
            "CONNECT 失败 {host}"
        );
        client.write_all(b"get")?;
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    sleep(Duration::from_millis(5))
                }
                Err(e) => return Err(e).with_context(|| format!("本地中继未收到 {host} 连接")),
            }
        };
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut req = [0; 3];
        socket
            .read_exact(&mut req)
            .with_context(|| format!("本地中继未收到 {host} 请求"))?;
        assert_eq!(&req, b"get");
        socket.write_all(reply)?;
        let mut data = vec![0; reply.len()];
        client.read_exact(&mut data)?;
        Ok(data)
    };
    let download = String::from_utf8(read(api, cdn.as_bytes())?)?;
    assert_eq!(download, cdn);
    assert_eq!(read(&download, b"test-package")?, b"test-package");
    assert_eq!(read("api.bilibili.com", b"local")?, b"local");
    let mut closed = Vec::new();
    let until = Instant::now() + Duration::from_secs(4);
    while closed.len() < 3 {
        closed.extend(core.stats()?.2.into_iter().filter(|r| !r.active));
        ensure!(Instant::now() < until, "未观察到全部短连接");
        sleep(Duration::from_millis(15));
    }
    assert_eq!(
        closed
            .iter()
            .filter(|r| r.exit == Some(Exit::Proxy) && r.rule == "Google")
            .count(),
        2
    );
    assert!(
        closed.iter().all(|r| r.downloaded > 0 && r.uploaded > 0),
        "未保留完整的短连接计数"
    );
    assert!(
        closed
            .iter()
            .any(|r| r.exit == Some(Exit::Direct) && r.rule == "国内域名")
    );
    s.rules.push(Rule {
        kind: RuleKind::Domain,
        value: api.into(),
        exit: Exit::Direct,
        enabled: true,
    });
    core.reload(&s)?;
    assert!(core.preview_route(api)?.starts_with("直连"));
    Ok(())
}

#[test]
fn byte_bandwidth_preserves_the_unit_on_import_and_save() -> Result<()> {
    let dir = TempDir::new()?;
    let profile = dir.path().join("dummy.yaml");
    for (rate, expected) in [
        ("20 MBps", "20 MBps"),
        ("30 KBps", "30 KBps"),
        ("1 GBps", "1 GBps"),
        ("80 Bps", "80 Bps"),
        ("20 mbps", "20 Mbps"),
        ("20 Mbps", "20 Mbps"),
        ("50", "50 Mbps"),
    ] {
        fs::write(
            &profile,
            format!("server: sample.test\nauth: sample\nbandwidth:\n  down: {rate}\n"),
        )?;
        let node = crate::import::read_yaml(&profile)?;
        let s = Settings {
            policy: Policy::Global,
            server: Some(node),
            ..Default::default()
        }
        .normalized()?;
        let out = super::config::build(&s, 7777, 7778, "dummy", None)?;
        assert_eq!(out["proxies"][0]["down"], expected);
    }
    Ok(())
}
#[test]
#[ignore = "Staged core, loopback only"]
fn close_automatic_epoch_after_monitor_is_idempotent() -> Result<()> {
    let dir = TempDir::new()?;
    let core = Core::start(dir.path(), &settings())?;
    let mut lab = roxi_routing::Lab::default();
    lab.begin();
    core.apply_choices(&lab)?;
    core.prepare_network_revoke(lab.generation)();
    for _ in 0..2 {
        assert!(core.revoke_choices(lab.generation)?.is_empty());
    }
    Ok(())
}

#[test]
#[ignore = "Builds a local child process that never reads stdin"]
fn blocked_child_input_obeys_the_start_deadline() -> Result<()> {
    let dir = TempDir::new()?;
    let exe = dir.path().join("blocked.exe");
    let src = dir.path().join("blocked.rs");
    fs::write(
        &src,
        "fn main(){std::thread::sleep(std::time::Duration::from_secs(16));}",
    )?;
    assert!(
        Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .creation_flags(CREATE_NO_WINDOW)
            .status()?
            .success()
    );
    let now = Instant::now();
    let result = Managed::launch(
        &exe,
        dir.path(),
        &json!({"payload":"X".repeat(128*1024)}),
        true,
    );
    assert!(result.is_err());
    assert!(
        now.elapsed() < Duration::from_secs(15),
        "write waited for the stalled process"
    );
    let start = Instant::now();
    let result = Managed::launch_checked(
        &exe,
        dir.path(),
        &json!({"payload":"X".repeat(128*1024)}),
        false,
        false,
        &|| start.elapsed() >= Duration::from_millis(200),
    );
    let err = result.err().expect("blocked launch was not cancelled");
    assert!(err.to_string().contains("已取消"));
    assert!(start.elapsed() < Duration::from_secs(3));
    fs::remove_file(exe)?;
    Ok(())
}

#[test]
#[ignore = "50 real starts of the staged core. Loopback only, no OS capture."]
fn fifty_clean_restarts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for i in 1..=50 {
        let start = std::time::Instant::now();
        let mut core = Core::start(dir.path(), &settings())?;
        let ports = [core.port, core.ctl];
        core.stats()?;
        assert!(core.process.owns_ports(ports[0], ports[1])?);
        let startup = start.elapsed().as_millis();
        core.stop();
        ensure!(!core.process.running(), "cycle {i} leaked process");
        for port in ports {
            ensure!(
                TcpStream::connect_timeout(
                    &([127, 0, 0, 1], port).into(),
                    Duration::from_millis(25)
                )
                .is_err(),
                "cycle {i} leaked listener"
            );
        }
        drop(core);
        println!(
            "cycle {i} start_ms={startup} total_ms={}",
            start.elapsed().as_millis()
        );
    }
    Ok(())
}
