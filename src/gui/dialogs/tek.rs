//! The TEK4010/4014 window (tekwin.cpp, tekesc.c).

use super::Dialog;
use crate::cmd::Cmd;
use crate::gui::theme::c32;
use crate::gui::App;
use crate::i18n::tl;
use eframe::egui::{self, pos2, Color32, FontId, Rect, Sense, Stroke, Ui, Vec2};

/// Addressable area of a 4014 with 12 bit coordinates.
pub const TEK_W: f32 = 4096.0;
pub const TEK_H: f32 = 3120.0;

/// Characters per line / lines per page of the four character sizes.
const SIZES: [(f32, f32); 4] = [(74.0, 35.0), (81.0, 38.0), (121.0, 58.0), (133.0, 64.0)];

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Line { a: (f32, f32), b: (f32, f32), style: u8, color: u8 },
    Dot { at: (f32, f32), color: u8 },
    Text { at: (f32, f32), c: char, size: u8, color: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Alpha,
    Graph,
    Point,
    Incremental,
    Gin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Esc {
    None,
    Esc,
    Csi,
}

/// What the emulator asks its window to do.
#[derive(Debug, PartialEq)]
pub enum TekOut {
    Bell,
    /// Leave TEK mode; the rest of the input belongs to the VT window.
    ToVt(usize),
    HardCopy,
}

pub struct Tek {
    pub items: Vec<Item>,
    mode: Mode,
    esc: Esc,
    csi: Vec<u8>,
    pub x: f32,
    pub y: f32,
    hi_y: u32,
    lo_y: u32,
    hi_x: u32,
    extra: u32,
    lo_y_seen: bool,
    pen_down: bool,
    inc_pen: bool,
    style: u8,
    size: u8,
    color: u8,
    pub reply: Vec<u8>,
    pub color_emulation: bool,
    pub dirty: bool,
}

impl Default for Tek {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            mode: Mode::Alpha,
            esc: Esc::None,
            csi: Vec::new(),
            x: 0.0,
            y: TEK_H - Self::cell(0).1,
            hi_y: 0,
            lo_y: 0,
            hi_x: 0,
            extra: 0,
            lo_y_seen: false,
            pen_down: false,
            inc_pen: false,
            style: 0,
            size: 0,
            color: 0,
            reply: Vec::new(),
            color_emulation: false,
            dirty: true,
        }
    }
}

impl Tek {
    fn cell(size: u8) -> (f32, f32) {
        let (c, l) = SIZES[size as usize & 3];
        (TEK_W / c, TEK_H / l)
    }

    pub fn gin(&self) -> bool {
        self.mode == Mode::Gin
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.mode = Mode::Alpha;
        self.x = 0.0;
        self.y = TEK_H - Self::cell(self.size).1;
        self.dirty = true;
    }

    fn newline(&mut self) {
        let h = Self::cell(self.size).1;
        self.y -= h;
        if self.y < 0.0 {
            // the 4014 continues at the top (margin 2 is not emulated)
            self.y = TEK_H - h;
        }
    }

    fn put_char(&mut self, c: char) {
        let (w, _) = Self::cell(self.size);
        if c != ' ' {
            self.items.push(Item::Text { at: (self.x, self.y), c, size: self.size, color: self.color });
        }
        self.x += w;
        if self.x + w > TEK_W {
            self.x = 0.0;
            self.newline();
        }
        self.dirty = true;
    }

    fn address(&mut self, b: u8) -> Option<(f32, f32)> {
        match b {
            0x20..=0x3f => {
                if self.lo_y_seen {
                    self.hi_x = (b & 0x1f) as u32;
                } else {
                    self.hi_y = (b & 0x1f) as u32;
                }
                None
            }
            0x60..=0x7f => {
                if self.lo_y_seen {
                    // two in a row: the first one was the extra byte
                    self.extra = self.lo_y;
                }
                self.lo_y = (b & 0x1f) as u32;
                self.lo_y_seen = true;
                None
            }
            0x40..=0x5f => {
                let lo_x = (b & 0x1f) as u32;
                self.lo_y_seen = false;
                let y = (self.hi_y << 7) | (self.lo_y << 2) | ((self.extra >> 2) & 3);
                let x = (self.hi_x << 7) | (lo_x << 2) | (self.extra & 3);
                Some((x as f32, y as f32))
            }
            _ => None,
        }
    }

    fn csi_done(&mut self, fin: u8) -> Option<TekOut> {
        let body = String::from_utf8_lossy(&self.csi).into_owned();
        self.csi.clear();
        match fin {
            b'l' if body == "?38" => return Some(TekOut::ToVt(0)),
            b'm' if self.color_emulation => {
                for p in body.split(';') {
                    match p.parse::<u8>().unwrap_or(0) {
                        0 | 39 => self.color = 0,
                        n @ 30..=37 => self.color = n - 30 + 1,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        None
    }

    /// GIN report: the key (if any) and the crosshair position.
    pub fn gin_report(&mut self, key: Option<u8>, x: f32, y: f32, cr: bool) {
        let (x, y) = ((x.clamp(0.0, TEK_W - 1.0) / 4.0) as u32, (y.clamp(0.0, TEK_H - 1.0) / 4.0) as u32);
        if let Some(k) = key {
            self.reply.push(k);
        }
        self.reply.extend_from_slice(&[
            0x20 | (x >> 5) as u8,
            0x20 | (x & 31) as u8,
            0x20 | (y >> 5) as u8,
            0x20 | (y & 31) as u8,
        ]);
        if cr {
            self.reply.push(b'\r');
        }
        self.mode = Mode::Alpha;
    }

    /// Feed received bytes; stops early when the host switches to VT mode.
    pub fn feed(&mut self, data: &[u8]) -> Vec<TekOut> {
        let mut out = Vec::new();
        for (i, &b) in data.iter().enumerate() {
            match self.esc {
                Esc::Esc => {
                    self.esc = Esc::None;
                    match b {
                        0x03 => {
                            out.push(TekOut::ToVt(i + 1));
                            return out;
                        }
                        0x05 => {
                            // status and position
                            let (x, y) = (self.x, self.y);
                            self.reply.push(0x31);
                            self.gin_report(None, x, y, true);
                        }
                        0x0c => self.clear(),
                        0x17 => out.push(TekOut::HardCopy),
                        0x1a => self.mode = Mode::Gin,
                        0x1b => self.esc = Esc::Esc,
                        b'[' => {
                            self.esc = Esc::Csi;
                            self.csi.clear();
                        }
                        b'8'..=b';' => self.size = b - b'8',
                        0x60..=0x64 | 0x68..=0x6c | 0x70..=0x74 => self.style = b & 7,
                        0x65..=0x67 | 0x6d..=0x6f | 0x75..=0x77 => self.style = 0,
                        _ => {}
                    }
                    continue;
                }
                Esc::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.esc = Esc::None;
                        if let Some(TekOut::ToVt(_)) = self.csi_done(b) {
                            out.push(TekOut::ToVt(i + 1));
                            return out;
                        }
                    } else if self.csi.len() < 64 {
                        self.csi.push(b);
                    }
                    continue;
                }
                Esc::None => {}
            }
            match b {
                0x1b => self.esc = Esc::Esc,
                0x07 => out.push(TekOut::Bell),
                0x18 => {
                    out.push(TekOut::ToVt(i + 1));
                    return out;
                }
                0x1c => self.mode = Mode::Point,
                0x1d => {
                    self.mode = Mode::Graph;
                    self.pen_down = false;
                }
                0x1e => {
                    self.mode = Mode::Incremental;
                    self.inc_pen = false;
                }
                0x1f => self.mode = Mode::Alpha,
                0x0d => {
                    self.mode = Mode::Alpha;
                    self.x = 0.0;
                }
                _ => match self.mode {
                    Mode::Alpha | Mode::Gin => match b {
                        0x08 => self.x = (self.x - Self::cell(self.size).0).max(0.0),
                        0x09 => self.put_char(' '),
                        0x0a => self.newline(),
                        0x0b => self.y = (self.y + Self::cell(self.size).1).min(TEK_H - Self::cell(self.size).1),
                        0x20..=0x7e => self.put_char(b as char),
                        _ => {}
                    },
                    Mode::Graph | Mode::Point => {
                        if let Some((x, y)) = self.address(b) {
                            if self.mode == Mode::Point {
                                self.items.push(Item::Dot { at: (x, y), color: self.color });
                            } else if self.pen_down {
                                self.items.push(Item::Line { a: (self.x, self.y), b: (x, y), style: self.style, color: self.color });
                            }
                            self.pen_down = true;
                            self.x = x;
                            self.y = y;
                            self.dirty = true;
                        }
                    }
                    Mode::Incremental => {
                        let (mut dx, mut dy) = (0.0, 0.0);
                        match b {
                            b' ' => self.inc_pen = false,
                            b'P' => self.inc_pen = true,
                            _ => {
                                if b & 0x04 != 0 {
                                    dy = 4.0;
                                }
                                if b & 0x08 != 0 {
                                    dy = -4.0;
                                }
                                if b & 0x01 != 0 {
                                    dx = 4.0;
                                }
                                if b & 0x02 != 0 {
                                    dx = -4.0;
                                }
                            }
                        }
                        if dx != 0.0 || dy != 0.0 {
                            self.x = (self.x + dx).clamp(0.0, TEK_W - 1.0);
                            self.y = (self.y + dy).clamp(0.0, TEK_H - 1.0);
                            if self.inc_pen {
                                self.items.push(Item::Dot { at: (self.x, self.y), color: self.color });
                                self.dirty = true;
                            }
                        }
                    }
                },
            }
        }
        out
    }
}

// --------------------------------------------------------------------- window

struct TekWin {
    tek: Tek,
    canvas: Rect,
    /// What to do with the screenshot that was asked for.
    shot: Option<Shot>,
    font: Option<(String, f32)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Shot {
    Copy,
    Print,
}

const ANSI: [Color32; 8] = [
    Color32::from_rgb(0, 0, 0),
    Color32::from_rgb(220, 50, 47),
    Color32::from_rgb(60, 200, 80),
    Color32::from_rgb(220, 200, 60),
    Color32::from_rgb(70, 120, 255),
    Color32::from_rgb(220, 80, 220),
    Color32::from_rgb(60, 210, 220),
    Color32::from_rgb(235, 235, 235),
];

pub fn open(app: &mut App) {
    if super::is_open(app, "tek") {
        return;
    }
    let mut tek = Tek::default();
    tek.color_emulation = app.s.ts.on("TEKColorEmulation");
    app.s.tek_active = true;
    app.tools.push(Box::new(TekWin { tek, canvas: Rect::NOTHING, shot: None, font: None }));
}

fn back_to_vt(app: &mut App) {
    app.s.tek_active = false;
    let rest = std::mem::take(&mut app.s.tek_input);
    if !rest.is_empty() {
        app.s.recv_hold.push_front(rest);
    }
}

pub fn close(app: &mut App) {
    back_to_vt(app);
    app.tools.retain(|d| d.id() != "tek");
}

fn with_win(app: &mut App, f: impl FnOnce(&mut TekWin)) {
    let mut tools = std::mem::take(&mut app.tools);
    for d in tools.iter_mut() {
        if let Some(w) = d.as_any().downcast_mut::<TekWin>() {
            f(w);
            break;
        }
    }
    tools.append(&mut app.tools);
    app.tools = tools;
}

/// Commands of the TEK window's menu (also reachable from macros).
pub fn command(app: &mut App, cmd: Cmd) {
    match cmd {
        Cmd::TekExit => close(app),
        Cmd::TekVtWin => back_to_vt(app),
        Cmd::TekClearScreen => with_win(app, |w| w.tek.clear()),
        Cmd::TekCopy | Cmd::TekCopyScreen => with_win(app, |w| w.shot = Some(Shot::Copy)),
        Cmd::TekPrint => with_win(app, |w| w.shot = Some(Shot::Print)),
        Cmd::TekPaste | Cmd::TekPasteCr => {
            if let Some(text) = app.clipboard_text() {
                app.s.paste(&text, cmd == Cmd::TekPasteCr);
            }
        }
        Cmd::TekSetupWindow => super::setup::window(app),
        Cmd::TekSetupFont => super::setup::font_for(app, true),
        _ => {}
    }
}

impl TekWin {
    fn to_screen(&self, p: (f32, f32)) -> egui::Pos2 {
        let s = self.canvas.width() / TEK_W;
        pos2(self.canvas.left() + p.0 * s, self.canvas.bottom() - p.1 * s)
    }

    fn from_screen(&self, p: egui::Pos2) -> (f32, f32) {
        let s = TEK_W / self.canvas.width().max(1.0);
        ((p.x - self.canvas.left()) * s, (self.canvas.bottom() - p.y) * s)
    }

    fn paint(&self, ui: &Ui, fg: Color32, bg: Color32) {
        let painter = ui.painter_at(self.canvas);
        painter.rect_filled(self.canvas, 0.0, bg);
        let scale = self.canvas.width() / TEK_W;
        let color = |c: u8| if c == 0 { fg } else { ANSI[(c as usize - 1) & 7] };
        let family = match &self.font {
            Some((name, _)) if !name.is_empty() => egui::FontFamily::Name(name.as_str().into()),
            _ => egui::FontFamily::Monospace,
        };
        let known = ui.ctx().fonts(|f| f.families().contains(&family));
        let family = if known { family } else { egui::FontFamily::Monospace };
        for it in &self.tek.items {
            match it {
                Item::Line { a, b, style, color: c } => {
                    let (a, b) = (self.to_screen(*a), self.to_screen(*b));
                    let stroke = Stroke::new(1.0, color(*c));
                    let (dash, gap) = match style {
                        1 => (1.0, 3.0),
                        2 => (6.0, 3.0),
                        3 => (4.0, 4.0),
                        4 => (9.0, 4.0),
                        _ => (0.0, 0.0),
                    };
                    if dash == 0.0 {
                        painter.line_segment([a, b], stroke);
                    } else {
                        painter.extend(egui::Shape::dashed_line(&[a, b], stroke, dash, gap));
                    }
                }
                Item::Dot { at, color: c } => {
                    let p = self.to_screen(*at);
                    painter.rect_filled(Rect::from_center_size(p, Vec2::splat(1.5)), 0.0, color(*c));
                }
                Item::Text { at, c, size, color: col } => {
                    let (_, ch) = Tek::cell(*size);
                    let p = self.to_screen(*at);
                    painter.text(
                        p,
                        egui::Align2::LEFT_BOTTOM,
                        c,
                        FontId::new((ch * scale * 0.82).max(5.0), family.clone()),
                        color(*col),
                    );
                }
            }
        }
    }

    fn menu(&mut self, ui: &mut Ui, app: &mut App) -> Option<Cmd> {
        let cmd = std::cell::Cell::new(None);
        let item = |ui: &mut Ui, key: &str, def: &str, c: Cmd| {
            if ui.button(tl(key, def)).clicked() {
                cmd.set(Some(c));
                ui.close();
            }
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button(tl("TEKMENU_FILE", "&File"), |ui| {
                item(ui, "TEKMENU_FILE_PRINT", "&Print...", Cmd::TekPrint);
                item(ui, "TEKMENU_FILE_EXIT", "E&xit", Cmd::TekExit);
            });
            ui.menu_button(tl("TEKMENU_EDIT", "&Edit"), |ui| {
                item(ui, "TEKMENU_EDIT_COPY", "&Copy", Cmd::TekCopy);
                item(ui, "TEKMENU_EDIT_COPYSCREEN", "Copy &screen", Cmd::TekCopyScreen);
                item(ui, "TEKMENU_EDIT_PASTE", "&Paste", Cmd::TekPaste);
                item(ui, "TEKMENU_EDIT_PASTECR", "Paste<C&R>", Cmd::TekPasteCr);
                item(ui, "TEKMENU_EDIT_CLSCREEN", "C&lear screen", Cmd::TekClearScreen);
            });
            ui.menu_button(tl("TEKMENU_SETUP", "&Setup"), |ui| {
                item(ui, "TEKMENU_SETUP_WINDOW", "&Window...", Cmd::TekSetupWindow);
                item(ui, "TEKMENU_SETUP_FONT", "&Font...", Cmd::TekSetupFont);
            });
            if ui.button(tl("TEKMENU_VTWIN", "VT-Wind&ow")).clicked() {
                cmd.set(Some(Cmd::TekVtWin));
            }
            ui.menu_button(tl("TEKMENU_HELP", "&Help"), |ui| {
                if ui.button(tl("TEKMENU_HELP_INDEX", "&Index")).clicked() {
                    crate::help::open(app, "menutek/index.html");
                    ui.close();
                }
            });
        });
        cmd.get()
    }

    fn keys(&mut self, ui: &Ui, app: &mut App, hover: Option<(f32, f32)>) {
        let mut out: Vec<u8> = Vec::new();
        ui.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Text(t) => out.extend_from_slice(t.as_bytes()),
                    egui::Event::Key { key, pressed: true, modifiers, .. } => {
                        use egui::Key::*;
                        match key {
                            Enter => out.push(b'\r'),
                            Backspace => out.push(if app.s.ts.on("BackspaceKey") { 0x7f } else { 0x08 }),
                            Tab => out.push(b'\t'),
                            Escape => out.push(0x1b),
                            k if modifiers.ctrl && !modifiers.alt => {
                                let n = k.name();
                                if n.len() == 1 && n.as_bytes()[0].is_ascii_alphabetic() {
                                    out.push(n.as_bytes()[0] & 0x1f);
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        });
        if out.is_empty() {
            return;
        }
        if self.tek.gin() {
            let (x, y) = hover.unwrap_or((self.tek.x, self.tek.y));
            self.tek.gin_report(Some(out[0]), x, y, true);
        } else {
            app.s.send_bytes(&out);
        }
    }
}

impl Dialog for TekWin {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "tek"
    }

    fn title(&self) -> String {
        "Hatoba - TEK".into()
    }

    fn size(&self) -> Vec2 {
        Vec2::new(760.0, 760.0 * TEK_H / TEK_W + 60.0)
    }

    fn resizable(&self) -> bool {
        true
    }

    fn escape_closes(&self) -> bool {
        false
    }

    fn cancelled(&mut self, app: &mut App) {
        back_to_vt(app);
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        // input from the host
        if !app.s.tek_active {
            app.s.tek_active = true;
        }
        let data = std::mem::take(&mut app.s.tek_input);
        let mut to_vt = false;
        if !data.is_empty() {
            for o in self.tek.feed(&data) {
                match o {
                    TekOut::Bell => crate::sound::beep(&app.s.ts),
                    TekOut::HardCopy => self.shot = Some(Shot::Print),
                    TekOut::ToVt(n) => {
                        app.s.tek_input = data[n.min(data.len())..].to_vec();
                        to_vt = true;
                    }
                }
            }
        }
        if !self.tek.reply.is_empty() {
            let r = std::mem::take(&mut self.tek.reply);
            app.s.send_raw(&r);
        }
        self.font = app.s.ts.font("TEKFont").map(|f| (f.name, f.size));

        if let Some(cmd) = self.menu(ui, app) {
            if cmd == Cmd::TekExit {
                back_to_vt(app);
                return false;
            }
            if matches!(cmd, Cmd::TekCopy | Cmd::TekCopyScreen) {
                self.shot = Some(Shot::Copy);
            } else if cmd == Cmd::TekPrint {
                self.shot = Some(Shot::Print);
            } else if cmd == Cmd::TekClearScreen {
                self.tek.clear();
            } else if cmd == Cmd::TekVtWin {
                ui.ctx().send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
            } else {
                command(app, cmd);
            }
        }

        // the picture keeps the 4014's aspect ratio
        let avail = ui.available_rect_before_wrap();
        let scale = (avail.width() / TEK_W).min(avail.height() / TEK_H);
        self.canvas = Rect::from_center_size(avail.center(), Vec2::new(TEK_W, TEK_H) * scale);
        let resp = ui.allocate_rect(avail, Sense::click());
        let (fg, bg) = app.s.term.colors.tek;
        ui.painter().rect_filled(avail, 0.0, c32(bg));
        self.paint(ui, c32(fg), c32(bg));
        let hover = resp.hover_pos().filter(|p| self.canvas.contains(*p)).map(|p| self.from_screen(p));
        if self.tek.gin() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            if let Some(p) = resp.hover_pos().filter(|p| self.canvas.contains(*p)) {
                let st = Stroke::new(1.0, c32(fg).gamma_multiply(0.6));
                let painter = ui.painter_at(self.canvas);
                painter.line_segment([pos2(self.canvas.left(), p.y), pos2(self.canvas.right(), p.y)], st);
                painter.line_segment([pos2(p.x, self.canvas.top()), pos2(p.x, self.canvas.bottom())], st);
            }
            let code = app.s.ts.int_or("TEKGINMouseCode", 32).clamp(0, 255) as u8;
            let button = if resp.clicked() {
                Some(0)
            } else if resp.middle_clicked() {
                Some(1)
            } else if resp.secondary_clicked() {
                Some(2)
            } else {
                None
            };
            if let (Some(b), Some((x, y))) = (button, hover) {
                self.tek.gin_report(Some(code.wrapping_add(b)), x, y, true);
            }
        }
        self.keys(ui, app, hover);
        if !self.tek.reply.is_empty() {
            let r = std::mem::take(&mut self.tek.reply);
            app.s.send_raw(&r);
        }

        // copy / print through a screenshot of this window
        if let Some(kind) = self.shot {
            let image = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            match image {
                Some(img) => {
                    self.shot = None;
                    let ppp = ui.ctx().pixels_per_point();
                    let region = img.region(&self.canvas, Some(ppp));
                    let (w, h) = (region.width(), region.height());
                    let rgba: Vec<u8> = region.pixels.iter().flat_map(|c| c.to_array()).collect();
                    match kind {
                        Shot::Copy => app.set_clipboard_image(w, h, rgba),
                        Shot::Print => {
                            let path = crate::settings::runtime_dir().join(format!("tek-{}.png", std::process::id()));
                            let ok = image::save_buffer(&path, &rgba, w as u32, h as u32, image::ColorType::Rgba8).is_ok();
                            let printed = ok
                                && std::process::Command::new("lp")
                                    .arg("-o")
                                    .arg("fit-to-page")
                                    .arg(&path)
                                    .status()
                                    .map(|s| s.success())
                                    .unwrap_or(false);
                            if !printed {
                                app.error_box(&crate::i18n::t("MSG_TEK_PRINT_ERROR", "Printer dose not support graphics"));
                            }
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                }
                None => {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                    ui.ctx().request_repaint();
                }
            }
        }
        if to_vt {
            back_to_vt(app);
            ui.ctx().send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 bit address as a host sends it.
    fn addr(x: u32, y: u32) -> [u8; 4] {
        [0x20 | (y >> 5) as u8, 0x60 | (y & 31) as u8, 0x20 | (x >> 5) as u8, 0x40 | (x & 31) as u8]
    }

    #[test]
    fn vectors() {
        let mut t = Tek::default();
        let mut d = vec![0x1d];
        d.extend_from_slice(&addr(100, 200));
        d.extend_from_slice(&addr(300, 400));
        d.extend_from_slice(&addr(300, 50));
        assert!(t.feed(&d).is_empty());
        assert_eq!(
            t.items,
            [
                Item::Line { a: (400.0, 800.0), b: (1200.0, 1600.0), style: 0, color: 0 },
                Item::Line { a: (1200.0, 1600.0), b: (1200.0, 200.0), style: 0, color: 0 },
            ]
        );
    }

    #[test]
    fn short_addresses_reuse_bytes() {
        let mut t = Tek::default();
        let mut d = vec![0x1d];
        d.extend_from_slice(&addr(100, 200));
        // only Lo-X changes
        d.push(0x40 | 7);
        t.feed(&d);
        assert_eq!(t.items, [Item::Line { a: (400.0, 800.0), b: ((96 + 7) as f32 * 4.0, 800.0), style: 0, color: 0 }]);
    }

    #[test]
    fn twelve_bit_extra_byte() {
        let mut t = Tek::default();
        // Hi-Y, extra (y low 2 bits = 3, x low 2 bits = 1), Lo-Y, Hi-X, Lo-X
        t.feed(&[0x1d, 0x20 | 1, 0x60 | 0b1101, 0x60 | 2, 0x20 | 3, 0x40 | 4]);
        assert_eq!((t.x, t.y), (((3 << 7) | (4 << 2) | 1) as f32, ((1 << 7) | (2 << 2) | 3) as f32));
    }

    #[test]
    fn text_clear_and_exit() {
        let mut t = Tek::default();
        assert!(t.feed(b"AB\r\nC").is_empty());
        assert_eq!(t.items.len(), 3);
        t.feed(b"\x1b\x0c");
        assert!(t.items.is_empty());
        assert_eq!(t.feed(b"x\x1b\x03rest"), [TekOut::ToVt(3)]);
        assert_eq!(t.feed(b"\x18more"), [TekOut::ToVt(1)]);
        assert_eq!(t.feed(b"\x1b[?38lvt"), [TekOut::ToVt(6)]);
    }

    #[test]
    fn gin_report_format() {
        let mut t = Tek::default();
        t.feed(b"\x1b\x1a");
        assert!(t.gin());
        t.gin_report(Some(b'a'), 400.0, 800.0, true);
        assert_eq!(t.reply, [b'a', 0x20 | 3, 0x20 | 4, 0x20 | 6, 0x20 | 8, b'\r']);
        assert!(!t.gin());
    }
}
