//! Talking to the other Tera Term windows of this user.
//!
//! Windows uses a shared memory block and window messages (ttcmn); here
//! every window listens on a Unix socket `tt-<pid>.sock` in the runtime
//! directory.  A request is one line, the answer (if any) one line.

use crate::comm::Target;
use crate::gui::App;
use eframe::egui::{self, ViewportCommand};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct WinInfo {
    pub pid: u32,
    pub title: String,
}

struct Request {
    line: String,
    reply: Sender<String>,
}

struct Server {
    rx: Receiver<Request>,
    path: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

static SERVER: Mutex<Option<Server>> = Mutex::new(None);
/// Window geometries before the last "arrange", for Undo.
static UNDO: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());
static CACHE: Mutex<Option<(Instant, Vec<WinInfo>)>> = Mutex::new(None);

fn sock_path(pid: u32) -> PathBuf {
    crate::settings::runtime_dir().join(format!("tt-{pid}.sock"))
}

fn start_server(wake: crate::comm::Wake) -> Option<Server> {
    let path = sock_path(std::process::id());
    let _ = std::fs::create_dir_all(path.parent()?);
    let _ = std::fs::remove_file(&path);
    // sockets of windows that were killed stay behind: sweep them
    for pid in pids() {
        if unsafe { libc::kill(pid as i32, 0) } != 0 {
            let _ = std::fs::remove_file(sock_path(pid));
        }
    }
    let listener = UnixListener::bind(&path).ok()?;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { break };
                let tx = tx.clone();
                let wake = wake.clone();
                std::thread::spawn(move || {
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut r = BufReader::new(&conn);
                    let mut line = String::new();
                    if r.read_line(&mut line).is_err() || line.is_empty() {
                        return;
                    }
                    let (rtx, rrx) = mpsc::channel();
                    if tx.send(Request { line: line.trim_end().to_owned(), reply: rtx }).is_err() {
                        return;
                    }
                    wake();
                    if let Ok(answer) = rrx.recv_timeout(Duration::from_secs(2)) {
                        let mut w = &conn;
                        let _ = w.write_all(answer.as_bytes());
                        let _ = w.write_all(b"\n");
                    }
                });
            }
        })
        .ok()?;
    Some(Server { rx, path })
}

/// Send one request to a window; `None` when it does not answer.
fn request(pid: u32, line: &str, want_reply: bool) -> Option<String> {
    let s = UnixStream::connect(sock_path(pid)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(800)));
    (&s).write_all(format!("{line}\n").as_bytes()).ok()?;
    if !want_reply {
        return Some(String::new());
    }
    let mut out = String::new();
    BufReader::new(&s).read_line(&mut out).ok()?;
    Some(out.trim_end().to_owned())
}

fn pids() -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir(crate::settings::runtime_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.strip_prefix("tt-")?.strip_suffix(".sock")?.parse().ok()
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_unstable();
    v
}

/// Every Tera Term window including this one, oldest first.
pub fn all_windows() -> Vec<WinInfo> {
    if let Some((at, list)) = CACHE.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_millis(700) {
            return list.clone();
        }
    }
    let me = std::process::id();
    let mut out = Vec::new();
    for pid in pids() {
        if pid == me {
            out.push(WinInfo { pid, title: String::new() });
            continue;
        }
        match request(pid, "INFO", true) {
            Some(title) => out.push(WinInfo { pid, title }),
            None => {
                // the process is gone: clean up after it
                if unsafe { libc::kill(pid as i32, 0) } != 0 {
                    let _ = std::fs::remove_file(sock_path(pid));
                }
            }
        }
    }
    *CACHE.lock().unwrap() = Some((Instant::now(), out.clone()));
    out
}

/// The other windows.
pub fn windows() -> Vec<WinInfo> {
    let me = std::process::id();
    all_windows().into_iter().filter(|w| w.pid != me).collect()
}

pub fn activate(pid: u32) {
    request(pid, "ACTIVATE", false);
}

pub fn close_window(pid: u32) {
    request(pid, "CLOSE", false);
    *CACHE.lock().unwrap() = None;
}

/// Next / previous window (Ctrl+Tab).
pub fn activate_neighbour(dir: i32) {
    let all = pids();
    let me = std::process::id();
    let Some(i) = all.iter().position(|p| *p == me) else { return };
    if all.len() < 2 {
        return;
    }
    let n = all.len() as i32;
    let j = (i as i32 + dir).rem_euclid(n) as usize;
    activate(all[j]);
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
}

/// Send text to the hosts of the given windows (Broadcast command).
pub fn broadcast(pids: &[u32], text: &str) {
    for pid in pids {
        if *pid != std::process::id() {
            request(*pid, &format!("SEND {}", hex(text.as_bytes())), false);
        }
    }
}

static MCAST_NAME: Mutex<String> = Mutex::new(String::new());

/// Name this window answers to for `sendmulticast`.
pub fn set_multicast_name(name: &str) {
    *MCAST_NAME.lock().unwrap() = name.to_owned();
}

/// Send text to the windows that carry the multicast name.
pub fn multicast(name: &str, text: &str) {
    for w in windows() {
        request(w.pid, &format!("MCAST {} {}", hex(name.as_bytes()), hex(text.as_bytes())), false);
    }
}

/// File > Exit All.
pub fn broadcast_exit() {
    for w in windows() {
        request(w.pid, "EXIT", false);
    }
}

/// Minimize / restore every window.
pub fn broadcast_window(what: &str) {
    let cmd = if what == "minimize" { "MINIMIZE" } else { "RESTORE" };
    for pid in pids() {
        request(pid, cmd, false);
    }
}

/// Window > Cascade / Stacked / Side by side / Undo.
pub fn arrange(how: &str) {
    let all = pids();
    if how == "undo" {
        for (pid, geom) in std::mem::take(&mut *UNDO.lock().unwrap()) {
            request(pid, &format!("MOVE {geom}"), false);
        }
        return;
    }
    let mut undo = Vec::new();
    let mut screen = (1920.0f32, 1080.0f32);
    for pid in &all {
        if let Some(g) = request(*pid, "GEOM", true) {
            let v: Vec<f32> = g.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if v.len() >= 6 {
                screen = (v[4].max(320.0), v[5].max(240.0));
                undo.push((*pid, format!("{} {} {} {}", v[0], v[1], v[2], v[3])));
            }
        }
    }
    let n = undo.len().max(1) as f32;
    for (i, (pid, geom)) in undo.iter().enumerate() {
        let i = i as f32;
        let g = match how {
            "cascade" => {
                let v: Vec<f32> = geom.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                format!("{} {} {} {}", 40.0 + i * 32.0, 40.0 + i * 32.0, v[2], v[3])
            }
            "stacked" => format!("0 {} {} {}", (screen.1 / n * i).round(), screen.0, (screen.1 / n).round()),
            _ => format!("{} 0 {} {}", (screen.0 / n * i).round(), (screen.0 / n).round(), screen.1),
        };
        request(*pid, &format!("MOVE {g}"), false);
    }
    *UNDO.lock().unwrap() = undo;
}

pub fn on_connected(_app: &mut App) {
    *CACHE.lock().unwrap() = None;
}

pub fn on_disconnected(_app: &mut App) {
    *CACHE.lock().unwrap() = None;
}

/// Serve the requests of other windows; called every frame.
pub fn poll(app: &mut App, ctx: &egui::Context) {
    let mut guard = SERVER.lock().unwrap();
    if guard.is_none() {
        *guard = start_server(app.s.wake.clone());
    }
    let Some(server) = guard.as_ref() else { return };
    let reqs: Vec<Request> = server.rx.try_iter().collect();
    drop(guard);
    for r in reqs {
        let (cmd, arg) = r.line.split_once(' ').unwrap_or((&r.line, ""));
        match cmd {
            "INFO" => {
                let _ = r.reply.send(app.ctx_title().replace('\n', " "));
            }
            "ACTIVATE" => {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            "SEND" => {
                if app.s.ts.on("AcceptBroadcast") && app.s.is_connected() {
                    let text = String::from_utf8_lossy(&unhex(arg)).into_owned();
                    app.s.send_text(&text);
                }
            }
            "MCAST" => {
                let (name, data) = arg.split_once(' ').unwrap_or((arg, ""));
                let mine = MCAST_NAME.lock().unwrap().clone();
                if !mine.is_empty() && unhex(name) == mine.as_bytes() && app.s.is_connected() {
                    let text = String::from_utf8_lossy(&unhex(data)).into_owned();
                    app.s.send_text(&text);
                }
            }
            "EXIT" | "CLOSE" => {
                app.request_close();
            }
            "MINIMIZE" => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
            "RESTORE" => ctx.send_viewport_cmd(ViewportCommand::Minimized(false)),
            "GEOM" => {
                let (o, m) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().monitor_size));
                let o = o.unwrap_or(egui::Rect::from_min_size(egui::Pos2::ZERO, ctx.content_rect().size()));
                let m = m.unwrap_or(egui::vec2(1920.0, 1080.0));
                let _ = r.reply.send(format!(
                    "{} {} {} {} {} {}",
                    o.left(),
                    o.top(),
                    o.width(),
                    o.height(),
                    m.x,
                    m.y
                ));
            }
            "MOVE" => {
                let v: Vec<f32> = arg.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                if v.len() >= 4 {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(v[0], v[1])));
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(v[2].max(160.0), v[3].max(90.0))));
                }
            }
            _ => {}
        }
    }
}

/// Remove our socket (called on exit).
pub fn shutdown() {
    *SERVER.lock().unwrap() = None;
}

/// Command line that opens the same connection again.
pub fn target_args(target: &Target) -> Vec<String> {
    match target {
        Target::Tcp { host, port, telnet } => vec![
            format!("{}:{}", bracket(host), port),
            "/nossh".into(),
            format!("/T={}", *telnet as u8),
        ],
        Target::Ssh { host, port } => vec![format!("{}:{}", bracket(host), port), "/ssh".into()],
        Target::Serial { device } => vec![format!("/C={device}")],
        Target::Pipe { path } => vec![path.clone()],
        Target::Shell { .. } => vec!["/SHELL".into()],
        Target::Replay { file } => vec![format!("/R={}", file.display())],
    }
}

fn bracket(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

/// A pipe whose read end the child inherits; the password is waiting in it.
fn password_pipe(password: &str) -> Option<(i32, i32)> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    let data = password.as_bytes();
    let n = unsafe { libc::write(fds[1], data.as_ptr().cast(), data.len()) };
    unsafe { libc::close(fds[1]) };
    if n != data.len() as isize {
        unsafe { libc::close(fds[0]) };
        return None;
    }
    Some((fds[0], fds[1]))
}

/// Read what [`password_pipe`] left for us.
pub fn read_password_fd(fd: i32) -> Option<String> {
    use std::io::Read;
    use std::os::fd::FromRawFd;
    if fd < 3 {
        return None;
    }
    let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

/// File > Duplicate session: a new window with the same connection.
pub fn duplicate_session(app: &mut App) {
    let Some(target) = app.s.target.clone() else { return };
    let mut args = target_args(&target);
    args.push("/DUPLICATE".into());
    args.push(format!("/F={}", app.s.ts.path.display()));
    let mut fd = None;
    if let Target::Ssh { .. } = target {
        let info = crate::comm::ssh::info_slot().lock().unwrap().clone();
        if !info.user.is_empty() {
            args.push(format!("/user={}", info.user));
        }
        if let Some(a) = crate::comm::ssh::remembered().lock().unwrap().clone() {
            use crate::comm::ssh::AuthMethod::*;
            match a.method {
                Password => {
                    args.push("/auth=password".into());
                    fd = password_pipe(&a.password).map(|x| x.0);
                }
                PublicKey => {
                    args.push("/auth=publickey".into());
                    args.push(format!("/keyfile={}", a.keyfile));
                    if !a.password.is_empty() {
                        fd = password_pipe(&a.password).map(|x| x.0);
                    }
                }
                KeyboardInteractive => args.push("/auth=challenge".into()),
                Agent => args.push("/auth=pageant".into()),
            }
            if let Some(fd) = fd {
                args.push(format!("/passwd-fd={fd}"));
            }
        }
    }
    let res = crate::util::spawn_self("hatoba", &args);
    if let Some(fd) = fd {
        unsafe { libc::close(fd) };
    }
    if let Err(e) = res {
        app.error_box(&format!("Cannot start a new window: {e}"));
    }
}

pub fn run_macro(app: &mut App, file: Option<String>) {
    crate::ttl::host::run(app, file);
}

pub fn show_macro_window(app: &mut App) {
    crate::ttl::host::show_window(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let d = "ls -l\n\u{3042}";
        assert_eq!(String::from_utf8(unhex(&hex(d.as_bytes()))).unwrap(), d);
    }

    #[test]
    fn duplicate_args() {
        let a = target_args(&Target::Tcp { host: "::1".into(), port: 23, telnet: true });
        assert_eq!(a, ["[::1]:23", "/nossh", "/T=1"]);
        let a = target_args(&Target::Ssh { host: "h".into(), port: 22 });
        assert_eq!(a, ["h:22", "/ssh"]);
    }

    #[test]
    fn password_through_pipe() {
        let (fd, _) = password_pipe("s3cret pw").unwrap();
        assert_eq!(read_password_fd(fd).unwrap(), "s3cret pw");
    }
}
