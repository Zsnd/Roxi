use super::*;
use crate::traffic::{Split, Traffic};
use cpui::{Align, Gradient};

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum Period {
    #[default]
    Total,
    Month,
    Session,
}

impl UiState {
    fn update_notice(ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        if state.repair_only || state.recovery {
            return;
        }
        let t = ui.theme();
        let version = match &state.app_update {
            AppUpdate::Available(version) => Some(version),
            AppUpdate::Preparing => None,
            _ => return,
        };
        ui.row()
            .w_fill()
            .px(14)
            .h(46)
            .gap(8)
            .items_center()
            .rounded(12)
            .bg(t.secondary)
            .children(|ui| {
                let Some(version) = version else {
                    ui.spinner();
                    ui.text("正在更新 Roxi，完成后自动重启")
                        .text_color(t.secondary_foreground);
                    return;
                };
                ui.icon(Icon::Download)
                    .size(18)
                    .text_color(t.secondary_foreground);
                ui.text(format!("发现新版 Roxi v{version}"))
                    .font_semibold()
                    .text_color(t.secondary_foreground);
                ui.spacer();
                if state.admin {
                    ui.text("请以普通权限重开后更新").text_sm();
                } else if ui
                    .button("更新并重启")
                    .primary()
                    .small()
                    .disabled(state.busy || state.updating)
                    .clicked()
                {
                    send(Action::UpdateApp(version.clone()));
                }
            });
    }

    pub(super) fn home(&mut self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        if state.repair_only && !state.recovery {
            if ui
                .button("恢复配置")
                .primary()
                .icon(Icon::Wrench)
                .disabled(state.busy)
                .clicked()
            {
                self.navigate(Page::Network);
            }
            return;
        }
        Self::update_notice(ui, state, send);
        let settings = &state.settings;
        let configured = settings.server.is_some();
        let t = ui.theme();
        let tint = if t.is_dark() { 0x3a3164 } else { 0xe3e2ff };
        let heading = match (state.connecting, state.connected, configured) {
            (true, _, _) if state.cancelling => "正在取消",
            (true, _, _) => "正在连接",
            (_, true, _) if state.node_unhealthy() => "节点异常，将重试",
            (_, true, _) if state.node_health == Some(NodeHealth::CurrentOnly) => {
                "已连接，新建失败"
            }
            (_, true, _) if matches!(state.node_health, Some(NodeHealth::Reconnected(_))) => {
                "已自动重连"
            }
            (_, true, _) => "已连接",
            _ if state.recovery => "需要恢复网络",
            (_, _, false) => "添加你的服务器",
            _ => "未连接",
        };
        ui.column()
            .w_fill()
            .p(14)
            .gap(8)
            .rounded(18)
            .bg_gradient(Gradient::linear(105., t.surface, Color::hex(tint)))
            .border(1, t.border)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(12).children(|ui| {
                    ui.column().w_fill().gap(5).children(|ui| {
                        ui.text(heading).text_size(25).font_bold();
                        if !state.node_ping.is_empty() {
                            ui.text(&state.node_ping).text_sm().tabular_nums(true);
                        }
                        if state.connected
                            && settings.policy != Policy::Direct
                            && !state.exit_delay.is_empty()
                        {
                            ui.text(&state.exit_delay).text_sm().tabular_nums(true);
                        }
                    });
                    mascot(ui);
                });
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    if state.recovery && !state.connected && !state.connecting {
                        if ui
                            .button("检查并恢复网络")
                            .primary()
                            .icon(Icon::Wrench)
                            .large()
                            .disabled(state.busy)
                            .clicked()
                        {
                            send(Action::Repair);
                        }
                        if !state.admin
                            && ui
                                .button("管理员重启")
                                .outline()
                                .icon(Icon::Shield)
                                .clicked()
                        {
                            send(Action::Elevate);
                        }
                    } else if !configured && !state.connected && !state.connecting {
                        if ui
                            .button("导入 YAML")
                            .large()
                            .primary()
                            .icon(Icon::FolderOpen)
                            .clicked()
                        {
                            self.pick_yaml(ui);
                        }
                        if ui
                            .button("导入链接")
                            .large()
                            .outline()
                            .icon(Icon::Clipboard)
                            .clicked()
                        {
                            self.paste(ui);
                        }
                        if ui
                            .button("手动配置")
                            .large()
                            .ghost()
                            .icon(Icon::Plus)
                            .clicked()
                        {
                            self.navigate(Page::Server);
                        }
                    } else if state.connecting || state.connected {
                        let label = if state.connecting {
                            "取消连接"
                        } else {
                            "停止"
                        };
                        if ui
                            .button(label)
                            .large()
                            .w(130)
                            .outline()
                            .icon(Icon::Power)
                            .disabled(state.cancelling)
                            .clicked()
                        {
                            send(Action::Disconnect);
                        }
                        if state.connecting {
                            ui.spinner();
                        }
                    } else if ui
                        .button("启动")
                        .large()
                        .primary()
                        .w(130)
                        .icon(Icon::Power)
                        .disabled(state.busy)
                        .clicked()
                    {
                        send(Action::Connect);
                    }
                    if configured
                        && !state.connecting
                        && (!state.recovery || state.connected)
                        && ui
                            .button("测延迟")
                            .large()
                            .ghost()
                            .icon(Icon::Timer)
                            .disabled(state.busy || state.testing)
                            .clicked()
                    {
                        send(Action::MeasureLatency);
                    }
                });
            });
        if let Some(server) = &settings.server {
            ui.row()
                .w_fill()
                .items_center()
                .gap(10)
                .px(4)
                .children(|ui| {
                    ui.icon(Icon::Server)
                        .text_color(t.muted_foreground)
                        .size(19);
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(if server.name.is_empty() {
                            &server.host
                        } else {
                            &server.name
                        })
                        .font_semibold()
                        .truncate()
                        .w_fill();
                    });
                    if ui
                        .button(if settings.backups.is_empty() {
                            "服务器列表"
                        } else {
                            "切换服务器"
                        })
                        .small()
                        .outline()
                        .clicked()
                    {
                        self.navigate(Page::Server);
                    }
                    if ui
                        .button("编辑服务器")
                        .ghost()
                        .icon(Icon::Edit)
                        .small()
                        .clicked()
                    {
                        self.navigate(Page::Server);
                        self.edit_server(Some(server));
                    }
                });
        }
        ui.card()
            .p(CARD_PADDING)
            .rounded(14)
            .gap(10)
            .children(|ui| {
                let mut capture = settings.capture;
                if ui
                    .segmented(&mut capture)
                    .w_fill()
                    .aria_label("接管方式")
                    .children(|group| {
                        group
                            .item(Capture::System, "系统代理")
                            .icon(Icon::Monitor)
                            .disabled(state.busy || state.recovery);
                        group
                            .item(Capture::Tun, "TUN")
                            .icon(Icon::Shield)
                            .disabled(state.busy || state.recovery);
                    })
                {
                    if state.connected && capture == Capture::Tun && !state.admin {
                        self.notice = Some(
                            "TUN 需要管理员权限。请先停止系统代理，再选择 TUN 并启动。".into(),
                        );
                    } else {
                        send(Action::Save(Settings {
                            capture,
                            ..settings.clone()
                        }));
                    }
                }
                let mut policy = settings.policy;
                if ui
                    .segmented(&mut policy)
                    .w_fill()
                    .large()
                    .aria_label("分流策略")
                    .children(|s| {
                        for (mode, icon) in [
                            (Policy::Rule, Icon::GitBranch),
                            (Policy::Global, Icon::Globe),
                            (Policy::Direct, Icon::ArrowUpRight),
                        ] {
                            s.item(mode, mode.label()).icon(icon).disabled(state.busy);
                        }
                    })
                {
                    send(Action::Save(Settings {
                        policy,
                        ..settings.clone()
                    }));
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui
                        .button(if self.draft.is_some() {
                            "继续编辑"
                        } else {
                            "添加规则"
                        })
                        .icon(Icon::Plus)
                        .outline()
                        .small()
                        .disabled(state.busy)
                        .clicked()
                    {
                        self.navigate(Page::Exceptions);
                        self.draft.get_or_insert_default();
                    }
                    if ui
                        .button(format!("手动规则  {}", settings.rules.len()))
                        .ghost()
                        .small()
                        .icon_end(Icon::ChevronRight)
                        .clicked()
                    {
                        self.navigate(Page::Exceptions);
                    }
                    self.adaptive_entry(ui, state);
                    ui.spacer();
                    let feedback = state.update_feedback.and_then(|(until, label)| {
                        let remaining = until.checked_duration_since(std::time::Instant::now())?;
                        ui.request_repaint_after(remaining);
                        Some(label)
                    });
                    let label = if state.updating {
                        "更新中…"
                    } else if state.pending_rules() {
                        "重新加载"
                    } else if state.update_issue.is_some() {
                        "重试更新"
                    } else {
                        feedback.unwrap_or("更新规则")
                    };
                    if ui
                        .button(label)
                        .icon(if feedback.is_some() {
                            Icon::Check
                        } else {
                            Icon::Refresh
                        })
                        .ghost()
                        .small()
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
            });
        let session = &state.traffic;
        let total = &state.cumulative;
        let has_session = state.connected || session.up.total > 0 || session.down.total > 0;
        let has_history = total.up.total > 0 || total.down.total > 0;
        if has_session || has_history {
            ui.card().p(CARD_PADDING).rounded(14).gap(8).children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    let label = if state.connected {
                        "本次流量"
                    } else {
                        "上次流量"
                    };
                    if state.traffic_read_only {
                        ui.heading(label);
                    } else {
                        if !has_session && self.traffic_period == Period::Session {
                            self.traffic_period = Period::Total;
                        }
                        ui.segmented(&mut self.traffic_period)
                            .small()
                            .aria_label("流量范围")
                            .children(|group| {
                                group.item(Period::Total, "累计流量");
                                group.item(Period::Month, "本月流量");
                                if has_session {
                                    group.item(Period::Session, label);
                                }
                            });
                    }
                    ui.spacer();
                    if state.connected {
                        self.connections(ui, state);
                    }
                });
                let counts = match self.traffic_period {
                    _ if state.traffic_read_only => session,
                    Period::Session => session,
                    Period::Month => &state.monthly.counts,
                    Period::Total => total,
                };
                let t = &Traffic {
                    up: counts.up,
                    down: counts.down,
                    ..*session
                };
                ui.row().w_fill().gap(4).items_center().children(|ui| {
                    ui.text("出口").w(50).muted().text_sm();
                    for caption in ["下载速度", "上传速度", "下载量", "上传量"] {
                        ui.text(caption)
                            .w_fill()
                            .text_align(Align::End)
                            .muted()
                            .text_sm();
                    }
                });
                for exit in [Exit::Proxy, Exit::Direct] {
                    if traffic_row(ui, t, Line::Route(exit), state.connected) {
                        self.connection_filter = connections::Filter::for_exit(exit);
                        self.navigate(Page::Connections);
                    }
                }
                if t.down.other > 0
                    || t.up.other > 0
                    || t.up_speed.other > 0
                    || t.down_speed.other > 0
                {
                    traffic_row(ui, t, Line::Other, false);
                }
                ui.separator();
                traffic_row(ui, t, Line::Total, false);
            });
        }
    }

    fn connections(&mut self, ui: &mut Ui<'_>, state: &Snapshot) {
        if ui
            .button(format!("最近连接  {}", state.recent.len()))
            .ghost()
            .icon(Icon::History)
            .icon_end(Icon::ChevronRight)
            .clicked()
        {
            self.navigate(Page::Connections);
        }
    }
}

pub(super) fn bytes(count: u64) -> String {
    let mut n = count as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if n < 1024. || unit == "TB" {
            return if unit == "B" {
                format!("{n:.0} {unit}")
            } else {
                format!("{n:.1} {unit}")
            };
        }
        n /= 1024.;
    }
    unreachable!()
}

#[derive(Clone, Copy)]
enum Line {
    Route(Exit),
    Other,
    Total,
}

impl Line {
    fn amount(self, n: Split) -> u64 {
        match self {
            Self::Route(Exit::Proxy) => n.proxy,
            Self::Route(Exit::Direct) => n.direct,
            Self::Other => n.other,
            Self::Total => n.total,
        }
    }
}

fn traffic_row(ui: &mut Ui<'_>, t: &Traffic, line: Line, clickable: bool) -> bool {
    let mut clicked = false;
    ui.row().w_fill().gap(4).items_center().children(|ui| {
        match line {
            Line::Route(exit) if clickable => {
                clicked = ui
                    .button(exit.label())
                    .link()
                    .small()
                    .w(50)
                    .icon_end(Icon::ChevronRight)
                    .clicked();
            }
            Line::Route(exit) => {
                ui.text(exit.label()).font_semibold().w(50);
            }
            Line::Other => {
                ui.text("其他").w(50).muted().text_sm();
            }
            Line::Total => {
                ui.text("合计").w(50).font_semibold();
            }
        }
        for (data, suffix) in [
            (t.down_speed, "/s"),
            (t.up_speed, "/s"),
            (t.down, ""),
            (t.up, ""),
        ] {
            let cell = ui
                .text(format!("{}{suffix}", bytes(line.amount(data))))
                .w_fill()
                .text_align(Align::End)
                .tabular_nums(true)
                .text_sm();
            match line {
                Line::Total => {
                    cell.font_semibold();
                }
                Line::Other => {
                    cell.muted();
                }
                Line::Route(_) => {}
            }
        }
    });
    clicked
}

fn mascot(ui: &mut Ui<'_>) {
    use cpui::{Bitmap, FillRule, Path};
    use std::sync::LazyLock;
    // Reuse the same bitmap key so the renderer can cache each display scale.
    static FOX: LazyLock<Bitmap> = LazyLock::new(|| {
        Bitmap::from_rgba(128, 128, crate::mark::rgba(128, true)).expect("128px 应用图标")
    });
    ui.stack().center().children(|ui| {
        ui.canvas(138, 94).pointer_events_none().paint(|p| {
            let accent = p.theme().accent;
            let pink = Color::hex(if p.theme().is_dark() {
                0xff94ca
            } else {
                0xec72ad
            });
            for (x, y, r, ink) in [
                (12., 31., 9., accent),
                (20., 17., 4., pink),
                (123., 58., 8., pink),
                (129., 46., 4., accent),
            ] {
                let mut star = Path::new();
                star.move_to(x, y - r)
                    .quad_to(x, y, x + r * 0.82, y)
                    .quad_to(x, y, x, y + r)
                    .quad_to(x, y, x - r * 0.82, y)
                    .quad_to(x, y, x, y - r)
                    .close();
                p.fill_path(&star, FillRule::NonZero, ink);
            }
        });
        ui.image(&FOX).size(90, 90).alt("小狐狸 Roxi");
    });
}
