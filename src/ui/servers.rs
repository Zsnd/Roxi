use super::{connections::endpoint, *};

fn label(server: &Server) -> String {
    let address = endpoint(&server.host, server.port);
    if server.name.is_empty() || server.name == server.host {
        address
    } else {
        format!("{} · {address}", server.name)
    }
}

pub(super) fn delete_hint(state: &Snapshot, server: &Server) -> Option<&'static str> {
    if state.settings.server.as_ref() != Some(server) {
        None
    } else if !state.settings.backups.is_empty() {
        Some("请先切换到其他服务器")
    } else if state.connected {
        Some("请先停止代理")
    } else {
        None
    }
}

impl UiState {
    pub(super) fn server_list(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let settings = &state.settings;
        let locked = state.busy || state.repair_only;
        let full = settings.backups.len() + 1 >= Settings::MAX_SERVERS;
        panel(ui, |ui| {
            for (index, server) in settings.server.iter().chain(&settings.backups).enumerate() {
                let current = index == 0;
                if !current {
                    divider(ui);
                }
                let address = endpoint(&server.host, server.port);
                ui.key((index, &address, &server.name), |ui| {
                    ui.row()
                        .w_fill()
                        .px(14)
                        .h(66)
                        .gap(10)
                        .items_center()
                        .disabled(locked)
                        .children(|ui| {
                            glyph(ui, Icon::Server);
                            ui.column().w_fill().gap(3).children(|ui| {
                                let title = if server.name.is_empty() {
                                    &server.host
                                } else {
                                    &server.name
                                };
                                ui.text(title).w_fill().truncate().text_size(17).font_bold();
                                if server.name.is_empty() || server.name == server.host {
                                    ui.text(format!("端口 {}", server.port))
                                        .text_size(14)
                                        .muted();
                                } else {
                                    let subtitle = if server.port == 443 {
                                        &server.host
                                    } else {
                                        &address
                                    };
                                    ui.text(subtitle).w_fill().truncate().text_size(14).muted();
                                }
                            });
                            if current {
                                let tone = ui.theme().secondary_foreground;
                                let bg = ui.theme().secondary;
                                ui.row().rounded(8).px(12).py(4).bg(bg).children(|ui| {
                                    ui.text("当前").text_size(14).font_bold().text_color(tone);
                                });
                                if ui
                                    .button("编辑当前")
                                    .ghost()
                                    .icon(Icon::Edit)
                                    .icon_only()
                                    .tooltip("编辑当前服务器")
                                    .clicked()
                                {
                                    self.edit_server(Some(server));
                                }
                                return;
                            }
                            if ui
                                .button("切换")
                                .link()
                                .aria_label(format!("切换至备用 {index}"))
                                .disabled(state.diagnosing)
                                .clicked()
                                && let Some(old) = settings.server.as_ref()
                            {
                                self.switching_server = Some((old.clone(), server.clone()));
                                ui.open_dialog("switch-server");
                            }
                            let more = ui
                                .button(format!("管理备用 {index}"))
                                .ghost()
                                .icon(Icon::More)
                                .icon_only()
                                .tooltip("管理备用服务器")
                                .response();
                            ui.dropdown_menu(&more)
                                .align(cpui::Align::End)
                                .children(|ui| {
                                    if ui.menu_item("编辑").icon(Icon::Edit).clicked() {
                                        self.edit_server(Some(server));
                                    }
                                    if ui.menu_item("删除").icon(Icon::Trash).danger().clicked() {
                                        self.deleting_server = Some(server.clone());
                                        ui.open_dialog("delete-server");
                                    }
                                });
                        });
                });
            }
        });
        gap(ui, 18.);
        panel(ui, |ui| {
            let mut auto = settings.auto_switch;
            ui.row()
                .w_fill()
                .px(15)
                .py(10)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text("自动切换").font_bold().text_size(17);
                        let hint = if settings.backups.is_empty() {
                            "添加备用服务器后可开启"
                        } else if settings.policy == Policy::Direct {
                            "全部直连时暂停自动切换"
                        } else {
                            "当前服务器不可用时尝试备用服务器"
                        };
                        ui.text(hint).text_size(14).muted().w_fill();
                    });
                    if ui
                        .switch(&mut auto, "")
                        .aria_label("自动切换")
                        .tooltip(
                            "连续两轮确认当前服务器不可用后，按顺序验证备用服务器。不会自动切回。",
                        )
                        .disabled(locked || settings.backups.is_empty())
                        .changed()
                    {
                        send(Action::Save(Settings {
                            auto_switch: auto,
                            ..settings.clone()
                        }));
                    }
                });
        });
        gap(ui, 30.);
        if full {
            note(ui, "已达到服务器数量上限，删除后可继续添加。");
        }
        if primary(ui, "添加服务器", Some(Icon::Plus), locked || full) {
            self.edit_server(None);
        }
    }

    fn confirm_server_switch(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        let Some((original, target)) = self.switching_server.as_ref() else {
            return;
        };
        let mut accept = false;
        ui.dialog("switch-server")
            .title("切换服务器？")
            .children(|ui| {
                ui.column().w_fill().gap(12).children(|ui| {
                    let title = |server: &Server| {
                        if server.name.is_empty() || original.name == target.name {
                            endpoint(&server.host, server.port)
                        } else {
                            server.name.clone()
                        }
                    };
                    ui.text(format!("{} → {}", title(original), title(target)))
                        .w_fill()
                        .font_bold()
                        .text_size(18);
                    note(
                        ui,
                        if state.connected {
                            "现有连接会中断，原服务器保留为备用。"
                        } else {
                            "原服务器保留为备用。"
                        },
                    );
                    ui.row().w_fill().gap(10).justify_end().children(|ui| {
                        if ui.button("取消").outline().w(94).clicked() {
                            ui.close_dialog("switch-server");
                        }
                        if ui
                            .button("确认切换")
                            .primary()
                            .w(170)
                            .disabled(state.busy || state.repair_only || state.diagnosing)
                            .clicked()
                        {
                            accept = true;
                            ui.close_dialog("switch-server");
                        }
                    });
                });
            });
        if accept {
            // Resolve both identities again after the modal. An automatic switch can race it.
            let mut next = state.settings.clone();
            let index = next.backups.iter().position(|server| server == target);
            if next.server.as_ref() == Some(original)
                && let Some(index) = index
            {
                match next.select_backup(index) {
                    Ok(()) => send(Action::Save(next)),
                    Err(error) => self.notice = Some(error.to_string()),
                }
            } else {
                self.notice = Some("服务器列表已变更，请重新选择要切换的服务器。".into());
            }
        }
        if !ui.is_dialog_open("switch-server") {
            self.switching_server = None;
        }
    }

    pub(super) fn confirm_server_delete(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
    ) {
        self.confirm_server_switch(ui, state, send);
        let Some(target) = &self.deleting_server else {
            return;
        };
        if ui
            .alert_dialog("delete-server", "删除服务器？")
            .description(format!(
                "将从本机删除 {} 和对应密码，保留手动规则。",
                label(target)
            ))
            .cancel("取消")
            .confirm("确认删除")
            .danger()
            .confirmed()
        {
            let mut next = state.settings.clone();
            if state.busy || state.repair_only {
                self.notice = Some("请等当前操作完成后再删除。".into());
            } else if let Some(index) = next.backups.iter().position(|s| s == target) {
                next.backups.remove(index);
                next.auto_switch &= !next.backups.is_empty();
                self.editor = None;
                send(Action::Save(next));
            } else if next.server.as_ref() == Some(target)
                && next.backups.is_empty()
                && !state.connected
            {
                next.server = None;
                self.navigate(Page::Home);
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
