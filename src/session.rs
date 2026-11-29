//! One terminal session: the emulator, its connection and everything that
//! sits between them (new-line conversion, local echo, Telnet line mode,
//! logging taps, file transfers).  No GUI code in here, so it can be driven
//! from tests.

use crate::charset::{Enc, Encoder};
use crate::comm::{CommEvent, Conn, Ctl, Options, Prompt, Target, TransferEvent, Wake};
use crate::filelog::Logger;
use crate::settings::Settings;
use crate::term::{Beep, Event, Term, WinOp};
use crate::xfer::Transfer;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrSend {
    Cr,
    CrLf,
    Lf,
}

impl CrSend {
    pub fn from_ini(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "CRLF" => CrSend::CrLf,
            "LF" => CrSend::Lf,
            _ => CrSend::Cr,
        }
    }

    pub fn bytes(self) -> &'static [u8] {
        match self {
            CrSend::Cr => b"\r",
            CrSend::CrLf => b"\r\n",
            CrSend::Lf => b"\n",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing opened yet (or after Disconnect).
    Idle,
    Connecting,
    Connected,
    Closed,
}

/// Things the window has to do or show.
pub enum UiEvent {
    Bell(Beep),
    Title,
    /// The terminal size changed on request of the host.
    Resized,
    Window(WinOp),
    ClipboardSet(String),
    ClipboardGet { prefix: Vec<u8>, suffix: Vec<u8> },
    Notice { title: String, text: String, warn: bool },
    Prompt(Prompt),
    Connected,
    Closed(Option<String>),
    EnterTek,
    PrintScreen { region_only: bool },
    PrinterData(Vec<u8>),
    PrinterClose,
    Colors,
    /// A file transfer ended; the message is shown when it failed.
    TransferDone { ok: bool, message: String },
    Scp(TransferEvent),
    ZmodemAutoRecv,
    ZmodemAutoSend,
    BPlusAutoRecv,
}

struct PasteJob {
    lines: VecDeque<Vec<u8>>,
    next: Instant,
    delay: Duration,
}

pub struct Session {
    pub ts: Settings,
    pub term: Term,
    pub conn: Option<Conn>,
    pub state: State,
    pub target: Option<Target>,
    /// Host name or device as shown in the title bar.
    pub host: String,
    pub wake: Wake,
    encoder: Encoder,
    pub cr_send: CrSend,
    pub local_echo: bool,
    line_mode: bool,
    line_buf: Vec<u8>,
    pub log: Option<Logger>,
    pub xfer: Option<Transfer>,
    /// Received data goes to the TEK window instead of the VT emulation.
    pub tek_active: bool,
    pub tek_input: Vec<u8>,
    paste: Option<PasteJob>,
    pub connected_at: Option<Instant>,
    /// Decoded text since the last call of [`Session::take_macro_text`].
    macro_tap: String,
    pub macro_linked: bool,
    /// Keyboard input is ignored (KAM or macro `enablekeyb 0`).
    pub keyboard_locked: bool,
    tcp_echo_used: bool,
    tcp_cr_used: bool,
    saved_echo: bool,
    saved_cr: CrSend,
    /// Size last reported to the connection.
    reported_size: (usize, usize),
    pub recv_hold: VecDeque<Vec<u8>>,
    /// Outcome of the last file transfer, for the macro language.
    pub last_transfer: Option<bool>,
    /// ttyrec file everything received is recorded to.
    pub ttyrec: Option<std::fs::File>,
}

impl Session {
    pub fn new(ts: Settings, wake: Wake) -> Self {
        let term = Term::new(&ts);
        let mut s = Self {
            term,
            conn: None,
            state: State::Idle,
            target: None,
            host: String::new(),
            wake,
            encoder: Encoder::new(Enc::Utf8),
            cr_send: CrSend::Cr,
            local_echo: false,
            line_mode: false,
            line_buf: Vec::new(),
            log: None,
            xfer: None,
            tek_active: false,
            tek_input: Vec::new(),
            paste: None,
            connected_at: None,
            macro_tap: String::new(),
            macro_linked: false,
            keyboard_locked: false,
            tcp_echo_used: false,
            tcp_cr_used: false,
            saved_echo: false,
            saved_cr: CrSend::Cr,
            reported_size: (0, 0),
            recv_hold: VecDeque::new(),
            last_transfer: None,
            ttyrec: None,
            ts,
        };
        s.apply_settings();
        s
    }

    /// Re-read everything derived from `self.ts`.
    pub fn apply_settings(&mut self) {
        let ts = &self.ts;
        let enc = Enc::from_ini(ts.str("KanjiSend"));
        self.encoder = Encoder::new(enc);
        self.encoder.kanji_in = ts.str("KanjiIn").bytes().next().unwrap_or(b'B');
        self.encoder.kanji_out = ts.str("KanjiOut").bytes().next().unwrap_or(b'B');
        self.encoder.jis7_katakana = ts.str("KatakanaSend").trim() == "7";
        if !self.tcp_cr_used {
            self.cr_send = CrSend::from_ini(ts.str("CRSend"));
        }
        if !self.tcp_echo_used {
            self.local_echo = ts.on("LocalEcho");
        }
        self.line_mode = ts.on("EnableLineMode");
        self.term.reconfigure(&self.ts);
        self.update_tap();
    }

    fn update_tap(&mut self) {
        let text_log = self.log.as_ref().is_some_and(|l| !l.binary());
        self.term.tap_enabled = text_log || self.macro_linked;
    }

    pub fn set_macro_linked(&mut self, linked: bool) {
        self.macro_linked = linked;
        self.macro_tap.clear();
        self.update_tap();
    }

    pub fn take_macro_text(&mut self) -> String {
        std::mem::take(&mut self.macro_tap)
    }

    pub fn is_connected(&self) -> bool {
        self.state == State::Connected
    }

    pub fn options(&self) -> Options {
        let mut o = Options::from_settings(&self.ts);
        o.cols = self.term.cols;
        o.rows = self.term.rows;
        o.local_echo = self.local_echo;
        o
    }

    pub fn connect(&mut self, target: Target) {
        self.connect_with(target, None);
    }

    pub fn connect_with(&mut self, target: Target, opts: Option<Options>) {
        self.disconnect_quiet();
        let opts = opts.unwrap_or_else(|| self.options());
        self.host = match &target {
            Target::Tcp { host, .. } | Target::Ssh { host, .. } => host.clone(),
            Target::Serial { device } => device.clone(),
            Target::Pipe { path } => path.clone(),
            Target::Shell { command, .. } => command
                .clone()
                .unwrap_or_else(|| crate::comm::pty::default_shell()),
            Target::Replay { file } => file.display().to_string(),
        };
        self.reported_size = (opts.cols, opts.rows);
        self.target = Some(target.clone());
        self.state = State::Connecting;
        self.conn = Some(Conn::open(target, opts, self.wake.clone()));
    }

    fn disconnect_quiet(&mut self) {
        if let Some(c) = self.conn.take() {
            c.close();
        }
        if self.tcp_echo_used {
            self.tcp_echo_used = false;
            self.local_echo = self.saved_echo;
        }
        if self.tcp_cr_used {
            self.tcp_cr_used = false;
            self.cr_send = self.saved_cr;
        }
        self.line_buf.clear();
        self.paste = None;
        self.xfer = None;
        self.connected_at = None;
        self.state = State::Idle;
    }

    pub fn disconnect(&mut self) {
        self.disconnect_quiet();
        if self.ts.on("ClearScreenOnCloseConnection") {
            self.term.clear_buffer();
        }
        self.term.dirty = true;
    }

    fn telnet_active(&self) -> bool {
        self.conn
            .as_ref()
            .is_some_and(|c| c.shared.telnet.load(Ordering::Relaxed))
    }

    fn tel_line_mode(&self) -> bool {
        self.line_mode
            && self.telnet_active()
            && self
                .conn
                .as_ref()
                .is_some_and(|c| c.shared.tel_line_mode.load(Ordering::Relaxed))
    }

    // ------------------------------------------------------------ sending

    /// Text typed or pasted by the user: new-line conversion, character
    /// set conversion, local echo and Telnet line mode apply.
    pub fn send_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(text.len() + 8);
        let mut echo = Vec::new();
        let mut run = String::new();
        let line_mode = self.tel_line_mode();
        let mut flush_line = false;
        for c in text.chars() {
            if c == '\r' || c == '\n' {
                if !run.is_empty() {
                    self.encoder.encode(&run, &mut out);
                    run.clear();
                }
                self.encoder.reset_jis(&mut out);
                out.extend_from_slice(self.cr_send.bytes());
                echo.extend_from_slice(if self.cr_send == CrSend::CrLf { b"\r\n" } else { b"\r" });
                flush_line = true;
            } else {
                run.push(c);
            }
        }
        if !run.is_empty() {
            self.encoder.encode(&run, &mut out);
        }
        if self.local_echo {
            let mut e = Vec::new();
            let mut plain = Encoder::new(self.term.dec.enc);
            for c in text.chars() {
                if c == '\r' || c == '\n' {
                    e.extend_from_slice(&echo[..echo.len().min(if self.cr_send == CrSend::CrLf { 2 } else { 1 })]);
                } else {
                    plain.encode(c.encode_utf8(&mut [0; 4]), &mut e);
                }
            }
            self.echo(&e);
        }
        if line_mode {
            self.line_mode_input(&out, flush_line);
        } else if let Some(c) = &self.conn {
            c.write_text(&out);
        }
    }

    fn line_mode_input(&mut self, bytes: &[u8], has_newline: bool) {
        for &b in bytes {
            match b {
                0x15 => self.line_buf.clear(),
                0x08 | 0x7F => {
                    self.line_buf.pop();
                }
                _ => self.line_buf.push(b),
            }
        }
        if has_newline {
            let line = std::mem::take(&mut self.line_buf);
            if let Some(c) = &self.conn {
                c.write_text(&line);
            }
        }
    }

    /// Bytes of a key sequence or other data that must not be converted.
    pub fn send_bytes(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if self.local_echo {
            self.echo(data);
        }
        if self.tel_line_mode() {
            let nl = data.contains(&b'\r');
            self.line_mode_input(data, nl);
        } else if let Some(c) = &self.conn {
            c.write_binary(data);
        }
    }

    /// Like `send_bytes` but never echoed (replies, file transfer data).
    pub fn send_raw(&mut self, data: &[u8]) {
        if let Some(c) = &self.conn {
            c.write_binary(data);
        }
    }

    fn echo(&mut self, data: &[u8]) {
        self.term.feed(data);
        self.after_feed();
    }

    pub fn send_break(&mut self) {
        if let Some(c) = &self.conn {
            c.ctl(Ctl::Break);
        }
    }

    pub fn are_you_there(&mut self) {
        if let Some(c) = &self.conn {
            if self.telnet_active() {
                c.ctl(Ctl::AreYouThere);
            }
        }
    }

    /// Paste text: bracketed paste, optional CR at the end and the per-line
    /// paste delay of the settings.
    pub fn paste(&mut self, text: &str, add_cr: bool) {
        let mut t = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.ts.on("TrimTrailingNLonPaste") {
            while t.ends_with('\r') {
                t.pop();
            }
        }
        if add_cr {
            t.push('\r');
        }
        if t.is_empty() {
            return;
        }
        let bracket = self.term.bracketed_paste
            && self.ts.on("BracketedSupport")
            && (!self.ts.on("BracketedControlOnly") || t.chars().any(|c| (c as u32) < 0x20));
        let delay = Duration::from_millis(self.ts.int("PasteDelayPerLine").clamp(0, 5000) as u64);
        let mut lines: VecDeque<Vec<u8>> = VecDeque::new();
        if bracket {
            lines.push_back(b"\x1b[200~".to_vec());
        }
        for piece in t.split_inclusive('\r') {
            lines.push_back(piece.as_bytes().to_vec());
        }
        if bracket {
            lines.push_back(b"\x1b[201~".to_vec());
        }
        self.paste = Some(PasteJob {
            lines,
            next: Instant::now(),
            delay,
        });
        self.pump_paste();
    }

    fn pump_paste(&mut self) {
        loop {
            let Some(job) = &mut self.paste else { return };
            if Instant::now() < job.next {
                return;
            }
            let Some(line) = job.lines.pop_front() else {
                self.paste = None;
                return;
            };
            let has_cr = line.ends_with(b"\r");
            let delay = job.delay;
            if line.starts_with(b"\x1b[20") {
                self.send_raw(&line);
            } else {
                let text = String::from_utf8_lossy(&line).into_owned();
                self.send_text(&text);
            }
            if let Some(job) = &mut self.paste {
                if has_cr && !delay.is_zero() {
                    job.next = Instant::now() + delay;
                }
            }
        }
    }

    /// When the next timed action is due, so the window can wake up for it.
    pub fn next_deadline(&self) -> Option<Instant> {
        let mut d = self.paste.as_ref().map(|p| p.next);
        if let Some(x) = &self.xfer {
            let t = x.next_deadline();
            d = Some(d.map_or(t, |a| a.min(t)));
        }
        d
    }

    pub fn pasting(&self) -> bool {
        self.paste.is_some()
    }

    // ---------------------------------------------------------- receiving

    /// Process what the connection delivered; returns what the window has
    /// to react to.
    pub fn poll(&mut self) -> Vec<UiEvent> {
        let mut ui = Vec::new();
        self.pump_paste();
        let mut budget = 4 * 1024 * 1024usize;
        loop {
            if budget == 0 {
                (self.wake)();
                break;
            }
            let ev = if let Some(d) = self.recv_hold.pop_front() {
                CommEvent::Data(d)
            } else {
                match self.conn.as_ref().map(|c| c.rx.try_recv()) {
                    Some(Ok(ev)) => ev,
                    _ => break,
                }
            };
            match ev {
                CommEvent::Connected { description } => {
                    self.state = State::Connected;
                    self.connected_at = Some(Instant::now());
                    if self.host.is_empty() {
                        self.host = description;
                    }
                    self.on_connected();
                    ui.push(UiEvent::Connected);
                    ui.push(UiEvent::Title);
                }
                CommEvent::Data(d) => {
                    budget = budget.saturating_sub(d.len().max(1));
                    if let Some(f) = self.ttyrec.as_mut() {
                        if crate::plugins::ttyrec_frame(f, &d).is_err() {
                            self.ttyrec = None;
                        }
                    }
                    self.receive(&d, &mut ui);
                }
                CommEvent::Closed(err) => {
                    self.state = State::Closed;
                    self.conn = None;
                    if let Some(mut x) = self.xfer.take() {
                        // the dialog of a running transfer has to go away too
                        x.on_close();
                        let (ok, message) = x.finished().unwrap_or((false, String::new()));
                        self.last_transfer = Some(ok);
                        ui.push(UiEvent::TransferDone { ok, message });
                    }
                    self.paste = None;
                    if self.ts.on("ClearScreenOnCloseConnection") {
                        self.term.clear_buffer();
                    }
                    ui.push(UiEvent::Closed(err));
                    ui.push(UiEvent::Title);
                    break;
                }
                CommEvent::Notice { title, text, warn } => ui.push(UiEvent::Notice { title, text, warn }),
                CommEvent::Banner(text) => {
                    let t = text.replace("\r\n", "\n").replace('\n', "\r\n");
                    self.term.feed(t.as_bytes());
                    self.after_feed();
                }
                CommEvent::Prompt(p) => ui.push(UiEvent::Prompt(p)),
                CommEvent::RemoteEcho(remote) => {
                    if self.ts.on("TelEcho") {
                        self.local_echo = !remote;
                    }
                }
                CommEvent::Transfer(t) => ui.push(UiEvent::Scp(t)),
            }
        }
        self.tick(&mut ui);
        self.drain_term_events(&mut ui);
        ui
    }

    fn on_connected(&mut self) {
        let tcp_plain = matches!(self.target, Some(Target::Tcp { .. }));
        if tcp_plain {
            let tel_port = self.ts.int("TelPort") as u16;
            let active = matches!(&self.target, Some(Target::Tcp { telnet: true, port, .. }) if *port == tel_port);
            if !active {
                // "auto setup for non-telnet": TCPLocalEcho / TCPCRSend
                let cr = self.ts.str("TCPCRSend").trim().to_ascii_uppercase();
                if cr == "CR" || cr == "CRLF" {
                    self.saved_cr = self.cr_send;
                    self.tcp_cr_used = true;
                    self.cr_send = CrSend::from_ini(&cr);
                }
                if self.ts.on("TCPLocalEcho") {
                    self.saved_echo = self.local_echo;
                    self.tcp_echo_used = true;
                    self.local_echo = true;
                }
            }
        }
        if self.ts.on("BeepOnConnect") && self.target.as_ref().is_some_and(Target::is_tcp) {
            self.term.events.push(Event::Bell(Beep::Sound));
        }
    }

    fn receive(&mut self, data: &[u8], ui: &mut Vec<UiEvent>) {
        if let Some(log) = &mut self.log {
            if log.binary() {
                log.write_bytes(data);
            }
        }
        let mut rest = data;
        while !rest.is_empty() {
            if let Some(x) = &mut self.xfer {
                let mut io = XferOut { conn: self.conn.as_ref(), sink: None };
                x.on_data(rest, &mut io);
                let shown = x.passes_input();
                self.check_transfer(ui);
                if !shown {
                    return;
                }
            }
            if self.tek_active {
                self.tek_input.extend_from_slice(rest);
                return;
            }
            let n = self.term.feed(rest);
            self.after_feed();
            self.drain_term_events(ui);
            rest = &rest[n..];
            if n == 0 && !self.tek_active && self.xfer.is_none() {
                break;
            }
            if !rest.is_empty() && self.xfer.is_none() && !self.tek_active {
                // an automatic transfer was announced but not started yet:
                // keep the data for whoever takes over
                if ui.iter().any(|e| {
                    matches!(
                        e,
                        UiEvent::ZmodemAutoRecv | UiEvent::ZmodemAutoSend | UiEvent::BPlusAutoRecv
                    )
                }) {
                    self.recv_hold.push_front(rest.to_vec());
                    return;
                }
            }
        }
    }

    /// Send replies of the emulator and distribute the decoded text.
    fn after_feed(&mut self) {
        if !self.term.reply.is_empty() {
            let r = std::mem::take(&mut self.term.reply);
            if let Some(c) = &self.conn {
                c.write_binary(&r);
            }
        }
        if !self.term.tap.is_empty() {
            let t = std::mem::take(&mut self.term.tap);
            if let Some(log) = &mut self.log {
                if !log.binary() {
                    log.write_text(&t);
                }
            }
            if self.macro_linked {
                self.macro_tap.push_str(&t);
                if self.macro_tap.len() > 4 * 1024 * 1024 {
                    let cut = self.macro_tap.len() - 1024 * 1024;
                    let cut = (cut..self.macro_tap.len())
                        .find(|&i| self.macro_tap.is_char_boundary(i))
                        .unwrap_or(0);
                    self.macro_tap.drain(..cut);
                }
            }
        }
    }

    fn drain_term_events(&mut self, ui: &mut Vec<UiEvent>) {
        if self.term.events.is_empty() {
            return;
        }
        for ev in std::mem::take(&mut self.term.events) {
            match ev {
                Event::Bell(b) => ui.push(UiEvent::Bell(b)),
                Event::TitleChanged => ui.push(UiEvent::Title),
                Event::Resize(cols, rows) => {
                    self.term.resize(cols, rows);
                    ui.push(UiEvent::Resized);
                }
                Event::Window(op) => ui.push(UiEvent::Window(op)),
                Event::ClipboardSet(s) => ui.push(UiEvent::ClipboardSet(s)),
                Event::ClipboardGet { prefix, suffix } => ui.push(UiEvent::ClipboardGet { prefix, suffix }),
                Event::Notify { title, text, warn } => ui.push(UiEvent::Notice { title, text, warn }),
                Event::EnterTek => {
                    self.tek_active = true;
                    let replay = std::mem::take(&mut self.term.tek_replay);
                    self.tek_input.extend_from_slice(&replay);
                    ui.push(UiEvent::EnterTek);
                }
                Event::ZmodemAutoRecv => ui.push(UiEvent::ZmodemAutoRecv),
                Event::ZmodemAutoSend => ui.push(UiEvent::ZmodemAutoSend),
                Event::BPlusAutoRecv => ui.push(UiEvent::BPlusAutoRecv),
                Event::PrintScreen { region_only } => ui.push(UiEvent::PrintScreen { region_only }),
                Event::PrinterData(d) => ui.push(UiEvent::PrinterData(d)),
                Event::PrinterClose => ui.push(UiEvent::PrinterClose),
                Event::HardReset => {
                    if let (Some(c), Some(Target::Serial { .. })) = (&self.conn, &self.target) {
                        c.ctl(Ctl::ResetPort);
                    }
                }
                Event::ColorsChanged => ui.push(UiEvent::Colors),
                Event::LocalEcho(on) => {
                    self.local_echo = on;
                    if self.ts.on("TelEcho") {
                        if let Some(c) = &self.conn {
                            c.ctl(Ctl::TelEcho(on));
                        }
                    }
                }
                Event::CrSendCrLf(on) => self.cr_send = if on { CrSend::CrLf } else { CrSend::Cr },
                Event::ImeOpen(_) => {}
            }
        }
    }

    /// Timers: paste delays and file transfer timeouts.
    pub fn tick(&mut self, ui: &mut Vec<UiEvent>) {
        self.pump_paste();
        if let Some(x) = &mut self.xfer {
            let mut io = XferOut { conn: self.conn.as_ref(), sink: None };
            x.on_tick(&mut io);
            self.check_transfer(ui);
        }
        if let Some(log) = &mut self.log {
            log.tick();
        }
    }

    fn check_transfer(&mut self, ui: &mut Vec<UiEvent>) {
        let done = self.xfer.as_ref().and_then(|x| x.finished());
        if let Some((ok, message)) = done {
            self.last_transfer = Some(ok);
            let leftover = self.xfer.take().map(|x| x.leftover()).unwrap_or_default();
            if !leftover.is_empty() {
                self.recv_hold.push_front(leftover);
            }
            ui.push(UiEvent::TransferDone { ok, message });
        }
    }

    /// Text of a file as it is sent in text mode: line ends become the
    /// transmit new-line code and the characters the transmit encoding.
    pub fn encode_file_text(&self, text: &str) -> Vec<u8> {
        let mut enc = self.encoder.clone();
        let mut out = Vec::with_capacity(text.len() + 16);
        let mut run = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\r' || c == '\n' {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                enc.encode(&run, &mut out);
                run.clear();
                enc.reset_jis(&mut out);
                out.extend_from_slice(self.cr_send.bytes());
            } else {
                run.push(c);
            }
        }
        enc.encode(&run, &mut out);
        enc.reset_jis(&mut out);
        out
    }

    pub fn start_transfer(&mut self, mut t: Transfer) {
        self.last_transfer = None;
        let mut io = XferOut { conn: self.conn.as_ref(), sink: None };
        t.start(&mut io);
        self.xfer = Some(t);
        (self.wake)();
    }

    pub fn cancel_transfer(&mut self) {
        if let Some(x) = &mut self.xfer {
            let mut io = XferOut { conn: self.conn.as_ref(), sink: None };
            x.cancel(&mut io);
        }
    }

    /// The window was resized or the font changed.
    pub fn resize(&mut self, cols: usize, rows: usize, width_px: u32, height_px: u32) {
        self.term.resize(cols, rows);
        self.report_size(width_px, height_px);
    }

    /// Tell the host about the terminal size if it changed.
    pub fn report_size(&mut self, width_px: u32, height_px: u32) {
        let size = (self.term.cols, self.term.rows);
        if size != self.reported_size {
            self.reported_size = size;
            if let Some(c) = &self.conn {
                c.ctl(Ctl::Resize {
                    cols: size.0,
                    rows: size.1,
                    width_px,
                    height_px,
                });
            }
        }
    }

    /// Host name and port (TCP port or serial device) for file name patterns.
    pub fn host_and_port(&self) -> (String, String) {
        match &self.target {
            Some(Target::Tcp { host, port, .. }) | Some(Target::Ssh { host, port }) => (host.clone(), port.to_string()),
            Some(Target::Serial { device }) => (
                String::new(),
                device.rsplit('/').next().unwrap_or(device).to_owned(),
            ),
            Some(Target::Pipe { path }) => (path.clone(), String::new()),
            Some(Target::Shell { .. }) => (crate::util::hostname(), String::new()),
            _ => (self.host.clone(), String::new()),
        }
    }

    /// `<host> - <title> VT` and the other layouts of `TitleFormat`.
    pub fn window_title(&self, kind: &str) -> String {
        let fmt = self.ts.int("TitleFormat");
        let title = self.term.display_title();
        if self.state != State::Connected && self.state != State::Connecting {
            let mut s = title;
            if fmt & 2 != 0 || fmt & 4 == 0 {
                // keep the classic "[disconnected]" marker of the title bar
            }
            if fmt & 1 != 0 {
                s = format!("{s} - [disconnected] {kind}");
            } else {
                s = format!("{s} - [disconnected]");
            }
            return s;
        }
        let mut host = String::new();
        if fmt & 4 != 0 {
            host = self.host.clone();
            match &self.target {
                Some(Target::Tcp { port, .. }) | Some(Target::Ssh { port, .. }) => {
                    if fmt & 16 != 0 {
                        host = format!("{host}:{port}");
                    }
                }
                Some(Target::Serial { .. }) => {
                    if fmt & 32 != 0 {
                        let baud = self
                            .conn
                            .as_ref()
                            .map(|c| c.shared.baud.load(Ordering::Relaxed))
                            .unwrap_or(0);
                        host = format!("{host}:{baud}baud");
                    }
                }
                _ => {}
            }
        }
        let mut s = if host.is_empty() {
            title
        } else if fmt & 8 != 0 {
            format!("{host} - {title}")
        } else {
            format!("{title} - {host}")
        };
        if fmt & 1 != 0 {
            s.push(' ');
            s.push_str(kind);
        }
        s
    }
}

/// What a file transfer protocol may do with the connection.
pub struct XferOut<'a> {
    conn: Option<&'a Conn>,
    /// Tests collect the output here instead of sending it.
    pub sink: Option<&'a mut Vec<u8>>,
}

impl<'a> XferOut<'a> {
    pub fn to_sink(sink: &'a mut Vec<u8>) -> Self {
        Self {
            conn: None,
            sink: Some(sink),
        }
    }

    pub fn write(&mut self, data: &[u8]) {
        if let Some(s) = &mut self.sink {
            s.extend_from_slice(data);
        } else if let Some(c) = self.conn {
            c.write_binary(data);
        }
    }

    /// Bytes queued for sending that the connection has not written yet.
    pub fn pending(&self) -> u64 {
        self.conn.map(|c| c.pending_out()).unwrap_or(0)
    }

    pub fn is_serial(&self) -> bool {
        self.conn.is_some_and(|c| c.target.is_serial())
    }

    pub fn is_tcp(&self) -> bool {
        self.conn.is_some_and(|c| c.target.is_tcp())
    }

    pub fn connected(&self) -> bool {
        self.sink.is_some() || self.conn.is_some_and(|c| !c.is_closed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ini::Ini;
    use std::io::{Read, Write};
    use std::sync::Arc;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        let mut s = Settings {
            ini: Ini::default(),
            path: std::path::PathBuf::from("/nonexistent/TERATERM.INI"),
        };
        for (k, v) in pairs {
            s.set(k, v);
        }
        s
    }

    fn session(pairs: &[(&str, &str)]) -> Session {
        Session::new(settings(pairs), Arc::new(|| {}))
    }

    /// Poll until `cond` holds or five seconds passed.
    fn wait(s: &mut Session, mut cond: impl FnMut(&mut Session) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            s.poll();
            if cond(s) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn screen(s: &Session) -> String {
        s.term.screen_text()
    }

    #[test]
    fn local_shell_round_trip() {
        let mut s = session(&[]);
        s.connect(Target::Shell {
            command: Some("stty -echo; printf 'ready\\n'; read x; echo \"got:$x:$TERM\"; stty size".into()),
            dir: None,
        });
        assert!(wait(&mut s, |s| screen(s).contains("ready")), "{}", screen(&s));
        assert_eq!(s.state, State::Connected);
        s.send_text("héllo\r");
        assert!(wait(&mut s, |s| screen(s).contains("got:héllo:xterm")), "{}", screen(&s));
        assert!(wait(&mut s, |s| screen(s).contains("24 80")), "{}", screen(&s));
        assert!(wait(&mut s, |s| s.state == State::Closed));
    }

    #[test]
    fn pty_resize_reaches_the_shell() {
        let mut s = session(&[]);
        s.connect(Target::Shell {
            command: Some("read x; stty size".into()),
            dir: None,
        });
        assert!(wait(&mut s, |s| s.state == State::Connected));
        s.resize(100, 30, 0, 0);
        s.send_text("\r");
        assert!(wait(&mut s, |s| screen(s).contains("30 100")), "{}", screen(&s));
    }

    #[test]
    fn telnet_negotiates_and_reports_terminal() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            // DO TERMTYPE, WILL ECHO, WILL SGA, then ask for the type
            c.write_all(&[255, 253, 24, 255, 251, 1, 255, 251, 3, 255, 250, 24, 1, 255, 240]).unwrap();
            c.write_all(b"login: ").unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 256];
            while !got.ends_with(b"bob\r\0") {
                match c.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got.extend_from_slice(&b[..n]),
                }
            }
            got
        });
        // not the telnet port: negotiation is passive and auto-detected
        let mut s = session(&[]);
        s.connect(Target::Tcp {
            host: "127.0.0.1".into(),
            port,
            telnet: true,
        });
        assert!(wait(&mut s, |s| screen(s).contains("login:")));
        s.send_text("bob\r");
        let got = server.join().unwrap();
        let text = String::from_utf8_lossy(&got).into_owned();
        assert!(got.windows(3).any(|w| w == [255, 251, 24]), "WILL TERMTYPE missing: {got:?}");
        assert!(text.contains("xterm"), "{got:?}");
        assert!(got.ends_with(b"bob\r\0"));
        assert!(wait(&mut s, |s| s.state == State::Closed));
    }

    #[test]
    fn raw_tcp_local_echo_and_crlf() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 64];
            while !got.ends_with(b"\n") {
                match c.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got.extend_from_slice(&b[..n]),
                }
            }
            got
        });
        let mut s = session(&[("TCPLocalEcho", "on"), ("TCPCRSend", "CRLF"), ("TelAutoDetect", "off")]);
        s.connect(Target::Tcp {
            host: "localhost".into(),
            port,
            telnet: false,
        });
        assert!(wait(&mut s, |s| s.state == State::Connected));
        s.send_text("hi\r");
        assert_eq!(server.join().unwrap(), b"hi\r\n");
        assert!(wait(&mut s, |s| screen(s).starts_with("hi\n")), "{:?}", screen(&s));
        assert_eq!(s.term.y, 1);
        s.disconnect();
        assert!(!s.local_echo);
        assert_eq!(s.cr_send, CrSend::Cr);
    }

    #[test]
    fn connection_errors_are_reported() {
        let mut s = session(&[]);
        s.connect(Target::Tcp {
            host: "127.0.0.1".into(),
            port: 1,
            telnet: false,
        });
        let mut msg = None;
        let end = Instant::now() + Duration::from_secs(5);
        while msg.is_none() && Instant::now() < end {
            for e in s.poll() {
                if let UiEvent::Closed(m) = e {
                    msg = Some(m);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(msg, Some(Some("Connection refused\n127.0.0.1".into())));
    }

    #[test]
    fn terminal_replies_go_to_the_host() {
        let mut s = session(&[]);
        s.connect(Target::Shell {
            // ask for the cursor position and print what comes back
            command: Some("stty raw -echo; printf '\\033[5;7H\\033[6n'; dd bs=1 count=6 2>/dev/null | od -c".into()),
            dir: None,
        });
        assert!(wait(&mut s, |s| screen(s).contains("5   ;   7   R")), "{}", screen(&s));
    }

    #[test]
    fn bracketed_paste_and_title() {
        // a plain TCP peer instead of a shell with stty and od: their output
        // differs between GNU coreutils and uutils (Ubuntu 26.04)
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            c.write_all(b"\x1b[?2004h\x1b]0;T\x07ok").unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 64];
            while !got.ends_with(b"\x1b[201~") {
                match c.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got.extend_from_slice(&b[..n]),
                }
            }
            got
        });
        let mut s = session(&[("PasteDelayPerLine", "0"), ("TelAutoDetect", "off")]);
        s.connect(Target::Tcp {
            host: "localhost".into(),
            port,
            telnet: false,
        });
        assert!(wait(&mut s, |s| screen(s).contains("ok")), "{:?}", screen(&s));
        assert_eq!(s.window_title("VT"), "localhost - T VT");
        s.paste("a\nb", false);
        assert_eq!(server.join().unwrap(), b"\x1b[200~a\rb\x1b[201~");
    }

    /// Needs the private test server: see tests/sshd.sh.
    fn sshd_dir() -> Option<std::path::PathBuf> {
        let d = std::path::PathBuf::from(std::env::var_os("TT_TEST_SSHD_DIR")?);
        d.join("client_key").is_file().then_some(d)
    }

    struct SshRun {
        s: Session,
        prompts: Vec<String>,
    }

    /// Connect to the test server answering prompts with `answer`.
    fn ssh_connect(
        dir: &std::path::Path,
        known: &std::path::Path,
        setup: impl FnOnce(&mut crate::comm::Options),
        mut answer: impl FnMut(&crate::comm::PromptKind) -> crate::comm::PromptReply,
    ) -> SshRun {
        let mut s = session(&[]);
        let mut o = s.options();
        o.ssh.known_hosts = vec![known.to_path_buf()];
        o.ssh.user = crate::util::username();
        o.ssh.keyfile = dir.join("client_key").to_string_lossy().into_owned();
        o.ssh.auth = crate::comm::ssh::AuthMethod::PublicKey;
        o.ssh.auto_login = true;
        o.ssh.heartbeat = 0;
        setup(&mut o);
        s.connect_with(
            Target::Ssh {
                host: "127.0.0.1".into(),
                port: 22422,
            },
            Some(o),
        );
        let mut prompts = Vec::new();
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end && s.state == State::Connecting {
            for e in s.poll() {
                if let UiEvent::Prompt(p) = e {
                    prompts.push(format!("{:?}", p.kind).split([' ', '{', '(']).next().unwrap_or("").to_owned());
                    let _ = p.reply.send(answer(&p.kind));
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        SshRun { s, prompts }
    }

    #[test]
    fn ssh_public_key_login_and_known_hosts() {
        let Some(dir) = sshd_dir() else { return };
        let known = std::env::temp_dir().join(format!("tt-known-{}", std::process::id()));
        let _ = std::fs::remove_file(&known);
        use crate::comm::{PromptKind, PromptReply};
        let accept = |k: &PromptKind| match k {
            PromptKind::HostKey { changed, fingerprint_sha256, .. } => {
                assert!(changed.is_none());
                assert!(fingerprint_sha256.starts_with("SHA256:"));
                PromptReply::HostKey { remember: true, replace: false }
            }
            _ => PromptReply::Cancel,
        };
        let mut r = ssh_connect(&dir, &known, |_| {}, accept);
        assert_eq!(r.prompts, ["HostKey"]);
        assert_eq!(r.s.state, State::Connected);
        let text = std::fs::read_to_string(&known).unwrap();
        assert!(text.starts_with("[127.0.0.1]:22422 ssh-ed25519 "), "{text}");
        // quotes keep the typed line from matching; works in sh, bash, zsh and fish
        r.s.send_text("echo marker-\"4\"\"2\"; stty size\r");
        assert!(wait(&mut r.s, |s| screen(s).contains("marker-42")), "{}", screen(&r.s));
        assert!(wait(&mut r.s, |s| screen(s).contains("24 80")), "{}", screen(&r.s));
        r.s.resize(90, 20, 0, 0);
        r.s.send_text("stty size\r");
        assert!(wait(&mut r.s, |s| screen(s).contains("20 90")), "{}", screen(&r.s));
        r.s.send_text("exit\r");
        assert!(wait(&mut r.s, |s| s.state == State::Closed));

        // known now: no question
        let r = ssh_connect(&dir, &known, |_| {}, |_| PromptReply::Cancel);
        assert!(r.prompts.is_empty());
        assert_eq!(r.s.state, State::Connected);
        drop(r);

        // another key on file: the warning for a changed key, then replace it
        let other = std::fs::read_to_string(dir.join("client_key.pub")).unwrap();
        let mut f = other.split_whitespace();
        std::fs::write(&known, format!("[127.0.0.1]:22422 {} {}\n", f.next().unwrap(), f.next().unwrap())).unwrap();
        let r = ssh_connect(&dir, &known, |_| {}, |k| match k {
            PromptKind::HostKey { changed, .. } => {
                assert_eq!(*changed, Some(crate::comm::HostKeyChange::Different));
                PromptReply::HostKey { remember: false, replace: true }
            }
            _ => PromptReply::Cancel,
        });
        assert_eq!(r.s.state, State::Connected);
        let text = std::fs::read_to_string(&known).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(!text.contains(f.next().unwrap_or("zzz-none")));
        drop(r);

        // refusing the key ends the connection without an error box
        let _ = std::fs::remove_file(&known);
        let mut r = ssh_connect(&dir, &known, |_| {}, |_| PromptReply::Cancel);
        assert!(wait(&mut r.s, |s| s.state == State::Closed));
        assert!(!known.exists());
    }

    #[test]
    fn ssh_passphrase_and_auth_dialog() {
        let Some(dir) = sshd_dir() else { return };
        let known = std::env::temp_dir().join(format!("tt-known2-{}", std::process::id()));
        use crate::comm::{PromptKind, PromptReply};
        let rsa = dir.join("client_rsa").to_string_lossy().into_owned();
        // encrypted key: wrong passphrase first, then the right one
        let mut tries = 0;
        let rsa2 = rsa.clone();
        let r = ssh_connect(
            &dir,
            &known,
            move |o| {
                o.ssh.keyfile = rsa2;
                o.ssh.no_security_warning = true;
            },
            |k| match k {
                PromptKind::Passphrase { failed, .. } => {
                    tries += 1;
                    assert_eq!(*failed, tries > 1);
                    PromptReply::Passphrase(if tries == 1 { "wrong".into() } else { "secret pass".into() })
                }
                _ => PromptReply::Cancel,
            },
        );
        assert_eq!(r.prompts, ["Passphrase", "Passphrase"]);
        assert_eq!(r.s.state, State::Connected);
        drop(r);
        // no automatic login: the authentication dialog is asked, a failed
        // attempt asks again with `failed` set
        let key = dir.join("client_key").to_string_lossy().into_owned();
        let mut n = 0;
        let r = ssh_connect(
            &dir,
            &known,
            |o| {
                o.ssh.auto_login = false;
                o.ssh.no_security_warning = true;
            },
            |k| match k {
                PromptKind::Auth { failed, user, .. } => {
                    n += 1;
                    assert_eq!(*failed, n > 1);
                    PromptReply::Auth(crate::comm::ssh::AuthChoice {
                        user: user.clone(),
                        method: crate::comm::ssh::AuthMethod::PublicKey,
                        password: String::new(),
                        keyfile: if n == 1 { "/nonexistent/key".into() } else { key.clone() },
                        forward_agent: false,
                        remember: false,
                    })
                }
                _ => PromptReply::Cancel,
            },
        );
        assert_eq!(r.prompts, ["Auth", "Auth"]);
        assert_eq!(r.s.state, State::Connected);
        let _ = std::fs::remove_file(&known);
    }

    #[test]
    fn ssh_scp_and_port_forwarding() {
        let Some(dir) = sshd_dir() else { return };
        let known = std::env::temp_dir().join(format!("tt-known3-{}", std::process::id()));
        use crate::comm::ssh::{Forward, SshRequest};
        use crate::comm::{Ctl, TransferEvent};
        let work = std::env::temp_dir().join(format!("tt-scp-{}", std::process::id()));
        let (up, down) = (work.join("up"), work.join("down"));
        std::fs::create_dir_all(&up).unwrap();
        std::fs::create_dir_all(&down).unwrap();
        let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 + i / 255) as u8).collect();
        let src = work.join("payload.bin");
        std::fs::write(&src, &data).unwrap();
        let mut r = ssh_connect(
            &dir,
            &known,
            |o| {
                o.ssh.no_security_warning = true;
                o.ssh.forwards = Forward::parse_list("L22511:127.0.0.1:22422;D22512");
            },
            |_| crate::comm::PromptReply::Cancel,
        );
        assert_eq!(r.s.state, State::Connected);
        let finish = |s: &mut Session, id: u32| -> Option<String> {
            let end = Instant::now() + Duration::from_secs(20);
            while Instant::now() < end {
                for e in s.poll() {
                    if let UiEvent::Scp(TransferEvent::Finished { id: i, error, .. }) = e {
                        if i == id {
                            return error;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Some("timeout".into())
        };
        r.s.conn.as_ref().unwrap().ctl(Ctl::Ssh(SshRequest::ScpSend {
            id: 1,
            local: src.clone(),
            remote_dir: up.to_string_lossy().into_owned(),
        }));
        assert_eq!(finish(&mut r.s, 1), None);
        assert_eq!(std::fs::read(up.join("payload.bin")).unwrap(), data);
        r.s.conn.as_ref().unwrap().ctl(Ctl::Ssh(SshRequest::ScpRecv {
            id: 2,
            remote: up.join("payload.bin").to_string_lossy().into_owned(),
            local_dir: down.clone(),
        }));
        assert_eq!(finish(&mut r.s, 2), None);
        assert_eq!(std::fs::read(down.join("payload.bin")).unwrap(), data);
        r.s.conn.as_ref().unwrap().ctl(Ctl::Ssh(SshRequest::ScpRecv {
            id: 3,
            remote: "/nonexistent/file".into(),
            local_dir: down.clone(),
        }));
        assert!(finish(&mut r.s, 3).is_some());

        // local forward: the server's own banner comes back through the tunnel
        let read_banner = |mut c: std::net::TcpStream| -> String {
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut b = [0u8; 64];
            let n = c.read(&mut b).unwrap_or(0);
            String::from_utf8_lossy(&b[..n]).into_owned()
        };
        let c = std::net::TcpStream::connect("127.0.0.1:22511").unwrap();
        assert!(read_banner(c).starts_with("SSH-2.0-"));
        // dynamic forward: SOCKS5 to the same place
        let mut c = std::net::TcpStream::connect("127.0.0.1:22512").unwrap();
        c.write_all(&[5, 1, 0]).unwrap();
        let mut b = [0u8; 2];
        c.read_exact(&mut b).unwrap();
        assert_eq!(b, [5, 0]);
        c.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, 0x57, 0x96]).unwrap();
        let mut rep = [0u8; 10];
        c.read_exact(&mut rep).unwrap();
        assert_eq!(rep[1], 0);
        assert!(read_banner(c).starts_with("SSH-2.0-"));
        let _ = std::fs::remove_dir_all(work);
        let _ = std::fs::remove_file(known);
    }

    // ---- file transfers against lrzsz (skipped when it is not installed)

    fn have(tool: &str) -> bool {
        std::path::Path::new("/usr/bin").join(tool).exists()
    }

    fn xfer_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("tt-lrzsz-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("remote")).unwrap();
        std::fs::create_dir_all(d.join("local")).unwrap();
        d
    }

    fn payload(len: usize) -> Vec<u8> {
        let mut x = 0x9E37_79B9u32;
        (0..len)
            .map(|i| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                if i < 512 { i as u8 } else { (x >> 24) as u8 }
            })
            .collect()
    }

    /// Run `command` in a shell on a pty and the transfer against it.
    fn run_transfer(command: &str, dir: &std::path::Path, t: crate::xfer::Transfer) -> (bool, String) {
        let mut s = session(&[]);
        s.connect(Target::Shell {
            command: Some(command.to_owned()),
            dir: Some(dir.to_path_buf()),
        });
        assert!(wait(&mut s, |s| s.state == State::Connected));
        s.start_transfer(t);
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            for e in s.poll() {
                if let UiEvent::TransferDone { ok, message } = e {
                    return (ok, message);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let prog = s.xfer.as_ref().map(|x| x.progress());
        let pend = s.conn.as_ref().map(|c| c.pending_out());
        (false, format!("timeout; progress {prog:?}; pending {pend:?}; screen: {}", screen(&s).trim_end()))
    }

    #[test]
    fn zmodem_with_lrzsz() {
        if !have("sz") || !have("rz") {
            return;
        }
        use crate::xfer::zmodem::{ZOptions, Zmodem};
        use crate::xfer::{ProtoLog, RecvDir, Transfer};
        let d = xfer_dir("z");
        let data = payload(400_000);
        std::fs::write(d.join("remote/down.bin"), &data).unwrap();
        std::fs::write(d.join("local/up.bin"), &data).unwrap();
        let ts = settings(&[]);
        let o = ZOptions::from_settings(&ts);
        // download: the host runs sz
        let rd = RecvDir { dir: d.join("local"), auto_rename: true };
        let r = run_transfer(
            "sz -b remote/down.bin",
            &d,
            Transfer::new(Box::new(Zmodem::receiver(rd, o.clone(), false, ProtoLog::open(std::env::var_os("TT_ZLOG").is_some(), &d, "ZMODEM.LOG")))),
        );
        if !r.0 {
            let l = std::fs::read_to_string(d.join("ZMODEM.LOG")).unwrap_or_default();
            eprintln!("LOGTAIL {}", &l[l.len().saturating_sub(1500)..]);
        }
        assert!(r.0, "{r:?}");
        assert!(std::fs::read(d.join("local/down.bin")).unwrap() == data);
        // upload: the host runs rz
        let mut o2 = o.clone();
        o2.rcv_command = String::new();
        let r = run_transfer(
            "cd remote && rz -b",
            &d,
            Transfer::new(Box::new(Zmodem::sender(vec![d.join("local/up.bin")], o2, false, ProtoLog::none()))),
        );
        assert!(r.0, "{r:?}");
        assert!(std::fs::read(d.join("remote/up.bin")).unwrap() == data);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn ymodem_with_lrzsz() {
        if !have("sb") || !have("rb") {
            return;
        }
        use crate::xfer::xmodem::Timeouts;
        use crate::xfer::ymodem::{YOpt, YmodemRecv, YmodemSend};
        use crate::xfer::{ProtoLog, RecvDir, Transfer};
        let d = xfer_dir("y");
        let (a, b) = (payload(70_000), payload(1500));
        std::fs::write(d.join("remote/one.bin"), &a).unwrap();
        std::fs::write(d.join("remote/two.bin"), &b).unwrap();
        std::fs::write(d.join("local/up1.bin"), &a).unwrap();
        std::fs::write(d.join("local/up2.bin"), &b).unwrap();
        let ts = settings(&[]);
        let t = Timeouts::from_settings(&ts, "YmodemTimeouts");
        let rd = RecvDir { dir: d.join("local"), auto_rename: true };
        let r = run_transfer(
            "sb remote/one.bin remote/two.bin",
            &d,
            Transfer::new(Box::new(YmodemRecv::new(rd, YOpt::Y1k, t, ProtoLog::none()))),
        );
        assert!(r.0, "{r:?}");
        assert!(std::fs::read(d.join("local/one.bin")).unwrap() == a);
        assert!(std::fs::read(d.join("local/two.bin")).unwrap() == b);
        let r = run_transfer(
            "cd remote && rb",
            &d,
            Transfer::new(Box::new(YmodemSend::new(
                vec![d.join("local/up1.bin"), d.join("local/up2.bin")],
                YOpt::Y1k,
                t,
                "",
                ProtoLog::open(true, &d, "YMODEM.LOG"),
            ))),
        );
        if !r.0 {
            let l = std::fs::read_to_string(d.join("YMODEM.LOG")).unwrap_or_default();
            eprintln!("LOGHEAD {}", &l[..l.len().min(400)]);
            eprintln!("LOGTAIL {}", &l[l.len().saturating_sub(700)..]);
        }
        assert!(r.0, "{r:?}");
        assert!(std::fs::read(d.join("remote/up1.bin")).unwrap() == a);
        assert!(std::fs::read(d.join("remote/up2.bin")).unwrap() == b);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn xmodem_with_lrzsz() {
        if !have("sx") || !have("rx") {
            return;
        }
        use crate::xfer::xmodem::{Timeouts, XOpt, Xmodem};
        use crate::xfer::{ProtoLog, Transfer};
        let d = xfer_dir("x");
        let data = payload(20_000);
        std::fs::write(d.join("remote/down.bin"), &data).unwrap();
        std::fs::write(d.join("local/up.bin"), &data).unwrap();
        let ts = settings(&[]);
        let t = Timeouts::from_settings(&ts, "XmodemTimeouts");
        for (opt, flag) in [(XOpt::Checksum, ""), (XOpt::Crc, ""), (XOpt::Crc1k, "-k")] {
            let out = d.join(format!("local/down-{opt:?}.bin"));
            let r = run_transfer(
                &format!("sx {flag} remote/down.bin"),
                &d,
                Transfer::new(Box::new(Xmodem::receiver(out.clone(), opt, false, t, ProtoLog::none()))),
            );
            assert!(r.0, "{opt:?} {r:?}");
            let got = std::fs::read(&out).unwrap();
            assert!(got[..data.len()] == data[..], "{opt:?}");
            let up = d.join(format!("remote/up-{opt:?}.bin"));
            let r = run_transfer(
                &format!("rx {} {}", if opt == XOpt::Checksum { "" } else { "-c" }, up.display()),
                &d,
                Transfer::new(Box::new(Xmodem::sender(d.join("local/up.bin"), opt, t, "", ProtoLog::none()))),
            );
            assert!(r.0, "{opt:?} {r:?}");
            let got = std::fs::read(&up).unwrap();
            assert!(got[..data.len()] == data[..], "{opt:?}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn replay_file() {
        let p = std::env::temp_dir().join(format!("tt-replay-{}.log", std::process::id()));
        std::fs::write(&p, b"\x1b[31mred\x1b[0m\r\nline2").unwrap();
        let mut s = session(&[]);
        s.connect(Target::Replay { file: p.clone() });
        assert!(wait(&mut s, |s| screen(s).contains("line2")));
        assert_eq!(s.term.lines[0].cells[0].fg, 2);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn text_log_through_session() {
        let p = std::env::temp_dir().join(format!("tt-sess-{}.log", std::process::id()));
        let mut s = session(&[]);
        let mut o = crate::filelog::LogOptions::from_settings(&s.ts);
        o.append = false;
        s.log = Some(Logger::open(&p, o, None).unwrap());
        s.apply_settings();
        s.connect(Target::Shell {
            command: Some("printf '\\033[1mbold\\033[0m\\nplain\\n'".into()),
            dir: None,
        });
        assert!(wait(&mut s, |s| s.state == State::Closed));
        s.log = None;
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "bold\nplain\n");
        let _ = std::fs::remove_file(p);
    }
}
