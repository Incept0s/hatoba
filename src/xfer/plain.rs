//! File > Send file and File > Receive file: the file contents go over
//! the line as they are, without any protocol (sendmem.cpp, filesys.cpp).

use super::*;
use std::fs::File;
use std::io::{Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelayType {
    NoDelay,
    PerChar,
    PerLine,
    PerSendSize,
}

impl DelayType {
    pub const ALL: [(DelayType, &'static str); 4] = [
        (DelayType::NoDelay, "NoDelay"),
        (DelayType::PerChar, "PerChar"),
        (DelayType::PerLine, "PerLine"),
        (DelayType::PerSendSize, "PerSendSize"),
    ];

    pub fn from_ini(s: &str) -> Self {
        Self::ALL
            .iter()
            .find(|x| x.1.eq_ignore_ascii_case(s.trim()))
            .map(|x| x.0)
            .unwrap_or(DelayType::NoDelay)
    }

    pub fn ini(self) -> &'static str {
        Self::ALL.iter().find(|x| x.0 == self).unwrap().1
    }
}

enum Source {
    /// Text prepared in memory (new-line and character set converted).
    Memory(Vec<u8>),
    File(File),
}

pub struct PlainSend {
    name: String,
    src: Source,
    pos: usize,
    total: u64,
    sent: u64,
    delay: DelayType,
    tick: Duration,
    send_size: usize,
    next: Instant,
    paused: bool,
    result: Option<(bool, String)>,
    /// Bytes read from the file and not sent yet.
    buf: Vec<u8>,
    eof: bool,
}

impl PlainSend {
    pub fn from_file(path: &Path, delay: DelayType, tick_ms: u64, send_size: usize) -> std::io::Result<Self> {
        let f = File::open(path)?;
        let total = f.metadata()?.len();
        Ok(Self::new(path, Source::File(f), total, delay, tick_ms, send_size))
    }

    pub fn from_bytes(path: &Path, data: Vec<u8>, delay: DelayType, tick_ms: u64, send_size: usize) -> Self {
        let total = data.len() as u64;
        Self::new(path, Source::Memory(data), total, delay, tick_ms, send_size)
    }

    fn new(path: &Path, src: Source, total: u64, delay: DelayType, tick_ms: u64, send_size: usize) -> Self {
        Self {
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            src,
            pos: 0,
            total,
            sent: 0,
            delay: if tick_ms == 0 { DelayType::NoDelay } else { delay },
            tick: Duration::from_millis(tick_ms),
            send_size: send_size.clamp(1, 1 << 20),
            next: Instant::now(),
            paused: false,
            result: None,
            buf: Vec::new(),
            eof: false,
        }
    }

    fn fill(&mut self, want: usize) {
        while self.buf.len() < want && !self.eof {
            match &mut self.src {
                Source::Memory(d) => {
                    let end = (self.pos + want.max(4096)).min(d.len());
                    self.buf.extend_from_slice(&d[self.pos..end]);
                    self.pos = end;
                    self.eof = end >= d.len();
                }
                Source::File(f) => {
                    let mut tmp = vec![0u8; want.max(16 * 1024)];
                    match f.read(&mut tmp) {
                        Ok(0) | Err(_) => self.eof = true,
                        Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                    }
                }
            }
        }
    }

    fn pump(&mut self, io: &mut XferOut) {
        if self.paused || self.result.is_some() {
            return;
        }
        let now = Instant::now();
        let mut budget = 64;
        while budget > 0 && now >= self.next && io.pending() < 256 * 1024 {
            budget -= 1;
            let n = match self.delay {
                DelayType::NoDelay => 16 * 1024,
                DelayType::PerChar => 1,
                DelayType::PerSendSize => self.send_size,
                DelayType::PerLine => {
                    self.fill(4096);
                    match self.buf.iter().position(|b| *b == b'\r' || *b == b'\n') {
                        Some(p) => {
                            // CR LF travels together
                            if self.buf[p] == b'\r' && self.buf.get(p + 1) == Some(&b'\n') {
                                p + 2
                            } else {
                                p + 1
                            }
                        }
                        None => self.buf.len().max(1),
                    }
                }
            };
            self.fill(n);
            if self.buf.is_empty() {
                self.result = Some((true, String::new()));
                return;
            }
            let n = n.min(self.buf.len());
            let chunk: Vec<u8> = self.buf.drain(..n).collect();
            io.write(&chunk);
            self.sent += n as u64;
            if self.delay != DelayType::NoDelay {
                self.next = Instant::now() + self.tick;
                break;
            }
        }
    }
}

impl Protocol for PlainSend {
    fn start(&mut self, io: &mut XferOut) {
        self.pump(io);
    }

    fn on_data(&mut self, _data: &[u8], io: &mut XferOut) {
        self.pump(io);
    }

    fn on_tick(&mut self, io: &mut XferOut) {
        self.pump(io);
    }

    fn cancel(&mut self, _io: &mut XferOut) {
        if self.result.is_none() {
            self.result = Some((false, String::new()));
        }
    }

    fn finished(&self) -> Option<(bool, String)> {
        self.result.clone()
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "Send file",
            sending: true,
            file_name: self.name.clone(),
            bytes: self.sent,
            total: self.total,
            packet: 0,
            mode: if self.paused { "paused".into() } else { String::new() },
        }
    }

    fn next_deadline(&self) -> Instant {
        if self.paused {
            never()
        } else {
            self.next.max(Instant::now() + Duration::from_millis(5))
        }
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Data from the host is shown while a file is being sent.
    fn passes_input(&self) -> bool {
        true
    }
}

/// Receive file: everything that arrives is written to the file until the
/// line has been quiet for `auto_stop` seconds or the user stops it.
pub struct PlainRecv {
    name: String,
    file: Option<File>,
    binary: bool,
    received: u64,
    auto_stop: Option<Duration>,
    last_data: Instant,
    got_any: bool,
    result: Option<(bool, String)>,
}

impl PlainRecv {
    pub fn new(path: &Path, binary: bool, auto_stop_secs: u64) -> std::io::Result<Self> {
        let f = File::create(path)?;
        Ok(Self {
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            file: Some(f),
            binary,
            received: 0,
            auto_stop: (auto_stop_secs > 0).then(|| Duration::from_secs(auto_stop_secs)),
            last_data: Instant::now(),
            got_any: false,
            result: None,
        })
    }

    fn stop(&mut self, ok: bool) {
        if self.result.is_none() {
            if let Some(mut f) = self.file.take() {
                let _ = f.flush();
            }
            self.result = Some((ok, String::new()));
        }
    }
}

impl Protocol for PlainRecv {
    fn start(&mut self, _io: &mut XferOut) {
        self.last_data = Instant::now();
    }

    fn on_data(&mut self, data: &[u8], _io: &mut XferOut) {
        if self.result.is_some() || data.is_empty() {
            return;
        }
        self.got_any = true;
        self.last_data = Instant::now();
        if let Some(f) = &mut self.file {
            let r = if self.binary {
                f.write_all(data)
            } else {
                // text: line ends become the local convention
                let mut out = Vec::with_capacity(data.len());
                for &b in data {
                    if b != b'\r' {
                        out.push(b);
                    }
                }
                f.write_all(&out)
            };
            if let Err(e) = r {
                self.file = None;
                self.result = Some((false, format!("Cannot write the file: {e}")));
                return;
            }
        }
        self.received += data.len() as u64;
    }

    fn on_tick(&mut self, _io: &mut XferOut) {
        if let Some(t) = self.auto_stop {
            if self.got_any && self.last_data.elapsed() >= t {
                self.stop(true);
            }
        }
    }

    fn cancel(&mut self, _io: &mut XferOut) {
        // stopping is how a receive normally ends
        self.stop(true);
    }

    fn finished(&self) -> Option<(bool, String)> {
        self.result.clone()
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "Receive file",
            sending: false,
            file_name: self.name.clone(),
            bytes: self.received,
            total: 0,
            packet: 0,
            mode: String::new(),
        }
    }

    fn next_deadline(&self) -> Instant {
        match self.auto_stop {
            Some(t) if self.got_any => self.last_data + t,
            _ => never(),
        }
    }

    fn on_close(&mut self) {
        self.stop(true);
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn send_with_and_without_delay() {
        let dir = temp_dir("plain");
        let data = sample(50_000);
        std::fs::write(dir.join("f"), &data).unwrap();
        let mut s = PlainSend::from_file(&dir.join("f"), DelayType::NoDelay, 0, 4096).unwrap();
        let mut out = Vec::new();
        s.start(&mut XferOut::to_sink(&mut out));
        while s.finished().is_none() {
            s.on_tick(&mut XferOut::to_sink(&mut out));
        }
        assert!(out == data);
        // per line: one line per tick
        let text = b"one\r\ntwo\rthree".to_vec();
        let mut s = PlainSend::from_bytes(&dir.join("t"), text.clone(), DelayType::PerLine, 5, 4096);
        let mut out = Vec::new();
        s.start(&mut XferOut::to_sink(&mut out));
        assert_eq!(out, b"one\r\n");
        s.on_tick(&mut XferOut::to_sink(&mut out));
        assert_eq!(out, b"one\r\n", "delay not yet over");
        s.set_paused(true);
        std::thread::sleep(Duration::from_millis(8));
        s.on_tick(&mut XferOut::to_sink(&mut out));
        assert_eq!(out, b"one\r\n", "paused");
        s.set_paused(false);
        while s.finished().is_none() {
            s.on_tick(&mut XferOut::to_sink(&mut out));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(out, text);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn receive_stops_when_quiet() {
        let dir = temp_dir("plainr");
        let mut r = PlainRecv::new(&dir.join("got"), false, 1).unwrap();
        r.auto_stop = Some(Duration::from_millis(30));
        let mut out = Vec::new();
        r.start(&mut XferOut::to_sink(&mut out));
        r.on_tick(&mut XferOut::to_sink(&mut out));
        assert!(r.finished().is_none(), "waits for the first data");
        r.on_data(b"a\r\nb\r\n", &mut XferOut::to_sink(&mut out));
        std::thread::sleep(Duration::from_millis(40));
        r.on_tick(&mut XferOut::to_sink(&mut out));
        assert_eq!(r.finished(), Some((true, String::new())));
        assert_eq!(std::fs::read(dir.join("got")).unwrap(), b"a\nb\n");
        let _ = std::fs::remove_dir_all(dir);
    }
}
