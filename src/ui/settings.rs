use super::*;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Name,
    Host,
    Port,
    Password,
    Sni,
    Fingerprint,
    Obfs,
    Up,
    Down,
}

#[derive(Default)]
pub(super) struct ServerForm {
    saved: Option<Server>,
    pending: Option<PendingServer>,
    server: Server,
    port: String,
    advanced: bool,
    focus: Option<Field>,
}

struct PendingServer {
    target: Server,
    input: Server,
    port: String,
}

impl ServerForm {
    pub(super) fn original(&self) -> Option<&Server> {
        self.saved.as_ref()
    }

    pub(super) fn dirty(&self) -> bool {
        let empty = Server::default();
        let saved = self.saved.as_ref().unwrap_or(&empty);
        &self.server != saved || self.port != saved.port.to_string()
    }

    pub(super) fn populate(&mut self, server: Server) {
        self.focus = None;
        self.port = server.port.to_string();
        self.advanced = !server.sni.is_empty()
            || !server.obfs.is_empty()
            || !server.ca_pem.is_empty()
            || !server.fingerprint.is_empty()
            || !server.up.is_empty()
            || !server.down.is_empty();
        self.server = server;
    }

    fn collect(&mut self, current: &Settings) -> Result<Settings> {
        let mut server = self.server.clone();
        self.focus = Some(Field::Host);
        ensure!(!server.host.trim().is_empty(), "请填写服务器地址");
        self.focus = Some(Field::Port);
        server.port = self
            .port
            .trim()
            .parse()
            .context("端口应为 1–65535 之间的数字")?;
        ensure!(server.port > 0, "端口应为 1–65535 之间的数字");
        self.focus = Some(Field::Password);
        ensure!(!server.password.is_empty(), "请填写认证密码");
        if !server.obfs.is_empty() && server.obfs_password.is_empty() {
            self.advanced = true;
            self.focus = Some(Field::Obfs);
            anyhow::bail!("请填写混淆密码");
        }
        if let Err(error) = server.validate() {
            let field = Self::invalid_field(server);
            self.advanced |= matches!(
                field,
                Field::Sni | Field::Fingerprint | Field::Obfs | Field::Up | Field::Down
            );
            self.focus = Some(field);
            return Err(error);
        }
        self.focus = None;
        // A failover can exchange the current server and a backup while an
        // editor is open. Always edit the original profile, never its slot.
        let mut next = current.clone();
        let backup = match &self.saved {
            Some(original) if current.server.as_ref() != Some(original) => {
                let index = next
                    .backups
                    .iter()
                    .position(|s| s == original)
                    .context("原服务器已变更，请取消后重新编辑")?;
                next.backups[index] = server;
                Some(index)
            }
            None if current.server.is_some() => {
                next.backups.push(server);
                Some(next.backups.len() - 1)
            }
            _ => {
                next.server = Some(server);
                None
            }
        };
        let next = next.normalized()?;
        let target = match backup {
            Some(i) => &next.backups[i],
            None => next.server.as_ref().context("未找到当前服务器")?,
        };
        self.pending = Some(PendingServer {
            target: target.clone(),
            input: self.server.clone(),
            port: self.port.clone(),
        });
        Ok(next)
    }

    // Only on failure, remove fields from a disposable copy in reverse form
    // order. This locates the first bad input using the model's own checks.
    fn invalid_field(mut server: Server) -> Field {
        for field in [
            Field::Down,
            Field::Up,
            Field::Obfs,
            Field::Fingerprint,
            Field::Sni,
            Field::Password,
            Field::Host,
        ] {
            match field {
                Field::Down => server.down.clear(),
                Field::Up => server.up.clear(),
                Field::Obfs => {
                    server.obfs.clear();
                    server.obfs_password.clear();
                }
                Field::Fingerprint => server.fingerprint.clear(),
                Field::Sni => server.sni.clear(),
                Field::Password => server.password = "x".into(),
                Field::Host => server.host = "localhost".into(),
                _ => unreachable!(),
            }
            if server.validate().is_ok() {
                return field;
            }
        }
        Field::Name
    }

    fn fields(&mut self, ui: &mut Ui<'_>) {
        let s = &mut self.server;
        let focus = self.focus.take();
        let locate = |ui: &mut Ui<'_>, field, response| {
            if focus == Some(field) {
                ui.focus(&response);
                ui.scroll_into_view(&response);
            }
        };
        ui.text("名称（可选）").font_medium();
        let name = ui
            .text_input(&mut s.name)
            .placeholder("例如  家用服务器")
            .max_length(80)
            .aria_label("服务器名称")
            .response();
        locate(ui, Field::Name, name);
        ui.row().w_fill().gap(12).items_start().children(|ui| {
            ui.column().w_fill().gap(8).children(|ui| {
                ui.text("服务器地址").font_medium();
                let input = ui
                    .text_input(&mut s.host)
                    .placeholder("域名、IPv4 或 IPv6")
                    .w_fill()
                    .aria_label("服务器地址")
                    .max_length(253)
                    .response();
                locate(ui, Field::Host, input);
            });
            ui.column().w(98).gap(8).children(|ui| {
                ui.text("端口").font_medium();
                let input = ui
                    .text_input(&mut self.port)
                    .placeholder("443")
                    .w_fill()
                    .aria_label("端口")
                    .response();
                locate(ui, Field::Port, input);
            });
        });
        ui.text("认证密码").font_medium();
        let password = ui
            .text_input(&mut s.password)
            .password()
            .revealable()
            .placeholder("服务器密码")
            .icon(Icon::Lock)
            .aria_label("认证密码")
            .response();
        locate(ui, Field::Password, password);
        ui.collapsible("高级参数")
            .open(&mut self.advanced)
            .children(|ui| {
                ui.column().w_fill().gap(10).children(|ui| {
                    ui.text("TLS 服务器名称（SNI）").font_medium();
                    let sni = ui
                        .text_input(&mut s.sni)
                        .placeholder("默认使用服务器地址")
                        .aria_label("SNI")
                        .response();
                    locate(ui, Field::Sni, sni);
                    ui.text("证书 SHA-256 指纹（可选）").font_medium();
                    let fingerprint = ui
                        .text_input(&mut s.fingerprint)
                        .placeholder("从服务器端核对后填写，支持冒号分隔")
                        .aria_label("证书指纹")
                        .response();
                    locate(ui, Field::Fingerprint, fingerprint);
                    if !s.fingerprint.trim().is_empty() {
                        ui.text("固定指纹优先于 CA。仅填写从可信来源核对的值，换证后需更新。")
                            .muted()
                            .text_sm()
                            .w_fill();
                    }
                    if !s.ca_pem.is_empty() {
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
                            ui.icon(Icon::ShieldCheck);
                            ui.text("使用导入的 CA 证书，仅本客户端生效。").w_fill();
                            if ui.button("清除").small().outline().clicked() {
                                s.ca_pem.clear();
                            }
                        });
                    }
                    let mut obfs = !s.obfs.is_empty();
                    if ui.switch(&mut obfs, "Salamander 混淆").changed() {
                        if obfs {
                            s.obfs = "salamander".into();
                        } else {
                            s.obfs.clear();
                            s.obfs_password.clear();
                        }
                    }
                    if obfs {
                        let input = ui
                            .text_input(&mut s.obfs_password)
                            .password()
                            .revealable()
                            .placeholder("混淆密码")
                            .aria_label("混淆密码")
                            .response();
                        locate(ui, Field::Obfs, input);
                    }
                    ui.text("带宽（可选，留空使用自动设置）").font_medium();
                    ui.row().w_fill().gap(10).children(|ui| {
                        let up = ui
                            .text_input(&mut s.up)
                            .w_fill()
                            .placeholder("上行，例如 20 Mbps")
                            .aria_label("上行带宽")
                            .response();
                        locate(ui, Field::Up, up);
                        let down = ui
                            .text_input(&mut s.down)
                            .w_fill()
                            .placeholder("下行，例如 100 Mbps")
                            .aria_label("下行带宽")
                            .response();
                        locate(ui, Field::Down, down);
                    });
                });
            });
    }
}

impl UiState {
    pub(super) fn edit_server(&mut self, original: Option<&Server>) {
        let mut form = ServerForm {
            saved: original.cloned(),
            ..Default::default()
        };
        form.populate(original.cloned().unwrap_or_default());
        self.editor = Some(form);
        self.editor_epoch = self.editor_epoch.wrapping_add(1);
        self.notice = None;
    }

    // Only a matching committed profile can acknowledge an edit. A switch
    // alone must not dismiss the editor or overwrite credentials in progress.
    pub(super) fn finish_server_save(&mut self, state: &Snapshot) {
        let Some(form) = self.editor.as_mut() else {
            return;
        };
        let Some(pending) = &form.pending else { return };
        if state.busy
            || (state.settings.server.as_ref() != Some(&pending.target)
                && !state.settings.backups.contains(&pending.target))
        {
            return;
        }
        // SaveAndConnect may commit before startup fails. Retrying from the
        // same editor should correct that profile, not add a duplicate.
        if state.error || form.server != pending.input || form.port != pending.port {
            form.saved = Some(pending.target.clone());
            form.pending = None;
            return;
        }
        let first = form.saved.is_none() && state.settings.backups.is_empty();
        self.editor = None;
        self.editor_epoch = self.editor_epoch.wrapping_add(1);
        if first && self.page == Page::Server {
            self.navigate(Page::Home);
        }
    }

    pub(super) fn sync_form(&mut self, state: &Snapshot) {
        if self.page == Page::Server && self.editor.is_none() && state.settings.server.is_none() {
            self.edit_server(None);
        }
    }

    pub(super) fn server(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let Some(form) = self.editor.as_ref() else {
            self.server_list(ui, state, send);
            return;
        };
        let heading = match form.original() {
            None if state.settings.server.is_none() => "Hysteria 2 服务器",
            None => "添加备用服务器",
            Some(s) if Some(s) == state.settings.server.as_ref() => "编辑当前服务器",
            Some(_) => "编辑备用服务器",
        };
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.heading(heading);
            ui.spacer();
            if ui
                .button("导入 YAML")
                .icon(Icon::FolderOpen)
                .outline()
                .disabled(state.busy)
                .clicked()
            {
                self.pick_yaml(ui);
            }
            if ui
                .button("从剪贴板导入")
                .icon(Icon::Clipboard)
                .outline()
                .disabled(state.busy)
                .clicked()
            {
                self.paste(ui);
            }
        });
        let Some(form) = self.editor.as_mut() else {
            return;
        };
        ui.card()
            .rounded(14)
            .p(CARD_PADDING)
            .gap(10)
            .disabled(state.busy)
            .children(|ui| {
                form.fields(ui);
            });
    }

    pub(super) fn server_actions(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let first = state.settings.server.is_none();
        let quick = first && !state.connected && !state.recovery;
        ui.separator();
        ui.row()
            .w_fill()
            .px(PAGE_X)
            .py(PAGE_Y)
            .gap(8)
            .items_center()
            .disabled(state.busy)
            .children(|ui| {
                ui.spacer();
                if ui.button("取消").ghost().clicked() {
                    self.editor = None;
                    self.editor_epoch = self.editor_epoch.wrapping_add(1);
                    self.notice = None;
                    if first {
                        self.navigate(Page::Home);
                    }
                    return;
                }
                let save = ui
                    .button(if first {
                        "仅保存"
                    } else if self
                        .editor
                        .as_ref()
                        .is_some_and(|form| form.original().is_none())
                    {
                        "保存为备用"
                    } else {
                        "保存服务器"
                    })
                    .when(quick, |b| b.outline())
                    .when(!quick, |b| b.primary().icon(Icon::Check))
                    .clicked();
                let start = quick && ui.button("保存并启动").primary().clicked();
                if save || start {
                    self.submit_server(state, start, send);
                }
            });
    }

    pub(super) fn submit_server(
        &mut self,
        state: &Snapshot,
        start: bool,
        send: &mut dyn FnMut(Action),
    ) {
        if let Some(form) = &mut self.editor {
            match form.collect(&state.settings) {
                Ok(next) if start => send(Action::SaveAndConnect(next)),
                Ok(next) => send(Action::Save(next)),
                Err(e) => self.notice = Some(e.to_string()),
            }
        }
    }

    fn local_proxy(&mut self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        let saved = state.settings.proxy_port;
        let locked = state.busy || state.connecting || state.recovery || state.app_update.busy();
        ui.card().rounded(14).p(CARD_PADDING).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.column().gap(2).children(|ui| {
                    ui.heading("本地代理");
                    ui.text("HTTP / SOCKS5").text_sm().muted();
                });
                ui.spacer();
                if state.connected {
                    self.proxy_port_draft = None;
                    ui.text(format!("127.0.0.1:{saved}")).font_medium();
                    ui.text("停止后可修改").text_sm().muted();
                    return;
                }
                // Keep failed edits until the controller publishes a different port.
                let draft = self
                    .proxy_port_draft
                    .get_or_insert_with(|| (saved, saved.to_string()));
                if draft.0 != saved {
                    *draft = (saved, saved.to_string());
                }
                ui.text("127.0.0.1:");
                let changed = ui.key(saved, |ui| {
                    ui.text_input(&mut draft.1)
                        .aria_label("本地代理端口")
                        .w(78)
                        .disabled(locked)
                        .changed()
                });
                if changed {
                    self.notice = None;
                }
                let input = draft.1.trim();
                let port = input
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p != 0 && input.bytes().all(|b| b.is_ascii_digit()));
                if ui
                    .button("保存端口")
                    .outline()
                    .disabled(locked || port == Some(saved))
                    .clicked()
                {
                    if let Some(proxy_port) = port {
                        send(Action::Save(Settings {
                            proxy_port,
                            ..state.settings.clone()
                        }));
                    } else {
                        self.notice = Some("本地代理端口应为 1–65535 之间的数字".into());
                    }
                }
            });
        });
    }

    pub(super) fn network(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        if let Some(report) = self.diagnostics.as_ref() {
            let mut close = false;
            ui.card().rounded(14).p(CARD_PADDING).gap(8).children(|ui| {
                ui.row().items_center().w_fill().gap(8).children(|ui| {
                    close = ui.button("返回").icon(Icon::ArrowLeft).ghost().clicked();
                    ui.heading("诊断预览");
                    ui.spacer();
                    if ui.button("导出").primary().clicked() {
                        self.notice = crate::maintenance::export_diagnostics(report)
                            .err()
                            .map(|e| e.to_string());
                    }
                });
                for line in report.lines().filter(|s| !s.is_empty()) {
                    ui.text(line).text_sm().w_fill();
                }
            });
            if close {
                self.diagnostics = None;
            }
            return;
        }
        let pending = state.pending_rules();
        let danger = ui.theme().danger;
        ui.card().rounded(14).p(CARD_PADDING).gap(8).children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                ui.heading("分流数据");
                ui.spacer();
                if ui
                    .button(if pending {
                        "重新加载"
                    } else if state.update_issue.is_some() {
                        "重试更新"
                    } else {
                        "立即更新"
                    })
                    .outline()
                    .icon(Icon::Refresh)
                    .loading(state.updating)
                    .disabled(
                        state.busy
                            || state.updating
                            || state.repair_only
                            || state.app_update == AppUpdate::Preparing,
                    )
                    .clicked()
                {
                    send(Action::Update);
                }
            });
            if let Some(active) = &state.active_rules {
                ui.text(format!("生效版本  {active}")).w_fill();
            } else {
                ui.text(format!("本地版本  {}", state.rules_version))
                    .w_fill();
            }
            if pending {
                ui.text(format!("待加载  {}", state.rules_version))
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
        if !state.repair_only {
            self.local_proxy(ui, state, send);
        }
        ui.card().rounded(14).p(CARD_PADDING).gap(8).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.heading(concat!("Roxi v", env!("CARGO_PKG_VERSION")));
                ui.spacer();
                let label = match &state.app_update {
                    AppUpdate::Idle => "检查新版",
                    AppUpdate::Current => "暂无新版",
                    AppUpdate::Failed => "重新检查",
                    AppUpdate::Checking => "检查中",
                    AppUpdate::Preparing => "更新中",
                    AppUpdate::Available(version) => {
                        ui.text(format!("v{version}")).text_sm().muted();
                        "更新并重启"
                    }
                };
                if ui
                    .button(label)
                    .outline()
                    .loading(state.app_update.busy())
                    .disabled(
                        state.busy
                            || state.app_update.busy()
                            || (state.updating
                                && matches!(state.app_update, AppUpdate::Available(_)))
                            || state.recovery
                            || state.repair_only,
                    )
                    .clicked()
                {
                    send(match &state.app_update {
                        AppUpdate::Available(version) => Action::UpdateApp(version.clone()),
                        _ => Action::CheckApp,
                    })
                }
            });
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                let locked = state.busy || state.app_update.busy();
                if ui
                    .button("备份配置")
                    .outline()
                    .disabled(locked || state.repair_only)
                    .clicked()
                {
                    self.notice = crate::maintenance::backup(&state.settings)
                        .err()
                        .map(|e| e.to_string());
                }
                if ui
                    .button("恢复配置")
                    .outline()
                    .disabled(locked || state.connected || state.recovery)
                    .clicked()
                {
                    self.notice = None;
                    match crate::maintenance::restore(&state.settings) {
                        Ok(Some(config)) => send(Action::Restore(Box::new(config))),
                        Ok(None) => {}
                        Err(e) => self.notice = Some(e.to_string()),
                    }
                }
                ui.spacer();
                if ui.button("诊断").ghost().clicked() {
                    self.diagnostics = Some(crate::maintenance::diagnostics(state));
                    self.notice = None;
                }
            });
        });
        if state.connected && state.settings.policy != Policy::Direct {
            ui.card().rounded(14).p(CARD_PADDING).gap(8).children(|ui| {
                ui.row().items_center().w_fill().gap(8).children(|ui| {
                    ui.heading("网络检测");
                    ui.spacer();
                    if ui
                        .button(if state.diagnosing {
                            "检测中…"
                        } else {
                            "开始检测"
                        })
                        .outline()
                        .disabled(state.diagnosing || state.busy)
                        .clicked()
                    {
                        send(Action::Diagnose);
                    }
                });
                ui.text("分别检查当前连接和新建连接，再通过 HY2 访问 Google 和 Cloudflare。虚拟网卡模式同时检查内核 DNS。")
                    .w_fill()
                    .text_sm()
                    .muted();
                if let Some(report) = &state.connectivity {
                    ui.text("上次检测结果").text_sm().muted();
                    for line in report.summary().lines() {
                        ui.text(line).text_sm().w_fill();
                    }
                }
            });
        }
        ui.row().w_fill().items_center().gap(10).children(|ui| {
            if state.recovery
                && ui
                    .button("修复网络")
                    .outline()
                    .icon(Icon::Wrench)
                    .disabled(state.connected || state.busy)
                    .clicked()
            {
                send(Action::Repair);
            }
            ui.spacer();
            if ui.button("退出 Roxi").ghost().icon(Icon::LogOut).clicked() {
                send(Action::Quit);
            }
        });
    }
}
