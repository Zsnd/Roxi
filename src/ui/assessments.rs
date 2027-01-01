use super::home::bytes;
use super::*;
use roxi_routing::{Advice, Hint, Mode, Stage, View};

impl UiState {
    pub(super) fn library(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let pending = state.pending_rules();
        let danger = ui.theme().danger;
        panel(ui, |ui| {
            ui.row()
                .w_fill()
                .h(53)
                .px(14)
                .items_center()
                .gap(10)
                .children(|ui| {
                    let accent = ui.theme().accent;
                    ui.icon(Icon::Check).size(21).text_color(accent);
                    let source = if state.active_rules.is_some() {
                        "已加载"
                    } else {
                        "内置"
                    };
                    ui.text(format!("{source} {} 份规则", crate::engine::RULE_COUNT))
                        .text_size(17)
                        .font_bold();
                    ui.spacer();
                    let feedback = state
                        .update_feedback
                        .filter(|_| !pending && state.update_issue.is_none())
                        .and_then(|(until, label)| {
                            let remaining =
                                until.checked_duration_since(std::time::Instant::now())?;
                            ui.request_repaint_after(remaining);
                            Some(label)
                        });
                    let title = if state.updating {
                        "更新中…"
                    } else if pending {
                        "重新加载"
                    } else if state.update_issue.is_some() {
                        "重试更新"
                    } else {
                        feedback.unwrap_or("检查更新")
                    };
                    if ui
                        .button(title)
                        .small()
                        .w(102)
                        .disabled(
                            state.busy
                                || state.updating
                                || state.repair_only
                                || state.app_update == AppUpdate::Preparing
                                || feedback.is_some(),
                        )
                        .clicked()
                    {
                        send(Action::Update);
                    }
                });
            if state.active_rules.is_some()
                || !state.rules_version.is_empty()
                || !state.update_status.is_empty()
            {
                ui.column().w_fill().px(16).pb(10).gap(4).children(|ui| {
                    if let Some(version) = &state.active_rules {
                        ui.text(format!("生效版本  {version}"))
                            .text_sm()
                            .muted()
                            .w_fill();
                    } else if !state.rules_version.is_empty() {
                        ui.text(format!("本地版本  {}", state.rules_version))
                            .text_sm()
                            .muted()
                            .w_fill();
                    }
                    if pending {
                        ui.text(format!("待加载  {}", state.rules_version))
                            .text_sm()
                            .text_color(danger)
                            .w_fill();
                    }
                    if !state.updating && !state.update_status.is_empty() {
                        ui.text(&state.update_status)
                            .text_sm()
                            .w_fill()
                            .when(state.update_issue.is_some(), |t| t.text_color(danger))
                            .when(state.update_issue.is_none(), |t| t.muted());
                    }
                });
            }
            for (icon, name, text) in [
                (Icon::Layers, "来源", "meta-rules-dat"),
                (Icon::Clock, "自动检查", "每天 06:35（北京时间）"),
            ] {
                divider(ui);
                ui.row()
                    .h(50)
                    .w_fill()
                    .px(16)
                    .items_center()
                    .gap(12)
                    .children(|ui| {
                        glyph(ui, icon);
                        ui.text(name).text_size(17).font_bold();
                        ui.spacer();
                        ui.text(text).text_size(15).muted();
                    });
            }
        });
        gap(ui, 24.);
        panel(ui, |ui| {
            ui.row()
                .w_fill()
                .px(16)
                .py(13)
                .items_center()
                .gap(12)
                .children(|ui| {
                    glyph(ui, Icon::GitFork);
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.row().gap(8).items_center().children(|ui| {
                            ui.text("自适应分流").text_size(17).font_bold();
                            ui.badge("实验");
                        });
                        let description = if state.settings.policy == Policy::Rule {
                            "仅评估非计量网络上的部分 TCP 连接"
                        } else {
                            "切回「按规则」后可使用"
                        };
                        ui.text(description).text_size(13).muted().w_fill();
                    });
                    let mut adaptive = state.settings.adaptive;
                    if ui
                        .switch(&mut adaptive, "")
                        .aria_label("自动分流")
                        .disabled(
                            state.busy
                                || state.repair_only
                                || state.settings.policy != Policy::Rule,
                        )
                        .changed()
                    {
                        send(Action::Save(Settings {
                            adaptive,
                            ..state.settings.clone()
                        }));
                    }
                });
            divider(ui);
            if entry(ui, Icon::List, "最近评估", "") {
                self.navigate(Page::Adaptive);
            }
        });
        gap(ui, 20.);
        note(ui, "关闭后将清除所有网络的直连记忆");
    }

    pub(super) fn assessments(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        _send: &mut dyn FnMut(Action),
    ) {
        let status = if !state.settings.adaptive {
            Some("自适应分流已关闭")
        } else if state.settings.policy != Policy::Rule {
            Some("仅在按规则模式下启用")
        } else if !state.connected {
            Some("连接后自动评估")
        } else if state.node_unhealthy() || state.pending_rules() {
            Some("等待节点和规则就绪")
        } else if !state.adaptive_active {
            Some("当前网络暂不评估")
        } else if state.assessments.is_empty() {
            Some("等待未命中规则的连接")
        } else {
            None
        };
        gap(ui, 10.);
        ui.text("自适应分流").text_size(16).muted();
        gap(ui, 15.);
        panel(ui, |ui| {
            if let Some(text) = status {
                ui.column().w_fill().items_center().py(28).children(|ui| {
                    ui.text(text).muted();
                });
                return;
            }
            for (i, v) in state.assessments.iter().enumerate() {
                if i > 0 {
                    divider(ui);
                }
                let target = &v.target;
                ui.key((&target.host, &target.process), |ui| {
                    let theme = ui.theme();
                    let expanded =
                        self.expanded_assessment
                            .as_ref()
                            .is_some_and(|(host, process)| {
                                *host == target.host && *process == target.process
                            });
                    let (toggle, row) = ui
                        .row()
                        .h(77)
                        .w_fill()
                        .items_center()
                        .px(14)
                        .gap(10)
                        .rounded(8)
                        .hover(|s| s.bg(theme.muted))
                        .children_with_response(|ui| {
                            glyph(ui, Icon::Globe);
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(&target.host)
                                    .font_bold()
                                    .text_size(18)
                                    .w_fill()
                                    .truncate();
                                let app = target
                                    .process
                                    .rsplit(['/', '\\'])
                                    .next()
                                    .unwrap_or_default();
                                ui.text(format!("{app} · TCP"))
                                    .text_size(14)
                                    .muted()
                                    .w_fill()
                                    .truncate();
                            });
                            let (label, color, width) = match v.mode {
                                Mode::Trial => ("直连试用", theme.accent, 76),
                                Mode::Direct => (
                                    "直连",
                                    if theme.is_dark() {
                                        Color::hex(0x82e6be)
                                    } else {
                                        Color::hex(0x20815e)
                                    },
                                    62,
                                ),
                                Mode::Observe => ("代理", theme.accent, 62),
                            };
                            ui.column()
                                .w(width)
                                .py(3)
                                .items_center()
                                .rounded(7)
                                .bg(color.alpha(0.11))
                                .children(|ui| {
                                    ui.text(label).text_color(color).text_size(14).font_bold();
                                });
                            ui.button("查看评估")
                                .small()
                                .ghost()
                                .icon_only()
                                .tooltip(if expanded {
                                    "收起评估"
                                } else {
                                    "查看评估"
                                })
                                .icon(if expanded {
                                    Icon::ChevronUp
                                } else {
                                    Icon::ChevronDown
                                })
                                .aria_description(&target.host)
                                .clicked()
                        });
                    if row.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if toggle || row.clicked() {
                        self.expanded_assessment =
                            (!expanded).then(|| (target.host.clone(), target.process.clone()));
                    }
                    if expanded {
                        ui.column()
                            .w_fill()
                            .px(16)
                            .pb(12)
                            .gap(8)
                            .children(|ui| comparison(ui, v));
                    }
                });
            }
        });
        gap(ui, 22.);
        note(
            ui,
            "仅评估未命中规则的部分 TCP 连接。\n网络、服务器或程序变化时会分别评估。\n直连时，网站可见你的公网 IP。",
        );
        gap(ui, 26.);
        if ui
            .button("查看连接记录")
            .icon(Icon::List)
            .large()
            .w_fill()
            .clicked()
        {
            self.navigate(Page::Connections);
        }
    }
}

fn comparison(ui: &mut Ui<'_>, v: &View) {
    ui.text(match v.mode {
        Mode::Trial => "直连试用",
        Mode::Direct => "自动直连",
        Mode::Observe if v.cooling => "代理 · 冷却中",
        Mode::Observe => "代理 · 评估中",
    })
    .font_semibold();
    let c = &v.comparison;
    if v.tested == 0 && c.proxy_n == 0 && c.direct_n == 0 {
        ui.text(reason(v)).text_sm().muted().w_fill();
        return;
    }
    ui.separator();
    let title = match c.stage {
        Stage::Download => "持续下载",
        Stage::Body => "前 512 KB",
        Stage::Small => "前 64 KB",
        Stage::Page => "前 4 KB",
    };
    ui.row().w_fill().gap(6).children(|ui| {
        let columns = if v.tested == 0 {
            &["线路", title, "样本"][..]
        } else {
            &["线路", "TLS 握手", "成功", title, "样本"][..]
        };
        for &text in columns {
            ui.text(text).w_fill().muted().text_sm();
        }
    });
    for (exit, delay, ok, x, n) in [
        ("直连", v.direct_ms, v.direct_ok, c.direct, c.direct_n),
        ("代理", v.proxy_ms, v.proxy_ok, c.proxy, c.proxy_n),
    ] {
        ui.row().w_fill().gap(6).children(|ui| {
            let ms = |d| {
                if d == 0 {
                    "—".to_owned()
                } else {
                    format!("{d} ms")
                }
            };
            let measured = if c.stage == Stage::Download && x > 0 {
                format!("{}/s", bytes(x))
            } else {
                ms(x)
            };
            ui.text(exit).text_sm().w_fill();
            if v.tested > 0 {
                for value in [ms(delay), format!("{ok}/{}", v.tested)] {
                    ui.text(value).text_sm().tabular_nums(true).w_fill();
                }
            }
            for value in [measured, n.to_string()] {
                ui.text(value).text_sm().tabular_nums(true).w_fill();
            }
        });
    }

    ui.text(reason(v)).text_sm().muted().w_fill();
}

fn reason(v: &View) -> String {
    if v.mode == Mode::Trial {
        return format!("剩余 {} 次试用", v.remaining);
    }
    if v.mode == Mode::Direct {
        if v.rechecking {
            return "复核线路表现".into();
        }
        return "当前网络 · 长期记忆".into();
    }
    if v.cooling {
        return "新连接沿用原规则".into();
    }
    if v.tested == 0 {
        return "等待传输样本".into();
    }
    if v.advice != Advice::Hold {
        let route = if v.advice == Advice::Direct {
            "直连"
        } else {
            "代理"
        };
        return format!(
            "{route}{}更快",
            if v.comparison.stage == Stage::Download {
                "下载"
            } else {
                "传输"
            }
        );
    }
    if v.direct_ok < v.tested || v.proxy_ok < v.tested {
        return "线路不稳定，沿用代理".into();
    }
    if v.comparison.direct_n == 3 && v.comparison.proxy_n == 3 {
        return "优势不明显，沿用代理".into();
    }
    let label = match v.hint {
        Hint::Direct => "直连握手较快",
        Hint::Proxy => "代理握手较快",
        _ => "握手速度接近",
    };
    format!("{label} · 传输样本不足")
}
