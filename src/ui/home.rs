use super::*;
use crate::traffic::{Split, Traffic};
use cpui::{Align, Font, LineCap, Path, Rect, Sizing, StrokeStyle};

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum Period {
    Total,
    #[default]
    Month,
    Session,
}

fn selector_icon(ui: &mut Ui<'_>, icon: Icon) {
    ui.canvas(24, 24).pointer_events_none().paint(|p| {
        let ink = p.theme().foreground;
        match icon {
            Icon::Server => {
                let mut slots = Path::new();
                for y in [2., 14.] {
                    slots.rounded_rect(Rect::new(2., y, 20., 8.), 2.5);
                    for x in [6., 9.] {
                        p.rounded(Rect::new(x - 0.9, y + 3.1, 1.8, 1.8), 0.9, ink);
                    }
                }
                p.stroke_path(&slots, StrokeStyle::new(1.8), ink);
            }
            Icon::GitFork => {
                for x in [5., 19.] {
                    p.line(
                        (12. + (x - 12.) * 0.2, 8.),
                        (x + (12. - x) * 0.2, 16.),
                        1.8,
                        ink,
                    );
                    p.circle((x, 19.), 3., 1.8, ink);
                }
                p.circle((12., 5.), 3., 1.8, ink);
            }
            _ => p.icon(icon, Rect::new(0., 0., 24., 24.), ink),
        }
    });
}

fn selector(ui: &mut Ui<'_>, title: &str, icon: Icon, value: &str) -> bool {
    ui.text(title).muted().text_size(16.5);
    gap(ui, 6.);
    let t = ui.theme();
    let (clicked, area) = ui
        .row()
        .w_fill()
        .h(46)
        .items_center()
        .gap(18)
        .pl(15)
        .pr(11)
        .rounded(9)
        .bg(t.surface)
        .border(1, t.border_strong)
        .hover(|s| s.bg(t.muted).border(1, t.accent))
        .children_with_response(|ui| {
            selector_icon(ui, icon);
            ui.text(value).text_size(17).truncate().w_fill();
            ui.with_theme(
                Theme {
                    spacing: 0.,
                    control_height: 24.,
                    ..t
                },
                |ui| {
                    ui.button("")
                        .w(24)
                        .icon(Icon::ChevronDown)
                        .aria_label(title)
                        .aria_description(value)
                        .ghost()
                        .clicked()
                },
            )
        });
    if area.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    clicked || area.clicked()
}

fn choice(
    ui: &mut Ui<'_>,
    icon: Icon,
    label: &str,
    detail: &str,
    chosen: bool,
    locked: bool,
) -> bool {
    let t = ui.theme();
    let (clicked, row) = ui
        .row()
        .w_fill()
        .h(if detail.contains('\n') { 97 } else { 65 })
        .px(16)
        .gap(16)
        .items_center()
        .disabled(locked)
        .rounded(8)
        .hover(|s| s.bg(t.muted))
        .children_with_response(|ui| {
            ui.icon(icon).size(23);
            ui.column().w_fill().gap(2).children(|ui| {
                ui.row().items_center().gap(10).children(|ui| {
                    ui.text(label).text_size(17).font_bold();
                    if label == "TUN" {
                        ui.badge("实验");
                    }
                });
                ui.text(detail).text_size(14).muted().w_fill();
            });
            action(ui, 24, 30., label, |p| {
                p.circle(
                    (12., 15.),
                    10.,
                    1.6,
                    if chosen { t.accent } else { t.border_strong },
                );
                if chosen {
                    p.rounded(Rect::new(6., 9., 12., 12.), 6., t.accent);
                }
            })
        });
    if !locked && row.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    !locked && (row.clicked() || clicked)
}

// The B layout uses a stethoscope for troubleshooting.
fn troubleshoot_button(ui: &mut Ui<'_>) -> bool {
    action(ui, Sizing::FILL, 46., "排查问题", |p| {
        let t = *p.theme();
        let w = p.size().0;
        let ink = t.secondary_foreground;
        let bg = if p.response().hovered() {
            t.secondary.mix(t.accent, 0.1)
        } else {
            t.secondary
        };
        p.rounded(Rect::new(0., 0., w, 46.), 9., bg);
        let x = (w - 103.) / 2.;
        let mut path = Path::new();
        path.move_to(x + 4., 14.)
            .line_to(x + 2., 14.)
            .line_to(x + 2., 19.)
            .cubic_to(x + 2., 27., x + 13., 27., x + 13., 19.)
            .line_to(x + 13., 14.)
            .line_to(x + 11., 14.)
            .move_to(x + 7.5, 25.)
            .cubic_to(x + 7.5, 35., x + 19., 35., x + 19., 26.);
        p.stroke_path(&path, StrokeStyle::new(1.9).cap(LineCap::Round), ink);
        p.circle((x + 19., 23.), 2.8, 1.9, ink);
        p.text(Font::ui(17.5).bold(), (x + 33., 11.), "排查问题", ink);
    })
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
            .px(10)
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
                ui.text(format!("发现新版 v{version}"))
                    .truncate()
                    .w_fill()
                    .font_semibold()
                    .text_color(t.secondary_foreground);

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
        if state.recovery && !state.connected && !state.connecting {
            self.recovery(ui, state, send);
            return;
        }
        if state.repair_only {
            self.backup(ui, state, send);
            return;
        }
        Self::update_notice(ui, state, send);
        let settings = &state.settings;
        let Some(server) = settings.server.as_ref() else {
            ui.text("支持 Hysteria 2 配置").text_size(16).muted();
            gap(ui, 34.);
            if primary(ui, "粘贴链接", Some(Icon::Clipboard), state.busy) {
                self.paste(ui);
            }
            gap(ui, 17.);
            if ui
                .button("导入 YAML 文件")
                .icon(Icon::Folder)
                .large()
                .w_fill()
                .outline()
                .disabled(state.busy)
                .clicked()
            {
                self.pick_yaml(ui);
            }
            gap(ui, 17.);
            if ui
                .button("手动填写")
                .icon(Icon::Edit)
                .large()
                .w_fill()
                .outline()
                .disabled(state.busy)
                .clicked()
            {
                self.navigate(Page::Server);
            }
            gap(ui, ui.window_size().1.min(530.) - 418.);
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                ui.column().w_fill().children(|ui| {
                    if entry(ui, Icon::Archive, "从备份恢复", "") {
                        self.navigate(Page::Backup);
                    }
                });
                if ui
                    .button("设置")
                    .icon(Icon::Gear)
                    .icon_only()
                    .tooltip("设置")
                    .ghost()
                    .clicked()
                {
                    self.navigate(Page::Settings);
                }
            });
            return;
        };
        let name = if server.name.is_empty() {
            &server.host
        } else {
            &server.name
        };
        gap(ui, 13.);
        if selector(ui, "服务器", Icon::Server, name) {
            self.navigate(Page::Server);
        }
        gap(ui, 18.5);
        if selector(ui, "接管方式", Icon::Monitor, settings.capture.label()) {
            self.navigate(Page::Capture);
        }
        gap(ui, 18.5);
        if selector(ui, "分流模式", Icon::GitFork, settings.policy.label()) {
            self.navigate(Page::Policy);
        }
        gap(ui, (ui.window_size().1 - 456.).clamp(23., 86.));
        ui.row().w_fill().items_center().gap(12).children(|ui| {
            if troubleshoot_button(ui) {
                self.navigate(Page::Trouble);
            }
            if action(ui, 138, 46., "设置", |p| {
                let t = *p.theme();
                let hover = p.response().hovered();
                p.rounded(
                    Rect::new(0., 0., 138., 46.),
                    9.,
                    if hover { t.accent } else { t.border_strong },
                );
                p.rounded(
                    Rect::new(1., 1., 136., 44.),
                    8.,
                    if hover { t.muted } else { t.surface },
                );
                p.icon(Icon::Gear, Rect::new(33., 11., 24., 24.), t.foreground);
                p.text(Font::ui(17.5).bold(), (67., 11.), "设置", t.foreground);
            }) {
                self.navigate(Page::Settings);
            }
        });
    }

    pub(super) fn capture(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let locked = state.connected
            || state.busy
            || state.recovery
            || state.connecting
            || state.repair_only;
        let selected = self.capture.unwrap_or(state.settings.capture);
        gap(ui, 20.);
        if panel(ui, |ui| {
            choice(
                ui,
                Icon::Monitor,
                "系统代理",
                "仅接管使用系统代理的程序",
                selected == Capture::System,
                locked,
            )
        }) {
            self.capture = Some(Capture::System);
        }
        gap(ui, 19.);
        if panel(ui, |ui| {
            choice(
                ui,
                Icon::Layers,
                "TUN",
                "通过虚拟网卡接管流量，支持 UDP\n需要管理员权限，将调整路由和 DNS",
                selected == Capture::Tun,
                locked,
            )
        }) {
            self.capture = Some(Capture::Tun);
        }
        gap(ui, 29.);
        note(ui, "切换前请先停止代理");
        gap(ui, 64.);
        if primary(
            ui,
            "确定",
            None,
            locked && selected != state.settings.capture,
        ) {
            if selected != state.settings.capture {
                send(Action::Save(Settings {
                    capture: selected,
                    ..state.settings.clone()
                }));
            }
            self.back();
        }
    }

    pub(super) fn policy(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        gap(ui, 7.);
        panel(ui, |ui| {
            for (policy, icon, detail) in [
                (Policy::Rule, Icon::GitFork, "按目标或程序选择出口"),
                (Policy::Global, Icon::Globe, "本机和内网除外"),
                (Policy::Direct, Icon::ArrowRight, "仍接管流量，使用当前网络"),
            ] {
                if policy != Policy::Rule {
                    divider(ui);
                }
                let current = policy == state.settings.policy;
                if choice(
                    ui,
                    icon,
                    policy.label(),
                    detail,
                    current,
                    state.busy || state.repair_only,
                ) && !current
                {
                    send(Action::Save(Settings {
                        policy,
                        ..state.settings.clone()
                    }));
                }
            }
        });
        gap(ui, 20.);
        panel(ui, |ui| {
            if entry(ui, Icon::Filter, "自定义规则", "") {
                self.navigate(Page::Exceptions);
            }
            divider(ui);
            if entry(ui, Icon::Layers, "规则库", "") {
                self.navigate(Page::Library);
            }
            divider(ui);
            if entry(ui, Icon::Play, "域名预演", "") {
                self.navigate(Page::Rehearsal);
            }
        });
    }

    pub(super) fn traffic(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        _send: &mut dyn FnMut(Action),
    ) {
        gap(ui, 12.);
        let period = &mut self.traffic_period;
        if !state.traffic_read_only {
            ui.segmented(period)
                .w_fill()
                .aria_label("流量范围")
                .children(|s| {
                    s.item(
                        Period::Session,
                        if state.connected { "本次" } else { "上次" },
                    );
                    s.item(Period::Month, "本月");
                    s.item(Period::Total, "累计");
                });
        }
        let session = &state.traffic;
        let (label, counts) = match *period {
            _ if state.traffic_read_only => ("会话流量", session),
            Period::Session => (
                if state.connected {
                    "本次流量"
                } else {
                    "上次流量"
                },
                session,
            ),
            Period::Month => ("本月流量", &state.monthly.counts),
            Period::Total => ("累计流量", &state.cumulative),
        };
        let amount = |line: Line| {
            line.amount(counts.up)
                .saturating_add(line.amount(counts.down))
        };
        let total = amount(Line::Total);
        let proxy = amount(Line::Route(Exit::Proxy));
        let direct = amount(Line::Route(Exit::Direct));
        let t = ui.theme();
        let aqua = Color::hex(if t.is_dark() { 0x70e4d9 } else { 0x52b7b1 });
        gap(ui, 22.);
        panel(ui, |ui| {
            ui.column().w_fill().p(20).gap(13).children(|ui| {
                ui.text(label).text_size(17).muted();
                ui.text(bytes(total)).text_size(36).font_bold();
                ui.canvas(Sizing::FILL, 10)
                    .pointer_events_none()
                    .paint(|p| {
                        let w = p.size().0;
                        p.rounded(Rect::new(0., 0., w, 10.), 5., t.muted);
                        if total != 0 {
                            let portion = |n: u64| w * (n as f64 / total as f64) as f32;
                            p.rounded(
                                Rect::new(0., 0., portion(proxy.saturating_add(direct)), 10.),
                                5.,
                                aqua,
                            );
                            p.rounded(Rect::new(0., 0., portion(proxy), 10.), 5., t.accent);
                        }
                    });
                ui.row().w_fill().items_center().gap(10).children(|ui| {
                    for (exit, count, color) in
                        [(Exit::Proxy, proxy, t.accent), (Exit::Direct, direct, aqua)]
                    {
                        ui.row().w_fill().items_center().gap(5).children(|ui| {
                            ui.column()
                                .size(10, 10)
                                .rounded(5)
                                .bg(color)
                                .children(|_| {});
                            let label = format!("{} {}", exit.label(), bytes(count));
                            if state.connected {
                                if ui.button(&label).link().aria_label(exit.label()).clicked() {
                                    self.connection_filter = connections::Filter::for_exit(exit);
                                    self.navigate(Page::Connections);
                                }
                            } else {
                                ui.text(label).font_semibold();
                            }
                        });
                    }
                });
                if amount(Line::Other) > 0 {
                    ui.text(format!("其他 {}", bytes(amount(Line::Other))))
                        .muted();
                }
                ui.separator();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.icon(Icon::ArrowUp).text_color(t.accent);
                    ui.text(format!("上传 {}", bytes(counts.up.total))).w_fill();
                    ui.icon(Icon::ArrowDown).text_color(t.accent);
                    ui.text(format!("下载 {}", bytes(counts.down.total)))
                        .w_fill();
                });
            });
        });
        gap(ui, 18.);
        note(
            ui,
            if state.traffic_read_only {
                "流量历史无法读取，仅显示会话流量。"
            } else {
                "按实际出口统计，本月流量跨月重新计数。"
            },
        );
        gap(ui, 20.);
        panel(ui, |ui| {
            if entry(ui, Icon::List, "连接记录", "") {
                self.connection_filter = Default::default();
                self.navigate(Page::Connections);
            }
        });
        gap(ui, 14.);
        ui.collapsible("分项流量与实时速度").children(|ui| {
            let values = Traffic {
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
            for line in [
                Line::Route(Exit::Proxy),
                Line::Route(Exit::Direct),
                Line::Other,
                Line::Total,
            ] {
                if !matches!(line, Line::Other)
                    || amount(line) > 0
                    || session.down_speed.other > 0
                    || session.up_speed.other > 0
                {
                    traffic_row(ui, &values, line);
                }
            }
        });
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

fn traffic_row(ui: &mut Ui<'_>, t: &Traffic, line: Line) {
    ui.row().w_fill().gap(4).items_center().children(|ui| {
        match line {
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
}
