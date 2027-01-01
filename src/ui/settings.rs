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

enum ImportSource {
    Clipboard,
    Yaml,
}

#[derive(Default)]
pub(super) struct ServerForm {
    saved: Option<Server>,
    pending: Option<PendingServer>,
    server: Server,
    port: String,
    advanced: Option<AdvancedDraft>,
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
        self.advanced = None;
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
            self.focus = Some(Field::Obfs);
            anyhow::bail!("请填写混淆密码");
        }
        if let Err(error) = server.validate() {
            let field = Self::invalid_field(server);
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

    fn fields(&mut self, ui: &mut Ui<'_>, locked: bool, first: bool) -> Option<ImportSource> {
        let field_gap = if first { 10. } else { 16. };
        let s = &mut self.server;
        let focus = self.focus.take();
        let locate = |ui: &mut Ui<'_>, field, response| {
            if focus == Some(field) {
                ui.focus(&response);
                ui.scroll_into_view(&response);
            }
        };
        let mut import = None;
        ui.row().w_fill().items_center().children(|ui| {
            ui.text("名称").muted();
            ui.spacer();
            let menu = ui
                .button("导入配置")
                .small()
                .link()
                .icon_end(Icon::ChevronDown)
                .disabled(locked)
                .response();
            ui.dropdown_menu(&menu)
                .align(cpui::Align::End)
                .children(|ui| {
                    if ui.menu_item("粘贴链接").icon(Icon::Clipboard).clicked() {
                        import = Some(ImportSource::Clipboard);
                    }
                    if ui
                        .menu_item("导入 YAML 文件")
                        .icon(Icon::FolderOpen)
                        .clicked()
                    {
                        import = Some(ImportSource::Yaml);
                    }
                });
        });
        let name = ui
            .text_input(&mut s.name)
            .placeholder("选填")
            .max_length(80)
            .w_fill()
            .h(40)
            .aria_label("服务器名称")
            .response();
        locate(ui, Field::Name, name);
        gap(ui, field_gap);
        ui.row().w_fill().gap(14).items_start().children(|ui| {
            ui.column().w_fill().gap(6).children(|ui| {
                ui.text("服务器地址").muted();
                let input = ui
                    .text_input(&mut s.host)
                    .placeholder("域名、IPv4 或 IPv6")
                    .w_fill()
                    .h(40)
                    .aria_label("服务器地址")
                    .max_length(253)
                    .response();
                locate(ui, Field::Host, input);
            });
            ui.column().w(96).gap(6).children(|ui| {
                ui.text("端口").muted();
                let input = ui
                    .text_input(&mut self.port)
                    .placeholder("443")
                    .w_fill()
                    .h(40)
                    .aria_label("端口")
                    .response();
                locate(ui, Field::Port, input);
            });
        });
        gap(ui, field_gap);
        ui.text("认证密码").muted();
        gap(ui, 6.);
        let password = ui
            .text_input(&mut s.password)
            .password()
            .revealable()
            .w_fill()
            .h(40)
            .placeholder("服务器密码")
            .aria_label("认证密码")
            .response();
        locate(ui, Field::Password, password);
        import
    }
}

pub(super) fn verification(server: &Server) -> &'static str {
    if !server.fingerprint.trim().is_empty() {
        "固定证书指纹"
    } else if !server.ca_pem.is_empty() {
        "自定义 CA 证书"
    } else {
        "系统默认"
    }
}

// Back discards this copy. Only 确定 transfers edits to the unsaved server form.
struct AdvancedDraft {
    server: Server,
    certificates: bool,
}

impl AdvancedDraft {
    fn fields(&mut self, ui: &mut Ui<'_>, focus: Option<Field>) {
        let s = &mut self.server;
        let locate = |ui: &mut Ui<'_>, field, response| {
            if focus == Some(field) {
                ui.focus(&response);
                ui.scroll_into_view(&response);
            }
        };
        ui.text("TLS 服务器名称 (SNI)").muted();
        gap(ui, 6.);
        let sni = ui
            .text_input(&mut s.sni)
            .placeholder("默认使用服务器地址")
            .w_fill()
            .h(40)
            .aria_label("SNI")
            .response();
        locate(ui, Field::Sni, sni);
        gap(ui, 16.);
        panel(ui, |ui| {
            if entry(ui, Icon::ShieldCheck, "证书验证", verification(s)) {
                self.certificates = !self.certificates;
            }
            if self.certificates {
                divider(ui);
                ui.column().w_fill().p(12).gap(8).children(|ui| {
                    ui.text("证书 SHA-256 指纹（可选）").font_medium();
                    let pin = ui
                        .text_input(&mut s.fingerprint)
                        .placeholder("64 位十六进制，支持冒号分隔")
                        .w_fill()
                        .aria_label("证书指纹")
                        .response();
                    locate(ui, Field::Fingerprint, pin);
                    if !s.fingerprint.trim().is_empty() {
                        note(ui, "固定指纹优先于 CA。请与服务器端核对，换证后需更新。");
                    }
                    if !s.ca_pem.is_empty() {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text("已导入 CA 证书，仅本客户端生效。")
                                .text_sm()
                                .w_fill();
                            if ui.button("清除").small().outline().clicked() {
                                s.ca_pem.clear();
                            }
                        });
                    }
                });
            }
        });
        gap(ui, 16.);
        ui.row().w_fill().items_center().children(|ui| {
            ui.text("混淆密码").muted();
            ui.spacer();
            let mut enabled = !s.obfs.is_empty();
            if ui
                .switch(&mut enabled, "Salamander")
                .aria_label("Salamander 混淆")
                .changed()
            {
                if enabled {
                    s.obfs = "salamander".into();
                } else {
                    s.obfs.clear();
                    s.obfs_password.clear();
                }
            }
        });
        gap(ui, 5.);
        let input = ui
            .text_input(&mut s.obfs_password)
            .password()
            .revealable()
            .w_fill()
            .h(40)
            .placeholder("可选")
            .aria_label("混淆密码")
            .response();
        if !s.obfs_password.is_empty() {
            s.obfs = "salamander".into();
        }
        locate(ui, Field::Obfs, input);
        gap(ui, 16.);
        ui.row().w_fill().gap(14).children(|ui| {
            for (field, caption, label, value) in [
                (Field::Up, "上传带宽 (Mbps)", "上行带宽", &mut s.up),
                (Field::Down, "下载带宽 (Mbps)", "下行带宽", &mut s.down),
            ] {
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(caption).muted();
                    let input = ui
                        .text_input(value)
                        .w_fill()
                        .h(40)
                        .placeholder("自动")
                        .aria_label(label)
                        .response();
                    locate(ui, field, input);
                });
            }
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
        if self.page != Page::Advanced
            && let Some(form) = self.editor.as_mut()
        {
            form.advanced = None;
        }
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
        let Some(form) = self.editor.as_mut() else {
            self.server_list(ui, state, send);
            return;
        };
        let locked = state.busy || state.repair_only;
        let first = state.settings.server.is_none();
        let mut advanced = false;
        let import = ui.column().w_fill().gap(0).disabled(locked).children(|ui| {
            let import = form.fields(ui, locked, first);
            gap(ui, if first { 12. } else { 18. });
            advanced = panel(ui, |ui| entry(ui, Icon::ShieldCheck, "高级参数", ""));
            import
        });
        if !locked {
            match import {
                Some(ImportSource::Yaml) => self.pick_yaml(ui),
                Some(ImportSource::Clipboard) => self.paste(ui),
                None if advanced => self.navigate(Page::Advanced),
                None => {}
            }
        }
        if first {
            gap(ui, 8.);
            startup_summary(ui, &state.settings);
            gap(ui, 8.);
        } else {
            gap(ui, 14.);
        }
        self.server_actions(ui, state, send);
    }

    fn server_actions(&mut self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        let first = state.settings.server.is_none();
        let quick = first && !state.connected && !state.recovery;
        ui.row()
            .w_fill()
            .items_center()
            .gap(10)
            .disabled(state.busy || state.repair_only)
            .children(|ui| {
                let original = self.editor.as_ref().and_then(|form| form.original());
                if let Some(server) = original {
                    let reason = servers::delete_hint(state, server);
                    let theme = ui.theme();
                    if ui.with_theme(theme.with_accent(theme.danger), |ui| {
                        ui.button("删除服务器")
                            .link()
                            .disabled(reason.is_some())
                            .tooltip(reason.unwrap_or("删除服务器"))
                            .clicked()
                    }) {
                        self.deleting_server = Some(server.clone());
                        ui.open_dialog("delete-server");
                    }
                }
                ui.spacer();
                if ui.button("取消").w(80).clicked() {
                    self.editor_epoch = self.editor_epoch.wrapping_add(1);
                    self.notice = None;
                    self.exit_editor(state);
                    return;
                }
                let caption = if first {
                    "仅保存"
                } else if original.is_none() {
                    "保存为备用"
                } else if original == state.settings.server.as_ref() {
                    "保存并应用"
                } else {
                    "保存修改"
                };
                let save = ui
                    .button(caption)
                    .w(if quick { 92. } else { 126. })
                    .when(quick, |b| b.outline())
                    .when(!quick, |b| b.primary())
                    .clicked();
                let start = quick && ui.button("保存并启动").w(142).primary().clicked();
                if save || start {
                    self.submit_server(state, start, send);
                }
            });
    }

    pub(super) fn advanced(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        _send: &mut dyn FnMut(Action),
    ) {
        let Some(form) = self.editor.as_mut() else {
            self.back();
            return;
        };
        let focus = form.focus.take();
        let draft = form.advanced.get_or_insert_with(|| AdvancedDraft {
            server: form.server.clone(),
            certificates: false,
        });
        if focus == Some(Field::Fingerprint) {
            draft.certificates = true;
        }
        let locked = state.busy || state.repair_only;
        ui.column()
            .w_fill()
            .gap(0)
            .disabled(locked)
            .children(|ui| draft.fields(ui, focus));
        gap(ui, 22.);
        if primary(ui, "确定", None, locked) {
            // The basic form need not be complete yet. Validate just the advanced fields
            // through the model, including units, CA parsing and fingerprint normalization.
            let check = Server {
                name: String::new(),
                host: "localhost".into(),
                password: "x".into(),
                port: 443,
                ..draft.server.clone()
            };
            if let Err(error) = check.validate() {
                form.focus = Some(ServerForm::invalid_field(check));
                self.notice = Some(error.to_string());
                return;
            }
            form.server = draft.server.clone();
            form.advanced = None;
            self.back();
        }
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
                Err(e) => {
                    if matches!(
                        form.focus,
                        Some(
                            Field::Sni | Field::Fingerprint | Field::Obfs | Field::Up | Field::Down
                        )
                    ) {
                        self.navigate(Page::Advanced);
                    }
                    self.notice = Some(e.to_string());
                }
            }
        }
    }
}
