//! Kermit (kermit.c): send, receive, get and finish, with 8th-bit and
//! repeat prefixing, block check types 1 to 3, long packets and file
//! attribute packets.

use super::*;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};
use std::time::UNIX_EPOCH;

const MARK: u8 = 0x01;
const DATA_MAX: usize = 4000;
const CAP_LONGPKT: u8 = 2;
const CAP_ATTR: u8 = 8;
const MAX_RETRY: u32 = 10;

fn tochar(n: u32) -> u8 {
    (n as u8).wrapping_add(32)
}

fn unchar(c: u8) -> u32 {
    c.wrapping_sub(32) as u32
}

fn ctl(c: u8) -> u8 {
    c ^ 64
}

#[derive(Clone, Debug)]
pub enum KermitMode {
    Receive,
    /// Ask a Kermit server for a file.
    Get(String),
    Send(Vec<PathBuf>),
    /// Tell a Kermit server to end server mode.
    Finish,
}

#[derive(Clone, Debug)]
pub struct KermitOptions {
    pub long_packets: bool,
    pub file_attr: bool,
}

impl KermitOptions {
    pub fn from_settings(ts: &crate::settings::Settings) -> Self {
        Self {
            long_packets: ts.on("KmtLongPacket"),
            file_attr: ts.on("KmtFileAttr"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Params {
    maxl: usize,
    time: u32,
    npad: u32,
    padc: u8,
    eol: u8,
    qctl: u8,
    qbin: u8,
    chkt: u8,
    rept: u8,
    capas: u8,
    maxlx: usize,
}

impl Params {
    fn mine(o: &KermitOptions) -> Self {
        Self {
            maxl: 94,
            time: 10,
            npad: 0,
            padc: 0,
            eol: 0x0D,
            qctl: b'#',
            qbin: b'Y',
            chkt: 3,
            rept: b'~',
            capas: (if o.long_packets { CAP_LONGPKT } else { 0 }) | (if o.file_attr { CAP_ATTR } else { 0 }),
            maxlx: DATA_MAX,
        }
    }

    fn default_other() -> Self {
        Self {
            maxl: 80,
            time: 10,
            npad: 0,
            padc: 0,
            eol: 0x0D,
            qctl: b'#',
            qbin: b' ',
            chkt: 1,
            rept: b' ',
            capas: 0,
            maxlx: 0,
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut d = vec![
            tochar(self.maxl as u32),
            tochar(self.time),
            tochar(self.npad),
            ctl(self.padc),
            tochar(self.eol as u32),
            self.qctl,
            self.qbin,
            b'0' + self.chkt,
            self.rept,
        ];
        if self.capas != 0 {
            d.push(tochar(self.capas as u32));
            d.push(tochar(0)); // window size
            d.push(tochar((self.maxlx / 95) as u32));
            d.push(tochar((self.maxlx % 95) as u32));
        }
        d
    }

    fn parse(d: &[u8]) -> Self {
        let mut p = Self::default_other();
        let g = |i: usize| d.get(i).copied();
        if let Some(c) = g(0) {
            let n = unchar(c) as usize;
            if (10..=94).contains(&n) {
                p.maxl = n;
            }
        }
        if let Some(c) = g(1) {
            let n = unchar(c);
            if (1..=94).contains(&n) {
                p.time = n;
            }
        }
        if let Some(c) = g(2) {
            p.npad = unchar(c).min(94);
        }
        if let Some(c) = g(3) {
            p.padc = ctl(c);
        }
        if let Some(c) = g(4) {
            let e = unchar(c) as u8;
            if e > 0 && e < 32 {
                p.eol = e;
            }
        }
        if let Some(c) = g(5) {
            if is_prefix(c) {
                p.qctl = c;
            }
        }
        if let Some(c) = g(6) {
            p.qbin = c;
        }
        if let Some(c) = g(7) {
            if (b'1'..=b'3').contains(&c) {
                p.chkt = c - b'0';
            }
        }
        if let Some(c) = g(8) {
            p.rept = c;
        }
        // capability bytes: the low bit says another one follows
        let mut i = 9;
        let mut first = true;
        while let Some(c) = g(i) {
            let v = unchar(c) as u8;
            if first {
                p.capas = v;
                first = false;
            }
            i += 1;
            if v & 1 == 0 {
                break;
            }
        }
        if p.capas & CAP_LONGPKT != 0 {
            // window, then the long packet size
            if let (Some(a), Some(b)) = (g(i + 1), g(i + 2)) {
                p.maxlx = (unchar(a) * 95 + unchar(b)) as usize;
            }
            if p.maxlx == 0 {
                p.maxlx = 500;
            }
        }
        p
    }
}

fn is_prefix(c: u8) -> bool {
    (33..=62).contains(&c) || (96..=126).contains(&c)
}

fn block_check(kind: u8, bytes: &[u8]) -> Vec<u8> {
    match kind {
        2 => {
            let s: u32 = bytes.iter().map(|b| *b as u32).sum();
            vec![tochar((s >> 6) & 63), tochar(s & 63)]
        }
        3 => {
            let c = crc16_kermit(bytes) as u32;
            vec![tochar((c >> 12) & 15), tochar((c >> 6) & 63), tochar(c & 63)]
        }
        _ => {
            let s: u32 = bytes.iter().map(|b| *b as u32).sum();
            vec![tochar((s + ((s & 0xC0) >> 6)) & 63)]
        }
    }
}

fn make_packet(seq: u8, kind: u8, data: &[u8], chkt: u8, eol: u8, npad: u32, padc: u8) -> Vec<u8> {
    let mut out = vec![padc; npad as usize];
    let clen = chkt as usize;
    out.push(MARK);
    let start = out.len();
    if data.len() + 2 + clen <= 94 {
        out.push(tochar((data.len() + 2 + clen) as u32));
        out.push(tochar(seq as u32));
        out.push(kind);
    } else {
        // long packet: extended length and header checksum
        out.push(tochar(0));
        out.push(tochar(seq as u32));
        out.push(kind);
        let l = data.len() + clen;
        out.push(tochar((l / 95) as u32));
        out.push(tochar((l % 95) as u32));
        let s: u32 = out[start..].iter().map(|b| *b as u32).sum();
        out.push(tochar((s + ((s & 0xC0) >> 6)) & 63));
    }
    out.extend_from_slice(data);
    let check = block_check(chkt, &out[start..]);
    out.extend_from_slice(&check);
    out.push(eol);
    out
}

#[derive(Default)]
struct Reader {
    buf: Vec<u8>,
    active: bool,
}

struct Packet {
    seq: u8,
    kind: u8,
    data: Vec<u8>,
}

impl Reader {
    /// Feed one byte; `Some(Ok)` is a good packet, `Some(Err)` a damaged one.
    fn feed(&mut self, b: u8, chkt: u8) -> Option<Result<Packet, ()>> {
        if b == MARK {
            self.buf.clear();
            self.buf.push(b);
            self.active = true;
            return None;
        }
        if !self.active {
            return None;
        }
        self.buf.push(b);
        let n = self.buf.len();
        if n < 4 {
            return None;
        }
        let len = unchar(self.buf[1]) as usize;
        let clen = chkt as usize;
        let (hdr, total) = if len == 0 {
            if n < 7 {
                return None;
            }
            let lx = (unchar(self.buf[4]) * 95 + unchar(self.buf[5])) as usize;
            (7, 7 + lx)
        } else {
            (4, 2 + len)
        };
        if total > DATA_MAX + 64 || total < hdr + clen {
            self.active = false;
            return Some(Err(()));
        }
        if n < total {
            return None;
        }
        self.active = false;
        let body = &self.buf[1..total - clen];
        if len == 0 {
            let s: u32 = self.buf[1..6].iter().map(|b| *b as u32).sum();
            if tochar((s + ((s & 0xC0) >> 6)) & 63) != self.buf[6] {
                return Some(Err(()));
            }
        }
        if block_check(chkt, body) != self.buf[total - clen..total] {
            return Some(Err(()));
        }
        Some(Ok(Packet {
            seq: (unchar(self.buf[2]) & 63) as u8,
            kind: self.buf[3],
            data: self.buf[hdr..total - clen].to_vec(),
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    SendInit,
    SendFile,
    SendAttr,
    SendData,
    SendEof,
    SendEot,
    RecvInit,
    RecvFile,
    RecvData,
    GetInit,
    Finish,
}

pub struct Kermit {
    mode: KermitMode,
    state: State,
    my: Params,
    your: Params,
    /// Block check in effect.
    chkt: u8,
    quote8: bool,
    qbin: u8,
    repeat: bool,
    rept: u8,
    seq: u8,
    last: Vec<u8>,
    retries: u32,
    reader: Reader,
    log: ProtoLog,
    deadline: Instant,
    result: Option<(bool, String)>,

    files: VecDeque<PathBuf>,
    file: Option<File>,
    name: String,
    size: u64,
    mtime: u64,
    bytes: u64,
    packets: u64,
    dir: RecvDir,
    path: PathBuf,
    recv_mtime: Option<u64>,
    pub received: Vec<PathBuf>,
    /// Bytes read from the file and not yet sent.
    pending: VecDeque<u8>,
    eof: bool,
    sent_any: bool,
}

impl Kermit {
    pub fn new(mode: KermitMode, opts: KermitOptions, dir: RecvDir, log: ProtoLog) -> Self {
        let files: VecDeque<PathBuf> = match &mode {
            KermitMode::Send(f) => f.clone().into(),
            _ => VecDeque::new(),
        };
        let state = match &mode {
            KermitMode::Receive => State::RecvInit,
            KermitMode::Get(_) => State::GetInit,
            KermitMode::Send(_) => State::SendInit,
            KermitMode::Finish => State::Finish,
        };
        Self {
            mode,
            state,
            my: Params::mine(&opts),
            your: Params::default_other(),
            chkt: 1,
            quote8: false,
            qbin: b'&',
            repeat: false,
            rept: b'~',
            seq: 0,
            last: Vec::new(),
            retries: 0,
            reader: Reader::default(),
            log,
            deadline: never(),
            result: None,
            files,
            file: None,
            name: String::new(),
            size: 0,
            mtime: 0,
            bytes: 0,
            packets: 0,
            dir,
            path: PathBuf::new(),
            recv_mtime: None,
            received: Vec::new(),
            pending: VecDeque::new(),
            eof: false,
            sent_any: false,
        }
    }

    fn arm(&mut self) {
        self.deadline = Instant::now() + secs(self.your.time.max(self.my.time) as i64);
    }

    fn send(&mut self, io: &mut XferOut, seq: u8, kind: u8, data: &[u8], chkt: u8) {
        let p = make_packet(seq, kind, data, chkt, self.your.eol, self.your.npad, self.your.padc);
        self.log.sent(&p);
        io.write(&p);
        self.last = p;
        self.packets += 1;
        self.arm();
    }

    fn resend(&mut self, io: &mut XferOut) {
        self.retries += 1;
        if self.retries > MAX_RETRY {
            self.error(io, "Too many retries");
            return;
        }
        let p = self.last.clone();
        if p.is_empty() {
            self.arm();
            return;
        }
        self.log.sent(&p);
        io.write(&p);
        self.arm();
    }

    fn finish(&mut self, ok: bool, msg: &str) {
        if self.result.is_none() {
            if let Some(mut f) = self.file.take() {
                let _ = f.flush();
            }
            self.result = Some((ok, msg.to_owned()));
            self.deadline = never();
        }
    }

    /// Send an error packet and stop.
    fn error(&mut self, io: &mut XferOut, msg: &str) {
        let seq = self.seq;
        let chkt = self.chkt;
        self.send(io, seq, b'E', msg.as_bytes(), chkt);
        self.finish(false, &format!("Kermit: {msg}"));
    }

    fn ack(&mut self, io: &mut XferOut, seq: u8, data: &[u8], chkt: u8) {
        self.send(io, seq, b'Y', data, chkt);
    }

    /// Settle the options both sides offered.
    fn negotiate(&mut self, their: Params, i_initiate: bool) {
        self.your = their;
        // 8th bit prefixing: used when either side asks for a specific prefix
        let (mine, theirs) = (self.my.qbin, their.qbin);
        if is_prefix(theirs) {
            self.quote8 = true;
            self.qbin = theirs;
        } else if theirs == b'Y' && is_prefix(mine) {
            self.quote8 = true;
            self.qbin = mine;
        } else {
            self.quote8 = false;
        }
        self.repeat = is_prefix(their.rept) && their.rept == self.my.rept;
        self.rept = self.my.rept;
        // the block check both asked for, else type 1
        self.chkt = if their.chkt == self.my.chkt { their.chkt } else { 1 };
        let _ = i_initiate;
    }

    fn long_ok(&self) -> bool {
        self.my.capas & CAP_LONGPKT != 0 && self.your.capas & CAP_LONGPKT != 0 && self.your.maxlx > 94
    }

    fn data_room(&self) -> usize {
        let clen = self.chkt as usize;
        if self.long_ok() {
            self.your.maxlx.min(DATA_MAX).saturating_sub(clen + 6).max(32)
        } else {
            self.your.maxl.min(94).saturating_sub(2 + clen + 1).max(8)
        }
    }

    fn encode_byte(&self, b: u8, out: &mut Vec<u8>) {
        let mut c = b;
        if self.quote8 && c & 0x80 != 0 {
            out.push(self.qbin);
            c &= 0x7F;
        }
        let c7 = c & 0x7F;
        if c7 < 32 || c7 == 127 {
            out.push(self.my.qctl);
            out.push(ctl(c));
        } else if c7 == self.my.qctl || (self.quote8 && c7 == self.qbin) || (self.repeat && c7 == self.rept) {
            out.push(self.my.qctl);
            out.push(c);
        } else {
            out.push(c);
        }
    }

    /// Fill a data packet from the file.
    fn next_data(&mut self) -> Vec<u8> {
        let room = self.data_room();
        let mut out = Vec::with_capacity(room + 8);
        loop {
            if self.pending.len() < 256 && !self.eof {
                let mut buf = [0u8; 4096];
                match self.file.as_mut().map(|f| f.read(&mut buf)) {
                    Some(Ok(0)) | None | Some(Err(_)) => self.eof = true,
                    Some(Ok(n)) => self.pending.extend(&buf[..n]),
                }
            }
            let Some(&b) = self.pending.front() else { break };
            let mut run = 1;
            if self.repeat {
                while run < 94 && self.pending.get(run) == Some(&b) {
                    run += 1;
                }
            }
            let mut piece = Vec::with_capacity(6);
            if run >= 3 {
                piece.push(self.rept);
                piece.push(tochar(run as u32));
                self.encode_byte(b, &mut piece);
            } else {
                run = 1;
                self.encode_byte(b, &mut piece);
            }
            if out.len() + piece.len() > room {
                break;
            }
            out.extend_from_slice(&piece);
            self.pending.drain(..run);
            self.bytes += run as u64;
        }
        out
    }

    fn decode(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len());
        let mut i = 0;
        let qctl = self.your.qctl;
        while i < data.len() {
            let mut c = data[i];
            i += 1;
            let mut count = 1;
            if self.repeat && c == self.rept {
                if i >= data.len() {
                    break;
                }
                count = unchar(data[i]) as usize;
                i += 1;
                if i >= data.len() {
                    break;
                }
                c = data[i];
                i += 1;
            }
            let mut high = 0u8;
            if self.quote8 && c == self.qbin {
                if i >= data.len() {
                    break;
                }
                high = 0x80;
                c = data[i];
                i += 1;
            }
            if c == qctl {
                if i >= data.len() {
                    break;
                }
                c = data[i];
                i += 1;
                let c7 = c & 0x7F;
                if (63..=95).contains(&c7) {
                    c = ctl(c);
                }
            }
            let b = c | high;
            for _ in 0..count {
                out.push(b);
            }
        }
        out
    }

    // --------------------------------------------------------------- send

    fn open_next(&mut self, io: &mut XferOut) -> bool {
        let Some(path) = self.files.pop_front() else { return false };
        match File::open(&path) {
            Ok(f) => {
                let meta = f.metadata().ok();
                self.size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                self.mtime = super::ymodem::mtime_of(&path);
                self.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.file = Some(f);
                self.bytes = 0;
                self.pending.clear();
                self.eof = false;
                true
            }
            Err(e) => {
                self.error(io, &format!("Cannot open file {}: {e}", path.display()));
                false
            }
        }
    }

    fn send_file_header(&mut self, io: &mut XferOut) {
        let name = self.name.clone();
        let mut data = Vec::new();
        for b in name.bytes() {
            self.encode_byte(b, &mut data);
        }
        self.seq = (self.seq + 1) & 63;
        let (seq, chkt) = (self.seq, self.chkt);
        self.send(io, seq, b'F', &data, chkt);
        self.state = State::SendFile;
    }

    fn send_attributes(&mut self, io: &mut XferOut) {
        // '1' exact length in bytes, '#' creation date, '"' file type
        let size = self.size.to_string();
        let date = crate::util::strftime_at(
            "%Y%m%d %H:%M:%S",
            UNIX_EPOCH + Duration::from_secs(self.mtime),
            false,
        );
        let mut data = Vec::new();
        data.push(b'1');
        data.push(tochar(size.len() as u32));
        data.extend_from_slice(size.as_bytes());
        data.push(b'#');
        data.push(tochar(date.len() as u32));
        data.extend_from_slice(date.as_bytes());
        data.extend_from_slice(b"\"\"B8");
        self.seq = (self.seq + 1) & 63;
        let (seq, chkt) = (self.seq, self.chkt);
        self.send(io, seq, b'A', &data, chkt);
        self.state = State::SendAttr;
    }

    fn send_data_or_eof(&mut self, io: &mut XferOut) {
        let data = self.next_data();
        self.seq = (self.seq + 1) & 63;
        let (seq, chkt) = (self.seq, self.chkt);
        if data.is_empty() {
            self.file = None;
            self.send(io, seq, b'Z', &[], chkt);
            self.state = State::SendEof;
        } else {
            self.send(io, seq, b'D', &data, chkt);
            self.state = State::SendData;
        }
    }

    fn sender_packet(&mut self, p: Packet, io: &mut XferOut) {
        match p.kind {
            b'E' => {
                let msg = String::from_utf8_lossy(&p.data).into_owned();
                self.finish(false, &format!("Kermit: {msg}"));
                return;
            }
            b'N' => {
                // NAK for the next packet acknowledges this one
                if p.seq == (self.seq + 1) & 63 && self.state != State::SendInit {
                    // fall through as an ACK
                } else {
                    self.resend(io);
                    return;
                }
            }
            b'Y' if p.seq == self.seq => {}
            _ => return,
        }
        self.retries = 0;
        match self.state {
            State::SendInit => {
                let their = Params::parse(&p.data);
                self.negotiate(their, true);
                if self.open_next(io) {
                    self.send_file_header(io);
                }
            }
            State::SendFile => {
                self.sent_any = true;
                if self.my.capas & CAP_ATTR != 0 && self.your.capas & CAP_ATTR != 0 {
                    self.send_attributes(io);
                } else {
                    self.send_data_or_eof(io);
                }
            }
            State::SendAttr => {
                if p.data.first() == Some(&b'N') {
                    // the receiver refuses the file
                    self.file = None;
                    self.pending.clear();
                    self.eof = true;
                    self.seq = (self.seq + 1) & 63;
                    let (seq, chkt) = (self.seq, self.chkt);
                    self.send(io, seq, b'Z', b"D", chkt);
                    self.state = State::SendEof;
                } else {
                    self.send_data_or_eof(io);
                }
            }
            State::SendData => {
                // "X" or "Z" in the ACK asks to stop this file / the batch
                match p.data.first() {
                    Some(b'X') | Some(b'Z') => {
                        if p.data[0] == b'Z' {
                            self.files.clear();
                        }
                        self.file = None;
                        self.seq = (self.seq + 1) & 63;
                        let (seq, chkt) = (self.seq, self.chkt);
                        self.send(io, seq, b'Z', b"D", chkt);
                        self.state = State::SendEof;
                    }
                    _ => self.send_data_or_eof(io),
                }
            }
            State::SendEof => {
                if self.open_next(io) {
                    self.send_file_header(io);
                } else if self.result.is_none() {
                    self.seq = (self.seq + 1) & 63;
                    let (seq, chkt) = (self.seq, self.chkt);
                    self.send(io, seq, b'B', &[], chkt);
                    self.state = State::SendEot;
                }
            }
            State::SendEot => self.finish(true, ""),
            State::Finish => self.finish(true, ""),
            _ => {}
        }
    }

    // ------------------------------------------------------------ receive

    fn close_received(&mut self, keep: bool) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
            drop(f);
            if keep {
                if let Some(m) = self.recv_mtime.take() {
                    if let Ok(f) = File::options().write(true).open(&self.path) {
                        let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(m));
                    }
                }
                self.received.push(self.path.clone());
            } else {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    fn receiver_packet(&mut self, p: Packet, io: &mut XferOut) {
        if p.kind == b'E' {
            let msg = String::from_utf8_lossy(&p.data).into_owned();
            self.close_received(false);
            self.finish(false, &format!("Kermit: {msg}"));
            return;
        }
        // the packet before the expected one again: its ACK was lost
        if p.seq == (self.seq + 63) & 63 && self.state != State::RecvInit && self.state != State::GetInit {
            self.resend(io);
            return;
        }
        match (self.state, p.kind) {
            (State::RecvInit, b'S') | (State::GetInit, b'S') => {
                let their = Params::parse(&p.data);
                self.negotiate(their, false);
                let mut mine = self.my;
                mine.chkt = self.chkt;
                if self.quote8 {
                    mine.qbin = self.qbin;
                }
                if !self.repeat {
                    mine.rept = b' ';
                }
                mine.capas &= their.capas | CAP_LONGPKT;
                self.seq = p.seq;
                let reply = mine.encode();
                // the reply to S still uses block check 1
                self.ack(io, p.seq, &reply, 1);
                self.seq = (self.seq + 1) & 63;
                self.state = State::RecvFile;
                self.retries = 0;
            }
            (State::GetInit, b'N') => self.resend(io),
            (State::RecvFile, b'F') if p.seq == self.seq => {
                self.name = String::from_utf8_lossy(&self.decode(&p.data)).into_owned();
                self.path = self.dir.path_for(&self.name);
                match File::create(&self.path) {
                    Ok(f) => self.file = Some(f),
                    Err(e) => {
                        self.error(io, &format!("Cannot open file {}: {e}", self.path.display()));
                        return;
                    }
                }
                self.bytes = 0;
                self.size = 0;
                self.recv_mtime = None;
                let chkt = self.chkt;
                self.ack(io, p.seq, &[], chkt);
                self.seq = (self.seq + 1) & 63;
                self.state = State::RecvData;
                self.retries = 0;
            }
            (State::RecvFile, b'B') if p.seq == self.seq => {
                let chkt = self.chkt;
                self.ack(io, p.seq, &[], chkt);
                self.finish(true, "");
            }
            (State::RecvData, b'A') if p.seq == self.seq => {
                self.attributes(&p.data);
                let chkt = self.chkt;
                self.ack(io, p.seq, b"Y", chkt);
                self.seq = (self.seq + 1) & 63;
            }
            (State::RecvData, b'D') if p.seq == self.seq => {
                let data = self.decode(&p.data);
                if let Some(f) = &mut self.file {
                    if f.write_all(&data).is_err() {
                        self.error(io, "Cannot write the file");
                        return;
                    }
                }
                self.bytes += data.len() as u64;
                let chkt = self.chkt;
                self.ack(io, p.seq, &[], chkt);
                self.seq = (self.seq + 1) & 63;
                self.retries = 0;
            }
            (State::RecvData, b'Z') if p.seq == self.seq => {
                // "D" means: discard, the sender gave up on this file
                let keep = p.data.first() != Some(&b'D');
                self.close_received(keep);
                let chkt = self.chkt;
                self.ack(io, p.seq, &[], chkt);
                self.seq = (self.seq + 1) & 63;
                self.state = State::RecvFile;
            }
            _ => {
                let (seq, chkt) = (self.seq, self.chkt);
                self.send(io, seq, b'N', &[], chkt);
            }
        }
    }

    fn attributes(&mut self, d: &[u8]) {
        let mut i = 0;
        while i + 1 < d.len() {
            let kind = d[i];
            let len = unchar(d[i + 1]) as usize;
            let Some(v) = d.get(i + 2..i + 2 + len) else { break };
            let text = String::from_utf8_lossy(v);
            match kind {
                b'1' => self.size = text.trim().parse().unwrap_or(0),
                b'!' => {
                    if self.size == 0 {
                        self.size = text.trim().parse::<u64>().unwrap_or(0) * 1024;
                    }
                }
                b'#' => self.recv_mtime = parse_kermit_date(&text),
                _ => {}
            }
            i += 2 + len;
        }
    }
}

/// `yyyymmdd hh:mm:ss` (local time) to seconds since the epoch.
fn parse_kermit_date(s: &str) -> Option<u64> {
    let s = s.trim();
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 8 {
        return None;
    }
    let n = |a: usize, b: usize| digits.get(a..b).and_then(|x| x.parse::<i32>().ok()).unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = n(0, 4) - 1900;
    tm.tm_mon = n(4, 6) - 1;
    tm.tm_mday = n(6, 8);
    tm.tm_hour = n(8, 10);
    tm.tm_min = n(10, 12);
    tm.tm_sec = n(12, 14);
    tm.tm_isdst = -1;
    let t = unsafe { libc::mktime(&mut tm) };
    (t > 0).then_some(t as u64)
}

impl Protocol for Kermit {
    fn start(&mut self, io: &mut XferOut) {
        match self.mode.clone() {
            KermitMode::Send(files) => {
                if files.is_empty() {
                    self.finish(false, "Kermit: no file to send.");
                    return;
                }
                let data = self.my.encode();
                self.send(io, 0, b'S', &data, 1);
            }
            KermitMode::Receive => self.arm(),
            KermitMode::Get(name) => {
                let mut data = Vec::new();
                for b in name.bytes() {
                    self.encode_byte(b, &mut data);
                }
                self.send(io, 0, b'R', &data, 1);
            }
            KermitMode::Finish => {
                self.send(io, 0, b'G', b"F", 1);
            }
        }
    }

    fn on_data(&mut self, data: &[u8], io: &mut XferOut) {
        self.log.received(data);
        for &b in data {
            if self.result.is_some() {
                return;
            }
            // the exchange of parameters is always checked with type 1
            let chkt = match self.state {
                State::SendInit | State::RecvInit | State::GetInit | State::Finish => 1,
                _ => self.chkt,
            };
            match self.reader.feed(b, chkt) {
                None => {}
                Some(Err(())) => {
                    if matches!(self.state, State::RecvInit | State::RecvFile | State::RecvData | State::GetInit) {
                        let seq = self.seq;
                        self.send(io, seq, b'N', &[], chkt);
                    }
                }
                Some(Ok(p)) => match self.state {
                    State::RecvInit | State::RecvFile | State::RecvData | State::GetInit => {
                        self.receiver_packet(p, io)
                    }
                    _ => self.sender_packet(p, io),
                },
            }
        }
    }

    fn on_tick(&mut self, io: &mut XferOut) {
        if self.result.is_some() || Instant::now() < self.deadline {
            return;
        }
        match self.state {
            State::RecvInit => {
                // a receiver nudges the sender with NAKs
                self.retries += 1;
                if self.retries > MAX_RETRY {
                    self.finish(false, "Kermit: timeout.");
                    return;
                }
                self.send(io, 0, b'N', &[], 1);
            }
            _ => self.resend(io),
        }
    }

    fn cancel(&mut self, io: &mut XferOut) {
        if self.result.is_none() {
            let (seq, chkt) = (self.seq, self.chkt);
            self.send(io, seq, b'E', b"Cancelled", chkt);
            self.close_received(false);
            self.finish(false, "");
        }
    }

    fn finished(&self) -> Option<(bool, String)> {
        self.result.clone()
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "Kermit",
            sending: matches!(self.mode, KermitMode::Send(_)),
            file_name: self.name.clone(),
            bytes: self.bytes,
            total: self.size,
            packet: self.packets,
            mode: match self.mode {
                KermitMode::Receive => "Kermit Receive".into(),
                KermitMode::Get(_) => "Kermit Get".into(),
                KermitMode::Send(_) => "Kermit Send".into(),
                KermitMode::Finish => "Kermit Finish".into(),
            },
        }
    }

    fn next_deadline(&self) -> Instant {
        self.deadline
    }

    fn on_close(&mut self) {
        if self.state == State::SendEot || (self.state == State::RecvFile && !self.received.is_empty()) {
            self.finish(true, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn pair(opts: KermitOptions, sizes: &[usize], corrupt: impl FnMut(u8, &mut Vec<u8>)) -> Vec<(Vec<u8>, Vec<u8>)> {
        let dir = temp_dir(&format!("k{}{}{}", sizes.len(), opts.long_packets as u8, sizes[0]));
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let mut files = Vec::new();
        let mut datas = Vec::new();
        for (i, len) in sizes.iter().enumerate() {
            let p = dir.join(format!("k{i}.bin"));
            let mut d = sample(*len);
            // all byte values, runs and the prefix characters themselves
            for (k, b) in d.iter_mut().enumerate().take(512.min(*len)) {
                *b = (k / 2) as u8;
            }
            if d.len() > 900 {
                d[600..700].fill(b'#');
                d[700..800].fill(b'~');
                d[800..900].fill(0);
            }
            std::fs::write(&p, &d).unwrap();
            let f = File::options().write(true).open(&p).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(1_600_000_000)).unwrap();
            files.push(p);
            datas.push(d);
        }
        let rd = RecvDir {
            dir: out.clone(),
            auto_rename: false,
        };
        let mut s = Kermit::new(KermitMode::Send(files), opts.clone(), rd.clone(), ProtoLog::none());
        let mut r = Kermit::new(KermitMode::Receive, opts.clone(), rd, ProtoLog::none());
        let (rs, rr) = run_pair(&mut s, &mut r, corrupt);
        assert!(rs.0 && rr.0, "{rs:?} {rr:?}");
        assert_eq!(r.received.len(), sizes.len());
        if opts.file_attr {
            assert_eq!(super::super::ymodem::mtime_of(&out.join("k0.bin")), 1_600_000_000);
        }
        let res = datas
            .into_iter()
            .enumerate()
            .map(|(i, d)| (d, std::fs::read(out.join(format!("k{i}.bin"))).unwrap()))
            .collect();
        let _ = std::fs::remove_dir_all(dir);
        res
    }

    #[test]
    fn packet_format() {
        // a classic: Send-Init with type 1 check
        let p = make_packet(0, b'S', b"~* @-#Y1~", 1, 0x0D, 0, 0);
        assert_eq!(p[0], MARK);
        assert_eq!(p[1], tochar(12));
        assert_eq!(*p.last().unwrap(), 0x0D);
        let mut r = Reader::default();
        let mut got = None;
        for b in &p {
            if let Some(Ok(k)) = r.feed(*b, 1) {
                got = Some(k);
            }
        }
        let k = got.unwrap();
        assert_eq!((k.seq, k.kind, k.data.as_slice()), (0, b'S', &b"~* @-#Y1~"[..]));
        // long packet
        let big = vec![b'x'; 1000];
        let p = make_packet(5, b'D', &big, 3, 0x0D, 0, 0);
        assert_eq!(p[1], tochar(0));
        let mut r = Reader::default();
        let mut got = None;
        for b in &p {
            if let Some(Ok(k)) = r.feed(*b, 3) {
                got = Some(k);
            }
        }
        assert_eq!(got.unwrap().data.len(), 1000);
    }

    #[test]
    fn short_packets() {
        let o = KermitOptions {
            long_packets: false,
            file_attr: false,
        };
        for (want, got) in pair(o, &[0, 1, 5000, 20_000], |_, _| {}) {
            assert!(want == got, "{} vs {}", want.len(), got.len());
        }
    }

    #[test]
    fn long_packets_and_attributes() {
        let o = KermitOptions {
            long_packets: true,
            file_attr: true,
        };
        for (want, got) in pair(o, &[60_000, 300], |_, _| {}) {
            assert!(want == got);
        }
    }

    #[test]
    fn damaged_packets_are_resent() {
        let o = KermitOptions {
            long_packets: false,
            file_attr: false,
        };
        let mut n = 0;
        for (want, got) in pair(o, &[8000], |dir, d| {
            n += 1;
            if n % 7 == 3 && d.len() > 10 {
                let k = d.len() / 2;
                d[k] = d[k].wrapping_add(1);
            }
            let _ = dir;
        }) {
            assert!(want == got);
        }
        assert!(n > 20);
    }

    #[test]
    fn dates() {
        let t = parse_kermit_date("20200913 12:26:40").unwrap();
        assert_eq!(crate::util::strftime_at("%Y%m%d %H:%M:%S", UNIX_EPOCH + Duration::from_secs(t), false), "20200913 12:26:40");
    }
}
