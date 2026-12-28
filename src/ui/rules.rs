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
        ui.text("匹配条件").font_medium();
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
            .w_fill()
            .aria_label("匹配条件")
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
                .w_fill()
                .aria_label("匹配目标");
            if matches!(r.kind, RuleKind::ProcessPath | RuleKind::ProcessName)
                && ui
                    .button("选择程序")
                    .outline()
                    .icon(Icon::FolderOpen)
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
        if Self::input_kind(r) == RuleKind::Wildcard {
            ui.text("* 可跨多级域名，? 匹配单个字符。")
                .text_sm()
                .muted()
                .w_fill();
        }
        ui.text("使用出口").font_medium();
        ui.segmented(&mut r.exit)
            .w_fill()
            .aria_label("使用出口")
            .children(|group| {
                group
                    .item(Exit::Direct, Exit::Direct.label())
                    .icon(Icon::ArrowUpRight);
                group
                    .item(Exit::Proxy, Exit::Proxy.label())
                    .icon(Icon::Globe);
            });
        ui.switch(&mut r.enabled, "启用这条规则");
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

    pub(super) fn rules(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let settings = &state.settings;
        if settings.policy != Policy::Rule {
            ui.alert("手动规则已暂停。切换为「按规则」后生效。")
                .warning();
        }
        if let Some(editor) = &mut self.draft {
            let mut cancelled = false;
            ui.heading(if editor.editing.is_some() {
                "编辑分流规则"
            } else {
                "新增分流规则"
            });
            ui.card()
                .p(CARD_PADDING)
                .rounded(14)
                .gap(10)
                .disabled(state.busy)
                .children(|ui| {
                    editor.fields(ui);
                    ui.row().w_fill().justify_end().gap(8).children(|ui| {
                        if ui.button("取消").ghost().clicked() {
                            cancelled = true;
                        }
                        if ui.button("保存规则").icon(Icon::Check).primary().clicked() {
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
            if cancelled {
                self.draft = None;
                self.pending_rule_save = None;
                self.notice = None;
            }
            return;
        }
        ui.row().w_fill().items_center().gap(10).children(|ui| {
            ui.text_input(&mut self.query)
                .icon(Icon::Search)
                .placeholder("搜索域名、网段或应用")
                .aria_label("搜索规则")
                .clearable()
                .w_fill();
            if ui
                .button("预演")
                .outline()
                .tooltip("按当前生效规则查询域名，无需访问目标")
                .disabled(
                    state.busy
                        || self.query.trim().is_empty()
                        || !state.connected
                        || settings.policy != Policy::Rule,
                )
                .clicked()
            {
                send(Action::PreviewRoute(self.query.trim().to_lowercase()));
            }
            if ui
                .button("添加规则")
                .primary()
                .icon(Icon::Plus)
                .disabled(state.busy)
                .clicked()
            {
                self.draft = Some(RuleForm::default());
            }
        });
        let query = self.query.trim().to_lowercase();
        if let Some((host, result)) = &state.route_preview
            && host == &query
        {
            ui.card().rounded(14).p(CARD_PADDING).gap(5).children(|ui| {
                ui.text(format!(
                    "域名预演 · {}",
                    state.active_rules.as_deref().unwrap_or("当前规则")
                ))
                .font_medium();
                for line in result.lines() {
                    ui.text(line).text_sm().w_fill().selectable();
                }
                ui.text("未查询 DNS，未评估应用和目标 IP 规则")
                    .text_sm()
                    .muted();
            });
        }
        let mut rows: Vec<_> = settings
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| query.is_empty() || rule.value.to_lowercase().contains(&query))
            .collect();
        // Keep the original index for all actions, including filtered and disabled rows.
        rows.sort_by_key(|(_, rule)| (!rule.enabled, rule.priority()));
        let empty = rows.is_empty();
        for (index, rule) in rows {
            ui.key((index, rule.kind, &rule.value), |ui| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(8)
                    .p(CARD_PADDING)
                    .bg_surface()
                    .bordered()
                    .rounded(12)
                    .disabled(state.busy)
                    .children(|ui| {
                        ui.column().w_fill().gap(4).children(|ui| {
                            let target = if rule.kind == RuleKind::ProcessPath {
                                rule.value.rsplit(['/', '\\']).next().unwrap_or(&rule.value)
                            } else {
                                &rule.value
                            };
                            ui.text(target).w_fill().truncate().font_medium();
                            ui.text(format!("{}  ·  {}", rule.kind.label(), rule.exit.label()))
                                .muted()
                                .text_sm();
                        });
                        let mut enabled = rule.enabled;
                        if ui.switch(&mut enabled, "").aria_label("启用规则").changed() {
                            let mut next = settings.clone();
                            next.rules[index].enabled = enabled;
                            send(Action::Save(next));
                        }
                        if ui
                            .button("编辑")
                            .icon(Icon::Edit)
                            .icon_only()
                            .ghost()
                            .tooltip("编辑规则")
                            .clicked()
                        {
                            self.draft = Some(RuleForm {
                                editing: Some((index, rule.clone())),
                                rule: rule.clone(),
                            });
                        }
                        if ui
                            .button("删除")
                            .icon(Icon::Trash)
                            .icon_only()
                            .ghost()
                            .tooltip("删除规则")
                            .clicked()
                        {
                            ui.open_dialog(("remove", index));
                        }
                    });
                if ui
                    .alert_dialog(("remove", index), "删除这条分流规则？")
                    .description(&rule.value)
                    .confirm("删除")
                    .cancel("取消")
                    .danger()
                    .confirmed()
                {
                    let mut next = settings.clone();
                    next.rules.remove(index);
                    send(Action::Save(next));
                }
            });
        }
        if empty {
            ui.card()
                .rounded(14)
                .gap(10)
                .p(CARD_PADDING)
                .items_center()
                .children(|ui| {
                    let t = ui.theme();
                    ui.icon(Icon::GitBranch).size(30).text_color(t.accent);
                    if settings.rules.is_empty() {
                        ui.heading("还没有手动规则");
                    } else {
                        ui.heading("没有匹配的规则");
                    }
                });
        }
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
