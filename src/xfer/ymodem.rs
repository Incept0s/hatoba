//! YMODEM (ymodem.c): batch transfer with file name, size and time in
//! block 0, 1K blocks with CRC, and the streaming YMODEM-g variant.

use super::xmodem::Timeouts;
use super::*;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YOpt {
    /// 1K blocks, CRC, each block acknowledged.
    Y1k,
    /// YMODEM-g: no acknowledgements, for error free links.
    G,
    /// One file only.
    Single,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SendState {
    /// Waiting for 'C' / 'G' to send block 0.
    WaitStart,
    /// Block 0 sent, waiting for ACK.
    WaitAck0,
    /// Waiting for the 'C' that starts the data.
    WaitDataStart,
    Data,
    /// EOT sent.
    WaitEotAck,
    /// Null block 0 sent, waiting for the final ACK.
    WaitFinalAck,
}

pub struct YmodemSend {
    opt: YOpt,
    files: VecDeque<PathBuf>,
    t: Timeouts,
    rcv_command: String,
    log: ProtoLog,
    state: SendState,
    file: Option<File>,
    name: String,
    size: u64,
    sent: u64,
    blk: u8,
    blocks: u64,
    last: Vec<u8>,
    streaming: bool,
    can_count: u32,
    retries: u32,
    deadline: Instant,
    result: Option<(bool, String)>,
    done_files: u32,
}

fn block(kind: u8, num: u8, data: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(data.len() + 5);
    p.push(kind);
    p.push(num);
    p.push(!num);
    p.extend_from_slice(data);
    let c = crc16(data);
    p.push((c >> 8) as u8);
    p.push(c as u8);
    p
}

impl YmodemSend {
    pub fn new(files: Vec<PathBuf>, opt: YOpt, t: Timeouts, rcv_command: &str, log: ProtoLog) -> Self {
        Self {
            opt,
            files: files.into(),
            t,
            rcv_command: rcv_command.to_owned(),
            log,
            state: SendState::WaitStart,
            file: None,
            name: String::new(),
            size: 0,
            sent: 0,
            blk: 0,
            blocks: 0,
            last: Vec::new(),
            streaming: false,
            can_count: 0,
            retries: 0,
            deadline: never(),
            result: None,
            done_files: 0,
        }
    }

    fn write(&mut self, io: &mut XferOut, data: &[u8]) {
        self.log.sent(data);
        io.write(data);
    }

    fn finish(&mut self, ok: bool, msg: &str) {
        if self.result.is_none() {
            self.file = None;
            self.result = Some((ok, msg.to_owned()));
            self.deadline = never();
        }
    }

    /// Block 0 of the next file, or the null block that ends the batch.
    fn send_block0(&mut self, io: &mut XferOut) {
        let next = if self.opt == YOpt::Single && self.done_files > 0 {
            None
        } else {
            self.files.pop_front()
        };
        match next {
            Some(path) => {
                let f = match File::open(&path) {
                    Ok(f) => f,
                    Err(e) => {
                        self.write(io, &CANCEL_SEQ);
                        self.finish(false, &format!("Cannot open file\n{}\n{e}", path.display()));
                        return;
                    }
                };
                let meta = f.metadata().ok();
                self.size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let mtime = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                use std::os::unix::fs::PermissionsExt;
                let mode = meta.map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o644) | 0o100000;
                self.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.file = Some(f);
                self.sent = 0;
                let mut data = self.name.as_bytes().to_vec();
                data.push(0);
                data.extend_from_slice(format!("{} {:o} {:o}", self.size, mtime, mode).as_bytes());
                data.push(0);
                let len = if data.len() > 128 { 1024 } else { 128 };
                data.resize(len, 0);
                self.last = block(if len == 128 { SOH } else { STX }, 0, &data);
                self.state = SendState::WaitAck0;
            }
            None => {
                self.last = block(SOH, 0, &[0u8; 128]);
                self.state = SendState::WaitFinalAck;
            }
        }
        self.blk = 0;
        let out = self.last.clone();
        self.write(io, &out);
        self.deadline = Instant::now() + secs(self.t.vlong);
        if self.streaming && self.state == SendState::WaitFinalAck {
            // YMODEM-g receivers do not acknowledge the null block
            self.finish(true, "");
        }
    }

    fn send_next_data(&mut self, io: &mut XferOut) {
        let mut buf = vec![0u8; 1024];
        let mut n = 0;
        if let Some(f) = &mut self.file {
            while n < 1024 {
                match f.read(&mut buf[n..]) {
                    Ok(0) => break,
                    Ok(k) => n += k,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        }
        if n == 0 {
            self.file = None;
            self.last = vec![EOT];
            self.state = SendState::WaitEotAck;
            self.write(io, &[EOT]);
        } else {
            self.blk = self.blk.wrapping_add(1);
            self.blocks += 1;
            self.sent += n as u64;
            // a short tail travels in a 128 byte block
            let len = if n <= 128 { 128 } else { 1024 };
            buf[n..len].fill(0x1A);
            self.last = block(if len == 128 { SOH } else { STX }, self.blk, &buf[..len]);
            let out = self.last.clone();
            self.write(io, &out);
        }
        self.deadline = Instant::now() + secs(self.t.vlong);
    }

    fn resend(&mut self, io: &mut XferOut) {
        self.retries += 1;
        if self.retries > 10 {
            self.write(io, &CANCEL_SEQ);
            self.finish(false, "YMODEM: too many errors.");
            return;
        }
        let out = self.last.clone();
        self.write(io, &out);
        self.deadline = Instant::now() + secs(self.t.vlong);
    }
}

impl Protocol for YmodemSend {
    fn start(&mut self, io: &mut XferOut) {
        if self.files.is_empty() {
            self.finish(false, "YMODEM: no file to send.");
            return;
        }
        if !self.rcv_command.is_empty() {
            let cmd = format!("{}\r", self.rcv_command);
            self.write(io, cmd.as_bytes());
        }
        self.deadline = Instant::now() + secs(self.t.vlong);
    }

    fn on_data(&mut self, data: &[u8], io: &mut XferOut) {
        self.log.received(data);
        for &b in data {
            if self.result.is_some() {
                return;
            }
            if b == CAN {
                self.can_count += 1;
                if self.can_count >= 2 {
                    self.finish(false, "YMODEM: cancelled by the receiver.");
                }
                continue;
            }
            self.can_count = 0;
            match (self.state, b) {
                (SendState::WaitStart, b'C') | (SendState::WaitStart, b'G') => {
                    self.streaming = b == b'G';
                    self.retries = 0;
                    self.send_block0(io);
                }
                (SendState::WaitAck0, ACK) => {
                    self.retries = 0;
                    self.state = SendState::WaitDataStart;
                }
                (SendState::WaitAck0, NAK) => self.resend(io),
                (SendState::WaitAck0, b'G') if self.streaming => {
                    // -g: the second 'G' starts the data without an ACK
                    self.state = SendState::Data;
                    while self.state == SendState::Data && self.result.is_none() {
                        self.send_next_data(io);
                    }
                }
                (SendState::WaitAck0, b'C') => {
                    // 'C' repeated because block 0 was lost
                    self.resend(io);
                }
                (SendState::WaitDataStart, b'C') | (SendState::WaitDataStart, b'G') => {
                    self.state = SendState::Data;
                    self.send_next_data(io);
                    if self.streaming {
                        while self.state == SendState::Data && self.result.is_none() {
                            self.send_next_data(io);
                        }
                    }
                }
                (SendState::Data, ACK) => {
                    self.retries = 0;
                    self.send_next_data(io);
                }
                (SendState::Data, NAK) => self.resend(io),
                (SendState::WaitEotAck, ACK) => {
                    self.retries = 0;
                    self.done_files += 1;
                    if self.opt == YOpt::Single {
                        // single mode ends without the batch trailer
                        self.finish(true, "");
                        return;
                    }
                    self.state = SendState::WaitStart;
                    self.deadline = Instant::now() + secs(self.t.vlong);
                }
                (SendState::WaitEotAck, NAK) => self.resend(io),
                (SendState::WaitFinalAck, ACK) => self.finish(true, ""),
                (SendState::WaitFinalAck, NAK) => self.resend(io),
                (SendState::WaitFinalAck, b'C') => {}
                _ => {}
            }
        }
    }

    fn on_tick(&mut self, _io: &mut XferOut) {
        if self.result.is_none() && Instant::now() >= self.deadline {
            if self.state == SendState::WaitFinalAck {
                // every file went over; some receivers just leave
                self.finish(true, "");
            } else {
                self.finish(false, "YMODEM: timeout.");
            }
        }
    }

    fn cancel(&mut self, io: &mut XferOut) {
        if self.result.is_none() {
            self.write(io, &CANCEL_SEQ);
            self.finish(false, "");
        }
    }

    fn finished(&self) -> Option<(bool, String)> {
        self.result.clone()
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "YMODEM",
            sending: true,
            file_name: self.name.clone(),
            bytes: self.sent,
            total: self.size,
            packet: self.blocks,
            mode: if self.streaming { "YMODEM-g".into() } else { "YMODEM (1k)".into() },
        }
    }

    fn next_deadline(&self) -> Instant {
        self.deadline
    }

    fn on_close(&mut self) {
        let all_sent = self.done_files > 0 && self.files.is_empty() && self.file.is_none();
        if self.state == SendState::WaitFinalAck || (all_sent && self.state == SendState::WaitStart) {
            self.finish(true, "");
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecvState {
    /// Waiting for block 0.
    Header,
    Data,
}

pub struct YmodemRecv {
    opt: YOpt,
    dir: RecvDir,
    t: Timeouts,
    log: ProtoLog,
    state: RecvState,
    file: Option<File>,
    path: PathBuf,
    name: String,
    size: Option<u64>,
    mtime: Option<u64>,
    written: u64,
    blk: u8,
    blocks: u64,
    pkt: Vec<u8>,
    need: usize,
    nak_count: i32,
    can_count: u32,
    deadline: Instant,
    result: Option<(bool, String)>,
    tcp: bool,
    pub received: Vec<PathBuf>,
}

impl YmodemRecv {
    pub fn new(dir: RecvDir, opt: YOpt, t: Timeouts, log: ProtoLog) -> Self {
        Self {
            opt,
            dir,
            t,
            log,
            state: RecvState::Header,
            file: None,
            path: PathBuf::new(),
            name: String::new(),
            size: None,
            mtime: None,
            written: 0,
            blk: 0,
            blocks: 0,
            pkt: Vec::new(),
            need: 0,
            nak_count: 10,
            can_count: 0,
            deadline: never(),
            result: None,
            tcp: false,
            received: Vec::new(),
        }
    }

    fn write(&mut self, io: &mut XferOut, data: &[u8]) {
        self.log.sent(data);
        io.write(data);
    }

    fn start_char(&self) -> u8 {
        if self.opt == YOpt::G {
            b'G'
        } else {
            b'C'
        }
    }

    fn finish(&mut self, ok: bool, msg: &str) {
        if self.result.is_none() {
            self.close_file(ok);
            self.result = Some((ok, msg.to_owned()));
            self.deadline = never();
        }
    }

    fn close_file(&mut self, complete: bool) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
            drop(f);
            if complete {
                if let Some(m) = self.mtime.filter(|m| *m > 0) {
                    let t = UNIX_EPOCH + Duration::from_secs(m);
                    if let Ok(f) = File::options().write(true).open(&self.path) {
                        let _ = f.set_modified(t);
                    }
                }
                self.received.push(self.path.clone());
            }
        }
    }

    fn request(&mut self, io: &mut XferOut) {
        self.nak_count -= 1;
        if self.nak_count < 0 {
            self.write(io, &CANCEL_SEQ);
            self.finish(false, "YMODEM: no response from the sender.");
            return;
        }
        let c = if self.state == RecvState::Header || self.blk == 0 {
            self.start_char()
        } else {
            NAK
        };
        self.write(io, &[c]);
        self.pkt.clear();
        let t = if self.state == RecvState::Header {
            self.t.init_crc
        } else if self.tcp {
            self.t.vlong
        } else {
            self.t.long
        };
        self.deadline = Instant::now() + secs(t);
    }

    fn header(&mut self, data: &[u8], io: &mut XferOut) {
        let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
        if end == 0 {
            // null block: end of the batch
            self.write(io, &[ACK]);
            self.finish(true, "");
            return;
        }
        self.name = String::from_utf8_lossy(&data[..end]).into_owned();
        let rest = data.get(end + 1..).unwrap_or(&[]);
        let rest_end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        let info = String::from_utf8_lossy(&rest[..rest_end]).into_owned();
        let mut f = info.split_whitespace();
        self.size = f.next().and_then(|s| s.parse().ok());
        self.mtime = f.next().and_then(|s| u64::from_str_radix(s, 8).ok());
        self.path = self.dir.path_for(&self.name);
        match File::create(&self.path) {
            Ok(file) => self.file = Some(file),
            Err(e) => {
                self.write(io, &CANCEL_SEQ);
                self.finish(false, &format!("Cannot open file\n{}\n{e}", self.path.display()));
                return;
            }
        }
        self.written = 0;
        self.blk = 0;
        self.state = RecvState::Data;
        self.nak_count = 10;
        if self.opt == YOpt::G {
            self.write(io, b"G");
        } else {
            self.write(io, &[ACK, b'C']);
        }
        self.deadline = Instant::now() + secs(if self.tcp { self.t.vlong } else { self.t.long });
    }

    fn data_block(&mut self, num: u8, data: &[u8], io: &mut XferOut) {
        let d = num.wrapping_sub(self.blk);
        if d == 0 && self.blocks > 0 {
            // repeated block
            if self.opt != YOpt::G {
                self.write(io, &[ACK]);
            }
            return;
        }
        if d != 1 {
            self.write(io, &CANCEL_SEQ);
            self.finish(false, "YMODEM: block numbers are out of sequence.");
            return;
        }
        self.blk = num;
        self.blocks += 1;
        let mut c = data.len();
        match self.size {
            Some(size) => c = c.min(size.saturating_sub(self.written) as usize),
            None => {
                while c > 0 && data[c - 1] == 0x1A {
                    c -= 1;
                }
            }
        }
        if let Some(f) = &mut self.file {
            if f.write_all(&data[..c]).is_err() {
                self.write(io, &CANCEL_SEQ);
                self.finish(false, "YMODEM: cannot write the file.");
                return;
            }
        }
        self.written += c as u64;
        if self.opt != YOpt::G {
            self.write(io, &[ACK]);
        }
        self.nak_count = 10;
    }
}

impl Protocol for YmodemRecv {
    fn start(&mut self, io: &mut XferOut) {
        self.tcp = io.is_tcp();
        self.request(io);
    }

    fn on_data(&mut self, data: &[u8], io: &mut XferOut) {
        self.log.received(data);
        for &b in data {
            if self.result.is_some() {
                return;
            }
            if self.pkt.is_empty() {
                match b {
                    SOH | STX => {
                        self.pkt.push(b);
                        self.need = 3 + if b == SOH { 128 } else { 1024 } + 2;
                        self.can_count = 0;
                    }
                    EOT if self.state == RecvState::Data => {
                        self.write(io, &[ACK]);
                        self.close_file(true);
                        if self.opt == YOpt::Single {
                            self.finish(true, "");
                            return;
                        }
                        self.state = RecvState::Header;
                        self.nak_count = 10;
                        self.blocks = 0;
                        self.request(io);
                    }
                    CAN => {
                        self.can_count += 1;
                        if self.can_count >= 2 {
                            self.finish(false, "YMODEM: cancelled by the sender.");
                        }
                    }
                    _ => self.can_count = 0,
                }
                continue;
            }
            self.pkt.push(b);
            if self.pkt.len() < self.need {
                continue;
            }
            let pkt = std::mem::take(&mut self.pkt);
            let n = pkt.len();
            let body = &pkt[3..n - 2];
            let good = pkt[1] ^ pkt[2] == 0xFF && crc16(body) == ((pkt[n - 2] as u16) << 8 | pkt[n - 1] as u16);
            if !good {
                if self.opt == YOpt::G {
                    self.write(io, &CANCEL_SEQ);
                    self.finish(false, "YMODEM-g: bad block received.");
                } else {
                    self.write(io, &[NAK]);
                    self.deadline = Instant::now() + secs(self.t.long);
                }
                // what follows in this chunk belongs to the damaged block
                return;
            }
            self.deadline = Instant::now() + secs(if self.tcp { self.t.vlong } else { self.t.long });
            match self.state {
                RecvState::Header => {
                    if pkt[1] == 0 {
                        self.header(body, io);
                    } else {
                        self.write(io, &[NAK]);
                    }
                }
                RecvState::Data => self.data_block(pkt[1], body, io),
            }
        }
    }

    fn on_tick(&mut self, io: &mut XferOut) {
        if self.result.is_none() && Instant::now() >= self.deadline {
            self.request(io);
        }
    }

    fn cancel(&mut self, io: &mut XferOut) {
        if self.result.is_none() {
            self.write(io, &CANCEL_SEQ);
            self.finish(false, "");
        }
    }

    fn finished(&self) -> Option<(bool, String)> {
        self.result.clone()
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "YMODEM",
            sending: false,
            file_name: self.name.clone(),
            bytes: self.written,
            total: self.size.unwrap_or(0),
            packet: self.blocks,
            mode: if self.opt == YOpt::G { "YMODEM-g".into() } else { "YMODEM (1k)".into() },
        }
    }

    fn next_deadline(&self) -> Instant {
        self.deadline
    }

    fn on_close(&mut self) {
        if self.state == RecvState::Header && !self.received.is_empty() {
            self.finish(true, "");
        }
    }
}

/// Seconds since the epoch of a file's modification time.
pub fn mtime_of(path: &Path) -> u64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t: SystemTime| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn t() -> Timeouts {
        Timeouts {
            init: 1,
            init_crc: 1,
            short: 1,
            long: 1,
            vlong: 5,
        }
    }

    fn batch(opt: YOpt, sizes: &[usize], corrupt: impl FnMut(u8, &mut Vec<u8>)) -> Vec<(Vec<u8>, Vec<u8>)> {
        let dir = temp_dir(&format!("y{opt:?}{}", sizes.len() * 31 + sizes.first().copied().unwrap_or(0)));
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let mut files = Vec::new();
        let mut datas = Vec::new();
        for (i, len) in sizes.iter().enumerate() {
            let p = dir.join(format!("file{i}.bin"));
            let d = sample(*len + i);
            std::fs::write(&p, &d).unwrap();
            // an old, even time stamp that survives the trip
            let f = File::options().write(true).open(&p).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(1_500_000_000 + i as u64)).unwrap();
            files.push(p);
            datas.push(d);
        }
        let mut s = YmodemSend::new(files, opt, t(), "", ProtoLog::none());
        let mut r = YmodemRecv::new(
            RecvDir {
                dir: out.clone(),
                auto_rename: false,
            },
            opt,
            t(),
            ProtoLog::none(),
        );
        let (rs, rr) = run_pair(&mut s, &mut r, corrupt);
        assert!(rs.0 && rr.0, "{rs:?} {rr:?}");
        let mut res = Vec::new();
        let expect = if opt == YOpt::Single { 1 } else { sizes.len() };
        assert_eq!(r.received.len(), expect);
        for (i, d) in datas.into_iter().enumerate().take(expect) {
            let p = out.join(format!("file{i}.bin"));
            assert_eq!(mtime_of(&p), 1_500_000_000 + i as u64);
            res.push((d, std::fs::read(p).unwrap()));
        }
        let _ = std::fs::remove_dir_all(dir);
        res
    }

    #[test]
    fn batch_keeps_names_sizes_and_times() {
        for (want, got) in batch(YOpt::Y1k, &[0, 1, 128, 1024, 5000, 70_000], |_, _| {}) {
            assert_eq!(want, got);
        }
    }

    #[test]
    fn streaming_and_single() {
        for (want, got) in batch(YOpt::G, &[3000, 10], |_, _| {}) {
            assert_eq!(want, got);
        }
        let r = batch(YOpt::Single, &[2000, 99], |_, _| {});
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].0, r[0].1);
    }

    #[test]
    fn damaged_blocks_are_repeated() {
        let mut n = 0;
        for (want, got) in batch(YOpt::Y1k, &[20_000], |dir, d| {
            if dir == 0 && d.len() > 500 {
                n += 1;
                if n % 5 == 2 {
                    d[300] ^= 0xFF;
                }
            }
        }) {
            assert_eq!(want, got);
        }
        assert!(n > 10);
    }
}
