use super::*;

impl UiState {
    pub(super) fn begin_import(&mut self, server: Server) {
        self.preview = Some(server);
        self.navigate(Page::Import);
    }

    pub(super) fn paste(&mut self, ui: &mut Ui<'_>) {
        let Some(text) = ui.clipboard_text() else {
            self.notice = Some("剪贴板中没有文本，请先复制 Hysteria 2 分享链接。".into());
            return;
        };
        // Never put the raw link or its credentials into a label or the undo history.
        match parse_link(text.trim()) {
            Ok(server) => self.begin_import(server),
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    pub(super) fn pick_yaml(&mut self, _ui: &mut Ui<'_>) {
        match crate::import::pick_yaml() {
            Ok(Some(server)) => self.begin_import(server),
            Ok(None) => {}
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    pub(super) fn import_preview(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let Some(server) = &self.preview else {
            self.back();
            return;
        };
        let first = state.settings.server.is_none();
        let dirty = self.editor.as_ref().is_some_and(|form| form.dirty());
        let original = self.editor.as_ref().and_then(|form| form.original());
        let locked = state.busy || state.repair_only;
        let quick = first && !dirty && original.is_none() && !state.recovery && !state.connected;
        let mut fill = false;
        let mut save = false;
        let mut start = false;
        ui.row().w_fill().items_center().gap(10).children(|ui| {
            let theme = ui.theme();
            ui.row()
                .w(22)
                .h(22)
                .rounded(11)
                .bg(theme.accent)
                .items_center()
                .justify_center()
                .children(|ui| {
                    ui.icon(Icon::Check)
                        .size(16)
                        .text_color(theme.accent_foreground);
                });
            ui.text("已读取配置，请核对服务器信息").muted().w_fill();
        });
        gap(ui, 20.);
        panel(ui, |ui| {
            ui.row()
                .w_fill()
                .min_h(45)
                .px(14)
                .gap(11)
                .items_center()
                .children(|ui| {
                    glyph(ui, Icon::Server);
                    ui.text("名称").font_bold().text_size(17);
                    let name = if server.name.is_empty() {
                        "未命名"
                    } else {
                        server.name.as_str()
                    };
                    review_value(ui, name);
                    if !dirty && original.is_none() {
                        fill = ui
                            .button("填入表单")
                            .tooltip("编辑导入的配置")
                            .ghost()
                            .small()
                            .icon(Icon::Edit)
                            .icon_only()
                            .disabled(locked)
                            .clicked();
                    }
                });
            detail(ui, Icon::Globe, "服务器地址", &server.host);
            detail(ui, Icon::GitBranch, "端口", &server.port.to_string());
            detail(
                ui,
                Icon::ShieldCheck,
                "证书验证",
                super::settings::verification(server),
            );
            if !server.sni.is_empty() && !server.sni.eq_ignore_ascii_case(&server.host) {
                detail(ui, Icon::Shield, "SNI", &server.sni);
            }
            if !server.obfs.is_empty() {
                detail(ui, Icon::Lock, "混淆", &server.obfs);
            }
        });
        let fingerprint = server.fingerprint.trim().replace(':', "");
        if !fingerprint.is_empty() {
            gap(ui, 10.);
            ui.row().w_fill().items_center().children(|ui| {
                ui.text("请与服务器核对 SHA-256 指纹").text_sm().w_fill();
                if ui.button("复制指纹").small().outline().clicked() {
                    ui.copy_text(&fingerprint);
                }
            });
            ui.text(&fingerprint).mono().text_sm().w_fill().selectable();
        } else if !server.ca_pem.is_empty() {
            gap(ui, 10.);
            ui.alert("将使用导入的 CA 证书，请确认来源可信。").warning();
        }
        gap(ui, 22.);
        if first {
            startup_summary(ui, &state.settings);
        } else {
            note(
                ui,
                match original {
                    None => "保存为备用服务器，当前连接不变。",
                    Some(s) if Some(s) == state.settings.server.as_ref() => {
                        "保存后将更新当前服务器。"
                    }
                    Some(_) => "保存后将更新正在编辑的备用服务器。",
                },
            );
        }
        if dirty {
            gap(ui, 8.);
            note(ui, "填入后会覆盖表单中尚未保存的修改。");
        }
        gap(ui, 30.);
        if dirty || original.is_some() {
            fill = primary(ui, "填入表单", Some(Icon::Edit), locked);
        } else if quick {
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                save = ui
                    .button("仅保存")
                    .outline()
                    .large()
                    .w(142)
                    .disabled(locked)
                    .clicked();
                start = primary(ui, "保存并启动", None, locked);
            });
        } else {
            save = primary(
                ui,
                if first {
                    "仅保存"
                } else {
                    "保存为备用"
                },
                None,
                locked,
            );
        }

        if (fill || save || start)
            && let Some(server) = self.preview.take()
        {
            self.back();
            if self.page != Page::Server {
                self.navigate(Page::Server);
            }
            if self.editor.is_none() {
                self.edit_server(None);
            }
            if let Some(form) = &mut self.editor {
                form.populate(server);
                self.editor_epoch = self.editor_epoch.wrapping_add(1);
            }
            if save || start {
                self.submit_server(state, start, send);
            }
        }
    }
}

fn detail(ui: &mut Ui<'_>, icon: Icon, title: &str, value: &str) {
    divider(ui);
    ui.row()
        .w_fill()
        .min_h(45)
        .px(14)
        .py(6)
        .gap(11)
        .items_center()
        .children(|ui| {
            glyph(ui, icon);
            ui.text(title).text_size(17).font_bold();
            review_value(ui, value);
        });
}

fn review_value(ui: &mut Ui<'_>, value: &str) {
    // CPUI's growing row items keep at least the longest unbroken word.
    // Reserve a fraction instead so even a 253-byte hostname wraps in full.
    ui.spacer();
    ui.text(value)
        .w(cpui::Sizing::Percent(0.55))
        .text_align(cpui::Align::End)
        .muted()
        .when(value.len() > 48, |t| t.text_sm());
}
