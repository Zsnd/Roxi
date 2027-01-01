#[test]
fn startup_is_a_settings_toggle_and_never_enables_the_proxy() {
    let mut window = Window::new(themes().0, 530., 500.);
    window.click("设置");
    assert_eq!(window.host.view.page, Page::Settings);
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
fn maintenance_only_shows_repair_if_there_is_work_to_restore() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.view.navigate(Page::Recovery);
    w.draw();
    assert!(!ui_texts(&w).contains(&"检查并恢复网络".into()));
    w.host.snapshot.recovery = true;
    w.click("检查并恢复网络");
    assert!(matches!(w.host.actions.as_slice(), [Action::Repair]));
}

#[test]
fn proxy_port_editor_validates_and_tracks_saved_settings() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org:443").unwrap());
    w.host.snapshot.settings.autostart = true;
    w.click("设置");
    w.click("本地代理端口");
    w.controls_fit(&["本地代理端口"]);
    w.controls_fit(&["保存端口"]);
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
    assert!(w.host.view.page == Page::Home);
    w.click("设置");
    w.click("本地代理端口");
    assert_eq!(port(&w).as_deref(), Some("5678"));
    w.host.snapshot.settings = saved;
    w.draw();
    w.draw();
    assert_eq!(port(&w).as_deref(), Some("7891"));
}

#[test]
fn proxy_port_is_read_only_while_running() {
    let mut w = Window::new(themes().1, 530., 500.);
    w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org:443").unwrap());
    w.host.snapshot.connected = true;
    w.click("设置");
    w.click("本地代理端口");
    let labels = ui_texts(&w);
    assert!(labels.contains(&"127.0.0.1:5678".into()));
    assert!(labels.contains(&"停止后可修改".into()));
    assert!(!labels.contains(&"本地代理端口".into()));
    assert!(!labels.contains(&"保存端口".into()));
    assert!(w.host.actions.is_empty());
}

#[test]
fn pending_port_blocks_start_and_survives_a_tray_session() {
    let mut w = Window::new(themes().0, 640., 480.);
    w.host.snapshot.settings.server = Some(sample_server());
    w.host.snapshot.settings.proxy_port = 8990;
    w.click("设置");
    w.click("本地代理端口");
    for text in ["bad", "8991"] {
        w.click("本地代理端口");
        w.ctx.input.push_key(cpui::Key::SelectAll);
        w.draw();
        w.ctx.input.text = text.into();
        w.draw();
        w.draw();
        w.assert_power_locked("启动", "请先保存");
        w.click("启动");
        assert!(w.host.actions.is_empty());
    }
    w.host.snapshot.connecting = true;
    w.host.snapshot.busy = true;
    w.click("取消连接");
    assert!(matches!(w.host.actions.pop(), Some(Action::Disconnect)));
    w.host.snapshot.cancelling = true;
    w.draw();
    w.assert_power_locked("取消连接", "正在取消");
    w.host.snapshot.cancelling = false;
    w.host.snapshot.connecting = false;
    w.host.snapshot.busy = false;
    w.host.snapshot.connected = true;
    w.draw();
    let labels = ui_texts(&w);
    assert!(labels.contains(&"127.0.0.1:8990".into()));
    assert!(
        labels
            .iter()
            .any(|s| s.contains("已保存的端口 8990") && s.contains("草稿已保留"))
    );
    w.click("停止");
    assert!(matches!(w.host.actions.pop(), Some(Action::Disconnect)));
    w.host.snapshot.connected = false;
    w.draw();
    w.assert_power_locked("启动", "请先保存");
    w.click("保存端口");
    let Some(Action::Save(settings)) = w.host.actions.pop() else {
        panic!("lost the port draft");
    };
    assert_eq!(settings.proxy_port, 8991);
    w.host.snapshot.settings = settings;
    w.click("启动");
    assert!(matches!(w.host.actions.as_slice(), [Action::Connect]));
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
    w.click("检查更新");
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
        w.host.snapshot.settings.server = Some(parse_link("hy2://test@example.org:443").unwrap());
        w.draw();
        w.draw();
        let has = |w: &Window, s: &str| {
            w.ctx
                .accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(s) || n.value() == Some(s))
        };
        for label in ["检查更新", "备份配置", "诊断预览", "开机启动"] {
            assert!(!has(&w, label));
        }
        w.click("设置");
        assert!(
            ui_texts(&w)
                .iter()
                .any(|s| s.contains("托盘不可用时会断开并退出"))
        );
        w.host.snapshot.rules_version = "fixture".into();
        w.host.snapshot.active_rules = Some(w.host.snapshot.rules_version.clone());
        w.click("更新与维护");
        assert!(has(
            &w,
            &format!("已加载 {} 份规则", crate::engine::RULE_COUNT)
        ));
        for label in ["检查更新", "规则库", "配置备份与恢复", "诊断预览"] {
            w.controls_fit(&[label]);
        }
        w.click("配置备份与恢复");
        for label in ["备份配置", "从备份恢复"] {
            w.controls_fit(&[label]);
        }
        w.click("返回");
        w.click("诊断预览");
        w.controls_fit(&["导出诊断"]);
        w.click("返回");
        assert!(has(&w, "检查更新"));
        assert!(w.host.actions.is_empty());
    }
}

#[test]
fn damaged_profile_exposes_restore_and_keeps_backup_disabled() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.host.snapshot.repair_only = true;
    w.draw();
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
    assert!(!disabled("从备份恢复"));
}
