use super::home::bytes;
use super::*;

pub(super) struct QuickChange {
    pub original: Option<Rule>,
    pub applied: Rule,
}

impl QuickChange {
    fn undo(&self, current: &Settings) -> Option<Settings> {
        let index = current.rules.iter().position(|r| *r == self.applied)?;
        let mut next = current.clone();
        if let Some(rule) = &self.original {
            next.rules[index] = rule.clone();
        } else {
            next.rules.remove(index);
        }
        Some(next)
    }
}

#[derive(Default, PartialEq)]
pub(super) struct Filter {
    query: String,
    exit: Option<Exit>,
    protocol: &'static str,
    only_active: bool,
}

impl Filter {
    pub(super) fn for_exit(exit: Exit) -> Self {
        Self {
            exit: Some(exit),
            ..Self::default()
        }
    }

    fn select<'a>(&self, state: &'a Snapshot) -> Vec<&'a Connection> {
        let query = self.query.trim().to_lowercase();
        state
            .recent
            .iter()
            .filter(|c| {
                (!self.only_active || c.active)
                    && (self.exit.is_none() || self.exit == c.exit)
                    && (self.protocol.is_empty() || self.protocol.eq_ignore_ascii_case(&c.network))
            })
            .filter(|c| {
                if query.is_empty() {
                    return true;
                }
                let (host, ip) = destination(c);
                let fields = format!(
                    "{} {} {} {} {} {} {}",
                    endpoint(host, c.port),
                    endpoint(ip, c.port),
                    c.process,
                    rule_label(state, c),
                    c.chain,
                    c.network,
                    c.failure.unwrap_or_default(),
                )
                .to_lowercase();
                query.split_whitespace().all(|term| fields.contains(term))
            })
            .collect()
    }

    fn controls(&mut self, ui: &mut Ui<'_>, empty: bool, send: &mut dyn FnMut(Action)) -> bool {
        let mut changed = false;
        let theme = ui.theme();
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.row()
                .w_fill()
                .h(44)
                .pl(12)
                .pr(4)
                .gap(8)
                .items_center()
                .bg_surface()
                .bordered()
                .rounded_md()
                .focus_within(|s| s.ring(3, theme.ring))
                .children(|ui| {
                    glyph(ui, Icon::Search);
                    changed |= ui
                        .text_input(&mut self.query)
                        .unframed()
                        .placeholder("域名、IP、程序或规则")
                        .aria_label("搜索连接")
                        .w_fill()
                        .changed();
                    if *self != Self::default()
                        && ui
                            .button("清除筛选")
                            .icon(Icon::Close)
                            .icon_only()
                            .tooltip("清除筛选")
                            .ghost()
                            .small()
                            .clicked()
                    {
                        *self = Self::default();
                        changed = true;
                    }
                });
            if ui
                .button("清空全部记录")
                .icon(Icon::Trash)
                .icon_only()
                .ghost()
                .tooltip("清空全部记录，不影响连接与流量")
                .disabled(empty)
                .clicked()
            {
                send(Action::Clear);
            }
        });
        gap(ui, 18.);
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            changed |= ui
                .select(
                    &mut self.exit,
                    &[
                        (None, "全部出口"),
                        (Some(Exit::Proxy), "代理"),
                        (Some(Exit::Direct), "直连"),
                    ],
                )
                .w_fill()
                .aria_label("出口")
                .changed();
            changed |= ui
                .select(
                    &mut self.protocol,
                    &[("", "全部协议"), ("TCP", "TCP"), ("UDP", "UDP")],
                )
                .w_fill()
                .aria_label("协议")
                .changed();
            changed |= ui.switch(&mut self.only_active, "仅活跃").changed();
        });
        changed
    }
}

fn destination(c: &Connection) -> (&str, &str) {
    if c.host.is_empty() {
        (known(&c.ip), "")
    } else {
        (&c.host, &c.ip)
    }
}

pub(super) fn endpoint(host: &str, port: u16) -> String {
    if port == 0 || host.is_empty() {
        host.to_owned()
    } else if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn known(value: &str) -> &str {
    if value.is_empty() { "未知" } else { value }
}

fn rule_label<'a>(state: &Snapshot, c: &'a Connection) -> &'a str {
    if state.adaptive_active
        && !state.assessments.is_empty()
        && crate::model::adaptive_candidate(state.settings.policy, c)
            .is_some_and(|key| state.assessments.iter().any(|row| row.target == key))
    {
        "默认出口 · 自适应"
    } else {
        known(&c.rule)
    }
}

impl UiState {
    pub(super) fn connection_list(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        gap(ui, 8.);
        let changed = self
            .connection_filter
            .controls(ui, state.recent.is_empty(), send);
        let rows = self.connection_filter.select(state);
        if changed {
            self.expanded_process = None;
        }
        gap(ui, 18.);
        if rows.is_empty() {
            panel(ui, |ui| {
                ui.column().w_fill().items_center().py(30).children(|ui| {
                    ui.text(if state.recent.is_empty() {
                        "还没有连接记录"
                    } else {
                        "没有匹配的连接"
                    })
                    .muted();
                });
            });
        } else {
            // Keep the filters stable as incoming samples reorder the virtual rows.
            let list = ui.list(rows.len()).bordered().rounded_md().row_height(58);
            let list = if rows.len() <= 3 {
                list.h(rows.len() as f32 * 58. + 2.)
            } else {
                list.fill()
            };
            let list = list.row_key(|i| &rows[i].id).show(|ui, i| {
                let c = rows[i];
                // A virtual list slot is a row. Keep the inset divider and the
                // contents in one column so neither takes half of the width.
                let open = ui
                    .column()
                    .w_fill()
                    .h(58)
                    .gap(0)
                    .bg_surface()
                    .children(|ui| connection_row(ui, c, i > 0));
                if open {
                    self.expanded_process = None;
                    self.selected_connection = Some(c.clone());
                    self.navigate(Page::Detail);
                }
            });
            if changed {
                ui.set_scroll_offset(&list, 0);
            }
        }
        gap(ui, 14.);
        if !self.undo_change(ui, state, send) {
            if self.connection_filter != Filter::default() {
                ui.text(format!("匹配 {} / {} 条", rows.len(), state.recent.len()))
                    .text_sm()
                    .muted()
                    .tabular_nums(true);
            } else if !rows.is_empty() {
                note(
                    ui,
                    if state.settings.policy == Policy::Rule {
                        "点击记录查看详情或修改分流规则"
                    } else {
                        "切回按规则后可调整出口"
                    },
                );
            }
        }
    }

    fn undo_change(&self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) -> bool {
        let Some(change) = &self.quick_change else {
            return false;
        };
        let rule = &change.applied;
        if !state.settings.rules.contains(rule) {
            return false;
        }
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(format!("新连接走{} · {}", rule.exit.label(), rule.value))
                .text_sm()
                .w_fill()
                .truncate();
            if ui
                .button("撤销")
                .small()
                .outline()
                .disabled(state.busy)
                .clicked()
                && let Some(restored) = change.undo(&state.settings)
            {
                send(Action::Save(restored));
            }
        });
        true
    }

    pub(super) fn connection_detail(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        // A stopped session clears connection history, including any open detail.
        if !state.connected && state.recent.is_empty() {
            self.expanded_process = None;
            self.back();
            return;
        }
        let Some(selected) = &mut self.selected_connection else {
            self.back();
            return;
        };
        // Active connections can end or leave the ring while their detail page is open.
        let current = state.recent.iter().find(|c| c.id == selected.id);
        if let Some(latest) = current {
            selected.clone_from(latest);
        }
        let c = selected.clone();
        let (host, ip) = destination(&c);
        gap(ui, 14.);
        // CPUI needs a concrete width to wrap a long unbroken domain in a row.
        let address_width = ui.available_width() - 2. * 4. - 22. - 12.;
        ui.row()
            .w_fill()
            .items_center()
            .gap(12)
            .px(4)
            .children(|ui| {
                glyph(ui, Icon::Globe);
                ui.text(endpoint(host, c.port))
                    .text_size(19)
                    .font_bold()
                    .w(address_width)
                    .selectable();
            });
        gap(ui, 13.);
        let (status, color) = status_label(ui, &c, current.is_none());
        let count = if c.failure_count > 1 {
            format!(" ×{} · 最近一次", c.failure_count)
        } else {
            String::new()
        };
        ui.text(format!("{status}{count}"))
            .text_color(color)
            .text_size(16)
            .font_bold();
        gap(ui, 16.);
        panel(ui, |ui| {
            self.process_details(ui, &c);
            divider(ui);
            detail_line(ui, "协议", known(&c.network));
            divider(ui);
            let exit = c.exit.map(Exit::label).unwrap_or("其他");
            let rule = rule_label(state, &c);
            detail_line(ui, "出口", &format!("{exit} · {rule}"));
            if let Some(ms) = c.duration_ms {
                divider(ui);
                let text = if ms < 1000 {
                    format!("{ms} ms")
                } else {
                    format!("{:.1} 秒", ms as f64 / 1000.)
                };
                detail_line(ui, "耗时", &text);
            }
        });
        gap(ui, 12.);
        if !self
            .quick_change
            .as_ref()
            .is_some_and(|change| change.applied.value.eq_ignore_ascii_case(&c.host))
            || !self.undo_change(ui, state, send)
        {
            self.change_exit(ui, &c, state, send);
        }
        gap(ui, 14.);
        ui.text(format!(
            "↓ {}   ↑ {}",
            bytes(c.downloaded),
            bytes(c.uploaded)
        ))
        .text_sm()
        .tabular_nums(true)
        .muted();
        if !ip.is_empty() && ip != "未知" {
            ui.text(format!("目标 IP  {ip}"))
                .w_fill()
                .text_sm()
                .selectable();
        }
        if !c.chain.is_empty() && c.chain != "未知" {
            ui.text(format!("链路  {}", c.chain))
                .w_fill()
                .text_sm()
                .selectable();
        }
    }

    fn change_exit(
        &mut self,
        ui: &mut Ui<'_>,
        c: &Connection,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        if state.settings.policy != Policy::Rule {
            note(ui, "切回按规则后可调整出口");
            return;
        }
        let domain = Rule {
            value: c.host.clone(),
            ..Default::default()
        };
        let Ok(domain) = domain.normalized() else {
            return;
        };
        let pinned =
            state.settings.rules.iter().find(|r| {
                r.kind == RuleKind::Domain && r.value.eq_ignore_ascii_case(&domain.value)
            });
        let (exit, label) = match pinned.filter(|r| r.enabled).map(|r| r.exit).or(c.exit) {
            Some(Exit::Direct) => (Exit::Proxy, "改为代理"),
            Some(Exit::Proxy) => (Exit::Direct, "改为直连"),
            None => return,
        };
        note(
            ui,
            match pinned {
                Some(r) if !r.enabled => "将启用并修改此域名规则，仅对新连接生效。",
                Some(_) => "将修改此域名规则，仅对新连接生效。",
                None => "将为此域名添加规则，仅对新连接生效。",
            },
        );
        gap(ui, 15.);
        if ui
            .button(label)
            .icon(Icon::ArrowRight)
            .outline()
            .large()
            .w_fill()
            .disabled(state.busy || state.repair_only)
            .clicked()
        {
            self.quick_rule(&state.settings, &domain.value, exit, send);
        }
    }

    fn process_details(&mut self, ui: &mut Ui<'_>, c: &Connection) {
        let app = c.process.rsplit(['/', '\\']).next().unwrap_or_default();
        let has_path = !app.is_empty() && app != c.process;
        let expanded = self.expanded_process.as_ref() == Some(&c.id);
        let (clicked, response) = ui
            .row()
            .w_fill()
            .px(16)
            .h(44)
            .items_center()
            .gap(8)
            .children_with_response(|ui| {
                ui.text("程序").font_bold().text_size(17);
                if !has_path {
                    ui.text(known(app))
                        .muted()
                        .truncate()
                        .w_fill()
                        .text_align(cpui::Align::End);
                    return false;
                }
                let clicked = ui
                    .rich_text(|text| {
                        text.link(app, ());
                    })
                    .w_fill()
                    .text_align(cpui::Align::End)
                    .truncate()
                    .clicked_key()
                    .is_some();
                if ui
                    .button("复制路径")
                    .small()
                    .ghost()
                    .icon(Icon::Copy)
                    .icon_only()
                    .tooltip("复制路径")
                    .clicked()
                {
                    ui.copy_text(&c.process);
                }
                clicked
            });
        if has_path && (clicked || response.clicked()) {
            self.expanded_process = (!expanded).then(|| c.id.clone());
        }
        if has_path && self.expanded_process.as_ref() == Some(&c.id) {
            ui.column().w_fill().px(16).pb(10).children(|ui| {
                ui.text(&c.process).text_sm().w_fill().selectable();
            });
        }
    }
}

fn detail_line(ui: &mut Ui<'_>, title: &str, value: &str) {
    let value_width = ui.available_width() - 2. * 16. - 36. - 12.;
    ui.row()
        .w_fill()
        .px(16)
        .py(11)
        .items_center()
        .gap(12)
        .children(|ui| {
            ui.text(title).font_bold().text_size(17);
            ui.text(value)
                .text_size(16)
                .muted()
                .selectable()
                .w(value_width)
                .text_align(cpui::Align::End);
        });
}

fn status_label(ui: &Ui<'_>, c: &Connection, missing: bool) -> (&'static str, Color) {
    let theme = ui.theme();
    if c.active && missing {
        ("已移出记录", theme.muted_foreground)
    } else if c.active {
        (
            "活跃",
            if theme.is_dark() {
                Color::hex(0x82e6be)
            } else {
                Color::hex(0x20815e)
            },
        )
    } else if let Some(failure) = c.failure {
        (failure, theme.danger)
    } else {
        ("已结束", theme.muted_foreground)
    }
}

fn connection_row(ui: &mut Ui<'_>, c: &Connection, inset: bool) -> bool {
    let theme = ui.theme();
    let (host, _) = destination(c);
    let app = c.process.rsplit(['/', '\\']).next().unwrap_or_default();
    let exit = c.exit.map(Exit::label).unwrap_or("其他");
    let (status, color) = status_label(ui, c, false);
    let short = if status == "连接超时" {
        "超时"
    } else {
        status
    };
    if inset {
        divider(ui);
    }
    let (open, row) = ui
        .row()
        .w_fill()
        .h(if inset { 57 } else { 58 })
        .bg_surface()
        .hover(|s| s.bg(theme.muted))
        .px(14)
        .gap(8)
        .items_center()
        .children_with_response(|ui| {
            ui.column().w_fill().gap(3).children(|ui| {
                ui.text(host).font_bold().text_size(18).w_fill().truncate();
                ui.text(format!("{} · {} · {}", known(app), known(&c.network), exit))
                    .text_size(14)
                    .muted()
                    .w_fill()
                    .truncate();
            });
            ui.text(format!("●  {short}"))
                .text_size(14)
                .text_color(color);
            ui.button("查看详情")
                .ghost()
                .small()
                .icon(Icon::ChevronRight)
                .icon_only()
                .tooltip("查看详情")
                .aria_description(endpoint(host, c.port))
                .clicked()
        });
    if row.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    open || row.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_visible_ports_even_if_the_destination_is_unknown() {
        let rows = [Connection {
            port: 9443,
            ..Default::default()
        }];
        let filter = Filter {
            query: "9443".into(),
            ..Default::default()
        };
        let state = Snapshot {
            recent: rows.into(),
            ..Default::default()
        };
        assert_eq!(filter.select(&state), [&state.recent[0]]);
    }

    #[test]
    fn matches_keywords_across_fields_and_combines_with_all_filters() {
        let proxy = Connection {
            host: "Files.Example.Org".into(),
            port: 8443,
            ip: "2001:db8::1".into(),
            network: "tcp".into(),
            process: "Browser.EXE".into(),
            rule: "DomainSuffix example.org".into(),
            active: true,
            exit: Some(Exit::Proxy),
            ..Default::default()
        };
        let rows = [
            proxy.clone(),
            Connection {
                exit: Some(Exit::Direct),
                ..proxy.clone()
            },
            Connection {
                active: false,
                ..proxy.clone()
            },
            Connection {
                network: "UDP".into(),
                ..proxy.clone()
            },
            Connection {
                exit: None,
                ..proxy.clone()
            },
            Connection {
                process: "app.exe".into(),
                ..proxy
            },
        ];
        let mut filter = Filter {
            query: "  files.EXAMPLE.org:8443  DB8 browser domainSUFFIX ".into(),
            exit: Some(Exit::Proxy),
            protocol: "TCP",
            only_active: true,
        };
        let state = Snapshot {
            recent: rows.into(),
            ..Default::default()
        };
        let rows = &state.recent;
        assert_eq!(filter.select(&state), [&rows[0]]);
        filter.exit = Some(Exit::Direct);
        assert_eq!(filter.select(&state), [&rows[1]]);
        filter.exit = None;
        assert_eq!(filter.select(&state), [&rows[0], &rows[1], &rows[4]]);
        filter.query = "[2001:db8::1]:8443".into();
        assert_eq!(filter.select(&state).len(), 4);
        assert_eq!(Filter::default().select(&state).len(), rows.len());
    }
}
