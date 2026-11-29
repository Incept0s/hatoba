//! Inline suggestions: while a command line is typed, the rest of the most
//! recent matching line of the history is shown greyed out after the
//! cursor; the Right arrow or End takes it, Ctrl+Right takes one word.
//!
//! The terminal cannot ask the shell what is on its command line, so the
//! line is read back from the screen: the position of the cursor at the
//! first key after a prompt marks where the input starts.  Text the host
//! does not echo (passwords) never shows up there and is never stored.

use crate::settings::Settings;
use crate::term::Term;
use std::io::Write;
use std::path::PathBuf;

const MAX_LINE: usize = 400;

pub struct Suggest {
    pub enabled: bool,
    /// Oldest first.
    history: Vec<String>,
    path: Option<PathBuf>,
    max: usize,
    /// Absolute line and column where the input began.
    start: Option<(u64, usize)>,
    /// Printable keys typed since `start`, while that is all that was typed.
    typed: Option<String>,
}

fn clean(s: &str) -> Option<String> {
    let s = s.trim_end();
    if s.trim().is_empty() || s.starts_with(' ') || s.len() > MAX_LINE || s.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(s.to_owned())
}

impl Suggest {
    pub fn history_path() -> PathBuf {
        crate::settings::config_dir().join("suggest_history")
    }

    pub fn load(ts: &Settings) -> Self {
        let path = Self::history_path();
        let max = ts.int_or("AutoSuggestHistory", 5000).clamp(10, 100_000) as usize;
        let mut s = Self::with_history(Vec::new(), max);
        s.enabled = ts.get_or(crate::settings::SECTION, "AutoSuggest", "on").eq_ignore_ascii_case("on");
        if let Ok(text) = std::fs::read_to_string(&path) {
            let lines = text.lines().count();
            for l in text.lines() {
                s.remember(l);
            }
            // the file is appended to; compact it now and then
            if lines > s.history.len() + max / 2 {
                let _ = std::fs::write(&path, s.history.join("\n") + "\n");
            }
        }
        s.path = Some(path);
        s
    }

    pub fn with_history(history: Vec<String>, max: usize) -> Self {
        Self { enabled: true, history, path: None, max, start: None, typed: None }
    }

    pub fn apply_settings(&mut self, ts: &Settings) {
        self.enabled = ts.get_or(crate::settings::SECTION, "AutoSuggest", "on").eq_ignore_ascii_case("on");
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        if let Some(p) = &self.path {
            let _ = std::fs::write(p, "");
        }
    }

    pub fn len(&self) -> usize {
        self.history.len()
    }

    fn remember(&mut self, line: &str) -> bool {
        let Some(line) = clean(line) else { return false };
        self.history.retain(|h| *h != line);
        self.history.push(line);
        if self.history.len() > self.max {
            let cut = self.history.len() - self.max;
            self.history.drain(..cut);
        }
        true
    }

    fn add(&mut self, line: &str) {
        if !self.remember(line) {
            return;
        }
        let Some(path) = &self.path else { return };
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path) {
            let _ = writeln!(f, "{}", self.history.last().map(String::as_str).unwrap_or(""));
        }
    }

    fn cursor_line(term: &Term) -> u64 {
        term.scrolled_total + term.y as u64
    }

    fn usable(&self, term: &Term) -> bool {
        self.enabled && !term.alt_screen
    }

    /// A key is about to be sent.  `printable` is its text, if it is plain text.
    pub fn key(&mut self, term: &Term, printable: Option<&str>) {
        if !self.usable(term) {
            self.reset();
            return;
        }
        if self.start.is_none() {
            self.start = Some((Self::cursor_line(term), term.x));
            self.typed = Some(String::new());
        }
        match (printable, self.typed.as_mut()) {
            (Some(t), Some(buf)) if !t.chars().any(|c| c.is_control()) => buf.push_str(t),
            // editing keys, completion, history: only the screen knows now
            _ => self.typed = None,
        }
    }

    /// Backspace: keeps the typed text usable.
    pub fn backspace(&mut self, term: &Term) {
        if !self.usable(term) || self.start.is_none() {
            return;
        }
        if let Some(buf) = self.typed.as_mut() {
            if buf.pop().is_none() {
                self.typed = None;
            }
        }
    }

    /// The command line was abandoned (Ctrl+C, disconnect, ...).
    pub fn reset(&mut self) {
        self.start = None;
        self.typed = None;
    }

    /// What is on the command line, as the screen shows it.
    pub fn input(&self, term: &Term) -> Option<String> {
        if !self.usable(term) {
            return None;
        }
        let (line, col) = self.start?;
        if line != Self::cursor_line(term) || term.x < col {
            return None;
        }
        let l = term.lines.get(term.y)?;
        Some(l.text(col, term.x, false))
    }

    /// The rest of the best matching history line.
    pub fn suggestion(&self, term: &Term) -> Option<String> {
        let input = self.input(term)?;
        if input.trim().is_empty() || input.starts_with(' ') {
            return None;
        }
        // only at the end of the input: nothing may follow the cursor, apart
        // from a prompt at the right edge.  A single blank inside a line
        // that is being edited is not the end.
        if Self::free_cells(term) < 8.min(term.cols.saturating_sub(term.x)) {
            return None;
        }
        self.history
            .iter()
            .rev()
            .find(|h| h.len() > input.len() && h.starts_with(&input))
            .map(|h| h[input.len()..].to_owned())
    }

    /// Blank cells from the cursor to the next text on its line.
    fn free_cells(term: &Term) -> usize {
        let Some(l) = term.lines.get(term.y) else { return 0 };
        let run = l.cells.iter().skip(term.x).take_while(|c| c.c == ' ' || c.c == '\0').count();
        if term.x + run >= l.cells.len() {
            // blank to the end of what is stored: the rest of the row is free
            term.cols.saturating_sub(term.x)
        } else {
            run
        }
    }

    /// The suggestion cut to the free cells after the cursor, for drawing.
    pub fn ghost(&self, term: &Term) -> Option<String> {
        let s = self.suggestion(term)?;
        let free = Self::free_cells(term);
        let mut out = String::new();
        let mut used = 0;
        for c in s.chars() {
            let w = if c.is_ascii() { 1 } else { 2 };
            if used + w > free {
                break;
            }
            used += w;
            out.push(c);
        }
        (!out.is_empty()).then_some(out)
    }

    /// The first word of a suggestion (Ctrl+Right).
    pub fn first_word(s: &str) -> &str {
        let lead = s.len() - s.trim_start().len();
        match s[lead..].find(char::is_whitespace) {
            Some(i) => &s[..lead + i],
            None => s,
        }
    }

    /// Enter was pressed: remember the line.
    pub fn enter(&mut self, term: &Term) {
        let shown = self.input(term);
        let typed = self.typed.take();
        self.start = None;
        let line = match (shown, typed) {
            // the echo of the last keys may still be on its way
            (Some(s), Some(t)) if !s.is_empty() && t.starts_with(&s) => t,
            // nothing was echoed: a password, or we do not know
            (Some(s), _) if s.trim().is_empty() => return,
            (Some(s), _) => s,
            (None, _) => return,
        };
        self.add(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term() -> Term {
        let ts = Settings::load(Some(std::path::Path::new("/nonexistent/TERATERM.INI")));
        Term::new(&ts)
    }

    fn type_line(s: &mut Suggest, t: &mut Term, text: &str, echo: bool) {
        for c in text.chars() {
            let k = c.to_string();
            s.key(t, Some(&k));
            if echo {
                t.feed(k.as_bytes());
            }
        }
    }

    #[test]
    fn suggests_and_learns() {
        let mut t = term();
        let mut s = Suggest::with_history(vec!["git status".into(), "ls -la /var/log".into(), "git commit -m wip".into()], 100);
        t.feed(b"user@host:~$ ");
        type_line(&mut s, &mut t, "gi", true);
        assert_eq!(s.input(&t).as_deref(), Some("gi"));
        // the most recent match wins
        assert_eq!(s.suggestion(&t).as_deref(), Some("t commit -m wip"));
        type_line(&mut s, &mut t, "t s", true);
        assert_eq!(s.suggestion(&t).as_deref(), Some("tatus"));
        assert_eq!(Suggest::first_word(" commit -m wip"), " commit");
        // a new line is learnt on Enter
        type_line(&mut s, &mut t, "how", true);
        s.enter(&t);
        t.feed(b"\r\nuser@host:~$ ");
        type_line(&mut s, &mut t, "git sh", true);
        assert_eq!(s.suggestion(&t).as_deref(), Some("ow"));
    }

    #[test]
    fn passwords_are_not_stored() {
        let mut t = term();
        let mut s = Suggest::with_history(Vec::new(), 100);
        t.feed(b"Password: ");
        type_line(&mut s, &mut t, "hunter2", false);
        assert_eq!(s.suggestion(&t), None);
        s.enter(&t);
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn lagging_echo_and_edits() {
        let mut t = term();
        let mut s = Suggest::with_history(Vec::new(), 100);
        t.feed(b"$ ");
        // only the first two characters were echoed when Enter came
        type_line(&mut s, &mut t, "ma", true);
        type_line(&mut s, &mut t, "ke", false);
        s.enter(&t);
        assert_eq!(s.history, ["make"]);
        // after a completion the screen is the only truth
        t.feed(b"\r\n$ ");
        type_line(&mut s, &mut t, "ca", true);
        s.key(&t, None); // Tab
        t.feed(b"rgo build");
        assert_eq!(s.input(&t).as_deref(), Some("cargo build"));
        s.enter(&t);
        assert_eq!(s.history, ["make", "cargo build"]);
    }

    #[test]
    fn not_in_full_screen_programs_or_mid_line() {
        let mut t = term();
        let mut s = Suggest::with_history(vec!["hello world".into()], 100);
        t.feed(b"$ ");
        type_line(&mut s, &mut t, "hello", true);
        assert!(s.suggestion(&t).is_some());
        // cursor moved back into the text
        t.feed(b"\x08\x08");
        assert_eq!(s.suggestion(&t), None);
        // a blank in the middle of the line is not its end
        t.feed(b"\r$ hello x y");
        t.feed(b"\x08\x08\x08\x08");
        assert_eq!(s.input(&t).as_deref(), Some("hello"));
        assert_eq!(s.suggestion(&t), None);
        // a prompt at the right edge does not get in the way
        t.feed(b"\r\x1b[K$ hello\x1b[70Gright\x1b[8G");
        assert_eq!(s.suggestion(&t).as_deref(), Some(" world"));
        t.feed(b"\x1b[?1049h");
        s.key(&t, Some("h"));
        assert_eq!(s.input(&t), None);
        // duplicates move to the end, junk is refused
        let mut s = Suggest::with_history(Vec::new(), 2);
        for l in ["a1", "b2", "a1", "c3", " secret", ""] {
            s.remember(l);
        }
        assert_eq!(s.history, ["a1", "c3"]);
    }

    #[test]
    fn ghost_fits_the_line() {
        let mut t = term();
        let long = format!("echo {}", "x".repeat(200));
        let mut s = Suggest::with_history(vec![long], 100);
        t.feed(b"$ ");
        type_line(&mut s, &mut t, "echo", true);
        let g = s.ghost(&t).unwrap();
        assert_eq!(g.chars().count(), t.cols - t.x);
    }
}
