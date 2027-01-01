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

    fn controls(&mut self, ui: &mut Ui<'_>) -> bool {
        let mut changed = false;
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .h(32)
            .pl(10)
            .pr(4)
            .gap(6)
            .items_center()
            .bg_surface()
            .bordered()
            .rounded_md()
            .focus_within(|s| s.ring(3, theme.ring))
            .children(|ui| {
                ui.icon(Icon::Search)
                    .size(16)
                    .text_color(theme.muted_foreground);
                changed |= ui
                    .text_input(&mut self.query)
                    .unframed()
                    .placeholder("域名、IP、端口、应用或规则")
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
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            changed |= ui
                .segmented(&mut self.exit)
                .small()
                .w_fill()
                .aria_label("出口")
                .children(|group| {
                    group.item(None, "全部");
                    group.item(Some(Exit::Proxy), "代理");
                    group.item(Some(Exit::Direct), "直连");
                });
            changed |= ui
                .segmented(&mut self.protocol)
                .small()
                .w_fill()
                .aria_label("协议")
                .children(|group| {
                    group.item("", "不限");
                    group.item("TCP", "TCP");
                    group.item("UDP", "UDP");
                });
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
        let (changed, rows) = ui
            .column()
            .w_fill()
            .px(PAGE_X)
            .gap(SECTION_GAP)
            .children(|ui| {
                let changed = self.connection_filter.controls(ui);
                let rows = self.connection_filter.select(state);
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(format!("匹配 {} / {} 条", rows.len(), state.recent.len()))
                        .text_sm()
                        .muted()
                        .tabular_nums(true);
                    if state.settings.policy != Policy::Rule && !rows.is_empty() {
                        ui.spacer();
                        ui.text("切回按规则后可调整出口").text_sm().muted();
                    } else if let Some(change) = &self.quick_change
                        && state.settings.rules.contains(&change.applied)
                    {
                        let rule = &change.applied;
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
                    }
                });
                if rows.is_empty() {
                    ui.text(if state.recent.is_empty() {
                        "还没有连接记录"
                    } else {
                        "没有匹配的连接"
                    })
                    .muted();
                }
                (changed, rows)
            });
        if changed
            || self
                .expanded_process
                .as_ref()
                .is_some_and(|id| !rows.iter().any(|c| &c.id == id))
        {
            self.expanded_process = None;
        }
        if rows.is_empty() {
            return;
        }
        // Inset the rows so the scrollbar sits in the page margin. The explicit
        // content width lets CPUI wrap unbroken DNS labels in virtual rows.
        let width = ui.available_width() - 2. * PAGE_X;
        let list = ui
            .list(rows.len())
            .fill()
            .estimated_row_height(112)
            .row_key(|i| &rows[i].id)
            .show(|ui, i| self.connection_row(ui, rows[i], state, width, send));
        if changed {
            ui.set_scroll_offset(&list, 0);
        }
    }

    fn connection_row(
        &mut self,
        ui: &mut Ui<'_>,
        c: &Connection,
        state: &Snapshot,
        width: f32,
        send: &mut dyn FnMut(Action),
    ) {
        ui.column()
            .w_fill()
            .px(PAGE_X)
            .gap(6)
            .pb(12)
            .children(|ui| {
                ui.separator();
                let (host, ip) = destination(c);
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let address = endpoint(host, c.port);
                    const EXIT_AND_STATUS_WIDTH: f32 = 112.;
                    ui.text(&address)
                        .font_semibold()
                        .w(width - EXIT_AND_STATUS_WIDTH)
                        .selectable();
                    ui.spacer();
                    let label = c.exit.map(Exit::label).unwrap_or("其他");
                    let badge = ui.badge(label);
                    let badge = if c.exit == Some(Exit::Proxy) {
                        badge.primary()
                    } else {
                        badge
                    };
                    if !c.chain.is_empty() && c.chain != label && c.chain != "未知" {
                        badge.tooltip(&c.chain)
                    } else {
                        badge
                    };
                    ui.text(if c.active {
                        "活跃"
                    } else if c.failure.is_some() {
                        "失败"
                    } else {
                        "已结束"
                    })
                    .text_sm()
                    .muted();
                });
                self.process_details(ui, c, ip, width);
                ui.text(format!("命中  {}", rule_label(state, c)))
                    .text_sm()
                    .w(width);
                if let Some(ms) = c.duration_ms {
                    let outcome = c.failure.unwrap_or("已结束");
                    let count = if c.failure_count > 1 {
                        format!(" ×{} · 最近一次", c.failure_count)
                    } else {
                        String::new()
                    };
                    ui.text(format!("{outcome}{count} · {ms} ms"))
                        .text_sm()
                        .muted();
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(format!(
                        "↓ {}   ↑ {}",
                        bytes(c.downloaded),
                        bytes(c.uploaded)
                    ))
                    .text_sm()
                    .tabular_nums(true)
                    .muted();
                    ui.spacer();
                    if state.settings.policy != Policy::Rule {
                        return;
                    }
                    let domain = Rule {
                        value: c.host.clone(),
                        ..Default::default()
                    };
                    let Ok(domain) = domain.normalized() else {
                        return;
                    };
                    let pinned = state.settings.rules.iter().find(|r| {
                        r.enabled && r.kind == RuleKind::Domain && r.value == domain.value
                    });
                    let (exit, label) = match pinned.map(|r| r.exit).or(c.exit) {
                        Some(Exit::Direct) => (Exit::Proxy, "改为代理"),
                        Some(Exit::Proxy) => (Exit::Direct, "改为直连"),
                        None => return,
                    };
                    if ui
                        .button(label)
                        .small()
                        .outline()
                        .disabled(state.busy)
                        .clicked()
                    {
                        self.quick_rule(&state.settings, &domain.value, exit, send);
                    }
                });
            });
    }

    fn process_details(&mut self, ui: &mut Ui<'_>, c: &Connection, ip: &str, width: f32) {
        let app = c.process.rsplit(['/', '\\']).next().unwrap_or_default();
        let has_path = !app.is_empty() && app != c.process;
        let clicked = ui
            .rich_text(|text| {
                let mut first = true;
                for (value, link) in [(c.network.as_str(), false), (app, has_path), (ip, false)] {
                    if value.is_empty() || value == "未知" {
                        continue;
                    }
                    if !first {
                        text.text("  ·  ").muted();
                    }
                    if link {
                        text.link(value, ());
                    } else {
                        text.text(value).muted();
                    }
                    first = false;
                }
            })
            .text_sm()
            .w(width)
            .clicked_key()
            .is_some();
        let expanded = self.expanded_process.as_ref() == Some(&c.id);
        if clicked {
            self.expanded_process = (!expanded).then(|| c.id.clone());
        }
        if !has_path || self.expanded_process.as_ref() != Some(&c.id) {
            return;
        }
        ui.row()
            .w_fill()
            .gap(8)
            .p(8)
            .rounded(8)
            .bg_surface()
            .items_start()
            .children(|ui| {
                // Reserve two 8 px insets, an 8 px gap and the 24 px copy button.
                let path = ui
                    .text(&c.process)
                    .text_sm()
                    .w(width - 48.)
                    .selectable()
                    .response();
                if clicked {
                    ui.scroll_into_view(&path);
                }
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
            });
    }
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
