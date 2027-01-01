use super::{connections::endpoint, *};

impl UiState {
    pub(super) fn server_list(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let settings = &state.settings;
        let count = settings.backups.len() + 1;
        let locked = state.busy || state.repair_only;
        let full = count >= Settings::MAX_SERVERS;
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.heading("服务器");
            ui.text(format!("{count} / {}", Settings::MAX_SERVERS))
                .muted()
                .text_sm();
            ui.spacer();
            if ui
                .button("导入 YAML")
                .outline()
                .disabled(locked || full)
                .clicked()
            {
                self.pick_yaml(ui);
            }
            if ui
                .button("导入链接")
                .outline()
                .disabled(locked || full)
                .clicked()
            {
                self.paste(ui);
            }
            if ui
                .button("添加服务器")
                .primary()
                .icon(Icon::Plus)
                .disabled(locked || full)
                .clicked()
            {
                self.edit_server(None);
            }
        });
        ui.card().rounded(14).p(CARD_PADDING).gap(6).children(|ui| {
            let mut auto = settings.auto_switch;
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if ui.switch(&mut auto, "自动切换")
                    .disabled(locked || settings.backups.is_empty())
                    .changed()
                {
                    send(Action::Save(Settings { auto_switch: auto, ..settings.clone() }));
                }
                if settings.backups.is_empty() {
                    ui.text("添加备用服务器后可开启").muted().text_sm();
                }
            });
            ui.text("运行中连续两次检测到当前连接和新建连接均失败时，按列表顺序验证备用服务器，切换到第一台可用的服务器。之后不会自动切回。")
                .w_fill().text_sm().muted();
        });
        for (position, server) in settings.server.iter().chain(&settings.backups).enumerate() {
            let current = position == 0;
            let label = if current {
                "当前".to_owned()
            } else {
                format!("备用 {position}")
            };
            let address = endpoint(&server.host, server.port);
            let delete_hint = if !current {
                None
            } else if !settings.backups.is_empty() {
                Some("请先切换到其他服务器")
            } else if state.connected {
                Some("请先停止代理")
            } else {
                None
            };
            ui.key((position, &address, &server.name), |ui| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(8)
                    .p(CARD_PADDING)
                    .bg_surface()
                    .bordered()
                    .rounded(12)
                    .disabled(locked)
                    .children(|ui| {
                        if current {
                            ui.badge(&label).primary();
                        } else {
                            ui.badge(&label);
                        }
                        ui.column().w_fill().gap(3).children(|ui| {
                            if !server.name.is_empty() {
                                ui.text(&server.name).w_fill().truncate().font_semibold();
                            }
                            ui.text(&address)
                                .w_fill()
                                .truncate()
                                .when(!server.name.is_empty(), |t| t.muted().text_sm())
                                .when(server.name.is_empty(), |t| t.font_medium());
                        });
                        if !current
                            && ui
                                .button("切换")
                                .small()
                                .outline()
                                .aria_label(format!("切换至{label}"))
                                .disabled(state.diagnosing)
                                .clicked()
                        {
                            let mut next = settings.clone();
                            match next.select_backup(position - 1) {
                                Ok(()) => send(Action::Save(next)),
                                Err(error) => self.notice = Some(error.to_string()),
                            }
                        }
                        if ui
                            .button("编辑")
                            .small()
                            .ghost()
                            .icon(Icon::Edit)
                            .icon_only()
                            .aria_label(format!("编辑{label}"))
                            .tooltip("编辑服务器")
                            .clicked()
                        {
                            self.edit_server(Some(server));
                        }
                        if ui
                            .button("删除")
                            .small()
                            .ghost()
                            .icon(Icon::Trash)
                            .icon_only()
                            .aria_label(format!("删除{label}"))
                            .tooltip(delete_hint.unwrap_or("删除服务器"))
                            .disabled(delete_hint.is_some())
                            .clicked()
                        {
                            self.deleting_server = Some(server.clone());
                            ui.open_dialog("delete-server");
                        }
                    });
            });
        }
    }

    pub(super) fn confirm_server_delete(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let Some(target) = &self.deleting_server else {
            return;
        };
        let address = endpoint(&target.host, target.port);
        let name = if target.name.is_empty() {
            address
        } else {
            format!("{} · {address}", target.name)
        };
        if ui
            .alert_dialog("delete-server", "删除服务器？")
            .description(format!("将从本机删除 {name} 和对应密码，保留手动规则。"))
            .cancel("取消")
            .confirm("删除")
            .danger()
            .confirmed()
        {
            let mut next = state.settings.clone();
            if state.busy || state.repair_only {
                self.notice = Some("请等当前操作完成后再删除。".into());
            } else if let Some(index) = next.backups.iter().position(|s| s == target) {
                next.backups.remove(index);
                next.auto_switch &= !next.backups.is_empty();
                send(Action::Save(next));
            } else if next.server.as_ref() == Some(target)
                && next.backups.is_empty()
                && !state.connected
            {
                next.server = None;
                send(Action::Save(next));
            } else {
                // The user may have been looking at the dialog during failover.
                self.notice = Some("服务器列表已变更，请重新选择要删除的备用服务器。".into());
            }
            self.deleting_server = None;
        } else if !ui.is_dialog_open("delete-server") {
            self.deleting_server = None;
        }
    }
}
