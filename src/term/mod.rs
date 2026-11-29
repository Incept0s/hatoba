//! VT terminal emulator core: screen buffer with scrollback and the escape
//! sequence interpreter (vtterm.c / buffer.c of the Windows version).
//!
//! The core is independent of the GUI: bytes from the host go in through
//! [`Term::feed`], replies to the host accumulate in [`Term::reply`] and
//! everything the window has to act on comes out as [`Event`]s.

mod parse;
mod screen;

pub use parse::{b64decode, b64encode, parse_color_spec};

use crate::charset::{Decoder, Enc, WidthCfg};
use crate::settings::{Rgb, Settings};
use std::collections::{HashMap, VecDeque};

pub const A_BOLD: u16 = 0x0001;
pub const A_UNDER: u16 = 0x0002;
pub const A_BLINK: u16 = 0x0004;
pub const A_REVERSE: u16 = 0x0008;
/// SGR attributes that DECCARA/DECRARA may change.
pub const A_SGR_MASK: u16 = A_BOLD | A_UNDER | A_BLINK | A_REVERSE;
pub const A_PROTECT: u16 = 0x0010;
/// First cell of a double-width character.
pub const A_WIDE: u16 = 0x0020;
/// Second cell of a double-width character.
pub const A_PAD: u16 = 0x0040;
/// The cell has combining characters stored in `Line::extra`.
pub const A_COMB: u16 = 0x0080;

/// Colour of a cell: 0 = default, 1..=256 = palette entry + 1,
/// `TRUE_COLOR | 0xRRGGBB` = direct colour.
pub type Color = u32;
pub const TRUE_COLOR: u32 = 0x0100_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub c: char,
    pub attr: u16,
    pub fg: Color,
    pub bg: Color,
}

impl Cell {
    pub const BLANK: Cell = Cell {
        c: ' ',
        attr: 0,
        fg: 0,
        bg: 0,
    };

    fn erased(pen: &Pen) -> Cell {
        Cell {
            c: ' ',
            attr: 0,
            fg: 0,
            bg: pen.bg,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub cells: Vec<Cell>,
    /// The line continues on the next one (it was wrapped automatically).
    pub wrapped: bool,
    /// Combining characters: (column, characters following the base one).
    pub extra: Vec<(u16, String)>,
}

impl Line {
    pub fn blank(cols: usize) -> Self {
        Self {
            cells: vec![Cell::BLANK; cols],
            wrapped: false,
            extra: Vec::new(),
        }
    }

    fn filled(cols: usize, cell: Cell) -> Self {
        Self {
            cells: vec![cell; cols],
            wrapped: false,
            extra: Vec::new(),
        }
    }

    pub fn combining(&self, col: usize) -> Option<&str> {
        self.extra
            .iter()
            .find(|(c, _)| *c as usize == col)
            .map(|(_, s)| s.as_str())
    }

    /// Text of the columns `[from, to)`, without trailing blanks when `trim`.
    pub fn text(&self, from: usize, to: usize, trim: bool) -> String {
        let to = to.min(self.cells.len());
        let mut s = String::new();
        for col in from..to {
            let cell = &self.cells[col];
            if cell.attr & A_PAD != 0 {
                continue;
            }
            s.push(cell.c);
            if cell.attr & A_COMB != 0 {
                if let Some(x) = self.combining(col) {
                    s.push_str(x);
                }
            }
        }
        if trim {
            let l = s.trim_end_matches(' ').len();
            s.truncate(l);
        }
        s
    }

    fn set_width(&mut self, cols: usize) {
        self.cells.resize(cols, Cell::BLANK);
        self.extra.retain(|(c, _)| (*c as usize) < cols);
    }

    /// Drop trailing default blanks; done before a line enters the scrollback.
    fn compact(&mut self) {
        while self.cells.last() == Some(&Cell::BLANK) {
            self.cells.pop();
        }
        self.cells.shrink_to_fit();
    }
}

/// Current rendition used for characters that are written.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Pen {
    pub attr: u16,
    pub fg: Color,
    pub bg: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseMode {
    None,
    X10,
    Vt200,
    Vt200Hl,
    BtnEvent,
    AllEvent,
    NetTerm,
    DecElr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseExt {
    None,
    Utf8,
    Sgr,
    Urxvt,
    SgrPixels,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseEvent {
    Down,
    Up,
    Move,
    Wheel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Beep {
    Sound,
    Visual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinOp {
    Restore,
    Minimize,
    Raise,
    Lower,
    Refresh,
    Maximize,
    ToggleMaximize,
    Move(i32, i32),
    ResizePixels(i32, i32),
}

/// What the terminal asks its window to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Bell(Beep),
    TitleChanged,
    /// The host asked for another terminal size (DECCOLM, `CSI 8 t`).
    Resize(usize, usize),
    Window(WinOp),
    ClipboardSet(String),
    /// Send the clipboard, base64 encoded, between these two strings.
    ClipboardGet { prefix: Vec<u8>, suffix: Vec<u8> },
    Notify { title: String, text: String, warn: bool },
    EnterTek,
    ZmodemAutoRecv,
    ZmodemAutoSend,
    BPlusAutoRecv,
    /// `CSI 0 i`: print the screen (or the scroll region).
    PrintScreen { region_only: bool },
    /// Text for the printer in printer controller / auto print mode.
    PrinterData(Vec<u8>),
    PrinterClose,
    /// RIS on a serial connection resets the port.
    HardReset,
    ColorsChanged,
    LocalEcho(bool),
    /// LNM changed the new-line code to transmit: true = CR+LF.
    CrSendCrLf(bool),
    ImeOpen(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleReq {
    Off,
    Overwrite,
    Ahead,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrMode {
    Cr,
    CrLf,
    Lf,
    Auto,
}

/// All colours the window draws with; OSC sequences change them at run time.
#[derive(Clone, Debug, PartialEq)]
pub struct Colors {
    pub pal: [Rgb; 256],
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: (Rgb, Rgb),
    pub blink: (Rgb, Rgb),
    pub reverse: (Rgb, Rgb),
    pub url: (Rgb, Rgb),
    pub underline: (Rgb, Rgb),
    pub cursor: Option<Rgb>,
    pub tek: (Rgb, Rgb),
}

pub fn xterm_palette(ansi: &[Rgb; 16]) -> [Rgb; 256] {
    let mut p = [Rgb(0, 0, 0); 256];
    // Tera Term keeps the bright colours in 1..=7 of ANSIColor and the dark
    // ones in 9..=15; on the wire 0..=7 are the dark and 8..=15 the bright.
    p[0] = ansi[0];
    p[7] = ansi[15];
    p[8] = ansi[8];
    p[15] = ansi[7];
    for i in 1..7 {
        p[i] = ansi[i + 8];
        p[i + 8] = ansi[i];
    }
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    for i in 0..216 {
        p[16 + i] = Rgb(STEPS[i / 36], STEPS[(i / 6) % 6], STEPS[i % 6]);
    }
    for i in 0..24 {
        let v = (8 + i * 10) as u8;
        p[232 + i] = Rgb(v, v, v);
    }
    p
}

impl Colors {
    pub fn from_settings(ts: &Settings) -> Self {
        let (fg, bg) = ts.color_pair("VTColor");
        let mut pal = xterm_palette(&ts.ansi_colors());
        if ts.on("UseTextColor") {
            pal[0] = bg;
            pal[7] = fg;
        }
        Self {
            pal,
            fg,
            bg,
            bold: ts.color_pair("VTBoldColor"),
            blink: ts.color_pair("VTBlinkColor"),
            reverse: ts.color_pair("VTReverseColor"),
            url: ts.color_pair("URLColor"),
            underline: ts.color_pair("VTUnderlineColor"),
            cursor: None,
            tek: ts.color_pair("TEKColor"),
        }
    }
}

/// Options read from TERATERM.INI that the emulation depends on.
#[derive(Clone, Debug)]
pub struct Cfg {
    pub terminal_id: TermId,
    pub cr_receive: CrMode,
    pub answerback: Vec<u8>,
    pub auto_win_switch: bool,
    pub accept_8bit_ctrl: bool,
    pub send_8bit_ctrl: bool,
    pub beep: Option<Beep>,
    pub title_req: TitleReq,
    pub title_report: TitleReport,
    pub alt_screen: bool,
    pub scrollback: usize,
    pub back_wrap: bool,
    pub vt_compat_tab: bool,
    pub ansi_color: bool,
    pub pc_bold: bool,
    pub aixterm16: bool,
    pub xterm256: bool,
    pub clear_on_resize: bool,
    pub clear_scrollback_from_remote: bool,
    pub scroll_window_clear_screen: bool,
    pub cb_read: bool,
    pub cb_write: bool,
    pub notify_clipboard: bool,
    pub cursor_ctrl: bool,
    pub window_ctrl: bool,
    pub window_report: bool,
    pub printer_ctrl: bool,
    pub status_line: bool,
    pub mouse_tracking: bool,
    pub wheel_to_cursor: bool,
    pub zmodem_auto: bool,
    pub bplus_auto: bool,
    pub shift_flags: u16,
    pub tab_hts7: bool,
    pub tab_hts8: bool,
    pub tab_tbc0: bool,
    pub tab_tbc3: bool,
    pub max_osc: usize,
    pub terminal_uid: String,
    pub term_type: String,
    pub dec_sp_mapping: u32,
    pub unicode_to_decsp: bool,
    pub invalid_decrpss: bool,
    pub local_title: String,
    pub wrong_sequence: bool,
    pub auto_invoke: bool,
    pub ctrl_in_kanji: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleReport {
    Ignore,
    Accept,
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TermId {
    Vt100,
    Vt100J,
    Vt101,
    Vt102,
    Vt102J,
    Vt220J,
    Vt282,
    Vt320,
    Vt382,
    Vt420,
    Vt520,
    Vt525,
}

pub const TERM_IDS: &[(&str, TermId)] = &[
    ("VT100", TermId::Vt100),
    ("VT100J", TermId::Vt100J),
    ("VT101", TermId::Vt101),
    ("VT102", TermId::Vt102),
    ("VT102J", TermId::Vt102J),
    ("VT220J", TermId::Vt220J),
    ("VT282", TermId::Vt282),
    ("VT320", TermId::Vt320),
    ("VT382", TermId::Vt382),
    ("VT420", TermId::Vt420),
    ("VT520", TermId::Vt520),
    ("VT525", TermId::Vt525),
];

impl TermId {
    pub fn from_ini(s: &str) -> TermId {
        TERM_IDS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(s.trim()))
            .map(|x| x.1)
            .unwrap_or(TermId::Vt100)
    }

    pub fn name(self) -> &'static str {
        TERM_IDS.iter().find(|x| x.1 == self).map(|x| x.0).unwrap()
    }

    /// Conformance level (1 = VT100 .. 5 = VT500).
    pub fn level(self) -> u8 {
        match self {
            TermId::Vt100 | TermId::Vt100J | TermId::Vt101 | TermId::Vt102 | TermId::Vt102J => 1,
            TermId::Vt220J | TermId::Vt282 => 2,
            TermId::Vt320 | TermId::Vt382 => 3,
            TermId::Vt420 => 4,
            TermId::Vt520 | TermId::Vt525 => 5,
        }
    }
}

fn on_list(v: &str, all: &[&str]) -> Vec<bool> {
    let t = v.trim();
    if t.eq_ignore_ascii_case("on") || t.is_empty() {
        return vec![true; all.len()];
    }
    if t.eq_ignore_ascii_case("off") {
        return vec![false; all.len()];
    }
    let parts: Vec<String> = t.split(',').map(|p| p.trim().to_ascii_uppercase()).collect();
    all.iter().map(|a| parts.iter().any(|p| p == a)).collect()
}

impl Cfg {
    pub fn from_settings(ts: &Settings) -> Self {
        let cb = ts.str("ClipboardAccessFromRemote").to_ascii_lowercase();
        let tabs = on_list(ts.str("TabStopModifySequence"), &["HTS", "HTS7", "HTS8", "TBC", "TBC0", "TBC3"]);
        let kanji = Enc::from_ini(ts.str("KanjiReceive"));
        Self {
            terminal_id: TermId::from_ini(ts.str("TerminalID")),
            cr_receive: match ts.str("CRReceive").to_ascii_uppercase().as_str() {
                "CRLF" => CrMode::CrLf,
                "LF" => CrMode::Lf,
                "AUTO" => CrMode::Auto,
                _ => CrMode::Cr,
            },
            answerback: unescape_ini(ts.str("Answerback")),
            auto_win_switch: ts.on("AutoWinSwitch"),
            accept_8bit_ctrl: ts.on("Accept8BitCtrl"),
            send_8bit_ctrl: ts.on("Send8BitCtrl"),
            beep: match ts.str("Beep").to_ascii_lowercase().as_str() {
                "off" => None,
                "visual" => Some(Beep::Visual),
                _ => Some(Beep::Sound),
            },
            title_req: match ts.str("AcceptTitleChangeRequest").to_ascii_lowercase().as_str() {
                "off" => TitleReq::Off,
                "ahead" => TitleReq::Ahead,
                "last" => TitleReq::Last,
                _ => TitleReq::Overwrite,
            },
            title_report: match ts.str("TitleReportSequence").to_ascii_lowercase().as_str() {
                "accept" => TitleReport::Accept,
                "ignore" => TitleReport::Ignore,
                _ => TitleReport::Empty,
            },
            alt_screen: ts.on("AlternateScreenBuffer"),
            scrollback: if ts.on("EnableScrollBuff") {
                ts.int("ScrollBuffSize")
                    .clamp(0, ts.int("MaxBuffSize").max(24)) as usize
            } else {
                0
            },
            back_wrap: ts.on("BackWrap"),
            vt_compat_tab: ts.on("VTCompatTab"),
            ansi_color: ts.on("EnableANSIColor"),
            pc_bold: ts.on("PcBoldColor"),
            aixterm16: ts.on("Aixterm16Color"),
            xterm256: ts.on("Xterm256Color"),
            clear_on_resize: ts.on("ClearOnResize"),
            clear_scrollback_from_remote: ts.on("ClearScrollBufferFromRemote"),
            scroll_window_clear_screen: ts.on("ScrollWindowClearScreen"),
            cb_read: cb == "on" || cb == "read",
            cb_write: cb == "on" || cb == "write",
            notify_clipboard: ts.on("NotifyClipboardAccess"),
            cursor_ctrl: ts.on("CursorCtrlSequence"),
            window_ctrl: ts.on("WindowCtrlSequence"),
            window_report: ts.on("WindowReportSequence"),
            printer_ctrl: ts.on("PrinterCtrlSequence"),
            status_line: ts.on("EnableStatusLine"),
            mouse_tracking: ts.on("MouseEventTracking"),
            wheel_to_cursor: ts.on("TranslateWheelToCursor"),
            zmodem_auto: ts.on("ZmodemAuto"),
            bplus_auto: ts.on("BPAuto"),
            shift_flags: crate::charset::parse_shift_flags(ts.str("ISO2022ShiftFunction")),
            tab_hts7: tabs[0] || tabs[1],
            tab_hts8: tabs[0] || tabs[2],
            tab_tbc0: tabs[3] || tabs[4],
            tab_tbc3: tabs[3] || tabs[5],
            max_osc: ts.int("MaxOSCBufferSize").clamp(64, 16 * 1024 * 1024) as usize,
            terminal_uid: ts.str("TerminalUID").to_owned(),
            term_type: ts.str("TermType").to_owned(),
            dec_sp_mapping: ts.int("UnicodeToDecSpMapping") as u32,
            unicode_to_decsp: ts.int("DecSpMappingDir") == 0,
            invalid_decrpss: false,
            local_title: ts.str("Title").to_owned(),
            wrong_sequence: ts.on("AllowWrongSequence"),
            auto_invoke: kanji.is_japanese(),
            ctrl_in_kanji: ts.on("CtrlInKanji"),
        }
    }
}

/// `$1B`-style escapes used in INI strings (Answerback, DelimList, ...).
pub fn unescape_ini(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$' {
            if let Some(h) = s.get(i + 1..i + 3) {
                if let Ok(v) = u8::from_str_radix(h, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

pub fn escape_ini(bytes: &[u8]) -> String {
    let mut s = String::new();
    for &b in bytes {
        if b < 0x20 || b == b'$' || b >= 0x7F {
            s.push_str(&format!("${b:02X}"));
        } else {
            s.push(b as char);
        }
    }
    s
}

#[derive(Clone, Debug)]
struct SavedCursor {
    x: usize,
    y: usize,
    pen: Pen,
    g: [crate::charset::Cs; 4],
    gl: usize,
    gr: usize,
    wrap: bool,
    origin: bool,
    autowrap: bool,
}

/// What the window knows and the host may ask for.
#[derive(Clone, Copy, Debug, Default)]
pub struct WinInfo {
    pub iconified: bool,
    pub pos: (i32, i32),
    pub client_pos: (i32, i32),
    pub size_px: (i32, i32),
    pub client_px: (i32, i32),
    pub screen_px: (i32, i32),
    pub cell_px: (i32, i32),
    pub focused: bool,
}

pub struct Term {
    pub cfg: Cfg,
    pub colors: Colors,
    pub default_colors: Colors,
    pub width_cfg: WidthCfg,
    pub cols: usize,
    /// Lines of the main area, without the status line.
    pub rows: usize,
    /// Visible lines: `rows` plus the status line when shown.
    pub lines: Vec<Line>,
    pub scrollback: VecDeque<Line>,
    /// Number of lines that ever left the top of the screen; with it the
    /// window can address lines independently of scrolling.
    pub scrolled_total: u64,
    pub x: usize,
    pub y: usize,
    wrap: bool,
    pub pen: Pen,
    top: usize,
    bottom: usize,
    left: usize,
    right: usize,
    lr_margin_mode: bool,
    tabs: Vec<bool>,
    pub dec: Decoder,

    // modes
    pub insert_mode: bool,
    pub autowrap: bool,
    pub origin: bool,
    pub lf_mode: bool,
    pub keyb_enabled: bool,
    pub auto_repeat: bool,
    pub appl_cursor: bool,
    pub appl_keypad: bool,
    pub appl_escape: u8,
    pub cursor_visible: bool,
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub reverse_video: bool,
    pub bracketed_paste: bool,
    pub focus_report: bool,
    pub mouse_mode: MouseMode,
    pub mouse_ext: MouseExt,
    pub wheel_to_cursor: bool,
    pub clear_then_home: bool,
    pub send_8bit: bool,
    pub vt_level: u8,
    /// DECBKM: the Backspace key sends BS (true) or DEL (false); `None`
    /// leaves the setting of the Keyboard dialog in charge.
    pub bs_key_bs: Option<bool>,
    rect_mode: bool,
    print_ex: bool,
    printer_mode: bool,
    auto_print: bool,
    prn_esc: Vec<u8>,
    pub alt_screen: bool,
    saved_main: Option<Vec<Line>>,
    saved: [Option<SavedCursor>; 3],
    pub status_shown: bool,
    on_status: bool,
    main_cursor: (usize, usize, bool),
    last_char: Option<char>,
    last_put: Option<(usize, usize)>,

    // locator / mouse state
    dec_locator: u8,
    filter: (i32, i32, i32, i32),
    button_stat: u8,
    last_mouse: (i32, i32),
    last_sent: (i32, i32),
    last_button: i32,
    saved_ime: bool,

    // titles
    pub title_remote: Option<String>,
    title_stack: Vec<Option<String>>,

    /// User defined keys (DECUDK): F-key number (6..=20) to string.
    pub udk: HashMap<u8, Vec<u8>>,
    pub udk_locked: bool,

    parser: parse::Parser,
    /// Bytes to send to the host (reports).
    pub reply: Vec<u8>,
    pub events: Vec<Event>,
    /// Decoded characters as they are written, for the log and for macros.
    pub tap: String,
    pub tap_enabled: bool,
    pub win: WinInfo,
    /// 0 = off, 1 = control characters visible, 2 = hex dump, 3 = no output
    pub debug_mode: u8,
    /// Set whenever the visible content changed.
    pub dirty: bool,
    pub ime_open: bool,
    /// Bytes that switched to TEK mode and belong to the TEK emulator.
    pub tek_replay: Vec<u8>,
}

/// Position in the whole buffer: line 0 is the oldest scrollback line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Term {
    pub fn new(ts: &Settings) -> Self {
        let (cols, rows) = ts.terminal_size();
        let cfg = Cfg::from_settings(ts);
        let colors = Colors::from_settings(ts);
        let enc = Enc::from_ini(ts.str("KanjiReceive"));
        let mut dec = Decoder::new(enc);
        dec.jis7_katakana = ts.str("KatakanaReceive").trim() == "7";
        dec.fallback_cp932 = ts.on("FallbackToCP932");
        dec.reset();
        let mut t = Self {
            colors: colors.clone(),
            default_colors: colors,
            width_cfg: width_cfg(ts, enc),
            cols,
            rows,
            lines: (0..rows).map(|_| Line::blank(cols)).collect(),
            scrollback: VecDeque::new(),
            scrolled_total: 0,
            x: 0,
            y: 0,
            wrap: false,
            pen: Pen::default(),
            top: 0,
            bottom: rows - 1,
            left: 0,
            right: cols - 1,
            lr_margin_mode: false,
            tabs: Vec::new(),
            dec,
            insert_mode: false,
            autowrap: true,
            origin: false,
            lf_mode: false,
            keyb_enabled: true,
            auto_repeat: true,
            appl_cursor: false,
            appl_keypad: false,
            appl_escape: 0,
            cursor_visible: true,
            cursor_shape: match ts.str("CursorShape").to_ascii_lowercase().as_str() {
                "vertical" => CursorShape::Vertical,
                "horizontal" => CursorShape::Horizontal,
                _ => CursorShape::Block,
            },
            cursor_blink: !ts.on("NonblinkingCursor"),
            reverse_video: false,
            bracketed_paste: false,
            focus_report: false,
            mouse_mode: MouseMode::None,
            mouse_ext: MouseExt::None,
            wheel_to_cursor: cfg.wheel_to_cursor,
            clear_then_home: false,
            send_8bit: cfg.send_8bit_ctrl,
            vt_level: cfg.terminal_id.level(),
            bs_key_bs: None,
            rect_mode: false,
            print_ex: false,
            printer_mode: false,
            auto_print: false,
            prn_esc: Vec::new(),
            alt_screen: false,
            saved_main: None,
            saved: [None, None, None],
            status_shown: false,
            on_status: false,
            main_cursor: (0, 0, false),
            last_char: None,
            last_put: None,
            dec_locator: 0,
            filter: (0, 0, 0, 0),
            button_stat: 0,
            last_mouse: (0, 0),
            last_sent: (-1, -1),
            last_button: 3,
            saved_ime: false,
            title_remote: None,
            title_stack: Vec::new(),
            udk: HashMap::new(),
            udk_locked: false,
            parser: parse::Parser::default(),
            reply: Vec::new(),
            events: Vec::new(),
            tap: String::new(),
            tap_enabled: false,
            win: WinInfo::default(),
            debug_mode: 0,
            dirty: true,
            ime_open: false,
            tek_replay: Vec::new(),
            cfg,
        };
        t.reset_tabs();
        t
    }

    /// Apply changed settings without losing the screen contents.
    pub fn reconfigure(&mut self, ts: &Settings) {
        let old_enc = self.dec.enc;
        self.cfg = Cfg::from_settings(ts);
        let enc = Enc::from_ini(ts.str("KanjiReceive"));
        self.width_cfg = width_cfg(ts, enc);
        self.dec.jis7_katakana = ts.str("KatakanaReceive").trim() == "7";
        self.dec.fallback_cp932 = ts.on("FallbackToCP932");
        if enc != old_enc {
            self.dec.enc = enc;
            self.dec.reset();
        }
        let colors = Colors::from_settings(ts);
        if colors != self.default_colors {
            self.colors = colors.clone();
            self.default_colors = colors;
        }
        self.cursor_shape = match ts.str("CursorShape").to_ascii_lowercase().as_str() {
            "vertical" => CursorShape::Vertical,
            "horizontal" => CursorShape::Horizontal,
            _ => CursorShape::Block,
        };
        self.cursor_blink = !ts.on("NonblinkingCursor");
        self.vt_level = self.vt_level.min(self.cfg.terminal_id.level()).max(1);
        if self.vt_level < self.cfg.terminal_id.level() && !self.parser.level_forced {
            self.vt_level = self.cfg.terminal_id.level();
        }
        while self.scrollback.len() > self.cfg.scrollback {
            self.scrollback.pop_front();
        }
        self.dirty = true;
    }

    /// Number of lines shown: main area plus status line.
    pub fn visible_rows(&self) -> usize {
        self.lines.len()
    }

    /// Lines in the whole buffer (scrollback + screen).
    pub fn total_lines(&self) -> usize {
        self.scrollback.len() + self.lines.len()
    }

    /// Line by buffer index (0 = oldest scrollback line).
    pub fn line(&self, index: usize) -> Option<&Line> {
        let sb = self.scrollback.len();
        if index < sb {
            self.scrollback.get(index)
        } else {
            self.lines.get(index - sb)
        }
    }

    pub fn cursor_on_status(&self) -> bool {
        self.on_status
    }

    /// Change the size of the terminal (window resize or host request).
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.clamp(1, 1000);
        let rows = rows.clamp(1, 500);
        if cols == self.cols && rows == self.rows {
            return;
        }
        let status = if self.status_shown { self.lines.pop() } else { None };
        if rows < self.rows {
            let mut excess = self.rows - rows;
            // blank lines below the cursor go first
            while excess > 0
                && self.lines.len() > self.y + 1
                && self.lines.last().is_some_and(|l| l.cells.iter().all(|c| *c == Cell::BLANK))
            {
                self.lines.pop();
                excess -= 1;
            }
            for _ in 0..excess {
                let mut l = self.lines.remove(0);
                if !self.alt_screen && self.cfg.scrollback > 0 {
                    l.compact();
                    self.scrollback.push_back(l);
                    self.scrolled_total += 1;
                    if self.scrollback.len() > self.cfg.scrollback {
                        self.scrollback.pop_front();
                    }
                }
                self.y = self.y.saturating_sub(1);
            }
        } else {
            for _ in self.rows..rows {
                // show scrollback again rather than blank lines, like the
                // continuous buffer of the Windows version
                if !self.alt_screen && !self.scrollback.is_empty() {
                    let l = self.scrollback.pop_back().unwrap();
                    self.scrolled_total = self.scrolled_total.saturating_sub(1);
                    self.lines.insert(0, l);
                    self.y += 1;
                } else {
                    self.lines.push(Line::blank(cols));
                }
            }
        }
        for l in &mut self.lines {
            l.set_width(cols);
        }
        if let Some(saved) = &mut self.saved_main {
            saved.resize(rows, Line::blank(cols));
            for l in saved.iter_mut() {
                l.set_width(cols);
            }
        }
        if let Some(mut s) = status {
            s.set_width(cols);
            self.lines.push(s);
        }
        let old_cols = self.cols;
        self.cols = cols;
        self.rows = rows;
        self.top = 0;
        self.bottom = rows - 1;
        self.left = 0;
        self.right = cols - 1;
        self.x = self.x.min(cols - 1);
        if !self.on_status {
            self.y = self.y.min(rows - 1);
        } else {
            self.y = rows;
        }
        self.main_cursor.0 = self.main_cursor.0.min(cols - 1);
        self.main_cursor.1 = self.main_cursor.1.min(rows - 1);
        self.wrap = false;
        if cols > old_cols {
            for i in old_cols..cols {
                if i >= self.tabs.len() {
                    self.tabs.push(i % 8 == 0);
                }
            }
        }
        self.tabs.resize(cols, false);
        if self.cfg.clear_on_resize {
            self.clear_screen_all();
            self.x = 0;
            self.y = 0;
        }
        self.dirty = true;
    }

    pub fn clear_buffer(&mut self) {
        self.scrollback.clear();
        self.clear_screen_all();
        self.x = 0;
        self.y = 0;
        self.wrap = false;
        self.dirty = true;
    }

    /// Edit > Clear screen
    pub fn clear_screen(&mut self) {
        if self.cfg.scroll_window_clear_screen && !self.alt_screen {
            self.scroll_out_screen();
        } else {
            self.clear_screen_all();
        }
        self.x = 0;
        self.y = 0;
        self.wrap = false;
        self.dirty = true;
    }

    pub fn reset_terminal(&mut self) {
        self.hard_reset();
        self.dirty = true;
    }

    /// Text between two buffer positions (`end` exclusive), as it is copied.
    pub fn text_range(&self, start: Pos, end: Pos, boxed: bool, join_wrapped: bool) -> String {
        let (start, end) = if start <= end { (start, end) } else { (end, start) };
        let mut out = String::new();
        if boxed {
            let (c0, c1) = (start.col.min(end.col), start.col.max(end.col));
            for li in start.line..=end.line {
                if let Some(l) = self.line(li) {
                    out.push_str(&l.text(c0, c1, true));
                }
                if li != end.line {
                    out.push('\n');
                }
            }
            return out;
        }
        for li in start.line..=end.line {
            let Some(l) = self.line(li) else { break };
            let from = if li == start.line { start.col } else { 0 };
            let to = if li == end.line { end.col } else { usize::MAX };
            let whole_tail = to >= l.cells.len();
            let wrapped = l.wrapped && join_wrapped;
            out.push_str(&l.text(from, to, whole_tail && !wrapped));
            if li != end.line && !wrapped {
                out.push('\n');
            }
        }
        out
    }

    /// The word at a position, using the `DelimList` characters.
    pub fn word_at(&self, p: Pos, delims: &str, delim_dbcs: bool) -> Option<(Pos, Pos)> {
        let l = self.line(p.line)?;
        let n = l.cells.len();
        if p.col >= n {
            return None;
        }
        let class = |col: usize| -> u8 {
            let c = l.cells[col].c;
            if delims.contains(c) {
                if c == ' ' {
                    0
                } else {
                    3
                }
            } else if delim_dbcs && (c as u32) >= 0x2E80 {
                2
            } else {
                1
            }
        };
        let mut col = p.col;
        if l.cells[col].attr & A_PAD != 0 && col > 0 {
            col -= 1;
        }
        let k = class(col);
        let mut a = col;
        while a > 0 && (l.cells[a - 1].attr & A_PAD != 0 || class(a - 1) == k) {
            if k == 3 {
                break;
            }
            a -= 1;
        }
        let mut b = col + 1;
        while b < n && (l.cells[b].attr & A_PAD != 0 || (class(b) == k && k != 3)) {
            b += 1;
        }
        Some((Pos { line: p.line, col: a }, Pos { line: p.line, col: b }))
    }

    /// Contents of the screen as text (for printing and `screencapture`).
    pub fn screen_text(&self) -> String {
        let mut s = String::new();
        for l in &self.lines[..self.rows.min(self.lines.len())] {
            s.push_str(&l.text(0, usize::MAX, true));
            s.push('\n');
        }
        s
    }

    pub fn region_text(&self) -> String {
        let mut s = String::new();
        for l in &self.lines[self.top..=self.bottom.min(self.lines.len() - 1)] {
            s.push_str(&l.text(0, usize::MAX, true));
            s.push('\n');
        }
        s
    }

    /// Composed window title part that comes from the host.
    pub fn display_title(&self) -> String {
        let local = &self.cfg.local_title;
        match (&self.title_remote, self.cfg.title_req) {
            (None, _) | (_, TitleReq::Off) => local.clone(),
            (Some(r), TitleReq::Overwrite) => r.clone(),
            (Some(r), TitleReq::Ahead) => format!("{r} {local}"),
            (Some(r), TitleReq::Last) => format!("{local} {r}"),
        }
    }

    /// Control > Reset remote title
    pub fn reset_remote_title(&mut self) {
        self.title_remote = None;
        self.events.push(Event::TitleChanged);
    }
}

fn width_cfg(ts: &Settings, enc: Enc) -> WidthCfg {
    let mut overrides = Vec::new();
    if ts.on_in("UnicodeOverrideCharWidth", "Enable") {
        // the selected block list: Start<n>/End<n>/Width<n> or "U+xxxx-U+yyyy=w"
        for (k, v) in ts.ini.entries("UnicodeOverrideCharWidth") {
            let key = k.to_ascii_uppercase();
            if let Some(range) = key.strip_prefix("U+") {
                let mut it = range.split('-');
                let a = it.next().and_then(|x| u32::from_str_radix(x.trim_start_matches("U+"), 16).ok());
                let b = it
                    .next()
                    .and_then(|x| u32::from_str_radix(x.trim_start_matches("U+"), 16).ok())
                    .or(a);
                if let (Some(a), Some(b), Ok(w)) = (a, b, v.trim().parse::<u8>()) {
                    overrides.push((a, b, w));
                }
            }
        }
    }
    WidthCfg {
        utf8: enc == Enc::Utf8,
        dbcs: enc.is_dbcs(),
        ambiguous: ts.int("UnicodeAmbiguousWidth").clamp(1, 2) as u8,
        emoji_override: ts.on("UnicodeEmojiOverride"),
        emoji_width: ts.int("UnicodeEmojiWidth").clamp(1, 2) as u8,
        overrides,
    }
}

#[cfg(test)]
mod tests;
