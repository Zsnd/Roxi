use super::*;
use anyhow::{Result, ensure};
use cpui::FileDialog;

#[derive(Default)]
pub(super) struct RuleForm {
    editing: Option<(usize, Rule)>,
    rule: Rule,
}

pub(super) struct PendingSave {
    previous_id: u64,
    input: Rule,
    target: Rule,
}

impl RuleForm {
    fn apply(&self, current: &Settings) -> Result<Settings> {
        let mut next = current.clone();
        let mut rule = self.rule.clone();
        rule.kind = Self::input_kind(&rule);
        let rule = rule.normalized()?;
        if let Some((index, original)) = &self.editing {
            ensure!(
                next.rules.get(*index) == Some(original),
                "这条规则已变更，请取消后重新编辑"
            );
            next.rules[*index] = rule;
        } else {
            next.rules.push(rule);
        }
        next.validate()?;
        Ok(next)
    }

    fn input_kind(rule: &Rule) -> RuleKind {
        if rule.kind == RuleKind::Domain && rule.value.contains(['*', '?']) {
            RuleKind::Wildcard
        } else {
            rule.kind
        }
    }

    fn fields(&mut self, ui: &mut Ui<'_>) {
        let r = &mut self.rule;
        ui.text("匹配类型").text_size(16).muted();
        gap(ui, 6.);
        let options = [
            RuleKind::Domain,
            RuleKind::Wildcard,
            RuleKind::Suffix,
            RuleKind::Cidr,
            RuleKind::ProcessPath,
            RuleKind::ProcessName,
        ]
        .map(|kind| {
            (
                kind,
                if kind == RuleKind::Domain {
                    "域名（自动识别通配符）"
                } else {
                    kind.label()
                },
            )
        });
        let previous = r.kind;
        if ui
            .select(&mut r.kind, &options)
            .large()
            .w_fill()
            .aria_label("匹配类型")
            .changed()
        {
            let domain = |kind| {
                matches!(
                    kind,
                    RuleKind::Domain | RuleKind::Wildcard | RuleKind::Suffix
                )
            };
            if !domain(previous) || !domain(r.kind) {
                r.value.clear();
            }
        }
        gap(ui, 15.);
        ui.text(r.kind.label()).text_size(16).muted();
        gap(ui, 6.);
        let example = match r.kind {
            RuleKind::Domain => "例如  download.example.com 或 *.example.com",
            RuleKind::Wildcard => "例如  *.example.com 或 cdn?.example.com",
            RuleKind::Suffix => "例如  example.com（包含子域名）",
            RuleKind::Cidr => "例如  203.0.113.0/24 或 2001:db8::1",
            RuleKind::ProcessName => "例如  browser.exe",
            RuleKind::ProcessPath => r"例如  C:\Apps\browser.exe",
        };
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text_input(&mut r.value)
                .placeholder(example)
                .large()
                .w_fill()
                .aria_label("匹配目标");
            if matches!(r.kind, RuleKind::ProcessPath | RuleKind::ProcessName)
                && ui
                    .button("选择程序")
                    .outline()
                    .icon(Icon::FolderOpen)
                    .icon_only()
                    .tooltip("选择程序")
                    .clicked()
            {
                ui.show_file_dialog(
                    "app-file",
                    FileDialog::open_file()
                        .title("选择程序")
                        .filter("Windows 应用", &["exe"]),
                );
            }
        });
        if let Some([path]) = ui.file_dialog_result("app-file") {
            match r.kind {
                RuleKind::ProcessName => {
                    r.value = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }
                RuleKind::ProcessPath => r.value = path.to_string_lossy().into_owned(),
                _ => {}
            }
        }
        gap(ui, 18.);
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text("出口").text_size(16).muted();
            ui.spacer();
            ui.switch(&mut r.enabled, "启用这条规则");
        });
        gap(ui, 6.);
        panel(ui, |ui| {
            ui.row()
                .h(46)
                .w_fill()
                .px(18)
                .items_center()
                .children(|ui| {
                    ui.column().w_fill().children(|ui| {
                        ui.radio(&mut r.exit, Exit::Proxy, "代理");
                    });
                    ui.column().w_fill().children(|ui| {
                        ui.radio(&mut r.exit, Exit::Direct, "直连");
                    });
                });
        });
    }
}

impl UiState {
    pub(super) fn finish_rule_save(&mut self, state: &Snapshot) {
        let Some(pending) = &self.pending_rule_save else {
            return;
        };
        if state.busy || pending.previous_id == state.rules_save_id {
            return;
        }
        let Some(index) = state
            .settings
            .rules
            .iter()
            .position(|r| r == &pending.target)
        else {
            // The acknowledgement may belong to another queued settings edit.
            return;
        };
        if let Some(editor) = &mut self.draft {
            if editor.rule == pending.input {
                self.draft = None;
                if self.page == Page::RuleEditor {
                    self.back();
                }
            } else {
                // An edit made before the reply belongs to the now-saved rule.
                editor.editing = Some((index, pending.target.clone()));
            }
        }
        self.pending_rule_save = None;
    }

    pub(super) fn quick_rule(
        &mut self,
        settings: &Settings,
        host: &str,
        exit: Exit,
        send: &mut dyn FnMut(Action),
    ) {
        let result = (|| -> Result<Settings> {
            let rule = Rule {
                value: host.into(),
                exit,
                ..Default::default()
            }
            .normalized()?;
            let index = settings.rules.iter().position(|r| {
                r.kind == RuleKind::Domain && r.value.eq_ignore_ascii_case(&rule.value)
            });
            let change = connections::QuickChange {
                original: index.map(|i| settings.rules[i].clone()),
                applied: rule.clone(),
            };
            let next = RuleForm {
                editing: index.map(|i| (i, settings.rules[i].clone())),
                rule,
            }
            .apply(settings)?;
            self.quick_change = Some(change);
            Ok(next)
        })();
        match result {
            Ok(next) => send(Action::Save(next)),
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    pub(super) fn editing_rule(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|form| form.editing.is_some())
    }

    pub(super) fn rules(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let settings = &state.settings;
        gap(ui, 11.);
        ui.text_input(&mut self.query)
            .icon(Icon::Search)
            .placeholder("域名、IP 或程序")
            .aria_label("搜索规则")
            .clearable()
            .large()
            .w_fill();
        let query = self.query.trim().to_lowercase();
        let mut rows: Vec<_> = settings
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| query.is_empty() || rule.value.to_lowercase().contains(&query))
            .collect();
        // Keep the original index for mutations even when filtering or sorting.
        rows.sort_by_key(|(_, rule)| (!rule.enabled, rule.priority()));
        gap(ui, 20.);
        panel(ui, |ui| {
            if rows.is_empty() {
                ui.column().w_fill().py(28).items_center().children(|ui| {
                    glyph(ui, Icon::GitBranch);
                    gap(ui, 8.);
                    ui.text(if settings.rules.is_empty() {
                        "还没有自定义规则"
                    } else {
                        "没有匹配的规则"
                    })
                    .muted();
                });
            }
            for (position, (index, rule)) in rows.into_iter().enumerate() {
                if position != 0 {
                    divider(ui);
                }
                ui.key((index, rule.kind, &rule.value), |ui| {
                    let theme = ui.theme();
                    let (edit, response) = ui
                        .row()
                        .w_fill()
                        .h(61)
                        .px(14)
                        .gap(12)
                        .items_center()
                        .rounded(8)
                        .hover(|s| s.bg(theme.muted))
                        .disabled(state.busy)
                        .children_with_response(|ui| {
                            let program =
                                matches!(rule.kind, RuleKind::ProcessPath | RuleKind::ProcessName);
                            glyph(ui, if program { Icon::Monitor } else { Icon::Globe });
                            ui.column().w_fill().gap(3).children(|ui| {
                                let target = if rule.kind == RuleKind::ProcessPath {
                                    rule.value.rsplit(['/', '\\']).next().unwrap_or(&rule.value)
                                } else {
                                    &rule.value
                                };
                                ui.text(target)
                                    .w_fill()
                                    .truncate()
                                    .font_bold()
                                    .text_size(18);
                                let kind = if rule.kind == RuleKind::Wildcard {
                                    "通配符"
                                } else {
                                    rule.kind.label()
                                };
                                ui.text(format!("{} · {}", kind, rule.exit.label()))
                                    .muted()
                                    .text_size(14);
                            });
                            let mut enabled = rule.enabled;
                            if ui.switch(&mut enabled, "").aria_label("启用规则").changed() {
                                let mut next = settings.clone();
                                next.rules[index].enabled = enabled;
                                send(Action::Save(next));
                            }
                            ui.button("编辑")
                                .icon(Icon::Edit)
                                .icon_only()
                                .ghost()
                                .tooltip("编辑规则")
                                .clicked()
                        });
                    if !state.busy && response.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if !state.busy && (edit || response.clicked()) {
                        self.draft = Some(RuleForm {
                            editing: Some((index, rule.clone())),
                            rule: rule.clone(),
                        });
                        self.navigate(Page::RuleEditor);
                    }
                });
            }
        });
        gap(ui, 18.);
        note(
            ui,
            if settings.policy == Policy::Rule {
                "规则按顺序匹配，仅对新连接生效"
            } else {
                "切回「按规则」后，已启用的规则才会对新连接生效"
            },
        );
        gap(ui, 27.);
        if primary(ui, "添加规则", Some(Icon::Plus), state.busy) {
            self.draft = Some(RuleForm::default());
            self.navigate(Page::RuleEditor);
        }
    }

    pub(super) fn rule_editor(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let Some(editor) = self.draft.as_mut() else {
            self.back();
            return;
        };
        let mut cancelled = false;
        let settings = &state.settings;
        gap(ui, 11.);
        ui.column().w_fill().disabled(state.busy).children(|ui| {
            editor.fields(ui);
            gap(ui, 12.);
            let message = match (settings.policy, editor.rule.enabled) {
                (Policy::Rule, false) => "此规则已停用，启用后仅对新连接生效",
                (_, false) => "请启用规则并切回「按规则」，仅对新连接生效",
                (Policy::Rule, true) => match RuleForm::input_kind(&editor.rule) {
                    RuleKind::Wildcard => "* 可跨多级域名，? 匹配单个字符，仅对新连接生效",
                    RuleKind::ProcessName | RuleKind::ProcessPath => "仅对该程序的新连接生效",
                    _ => "仅对新连接生效",
                },
                _ => "切回「按规则」后仅对新连接生效",
            };
            note(ui, message);
            gap(ui, 24.);
            ui.row().w_fill().gap(10).items_center().children(|ui| {
                if editor.editing.is_some()
                    && ui
                        .button("删除规则")
                        .icon(Icon::Trash)
                        .icon_only()
                        .ghost()
                        .tooltip("删除规则")
                        .clicked()
                {
                    ui.open_dialog("delete-rule");
                }
                cancelled = ui.button("取消").large().w_fill().clicked();
                if primary(ui, "保存规则", None, state.busy) {
                    match editor.apply(settings) {
                        Ok(next) => {
                            let index = editor
                                .editing
                                .as_ref()
                                .map_or(settings.rules.len(), |(i, _)| *i);
                            self.pending_rule_save = Some(PendingSave {
                                previous_id: state.rules_save_id,
                                input: editor.rule.clone(),
                                target: next.rules[index].clone(),
                            });
                            send(Action::Save(next));
                        }
                        Err(e) => self.notice = Some(e.to_string()),
                    }
                }
            });
        });
        if let Some((index, original)) = &editor.editing
            && ui
                .alert_dialog("delete-rule", "删除这条分流规则？")
                .description(&original.value)
                .confirm("删除")
                .cancel("取消")
                .danger()
                .confirmed()
        {
            if state.busy || state.repair_only {
                self.notice = Some("请等当前操作完成后再删除。".into());
            } else if settings.rules.get(*index) == Some(original) {
                let mut next = settings.clone();
                next.rules.remove(*index);
                send(Action::Save(next));
                cancelled = true;
            } else {
                self.notice = Some("这条规则已变更，请取消后重新编辑".into());
            }
        }
        if cancelled {
            self.draft = None;
            self.pending_rule_save = None;
            self.back();
        }
    }

    pub(super) fn rehearsal(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let ready = state.connected && state.settings.policy == Policy::Rule;
        gap(ui, 11.);
        ui.text("输入域名").muted().text_size(16);
        gap(ui, 7.);
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            ui.text_input(&mut self.query)
                .icon(Icon::Globe)
                .placeholder("example.com")
                .aria_label("输入域名")
                .clearable()
                .large()
                .w_fill();
            if ui
                .button("预演")
                .w(87)
                .large()
                .primary()
                .disabled(!ready || state.busy || self.query.trim().is_empty())
                .clicked()
            {
                send(Action::PreviewRoute(self.query.trim().to_lowercase()));
            }
        });
        gap(ui, 28.);
        if !ready {
            note(ui, "请先以「按规则」模式启动代理。");
            gap(ui, 12.);
        }
        let result = state
            .route_preview
            .as_ref()
            .filter(|(host, _)| ready && *host == self.query.trim().to_lowercase());
        if let Some((_, raw)) = result {
            let (header, matches) = raw.split_once('\n').unwrap_or((raw, ""));
            let exit = header.split(" · ").next().unwrap_or("未知");
            let (source, kind) = preview_summary(matches);
            panel(ui, |ui| {
                ui.row()
                    .w_fill()
                    .h(58)
                    .px(18)
                    .items_center()
                    .gap(12)
                    .children(|ui| {
                        ui.text("预计出口").font_bold().text_size(18);
                        ui.spacer();
                        let color = ui.theme().accent;
                        ui.icon(Icon::GitFork).size(21).text_color(color);
                        ui.text(exit).font_bold().text_size(22).text_color(color);
                    });
                for (title, value) in [("命中规则", source), ("匹配类型", kind)] {
                    divider(ui);
                    ui.row()
                        .w_fill()
                        .h(50)
                        .px(18)
                        .items_center()
                        .children(|ui| {
                            ui.text(title).font_bold().text_size(17);
                            ui.spacer();
                            ui.text(value).text_size(16).muted();
                        });
                }
            });
            gap(ui, 25.);
        }
        note(
            ui,
            "仅按域名预演，不会访问网站。\n程序和 IP 规则在连接时判断。",
        );
        if let Some((_, raw)) = result {
            gap(ui, 24.);
            ui.text(format!(
                "匹配顺序 · {}",
                state.active_rules.as_deref().unwrap_or("当前规则")
            ))
            .font_semibold()
            .w_fill();
            gap(ui, 8.);
            ui.text(raw).text_sm().muted().selectable().w_fill();
        }
    }
}

fn preview_summary(matches: &str) -> (&str, &str) {
    let mut first = matches.split("  →  ").next().unwrap_or_default().split(',');
    let kind = first.next().unwrap_or_default();
    let target = first.next().unwrap_or_default();
    match kind {
        "DOMAIN" => ("自定义规则", "精确域名"),
        "DOMAIN-WILDCARD" => ("自定义规则", "通配符"),
        "DOMAIN-SUFFIX" if LOCAL_SUFFIXES.contains(&target) => ("本机与内网保护", "域名后缀"),
        "DOMAIN-SUFFIX" => ("自定义规则", "域名后缀"),
        "RULE-SET" => ("规则库", target),
        "MATCH" => ("默认出口", "未匹配域名规则"),
        _ => ("未知", "未知"),
    }
}

#[test]
fn manual_domain_entry_detects_wildcards_but_quick_rules_are_exact() {
    let settings = Settings::default();
    let mut form = RuleForm::default();
    form.rule.value = "*.ExAmple.com".into();
    let next = form.apply(&settings).unwrap();
    assert_eq!(next.rules[0].kind, RuleKind::Wildcard);
    assert_eq!(next.rules[0].value, "*.example.com");
    form.rule.value = "cdn?.example.com".into();
    assert_eq!(
        form.apply(&settings).unwrap().rules[0].kind,
        RuleKind::Wildcard
    );
    let mut state = UiState::default();
    state.quick_rule(&settings, "*.example.com", Exit::Proxy, &mut |_| {
        panic!("not an exact host")
    });
    assert!(state.notice.is_some());
}
