//! Immediate-mode desktop views. Edits stay in the form until the user applies
//! them. Only the controller's snapshot is authoritative for the active route.
use crate::model::*;
use cpui::{BaseColor, Color, IconName as Icon, Theme, Ui};

mod assessments;
mod connections;
mod home;
mod rules;
mod servers;
mod settings;
#[cfg(test)]
mod tests;

const PAGE_X: f32 = 16.;
const PAGE_Y: f32 = 8.;
const SECTION_GAP: f32 = 10.;
const CARD_PADDING: f32 = 12.;

pub fn themes() -> (Theme, Theme) {
    let base = |theme: Theme, accent| {
        theme
            .with_base_color(BaseColor::Slate)
            .with_accent(Color::hex(accent))
            .with_radius(9)
            .with_font_size(14.)
    };
    let mut light = base(Theme::light(), 0x5c4bd8);
    light.background = Color::hex(0xf6f5fe);
    light.foreground = Color::hex(0x25224b);
    light.surface = Color::hex(0xffffff);
    light.muted = Color::hex(0xf0effc);
    light.muted_foreground = Color::hex(0x605e80);
    light.border = Color::hex(0xe1def4);
    light.border_strong = Color::hex(0xbab4da);
    light.secondary = Color::hex(0xeae7ff);
    light.secondary_foreground = Color::hex(0x473ba7);
    light.success = light.accent;
    light.success_foreground = light.accent_foreground;
    light.shadow = Color::hex(0x43348c).alpha(0.08);
    let mut dark = base(Theme::dark(), 0xb6aaff);
    dark.background = Color::hex(0x14142a);
    dark.surface = Color::hex(0x20203a);
    dark.foreground = Color::hex(0xf6f4ff);
    dark.muted = Color::hex(0x2c2a4a);
    dark.muted_foreground = Color::hex(0xbcb8dc);
    dark.border = Color::hex(0x3b395c);
    dark.border_strong = Color::hex(0x666289);
    dark.secondary = Color::hex(0x38335f);
    dark.secondary_foreground = Color::hex(0xe4ddff);
    dark.success = dark.accent;
    dark.success_foreground = dark.accent_foreground;
    (light, dark)
}

#[derive(Clone, Copy, Default, Hash, PartialEq)]
enum Page {
    #[default]
    Home,
    Connections,
    Adaptive,
    Server,
    Exceptions,
    Network,
}

#[derive(Default)]
pub struct UiState {
    diagnostics: Option<String>,
    proxy_port_draft: Option<(u16, String)>,
    restored_id: u64,
    page: Page,
    adaptive_back: Page,
    editor: Option<settings::ServerForm>,
    editor_epoch: u64,
    deleting_server: Option<Server>,
    preview: Option<Server>,
    draft: Option<rules::RuleForm>,
    pending_rule_save: Option<rules::PendingSave>,
    connection_filter: connections::Filter,
    traffic_period: home::Period,
    expanded_process: Option<String>,
    quick_change: Option<connections::QuickChange>,
    query: String,
    notice: Option<String>,
    dismissed: String,
    prompt: Option<Confirmation>,
}

impl UiState {
    pub fn server_changed(&mut self) {
        // Do not suppress a later switch with the same redacted label.
        self.dismissed.clear();
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        if self.restored_id != state.restored_id {
            self.restored_id = state.restored_id;
            self.editor = None;
            self.deleting_server = None;
            self.preview = None;
            self.draft = None;
            self.pending_rule_save = None;
            self.diagnostics = None;
            self.proxy_port_draft = None;
            self.quick_change = None;
            self.notice = None;
        }
        let mut dispatch = None;
        let mut submit = |action| {
            if dispatch.is_none() {
                dispatch = Some(action);
            }
        };
        ui.column().fill().children(|ui| {
            self.finish_server_save(state);
            self.finish_rule_save(state);
            self.header(ui, state, &mut submit);
            self.sync_form(state);
            let page = self.page;
            // Give replacement credentials fresh text widgets and undo state.
            let epoch = if page == Page::Server {
                self.editor_epoch
            } else {
                0
            };
            ui.key((page, epoch, self.restored_id), |ui| {
                let content = match page {
                    Page::Connections => Self::connection_list,
                    Page::Adaptive => Self::assessments,
                    Page::Home => Self::home,
                    Page::Server => Self::server,
                    Page::Exceptions => Self::rules,
                    Page::Network => Self::network,
                };
                // The connection list scrolls independently below its fixed filters.
                let body = if page == Page::Connections {
                    ui.column()
                } else {
                    ui.scroll().px(PAGE_X)
                };
                body.fill()
                    .py(PAGE_Y)
                    .gap(SECTION_GAP)
                    .children(|ui| content(self, ui, state, &mut submit));
            });
            self.feedback(ui, state);
            if self.page == Page::Server && self.editor.is_some() {
                self.server_actions(ui, state, &mut submit);
            }
        });
        self.import_preview(ui, state, &mut submit);
        self.confirm_server_delete(ui, state, &mut submit);
        if ui
            .alert_dialog("discard-server", "放弃服务器草稿？")
            .description("返回首页会丢弃尚未保存的服务器修改。")
            .cancel("继续编辑")
            .confirm("放弃修改")
            .danger()
            .confirmed()
        {
            self.navigate(Page::Home);
        }
        self.confirm(ui, state, &mut submit);
        if let Some(action) = dispatch {
            self.notice = None;
            self.dismissed.clear();
            send(action);
        }
    }

    fn navigate(&mut self, page: Page) {
        self.diagnostics = None;
        self.proxy_port_draft = None;
        if page == Page::Adaptive {
            self.adaptive_back = self.page;
        }
        if page != Page::Connections {
            self.quick_change = None;
            self.expanded_process = None;
        }
        self.page = page;
        self.notice = None;
        self.query.clear();
        if page == Page::Home {
            self.editor = None;
        }
    }

    fn header(&mut self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        let compact = ui.available_width() < 620.;
        ui.row()
            .w_fill()
            .h(52)
            .pl(20)
            .pr(6)
            .gap(4)
            .items_center()
            .children(|ui| {
                self.navigation(ui, state, send, compact);
                Self::window_controls(ui);
            });
    }

    fn window_controls(ui: &mut Ui<'_>) {
        // CPUI requires a tooltip for icon_only(). Keep the same square hit
        // area and center the icon without a text gap or a visible tooltip.
        let theme = Theme {
            spacing: 0.,
            ..ui.theme()
        };
        if ui.with_theme(theme, |ui| {
            ui.button("")
                .aria_label("最小化")
                .icon(Icon::Minus)
                .w(theme.control_height)
                .ghost()
                .clicked()
        }) {
            ui.minimize_window();
        }
        // Link keeps the icon button transparent. Change the glyph and its
        // background together so the cross stays legible in both themes.
        let close = Theme {
            accent: theme.foreground,
            accent_hover: Color::hex(0xffffff),
            motion: 0.,
            ..theme
        };
        let clicked = ui.with_theme(close, |ui| {
            ui.row()
                .rounded_md()
                .hover(|s| s.bg(Color::hex(0xe81123)))
                .active(|s| s.bg(Color::hex(0xc50f1f)))
                .children(|ui| {
                    ui.button("")
                        .aria_label("关闭")
                        .icon(Icon::Close)
                        .w(theme.control_height)
                        .link()
                        .clicked()
                })
        });
        if clicked {
            // Ask Desktop::close_requested so the tray owns the running session.
            ui.request_close();
        }
    }

    // Container::drag_window also maximizes on a double click. Only static
    // content and the free space alongside it should initiate a move.
    fn drag_area(ui: &mut Ui<'_>, title: impl FnOnce(&mut Ui<'_>)) {
        let (_, area) = ui
            .row()
            .w_fill()
            .h(52)
            .items_center()
            .gap(8)
            .children_with_response(title);
        if area.pressed() {
            ui.drag_window();
        } else if area.secondary_clicked()
            && let Some((x, y)) = ui.pointer()
        {
            ui.show_window_menu(x, y);
        }
    }

    fn navigation(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
        compact: bool,
    ) {
        ui.row()
            .w_fill()
            .pr(8)
            .gap(8)
            .items_center()
            .children(|ui| {
                if self.page == Page::Home {
                    Self::drag_area(ui, |ui| {
                        ui.row().items_baseline().gap(0).children(|ui| {
                            ui.text("Ro").font_bold().text_size(21).letter_spacing(-0.5);
                            let accent = ui.theme().accent;
                            ui.text("xi").font_bold().text_size(21).text_color(accent);
                            ui.text(concat!("v", env!("CARGO_PKG_VERSION")))
                                .ml(8)
                                .text_sm()
                                .muted();
                        });
                        if state.admin {
                            ui.badge("管理员").icon(Icon::Shield);
                        }
                    });
                    let mut startup = state.settings.autostart;
                    if ui
                        .switch(&mut startup, "开机启动")
                        .disabled(state.busy || state.repair_only)
                        .changed()
                    {
                        send(Action::Save(Settings {
                            autostart: startup,
                            ..state.settings.clone()
                        }));
                    }
                    if ui
                        .button("设置")
                        .ghost()
                        .icon(Icon::Settings)
                        .when(compact, |b| b.icon_only().tooltip("设置"))
                        .clicked()
                    {
                        self.navigate(Page::Server);
                    }
                } else {
                    let back = if self.page == Page::Adaptive {
                        self.adaptive_back
                    } else {
                        Page::Home
                    };
                    let back_label = if back == Page::Connections {
                        "返回连接"
                    } else {
                        "返回首页"
                    };
                    if ui
                        .button(back_label)
                        .icon(Icon::ArrowLeft)
                        .icon_only()
                        .tooltip(back_label)
                        .ghost()
                        .clicked()
                    {
                        if back == Page::Home && self.editor.as_ref().is_some_and(|f| f.dirty()) {
                            ui.open_dialog("discard-server");
                        } else {
                            self.navigate(back);
                        }
                        return;
                    }
                    if self.page == Page::Adaptive {
                        Self::drag_area(ui, |ui| {
                            ui.heading("自适应分流");
                        });
                        let mut adaptive = state.settings.adaptive;
                        if ui
                            .switch(&mut adaptive, "自动分流")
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
                        return;
                    }
                    if self.page == Page::Connections {
                        Self::drag_area(ui, |ui| {
                            ui.heading("最近连接");
                        });
                        self.adaptive_entry(ui, state);
                        if ui
                            .button("清空全部记录")
                            .small()
                            .ghost()
                            .disabled(state.recent.is_empty())
                            .clicked()
                        {
                            send(Action::Clear);
                        }
                        return;
                    }
                    let mut tab = self.page;
                    if ui
                        .segmented(&mut tab)
                        .aria_label("设置分类")
                        .children(|group| {
                            group.item(Page::Server, "服务器");
                            group.item(Page::Exceptions, "手动规则");
                            group.item(Page::Network, "更新与维护");
                        })
                    {
                        self.navigate(tab);
                    }
                    Self::drag_area(ui, |_| {});
                }
            });
    }

    fn feedback(&mut self, ui: &mut Ui<'_>, state: &Snapshot) {
        if let Some(message) = self.notice.as_ref() {
            let closed = ui
                .column()
                .w_fill()
                .px(PAGE_X)
                .pb(PAGE_Y)
                .children(|ui| ui.alert(message).danger().closable().closed());
            if closed {
                self.notice = None;
            }
        } else if !state.message.is_empty() && self.dismissed != state.message {
            let closed = ui.column().w_fill().px(PAGE_X).pb(PAGE_Y).children(|ui| {
                ui.alert(&state.message)
                    .when(state.error, |a| a.danger())
                    .when(!state.error, |a| a.primary())
                    .closable()
                    .closed()
            });
            if closed {
                self.dismissed.clone_from(&state.message);
            }
        }
    }

    fn confirm(&mut self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        if self.prompt != state.confirmation {
            self.prompt.clone_from(&state.confirmation);
            if state.confirmation.is_some() {
                ui.open_dialog("permission");
            } else {
                ui.close_dialog("permission");
            }
        }
        if let Some(prompt) = self.prompt.as_ref() {
            if ui
                .alert_dialog(
                    "permission",
                    if prompt.accept == "恢复配置" {
                        "恢复配置"
                    } else {
                        "确认网络操作"
                    },
                )
                .description(&prompt.note)
                .cancel("取消")
                .confirm(prompt.accept)
                .confirmed()
            {
                send(Action::Confirm);
            } else if ui.dialog_dismissed("permission") {
                send(Action::Cancel);
            }
        }
    }

    fn paste(&mut self, ui: &mut Ui<'_>) {
        let Some(text) = ui.clipboard_text() else {
            self.notice = Some("剪贴板中没有文本，请先复制 Hysteria 2 分享链接。".into());
            return;
        };
        // The full URL must never enter a field, log, toast or clipboard history.
        match parse_link(text.trim()) {
            Ok(server) => {
                self.notice = None;
                self.preview = Some(server);
                ui.open_dialog("import");
            }
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    fn pick_yaml(&mut self, ui: &mut Ui<'_>) {
        match crate::import::pick_yaml() {
            Ok(Some(server)) => {
                self.notice = None;
                self.preview = Some(server);
                ui.open_dialog("import");
            }
            Ok(None) => {}
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    fn import_preview(&mut self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        if let Some(server) = &self.preview {
            let mut accepted = false;
            let mut start = false;
            ui.dialog("import").title("确认导入服务器").children(|ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(format!("{} · {}", server.host, server.port))
                        .font_semibold()
                        .when(server.host.len() > 64, |t| t.text_sm())
                        .w_fill();
                    if !server.sni.is_empty() && !server.sni.eq_ignore_ascii_case(&server.host) {
                        ui.text(format!("SNI  {}", server.sni))
                            .muted()
                            .text_sm()
                            .w_fill();
                    }
                    if !server.obfs.is_empty() {
                        ui.text(format!("混淆  {}", server.obfs))
                            .muted()
                            .text_sm()
                            .w_fill();
                    }
                });
                let fingerprint = server.fingerprint.trim().replace(':', "");
                if !fingerprint.is_empty() {
                    ui.row().w_fill().items_center().children(|ui| {
                        ui.text("请与服务器核对 SHA-256 指纹").font_medium();
                        ui.spacer();
                        if ui.button("复制指纹").small().outline().clicked() {
                            ui.copy_text(&fingerprint);
                        }
                    });
                    ui.text(&fingerprint).mono().text_sm().w_fill().selectable();
                } else if !server.ca_pem.is_empty() {
                    ui.alert("将使用导入的 CA 证书，请确认来源可信。").warning();
                }
                let dirty = self.editor.as_ref().is_some_and(|form| form.dirty());
                let quick = !dirty
                    && state.settings.server.is_none()
                    && !state.recovery
                    && !state.busy
                    && !state.connected;
                if dirty {
                    ui.text("填入后会覆盖表单中尚未保存的修改。")
                        .muted()
                        .w_fill();
                }
                if state.settings.server.is_some() {
                    let note = match self.editor.as_ref().and_then(|form| form.original()) {
                        None => "保存为备用服务器，当前连接不变。",
                        Some(original) if Some(original) == state.settings.server.as_ref() => {
                            "保存后将更新当前服务器。"
                        }
                        Some(_) => "保存后将更新正在编辑的备用服务器。",
                    };
                    ui.text(note).muted().w_fill();
                }
                ui.row().w_fill().justify_end().gap(8).children(|ui| {
                    if ui.button("取消").ghost().clicked() {
                        ui.close_dialog("import");
                    }
                    if ui
                        .button("填入表单")
                        .when(quick, |b| b.outline())
                        .when(!quick, |b| b.primary())
                        .clicked()
                    {
                        accepted = true;
                        ui.close_dialog("import");
                    }
                    if quick && ui.button("保存并启动").primary().clicked() {
                        if self.editor.is_some() {
                            accepted = true;
                            start = true;
                        } else {
                            send(Action::SaveAndConnect(Settings {
                                server: Some(server.clone()),
                                ..state.settings.clone()
                            }));
                        }
                        ui.close_dialog("import");
                    }
                });
            });
            if accepted {
                self.navigate(Page::Server);
                if self.editor.is_none() {
                    self.edit_server(None);
                }
                if let (Some(editor), Some(server)) = (&mut self.editor, self.preview.take()) {
                    editor.populate(server);
                    self.editor_epoch = self.editor_epoch.wrapping_add(1);
                    if start {
                        self.submit_server(state, true, send);
                    }
                }
            } else if !ui.is_dialog_open("import") {
                self.preview = None;
            }
        }
    }
}
