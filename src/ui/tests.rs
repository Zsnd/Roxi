use super::*;
use cpui::{App, Context, Locale, Offscreen};

include!("server_tests.rs");
include!("rule_tests.rs");

#[derive(Default)]
struct Host {
    view: UiState,
    snapshot: Snapshot,
    actions: Vec<Action>,
    preview: Option<Server>,
}

impl App for Host {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if let Some(server) = self.preview.take() {
            self.view.preview = Some(server);
            ui.open_dialog("import");
        }
        self.view
            .draw(ui, &self.snapshot, &mut |action| self.actions.push(action));
    }
}

#[test]
fn preview_does_not_expose_or_commit_credentials_until_save() {
    let mut window = Window::new(themes().0, 640., 700.);
    let server = parse_link("hy2://mask-this@example.org:443").unwrap();
    window.host.preview = Some(server.clone());
    window.draw();
    window.draw();
    for (_, node) in window.ctx.accessibility().nodes {
        assert!(!node.label().unwrap_or_default().contains("mask-this"));
        assert!(!node.value().unwrap_or_default().contains("mask-this"));
    }
    window.click("填入表单");
    assert!(window.host.view.page == Page::Server);
    assert!(window.host.actions.is_empty());
    assert!(window.host.snapshot.settings.server.is_none());
    window.click("仅保存");
    assert!(
        matches!(window.host.actions.as_slice(), [Action::Save(s)] if s.server.as_ref() == Some(&server))
    );
    assert!(window.host.view.page == Page::Server);
    window.host.snapshot.settings.server = Some(server);
    window.draw();
    assert!(window.host.view.page == Page::Home);
}

#[test]
fn adaptive_home_switch_persists_without_editing_the_policy_or_starting_a_session() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.draw();
    w.controls_fit(&["添加规则", "手动规则  0", "自适应  开", "更新规则"]);
    w.click("自适应  开");
    assert!(w.host.view.page == Page::Adaptive);
    assert!(ui_texts(&w).contains(&"连接后自动评估".into()));
    w.click("自动分流");
    assert!(
        matches!(w.host.actions.as_slice(), [Action::Save(s)] if !s.adaptive && s.policy==Policy::Rule)
    );
    w.host.snapshot.settings.adaptive = false;
    w.draw();
    assert!(ui_texts(&w).contains(&"自适应分流已关闭".into()));
    w.click("返回首页");
    assert!(w.host.view.page == Page::Home);
    w.click("自适应  关");
    w.click("自动分流");
    assert!(
        matches!(w.host.actions.last(), Some(Action::Save(s)) if s.adaptive && s.policy==Policy::Rule)
    );
}

#[test]
fn adaptive_entry_and_status_follow_rule_mode_and_session() {
    let mut w = Window::new(themes().1, 530., 640.);
    w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
    w.host.snapshot.connected = true;
    for mode in [Policy::Global, Policy::Direct] {
        w.host.snapshot.settings.policy = mode;
        w.draw();
        assert!(!ui_texts(&w).iter().any(|s| s.contains("自适应")));
        w.open_connections();
        assert!(!ui_texts(&w).iter().any(|s| s.contains("自适应")));
        w.click("返回首页");
    }
    w.host.snapshot.settings.policy = Policy::Rule;
    w.draw();
    w.controls_fit(&["添加规则", "手动规则  0", "自适应  暂停", "更新规则"]);
    w.click("自适应  暂停");
    assert!(ui_texts(&w).contains(&"当前网络暂不评估".into()));
    w.host.snapshot.adaptive_active = true;
    w.draw();
    assert!(ui_texts(&w).contains(&"等待未命中规则的连接".into()));
    assert!(w.host.actions.is_empty());
}

#[test]
fn adaptive_details_show_automatic_trials_without_per_target_controls() {
    let mut w = Window::new(themes().0, 530., 600.);
    let c = Connection {
        host: "mirror.example.org".into(),
        id: "x".into(),
        port: 443,
        process: "app.exe".into(),
        network: "TCP".into(),
        active: true,
        matched_default: true,
        exit: Some(Exit::Proxy),
        ..Default::default()
    };
    w.host.snapshot.recent = vec![c];
    w.host.snapshot.adaptive_active = true;
    let mut lab = roxi_routing::Lab::default();
    let key = crate::model::adaptive_candidate(Policy::Rule, &w.host.snapshot.recent[0]).unwrap();
    lab.begin();
    lab.observe(serde_json::from_value(serde_json::json!({
        "generation":lab.generation, "samples":[],
        "states":[{"host":key.host,"process":key.process,"mode":"observe","slot":1,"remaining":0,"failed":false}]
    })).unwrap(),std::time::Instant::now(),0);
    w.host.snapshot.assessments = lab.views(std::time::Instant::now());
    w.open_connections();
    let entries = ui_texts(&w);
    assert!(entries.contains(&"改为直连".into()));
    assert!(entries.contains(&"命中  默认出口 · 自适应".into()));
    assert!(!entries.iter().any(|s| s.contains("评估")));
    w.click("搜索连接");
    w.ctx.input.text = "自适应 app.exe".into();
    w.draw();
    w.draw();
    assert!(ui_texts(&w).contains(&"匹配 1 / 1 条".into()));
    w.click("清除筛选");
    w.controls_fit(&["自适应  1", "清空全部记录", "最小化", "关闭"]);
    w.click("自适应  1");
    assert!(w.host.view.page == Page::Adaptive);
    let v = &mut w.host.snapshot.assessments[0];
    v.mode = roxi_routing::Mode::Trial;
    v.remaining = 3;
    v.tested = 5;
    v.direct_ms = 149;
    v.proxy_ms = 235;
    v.direct_ok = 5;
    v.proxy_ok = 5;
    v.comparison.proxy = 15_610_010;
    v.comparison.proxy_n = 3;
    v.comparison.stage = roxi_routing::Stage::Download;
    w.draw();
    w.draw();
    let texts = ui_texts(&w);
    assert!(texts.contains(&"直连试用".into()));
    assert!(texts.contains(&"持续下载".into()));
    assert!(!texts.iter().any(|s| matches!(
        s.as_str(),
        "停止评估" | "结束试用" | "自动调整" | "临时直连" | "试用直连"
    )));
    let v = &mut w.host.snapshot.assessments[0];
    v.mode = roxi_routing::Mode::Direct;
    v.target.host = "8.8.8.8:8443".into();
    v.tested = 0;
    v.comparison = Default::default();
    w.draw();
    w.draw();
    let texts = ui_texts(&w);
    assert!(texts.contains(&"自动直连".into()));
    assert!(texts.iter().any(|s| s.contains("长期")));
    assert!(!texts.iter().any(|s| s.contains("7 天")));
    assert!(!texts.iter().any(|s| s.contains("TLS 握手") || s == "0/0"));
    w.controls_fit(&["返回连接", "自动分流", "最小化", "关闭"]);
    w.click("返回连接");
    assert!(w.host.view.page == Page::Connections);
    w.click("返回首页");
    assert!(w.host.view.page == Page::Home);
    assert!(w.host.actions.is_empty());
}
#[test]
fn home_version_shares_the_wordmark_baseline() {
    for (theme, width) in [
        (themes().0, 530.),
        (themes().1, 530.),
        (themes().0, 640.),
        (themes().1, 640.),
    ] {
        let mut w = Window::new(theme, width, 500.);
        w.draw();
        w.draw();
        let nodes = w.ctx.accessibility().nodes;
        let frame = w.target.snapshot();
        let last_ink = |label: &str| {
            let bounds = nodes
                .iter()
                .find(|(_, n)| n.value() == Some(label))
                .unwrap_or_else(|| panic!("Missing {label}"))
                .1
                .bounds()
                .unwrap();
            let stride = width as usize;
            let bg = frame.pixels[4 * stride + 12];
            (bounds.y0.ceil() as usize..bounds.y1.floor() as usize)
                .rev()
                .find(|y| {
                    (bounds.x0.ceil() as usize..bounds.x1.floor() as usize).any(|x| {
                        let p = frame.pixels[y * stride + x];
                        ((p >> 8) & 255).abs_diff((bg >> 8) & 255) > 48
                    })
                })
                .unwrap()
        };
        let base = last_ink("xi");
        assert!(last_ink("Ro").abs_diff(base) <= 1);
        let version = last_ink(concat!("v", env!("CARGO_PKG_VERSION")));
        assert!(base.abs_diff(version) <= 1, "logo {base} version {version}");
    }
}
struct Window {
    host: Host,
    ctx: Context,
    target: Offscreen,
    bounds: (f64, f64),
}

impl Window {
    fn controls_fit(&self, names: &[&str]) {
        let tree = self.ctx.accessibility();
        let mut right = 0.;
        for name in names {
            let area = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(*name))
                .unwrap_or_else(|| panic!("missing {name}"))
                .1
                .bounds()
                .unwrap();
            assert!(
                area.x0 >= right
                    && area.x1 <= self.bounds.0
                    && area.y0 >= 0.
                    && area.y1 <= self.bounds.1,
                "{name} {area:?} previous edge {right}"
            );
            right = area.x1;
        }
    }
    fn new(theme: Theme, width: f32, height: f32) -> Self {
        let mut ctx = Context::new(Theme {
            motion: 0.,
            ..theme
        });
        ctx.set_locale(Locale::zh_cn());
        Self {
            host: Host::default(),
            ctx,
            target: Offscreen::new(width, height, 1.).unwrap(),
            bounds: (width.into(), height.into()),
        }
    }

    fn draw(&mut self) {
        self.ctx.frame(&mut self.target, &mut self.host);
    }

    fn click(&mut self, label: &str) -> cpui::FrameOutput {
        self.draw();
        let nodes = self.ctx.accessibility().nodes;
        let node = nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap_or_else(|| panic!("missing control {label}"))
            .1
            .bounds()
            .unwrap();
        self.ctx.input.pointer = Some((
            ((node.x0 + node.x1) / 2.) as f32,
            ((node.y0 + node.y1) / 2.) as f32,
        ));
        (self.ctx.input.pressed, self.ctx.input.down) = (true, true);
        self.draw();
        (self.ctx.input.released, self.ctx.input.down) = (true, false);
        let output = self.ctx.frame(&mut self.target, &mut self.host);
        self.draw();
        output
    }

    fn open_connections(&mut self) {
        let s = &mut self.host.snapshot;
        s.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
        s.connected = true;
        let label = format!("最近连接  {}", s.recent.len());
        self.click(&label);
        assert!(self.host.view.page == Page::Connections);
    }
}

#[test]
fn pages_share_home_insets_at_default_and_minimum_size() {
    for (width, height) in [(640., 640.), (530., 500.)] {
        let mut w = Window::new(themes().0, width, height);
        w.host.snapshot.recent.push(Connection {
            id: "layout".into(),
            host: "example.org".into(),
            exit: Some(Exit::Proxy),
            ..Default::default()
        });
        let right = f64::from(width) - 16.;
        let inner = right - 12.;
        let rect = |w: &Window, label: &str| {
            w.ctx
                .accessibility()
                .nodes
                .into_iter()
                .find(|(_, n)| n.label().or(n.value()) == Some(label))
                .unwrap_or_else(|| panic!("missing {label}"))
                .1
                .bounds()
                .unwrap()
        };
        let check = |w: &Window, label: &str, x1: f64, y0: f64| {
            let b = rect(w, label);
            assert_eq!((b.x1, b.y0), (x1, y0), "{label} {b:?}");
        };
        w.click("手动配置");
        check(&w, "从剪贴板导入", right, 60.);
        check(&w, "保存并启动", right, f64::from(height) - 40.);
        assert_eq!(rect(&w, "服务器名称").x0, 28.);
        w.click("更新与维护");
        check(&w, "立即更新", inner, 72.);
        w.click("手动规则");
        check(&w, "添加规则", right, 60.);
        w.click("添加规则");
        assert_eq!(rect(&w, "匹配目标").x0, 28.);
        assert_eq!(rect(&w, "保存规则").x1, inner);
        w.click("返回首页");
        w.open_connections();
        assert_eq!(rect(&w, "匹配 1 / 1 条").x0, 16.);
        assert_eq!(rect(&w, "改为直连").x1, right);
    }
}

#[test]
fn connection_filters_use_one_clear_icon_independent_of_history_at_minimum_width() {
    let mut window = Window::new(themes().0, 530., 500.);
    window.host.snapshot.admin = true;
    window.host.snapshot.recent = vec![
        Connection {
            id: "first".into(),
            host: "example.org".into(),
            network: "TCP".into(),
            process: "Browser.exe".into(),
            exit: Some(Exit::Proxy),
            active: true,
            ..Default::default()
        },
        Connection {
            id: "second".into(),
            ip: "192.0.2.33".into(),
            port: 53,
            network: "UDP".into(),
            exit: Some(Exit::Direct),
            ..Default::default()
        },
    ];
    let visible = |window: &Window, label: &str| {
        window.ctx.accessibility().nodes.iter().any(|(_, node)| {
            node.label().or(node.value()) == Some(label)
                && node
                    .bounds()
                    .is_some_and(|b| b.x0 >= 0. && b.x1 <= 530. && b.y1 <= 500.)
        })
    };
    window.draw();
    assert!(visible(&window, "设置"));
    window.open_connections();
    assert!(visible(&window, "匹配 2 / 2 条"));
    assert!(visible(&window, "仅活跃"));
    assert!(!visible(&window, "重置"));
    assert!(!visible(&window, "清除筛选"));
    window.click("直连");
    window.click("UDP");
    assert!(visible(&window, "192.0.2.33:53"));
    assert!(!visible(&window, "改为代理"));
    assert!(visible(&window, "清空全部记录"));
    window.click("仅活跃");
    assert!(visible(&window, "没有匹配的连接"));
    window.click("清除筛选");
    assert!(visible(&window, "匹配 2 / 2 条"));
    assert!(!visible(&window, "清除筛选"));
    window.click("搜索连接");
    window.ctx.input.text = "BROWSER".into();
    window.draw();
    window.draw();
    assert!(visible(&window, "匹配 1 / 2 条"));
    window.click("代理");
    window.click("TCP");
    window.click("仅活跃");
    assert!(!visible(&window, Locale::zh_cn().clear));
    assert!(visible(&window, "清除筛选"));
    window.click("清除筛选");
    assert!(!visible(&window, "清除筛选"));
    assert!(visible(&window, "匹配 2 / 2 条"));
    assert!(window.host.actions.is_empty());
    assert!(!visible(&window, "改为代理"));
    window.click("改为直连");
    assert!(matches!(window.host.actions.as_slice(), [Action::Save(s)]
            if s.rules.len() == 1 && s.rules[0].value == "example.org" && s.rules[0].exit == Exit::Direct));
    window.click("清空全部记录");
    assert!(matches!(window.host.actions.last(), Some(Action::Clear)));
    window.host.snapshot.recent.clear();
    window.draw();
    assert!(visible(&window, "还没有连接记录"));
    window.click("返回首页");
    assert!(window.host.view.page == Page::Home);
}

#[test]
fn process_path_is_opt_in_wraps_and_copies_without_changing_the_route() {
    let mut w = Window::new(themes().0, 530., 500.);
    let path = format!(
        r"C:\Program Files\WindowsApps\Example_{}\bin\app.exe",
        "x".repeat(110)
    );
    let row = Connection {
        id: "one".into(),
        host: "example.org".into(),
        process: path.clone(),
        network: "TCP".into(),
        ..Default::default()
    };
    w.host.snapshot.recent = vec![
        row.clone(),
        Connection {
            id: "two".into(),
            process: "browser.exe".into(),
            ..row
        },
    ];
    w.open_connections();
    assert!(w.ctx.accessibility().nodes.iter().all(|(_, n)| {
        n.description() != Some(&path) && n.value() != Some(&path) && n.label() != Some("复制路径")
    }));
    w.click("app.exe");
    let nodes = w.ctx.accessibility().nodes;
    let full = nodes
        .iter()
        .find(|(_, n)| n.value() == Some(&path))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(
        full.x0 >= 16. && full.x1 <= 514. && full.y1 - full.y0 > 24.,
        "{full:?}"
    );
    assert_eq!(
        w.click("复制路径").clipboard.as_deref(),
        Some(path.as_str())
    );
    w.click("app.exe");
    assert!(!ui_texts(&w).contains(&path));
    w.click("app.exe");
    w.click("返回首页");
    w.open_connections();
    assert!(!ui_texts(&w).contains(&path));
    assert!(w.host.actions.is_empty());
}

#[test]
fn connection_details_wrap_without_duplicate_hints() {
    let mut window = Window::new(themes().1, 530., 500.);
    let host = format!("{}.{}.example.org", "w".repeat(48), "a".repeat(40));
    let rule = format!("DomainSuffix {host}");
    window.host.snapshot.recent.push(Connection {
        id: "long".into(),
        host: host.clone(),
        rule: rule.clone(),
        process: "browser.exe".into(),
        network: "TCP".into(),
        ..Default::default()
    });
    window.open_connections();
    let nodes = window.ctx.accessibility().nodes;
    for content in [&host, &format!("命中  {rule}")] {
        let (_, node) = nodes
            .iter()
            .find(|(_, node)| node.value() == Some(content))
            .unwrap();
        let bounds = node.bounds().unwrap();
        assert!(
            bounds.x1 <= 530. && bounds.y1 - bounds.y0 > 24.,
            "{content} at {bounds:?}"
        );
        assert!(node.description().is_none());
    }
}

#[test]
fn invalid_server_and_cancel_never_change_the_saved_profile() {
    let mut window = Window::new(themes().0, 530., 500.);
    window.click("手动配置");
    assert!(window.host.view.page == Page::Server);
    window.click("仅保存");
    assert!(window.host.view.notice.is_some());
    window.click("取消");
    assert!(window.host.view.page == Page::Home);
    assert!(window.host.actions.is_empty());
}

#[test]
fn dark_mode_policy_changes_are_requested_once_and_do_not_fake_a_connection() {
    let mut window = Window::new(themes().1, 640., 700.);
    window.host.snapshot.settings.server = Some(Server {
        host: "example.com".into(),
        password: "test-only".into(),
        ..Server::default()
    });
    window.click("全局代理");
    assert!(
        matches!(window.host.actions.as_slice(), [Action::Save(s)] if s.policy == Policy::Global)
    );
    assert!(!window.host.snapshot.connected);
    window.host.actions.clear();
    window.click("启动");
    assert!(matches!(window.host.actions.as_slice(), [Action::Connect]));
    assert!(!window.host.snapshot.connected);
}

#[test]
fn editing_an_imported_profile_preserves_ca_and_rates() {
    let server = Server {
        host: "example.org".into(),
        password: "test-only".into(),
        up: "3 Mbps".into(),
        down: "5 Mbps".into(),
        ca_pem: include_str!("../../tests/fixtures/test-ca.pem").into(),
        ..Server::default()
    };
    let mut window = Window::new(themes().0, 640., 960.);
    window.host.snapshot.settings.server = Some(server.clone());
    window.click("编辑服务器");
    window.click("保存服务器");
    assert!(
        matches!(window.host.actions.as_slice(), [Action::Save(s)] if s.server.as_ref() == Some(&server))
    );
}

#[test]
fn exact_correction_reactivates_one_rule_without_replacing_suffix() {
    let mut state = UiState::default();
    let mut settings = Settings::default();
    settings.rules.push(Rule {
        kind: RuleKind::Suffix,
        value: "example.com".into(),
        ..Rule::default()
    });
    settings.rules.push(Rule {
        value: "a.example.com".into(),
        enabled: false,
        ..Rule::default()
    });
    let mut actions = vec![];
    state.quick_rule(&settings, "A.example.com", Exit::Proxy, &mut |a| {
        actions.push(a)
    });
    let [Action::Save(next)] = actions.as_slice() else {
        panic!("no save")
    };
    assert_eq!(next.rules.len(), 2);
    assert_eq!(next.rules[0], settings.rules[0]);
    assert_eq!(next.rules[1].exit, Exit::Proxy);
    assert!(next.rules[1].enabled);
}

#[test]
fn proxy_override_requires_an_explicit_decision() {
    let mut window = Window::new(themes().0, 640., 700.);
    let prompt = Confirmation {
        accept: "临时替换",
        note: "检测到现有系统代理，是否临时替换？".into(),
    };
    window.host.snapshot.confirmation = Some(prompt.clone());
    window.draw();
    window.draw();
    assert!(window.host.actions.is_empty());
    window.click("取消");
    assert!(matches!(window.host.actions.as_slice(), [Action::Cancel]));
    window.host.snapshot.confirmation = None;
    window.draw();
    window.host.snapshot.confirmation = Some(prompt);
    window.click("临时替换");
    assert!(matches!(
        window.host.actions.as_slice(),
        [Action::Cancel, Action::Confirm]
    ));
}

#[test]
fn startup_is_a_home_toggle_and_never_enables_the_proxy() {
    let mut window = Window::new(themes().0, 530., 500.);
    window.click("开机启动");
    assert!(
        matches!(window.host.actions.as_slice(), [Action::Save(s)] if s.autostart && s.server.is_none())
    );
    window.host.actions.clear();
    window.host.snapshot.settings.autostart = true;
    window.click("开机启动");
    assert!(matches!(window.host.actions.as_slice(), [Action::Save(s)] if !s.autostart));
}

#[test]
fn home_has_capture_and_rule_shortcuts_before_configuration() {
    let mut window = Window::new(themes().0, 530., 500.);
    window.click("TUN");
    assert!(
        matches!(window.host.actions.as_slice(), [Action::Save(s)] if s.capture == Capture::Tun)
    );
    window.click("添加规则");
    assert!(window.host.view.page == Page::Exceptions && window.host.view.draft.is_some());
}

#[test]
fn saved_server_can_be_started_and_stopped_from_home() {
    let mut window = Window::new(themes().0, 530., 500.);
    window.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
    window.click("启动");
    window.host.snapshot.connected = true;
    window.click("停止");
    assert!(matches!(
        window.host.actions.as_slice(),
        [Action::Connect, Action::Disconnect]
    ));
}

#[test]
fn home_distinguishes_session_recovery_from_new_connection_failure() {
    let mut window = Window::new(themes().1, 530., 500.);
    window.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
    window.host.snapshot.connected = true;
    window.host.snapshot.exit_delay = "出口请求  123 ms  ·  Google".into();
    for (health, title) in [
        (NodeHealth::CurrentOnly, "已连接，新建失败"),
        (NodeHealth::Reconnected(124), "已自动重连"),
        (NodeHealth::Healthy(125), "已连接"),
        (NodeHealth::Failed, "节点异常，将重试"),
    ] {
        window.host.snapshot.node_health = Some(health);
        window.draw();
        assert!(ui_texts(&window).contains(&title.to_string()));
        window.controls_fit(&["停止", "测延迟"]);
    }
}

#[test]
fn traffic_period_defaults_to_persisted_totals_and_keeps_live_speed() {
    let mut w = Window::new(themes().0, 530., 640.);
    let s = &mut w.host.snapshot;
    s.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
    s.cumulative.down = crate::traffic::Split::new(902, 900, 2).unwrap();
    s.monthly.counts.down = crate::traffic::Split::new(360, 300, 60).unwrap();
    w.draw();
    assert!(ui_texts(&w).contains(&format!("v{}", env!("CARGO_PKG_VERSION"))));
    assert!(ui_texts(&w).contains(&"902 B".to_string()));
    assert!(!ui_texts(&w).contains(&"本次流量".to_string()));
    w.host.snapshot.connected = true;
    w.host.snapshot.traffic.down = crate::traffic::Split::new(42, 40, 2).unwrap();
    w.host.snapshot.traffic.down_speed = crate::traffic::Split::new(12, 10, 2).unwrap();
    w.draw();
    assert!(ui_texts(&w).contains(&"12 B/s".to_string()));
    w.click("本月流量");
    w.draw();
    w.controls_fit(&["累计流量", "本月流量", "本次流量", "最近连接  0"]);
    assert!(ui_texts(&w).contains(&"360 B".to_string()));
    assert!(ui_texts(&w).contains(&"12 B/s".to_string()));
    w.click("本次流量");
    assert!(ui_texts(&w).contains(&"42 B".to_string()));
    assert!(ui_texts(&w).contains(&"12 B/s".to_string()));
    w.click("累计流量");
    assert!(ui_texts(&w).contains(&"902 B".to_string()));
    assert!(w.host.actions.is_empty());
}

#[test]
fn home_opens_each_traffic_row_as_a_filter_without_changing_the_policy() {
    let mut window = Window::new(themes().1, 530., 640.);
    let state = &mut window.host.snapshot;
    state.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
    state.connected = true;
    state.node_ping = "节点 Ping  143 ms  ·  IPv4  3/3  ·  12:05:06".into();
    state.exit_delay = "出口请求  212 ms  ·  Google  ·  12:05:07".into();
    state.traffic.down.proxy = 250;
    state.traffic.down.total = 250;
    state.recent = [Exit::Proxy, Exit::Direct]
        .into_iter()
        .map(|exit| Connection {
            id: exit.label().into(),
            host: format!("{}.test", exit.label()),
            exit: Some(exit),
            ..Default::default()
        })
        .collect();
    window.draw();
    assert!(!ui_texts(&window).iter().any(|t| t == "连接"));
    for label in [
        "合计",
        "节点 Ping  143 ms  ·  IPv4  3/3  ·  12:05:06",
        "出口请求  212 ms  ·  Google  ·  12:05:07",
    ] {
        assert!(
            window
                .ctx
                .accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some(label)
                    && n.bounds().is_some_and(|b| b.x1 <= 530. && b.y1 <= 620.)),
            "{label}"
        );
    }
    assert!(window.ctx.accessibility().nodes.iter().all(|(_, n)| {
        let text = n.label().or(n.value()).unwrap_or_default();
        !text.contains("未归类")
    }));
    for (button, host) in [("代理", "代理.test"), ("直连", "直连.test")] {
        window.click(button);
        assert!(window.host.view.page == Page::Connections);
        for label in [host, "匹配 1 / 2 条"] {
            assert!(
                window
                    .ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()) == Some(label)),
                "{label}"
            );
        }
        window.click("返回首页");
    }
    assert!(window.host.actions.is_empty());
    window.click("测延迟");
    assert!(matches!(
        window.host.actions.as_slice(),
        [Action::MeasureLatency]
    ));
    for (connected, policy) in [(true, Policy::Direct), (false, Policy::Rule)] {
        window.host.snapshot.connected = connected;
        window.host.snapshot.settings.policy = policy;
        window.draw();
        assert!(window.ctx.accessibility().nodes.iter().all(|(_, n)| {
            !n.label()
                .or(n.value())
                .unwrap_or_default()
                .contains("出口请求")
        }));
    }
}

#[test]
fn quick_import_needs_a_deliberate_start_click() {
    let mut window = Window::new(themes().1, 640., 700.);
    window.host.preview = Some(parse_link("hy2://fixture@example.org").unwrap());
    window.draw();
    window.draw();
    assert!(window.host.actions.is_empty());
    window.click("保存并启动");
    assert!(
        matches!(window.host.actions.as_slice(),[Action::SaveAndConnect(s)] if s.server.as_ref().is_some_and(|server| server.host=="example.org"))
    );
}

#[test]
fn update_now_does_not_start_the_proxy() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.click("更新规则");
    assert!(matches!(w.host.actions.as_slice(), [Action::Update]));
    assert!(!w.host.snapshot.connected);
}

fn ui_texts(w: &Window) -> Vec<String> {
    w.ctx
        .accessibility()
        .nodes
        .into_iter()
        .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned))
        .collect()
}

#[test]
fn home_prioritizes_yaml_without_hiding_manual_entry() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.draw();
    let bounds = |label: &str| {
        w.ctx
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let yaml = bounds("导入 YAML");
    let link = bounds("导入链接");
    let manual = bounds("手动配置");
    assert!(yaml.x0 <= 30. && yaml.y1 <= 220., "import button: {yaml:?}");
    assert!(yaml.x1 < link.x0 && link.x1 < manual.x0 && manual.x1 <= 530.);
}

#[test]
fn quick_undo_finds_its_rule_after_an_earlier_queued_insert() {
    let mut w = Window::new(themes().1, 530., 540.);
    w.host.snapshot.recent = vec![Connection {
        id: "q".into(),
        host: "cdn.example.org".into(),
        exit: Some(Exit::Proxy),
        active: true,
        ..Default::default()
    }];
    w.open_connections();
    w.click("改为直连");
    let Some(Action::Save(saved)) = w.host.actions.pop() else {
        panic!("not saved")
    };
    let earlier = Rule {
        value: "other.example.org".into(),
        ..Default::default()
    };
    w.host.snapshot.settings.rules.push(earlier.clone());
    w.host.snapshot.settings.rules.extend(saved.rules);
    w.host.snapshot.rules_save_id += 2;
    w.draw();
    w.click("撤销");
    let Some(Action::Save(restored)) = w.host.actions.pop() else {
        panic!("not undone")
    };
    assert_eq!(restored.rules, [earlier]);
}

#[test]
fn quick_switch_can_restore_a_disabled_rule_or_remove_a_new_rule() {
    for old in [
        None,
        Some(Rule {
            value: "cdn.example.org".into(),
            exit: Exit::Proxy,
            enabled: false,
            ..Default::default()
        }),
    ] {
        let mut w = Window::new(themes().0, 530., 500.);
        let s = &mut w.host.snapshot;
        s.recent = vec![Connection {
            id: "a".into(),
            host: "cdn.example.org".into(),
            exit: Some(Exit::Proxy),
            active: true,
            ..Default::default()
        }];
        s.settings.rules = old.clone().into_iter().collect();
        w.open_connections();
        w.click("改为直连");
        let Some(Action::Save(saved)) = w.host.actions.pop() else {
            panic!("not saved")
        };
        assert!(saved.rules[0].enabled && saved.rules[0].exit == Exit::Direct);
        assert!(!ui_texts(&w).contains(&"撤销".into()));
        w.host.snapshot.settings = saved;
        w.host.snapshot.rules_save_id += 1;
        w.draw();
        w.draw();
        assert!(ui_texts(&w).iter().any(|t| t.contains("新连接")));
        w.click("撤销");
        let Some(Action::Save(reverted)) = w.host.actions.pop() else {
            panic!("not undone")
        };
        assert_eq!(reverted.rules, old.into_iter().collect::<Vec<_>>());
        assert_eq!(w.host.snapshot.recent[0].exit, Some(Exit::Proxy));
    }
}

#[test]
fn global_mode_has_one_rule_hint_for_the_entire_list() {
    let mut w = Window::new(themes().1, 530., 500.);
    w.host.snapshot.settings.policy = Policy::Global;
    w.host.snapshot.recent = ["a", "b"]
        .into_iter()
        .map(|id| Connection {
            id: id.into(),
            host: format!("{id}.example.org"),
            exit: Some(Exit::Proxy),
            ..Default::default()
        })
        .collect();
    w.open_connections();
    let items = ui_texts(&w);
    assert_eq!(items.iter().filter(|s| s.contains("按规则")).count(), 1);
    assert!(!items.iter().any(|s| s.contains("改为")));
}

#[test]
fn rule_update_shows_live_version_and_offer_to_retry_without_extra_tips() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.view.navigate(Page::Network);
    w.host.snapshot.connected = true;
    w.host.snapshot.active_rules = Some("旧版".into());
    w.host.snapshot.rules_version = "新版".into();
    w.draw();
    w.draw();
    let items = ui_texts(&w);
    assert!(
        items
            .iter()
            .any(|t| t.contains("生效") && t.contains("旧版"))
    );
    assert!(
        items
            .iter()
            .any(|t| t.contains("待加载") && t.contains("新版"))
    );
    w.click("重新加载");
    assert!(matches!(w.host.actions.as_slice(), [Action::Update]));
    w.host.snapshot.active_rules = Some("新版".into());
    w.draw();
    assert!(
        !ui_texts(&w)
            .iter()
            .any(|t| t.contains("待加载") || t.contains("旧版"))
    );
    w.host.view.navigate(Page::Home);
    w.host.snapshot.update_feedback = Some((
        std::time::Instant::now() + std::time::Duration::from_secs(3),
        "已更新",
    ));
    w.draw();
    assert!(ui_texts(&w).contains(&"已更新".into()));
    w.host.snapshot.update_feedback = Some((std::time::Instant::now(), "已更新"));
    w.draw();
    assert!(ui_texts(&w).contains(&"更新规则".into()));
    w.host.snapshot.update_issue = Some(UpdateIssue::Download);
    w.draw();
    assert!(ui_texts(&w).contains(&"重试更新".into()));
}

#[test]
fn maintenance_only_shows_repair_if_there_is_work_to_restore() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.view.navigate(Page::Network);
    w.draw();
    assert!(!ui_texts(&w).contains(&"修复网络".into()));
    w.host.snapshot.recovery = true;
    w.click("修复网络");
    assert!(matches!(w.host.actions.as_slice(), [Action::Repair]));
}

#[test]
fn just_saving_a_profile_is_still_an_option() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.click("手动配置");
    w.host
        .view
        .editor
        .as_mut()
        .unwrap()
        .populate(parse_link("hy2://fixture@example.org").unwrap());
    w.click("保存并启动");
    assert!(matches!(
        w.host.actions.as_slice(),
        [Action::SaveAndConnect(_)]
    ));
    w.host.actions.clear();
    w.click("仅保存");
    assert!(matches!(w.host.actions.as_slice(), [Action::Save(_)]));
}

#[test]
fn explicitly_requested_disconnect_can_cancel_an_inflight_connect() {
    let mut window = Window::new(themes().1, 530., 500.);
    window.host.snapshot.settings.server = Some(Server {
        host: "example.org".into(),
        password: "demo".into(),
        ..Default::default()
    });
    window.host.snapshot.connecting = true;
    window.host.snapshot.busy = true;
    window.click("取消连接");
    assert!(matches!(
        window.host.actions.as_slice(),
        [Action::Disconnect]
    ));
}

fn title_bar_center(window: &Window, label: &str) -> (f32, f32) {
    let button = window
        .ctx
        .accessibility()
        .nodes
        .into_iter()
        .find(|(_, n)| n.label() == Some(label))
        .unwrap_or_else(|| panic!("missing title bar button {label}"))
        .1
        .bounds()
        .unwrap();
    assert!(
        button.x0 >= 0. && button.x1 <= window.bounds.0 && button.y1 <= 56.,
        "{label}: {button:?}"
    );
    (
        ((button.x0 + button.x1) / 2.) as f32,
        ((button.y0 + button.y1) / 2.) as f32,
    )
}

// Capture the release frame itself. The next frame has already consumed the
// request that the native window host receives.
fn title_bar_click(window: &mut Window, label: &str) -> cpui::FrameOutput {
    window.draw();
    window.ctx.input.pointer = Some(title_bar_center(window, label));
    (window.ctx.input.pressed, window.ctx.input.down) = (true, true);
    window.draw();
    (window.ctx.input.released, window.ctx.input.down) = (true, false);
    window.ctx.frame(&mut window.target, &mut window.host)
}

#[test]
fn title_bar_window_buttons_keep_names_without_hover_tooltips() {
    for (label, tooltip) in [("设置", true), ("最小化", false), ("关闭", false)] {
        let mut w = Window::new(themes().0, 530., 500.);
        w.draw();
        w.ctx.input.pointer = Some(title_bar_center(&w, label));
        let now = std::time::Instant::now();
        w.ctx.input.time = Some(now);
        w.draw();
        w.ctx.input.time = Some(now + std::time::Duration::from_secs(1));
        w.draw();
        let shown = w
            .ctx
            .accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.role() == cpui::accesskit::Role::Tooltip);
        assert_eq!(shown, tooltip, "{label}");
    }
}

#[test]
fn close_button_has_distinct_hover_and_pressed_colors_in_both_themes() {
    for theme in [themes().0, themes().1] {
        let mut w = Window::new(theme, 640., 640.);
        w.draw();
        let (x, y) = title_bar_center(&w, "关闭");
        let colors = |w: &Window| {
            let frame = w.target.snapshot();
            let center = y as usize * 640 + x as usize;
            (frame.pixels[center - 9], frame.pixels[center])
        };
        let idle = colors(&w);
        w.ctx.input.pointer = Some((x, y));
        w.draw();
        assert_eq!(colors(&w), (0xffe81123, 0xffffffff));
        (w.ctx.input.pressed, w.ctx.input.down) = (true, true);
        w.draw();
        assert_eq!(colors(&w), (0xffc50f1f, 0xffffffff));
        w.ctx.input.pointer = Some((250., 26.));
        (w.ctx.input.released, w.ctx.input.down) = (true, false);
        let out = w.ctx.frame(&mut w.target, &mut w.host);
        assert!(!out.request_close);
        assert_eq!(colors(&w), idle);
    }
}

#[test]
fn title_bar_only_minimizes_or_requests_close_on_every_page() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.snapshot.admin = true;
    for page in [
        Page::Home,
        Page::Connections,
        Page::Adaptive,
        Page::Server,
        Page::Exceptions,
        Page::Network,
    ] {
        w.host.view.navigate(page);
        w.draw();
        assert!(w.ctx.maximize_button().is_none());
        assert!(
            !w.ctx
                .accessibility()
                .nodes
                .iter()
                .any(|(_, n)| matches!(n.label(), Some("最大化" | "还原" | "全屏")))
        );
        let output = title_bar_click(&mut w, "最小化");
        assert!(output.minimize_window && !output.request_close && !output.drag_window);
        assert_eq!(output.window_maximized, None);
        let output = title_bar_click(&mut w, "关闭");
        assert!(output.request_close && !output.close_window && !output.quit);
        assert!(!output.drag_window && !output.title_bar_double_click);
    }
    assert!(w.host.actions.is_empty());
}

#[test]
fn title_bar_leaves_draggable_space_on_every_page_at_minimum_width() {
    for page in [
        Page::Home,
        Page::Connections,
        Page::Adaptive,
        Page::Server,
        Page::Exceptions,
        Page::Network,
    ] {
        let mut w = Window::new(themes().1, 530., 500.);
        w.host.snapshot.admin = true;
        w.host.view.navigate(page);
        w.draw();
        let edge = match page {
            Page::Home => "开机启动",
            Page::Connections => "自适应  开",
            Page::Adaptive => "自动分流",
            _ => "最小化",
        };
        let x = w
            .ctx
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, n)| n.label() == Some(edge))
            .unwrap()
            .1
            .bounds()
            .unwrap()
            .x0 as f32
            - 28.;
        w.ctx.input.pointer = Some((x, 24.));
        for _ in 0..2 {
            (w.ctx.input.pressed, w.ctx.input.down) = (true, true);
            w.draw();
            (w.ctx.input.released, w.ctx.input.down) = (true, false);
            let out = w.ctx.frame(&mut w.target, &mut w.host);
            assert!(!out.title_bar_double_click, "at {x} before {edge}");
            assert_eq!(out.window_maximized, None);
        }
        (w.ctx.input.pressed, w.ctx.input.down) = (true, true);
        w.draw();
        w.ctx.input.pointer = Some((x + 10., 28.));
        assert!(w.ctx.frame(&mut w.target, &mut w.host).drag_window);
        assert!(w.host.actions.is_empty());
    }
}

#[test]
fn title_bar_admin_navigation_and_startup_stay_clickable_at_minimum_width() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.snapshot.admin = true;
    w.click("开机启动");
    assert!(matches!(w.host.actions.as_slice(), [Action::Save(s)] if s.autostart));
    w.click("设置");
    assert!(w.host.view.page == Page::Server);
    w.click("更新与维护");
    assert!(w.host.view.page == Page::Network);
    w.click("手动规则");
    assert!(w.host.view.page == Page::Exceptions);
    w.click("返回首页");
    assert!(!ui_texts(&w).iter().any(|t| t == "连接"));
    w.open_connections();
}

#[test]
fn proxy_port_editor_validates_and_tracks_saved_settings() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org:443").unwrap());
    w.host.snapshot.settings.autostart = true;
    w.click("设置");
    w.click("更新与维护");
    w.controls_fit(&["本地代理端口", "保存端口"]);
    let port = |w: &Window| {
        w.ctx.accessibility().nodes.iter().find_map(|(_, n)| {
            (n.label() == Some("本地代理端口")).then(|| n.value().unwrap_or_default().to_owned())
        })
    };
    assert_eq!(port(&w).as_deref(), Some("5678"));
    for value in ["0", "65536", "12a", "7891"] {
        w.click("本地代理端口");
        w.ctx.input.push_key(cpui::Key::SelectAll);
        w.draw();
        w.ctx.input.text = value.into();
        w.draw();
        w.click("保存端口");
        if value != "7891" {
            assert!(w.host.actions.is_empty());
            assert!(w.host.view.notice.is_some());
        }
    }
    let [Action::Save(next)] = w.host.actions.as_slice() else {
        panic!("expected one valid port change");
    };
    let expected = Settings {
        proxy_port: 7891,
        ..w.host.snapshot.settings.clone()
    };
    assert!(*next == expected);
    let saved = next.clone();
    w.host.snapshot.error = true;
    w.draw();
    assert_eq!(port(&w).as_deref(), Some("7891"));
    w.host.snapshot.restored_id += 1;
    w.draw();
    w.draw();
    assert_eq!(port(&w).as_deref(), Some("5678"));
    w.host.snapshot.settings = saved;
    w.draw();
    w.draw();
    assert_eq!(port(&w).as_deref(), Some("7891"));
}

#[test]
fn proxy_port_is_read_only_while_running() {
    let mut w = Window::new(themes().1, 530., 500.);
    w.host.snapshot.connected = true;
    w.click("设置");
    w.click("更新与维护");
    let labels = ui_texts(&w);
    assert!(labels.contains(&"127.0.0.1:5678".into()));
    assert!(labels.contains(&"停止后可修改".into()));
    assert!(!labels.contains(&"本地代理端口".into()));
    assert!(!labels.contains(&"保存端口".into()));
    assert!(w.host.actions.is_empty());
}

#[test]
fn home_offers_one_click_update_only_when_a_release_is_available() {
    for (theme, width) in [(themes().0, 530.), (themes().1, 640.)] {
        let mut w = Window::new(theme, width, 500.);
        w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
        w.host.snapshot.connected = true;
        for status in [AppUpdate::Idle, AppUpdate::Checking, AppUpdate::Current] {
            w.host.snapshot.app_update = status;
            w.draw();
            assert!(!ui_texts(&w).iter().any(|s| s.contains("更新并重启")));
        }
        w.host.snapshot.app_update = AppUpdate::Available("1.2.3".into());
        w.draw();
        assert!(ui_texts(&w).iter().any(|s| s.contains("v1.2.3")));
        w.controls_fit(&["更新并重启"]);
        w.host.snapshot.updating = true;
        w.click("更新并重启");
        assert!(w.host.actions.is_empty());
        w.host.snapshot.updating = false;
        w.click("更新并重启");
        assert!(w.host.view.page == Page::Home);
        assert!(matches!(w.host.actions.as_slice(), [Action::UpdateApp(v)] if v == "1.2.3"));
        w.host.snapshot.app_update = AppUpdate::Preparing;
        w.draw();
        assert!(ui_texts(&w).iter().any(|s| s.contains("正在更新 Roxi")));
        assert!(!ui_texts(&w).iter().any(|s| s.contains("更新并重启")));
    }
}

#[test]
fn home_update_respects_elevation_and_keeps_manual_checks_separate() {
    let mut w = Window::new(themes().0, 530., 640.);
    w.host.snapshot.admin = true;
    w.host.snapshot.app_update = AppUpdate::Available("65535.65535.65535".into());
    w.draw();
    let text = ui_texts(&w);
    assert!(text.iter().any(|s| s.contains("普通权限")));
    assert!(!text.iter().any(|s| s == "更新并重启"));
    w.host.snapshot.admin = false;
    w.host.snapshot.recovery = true;
    w.draw();
    assert!(!ui_texts(&w).iter().any(|s| s == "更新并重启"));
    w.host.snapshot.recovery = false;
    w.host.snapshot.app_update = AppUpdate::Idle;
    w.host.view.navigate(Page::Network);
    w.click("检查新版");
    assert!(matches!(w.host.actions.as_slice(), [Action::CheckApp]));
    w.host.snapshot.app_update = AppUpdate::Available("1.2.3".into());
    w.click("更新并重启");
    assert!(matches!(w.host.actions.last(), Some(Action::UpdateApp(v)) if v == "1.2.3"));
}

#[test]
fn maintenance_controls_stay_off_home_and_fit_both_themes() {
    for (theme, width) in [
        (themes().0, 530.),
        (themes().1, 530.),
        (themes().0, 640.),
        (themes().1, 640.),
    ] {
        let mut w = Window::new(theme, width, 500.);
        w.draw();
        w.draw();
        let has = |w: &Window, s: &str| {
            w.ctx
                .accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(s) || n.value() == Some(s))
        };
        assert!(!has(&w, "检查新版"));
        w.click("手动配置");
        w.click("更新与维护");
        for label in ["检查新版", "备份配置", "恢复配置", "诊断"] {
            assert!(has(&w, label), "missing {label}");
        }
        w.controls_fit(&["备份配置", "恢复配置", "诊断"]);
        w.click("诊断");
        assert!(has(&w, "导出"));
        w.click("返回");
        assert!(has(&w, "检查新版"));
        assert!(w.host.actions.is_empty());
    }
}

#[test]
fn restored_profile_invalidates_stale_credentials_before_the_next_edit() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.view.page = Page::Network;
    w.host.view.preview = Some(Server {
        host: "stale.test".into(),
        ..Default::default()
    });
    w.host.view.diagnostics = Some("old".into());
    w.host.snapshot.restored_id = 1;
    w.draw();
    assert!(w.host.view.preview.is_none());
    assert!(w.host.view.diagnostics.is_none());
    assert!(matches!(w.host.view.page, Page::Network));
}

#[test]
fn damaged_profile_exposes_restore_and_keeps_backup_disabled() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.snapshot.repair_only = true;
    w.draw();
    w.click("恢复配置");
    assert!(matches!(w.host.view.page, Page::Network));
    w.draw();
    let tree = w.ctx.accessibility();
    let disabled = |name: &str| {
        tree.nodes
            .iter()
            .find(|(_, node)| node.label() == Some(name))
            .unwrap()
            .1
            .is_disabled()
    };
    assert!(disabled("备份配置"));
    assert!(!disabled("恢复配置"));
}
