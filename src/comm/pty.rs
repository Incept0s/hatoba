//! Local shell on a pseudo terminal.  On Windows this is "Cygwin
//! connection" (cygterm); on Unix the system's own shell takes that role.

use super::{Ctl, Events, Options, Out};
use nix::pty::{openpty, Winsize};
use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;

fn set_winsize(fd: i32, cols: usize, rows: usize, wpx: u32, hpx: u32) {
    let ws = libc::winsize {
        ws_row: rows.min(u16::MAX as usize) as u16,
        ws_col: cols.min(u16::MAX as usize) as u16,
        ws_xpixel: wpx.min(u16::MAX as u32) as u16,
        ws_ypixel: hpx.min(u16::MAX as u32) as u16,
    };
    unsafe {
        libc::ioctl(fd, libc::TIOCSWINSZ, &ws);
    }
}

pub fn default_shell() -> String {
    if let Ok(s) = std::env::var("SHELL") {
        if !s.is_empty() {
            return s;
        }
    }
    nix::unistd::User::from_uid(nix::unistd::getuid())
        .ok()
        .flatten()
        .map(|u| u.shell.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".to_owned())
}

pub fn run(command: Option<String>, dir: Option<PathBuf>, opts: Options, ev: Events, out: Receiver<Out>) {
    let ws = Winsize {
        ws_row: opts.rows as u16,
        ws_col: opts.cols as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let pty = match openpty(Some(&ws), None) {
        Ok(p) => p,
        Err(e) => {
            ev.closed(Some(format!("Cannot open a pseudo terminal: {e}")));
            return;
        }
    };
    let master: OwnedFd = pty.master;
    let slave: OwnedFd = pty.slave;

    let shell = default_shell();
    let mut cmd = match &command {
        Some(c) if !c.trim().is_empty() => {
            let mut k = Command::new("/bin/sh");
            k.arg("-c").arg(c);
            k
        }
        _ => {
            let mut k = Command::new(&shell);
            // a leading dash makes it a login shell, as cygterm starts one
            let name = shell.rsplit('/').next().unwrap_or("sh");
            k.arg0(format!("-{name}"));
            k
        }
    };
    cmd.env("TERM", if opts.term_type.is_empty() { "xterm" } else { &opts.term_type });
    cmd.env_remove("COLUMNS").env_remove("LINES");
    for (k, v) in &opts.env {
        cmd.env(k, v);
    }
    cmd.current_dir(dir.unwrap_or_else(crate::settings::home_dir));
    let dup = |fd: &OwnedFd| fd.try_clone().map(Stdio::from);
    let (i, o, e) = match (dup(&slave), dup(&slave), dup(&slave)) {
        (Ok(i), Ok(o), Ok(e)) => (i, o, e),
        _ => {
            ev.closed(Some("Cannot open a pseudo terminal".into()));
            return;
        }
    };
    cmd.stdin(i).stdout(o).stderr(e);
    unsafe {
        cmd.pre_exec(|| {
            // new session with the pty as controlling terminal
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            ev.closed(Some(format!(
                "Cannot start {}: {e}",
                command.as_deref().unwrap_or(&shell)
            )));
            return;
        }
    };
    // the command object holds copies of the slave side; while they are
    // open the master never sees the hang-up when the child exits
    drop(cmd);
    drop(slave);
    ev.connected(command.clone().unwrap_or(shell));

    let master_fd = master.as_raw_fd();
    let mut rd = match master.try_clone() {
        Ok(fd) => std::fs::File::from(fd),
        Err(e) => {
            ev.closed(Some(e.to_string()));
            return;
        }
    };
    let ev_r = ev.clone();
    let reader = std::thread::Builder::new().name("tt-pty-read".into()).spawn(move || {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match rd.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => ev_r.data(buf[..n].to_vec()),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                // EIO: the child closed its side
                Err(_) => break,
            }
        }
        ev_r.closed(None);
    });

    let wr = std::fs::File::from(master);
    let shared = ev.shared.clone();
    super::plain_writer(&wr, out, &shared, |c| {
        if let Ctl::Resize {
            cols,
            rows,
            width_px,
            height_px,
        } = c
        {
            set_winsize(master_fd, cols, rows, width_px, height_px);
        }
        true
    });
    // closing: hang up the session so the shell and its jobs go away
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGHUP);
    }
    drop(wr);
    let _ = child.wait();
    if let Ok(h) = reader {
        let _ = h.join();
    }
    ev.closed(None);
}
