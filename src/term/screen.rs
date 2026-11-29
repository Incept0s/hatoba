//! Screen buffer operations (buffer.c): scrolling with margins, insert and
//! delete, erasing, rectangular areas and writing characters.

use super::*;
use crate::charset::combining_class;

impl Term {
    pub(super) fn reset_tabs(&mut self) {
        self.tabs = (0..self.cols).map(|i| i % 8 == 0 && i > 0).collect();
    }

    pub(super) fn blank_cell(&self) -> Cell {
        Cell::erased(&self.pen)
    }

    fn blank_line(&self) -> Line {
        Line::filled(self.cols, self.blank_cell())
    }

    /// Last line the cursor may be on in the area it currently is in.
    pub(super) fn last_row(&self) -> usize {
        self.rows - 1
    }

    pub(super) fn in_margins(&self) -> bool {
        self.y >= self.top && self.y <= self.bottom && self.x >= self.left && self.x <= self.right
    }

    pub(super) fn move_cursor(&mut self, x: usize, y: usize) {
        self.x = x.min(self.cols - 1);
        self.y = if self.on_status {
            self.rows
        } else {
            y.min(self.rows - 1)
        };
        self.wrap = false;
        self.dirty = true;
    }

    fn push_scrollback(&mut self, mut line: Line) {
        if self.cfg.scrollback == 0 {
            return;
        }
        line.compact();
        self.scrollback.push_back(line);
        self.scrolled_total += 1;
        if self.scrollback.len() > self.cfg.scrollback {
            self.scrollback.pop_front();
        }
    }

    /// Scroll the region `[top, bottom]` up by `n` lines.
    pub(super) fn scroll_up_region(&mut self, top: usize, bottom: usize, n: usize) {
        let n = n.min(bottom + 1 - top);
        if n == 0 {
            return;
        }
        self.dirty = true;
        if self.left == 0 && self.right == self.cols - 1 {
            let to_history = top == 0 && !self.alt_screen && !self.on_status;
            for _ in 0..n {
                let line = self.lines.remove(top);
                if to_history {
                    self.push_scrollback(line);
                }
                let blank = self.blank_line();
                self.lines.insert(bottom, blank);
            }
        } else {
            let (l, r) = (self.left, self.right);
            let blank = self.blank_cell();
            for y in top..=bottom {
                if y + n <= bottom {
                    let (a, b) = self.lines.split_at_mut(y + n);
                    a[y].cells[l..=r].copy_from_slice(&b[0].cells[l..=r]);
                    let moved: Vec<(u16, String)> = b[0]
                        .extra
                        .iter()
                        .filter(|(c, _)| (*c as usize) >= l && (*c as usize) <= r)
                        .cloned()
                        .collect();
                    a[y].extra.retain(|(c, _)| (*c as usize) < l || (*c as usize) > r);
                    a[y].extra.extend(moved);
                } else {
                    self.lines[y].cells[l..=r].fill(blank);
                    self.lines[y].extra.retain(|(c, _)| (*c as usize) < l || (*c as usize) > r);
                }
            }
        }
    }

    pub(super) fn scroll_down_region(&mut self, top: usize, bottom: usize, n: usize) {
        let n = n.min(bottom + 1 - top);
        if n == 0 {
            return;
        }
        self.dirty = true;
        if self.left == 0 && self.right == self.cols - 1 {
            for _ in 0..n {
                self.lines.remove(bottom);
                let blank = self.blank_line();
                self.lines.insert(top, blank);
            }
        } else {
            let (l, r) = (self.left, self.right);
            let blank = self.blank_cell();
            for y in (top..=bottom).rev() {
                if y >= top + n {
                    let (a, b) = self.lines.split_at_mut(y);
                    b[0].cells[l..=r].copy_from_slice(&a[y - n].cells[l..=r]);
                    let moved: Vec<(u16, String)> = a[y - n]
                        .extra
                        .iter()
                        .filter(|(c, _)| (*c as usize) >= l && (*c as usize) <= r)
                        .cloned()
                        .collect();
                    b[0].extra.retain(|(c, _)| (*c as usize) < l || (*c as usize) > r);
                    b[0].extra.extend(moved);
                } else {
                    self.lines[y].cells[l..=r].fill(blank);
                    self.lines[y].extra.retain(|(c, _)| (*c as usize) < l || (*c as usize) > r);
                }
            }
        }
    }

    /// Columns `[left, right]` of the scroll region move left by `n`.
    pub(super) fn scroll_left(&mut self, n: usize) {
        let (l, r) = (self.left, self.right);
        let blank = self.blank_cell();
        for y in self.top..=self.bottom {
            let line = &mut self.lines[y];
            let n = n.min(r + 1 - l);
            line.cells.copy_within(l + n..=r, l);
            line.cells[r + 1 - n..=r].fill(blank);
            line.extra.clear();
        }
        self.dirty = true;
    }

    pub(super) fn scroll_right(&mut self, n: usize) {
        let (l, r) = (self.left, self.right);
        let blank = self.blank_cell();
        for y in self.top..=self.bottom {
            let line = &mut self.lines[y];
            let n = n.min(r + 1 - l);
            line.cells.copy_within(l..=r - n, l + n);
            line.cells[l..l + n].fill(blank);
            line.extra.clear();
        }
        self.dirty = true;
    }

    /// Move down one line, scrolling at the bottom margin.
    pub(super) fn index(&mut self) {
        if self.on_status {
            return;
        }
        if self.y == self.bottom {
            self.scroll_up_region(self.top, self.bottom, 1);
        } else if self.y < self.rows - 1 {
            self.y += 1;
        }
        self.wrap = false;
        self.dirty = true;
    }

    /// Move up one line, scrolling at the top margin (RI).
    pub(super) fn reverse_index(&mut self) {
        if self.on_status {
            return;
        }
        if self.y == self.top {
            self.scroll_down_region(self.top, self.bottom, 1);
        } else if self.y > 0 {
            self.y -= 1;
        }
        self.wrap = false;
        self.dirty = true;
    }

    pub(super) fn carriage_return(&mut self) {
        self.x = if self.x >= self.left && self.in_margins() || self.lr_margin_mode && self.x >= self.left {
            self.left
        } else {
            0
        };
        self.wrap = false;
        self.dirty = true;
    }

    pub(super) fn backspace(&mut self) {
        let leftmost = if self.x >= self.left && self.lr_margin_mode { self.left } else { 0 };
        if self.x > leftmost {
            if self.wrap {
                self.wrap = false;
                // Tera Term keeps the cursor on the last column after a wrap-pending BS
                if !self.cfg.vt_compat_tab {
                    self.x -= 1;
                }
            } else {
                self.x -= 1;
            }
        } else if self.cfg.back_wrap && self.y > self.top && !self.on_status {
            self.y -= 1;
            self.x = if self.lr_margin_mode { self.right } else { self.cols - 1 };
            self.wrap = false;
        }
        self.dirty = true;
    }

    pub(super) fn tab(&mut self) {
        if self.wrap && !self.cfg.vt_compat_tab {
            self.wrap_now();
        }
        let limit = if self.x <= self.right && self.lr_margin_mode {
            self.right
        } else {
            self.cols - 1
        };
        let mut x = self.x;
        loop {
            if x >= limit {
                x = limit;
                break;
            }
            x += 1;
            if self.tabs.get(x).copied().unwrap_or(false) {
                break;
            }
        }
        self.x = x;
        if !self.cfg.vt_compat_tab {
            self.wrap = false;
        }
        self.dirty = true;
    }

    pub(super) fn forward_tabs(&mut self, n: usize) {
        for _ in 0..n {
            self.tab();
        }
    }

    pub(super) fn backward_tabs(&mut self, n: usize) {
        let limit = if self.x >= self.left && self.lr_margin_mode { self.left } else { 0 };
        for _ in 0..n {
            let mut x = self.x;
            while x > limit {
                x -= 1;
                if self.tabs.get(x).copied().unwrap_or(false) {
                    break;
                }
            }
            self.x = x;
        }
        self.wrap = false;
        self.dirty = true;
    }

    pub(super) fn set_tab_stop(&mut self) {
        if let Some(t) = self.tabs.get_mut(self.x) {
            *t = true;
        }
    }

    pub(super) fn clear_tab_stop(&mut self, all: bool) {
        if all {
            self.tabs.iter_mut().for_each(|t| *t = false);
        } else if let Some(t) = self.tabs.get_mut(self.x) {
            *t = false;
        }
    }

    fn wrap_now(&mut self) {
        self.wrap = false;
        let y = self.y;
        if let Some(l) = self.lines.get_mut(y) {
            l.wrapped = true;
        }
        self.x = if self.lr_margin_mode && self.in_margins() { self.left } else { 0 };
        if self.on_status {
            return;
        }
        if self.tap_enabled {
            // an automatically wrapped line is one line in the log
        }
        self.index();
    }

    /// Break a double-width character apart when one half is overwritten.
    fn fix_wide(&mut self, y: usize, x: usize) {
        let cols = self.cols;
        let line = &mut self.lines[y];
        let a = line.cells[x].attr;
        if a & A_PAD != 0 && x > 0 {
            line.cells[x - 1].c = ' ';
            line.cells[x - 1].attr &= !(A_WIDE | A_COMB);
            line.cells[x].attr &= !A_PAD;
        } else if a & A_WIDE != 0 && x + 1 < cols {
            line.cells[x + 1].c = ' ';
            line.cells[x + 1].attr &= !A_PAD;
            line.cells[x].attr &= !A_WIDE;
        }
        if a & A_COMB != 0 {
            line.extra.retain(|(c, _)| *c as usize != x);
            line.cells[x].attr &= !A_COMB;
        }
    }

    /// Write one decoded character at the cursor (PutU32).
    pub(super) fn put_char(&mut self, c: char) {
        if self.tap_enabled {
            self.tap.push(c);
        }
        let comb = combining_class(c);
        if comb != 0 || self.last_char == Some('\u{200D}') {
            if let Some((px, py)) = self.last_put {
                if py < self.lines.len() && px < self.cols {
                    let line = &mut self.lines[py];
                    if let Some(e) = line.extra.iter_mut().find(|(col, _)| *col as usize == px) {
                        if e.1.chars().count() < 16 {
                            e.1.push(c);
                        }
                    } else {
                        line.extra.push((px as u16, c.to_string()));
                    }
                    line.cells[px].attr |= A_COMB;
                    self.last_char = Some(c);
                    self.dirty = true;
                    return;
                }
            }
        }
        let w = self.width_cfg.width(c);
        if self.wrap {
            self.wrap_now();
        }
        let limit = if self.lr_margin_mode && self.x <= self.right && self.y >= self.top && self.y <= self.bottom {
            self.right
        } else {
            self.cols - 1
        };
        if w == 2 && self.x == limit && limit > 0 {
            if self.autowrap {
                // no room for both halves: continue on the next line
                let (x, y) = (self.x, self.y);
                self.fix_wide(y, x);
                self.lines[y].cells[x] = Cell {
                    c: ' ',
                    attr: self.pen.attr & !(A_WIDE | A_PAD | A_COMB),
                    fg: self.pen.fg,
                    bg: self.pen.bg,
                };
                self.wrap_now();
            } else {
                self.x -= 1;
            }
        }
        let (x, y) = (self.x, self.y);
        if self.insert_mode {
            let line = &mut self.lines[y];
            let end = limit;
            if x + w <= end {
                line.cells.copy_within(x..=end - w, x + w);
                for e in line.extra.iter_mut() {
                    if e.0 as usize >= x {
                        e.0 += w as u16;
                    }
                }
                line.extra.retain(|(col, _)| (*col as usize) <= end);
            }
            for i in 0..w {
                if x + i <= end {
                    line.cells[x + i] = Cell::BLANK;
                }
            }
        } else {
            self.fix_wide(y, x);
            if w == 2 && x + 1 < self.cols {
                self.fix_wide(y, x + 1);
            }
        }
        let base = self.pen.attr & !(A_WIDE | A_PAD | A_COMB);
        let line = &mut self.lines[y];
        line.cells[x] = Cell {
            c,
            attr: base | if w == 2 { A_WIDE } else { 0 },
            fg: self.pen.fg,
            bg: self.pen.bg,
        };
        if w == 2 && x + 1 < self.cols {
            line.cells[x + 1] = Cell {
                c: ' ',
                attr: base | A_PAD,
                fg: self.pen.fg,
                bg: self.pen.bg,
            };
        }
        self.last_put = Some((x, y));
        self.last_char = Some(c);
        if x + w > limit {
            if self.autowrap {
                self.wrap = true;
                self.x = limit;
            } else {
                self.x = limit;
            }
        } else {
            self.x = x + w;
        }
        self.dirty = true;
    }

    // ------------------------------------------------------------ erase

    fn erase_cells(&mut self, y: usize, from: usize, to: usize, selective: bool) {
        let blank = self.blank_cell();
        let cols = self.cols;
        if y >= self.lines.len() || from >= cols {
            return;
        }
        let to = to.min(cols);
        if from < to {
            // do not leave half of a wide character behind
            if self.lines[y].cells[from].attr & A_PAD != 0 {
                self.fix_wide(y, from);
            }
            if to < cols && self.lines[y].cells[to].attr & A_PAD != 0 {
                self.fix_wide(y, to);
            }
        }
        let line = &mut self.lines[y];
        for x in from..to {
            if selective && line.cells[x].attr & A_PROTECT != 0 {
                continue;
            }
            line.cells[x] = blank;
        }
        if selective {
            let cells = &line.cells;
            line.extra
                .retain(|(c, _)| cells[*c as usize].attr & A_COMB != 0);
        } else {
            line.extra.retain(|(c, _)| (*c as usize) < from || (*c as usize) >= to);
        }
        if to >= cols {
            line.wrapped = false;
        }
        self.dirty = true;
    }

    pub(super) fn clear_screen_all(&mut self) {
        let blank = self.blank_cell();
        let cols = self.cols;
        for l in self.lines.iter_mut().take(self.rows) {
            *l = Line::filled(cols, blank);
        }
        self.dirty = true;
    }

    /// Move the whole screen into the scrollback, leaving it blank.
    pub(super) fn scroll_out_screen(&mut self) {
        // only lines down to the last used one are worth keeping
        let used = (0..self.rows)
            .rev()
            .find(|&y| self.lines[y].cells.iter().any(|c| c.c != ' ' || c.bg != 0 || c.attr != 0))
            .map(|y| y + 1)
            .unwrap_or(0);
        let (l, r, t, b) = (self.left, self.right, self.top, self.bottom);
        self.left = 0;
        self.right = self.cols - 1;
        self.scroll_up_region(0, self.rows - 1, used);
        self.left = l;
        self.right = r;
        self.top = t;
        self.bottom = b;
        self.clear_screen_all();
    }

    /// ED / DECSED
    pub(super) fn erase_display(&mut self, mode: u32, selective: bool) {
        let (x, y) = (self.x, self.y);
        if self.on_status {
            // on the status line ED acts like EL
            self.erase_line(mode.min(2), selective);
            return;
        }
        match mode {
            0 => {
                self.erase_cells(y, x, self.cols, selective);
                for yy in y + 1..self.rows {
                    self.erase_cells(yy, 0, self.cols, selective);
                }
            }
            1 => {
                for yy in 0..y {
                    self.erase_cells(yy, 0, self.cols, selective);
                }
                self.erase_cells(y, 0, x + 1, selective);
            }
            2 => {
                if !selective && self.cfg.scroll_window_clear_screen && !self.alt_screen {
                    self.scroll_out_screen();
                } else {
                    for yy in 0..self.rows {
                        self.erase_cells(yy, 0, self.cols, selective);
                    }
                }
                if self.clear_then_home {
                    self.move_cursor(0, 0);
                }
            }
            3 => {
                if self.cfg.clear_scrollback_from_remote {
                    self.scrollback.clear();
                    self.dirty = true;
                }
            }
            _ => {}
        }
        self.wrap = false;
    }

    /// EL / DECSEL
    pub(super) fn erase_line(&mut self, mode: u32, selective: bool) {
        let (x, y) = (self.x, self.y);
        match mode {
            0 => self.erase_cells(y, x, self.cols, selective),
            1 => self.erase_cells(y, 0, x + 1, selective),
            2 => self.erase_cells(y, 0, self.cols, selective),
            _ => {}
        }
        self.wrap = false;
    }

    /// ECH
    pub(super) fn erase_chars(&mut self, n: usize) {
        let (x, y) = (self.x, self.y);
        self.erase_cells(y, x, x.saturating_add(n.max(1)), false);
        self.wrap = false;
    }

    /// ICH
    pub(super) fn insert_chars(&mut self, n: usize) {
        if self.lr_margin_mode && !self.in_margins() {
            return;
        }
        let (x, y) = (self.x, self.y);
        let end = if self.lr_margin_mode { self.right } else { self.cols - 1 };
        let n = n.max(1).min(end + 1 - x);
        let blank = self.blank_cell();
        self.fix_wide(y, x);
        let line = &mut self.lines[y];
        line.cells.copy_within(x..=end - n, x + n);
        line.cells[x..x + n].fill(blank);
        line.extra.retain(|(c, _)| (*c as usize) < x || (*c as usize) > end);
        self.wrap = false;
        self.dirty = true;
    }

    /// DCH
    pub(super) fn delete_chars(&mut self, n: usize) {
        if self.lr_margin_mode && !self.in_margins() {
            return;
        }
        let (x, y) = (self.x, self.y);
        let end = if self.lr_margin_mode { self.right } else { self.cols - 1 };
        let n = n.max(1).min(end + 1 - x);
        let blank = self.blank_cell();
        self.fix_wide(y, x);
        let line = &mut self.lines[y];
        line.cells.copy_within(x + n..=end, x);
        line.cells[end + 1 - n..=end].fill(blank);
        line.extra.retain(|(c, _)| (*c as usize) < x || (*c as usize) > end);
        self.wrap = false;
        self.dirty = true;
    }

    /// IL
    pub(super) fn insert_lines(&mut self, n: usize) {
        if self.on_status || self.y < self.top || self.y > self.bottom {
            return;
        }
        if self.lr_margin_mode && (self.x < self.left || self.x > self.right) {
            return;
        }
        self.scroll_down_region(self.y, self.bottom, n.max(1));
        self.x = if self.lr_margin_mode { self.left } else { 0 };
        self.wrap = false;
    }

    /// DL
    pub(super) fn delete_lines(&mut self, n: usize) {
        if self.on_status || self.y < self.top || self.y > self.bottom {
            return;
        }
        if self.lr_margin_mode && (self.x < self.left || self.x > self.right) {
            return;
        }
        // deleted lines never enter the scrollback
        let n = n.max(1).min(self.bottom + 1 - self.y);
        if self.left == 0 && self.right == self.cols - 1 {
            for _ in 0..n {
                self.lines.remove(self.y);
                let blank = self.blank_line();
                self.lines.insert(self.bottom, blank);
            }
            self.dirty = true;
        } else {
            let alt = self.alt_screen;
            self.alt_screen = true;
            self.scroll_up_region(self.y, self.bottom, n);
            self.alt_screen = alt;
        }
        self.x = if self.lr_margin_mode { self.left } else { 0 };
        self.wrap = false;
    }

    /// DECALN
    pub(super) fn fill_with_e(&mut self) {
        let cols = self.cols;
        for l in self.lines.iter_mut().take(self.rows) {
            *l = Line::filled(
                cols,
                Cell {
                    c: 'E',
                    attr: 0,
                    fg: 0,
                    bg: 0,
                },
            );
        }
        self.dirty = true;
    }

    // ------------------------------------------------------ rectangles

    /// Arguments are zero based and inclusive.
    pub(super) fn fill_box(&mut self, c: char, x0: usize, y0: usize, x1: usize, y1: usize) {
        let x1 = x1.min(self.cols - 1);
        let y1 = y1.min(self.rows - 1);
        let cell = Cell {
            c,
            attr: self.pen.attr & !(A_WIDE | A_PAD | A_COMB),
            fg: self.pen.fg,
            bg: self.pen.bg,
        };
        for y in y0..=y1 {
            if x0 <= x1 {
                self.fix_wide(y, x0);
                self.fix_wide(y, x1);
                self.lines[y].cells[x0..=x1].fill(cell);
                self.lines[y].extra.retain(|(c, _)| (*c as usize) < x0 || (*c as usize) > x1);
            }
        }
        self.dirty = true;
    }

    pub(super) fn erase_box(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, selective: bool) {
        let y1 = y1.min(self.rows - 1);
        for y in y0..=y1 {
            self.erase_cells(y, x0, x1 + 1, selective);
        }
    }

    /// DECCRA; coordinates are one based as in the sequence.
    pub(super) fn copy_box(&mut self, sx0: usize, sy0: usize, sx1: usize, sy1: usize, dx: usize, dy: usize) {
        let (sx0, sy0, dx, dy) = (sx0 - 1, sy0 - 1, dx - 1, dy - 1);
        let sx1 = (sx1 - 1).min(self.cols - 1);
        let sy1 = (sy1 - 1).min(self.rows - 1);
        if sx0 > sx1 || sy0 > sy1 {
            return;
        }
        let block: Vec<Vec<Cell>> = (sy0..=sy1)
            .map(|y| self.lines[y].cells[sx0..=sx1].to_vec())
            .collect();
        for (i, row) in block.iter().enumerate() {
            let y = dy + i;
            if y >= self.rows {
                break;
            }
            for (j, cell) in row.iter().enumerate() {
                let x = dx + j;
                if x >= self.cols {
                    break;
                }
                let mut cell = *cell;
                cell.attr &= !A_COMB;
                self.lines[y].cells[x] = cell;
            }
            let end = dx + row.len();
            self.lines[y].extra.retain(|(c, _)| (*c as usize) < dx || (*c as usize) >= end);
        }
        self.dirty = true;
    }

    /// DECCARA (`mask` given) and DECRARA (`mask` = None: toggle).
    pub(super) fn change_attr_box(
        &mut self,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        pen: &Pen,
        mask: Option<&Pen>,
        stream: bool,
    ) {
        let y1 = y1.min(self.rows - 1);
        let cols = self.cols;
        for y in y0..=y1 {
            let (a, b) = if stream {
                (
                    if y == y0 { x0 } else { 0 },
                    if y == y1 { x1.min(cols - 1) } else { cols - 1 },
                )
            } else {
                (x0, x1.min(cols - 1))
            };
            for x in a..=b {
                let cell = &mut self.lines[y].cells[x];
                match mask {
                    Some(m) => {
                        cell.attr = (cell.attr & !(m.attr & A_SGR_MASK)) | (pen.attr & m.attr & A_SGR_MASK);
                        if m.fg != 0 {
                            cell.fg = pen.fg;
                        }
                        if m.bg != 0 {
                            cell.bg = pen.bg;
                        }
                    }
                    None => cell.attr ^= pen.attr & A_SGR_MASK,
                }
            }
        }
        self.dirty = true;
    }

    /// IO-8256 line drawing (`CSI > 5 ; Pd ; Pn K`).
    pub(super) fn draw_line(&mut self, direction: u32, count: usize) {
        let c = match direction {
            3 | 4 => '\u{2500}',
            _ => '\u{2502}',
        };
        let (x, y) = (self.x, self.y);
        let cell = Cell {
            c,
            attr: self.pen.attr & A_SGR_MASK,
            fg: self.pen.fg,
            bg: self.pen.bg,
        };
        for i in 0..count.max(1) {
            let (px, py) = match direction {
                3 => (x.checked_sub(i), Some(y)),
                4 => (Some(x + i), Some(y)),
                5 => (Some(x), y.checked_sub(i)),
                _ => (Some(x), Some(y + i)),
            };
            if let (Some(px), Some(py)) = (px, py) {
                if px < self.cols && py < self.rows {
                    self.lines[py].cells[px] = cell;
                }
            }
        }
        self.dirty = true;
    }

    // ---------------------------------------------------- alt screen etc.

    pub(super) fn save_screen(&mut self) {
        let rows = self.rows;
        self.saved_main = Some(self.lines[..rows].to_vec());
    }

    pub(super) fn restore_screen(&mut self) {
        if let Some(saved) = self.saved_main.take() {
            let cols = self.cols;
            for (y, mut l) in saved.into_iter().enumerate() {
                if y < self.rows {
                    l.set_width(cols);
                    self.lines[y] = l;
                }
            }
        }
        self.dirty = true;
    }

    pub(super) fn show_status_line(&mut self, show: bool) {
        if show == self.status_shown {
            return;
        }
        if show {
            self.lines.push(Line::blank(self.cols));
            self.status_shown = true;
        } else {
            if self.on_status {
                self.to_main_screen();
            }
            self.lines.truncate(self.rows);
            self.status_shown = false;
        }
        self.dirty = true;
    }

    pub(super) fn to_status_line(&mut self) {
        if !self.status_shown || self.on_status {
            return;
        }
        self.main_cursor = (self.x, self.y, self.wrap);
        self.on_status = true;
        self.x = 0;
        self.y = self.rows;
        self.wrap = false;
        self.dirty = true;
    }

    pub(super) fn to_main_screen(&mut self) {
        if !self.on_status {
            return;
        }
        self.on_status = false;
        self.x = self.main_cursor.0.min(self.cols - 1);
        self.y = self.main_cursor.1.min(self.rows - 1);
        self.wrap = self.main_cursor.2;
        self.dirty = true;
    }

    pub(super) fn margins(&self) -> (usize, usize, usize, usize) {
        (self.top, self.bottom, self.left, self.right)
    }

    pub(super) fn set_tb_margins(&mut self, top: usize, bottom: usize) {
        self.top = top;
        self.bottom = bottom;
    }

    pub(super) fn set_lr_margins(&mut self, left: usize, right: usize) {
        self.left = left;
        self.right = right;
    }

    pub(super) fn set_lr_mode(&mut self, on: bool) {
        self.lr_margin_mode = on;
        if !on {
            self.left = 0;
            self.right = self.cols - 1;
        }
    }

    pub(super) fn lr_mode(&self) -> bool {
        self.lr_margin_mode
    }

    pub(super) fn wrap_pending(&self) -> bool {
        self.wrap
    }

    pub(super) fn set_wrap_pending(&mut self, w: bool) {
        self.wrap = w;
    }
}
