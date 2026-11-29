//! Dialog windows.  Each dialog is a window of its own with the same
//! self-drawn frame as the terminal window.

pub mod additional;
pub mod broadcast;
pub mod host;
pub mod log;
pub mod proxy;
pub mod setup;
pub mod ssh;
pub mod tek;
pub mod themedlg;
pub mod transfer;

use super::frame;
use super::theme::Palette;
use super::widgets as w;
use super::App;
use crate::i18n::{t, tl};
use eframe::egui::{self, Align, Layout, RichText, Ui, Vec2};

pub trait Dialog {
    /// Stable name, also used to find a dialog that is already open.
    fn id(&self) -> &'static str;
    fn title(&self) -> String;
    fn size(&self) -> Vec2;
    fn resizable(&self) -> bool {
        false
    }
    /// Draw the contents; return false to close the dialog.
    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool;
    /// The window was closed with its close button or Escape.
    fn cancelled(&mut self, _app: &mut App) {}
    /// Escape closes the dialog.
    fn escape_closes(&self) -> bool {
        true
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any;
}

/// Implements the boilerplate part of [`Dialog`].
#[macro_export]
macro_rules! dialog_any {
    () => {
        fn as_any(&mut self) -> &mut dyn std::any::Any {
            self
        }
    };
}

fn show_one(app: &mut App, ctx: &egui::Context, d: &mut dyn Dialog, slot: usize, interactive: bool, modal: bool) -> bool {
    let title = d.title();
    let parent = ctx.input(|i| i.viewport().outer_rect);
    let id = egui::ViewportId::from_hash_of((d.id(), slot, modal));
    // a dialog whose content does not fit (fonts, translations) grows
    let extra_id = egui::Id::new(("dialog-extra-height", id));
    let extra: f32 = ctx.data(|m| m.get_temp(extra_id)).unwrap_or(0.0);
    let size = d.size() + Vec2::new(0.0, extra);
    let mut overflow = 0.0f32;
    let mut builder = egui::ViewportBuilder::default()
        .with_title(title.clone())
        .with_app_id("hatoba")
        .with_inner_size(size)
        .with_decorations(crate::gui::theme::classic())
        .with_transparent(true)
        .with_resizable(d.resizable());
    if d.resizable() {
        builder = builder.with_min_inner_size(size * 0.6);
    }
    if let Some(icon) = &app.icon_data {
        builder = builder.with_icon(icon.clone());
    }
    if let Some(pr) = parent {
        // centred on the terminal window, cascading when stacked
        let off = 22.0 * slot as f32;
        let pos = pr.center() - size / 2.0 + Vec2::splat(off);
        builder = builder.with_position(egui::pos2(pos.x.max(0.0), pos.y.max(0.0)));
    }
    let palette = app.palette;
    let icon = app.icon.clone();
    let resizable = d.resizable();
    let mut open = true;
    ctx.show_viewport_immediate(id, builder, |ui, _class| {
        let vctx = ui.ctx().clone();
        let (close_req, esc) = vctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let mut keep = true;
        let closed = frame::dialog_window(ui, &palette, &title, icon.as_ref(), resizable, |ui| {
            if !interactive {
                ui.disable();
            }
            let limit = ui.max_rect().bottom();
            keep = d.ui(ui, app);
            overflow = ui.min_rect().bottom() - limit;
        });
        if !keep {
            open = false;
        } else if interactive && (closed || close_req || (esc && d.escape_closes())) {
            d.cancelled(app);
            open = false;
        }
    });
    if overflow > 1.0 && !resizable && extra < 600.0 {
        ctx.data_mut(|m| m.insert_temp(extra_id, extra + overflow.ceil() + 2.0));
        ctx.request_repaint();
    }
    open
}

/// Draw every open dialog.  Only the top modal dialog takes input.
pub fn show_all(app: &mut App, ctx: &egui::Context) {
    let mut stack = std::mem::take(&mut app.dialogs);
    let n = stack.len();
    let mut keep: Vec<Box<dyn Dialog>> = Vec::with_capacity(n);
    for (i, mut d) in stack.drain(..).enumerate() {
        if show_one(app, ctx, d.as_mut(), i, i + 1 == n, true) {
            keep.push(d);
        }
    }
    // dialogs opened while drawing come on top
    keep.append(&mut app.dialogs);
    app.dialogs = keep;

    let modal = !app.dialogs.is_empty();
    let mut tools = std::mem::take(&mut app.tools);
    let mut keep: Vec<Box<dyn Dialog>> = Vec::with_capacity(tools.len());
    for (i, mut d) in tools.drain(..).enumerate() {
        if show_one(app, ctx, d.as_mut(), i, !modal, false) {
            keep.push(d);
        }
    }
    keep.append(&mut app.tools);
    app.tools = keep;
}

/// How a dialog is being drawn: on its own, or as a page of the
/// Additional settings dialog (which owns the OK / Cancel buttons).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Embed {
    Off,
    /// Draw the controls only.
    Page,
    /// The host dialog was confirmed: store the values.
    Commit,
}

thread_local! {
    static EMBED: std::cell::Cell<Embed> = const { std::cell::Cell::new(Embed::Off) };
}

pub fn embed_mode() -> Embed {
    EMBED.with(|e| e.get())
}

/// Draw `d` as a page of another dialog; with `commit` its values are stored.
pub fn embedded(d: &mut dyn Dialog, ui: &mut Ui, app: &mut App, commit: bool) {
    EMBED.with(|e| e.set(if commit { Embed::Commit } else { Embed::Page }));
    if commit {
        ui.scope(|ui| {
            ui.set_invisible();
            d.ui(ui, app);
        });
    } else {
        d.ui(ui, app);
    }
    EMBED.with(|e| e.set(Embed::Off));
}

/// OK / Cancel (/ Help) row; returns (ok, cancel).
pub fn ok_cancel(ui: &mut Ui, p: &Palette, ok_enabled: bool, help: Option<&str>, app: &mut App) -> (bool, bool) {
    match EMBED.with(|e| e.get()) {
        Embed::Page => return (false, false),
        Embed::Commit => return (ok_enabled, false),
        Embed::Off => {}
    }
    let mut res = (false, false);
    w::button_row(ui, |ui| {
        if let Some(page) = help {
            if w::button(ui, &tl("BTN_HELP", "&Help")).clicked() {
                crate::help::open(app, page);
            }
        }
        if w::button(ui, &t("BTN_CANCEL", "Cancel")).clicked() {
            res.1 = true;
        }
        if w::primary_button(ui, p, &t("BTN_OK", "OK"), ok_enabled).clicked() {
            res.0 = true;
        }
    });
    if ok_enabled && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !egui::Popup::is_any_open(ui.ctx()) {
        res.0 = true;
    }
    res
}

// ------------------------------------------------------------------ messages

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MsgKind {
    Info,
    Warning,
    Error,
}

pub struct MessageDlg {
    title: String,
    text: String,
    kind: MsgKind,
}

impl MessageDlg {
    pub fn new(title: &str, text: &str, kind: MsgKind) -> Self {
        Self {
            title: title.to_owned(),
            text: text.to_owned(),
            kind,
        }
    }
}

fn text_size(text: &str, min_w: f32, max_w: f32) -> Vec2 {
    let longest = text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
    let width = (longest * 7.2 + 90.0).clamp(min_w, max_w);
    let per_line = ((width - 90.0) / 7.2).max(10.0);
    let lines: f32 = text
        .lines()
        .map(|l| (l.chars().count() as f32 / per_line).ceil().max(1.0))
        .sum::<f32>()
        .max(1.0);
    Vec2::new(width, (lines * 19.0 + 118.0).clamp(140.0, 560.0))
}

fn kind_mark(ui: &mut Ui, p: &Palette, kind: MsgKind) {
    let (color, glyph) = match kind {
        MsgKind::Info => (p.accent, "i"),
        MsgKind::Warning => (p.warn, "!"),
        MsgKind::Error => (p.danger, "×"),
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 14.0, p.tint(color, 0.22));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional(18.0),
        color,
    );
}

impl Dialog for MessageDlg {
    dialog_any!();

    fn id(&self) -> &'static str {
        "message"
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn size(&self) -> Vec2 {
        text_size(&self.text, 300.0, 560.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let mut open = true;
        ui.horizontal_top(|ui| {
            kind_mark(ui, &p, self.kind);
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&self.text).color(p.text)).wrap());
            });
        });
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            if w::primary_button(ui, &p, &t("BTN_OK", "OK"), true).clicked()
                || ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                open = false;
            }
        });
        open
    }
}

pub struct ConfirmDlg {
    title: String,
    text: String,
    done: Option<Box<dyn FnOnce(&mut App, bool)>>,
    pub tag: &'static str,
}

impl ConfirmDlg {
    pub fn new(title: &str, text: &str, done: Box<dyn FnOnce(&mut App, bool)>) -> Self {
        Self {
            title: title.to_owned(),
            text: text.to_owned(),
            done: Some(done),
            tag: "confirm",
        }
    }

    fn finish(&mut self, app: &mut App, yes: bool) {
        if let Some(f) = self.done.take() {
            f(app, yes);
        }
    }
}

impl Dialog for ConfirmDlg {
    dialog_any!();

    fn id(&self) -> &'static str {
        self.tag
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn size(&self) -> Vec2 {
        text_size(&self.text, 300.0, 520.0)
    }

    fn cancelled(&mut self, app: &mut App) {
        self.finish(app, false);
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let mut answer = None;
        ui.horizontal_top(|ui| {
            kind_mark(ui, &p, MsgKind::Warning);
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(&self.text).color(p.text)).wrap());
        });
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if w::button(ui, &tl("BTN_NO", "&No")).clicked() {
                        answer = Some(false);
                    }
                    if w::primary_button(ui, &p, &tl("BTN_YES", "&Yes"), true).clicked() {
                        answer = Some(true);
                    }
                });
            });
        });
        if ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Y)) {
            answer = Some(true);
        } else if ui.input(|i| i.key_pressed(egui::Key::N)) {
            answer = Some(false);
        }
        match answer {
            Some(a) => {
                self.finish(app, a);
                false
            }
            None => true,
        }
    }
}

/// One line of text input with OK / Cancel.
pub struct InputDlg {
    title: String,
    label: String,
    pub value: String,
    password: bool,
    done: Option<Box<dyn FnOnce(&mut App, Option<String>)>>,
    first: bool,
    /// The label has several lines.
    pub tall: bool,
}

impl InputDlg {
    pub fn new(title: &str, label: &str, value: &str, password: bool, done: impl FnOnce(&mut App, Option<String>) + 'static) -> Self {
        Self {
            title: title.to_owned(),
            label: label.to_owned(),
            value: value.to_owned(),
            password,
            done: Some(Box::new(done)),
            first: true,
            tall: false,
        }
    }
}

impl Dialog for InputDlg {
    dialog_any!();

    fn id(&self) -> &'static str {
        "input"
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn size(&self) -> Vec2 {
        let extra = if self.tall { 18.0 * self.label.lines().count() as f32 } else { 0.0 };
        Vec2::new(440.0, if self.label.is_empty() { 132.0 } else { 160.0 + extra })
    }

    fn cancelled(&mut self, app: &mut App) {
        if let Some(f) = self.done.take() {
            f(app, None);
        }
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        if !self.label.is_empty() {
            ui.label(&self.label);
        }
        let width = ui.available_width() - 14.0;
        let r = if self.password {
            w::password_field(ui, &mut self.value, width)
        } else {
            w::text_field(ui, &mut self.value, width)
        };
        if self.first {
            self.first = false;
            r.request_focus();
        }
        let (ok, cancel) = ok_cancel(ui, &p, true, None, app);
        if ok {
            if let Some(f) = self.done.take() {
                f(app, Some(std::mem::take(&mut self.value)));
            }
            return false;
        }
        if cancel {
            self.cancelled(app);
            return false;
        }
        true
    }
}

/// "Clipboard confirmation": review and edit text before it is pasted.
pub struct ClipboardDlg {
    text: String,
    add_cr: bool,
}

impl ClipboardDlg {
    pub fn new(text: String, add_cr: bool) -> Self {
        Self { text, add_cr }
    }
}

impl Dialog for ClipboardDlg {
    dialog_any!();

    fn id(&self) -> &'static str {
        "clipboard"
    }

    fn title(&self) -> String {
        t("DLG_CLIPBOARD_TITLE", "Hatoba: Clipboard confirmation")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(460.0, 320.0)
    }

    fn resizable(&self) -> bool {
        true
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let mut open = true;
        let h = ui.available_height() - 44.0;
        egui::ScrollArea::vertical().max_height(h).auto_shrink([false, false]).show(ui, |ui| {
            ui.add_sized(
                [ui.available_width(), h.max(60.0)],
                egui::TextEdit::multiline(&mut self.text).font(egui::TextStyle::Monospace),
            );
        });
        w::button_row(ui, |ui| {
            if w::button(ui, &t("BTN_CANCEL", "Cancel")).clicked() {
                open = false;
            }
            if w::primary_button(ui, &p, &t("BTN_OK", "OK"), true).clicked() {
                let text = std::mem::take(&mut self.text);
                app.paste_text(text, self.add_cr, false);
                open = false;
            }
        });
        open
    }
}

struct AboutDlg;

impl Dialog for AboutDlg {
    dialog_any!();

    fn id(&self) -> &'static str {
        "about"
    }

    fn title(&self) -> String {
        t("DLG_ABOUT_TITLE", "About Hatoba")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(430.0, 390.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let mut open = true;
        ui.horizontal(|ui| {
            if let Some(icon) = &app.icon {
                ui.add(egui::Image::new(icon).fit_to_exact_size(Vec2::splat(56.0)));
            }
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("Hatoba").size(20.0).color(p.text));
                ui.label(w::dim(
                    format!(
                        "Version {} for {} ({})",
                        env!("CARGO_PKG_VERSION"),
                        if cfg!(target_os = "macos") { "macOS" } else { "Linux" },
                        std::env::consts::ARCH
                    ),
                    &p,
                ));
            });
        });
        ui.add_space(6.0);
        ui.label("Terminal emulator: VT100 to VT525, TEK4010, serial ports, Telnet, SSH2, file transfer protocols and TTL macros.");
        ui.add_space(4.0);
        ui.label(w::dim(
            "A Rust port of Tera Term for Linux and macOS. It reads the same TERATERM.INI, KEYBOARD.CNF, language, theme and macro files.",
            &p,
        ));
        ui.add_space(4.0);
        ui.label(w::dim(
            "Copyright (C) 2026 Incept0s\nBased on Tera Term: Copyright (C) 1994-1998 T. Teranishi,\n(C) 2004-2026 TeraTerm Project. All rights reserved.\nNot affiliated with or endorsed by the TeraTerm Project.",
            &p,
        ));
        ui.add_space(4.0);
        ui.hyperlink_to("https://github.com/Incept0s/hatoba", "https://github.com/Incept0s/hatoba");
        ui.hyperlink_to("Tera Term: https://teratermproject.github.io/", "https://teratermproject.github.io/");
        w::button_row(ui, |ui| {
            if w::primary_button(ui, &p, &t("BTN_OK", "OK"), true).clicked() {
                open = false;
            }
        });
        open
    }
}

pub fn about(app: &mut App) {
    app.dialogs.push(Box::new(AboutDlg));
}

/// True when a dialog with this id is open already.
pub fn is_open(app: &App, id: &str) -> bool {
    app.dialogs.iter().chain(app.tools.iter()).any(|d| d.id() == id)
}
