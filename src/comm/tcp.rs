//! TCP/IP connections with the Telnet layer, and named pipes.

use super::telnet::{self, Telnet};
use super::{proxy, CommEvent, Ctl, Events, Options, Out};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub fn error_text(e: &std::io::Error, host: &str) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        NotFound => format!("Invalid host\n{host}"),
        TimedOut => format!("Connection timed out\n{host}"),
        ConnectionRefused => {
            let m = e.to_string();
            if m.contains("roxy") {
                m
            } else {
                format!("Connection refused\n{host}")
            }
        }
        _ => {
            let m = e.to_string();
            if m.contains("failed to lookup") || m.contains("Name or service") || m.contains("nodename") {
                format!("Invalid host\n{host}")
            } else {
                format!("Cannot connect the host\n{host}: {m}")
            }
        }
    }
}

pub fn run(host: String, port: u16, telnet_flag: bool, opts: Options, ev: Events, out: Receiver<Out>) {
    let stream = match proxy::connect(&opts.proxy, &host, port, opts.ip_version, opts.connect_timeout) {
        Ok(s) => s,
        Err(e) => {
            ev.closed(Some(error_text(&e, &host)));
            return;
        }
    };
    let shared = ev.shared.clone();
    let log = opts
        .tel_log
        .as_ref()
        .and_then(|p| std::fs::File::create(p).ok());
    let tel = Arc::new(Mutex::new(Telnet::new(
        opts.cols,
        opts.rows,
        &opts.term_type,
        opts.term_speed,
        log,
    )));
    shared.telnet.store(telnet_flag, Ordering::SeqCst);
    // until ECHO or SGA is agreed on a telnet connection is line-at-a-time
    shared.tel_line_mode.store(false, Ordering::SeqCst);
    let sock = Arc::new(Mutex::new(match stream.try_clone() {
        Ok(s) => s,
        Err(e) => {
            ev.closed(Some(e.to_string()));
            return;
        }
    }));
    let active = telnet_flag && port == opts.tel_port;
    if active {
        let mut t = tel.lock().unwrap();
        t.start(opts.tel_echo.then_some(opts.local_echo), opts.tel_bin);
        let o = std::mem::take(&mut t.out);
        let _ = sock.lock().unwrap().write_all(&o);
        shared.tel_line_mode.store(true, Ordering::SeqCst);
    }
    ev.connected(format!("{host}:{port}"));

    // reader
    let (ev_r, tel_r, sock_r, shared_r) = (ev.clone(), tel.clone(), sock.clone(), shared.clone());
    let auto = opts.tel_auto_detect;
    let mut rd = stream;
    let reader = std::thread::Builder::new().name("tt-tcp-read".into()).spawn(move || {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match rd.read(&mut buf) {
                Ok(0) => {
                    ev_r.closed(None);
                    break;
                }
                Ok(n) => {
                    let is_tel = shared_r.telnet.load(Ordering::SeqCst);
                    if is_tel || auto {
                        let mut seen = false;
                        let mut t = tel_r.lock().unwrap();
                        let data = if is_tel || buf[..n].contains(&telnet::IAC) {
                            let d = t.receive(&buf[..n], &shared_r, &mut seen);
                            if seen && !is_tel {
                                shared_r.telnet.store(true, Ordering::SeqCst);
                            }
                            d
                        } else {
                            buf[..n].to_vec()
                        };
                        let reply = std::mem::take(&mut t.out);
                        let echo = t.echo_changed.take();
                        drop(t);
                        if !reply.is_empty() {
                            let _ = sock_r.lock().unwrap().write_all(&reply);
                        }
                        if let Some(remote_echo) = echo {
                            ev_r.send(CommEvent::RemoteEcho(remote_echo));
                        }
                        ev_r.data(data);
                    } else {
                        ev_r.data(buf[..n].to_vec());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    if !shared_r.closed.load(Ordering::SeqCst) {
                        ev_r.closed(match e.kind() {
                            std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe => None,
                            _ => Some(format!("Connection lost: {e}")),
                        });
                    }
                    break;
                }
            }
        }
    });

    // writer (this thread)
    let keepalive = if opts.tel_keepalive > 0 {
        Duration::from_secs(opts.tel_keepalive as u64)
    } else {
        Duration::from_secs(3600 * 24 * 365)
    };
    let mut enc = Vec::new();
    loop {
        let msg = match out.recv_timeout(keepalive) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => {
                if shared.telnet.load(Ordering::SeqCst) && active {
                    if sock.lock().unwrap().write_all(&Telnet::nop()).is_err() {
                        break;
                    }
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let is_tel = shared.telnet.load(Ordering::SeqCst);
        enc.clear();
        let mut queued = 0u64;
        match msg {
            Out::Text(d) => {
                queued = d.len() as u64;
                if is_tel {
                    telnet::escape(&d, true, shared.tel_bin_send.load(Ordering::SeqCst), &mut enc);
                } else {
                    enc = d;
                }
            }
            Out::Binary(d) => {
                queued = d.len() as u64;
                if is_tel {
                    telnet::escape(&d, false, shared.tel_bin_send.load(Ordering::SeqCst), &mut enc);
                } else {
                    enc = d;
                }
            }
            Out::Raw(d) => {
                queued = d.len() as u64;
                enc = d;
            }
            Out::Ctl(Ctl::Close) => break,
            Out::Ctl(c) => {
                if is_tel {
                    let mut t = tel.lock().unwrap();
                    match c {
                        Ctl::Break => enc.extend_from_slice(&Telnet::brk()),
                        Ctl::AreYouThere => enc.extend_from_slice(&Telnet::ayt()),
                        Ctl::Resize { cols, rows, .. } => t.inform_win_size(cols, rows),
                        Ctl::TelEcho(local) => {
                            if local {
                                t.disable_his(telnet::ECHO)
                            } else {
                                t.enable_his(telnet::ECHO)
                            }
                        }
                        _ => {}
                    }
                    enc.extend_from_slice(&std::mem::take(&mut t.out));
                }
            }
        }
        let r = if enc.is_empty() {
            Ok(())
        } else {
            sock.lock().unwrap().write_all(&enc)
        };
        shared.pending_out.fetch_sub(queued, Ordering::Relaxed);
        if r.is_err() {
            break;
        }
        shared.bytes_out.fetch_add(queued, Ordering::Relaxed);
    }
    shared.closed.store(true, Ordering::SeqCst);
    let _ = sock.lock().unwrap().shutdown(Shutdown::Both);
    if let Ok(h) = reader {
        let _ = h.join();
    }
    // the reader could not report after `closed` was set
    shared.closed.store(false, Ordering::SeqCst);
    ev.closed(None);
}

/// Windows pipe names and plain paths to a Unix domain socket or FIFO.
pub fn pipe_path(name: &str) -> std::path::PathBuf {
    let n = name.replace('\\', "/");
    let rest = n
        .strip_prefix("//./pipe/")
        .or_else(|| n.strip_prefix("//./PIPE/"))
        .unwrap_or(&n);
    let p = std::path::Path::new(rest);
    if p.is_absolute() || rest.starts_with("./") || rest.starts_with("~") {
        return crate::settings::expand_path(rest);
    }
    let mut candidates = vec![std::env::temp_dir().join(rest)];
    if let Some(r) = std::env::var_os("XDG_RUNTIME_DIR") {
        candidates.push(std::path::PathBuf::from(r).join(rest));
    }
    candidates.push(std::path::PathBuf::from(rest));
    candidates
        .iter()
        .find(|c| c.exists())
        .cloned()
        .unwrap_or_else(|| candidates[0].clone())
}

pub fn run_pipe(name: String, ev: Events, out: Receiver<Out>) {
    use std::os::unix::net::UnixStream;
    let path = pipe_path(&name);
    let shared = ev.shared.clone();
    match UnixStream::connect(&path) {
        Ok(stream) => {
            let mut rd = match stream.try_clone() {
                Ok(s) => s,
                Err(e) => {
                    ev.closed(Some(e.to_string()));
                    return;
                }
            };
            ev.connected(path.display().to_string());
            let ev_r = ev.clone();
            let reader = std::thread::spawn(move || {
                let mut buf = vec![0u8; 16 * 1024];
                loop {
                    match rd.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => ev_r.data(buf[..n].to_vec()),
                    }
                }
                ev_r.closed(None);
            });
            super::plain_writer(&stream, out, &shared, |_| true);
            let _ = stream.shutdown(Shutdown::Both);
            let _ = reader.join();
            ev.closed(None);
        }
        Err(sock_err) => {
            // not a socket: a FIFO or a character device opened read/write
            let file = std::fs::OpenOptions::new().read(true).write(true).open(&path);
            match file {
                Ok(f) => {
                    let mut rd = match f.try_clone() {
                        Ok(r) => r,
                        Err(e) => {
                            ev.closed(Some(e.to_string()));
                            return;
                        }
                    };
                    ev.connected(path.display().to_string());
                    let ev_r = ev.clone();
                    std::thread::spawn(move || {
                        let mut buf = vec![0u8; 16 * 1024];
                        loop {
                            match rd.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => ev_r.data(buf[..n].to_vec()),
                            }
                        }
                        ev_r.closed(None);
                    });
                    super::plain_writer(&f, out, &shared, |_| true);
                    ev.closed(None);
                }
                Err(_) => ev.closed(Some(format!("Cannot open {}\n{sock_err}", path.display()))),
            }
        }
    }
}

#[allow(dead_code)]
fn _assert_send(_: &TcpStream) {}
