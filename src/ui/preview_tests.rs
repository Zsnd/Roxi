// Isolated visual regression fixture. No desktop, user profile or controller.
fn sample_server() -> Server {
    Server {
        name: "香港 01".into(),
        host: "hk01.example.com".into(),
        password: "sample-secret".into(),
        port: 443,
        ..Server::default()
    }
}

fn sample_window(page: Page, theme: Theme, scale: f32) -> Window {
    let mut w = Window::new(theme, 768., 512.);
    w.target = Offscreen::new(768., 512., scale).unwrap();
    let s = &mut w.host.snapshot;
    s.settings.server = Some(sample_server());
    for (name, host) in [
        ("东京 02", "jp02.example.com"),
        ("新加坡 03", "sg03.example.com"),
    ] {
        s.settings.backups.push(Server {
            name: name.into(),
            host: host.into(),
            ..sample_server()
        });
    }
    for (kind, value, exit, enabled) in [
        (RuleKind::Domain, "docs.example.com", Exit::Proxy, true),
        (RuleKind::Wildcard, "*.example.org", Exit::Direct, true),
        (RuleKind::ProcessName, "player.exe", Exit::Proxy, false),
    ] {
        s.settings.rules.push(Rule {
            kind,
            value: value.into(),
            exit,
            enabled,
        });
    }
    s.active_rules = Some("2027-01-01".into());
    s.rules_version = "2027-01-01".into();
    s.connected = !matches!(
        page,
        Page::Import | Page::Capture | Page::Backup | Page::Port | Page::Recovery
    );
    if s.connected {
        s.node_health = Some(NodeHealth::Healthy(66));
    }
    s.monthly.counts.up = crate::traffic::Split::new(1_288_490_188, 1_288_490_188, 0).unwrap();
    s.monthly.counts.down =
        crate::traffic::Split::new(12_455_405_158, 7_945_689_497, 4_509_715_661).unwrap();
    let v = &mut w.host.view;
    v.navigate(page);
    match page {
        Page::Adaptive => {
            let mut lab = roxi_routing::Lab::default();
            lab.begin();
            let now = std::time::Instant::now();
            let states = ["news.example.com", "video.example.com"].map(|host| {
                serde_json::json!({
                    "host": host, "process": "browser.exe", "mode": "observe",
                    "slot": 1, "remaining": 0, "failed": false
                })
            });
            lab.observe(
                serde_json::from_value(
                    serde_json::json!({"generation":lab.generation,"samples":[],"states":states}),
                )
                .unwrap(),
                now,
                0,
            );
            s.adaptive_active = true;
            s.assessments = lab.views(now);
            s.assessments[0].mode = roxi_routing::Mode::Direct;
        }
        Page::Advanced => {
            let server = s.settings.server.as_mut().unwrap();
            server.sni.clone_from(&server.host);
            v.edit_server(Some(server));
        }
        Page::Import => {
            s.settings = Settings::default();
            v.preview = Some(sample_server());
        }
        Page::RuleEditor => v.draft = Some(Default::default()),
        Page::Rehearsal => {
            v.query = "docs.example.com".into();
            s.route_preview = Some((
                v.query.clone(),
                "代理 · 优先命中第一项\nDOMAIN,docs.example.com,HY2".into(),
            ));
        }
        Page::Trouble | Page::Diagnostics | Page::Check => {
            s.node_health = Some(NodeHealth::Failed);
            s.connectivity = Some(Connectivity {
                health: NodeHealth::Failed,
                ..Default::default()
            });
            let now = std::time::Instant::now();
            for (seconds, event) in [
                (15, "当前连接超时"),
                (12, "新建连接认证失败"),
                (0, "自动重试"),
            ] {
                s.timeline
                    .push_back((now - std::time::Duration::from_secs(seconds), event));
            }
        }
        Page::Recovery => s.recovery = true,
        Page::Connections | Page::Detail => {
            for (host, process, exit, active, failure) in [
                (
                    "video.example.com",
                    "browser.exe",
                    Exit::Proxy,
                    false,
                    Some("连接超时"),
                ),
                ("news.example.com", "browser.exe", Exit::Direct, true, None),
                ("docs.example.com", "editor.exe", Exit::Proxy, false, None),
            ] {
                s.recent.push(Connection {
                    id: host.into(),
                    host: host.into(),
                    port: 443,
                    network: "TCP".into(),
                    process: format!(r"C:\Apps\{process}"),
                    exit: Some(exit),
                    rule: "默认出口".into(),
                    active,
                    failure,
                    duration_ms: Some(5000),
                    ..Default::default()
                });
            }
            if page == Page::Detail {
                v.selected_connection = s.recent.first().cloned();
            }
        }
        _ => {}
    }
    w
}

#[test]
fn render_desktop_views() {
    use Page::*;
    let directory = std::env::var_os("ROXI_DESIGN_DIR").map(std::path::PathBuf::from);
    let scale = if directory.is_some() { 2. } else { 1. };
    for (number, page) in [
        Home,
        Home,
        Import,
        Server,
        Server,
        Capture,
        Policy,
        Exceptions,
        RuleEditor,
        Rehearsal,
        Library,
        Trouble,
        Check,
        Connections,
        Diagnostics,
        Recovery,
        Settings,
        Traffic,
        Network,
        Backup,
        Port,
        Advanced,
        Detail,
        Adaptive,
        Server,
        Capture,
        Home,
        Home,
    ]
    .into_iter()
    .enumerate()
    {
        let mut w = sample_window(
            page,
            if number == 27 { themes().1 } else { themes().0 },
            scale,
        );
        match number {
            1 => w.host.snapshot = Snapshot::default(),
            4 => w.host.view.edit_server(Some(&sample_server())),
            24 => {
                w.draw();
                w.click("切换至备用 1");
            }
            25 => {
                let s = &mut w.host.snapshot;
                s.settings.capture = crate::model::Capture::Tun;
                s.confirmation = Some(Confirmation {
                    accept: "申请权限并重启",
                    note: "TUN 需要管理员权限。授权重启后，请在首页点击启动。".into(),
                });
            }
            26 => {
                let s = &mut w.host.snapshot;
                s.connected = false;
                s.confirmation = Some(Confirmation {
                    accept: "临时替换",
                    note: "检测到现有系统代理或 PAC 脚本。停止 Roxi 后会尝试恢复原设置。".into(),
                });
            }
            _ => {}
        }
        w.draw();
        w.draw();
        w.draw();
        assert!(
            w.host.actions.is_empty(),
            "{page:?} sent an action without input"
        );
        for (_, node) in w.ctx.accessibility().nodes {
            for value in [node.value(), node.label()].into_iter().flatten() {
                assert!(
                    !value.contains("sample-secret"),
                    "exposed credential on {page:?}"
                );
            }
        }
        if let Some(dir) = &directory {
            std::fs::create_dir_all(dir).unwrap();
            let frame = w.target.snapshot();
            let pixels: Vec<u8> = frame
                .pixels
                .iter()
                .flat_map(|pixel| {
                    let [_, r, g, b] = pixel.to_be_bytes();
                    [r, g, b, 255]
                })
                .collect();
            let bitmap = cpui::Bitmap::from_rgba(frame.width, frame.height, pixels).unwrap();
            let png = cpui::ClipboardImage::from_bitmap(&bitmap).unwrap();
            std::fs::write(dir.join(format!("{number:02}-{page:?}.png")), png.png()).unwrap();
        }
    }
}
