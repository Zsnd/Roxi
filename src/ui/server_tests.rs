#[test]
fn server_list_keeps_long_profiles_and_switch_controls_in_bounds() {
    let current = parse_link("hy2://hidden-secret@one.example.org").unwrap();
    let backup = Server {
        name: "备用".repeat(40),
        host: vec!["w".repeat(62); 4].join("."),
        password: "private-password".into(),
        ..Default::default()
    };
    for theme in [themes().0, themes().1] {
        let mut w = Window::new(theme, 530., 500.);
        w.host.snapshot.connected = true;
        w.host.snapshot.settings.server = Some(current.clone());
        w.host.snapshot.settings.backups.push(backup.clone());
        w.draw();
        w.controls_fit(&["切换服务器", "编辑服务器"]);
        w.click("切换服务器");
        w.controls_fit(&["导入 YAML", "导入链接", "添加服务器"]);
        w.controls_fit(&["切换至备用 1", "编辑备用 1", "删除备用 1"]);
        assert!(!w.host.snapshot.settings.auto_switch);
        assert!(
            ui_texts(&w)
                .iter()
                .all(|text| !text.contains("hidden-secret") && !text.contains("private-password"))
        );
        w.click("自动切换");
        let Some(Action::Save(next)) = w.host.actions.pop() else {
            panic!("missing opt-in")
        };
        assert!(
            next.auto_switch
                && next.server.as_ref() == Some(&current)
                && next.backups.as_slice() == std::slice::from_ref(&backup)
        );
        w.host.snapshot.settings = next;
        w.click("切换至备用 1");
        let Some(Action::Save(next)) = w.host.actions.pop() else {
            panic!("missing switch")
        };
        assert!(
            next.auto_switch
                && next.server.as_ref() == Some(&backup)
                && next.backups.as_slice() == std::slice::from_ref(&current)
        );
        assert!(w.host.snapshot.settings.server.as_ref() == Some(&current));
        w.host.snapshot.settings = next;
        w.host.snapshot.message = "已切换到备用服务器".into();
        w.draw();
        assert!(
            ui_texts(&w)
                .iter()
                .any(|s| s.contains("已切换到备用服务器"))
        );
        w.click("返回首页");
        assert!(w.host.view.page == Page::Home);
        w.controls_fit(&["切换服务器", "编辑服务器"]);
    }
}

#[test]
fn correcting_an_import_after_failed_start_edits_the_committed_profile() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.click("手动配置");
    w.host.preview = Some(parse_link("hy2://secret@one.example.org").unwrap());
    w.draw();
    w.click("保存并启动");
    let Some(Action::SaveAndConnect(next)) = w.host.actions.pop() else {
        panic!("missing import")
    };
    w.host.snapshot.settings = next;
    w.host.snapshot.error = true;
    w.draw();
    let corrected = parse_link("hy2://fixture@two.example.org").unwrap();
    w.host
        .view
        .editor
        .as_mut()
        .unwrap()
        .populate(corrected.clone());
    w.click("保存服务器");
    assert!(
        matches!(w.host.actions.as_slice(), [Action::Save(s)] if s.server.as_ref() == Some(&corrected) && s.backups.is_empty())
    );
}

#[test]
fn server_limit_blocks_additions_without_blocking_existing_edits() {
    let mut w = Window::new(themes().1, 530., 500.);
    w.host.snapshot.settings.server = Some(parse_link("hy2://secret@one.example.org").unwrap());
    w.host.snapshot.settings.backups = (1..Settings::MAX_SERVERS)
        .map(|index| parse_link(&format!("hy2://fixture@node{index}.example.org")).unwrap())
        .collect();
    w.click("切换服务器");
    w.controls_fit(&["导入 YAML", "导入链接", "添加服务器"]);
    let tree = w.ctx.accessibility();
    for label in ["导入 YAML", "导入链接", "添加服务器"] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label) && node.is_disabled())
        );
    }
    w.click("编辑当前");
    w.controls_fit(&["导入 YAML", "从剪贴板导入"]);
    assert!(w.host.view.editor.is_some() && w.host.actions.is_empty());
}

#[test]
fn server_import_adds_a_backup_and_an_explicit_edit_updates_only_that_backup() {
    let mut w = Window::new(themes().0, 530., 500.);
    let current = parse_link("hy2://secret@one.example.org").unwrap();
    let backup = parse_link("hy2://fixture@two.example.org").unwrap();
    let edited = parse_link("hy2://replacement@three.example.org:1443").unwrap();
    w.host.snapshot.settings.server = Some(current.clone());
    w.click("服务器列表");
    w.click("自动切换");
    assert!(w.host.actions.is_empty());
    w.host.preview = Some(backup.clone());
    w.draw();
    w.draw();
    assert!(!ui_texts(&w).contains(&"保存并启动".into()));
    w.click("填入表单");
    w.click("保存为备用");
    let Some(Action::Save(next)) = w.host.actions.pop() else {
        panic!("missing backup")
    };
    assert!(
        !next.auto_switch && next.server.as_ref() == Some(&current) && next.backups == [backup]
    );
    w.host.snapshot.settings = next;
    w.click("编辑备用 1");
    w.host.preview = Some(edited.clone());
    w.click("填入表单");
    w.click("保存服务器");
    let Some(Action::Save(next)) = w.host.actions.pop() else {
        panic!("missing edit")
    };
    assert!(next.server.as_ref() == Some(&current) && next.backups == [edited]);
    w.host.snapshot.settings = next;
    w.click("添加服务器");
    w.host.view.editor.as_mut().unwrap().populate(current);
    w.click("保存为备用");
    assert!(w.host.actions.is_empty() && w.host.view.notice.is_some());
}

#[test]
fn failover_never_retargets_a_draft_or_a_delete_confirmation() {
    let mut w = Window::new(themes().0, 530., 500.);
    let current = parse_link("hy2://secret@one.example.org").unwrap();
    let backup = parse_link("hy2://fixture@two.example.org").unwrap();
    let edit = parse_link("hy2://replacement@three.example.org").unwrap();
    w.host.snapshot.settings.server = Some(current.clone());
    w.host.snapshot.settings.backups.push(backup.clone());
    w.host.snapshot.settings.auto_switch = true;
    w.click("编辑服务器");
    w.host.view.editor.as_mut().unwrap().populate(edit.clone());
    w.host.snapshot.settings.select_backup(0).unwrap();
    w.click("返回首页");
    w.click("继续编辑");
    w.click("保存服务器");
    let Some(Action::Save(next)) = w.host.actions.pop() else {
        panic!("missing edit")
    };
    assert!(next.server.as_ref() == Some(&backup) && next.backups == [edit]);
    w.host.snapshot.settings = next;
    w.click("删除当前");
    assert!(w.host.view.deleting_server.is_none());
    w.click("删除备用 1");
    w.host.snapshot.settings.select_backup(0).unwrap();
    w.click("删除");
    assert!(w.host.actions.is_empty());
    w.click("删除备用 1");
    w.click("取消");
    assert!(w.host.actions.is_empty());
    w.click("删除备用 1");
    w.click("删除");
    assert!(
        matches!(w.host.actions.as_slice(), [Action::Save(s)] if s.backups.is_empty() && !s.auto_switch && s.server == w.host.snapshot.settings.server)
    );
}

#[test]
fn a_save_acknowledgement_preserves_later_edits_to_the_same_server() {
    let mut w = Window::new(themes().1, 530., 500.);
    let current = parse_link("hy2://secret@one.example.org").unwrap();
    let backup = parse_link("hy2://fixture@two.example.org").unwrap();
    let edited = parse_link("hy2://replacement@three.example.org").unwrap();
    w.host.snapshot.settings.server = Some(current.clone());
    w.click("服务器列表");
    w.click("添加服务器");
    w.host.view.editor.as_mut().unwrap().populate(backup);
    w.click("保存为备用");
    let Some(Action::Save(next)) = w.host.actions.pop() else {
        panic!("missing backup")
    };
    w.host
        .view
        .editor
        .as_mut()
        .unwrap()
        .populate(edited.clone());
    w.host.snapshot.settings = next;
    w.click("保存服务器");
    assert!(
        matches!(w.host.actions.as_slice(), [Action::Save(s)] if s.server.as_ref() == Some(&current) && s.backups.as_slice() == std::slice::from_ref(&edited))
    );
}

#[test]
fn server_import_shows_and_copies_only_the_full_fingerprint() {
    let mut w = Window::new(themes().0, 530., 500.);
    let pin = "0123456789abcdef".repeat(4);
    let url = format!("hy2://hidden-secret@example.org?pinSHA256={pin}");
    w.host.preview = Some(parse_link(&url).unwrap());
    w.draw();
    w.draw();
    let nodes = w.ctx.accessibility().nodes;
    assert!(nodes.iter().all(|(_, node)| {
        !node.label().unwrap_or_default().contains("hidden-secret")
            && !node.value().unwrap_or_default().contains("hidden-secret")
    }));
    let bounds = |text: &str| {
        nodes
            .iter()
            .find(|(_, n)| n.value().or(n.label()) == Some(text))
            .unwrap_or_else(|| panic!("missing {text}"))
            .1
            .bounds()
            .unwrap()
    };
    let full = bounds(&pin);
    assert!(
        full.x0 >= 0. && full.x1 <= 530. && full.y0 > 0. && full.y1 < 500.,
        "{full:?}"
    );
    let copy = bounds("复制指纹");
    w.ctx.input.pointer = Some((
        ((copy.x0 + copy.x1) / 2.) as f32,
        ((copy.y0 + copy.y1) / 2.) as f32,
    ));
    (w.ctx.input.pressed, w.ctx.input.down) = (true, true);
    w.draw();
    (w.ctx.input.released, w.ctx.input.down) = (true, false);
    let out = w.ctx.frame(&mut w.target, &mut w.host);
    assert_eq!(out.clipboard, Some(pin));
    assert!(w.host.actions.is_empty());
    w.click("保存并启动");
    assert!(matches!(
        w.host.actions.as_slice(),
        [Action::SaveAndConnect(_)]
    ));
}

#[test]
fn server_import_keeps_long_host_and_form_actions_in_view() {
    let mut w = Window::new(themes().1, 530., 500.);
    let host = vec!["w".repeat(62); 4].join(".");
    let server = Server {
        sni: format!("m{host}"),
        host,
        password: "secret".to_owned(),
        obfs: "salamander".to_owned(),
        obfs_password: "obfs-secret".to_owned(),
        fingerprint: vec!["9A"; 32].join(":"),
        ..Default::default()
    };
    server.validate().unwrap();
    w.host.preview = Some(server);
    w.draw();
    w.draw();
    let nodes = w.ctx.accessibility().nodes;
    for label in ["复制指纹", "保存并启动", "填入表单"] {
        let rect = nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(
            rect.x0 >= 0. && rect.x1 <= 530. && rect.y0 > 0. && rect.y1 <= 500.,
            "{label} {rect:?}"
        );
    }
}

#[test]
fn server_actions_stay_visible_with_advanced_fields_at_minimum_size() {
    let mut w = Window::new(themes().1, 530., 500.);
    let server = parse_link("hy2://secret@example.org?sni=example.org").unwrap();
    w.click("手动配置");
    w.host
        .view
        .editor
        .as_mut()
        .unwrap()
        .populate(server.clone());
    w.draw();
    for label in ["取消", "仅保存", "保存并启动"] {
        assert!(
            w.ctx.accessibility().nodes.iter().any(|(_, node)| {
                node.label() == Some(label)
                    && node
                        .bounds()
                        .is_some_and(|r| r.y0 > 380. && r.y1 <= 500. && r.x0 >= 0. && r.x1 <= 530.)
            }),
            "missing {label} in footer"
        );
    }
    w.click("仅保存");
    assert!(
        matches!(w.host.actions.as_slice(), [Action::Save(s)] if s.server.as_ref() == Some(&server))
    );
    w.host.snapshot.settings.server = Some(server);
    w.draw();
    w.click("编辑服务器");
    w.host.actions.clear();
    w.click("保存服务器");
    assert!(matches!(w.host.actions.as_slice(), [Action::Save(_)]));
}

#[test]
fn server_validation_scrolls_to_invalid_advanced_input_above_footer() {
    let mut w = Window::new(themes().0, 530., 500.);
    w.click("手动配置");
    let mut server = parse_link("hy2://secret@example.org").unwrap();
    server.down = "invalid".into();
    w.host.view.editor.as_mut().unwrap().populate(server);
    w.click("保存并启动");
    w.draw();
    w.draw();
    assert!(w.host.actions.is_empty());
    assert!(w.host.view.notice.is_some());
    let nodes = w.ctx.accessibility().nodes;
    let bounds = |label: &str| {
        nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap_or_else(|| panic!("missing {label}"))
            .1
            .bounds()
            .unwrap()
    };
    let input = bounds("下行带宽");
    let save = bounds("保存并启动");
    assert!(
        input.y0 > 50. && input.y1 <= save.y0 && save.y1 <= 500.,
        "{input:?} {save:?}"
    );
}
