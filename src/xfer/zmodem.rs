//! ZMODEM (zmodem.c): batch send and receive with CRC-16 and CRC-32,
//! crash recovery through ZRPOS and streaming with a send window.

use super::*;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::UNIX_EPOCH;

const ZPAD: u8 = b'*';
const ZDLE: u8 = 0x18;
const ZBIN: u8 = b'A';
const ZHEX: u8 = b'B';
const ZBIN32: u8 = b'C';

const ZRQINIT: u8 = 0;
const ZRINIT: u8 = 1;
const ZSINIT: u8 = 2;
const ZACK: u8 = 3;
const ZFILE: u8 = 4;
const ZSKIP: u8 = 5;
const ZNAK: u8 = 6;
const ZABORT: u8 = 7;
const ZFIN: u8 = 8;
const ZRPOS: u8 = 9;
const ZDATA: u8 = 10;
const ZEOF: u8 = 11;
const ZFERR: u8 = 12;
const ZCRC: u8 = 13;
const ZCHALLENGE: u8 = 14;
const ZCOMPL: u8 = 15;
const ZCAN: u8 = 16;
const ZFREECNT: u8 = 17;
const ZCOMMAND: u8 = 18;

const ZCRCE: u8 = b'h';
const ZCRCG: u8 = b'i';
const ZCRCQ: u8 = b'j';
const ZCRCW: u8 = b'k';
const ZRUB0: u8 = b'l';
const ZRUB1: u8 = b'm';

const CANFDX: u8 = 0x01;
const CANOVIO: u8 = 0x02;
const CANFC32: u8 = 0x20;
const ESCCTL: u8 = 0x40;

/// `ZmodemTimeouts=serial,tcp,initial,final` in seconds (0 = wait forever).
#[derive(Clone, Copy, Debug)]
pub struct ZTimeouts {
    pub serial: i64,
    pub tcp: i64,
    pub init: i64,
    pub fin: i64,
}

impl ZTimeouts {
    pub fn from_settings(ts: &crate::settings::Settings) -> Self {
        let v = ts.ints("ZmodemTimeouts");
        let g = |i: usize, d: i64| v.get(i).copied().filter(|x| *x >= 0).unwrap_or(d);
        Self {
            serial: g(0, 10),
            tcp: g(1, 0),
            init: g(2, 10),
            fin: g(3, 3),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ZOptions {
    pub data_len: usize,
    pub win_size: usize,
    pub esc_ctl: bool,
    pub binary: bool,
    pub rcv_command: String,
    pub timeouts: ZTimeouts,
}

impl ZOptions {
    pub fn from_settings(ts: &crate::settings::Settings) -> Self {
        Self {
            data_len: ts.int("ZmodemDataLen").clamp(32, 8192) as usize,
            win_size: ts.int("ZmodemWinSize").clamp(0, 1 << 24) as usize,
            esc_ctl: ts.on("ZmodemEscCtl"),
            binary: ts.on("XmodemBin"),
            rcv_command: ts.str("ZmodemRcvCommand").to_owned(),
            timeouts: ZTimeouts::from_settings(ts),
        }
    }
}

fn escape_into(out: &mut Vec<u8>, b: u8, esc_ctl: bool, last: &mut u8) {
    let needs = match b {
        ZDLE | 0x10 | 0x11 | 0x13 | 0x90 | 0x91 | 0x93 => true,
        0x0D | 0x8D => *last & 0x7F == b'@',
        _ => esc_ctl && (b & 0x60) == 0,
    };
    if needs {
        out.push(ZDLE);
        out.push(b ^ 0x40);
    } else if esc_ctl && b == 0x7F {
        out.push(ZDLE);
        out.push(ZRUB0);
    } else if esc_ctl && b == 0xFF {
        out.push(ZDLE);
        out.push(ZRUB1);
    } else {
        out.push(b);
    }
    *last = b;
}

fn hex_header(kind: u8, p: [u8; 4]) -> Vec<u8> {
    let mut raw = vec![kind];
    raw.extend_from_slice(&p);
    let crc = crc16(&raw);
    raw.push((crc >> 8) as u8);
    raw.push(crc as u8);
    let mut out = vec![ZPAD, ZPAD, ZDLE, ZHEX];
    for b in raw {
        out.extend_from_slice(format!("{b:02x}").as_bytes());
    }
    out.push(0x0D);
    out.push(0x8A);
    if kind != ZFIN && kind != ZACK {
        out.push(XON);
    }
    out
}

fn bin_header(kind: u8, p: [u8; 4], crc32_mode: bool, esc_ctl: bool) -> Vec<u8> {
    let mut raw = vec![kind];
    raw.extend_from_slice(&p);
    let mut out = vec![ZPAD, ZDLE, if crc32_mode { ZBIN32 } else { ZBIN }];
    let mut last = 0;
    if crc32_mode {
        let crc = crc32(&raw);
        raw.extend_from_slice(&crc.to_le_bytes());
    } else {
        let crc = crc16(&raw);
        raw.push((crc >> 8) as u8);
        raw.push(crc as u8);
    }
    for b in raw {
        escape_into(&mut out, b, esc_ctl, &mut last);
    }
    out
}

fn data_subpacket(data: &[u8], end: u8, crc32_mode: bool, esc_ctl: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 8 + 12);
    let mut last = 0;
    for &b in data {
        escape_into(&mut out, b, esc_ctl, &mut last);
    }
    out.push(ZDLE);
    out.push(end);
    let mut tail = Vec::new();
    if crc32_mode {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c = update_crc32(b, c);
        }
        c = !update_crc32(end, c);
        tail.extend_from_slice(&c.to_le_bytes());
    } else {
        let mut c = 0u16;
        for &b in data {
            c = update_crc16(b, c);
        }
        c = update_crc16(end, c);
        tail.push((c >> 8) as u8);
        tail.push(c as u8);
    }
    for b in tail {
        escape_into(&mut out, b, esc_ctl, &mut last);
    }
    if end == ZCRCW {
        out.push(XON);
    }
    out
}

fn pos(n: u64) -> [u8; 4] {
    (n as u32).to_le_bytes()
}

fn pos_of(p: [u8; 4]) -> u64 {
    u32::from_le_bytes(p) as u64
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scan {
    /// Looking for ZPAD ZDLE.
    Idle,
    Pad,
    /// ZDLE seen, the header format byte follows.
    Format,
    Hex,
    Bin,
    Data,
}

/// What the byte level parser hands to the protocol.
enum Frame {
    Header(u8, [u8; 4]),
    /// Data subpacket with its frame end (ZCRCE...); `false` = CRC error.
    Data(Vec<u8>, u8, bool),
    BadHeader,
    Cancelled,
}

struct Parser {
    scan: Scan,
    buf: Vec<u8>,
    esc: bool,
    crc32_mode: bool,
    end: Option<u8>,
    tail: usize,
    can_count: u32,
    /// Bytes that are not part of the protocol (terminal output).
    stray: Vec<u8>,
    max_data: usize,
    /// Line end characters that follow a hex header are not data.
    skip_eol: u8,
}

impl Parser {
    fn new() -> Self {
        Self {
            scan: Scan::Idle,
            buf: Vec::new(),
            esc: false,
            crc32_mode: false,
            end: None,
            tail: 0,
            can_count: 0,
            stray: Vec::new(),
            max_data: 64 * 1024,
            skip_eol: 0,
        }
    }

    fn expect_data(&mut self) {
        self.scan = Scan::Data;
        self.buf.clear();
        self.esc = false;
        self.end = None;
    }

    /// Feed one byte; returns a frame when one is complete.
    fn feed(&mut self, b: u8) -> Option<Frame> {
        if b == CAN {
            self.can_count += 1;
            if self.can_count >= 5 {
                self.can_count = 0;
                return Some(Frame::Cancelled);
            }
        } else {
            self.can_count = 0;
        }
        match self.scan {
            Scan::Idle => {
                if b == ZPAD {
                    self.scan = Scan::Pad;
                    self.skip_eol = 0;
                } else if self.skip_eol > 0 && matches!(b, 0x0D | 0x0A | 0x8D | 0x8A | XON) {
                    self.skip_eol -= 1;
                } else if b != XON && b != XOFF {
                    self.skip_eol = 0;
                    self.stray.push(b);
                }
                None
            }
            Scan::Pad => {
                match b {
                    ZPAD => {}
                    ZDLE => self.scan = Scan::Format,
                    _ => self.scan = Scan::Idle,
                }
                None
            }
            Scan::Format => {
                self.buf.clear();
                self.esc = false;
                match b {
                    ZHEX => self.scan = Scan::Hex,
                    ZBIN => {
                        self.scan = Scan::Bin;
                        self.crc32_mode = false;
                    }
                    ZBIN32 => {
                        self.scan = Scan::Bin;
                        self.crc32_mode = true;
                    }
                    _ => self.scan = Scan::Idle,
                }
                None
            }
            Scan::Hex => {
                let b = b & 0x7F;
                if !b.is_ascii_hexdigit() {
                    self.scan = Scan::Idle;
                    return Some(Frame::BadHeader);
                }
                self.buf.push(b);
                if self.buf.len() < 14 {
                    return None;
                }
                self.scan = Scan::Idle;
                self.skip_eol = 3;
                let text = String::from_utf8_lossy(&self.buf).into_owned();
                let raw: Vec<u8> = (0..7)
                    .filter_map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok())
                    .collect();
                if raw.len() != 7 || crc16(&raw[..5]) != ((raw[5] as u16) << 8 | raw[6] as u16) {
                    return Some(Frame::BadHeader);
                }
                // hex headers always announce CRC-16 data
                self.crc32_mode = false;
                Some(Frame::Header(raw[0], [raw[1], raw[2], raw[3], raw[4]]))
            }
            Scan::Bin => {
                let Some(v) = self.unescape(b) else { return None };
                let v = match v {
                    Ok(v) => v,
                    Err(_) => {
                        self.scan = Scan::Idle;
                        return Some(Frame::BadHeader);
                    }
                };
                self.buf.push(v);
                let need = if self.crc32_mode { 9 } else { 7 };
                if self.buf.len() < need {
                    return None;
                }
                self.scan = Scan::Idle;
                let ok = if self.crc32_mode {
                    crc32(&self.buf[..5]) == u32::from_le_bytes([self.buf[5], self.buf[6], self.buf[7], self.buf[8]])
                } else {
                    crc16(&self.buf[..5]) == ((self.buf[5] as u16) << 8 | self.buf[6] as u16)
                };
                if !ok {
                    return Some(Frame::BadHeader);
                }
                Some(Frame::Header(self.buf[0], [self.buf[1], self.buf[2], self.buf[3], self.buf[4]]))
            }
            Scan::Data => {
                if let Some(end) = self.end {
                    // collecting the CRC that follows the frame end
                    let Some(v) = self.unescape(b) else { return None };
                    let Ok(v) = v else {
                        self.scan = Scan::Idle;
                        return Some(Frame::Data(Vec::new(), end, false));
                    };
                    self.buf.push(v);
                    self.tail -= 1;
                    if self.tail > 0 {
                        return None;
                    }
                    let clen = if self.crc32_mode { 4 } else { 2 };
                    let n = self.buf.len() - clen;
                    let data = self.buf[..n].to_vec();
                    let ok = if self.crc32_mode {
                        let mut c = 0xFFFF_FFFFu32;
                        for &x in &data {
                            c = update_crc32(x, c);
                        }
                        c = !update_crc32(end, c);
                        c.to_le_bytes() == self.buf[n..]
                    } else {
                        let mut c = 0u16;
                        for &x in &data {
                            c = update_crc16(x, c);
                        }
                        c = update_crc16(end, c);
                        [(c >> 8) as u8, c as u8] == self.buf[n..]
                    };
                    self.buf.clear();
                    self.end = None;
                    // ZCRCG and ZCRCQ are followed by more data
                    if ok && (end == ZCRCG || end == ZCRCQ) {
                        self.scan = Scan::Data;
                    } else {
                        self.scan = Scan::Idle;
                    }
                    return Some(Frame::Data(data, end, ok));
                }
                if self.esc {
                    self.esc = false;
                    match b {
                        ZCRCE | ZCRCG | ZCRCQ | ZCRCW => {
                            self.end = Some(b);
                            self.tail = if self.crc32_mode { 4 } else { 2 };
                        }
                        ZRUB0 => self.buf.push(0x7F),
                        ZRUB1 => self.buf.push(0xFF),
                        _ if b & 0x60 == 0x40 => self.buf.push(b ^ 0x40),
                        _ => {
                            self.scan = Scan::Idle;
                            return Some(Frame::Data(Vec::new(), ZCRCE, false));
                        }
                    }
                } else if b == ZDLE {
                    self.esc = true;
                } else if b == XON || b == XOFF || b == 0x91 || b == 0x93 {
                    // flow control characters are never data
                } else {
                    self.buf.push(b);
                }
                if self.buf.len() > self.max_data {
                    self.scan = Scan::Idle;
                    self.buf.clear();
                    return Some(Frame::Data(Vec::new(), ZCRCE, false));
                }
                None
            }
        }
    }

    /// ZDLE unescaping for headers and CRC bytes.
    fn unescape(&mut self, b: u8) -> Option<Result<u8, ()>> {
        if self.esc {
            self.esc = false;
            return Some(match b {
                ZRUB0 => Ok(0x7F),
                ZRUB1 => Ok(0xFF),
                _ if b & 0x60 == 0x40 => Ok(b ^ 0x40),
                _ => Err(()),
            });
        }
        match b {
            ZDLE => {
                self.esc = true;
                None
            }
            XON | XOFF | 0x91 | 0x93 => None,
            _ => Some(Ok(b)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    // receive
    RInit,
    RFileInfo,
    RWaitData,
    RData,
    RFin,
    // send
    SInit,
    SSInit,
    SFileSent,
    SData,
    SEof,
    SFin,
    SOver,
}

pub struct Zmodem {
    sending: bool,
    opt: ZOptions,
    log: ProtoLog,
    p: Parser,
    state: State,
    result: Option<(bool, String)>,
    deadline: Instant,
    retries: u32,
    tcp: bool,
    last_header: Vec<u8>,

    // receive
    dir: RecvDir,
    file: Option<File>,
    path: PathBuf,
    name: String,
    size: u64,
    mtime: u64,
    written: u64,
    pub received: Vec<PathBuf>,
    oo: u8,
    auto: bool,
    pending_sinit: bool,

    // send
    files: VecDeque<PathBuf>,
    send_pos: u64,
    acked: u64,
    rx_crc32: bool,
    rx_esc_ctl: bool,
    rx_buf_len: usize,
    in_frame: bool,
    blocks: u64,
    leftover: Vec<u8>,
}

impl Zmodem {
    fn new(sending: bool, opt: ZOptions, dir: RecvDir, files: Vec<PathBuf>, log: ProtoLog) -> Self {
        Self {
            sending,
            opt,
            log,
            p: Parser::new(),
            state: if sending { State::SInit } else { State::RInit },
            result: None,
            deadline: never(),
            retries: 0,
            tcp: false,
            last_header: Vec::new(),
            dir,
            file: None,
            path: PathBuf::new(),
            name: String::new(),
            size: 0,
            mtime: 0,
            written: 0,
            received: Vec::new(),
            oo: 0,
            auto: false,
            pending_sinit: false,
            files: files.into(),
            send_pos: 0,
            acked: 0,
            rx_crc32: false,
            rx_esc_ctl: false,
            rx_buf_len: 0,
            in_frame: false,
            blocks: 0,
            leftover: Vec::new(),
        }
    }

    pub fn receiver(dir: RecvDir, opt: ZOptions, auto: bool, log: ProtoLog) -> Self {
        let mut z = Self::new(false, opt, dir, Vec::new(), log);
        z.auto = auto;
        z
    }

    /// `auto`: the receiver already announced itself (ZRINIT was seen), so
    /// no receive command and no ZRQINIT are needed.
    pub fn sender(files: Vec<PathBuf>, opt: ZOptions, auto: bool, log: ProtoLog) -> Self {
        let dir = RecvDir {
            dir: PathBuf::new(),
            auto_rename: false,
        };
        let mut z = Self::new(true, opt, dir, files, log);
        z.auto = auto;
        z
    }

    fn write(&mut self, io: &mut XferOut, data: &[u8]) {
        self.log.sent(data);
        io.write(data);
    }

    fn timeout_secs(&self) -> i64 {
        match self.state {
            State::RInit | State::SInit => self.opt.timeouts.init,
            State::RFin | State::SFin | State::SOver => self.opt.timeouts.fin,
            _ if self.tcp => self.opt.timeouts.tcp,
            _ => self.opt.timeouts.serial,
        }
    }

    fn arm(&mut self) {
        let t = self.timeout_secs();
        self.deadline = if t <= 0 { never() } else { Instant::now() + secs(t) };
    }

    fn send_hex(&mut self, io: &mut XferOut, kind: u8, p: [u8; 4]) {
        let h = hex_header(kind, p);
        self.last_header = h.clone();
        self.write(io, &h);
        self.arm();
    }

    fn send_bin(&mut self, io: &mut XferOut, kind: u8, p: [u8; 4]) {
        let h = bin_header(kind, p, self.rx_crc32, self.rx_esc_ctl || self.opt.esc_ctl);
        self.write(io, &h);
        self.arm();
    }

    fn finish(&mut self, ok: bool, msg: &str) {
        if self.result.is_none() {
            if let Some(mut f) = self.file.take() {
                let _ = f.flush();
            }
            self.result = Some((ok, msg.to_owned()));
            self.deadline = never();
            self.leftover = std::mem::take(&mut self.p.stray);
        }
    }

    fn abort(&mut self, io: &mut XferOut, msg: &str) {
        let mut seq = vec![CAN; 8];
        seq.extend_from_slice(&[BS; 8]);
        self.write(io, &seq);
        self.finish(false, msg);
    }

    // ------------------------------------------------------------ receive

    fn send_rinit(&mut self, io: &mut XferOut) {
        let mut flags = CANFDX | CANOVIO | CANFC32;
        if self.opt.esc_ctl {
            flags |= ESCCTL;
        }
        self.send_hex(io, ZRINIT, [0, 0, 0, flags]);
    }

    fn close_received(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
            drop(f);
            if self.mtime > 0 {
                if let Ok(f) = File::options().write(true).open(&self.path) {
                    let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(self.mtime));
                }
            }
            self.received.push(self.path.clone());
        }
    }

    fn recv_header(&mut self, kind: u8, p: [u8; 4], io: &mut XferOut) {
        self.retries = 0;
        match kind {
            ZRQINIT => {
                self.state = State::RInit;
                self.send_rinit(io);
            }
            ZSINIT => {
                // attention string follows; it is of no use over a pty or socket
                self.p.expect_data();
                self.state = State::RInit;
                self.pending_sinit = true;
            }
            ZFILE => {
                // a repeated ZFILE restarts the file that was just opened
                self.file = None;
                self.state = State::RFileInfo;
                self.p.expect_data();
                self.arm();
            }
            ZDATA => {
                if self.file.is_none() {
                    self.send_rinit(io);
                    return;
                }
                if pos_of(p) != self.written {
                    self.state = State::RWaitData;
                    self.send_hex(io, ZRPOS, pos(self.written));
                    return;
                }
                self.state = State::RData;
                self.p.expect_data();
                self.arm();
            }
            ZEOF => {
                if self.file.is_some() && pos_of(p) == self.written {
                    self.close_received();
                    self.state = State::RInit;
                    self.send_rinit(io);
                } else if self.file.is_some() {
                    // data went missing: ask for it again
                    self.send_hex(io, ZRPOS, pos(self.written));
                }
            }
            ZFIN => {
                self.close_received();
                self.send_hex(io, ZFIN, [0; 4]);
                self.state = State::RFin;
                self.oo = 0;
                self.arm();
            }
            ZNAK => {
                let h = self.last_header.clone();
                self.write(io, &h);
                self.arm();
            }
            ZFREECNT => self.send_hex(io, ZACK, [0xFF, 0xFF, 0xFF, 0x7F]),
            ZCOMMAND => {
                // remote command execution is refused
                self.p.expect_data();
                self.send_hex(io, ZCOMPL, [0; 4]);
            }
            ZABORT | ZFERR | ZCAN => self.finish(false, "ZMODEM: aborted by the sender."),
            ZCHALLENGE => self.send_hex(io, ZACK, p),
            _ => {}
        }
    }

    fn recv_data(&mut self, data: Vec<u8>, end: u8, ok: bool, io: &mut XferOut) {
        if self.pending_sinit {
            self.pending_sinit = false;
            self.send_hex(io, ZACK, [0; 4]);
            return;
        }
        match self.state {
            State::RFileInfo => {
                if !ok {
                    self.send_hex(io, ZNAK, [0; 4]);
                    return;
                }
                let name_end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
                self.name = String::from_utf8_lossy(&data[..name_end]).into_owned();
                let rest = data.get(name_end + 1..).unwrap_or(&[]);
                let rest_end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
                let info = String::from_utf8_lossy(&rest[..rest_end]).into_owned();
                let mut f = info.split_whitespace();
                self.size = f.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                self.mtime = f.next().and_then(|s| u64::from_str_radix(s, 8).ok()).unwrap_or(0);
                self.path = self.dir.path_for(&self.name);
                match File::create(&self.path) {
                    Ok(file) => self.file = Some(file),
                    Err(e) => {
                        self.send_hex(io, ZFERR, [0; 4]);
                        self.abort(io, &format!("Cannot open file\n{}\n{e}", self.path.display()));
                        return;
                    }
                }
                self.written = 0;
                self.blocks = 0;
                self.state = State::RWaitData;
                self.send_hex(io, ZRPOS, pos(0));
            }
            State::RData => {
                if !ok {
                    self.state = State::RWaitData;
                    self.send_hex(io, ZRPOS, pos(self.written));
                    return;
                }
                if let Some(f) = &mut self.file {
                    if f.write_all(&data).is_err() {
                        self.send_hex(io, ZFERR, [0; 4]);
                        self.abort(io, "ZMODEM: cannot write the file.");
                        return;
                    }
                }
                self.written += data.len() as u64;
                self.blocks += 1;
                self.arm();
                match end {
                    ZCRCQ => {
                        let h = hex_header(ZACK, pos(self.written));
                        self.write(io, &h);
                    }
                    ZCRCW => {
                        self.state = State::RWaitData;
                        self.send_hex(io, ZACK, pos(self.written));
                    }
                    ZCRCE => self.state = State::RWaitData,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    // --------------------------------------------------------------- send

    fn send_file_header(&mut self, io: &mut XferOut) {
        let Some(path) = self.files.pop_front() else {
            self.send_hex(io, ZFIN, [0; 4]);
            self.state = State::SFin;
            return;
        };
        let f = match File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                self.abort(io, &format!("Cannot open file\n{}\n{e}", path.display()));
                return;
            }
        };
        let meta = f.metadata().ok();
        self.size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = super::ymodem::mtime_of(&path);
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o644) | 0o100000;
        self.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.file = Some(f);
        self.path = path;
        self.send_pos = 0;
        self.acked = 0;
        self.blocks = 0;
        let mut info = self.name.as_bytes().to_vec();
        info.push(0);
        info.extend_from_slice(
            format!("{} {:o} {:o} 0 {} {}", self.size, mtime, mode, self.files.len() + 1, self.size).as_bytes(),
        );
        info.push(0);
        // ZF0: binary transfer or text with new-line conversion
        let conv = if self.opt.binary { 1 } else { 2 };
        let esc = self.rx_esc_ctl || self.opt.esc_ctl;
        let mut out = bin_header(ZFILE, [0, 0, 0, conv], self.rx_crc32, esc);
        out.extend_from_slice(&data_subpacket(&info, ZCRCW, self.rx_crc32, esc));
        self.last_header = out.clone();
        self.write(io, &out);
        self.state = State::SFileSent;
        self.arm();
    }

    fn start_data(&mut self, at: u64, io: &mut XferOut) {
        if let Some(f) = &mut self.file {
            if f.seek(SeekFrom::Start(at)).is_err() {
                self.abort(io, "ZMODEM: cannot read the file.");
                return;
            }
        }
        self.send_pos = at;
        self.acked = at;
        self.state = State::SData;
        self.in_frame = false;
        self.pump(io);
    }

    /// Send data while the line can take it.
    fn pump(&mut self, io: &mut XferOut) {
        if self.state != State::SData || self.result.is_some() {
            return;
        }
        let esc = self.rx_esc_ctl || self.opt.esc_ctl;
        let mut budget = 48;
        let mut buf = vec![0u8; self.opt.data_len];
        while budget > 0 && io.pending() < 512 * 1024 {
            budget -= 1;
            // the window: wait for acknowledgements when too far ahead
            if self.opt.win_size > 0 && self.in_frame && self.send_pos - self.acked >= self.opt.win_size as u64 {
                break;
            }
            let mut n = 0;
            if let Some(f) = &mut self.file {
                while n < buf.len() {
                    match f.read(&mut buf[n..]) {
                        Ok(0) => break,
                        Ok(k) => n += k,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            }
            let mut out = Vec::new();
            if !self.in_frame {
                out = bin_header(ZDATA, pos(self.send_pos), self.rx_crc32, esc);
                self.in_frame = true;
            }
            self.send_pos += n as u64;
            self.blocks += 1;
            let at_end = n < buf.len();
            // a receiver with a buffer wants a pause at its boundary
            let boundary = self.rx_buf_len > 0 && (self.send_pos - self.acked) as usize + buf.len() > self.rx_buf_len;
            let window_check = self.opt.win_size > 0
                && (self.send_pos / (self.opt.win_size as u64 / 4).max(buf.len() as u64))
                    != ((self.send_pos - n as u64) / (self.opt.win_size as u64 / 4).max(buf.len() as u64));
            let end = if at_end {
                ZCRCE
            } else if boundary {
                ZCRCW
            } else if window_check {
                ZCRCQ
            } else {
                ZCRCG
            };
            out.extend_from_slice(&data_subpacket(&buf[..n], end, self.rx_crc32, esc));
            self.write(io, &out);
            if at_end {
                self.in_frame = false;
                self.state = State::SEof;
                self.send_hex_eof(io);
                return;
            }
            if end == ZCRCW {
                self.in_frame = false;
                self.arm();
                return;
            }
        }
        self.arm();
    }

    fn send_hex_eof(&mut self, io: &mut XferOut) {
        let esc = self.rx_esc_ctl || self.opt.esc_ctl;
        let h = bin_header(ZEOF, pos(self.send_pos), self.rx_crc32, esc);
        self.last_header = h.clone();
        self.write(io, &h);
        self.arm();
    }

    fn send_header(&mut self, kind: u8, p: [u8; 4], io: &mut XferOut) {
        self.retries = 0;
        match kind {
            ZRINIT => {
                self.rx_crc32 = p[3] & CANFC32 != 0;
                self.rx_esc_ctl = p[3] & ESCCTL != 0;
                self.rx_buf_len = p[0] as usize | (p[1] as usize) << 8;
                match self.state {
                    State::SInit | State::SSInit | State::SEof | State::SFileSent => {
                        if self.state == State::SFileSent {
                            // the receiver did not get ZFILE: say it again
                            let h = self.last_header.clone();
                            self.write(io, &h);
                            self.arm();
                        } else {
                            self.file = None;
                            self.send_file_header(io);
                        }
                    }
                    State::SFin => self.send_hex(io, ZFIN, [0; 4]),
                    _ => {}
                }
            }
            ZRPOS => {
                if self.file.is_some() {
                    self.start_data(pos_of(p), io);
                }
            }
            ZACK => {
                self.acked = pos_of(p).max(self.acked);
                if self.state == State::SData {
                    self.pump(io);
                }
            }
            ZSKIP => {
                self.file = None;
                self.send_file_header(io);
            }
            ZNAK => {
                let h = self.last_header.clone();
                self.write(io, &h);
                self.arm();
            }
            ZCRC => {
                // file CRC requested: answer with the CRC-32 of the file
                let mut c = 0xFFFF_FFFFu32;
                if let Ok(mut f) = File::open(&self.path) {
                    let mut b = vec![0u8; 65536];
                    while let Ok(n) = f.read(&mut b) {
                        if n == 0 {
                            break;
                        }
                        for &x in &b[..n] {
                            c = update_crc32(x, c);
                        }
                    }
                }
                self.send_hex(io, ZCRC, (!c).to_le_bytes());
            }
            ZFIN => {
                if self.state == State::SFin {
                    self.write(io, b"OO");
                    self.finish(true, "");
                }
            }
            ZCHALLENGE => self.send_hex(io, ZACK, p),
            ZABORT | ZFERR | ZCAN => self.finish(false, "ZMODEM: aborted by the receiver."),
            _ => {}
        }
    }

    fn timed_out(&mut self, io: &mut XferOut) {
        self.retries += 1;
        match self.state {
            State::RFin => {
                // "OO" is optional
                self.finish(true, "");
                return;
            }
            State::SFin if self.retries > 2 => {
                self.finish(true, "");
                return;
            }
            _ => {}
        }
        if self.retries > 10 {
            self.abort(io, "ZMODEM: timeout.");
            return;
        }
        if self.sending {
            match self.state {
                State::SInit => self.send_hex(io, ZRQINIT, [0; 4]),
                State::SData => self.pump(io),
                _ => {
                    let h = self.last_header.clone();
                    self.write(io, &h);
                    self.arm();
                }
            }
        } else {
            match self.state {
                State::RInit => self.send_rinit(io),
                _ => self.send_hex(io, ZRPOS, pos(self.written)),
            }
        }
    }
}

impl Protocol for Zmodem {
    fn start(&mut self, io: &mut XferOut) {
        self.tcp = io.is_tcp();
        if self.sending {
            if self.files.is_empty() {
                self.finish(false, "ZMODEM: no file to send.");
                return;
            }
            if self.auto {
                // the receiver is waiting with ZRINIT out: ask it to repeat
                self.send_hex(io, ZRQINIT, [0; 4]);
                return;
            }
            if !self.opt.rcv_command.is_empty() {
                let cmd = format!("{}\r", self.opt.rcv_command);
                self.write(io, cmd.as_bytes());
            }
            self.send_hex(io, ZRQINIT, [0; 4]);
        } else {
            self.send_rinit(io);
        }
    }

    fn on_data(&mut self, data: &[u8], io: &mut XferOut) {
        if self.result.is_some() {
            return;
        }
        self.log.received(data);
        for (i, &b) in data.iter().enumerate() {
            if self.state == State::RFin {
                // the sender's "over and out"
                if self.oo == 0 && matches!(b, 0x0D | 0x0A | 0x8D | 0x8A | XON) {
                    continue;
                }
                if b == b'O' {
                    self.oo += 1;
                    if self.oo >= 2 {
                        self.finish(true, "");
                        self.leftover.extend_from_slice(&data[i + 1..]);
                        return;
                    }
                    continue;
                }
            }
            let Some(frame) = self.p.feed(b) else { continue };
            match frame {
                Frame::Header(kind, p) => {
                    if self.sending {
                        self.send_header(kind, p, io);
                    } else {
                        self.recv_header(kind, p, io);
                    }
                }
                Frame::Data(d, end, ok) => {
                    if !self.sending {
                        self.recv_data(d, end, ok, io);
                    }
                }
                Frame::BadHeader => {
                    if !self.sending && matches!(self.state, State::RData | State::RWaitData) {
                        self.send_hex(io, ZRPOS, pos(self.written));
                    } else {
                        let h = hex_header(ZNAK, [0; 4]);
                        self.write(io, &h);
                    }
                }
                Frame::Cancelled => {
                    self.finish(false, "ZMODEM: cancelled by the other side.");
                }
            }
            if self.result.is_some() {
                self.leftover.extend_from_slice(&data[i + 1..]);
                return;
            }
        }
        if self.sending && self.state == State::SData {
            self.pump(io);
        }
    }

    fn on_tick(&mut self, io: &mut XferOut) {
        if self.result.is_some() {
            return;
        }
        if self.sending && self.state == State::SData {
            self.pump(io);
        }
        if Instant::now() >= self.deadline {
            self.timed_out(io);
        }
    }

    fn cancel(&mut self, io: &mut XferOut) {
        if self.result.is_none() {
            self.abort(io, "");
        }
    }

    fn finished(&self) -> Option<(bool, String)> {
        self.result.clone()
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "ZMODEM",
            sending: self.sending,
            file_name: self.name.clone(),
            bytes: if self.sending { self.send_pos } else { self.written },
            total: self.size,
            packet: self.blocks,
            mode: if self.rx_crc32 || self.p.crc32_mode { "ZMODEM (CRC-32)".into() } else { "ZMODEM".into() },
        }
    }

    fn next_deadline(&self) -> Instant {
        if self.sending && self.state == State::SData {
            Instant::now() + Duration::from_millis(10)
        } else {
            self.deadline
        }
    }

    fn leftover(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.leftover)
    }

    fn on_close(&mut self) {
        let done = match self.state {
            State::RFin | State::SFin | State::SOver => true,
            // the sender left after the last ZEOF without saying ZFIN
            State::RInit => !self.received.is_empty() && self.file.is_none(),
            _ => false,
        };
        if done {
            self.finish(true, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn opt() -> ZOptions {
        ZOptions {
            data_len: 1024,
            win_size: 32767,
            esc_ctl: false,
            binary: true,
            rcv_command: String::new(),
            timeouts: ZTimeouts {
                serial: 1,
                tcp: 1,
                init: 1,
                fin: 1,
            },
        }
    }

    fn batch(o: ZOptions, sizes: &[usize], corrupt: impl FnMut(u8, &mut Vec<u8>)) -> Vec<(Vec<u8>, Vec<u8>)> {
        let dir = temp_dir(&format!("z{}{}{}", sizes.len(), o.data_len, o.esc_ctl as u8 + sizes[0] as u8));
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let mut files = Vec::new();
        let mut datas = Vec::new();
        for (i, len) in sizes.iter().enumerate() {
            let p = dir.join(format!("z{i}.dat"));
            let mut d = sample(*len + i);
            // every byte value, including the ones that need escaping
            for (k, b) in d.iter_mut().enumerate().take(600) {
                *b = k as u8;
            }
            std::fs::write(&p, &d).unwrap();
            files.push(p);
            datas.push(d);
        }
        let mut s = Zmodem::sender(files, o.clone(), false, ProtoLog::none());
        let mut r = Zmodem::receiver(
            RecvDir {
                dir: out.clone(),
                auto_rename: false,
            },
            o,
            false,
            ProtoLog::none(),
        );
        let (rs, rr) = run_pair(&mut s, &mut r, corrupt);
        assert!(rs.0 && rr.0, "{rs:?} {rr:?}");
        assert_eq!(r.received.len(), sizes.len());
        let res = datas
            .into_iter()
            .enumerate()
            .map(|(i, d)| (d, std::fs::read(out.join(format!("z{i}.dat"))).unwrap()))
            .collect();
        let _ = std::fs::remove_dir_all(dir);
        res
    }

    #[test]
    fn headers_roundtrip() {
        for (kind, p) in [(ZRINIT, [0, 0, 0, 0x23]), (ZRPOS, [0x18, 0x11, 0x13, 0xFF]), (ZFIN, [0; 4])] {
            for raw in [hex_header(kind, p), bin_header(kind, p, false, false), bin_header(kind, p, true, true)] {
                let mut parser = Parser::new();
                let mut got = None;
                for b in raw {
                    if let Some(Frame::Header(k, pp)) = parser.feed(b) {
                        got = Some((k, pp));
                    }
                }
                assert_eq!(got, Some((kind, p)));
            }
        }
    }

    #[test]
    fn batch_of_files() {
        for (want, got) in batch(opt(), &[0, 1, 700, 1024, 100_000], |_, _| {}) {
            assert_eq!(want.len(), got.len());
            assert!(want == got);
        }
    }

    #[test]
    fn escape_all_controls_and_small_packets() {
        let mut o = opt();
        o.esc_ctl = true;
        o.data_len = 64;
        o.win_size = 512;
        for (want, got) in batch(o, &[5000], |_, _| {}) {
            assert!(want == got);
        }
    }

    #[test]
    fn recovers_from_line_noise() {
        let mut n = 0;
        for (want, got) in batch(opt(), &[150_000], |dir, d| {
            if dir == 0 && d.len() > 2000 {
                n += 1;
                if n == 2 || n == 4 {
                    let k = d.len() / 2;
                    d[k] ^= 0x21;
                }
            }
        }) {
            assert_eq!(want.len(), got.len());
            assert!(want == got);
        }
        assert!(n >= 4);
    }

    #[test]
    fn text_after_the_transfer_is_kept() {
        let dir = temp_dir("zleft");
        let mut r = Zmodem::receiver(
            RecvDir {
                dir: dir.clone(),
                auto_rename: false,
            },
            opt(),
            false,
            ProtoLog::none(),
        );
        let mut out = Vec::new();
        r.start(&mut XferOut::to_sink(&mut out));
        let mut input = hex_header(ZFIN, [0; 4]);
        input.extend_from_slice(b"OO$ prompt");
        r.on_data(&input, &mut XferOut::to_sink(&mut out));
        assert_eq!(r.finished().map(|x| x.0), Some(true));
        assert_eq!(r.leftover(), b"$ prompt");
        let _ = std::fs::remove_dir_all(dir);
    }
}
