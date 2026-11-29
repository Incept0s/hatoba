//! Escape sequence interpreter (vtterm.c).

use super::*;
use crate::charset::{Cs, Decoded, *};

const BEL: u8 = 0x07;
const ESC: u8 = 0x1B;
const ST: u8 = 0x9C;
const MAX_PARAMS: usize = 32;
const MAX_PARAM: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum State {
    #[default]
    First,
    Esc,
    Csi,
    Dcs,
    Osc,
    Ignore,
    Dle,
    Can,
}

#[derive(Default)]
pub(super) struct Parser {
    state: State,
    /// (value, is a sub-parameter introduced by ':')
    params: Vec<(u32, bool)>,
    cur: Option<u32>,
    cur_sub: bool,
    prv: u8,
    inter: Vec<u8>,
    first_prm: bool,
    just_after_esc: bool,
    esc_flag: bool,
    buf: Vec<u8>,
    osc_num: u32,
    osc_has_str: bool,
    can_state: u8,
    cr_seen: bool,
    /// DECSCL lowered the conformance level
    pub level_forced: bool,
    /// Bytes of an incomplete `CSI 4 i` while in printer controller mode.
    stop: bool,
}

impl Parser {
    fn clear_params(&mut self) {
        self.params.clear();
        self.cur = None;
        self.cur_sub = false;
        self.prv = 0;
        self.inter.clear();
        self.first_prm = true;
    }

    fn end_param(&mut self) {
        if self.params.len() < MAX_PARAMS {
            self.params.push((self.cur.unwrap_or(0), self.cur_sub));
        }
        self.cur = None;
    }
}

impl Term {
    fn p(&self, i: usize) -> u32 {
        self.parser.params.get(i).map(|p| p.0).unwrap_or(0)
    }

    /// Parameter with 0 meaning 1.
    fn p1(&self, i: usize) -> usize {
        self.p(i).max(1) as usize
    }

    fn nparam(&self) -> usize {
        self.parser.params.len()
    }

    pub(super) fn send_csi(&mut self, s: &str) {
        if self.send_8bit {
            self.reply.push(0x9B);
        } else {
            self.reply.extend_from_slice(b"\x1b[");
        }
        self.reply.extend_from_slice(s.as_bytes());
    }

    fn send_dcs(&mut self, s: &[u8]) {
        if self.send_8bit {
            self.reply.push(0x90);
            self.reply.extend_from_slice(s);
            self.reply.push(ST);
        } else {
            self.reply.extend_from_slice(b"\x1bP");
            self.reply.extend_from_slice(s);
            self.reply.extend_from_slice(b"\x1b\\");
        }
    }

    fn send_osc(&mut self, s: &str, term: u8) {
        if self.send_8bit {
            self.reply.push(0x9D);
        } else {
            self.reply.extend_from_slice(b"\x1b]");
        }
        self.reply.extend_from_slice(s.as_bytes());
        match term {
            BEL => self.reply.push(BEL),
            _ if self.send_8bit => self.reply.push(ST),
            _ => self.reply.extend_from_slice(b"\x1b\\"),
        }
    }

    /// Interpret bytes from the host.  Returns how many were consumed: fewer
    /// than given when the rest belongs to someone else (TEK window, a file
    /// transfer that was started automatically).
    pub fn feed(&mut self, data: &[u8]) -> usize {
        self.parser.stop = false;
        let mut i = 0;
        while i < data.len() {
            let b = data[i];
            i += 1;
            if self.debug_mode != 0 {
                self.debug_put(b);
                continue;
            }
            match self.parser.state {
                State::First => {
                    // plain ASCII is by far the most common case
                    if (0x20..0x7F).contains(&b) && self.dec.is_plain() && !self.printer_mode {
                        self.parser.cr_seen = false;
                        self.put_char(b as char);
                    } else {
                        self.parse_first(b);
                    }
                }
                State::Esc => self.escape_sequence(b),
                State::Csi => self.control_sequence(b),
                State::Dcs => self.device_control(b),
                State::Osc => self.xsequence(b),
                State::Ignore => self.ignore_string(b),
                State::Dle => {
                    self.parser.state = State::First;
                    if self.cfg.bplus_auto && b == b'B' {
                        self.events.push(Event::BPlusAutoRecv);
                        self.parser.stop = true;
                    }
                }
                State::Can => self.can_seen(b),
            }
            if self.parser.stop {
                break;
            }
        }
        i
    }

    fn parse_first(&mut self, b: u8) {
        if self.printer_mode {
            self.printer_byte(b);
            return;
        }
        let mut buf = [Decoded::Ctrl(0); 8];
        let mut n = 0;
        self.dec.feed(b, &mut |d| {
            if n < buf.len() {
                buf[n] = d;
                n += 1;
            }
        });
        for d in &buf[..n] {
            match *d {
                Decoded::Char(c) => {
                    self.parser.cr_seen = false;
                    self.put_char(c);
                }
                Decoded::Ctrl(c) => self.parse_control(c),
            }
        }
    }

    fn debug_put(&mut self, b: u8) {
        match self.debug_mode {
            1 => {
                let save = self.pen;
                if b >= 0x80 {
                    self.pen.attr |= A_REVERSE;
                    self.put_char('~');
                }
                let c = b & 0x7F;
                if c < 0x20 {
                    self.pen.attr |= A_REVERSE;
                    self.put_char('^');
                    self.put_char((c + 0x40) as char);
                } else if c == 0x7F {
                    self.pen.attr |= A_REVERSE;
                    self.put_char('<');
                    for ch in "DEL>".chars() {
                        self.put_char(ch);
                    }
                } else {
                    self.put_char(c as char);
                }
                self.pen = save;
            }
            2 => {
                for ch in format!("{b:02X} ").chars() {
                    self.put_char(ch);
                }
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------- controls

    fn line_feed(&mut self, b: u8) {
        if self.auto_print && (0x0A..=0x0C).contains(&b) {
            let mut text = self.lines[self.y].text(0, usize::MAX, true).into_bytes();
            text.push(b);
            self.events.push(Event::PrinterData(text));
        }
        if !self.on_status {
            let y = self.y;
            self.index();
            let _ = y;
        }
        if self.lf_mode {
            self.carriage_return();
        }
    }

    fn parse_control(&mut self, mut b: u8) {
        if self.printer_mode {
            self.printer_byte(b);
            return;
        }
        if b >= 0x80 {
            if !self.dec.enc.is_japanese() {
                if !self.cfg.accept_8bit_ctrl {
                    self.put_char(b as char);
                    return;
                }
            } else {
                if !self.cfg.accept_8bit_ctrl {
                    return;
                }
                if self.vt_level < 2 {
                    b &= 0x7F;
                }
            }
        }
        if self.tap_enabled && b < 0x20 && b != ESC {
            self.tap.push(b as char);
        }
        let was_cr = std::mem::replace(&mut self.parser.cr_seen, false);
        match b {
            0x05 => {
                let a = self.cfg.answerback.clone();
                self.reply.extend_from_slice(&a);
            }
            BEL => {
                if let Some(kind) = self.cfg.beep {
                    self.events.push(Event::Bell(kind));
                }
            }
            0x08 => self.backspace(),
            0x09 => self.tab(),
            0x0A => {
                // ProcessLF
                match self.cfg.cr_receive {
                    CrMode::Lf => {
                        self.carriage_return();
                        self.line_feed(b);
                    }
                    CrMode::Auto => {
                        if !was_cr {
                            self.carriage_return();
                            self.line_feed(b);
                        }
                    }
                    _ => self.line_feed(b),
                }
            }
            0x0B => self.line_feed(b),
            0x0C => {
                if self.cfg.auto_win_switch && self.parser.just_after_esc {
                    self.events.push(Event::EnterTek);
                    self.reply_tek(&[ESC, b]);
                } else {
                    self.line_feed(b);
                }
            }
            0x0D => {
                // ProcessCR
                self.carriage_return();
                match self.cfg.cr_receive {
                    CrMode::CrLf => self.line_feed(0x0A),
                    CrMode::Auto => {
                        self.line_feed(0x0A);
                        self.parser.cr_seen = true;
                    }
                    _ => {}
                }
            }
            0x0E => {
                if self.cfg.shift_flags & SHIFT_SO != 0 {
                    if self.dec.enc == Enc::Jis && self.dec.jis7_katakana {
                        self.dec.designate(1, Cs::Katakana);
                    }
                    self.dec.invoke_gl(1);
                }
            }
            0x0F => {
                if self.cfg.shift_flags & SHIFT_SI != 0 {
                    self.dec.invoke_gl(0);
                }
            }
            0x10 => {
                if self.cfg.bplus_auto {
                    self.parser.state = State::Dle;
                }
            }
            0x18 => {
                if self.cfg.zmodem_auto {
                    self.parser.state = State::Can;
                    self.parser.can_state = 0;
                } else {
                    self.parser.state = State::First;
                }
            }
            0x1A => self.parser.state = State::First,
            ESC => {
                self.parser.inter.clear();
                self.parser.just_after_esc = true;
                self.parser.state = State::Esc;
            }
            0x1C..=0x1F => {
                if self.cfg.auto_win_switch {
                    self.events.push(Event::EnterTek);
                    self.reply_tek(&[b]);
                }
            }
            // C1
            0x84 => self.line_feed(0),
            0x85 => {
                self.line_feed(0);
                self.carriage_return();
            }
            0x88 => {
                if self.cfg.tab_hts8 {
                    self.set_tab_stop();
                }
            }
            0x8D => self.reverse_index(),
            0x8E => {
                if self.cfg.shift_flags & SHIFT_SS2 != 0 {
                    self.dec.single_shift(2);
                }
            }
            0x8F => {
                if self.cfg.shift_flags & SHIFT_SS3 != 0 {
                    self.dec.single_shift(3);
                }
            }
            0x90 => {
                self.parser.clear_params();
                self.parser.buf.clear();
                self.parser.esc_flag = false;
                self.parser.state = State::Dcs;
            }
            0x98 | 0x9E | 0x9F => {
                self.parser.esc_flag = false;
                self.parser.state = State::Ignore;
            }
            0x9B => {
                self.parser.clear_params();
                self.parser.state = State::Csi;
            }
            0x9D => self.start_osc(),
            _ => {}
        }
    }

    /// Bytes that started TEK mode are handed over to the TEK emulator.
    fn reply_tek(&mut self, bytes: &[u8]) {
        self.tek_replay.extend_from_slice(bytes);
        self.parser.stop = true;
        self.parser.state = State::First;
    }

    fn start_osc(&mut self) {
        self.parser.clear_params();
        self.parser.buf.clear();
        self.parser.osc_num = 0;
        self.parser.osc_has_str = false;
        self.parser.esc_flag = false;
        self.parser.state = State::Osc;
    }

    fn can_seen(&mut self, b: u8) {
        // "**<CAN>B00" is ZRQINIT, "**<CAN>B01" is ZRINIT
        let st = self.parser.can_state;
        if st == 0 && b == b'B' {
            self.parser.can_state = 1;
        } else if st == 1 && b == b'0' {
            self.parser.can_state = 2;
        } else {
            if st == 2 {
                if b == b'0' {
                    self.events.push(Event::ZmodemAutoRecv);
                    self.parser.stop = true;
                } else if b == b'1' {
                    self.events.push(Event::ZmodemAutoSend);
                    self.parser.stop = true;
                }
            }
            self.parser.state = State::First;
            self.parser.can_state = 0;
        }
    }

    // --------------------------------------------------------- printer

    fn printer_byte(&mut self, b: u8) {
        // everything goes to the printer until "CSI 4 i"
        let seq = &mut self.prn_esc;
        let expect: &[u8] = b"\x1b[4i";
        if seq.len() < expect.len() && b == expect[seq.len()] {
            seq.push(b);
            if seq.len() == expect.len() {
                seq.clear();
                self.printer_mode = false;
                if !self.auto_print {
                    self.events.push(Event::PrinterClose);
                }
            }
            return;
        }
        if b == 0x9B && seq.is_empty() {
            seq.extend_from_slice(b"\x1b[");
            return;
        }
        let mut out = std::mem::take(seq);
        if b == ESC {
            self.prn_esc.push(b);
        } else {
            out.push(b);
        }
        if !out.is_empty() {
            self.events.push(Event::PrinterData(out));
        }
    }

    // ------------------------------------------------------------- ESC

    fn escape_sequence(&mut self, b: u8) {
        match b {
            0..=0x1F => self.parse_control(b),
            0x20..=0x2F => {
                if self.parser.inter.len() < 4 {
                    self.parser.inter.push(b);
                }
            }
            0x30..=0x7E => self.parse_escape(b),
            0x80..=0x9F => self.parse_control(b),
            _ => {
                self.parser.state = State::First;
                self.parse_first(b);
            }
        }
        self.parser.just_after_esc = false;
    }

    fn auto_invoke_g0(&mut self, dist: usize) {
        if self.cfg.auto_invoke && dist == 0 {
            self.dec.invoke_gl(0);
        }
    }

    fn esc_dbcs_select(&mut self, b: u8) {
        if !self.dec.enc.is_japanese() {
            return;
        }
        let inter = self.parser.inter.clone();
        match inter.len() {
            1 => {
                if b == b'@' || b == b'B' {
                    self.dec.designate(0, Cs::Kanji);
                    self.auto_invoke_g0(0);
                }
            }
            2 => {
                let dist = (inter[1].wrapping_sub(b'(') & 3) as usize;
                if matches!(b, b'1' | b'3' | b'@' | b'B') {
                    self.dec.designate(dist, Cs::Kanji);
                    self.auto_invoke_g0(dist);
                }
            }
            _ => {}
        }
    }

    fn esc_sbcs_select(&mut self, b: u8) {
        let dist = (self.parser.inter[0].wrapping_sub(b'(') & 3) as usize;
        match b {
            b'0' => self.dec.designate(dist, Cs::Special),
            b'<' | b'>' | b'A' | b'B' | b'H' | b'J' => self.dec.designate(dist, Cs::Ascii),
            b'I' => {
                if self.dec.enc.is_japanese() {
                    self.dec.designate(dist, Cs::Katakana);
                }
            }
            _ => {}
        }
        self.auto_invoke_g0(dist);
    }

    fn parse_escape(&mut self, b: u8) {
        let inter = self.parser.inter.clone();
        self.parser.state = State::First;
        match inter.len() {
            0 => match b {
                b'6' => {
                    // DECBI
                    if self.in_margins() {
                        if self.x == self.margins().2 {
                            self.scroll_right(1);
                        } else {
                            let (x, y) = (self.x, self.y);
                            self.move_cursor(x - 1, y);
                        }
                    }
                }
                b'7' => self.save_cursor(),
                b'8' => self.restore_cursor(),
                b'9' => {
                    // DECFI
                    if self.in_margins() {
                        if self.x == self.margins().3 {
                            self.scroll_left(1);
                        } else {
                            let (x, y) = (self.x, self.y);
                            self.move_cursor(x + 1, y);
                        }
                    }
                }
                b'=' => self.appl_keypad = true,
                b'>' => self.appl_keypad = false,
                b'D' => self.line_feed(0),
                b'E' => {
                    let y = self.y;
                    self.move_cursor(0, y);
                    self.line_feed(0);
                }
                b'H' => {
                    if self.cfg.tab_hts7 {
                        self.set_tab_stop();
                    }
                }
                b'M' => self.reverse_index(),
                b'N' => {
                    if self.cfg.shift_flags & SHIFT_SS2 != 0 {
                        self.dec.single_shift(2);
                    }
                }
                b'O' => {
                    if self.cfg.shift_flags & SHIFT_SS3 != 0 {
                        self.dec.single_shift(3);
                    }
                }
                b'P' => {
                    self.parser.clear_params();
                    self.parser.buf.clear();
                    self.parser.esc_flag = false;
                    self.parser.state = State::Dcs;
                }
                b'X' | b'^' | b'_' => {
                    self.parser.esc_flag = false;
                    self.parser.state = State::Ignore;
                }
                b'Z' => self.answer_terminal_type(),
                b'[' => {
                    self.parser.clear_params();
                    self.parser.state = State::Csi;
                }
                b'\\' => {}
                b']' => self.start_osc(),
                b'c' => {
                    self.hard_reset();
                    self.udk.clear();
                    self.clear_buffer();
                    self.events.push(Event::HardReset);
                }
                b'g' => self.events.push(Event::Bell(Beep::Visual)),
                b'n' => {
                    if self.cfg.shift_flags & SHIFT_LS2 != 0 {
                        self.dec.invoke_gl(2);
                    }
                }
                b'o' => {
                    if self.cfg.shift_flags & SHIFT_LS3 != 0 {
                        self.dec.invoke_gl(3);
                    }
                }
                b'|' => {
                    if self.cfg.shift_flags & SHIFT_LS3R != 0 {
                        self.dec.invoke_gr(3);
                    }
                }
                b'}' => {
                    if self.cfg.shift_flags & SHIFT_LS2R != 0 {
                        self.dec.invoke_gr(2);
                    }
                }
                b'~' => {
                    if self.cfg.shift_flags & SHIFT_LS1R != 0 {
                        self.dec.invoke_gr(1);
                    }
                }
                _ => {}
            },
            1 => match inter[0] {
                b' ' => match b {
                    b'F' => self.send_8bit = false,
                    b'G' => {
                        if self.vt_level >= 2 {
                            self.send_8bit = true;
                        }
                    }
                    _ => {}
                },
                b'#' => {
                    if b == b'8' {
                        self.fill_with_e();
                        let rows = self.rows;
                        let cols = self.cols;
                        self.set_tb_margins(0, rows - 1);
                        self.set_lr_margins(0, cols - 1);
                        self.move_cursor(0, 0);
                    }
                }
                b'$' => self.esc_dbcs_select(b),
                b'(' | b')' | b'*' | b'+' => self.esc_sbcs_select(b),
                _ => {}
            },
            2 => {
                if inter[0] == b'$' && (b'('..=b'+').contains(&inter[1]) {
                    self.esc_dbcs_select(b);
                } else if inter[0] == b'%' && inter[1] == b'!' && b == b'0' && self.cfg.auto_win_switch {
                    self.events.push(Event::EnterTek);
                    self.reply_tek(&[]);
                }
            }
            _ => {}
        }
    }

    fn answer_terminal_type(&mut self) {
        let body = match self.cfg.terminal_id {
            TermId::Vt100 => "1;2",
            TermId::Vt100J => "5;2",
            TermId::Vt101 => "1;0",
            TermId::Vt102 => "6",
            TermId::Vt102J => "15",
            TermId::Vt220J => "62;1;2;5;6;7;8",
            TermId::Vt282 => "62;1;2;4;5;6;7;8;10;11",
            TermId::Vt320 => "63;1;2;6;7;8;9",
            TermId::Vt382 => "63;1;2;4;5;6;7;8;10;15",
            TermId::Vt420 => "64;1;2;6;7;8;9;15;18;19;21",
            TermId::Vt520 => "65;1;2;7;9;12;18;19;21;23;24;42;44;45;46",
            TermId::Vt525 => "65;1;2;7;9;12;18;19;21;22;23;24;42;44;45;46",
        };
        if self.cfg.terminal_id < TermId::Vt320 || !self.send_8bit {
            self.reply.extend_from_slice(b"\x1b[?");
        } else {
            self.reply.extend_from_slice(b"\x9b?");
        }
        self.reply.extend_from_slice(body.as_bytes());
        self.reply.push(b'c');
    }

    // ------------------------------------------------------ save/restore

    fn saved_slot(&self) -> usize {
        if self.on_status {
            1
        } else if self.alt_screen {
            2
        } else {
            0
        }
    }

    pub(super) fn save_cursor(&mut self) {
        let slot = self.saved_slot();
        self.saved[slot] = Some(SavedCursor {
            x: self.x,
            y: self.y,
            pen: self.pen,
            g: self.dec.g,
            gl: self.dec.gl,
            gr: self.dec.gr,
            wrap: self.wrap_pending(),
            origin: self.origin,
            autowrap: self.autowrap,
        });
    }

    pub(super) fn restore_cursor(&mut self) {
        let slot = self.saved_slot();
        match self.saved[slot].clone() {
            Some(s) => {
                self.move_cursor(s.x, s.y);
                self.pen = s.pen;
                self.dec.g = s.g;
                self.dec.gl = s.gl;
                self.dec.gr = s.gr;
                self.origin = s.origin;
                self.autowrap = s.autowrap;
                let w = s.wrap && self.x == self.cols - 1;
                self.set_wrap_pending(w);
            }
            None => {
                self.move_cursor(0, 0);
                self.pen = Pen::default();
                self.dec.reset();
                self.origin = false;
            }
        }
    }

    pub(super) fn hard_reset(&mut self) {
        self.show_status_line(false);
        if self.alt_screen {
            self.restore_screen();
            self.alt_screen = false;
        }
        self.saved = [None, None, None];
        self.insert_mode = false;
        self.autowrap = true;
        self.origin = false;
        self.lf_mode = false;
        self.keyb_enabled = true;
        self.auto_repeat = true;
        self.appl_cursor = false;
        self.appl_keypad = false;
        self.appl_escape = 0;
        self.cursor_visible = true;
        self.bracketed_paste = false;
        self.focus_report = false;
        self.mouse_mode = MouseMode::None;
        self.mouse_ext = MouseExt::None;
        self.wheel_to_cursor = self.cfg.wheel_to_cursor;
        self.clear_then_home = false;
        self.send_8bit = self.cfg.send_8bit_ctrl;
        self.vt_level = self.cfg.terminal_id.level();
        self.parser.level_forced = false;
        self.bs_key_bs = None;
        self.rect_mode = false;
        self.print_ex = false;
        if self.reverse_video {
            self.reverse_video = false;
            self.events.push(Event::ColorsChanged);
        }
        self.set_lr_mode(false);
        let (rows, cols) = (self.rows, self.cols);
        self.set_tb_margins(0, rows - 1);
        self.set_lr_margins(0, cols - 1);
        self.reset_tabs();
        self.dec.reset();
        self.pen = Pen::default();
        self.set_wrap_pending(false);
        self.dec_locator = 0;
        self.title_stack.clear();
        self.parser.state = State::First;
        self.dirty = true;
    }

    fn soft_reset(&mut self) {
        self.auto_repeat = true;
        self.cursor_visible = true;
        self.insert_mode = false;
        self.origin = false;
        self.appl_keypad = false;
        self.appl_cursor = false;
        self.appl_escape = 0;
        self.wheel_to_cursor = self.cfg.wheel_to_cursor;
        if self.on_status {
            self.to_main_screen();
        }
        let (rows, cols) = (self.rows, self.cols);
        self.set_tb_margins(0, rows - 1);
        self.set_lr_margins(0, cols - 1);
        self.dec.reset();
        self.pen = Pen::default();
        let slot = if self.alt_screen { 2 } else { 0 };
        self.saved[slot] = Some(SavedCursor {
            x: 0,
            y: 0,
            pen: self.pen,
            g: self.dec.g,
            gl: self.dec.gl,
            gr: self.dec.gr,
            wrap: false,
            origin: false,
            autowrap: self.autowrap,
        });
        self.ime_open = false;
        self.dirty = true;
    }

    // ------------------------------------------------------------- CSI

    fn control_sequence(&mut self, b: u8) {
        match b {
            0..=0x1F => self.parse_control(b),
            0x20..=0x2F => {
                if self.parser.inter.len() < 4 {
                    self.parser.inter.push(b);
                }
            }
            b'0'..=b'9' => {
                let d = (b - b'0') as u32;
                let v = self.parser.cur.unwrap_or(0);
                self.parser.cur = Some((v * 10 + d).min(MAX_PARAM));
            }
            b':' => {
                self.parser.end_param();
                self.parser.cur_sub = true;
            }
            b';' => {
                self.parser.end_param();
                self.parser.cur_sub = false;
            }
            b'<'..=b'?' => {
                if self.parser.first_prm {
                    self.parser.prv = b;
                }
            }
            0x40..=0x7E => {
                if self.parser.cur.is_some() || !self.parser.params.is_empty() {
                    self.parser.end_param();
                }
                self.parser.state = State::First;
                if self.printer_mode {
                    return;
                }
                self.parse_cs(b);
            }
            0x80..=0x9F => self.parse_control(b),
            _ => {
                self.parser.state = State::First;
                self.parse_first(b);
            }
        }
        self.parser.first_prm = false;
    }

    fn parse_cs(&mut self, b: u8) {
        let inter = self.parser.inter.clone();
        let prv = self.parser.prv;
        match (inter.as_slice(), prv) {
            ([], 0) => self.cs_plain(b),
            ([], b'<') => self.cs_lt(b),
            ([], b'=') => {
                if b == b'c' && self.p(0) == 0 {
                    let s = format!("!|{:>8}", self.cfg.terminal_uid);
                    self.send_dcs(s.as_bytes());
                }
            }
            ([], b'>') => self.cs_gt(b),
            ([], b'?') => self.cs_quest(b),
            ([b' '], 0) => self.cs_space(b),
            ([b'!'], 0) => {
                if b == b'p' {
                    self.soft_reset();
                }
            }
            ([b'"'], 0) => self.cs_double(b),
            ([b'$'], 0) => self.cs_dol(b),
            ([b'*'], 0) => {
                if b == b'x' {
                    match self.p(0) {
                        0 | 1 => self.rect_mode = false,
                        2 => self.rect_mode = true,
                        _ => {}
                    }
                }
            }
            ([b'\''], 0) => self.cs_quote(b),
            ([b'$'], b'?') => {
                if b == b'p' {
                    self.request_mode(true);
                }
            }
            _ => {}
        }
    }

    fn cursor_up(&mut self, n: usize, affect_margin: bool) {
        if self.on_status {
            return;
        }
        let (top, ..) = self.margins();
        let limit = if affect_margin && self.y >= top { top } else { 0 };
        let y = self.y.saturating_sub(n).max(limit.min(self.y));
        let x = self.x;
        self.move_cursor(x, y);
    }

    fn cursor_down(&mut self, n: usize, affect_margin: bool) {
        if self.on_status {
            return;
        }
        let (_, bottom, ..) = self.margins();
        let limit = if affect_margin && self.y <= bottom {
            bottom
        } else {
            self.last_row()
        };
        let y = (self.y + n).min(limit.max(self.y));
        let x = self.x;
        self.move_cursor(x, y);
    }

    fn cursor_right(&mut self, n: usize, affect_margin: bool) {
        let (_, _, _, right) = self.margins();
        let limit = if affect_margin && self.x <= right {
            right
        } else {
            self.cols - 1
        };
        let x = (self.x + n).min(limit.max(self.x));
        let y = self.y;
        self.move_cursor(x, y);
    }

    fn cursor_left(&mut self, n: usize, affect_margin: bool) {
        let (_, _, left, _) = self.margins();
        let limit = if affect_margin && self.x >= left { left } else { 0 };
        let mut x = self.x;
        if self.wrap_pending() && !self.cfg.vt_compat_tab {
            // the cursor is logically beyond the last column
        }
        x = x.saturating_sub(n).max(limit.min(x));
        let y = self.y;
        self.move_cursor(x, y);
    }

    fn move_to_xy(&mut self, col: usize, row: usize) {
        let (top, bottom, left, right) = self.margins();
        if self.on_status {
            let x = col.saturating_sub(1);
            let y = self.y;
            self.move_cursor(x, y);
            return;
        }
        let (mut x, mut y) = (col.max(1) - 1, row.max(1) - 1);
        if self.origin {
            y = (y + top).min(bottom);
            x = (x + left).min(right);
        }
        self.move_cursor(x, y);
    }

    fn move_to_column(&mut self, col: usize) {
        let (_, _, left, right) = self.margins();
        let mut x = col.max(1) - 1;
        if self.origin {
            x = (x + left).min(right);
        }
        let y = self.y;
        self.move_cursor(x, y);
    }

    fn move_to_line(&mut self, row: usize) {
        if self.on_status {
            return;
        }
        let (top, bottom, ..) = self.margins();
        let mut y = row.max(1) - 1;
        if self.origin {
            y = (y + top).min(bottom);
        }
        let x = self.x;
        self.move_cursor(x, y);
    }

    fn cs_plain(&mut self, b: u8) {
        let n = self.p1(0);
        match b {
            b'@' => self.insert_chars(n),
            b'A' => self.cursor_up(n, true),
            b'B' => self.cursor_down(n, true),
            b'C' => self.cursor_right(n, true),
            b'D' => self.cursor_left(n, true),
            b'E' => {
                self.cursor_down(n, true);
                let (_, _, left, _) = self.margins();
                let x = if self.lr_mode() { left } else { 0 };
                let y = self.y;
                self.move_cursor(x, y);
            }
            b'F' => {
                self.cursor_up(n, true);
                let (_, _, left, _) = self.margins();
                let x = if self.lr_mode() { left } else { 0 };
                let y = self.y;
                self.move_cursor(x, y);
            }
            b'G' | b'`' => self.move_to_column(n),
            b'H' | b'f' => {
                let (row, col) = (self.p1(0), self.p1(1));
                self.move_to_xy(col, row);
            }
            b'I' => self.forward_tabs(n),
            b'J' => {
                let m = self.p(0);
                self.erase_display(m, false);
            }
            b'K' => {
                let m = self.p(0);
                self.erase_line(m, false);
            }
            b'L' => self.insert_lines(n),
            b'M' => self.delete_lines(n),
            b'P' => self.delete_chars(n),
            b'S' => {
                let (top, bottom, ..) = self.margins();
                if !self.on_status {
                    // scrolled lines of SU do not go to the scrollback
                    let alt = std::mem::replace(&mut self.alt_screen, true);
                    self.scroll_up_region(top, bottom, n);
                    self.alt_screen = alt;
                }
            }
            b'T' => {
                let (top, bottom, ..) = self.margins();
                if !self.on_status {
                    self.scroll_down_region(top, bottom, n);
                }
            }
            b'X' => self.erase_chars(n),
            b'Z' => self.backward_tabs(n),
            b'a' => self.cursor_right(n, false),
            b'b' => {
                if let Some(c) = self.last_char {
                    for _ in 0..n.min(self.cols * self.rows) {
                        self.put_char(c);
                    }
                }
            }
            b'c' => {
                if self.p(0) == 0 {
                    self.answer_terminal_type();
                }
            }
            b'd' => self.move_to_line(n),
            b'e' => self.cursor_down(n, false),
            b'g' => match self.p(0) {
                0 => {
                    if self.cfg.tab_tbc0 {
                        self.clear_tab_stop(false);
                    }
                }
                3 => {
                    if self.cfg.tab_tbc3 {
                        self.clear_tab_stop(true);
                    }
                }
                _ => {}
            },
            b'h' => self.ansi_mode(true),
            b'i' => self.media_copy(),
            b'j' => self.cursor_left(n, false),
            b'k' => self.cursor_up(n, false),
            b'l' => self.ansi_mode(false),
            b'm' => {
                let (mut pen, mut mask) = (self.pen, Pen::default());
                self.parse_sgr(&mut pen, &mut mask, 0);
                self.pen = pen;
            }
            b'n' => self.device_status(),
            b'r' => self.set_scroll_region(),
            b's' => {
                if self.lr_mode() {
                    let cols = self.cols;
                    let l = self.p1(0);
                    let r = if self.p(1) == 0 { cols } else { (self.p(1) as usize).min(cols) };
                    if l < r {
                        self.set_lr_margins(l - 1, r - 1);
                        self.home();
                    }
                } else {
                    self.save_cursor();
                }
            }
            b't' => self.window_ops(),
            b'u' => self.restore_cursor(),
            _ => {}
        }
    }

    fn home(&mut self) {
        let (top, _, left, _) = self.margins();
        if self.origin {
            self.move_cursor(left, top);
        } else {
            self.move_cursor(0, 0);
        }
    }

    fn set_scroll_region(&mut self) {
        if self.on_status {
            return;
        }
        let rows = self.rows;
        let top = self.p1(0);
        let bottom = if self.p(1) == 0 { rows } else { (self.p(1) as usize).min(rows) };
        if top < bottom {
            self.set_tb_margins(top - 1, bottom - 1);
            self.home();
        }
    }

    fn ansi_mode(&mut self, set: bool) {
        match self.p(0) {
            2 => self.keyb_enabled = !set,
            4 => self.insert_mode = set,
            12 => self.events.push(Event::LocalEcho(!set)),
            20 => {
                self.lf_mode = set;
                self.events.push(Event::CrSendCrLf(set));
            }
            33 => {
                if self.cfg.cursor_ctrl {
                    self.cursor_blink = !set;
                }
            }
            34 => {
                if self.cfg.cursor_ctrl {
                    self.cursor_shape = if set { CursorShape::Horizontal } else { CursorShape::Block };
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn media_copy(&mut self) {
        if !self.cfg.printer_ctrl {
            return;
        }
        match self.p(0) {
            0 => self.events.push(Event::PrintScreen {
                region_only: !self.print_ex,
            }),
            5 => {
                self.printer_mode = true;
                self.prn_esc.clear();
            }
            _ => {}
        }
    }

    fn device_status(&mut self) {
        match self.p(0) {
            5 => self.send_csi("0n"),
            6 => {
                let (top, _, left, _) = self.margins();
                let (x, y) = if self.on_status {
                    (self.x + 1, 1)
                } else if self.origin {
                    (self.x.saturating_sub(left) + 1, self.y.saturating_sub(top) + 1)
                } else {
                    (self.x + 1, self.y + 1)
                };
                self.send_csi(&format!("{y};{x}R"));
            }
            _ => {}
        }
    }

    /// SGR parameters starting at index `start` into `pen`; `mask` records
    /// what was touched (for DECCARA).
    fn parse_sgr(&mut self, pen: &mut Pen, mask: &mut Pen, start: usize) {
        let params: Vec<(u32, bool)> = if self.parser.params.len() > start {
            self.parser.params[start..].to_vec()
        } else {
            vec![(0, false)]
        };
        let color_ok = self.cfg.ansi_color;
        let mut i = 0;
        while i < params.len() {
            let (p, _) = params[i];
            i += 1;
            match p {
                0 => {
                    pen.attr &= A_PROTECT;
                    pen.fg = 0;
                    pen.bg = 0;
                    mask.attr |= A_SGR_MASK;
                    mask.fg = 1;
                    mask.bg = 1;
                }
                1 => {
                    pen.attr |= A_BOLD;
                    mask.attr |= A_BOLD;
                }
                4 => {
                    pen.attr |= A_UNDER;
                    mask.attr |= A_UNDER;
                    // 4:0 switches underline off
                    if params.get(i).is_some_and(|n| n.1) {
                        if params[i].0 == 0 {
                            pen.attr &= !A_UNDER;
                        }
                        while params.get(i).is_some_and(|n| n.1) {
                            i += 1;
                        }
                    }
                }
                5 => {
                    pen.attr |= A_BLINK;
                    mask.attr |= A_BLINK;
                }
                7 => {
                    pen.attr |= A_REVERSE;
                    mask.attr |= A_REVERSE;
                }
                22 => {
                    pen.attr &= !A_BOLD;
                    mask.attr |= A_BOLD;
                }
                24 => {
                    pen.attr &= !A_UNDER;
                    mask.attr |= A_UNDER;
                }
                25 => {
                    pen.attr &= !A_BLINK;
                    mask.attr |= A_BLINK;
                }
                27 => {
                    pen.attr &= !A_REVERSE;
                    mask.attr |= A_REVERSE;
                }
                30..=37 => {
                    if color_ok {
                        pen.fg = p - 30 + 1;
                        mask.fg = 1;
                    }
                }
                40..=47 => {
                    if color_ok {
                        pen.bg = p - 40 + 1;
                        mask.bg = 1;
                    }
                }
                38 | 48 => {
                    let sub_form = params.get(i).is_some_and(|n| n.1);
                    let mut args: Vec<u32> = Vec::new();
                    if sub_form {
                        while params.get(i).is_some_and(|n| n.1) {
                            args.push(params[i].0);
                            i += 1;
                        }
                    } else if let Some(&(kind, _)) = params.get(i) {
                        let n = match kind {
                            2 => 4,
                            5 => 2,
                            _ => 1,
                        };
                        for k in 0..n {
                            if let Some(v) = params.get(i + k) {
                                args.push(v.0);
                            }
                        }
                        i += n.min(params.len() - i);
                    }
                    let color = match args.first() {
                        Some(2) => {
                            // 38:2:r:g:b or 38:2:<colour space>:r:g:b
                            let rgb = if args.len() >= 5 { &args[2..5] } else if args.len() >= 4 { &args[1..4] } else { &[][..] };
                            if rgb.len() == 3 && self.cfg.xterm256 {
                                Some(
                                    TRUE_COLOR
                                        | (rgb[0].min(255) << 16)
                                        | (rgb[1].min(255) << 8)
                                        | rgb[2].min(255),
                                )
                            } else {
                                None
                            }
                        }
                        Some(5) => match args.get(1) {
                            Some(&n) if n < 256 && self.cfg.xterm256 => Some(n + 1),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let (Some(c), true) = (color, color_ok) {
                        if p == 38 {
                            pen.fg = c;
                            mask.fg = 1;
                        } else {
                            pen.bg = c;
                            mask.bg = 1;
                        }
                    }
                }
                39 => {
                    pen.fg = 0;
                    mask.fg = 1;
                }
                49 => {
                    pen.bg = 0;
                    mask.bg = 1;
                }
                90..=97 => {
                    if self.cfg.aixterm16 && color_ok {
                        pen.fg = p - 90 + 8 + 1;
                        mask.fg = 1;
                    }
                }
                100 if !self.cfg.aixterm16 => {
                    pen.fg = 0;
                    pen.bg = 0;
                    mask.fg = 1;
                    mask.bg = 1;
                }
                100..=107 => {
                    if self.cfg.aixterm16 && color_ok {
                        pen.bg = p - 100 + 8 + 1;
                        mask.bg = 1;
                    }
                }
                _ => {}
            }
        }
    }

    fn window_ops(&mut self) {
        let ctl = self.cfg.window_ctrl;
        let rep = self.cfg.window_report;
        let (p2, p3) = (self.p(1) as i32, self.p(2) as i32);
        let w = self.win;
        match self.p(0) {
            1 if ctl => self.events.push(Event::Window(WinOp::Restore)),
            2 if ctl => self.events.push(Event::Window(WinOp::Minimize)),
            3 if ctl => self.events.push(Event::Window(WinOp::Move(p2, p3))),
            4 if ctl => self.events.push(Event::Window(WinOp::ResizePixels(p3, p2))),
            5 if ctl => self.events.push(Event::Window(WinOp::Raise)),
            6 if ctl => self.events.push(Event::Window(WinOp::Lower)),
            7 if ctl => self.events.push(Event::Window(WinOp::Refresh)),
            8 if ctl => {
                let rows = if p2 <= 1 { 24 } else { p2 as usize };
                let cols = if p3 <= 1 { 80 } else { p3 as usize };
                self.events.push(Event::Resize(cols, rows));
            }
            9 if ctl => match p2 {
                0 => self.events.push(Event::Window(WinOp::Restore)),
                1 => self.events.push(Event::Window(WinOp::Maximize)),
                _ => {}
            },
            10 if ctl => match p2 {
                0 => self.events.push(Event::Window(WinOp::Restore)),
                1 => self.events.push(Event::Window(WinOp::Maximize)),
                2 => self.events.push(Event::Window(WinOp::ToggleMaximize)),
                _ => {}
            },
            11 if rep => self.send_csi(if w.iconified { "2t" } else { "1t" }),
            13 if rep => {
                let (x, y) = if p2 == 2 { w.client_pos } else { w.pos };
                if p2 <= 2 {
                    self.send_csi(&format!("3;{};{}t", x.max(0), y.max(0)));
                }
            }
            14 if rep => {
                let (x, y) = if p2 == 2 { w.size_px } else { w.client_px };
                if p2 <= 2 {
                    self.send_csi(&format!("4;{y};{x}t"));
                }
            }
            15 if rep => self.send_csi(&format!("5;{};{}t", w.screen_px.1, w.screen_px.0)),
            16 if rep => self.send_csi(&format!("6;{};{}t", w.cell_px.1, w.cell_px.0)),
            18 if rep => self.send_csi(&format!("8;{};{}t", self.rows, self.cols)),
            19 if rep => {
                let (cw, ch) = (w.cell_px.0.max(1), w.cell_px.1.max(1));
                self.send_csi(&format!("9;{};{}t", w.screen_px.1 / ch, w.screen_px.0 / cw));
            }
            20 | 21 => {
                let tag = if self.p(0) == 20 { 'L' } else { 'l' };
                match self.cfg.title_report {
                    TitleReport::Ignore => {}
                    TitleReport::Accept => {
                        let t = self.display_title();
                        self.send_osc(&format!("{tag}{t}"), ST);
                    }
                    TitleReport::Empty => self.send_osc(&tag.to_string(), ST),
                }
            }
            22 => {
                if p2 <= 2 && self.cfg.title_req != TitleReq::Off && self.title_stack.len() < 64 {
                    self.title_stack.push(self.title_remote.clone());
                }
            }
            23 => {
                if p2 <= 2 && self.cfg.title_req != TitleReq::Off {
                    if let Some(t) = self.title_stack.pop() {
                        self.title_remote = t;
                        self.events.push(Event::TitleChanged);
                    }
                }
            }
            _ => {}
        }
    }

    fn cs_lt(&mut self, b: u8) {
        match b {
            b'r' => {
                self.ime_open = self.saved_ime;
                self.events.push(Event::ImeOpen(self.ime_open));
            }
            b's' => self.saved_ime = self.ime_open,
            b't' => {
                self.ime_open = self.p(0) == 1;
                self.events.push(Event::ImeOpen(self.ime_open));
            }
            _ => {}
        }
    }

    fn cs_gt(&mut self, b: u8) {
        match b {
            b'c' => {
                if self.p(0) == 0 {
                    self.send_csi(">32;331;0c");
                }
            }
            b'J' => {
                // IO-8256 terminal
                if self.p(0) == 3 {
                    let (rows, cols) = (self.rows, self.cols);
                    let y0 = self.p1(1).min(rows);
                    let x0 = self.p1(2).min(cols);
                    let y1 = if self.p(3) == 0 { rows } else { (self.p(3) as usize).min(rows) };
                    let x1 = if self.p(4) == 0 { cols } else { (self.p(4) as usize).min(cols) };
                    if y0 <= y1 && x0 <= x1 {
                        self.erase_box(x0 - 1, y0 - 1, x1 - 1, y1 - 1, false);
                    }
                }
            }
            b'K' => match self.p(0) {
                3 => {
                    let cols = self.cols;
                    let a = self.p1(1).min(cols);
                    let c = self.p1(2).min(cols);
                    if a <= c {
                        let (x, y) = (self.x, self.y);
                        self.move_cursor(a - 1, y);
                        self.erase_chars(c - a + 1);
                        self.move_cursor(x, y);
                    }
                }
                5 => match self.p(1) {
                    d @ 3..=6 => {
                        let n = self.p(2) as usize;
                        self.draw_line(d, n);
                    }
                    12 => {
                        let c = self.p(2);
                        if c <= 7 {
                            self.pen.fg = 1 + match c {
                                3 => 4,
                                4 => 6,
                                5 => 3,
                                6 => 5,
                                other => other,
                            };
                        }
                    }
                    _ => {}
                },
                _ => {}
            },
            _ => {}
        }
    }

    fn cs_quest(&mut self, b: u8) {
        match b {
            b'J' => {
                let m = self.p(0);
                self.erase_display(m, true);
            }
            b'K' => {
                let m = self.p(0);
                self.erase_line(m, true);
            }
            b'h' => self.dec_mode(true),
            b'l' => self.dec_mode(false),
            b'i' => {
                if !self.cfg.printer_ctrl && self.p(0) != 4 {
                    return;
                }
                match self.p(0) {
                    1 => {
                        let mut text = self.lines[self.y].text(0, usize::MAX, true).into_bytes();
                        text.push(b'\n');
                        self.events.push(Event::PrinterData(text));
                        if !self.auto_print {
                            self.events.push(Event::PrinterClose);
                        }
                    }
                    4 => {
                        if self.auto_print {
                            self.auto_print = false;
                            self.events.push(Event::PrinterClose);
                        }
                    }
                    5 => self.auto_print = true,
                    _ => {}
                }
            }
            b'n' => {
                if matches!(self.p(0), 53 | 55) {
                    self.send_csi("?50n");
                }
            }
            _ => {}
        }
    }

    fn column_mode(&mut self, cols: usize) {
        let rows = self.rows;
        self.events.push(Event::Resize(cols, rows));
        self.resize(cols, rows);
        self.set_lr_mode(false);
        if !self.cfg.clear_on_resize {
            self.move_cursor(0, 0);
            self.clear_screen_all();
        }
    }

    fn dec_mode(&mut self, set: bool) {
        let track = self.cfg.mouse_tracking;
        let params: Vec<u32> = self.parser.params.iter().map(|p| p.0).collect();
        for p in params {
            match p {
                1 => self.appl_cursor = set,
                3 => self.column_mode(if set { 132 } else { 80 }),
                5 => {
                    if self.reverse_video != set {
                        self.reverse_video = set;
                        self.events.push(Event::ColorsChanged);
                    }
                }
                6 => {
                    if self.on_status {
                        let y = self.y;
                        self.move_cursor(0, y);
                    } else {
                        self.origin = set;
                        let top = self.margins().0;
                        self.move_cursor(0, if set { top } else { 0 });
                    }
                }
                7 => self.autowrap = set,
                8 => self.auto_repeat = set,
                9 => {
                    if set {
                        if track {
                            self.mouse_mode = MouseMode::X10;
                        }
                    } else {
                        self.mouse_mode = MouseMode::None;
                    }
                }
                12 => {
                    if self.cfg.cursor_ctrl {
                        self.cursor_blink = set;
                    }
                }
                19 => self.print_ex = set,
                25 => self.cursor_visible = set,
                38 => {
                    if set && self.cfg.auto_win_switch {
                        self.events.push(Event::EnterTek);
                        self.reply_tek(&[]);
                    }
                }
                47 => {
                    if self.cfg.alt_screen {
                        if set && !self.alt_screen {
                            self.save_screen();
                            self.alt_screen = true;
                        } else if !set && self.alt_screen {
                            self.restore_screen();
                            self.alt_screen = false;
                        }
                    }
                }
                59 => {
                    if self.dec.enc.is_japanese() {
                        self.dec.g = [Cs::Ascii, Cs::Katakana, Cs::Katakana, Cs::Kanji];
                        self.dec.invoke_gl(0);
                        if self.dec.enc == Enc::Jis && !self.dec.jis7_katakana {
                            self.dec.invoke_gr(2);
                        } else {
                            self.dec.invoke_gr(3);
                        }
                    }
                }
                66 => self.appl_keypad = set,
                67 => self.bs_key_bs = Some(set),
                69 => self.set_lr_mode(set),
                1000 => self.set_mouse(set && track, MouseMode::Vt200, set),
                1001 => self.set_mouse(set && track, MouseMode::Vt200Hl, set),
                1002 => self.set_mouse(set && track, MouseMode::BtnEvent, set),
                1003 => self.set_mouse(set && track, MouseMode::AllEvent, set),
                1004 => self.focus_report = set && track,
                1005 => self.set_mouse_ext(set, track, MouseExt::Utf8),
                1006 => self.set_mouse_ext(set, track, MouseExt::Sgr),
                1015 => self.set_mouse_ext(set, track, MouseExt::Urxvt),
                1016 => self.set_mouse_ext(set, track, MouseExt::SgrPixels),
                1047 => {
                    if self.cfg.alt_screen {
                        if set && !self.alt_screen {
                            self.save_screen();
                            self.alt_screen = true;
                        } else if !set && self.alt_screen {
                            self.clear_screen_all();
                            self.restore_screen();
                            self.alt_screen = false;
                        }
                    }
                }
                1048 => {
                    if self.cfg.alt_screen {
                        if set {
                            self.save_cursor();
                        } else {
                            self.restore_cursor();
                        }
                    }
                }
                1049 => {
                    if self.cfg.alt_screen {
                        if set && !self.alt_screen {
                            self.save_cursor();
                            self.save_screen();
                            self.clear_screen_all();
                            self.alt_screen = true;
                        } else if !set && self.alt_screen {
                            self.clear_screen_all();
                            self.restore_screen();
                            self.alt_screen = false;
                            self.restore_cursor();
                        }
                    }
                }
                2004 => self.bracketed_paste = set,
                7727 => self.appl_escape = set as u8,
                7786 => self.wheel_to_cursor = set && self.cfg.wheel_to_cursor,
                8200 => self.clear_then_home = set,
                14001 => self.set_mouse(set && track, MouseMode::NetTerm, set),
                14002..=14004 => self.appl_escape = if set { (p - 14000) as u8 } else { 0 },
                _ => {}
            }
        }
        self.dirty = true;
    }

    fn set_mouse(&mut self, enable: bool, mode: MouseMode, set: bool) {
        if enable {
            self.mouse_mode = mode;
        } else if !set {
            self.mouse_mode = MouseMode::None;
        }
    }

    fn set_mouse_ext(&mut self, set: bool, track: bool, ext: MouseExt) {
        if !set {
            self.mouse_ext = MouseExt::None;
        } else if track {
            self.mouse_ext = ext;
        }
    }

    fn cs_space(&mut self, b: u8) {
        if b == b'q' && self.cfg.cursor_ctrl {
            let (shape, blink) = match self.p(0) {
                0 | 1 => (CursorShape::Block, true),
                2 => (CursorShape::Block, false),
                3 => (CursorShape::Horizontal, true),
                4 => (CursorShape::Horizontal, false),
                5 => (CursorShape::Vertical, true),
                6 => (CursorShape::Vertical, false),
                _ => return,
            };
            self.cursor_shape = shape;
            self.cursor_blink = blink;
            self.dirty = true;
        }
    }

    fn cs_double(&mut self, b: u8) {
        match b {
            b'p' => {
                // DECSCL
                self.soft_reset();
                let p = self.p(0);
                let max = self.cfg.terminal_id.level();
                self.vt_level = max;
                if (61..=65).contains(&p) {
                    if self.vt_level > (p - 60) as u8 {
                        self.vt_level = (p - 60) as u8;
                        self.parser.level_forced = true;
                    }
                } else {
                    self.vt_level = 1;
                    self.parser.level_forced = true;
                }
                self.send_8bit = !(self.vt_level < 2 || self.p(1) == 1);
            }
            b'q' => match self.p(0) {
                0 | 2 => self.pen.attr &= !A_PROTECT,
                1 => self.pen.attr |= A_PROTECT,
                _ => {}
            },
            _ => {}
        }
    }

    /// Top/left/bottom/right of a rectangle sequence (one based parameters
    /// starting at `i`) converted to zero based inclusive coordinates.
    fn rect_params(&self, i: usize) -> Option<(usize, usize, usize, usize)> {
        let (rows, cols) = (self.rows, self.cols);
        let (top, bottom, ..) = self.margins();
        let mut y0 = self.p1(i).min(rows);
        let x0 = self.p1(i + 1).min(cols);
        let mut y1 = if self.p(i + 2) == 0 { rows } else { (self.p(i + 2) as usize).min(rows) };
        let x1 = if self.p(i + 3) == 0 { cols } else { (self.p(i + 3) as usize).min(cols) };
        if y0 > y1 || x0 > x1 {
            return None;
        }
        if self.origin {
            y0 = (y0 + top).min(bottom + 1);
            y1 = (y1 + top).min(bottom + 1);
        }
        Some((x0 - 1, y0 - 1, x1 - 1, y1 - 1))
    }

    fn cs_dol(&mut self, b: u8) {
        match b {
            b'p' => self.request_mode(false),
            b'r' | b't' => {
                let Some((x0, y0, x1, y1)) = self.rect_params(0) else { return };
                let (mut pen, mut mask) = (Pen::default(), Pen::default());
                self.parse_sgr(&mut pen, &mut mask, 4);
                let stream = !self.rect_mode;
                if b == b'r' {
                    self.change_attr_box(x0, y0, x1, y1, &pen, Some(&mask), stream);
                } else {
                    self.change_attr_box(x0, y0, x1, y1, &pen, None, stream);
                }
            }
            b'v' => {
                let (rows, cols) = (self.rows, self.cols);
                let (top, bottom, ..) = self.margins();
                let mut sy0 = self.p1(0).min(rows);
                let sx0 = self.p1(1).min(cols);
                let mut sy1 = if self.p(2) == 0 { rows } else { (self.p(2) as usize).min(rows) };
                let sx1 = if self.p(3) == 0 { cols } else { (self.p(3) as usize).min(cols) };
                let mut dy = self.p1(5).min(rows);
                let dx = self.p1(6).min(cols);
                if sy0 > sy1 || sx0 > sx1 {
                    return;
                }
                if self.origin {
                    sy0 = (sy0 + top).min(bottom + 1);
                    sy1 = (sy1 + top).min(bottom + 1);
                    dy = (dy + top).min(bottom + 1);
                    if dy + sy1 - sy0 > bottom + 1 {
                        sy1 = sy0 + bottom + 1 - dy;
                    }
                }
                self.copy_box(sx0, sy0, sx1, sy1, dx, dy);
            }
            b'x' => {
                let ch = self.p(0);
                if ch < 32 || (ch > 127 && ch < 160) || ch > 255 {
                    return;
                }
                let Some((x0, y0, x1, y1)) = self.rect_params(1) else { return };
                let c = char::from_u32(ch).unwrap_or(' ');
                self.fill_box(c, x0, y0, x1, y1);
            }
            b'z' | b'{' => {
                let Some((x0, y0, x1, y1)) = self.rect_params(0) else { return };
                self.erase_box(x0, y0, x1, y1, b == b'{');
            }
            b'}' => {
                if !self.cfg.status_line || !self.status_shown {
                    return;
                }
                match self.p(0) {
                    0 => self.to_main_screen(),
                    1 => self.to_status_line(),
                    _ => {}
                }
            }
            b'~' => {
                if !self.cfg.status_line {
                    return;
                }
                match self.p(0) {
                    0 | 1 => self.show_status_line(false),
                    2 => self.show_status_line(true),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// DECRQM
    fn request_mode(&mut self, private: bool) {
        let n = self.p(0);
        let b = |v: bool| if v { 1 } else { 2 };
        let state: u8 = if !private {
            match n {
                2 => b(!self.keyb_enabled),
                4 => b(self.insert_mode),
                12 => 0,
                20 => b(self.lf_mode),
                33 => b(!self.cursor_blink),
                34 => b(self.cursor_shape == CursorShape::Horizontal),
                _ => 0,
            }
        } else {
            match n {
                1 => b(self.appl_cursor),
                3 => b(self.cols == 132),
                5 => b(self.reverse_video),
                6 => b(self.origin),
                7 => b(self.autowrap),
                8 => b(self.auto_repeat),
                9 => b(self.mouse_mode == MouseMode::X10),
                12 => b(self.cursor_blink),
                19 => b(self.print_ex),
                25 => b(self.cursor_visible),
                38 => 2,
                47 | 1047 | 1049 => {
                    if self.cfg.alt_screen {
                        b(self.alt_screen)
                    } else {
                        4
                    }
                }
                59 => {
                    if self.dec.enc.is_japanese() {
                        3
                    } else {
                        0
                    }
                }
                66 => b(self.appl_keypad),
                67 => b(self.bs_key_bs.unwrap_or(true)),
                69 => b(self.lr_mode()),
                1000 => b(self.mouse_mode == MouseMode::Vt200),
                1001 => b(self.mouse_mode == MouseMode::Vt200Hl),
                1002 => b(self.mouse_mode == MouseMode::BtnEvent),
                1003 => b(self.mouse_mode == MouseMode::AllEvent),
                1004 => b(self.focus_report),
                1005 => b(self.mouse_ext == MouseExt::Utf8),
                1006 => b(self.mouse_ext == MouseExt::Sgr),
                1015 => b(self.mouse_ext == MouseExt::Urxvt),
                1016 => b(self.mouse_ext == MouseExt::SgrPixels),
                1048 => {
                    if self.cfg.alt_screen {
                        1
                    } else {
                        4
                    }
                }
                2004 => b(self.bracketed_paste),
                7727 => b(self.appl_escape == 1),
                7786 => b(self.wheel_to_cursor),
                8200 => b(self.clear_then_home),
                14001 => b(self.mouse_mode == MouseMode::NetTerm),
                14002..=14004 => b(self.appl_escape as u32 == n - 14000),
                _ => 0,
            }
        };
        let q = if private { "?" } else { "" };
        self.send_csi(&format!("{q}{n};{state}$y"));
    }

    fn cs_quote(&mut self, b: u8) {
        const ONE_SHOT: u8 = 1;
        const PIXEL: u8 = 2;
        const BTN_DOWN: u8 = 4;
        const BTN_UP: u8 = 8;
        const FILTERED: u8 = 16;
        match b {
            b'w' => {
                if self.mouse_mode == MouseMode::DecElr {
                    let (x, y) = self.locator_pos();
                    let v = |p: u32, d: i32| if p == 0 { d } else { p as i32 };
                    let (mut t, mut l) = (v(self.p(0), y), v(self.p(1), x));
                    let (mut bt, mut r) = (v(self.p(2), y), v(self.p(3), x));
                    if t > bt {
                        std::mem::swap(&mut t, &mut bt);
                    }
                    if l > r {
                        std::mem::swap(&mut l, &mut r);
                    }
                    self.filter = (t, l, bt, r);
                    self.dec_locator |= FILTERED;
                    self.dec_locator_report(MouseEvent::Move, 0);
                }
            }
            b'z' => {
                match self.p(0) {
                    0 => {
                        if self.mouse_mode == MouseMode::DecElr {
                            self.mouse_mode = MouseMode::None;
                        }
                    }
                    1 if self.cfg.mouse_tracking => {
                        self.mouse_mode = MouseMode::DecElr;
                        self.dec_locator &= !ONE_SHOT;
                    }
                    2 if self.cfg.mouse_tracking => {
                        self.mouse_mode = MouseMode::DecElr;
                        self.dec_locator |= ONE_SHOT;
                    }
                    _ => {}
                }
                if self.nparam() > 1 && self.p(1) == 1 {
                    self.dec_locator |= PIXEL;
                } else {
                    self.dec_locator &= !PIXEL;
                }
            }
            b'{' => {
                let params: Vec<u32> = if self.parser.params.is_empty() {
                    vec![0]
                } else {
                    self.parser.params.iter().map(|p| p.0).collect()
                };
                for p in params {
                    match p {
                        0 => self.dec_locator &= !(BTN_UP | BTN_DOWN | FILTERED),
                        1 => self.dec_locator |= BTN_DOWN,
                        2 => self.dec_locator &= !BTN_DOWN,
                        3 => self.dec_locator |= BTN_UP,
                        4 => self.dec_locator &= !BTN_UP,
                        _ => {}
                    }
                }
            }
            b'|' => {
                self.dec_locator_report_status();
            }
            _ => {}
        }
    }

    fn locator_pos(&self) -> (i32, i32) {
        let (px, py) = self.last_mouse;
        if self.dec_locator & 2 != 0 {
            (px + 1, py + 1)
        } else {
            let (cw, ch) = (self.win.cell_px.0.max(1), self.win.cell_px.1.max(1));
            (px / cw + 1, py / ch + 1)
        }
    }

    fn dec_locator_report_status(&mut self) {
        if self.mouse_mode != MouseMode::DecElr {
            self.send_csi("0&w");
            return;
        }
        let (x, y) = self.locator_pos();
        let s = format!("1;{};{};{};1&w", self.button_stat, y, x);
        self.send_csi(&s);
        if self.dec_locator & 1 != 0 {
            self.mouse_mode = MouseMode::None;
        }
    }

    fn dec_locator_report(&mut self, event: MouseEvent, button: i32) -> bool {
        const ONE_SHOT: u8 = 1;
        const BTN_DOWN: u8 = 4;
        const BTN_UP: u8 = 8;
        const FILTERED: u8 = 16;
        let (x, y) = self.locator_pos();
        let pe = match event {
            MouseEvent::Down if self.dec_locator & BTN_DOWN != 0 => 2 + button * 2,
            MouseEvent::Up if self.dec_locator & BTN_UP != 0 => 3 + button * 2,
            MouseEvent::Move if self.dec_locator & FILTERED != 0 => {
                let (t, l, b, r) = self.filter;
                if y < t || y > b || x < l || x > r {
                    self.dec_locator &= !FILTERED;
                    10
                } else {
                    return true;
                }
            }
            _ => return true,
        };
        let s = format!("{};{};{};{};1&w", pe, self.button_stat, y, x);
        self.send_csi(&s);
        if self.dec_locator & ONE_SHOT != 0 {
            self.mouse_mode = MouseMode::None;
        }
        true
    }

    // ------------------------------------------------------------ mouse

    fn mouse_report_str(&self, mb: i32, x: i32, y: i32) -> Vec<u8> {
        let mut out = Vec::new();
        match self.mouse_ext {
            MouseExt::None => {
                let (x, y) = (x.min(223), y.min(223));
                out.push(b'M');
                out.push((mb + 32) as u8);
                out.push((x + 32) as u8);
                out.push((y + 32) as u8);
            }
            MouseExt::Utf8 => {
                out.push(b'M');
                out.push((mb + 32) as u8);
                for v in [x.min(2015) + 32, y.min(2015) + 32] {
                    if v < 128 {
                        out.push(v as u8);
                    } else {
                        out.push((((v >> 6) & 0x1F) | 0xC0) as u8);
                        out.push(((v & 0x3F) | 0x80) as u8);
                    }
                }
            }
            MouseExt::Sgr | MouseExt::SgrPixels => {
                let t = if mb & 0x80 != 0 { 'm' } else { 'M' };
                out.extend_from_slice(format!("<{};{};{}{}", mb & 0x7F, x, y, t).as_bytes());
            }
            MouseExt::Urxvt => {
                out.extend_from_slice(format!("{};{};{}M", mb + 32, x, y).as_bytes());
            }
        }
        out
    }

    /// Report a mouse event to the host.  `button`: 0 left, 1 middle,
    /// 2 right; for the wheel 0 = up, 1 = down.  Returns true when the event
    /// was consumed by mouse tracking.
    #[allow(clippy::too_many_arguments)]
    pub fn mouse_report(
        &mut self,
        event: MouseEvent,
        button: i32,
        px: i32,
        py: i32,
        shift: bool,
        alt: bool,
        ctrl: bool,
        disable_by_ctrl: bool,
    ) -> bool {
        match event {
            MouseEvent::Down => self.button_stat |= 8 >> (button + 1),
            MouseEvent::Up => self.button_stat &= !(8 >> (button + 1)),
            _ => {}
        }
        self.last_mouse = (px, py);
        if self.mouse_mode == MouseMode::None {
            return false;
        }
        if disable_by_ctrl && ctrl {
            return false;
        }
        if self.mouse_mode == MouseMode::DecElr {
            return self.dec_locator_report(event, button);
        }
        let (x, y) = if self.mouse_ext == MouseExt::SgrPixels {
            (px.max(1), py.max(1))
        } else {
            let (cw, ch) = (self.win.cell_px.0.max(1), self.win.cell_px.1.max(1));
            (
                (px / cw + 1).clamp(1, self.cols as i32),
                (py / ch + 1).clamp(1, self.visible_rows() as i32),
            )
        };
        let mut modifier = (shift as i32 * 4) | (alt as i32 * 8) | (ctrl as i32 * 16);
        let mut button = button;
        let body = match event {
            MouseEvent::Down => match self.mouse_mode {
                MouseMode::X10 => self.mouse_report_str(button, x, y),
                MouseMode::Vt200 | MouseMode::BtnEvent | MouseMode::AllEvent => {
                    self.last_sent = (x, y);
                    self.last_button = button;
                    self.mouse_report_str(button | modifier, x, y)
                }
                MouseMode::NetTerm => {
                    let s = format!("\x1b}}{y},{x}\r");
                    self.reply.extend_from_slice(s.as_bytes());
                    return true;
                }
                _ => return false,
            },
            MouseEvent::Up => match self.mouse_mode {
                MouseMode::Vt200 | MouseMode::BtnEvent | MouseMode::AllEvent => {
                    if matches!(self.mouse_ext, MouseExt::Sgr | MouseExt::SgrPixels) {
                        modifier |= 128;
                    } else {
                        button = 3;
                    }
                    self.last_sent = (x, y);
                    self.last_button = 3;
                    self.mouse_report_str(button | modifier, x, y)
                }
                MouseMode::X10 | MouseMode::NetTerm => return true,
                _ => return false,
            },
            MouseEvent::Move => match self.mouse_mode {
                MouseMode::BtnEvent | MouseMode::AllEvent => {
                    if self.mouse_mode == MouseMode::BtnEvent && self.last_button == 3 {
                        return false;
                    }
                    if (x, y) == self.last_sent {
                        return false;
                    }
                    self.last_sent = (x, y);
                    self.mouse_report_str(self.last_button | modifier | 32, x, y)
                }
                _ => return false,
            },
            MouseEvent::Wheel => match self.mouse_mode {
                MouseMode::Vt200 | MouseMode::BtnEvent | MouseMode::AllEvent => {
                    self.mouse_report_str(button | modifier | 64, x, y)
                }
                _ => return false,
            },
        };
        if body.is_empty() {
            return false;
        }
        if self.send_8bit {
            self.reply.push(0x9B);
        } else {
            self.reply.extend_from_slice(b"\x1b[");
        }
        self.reply.extend_from_slice(&body);
        true
    }

    pub fn focus_changed(&mut self, focused: bool) {
        self.win.focused = focused;
        if self.focus_report {
            self.send_csi(if focused { "I" } else { "O" });
        }
    }

    // ------------------------------------------------------------- DCS

    fn string_terminated(&mut self, b: u8) -> Option<bool> {
        // Some(true) = terminated, Some(false) = aborted, None = go on
        if self.parser.esc_flag {
            self.parser.esc_flag = false;
            return Some(b == b'\\');
        }
        if b == ESC {
            self.parser.esc_flag = true;
            return None;
        }
        if b == ST && self.cfg.accept_8bit_ctrl && self.dec.enc != Enc::Sjis {
            return Some(true);
        }
        None
    }

    fn ignore_string(&mut self, b: u8) {
        if let Some(_done) = self.string_terminated(b) {
            self.parser.state = State::First;
        } else if b == 0x18 || b == 0x1A {
            self.parser.state = State::First;
        }
    }

    fn device_control(&mut self, b: u8) {
        match self.string_terminated(b) {
            Some(true) => {
                self.parser.state = State::First;
                let buf = std::mem::take(&mut self.parser.buf);
                self.parse_dcs(&buf);
            }
            Some(false) => {
                self.parser.state = State::First;
                self.parser.buf.clear();
            }
            None => {
                if self.parser.esc_flag {
                    return;
                }
                if b == 0x18 || b == 0x1A {
                    self.parser.state = State::First;
                    self.parser.buf.clear();
                } else if self.parser.buf.len() < self.cfg.max_osc.max(4096) {
                    self.parser.buf.push(b);
                }
            }
        }
    }

    fn parse_dcs(&mut self, buf: &[u8]) {
        if let Some(rest) = buf.strip_prefix(b"$q") {
            self.request_status_string(rest);
        } else if let Some(rest) = buf.strip_prefix(b"+q") {
            self.request_termcap(rest);
        } else if let Some(bar) = buf.iter().position(|&c| c == b'|') {
            if buf[..bar].iter().all(|c| c.is_ascii_digit() || *c == b';') {
                self.user_keys(&buf[..bar], &buf[bar + 1..]);
            }
        }
    }

    fn request_status_string(&mut self, q: &[u8]) {
        let mut rep = String::new();
        match q {
            b" q" => {
                let mut v = match self.cursor_shape {
                    CursorShape::Block => 1,
                    CursorShape::Horizontal => 3,
                    CursorShape::Vertical => 5,
                };
                if !self.cursor_blink {
                    v += 1;
                }
                rep = format!("1$r{v} q");
            }
            b"\"p" => {
                rep = if self.vt_level > 1 && self.send_8bit {
                    format!("1$r6{};0\"p", self.vt_level)
                } else {
                    format!("1$r6{};1\"p", self.vt_level)
                };
            }
            b"\"q" => {
                rep = format!("1$r{}\"q", (self.pen.attr & A_PROTECT != 0) as u8);
            }
            b"*x" => rep = format!("1$r{}*x", if self.rect_mode { 2 } else { 0 }),
            b"m" => {
                rep.push_str("1$r0");
                for (flag, code) in [(A_BOLD, 1), (A_UNDER, 4), (A_BLINK, 5), (A_REVERSE, 7)] {
                    if self.pen.attr & flag != 0 {
                        rep.push_str(&format!(";{code}"));
                    }
                }
                if self.cfg.ansi_color {
                    for (color, base, bright, ext) in [(self.pen.fg, 30, 90, 38), (self.pen.bg, 40, 100, 48)] {
                        match color {
                            0 => {}
                            c if c & TRUE_COLOR != 0 => rep.push_str(&format!(
                                ";{ext};2;{};{};{}",
                                (c >> 16) & 255,
                                (c >> 8) & 255,
                                c & 255
                            )),
                            c => {
                                let n = c - 1;
                                if n <= 7 {
                                    rep.push_str(&format!(";{}", base + n));
                                } else if n <= 15 && self.cfg.aixterm16 {
                                    rep.push_str(&format!(";{}", bright + n - 8));
                                } else if self.cfg.xterm256 {
                                    rep.push_str(&format!(";{ext};5;{n}"));
                                }
                            }
                        }
                    }
                }
                rep.push('m');
            }
            b"r" => {
                let (t, b, ..) = self.margins();
                rep = format!("1$r{};{}r", t + 1, b + 1);
            }
            b"s" => {
                let (_, _, l, r) = self.margins();
                rep = format!("1$r{};{}s", l + 1, r + 1);
            }
            _ => {}
        }
        if rep.is_empty() {
            rep = "0$r".into();
        }
        if self.cfg.invalid_decrpss {
            let first = if rep.starts_with('0') { "1" } else { "0" };
            rep.replace_range(0..1, first);
        }
        self.send_dcs(rep.as_bytes());
    }

    fn request_termcap(&mut self, q: &[u8]) {
        // names are hex encoded and separated by ';'
        let mut answers: Vec<String> = Vec::new();
        let mut ok = true;
        for name_hex in q.split(|&c| c == b';') {
            let hex = String::from_utf8_lossy(name_hex).into_owned();
            let name: Vec<u8> = (0..hex.len() / 2)
                .filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok())
                .collect();
            let value: Option<String> = match name.as_slice() {
                b"TN" | b"name" => Some(self.cfg.term_type.clone()),
                b"Co" | b"colors" => Some(
                    if self.cfg.xterm256 {
                        "256"
                    } else if self.cfg.aixterm16 || self.cfg.pc_bold {
                        "16"
                    } else {
                        "8"
                    }
                    .to_owned(),
                ),
                _ => None,
            };
            match value {
                Some(v) => {
                    let vhex: String = v.bytes().map(|b| format!("{b:02X}")).collect();
                    answers.push(format!("{hex}={vhex}"));
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok && !answers.is_empty() {
            let s = format!("1+r{}", answers.join(";"));
            self.send_dcs(s.as_bytes());
        } else {
            self.send_dcs(b"0+r");
        }
    }

    /// DECUDK
    fn user_keys(&mut self, params: &[u8], body: &[u8]) {
        if self.udk_locked {
            return;
        }
        let ps: Vec<u32> = String::from_utf8_lossy(params)
            .split(';')
            .map(|p| p.parse().unwrap_or(0))
            .collect();
        if ps.first().copied().unwrap_or(0) == 0 {
            self.udk.clear();
        }
        for def in body.split(|&c| c == b';') {
            let Some(slash) = def.iter().position(|&c| c == b'/') else { continue };
            let key: u32 = String::from_utf8_lossy(&def[..slash]).parse().unwrap_or(0);
            let hex = &def[slash + 1..];
            let bytes: Vec<u8> = hex
                .chunks_exact(2)
                .filter_map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
                .collect();
            let fkey = match key {
                17..=21 => key - 11,
                23..=26 => key - 12,
                28 | 29 => key - 13,
                31..=34 => key - 14,
                _ => continue,
            } as u8;
            self.udk.insert(fkey, bytes);
        }
        if ps.get(1).copied().unwrap_or(0) == 0 {
            self.udk_locked = true;
        }
    }

    // ------------------------------------------------------------- OSC

    fn xsequence(&mut self, b: u8) {
        let mut term = 0u8;
        if self.parser.esc_flag {
            self.parser.esc_flag = false;
            if b == b'\\' {
                term = ST;
            } else {
                self.parser.state = State::Ignore;
                self.ignore_string(b);
                return;
            }
        } else if b == BEL {
            term = BEL;
        } else if b == ST
            && self.cfg.accept_8bit_ctrl
            && self.dec.enc != Enc::Sjis
            && !utf8_incomplete(&self.parser.buf)
        {
            term = ST;
        }
        if term != 0 {
            self.parser.state = State::First;
            let buf = std::mem::take(&mut self.parser.buf);
            let has = self.parser.osc_has_str;
            let n = self.parser.osc_num;
            self.finish_osc(n, &buf, has, term);
            return;
        }
        if b == ESC {
            self.parser.esc_flag = true;
        } else if b < 0x20 {
            self.parser.state = State::First;
        } else if self.parser.osc_has_str {
            if self.parser.buf.len() < self.cfg.max_osc {
                self.parser.buf.push(b);
            }
        } else if b.is_ascii_digit() {
            self.parser.osc_num = (self.parser.osc_num * 10 + (b - b'0') as u32).min(100_000);
        } else if b == b';' {
            self.parser.osc_has_str = true;
        } else {
            self.parser.state = State::Ignore;
            self.ignore_string(b);
        }
    }

    fn finish_osc(&mut self, num: u32, buf: &[u8], has_str: bool, term: u8) {
        let text = String::from_utf8_lossy(buf).into_owned();
        match num {
            0..=2 => {
                if has_str && self.cfg.title_req != TitleReq::Off {
                    self.title_remote = if text.is_empty() { None } else { Some(text) };
                    self.events.push(Event::TitleChanged);
                }
            }
            4 | 5 => {
                let parts: Vec<&str> = text.split(';').collect();
                for pair in parts.chunks(2) {
                    if let [n, spec] = pair {
                        if let Ok(n) = n.parse::<u32>() {
                            self.proc_color(num, n, spec, term);
                        }
                    }
                }
            }
            10..=19 => {
                for (i, spec) in text.split(';').enumerate() {
                    self.proc_color(num + i as u32, 0, spec, term);
                }
            }
            52 => self.proc_clipboard(&text),
            104 | 105 => {
                if has_str && !text.is_empty() {
                    for n in text.split(';').filter_map(|s| s.parse::<u32>().ok()) {
                        self.reset_color(num - 100, Some(n));
                    }
                } else {
                    self.reset_color(num - 100, None);
                }
            }
            110..=119 => {
                self.reset_color(num - 100, None);
                if has_str {
                    for n in text.split(';').filter_map(|s| s.parse::<u32>().ok()) {
                        if (110..=119).contains(&n) {
                            self.reset_color(n - 100, None);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The colour an OSC number refers to.
    fn color_slot(&mut self, mode: u32, n: u32) -> Option<&mut Rgb> {
        let c = &mut self.colors;
        match mode {
            4 if n < 256 => Some(&mut c.pal[n as usize]),
            5 => match n {
                0 => Some(&mut c.bold.0),
                1 => Some(&mut c.underline.0),
                2 => Some(&mut c.blink.0),
                3 => Some(&mut c.reverse.0),
                _ => None,
            },
            10 => Some(&mut c.fg),
            11 => Some(&mut c.bg),
            12 => Some(c.cursor.get_or_insert(Rgb(255, 255, 255))),
            15 => Some(&mut c.tek.0),
            16 => Some(&mut c.tek.1),
            17 => Some(&mut c.reverse.1),
            19 => Some(&mut c.reverse.0),
            _ => None,
        }
    }

    fn proc_color(&mut self, mode: u32, n: u32, spec: &str, term: u8) {
        if spec == "?" {
            let Some(c) = self.color_slot(mode, n).map(|c| *c) else { return };
            let rgb = format!(
                "rgb:{:04x}/{:04x}/{:04x}",
                c.0 as u32 * 257,
                c.1 as u32 * 257,
                c.2 as u32 * 257
            );
            let s = if mode == 4 || mode == 5 {
                format!("{mode};{n};{rgb}")
            } else {
                format!("{mode};{rgb}")
            };
            self.send_osc(&s, term);
            return;
        }
        let Some(rgb) = parse_color_spec(spec) else { return };
        if let Some(slot) = self.color_slot(mode, n) {
            *slot = rgb;
            self.events.push(Event::ColorsChanged);
            self.dirty = true;
        }
    }

    fn reset_color(&mut self, mode: u32, n: Option<u32>) {
        let d = self.default_colors.clone();
        let c = &mut self.colors;
        match (mode, n) {
            (4, Some(n)) if n < 256 => c.pal[n as usize] = d.pal[n as usize],
            (4, None) => c.pal = d.pal,
            (5, Some(0)) => c.bold.0 = d.bold.0,
            (5, Some(1)) => c.underline.0 = d.underline.0,
            (5, Some(2)) => c.blink.0 = d.blink.0,
            (5, Some(3)) => c.reverse.0 = d.reverse.0,
            (5, None) => {
                c.bold = d.bold;
                c.underline = d.underline;
                c.blink = d.blink;
                c.reverse = d.reverse;
            }
            (10, _) => c.fg = d.fg,
            (11, _) => c.bg = d.bg,
            (12, _) => c.cursor = d.cursor,
            (15, _) => c.tek.0 = d.tek.0,
            (16, _) => c.tek.1 = d.tek.1,
            (17, _) => c.reverse.1 = d.reverse.1,
            (19, _) => c.reverse.0 = d.reverse.0,
            _ => return,
        }
        self.events.push(Event::ColorsChanged);
        self.dirty = true;
    }

    fn proc_clipboard(&mut self, text: &str) {
        let sel_len = text
            .bytes()
            .take_while(|b| b"cps01234567".contains(b))
            .count();
        let Some(rest) = text[sel_len..].strip_prefix(';') else { return };
        let notify = self.cfg.notify_clipboard;
        if rest == "?" {
            if self.cfg.cb_read {
                if notify {
                    self.events.push(Event::Notify {
                        title: "Clipboard Access".into(),
                        text: "Remote host reads clipboard contents.".into(),
                        warn: false,
                    });
                }
                let mut prefix = b"\x1b]52;".to_vec();
                prefix.extend_from_slice(&text.as_bytes()[..sel_len + 1]);
                self.events.push(Event::ClipboardGet {
                    prefix,
                    suffix: b"\x1b\\".to_vec(),
                });
            } else if notify {
                self.events.push(Event::Notify {
                    title: "Rejected Clipboard Access".into(),
                    text: "Reject clipboard read access from remote.".into(),
                    warn: true,
                });
            }
        } else if self.cfg.cb_write {
            let Some(bytes) = b64decode(rest) else { return };
            let s = String::from_utf8_lossy(&bytes).into_owned();
            if notify {
                self.events.push(Event::Notify {
                    title: "Clipboard Access".into(),
                    text: format!("Remote host wirtes clipboard.\n--\n{s}"),
                    warn: false,
                });
            }
            self.events.push(Event::ClipboardSet(s));
        } else if notify {
            self.events.push(Event::Notify {
                title: "Rejected Clipboard Access".into(),
                text: "Reject clipboard write access from remote.".into(),
                warn: true,
            });
        }
    }
}

fn utf8_incomplete(buf: &[u8]) -> bool {
    // is the tail of `buf` the start of an unfinished UTF-8 sequence?
    let n = buf.len();
    for back in 1..=3.min(n) {
        let b = buf[n - back];
        if b & 0xC0 == 0x80 {
            continue;
        }
        let need = match b {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => return false,
        };
        return back < need;
    }
    false
}

/// `rgb:rr/gg/bb` (1 to 4 hex digits per component) and `#rgb`, `#rrggbb`...
pub fn parse_color_spec(spec: &str) -> Option<Rgb> {
    let s = spec.trim();
    if let Some(rest) = s.strip_prefix("rgb:") {
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() != 3 {
            return None;
        }
        let mut v = [0u8; 3];
        for (i, p) in parts.iter().enumerate() {
            if p.is_empty() || p.len() > 4 {
                return None;
            }
            let n = u32::from_str_radix(p, 16).ok()?;
            let max = (1u32 << (4 * p.len())) - 1;
            v[i] = (n * 255 / max) as u8;
        }
        return Some(Rgb(v[0], v[1], v[2]));
    }
    if let Some(hex) = s.strip_prefix('#') {
        if hex.is_empty() || hex.len() % 3 != 0 || hex.len() > 12 {
            return None;
        }
        let k = hex.len() / 3;
        let mut v = [0u8; 3];
        for (i, item) in v.iter_mut().enumerate() {
            let n = u32::from_str_radix(&hex[i * k..(i + 1) * k], 16).ok()?;
            *item = match k {
                1 => (n << 4) as u8,
                2 => n as u8,
                3 => (n >> 4) as u8,
                _ => (n >> 8) as u8,
            };
        }
        return Some(Rgb(v[0], v[1], v[2]));
    }
    None
}

pub fn b64decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

pub fn b64encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}
