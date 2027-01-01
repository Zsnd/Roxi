//! Immediate-mode desktop views. Edits stay in the form until the user applies
//! them. Only the controller's snapshot is authoritative for the active route.
use crate::model::*;
use cpui::{BaseColor, Color, IconName as Icon, Theme, Ui};

mod assessments;
mod connections;
mod home;
mod imports;
mod scene;
mod tools;
mod widgets;

use widgets::*;
mod rules;
mod servers;
mod settings;
#[cfg(test)]
mod tests;

pub const WINDOW_WIDTH: u32 = 768;
pub const WINDOW_HEIGHT: u32 = 512;

pub fn themes() -> (Theme, Theme) {
    let base = |theme: Theme, accent| {
        let mut theme = theme
            .with_base_color(BaseColor::Slate)
            .with_accent(Color::hex(accent))
            .with_radius(9)
            .with_font_size(16.);
        theme.control_height = 40.;
        theme.control_height_sm = 30.;
        theme.control_height_lg = 46.;
        theme.spacing = 6.;
        theme
    };
    let mut light = base(Theme::light(), 0x7034ea);
    light.background = Color::hex(0xf9f7ff);
    light.foreground = Color::hex(0x200d3e);
    light.surface = Color::hex(0xffffff);
    light.muted = Color::hex(0xf0effc);
    light.muted_foreground = Color::hex(0x605971);
    light.border = Color::hex(0xddd1f6);
    light.border_strong = Color::hex(0xcdbbf2);
    light.secondary = Color::hex(0xe9dafa);
    light.secondary_foreground = Color::hex(0x35196b);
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

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
enum Page {
    #[default]
    Home,
    Server,
    Import,
    Advanced,
    Capture,
    Policy,
    Exceptions,
    RuleEditor,
    Rehearsal,
    Library,
    Adaptive,
    Trouble,
    Check,
    Connections,
    Detail,
    Diagnostics,
    Recovery,
    Settings,
    Traffic,
    Network,
    Backup,
    Port,
}

#[derive(Default)]
pub struct UiState {
    diagnostics: Option<String>,
    proxy_port_draft: Option<(u16, String)>,
    restored_id: u64,
    page: Page,
    history: Vec<Page>,
    capture: Option<Capture>,
    selected_connection: Option<Connection>,
    expanded_assessment: Option<(String, String)>,
    switching_server: Option<(Server, Server)>,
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
    pub fn connection_event(&mut self) {
        // Tray actions, switches and interruptions may repeat the same message.
        self.notice = None;
        self.dismissed.clear();
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, state: &Snapshot, send: &mut dyn FnMut(Action)) {
        if self.restored_id != state.restored_id {
            *self = Self {
                restored_id: state.restored_id,
                ..Self::default()
            };
        }
        let mut dispatch = None;
        let mut submit = |action| {
            if dispatch.is_none() {
                dispatch = Some(action);
            }
        };

        self.finish_server_save(state);
        self.finish_rule_save(state);
        self.sync_form(state);
        // A tray start can supersede an unconfirmed selection.
        if state.connected || state.connecting {
            self.capture = None;
        }
        if state.message.is_empty() {
            self.dismissed.clear();
        }
        let (width, height) = ui.window_size();
        // 336 + 432 at the design size. As the window narrows, give the form
        // priority so input, validation and row actions stay visible.
        let inset = ((width - 620.) * 0.1 + 15.).clamp(12., 30.).round();
        let left = (width * 0.4375)
            .min(height * 0.83)
            .min(width - 364. - 2. * inset)
            .max(0.)
            .round();
        ui.row().fill().gap(0).children(|ui| {
            if left > 0. {
                self.status_pane(ui, state, &mut submit, left, height);
            }
            ui.column().w(width - left).h_fill().gap(0).children(|ui| {
                self.header(ui, state, inset);
                let page = self.page;
                let epoch = if matches!(page, Page::Server | Page::Advanced) {
                    self.editor_epoch
                } else {
                    0
                };
                ui.key((page, epoch, self.restored_id), |ui| {
                    let content = match page {
                        Page::Home => Self::home,
                        Page::Server => Self::server,
                        Page::Import => Self::import_preview,
                        Page::Advanced => Self::advanced,
                        Page::Capture => Self::capture,
                        Page::Policy => Self::policy,
                        Page::Connections => Self::connection_list,
                        Page::Detail => Self::connection_detail,
                        Page::Adaptive => Self::assessments,
                        Page::Exceptions => Self::rules,
                        Page::RuleEditor => Self::rule_editor,
                        Page::Rehearsal => Self::rehearsal,
                        Page::Library => Self::library,
                        Page::Trouble => Self::trouble,
                        Page::Check => Self::check,
                        Page::Diagnostics => Self::diagnostics,
                        Page::Recovery => Self::recovery,
                        Page::Settings => Self::settings,
                        Page::Traffic => Self::traffic,
                        Page::Network => Self::network,
                        Page::Backup => Self::backup,
                        Page::Port => Self::local_proxy,
                    };
                    let body = if page == Page::Connections {
                        ui.column()
                    } else {
                        ui.scroll()
                    };
                    body.fill()
                        .gap(0)
                        .px(inset)
                        .pb(16)
                        .children(|ui| content(self, ui, state, &mut submit));
                });
                self.feedback(ui, state);
            });
        });
        self.confirm_server_delete(ui, state, &mut submit);
        if ui
            .alert_dialog("discard-server", "放弃服务器草稿？")
            .description("尚未保存的服务器修改将丢失。")
            .cancel("继续编辑")
            .confirm("放弃修改")
            .danger()
            .confirmed()
        {
            self.exit_editor(state);
        }
        self.confirm(ui, state, &mut submit);
        if let Some(action) = dispatch {
            self.notice = None;
            self.dismissed.clear();
            send(action);
        }
    }

    fn navigate(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        if page == Page::Home {
            self.history.clear();
        } else if let Some(index) = self.history.iter().position(|&p| p == page) {
            self.history.truncate(index);
        } else {
            self.history.push(self.page);
        }
        self.enter(page);
    }

    fn back(&mut self) {
        let page = self.history.pop().unwrap_or_default();
        self.enter(page);
    }

    fn enter(&mut self, page: Page) {
        self.diagnostics = None;
        self.proxy_port_draft = None;
        self.capture = None;
        if !matches!(page, Page::Connections | Page::Detail) {
            self.quick_change = None;
            self.expanded_process = None;
        }
        if page != Page::Detail {
            self.selected_connection = None;
        }
        if page != Page::Adaptive {
            self.expanded_assessment = None;
        }
        if !matches!(page, Page::Exceptions | Page::RuleEditor) {
            self.query.clear();
        }
        self.page = page;
        self.notice = None;
        if page == Page::Home {
            self.editor = None;
        }
    }

    fn exit_editor(&mut self, state: &Snapshot) {
        self.editor = None;
        if state.settings.server.is_none() {
            self.navigate(Page::Home);
        }
    }

    fn title(&self, state: &Snapshot) -> &'static str {
        match self.page {
            Page::Home if state.recovery && !state.connected => "恢复网络",
            Page::Home if state.repair_only => "恢复配置",
            Page::Home if state.settings.server.is_none() => "添加服务器",
            Page::Home => "连接设置",
            Page::Server => match &self.editor {
                None => "服务器",
                Some(form) if form.original().is_some() => "编辑服务器",
                Some(_) => "添加服务器",
            },
            Page::Import => "确认服务器",
            Page::Advanced => "高级参数",
            Page::Capture => "接管方式",
            Page::Policy => "分流模式",
            Page::Exceptions => "自定义规则",
            Page::RuleEditor if self.editing_rule() => "编辑规则",
            Page::RuleEditor => "添加规则",
            Page::Rehearsal => "域名预演",
            Page::Library => "规则库",
            Page::Adaptive => "最近评估",
            Page::Trouble => "排查问题",
            Page::Check => "检查连接",
            Page::Connections => "连接记录",
            Page::Detail => "连接详情",
            Page::Diagnostics => "诊断预览",
            Page::Recovery => "恢复网络",
            Page::Settings => "设置",
            Page::Traffic => "流量统计",
            Page::Network => "更新与维护",
            Page::Backup => "配置备份与恢复",
            Page::Port => "本地代理",
        }
    }

    fn header(&mut self, ui: &mut Ui<'_>, state: &Snapshot, inset: f32) {
        ui.row()
            .w_fill()
            .h(38)
            .pr(6)
            .gap(0)
            .items_center()
            .children(|ui| {
                Self::drag_area(ui, |_| {});
                Self::window_controls(ui);
            });
        ui.row()
            .w_fill()
            .h(62)
            .pt(4)
            .px(inset)
            .gap(8)
            .items_center()
            .children(|ui| {
                if self.page != Page::Home {
                    let edit = self.page == Page::Server && self.editor.is_some();
                    let label = if edit && state.settings.server.is_some() {
                        "返回服务器列表"
                    } else if self.history.last().is_none_or(|p| *p == Page::Home) {
                        "返回首页"
                    } else {
                        "返回"
                    };
                    if back_button(ui, label) {
                        if edit {
                            if self.editor.as_ref().is_some_and(|f| f.dirty()) {
                                ui.open_dialog("discard-server");
                            } else {
                                self.exit_editor(state);
                            }
                        } else {
                            if self.page == Page::Import {
                                self.preview = None;
                            }
                            if self.page == Page::RuleEditor {
                                self.draft = None;
                                self.pending_rule_save = None;
                            }
                            self.back();
                        }
                    }
                }
                Self::drag_area(ui, |ui| {
                    ui.text(self.title(state))
                        .text_size(28)
                        .font_bold()
                        .truncate()
                        .w_fill();
                    if state.admin && self.page == Page::Home {
                        ui.badge("管理员").icon(Icon::Shield);
                    }
                });
            });
    }

    fn window_controls(ui: &mut Ui<'_>) {
        // CPUI requires a tooltip for icon_only(). Keep the same square hit
        // area and center the icon without a text gap or a visible tooltip.
        let theme = Theme {
            spacing: 0.,
            control_height: 38.,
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
            .h(38)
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

    fn feedback(&mut self, ui: &mut Ui<'_>, state: &Snapshot) {
        if let Some(message) = self.notice.as_ref() {
            let closed = ui
                .column()
                .w_fill()
                .px(16)
                .pb(8)
                .children(|ui| ui.alert(message).danger().closable().closed());
            if closed {
                self.notice = None;
            }
        } else if !state.message.is_empty() && self.dismissed != state.message {
            let closed = ui.column().w_fill().px(16).pb(8).children(|ui| {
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
            let modal_theme = Theme {
                spacing: 10.,
                ..ui.theme()
            };
            if ui.with_theme(modal_theme, |ui| {
                ui.alert_dialog(
                    "permission",
                    match prompt.accept {
                        "恢复配置" => "恢复配置？",
                        "恢复网络" => "恢复网络？",
                        "申请权限并重启"
                            if state.settings.capture == Capture::Tun && !state.recovery =>
                        {
                            "启用 TUN 需要管理员权限"
                        }
                        "申请权限并重启" => "以管理员身份重启？",
                        "临时替换" => "临时替换系统代理？",
                        "启用 TUN" => "启用 TUN？",
                        _ => "确认网络操作",
                    },
                )
                .description(&prompt.note)
                .cancel("取消")
                .confirm(prompt.accept)
                .confirmed()
            }) {
                send(Action::Confirm);
            } else if ui.dialog_dismissed("permission") {
                send(Action::Cancel);
            }
        }
    }
}
