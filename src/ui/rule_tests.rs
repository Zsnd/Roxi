fn rule_window() -> Window {
    let mut w = Window::new(themes().0, 768., 720.);
    w.host.view.navigate(Page::Exceptions);
    w.host.snapshot.settings.rules = vec![
        Rule {
            kind: RuleKind::ProcessPath,
            value: r"C:\Very long installation folder\another directory\browser.exe".into(),
            ..Rule::default()
        },
        Rule {
            value: "disabled.test".into(),
            enabled: false,
            ..Rule::default()
        },
        Rule {
            kind: RuleKind::Suffix,
            value: "example.org".into(),
            ..Rule::default()
        },
        Rule {
            kind: RuleKind::Suffix,
            value: "sub.example.org".into(),
            ..Rule::default()
        },
        Rule {
            value: "first.test".into(),
            ..Rule::default()
        },
    ];
    w.draw();
    w.draw();
    w
}

fn rule_target(w: &Window) -> Option<String> {
    w.ctx.accessibility().nodes.into_iter().find_map(|(_, n)| {
        (n.label() == Some("匹配目标")).then(|| n.value().unwrap_or_default().to_owned())
    })
}

#[test]
fn rule_ui_shows_actual_match_order_and_basename() {
    let w = rule_window();
    assert!(w.ctx.accessibility().nodes.iter().all(|(_, node)| {
        node.description() != Some(w.host.snapshot.settings.rules[0].value.as_str())
    }));
    let labels: Vec<_> = w
        .ctx
        .accessibility()
        .nodes
        .into_iter()
        .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned))
        .collect();
    assert!(!labels.iter().any(|l| l.contains("匹配顺序为")));
    let mut order = labels.iter();
    for expected in [
        "first.test",
        "sub.example.org",
        "example.org",
        "browser.exe",
        "disabled.test",
    ] {
        assert!(
            order.any(|l| l == expected),
            "missing or out of order: {expected} in {labels:?}"
        );
    }
}

#[test]
fn rule_ui_sorted_items_operate_on_original_index() {
    let mut w = rule_window();
    w.click("启用规则");
    let Some(Action::Save(s)) = w.host.actions.pop() else {
        panic!("no toggle")
    };
    let mut expected = w.host.snapshot.settings.rules.clone();
    expected[4].enabled = false;
    assert_eq!(s.rules, expected);
    w.click("编辑");
    assert_eq!(rule_target(&w).as_deref(), Some("first.test"));
}

#[test]
fn rule_ui_path_search_and_edit_keep_the_full_target() {
    let mut w = rule_window();
    w.click("搜索规则");
    w.ctx.input.text = "another directory".into();
    w.draw();
    w.click("编辑");
    assert_eq!(
        rule_target(&w).as_deref(),
        Some(w.host.snapshot.settings.rules[0].value.as_str())
    );
}

#[test]
fn rule_ui_sorted_delete_removes_only_the_confirmed_original() {
    let mut w = rule_window();
    w.click("编辑");
    w.click("删除规则");
    assert!(w.host.actions.is_empty());
    w.click("删除");
    let Some(Action::Save(saved)) = w.host.actions.pop() else {
        panic!("no deletion")
    };
    assert_eq!(saved.rules, w.host.snapshot.settings.rules[..4]);
}

#[test]
fn rule_ui_busy_confirmation_keeps_editor_and_explains_retry() {
    let mut w = rule_window();
    w.click("编辑");
    w.click("删除规则");
    w.host.snapshot.busy = true;
    w.click("删除");
    assert!(w.host.actions.is_empty());
    assert_eq!(rule_target(&w).as_deref(), Some("first.test"));
    assert_eq!(
        w.host.view.notice.as_deref(),
        Some("请等当前操作完成后再删除。")
    );
}

#[test]
fn rule_ui_keeps_draft_across_failed_save_until_cancelled() {
    let mut w = rule_window();
    w.click("添加规则");
    w.click("匹配目标");
    w.ctx.input.text = "*.Draft.example.org".into();
    w.draw();
    w.click("保存规则");
    assert!(matches!(w.host.actions.as_slice(), [Action::Save(_)]));
    w.host.snapshot.error = true;
    w.host.snapshot.message = "保存失败".into();
    w.draw();
    assert_eq!(rule_target(&w).as_deref(), Some("*.Draft.example.org"));
    assert!(w.host.view.page == Page::RuleEditor);
    w.click("取消");
    assert!(w.host.view.draft.is_none());
    assert!(w.host.view.page == Page::Exceptions);
}

#[test]
fn rule_ui_waits_for_matching_save_confirmation_before_clearing() {
    let mut w = rule_window();
    w.click("添加规则");
    w.click("匹配目标");
    w.ctx.input.text = "*.Draft.example.org".into();
    w.draw();
    w.click("保存规则");
    let Some(Action::Save(saved)) = w.host.actions.pop() else {
        panic!("missing save")
    };
    w.draw();
    assert!(w.host.view.draft.is_some());
    w.host.snapshot.rules_save_id += 1;
    w.draw();
    assert!(
        w.host.view.draft.is_some(),
        "an unrelated settings change must keep the draft"
    );
    w.click("保存规则");
    w.host.snapshot.settings = saved;
    w.draw();
    assert!(
        w.host.view.draft.is_some(),
        "previous snapshot has no save acknowledgement"
    );
    w.host.snapshot.rules_save_id += 1;
    w.draw();
    assert!(w.host.view.draft.is_none());
}

#[test]
fn rule_ui_cannot_overwrite_changed_target_after_return() {
    let mut w = rule_window();
    w.click("编辑");
    w.host.snapshot.settings.rules[4].value = "another.test".into();
    w.click("保存规则");
    assert!(w.host.actions.is_empty());
    assert!(w.host.view.draft.is_some());
    assert!(w.host.view.notice.is_some());
}

#[test]
fn rule_ui_new_edits_during_save_are_preserved_and_retargeted() {
    let mut w = rule_window();
    w.click("添加规则");
    w.click("匹配目标");
    w.ctx.input.text = "widget.test".into();
    w.draw();
    w.click("保存规则");
    let Some(Action::Save(saved)) = w.host.actions.pop() else {
        panic!("missing first save")
    };
    w.click("启用这条规则");
    // A different addition was queued before this save, changing the final index.
    w.host.snapshot.settings.rules.push(Rule {
        value: "inserted.test".into(),
        ..Default::default()
    });
    w.host.snapshot.rules_save_id += 1;
    w.draw();
    assert!(w.host.view.draft.is_some());
    w.host
        .snapshot
        .settings
        .rules
        .push(saved.rules.last().unwrap().clone());
    w.host.snapshot.rules_save_id += 1;
    w.draw();
    assert_eq!(rule_target(&w).as_deref(), Some("widget.test"));
    w.click("保存规则");
    let Some(Action::Save(revised)) = w.host.actions.pop() else {
        panic!("missing second save")
    };
    assert_eq!(revised.rules.len(), 7);
    assert!(!revised.rules[6].enabled);
}

#[test]
fn rule_ui_search_is_kept_when_leaving_the_editor() {
    let mut w = rule_window();
    w.click("搜索规则");
    w.ctx.input.text = "first".into();
    w.draw();
    w.click("编辑");
    w.click("取消");
    assert!(w.host.view.page == Page::Exceptions);
    assert_eq!(w.host.view.query, "first");
}

#[test]
fn rule_ui_cannot_delete_a_replaced_target() {
    let mut w = rule_window();
    w.click("编辑");
    w.click("删除规则");
    w.host.snapshot.settings.rules[4].value = "replacement.test".into();
    w.click("删除");
    assert!(w.host.actions.is_empty());
    assert!(w.host.view.notice.is_some());
    assert!(w.host.view.page == Page::RuleEditor);
}

#[test]
fn rule_rehearsal_uses_only_the_current_query_and_first_matching_rule() {
    let mut w = Window::new(themes().0, 768., 512.);
    w.host.snapshot.connected = true;
    w.host.view.navigate(Page::Rehearsal);
    w.host.view.query = " Test.example.org ".into();
    w.draw();
    w.click("预演");
    assert!(
        matches!(w.host.actions.as_slice(), [Action::PreviewRoute(host)] if host == "test.example.org")
    );
    w.host.snapshot.route_preview = Some((
        "test.example.org".into(),
        "代理 · 优先命中第一项\nDOMAIN,test.example.org,HY2  →  RULE-SET,cn-domain,DIRECT".into(),
    ));
    w.draw();
    w.draw();
    let labels = ui_texts(&w);
    assert!(labels.iter().any(|text| text == "自定义规则"));
    assert!(labels.iter().any(|text| text == "精确域名"));
    w.host.view.query = "other.example.org".into();
    w.draw();
    assert!(!ui_texts(&w).iter().any(|text| text == "预计出口"));
}
