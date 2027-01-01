use super::*;
use cpui::{App, Context, Locale, Offscreen};

include!("server_tests.rs");
include!("rule_tests.rs");
include!("routing_tests.rs");
include!("maintenance_tests.rs");
include!("preview_tests.rs");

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
            self.view.begin_import(server);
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
fn home_keeps_the_design_split_and_primary_actions_in_view() {
    for theme in [themes().0, themes().1] {
        for (width, height, split) in [(768., 512., 336.), (640., 480., 242.)] {
            let mut w = Window::new(theme, width, height);
            w.host.snapshot.settings.server = Some(sample_server());
            w.draw();
            w.draw();
            w.controls_fit(&["启动", "排查问题", "设置"]);
            for name in ["服务器", "接管方式", "分流模式", "设置"] {
                let bounds = w
                    .ctx
                    .accessibility()
                    .nodes
                    .into_iter()
                    .find(|(_, n)| n.label() == Some(name))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                assert!(
                    bounds.x0 >= split && bounds.x1 <= w.bounds.0 && bounds.y1 <= w.bounds.1,
                    "{name} {bounds:?}"
                );
            }
            let frame = w.target.snapshot();
            let edge = width as usize * 12 + split as usize;
            assert_ne!(frame.pixels[edge - 1], frame.pixels[edge]);
            assert_eq!(frame.pixels[edge], frame.pixels[edge + 1]);
            w.click("设置");
            assert!(ui_texts(&w).contains(&format!("v{}", env!("CARGO_PKG_VERSION"))));
        }
    }
}
struct Window {
    host: Host,
    ctx: Context,
    target: Offscreen,
    bounds: (f64, f64),
}

impl Window {
    fn assert_power_locked(&self, label: &str, reason: &str) {
        let tree = self.ctx.accessibility();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap_or_else(|| panic!("missing {label}"));
        assert_eq!(node.role(), cpui::accesskit::Role::Button);
        assert!(node.is_disabled());
        assert!(node.description().is_some_and(|text| text.contains(reason)));
    }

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
        self.click_at(
            ((node.x0 + node.x1) / 2.) as f32,
            ((node.y0 + node.y1) / 2.) as f32,
        )
    }

    fn click_at(&mut self, x: f32, y: f32) -> cpui::FrameOutput {
        self.ctx.input.pointer = Some((x, y));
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
        self.host.view.navigate(Page::Connections);
        self.draw();
        self.draw();
        assert!(self.host.view.page == Page::Connections);
    }
}

#[test]
fn long_server_values_leave_the_controls_visible_at_fractional_scales() {
    for (width, height, scale) in [(640., 480., 1.25), (768., 512., 1.5), (1500., 480., 1.)] {
        let mut w = Window::new(themes().0, width, height);
        w.target = Offscreen::new(width, height, scale).unwrap();
        w.host.snapshot.settings.server = Some(Server {
            name: "W".repeat(80),
            ..sample_server()
        });
        w.draw();
        w.draw();
        w.controls_fit(&["启动", "服务器"]);
        w.controls_fit(&["排查问题", "设置"]);
        let frame = w.target.snapshot();
        assert_eq!(frame.width, (width * scale) as u32);
        assert_eq!(frame.height, (height * scale) as u32);
        let at = |x: f32| {
            frame.pixels[(scale * 10.) as usize * frame.width as usize + (x * scale) as usize]
        };
        assert_eq!(at(height * 0.84), at(width - 120.));
    }
}

#[test]
fn home_selector_values_are_clickable_without_aiming_for_the_arrow() {
    let mut w = sample_window(Page::Home, themes().0, 1.);
    for (y, page) in [
        (164., Page::Server),
        (256., Page::Capture),
        (349., Page::Policy),
    ] {
        w.draw();
        w.draw();
        w.click_at(438., y);
        assert_eq!(w.host.view.page, page);
        w.click("返回首页");
    }
    assert!(w.host.actions.is_empty());
}

#[test]
fn unsaved_choices_cannot_start_the_previous_configuration() {
    let mut w = Window::new(themes().0, 640., 480.);
    w.host.snapshot.settings.server = Some(sample_server());
    w.click("接管方式");
    w.click("TUN");
    assert_eq!(w.host.view.capture, Some(Capture::Tun));
    w.assert_power_locked("启动", "请先保存");
    w.host.snapshot.connecting = true;
    w.draw();
    assert!(w.host.view.capture.is_none());
    assert!(ui_texts(&w).contains(&"取消连接".to_owned()));
    w.host.snapshot.connecting = false;
    w.click("返回首页");
    w.click("服务器");
    w.click("编辑当前");
    w.click("服务器名称");
    w.ctx.input.text = "修改".into();
    w.draw();
    w.draw();
    w.assert_power_locked("启动", "请先保存");
    w.host.snapshot.connected = true;
    w.click("停止");
    assert!(matches!(w.host.actions.as_slice(), [Action::Disconnect]));
}

#[test]
fn repeated_tray_interruptions_resurface_without_losing_an_edit() {
    let mut w = Window::new(themes().0, 640., 480.);
    w.host.snapshot.settings.server = Some(sample_server());
    w.click("服务器");
    w.click("编辑当前");
    w.host.view.notice = Some("旧提示".into());
    w.host.view.dismissed = "连接中断".into();
    w.host.snapshot.message = "连接中断".into();
    w.host.snapshot.error = true;
    w.host.snapshot.recovery = true;
    w.host.view.connection_event();
    w.draw();
    assert!(ui_texts(&w).iter().any(|v| v.contains("连接中断")));
    assert!(!ui_texts(&w).iter().any(|v| v.contains("旧提示")));
    w.click("恢复网络");
    assert!(matches!(w.host.actions.as_slice(), [Action::Repair]));
    assert!(w.host.view.editor.is_some());
}

#[test]
fn nested_pages_return_to_the_origin_at_default_and_minimum_size() {
    for (width, height) in [(768., 512.), (640., 480.)] {
        let mut w = Window::new(themes().0, width, height);
        w.host.snapshot.settings.server = Some(sample_server());
        for (control, page) in [
            ("服务器", Page::Server),
            ("返回首页", Page::Home),
            ("分流模式", Page::Policy),
            ("自定义规则", Page::Exceptions),
            ("添加规则", Page::RuleEditor),
            ("返回", Page::Exceptions),
            ("返回", Page::Policy),
            ("返回首页", Page::Home),
        ] {
            w.click(control);
            assert_eq!(w.host.view.page, page, "{control} at {width}x{height}");
        }
        assert!(w.host.view.history.is_empty());
        assert!(w.host.view.draft.is_none());
        assert!(w.host.actions.is_empty());
    }
}

#[test]
fn invalid_server_and_cancel_never_change_the_saved_profile() {
    let mut window = Window::new(themes().0, 530., 500.);
    window.click("手动填写");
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
    window.click("分流模式");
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
    window.click("服务器");
    window.click("编辑当前");
    window.click("保存并应用");
    assert!(
        matches!(window.host.actions.as_slice(), [Action::Save(s)] if s.server.as_ref() == Some(&server))
    );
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
fn capture_changes_are_explicit_and_cannot_interrupt_a_running_session() {
    let mut w = Window::new(themes().0, 640., 480.);
    w.host.snapshot.settings.server = Some(sample_server());
    w.click("接管方式");
    w.click("TUN");
    assert!(w.host.actions.is_empty());
    w.click("返回首页");
    assert!(w.host.view.capture.is_none());
    w.click("接管方式");
    w.click("TUN");
    w.click("确定");
    assert!(matches!(w.host.actions.as_slice(),[Action::Save(s)] if s.capture==Capture::Tun));
    w.host.snapshot.connected = true;
    w.click("接管方式");
    w.click("TUN");
    w.click("确定");
    assert_eq!(w.host.actions.len(), 1);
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
        (NodeHealth::CurrentOnly, "当前可用，新建连接失败"),
        (NodeHealth::Reconnected(124), "已自动重连"),
        (NodeHealth::Healthy(125), "已连接"),
        (NodeHealth::Failed, "正在重试"),
    ] {
        window.host.snapshot.node_health = Some(health);
        window.draw();
        assert!(ui_texts(&window).contains(&title.to_string()));
        window.controls_fit(&["停止", "排查问题"]);
    }
}

#[test]
fn traffic_defaults_to_month_and_keeps_live_speed_independent_of_period() {
    let mut w = Window::new(themes().0, 640., 840.);
    let s = &mut w.host.snapshot;
    s.settings.server = Some(sample_server());
    s.cumulative.down = crate::traffic::Split::new(902, 900, 2).unwrap();
    s.monthly.counts.down = crate::traffic::Split::new(360, 300, 60).unwrap();
    w.click("设置");
    w.click("流量统计");
    assert!(ui_texts(&w).contains(&"本月流量".into()));
    assert!(ui_texts(&w).contains(&"360 B".into()));
    w.host.snapshot.connected = true;
    w.host.snapshot.traffic.down = crate::traffic::Split::new(42, 40, 2).unwrap();
    w.host.snapshot.traffic.down_speed = crate::traffic::Split::new(12, 10, 2).unwrap();
    w.click("分项流量与实时速度");
    for (period, total) in [("本次", "42 B"), ("累计", "902 B"), ("本月", "360 B")] {
        w.click(period);
        assert!(ui_texts(&w).contains(&total.to_string()), "{period}");
        assert!(ui_texts(&w).contains(&"12 B/s".to_string()), "{period}");
    }
    assert!(w.host.actions.is_empty());
}

#[test]
fn traffic_opens_each_exit_row_as_a_filter_without_changing_the_policy() {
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
    window.click("设置");
    window.click("流量统计");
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
        window.click("返回");
        assert_eq!(window.host.view.page, Page::Traffic);
    }
    assert!(window.host.actions.is_empty());
    window.click("返回");
    window.click("排查问题");
    window.host.view.navigate(Page::Check);
    window.draw();
    for label in [
        &window.host.snapshot.node_ping,
        &window.host.snapshot.exit_delay,
    ] {
        assert!(ui_texts(&window).contains(label));
    }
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

fn ui_texts(w: &Window) -> Vec<String> {
    w.ctx
        .accessibility()
        .nodes
        .into_iter()
        .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned))
        .collect()
}

#[test]
fn first_launch_offers_import_manual_entry_and_backup_without_a_power_control() {
    let mut w = Window::new(themes().0, 640., 480.);
    w.draw();
    w.draw();
    let nodes = w.ctx.accessibility().nodes;
    let mut edge = 0.;
    for name in ["粘贴链接", "导入 YAML 文件", "手动填写", "从备份恢复"] {
        let rect = nodes
            .iter()
            .find(|(_, n)| n.label() == Some(name))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(
            rect.x0 >= 242. && rect.y0 >= edge && rect.x1 <= 640. && rect.y1 <= 480.,
            "{name} {rect:?}"
        );
        edge = rect.y1;
    }
    assert!(
        !ui_texts(&w)
            .iter()
            .any(|v| matches!(v.as_str(), "启动" | "接管方式" | "分流模式"))
    );
    w.click("从备份恢复");
    assert_eq!(w.host.view.page, Page::Backup);
    assert!(w.host.actions.is_empty());
}

#[test]
fn just_saving_a_profile_is_still_an_option() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.click("手动填写");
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
    for label in ["最小化", "关闭"] {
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
        assert!(!shown, "{label}");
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
        let edge = "最小化";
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
fn admin_navigation_and_startup_stay_clickable_at_minimum_width() {
    let mut w = Window::new(themes().0, 640., 480.);
    w.host.snapshot.admin = true;
    w.host.snapshot.settings.server = Some(sample_server());
    w.click("设置");
    assert_eq!(w.host.view.page, Page::Settings);
    w.click("开机启动");
    assert!(matches!(w.host.actions.as_slice(), [Action::Save(s)] if s.autostart));
    w.click("更新与维护");
    assert_eq!(w.host.view.page, Page::Network);
    w.click("返回");
    assert_eq!(w.host.view.page, Page::Settings);
    w.click("返回首页");
    assert_eq!(w.host.view.page, Page::Home);
    assert_eq!(w.host.actions.len(), 1);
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
    assert_eq!(w.host.view.page, Page::Home);
}
