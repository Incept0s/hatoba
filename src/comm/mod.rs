//! Connections (commlib.c): TCP/IP with Telnet, SSH, serial ports, named
//! pipes, a local shell and log replay.
//!
//! Every connection runs in its own threads.  Received data and status
//! changes arrive as [`CommEvent`]s; the `wake` callback is invoked after
//! each one so the window can repaint.

pub mod proxy;
pub mod pty;
pub mod serial;
pub mod ssh;
pub mod tcp;
pub mod telnet;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

pub type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Tcp {
        host: String,
        port: u16,
        telnet: bool,
    },
    Ssh {
        host: String,
        port: u16,
    },
    Serial {
        device: String,
    },
    /// Named pipe (`\\.\pipe\name` on Windows): a Unix domain socket or FIFO.
    Pipe {
        path: String,
    },
    /// Local shell on a pseudo terminal: what "Cygwin connection" is on Windows.
    Shell {
        command: Option<String>,
        dir: Option<PathBuf>,
    },
    Replay {
        file: PathBuf,
    },
}

impl Target {
    pub fn is_tcp(&self) -> bool {
        matches!(self, Target::Tcp { .. } | Target::Ssh { .. })
    }

    pub fn is_serial(&self) -> bool {
        matches!(self, Target::Serial { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parity {
    None,
    Odd,
    Even,
    Mark,
    Space,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    None,
    XonXoff,
    RtsCts,
    DsrDtr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SerialCfg {
    pub baud: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow: Flow,
    pub delay_per_char: u32,
    pub delay_per_line: u32,
    pub clear_on_open: bool,
    pub break_ms: u32,
}

impl SerialCfg {
    pub fn from_settings(ts: &crate::settings::Settings) -> Self {
        Self {
            baud: ts.int("BaudRate").clamp(50, 4_000_000) as u32,
            data_bits: if ts.int("DataBit") == 7 { 7 } else { 8 },
            parity: match ts.str("Parity").to_ascii_lowercase().as_str() {
                "even" => Parity::Even,
                "odd" => Parity::Odd,
                "mark" => Parity::Mark,
                "space" => Parity::Space,
                _ => Parity::None,
            },
            stop_bits: if ts.str("StopBit").trim() == "2" { 2 } else { 1 },
            flow: match ts.str("FlowCtrl").to_ascii_lowercase().as_str() {
                "x" => Flow::XonXoff,
                "hard" | "rtscts" => Flow::RtsCts,
                "dsrdtr" => Flow::DsrDtr,
                _ => Flow::None,
            },
            delay_per_char: ts.int("DelayPerChar").clamp(0, 60_000) as u32,
            delay_per_line: ts.int("DelayPerLine").clamp(0, 60_000) as u32,
            clear_on_open: ts.on("ClearComBuffOnOpen"),
            break_ms: ts.int("SendBreakTime").clamp(1, 60_000) as u32,
        }
    }
}

/// Everything a backend needs besides the target.
#[derive(Clone, Debug)]
pub struct Options {
    pub cols: usize,
    pub rows: usize,
    pub term_type: String,
    pub term_speed: u32,
    /// 0 = any, 4 or 6 to force the address family
    pub ip_version: u8,
    pub connect_timeout: u32,
    pub tel_port: u16,
    pub tel_echo: bool,
    pub tel_bin: bool,
    pub tel_auto_detect: bool,
    pub tel_keepalive: u32,
    pub tel_log: Option<PathBuf>,
    pub local_echo: bool,
    pub serial: SerialCfg,
    pub proxy: proxy::ProxyCfg,
    pub ssh: ssh::SshOptions,
    pub env: Vec<(String, String)>,
}

impl Options {
    pub fn from_settings(ts: &crate::settings::Settings) -> Self {
        let (cols, rows) = ts.terminal_size();
        Self {
            cols,
            rows,
            term_type: ts.str("TermType").to_owned(),
            term_speed: ts.int("TerminalSpeed").clamp(0, 10_000_000) as u32,
            ip_version: 0,
            connect_timeout: ts.int("ConnectingTimeout").clamp(0, 3600) as u32,
            tel_port: ts.int("TelPort").clamp(1, 65535) as u16,
            tel_echo: ts.on("TelEcho"),
            tel_bin: ts.on("TelBin"),
            tel_auto_detect: ts.on("TelAutoDetect"),
            tel_keepalive: ts.int("TelKeepAliveInterval").clamp(0, 86_400) as u32,
            tel_log: ts
                .on("TelLog")
                .then(|| ts.log_default_dir().join("TELNET.LOG")),
            local_echo: ts.on("LocalEcho"),
            serial: SerialCfg::from_settings(ts),
            proxy: proxy::ProxyCfg::from_settings(ts),
            ssh: ssh::SshOptions::from_settings(ts),
            env: Vec::new(),
        }
    }
}

/// A question a backend needs answered by the user (SSH host keys,
/// passwords, ...).  The answer goes back through `reply`.
pub struct Prompt {
    pub kind: PromptKind,
    pub reply: Sender<PromptReply>,
}

#[derive(Clone, Debug)]
pub enum PromptKind {
    /// Unknown or changed host key.
    HostKey {
        host: String,
        key_type: String,
        fingerprint_sha256: String,
        fingerprint_md5: String,
        randomart: String,
        /// None = unknown host, Some = the key differs from the stored one.
        changed: Option<HostKeyChange>,
    },
    /// The authentication dialog.
    Auth {
        host: String,
        user: String,
        methods: Vec<String>,
        failed: bool,
        banner: String,
    },
    /// Keyboard-interactive / TIS challenge.
    Interactive {
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    },
    Passphrase {
        key_file: String,
        failed: bool,
    },
    /// Password expired: ask for the old and a new one.
    ChangePassword { prompt: String },
    /// Yes/no question (agent forwarding confirmation and the like).
    Confirm { title: String, text: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyChange {
    Different,
    DifferentType,
}

#[derive(Clone, Debug)]
pub enum PromptReply {
    Cancel,
    /// Host key: accept, and whether to add it to the known hosts file.
    HostKey { remember: bool, replace: bool },
    Auth(ssh::AuthChoice),
    Answers(Vec<String>),
    Passphrase(String),
    ChangePassword { old: String, new: String },
    Confirm(bool),
}

pub enum CommEvent {
    Connected { description: String },
    Data(Vec<u8>),
    /// The connection ended; the text is an error message if there is one.
    Closed(Option<String>),
    /// Something the user should see without it being an error.
    Notice { title: String, text: String, warn: bool },
    /// Text to show in the terminal itself (SSH banner).
    Banner(String),
    Prompt(Prompt),
    /// Remote echo was negotiated on or off (Telnet).
    RemoteEcho(bool),
    /// Result of an asynchronous request (SCP, SFTP...).
    Transfer(TransferEvent),
}

#[derive(Clone, Debug)]
pub enum TransferEvent {
    Progress {
        id: u32,
        name: String,
        done: u64,
        total: u64,
    },
    Finished {
        id: u32,
        name: String,
        error: Option<String>,
    },
}

pub enum Ctl {
    /// Send break for the configured time (serial) or IAC BREAK / SSH break.
    Break,
    Resize {
        cols: usize,
        rows: usize,
        width_px: u32,
        height_px: u32,
    },
    AreYouThere,
    Dtr(bool),
    Rts(bool),
    Serial(SerialCfg),
    /// Purge buffers and reopen the serial port.
    ResetPort,
    /// Ask the telnet peer to echo (false) or not (true = local echo).
    TelEcho(bool),
    Ssh(ssh::SshRequest),
    Close,
}

pub enum Out {
    /// Text: Telnet escapes CR and IAC as needed.
    Text(Vec<u8>),
    /// Binary data: only IAC is escaped.
    Binary(Vec<u8>),
    /// Sent exactly as is.
    Raw(Vec<u8>),
    Ctl(Ctl),
}

#[derive(Default)]
pub struct Shared {
    pub connected: AtomicBool,
    pub closed: AtomicBool,
    pub telnet: AtomicBool,
    pub tel_bin_send: AtomicBool,
    pub tel_bin_recv: AtomicBool,
    /// Neither ECHO nor SGA is in effect: Telnet line-at-a-time mode.
    pub tel_line_mode: AtomicBool,
    /// Serial modem lines: bit 0 CTS, 1 DSR, 2 RING, 3 RLSD (carrier).
    pub modem: AtomicU32,
    pub baud: AtomicU32,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    /// Bytes queued for sending and not yet written.
    pub pending_out: AtomicU64,
}

pub struct Conn {
    pub target: Target,
    pub rx: Receiver<CommEvent>,
    tx: Sender<Out>,
    pub shared: Arc<Shared>,
}

/// Sender side handed to backends.
#[derive(Clone)]
pub struct Events {
    tx: Sender<CommEvent>,
    wake: Wake,
    pub shared: Arc<Shared>,
}

impl Events {
    pub fn send(&self, ev: CommEvent) {
        let _ = self.tx.send(ev);
        (self.wake)();
    }

    pub fn data(&self, d: Vec<u8>) {
        if d.is_empty() {
            return;
        }
        self.shared.bytes_in.fetch_add(d.len() as u64, Ordering::Relaxed);
        self.send(CommEvent::Data(d));
    }

    pub fn connected(&self, description: impl Into<String>) {
        self.shared.connected.store(true, Ordering::SeqCst);
        self.send(CommEvent::Connected {
            description: description.into(),
        });
    }

    pub fn closed(&self, err: Option<String>) {
        if !self.shared.closed.swap(true, Ordering::SeqCst) {
            self.shared.connected.store(false, Ordering::SeqCst);
            self.send(CommEvent::Closed(err));
        }
    }

    pub fn notice(&self, title: &str, text: impl Into<String>, warn: bool) {
        self.send(CommEvent::Notice {
            title: title.to_owned(),
            text: text.into(),
            warn,
        });
    }

    /// Ask the user and wait for the answer; `None` when the window is gone.
    pub fn ask(&self, kind: PromptKind) -> Option<PromptReply> {
        let (tx, rx) = mpsc::channel();
        self.send(CommEvent::Prompt(Prompt { kind, reply: tx }));
        rx.recv().ok()
    }
}

impl Conn {
    /// Start connecting; progress is reported through events.
    pub fn open(target: Target, opts: Options, wake: Wake) -> Conn {
        let (etx, erx) = mpsc::channel();
        let (otx, orx) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let events = Events {
            tx: etx,
            wake,
            shared: shared.clone(),
        };
        let t = target.clone();
        let spawn = std::thread::Builder::new().name("tt-comm".into());
        let ev2 = events.clone();
        let res = spawn.spawn(move || match t {
            Target::Tcp { host, port, telnet } => tcp::run(host, port, telnet, opts, ev2, orx),
            Target::Ssh { host, port } => ssh::run(host, port, opts, ev2, orx),
            Target::Serial { device } => serial::run(device, opts, ev2, orx),
            Target::Pipe { path } => tcp::run_pipe(path, ev2, orx),
            Target::Shell { command, dir } => pty::run(command, dir, opts, ev2, orx),
            Target::Replay { file } => replay(file, ev2, orx),
        });
        if let Err(e) = res {
            events.closed(Some(format!("Cannot start connection thread: {e}")));
        }
        Conn {
            target,
            rx: erx,
            tx: otx,
            shared,
        }
    }

    fn out(&self, o: Out) {
        if let Out::Text(d) | Out::Binary(d) | Out::Raw(d) = &o {
            self.shared.pending_out.fetch_add(d.len() as u64, Ordering::Relaxed);
        }
        let _ = self.tx.send(o);
    }

    pub fn write_text(&self, data: &[u8]) {
        if !data.is_empty() {
            self.out(Out::Text(data.to_vec()));
        }
    }

    pub fn write_binary(&self, data: &[u8]) {
        if !data.is_empty() {
            self.out(Out::Binary(data.to_vec()));
        }
    }

    pub fn write_raw(&self, data: &[u8]) {
        if !data.is_empty() {
            self.out(Out::Raw(data.to_vec()));
        }
    }

    pub fn ctl(&self, c: Ctl) {
        self.out(Out::Ctl(c));
    }

    pub fn is_connected(&self) -> bool {
        self.shared.connected.load(Ordering::SeqCst)
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    pub fn pending_out(&self) -> u64 {
        self.shared.pending_out.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        self.ctl(Ctl::Close);
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.tx.send(Out::Ctl(Ctl::Close));
    }
}

/// Feed a file to the terminal as if it had been received (`/R=file`).
fn replay(file: PathBuf, ev: Events, out: Receiver<Out>) {
    use std::io::Read;
    let mut f = match std::fs::File::open(&file) {
        Ok(f) => f,
        Err(e) => {
            ev.closed(Some(format!("Cannot open file\n{}: {e}", file.display())));
            return;
        }
    };
    ev.connected(file.display().to_string());
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        match out.try_recv() {
            Ok(Out::Ctl(Ctl::Close)) | Err(mpsc::TryRecvError::Disconnected) => break,
            _ => {}
        }
        match f.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                ev.data(buf[..n].to_vec());
                // let the window keep up with large files
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }
    // the "connection" stays open so the text stays on screen as on Windows
    while let Ok(o) = out.recv() {
        if matches!(o, Out::Ctl(Ctl::Close)) {
            break;
        }
    }
    ev.closed(None);
}

/// Shared write loop for byte streams without special handling.
pub(crate) fn plain_writer(
    mut w: impl std::io::Write,
    out: Receiver<Out>,
    shared: &Shared,
    mut on_ctl: impl FnMut(Ctl) -> bool,
) {
    while let Ok(o) = out.recv() {
        match o {
            Out::Text(d) | Out::Binary(d) | Out::Raw(d) => {
                let n = d.len() as u64;
                let r = w.write_all(&d).and_then(|_| w.flush());
                shared.pending_out.fetch_sub(n, Ordering::Relaxed);
                if r.is_err() {
                    break;
                }
                shared.bytes_out.fetch_add(n, Ordering::Relaxed);
            }
            Out::Ctl(Ctl::Close) => break,
            Out::Ctl(c) => {
                if !on_ctl(c) {
                    break;
                }
            }
        }
    }
}
