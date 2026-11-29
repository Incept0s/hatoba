//! Logging of the session to a file (filesys_log.cpp): text or binary,
//! append, per-line timestamps, pause, comments and size based rotation.

use crate::settings::Settings;
use crate::util;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogCode {
    Utf8,
    Utf16Le,
    Utf16Be,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimestampType {
    Local,
    Utc,
    LoggingElapsed,
    ConnectionElapsed,
}

impl TimestampType {
    pub const ALL: [(TimestampType, &'static str); 4] = [
        (TimestampType::Local, "Local"),
        (TimestampType::Utc, "UTC"),
        (TimestampType::LoggingElapsed, "LoggingElapsed"),
        (TimestampType::ConnectionElapsed, "ConnectionElapsed"),
    ];

    pub fn from_ini(s: &str) -> Self {
        Self::ALL
            .iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(s.trim()))
            .map(|x| x.0)
            .unwrap_or(TimestampType::Local)
    }

    pub fn ini(self) -> &'static str {
        Self::ALL.iter().find(|x| x.0 == self).unwrap().1
    }
}

#[derive(Clone, Debug)]
pub struct LogOptions {
    pub binary: bool,
    pub append: bool,
    pub plain_text: bool,
    pub timestamp: bool,
    pub timestamp_format: String,
    pub timestamp_type: TimestampType,
    pub code: LogCode,
    pub bom: bool,
    /// 0 = no rotation, otherwise the size in bytes that triggers it
    pub rotate_size: u64,
    /// Number of generations to keep; 0 = unlimited
    pub rotate_step: u32,
    pub lock_exclusive: bool,
    pub deferred: bool,
}

impl LogOptions {
    pub fn from_settings(ts: &Settings) -> Self {
        let unit = match ts.int("LogRotateSizeType") {
            1 => 1024,
            2 => 1024 * 1024,
            _ => 1,
        };
        let size = ts.int("LogRotateSize").max(0) as u64 * unit;
        Self {
            binary: ts.on("LogBinary"),
            append: ts.on("LogAppend"),
            plain_text: ts.on("LogTypePlainText"),
            timestamp: ts.on("LogTimestamp"),
            timestamp_format: ts.str("LogTimestampFormat").to_owned(),
            timestamp_type: TimestampType::from_ini(ts.str("LogTimestampType")),
            code: LogCode::Utf8,
            bom: false,
            rotate_size: if ts.int("LogRotate") == 1 { size } else { 0 },
            rotate_step: ts.int("LogRotateStep").max(0) as u32,
            lock_exclusive: ts.on("LogLockExclusive"),
            deferred: ts.on("DeferredLogWriteMode"),
        }
    }
}

pub struct Logger {
    file: Option<BufWriter<File>>,
    pub path: PathBuf,
    pub opts: LogOptions,
    pub paused: bool,
    /// Bytes written since the file was opened or rotated.
    pub byte_count: u64,
    /// Bytes written over the whole logging session.
    pub total_bytes: u64,
    line_start: bool,
    pending_cr: bool,
    started: Instant,
    pub connected_at: Option<Instant>,
    last_flush: Instant,
    pub error: Option<String>,
}

/// Expand `&h`, `&p`, `&u` and strftime patterns of a log file name.
pub fn expand_name(pattern: &str, host: &str, port: &str) -> String {
    let mut s = String::new();
    let mut it = pattern.chars().peekable();
    while let Some(c) = it.next() {
        if c == '&' {
            match it.peek() {
                Some('h') => {
                    it.next();
                    s.push_str(&util::sanitize_filename(host, '_'));
                }
                Some('p') => {
                    it.next();
                    s.push_str(&util::sanitize_filename(port, '_'));
                }
                Some('u') => {
                    it.next();
                    s.push_str(&util::username());
                }
                _ => s.push(c),
            }
        } else {
            s.push(c);
        }
    }
    let t = util::strftime(&s, false);
    let (dir, name) = match t.rfind(['/', '\\']) {
        Some(i) => (&t[..=i], &t[i + 1..]),
        None => ("", t.as_str()),
    };
    format!("{}{}", dir.replace('\\', "/"), util::sanitize_filename(name, '_'))
}

/// Full path of the default log file for the current session.
pub fn default_path(ts: &Settings, host: &str, port: &str) -> PathBuf {
    let name = expand_name(ts.str("LogDefaultName"), host, port);
    let p = crate::settings::expand_path(&name);
    if p.is_absolute() {
        p
    } else {
        ts.log_default_dir().join(p)
    }
}

impl Logger {
    pub fn open(path: &Path, opts: LogOptions, connected_at: Option<Instant>) -> Result<Logger, String> {
        let mut l = Logger {
            file: None,
            path: path.to_path_buf(),
            opts,
            paused: false,
            byte_count: 0,
            total_bytes: 0,
            line_start: true,
            pending_cr: false,
            started: Instant::now(),
            connected_at,
            last_flush: Instant::now(),
            error: None,
        };
        l.open_file(true)?;
        Ok(l)
    }

    fn open_file(&mut self, first: bool) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let append = self.opts.append && first;
        let mut oo = OpenOptions::new();
        oo.create(true);
        if append {
            oo.append(true);
        } else {
            oo.write(true).truncate(true);
        }
        let f = oo
            .open(&self.path)
            .map_err(|e| format!("Cannot write log file.\n{}\n{e}", self.path.display()))?;
        if self.opts.lock_exclusive {
            use std::os::fd::AsRawFd;
            // advisory: a second Tera Term logging to the same file is refused
            let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if r != 0 {
                return Err(format!(
                    "Cannot write log file.\n{}\nThe file is in use by another program.",
                    self.path.display()
                ));
            }
        }
        let existing = f.metadata().map(|m| m.len()).unwrap_or(0);
        self.byte_count = if append { existing } else { 0 };
        let mut w = BufWriter::with_capacity(64 * 1024, f);
        if !self.opts.binary && self.opts.bom && existing == 0 {
            let bom: &[u8] = match self.opts.code {
                LogCode::Utf8 => b"\xef\xbb\xbf",
                LogCode::Utf16Le => b"\xff\xfe",
                LogCode::Utf16Be => b"\xfe\xff",
            };
            let _ = w.write_all(bom);
            self.byte_count += bom.len() as u64;
        }
        self.file = Some(w);
        Ok(())
    }

    pub fn binary(&self) -> bool {
        self.opts.binary
    }

    fn raw(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Some(f) = &mut self.file {
            if let Err(e) = f.write_all(bytes) {
                self.error = Some(e.to_string());
            }
            self.byte_count += bytes.len() as u64;
            self.total_bytes += bytes.len() as u64;
        }
        if !self.opts.deferred {
            self.flush();
        }
        if self.opts.rotate_size > 0 && self.byte_count > self.opts.rotate_size {
            self.rotate();
        }
    }

    fn encode(&self, s: &str) -> Vec<u8> {
        match self.opts.code {
            LogCode::Utf8 => s.as_bytes().to_vec(),
            LogCode::Utf16Le => s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect(),
            LogCode::Utf16Be => s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect(),
        }
    }

    fn timestamp(&self) -> String {
        let t = match self.opts.timestamp_type {
            TimestampType::Local => util::strftime(&self.opts.timestamp_format, false),
            TimestampType::Utc => util::strftime(&self.opts.timestamp_format, true),
            TimestampType::LoggingElapsed => util::elapsed_str(self.started.elapsed().as_millis()),
            TimestampType::ConnectionElapsed => {
                util::elapsed_str(self.connected_at.unwrap_or(self.started).elapsed().as_millis())
            }
        };
        format!("[{t}] ")
    }

    /// Received bytes, for a binary log.
    pub fn write_bytes(&mut self, data: &[u8]) {
        if self.paused || !self.opts.binary {
            return;
        }
        self.raw(data);
    }

    /// Decoded characters, for a text log.
    pub fn write_text(&mut self, text: &str) {
        if self.paused || self.opts.binary {
            return;
        }
        let mut out = String::with_capacity(text.len() + 16);
        for c in text.chars() {
            match c {
                '\n' | '\x0b' | '\x0c' => {
                    if self.line_start && self.opts.timestamp {
                        out.push_str(&self.timestamp());
                    }
                    self.pending_cr = false;
                    out.push('\n');
                    self.line_start = true;
                }
                '\r' => {
                    // written when it turns out not to be part of a line end
                    if self.pending_cr && !self.opts.plain_text {
                        out.push('\r');
                    }
                    self.pending_cr = true;
                }
                _ => {
                    if (c as u32) < 0x20 && c != '\t' && self.opts.plain_text {
                        continue;
                    }
                    if self.pending_cr {
                        self.pending_cr = false;
                        if !self.opts.plain_text {
                            out.push('\r');
                        }
                    }
                    if self.line_start {
                        self.line_start = false;
                        if self.opts.timestamp {
                            out.push_str(&self.timestamp());
                        }
                    }
                    out.push(c);
                }
            }
        }
        let bytes = self.encode(&out);
        self.raw(&bytes);
    }

    /// "Comment to Log": a line of its own.
    pub fn comment(&mut self, text: &str) {
        if self.opts.binary {
            self.raw(text.as_bytes());
            self.raw(b"\n");
            return;
        }
        let mut s = String::new();
        if !self.line_start {
            s.push('\n');
        }
        s.push_str(text);
        s.push('\n');
        self.line_start = true;
        let b = self.encode(&s);
        self.raw(&b);
        self.flush();
    }

    /// The current screen contents ("Include screen buffer").
    pub fn write_screen(&mut self, text: &str) {
        let b = if self.opts.binary { text.as_bytes().to_vec() } else { self.encode(text) };
        self.raw(&b);
    }

    pub fn flush(&mut self) {
        if let Some(f) = &mut self.file {
            if let Err(e) = f.flush() {
                self.error = Some(e.to_string());
            }
        }
        self.last_flush = Instant::now();
    }

    pub fn tick(&mut self) {
        if self.last_flush.elapsed() > Duration::from_millis(250) {
            self.flush();
        }
    }

    /// `file` -> `file.1` -> `file.2` ... and a fresh `file` (LogRotate()).
    pub fn rotate(&mut self) {
        self.flush();
        self.file = None;
        let name = |k: u32| -> PathBuf {
            if k == 0 {
                self.path.clone()
            } else {
                PathBuf::from(format!("{}.{k}", self.path.display()))
            }
        };
        let max = if self.opts.rotate_step > 0 { self.opts.rotate_step } else { 10_000 };
        let mut i = 1;
        while i <= max && name(i).exists() {
            i += 1;
        }
        if i > max {
            i = max;
        }
        for k in (0..i).rev() {
            let _ = std::fs::remove_file(name(k + 1));
            let _ = std::fs::rename(name(k), name(k + 1));
        }
        self.byte_count = 0;
        if let Err(e) = self.open_file(false) {
            self.error = Some(e);
        }
    }

    pub fn set_rotate(&mut self, size: u64, step: u32) {
        self.opts.rotate_size = size;
        self.opts.rotate_step = step;
    }
}

impl Drop for Logger {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> LogOptions {
        LogOptions {
            binary: false,
            append: false,
            plain_text: true,
            timestamp: false,
            timestamp_format: "%H".into(),
            timestamp_type: TimestampType::Local,
            code: LogCode::Utf8,
            bom: false,
            rotate_size: 0,
            rotate_step: 0,
            lock_exclusive: false,
            deferred: true,
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tt-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name)
    }

    #[test]
    fn plain_text_strips_controls() {
        let p = tmp("plain.log");
        let mut l = Logger::open(&p, opts(), None).unwrap();
        l.write_text("abc\x07\x08d\r\nprogress 1\rprogress 2\r\n\tx");
        l.comment("note");
        drop(l);
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "abcd\nprogress 1progress 2\n\tx\nnote\n"
        );
    }

    #[test]
    fn timestamps_and_append() {
        let p = tmp("ts.log");
        let mut o = opts();
        o.timestamp = true;
        o.timestamp_type = TimestampType::LoggingElapsed;
        let mut l = Logger::open(&p, o.clone(), None).unwrap();
        l.write_text("a\r\nb\r\n");
        drop(l);
        let t = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("[0 00:00:00.") && lines[0].ends_with("] a"));
        o.append = true;
        o.timestamp = false;
        let mut l = Logger::open(&p, o, None).unwrap();
        l.write_text("c\n");
        drop(l);
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 3);
    }

    #[test]
    fn rotation_keeps_generations() {
        let p = tmp("rot.log");
        let mut o = opts();
        o.rotate_size = 10;
        o.rotate_step = 2;
        let mut l = Logger::open(&p, o, None).unwrap();
        for i in 0..4 {
            l.write_text(&format!("line number {i}\n"));
        }
        drop(l);
        assert!(p.exists());
        assert!(PathBuf::from(format!("{}.1", p.display())).exists());
        assert!(PathBuf::from(format!("{}.2", p.display())).exists());
        assert!(!PathBuf::from(format!("{}.3", p.display())).exists());
        assert_eq!(
            std::fs::read_to_string(format!("{}.1", p.display())).unwrap(),
            "line number 3\n"
        );
    }

    #[test]
    fn binary_and_utf16() {
        let p = tmp("bin.log");
        let mut o = opts();
        o.binary = true;
        let mut l = Logger::open(&p, o, None).unwrap();
        l.write_text("ignored");
        l.write_bytes(&[0, 1, 2, 0x1b]);
        drop(l);
        assert_eq!(std::fs::read(&p).unwrap(), [0, 1, 2, 0x1b]);
        let p = tmp("u16.log");
        let mut o = opts();
        o.code = LogCode::Utf16Le;
        o.bom = true;
        let mut l = Logger::open(&p, o, None).unwrap();
        l.write_text("é\n");
        drop(l);
        assert_eq!(std::fs::read(&p).unwrap(), [0xff, 0xfe, 0xe9, 0, b'\n', 0]);
    }

    #[test]
    fn name_expansion() {
        let n = expand_name("&h_&p_%Y.log", "my:host", "22");
        assert!(n.starts_with("my_host_22_2") && n.ends_with(".log"));
    }
}
