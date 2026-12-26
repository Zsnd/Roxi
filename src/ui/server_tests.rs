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
