//! Menu bar, popup menu and the command dispatcher.

use super::dialogs;
use super::theme::Palette;
use super::App;
use crate::cmd::Cmd;
use crate::comm::{Ctl, Target};
use crate::i18n::{self, t, tx};
use crate::session::State;
use eframe::egui::{self, Color32, RichText, Stroke, Ui, Vec2, ViewportCommand};
use winit::keyboard::KeyCode;

/// Ids of the top level menus of the last frame, with their mnemonics.
fn menu_ids(ctx: &egui::Context) -> Vec<(char, egui::Id)> {
    ctx.data(|d| d.get_temp::<Vec<(char, egui::Id)>>(egui::Id::new("tt-menu-ids")))
        .unwrap_or_default()
}

/// Alt+letter opens the menu with that mnemonic.
pub fn open_by_mnemonic(ctx: &egui::Context, code: KeyCode) -> bool {
    let c = match code {
        KeyCode::KeyA => 'a',
        KeyCode::KeyB => 'b',
        KeyCode::KeyC => 'c',
        KeyCode::KeyD => 'd',
        KeyCode::KeyE => 'e',
        KeyCode::KeyF => 'f',
        KeyCode::KeyG => 'g',
        KeyCode::KeyH => 'h',
        KeyCode::KeyI => 'i',
        KeyCode::KeyJ => 'j',
        KeyCode::KeyK => 'k',
        KeyCode::KeyL => 'l',
        KeyCode::KeyM => 'm',
        KeyCode::KeyN => 'n',
        KeyCode::KeyO => 'o',
        KeyCode::KeyP => 'p',
        KeyCode::KeyQ => 'q',
        KeyCode::KeyR => 'r',
        KeyCode::KeyS => 's',
        KeyCode::KeyT => 't',
        KeyCode::KeyU => 'u',
        KeyCode::KeyV => 'v',
        KeyCode::KeyW => 'w',
        KeyCode::KeyX => 'x',
        KeyCode::KeyY => 'y',
        KeyCode::KeyZ => 'z',
        _ => return false,
    };
    match menu_ids(ctx).into_iter().find(|(m, _)| *m == c) {
        Some((_, id)) => {
            egui::Popup::open_id(ctx, id);
            true
        }
        None => false,
    }
}

struct Builder<'a> {
    app: &'a App,
    picked: Option<Cmd>,
    p: Palette,
}

impl Builder<'_> {
    fn raw(&mut self, ui: &mut Ui, text: &str, cmd: Cmd, enabled: bool, checked: Option<bool>) {
        let label = i18n::label(text);
        let mut b = egui::Button::new(match checked {
            Some(true) => format!("✔ {label}"),
            Some(false) => format!("    {label}"),
            None => label,
        })
        .min_size(Vec2::new(150.0, 0.0));
        if let Some(a) = i18n::accel(text) {
            b = b.shortcut_text(RichText::new(a).color(self.p.dim).size(11.5));
        }
        if ui.add_enabled(enabled, b).clicked() {
            self.picked = Some(cmd);
            ui.close();
        }
    }

    fn item(&mut self, ui: &mut Ui, key: &str, default: &str, cmd: Cmd, enabled: bool) {
        let text = t(key, default);
        self.raw(ui, &text, cmd, enabled, None);
    }

    fn check(&mut self, ui: &mut Ui, text: &str, cmd: Cmd, enabled: bool, on: bool) {
        self.raw(ui, text, cmd, enabled, Some(on));
    }

    /// Setup > Theme: one click changes the colours (and background).
    fn theme(&mut self, ui: &mut Ui) {
        let current = self.app.s.ts.str("ThemeName").to_owned();
        let themes = crate::bgtheme::list_themes();
        let mut in_bg = false;
        let room = (ui.ctx().content_rect().height() - 190.0).max(100.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        egui::ScrollArea::vertical().id_salt("themes").max_height(room).show(ui, |ui| {
            for (i, th) in themes.iter().enumerate() {
                if th.background && !in_bg {
                    in_bg = true;
                    ui.separator();
                    ui.label(RichText::new("With background image").color(self.p.dim).size(11.5));
                }
                // names are shown as they are: no mnemonics in them
                let name = th.name.replace('&', "&&");
                self.raw(ui, &name, Cmd::Theme(i as u8), true, Some(th.name == current));
            }
        });
        ui.separator();
        self.raw(ui, "&Next theme\tAlt+L", Cmd::ThemeNext, !themes.is_empty(), None);
        self.raw(ui, "&Default colours", Cmd::ThemeDefault, true, None);
        self.raw(ui, "No &background image", Cmd::ThemeNoBackground, self.app.bg.active(), None);
        ui.separator();
        self.raw(ui, "Theme &editor...", Cmd::ThemeEditor, true, None);
    }

    fn file(&mut self, ui: &mut Ui) {
        let a = self.app;
        let ts = &a.s.ts;
        let connected = a.s.is_connected();
        let idle = !connected && a.s.state != State::Connecting;
        let logging = a.s.log.is_some();
        let xfer = a.s.xfer.is_some();
        let ssh = matches!(a.s.target, Some(Target::Ssh { .. })) && connected;
        if !ts.on("DisableMenuNewConnection") {
            self.item(ui, "MENU_FILE_NEW", "&New connection...\tAlt+N", Cmd::NewConnection, true);
        }
        if !ts.on("DisableMenuDuplicateSession") {
            self.item(ui, "MENU_FILE_DUPLICATE", "D&uplicate session\tAlt+D", Cmd::Duplicate, a.s.target.is_some());
        }
        self.item(ui, "MENU_FILE_SHELL", "Local s&hell\tAlt+G", Cmd::LocalShell, true);
        ui.separator();
        self.item(ui, "MENU_FILE_LOG", "&Log...", Cmd::Log, !logging);
        self.raw(
            ui,
            &t("MENU_FILE_PAUSELOG", "Pause Logg&ing"),
            Cmd::PauseLog,
            logging,
            Some(a.s.log.as_ref().is_some_and(|l| l.paused)),
        );
        self.item(ui, "MENU_FILE_COMMENTLOG", "C&omment to Log...", Cmd::CommentLog, logging);
        self.item(ui, "MENU_FILE_VIEWLOG", "&View Log", Cmd::ViewLog, logging);
        self.item(ui, "MENU_FILE_SHOWLOGDIALOG", "Sho&w Logging dialog...", Cmd::ShowLogDialog, logging);
        self.item(ui, "MENU_FILE_STOPLOG", "Stop Logging (&Q)", Cmd::StopLog, logging);
        ui.separator();
        self.item(ui, "MENU_FILE_SENDFILE", "&Send file...", Cmd::SendFile, connected && !xfer);
        self.item(ui, "MENU_FILE_RECVFILE", "Receive file (&Z)...", Cmd::RecvFile, connected && !xfer);
        self.raw(ui, &tx("TTSSH", "MENU_SSH_SCP", "SSH SC&P..."), Cmd::Scp, ssh, None);
        let transfer = i18n::label(&t("MENU_TRANS", "&Transfer"));
        let en = connected && !xfer;
        ui.add_enabled_ui(connected, |ui| {
            ui.menu_button(transfer, |ui| {
                ui.menu_button("Kermit", |ui| {
                    self.item(ui, "MENU_TRANS_KERMIT_RCV", "&Receive", Cmd::KermitRcv, en);
                    self.item(ui, "MENU_TRANS_KERMIT_GET", "&Get...", Cmd::KermitGet, en);
                    self.item(ui, "MENU_TRANS_KERMIT_SEND", "&Send...", Cmd::KermitSend, en);
                    self.item(ui, "MENU_TRANS_KERMIT_FINISH", "&Finish", Cmd::KermitFinish, en);
                });
                ui.menu_button("XMODEM", |ui| {
                    self.item(ui, "MENU_TRANS_X_RCV", "&Receive...", Cmd::XRcv, en);
                    self.item(ui, "MENU_TRANS_X_SEND", "&Send...", Cmd::XSend, en);
                });
                ui.menu_button("YMODEM", |ui| {
                    self.item(ui, "MENU_TRANS_Y_RCV", "&Receive...", Cmd::YRcv, en);
                    self.item(ui, "MENU_TRANS_Y_SEND", "&Send...", Cmd::YSend, en);
                });
                ui.menu_button("ZMODEM", |ui| {
                    self.item(ui, "MENU_TRANS_Z_RCV", "&Receive", Cmd::ZRcv, en);
                    self.item(ui, "MENU_TRANS_Z_SEND", "&Send...", Cmd::ZSend, en);
                });
                ui.menu_button("B-Plus", |ui| {
                    self.item(ui, "MENU_TRANS_BP_RCV", "&Receive", Cmd::BpRcv, en);
                    self.item(ui, "MENU_TRANS_BP_SEND", "&Send...", Cmd::BpSend, en);
                });
                ui.menu_button("Quick-VAN", |ui| {
                    self.item(ui, "MENU_TRANS_QV_RCV", "&Receive", Cmd::QvRcv, en);
                    self.item(ui, "MENU_TRANS_QV_SEND", "&Send...", Cmd::QvSend, en);
                });
            });
        });
        self.item(ui, "MENU_FILE_CHANGEDIR", "&Change directory...", Cmd::ChangeDir, true);
        self.item(ui, "MENU_FILE_REPLAYLOG", "&Replay Log...", Cmd::ReplayLog, idle);
        self.raw(
            ui,
            &tx("TTXttyrec", "MENU_REC", "TT&Y Record"),
            Cmd::TtyRecord,
            connected,
            Some(crate::plugins::ttyrec_active(a)),
        );
        self.raw(ui, &tx("TTXttyrec", "MENU_REPLAY", "TTY R&eplay"), Cmd::TtyReplay, idle, None);
        ui.separator();
        self.item(ui, "MENU_FILE_PRINT", "&Print...\tAlt+P", Cmd::Print, true);
        ui.separator();
        self.item(ui, "MENU_FILE_DISCONNECT", "&Disconnect\tAlt+I", Cmd::Disconnect, !idle);
        self.item(ui, "MENU_FILE_EXIT", "E&xit\tAlt+Q", Cmd::Exit, true);
        self.item(ui, "MENU_FILE_EXITALL", "Exit &All", Cmd::ExitAll, true);
    }

    fn edit(&mut self, ui: &mut Ui) {
        let a = self.app;
        let sel = a.view.has_selection();
        let conn = a.s.conn.is_some();
        self.item(ui, "MENU_EDIT_COPY", "&Copy\tAlt+C", Cmd::Copy, sel);
        self.item(ui, "MENU_EDIT_COPYTABLE", "Copy &table", Cmd::CopyTable, sel);
        self.item(ui, "MENU_EDIT_PASTE", "&Paste\tAlt+V", Cmd::Paste, conn);
        self.item(ui, "MENU_EDIT_PASTECR", "Paste<C&R>\tAlt+R", Cmd::PasteCr, conn);
        ui.separator();
        self.item(ui, "MENU_EDIT_CLSCREEN", "Clear &screen", Cmd::ClearScreen, true);
        self.item(ui, "MENU_EDIT_CLBUFFER", "Clear &buffer", Cmd::ClearBuffer, true);
        ui.separator();
        self.item(ui, "MENU_EDIT_CANCELSELECT", "Cancel se&lection", Cmd::CancelSelect, sel);
        ui.separator();
        self.item(ui, "MENU_EDIT_SELECTSCREEN", "S&elect screen", Cmd::SelectScreen, true);
        self.item(ui, "MENU_EDIT_SELECTALL", "Select &all", Cmd::SelectAll, true);
    }

    fn setup(&mut self, ui: &mut Ui) {
        self.item(ui, "MENU_SETUP_TERMINAL", "&Terminal...", Cmd::SetupTerminal, true);
        self.item(ui, "MENU_SETUP_WINDOW", "&Window...", Cmd::SetupWindow, true);
        self.item(ui, "MENU_SETUP_FONT", "&Font...", Cmd::SetupFont, true);
        let classic = self.app.s.ts.on("ClassicLook");
        ui.menu_button(i18n::label("T&heme"), |ui| self.theme(ui));
        self.check(ui, "&Original look", Cmd::ClassicLook, true, classic);
        let sug = self.app.suggest.enabled;
        self.check(ui, "Auto s&uggestions", Cmd::AutoSuggest, true, sug);
        ui.separator();
        self.item(ui, "MENU_SETUP_KEYBOARD", "&Keyboard...", Cmd::SetupKeyboard, true);
        self.item(ui, "MENU_SETUP_SERIALPORT", "S&erial port...", Cmd::SetupSerial, true);
        self.raw(ui, &tx("TTProxy", "MENU_SETUP", "&Proxy..."), Cmd::SetupProxy, true, None);
        self.raw(ui, &tx("TTSSH", "MENU_SSH", "SS&H..."), Cmd::SetupSsh, true, None);
        self.raw(
            ui,
            &tx("TTSSH", "MENU_SSH_AUTH", "SSH &Authentication..."),
            Cmd::SetupSshAuth,
            true,
            None,
        );
        self.raw(
            ui,
            &tx("TTSSH", "MENU_SSH_FORWARD", "SSH F&orwarding..."),
            Cmd::SetupSshForward,
            true,
            None,
        );
        self.raw(
            ui,
            &tx("TTSSH", "MENU_SSH_KEYGEN", "SSH KeyGe&nerator..."),
            Cmd::SshKeygen,
            true,
            None,
        );
        self.item(ui, "MENU_SETUP_TCPIP", "T&CP/IP...", Cmd::SetupTcpip, true);
        self.item(ui, "MENU_SETUP_GENERAL", "&General...", Cmd::SetupGeneral, true);
        self.item(ui, "MENU_SETUP_ADDITION", "A&dditional settings...", Cmd::SetupAdditional, true);
        ui.separator();
        self.item(ui, "MENU_SETUP_SAVE", "&Save setup...", Cmd::SaveSetup, true);
        self.item(ui, "MENU_SETUP_RESTORE", "&Restore setup...", Cmd::RestoreSetup, true);
        self.item(ui, "MENU_SETUP_OPENSETUP", "Setup d&irectory...", Cmd::SetupDir, true);
        ui.separator();
        self.item(ui, "MENU_SETUP_LOADKEYMAP", "&Load key map...", Cmd::LoadKeyMap, true);
        ui.separator();
        self.raw(
            ui,
            &tx("TTXViewMode", "MENU_SETPASS", "&ViewMode password..."),
            Cmd::ViewModePassword,
            true,
            None,
        );
        self.raw(
            ui,
            &tx("TTXRecurringCommand", "MENU_SETUP_RECURRING", "Rec&urring command..."),
            Cmd::RecurringSetup,
            true,
            None,
        );
    }

    fn control(&mut self, ui: &mut Ui) {
        let a = self.app;
        let connected = a.s.is_connected();
        let serial = matches!(a.s.target, Some(Target::Serial { .. })) && connected;
        self.item(ui, "MENU_CONTROL_RESET", "&Reset terminal", Cmd::ResetTerminal, true);
        self.item(ui, "MENU_CONTROL_RESETTITLE", "R&eset remote title", Cmd::ResetTitle, true);
        ui.separator();
        self.item(ui, "MENU_CONTROL_AREYOUTHERE", "Are you &there\tAlt+T", Cmd::AreYouThere, connected);
        if !a.s.ts.on("DisableMenuSendBreak") {
            self.item(ui, "MENU_CONTROL_SENDBREAK", "&Send break\tAlt+B", Cmd::SendBreak, connected);
        }
        self.item(ui, "MENU_CONTROL_RESETPORT", "Reset &port", Cmd::ResetPort, serial);
        self.item(ui, "MENU_CONTROL_BROADCAST", "&Broadcast command", Cmd::Broadcast, true);
        ui.separator();
        self.item(ui, "MENU_CONTROL_OPENTEK", "&Open TEK", Cmd::OpenTek, true);
        self.item(ui, "MENU_CONTROL_CLOSETEK", "&Close TEK", Cmd::CloseTek, a.tools.iter().any(|d| d.id() == "tek"));
        ui.separator();
        self.item(ui, "MENU_CONTROL_MACRO", "&Macro", Cmd::Macro, true);
        self.item(ui, "MENU_CONTROL_SHOW_MACRO", "Show Macro &Window", Cmd::ShowMacro, a.s.macro_linked);
        ui.separator();
        self.check(
            ui,
            &tx("TTXAlwaysOnTop", "MENU_ALWAYSONTOP", "&Always on top"),
            Cmd::AlwaysOnTop,
            true,
            a.always_on_top,
        );
        self.check(
            ui,
            &tx("TTXViewMode", "MENU_VIEWMODE", "&View mode"),
            Cmd::ViewMode,
            true,
            crate::plugins::view_mode(a),
        );
        self.check(
            ui,
            &tx("TTXRecurringCommand", "MENU_CONTROL_RECURRING", "Rec&urring command"),
            Cmd::RecurringToggle,
            true,
            crate::plugins::recurring_enabled(a),
        );
    }

    fn window(&mut self, ui: &mut Ui) {
        self.item(ui, "MENU_WINDOW_WINDOW", "&Window", Cmd::WindowList, true);
        self.item(ui, "MENU_WINDOW_MINIMIZEALL", "&Minimize All", Cmd::MinimizeAll, true);
        self.item(ui, "MENU_WINDOW_RESTOREALL", "&Restore All", Cmd::RestoreAll, true);
        self.item(ui, "MENU_WINDOW_CASCADE", "&Cascade", Cmd::Cascade, true);
        self.item(ui, "MENU_WINDOW_STACKED", "&Stacked", Cmd::Stacked, true);
        self.item(ui, "MENU_WINDOW_SIDEBYSIDE", "Side &By Side", Cmd::SideBySide, true);
        let others = crate::ipc::windows();
        if !others.is_empty() {
            ui.separator();
            for (i, w) in others.iter().enumerate().take(9) {
                let b = egui::Button::new(format!("{} {}", i + 1, w.title)).min_size(Vec2::new(150.0, 0.0));
                if ui.add(b).clicked() {
                    crate::ipc::activate(w.pid);
                    ui.close();
                }
            }
        }
    }

    fn help(&mut self, ui: &mut Ui) {
        self.item(ui, "MENU_HELP_INDEX", "&Index", Cmd::HelpIndex, true);
        ui.separator();
        self.item(ui, "MENU_HELP_ABOUT", "&About Hatoba...", Cmd::About, true);
        self.raw(ui, &tx("TTSSH", "MENU_ABOUT", "About &TTSSH..."), Cmd::AboutSsh, true, None);
        self.raw(ui, &tx("TTProxy", "MENU_ABOUT", "About TT&Proxy..."), Cmd::AboutProxy, true, None);
    }

    fn kanji(&mut self, ui: &mut Ui) {
        let recv = self.app.s.ts.str("KanjiReceive").to_ascii_uppercase();
        let send = self.app.s.ts.str("KanjiSend").to_ascii_uppercase();
        let one = self.app.s.ts.on_in("TTXKanjiMenu", "UseOneSetting");
        const NAMES: [(&str, &str); 4] = [("SJIS", "&Shift_JIS"), ("EUC", "&EUC-JP"), ("JIS", "&JIS"), ("UTF-8", "&UTF-8")];
        for (i, (code, name)) in NAMES.iter().enumerate() {
            let label = if one { name.to_string() } else { format!("Recv: {name}") };
            self.check(ui, &label, Cmd::KanjiRecv(i as u8), true, recv == *code);
        }
        if !one {
            ui.separator();
            for (i, (code, name)) in NAMES.iter().enumerate() {
                self.check(ui, &format!("Send: {name}"), Cmd::KanjiSend(i as u8), true, send == *code);
            }
        }
        if self.app.s.ts.on_in("TTXKanjiMenu", "UseOneSettingMenu") {
            ui.separator();
            self.check(
                ui,
                &tx("TTXKanjiMenu", "MENU_USE_ONE_SETTING", "Use &one setting"),
                Cmd::KanjiOneSetting,
                true,
                one,
            );
        }
    }

    fn resize(&mut self, ui: &mut Ui) {
        for (i, (c, r)) in crate::plugins::resize_entries(&self.app.s.ts).iter().enumerate() {
            let label = match (*c, *r) {
                (0, r) => format!("height: {r}"),
                (c, 0) => format!("width: {c}"),
                (c, r) => format!("{c} x {r}"),
            };
            self.raw(ui, &label, Cmd::ResizeMenu(i as u8), true, None);
        }
    }

    fn font_size(&mut self, ui: &mut Ui) {
        for (i, size) in crate::plugins::font_size_entries(&self.app.s.ts).iter().enumerate() {
            let on = (self.app.view.font_size - *size).abs() < 0.5;
            self.check(ui, &format!("{size} px"), Cmd::FontSizeMenu(i as u8), true, on);
        }
        ui.separator();
        self.raw(ui, "&Increase", Cmd::FontInc, true, None);
        self.raw(ui, "&Decrease", Cmd::FontDec, true, None);
    }

    /// All top level menus as (title, builder).
    fn menus(&self) -> Vec<(String, u8)> {
        let ts = &self.app.s.ts;
        let mut v = vec![
            (t("MENU_FILE", "&File"), 0),
            (t("MENU_EDIT", "&Edit"), 1),
            (t("MENU_SETUP", "&Setup"), 2),
            (t("MENU_CONTROL", "C&ontrol"), 3),
        ];
        if ts.on("WindowMenu") {
            v.push((t("MENU_WINDOW", "&Window"), 4));
        }
        let japanese = crate::charset::Enc::from_ini(ts.str("KanjiReceive")).is_japanese()
            || ts.get("TTXKanjiMenu", "Language").eq_ignore_ascii_case("Japanese");
        if japanese {
            v.push((tx("TTXKanjiMenu", "MENU_KANJI", "&KanjiCode"), 5));
        }
        if !crate::plugins::resize_entries(ts).is_empty() {
            v.push(("&Resize".to_owned(), 6));
        }
        if !crate::plugins::font_size_entries(ts).is_empty() {
            v.push(("Fo&ntSize".to_owned(), 7));
        }
        v.push((t("MENU_HELP", "&Help"), 8));
        v
    }

    fn build(&mut self, ui: &mut Ui, which: u8) {
        // menus live inside the window: a long one scrolls in a small window
        let room = (ui.ctx().content_rect().height() - 24.0).max(120.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        egui::ScrollArea::vertical()
            .id_salt(("menu", which))
            .max_height(room)
            .auto_shrink([true, true])
            .show(ui, |ui| match which {
                0 => self.file(ui),
                1 => self.edit(ui),
                2 => self.setup(ui),
                3 => self.control(ui),
                4 => self.window(ui),
                5 => self.kanji(ui),
                6 => self.resize(ui),
                7 => self.font_size(ui),
                _ => self.help(ui),
            });
    }
}

fn style_menu(ui: &mut Ui, p: &Palette) {
    let v = ui.visuals_mut();
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.active.bg_stroke = Stroke::NONE;
    v.widgets.open.bg_stroke = Stroke::NONE;
    v.widgets.hovered.weak_bg_fill = super::theme::mix(p.chrome, p.text, 0.13);
    v.widgets.open.weak_bg_fill = super::theme::mix(p.chrome, p.text, 0.16);
    ui.spacing_mut().button_padding = Vec2::new(8.0, 3.0);
}

/// The menu bar; returns true while a menu is open.
pub fn bar(app: &mut App, ui: &mut Ui) -> bool {
    let p = app.palette;
    let ctx = ui.ctx().clone();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), super::MENU_BAR_HEIGHT), egui::Sense::hover());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(6.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, super::theme::mix(p.chrome, p.border, 0.55)),
    );
    let mut b = Builder {
        app: &*app,
        picked: None,
        p,
    };
    let mut ids = Vec::new();
    egui::MenuBar::new().ui(&mut child, |ui| {
        style_menu(ui, &p);
        ui.spacing_mut().item_spacing.x = 0.0;
        for (title, which) in b.menus() {
            let label = RichText::new(i18n::label(&title)).color(p.text).size(12.5);
            let r = ui.menu_button(label, |ui| {
                ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);
                b.build(ui, which);
            });
            if let Some(m) = i18n::mnemonic(&title) {
                ids.push((m, egui::Popup::default_response_id(&r.response)));
            }
        }
    });
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("tt-menu-ids"), ids));
    let picked = b.picked;
    if let Some(cmd) = picked {
        exec(app, Some(&ctx), cmd);
    }
    egui::Popup::is_any_open(&ctx)
}

/// Popup menu (Ctrl + right click, or the hidden menu bar).
pub fn popup(app: &mut App, ctx: &egui::Context) -> bool {
    let id = egui::Id::new("tt-popup-menu");
    let new_pos = app.popup_request();
    if let Some(pos) = new_pos {
        ctx.data_mut(|d| d.insert_temp(id, pos));
        egui::Popup::open_id(ctx, id);
    }
    if !egui::Popup::is_id_open(ctx, id) {
        return false;
    }
    let Some(pos) = ctx.data(|d| d.get_temp::<egui::Pos2>(id)) else { return false };
    let p = app.palette;
    let mut b = Builder {
        app: &*app,
        picked: None,
        p,
    };
    let layer = egui::LayerId::new(egui::Order::Foreground, id);
    egui::Popup::new(id, ctx.clone(), egui::PopupAnchor::Position(pos), layer)
        .kind(egui::PopupKind::Menu)
        .show(|ui| {
            ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);
            for (title, which) in b.menus() {
                ui.menu_button(i18n::label(&title), |ui| b.build(ui, which));
            }
            if !b.app.menu_visible && b.app.s.ts.on("EnableShowMenu") {
                ui.separator();
                b.item(ui, "MENU_SHOW_MENUBAR", "Show menu &bar", Cmd::ShowMenuBar, true);
            }
        });
    let picked = b.picked;
    if let Some(cmd) = picked {
        egui::Popup::close_id(ctx, id);
        exec(app, Some(ctx), cmd);
    }
    true
}

/// Carry out a menu command.
pub fn exec(app: &mut App, ctx: Option<&egui::Context>, cmd: Cmd) {
    use Cmd::*;
    match cmd {
        NewConnection => dialogs::host::open(app),
        Duplicate => crate::ipc::duplicate_session(app),
        LocalShell => {
            if app.s.conn.is_some() {
                let _ = crate::util::spawn_self("hatoba", &["/SHELL".into()]);
            } else {
                let cmd = app.s.ts.str("LocalShell").trim().to_owned();
                app.connect(Target::Shell {
                    command: (!cmd.is_empty()).then_some(cmd),
                    dir: None,
                });
            }
        }
        Log => dialogs::log::open(app),
        PauseLog => {
            if let Some(l) = &mut app.s.log {
                l.paused = !l.paused;
            }
        }
        CommentLog => dialogs::log::comment(app),
        ViewLog => {
            if let Some(l) = &mut app.s.log {
                l.flush();
                let path = l.path.to_string_lossy().into_owned();
                let (ed, arg) = (
                    app.s.ts.str("ViewlogEditor").to_owned(),
                    app.s.ts.str("ViewlogEditorArg").to_owned(),
                );
                if let Err(e) = crate::util::run_configured(&ed, &arg, &path) {
                    app.error_box(&format!("Can't view logging file. {e}"));
                }
            }
        }
        ShowLogDialog => dialogs::log::show_status(app),
        StopLog => {
            app.s.log = None;
            app.tools.retain(|d| d.id() != "log-status");
            app.s.apply_settings();
        }
        SendFile => dialogs::transfer::send_file(app),
        RecvFile => dialogs::transfer::recv_file(app),
        Scp => dialogs::transfer::scp(app),
        KermitRcv | KermitGet | KermitSend | KermitFinish | XRcv | XSend | YRcv | YSend | ZRcv | ZSend | BpRcv
        | BpSend | QvRcv | QvSend => dialogs::transfer::protocol(app, cmd),
        ChangeDir => dialogs::transfer::change_dir(app),
        ReplayLog => {
            let dir = app.s.ts.log_default_dir();
            app.pick(
                super::PickKind::Open,
                &t("FILEDLG_OPEN_LOGFILE_TITLE", "Select replay log file with binary mode"),
                Some(dir),
                None,
                &[],
                |app, path| {
                    if app.s.conn.is_some() {
                        let _ = crate::util::spawn_self("hatoba", &[format!("/R={}", path.display())]);
                    } else {
                        app.connect(Target::Replay { file: path });
                    }
                },
            );
        }
        TtyRecord => crate::plugins::ttyrec_toggle(app),
        TtyReplay => crate::plugins::ttyplay(app),
        Print => crate::print::print_dialog(app),
        Disconnect => {
            if app.s.is_connected() && app.s.ts.on("ConfirmDisconnect") {
                app.confirm("Hatoba", &t("MSG_DISCONNECT_CONF", "Disconnect?"), |app, yes| {
                    if yes {
                        app.s.disconnect();
                    }
                });
            } else {
                app.s.disconnect();
            }
        }
        Exit => {
            if let Some(ctx) = ctx {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                app.request_close();
            }
        }
        ExitAll => {
            crate::ipc::broadcast_exit();
            app.request_close();
        }
        Copy => app.copy_selection(false),
        CopyTable => app.copy_selection(true),
        Paste => app.paste(false),
        PasteCr => app.paste(true),
        ClearScreen => {
            app.s.term.clear_screen();
            app.view.scroll_to_bottom();
        }
        ClearBuffer => {
            app.s.term.clear_buffer();
            app.view.clear_selection();
            app.view.scroll_to_bottom();
        }
        CancelSelect => app.view.clear_selection(),
        SelectScreen => app.view.select_screen(&app.s.term),
        SelectAll => app.view.select_all(&app.s.term),
        SetupTerminal => dialogs::setup::terminal(app),
        SetupWindow => dialogs::setup::window(app),
        SetupFont => dialogs::setup::font(app),
        SetupKeyboard => dialogs::setup::keyboard(app),
        SetupSerial => dialogs::setup::serial(app),
        SetupTcpip => dialogs::setup::tcpip(app),
        SetupGeneral => dialogs::setup::general(app),
        SetupAdditional => dialogs::additional::open(app),
        ClassicLook => {
            let on = !app.s.ts.on("ClassicLook");
            app.s.ts.set_on("ClassicLook", on);
            let _ = app.s.ts.save_keys(&[(crate::settings::SECTION, "ClassicLook")]);
        }
        Theme(i) => {
            if let Some(th) = crate::bgtheme::list_themes().get(i as usize).cloned() {
                app.apply_theme(&th);
            }
        }
        ThemeNext => {
            let themes = crate::bgtheme::list_themes();
            let cur = app.s.ts.str("ThemeName").to_owned();
            let next = themes.iter().position(|t| t.name == cur).map_or(0, |i| (i + 1) % themes.len().max(1));
            if let Some(th) = themes.get(next).cloned() {
                app.toast("Theme", &th.name, false);
                app.apply_theme(&th);
            }
        }
        ThemeDefault => {
            for (section, key) in crate::bgtheme::THEME_KEYS {
                if section == crate::settings::SECTION {
                    app.s.ts.unset(key);
                }
            }
            app.theme_changed();
        }
        ThemeNoBackground => {
            app.bg.clear();
            app.s.ts.set_in("BG", "BGEnable", "0");
            app.theme_changed();
        }
        ThemeEditor => dialogs::themedlg::open(app),
        AutoSuggest => {
            let on = !app.suggest.enabled;
            app.s.ts.set_on("AutoSuggest", on);
            app.suggest.apply_settings(&app.s.ts);
            let _ = app.s.ts.save_keys(&[(crate::settings::SECTION, "AutoSuggest")]);
        }
        SaveSetup => {
            let path = app.s.ts.path.clone();
            app.pick(
                super::PickKind::Save,
                &t("FILEDLG_SAVE_SETUP_TITLE", "Hatoba: Save setup"),
                path.parent().map(|p| p.to_path_buf()),
                path.file_name().map(|n| n.to_string_lossy().into_owned()),
                &[("setup files (*.ini)", &["ini", "INI"])],
                |app, mut path| {
                    if path.extension().is_none() {
                        path.set_extension("INI");
                    }
                    app.save_setup(&path);
                },
            );
        }
        RestoreSetup => {
            let path = app.s.ts.path.clone();
            app.pick(
                super::PickKind::Open,
                &t("FILEDLG_RESTORE_SETUP_TITLE", "Hatoba: Restore setup"),
                path.parent().map(|p| p.to_path_buf()),
                None,
                &[("setup files (*.ini)", &["ini", "INI"])],
                |app, path| app.restore_setup(&path),
            );
        }
        SetupDir => dialogs::setup::setup_dir(app),
        LoadKeyMap => {
            let dir = app.keymap_path.parent().map(|p| p.to_path_buf());
            app.pick(
                super::PickKind::Open,
                &t("FILEDLG_LOAD_KEYMAP_TITLE", "Hatoba: Load key map"),
                dir,
                None,
                &[("keyboard setup files (*.cnf)", &["cnf", "CNF"])],
                |app, path| app.load_keymap(&path),
            );
        }
        ResetTerminal => {
            app.s.term.reset_terminal();
            app.s.apply_settings();
        }
        ResetTitle => app.s.term.reset_remote_title(),
        AreYouThere => app.s.are_you_there(),
        SendBreak => app.s.send_break(),
        ResetPort => {
            if let Some(c) = &app.s.conn {
                c.ctl(Ctl::ResetPort);
            }
        }
        Broadcast => dialogs::broadcast::open(app),
        OpenTek => dialogs::tek::open(app),
        CloseTek => dialogs::tek::close(app),
        Macro => {
            let dir = app.s.ts.path.parent().map(|p| p.to_path_buf());
            app.pick(
                super::PickKind::Open,
                &t("FILEDLG_OPEN_MACRO_TITLE", "MACRO: Open macro"),
                dir,
                None,
                &[("Macro files (*.ttl)", &["ttl", "TTL"])],
                |app, path| app.run_macro(Some(path.to_string_lossy().into_owned())),
            );
        }
        ShowMacro => crate::ipc::show_macro_window(app),
        WindowList => dialogs::broadcast::window_list(app),
        MinimizeAll => crate::ipc::broadcast_window("minimize"),
        RestoreAll => crate::ipc::broadcast_window("restore"),
        Cascade => crate::ipc::arrange("cascade"),
        Stacked => crate::ipc::arrange("stacked"),
        SideBySide => crate::ipc::arrange("sidebyside"),
        UndoArrange => crate::ipc::arrange("undo"),
        HelpIndex => crate::help::open(app, "index.html"),
        About => dialogs::about(app),
        SetupSsh => dialogs::ssh::setup(app),
        SetupSshAuth => dialogs::ssh::auth_setup(app),
        SetupSshForward => dialogs::ssh::forwarding(app),
        SshKeygen => dialogs::ssh::keygen(app),
        AboutSsh => dialogs::ssh::about(app),
        SetupProxy => dialogs::proxy::setup(app),
        AboutProxy => dialogs::proxy::about(app),
        KanjiRecv(i) | KanjiSend(i) => {
            const CODES: [&str; 4] = ["SJIS", "EUC", "JIS", "UTF-8"];
            let code = CODES[(i as usize).min(3)];
            let one = app.s.ts.on_in("TTXKanjiMenu", "UseOneSetting");
            if matches!(cmd, KanjiRecv(_)) || one {
                app.s.ts.set("KanjiReceive", code);
            }
            if matches!(cmd, KanjiSend(_)) || one {
                app.s.ts.set("KanjiSend", code);
            }
            app.s.apply_settings();
        }
        KanjiOneSetting => {
            let one = app.s.ts.on_in("TTXKanjiMenu", "UseOneSetting");
            app.s.ts.set_in("TTXKanjiMenu", "UseOneSetting", if one { "off" } else { "on" });
            if !one {
                let r = app.s.ts.str("KanjiReceive").to_owned();
                app.s.ts.set("KanjiSend", r);
                app.s.apply_settings();
            }
        }
        AlwaysOnTop | WindowTopmost | WindowNoTopmost => {
            app.always_on_top = match cmd {
                WindowTopmost => true,
                WindowNoTopmost => false,
                _ => !app.always_on_top,
            };
            if let Some(ctx) = ctx {
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if app.always_on_top {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                }));
            }
        }
        WindowTop => {
            if let Some(ctx) = ctx {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
        WindowBottom => {}
        ResizeMenu(i) => {
            if let Some((c, r)) = crate::plugins::resize_entries(&app.s.ts).get(i as usize).copied() {
                let cols = if c == 0 { app.s.term.cols } else { c };
                let rows = if r == 0 { app.s.term.rows } else { r };
                app.set_terminal_size(ctx, cols, rows);
            }
        }
        WidthInc | WidthDec | HeightInc | HeightDec => {
            let (mut c, mut r) = (app.s.term.cols, app.s.term.rows);
            match cmd {
                WidthInc => c += 1,
                WidthDec => c = c.saturating_sub(1).max(1),
                HeightInc => r += 1,
                _ => r = r.saturating_sub(1).max(1),
            }
            app.set_terminal_size(ctx, c, r);
        }
        ViewModePassword => crate::plugins::view_mode_password(app),
        ViewMode => crate::plugins::view_mode_toggle(app),
        RecurringSetup => crate::plugins::recurring_setup(app),
        RecurringToggle => crate::plugins::recurring_set(app, None),
        RecurringEnable => crate::plugins::recurring_set(app, Some(true)),
        RecurringDisable => crate::plugins::recurring_set(app, Some(false)),
        FontSizeMenu(i) => {
            if let (Some(size), Some(ctx)) = (crate::plugins::font_size_entries(&app.s.ts).get(i as usize).copied(), ctx) {
                app.set_font(ctx, "", size);
            }
        }
        FontInc | FontDec => {
            if let Some(ctx) = ctx {
                let d = if cmd == FontInc { 1.0 } else { -1.0 };
                let size = (app.view.font_size + d).clamp(6.0, 96.0);
                app.set_font(ctx, "", size);
            }
        }
        TekPrint | TekExit | TekCopy | TekCopyScreen | TekPaste | TekPasteCr | TekClearScreen | TekSetupWindow
        | TekSetupFont | TekVtWin => dialogs::tek::command(app, cmd),
        ShowMenuBar => {
            app.menu_visible = true;
            app.s.ts.set_on("PopupMenu", false);
            if let Some(ctx) = ctx {
                app.fit_window(ctx);
            }
        }
        TeraTermMenu => {
            let _ = crate::util::spawn_self("menu", &[]);
        }
    }
}

impl App {
    pub fn set_terminal_size(&mut self, ctx: Option<&egui::Context>, cols: usize, rows: usize) {
        self.s.resize(cols, rows, 0, 0);
        if let Some(ctx) = ctx {
            self.fit_window(ctx);
        }
    }

    /// Switch to a theme file; the choice is written to the INI file at once.
    pub fn apply_theme(&mut self, th: &crate::bgtheme::ThemeEntry) {
        if th.background {
            if !self.bg.load_theme(&mut self.s.ts, &th.path) {
                self.error_box(&format!("{} is not a theme file.", th.path.display()));
                return;
            }
            self.s.ts.set_in("BG", "BGEnable", "1");
            self.s.ts.set_in("BG", "BGThemeFile", th.path.to_string_lossy());
        } else if !crate::bgtheme::apply_color_theme(&mut self.s.ts, &th.path) {
            self.error_box(&format!("{} is not a theme file.", th.path.display()));
            return;
        }
        self.s.ts.set("ThemeName", &th.name);
        self.theme_changed();
    }

    /// Colours or background were changed from the menu: show and keep them.
    pub fn theme_changed(&mut self) {
        self.needs_refit = true;
        dialogs::themedlg::REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Err(e) = self.s.ts.save_keys(&crate::bgtheme::THEME_KEYS) {
            self.toast("Theme", &format!("Could not save the choice: {e}"), true);
        }
    }

    pub fn save_setup(&mut self, path: &std::path::Path) {
        // the terminal size in use is what gets saved, as on Windows
        let (c, r) = (self.s.term.cols as i64, self.s.term.rows as i64);
        self.s.ts.set_ints("TerminalSize", &[c, r]);
        match self.s.ts.save_as(path) {
            Ok(()) => {
                self.s.ts.path = path.to_path_buf();
            }
            Err(e) => self.error_box(&format!("Cannot write the setup file\n{}\n{e}", path.display())),
        }
    }

    pub fn restore_setup(&mut self, path: &std::path::Path) {
        if !path.is_file() {
            self.error_box(&format!("Cannot read the setup file\n{}", path.display()));
            return;
        }
        self.s.ts = crate::settings::Settings::load(Some(path));
        self.s.apply_settings();
        self.view.cfg = super::termview::ViewCfg::from_settings(&self.s.ts);
        let (c, r) = self.s.ts.terminal_size();
        self.s.resize(c, r, 0, 0);
        self.needs_refit = true;
    }

    pub fn load_keymap(&mut self, path: &std::path::Path) {
        match crate::keyboard::KeyMap::load(path) {
            Some(km) => {
                self.keymap = km;
                self.keymap_path = path.to_path_buf();
            }
            None => self.error_box(&format!("Cannot read the keyboard setup file\n{}", path.display())),
        }
    }
}
