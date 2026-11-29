//! File transfer protocols (ttpfile): XMODEM, YMODEM, ZMODEM, Kermit,
//! B-Plus and Quick-VAN, plus plain "Send file" / "Receive file".
//!
//! A protocol is a state machine fed with received bytes and timer ticks;
//! it writes through [`XferOut`].  That keeps the protocols independent of
//! the kind of connection and lets tests run them against each other.

pub mod bplus;
pub mod kermit;
pub mod plain;
pub mod quickvan;
pub mod start;
pub mod xmodem;
pub mod ymodem;
pub mod zmodem;

use crate::session::XferOut;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const SOH: u8 = 0x01;
pub const STX: u8 = 0x02;
pub const ETX: u8 = 0x03;
pub const EOT: u8 = 0x04;
pub const ENQ: u8 = 0x05;
pub const ACK: u8 = 0x06;
pub const BS: u8 = 0x08;
pub const LF: u8 = 0x0A;
pub const CR: u8 = 0x0D;
pub const DLE: u8 = 0x10;
pub const XON: u8 = 0x11;
pub const XOFF: u8 = 0x13;
pub const NAK: u8 = 0x15;
pub const CAN: u8 = 0x18;
pub const SUB: u8 = 0x1A;

#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// Protocol name for the dialog title.
    pub protocol: &'static str,
    pub sending: bool,
    pub file_name: String,
    /// Bytes transferred of the current file.
    pub bytes: u64,
    /// Size of the current file, 0 when unknown.
    pub total: u64,
    /// Packet or block number.
    pub packet: u64,
    /// What the protocol is doing ("CRC", "Checksum", "1K", ...).
    pub mode: String,
}

pub trait Protocol: Send {
    fn start(&mut self, io: &mut XferOut);
    fn on_data(&mut self, data: &[u8], io: &mut XferOut);
    /// Called regularly; time-outs are handled here.
    fn on_tick(&mut self, io: &mut XferOut);
    fn cancel(&mut self, io: &mut XferOut);
    /// `Some((success, message))` once the transfer is over.
    fn finished(&self) -> Option<(bool, String)>;
    fn progress(&self) -> Progress;
    fn next_deadline(&self) -> Instant;
    /// Received bytes that came after the end of the transfer.
    fn leftover(&mut self) -> Vec<u8> {
        Vec::new()
    }
    /// The transfer is paused (plain send file).
    fn set_paused(&mut self, _paused: bool) {}
    /// Received data is still to be shown by the terminal (Send file).
    fn passes_input(&self) -> bool {
        false
    }
    /// The connection went away.  A protocol that had everything across
    /// and was only waiting for the closing courtesies reports success.
    fn on_close(&mut self) {}
}

pub struct Transfer {
    proto: Box<dyn Protocol>,
    pub started: Instant,
    /// Show no progress window (`FTHideDialog`, macro option).
    pub hidden: bool,
}

impl Transfer {
    pub fn new(proto: Box<dyn Protocol>) -> Self {
        Self {
            proto,
            started: Instant::now(),
            hidden: false,
        }
    }

    pub fn start(&mut self, io: &mut XferOut) {
        self.started = Instant::now();
        self.proto.start(io);
    }

    pub fn on_data(&mut self, data: &[u8], io: &mut XferOut) {
        self.proto.on_data(data, io);
    }

    pub fn on_tick(&mut self, io: &mut XferOut) {
        self.proto.on_tick(io);
    }

    pub fn cancel(&mut self, io: &mut XferOut) {
        self.proto.cancel(io);
    }

    pub fn finished(&self) -> Option<(bool, String)> {
        self.proto.finished()
    }

    pub fn progress(&self) -> Progress {
        self.proto.progress()
    }

    pub fn next_deadline(&self) -> Instant {
        self.proto.next_deadline()
    }

    pub fn leftover(mut self) -> Vec<u8> {
        self.proto.leftover()
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.proto.set_paused(paused);
    }

    pub fn on_close(&mut self) {
        self.proto.on_close();
    }

    pub fn passes_input(&self) -> bool {
        self.proto.passes_input()
    }
}

/// CRC-16/XMODEM (polynomial 0x1021), one byte.
#[inline]
pub fn update_crc16(b: u8, crc: u16) -> u16 {
    let mut c = crc ^ ((b as u16) << 8);
    for _ in 0..8 {
        c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
    }
    c
}

pub fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0, |c, &b| update_crc16(b, c))
}

/// CRC-16 as Kermit uses it (reflected 0x8408).
pub fn crc16_kermit(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        let mut c = (crc ^ b as u16) & 0xFF;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0x8408 } else { c >> 1 };
        }
        crc = (crc >> 8) ^ c;
    }
    crc
}

pub fn crc32_table() -> &'static [u32; 256] {
    static T: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    })
}

/// CRC-32 update without the final inversion (start with 0xFFFFFFFF).
#[inline]
pub fn update_crc32(b: u8, crc: u32) -> u32 {
    crc32_table()[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8)
}

pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(0xFFFF_FFFF, |c, &b| update_crc32(b, c))
}

/// Where received files go and how name clashes are handled.
#[derive(Clone, Debug)]
pub struct RecvDir {
    pub dir: PathBuf,
    pub auto_rename: bool,
}

impl RecvDir {
    pub fn from_settings(ts: &crate::settings::Settings) -> Self {
        Self {
            dir: ts.file_dir(),
            auto_rename: ts.on("AutoFileRename"),
        }
    }

    /// Path for a file name sent by the other side: no directory parts.
    pub fn path_for(&self, name: &str) -> PathBuf {
        let base = name.replace('\\', "/");
        let base = base.rsplit('/').next().unwrap_or("").trim();
        let base = if base.is_empty() || base == "." || base == ".." { "noname" } else { base };
        let p = self.dir.join(crate::util::sanitize_filename(base, '_'));
        if self.auto_rename {
            crate::util::unique_name(&p)
        } else {
            p
        }
    }
}

/// Protocol log (`XMODEM.LOG`, `ZMODEM.LOG`...): a hex dump of both
/// directions, written when the corresponding `*Log` option is on.
pub struct ProtoLog {
    file: Option<std::fs::File>,
    dir: u8,
    col: usize,
}

impl ProtoLog {
    pub fn open(enabled: bool, dir: &Path, name: &str) -> Self {
        let file = if enabled {
            let _ = std::fs::create_dir_all(dir);
            std::fs::File::create(dir.join(name)).ok()
        } else {
            None
        };
        Self { file, dir: 0, col: 0 }
    }

    pub fn none() -> Self {
        Self {
            file: None,
            dir: 0,
            col: 0,
        }
    }

    fn bytes(&mut self, dir: u8, data: &[u8]) {
        let Some(f) = &mut self.file else { return };
        for &b in data {
            if self.dir != dir || self.col >= 16 {
                let _ = write!(f, "\n{} ", if dir == 1 { ">>>" } else { "<<<" });
                self.dir = dir;
                self.col = 0;
            }
            let _ = write!(f, "{b:02X} ");
            self.col += 1;
        }
    }

    pub fn sent(&mut self, data: &[u8]) {
        self.bytes(1, data);
    }

    pub fn received(&mut self, data: &[u8]) {
        self.bytes(2, data);
    }

    pub fn note(&mut self, text: &str) {
        if let Some(f) = &mut self.file {
            let _ = write!(f, "\n*** {text}");
            self.dir = 0;
        }
    }
}

pub fn secs(n: i64) -> Duration {
    Duration::from_secs(n.clamp(0, 86_400) as u64)
}

/// A deadline far enough away to mean "none".
pub fn never() -> Instant {
    Instant::now() + Duration::from_secs(86_400 * 365)
}

/// The cancel sequence XMODEM-family protocols use.
pub const CANCEL_SEQ: [u8; 10] = [CAN, CAN, CAN, CAN, CAN, BS, BS, BS, BS, BS];

#[cfg(test)]
pub mod testing {
    //! Run a sender and a receiver against each other in memory.
    use super::*;

    /// Pump data between two protocols until both are finished.
    /// `corrupt` may alter the stream from `a` to `b` (direction 0) or
    /// back (direction 1) to exercise the error recovery.
    pub fn run_pair(
        a: &mut dyn Protocol,
        b: &mut dyn Protocol,
        mut corrupt: impl FnMut(u8, &mut Vec<u8>),
    ) -> ((bool, String), (bool, String)) {
        let (mut ab, mut ba) = (Vec::new(), Vec::new());
        b.start(&mut XferOut::to_sink(&mut ba));
        a.start(&mut XferOut::to_sink(&mut ab));
        let limit = Instant::now() + Duration::from_secs(30);
        let mut idle = 0;
        loop {
            let mut moved = false;
            if !ab.is_empty() {
                let mut d = std::mem::take(&mut ab);
                corrupt(0, &mut d);
                if b.finished().is_none() {
                    // deliver in odd sized pieces, as a real line would
                    for chunk in d.chunks(701) {
                        b.on_data(chunk, &mut XferOut::to_sink(&mut ba));
                    }
                }
                moved = true;
            }
            if !ba.is_empty() {
                let mut d = std::mem::take(&mut ba);
                corrupt(1, &mut d);
                if a.finished().is_none() {
                    for chunk in d.chunks(701) {
                        a.on_data(chunk, &mut XferOut::to_sink(&mut ab));
                    }
                }
                moved = true;
            }
            if let (Some(ra), Some(rb)) = (a.finished(), b.finished()) {
                return (ra, rb);
            }
            if !moved {
                idle += 1;
                a.on_tick(&mut XferOut::to_sink(&mut ab));
                b.on_tick(&mut XferOut::to_sink(&mut ba));
                if ab.is_empty() && ba.is_empty() {
                    std::thread::sleep(Duration::from_millis(if idle > 50 { 20 } else { 1 }));
                }
            } else {
                idle = 0;
            }
            if Instant::now() > limit {
                return (
                    a.finished().unwrap_or((false, "test timeout".into())),
                    b.finished().unwrap_or((false, "test timeout".into())),
                );
            }
        }
    }

    pub fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tt-xfer-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    pub fn sample(len: usize) -> Vec<u8> {
        let mut seed = 0x2545_F491u32;
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed >> 8) as u8
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        assert_eq!(crc16(b"123456789"), 0x31C3);
        assert_eq!(crc16_kermit(b"123456789"), 0x2189);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn received_names_stay_in_the_directory() {
        let d = RecvDir {
            dir: PathBuf::from("/tmp/x"),
            auto_rename: false,
        };
        assert_eq!(d.path_for("../../etc/passwd"), PathBuf::from("/tmp/x/passwd"));
        assert_eq!(d.path_for("C:\\dir\\a.txt"), PathBuf::from("/tmp/x/a.txt"));
        assert_eq!(d.path_for(".."), PathBuf::from("/tmp/x/noname"));
        assert_eq!(d.path_for(""), PathBuf::from("/tmp/x/noname"));
    }
}
