//! The VT window's client area: drawing the character grid, the cursor,
//! the selection and the scroll bar, and turning pointer input into
//! selections, mouse reports and scrolling (vtdisp.c / the mouse part of
//! vtwin.cpp).

use super::boxdraw;
use super::fonts::TermFonts;
use super::theme::{c32, mix, Palette};
use crate::session::Session;
use crate::settings::Rgb;
use crate::term::{
    Cell, CursorShape, MouseEvent, MouseMode, Pos, Term, A_BLINK, A_BOLD, A_COMB, A_PAD, A_REVERSE, A_UNDER, A_WIDE,
    TRUE_COLOR,
};
use eframe::egui::{
    self, pos2, text::LayoutJob, Align2, Color32, CornerRadius, CursorIcon, FontId, PointerButton, Rect, Sense,
    Stroke, StrokeKind, TextFormat, Ui, Vec2,
};
use std::time::{Duration, Instant};

pub const PAD: f32 = 3.0;
pub const SCROLLBAR_W: f32 = 10.0;
const BLINK_MS: u128 = 530;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelMode {
    Char,
    Word,
    Line,
    Box,
}

/// A position that stays valid while the buffer scrolls: line numbers
/// count from the first line the session ever produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AbsPos {
    pub line: i64,
    pub col: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    pub anchor: AbsPos,
    pub end: AbsPos,
    pub boxed: bool,
}

/// Options that come from TERATERM.INI.
#[derive(Clone, Debug)]
pub struct ViewCfg {
    pub bold_color: bool,
    pub bold_font: bool,
    pub blink_color: bool,
    pub reverse_color: bool,
    pub url_color: bool,
    pub url_underline: bool,
    pub underline_color: bool,
    pub underline_font: bool,
    pub pc_bold: bool,
    pub full_color: bool,
    pub ansi_color: bool,
    pub use_normal_bg: bool,
    pub clickable_url: bool,
    pub scrollbar: bool,
    pub kill_focus_cursor: bool,
    pub wheel_lines: usize,
    pub auto_scroll_bottom_only: bool,
    pub disable_track_by_ctrl: bool,
    pub disable_wheel_by_ctrl: bool,
    pub select_only_l: bool,
    pub delims: String,
    pub delim_dbcs: bool,
    pub continued_line_copy: bool,
    pub font_space: [f32; 4],
    pub mouse_cursor: CursorIcon,
    pub beep_vbell_wait: u64,
    pub join_split_url: bool,
    /// Character info popup of the Debug page: (ctrl, shift, alt) to hold.
    pub code_popup: Option<(bool, bool, bool)>,
}

impl ViewCfg {
    pub fn from_settings(ts: &crate::settings::Settings) -> Self {
        let sp = ts.ints("VTFontSpace");
        let g = |i: usize| sp.get(i).copied().unwrap_or(0).clamp(-10, 50) as f32;
        Self {
            bold_color: ts.on("EnableBoldAttrColor"),
            bold_font: ts.on("EnableBold"),
            blink_color: ts.on("EnableBlinkAttrColor"),
            reverse_color: ts.on("EnableReverseAttrColor"),
            url_color: ts.on("EnableURLColor"),
            url_underline: ts.on("URLUnderline"),
            underline_color: ts.on("UnderlineAttrColor"),
            underline_font: ts.on("UnderlineAttrFont"),
            pc_bold: ts.on("PcBoldColor"),
            full_color: ts.on("PcBoldColor") || ts.on("Aixterm16Color") || ts.on("Xterm256Color"),
            ansi_color: ts.on("EnableANSIColor"),
            use_normal_bg: ts.on("UseNormalBGColor"),
            clickable_url: ts.on("EnableClickableUrl"),
            scrollbar: ts.on("EnableScrollBuff"),
            kill_focus_cursor: ts.on("KillFocusCursor"),
            wheel_lines: ts.int("MouseWheelScrollLine").clamp(1, 100) as usize,
            auto_scroll_bottom_only: ts.on("AutoScrollOnlyInBottomLine"),
            disable_track_by_ctrl: ts.on("DisableMouseTrackingByCtrl"),
            disable_wheel_by_ctrl: ts.on("DisableWheelToCursorByCtrl"),
            select_only_l: ts.on("SelectOnlyByLButton"),
            delims: String::from_utf8_lossy(&crate::term::unescape_ini(ts.str("DelimList"))).into_owned(),
            delim_dbcs: ts.on("DelimDBCS"),
            continued_line_copy: ts.on("EnableContinuedLineCopy"),
            font_space: [g(0), g(1), g(2), g(3)],
            mouse_cursor: match ts.str("MouseCursor").to_ascii_uppercase().as_str() {
                "ARROW" => CursorIcon::Default,
                "CROSS" => CursorIcon::Crosshair,
                "HAND" => CursorIcon::PointingHand,
                _ => CursorIcon::Text,
            },
            beep_vbell_wait: ts.int("BeepVBellWait").clamp(1, 2000) as u64,
            join_split_url: ts.on("JoinSplitURL"),
            code_popup: ts.on("CodePopupEnable").then(|| {
                let k1 = ts.str("CodePopupKey1").to_ascii_lowercase();
                let k2 = ts.str("CodePopupKey2").to_ascii_lowercase();
                let (k1, k2) = (if k1.is_empty() { "ctrl".into() } else { k1 }, if k2.is_empty() { "shift".into() } else { k2 });
                let has = |k: &str| k1 == k || k2 == k;
                (has("ctrl"), has("shift"), has("alt"))
            }),
        }
    }
}

/// What the view asks the window to do.
pub enum ViewAction {
    Paste { add_cr: bool },
    /// Text was selected (AutoTextCopy copies it).
    SelectionDone,
    OpenUrl(String),
    PopupMenu(egui::Pos2),
}

pub struct TermView {
    pub fonts: TermFonts,
    pub font_size: f32,
    /// Size of a character cell in points.
    pub cell: Vec2,
    glyph_w: f32,
    row_h: f32,
    pub cfg: ViewCfg,
    /// Lines the view is scrolled back from the bottom.
    pub scroll: usize,
    last_total: u64,
    pub sel: Option<Selection>,
    selecting: Option<SelMode>,
    sel_origin: Option<(AbsPos, AbsPos)>,
    blink_origin: Instant,
    pub visual_bell: Option<Instant>,
    pub size_tip: Option<(String, Instant)>,
    /// Grid area of the last frame.
    pub grid: Rect,
    pub focused: bool,
    last_cell: Option<(i32, i32)>,
    buttons_down: [bool; 3],
    press_pos: Option<egui::Pos2>,
    dragged: bool,
    sb_drag: Option<f32>,
    pub preedit: String,
    hover_url: Option<(usize, usize, usize, String)>,
    pub scroll_locked: bool,
    measured_for: (f32, String, f32),
    /// Window opacity (AlphaBlend settings), 1.0 = opaque.
    pub opacity: f32,
    /// A background image is painted behind the text by the window.
    pub bg_image: bool,
    /// Opacity of coloured cell backgrounds over a background image.
    pub bg_reverse_alpha: u8,
    /// Suggested rest of the command line, drawn greyed out after the cursor.
    pub ghost: String,
}

struct Style {
    fg: Color32,
    bg: Color32,
    bold: bool,
    underline: bool,
}

impl TermView {
    pub fn new(fonts: TermFonts, font_size: f32, cfg: ViewCfg) -> Self {
        Self {
            fonts,
            font_size,
            cell: Vec2::new(font_size * 0.6, font_size * 1.25),
            glyph_w: font_size * 0.6,
            row_h: font_size * 1.25,
            cfg,
            scroll: 0,
            last_total: 0,
            sel: None,
            selecting: None,
            sel_origin: None,
            blink_origin: Instant::now(),
            visual_bell: None,
            size_tip: None,
            grid: Rect::NOTHING,
            focused: true,
            last_cell: None,
            buttons_down: [false; 3],
            press_pos: None,
            dragged: false,
            sb_drag: None,
            preedit: String::new(),
            hover_url: None,
            scroll_locked: false,
            measured_for: (0.0, String::new(), 0.0),
            opacity: 1.0,
            bg_image: false,
            bg_reverse_alpha: 255,
            ghost: String::new(),
        }
    }

    pub fn font_id(&self, bold: bool) -> FontId {
        FontId::new(
            self.font_size,
            if bold && self.cfg.bold_font {
                self.fonts.bold.clone()
            } else {
                self.fonts.regular.clone()
            },
        )
    }

    /// Measure the font; the cell size is rounded to whole pixels so rows
    /// and columns never blur or leave seams.
    pub fn measure(&mut self, ctx: &egui::Context) {
        let ppp = ctx.pixels_per_point();
        let key = (self.font_size, self.fonts.family.clone(), ppp);
        if key == self.measured_for {
            return;
        }
        let id = self.font_id(false);
        let (w, h) = ctx.fonts_mut(|f| (f.glyph_width(&id, 'M'), f.row_height(&id)));
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.glyph_w = w;
        self.row_h = h;
        let snap = |v: f32| ((v * ppp).round().max(1.0)) / ppp;
        let s = self.cfg.font_space;
        self.cell = Vec2::new(snap(w + s[0] + s[1]), snap(h + s[2] + s[3]));
        self.measured_for = key;
    }

    pub fn remeasure(&mut self) {
        self.measured_for = (0.0, String::new(), 0.0);
    }

    /// Size of the client area that shows exactly `cols` x `rows`.
    pub fn area_for(&self, cols: usize, rows: usize) -> Vec2 {
        Vec2::new(
            cols as f32 * self.cell.x + 2.0 * PAD + if self.cfg.scrollbar { SCROLLBAR_W } else { 0.0 },
            rows as f32 * self.cell.y + 2.0 * PAD,
        )
    }

    /// Columns and rows that fit into an area.
    pub fn grid_for(&self, area: Vec2) -> (usize, usize) {
        let w = area.x - 2.0 * PAD - if self.cfg.scrollbar { SCROLLBAR_W } else { 0.0 };
        let h = area.y - 2.0 * PAD;
        (
            ((w + 0.01) / self.cell.x).floor().max(1.0) as usize,
            ((h + 0.01) / self.cell.y).floor().max(1.0) as usize,
        )
    }

    pub fn reset_blink(&mut self) {
        self.blink_origin = Instant::now();
    }

    // ------------------------------------------------------------ scrolling

    fn abs_base(term: &Term) -> i64 {
        term.scrolled_total as i64 - term.scrollback.len() as i64
    }

    pub fn to_abs(term: &Term, p: Pos) -> AbsPos {
        AbsPos {
            line: Self::abs_base(term) + p.line as i64,
            col: p.col,
        }
    }

    pub fn from_abs(term: &Term, p: AbsPos) -> Option<Pos> {
        let i = p.line - Self::abs_base(term);
        if i < 0 || i as usize >= term.total_lines() {
            None
        } else {
            Some(Pos {
                line: i as usize,
                col: p.col,
            })
        }
    }

    /// Keep the scrolled-back view on the same text while output arrives.
    fn follow_output(&mut self, term: &Term) {
        let total = term.scrolled_total;
        if self.scroll > 0 {
            if self.cfg.auto_scroll_bottom_only || self.scroll_locked {
                let added = total.saturating_sub(self.last_total) as usize;
                self.scroll = (self.scroll + added).min(term.scrollback.len());
            } else if total != self.last_total {
                self.scroll = 0;
            }
        }
        self.scroll = self.scroll.min(term.scrollback.len());
        self.last_total = total;
    }

    pub fn scroll_lines(&mut self, term: &Term, delta: isize) {
        let max = term.scrollback.len() as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max) as usize;
    }

    pub fn scroll_to_top(&mut self, term: &Term) {
        self.scroll = term.scrollback.len();
    }

    pub fn scroll_to_bottom(&mut self) {
        self.scroll = 0;
    }

    /// Buffer index of the first visible line.
    fn top_index(&self, term: &Term) -> usize {
        term.scrollback.len().saturating_sub(self.scroll)
    }

    // ------------------------------------------------------------ selection

    pub fn clear_selection(&mut self) {
        self.sel = None;
        self.selecting = None;
    }

    pub fn select_all(&mut self, term: &Term) {
        let last = term.total_lines().saturating_sub(1);
        self.sel = Some(Selection {
            anchor: Self::to_abs(term, Pos { line: 0, col: 0 }),
            end: Self::to_abs(term, Pos { line: last, col: term.cols }),
            boxed: false,
        });
    }

    pub fn select_screen(&mut self, term: &Term) {
        let top = self.top_index(term);
        let last = (top + term.visible_rows()).min(term.total_lines()).saturating_sub(1);
        self.sel = Some(Selection {
            anchor: Self::to_abs(term, Pos { line: top, col: 0 }),
            end: Self::to_abs(term, Pos { line: last, col: term.cols }),
            boxed: false,
        });
    }

    fn ordered(&self) -> Option<(AbsPos, AbsPos, bool)> {
        let s = self.sel?;
        if s.boxed {
            let (l0, l1) = (s.anchor.line.min(s.end.line), s.anchor.line.max(s.end.line));
            let (c0, c1) = (s.anchor.col.min(s.end.col), s.anchor.col.max(s.end.col));
            Some((AbsPos { line: l0, col: c0 }, AbsPos { line: l1, col: c1 }, true))
        } else if s.anchor <= s.end {
            Some((s.anchor, s.end, false))
        } else {
            Some((s.end, s.anchor, false))
        }
    }

    pub fn has_selection(&self) -> bool {
        self.ordered().is_some_and(|(a, b, _)| a != b)
    }

    pub fn selected_text(&self, term: &Term) -> Option<String> {
        let (a, b, boxed) = self.ordered()?;
        if a == b {
            return None;
        }
        let base = Self::abs_base(term);
        let clamp = |p: AbsPos, end: bool| -> Pos {
            if p.line < base {
                Pos { line: 0, col: 0 }
            } else if (p.line - base) as usize >= term.total_lines() {
                Pos {
                    line: term.total_lines() - 1,
                    col: if end { term.cols } else { 0 },
                }
            } else {
                Pos {
                    line: (p.line - base) as usize,
                    col: p.col,
                }
            }
        };
        let text = term.text_range(clamp(a, false), clamp(b, true), boxed, self.cfg.continued_line_copy);
        (!text.is_empty()).then_some(text)
    }

    fn is_selected(&self, sel: &Option<(AbsPos, AbsPos, bool)>, line: i64, col: usize) -> bool {
        let Some((a, b, boxed)) = sel else { return false };
        if *boxed {
            return line >= a.line && line <= b.line && col >= a.col && col < b.col;
        }
        let p = AbsPos { line, col };
        p >= *a && p < *b
    }

    // -------------------------------------------------------------- colours

    fn pal(term: &Term, c: u32) -> Color32 {
        if c & TRUE_COLOR != 0 {
            Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
        } else {
            c32(term.colors.pal[(c as usize - 1) & 255])
        }
    }

    /// Colours and font style of a cell (GetDrawAttr() of vtdisp.c).
    /// `selected` is the reverse state of a mouse selection.
    fn style(&self, term: &Term, cell: &Cell, url: bool, selected: bool) -> Style {
        let col = &term.colors;
        let a = cell.attr;
        let cfg = &self.cfg;
        let vt = (c32(col.fg), c32(col.bg));
        let f_url = cfg.url_color && url;
        let f_under = cfg.underline_color && a & A_UNDER != 0;
        let f_bold = cfg.bold_color && a & A_BOLD != 0;
        let f_blink = cfg.blink_color && a & A_BLINK != 0;
        let has_fg = cfg.ansi_color && cell.fg != 0;
        let has_bg = cfg.ansi_color && cell.bg != 0;
        let reverse = selected ^ (a & A_REVERSE != 0) ^ term.reverse_video;
        let (mut fg, mut bg);
        if !(f_url || f_under || f_bold || f_blink) {
            if !reverse {
                fg = vt.0;
                bg = vt.1;
            } else if !cfg.reverse_color {
                fg = vt.1;
                bg = vt.0;
            } else {
                fg = c32(col.reverse.0);
                bg = c32(col.reverse.1);
            }
        } else {
            let pair = if f_blink {
                col.blink
            } else if f_bold {
                col.bold
            } else if f_under {
                col.underline
            } else {
                col.url
            };
            let pair = (c32(pair.0), c32(pair.1));
            if !reverse {
                fg = pair.0;
                bg = if cfg.use_normal_bg { vt.1 } else { pair.1 };
            } else {
                fg = if cfg.use_normal_bg { vt.1 } else { pair.1 };
                bg = pair.0;
            }
        }
        // Get16ColorIndex(): PC style bold/blink selects the bright colours
        let index = |c: u32, bright: bool| -> u32 {
            if c & TRUE_COLOR != 0 {
                return c;
            }
            let n = c - 1;
            if !cfg.full_color {
                if (1..8).contains(&n) {
                    return n + 8 + 1;
                }
            } else if cfg.pc_bold && n < 8 && bright {
                return n + 8 + 1;
            }
            c
        };
        if has_fg {
            let c = Self::pal(term, index(cell.fg, f_bold));
            if !reverse {
                fg = c;
            } else {
                bg = c;
            }
        }
        if has_bg {
            let c = Self::pal(term, index(cell.bg, f_blink));
            if !reverse {
                bg = c;
            } else {
                fg = c;
            }
        }
        Style {
            fg,
            bg,
            bold: a & A_BOLD != 0 && cfg.bold_font,
            underline: (a & A_UNDER != 0 && cfg.underline_font) || (url && cfg.url_underline),
        }
    }

    pub fn default_bg(term: &Term) -> Color32 {
        if term.reverse_video {
            c32(term.colors.fg)
        } else {
            c32(term.colors.bg)
        }
    }

    // ----------------------------------------------------------------- URLs

    /// `(start column, end column, url)` of every URL in a line.
    fn urls_in(line: &crate::term::Line) -> Vec<(usize, usize, String)> {
        const SCHEMES: [&str; 8] = [
            "https://", "http://", "ftp://", "sftp://", "ssh://", "telnet://", "file://", "mailto:",
        ];
        let chars: Vec<char> = line.cells.iter().map(|c| if c.attr & A_PAD != 0 { '\u{0}' } else { c.c }).collect();
        if !chars.contains(&':') {
            return Vec::new();
        }
        let text: String = chars.iter().collect();
        let mut out = Vec::new();
        let mut from = 0;
        while from < text.len() {
            let Some((pos, scheme)) = SCHEMES
                .iter()
                .filter_map(|s| text[from..].find(s).map(|p| (p + from, *s)))
                .min()
            else {
                break;
            };
            let start_col = text[..pos].chars().count();
            let mut end_col = start_col;
            for &c in &chars[start_col..] {
                if c == ' ' || (c.is_control() && c != '\u{0}') || "<>\"`{}|^\\".contains(c) {
                    break;
                }
                end_col += 1;
            }
            // trailing punctuation belongs to the sentence, not the URL
            while end_col > start_col && ".,;:!?)]'".contains(chars[end_col - 1]) {
                end_col -= 1;
            }
            let url: String = chars[start_col..end_col].iter().filter(|c| **c != '\u{0}').collect();
            if url.len() > scheme.len() {
                out.push((start_col, end_col, url));
            }
            from = text
                .char_indices()
                .nth(end_col.max(start_col + 1))
                .map(|x| x.0)
                .unwrap_or(text.len());
        }
        out
    }

    // -------------------------------------------------------------- drawing

    fn cell_at(&self, pos: egui::Pos2) -> (i32, i32) {
        (
            ((pos.x - self.grid.left()) / self.cell.x).floor() as i32,
            ((pos.y - self.grid.top()) / self.cell.y).floor() as i32,
        )
    }

    /// Buffer position under a point, clamped to the grid; the column is
    /// rounded to the nearest cell boundary as text selections expect.
    fn pos_at(&self, term: &Term, pos: egui::Pos2, round: bool) -> AbsPos {
        let fx = (pos.x - self.grid.left()) / self.cell.x;
        let col = if round { fx.round() } else { fx.floor() }.clamp(0.0, term.cols as f32) as usize;
        let row = ((pos.y - self.grid.top()) / self.cell.y).floor();
        let row = row.clamp(0.0, term.visible_rows() as f32 - 1.0) as usize;
        let line = (self.top_index(term) + row).min(term.total_lines().saturating_sub(1));
        Self::to_abs(term, Pos { line, col })
    }

    /// Draw the terminal into `rect` and handle the pointer.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        s: &mut Session,
        p: &Palette,
        interactive: bool,
        rounding: CornerRadius,
    ) -> Vec<ViewAction> {
        let mut actions = Vec::new();
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        self.measure(&ctx);
        self.follow_output(&s.term);
        let term = &s.term;
        let bg = Self::default_bg(term);
        let painter = ui.painter_at(rect);
        if !self.bg_image {
            painter.rect_filled(rect, rounding, bg.gamma_multiply(self.opacity));
        }
        let cell_alpha = if self.bg_image { self.bg_reverse_alpha as f32 / 255.0 } else { 1.0 };

        let snap = |v: f32| (v * ppp).round() / ppp;
        let origin = pos2(snap(rect.left() + PAD), snap(rect.top() + PAD));
        let rows = term.visible_rows();
        let cols = term.cols;
        self.grid = Rect::from_min_size(origin, Vec2::new(cols as f32 * self.cell.x, rows as f32 * self.cell.y));
        let top = self.top_index(term);
        let base = Self::abs_base(term);
        let sel = self.ordered().filter(|(a, b, _)| a != b);
        let (cw, ch) = (self.cell.x, self.cell.y);
        let text_dy = snap((ch - self.row_h) / 2.0 + self.cfg.font_space[2] / 2.0);
        let text_dx = self.cfg.font_space[0];
        let spaced = (cw - self.glyph_w).abs() > 0.01;
        let hover = self.hover_url.clone();

        for row in 0..rows {
            let y = origin.y + row as f32 * ch;
            if y > rect.bottom() {
                break;
            }
            // the status line stays put while the rest scrolls
            let idx = if term.status_shown && row == rows - 1 {
                term.total_lines() - 1
            } else {
                top + row
            };
            let Some(line) = term.line(idx) else { continue };
            let abs_line = base + idx as i64;
            let urls = if self.cfg.url_color || self.cfg.clickable_url {
                Self::urls_in(line)
            } else {
                Vec::new()
            };
            let ncell = line.cells.len().min(cols);

            // backgrounds, merged into runs
            let mut run_bg: Option<(usize, Color32)> = None;
            let mut styles: Vec<Style> = Vec::with_capacity(ncell);
            for col in 0..ncell {
                let cell = &line.cells[col];
                let is_url = urls.iter().any(|(a, b, _)| col >= *a && col < *b);
                let mut st = self.style(term, cell, is_url, self.is_selected(&sel, abs_line, col));
                if let Some((_, _, _, _)) = &hover {
                    if hover.as_ref().is_some_and(|h| h.0 == idx && col >= h.1 && col < h.2) {
                        st.underline = true;
                    }
                }
                match run_bg {
                    Some((_, c)) if c == st.bg => {}
                    _ => {
                        if let Some((start, c)) = run_bg.take() {
                            if c != bg {
                                painter.rect_filled(
                                    Rect::from_min_max(
                                        pos2(origin.x + start as f32 * cw, y),
                                        pos2(origin.x + col as f32 * cw, y + ch),
                                    ),
                                    0.0,
                                    c.gamma_multiply(cell_alpha),
                                );
                            }
                        }
                        run_bg = Some((col, st.bg));
                    }
                }
                styles.push(st);
            }
            if let Some((start, c)) = run_bg {
                if c != bg {
                    painter.rect_filled(
                        Rect::from_min_max(
                            pos2(origin.x + start as f32 * cw, y),
                            pos2(origin.x + ncell as f32 * cw, y + ch),
                        ),
                        0.0,
                        c.gamma_multiply(cell_alpha),
                    );
                }
            }

            // text
            let mut run = String::new();
            let mut run_start = 0usize;
            let mut run_style: Option<(Color32, bool)> = None;
            let flush = |run: &mut String, start: usize, style: Option<(Color32, bool)>| {
                if run.trim_end().is_empty() {
                    run.clear();
                    return;
                }
                let (fg, bold) = style.unwrap_or((Color32::WHITE, false));
                let pos = pos2(origin.x + start as f32 * cw + text_dx, y + text_dy);
                let font = self.font_id(bold);
                if spaced {
                    let mut job = LayoutJob::default();
                    job.append(
                        run.trim_end(),
                        0.0,
                        TextFormat {
                            font_id: font,
                            color: fg,
                            extra_letter_spacing: cw - self.glyph_w,
                            ..Default::default()
                        },
                    );
                    let galley = painter.layout_job(job);
                    painter.galley(pos, galley, fg);
                } else {
                    painter.text(pos, Align2::LEFT_TOP, run.trim_end(), font, fg);
                }
                if bold && !self.fonts.real_bold {
                    // no bold face: overstrike half a pixel to the right
                    painter.text(
                        pos + Vec2::new(0.5 / ppp.max(1.0) + 0.5, 0.0),
                        Align2::LEFT_TOP,
                        run.trim_end(),
                        self.font_id(false),
                        fg,
                    );
                }
                run.clear();
            };
            for col in 0..ncell {
                let cell = &line.cells[col];
                let st = &styles[col];
                if cell.attr & A_PAD != 0 {
                    continue;
                }
                let c = cell.c;
                let simple = (' '..='~').contains(&c) && cell.attr & (A_COMB | A_WIDE) == 0;
                if simple {
                    let key = (st.fg, st.bold);
                    if run_style != Some(key) || run_start + run.len() != col {
                        flush(&mut run, run_start, run_style);
                        run_start = col;
                        run_style = Some(key);
                    }
                    run.push(c);
                } else {
                    flush(&mut run, run_start, run_style);
                    run_style = None;
                    let span = if cell.attr & A_WIDE != 0 { 2.0 } else { 1.0 };
                    let cell_rect = Rect::from_min_size(pos2(origin.x + col as f32 * cw, y), Vec2::new(cw * span, ch));
                    if boxdraw::handles(c) {
                        boxdraw::draw(&painter, cell_rect, c, st.fg, ppp);
                    } else if c != ' ' {
                        let mut text = c.to_string();
                        if cell.attr & A_COMB != 0 {
                            if let Some(x) = line.combining(col) {
                                text.push_str(x);
                            }
                        }
                        let galley = painter.layout_no_wrap(text, self.font_id(st.bold), st.fg);
                        let gw = galley.size().x;
                        let x = if gw < cell_rect.width() {
                            cell_rect.left() + snap((cell_rect.width() - gw) / 2.0)
                        } else {
                            cell_rect.left()
                        };
                        painter
                            .with_clip_rect(cell_rect.expand2(Vec2::new(cw * 0.5, 0.0)).intersect(rect))
                            .galley(pos2(x, y + text_dy), galley, st.fg);
                    }
                }
            }
            flush(&mut run, run_start, run_style);

            // underlines
            let mut ul: Option<(usize, Color32)> = None;
            let uy = snap(y + ch - (1.5f32).max(ch * 0.08));
            let uw = (1.0f32).max((ch * ppp / 16.0).round()) / ppp;
            for col in 0..=ncell {
                let cur = if col < ncell && styles[col].underline {
                    Some(styles[col].fg)
                } else {
                    None
                };
                match (ul, cur) {
                    (Some((_, c0)), Some(c1)) if c0 == c1 => {}
                    (prev, _) => {
                        if let Some((start, color)) = prev {
                            painter.rect_filled(
                                Rect::from_min_max(
                                    pos2(origin.x + start as f32 * cw, uy),
                                    pos2(origin.x + col as f32 * cw, uy + uw),
                                ),
                                0.0,
                                color,
                            );
                        }
                        ul = cur.map(|c| (col, c));
                    }
                }
            }
        }

        self.draw_cursor(&painter, term, origin, top, ppp);
        if !self.ghost.is_empty() && term.cursor_visible {
            // suggestion: the text colour faded towards the background
            let idx = term.scrollback.len() + term.y;
            if let Some(row) = idx.checked_sub(top).filter(|r| *r < rows) {
                let vt = (c32(term.colors.fg), c32(term.colors.bg));
                let (fg, back) = if term.reverse_video { (vt.1, vt.0) } else { vt };
                let color = crate::gui::theme::mix(back, fg, 0.45);
                let font = self.font_id(false);
                let y = origin.y + row as f32 * ch + text_dy;
                let mut col = term.x;
                for c in self.ghost.chars() {
                    let w = if c.is_ascii() { 1 } else { 2 };
                    if col + w > cols {
                        break;
                    }
                    // the block cursor covers its own cell: start after it
                    let x = origin.x + col as f32 * cw + text_dx;
                    painter.text(pos2(x, y), egui::Align2::LEFT_TOP, c, font.clone(), color);
                    col += w;
                }
            }
        }

        // visual bell: a brief flash of the whole area
        if let Some(until) = self.visual_bell {
            if Instant::now() < until {
                painter.rect_filled(rect, rounding, mix(bg, c32(term.colors.fg), 0.35).gamma_multiply(0.55));
                ctx.request_repaint_after(Duration::from_millis(15));
            } else {
                self.visual_bell = None;
            }
        }

        let sb_rect = self.scrollbar(ui, &painter, rect, s, p, interactive);
        if interactive {
            self.pointer(ui, rect, sb_rect, s, &mut actions);
        }

        // character info popup (Debug page)
        if let Some((c, sh, a)) = self.cfg.code_popup {
            let (mods, hover) = ctx.input(|i| (i.modifiers, i.pointer.hover_pos()));
            if (mods.ctrl, mods.shift, mods.alt) == (c, sh, a) {
                if let Some(pos) = hover.filter(|p| self.grid.contains(*p)) {
                    let at = self.pos_at(&s.term, pos, false);
                    let info = Self::from_abs(&s.term, at).and_then(|q| {
                        let line = s.term.line(q.line)?;
                        let cell = line.cells.get(q.col)?;
                        let wide = if cell.attr & crate::term::A_WIDE != 0 { 2 } else { 1 };
                        Some(format!(
                            "'{}'  U+{:04X}\nwidth {}  attr {:02X}  fg {:X}  bg {:X}\nline {}  column {}",
                            if cell.c < ' ' { ' ' } else { cell.c },
                            cell.c as u32,
                            wide,
                            cell.attr,
                            cell.fg,
                            cell.bg,
                            q.line + 1,
                            q.col + 1
                        ))
                    });
                    if let Some(text) = info {
                        let galley = painter.layout_no_wrap(text, FontId::monospace(12.0), p.text);
                        let size = galley.size() + Vec2::new(16.0, 10.0);
                        let mut r = Rect::from_min_size(pos + Vec2::new(14.0, 18.0), size);
                        if r.right() > rect.right() {
                            r = r.translate(Vec2::new(rect.right() - r.right(), 0.0));
                        }
                        if r.bottom() > rect.bottom() {
                            r = r.translate(Vec2::new(0.0, -(size.y + 30.0)));
                        }
                        painter.rect(r, CornerRadius::same(6), p.chrome, Stroke::new(1.0, p.border), StrokeKind::Inside);
                        painter.galley(r.min + Vec2::new(8.0, 5.0), galley, p.text);
                    }
                }
            }
        }

        // size while resizing
        if let Some((text, until)) = &self.size_tip {
            if Instant::now() < *until {
                let galley = painter.layout_no_wrap(text.clone(), FontId::proportional(12.0), p.text);
                let size = galley.size() + Vec2::new(16.0, 8.0);
                let r = Rect::from_center_size(rect.center(), size);
                painter.rect(
                    r,
                    CornerRadius::same(6),
                    p.chrome,
                    Stroke::new(1.0, p.border),
                    StrokeKind::Inside,
                );
                painter.galley(r.min + Vec2::new(8.0, 4.0), galley, p.text);
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                self.size_tip = None;
            }
        }
        actions
    }

    fn draw_cursor(&mut self, painter: &egui::Painter, term: &Term, origin: egui::Pos2, top: usize, ppp: f32) {
        if !term.cursor_visible {
            return;
        }
        let rows = term.visible_rows();
        // row of the cursor in the view
        let cursor_idx = term.scrollback.len() + term.y;
        let row = if term.cursor_on_status() {
            rows - 1
        } else {
            match cursor_idx.checked_sub(top) {
                Some(r) if r < rows - term.status_shown as usize => r,
                _ => return,
            }
        };
        let Some(line) = term.line(cursor_idx) else { return };
        let mut x = term.x.min(term.cols - 1);
        if line.cells.get(x).is_some_and(|c| c.attr & A_PAD != 0) && x > 0 {
            x -= 1;
        }
        let cell = line.cells.get(x).copied().unwrap_or(Cell::BLANK);
        let wide = cell.attr & A_WIDE != 0;
        let (cw, ch) = (self.cell.x, self.cell.y);
        let r = Rect::from_min_size(
            pos2(origin.x + x as f32 * cw, origin.y + row as f32 * ch),
            Vec2::new(if wide { 2.0 * cw } else { cw }, ch),
        );
        let st = self.style(term, &cell, false, false);
        let color = term.colors.cursor.map(c32).unwrap_or(st.fg);
        let color = if color == st.bg { st.fg } else { color };
        if !self.focused {
            if self.cfg.kill_focus_cursor {
                painter.rect_stroke(r, 0.0, Stroke::new(1.0, color), StrokeKind::Inside);
            }
            return;
        }
        let on = !term.cursor_blink || (self.blink_origin.elapsed().as_millis() / BLINK_MS) % 2 == 0;
        if term.cursor_blink {
            let rest = BLINK_MS - self.blink_origin.elapsed().as_millis() % BLINK_MS;
            painter.ctx().request_repaint_after(Duration::from_millis(rest as u64 + 1));
        }
        if !on {
            return;
        }
        let px = 1.0 / ppp;
        match term.cursor_shape {
            CursorShape::Block => {
                painter.rect_filled(r, 0.0, color);
                if cell.c != ' ' && !boxdraw::handles(cell.c) {
                    let mut text = cell.c.to_string();
                    if cell.attr & A_COMB != 0 {
                        if let Some(xtra) = line.combining(x) {
                            text.push_str(xtra);
                        }
                    }
                    let ink = if super::theme::contrast(st.bg, color) > 1.6 { st.bg } else { st.fg };
                    let galley = painter.layout_no_wrap(text, self.font_id(st.bold), ink);
                    let gw = galley.size().x;
                    let dx = if gw < r.width() && !(' '..='~').contains(&cell.c) {
                        (r.width() - gw) / 2.0
                    } else {
                        self.cfg.font_space[0]
                    };
                    let dy = (ch - self.row_h) / 2.0 + self.cfg.font_space[2] / 2.0;
                    painter.galley(pos2(r.left() + dx, r.top() + (dy * ppp).round() / ppp), galley, ink);
                } else if boxdraw::handles(cell.c) {
                    boxdraw::draw(painter, r, cell.c, st.bg, ppp);
                }
            }
            CursorShape::Vertical => {
                let w = (2.0f32).max((cw * 0.15 * ppp).round()) * px;
                painter.rect_filled(Rect::from_min_size(r.min, Vec2::new(w, ch)), 0.0, color);
            }
            CursorShape::Horizontal => {
                let h = (2.0f32).max((ch * 0.12 * ppp).round()) * px;
                painter.rect_filled(
                    Rect::from_min_max(pos2(r.left(), r.bottom() - h), r.max),
                    0.0,
                    color,
                );
            }
        }
        if !self.preedit.is_empty() {
            let galley = painter.layout_no_wrap(self.preedit.clone(), self.font_id(false), st.bg);
            let pr = Rect::from_min_size(r.min, Vec2::new(galley.size().x.max(cw), ch));
            painter.rect_filled(pr, 0.0, st.fg);
            painter.galley(r.min, galley, st.bg);
        }
    }

    /// Screen rectangle of the text cursor, for the input method window.
    pub fn cursor_rect(&self, term: &Term) -> Rect {
        let top = self.top_index(term);
        let row = (term.scrollback.len() + term.y).saturating_sub(top);
        Rect::from_min_size(
            pos2(
                self.grid.left() + term.x as f32 * self.cell.x,
                self.grid.top() + row as f32 * self.cell.y,
            ),
            self.cell,
        )
    }

    fn scrollbar(
        &mut self,
        ui: &mut Ui,
        painter: &egui::Painter,
        rect: Rect,
        s: &Session,
        p: &Palette,
        interactive: bool,
    ) -> Rect {
        if !self.cfg.scrollbar {
            return Rect::NOTHING;
        }
        let term = &s.term;
        let track = Rect::from_min_max(pos2(rect.right() - SCROLLBAR_W, rect.top() + 2.0), pos2(rect.right(), rect.bottom() - 2.0));
        let total = term.total_lines() as f32;
        let page = term.visible_rows() as f32;
        if total <= page {
            self.sb_drag = None;
            return track;
        }
        let frac = (page / total).clamp(0.04, 1.0);
        let th = (track.height() * frac).max(24.0).min(track.height());
        let max_scroll = term.scrollback.len() as f32;
        let pos = 1.0 - self.scroll as f32 / max_scroll.max(1.0);
        let ty = track.top() + (track.height() - th) * pos;
        let thumb = Rect::from_min_size(pos2(track.left() + 3.0, ty), Vec2::new(SCROLLBAR_W - 5.0, th));
        let resp = ui.interact(track, ui.id().with("tt-scrollbar"), Sense::click_and_drag());
        let fg = c32(term.colors.fg);
        let bgc = Self::default_bg(term);
        let active = resp.hovered() || resp.dragged();
        painter.rect_filled(
            thumb,
            CornerRadius::same(3),
            mix(bgc, fg, if active { 0.50 } else { 0.24 }),
        );
        let _ = p;
        if interactive {
            if let Some(ptr) = resp.interact_pointer_pos() {
                if resp.drag_started() || (resp.clicked() && !thumb.contains(ptr)) {
                    // grab offset inside the thumb; a click on the track jumps there
                    self.sb_drag = Some(if thumb.contains(ptr) { ptr.y - thumb.top() } else { th / 2.0 });
                }
                if resp.dragged() || resp.clicked() {
                    let off = self.sb_drag.unwrap_or(th / 2.0);
                    let t = ((ptr.y - off - track.top()) / (track.height() - th).max(1.0)).clamp(0.0, 1.0);
                    self.scroll = ((1.0 - t) * max_scroll).round() as usize;
                }
            }
            if resp.drag_stopped() {
                self.sb_drag = None;
            }
        }
        track
    }

    // -------------------------------------------------------------- pointer

    fn pointer(&mut self, ui: &mut Ui, rect: Rect, sb: Rect, s: &mut Session, actions: &mut Vec<ViewAction>) {
        let area = Rect::from_min_max(rect.min, pos2(if sb == Rect::NOTHING { rect.right() } else { sb.left() }, rect.bottom()));
        let resp = ui.interact(area, ui.id().with("tt-term"), Sense::click_and_drag());
        let ctx = ui.ctx().clone();
        let (mods, hover_pos, scroll_delta) = ctx.input(|i| (i.modifiers, i.pointer.hover_pos(), i.smooth_scroll_delta));
        let pressed = |b: PointerButton| ctx.input(|i| i.pointer.button_pressed(b));
        let released = |b: PointerButton| ctx.input(|i| i.pointer.button_released(b));
        let inside = hover_pos.is_some_and(|p| area.contains(p)) && (resp.hovered() || resp.dragged());
        let pos = hover_pos.or(resp.interact_pointer_pos());
        let tracking = s.term.mouse_mode != MouseMode::None && !(self.cfg.disable_track_by_ctrl && mods.ctrl);

        // hover: URL hand cursor
        self.hover_url = None;
        if inside && !tracking {
            ctx.set_cursor_icon(self.cfg.mouse_cursor);
            if let (true, Some(pt)) = (self.cfg.clickable_url, pos) {
                let ap = self.pos_at(&s.term, pt, false);
                if let Some(bp) = Self::from_abs(&s.term, ap) {
                    if let Some(line) = s.term.line(bp.line) {
                        if let Some((a, b, url)) = Self::urls_in(line).into_iter().find(|(a, b, _)| bp.col >= *a && bp.col < *b) {
                            self.hover_url = Some((bp.line, a, b, url));
                            ctx.set_cursor_icon(CursorIcon::PointingHand);
                        }
                    }
                }
            }
        } else if inside {
            ctx.set_cursor_icon(CursorIcon::Default);
        }

        // wheel
        if inside && scroll_delta.y != 0.0 {
            let notches = scroll_delta.y / 40.0;
            let lines = (notches.abs() * self.cfg.wheel_lines as f32 / 1.0).ceil().max(1.0) as usize;
            let up = scroll_delta.y > 0.0;
            let Some(pt) = pos else { return };
            let (px, py) = ((pt.x - self.grid.left()) as i32, (pt.y - self.grid.top()) as i32);
            let reported = tracking
                && s.term.mouse_report(
                    MouseEvent::Wheel,
                    if up { 0 } else { 1 },
                    px,
                    py,
                    mods.shift,
                    mods.alt,
                    mods.ctrl,
                    self.cfg.disable_track_by_ctrl,
                );
            if reported {
                self.flush_reply(s);
            } else if s.term.wheel_to_cursor && s.term.appl_cursor && !(self.cfg.disable_wheel_by_ctrl && mods.ctrl) {
                let seq: &[u8] = if up { b"\x1bOA" } else { b"\x1bOB" };
                let mut out = Vec::new();
                for _ in 0..lines.min(100) {
                    out.extend_from_slice(seq);
                }
                s.send_raw(&out);
            } else {
                self.scroll_lines(&s.term, if up { lines as isize } else { -(lines as isize) });
            }
        }

        // buttons
        let buttons = [PointerButton::Primary, PointerButton::Middle, PointerButton::Secondary];
        for (i, b) in buttons.iter().enumerate() {
            if pressed(*b) && inside {
                self.buttons_down[i] = true;
                let Some(pt) = pos else { continue };
                let (px, py) = ((pt.x - self.grid.left()) as i32, (pt.y - self.grid.top()) as i32);
                if tracking
                    && s.term.mouse_report(
                        MouseEvent::Down,
                        i as i32,
                        px,
                        py,
                        mods.shift,
                        mods.alt,
                        mods.ctrl,
                        self.cfg.disable_track_by_ctrl,
                    )
                {
                    self.flush_reply(s);
                    self.last_cell = Some(self.cell_at(pt));
                    continue;
                }
                match i {
                    0 => self.begin_selection(&ctx, &s.term, pt, mods),
                    1 => {
                        if !s.ts.on("DisablePasteMouseMButton") {
                            actions.push(ViewAction::Paste { add_cr: false });
                        }
                    }
                    _ => {
                        if mods.ctrl && s.ts.on("EnablePopupMenu") {
                            actions.push(ViewAction::PopupMenu(pt));
                        } else if !s.ts.on("DisablePasteMouseRButton") {
                            actions.push(ViewAction::Paste { add_cr: false });
                        }
                    }
                }
            }
            if released(*b) && self.buttons_down[i] {
                self.buttons_down[i] = false;
                let pt = pos.unwrap_or(area.center());
                let (px, py) = ((pt.x - self.grid.left()) as i32, (pt.y - self.grid.top()) as i32);
                if tracking
                    && s.term.mouse_report(
                        MouseEvent::Up,
                        i as i32,
                        px,
                        py,
                        mods.shift,
                        mods.alt,
                        mods.ctrl,
                        self.cfg.disable_track_by_ctrl,
                    )
                {
                    self.flush_reply(s);
                } else if i == 0 {
                    if self.selecting.take().is_some() {
                        if self.has_selection() {
                            actions.push(ViewAction::SelectionDone);
                        } else if !self.dragged {
                            self.sel = None;
                            if let Some((_, _, _, url)) = &self.hover_url {
                                actions.push(ViewAction::OpenUrl(url.clone()));
                            }
                        }
                    }
                }
            }
        }

        // motion
        if let Some(pt) = pos {
            if self.press_pos.is_some_and(|p0| p0.distance(pt) > 3.0) {
                self.dragged = true;
            }
            if tracking {
                let c = self.cell_at(pt);
                if self.last_cell != Some(c) && (inside || self.buttons_down.iter().any(|b| *b)) {
                    self.last_cell = Some(c);
                    let (px, py) = ((pt.x - self.grid.left()) as i32, (pt.y - self.grid.top()) as i32);
                    if s.term.mouse_report(
                        MouseEvent::Move,
                        0,
                        px,
                        py,
                        mods.shift,
                        mods.alt,
                        mods.ctrl,
                        self.cfg.disable_track_by_ctrl,
                    ) {
                        self.flush_reply(s);
                    }
                }
            } else if self.selecting.is_some() && self.buttons_down[0] {
                self.extend_selection(&s.term, pt);
                // dragging beyond the edge scrolls
                if pt.y < area.top() {
                    self.scroll_lines(&s.term, 1);
                    ctx.request_repaint_after(Duration::from_millis(30));
                } else if pt.y > area.bottom() {
                    self.scroll_lines(&s.term, -1);
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
            }
        }
    }

    fn flush_reply(&mut self, s: &mut Session) {
        if !s.term.reply.is_empty() {
            let r = std::mem::take(&mut s.term.reply);
            s.send_raw(&r);
        }
    }

    fn begin_selection(&mut self, ctx: &egui::Context, term: &Term, pt: egui::Pos2, mods: egui::Modifiers) {
        self.press_pos = Some(pt);
        self.dragged = false;
        let clicks = ctx.input(|i| {
            if i.pointer.button_triple_clicked(PointerButton::Primary) {
                3
            } else if i.pointer.button_double_clicked(PointerButton::Primary) {
                2
            } else {
                1
            }
        });
        let at = self.pos_at(term, pt, true);
        let at_cell = self.pos_at(term, pt, false);
        if mods.shift && self.sel.is_some() {
            // extend the existing selection
            self.selecting = Some(SelMode::Char);
            self.extend_selection(term, pt);
            return;
        }
        match clicks {
            1 => {
                let mode = if mods.alt { SelMode::Box } else { SelMode::Char };
                self.selecting = Some(mode);
                self.sel = Some(Selection {
                    anchor: at,
                    end: at,
                    boxed: mode == SelMode::Box,
                });
                self.sel_origin = None;
            }
            2 => {
                self.selecting = Some(SelMode::Word);
                if let Some(bp) = Self::from_abs(term, at_cell) {
                    if let Some((a, b)) = term.word_at(bp, &self.cfg.delims, self.cfg.delim_dbcs) {
                        let (a, b) = (Self::to_abs(term, a), Self::to_abs(term, b));
                        self.sel = Some(Selection {
                            anchor: a,
                            end: b,
                            boxed: false,
                        });
                        self.sel_origin = Some((a, b));
                        self.dragged = true;
                    }
                }
            }
            _ => {
                self.selecting = Some(SelMode::Line);
                let a = AbsPos { line: at.line, col: 0 };
                let b = AbsPos {
                    line: at.line,
                    col: term.cols,
                };
                self.sel = Some(Selection {
                    anchor: a,
                    end: b,
                    boxed: false,
                });
                self.sel_origin = Some((a, b));
                self.dragged = true;
            }
        }
    }

    fn extend_selection(&mut self, term: &Term, pt: egui::Pos2) {
        let Some(mode) = self.selecting else { return };
        let Some(sel) = &mut self.sel else { return };
        match mode {
            SelMode::Char | SelMode::Box => {
                let at = {
                    let fx = (pt.x - self.grid.left()) / self.cell.x;
                    let col = fx.round().clamp(0.0, term.cols as f32) as usize;
                    let row = ((pt.y - self.grid.top()) / self.cell.y).floor();
                    let row = row.clamp(0.0, term.visible_rows() as f32 - 1.0) as usize;
                    let top = term.scrollback.len().saturating_sub(self.scroll);
                    let line = (top + row).min(term.total_lines().saturating_sub(1));
                    Self::to_abs(term, Pos { line, col })
                };
                sel.end = at;
            }
            SelMode::Word | SelMode::Line => {
                let Some((oa, ob)) = self.sel_origin else { return };
                let fx = (pt.x - self.grid.left()) / self.cell.x;
                let col = fx.floor().clamp(0.0, term.cols as f32 - 1.0) as usize;
                let row = ((pt.y - self.grid.top()) / self.cell.y).floor();
                let row = row.clamp(0.0, term.visible_rows() as f32 - 1.0) as usize;
                let top = term.scrollback.len().saturating_sub(self.scroll);
                let line = (top + row).min(term.total_lines().saturating_sub(1));
                let (wa, wb) = if mode == SelMode::Line {
                    (Pos { line, col: 0 }, Pos { line, col: term.cols })
                } else {
                    term.word_at(Pos { line, col }, &self.cfg.delims, self.cfg.delim_dbcs)
                        .unwrap_or((Pos { line, col }, Pos { line, col: col + 1 }))
                };
                let (wa, wb) = (Self::to_abs(term, wa), Self::to_abs(term, wb));
                if wa < oa {
                    sel.anchor = ob;
                    sel.end = wa;
                } else {
                    sel.anchor = oa;
                    sel.end = wb.max(ob);
                }
            }
        }
    }
}

/// Edit > Copy table: runs of blanks become one tab.
pub fn to_table(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let cols: Vec<&str> = line.split(' ').filter(|c| !c.is_empty()).collect();
        out.push_str(&cols.join("\t"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_copy() {
        assert_eq!(to_table("a   b  c\n 1 2    3"), "a\tb\tc\n1\t2\t3");
    }

    #[test]
    fn url_detection() {
        let mut line = crate::term::Line::blank(60);
        for (i, c) in "see https://example.com/a?b=1, and (http://x.y/z).".chars().enumerate() {
            line.cells[i].c = c;
        }
        let u = TermView::urls_in(&line);
        assert_eq!(u.len(), 2);
        assert_eq!(u[0].2, "https://example.com/a?b=1");
        assert_eq!((u[0].0, u[0].1), (4, 29));
        assert_eq!(u[1].2, "http://x.y/z");
    }
}
