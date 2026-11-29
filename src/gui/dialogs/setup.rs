//! The dialogs of the Setup menu: Terminal, Window, Font, Keyboard,
//! Serial port, TCP/IP, General and Setup directory.

use super::{ok_cancel, Dialog};
use crate::comm::serial::{list_ports, PortInfo};
use crate::comm::{Ctl, SerialCfg, Target};
use crate::gui::theme::c32;
use crate::gui::widgets as w;
use crate::gui::{fonts, App};
use crate::i18n::{self, t, tl};
use crate::settings::Rgb;
use crate::term::TERM_IDS;
use eframe::egui::{self, RichText, Ui, Vec2};

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn index_of(items: &[&str], value: &str) -> usize {
    items.iter().position(|i| i.eq_ignore_ascii_case(value.trim())).unwrap_or(0)
}

// ---------------------------------------------------------------- terminal

struct TerminalDlg {
    cols: String,
    rows: String,
    is_win: bool,
    auto_resize: bool,
    cr_recv: usize,
    cr_send: usize,
    term_id: usize,
    local_echo: bool,
    answerback: String,
    auto_switch: bool,
}

const CR_RECV: [&str; 4] = ["CR", "CRLF", "LF", "AUTO"];
const CR_SEND: [&str; 3] = ["CR", "CRLF", "LF"];

pub fn terminal(app: &mut App) {
    let ts = &app.s.ts;
    let id = app.s.term.cfg.terminal_id;
    app.dialogs.push(Box::new(TerminalDlg {
        cols: app.s.term.cols.to_string(),
        rows: app.s.term.rows.to_string(),
        is_win: ts.on("TermIsWin"),
        auto_resize: ts.on("AutoWinResize"),
        cr_recv: index_of(&CR_RECV, ts.str("CRReceive")),
        cr_send: index_of(&CR_SEND, ts.str("CRSend")),
        term_id: TERM_IDS.iter().position(|x| x.1 == id).unwrap_or(0),
        local_echo: app.s.local_echo,
        answerback: ts.str("Answerback").to_owned(),
        auto_switch: ts.on("AutoWinSwitch"),
    }));
}

impl Dialog for TerminalDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "setup-terminal"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("DLG_TERM_TITLE", "Terminal"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(500.0, 330.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.columns(2, |c| {
            w::group(&mut c[0], &p, &tl("DLG_TERM_WIDTHLABEL", "&Terminal size"), |ui| {
                ui.horizontal(|ui| {
                    w::number_field(ui, &mut self.cols, 52.0);
                    ui.label("x");
                    w::number_field(ui, &mut self.rows, 52.0);
                });
                w::checkbox(ui, &p, &mut self.is_win, tl("DLG_TERM_ISWIN", "Term &size = win size"));
                w::checkbox(ui, &p, &mut self.auto_resize, tl("DLG_TERM_RESIZE", "Auto &window resize"));
            });
            w::group(&mut c[1], &p, &t("DLG_TERM_NEWLINE", "New-line"), |ui| {
                w::row(ui, &tl("DLG_TERM_CRRCV", "&Receive:"), 70.0, |ui| {
                    w::combo(ui, "crrecv", &mut self.cr_recv, &strings(&["CR", "CR+LF", "LF", "AUTO"]), 90.0);
                });
                w::row(ui, &tl("DLG_TERM_CRSEND", "Trans&mit:"), 70.0, |ui| {
                    w::combo(ui, "crsend", &mut self.cr_send, &strings(&["CR", "CR+LF", "LF"]), 90.0);
                });
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(tl("DLG_TERM_ID", "Terminal &ID:"));
            let ids: Vec<String> = TERM_IDS.iter().map(|x| x.0.to_owned()).collect();
            w::combo(ui, "termid", &mut self.term_id, &ids, 90.0);
            ui.add_space(14.0);
            w::checkbox(ui, &p, &mut self.local_echo, tl("DLG_TERM_LOCALECHO", "&Local echo"));
        });
        ui.horizontal(|ui| {
            ui.label(tl("DLG_TERM_ANSBACK", "&Answerback:"));
            w::text_field(ui, &mut self.answerback, 180.0);
        });
        w::checkbox(ui, &p, &mut self.auto_switch, tl("DLG_TERM_AUTOSWITCH", "A&uto switch (VT<->TEK)"));
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-terminal.html"), app);
        if ok {
            let cols = self.cols.trim().parse::<usize>().unwrap_or(80).clamp(1, 1000);
            let rows = self.rows.trim().parse::<usize>().unwrap_or(24).clamp(1, 500);
            let ts = &mut app.s.ts;
            ts.set_ints("TerminalSize", &[cols as i64, rows as i64]);
            ts.set_on("TermIsWin", self.is_win);
            ts.set_on("AutoWinResize", self.auto_resize);
            ts.set("CRReceive", CR_RECV[self.cr_recv]);
            ts.set("CRSend", CR_SEND[self.cr_send]);
            ts.set("TerminalID", TERM_IDS[self.term_id].0);
            ts.set_on("LocalEcho", self.local_echo);
            ts.set("Answerback", self.answerback.clone());
            ts.set_on("AutoWinSwitch", self.auto_switch);
            app.s.local_echo = self.local_echo;
            if (cols, rows) != (app.s.term.cols, app.s.term.rows) {
                app.s.resize(cols, rows, 0, 0);
            }
            app.needs_refit = true;
            return false;
        }
        !cancel
    }
}

// ------------------------------------------------------------------ window

const ATTR_KEYS: [&str; 6] = [
    "VTColor",
    "VTBoldColor",
    "VTBlinkColor",
    "VTReverseColor",
    "URLColor",
    "VTUnderlineColor",
];

struct WindowDlg {
    title: String,
    cursor: usize,
    hide_title: bool,
    hide_menu: bool,
    bold_font: bool,
    pc_bold: bool,
    aixterm: bool,
    xterm256: bool,
    scroll: bool,
    scroll_lines: String,
    colors: [(Rgb, Rgb); 6],
    attr: usize,
    edit_bg: bool,
    always_bg: bool,
}

pub fn window(app: &mut App) {
    let ts = &app.s.ts;
    let mut colors = [(Rgb(0, 0, 0), Rgb(0, 0, 0)); 6];
    for (i, k) in ATTR_KEYS.iter().enumerate() {
        colors[i] = ts.color_pair(k);
    }
    app.dialogs.push(Box::new(WindowDlg {
        title: ts.str("Title").to_owned(),
        cursor: index_of(&["block", "vertical", "horizontal"], ts.str("CursorShape")),
        hide_title: ts.on("HideTitle"),
        hide_menu: ts.on("PopupMenu"),
        bold_font: ts.on("EnableBold"),
        pc_bold: ts.on("PcBoldColor"),
        aixterm: ts.on("Aixterm16Color"),
        xterm256: ts.on("Xterm256Color"),
        scroll: ts.on("EnableScrollBuff"),
        scroll_lines: ts.str("ScrollBuffSize").to_owned(),
        colors,
        attr: 0,
        edit_bg: false,
        always_bg: ts.on("UseNormalBGColor"),
    }));
}

impl Dialog for WindowDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "setup-window"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("DLG_WIN_TITLE", "Window"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(560.0, 520.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        w::row(ui, &tl("DLG_WIN_TITLELABEL", "&Title:"), 60.0, |ui| {
            w::text_field(ui, &mut self.title, 420.0);
        });
        ui.columns(2, |c| {
            w::group(&mut c[0], &p, &t("DLG_WIN_CURSOR", "Cursor shape"), |ui| {
                w::radio(ui, &p, &mut self.cursor, 0, tl("DLG_WIN_BLOCK", "B&lock"));
                w::radio(ui, &p, &mut self.cursor, 1, tl("DLG_WIN_VERT", "&Vertical line"));
                w::radio(ui, &p, &mut self.cursor, 2, tl("DLG_WIN_HORZ", "H&orizontal line"));
            });
            let ui = &mut c[1];
            ui.add_space(18.0);
            w::checkbox(ui, &p, &mut self.hide_title, tl("DLG_WIN_HIDETITLE", "H&ide title bar"));
            w::checkbox(ui, &p, &mut self.hide_menu, tl("DLG_WIN_HIDEMENU", "Hide &menu bar"));
            w::checkbox(ui, &p, &mut self.bold_font, tl("DLG_WIN_BOLDFONT", "Enable bol&d font"));
            ui.horizontal(|ui| {
                w::checkbox(ui, &p, &mut self.scroll, tl("DLG_WIN_SCROLL1", "&Scroll buffer:"));
                ui.add_enabled_ui(self.scroll, |ui| {
                    w::number_field(ui, &mut self.scroll_lines, 64.0);
                    ui.label(tl("DLG_WIN_SCROLL3", "li&nes"));
                });
            });
        });
        w::group(ui, &p, &tl("DLG_WIN_COLOREMU", "&Color emulation"), |ui| {
            ui.horizontal_wrapped(|ui| {
                w::checkbox(ui, &p, &mut self.pc_bold, tl("DLG_WIN_PCBOLD16", "&16 Colors (PC style)"));
                w::checkbox(ui, &p, &mut self.aixterm, tl("DLG_WIN_AIXTERM16", "1&6 Colors (aixterm style)"));
                w::checkbox(ui, &p, &mut self.xterm256, tl("DLG_WIN_XTERM256", "&256 Colors (xterm style)"));
            });
        });
        w::group(ui, &p, &t("DLG_WIN_COLOR", "Color"), |ui| {
            ui.horizontal(|ui| {
                ui.label(tl("DLG_WIN_ATTRIB", "&Attribute"));
                let names = vec![
                    t("DLG_WIN_NORMAL", "Normal"),
                    t("DLG_WIN_BOLD", "Bold"),
                    t("DLG_WIN_BLINK", "Blink"),
                    t("DLG_WIN_REVERSEATTR", "Reverse"),
                    t("DLG_WIN_URL", "URL"),
                    t("DLG_WIN_UNDERLINE", "Underline"),
                ];
                w::combo(ui, "win-attr", &mut self.attr, &names, 120.0);
                w::radio(ui, &p, &mut self.edit_bg, false, tl("DLG_WIN_TEXT", "Te&xt"));
                w::radio(ui, &p, &mut self.edit_bg, true, tl("DLG_WIN_BG", "Bac&kground"));
                if w::small_button(ui, &tl("DLG_WIN_SWAP_COLORS", "S&wap colors")).clicked() {
                    let c = &mut self.colors[self.attr];
                    std::mem::swap(&mut c.0, &mut c.1);
                }
            });
            let pair = self.colors[self.attr];
            let mut c = if self.edit_bg { pair.1 } else { pair.0 };
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    for (label, v) in [("R:", &mut c.0), ("G:", &mut c.1), ("B:", &mut c.2)] {
                        ui.horizontal(|ui| {
                            ui.label(label);
                            let mut x = *v as i32;
                            ui.add(egui::Slider::new(&mut x, 0..=255));
                            *v = x as u8;
                        });
                    }
                });
                if self.edit_bg {
                    self.colors[self.attr].1 = c;
                } else {
                    self.colors[self.attr].0 = c;
                }
                ui.add_space(8.0);
                // sample in the terminal font
                let (fg, bg) = self.colors[self.attr];
                let (rect, _) = ui.allocate_exact_size(Vec2::new(150.0, 74.0), egui::Sense::hover());
                ui.painter().rect(
                    rect,
                    egui::CornerRadius::same(6),
                    c32(if self.attr == 0 || !self.always_bg { bg } else { self.colors[0].1 }),
                    egui::Stroke::new(1.0, p.border),
                    egui::StrokeKind::Inside,
                );
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "ABC abc 123",
                    egui::FontId::monospace(15.0),
                    c32(fg),
                );
            });
            w::checkbox(ui, &p, &mut self.always_bg, tl("DLG_WIN_ALWAYSBG", "Always &use Normal text's BG"));
        });
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-window.html"), app);
        if ok {
            let ts = &mut app.s.ts;
            ts.set("Title", self.title.clone());
            ts.set("CursorShape", ["block", "vertical", "horizontal"][self.cursor]);
            ts.set_on("HideTitle", self.hide_title);
            ts.set_on("PopupMenu", self.hide_menu);
            ts.set_on("EnableBold", self.bold_font);
            ts.set_on("PcBoldColor", self.pc_bold);
            ts.set_on("Aixterm16Color", self.aixterm);
            ts.set_on("Xterm256Color", self.xterm256);
            ts.set_on("EnableScrollBuff", self.scroll);
            if let Ok(n) = self.scroll_lines.trim().parse::<i64>() {
                ts.set_int("ScrollBuffSize", n.clamp(0, 500_000));
            }
            for (i, k) in ATTR_KEYS.iter().enumerate() {
                ts.set_color_pair(k, self.colors[i].0, self.colors[i].1);
            }
            ts.set_on("UseNormalBGColor", self.always_bg);
            app.needs_refit = true;
            return false;
        }
        !cancel
    }
}

// -------------------------------------------------------------------- font

struct FontDlg {
    families: Vec<String>,
    all: bool,
    sel: String,
    size: f32,
    filter: String,
    original: (String, f32),
    tek: bool,
}

pub fn font(app: &mut App) {
    font_for(app, false);
}

pub fn font_for(app: &mut App, tek: bool) {
    let (family, size) = if tek {
        match app.s.ts.font("TEKFont") {
            Some(f) => (f.name, f.size),
            None => (app.view.fonts.family.clone(), app.view.font_size),
        }
    } else {
        (app.view.fonts.family.clone(), app.view.font_size)
    };
    app.dialogs.push(Box::new(FontDlg {
        families: fonts::catalog().families(true),
        all: false,
        sel: family.clone(),
        size,
        filter: String::new(),
        original: (family, size),
        tek,
    }));
}

impl Dialog for FontDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "setup-font"
    }

    fn title(&self) -> String {
        "Hatoba: Font".into()
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 470.0)
    }

    fn cancelled(&mut self, app: &mut App) {
        if !self.tek {
            app.pending_font = Some(self.original.clone());
        }
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.horizontal(|ui| {
            ui.label("Filter:");
            w::text_field(ui, &mut self.filter, 200.0);
            if w::checkbox(ui, &p, &mut self.all, "List proportional fonts").changed() {
                self.families = fonts::catalog().families(!self.all);
            }
            if w::small_button(ui, "Add font file...").clicked() {
                app.pick(
                    crate::gui::PickKind::Open,
                    "Add a font file (for example lucon.ttf, Lucida Console)",
                    None,
                    None,
                    &[("Fonts", &["ttf", "otf", "ttc", "TTF", "OTF", "TTC"]), ("all files", &["*"])],
                    |app, path| match fonts::add_font_file(&path) {
                        Ok(names) => {
                            let first = names[0].clone();
                            for d in app.dialogs.iter_mut() {
                                if let Some(x) = d.as_any().downcast_mut::<FontDlg>() {
                                    // show it even if it is not fixed pitch
                                    x.families = fonts::catalog().families(!x.all);
                                    if !x.families.contains(&first) {
                                        x.all = true;
                                        x.families = fonts::catalog().families(false);
                                    }
                                    x.sel = first.clone();
                                    x.filter.clear();
                                }
                            }
                            if !app.dialogs.iter().any(|d| d.id() == "setup-font") {
                                app.pending_font = Some((first.clone(), app.view.font_size));
                            }
                            app.toast("Font added", &names.join(", "), false);
                        }
                        Err(e) => app.error_box(&e),
                    },
                );
            }
        });
        let before = (self.sel.clone(), self.size);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(330.0);
                w::list_frame(ui, &p, "font-list", 250.0, |ui| {
                    let f = self.filter.to_lowercase();
                    for name in &self.families {
                        if !f.is_empty() && !name.to_lowercase().contains(&f) {
                            continue;
                        }
                        if w::list_item(ui, &p, *name == self.sel, name).clicked() {
                            self.sel = name.clone();
                        }
                    }
                });
            });
            ui.vertical(|ui| {
                ui.label("Size (pixels):");
                let mut s = self.size as i32;
                ui.add(egui::DragValue::new(&mut s).range(6..=96));
                self.size = s as f32;
                w::list_frame(ui, &p, "font-sizes", 196.0, |ui| {
                    for sz in [9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 20, 22, 24, 28, 32, 36, 48] {
                        if w::list_item(ui, &p, sz == s, &sz.to_string()).clicked() {
                            self.size = sz as f32;
                        }
                    }
                });
            });
        });
        // the terminal itself is the preview
        if !self.tek && before != (self.sel.clone(), self.size) {
            app.pending_font = Some((self.sel.clone(), self.size));
        }
        ui.label(w::dim(format!("{}  {} px", self.sel, self.size as i32), &p));
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-font.html"), app);
        if ok {
            let spec = crate::settings::FontSpec {
                name: self.sel.clone(),
                size: self.size,
                charset: 1,
            };
            if self.tek {
                app.s.ts.set("TEKFont", spec.to_ini());
            } else {
                app.s.ts.set("VTFont", spec.to_ini());
                app.pending_font = Some((self.sel.clone(), self.size));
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

// ---------------------------------------------------------------- keyboard

struct KeyboardDlg {
    bs_del: bool,
    del_del: bool,
    meta: usize,
    meta8: usize,
    no_keypad: bool,
    no_cursor: bool,
}

pub fn keyboard(app: &mut App) {
    let ts = &app.s.ts;
    app.dialogs.push(Box::new(KeyboardDlg {
        bs_del: ts.str("BSKey").eq_ignore_ascii_case("DEL"),
        del_del: ts.on("DeleteKey"),
        meta: index_of(&["off", "on", "left", "right"], ts.str("MetaKey")),
        meta8: index_of(&["off", "raw", "text"], ts.str("Meta8Bit")),
        no_keypad: ts.on("DisableAppKeypad"),
        no_cursor: ts.on("DisableAppCursor"),
    }));
}

impl Dialog for KeyboardDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "setup-keyboard"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("DLG_KEYB_TITLE", "Keyboard"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(430.0, 330.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        w::group(ui, &p, &t("DLG_KEYB_TRANSMIT", "Transmit DEL by:"), |ui| {
            ui.horizontal(|ui| {
                w::checkbox(ui, &p, &mut self.bs_del, tl("DLG_KEYB_BS", "&Backspace key"));
                w::checkbox(ui, &p, &mut self.del_del, tl("DLG_KEYB_DEL", "&Delete key"));
            });
        });
        w::row(ui, &tl("DLG_KEYB_META", "&Meta key:"), 130.0, |ui| {
            let items = vec![
                t("DLG_KEYB_META_OFF", "off"),
                t("DLG_KEYB_META_ON", "on"),
                t("DLG_KEYB_META_LEFT", "left"),
                t("DLG_KEYB_META_RIGHT", "right"),
            ];
            w::combo(ui, "meta", &mut self.meta, &items, 100.0);
        });
        w::row(ui, "Meta key sets MSB:", 130.0, |ui| {
            w::combo(ui, "meta8", &mut self.meta8, &strings(&["off", "raw", "text"]), 100.0);
        });
        w::group(ui, &p, &t("DLG_KEYB_DISABLE", "Disabled mode:"), |ui| {
            ui.horizontal(|ui| {
                w::checkbox(ui, &p, &mut self.no_keypad, tl("DLG_KEYB_APPKEY", "&Application Keypad"));
                w::checkbox(ui, &p, &mut self.no_cursor, tl("DLG_KEYB_APPCUR", "Application &Cursor"));
            });
        });
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-keyboard.html"), app);
        if ok {
            let ts = &mut app.s.ts;
            ts.set("BSKey", if self.bs_del { "DEL" } else { "BS" });
            ts.set_on("DeleteKey", self.del_del);
            ts.set("MetaKey", ["off", "on", "left", "right"][self.meta]);
            ts.set("Meta8Bit", ["off", "raw", "text"][self.meta8]);
            ts.set_on("DisableAppKeypad", self.no_keypad);
            ts.set_on("DisableAppCursor", self.no_cursor);
            app.s.term.bs_key_bs = None;
            return false;
        }
        !cancel
    }
}

// ------------------------------------------------------------------ serial

const BAUDS: [&str; 20] = [
    "110", "300", "600", "1200", "2400", "4800", "9600", "14400", "19200", "38400", "57600", "115200", "230400",
    "460800", "921600", "1000000", "1500000", "2000000", "3000000", "4000000",
];
const PARITY: [&str; 5] = ["none", "odd", "even", "mark", "space"];
const FLOW: [&str; 4] = ["x", "rtscts", "dsrdtr", "none"];

struct SerialDlg {
    ports: Vec<PortInfo>,
    port: usize,
    baud: String,
    data: usize,
    parity: usize,
    stop: usize,
    flow: usize,
    delay_char: String,
    delay_line: String,
}

pub fn serial(app: &mut App) {
    let ts = &app.s.ts;
    let ports = list_ports();
    let cur = match &app.s.target {
        Some(Target::Serial { device }) => device.clone(),
        _ => app.default_serial_device(),
    };
    let flow = match ts.str("FlowCtrl").to_ascii_lowercase().as_str() {
        "x" => 0,
        "hard" | "rtscts" => 1,
        "dsrdtr" => 2,
        _ => 3,
    };
    app.dialogs.push(Box::new(SerialDlg {
        port: ports.iter().position(|p| p.device == cur).unwrap_or(0),
        ports,
        baud: ts.str("BaudRate").to_owned(),
        data: if ts.int("DataBit") == 7 { 0 } else { 1 },
        parity: index_of(&PARITY, ts.str("Parity")),
        stop: if ts.str("StopBit").trim() == "2" { 1 } else { 0 },
        flow,
        delay_char: ts.str("DelayPerChar").to_owned(),
        delay_line: ts.str("DelayPerLine").to_owned(),
    }));
}

impl Dialog for SerialDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "setup-serial"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("DLG_SERIAL_TITLE", "Serial port"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(470.0, 400.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let lw = 110.0;
        w::row(ui, &tl("DLG_SERIAL_PORT", "&Port:"), lw, |ui| {
            if self.ports.is_empty() {
                ui.label(w::dim("No serial port found", &p));
            } else {
                let items: Vec<String> = self
                    .ports
                    .iter()
                    .map(|x| {
                        if x.description.is_empty() {
                            x.device.clone()
                        } else {
                            format!("{}: {}", x.device, x.description)
                        }
                    })
                    .collect();
                w::combo(ui, "ser-port", &mut self.port, &items, 290.0);
            }
        });
        w::row(ui, &tl("DLG_SERIAL_BAUD", "Sp&eed:"), lw, |ui| {
            let r = w::combo_edit(ui, "ser-baud", &mut self.baud, &strings(&BAUDS), 150.0);
            if r.changed() {
                self.baud.retain(|c| c.is_ascii_digit());
            }
        });
        w::row(ui, &tl("DLG_SERIAL_DATA", "&Data:"), lw, |ui| {
            w::combo(ui, "ser-data", &mut self.data, &strings(&["7 bit", "8 bit"]), 150.0);
        });
        w::row(ui, &tl("DLG_SERIAL_PARITY", "P&arity:"), lw, |ui| {
            w::combo(ui, "ser-parity", &mut self.parity, &strings(&PARITY), 150.0);
        });
        w::row(ui, &tl("DLG_SERIAL_STOP", "&Stop bits:"), lw, |ui| {
            w::combo(ui, "ser-stop", &mut self.stop, &strings(&["1 bit", "2 bit"]), 150.0);
        });
        w::row(ui, &tl("DLG_SERIAL_FLOW", "&Flow control:"), lw, |ui| {
            w::combo(
                ui,
                "ser-flow",
                &mut self.flow,
                &strings(&["Xon/Xoff", "RTS/CTS", "DSR/DTR", "none"]),
                150.0,
            );
        });
        w::group(ui, &p, &t("DLG_SERIAL_DELAY", "Transmit delay"), |ui| {
            ui.horizontal(|ui| {
                w::number_field(ui, &mut self.delay_char, 60.0);
                ui.label(tl("DLG_SERIAL_DELAYCHAR", "msec/&char"));
                ui.add_space(12.0);
                w::number_field(ui, &mut self.delay_line, 60.0);
                ui.label(tl("DLG_SERIAL_DELAYLINE", "msec/&line"));
            });
        });
        let device = self.ports.get(self.port).map(|x| x.device.clone());
        let current = match &app.s.target {
            Some(Target::Serial { device }) if app.s.conn.is_some() => Some(device.clone()),
            _ => None,
        };
        let other_conn = app.s.conn.is_some() && current.is_none();
        // what OK does depends on the state of the connection
        let ok_label = if other_conn {
            tl("DLG_SERIAL_OK_CONNECTION", "Connect with &New window")
        } else if current.is_some() && current == device {
            tl("DLG_SERIAL_OK_RESET", "&New setting")
        } else if current.is_some() {
            tl("DLG_SERIAL_OK_CLOSEOPEN", "Close and &New open")
        } else {
            tl("DLG_SERIAL_OK_OPEN", "&New open")
        };
        let mut done = None;
        // as a page of Additional settings the values are only stored
        let embed = super::embed_mode();
        match embed {
            super::Embed::Page => return true,
            super::Embed::Commit => done = Some(true),
            super::Embed::Off => w::button_row(ui, |ui| {
                if w::button(ui, &tl("BTN_HELP", "&Help")).clicked() {
                    crate::help::open(app, "menu/setup-serial.html");
                }
                if w::button(ui, &t("BTN_CANCEL", "Cancel")).clicked() {
                    done = Some(false);
                }
                if w::primary_button(ui, &p, &ok_label, true).clicked() {
                    done = Some(true);
                }
            }),
        }
        match done {
            Some(true) => {
                let ts = &mut app.s.ts;
                ts.set("BaudRate", self.baud.trim());
                ts.set("DataBit", if self.data == 0 { "7" } else { "8" });
                ts.set("Parity", PARITY[self.parity]);
                ts.set("StopBit", if self.stop == 1 { "2" } else { "1" });
                ts.set("FlowCtrl", FLOW[self.flow]);
                ts.set("DelayPerChar", self.delay_char.trim());
                ts.set("DelayPerLine", self.delay_line.trim());
                if let Some(dev) = &device {
                    ts.set("ComPortDevice", dev);
                    ts.set_int("ComPort", self.port as i64 + 1);
                }
                let cfg = SerialCfg::from_settings(&app.s.ts);
                let Some(dev) = device else { return false };
                if embed == super::Embed::Commit {
                    // no new connection from the settings page
                    if current.as_deref() == Some(dev.as_str()) {
                        if let Some(c) = &app.s.conn {
                            c.ctl(Ctl::Serial(cfg));
                        }
                    }
                } else if other_conn {
                    let args = vec![
                        format!("/C={dev}"),
                        format!("/BAUD={}", cfg.baud),
                        format!("/CDATABIT={}", cfg.data_bits),
                        format!("/CPARITY={}", PARITY[self.parity]),
                        format!("/CSTOPBIT={}", cfg.stop_bits),
                        format!("/CFLOWCTRL={}", FLOW[self.flow]),
                    ];
                    let _ = crate::util::spawn_self("hatoba", &args);
                } else if current.as_deref() == Some(dev.as_str()) {
                    if let Some(c) = &app.s.conn {
                        c.ctl(Ctl::Serial(cfg));
                    }
                } else {
                    app.s.ts.set("Port", "serial");
                    app.connect(Target::Serial { device: dev });
                }
                false
            }
            Some(false) => false,
            None => true,
        }
    }
}

// ------------------------------------------------------------------ TCP/IP

struct TcpipDlg {
    hosts: Vec<String>,
    sel: usize,
    new_host: String,
    history: bool,
    auto_close: bool,
    port: String,
    telnet: bool,
    term_type: String,
    keepalive: String,
}

pub fn tcpip(app: &mut App) {
    let ts = &app.s.ts;
    app.dialogs.push(Box::new(TcpipDlg {
        hosts: ts.hosts(),
        sel: 0,
        new_host: String::new(),
        history: ts.on("HistoryList"),
        auto_close: ts.on("AutoWinClose"),
        port: {
            let p = ts.str("TCPPort");
            if p.is_empty() { "22".to_owned() } else { p.to_owned() }
        },
        telnet: ts.on("Telnet"),
        term_type: ts.str("TermType").to_owned(),
        keepalive: ts.str("TelKeepAliveInterval").to_owned(),
    }));
}

impl Dialog for TcpipDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "setup-tcpip"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("DLG_TCPIP_TITLE", "TCP/IP"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 480.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.label(tl("DLG_TCPIP_HOSTLIST", "Host &list"));
        ui.horizontal(|ui| {
            w::text_field(ui, &mut self.new_host, 360.0);
            if w::button_enabled(ui, &tl("DLG_TCPIP_ADD", "&Add"), !self.new_host.trim().is_empty()).clicked() {
                let h = self.new_host.trim().to_owned();
                self.hosts.retain(|x| *x != h);
                self.hosts.insert(0, h);
                self.new_host.clear();
                self.sel = 0;
            }
        });
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(370.0);
                w::list_frame(ui, &p, "host-list", 170.0, |ui| {
                    for (i, h) in self.hosts.iter().enumerate() {
                        if w::list_item(ui, &p, i == self.sel, h).clicked() {
                            self.sel = i;
                        }
                    }
                });
            });
            ui.vertical(|ui| {
                let has = self.sel < self.hosts.len();
                if w::button_enabled(ui, &tl("DLG_TCPIP_UP", "&Up"), has && self.sel > 0).clicked() {
                    self.hosts.swap(self.sel, self.sel - 1);
                    self.sel -= 1;
                }
                if w::button_enabled(ui, &tl("DLG_TCPIP_REMOVE", "&Remove"), has).clicked() {
                    self.hosts.remove(self.sel);
                    self.sel = self.sel.min(self.hosts.len().saturating_sub(1));
                }
                if w::button_enabled(ui, &tl("DLG_TCPIP_DOWN", "&Down"), has && self.sel + 1 < self.hosts.len()).clicked() {
                    self.hosts.swap(self.sel, self.sel + 1);
                    self.sel += 1;
                }
            });
        });
        w::checkbox(ui, &p, &mut self.history, tl("DLG_TCPIP_HISTORY", "Add host l&ist when new connection"));
        w::checkbox(ui, &p, &mut self.auto_close, tl("DLG_TCPIP_AUTOCLOSE", "Auto &window close"));
        ui.horizontal(|ui| {
            ui.label(tl("DLG_TCPIP_PORT", "&Port#:"));
            w::number_field(ui, &mut self.port, 60.0);
            ui.add_space(12.0);
            w::checkbox(ui, &p, &mut self.telnet, tl("DLG_TCPIP_TELNET", "T&elnet"));
            ui.add_space(12.0);
            ui.label(tl("DLG_TCPIP_TERMTYPE", "&Term type:"));
            w::text_field(ui, &mut self.term_type, 100.0);
        });
        ui.horizontal(|ui| {
            ui.label(tl("DLG_TCPIP_KEEPALIVE", "&Keep alive on Telnet"));
            w::number_field(ui, &mut self.keepalive, 60.0);
            ui.label(t("DLG_TCPIP_KEEPALIVE_SEC", "Sec"));
        });
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-tcpip.html"), app);
        if ok {
            let ts = &mut app.s.ts;
            ts.ini.set_list("Hosts", "Host", &self.hosts);
            ts.set_on("HistoryList", self.history);
            ts.set_on("AutoWinClose", self.auto_close);
            ts.set("TCPPort", self.port.trim());
            ts.set_on("Telnet", self.telnet);
            ts.set("TermType", self.term_type.trim());
            ts.set("TelKeepAliveInterval", self.keepalive.trim());
            app.s.apply_settings();
            return false;
        }
        !cancel
    }
}

// ----------------------------------------------------------------- general

struct GeneralDlg {
    serial_default: bool,
    langs: Vec<(String, String)>,
    lang: usize,
}

pub fn general(app: &mut App) {
    let ts = &app.s.ts;
    let mut langs = vec![(String::new(), "Automatic (system language)".to_owned())];
    for (_, file, name) in i18n::LANGUAGES {
        if i18n::lang_dir().join(file).is_file() || *file == "en_US.lng" {
            langs.push((format!("lang/{file}"), name.to_string()));
        }
    }
    let cur = ts.str("UILanguageFile").replace('\\', "/").to_ascii_lowercase();
    let cur_file = cur.rsplit('/').next().unwrap_or("").to_owned();
    let lang = langs
        .iter()
        .position(|(f, _)| !f.is_empty() && f.to_ascii_lowercase().ends_with(&cur_file) && !cur_file.is_empty())
        .unwrap_or(0);
    app.dialogs.push(Box::new(GeneralDlg {
        serial_default: ts.str("Port").eq_ignore_ascii_case("serial"),
        langs,
        lang,
    }));
}

impl Dialog for GeneralDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "setup-general"
    }

    fn title(&self) -> String {
        t("DLG_GEN_TITLE", "Hatoba: General setup")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(440.0, 200.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        w::row(ui, &tl("DLG_GEN_PORT", "New &connection default"), 180.0, |ui| {
            w::radio(ui, &p, &mut self.serial_default, false, t("DLG_GEN_PORT_TCPIP", "TCP/IP"));
            w::radio(ui, &p, &mut self.serial_default, true, t("DLG_GEN_PORT_SERIAL", "Serial"));
        });
        w::row(ui, &tl("DLG_GEN_LANG_UI", "UI &Language:"), 180.0, |ui| {
            let items: Vec<String> = self.langs.iter().map(|x| x.1.clone()).collect();
            w::combo(ui, "ui-lang", &mut self.lang, &items, 200.0);
        });
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-general.html"), app);
        if ok {
            let ts = &mut app.s.ts;
            ts.set("Port", if self.serial_default { "serial" } else { "tcpip" });
            ts.set("UILanguageFile", self.langs[self.lang].0.clone());
            i18n::init(&app.s.ts);
            return false;
        }
        !cancel
    }
}

// --------------------------------------------------------- setup directory

struct SetupDirDlg {
    rows: Vec<(String, std::path::PathBuf)>,
}

pub fn setup_dir(app: &mut App) {
    let ts = &app.s.ts;
    let dir = ts.path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let known = crate::comm::ssh::SshOptions::from_settings(ts)
        .known_hosts
        .first()
        .cloned()
        .unwrap_or_else(|| dir.join("ssh_known_hosts"));
    let rows = vec![
        (t("DLG_SETUPDIR_INIFILE", "Hatoba Configuration File"), ts.path.clone()),
        (
            t("DLG_SETUPDIR_KEYBOARDFILE", "Keyboard Configuration File"),
            app.keymap_path.clone(),
        ),
        (t("DLG_SETUPDIR_KNOWNHOSTSFILE", "SSH known_hosts File"), known),
        ("Log folder".to_owned(), ts.log_default_dir()),
        ("File transfer folder".to_owned(), ts.file_dir()),
        ("Language, theme and help files".to_owned(), crate::settings::data_dir()),
    ];
    app.dialogs.push(Box::new(SetupDirDlg { rows }));
}

impl Dialog for SetupDirDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "setup-dir"
    }

    fn title(&self) -> String {
        t("DLG_SETUPDIR_TITLE", "Hatoba: Setup directory")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(640.0, 150.0 + 46.0 * self.rows.len() as f32)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let mut open = true;
        let mut err = None;
        for (label, path) in &self.rows {
            ui.label(RichText::new(label).color(p.dim).size(11.5));
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(path.to_string_lossy()).monospace())
                        .truncate()
                        .selectable(true),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let folder = if path.is_dir() {
                        path.clone()
                    } else {
                        path.parent().map(|x| x.to_path_buf()).unwrap_or_default()
                    };
                    if w::small_button(ui, "Open folder").clicked() {
                        if let Err(e) = crate::util::open_external(&folder.to_string_lossy()) {
                            err = Some(e.to_string());
                        }
                    }
                    if path.is_file() && w::small_button(ui, "Open file").clicked() {
                        if let Err(e) = crate::util::open_external(&path.to_string_lossy()) {
                            err = Some(e.to_string());
                        }
                    }
                });
            });
        }
        if let Some(e) = err {
            app.error_box(&i18n::fmt1(&t("DLG_SETUPDIR_OPENFILE_ERROR", "Cannot open file.(%d)"), &e));
        }
        w::button_row(ui, |ui| {
            if w::button(ui, &tl("BTN_HELP", "&Help")).clicked() {
                crate::help::open(app, "setup/folder.html");
            }
            if w::primary_button(ui, &p, &t("BTN_CLOSE", "Close"), true).clicked() {
                open = false;
            }
        });
        open
    }
}
