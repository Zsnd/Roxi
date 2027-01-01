fn open_rule_library(w: &mut Window) {
    w.draw();
    w.click("分流模式");
    assert!(w.host.view.page == Page::Policy);
    w.click("规则库");
    assert!(w.host.view.page == Page::Library);
}

#[test]
fn adaptive_library_switch_persists_without_editing_the_policy_or_starting_a_session() {
    let mut w = Window::new(themes().0, 768., 512.);
    w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
    open_rule_library(&mut w);
    w.click("最近评估");
    assert!(w.host.view.page == Page::Adaptive);
    assert!(ui_texts(&w).contains(&"连接后自动评估".into()));
    w.click("返回");
    assert!(w.host.view.page == Page::Library);
    w.click("自动分流");
    assert!(
        matches!(w.host.actions.as_slice(), [Action::Save(s)] if !s.adaptive && s.policy==Policy::Rule)
    );
    w.host.snapshot.settings.adaptive = false;
    w.click("最近评估");
    assert!(ui_texts(&w).contains(&"自适应分流已关闭".into()));
    w.click("返回");
    w.click("自动分流");
    assert!(
        matches!(w.host.actions.last(), Some(Action::Save(s)) if s.adaptive && s.policy==Policy::Rule)
    );
    assert_eq!(w.host.actions.len(), 2);
    assert!(!w.host.snapshot.connected);
}

#[test]
fn adaptive_entry_and_status_follow_rule_mode_and_session() {
    let mut w = Window::new(themes().1, 640., 640.);
    w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
    w.host.snapshot.connected = true;
    for mode in [Policy::Global, Policy::Direct] {
        w.host.snapshot.settings.policy = mode;
        w.draw();
        assert!(!ui_texts(&w).iter().any(|s| s.contains("自适应")));
        w.open_connections();
        assert!(!ui_texts(&w).iter().any(|s| s.contains("自适应")));
        w.click("返回首页");
        open_rule_library(&mut w);
        w.click("自动分流");
        assert!(w.host.actions.is_empty());
        w.click("最近评估");
        assert!(ui_texts(&w).contains(&"仅在按规则模式下启用".into()));
        w.host.view.navigate(Page::Home);
    }
    w.host.snapshot.settings.policy = Policy::Rule;
    open_rule_library(&mut w);
    w.click("最近评估");
    assert!(ui_texts(&w).contains(&"当前网络暂不评估".into()));
    w.host.snapshot.adaptive_active = true;
    w.draw();
    assert!(ui_texts(&w).contains(&"等待未命中规则的连接".into()));
    assert!(w.host.actions.is_empty());
}

#[test]
fn adaptive_details_show_automatic_trials_without_per_target_controls() {
    let mut w = Window::new(themes().0, 768., 690.);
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
    w.click("查看详情");
    assert!(w.host.view.page == Page::Detail);
    let entries = ui_texts(&w);
    assert!(entries.contains(&"改为直连".into()));
    assert!(entries.contains(&"代理 · 默认出口 · 自适应".into()));
    assert!(!entries.iter().any(|s| s.contains("评估")));
    w.click("返回");
    w.click("搜索连接");
    w.ctx.input.text = "自适应 app.exe".into();
    w.draw();
    w.draw();
    assert!(ui_texts(&w).contains(&"匹配 1 / 1 条".into()));
    w.click("清除筛选");
    w.click("返回首页");
    open_rule_library(&mut w);
    w.click("最近评估");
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
    w.click("查看评估");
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
    w.click("查看评估");
    let texts = ui_texts(&w);
    assert!(texts.contains(&"自动直连".into()));
    assert!(texts.iter().any(|s| s.contains("长期")));
    assert!(!texts.iter().any(|s| s.contains("7 天")));
    assert!(!texts.iter().any(|s| s.contains("TLS 握手") || s == "0/0"));
    w.click("查看评估");
    w.click("查看连接记录");
    assert!(w.host.view.page == Page::Connections);
    w.click("返回");
    assert!(w.host.view.page == Page::Adaptive);
    w.click("返回");
    assert!(w.host.view.page == Page::Library);
    assert!(w.host.actions.is_empty());
}

#[test]
fn connection_filters_use_one_clear_icon_independent_of_history_at_minimum_width() {
    let mut window = Window::new(themes().0, 640., 480.);
    window.host.snapshot.admin = true;
    window.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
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
                    .is_some_and(|b| b.x0 >= 0. && b.x1 <= 640. && b.y1 <= 480.)
        })
    };
    window.draw();
    assert!(visible(&window, "设置"));
    window.open_connections();
    assert!(visible(&window, "example.org") && visible(&window, "192.0.2.33"));
    let nodes = window.ctx.accessibility().nodes;
    let left = |text: &str| {
        nodes
            .iter()
            .find(|(_, node)| node.value() == Some(text))
            .unwrap()
            .1
            .bounds()
            .unwrap()
            .x0
    };
    assert_eq!(
        left("example.org"),
        left("192.0.2.33"),
        "a divider must not displace the next connection"
    );
    assert!(visible(&window, "仅活跃"));
    assert!(!visible(&window, "重置"));
    assert!(!visible(&window, "清除筛选"));
    window.click("出口");
    window.click("直连");
    window.click("协议");
    window.click("UDP");
    assert!(visible(&window, "匹配 1 / 2 条"));
    window.click("查看详情");
    assert!(visible(&window, "192.0.2.33:53"));
    assert!(!visible(&window, "改为代理"));
    window.click("返回");
    assert!(visible(&window, "匹配 1 / 2 条"));
    assert!(visible(&window, "清空全部记录"));
    window.click("仅活跃");
    assert!(visible(&window, "没有匹配的连接"));
    window.click("清除筛选");
    assert!(visible(&window, "example.org") && visible(&window, "192.0.2.33"));
    assert!(!visible(&window, "清除筛选"));
    window.click("搜索连接");
    window.ctx.input.text = "BROWSER".into();
    window.draw();
    window.draw();
    assert!(visible(&window, "匹配 1 / 2 条"));
    window.click("出口");
    window.click("代理");
    window.click("协议");
    window.click("TCP");
    window.click("仅活跃");
    assert!(!visible(&window, Locale::zh_cn().clear));
    assert!(visible(&window, "清除筛选"));
    window.click("清除筛选");
    assert!(!visible(&window, "清除筛选"));
    assert!(visible(&window, "example.org") && visible(&window, "192.0.2.33"));
    assert!(window.host.actions.is_empty());
    assert!(!visible(&window, "改为代理"));
    window.click("查看详情");
    window.click("改为直连");
    assert!(matches!(window.host.actions.as_slice(), [Action::Save(s)]
            if s.rules.len() == 1 && s.rules[0].value == "example.org" && s.rules[0].exit == Exit::Direct));
    window.click("返回");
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
    let mut w = Window::new(themes().0, 640., 480.);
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
    w.click("查看详情");
    assert!(!ui_texts(&w).contains(&path));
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
        full.x0 >= 16. && full.x1 <= 624. && full.y1 - full.y0 > 24.,
        "{full:?}"
    );
    assert_eq!(
        w.click("复制路径").clipboard.as_deref(),
        Some(path.as_str())
    );
    w.click("app.exe");
    assert!(!ui_texts(&w).contains(&path));
    w.click("app.exe");
    w.click("返回");
    w.click("查看详情");
    assert!(!ui_texts(&w).contains(&path));
    assert!(w.host.actions.is_empty());
}

#[test]
fn connection_details_wrap_without_duplicate_hints() {
    let mut window = Window::new(themes().1, 640., 480.);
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
    window.click("查看详情");
    let nodes = window.ctx.accessibility().nodes;
    for content in [&host, &format!("其他 · {rule}")] {
        let (_, node) = nodes
            .iter()
            .find(|(_, node)| node.value() == Some(content))
            .unwrap();
        let bounds = node.bounds().unwrap();
        assert!(
            bounds.x1 <= 640. && bounds.y1 - bounds.y0 > 24.,
            "{content} at {bounds:?}"
        );
        assert!(node.description().is_none());
    }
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
fn update_now_does_not_start_the_proxy() {
    let mut w = Window::new(themes().0, 768., 512.);
    w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org").unwrap());
    open_rule_library(&mut w);
    w.click("检查更新");
    assert!(matches!(w.host.actions.as_slice(), [Action::Update]));
    assert!(!w.host.snapshot.connected);
}

#[test]
fn quick_undo_finds_its_rule_after_an_earlier_queued_insert() {
    let mut w = Window::new(themes().1, 640., 540.);
    w.host.snapshot.recent = vec![Connection {
        id: "q".into(),
        host: "cdn.example.org".into(),
        exit: Some(Exit::Proxy),
        active: true,
        ..Default::default()
    }];
    w.open_connections();
    w.click("查看详情");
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
        let mut w = Window::new(themes().0, 640., 480.);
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
        w.click("查看详情");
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
        w.click("返回");
        assert!(w.host.view.page == Page::Connections);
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
    let mut w = Window::new(themes().1, 640., 480.);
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
    w.click("查看详情");
    assert!(!ui_texts(&w).iter().any(|s| s.contains("改为")));
    assert!(w.host.actions.is_empty());
}

#[test]
fn rule_update_shows_live_version_and_offer_to_retry_without_extra_tips() {
    let mut w = Window::new(themes().0, 768., 512.);
    w.host.view.navigate(Page::Library);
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
    w.host.snapshot.active_rules = None;
    w.draw();
    assert!(
        ui_texts(&w)
            .iter()
            .any(|s| s.contains("本地版本") && s.contains("新版"))
    );
    w.host.snapshot.update_feedback = Some((
        std::time::Instant::now() + std::time::Duration::from_secs(3),
        "已更新",
    ));
    w.draw();
    assert!(ui_texts(&w).contains(&"已更新".into()));
    w.host.snapshot.update_feedback = Some((std::time::Instant::now(), "已更新"));
    w.draw();
    assert!(ui_texts(&w).contains(&"检查更新".into()));
    w.host.snapshot.update_issue = Some(UpdateIssue::Download);
    w.draw();
    assert!(ui_texts(&w).contains(&"重试更新".into()));
}
