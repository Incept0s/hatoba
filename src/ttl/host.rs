//! The terminal's side of a running macro: the interpreter thread, the
//! requests it sends, the macro's status window and its dialog boxes
//! (ttmmain.cpp, ttmdde.c, ttmdlg.cpp of ttpmacro).

use super::{Link, Reply, Req, Ttl, Value};
use crate::cmd::Cmd;
use crate::comm::Ctl;
use crate::gui::dialogs::Dialog;
use crate::gui::widgets as w;
use crate::gui::{App, PickKind};
use crate::i18n::tx;
use crate::session::State;
use eframe::egui::{self, Ui, Vec2};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn m(key: &str, default: &str) -> String {
    crate::i18n::label(&tx("Tera Term", key, default))
}

struct Finished {
    error: Option<(String, PathBuf, usize, String)>,
    exit_code: i32,
}

pub struct Running {
    pub file: PathBuf,
    rx: Receiver<Req>,
    tx: Sender<Reply>,
    done: Receiver<Finished>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    /// A `Recv` that waits for text.
    waiting: Option<Instant>,
    /// A dialog or file box has to answer.
    answering: bool,
    events: i32,
    started: Instant,
    window: bool,
    hidden: bool,
    multicast: String,
    dlg_pos: Option<(i32, i32)>,
}

/// The interpreter thread's end of the channel.
struct ChanLink {
    tx: Sender<Req>,
    rx: Receiver<Reply>,
    wake: crate::comm::Wake,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
}

impl ChanLink {
    fn nap(&self, ms: u64) -> bool {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return false;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            std::thread::sleep(left.min(Duration::from_millis(40)));
        }
    }
}

impl Link for ChanLink {
    fn call(&mut self, req: Req) -> Reply {
        while self.paused.load(Ordering::Relaxed) && !self.stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(40));
        }
        if let Req::Sleep { ms } = req {
            return if self.nap(ms) { Reply::None } else { Reply::Stop };
        }
        if self.stop.load(Ordering::Relaxed) || self.tx.send(req).is_err() {
            return Reply::Stop;
        }
        (self.wake)();
        loop {
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.stop.load(Ordering::Relaxed) {
                        return Reply::Stop;
                    }
                }
                Err(_) => return Reply::Stop,
            }
        }
    }
}

/// Control > Macro: ask for a file unless one is given, then run it.
pub fn run(app: &mut App, file: Option<String>) {
    if app.macro_run.is_some() {
        show_window(app);
        return;
    }
    match file {
        Some(f) => start(app, &f),
        None => {
            let dir = app.s.ts.path.parent().map(Path::to_path_buf);
            app.pick(
                PickKind::Open,
                &m("FILEDLG_OPEN_MACRO_TITLE", "MACRO: Open macro"),
                dir,
                None,
                &[("Macro files (*.ttl)", &["ttl", "TTL"]), ("all files", &["*"])],
                |app, path| start(app, &path.to_string_lossy()),
            );
        }
    }
}

/// `file.ttl param2 param3 ...` as on the ttpmacro command line.
fn start(app: &mut App, spec: &str) {
    let mut parts = crate::util::split_params(spec);
    if parts.is_empty() {
        return;
    }
    let name = parts.remove(0);
    let mut path = crate::settings::expand_path(&name.replace('\\', "/"));
    if !path.is_absolute() {
        let base = app.s.ts.path.parent().map(Path::to_path_buf).unwrap_or_default();
        let cand = [std::env::current_dir().unwrap_or_default().join(&path), base.join(&path), crate::settings::data_dir().join(&path)];
        path = cand.iter().find(|p| p.is_file()).cloned().unwrap_or_else(|| cand[0].clone());
    }
    if path.extension().is_none() && !path.is_file() {
        path.set_extension("ttl");
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            app.error_box(&format!("Can't open macro file {}: {e}", path.display()));
            return;
        }
    };
    let (text, _) = crate::ini::decode_text(&bytes);
    let (req_tx, req_rx) = mpsc::channel();
    let (rep_tx, rep_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let paused = Arc::new(AtomicBool::new(false));
    let mut link = ChanLink { tx: req_tx, rx: rep_rx, wake: app.s.wake.clone(), stop: stop.clone(), paused: paused.clone() };
    let wake = app.s.wake.clone();
    let mut params = vec![path.to_string_lossy().into_owned()];
    params.extend(parts);
    let thread_path = path.clone();
    if let Some(dir) = path.parent() {
        let _ = std::env::set_current_dir(dir);
    }
    let spawned = std::thread::Builder::new().name("macro".into()).stack_size(8 << 20).spawn(move || {
        let mut t = Ttl::new(&mut link, &thread_path, &text, &params);
        let res = t.run();
        let loc = t.location();
        let _ = done_tx.send(Finished { error: res.err().map(|e| (e, loc.0, loc.1, loc.2)), exit_code: t.exit_code });
        wake();
    });
    if let Err(e) = spawned {
        app.error_box(&format!("Cannot start the macro: {e}"));
        return;
    }
    app.s.set_macro_linked(true);
    app.macro_run = Some(Running {
        file: path,
        rx: req_rx,
        tx: rep_tx,
        done: done_rx,
        stop,
        paused,
        waiting: None,
        answering: false,
        events: 0,
        started: Instant::now(),
        window: false,
        hidden: false,
        multicast: String::new(),
        dlg_pos: None,
    });
}

pub fn show_window(app: &mut App) {
    if let Some(r) = app.macro_run.as_mut() {
        r.hidden = false;
        if !r.window {
            r.window = true;
            app.tools.push(Box::new(MacroWin));
        }
    }
}

/// Connection events for `waitevent`.
pub fn on_event(app: &mut App, bit: i32) {
    if let Some(r) = app.macro_run.as_mut() {
        r.events |= bit;
    }
}

/// A file dialog of the macro was cancelled.
pub fn pick_cancelled(app: &mut App) {
    answer(app, Reply::Str(String::new()));
}

/// Deliver the answer of a dialog box.
fn answer(app: &mut App, reply: Reply) {
    if let Some(r) = app.macro_run.as_mut() {
        if r.answering {
            r.answering = false;
            let _ = r.tx.send(reply);
        }
    }
}

fn end(app: &mut App) {
    app.macro_run = None;
    app.s.set_macro_linked(false);
    app.tools.retain(|d| !matches!(d.id(), "macro" | "macro-status"));
    app.dialogs.retain(|d| d.id() != "macro-box");
}

fn arg_s(a: &[Value], i: usize) -> String {
    match a.get(i) {
        Some(Value::Str(v)) => v.clone(),
        Some(Value::Int(v)) => v.to_string(),
        None => String::new(),
    }
}

fn arg_i(a: &[Value], i: usize) -> i32 {
    match a.get(i) {
        Some(Value::Int(v)) => *v,
        _ => 0,
    }
}

/// Text as a macro sends it: LF is the new-line key, the rest goes as is.
fn send_text(app: &mut App, data: &str, binary: bool) {
    if binary {
        app.s.send_bytes(&super::string_bytes(data));
        return;
    }
    let mut run = String::new();
    let flush = |app: &mut App, run: &mut String| {
        if !run.is_empty() {
            app.s.send_text(run);
            run.clear();
        }
    };
    for c in data.chars() {
        match c {
            '\n' => {
                flush(app, &mut run);
                app.s.send_text("\n");
            }
            '\r' => {
                flush(app, &mut run);
                app.s.send_bytes(b"\r");
            }
            c if ('\u{F780}'..='\u{F7FF}').contains(&c) || (c as u32) < 0x20 => {
                flush(app, &mut run);
                app.s.send_bytes(&super::string_bytes(&c.to_string()));
            }
            c => run.push(c),
        }
    }
    flush(app, &mut run);
}

fn transfer(app: &mut App, a: &[Value]) -> i32 {
    use crate::xfer::start as x;
    if !app.s.is_connected() || app.s.xfer.is_some() {
        return 0;
    }
    let file = PathBuf::from(arg_s(a, 1));
    app.s.last_transfer = None;
    let cmd = arg_s(a, 0);
    let xopt = |n: i32| match n {
        2 => crate::xfer::xmodem::XOpt::Crc,
        3 => crate::xfer::xmodem::XOpt::Crc1k,
        _ => crate::xfer::xmodem::XOpt::Checksum,
    };
    match cmd.as_str() {
        "xmodemsend" => x::xmodem_send(app, &file, xopt(arg_i(a, 2)), true),
        "xmodemrecv" => x::xmodem_recv(app, &file, xopt(arg_i(a, 3)), arg_i(a, 2) != 0, true),
        "ymodemsend" => x::ymodem_send(app, vec![file], true),
        "ymodemrecv" => x::ymodem_recv(app, true),
        "zmodemsend" => x::zmodem_send(app, vec![file], arg_i(a, 2) != 0, false, true),
        "zmodemrecv" => x::zmodem_recv(app, false, true),
        "kmtsend" => x::kermit(app, crate::xfer::kermit::KermitMode::Send(vec![file]), true),
        "kmtrecv" => x::kermit(app, crate::xfer::kermit::KermitMode::Receive, true),
        "kmtget" => x::kermit(app, crate::xfer::kermit::KermitMode::Get(arg_s(a, 1)), true),
        "kmtfinish" => x::kermit(app, crate::xfer::kermit::KermitMode::Finish, true),
        "bplussend" => x::bplus(app, crate::xfer::bplus::BpMode::Send, Some(file), true),
        "bplusrecv" => x::bplus(app, crate::xfer::bplus::BpMode::Receive, None, true),
        "quickvansend" => x::quickvan_send(app, vec![file], true),
        "quickvanrecv" => x::quickvan_recv(app, true),
        "recvfile" => {
            if !x::recv_file(app, &file, arg_i(a, 2) != 0, 0, true) {
                return 0;
            }
        }
        _ => return 0,
    }
    app.s.xfer.is_some() as i32
}

fn log_open(app: &mut App, a: &[Value]) -> i32 {
    let mut o = crate::filelog::LogOptions::from_settings(&app.s.ts);
    o.binary = arg_i(a, 1) != 0;
    o.append = arg_i(a, 2) != 0;
    if a.len() > 3 {
        o.plain_text = arg_i(a, 3) != 0;
    }
    if a.len() > 4 {
        o.timestamp = arg_i(a, 4) != 0;
    }
    if a.len() > 7 {
        o.timestamp_type = crate::filelog::TimestampType::ALL[(arg_i(a, 7).clamp(0, 3)) as usize].0;
    }
    let include = a.len() > 6 && arg_i(a, 6) != 0;
    let before = app.s.ts.on("LogIncludeScreenBuffer");
    app.s.ts.set_on("LogIncludeScreenBuffer", include);
    app.s.log = None;
    let ok = app.start_log(Path::new(&arg_s(a, 0)), Some(o));
    app.s.ts.set_on("LogIncludeScreenBuffer", before);
    // start_log reports failures in a dialog; a macro only wants the code
    if !ok {
        app.dialogs.pop();
    }
    if ok { 0 } else { 1 }
}

/// One request of the macro; `None` when the answer comes later.
fn serve(app: &mut App, ctx: &egui::Context, name: &str, a: Vec<Value>) -> Option<Reply> {
    let int = |v: i32| Some(Reply::Int(v));
    match name {
        "connect" => {
            if app.s.is_connected() || app.s.state == State::Connecting {
                return int(0);
            }
            let args = crate::util::split_params(&arg_s(&a, 0));
            let mut ts = app.s.ts.clone();
            let launch = crate::cmdline::parse(&args, &mut ts);
            let Some(target) = launch.target.clone() else { return int(0) };
            app.s.ts = ts;
            let keep = (app.launch.macro_file.take(), app.launch.hide_window);
            app.launch = launch;
            app.launch.macro_file = keep.0;
            app.launch.hide_window = keep.1;
            app.needs_refit = true;
            if app.launch.hide_window {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                app.launch.hide_window = false;
            }
            app.connect(target);
            int(1)
        }
        "connstate" => int(match app.s.state {
            State::Connecting => -1,
            State::Connected => 2,
            _ => 1,
        }),
        "testlink" => int(if app.s.is_connected() { 2 } else { 1 }),
        "disconnect" => {
            app.s.disconnect();
            int(0)
        }
        "closett" => {
            app.request_close();
            int(0)
        }
        "unlink" => int(0),
        "send" => {
            send_text(app, &arg_s(&a, 0), arg_i(&a, 1) != 0);
            int(0)
        }
        "flushrecv" => {
            app.s.take_macro_text();
            int(0)
        }
        "broadcast" => {
            let (data, name) = (arg_s(&a, 0), arg_s(&a, 1));
            if name.is_empty() {
                send_text(app, &data, false);
                let pids: Vec<u32> = crate::ipc::windows().iter().map(|w| w.pid).collect();
                crate::ipc::broadcast(&pids, &data);
            } else {
                let own = app.macro_run.as_ref().map(|r| r.multicast.clone()).unwrap_or_default();
                if own == name {
                    send_text(app, &data, false);
                }
                crate::ipc::multicast(&name, &data);
            }
            int(0)
        }
        "multicastname" => {
            let n = arg_s(&a, 0);
            crate::ipc::set_multicast_name(&n);
            if let Some(r) = app.macro_run.as_mut() {
                r.multicast = n;
            }
            int(0)
        }
        "sendbreak" => {
            app.s.send_break();
            int(0)
        }
        "sendkcode" => {
            let st = app.key_state();
            for _ in 0..arg_i(&a, 1).clamp(1, 1000) {
                if let crate::keyboard::KeyAction::Send { bytes, .. } = st.key_scan(arg_i(&a, 0) as u16, &app.keymap) {
                    app.s.send_bytes(&bytes);
                }
            }
            int(0)
        }
        "sendfile" => {
            let mut o = crate::xfer::start::SendFileOpts::from_settings(&app.s.ts);
            o.binary = arg_i(&a, 1) != 0;
            o.hidden = true;
            app.s.last_transfer = None;
            int(crate::xfer::start::send_file(app, Path::new(&arg_s(&a, 0)), &o) as i32)
        }
        "xfer" => int(transfer(app, &a)),
        "xferstate" => int(if app.s.xfer.is_some() {
            -1
        } else {
            app.s.last_transfer.unwrap_or(false) as i32
        }),
        "scpsend" | "scprecv" => {
            if !matches!(app.s.target, Some(crate::comm::Target::Ssh { .. })) || !app.s.is_connected() {
                return int(0);
            }
            if name == "scpsend" {
                crate::gui::dialogs::transfer::scp_send(app, PathBuf::from(arg_s(&a, 0)), arg_s(&a, 1));
            } else {
                let b = arg_s(&a, 1);
                let dir = if b.is_empty() { app.s.ts.file_dir() } else { PathBuf::from(b) };
                crate::gui::dialogs::transfer::scp_recv(app, arg_s(&a, 0), dir);
            }
            int(1)
        }
        "scpstate" => int(match app.scp_last {
            None => -1,
            Some(ok) => ok as i32,
        }),
        "logopen" => int(log_open(app, &a)),
        "logclose" => {
            app.s.log = None;
            app.s.apply_settings();
            int(0)
        }
        "logpause" | "logstart" => {
            if let Some(l) = app.s.log.as_mut() {
                l.paused = name == "logpause";
            }
            int(0)
        }
        "logwrite" => {
            if let Some(l) = app.s.log.as_mut() {
                l.write_screen(&arg_s(&a, 0));
            }
            int(0)
        }
        "loginfo" => Some(match &app.s.log {
            Some(l) => {
                let mut f = 1;
                if l.opts.binary {
                    f |= 2;
                }
                if l.opts.append {
                    f |= 4;
                }
                if l.opts.plain_text {
                    f |= 8;
                }
                if l.opts.timestamp {
                    f |= 16;
                }
                Reply::List(vec![Value::Str(l.path.to_string_lossy().into_owned()), Value::Int(f)])
            }
            None => Reply::None,
        }),
        "logrotate" => {
            if let Some(l) = app.s.log.as_mut() {
                let mut size = l.opts.rotate_size;
                let mut step = l.opts.rotate_step;
                let mut i = 0;
                while i < a.len() {
                    match arg_s(&a, i).as_str() {
                        "size" => {
                            size = arg_i(&a, i + 1).max(128) as u64;
                            i += 1;
                        }
                        "rotate" => {
                            step = arg_i(&a, i + 1).max(0) as u32;
                            i += 1;
                        }
                        "halt" => size = 0,
                        _ => {}
                    }
                    i += 1;
                }
                l.set_rotate(size, step);
            }
            int(0)
        }
        "logautoclose" => {
            app.s.ts.set_on("LogAutoClose", arg_i(&a, 0) != 0);
            int(0)
        }
        "gettitle" => Some(Reply::Str(app.s.ts.str("Title").to_owned())),
        "settitle" => {
            app.s.ts.set("Title", arg_s(&a, 0));
            app.s.term.cfg.local_title = arg_s(&a, 0);
            int(0)
        }
        "getttdir" => Some(Reply::Str(crate::settings::exe_dir().to_string_lossy().into_owned())),
        "gethostname" => Some(Reply::Str(if app.s.is_connected() { app.s.host_and_port().0 } else { String::new() })),
        "changedir" => {
            app.s.ts.set("FileDir", arg_s(&a, 0));
            int(0)
        }
        "restoresetup" => {
            app.restore_setup(Path::new(&arg_s(&a, 0)));
            int(0)
        }
        "loadkeymap" => {
            app.load_keymap(Path::new(&arg_s(&a, 0)));
            int(0)
        }
        "var2clipb" => {
            app.set_clipboard(&arg_s(&a, 0));
            int(1)
        }
        "clipb2var" => Some(Reply::Str(app.clipboard_text().unwrap_or_default())),
        "dispstr" => {
            app.s.recv_hold.push_back(super::string_bytes(&arg_s(&a, 0)));
            (app.s.wake)();
            int(0)
        }
        "setecho" => {
            app.s.local_echo = arg_i(&a, 0) != 0;
            int(0)
        }
        "setsync" | "delaychar" | "delayline" => {
            match name {
                "delaychar" => app.s.ts.set_int("DelayPerChar", arg_i(&a, 0) as i64),
                "delayline" => app.s.ts.set_int("DelayPerLine", arg_i(&a, 0) as i64),
                _ => {}
            }
            int(0)
        }
        "setdebug" => {
            app.s.term.debug_mode = arg_i(&a, 0).clamp(0, 3) as u8;
            int(0)
        }
        "setbaud" | "setflowctrl" => {
            if name == "setbaud" {
                app.s.ts.set_int("BaudRate", arg_i(&a, 0) as i64);
            } else {
                app.s.ts.set("FlowCtrl", ["x", "hard", "none", "dsrdtr"][(arg_i(&a, 0).clamp(1, 4) - 1) as usize]);
            }
            if let Some(c) = &app.s.conn {
                c.ctl(Ctl::Serial(crate::comm::SerialCfg::from_settings(&app.s.ts)));
            }
            int(0)
        }
        "setdtr" | "setrts" => {
            if let Some(c) = &app.s.conn {
                let on = arg_i(&a, 0) != 0;
                c.ctl(if name == "setdtr" { Ctl::Dtr(on) } else { Ctl::Rts(on) });
            }
            int(0)
        }
        "getmodemstatus" => Some(match (&app.s.conn, &app.s.target) {
            (Some(c), Some(crate::comm::Target::Serial { .. })) => {
                // MS_CTS_ON 0x10, MS_DSR_ON 0x20, MS_RING_ON 0x40, MS_RLSD_ON 0x80
                Reply::Int((c.shared.modem.load(Ordering::Relaxed) as i32 & 15) << 4)
            }
            _ => Reply::None,
        }),
        "enablekeyb" => {
            app.s.keyboard_locked = arg_i(&a, 0) == 0;
            int(0)
        }
        "clearscreen" => {
            match arg_i(&a, 0) {
                0 => app.s.term.clear_screen(),
                1 => app.s.term.clear_buffer(),
                _ => crate::gui::dialogs::tek::command(app, Cmd::TekClearScreen),
            }
            int(0)
        }
        "showtt" => {
            use egui::ViewportCommand as V;
            match arg_i(&a, 0) {
                -1 => ctx.send_viewport_cmd(V::Visible(false)),
                0 => ctx.send_viewport_cmd(V::Minimized(true)),
                1 => {
                    ctx.send_viewport_cmd(V::Visible(true));
                    ctx.send_viewport_cmd(V::Minimized(false));
                }
                2 => crate::gui::dialogs::tek::close(app),
                3 | 4 | 5 => crate::gui::dialogs::tek::open(app),
                6 => ctx.send_viewport_cmd(V::Focus),
                _ => {}
            }
            int(0)
        }
        "callmenu" => {
            if let Some(c) = Cmd::from_id(arg_i(&a, 0) as u32) {
                app.exec_ctx(ctx, c);
            }
            int(0)
        }
        "show" => {
            let v = arg_i(&a, 0);
            if v < 0 {
                if let Some(r) = app.macro_run.as_mut() {
                    r.hidden = true;
                    r.window = false;
                }
                app.tools.retain(|d| d.id() != "macro");
            } else {
                show_window(app);
            }
            int(0)
        }
        "getttpos" => {
            let wi = &app.s.term.win;
            let show = if wi.iconified { 1 } else { 0 };
            Some(Reply::List(
                [show, wi.pos.0, wi.pos.1, wi.size_px.0, wi.size_px.1, wi.client_pos.0, wi.client_pos.1, wi.client_px.0, wi.client_px.1]
                    .iter()
                    .map(|v| Value::Int(*v))
                    .collect(),
            ))
        }
        "beep" => {
            crate::sound::beep(&app.s.ts);
            int(0)
        }
        "events" => {
            let r = app.macro_run.as_mut()?;
            let ev = r.events & arg_i(&a, 0);
            r.events &= !ev;
            int(ev)
        }
        "setdlgpos" => {
            if let Some(r) = app.macro_run.as_mut() {
                r.dlg_pos = (arg_i(&a, 0) != i32::MIN).then(|| (arg_i(&a, 0), arg_i(&a, 1)));
            }
            int(0)
        }
        "statusbox" => {
            let (msg, title) = (arg_s(&a, 0), arg_s(&a, 1));
            let mut found = false;
            for d in app.tools.iter_mut() {
                if let Some(sb) = d.as_any().downcast_mut::<StatusBox>() {
                    sb.msg = msg.clone();
                    sb.title = title.clone();
                    found = true;
                }
            }
            if !found {
                app.tools.push(Box::new(StatusBox { msg, title }));
            }
            int(0)
        }
        "closesbox" => {
            app.tools.retain(|d| d.id() != "macro-status");
            int(0)
        }
        "bringupbox" => int(0),
        "messagebox" | "yesnobox" | "inputbox" | "passwordbox" | "listbox" => {
            let kind = match name {
                "messagebox" => BoxKind::Message,
                "yesnobox" => BoxKind::YesNo,
                "inputbox" => BoxKind::Input,
                "passwordbox" => BoxKind::Password,
                _ => BoxKind::List,
            };
            let (items, sel) = if kind == BoxKind::List {
                (a[3..].iter().map(|v| arg_s(std::slice::from_ref(v), 0)).collect(), arg_i(&a, 2).max(0) as usize)
            } else {
                (Vec::new(), 0)
            };
            app.dialogs.push(Box::new(MacroBox {
                kind,
                msg: arg_s(&a, 0),
                title: arg_s(&a, 1),
                value: if kind == BoxKind::Input { arg_s(&a, 2) } else { String::new() },
                items,
                sel,
                focus: true,
            }));
            app.macro_run.as_mut()?.answering = true;
            None
        }
        "filebox" => {
            let kind = match arg_i(&a, 1) {
                1 => PickKind::Save,
                2 => PickKind::Folder,
                _ => PickKind::Open,
            };
            app.macro_run.as_mut()?.answering = true;
            app.pick(kind, &arg_s(&a, 0), Some(PathBuf::from(arg_s(&a, 2))), None, &[], |app, path| {
                answer(app, Reply::Str(path.to_string_lossy().into_owned()));
            });
            None
        }
        _ => int(0),
    }
}

/// Called every frame: serve the macro's requests.
pub fn poll(app: &mut App, ctx: &egui::Context) {
    let Some(r) = app.macro_run.as_mut() else { return };
    // finished?
    if let Ok(fin) = r.done.try_recv() {
        let file = r.file.clone();
        end(app);
        app.exit_code = fin.exit_code;
        if app.launch.macro_only && app.launch.hide_window && fin.error.is_none() {
            // ttpmacro without a terminal: the program ends with the macro
            app.request_close();
        }
        if let Some((msg, path, line, text)) = fin.error {
            let path = if path == file { file.file_name().map(PathBuf::from).unwrap_or(path) } else { path };
            app.msg_box(
                &m("MSG_TTL_ERROR_TITLE", "MACRO: Error"),
                &format!("{msg}\n\n{}  line {line}:\n{text}", path.display()),
                crate::gui::dialogs::MsgKind::Error,
            );
        }
        return;
    }
    if !r.window && !r.hidden && r.started.elapsed() > Duration::from_millis(400) {
        show_window(app);
    }
    let Some(r) = app.macro_run.as_mut() else { return };
    // a pending wait for received text
    if let Some(deadline) = r.waiting {
        let text = app.s.take_macro_text();
        let r = app.macro_run.as_mut().unwrap();
        let now = Instant::now();
        if !text.is_empty() || now >= deadline {
            r.waiting = None;
            let _ = r.tx.send(Reply::Str(text));
        } else {
            ctx.request_repaint_after(deadline - now);
            return;
        }
    }
    for _ in 0..500 {
        let Some(r) = app.macro_run.as_mut() else { return };
        if r.answering || r.waiting.is_some() {
            return;
        }
        let Ok(req) = r.rx.try_recv() else { return };
        match req {
            Req::Recv { ms } => {
                let text = app.s.take_macro_text();
                let r = app.macro_run.as_mut().unwrap();
                if !text.is_empty() || ms == 0 {
                    let _ = r.tx.send(Reply::Str(text));
                } else {
                    r.waiting = Some(Instant::now() + Duration::from_millis(ms));
                    ctx.request_repaint_after(Duration::from_millis(ms));
                    return;
                }
            }
            Req::Sleep { .. } => {
                let _ = r.tx.send(Reply::None);
            }
            Req::Cmd(name, args) => {
                if let Some(reply) = serve(app, ctx, name, args) {
                    if let Some(r) = app.macro_run.as_mut() {
                        let _ = r.tx.send(reply);
                    }
                }
            }
        }
    }
    ctx.request_repaint();
}

// --------------------------------------------------------------------- windows

/// The macro's own little window: file name, Pause and End.
struct MacroWin;

impl Dialog for MacroWin {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "macro"
    }

    fn title(&self) -> String {
        "MACRO".into()
    }

    fn size(&self) -> Vec2 {
        Vec2::new(300.0, 150.0)
    }

    fn escape_closes(&self) -> bool {
        false
    }

    fn cancelled(&mut self, app: &mut App) {
        if let Some(r) = app.macro_run.as_mut() {
            r.window = false;
            r.hidden = true;
        }
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let Some(r) = app.macro_run.as_mut() else { return false };
        let name = r.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ui.label(format!("MACRO - {name}"));
        let paused = r.paused.load(Ordering::Relaxed);
        ui.label(w::dim(if paused { "paused" } else if r.answering { "waiting for an answer" } else { "running" }, &p));
        let mut stop = false;
        w::button_row(ui, |ui| {
            if w::button(ui, &m("BTN_END", "&End")).clicked() {
                stop = true;
            }
            let label = if paused { m("BTN_START", "&Start") } else { m("BTN_PAUSE", "Pau&se") };
            if w::button(ui, &label).clicked() {
                r.paused.store(!paused, Ordering::Relaxed);
            }
        });
        if stop {
            r.stop.store(true, Ordering::Relaxed);
            r.paused.store(false, Ordering::Relaxed);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(300));
        true
    }
}

struct StatusBox {
    msg: String,
    title: String,
}

impl Dialog for StatusBox {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "macro-status"
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn size(&self) -> Vec2 {
        let lines = self.msg.lines().count().max(1) as f32;
        let cols = self.msg.lines().map(|l| l.chars().count()).max().unwrap_or(10) as f32;
        Vec2::new((cols * 7.5 + 60.0).clamp(240.0, 700.0), (lines * 19.0 + 70.0).clamp(100.0, 500.0))
    }

    fn escape_closes(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut Ui, _app: &mut App) -> bool {
        ui.label(&self.msg);
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoxKind {
    Message,
    YesNo,
    Input,
    Password,
    List,
}

struct MacroBox {
    kind: BoxKind,
    msg: String,
    title: String,
    value: String,
    items: Vec<String>,
    sel: usize,
    focus: bool,
}

impl MacroBox {
    fn cancel_reply(&self) -> Reply {
        match self.kind {
            BoxKind::Message => Reply::None,
            BoxKind::YesNo => Reply::Int(0),
            BoxKind::Input | BoxKind::Password => Reply::Str(String::new()),
            BoxKind::List => Reply::Int(-1),
        }
    }
}

impl Dialog for MacroBox {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "macro-box"
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn size(&self) -> Vec2 {
        let lines = self.msg.lines().count().max(1) as f32;
        let cols = self.msg.lines().map(|l| l.chars().count()).max().unwrap_or(10) as f32;
        let extra = match self.kind {
            BoxKind::List => 200.0,
            BoxKind::Input | BoxKind::Password => 40.0,
            _ => 0.0,
        };
        Vec2::new((cols * 7.5 + 70.0).clamp(300.0, 760.0), (lines * 19.0 + 100.0 + extra).clamp(140.0, 620.0))
    }

    fn cancelled(&mut self, app: &mut App) {
        let r = self.cancel_reply();
        answer(app, r);
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.label(&self.msg);
        ui.add_space(4.0);
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut reply = None;
        match self.kind {
            BoxKind::Message => {
                w::button_row(ui, |ui| {
                    if w::primary_button(ui, &p, &m("BTN_OK", "OK"), true).clicked() || enter {
                        reply = Some(Reply::None);
                    }
                });
            }
            BoxKind::YesNo => {
                w::button_row(ui, |ui| {
                    if w::button(ui, &m("BTN_NO", "&No")).clicked() {
                        reply = Some(Reply::Int(0));
                    }
                    if w::primary_button(ui, &p, &m("BTN_YES", "&Yes"), true).clicked() || enter {
                        reply = Some(Reply::Int(1));
                    }
                });
            }
            BoxKind::Input | BoxKind::Password => {
                let width = ui.available_width() - 4.0;
                let r = if self.kind == BoxKind::Password {
                    w::password_field(ui, &mut self.value, width)
                } else {
                    w::text_field(ui, &mut self.value, width)
                };
                if self.focus {
                    self.focus = false;
                    r.request_focus();
                }
                w::button_row(ui, |ui| {
                    if w::primary_button(ui, &p, &m("BTN_OK", "OK"), true).clicked() || enter {
                        reply = Some(Reply::Str(self.value.clone()));
                    }
                });
            }
            BoxKind::List => {
                let mut pick = false;
                w::list_frame(ui, &p, "macro-list", 180.0, |ui| {
                    for (i, it) in self.items.iter().enumerate() {
                        let r = w::list_item(ui, &p, i == self.sel, it);
                        if r.clicked() {
                            self.sel = i;
                        }
                        if r.double_clicked() {
                            self.sel = i;
                            pick = true;
                        }
                    }
                });
                ui.input(|i| {
                    if i.key_pressed(egui::Key::ArrowDown) {
                        self.sel = (self.sel + 1).min(self.items.len().saturating_sub(1));
                    }
                    if i.key_pressed(egui::Key::ArrowUp) {
                        self.sel = self.sel.saturating_sub(1);
                    }
                });
                w::button_row(ui, |ui| {
                    if w::button(ui, &m("BTN_CANCEL", "Cancel")).clicked() {
                        reply = Some(Reply::Int(-1));
                    }
                    if w::primary_button(ui, &p, &m("BTN_OK", "OK"), true).clicked() || enter || pick {
                        reply = Some(Reply::Int(self.sel as i32));
                    }
                });
            }
        }
        match reply {
            Some(r) => {
                answer(app, r);
                false
            }
            None => true,
        }
    }
}
