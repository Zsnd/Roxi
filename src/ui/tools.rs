//! Desktop troubleshooting, settings and local maintenance.
use super::*;

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;

// The row and its keyboard-accessible arrow invoke the same action.
fn choice(
    ui: &mut Ui<'_>,
    icon: Icon,
    title: &str,
    detail: &str,
    disabled: bool,
    accent: bool,
) -> bool {
    let theme = ui.theme();
    panel(ui, |ui| {
        let (arrow, row) = ui
            .row()
            .w_fill()
            .h(80)
            .px(18)
            .gap(16)
            .items_center()
            .disabled(disabled)
            .hover(|s| s.bg(theme.muted))
            .children_with_response(|ui| {
                ui.icon(icon).size(27);
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(title).text_size(18).font_bold().w_fill();
                    ui.text(detail)
                        .text_size(15)
                        .w_fill()
                        .when(accent, |t| t.text_color(theme.accent).font_semibold())
                        .when(!accent, |t| t.muted());
                });
                ui.button(title)
                    .ghost()
                    .icon(Icon::ChevronRight)
                    .icon_only()
                    .tooltip(title)
                    .aria_label(title)
                    .clicked()
            });
        if row.hovered() && !disabled {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        !disabled && (arrow || row.clicked())
    })
}

fn info(ui: &mut Ui<'_>, icon: Icon, text: &str) {
    let muted = ui.theme().muted_foreground;
    ui.row().w_fill().items_center().gap(10).children(|ui| {
        ui.icon(icon).size(19).text_color(muted);
        ui.text(text).w_fill().muted().text_size(15);
    });
}

fn status(ui: &mut Ui<'_>, title: &str, warning: bool) {
    let theme = ui.theme();
    ui.row().items_center().w_fill().gap(12).children(|ui| {
        if warning {
            ui.icon(Icon::Warning).size(25).text_color(theme.danger);
        }
        ui.text(title).font_bold().text_size(21).w_fill();
    });
}

fn live_proxy(state: &Snapshot) -> bool {
    state.connected && state.settings.policy != Policy::Direct
}

fn can_diagnose(state: &Snapshot) -> bool {
    live_proxy(state) && !state.busy && !state.connecting && !state.diagnosing && !state.repair_only
}

fn can_measure(state: &Snapshot) -> bool {
    state.settings.server.is_some()
        && !state.connecting
        && !state.busy
        && !state.testing
        && !state.diagnosing
        && !state.repair_only
        && (!state.recovery || state.connected)
}

fn port_number(input: &str) -> Option<u16> {
    let input = input.trim();
    input
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0 && input.bytes().all(|b| b.is_ascii_digit()))
}

impl UiState {
    pub(super) fn trouble(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        gap(ui, 6.);
        ui.text("哪里出了问题？").text_size(17).muted();
        gap(ui, 16.);
        if choice(ui, Icon::Plug, "都连不上", "检查连接", false, true) {
            self.navigate(Page::Check);
            if can_diagnose(state) {
                send(Action::Diagnose);
            }
        }
        gap(ui, 18.);
        if choice(
            ui,
            Icon::Globe,
            "部分程序或网站异常",
            "查看连接记录",
            false,
            true,
        ) {
            self.connection_filter = Default::default();
            self.navigate(Page::Connections);
        }
        gap(ui, 90.);
        ui.row().w_fill().gap(12).items_center().children(|ui| {
            if ui
                .button("诊断预览")
                .icon(Icon::FileText)
                .large()
                .w_fill()
                .clicked()
            {
                self.navigate(Page::Diagnostics);
            }
            if ui
                .button("恢复网络")
                .icon(Icon::Wrench)
                .outline()
                .large()
                .w_fill()
                .clicked()
            {
                self.navigate(Page::Recovery);
            }
        });
    }

    pub(super) fn check(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let report = state
            .connectivity
            .filter(|_| live_proxy(state) && !state.diagnosing);
        let (heading, warning) = check_heading(state, report);
        gap(ui, 8.);
        status(ui, &heading, warning);
        gap(ui, 6.);
        let detail = if state.recovery && !state.connected {
            "请先检查并恢复网络".to_owned()
        } else if state.settings.server.is_none() {
            "请先添加服务器".to_owned()
        } else if !state.connected {
            "代理未开启，可以单独测量节点 Ping".to_owned()
        } else if state.settings.policy == Policy::Direct {
            "全部直连时只测量节点 Ping，不测试代理出口".to_owned()
        } else if report.is_some_and(|r| probe_changed(state, r.health)) {
            "以下为上次检测结果，请重新检测".to_owned()
        } else {
            format!("{}仍开启", state.settings.capture.label())
        };
        ui.text(detail).text_size(15).muted().w_fill();
        gap(ui, 14.);
        if live_proxy(state) {
            panel(ui, |ui| {
                let waiting = if state.diagnosing {
                    "检测中…"
                } else {
                    "未检测"
                };
                let (current, fresh, failed) = match report.map(|r| r.health) {
                    None => (waiting, waiting.to_owned(), false),
                    Some(NodeHealth::Unavailable) => ("未知", "未知".to_owned(), true),
                    Some(NodeHealth::Failed) => ("失败", "失败".to_owned(), true),
                    Some(NodeHealth::CurrentOnly) => ("可用", "失败".to_owned(), true),
                    Some(NodeHealth::Healthy(ms)) => ("可用", format!("{ms} ms"), false),
                    Some(NodeHealth::Reconnected(ms)) => ("已自动重连", format!("{ms} ms"), false),
                };
                result_row(ui, Icon::Link, "当前连接", current, current == "失败");
                divider(ui);
                result_row(ui, Icon::ShieldCheck, "新建连接认证", &fresh, failed);
                if let Some([a, aaaa]) = report.filter(|r| r.health.usable()).and_then(|r| r.dns) {
                    let count = |value: Option<usize>| {
                        value.map_or_else(|| "失败".to_owned(), |n| n.to_string())
                    };
                    divider(ui);
                    result_row(
                        ui,
                        Icon::Monitor,
                        "内核 DNS",
                        &format!("A {} · AAAA {}", count(a), count(aaaa)),
                        a.is_none() || aaaa.is_none(),
                    );
                }
                divider(ui);
                let delay = |value: Option<u16>| {
                    value.map_or_else(|| "未通过".to_owned(), |ms| format!("{ms} ms"))
                };
                let (https, failed) = match report {
                    Some(r) if r.health.usable() => (
                        format!("{} / {}", delay(r.https[0]), delay(r.https[1])),
                        r.https.contains(&None),
                    ),
                    Some(_) => ("已跳过".to_owned(), false),
                    None => (waiting.to_owned(), false),
                };
                result_row(ui, Icon::Globe, "Google / Cloudflare", &https, failed);
            });
            gap(ui, 12.);
        }
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            ui.column().w_fill().gap(3).children(|ui| {
                if !state.node_ping.is_empty() {
                    ui.text(&state.node_ping)
                        .w_fill()
                        .text_size(13)
                        .tabular_nums(true)
                        .muted();
                }
                if live_proxy(state) && !state.exit_delay.is_empty() {
                    ui.text(&state.exit_delay)
                        .w_fill()
                        .text_size(13)
                        .tabular_nums(true)
                        .muted();
                }
                if state.node_ping.is_empty() && (!live_proxy(state) || state.exit_delay.is_empty())
                {
                    ui.text("节点 Ping 未测量").w_fill().muted();
                }
            });
            if ui
                .button("测延迟")
                .icon(Icon::Timer)
                .ghost()
                .small()
                .disabled(!can_measure(state))
                .clicked()
            {
                send(Action::MeasureLatency);
            }
        });
        gap(ui, 16.);
        if state.recovery && !state.connected {
            if primary(ui, "恢复网络", Some(Icon::Wrench), false) {
                self.navigate(Page::Recovery);
            }
            return;
        }
        ui.row().w_fill().gap(12).items_center().children(|ui| {
            if live_proxy(state)
                && ui
                    .button("重新检测")
                    .icon(Icon::Refresh)
                    .w_fill()
                    .large()
                    .disabled(!can_diagnose(state))
                    .clicked()
            {
                send(Action::Diagnose);
            }
            let label = if state.settings.server.is_none() {
                "添加服务器"
            } else if state.settings.backups.is_empty() {
                "管理服务器"
            } else {
                "切换服务器"
            };
            if primary(
                ui,
                label,
                Some(Icon::Server),
                state.busy || state.repair_only,
            ) {
                self.navigate(Page::Server);
            }
        });
    }

    pub(super) fn diagnostics(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        _send: &mut dyn FnMut(Action),
    ) {
        // Freeze the allowlisted text when entering. Never export a live snapshot
        // that could change between preview and the native save dialog.
        let report = self
            .diagnostics
            .get_or_insert_with(|| crate::maintenance::diagnostics(state));
        gap(ui, 8.);
        info(ui, Icon::ShieldCheck, "不含服务器地址、密码或访问记录");
        gap(ui, 22.);
        let mut lines = report.lines();
        let version = lines.next().unwrap_or_default();
        let connection = lines.next().unwrap_or_default();
        let events = report
            .split_once("近期事件（相对时间）\r\n")
            .map(|(_, rows)| rows);
        panel(ui, |ui| {
            ui.row()
                .w_fill()
                .px(16)
                .h(49)
                .items_center()
                .children(|ui| {
                    ui.text("最近事件").text_size(18).font_bold();
                    ui.spacer();
                    ui.text("最多 32 条").text_size(15).muted();
                });
            if let Some(events) = events {
                for line in events.lines().rev().take(3) {
                    let (when, event) = line.split_once('　').unwrap_or(("", line));
                    divider(ui);
                    ui.row()
                        .w_fill()
                        .px(16)
                        .h(44)
                        .gap(8)
                        .items_center()
                        .children(|ui| {
                            ui.text(when).muted().text_size(14);
                            ui.spacer();
                            ui.text(event).font_semibold().text_size(15);
                        });
                }
            } else {
                divider(ui);
                ui.row().h(48).items_center().px(16).children(|ui| {
                    ui.text("暂无事件").muted();
                });
            }
        });
        gap(ui, 14.);
        ui.text(version).text_size(14).muted().w_fill();
        ui.text(connection).text_size(14).muted().w_fill();
        gap(ui, 14.);
        if primary(ui, "导出诊断", Some(Icon::ExternalLink), false) {
            self.notice = crate::maintenance::export_diagnostics(report)
                .err()
                .map(|e| e.to_string());
        }
        gap(ui, 18.);
        panel(ui, |ui| {
            ui.column().w_fill().p(14).gap(6).children(|ui| {
                ui.text("完整预览").font_bold().text_size(17);
                for line in report.lines() {
                    ui.text(line).w_fill().text_size(14);
                }
            });
        });
    }

    pub(super) fn recovery(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let running = state.connected || state.connecting;
        let title = if running {
            "请先停止代理"
        } else if state.recovery {
            "上次退出时未能恢复网络"
        } else if state.last_repair == Some(true) {
            "已恢复网络"
        } else {
            "暂无待恢复的网络设置"
        };
        gap(ui, 10.);
        status(ui, title, state.recovery || running);
        gap(ui, 22.);
        panel(ui, |ui| {
            ui.column().w_fill().p(19).gap(12).children(|ui| {
                ui.text(if state.recovery {
                    "系统代理或网卡设置可能仍有残留。"
                } else {
                    "仅处理 Roxi 接管时留下的网络设置。"
                })
                .font_semibold()
                .w_fill();
                ui.text("Roxi 会检查并尝试恢复原来的设置。").w_fill();
            });
        });
        gap(ui, 34.);
        info(ui, Icon::Info, "恢复后，原有代理可能重新生效。");
        gap(ui, 40.);
        if running {
            if primary(ui, "返回首页", Some(Icon::ArrowLeft), false) {
                self.navigate(Page::Home);
            }
        } else if state.recovery {
            let locked = state.busy || state.app_update.busy();
            if !state.admin
                && ui
                    .button("管理员重启")
                    .icon(Icon::Shield)
                    .outline()
                    .disabled(locked)
                    .w_fill()
                    .clicked()
            {
                send(Action::Elevate);
            }
            gap(ui, 8.);
            if primary(ui, "检查并恢复网络", Some(Icon::Wrench), locked) {
                send(Action::Repair);
            }
        }
    }

    pub(super) fn settings(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let mut startup = state.settings.autostart;
        let counts = state.monthly.counts;
        let usage = if state.traffic_read_only {
            "只读".to_owned()
        } else {
            format!(
                "本月 {}",
                home::bytes(counts.up.total.saturating_add(counts.down.total))
            )
        };
        panel(ui, |ui| {
            ui.row()
                .w_fill()
                .h(48)
                .px(16)
                .items_center()
                .gap(14)
                .children(|ui| {
                    glyph(ui, Icon::Power);
                    ui.text("开机启动").font_bold().text_size(17);
                    ui.spacer();
                    if ui
                        .switch(&mut startup, "")
                        .aria_label("开机启动")
                        .min_w(46)
                        .min_h(40)
                        .disabled(state.busy || state.repair_only)
                        .changed()
                    {
                        send(Action::Save(Settings {
                            autostart: startup,
                            ..state.settings.clone()
                        }));
                    }
                });
            divider(ui);
            if entry(
                ui,
                Icon::Plug,
                "本地代理端口",
                &state.settings.proxy_port.to_string(),
            ) {
                self.navigate(Page::Port);
            }
            divider(ui);
            if entry(ui, Icon::ArrowLeftRight, "流量统计", &usage) {
                self.navigate(Page::Traffic);
            }
        });
        gap(ui, 20.);
        panel(ui, |ui| {
            if entry(
                ui,
                Icon::Refresh,
                "更新与维护",
                concat!("v", env!("CARGO_PKG_VERSION")),
            ) {
                self.navigate(Page::Network);
            }
            divider(ui);
            if entry(ui, Icon::Help, "排查问题", "") {
                self.navigate(Page::Trouble);
            }
        });
        gap(ui, 20.);
        note(ui, "关闭窗口会收进托盘。托盘不可用时会断开并退出。");
        gap(ui, 14.);
        if ui
            .button("退出 Roxi")
            .outline()
            .large()
            .w_fill()
            .icon(Icon::LogOut)
            .clicked()
        {
            send(Action::Quit);
        }
    }

    pub(super) fn network(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let available = matches!(state.app_update, AppUpdate::Available(_));
        let locked = state.busy
            || state.app_update.busy()
            || state.recovery
            || state.repair_only
            || (available && (state.updating || state.admin));
        let (button, hint) = match &state.app_update {
            AppUpdate::Idle => ("检查更新", "发现新版本时会在首页提醒".to_owned()),
            AppUpdate::Checking => ("检查中", "正在检查 Roxi 新版本".to_owned()),
            AppUpdate::Current => ("检查更新", "当前已是最新版本".to_owned()),
            AppUpdate::Failed => ("重新检查", "未能检查更新，请稍后重试".to_owned()),
            AppUpdate::Preparing => ("更新中", "完成后将自动重启 Roxi".to_owned()),
            AppUpdate::Available(_) if state.admin => {
                ("更新并重启", "请以普通权限重新打开后更新".to_owned())
            }
            AppUpdate::Available(version) => ("更新并重启", format!("发现新版本 v{version}")),
        };
        gap(ui, 4.);
        panel(ui, |ui| {
            ui.column().w_fill().p(16).gap(10).children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    glyph(ui, Icon::Archive);
                    ui.text("Roxi").text_size(20).font_bold();
                    ui.text(concat!("v", env!("CARGO_PKG_VERSION")))
                        .text_size(15)
                        .muted();
                    ui.spacer();
                    if ui
                        .button(button)
                        .icon(Icon::Refresh)
                        .loading(state.app_update.busy())
                        .disabled(locked)
                        .clicked()
                    {
                        send(match &state.app_update {
                            AppUpdate::Available(version) => Action::UpdateApp(version.clone()),
                            _ => Action::CheckApp,
                        });
                    }
                });
                ui.text(&hint).text_size(15).muted().w_fill();
            });
        });
        gap(ui, 22.);
        panel(ui, |ui| {
            let rules = if state.updating {
                "更新中"
            } else if state.pending_rules() {
                "待加载"
            } else if state.update_issue.is_some() {
                "更新失败"
            } else if state.active_rules.is_some() {
                &format!("已加载 {} 份规则", crate::engine::RULE_COUNT)
            } else {
                "未加载"
            };
            if entry(ui, Icon::Layers, "规则库", rules) {
                self.navigate(Page::Library);
            }
            divider(ui);
            if entry(ui, Icon::Folder, "配置备份与恢复", "") {
                self.navigate(Page::Backup);
            }
            divider(ui);
            if entry(ui, Icon::FileText, "诊断预览", "") {
                self.navigate(Page::Diagnostics);
            }
        });
        gap(ui, 34.);
        info(ui, Icon::ShieldCheck, "安装更新前会校验文件和签名");
    }

    pub(super) fn backup(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let locked = state.busy || state.connecting || state.app_update.busy();
        gap(ui, 8.);
        info(ui, Icon::ShieldCheck, "仅限本机原 Windows 账户恢复");
        gap(ui, 22.);
        if choice(
            ui,
            Icon::Archive,
            "备份配置",
            "保存为加密的 .roxi 文件",
            locked || state.repair_only,
            false,
        ) {
            self.notice = crate::maintenance::backup(&state.settings)
                .err()
                .map(|e| e.to_string());
        }
        gap(ui, 22.);
        if choice(
            ui,
            Icon::Folder,
            "从备份恢复",
            if state.recovery {
                "请先完成网络恢复"
            } else {
                "恢复前请先停止代理"
            },
            locked || state.connected || state.recovery,
            false,
        ) {
            self.notice = None;
            match crate::maintenance::restore(&state.settings) {
                Ok(Some(config)) => send(Action::Restore(Box::new(config))),
                Ok(None) => {}
                Err(e) => self.notice = Some(e.to_string()),
            }
        }
        gap(ui, 46.);
        info(ui, Icon::Info, "恢复不会覆盖流量统计和开机启动设置。");
    }

    pub(super) fn port_dirty(&self, saved: u16) -> bool {
        self.proxy_port_draft
            .as_ref()
            .is_some_and(|(base, text)| *base == saved && port_number(text) != Some(saved))
    }

    pub(super) fn local_proxy(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let saved = state.settings.proxy_port;
        let locked = state.connecting
            || state.busy
            || state.repair_only
            || state.recovery
            || state.app_update.busy();
        let listen = if state.connected {
            format!("127.0.0.1:{saved}")
        } else {
            "127.0.0.1".to_owned()
        };
        panel(ui, |ui| {
            ui.row()
                .w_fill()
                .h(55)
                .items_center()
                .px(14)
                .gap(12)
                .children(|ui| {
                    glyph(ui, Icon::Monitor);
                    ui.text("监听地址").font_bold().text_size(17);
                    ui.spacer();
                    ui.text(&listen).muted().tabular_nums(true);
                    if ui
                        .button("复制监听地址")
                        .icon(Icon::Copy)
                        .icon_only()
                        .ghost()
                        .tooltip("复制监听地址")
                        .clicked()
                    {
                        ui.copy_text(&listen);
                    }
                });
            divider(ui);
            ui.row()
                .w_fill()
                .h(55)
                .items_center()
                .px(14)
                .gap(12)
                .children(|ui| {
                    glyph(ui, Icon::Plug);
                    ui.text("代理协议").font_bold().text_size(17);
                    ui.spacer();
                    ui.text("HTTP / SOCKS5").muted();
                });
        });
        gap(ui, 24.);
        if state.connected || state.connecting {
            if self.port_dirty(saved) {
                note(
                    ui,
                    &format!("当前使用已保存的端口 {saved}。草稿已保留，停止后可继续修改。"),
                );
            } else {
                note(ui, "停止后可修改");
            }
            return;
        }
        ui.text("本地端口").text_size(17).muted();
        gap(ui, 8.);
        // Preserve rejected input only until a different saved port is published.
        let draft = self
            .proxy_port_draft
            .get_or_insert_with(|| (saved, saved.to_string()));
        if draft.0 != saved {
            *draft = (saved, saved.to_string());
        }
        if ui.key(saved, |ui| {
            ui.text_input(&mut draft.1)
                .aria_label("本地代理端口")
                .w_fill()
                .h(46)
                .disabled(locked)
                .changed()
        }) {
            self.notice = None;
        }
        let port = port_number(&draft.1);
        gap(ui, 10.);
        ui.text("可用范围 1–65535").muted().text_size(15);
        gap(ui, 24.);
        info(ui, Icon::Info, "修改后，请同步更新手动配置代理的程序。");
        gap(ui, 22.);
        if primary(ui, "保存端口", None, locked || port == Some(saved)) {
            if let Some(proxy_port) = port {
                send(Action::Save(Settings {
                    proxy_port,
                    ..state.settings.clone()
                }));
            } else {
                self.notice = Some("本地代理端口应为 1–65535 之间的数字".into());
            }
        }
    }
}

// An automatic retry can change connectivity while the last manual report is
// still visible. Latency alone does not invalidate a successful handshake.
fn probe_changed(state: &Snapshot, previous: NodeHealth) -> bool {
    let kind = |health| match health {
        NodeHealth::Reconnected(_) | NodeHealth::Healthy(_) => NodeHealth::Healthy(0),
        other => other,
    };
    state
        .node_health
        .is_some_and(|now| kind(now) != kind(previous))
}

fn check_heading(state: &Snapshot, report: Option<Connectivity>) -> (String, bool) {
    let name = state
        .settings
        .server
        .as_ref()
        .map(|s| s.name.as_str())
        .filter(|name| !name.is_empty() && name.chars().count() <= 9)
        .unwrap_or("服务器");
    let (label, warning) = match report {
        _ if state.settings.server.is_none() => ("尚未添加服务器", false),
        _ if state.diagnosing => ("正在检查连接", false),
        _ if !state.connected => ("代理未开启", false),
        _ if state.settings.policy == Policy::Direct => ("全部直连", false),
        None => ("尚未完成检测", false),
        Some(r) if probe_changed(state, r.health) => ("服务器状态已变化", true),
        Some(r) => match r.health {
            NodeHealth::Unavailable => ("无法读取检测结果", true),
            NodeHealth::Failed => return (format!("{name} 暂时不可用"), true),
            NodeHealth::CurrentOnly => ("新建连接认证失败", true),
            _ if r.https == [None, None] => ("代理出口请求失败", true),
            _ if r.dns.is_some_and(|dns| dns.contains(&None)) => ("内核 DNS 查询异常", true),
            _ if r.https.contains(&None) => ("部分出口请求失败", true),
            NodeHealth::Reconnected(_) => ("已自动重连", false),
            NodeHealth::Healthy(_) => ("连接检查通过", false),
        },
    };
    (label.to_owned(), warning)
}

fn result_row(ui: &mut Ui<'_>, icon: Icon, label: &str, value: &str, failed: bool) {
    let danger = ui.theme().danger;
    ui.row()
        .w_fill()
        .h(44)
        .px(14)
        .gap(10)
        .items_center()
        .children(|ui| {
            glyph(ui, icon);
            ui.text(label).font_semibold().text_size(16);
            ui.spacer();
            ui.text(value)
                .text_size(15)
                .when(failed, |text| text.text_color(danger));
        });
}
