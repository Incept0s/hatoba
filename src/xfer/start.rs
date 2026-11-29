//! Starting file transfers from the menu, by drag and drop, automatically
//! (ZMODEM / B-Plus auto-start) and from macros.

use super::bplus::{BPlus, BpMode};
use super::kermit::{Kermit, KermitMode, KermitOptions};
use super::plain::{DelayType, PlainRecv, PlainSend};
use super::quickvan::QuickVan;
use super::xmodem::{Timeouts, XOpt, Xmodem};
use super::ymodem::{YOpt, YmodemRecv, YmodemSend};
use super::zmodem::{ZOptions, Zmodem};
use super::{ProtoLog, Protocol, RecvDir, Transfer};
use crate::gui::App;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

fn plog(app: &App, key: &str, file: &str) -> ProtoLog {
    ProtoLog::open(app.s.ts.on(key), &app.s.ts.log_default_dir(), file)
}

/// Hand the protocol to the session and show the progress window.
pub fn begin(app: &mut App, proto: Box<dyn Protocol>, hidden: bool) {
    if !app.s.is_connected() {
        return;
    }
    let mut t = Transfer::new(proto);
    t.hidden = hidden;
    app.s.start_transfer(t);
    if !hidden {
        crate::gui::dialogs::transfer::show_progress(app);
    }
}

fn baud(app: &App) -> u32 {
    match &app.s.conn {
        Some(c) if c.target.is_serial() => c.shared.baud.load(Ordering::Relaxed),
        _ => 0,
    }
}

pub fn xmodem_recv(app: &mut App, path: &Path, opt: XOpt, binary: bool, hidden: bool) {
    let t = Timeouts::from_settings(&app.s.ts, "XmodemTimeouts");
    let log = plog(app, "XmodemLog", "XMODEM.LOG");
    begin(app, Box::new(Xmodem::receiver(path.to_path_buf(), opt, !binary, t, log)), hidden);
}

pub fn xmodem_send(app: &mut App, path: &Path, opt: XOpt, hidden: bool) {
    let t = Timeouts::from_settings(&app.s.ts, "XmodemTimeouts");
    let cmd = app.s.ts.str("XmodemRcvCommand").to_owned();
    let log = plog(app, "XmodemLog", "XMODEM.LOG");
    begin(app, Box::new(Xmodem::sender(path.to_path_buf(), opt, t, &cmd, log)), hidden);
}

pub fn ymodem_recv(app: &mut App, hidden: bool) {
    let t = Timeouts::from_settings(&app.s.ts, "YmodemTimeouts");
    let dir = RecvDir::from_settings(&app.s.ts);
    let log = plog(app, "YmodemLog", "YMODEM.LOG");
    begin(app, Box::new(YmodemRecv::new(dir, YOpt::Y1k, t, log)), hidden);
}

pub fn ymodem_send(app: &mut App, files: Vec<PathBuf>, hidden: bool) {
    let t = Timeouts::from_settings(&app.s.ts, "YmodemTimeouts");
    let cmd = app.s.ts.str("YmodemRcvCommand").to_owned();
    let log = plog(app, "YmodemLog", "YMODEM.LOG");
    begin(app, Box::new(YmodemSend::new(files, YOpt::Y1k, t, &cmd, log)), hidden);
}

pub fn zmodem_receive(app: &mut App, auto: bool) {
    zmodem_recv(app, auto, false);
}

pub fn zmodem_recv(app: &mut App, auto: bool, hidden: bool) {
    let o = ZOptions::from_settings(&app.s.ts);
    let dir = RecvDir::from_settings(&app.s.ts);
    let log = plog(app, "ZmodemLog", "ZMODEM.LOG");
    begin(app, Box::new(Zmodem::receiver(dir, o, auto, log)), hidden);
}

pub fn zmodem_send(app: &mut App, files: Vec<PathBuf>, binary: bool, auto: bool, hidden: bool) {
    let mut o = ZOptions::from_settings(&app.s.ts);
    o.binary = binary;
    let log = plog(app, "ZmodemLog", "ZMODEM.LOG");
    begin(app, Box::new(Zmodem::sender(files, o, auto, log)), hidden);
}

pub fn kermit(app: &mut App, mode: KermitMode, hidden: bool) {
    let o = KermitOptions::from_settings(&app.s.ts);
    let dir = RecvDir::from_settings(&app.s.ts);
    let log = plog(app, "KmtLog", "KERMIT.LOG");
    begin(app, Box::new(Kermit::new(mode, o, dir, log)), hidden);
}

pub fn bplus_receive(app: &mut App, auto: bool) {
    bplus(app, if auto { BpMode::Auto } else { BpMode::Receive }, None, false);
}

pub fn bplus(app: &mut App, mode: BpMode, file: Option<PathBuf>, hidden: bool) {
    let dir = RecvDir::from_settings(&app.s.ts);
    let esc = app.s.ts.on("BPEscCtl");
    let log = plog(app, "BPLog", "BPLUS.LOG");
    let b = baud(app);
    begin(app, Box::new(BPlus::new(mode, file, dir, esc, b, log)), hidden);
}

pub fn quickvan_recv(app: &mut App, hidden: bool) {
    let dir = RecvDir::from_settings(&app.s.ts);
    let win = app.s.ts.int("QVWinSize").clamp(1, 99) as u16;
    let log = plog(app, "QVLog", "QUICKVAN.LOG");
    begin(app, Box::new(QuickVan::receiver(dir, win, log)), hidden);
}

pub fn quickvan_send(app: &mut App, files: Vec<PathBuf>, hidden: bool) {
    let win = app.s.ts.int("QVWinSize").clamp(1, 99) as u16;
    let log = plog(app, "QVLog", "QUICKVAN.LOG");
    begin(app, Box::new(QuickVan::sender(files, win, log)), hidden);
}

#[derive(Clone, Debug)]
pub struct SendFileOpts {
    pub binary: bool,
    pub delay: DelayType,
    pub tick_ms: u64,
    pub send_size: usize,
    pub hidden: bool,
}

impl SendFileOpts {
    pub fn from_settings(ts: &crate::settings::Settings) -> Self {
        Self {
            binary: ts.on("TransBin"),
            delay: DelayType::from_ini(ts.str("SendfileDelayType")),
            tick_ms: ts.int("SendfileDelayTick").clamp(0, 60_000) as u64,
            send_size: ts.int("SendfileSize").clamp(1, 1 << 20) as usize,
            hidden: ts.on("FTHideDialog"),
        }
    }
}

/// File > Send file.  Text files are converted to the transmit new-line
/// code and encoding; binary files go out unchanged.
pub fn send_file(app: &mut App, path: &Path, o: &SendFileOpts) -> bool {
    let proto: Box<dyn Protocol> = if o.binary {
        match PlainSend::from_file(path, o.delay, o.tick_ms, o.send_size) {
            Ok(p) => Box::new(p),
            Err(e) => {
                app.error_box(&format!("Cannot open file\n{}\n{e}", path.display()));
                return false;
            }
        }
    } else {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                app.error_box(&format!("Cannot open file\n{}\n{e}", path.display()));
                return false;
            }
        };
        let (text, _) = crate::ini::decode_text(&bytes);
        let data = app.s.encode_file_text(&text);
        Box::new(PlainSend::from_bytes(path, data, o.delay, o.tick_ms, o.send_size))
    };
    begin(app, proto, o.hidden);
    true
}

pub fn recv_file(app: &mut App, path: &Path, binary: bool, auto_stop: u64, hidden: bool) -> bool {
    match PlainRecv::new(path, binary, auto_stop) {
        Ok(p) => {
            begin(app, Box::new(p), hidden);
            true
        }
        Err(e) => {
            app.error_box(&format!("Cannot open file\n{}\n{e}", path.display()));
            false
        }
    }
}
