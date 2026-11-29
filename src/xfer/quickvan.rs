//! Quick-VAN (quickvan.c): a windowed protocol with 128 byte blocks,
//! file name, size and time stamp, used by Japanese VAN services.

use super::*;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::UNIX_EPOCH;

const T_CAN: i64 = 1;
const T_CAN_SEND: i64 = 2;
const T_RECV: i64 = 20;
const T_SEND: i64 = 60;
const T_EOT: i64 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    RecvInit1,
    RecvInit2,
    RecvData,
    RecvDataRetry,
    RecvNext,
    RecvEot,
    Cancel,
    Close,
    SendInit1,
    SendInit2,
    SendInit3,
    SendData,
    SendDataRetry,
    SendNext,
    SendEnd,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pkt {
    Soh,
    Blk,
    Blk2,
    Data,
    Stx,
    Cr,
}

pub struct QuickVan {
    sending: bool,
    state: State,
    pkt: Pkt,
    log: ProtoLog,
    dir: RecvDir,
    files: VecDeque<PathBuf>,

    pkt_in: Vec<u8>,
    in_count: usize,
    pkt_out: Vec<u8>,
    ver: u16,
    win_size: u16,
    a_value: u16,
    seq_num: u16,
    file_num: u16,
    retry: i32,
    can_flag: bool,
    date: [u16; 6],
    seq_sent: u16,
    win_end: u16,
    file_end: u16,
    enq_flag: bool,
    checksum: u8,

    file: Option<File>,
    path: PathBuf,
    name: String,
    file_size: u64,
    byte_count: u64,
    deadline: Instant,
    success: bool,
    message: String,
    pub received: Vec<PathBuf>,
}

impl QuickVan {
    fn new(sending: bool, files: Vec<PathBuf>, dir: RecvDir, win_size: u16, log: ProtoLog) -> Self {
        Self {
            sending,
            state: if sending { State::SendInit1 } else { State::RecvInit1 },
            pkt: if sending { Pkt::Stx } else { Pkt::Soh },
            log,
            dir,
            files: files.into(),
            pkt_in: vec![0; 142],
            in_count: 0,
            pkt_out: Vec::new(),
            ver: 1,
            win_size: win_size.clamp(1, 99),
            a_value: 1,
            seq_num: 0,
            file_num: 0,
            retry: 10,
            can_flag: false,
            date: [0; 6],
            seq_sent: 0,
            win_end: 0,
            file_end: 0,
            enq_flag: false,
            checksum: 0,
            file: None,
            path: PathBuf::new(),
            name: String::new(),
            file_size: 0,
            byte_count: 0,
            deadline: never(),
            success: false,
            message: String::new(),
            received: Vec::new(),
        }
    }

    pub fn receiver(dir: RecvDir, win_size: u16, log: ProtoLog) -> Self {
        Self::new(false, Vec::new(), dir, win_size, log)
    }

    pub fn sender(files: Vec<PathBuf>, win_size: u16, log: ProtoLog) -> Self {
        let dir = RecvDir {
            dir: PathBuf::new(),
            auto_rename: false,
        };
        Self::new(true, files, dir, win_size, log)
    }

    fn write(&mut self, io: &mut XferOut, data: &[u8]) {
        self.log.sent(data);
        io.write(data);
    }

    fn timeout(&mut self, s: i64) {
        self.deadline = if s > 0 { Instant::now() + secs(s) } else { never() };
    }

    fn flush_out(&mut self, io: &mut XferOut) {
        let p = self.pkt_out.clone();
        self.write(io, &p);
    }

    fn close(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        self.state = State::Close;
        self.deadline = never();
    }

    fn send_nak(&mut self, io: &mut XferOut) {
        self.write(io, &[NAK]);
        self.timeout(T_RECV);
    }

    fn do_cancel(&mut self, io: &mut XferOut) {
        if matches!(self.state, State::Close | State::RecvEot | State::Cancel) {
            return;
        }
        self.write(io, &[CAN]);
        if !self.sending && matches!(self.state, State::RecvData | State::RecvDataRetry) {
            self.timeout(T_EOT);
            self.state = State::RecvEot;
        } else {
            self.timeout(T_CAN_SEND);
            self.state = State::Cancel;
        }
    }

    /// True when the retries are used up (and the transfer was cancelled).
    fn count_retry(&mut self, io: &mut XferOut) -> bool {
        self.retry -= 1;
        if self.retry <= 0 {
            self.do_cancel(io);
            return true;
        }
        false
    }

    fn resend(&mut self, io: &mut XferOut) {
        self.flush_out(io);
        self.timeout(if self.sending { T_SEND } else { T_RECV });
    }

    /// Response packet of the receiver: STX type num data sum CR.
    fn set_res_packet(&mut self, io: &mut XferOut, typ: u8, num: u8, data: &[u8]) {
        let mut p = vec![STX, typ, num | 0x80];
        p.extend_from_slice(data);
        let sum = p.iter().fold(0u8, |s, b| s.wrapping_add(*b));
        p.push(sum | 0x80);
        p.push(CR);
        self.pkt_out = p;
        self.flush_out(io);
    }

    // ------------------------------------------------------------ receive

    fn send_vack(&mut self, io: &mut XferOut, seq: u8) {
        self.timeout(T_RECV);
        self.retry = 10;
        self.state = State::RecvData;
        if self.seq_num % self.a_value == 0 {
            self.set_res_packet(io, b'A', seq, &[]);
        }
    }

    fn send_vnak(&mut self, io: &mut XferOut) {
        self.timeout(T_RECV);
        let n = (self.seq_num.wrapping_add(1)) as u8;
        self.set_res_packet(io, b'N', n, &[]);
        if self.state == State::RecvData {
            self.retry = 10;
            self.state = State::RecvDataRetry;
        }
    }

    fn send_vstat(&mut self, io: &mut XferOut) {
        self.timeout(T_RECV);
        let n = self.seq_num as u8;
        self.set_res_packet(io, b'T', n, &[0x30]);
        self.retry = 10;
        self.state = State::RecvNext;
    }

    fn parse_sinit(&mut self, io: &mut XferOut) -> bool {
        if self.state != State::RecvInit1 {
            return true;
        }
        let mut ws = 0u16;
        for i in 0..6 {
            let mut b = self.pkt_in[3 + i];
            if i == 5 && b == 0 {
                b = 0x30;
            }
            if !b.is_ascii_digit() {
                return false;
            }
            let n = (b - 0x30) as u16;
            match i {
                0 => {
                    if n < self.ver {
                        self.ver = n;
                    }
                }
                2 => ws = n,
                3 => {
                    ws = ws * 10 + n;
                    if ws < self.win_size {
                        self.win_size = ws;
                    }
                }
                _ => {}
            }
        }
        self.a_value = (self.win_size / 2).max(1);
        let data = [
            self.ver as u8 + 0x30,
            0x30,
            (self.win_size / 10) as u8 + 0x30,
            (self.win_size % 10) as u8 + 0x30,
            0x30,
            0,
        ];
        self.set_res_packet(io, b'R', 0, &data);
        self.state = State::RecvInit2;
        self.retry = 10;
        self.timeout(T_RECV);
        true
    }

    fn num2(&self, i: &mut usize) -> Option<u16> {
        let mut w = 0u16;
        let mut ok = false;
        for j in *i..*i + 2 {
            let b = self.pkt_in.get(j).copied().unwrap_or(0);
            if b.is_ascii_digit() {
                w = w * 10 + (b - 0x30) as u16;
                ok = true;
            }
        }
        *i += 2;
        ok.then_some(w)
    }

    fn parse_vfile(&mut self, io: &mut XferOut) -> bool {
        if self.state != State::RecvInit2 && self.state != State::RecvNext {
            return true;
        }
        let name_end = self.pkt_in[5..131].iter().position(|b| *b == 0).map(|p| p + 5).unwrap_or(131);
        self.name = String::from_utf8_lossy(&self.pkt_in[5..name_end]).into_owned();
        self.path = self.dir.path_for(&self.name);
        match File::create(&self.path) {
            Ok(f) => self.file = Some(f),
            Err(e) => {
                self.message = format!("Cannot create file\n{}\n{e}", self.path.display());
                return false;
            }
        }
        self.byte_count = 0;
        self.file_size = 0;
        let mut i = name_end + 1;
        while let Some(&b) = self.pkt_in.get(i) {
            i += 1;
            if b.is_ascii_digit() {
                self.file_size = self.file_size * 10 + (b - 0x30) as u64;
            } else {
                break;
            }
        }
        // century, year, month, day, hour, minute, second
        let year = match self.num2(&mut i) {
            Some(c) => match self.num2(&mut i) {
                Some(y) => c * 100 + y,
                None => 0,
            },
            None => 0,
        };
        let month = self.num2(&mut i).unwrap_or(0);
        let day = self.num2(&mut i).unwrap_or(0);
        let hour = self.num2(&mut i).unwrap_or(24);
        let min = self.num2(&mut i).unwrap_or(0);
        let sec = self.num2(&mut i).unwrap_or(0);
        self.date = [year, month, day, hour, min, sec];
        self.set_res_packet(io, b'P', 0, &[]);
        self.state = State::RecvData;
        self.seq_num = 0;
        self.retry = 10;
        self.timeout(T_RECV);
        true
    }

    fn parse_venq(&mut self, io: &mut XferOut) -> bool {
        if self.state != State::RecvData && self.state != State::RecvDataRetry {
            return true;
        }
        if self.pkt_in[3] == self.seq_num as u8 {
            if self.pkt_in[4] == 0x30 {
                if let Some(mut f) = self.file.take() {
                    let _ = f.flush();
                    drop(f);
                    let [y, mo, d, h, mi, s] = self.date;
                    if y >= 1900 && h < 24 {
                        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
                        tm.tm_year = y as i32 - 1900;
                        tm.tm_mon = mo as i32 - 1;
                        tm.tm_mday = d as i32;
                        tm.tm_hour = h as i32;
                        tm.tm_min = mi as i32;
                        tm.tm_sec = s as i32;
                        tm.tm_isdst = -1;
                        let t = unsafe { libc::mktime(&mut tm) };
                        if t > 0 {
                            if let Ok(f) = File::options().write(true).open(&self.path) {
                                let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(t as u64));
                            }
                        }
                    }
                    self.received.push(self.path.clone());
                }
                self.send_vstat(io);
                return true;
            }
            return false;
        }
        if self.state == State::RecvDataRetry {
            self.retry -= 1;
            if self.retry < 0 {
                return false;
            }
        }
        self.send_vnak(io);
        true
    }

    fn write_to_file(&mut self) {
        let c = (self.file_size.saturating_sub(self.byte_count)).min(128) as usize;
        if let Some(f) = &mut self.file {
            let _ = f.write_all(&self.pkt_in[3..3 + c]);
        }
        self.byte_count += c as u64;
    }

    fn window8(w0: u16, w1: u16, b: u8) -> bool {
        (w0..=w1).any(|i| i as u8 == b)
    }

    fn read_packets(&mut self, data: &[u8], io: &mut XferOut) {
        if self.can_flag && !data.is_empty() {
            self.can_flag = false;
            self.timeout(T_RECV);
        }
        let mut eot_flag = false;
        for &b in data {
            if self.state == State::Close {
                return;
            }
            self.can_flag = b == CAN && self.pkt != Pkt::Data;
            eot_flag = b == EOT && self.pkt != Pkt::Data;
            let mut got = false;
            match self.pkt {
                Pkt::Soh => {
                    if b == SOH {
                        self.pkt_in[0] = b;
                        self.pkt = Pkt::Blk;
                    }
                }
                Pkt::Blk => {
                    self.pkt_in[1] = b;
                    self.pkt = Pkt::Blk2;
                }
                Pkt::Blk2 => {
                    self.pkt_in[2] = b;
                    let blk = self.pkt_in[1];
                    if blk == 0 && (0x30..=0x32).contains(&b) {
                        // function block
                        self.checksum = SOH.wrapping_add(b);
                        self.in_count = 0;
                        self.pkt = Pkt::Data;
                    } else if self.state == State::RecvData && b ^ blk == 0xFF {
                        let w0 = (self.seq_num + 1).saturating_sub(self.win_size);
                        let w1 = self.seq_num + 1;
                        if (self.seq_num == 0 && blk == 1) || (self.seq_num > 0 && Self::window8(w0, w1, blk)) {
                            self.checksum = 0;
                            self.in_count = 0;
                            self.pkt = Pkt::Data;
                        } else {
                            self.pkt = Pkt::Soh;
                            self.send_vnak(io);
                        }
                    } else if self.state == State::RecvDataRetry && b ^ blk == 0xFF {
                        if blk == (self.seq_num.wrapping_add(1)) as u8 {
                            self.checksum = 0;
                            self.in_count = 0;
                            self.pkt = Pkt::Data;
                        } else {
                            self.pkt = Pkt::Soh;
                            self.timeout(T_RECV);
                        }
                    } else {
                        self.pkt = Pkt::Soh;
                    }
                }
                Pkt::Data => {
                    self.pkt_in[3 + self.in_count] = b;
                    self.in_count += 1;
                    got = self.in_count == 129;
                    if got {
                        self.pkt = Pkt::Soh;
                    } else {
                        self.checksum = self.checksum.wrapping_add(b);
                    }
                }
                _ => self.pkt = Pkt::Soh,
            }
            if got {
                eot_flag = false;
                self.block_received(io);
            }
        }
        if self.can_flag {
            self.timeout(T_CAN);
        }
        if eot_flag {
            match self.state {
                State::RecvInit2 | State::RecvNext => {
                    // end of the batch
                    self.deadline = never();
                    self.write(io, &[ACK]);
                    self.success = true;
                    self.close();
                }
                State::RecvEot => self.close(),
                _ => {}
            }
        }
    }

    fn block_received(&mut self, io: &mut XferOut) {
        let last = self.pkt_in[3 + 128];
        let (blk, typ) = (self.pkt_in[1], self.pkt_in[2]);
        if blk == 0 && (0x30..=0x32).contains(&typ) {
            if self.checksum != last {
                match self.state {
                    State::RecvInit1 => {
                        if typ == 0x30 && !self.count_retry(io) {
                            self.send_nak(io);
                        }
                    }
                    State::RecvInit2 | State::RecvNext => {
                        if typ == 0x31 && !self.count_retry(io) {
                            self.resend(io);
                        }
                    }
                    State::RecvData => {
                        if typ == 0x32 {
                            self.send_vnak(io);
                        }
                    }
                    State::RecvDataRetry => {
                        if typ == 0x32 && !self.count_retry(io) {
                            self.send_vnak(io);
                        }
                    }
                    _ => {}
                }
                return;
            }
            let ok = match typ {
                0x30 => self.parse_sinit(io),
                0x31 => self.parse_vfile(io),
                _ => self.parse_venq(io),
            };
            if !ok {
                self.do_cancel(io);
            }
        } else {
            if self.state != State::RecvData && self.state != State::RecvDataRetry {
                return;
            }
            if blk != (self.seq_num.wrapping_add(1)) as u8 {
                self.send_vack(io, blk);
            } else if self.checksum == last {
                self.send_vack(io, blk);
                self.seq_num += 1;
                self.write_to_file();
            } else {
                self.send_vnak(io);
            }
        }
    }

    // --------------------------------------------------------------- send

    /// Block of the sender: SOH num type 128 data bytes checksum.
    fn set_packet(&mut self, io: &mut XferOut, num: u8, typ: u8, data: &[u8]) {
        let mut p = vec![SOH, num, typ];
        let mut body = data.to_vec();
        body.resize(128, 0);
        p.extend_from_slice(&body);
        let mut sum = if num ^ typ == 0xFF {
            0u8
        } else {
            SOH.wrapping_add(num).wrapping_add(typ)
        };
        for b in &body {
            sum = sum.wrapping_add(*b);
        }
        p.push(sum);
        self.pkt_out = p;
        self.flush_out(io);
    }

    fn send_sinit(&mut self, io: &mut XferOut) {
        let data = [
            self.ver as u8 + 0x30,
            0x30,
            (self.win_size / 10) as u8 + 0x30,
            (self.win_size % 10) as u8 + 0x30,
            0x30,
            0,
        ];
        self.set_packet(io, 0, 0x30, &data);
        self.state = State::SendInit2;
        self.pkt = Pkt::Stx;
        self.timeout(T_SEND);
    }

    fn send_eot(&mut self, io: &mut XferOut) {
        if self.state == State::SendEnd {
            if self.count_retry(io) {
                return;
            }
        } else {
            self.retry = 10;
            self.state = State::SendEnd;
        }
        self.write(io, &[EOT]);
        self.timeout(T_SEND);
    }

    fn send_vfile(&mut self, io: &mut XferOut) {
        let Some(path) = self.files.pop_front() else {
            self.send_eot(io);
            return;
        };
        let meta = std::fs::metadata(&path).ok();
        self.file_size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        if self.file_size == 0 || self.file_size > (u16::MAX as u64) << 7 {
            // the protocol counts 128 byte blocks in 16 bits
            self.message = format!("Quick-VAN cannot send this file\n{}", path.display());
            self.do_cancel(io);
            return;
        }
        self.file_end = (self.file_size >> 7) as u16 + if self.file_size & 0x7F != 0 { 1 } else { 0 };
        match File::open(&path) {
            Ok(f) => self.file = Some(f),
            Err(_) => {
                self.do_cancel(io);
                return;
            }
        }
        self.file_num += 1;
        self.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.path = path;
        let mut d = Vec::with_capacity(128);
        d.extend_from_slice(format!("{:02}", self.file_num % 100).as_bytes());
        let name: Vec<u8> = self.name.bytes().take(80).collect();
        d.extend_from_slice(&name);
        d.push(0);
        d.extend_from_slice(self.file_size.to_string().as_bytes());
        d.push(0);
        let mtime = super::ymodem::mtime_of(&self.path);
        let stamp = crate::util::strftime_at("%Y%m%d%H%M%S", UNIX_EPOCH + Duration::from_secs(mtime), false);
        d.extend_from_slice(stamp.as_bytes());
        self.set_packet(io, 0, 0x31, &d);
        self.state = if self.file_num == 1 { State::SendInit3 } else { State::SendNext };
        self.pkt = Pkt::Stx;
        self.timeout(T_SEND);
    }

    /// Send the next data block or the VENQ that ends the file; returns
    /// false when there is nothing to send right now.
    fn send_vdata(&mut self, io: &mut XferOut) -> bool {
        if self.state != State::SendData && self.state != State::SendDataRetry {
            return false;
        }
        if self.seq_sent < self.win_end && self.seq_sent < self.file_end && !self.enq_flag {
            self.seq_sent += 1;
            let pos = (self.seq_sent as u64 - 1) << 7;
            let c = if self.seq_sent == self.file_end {
                (self.file_size - pos) as usize
            } else {
                128
            };
            let mut buf = vec![0u8; c];
            if let Some(f) = &mut self.file {
                let _ = f.seek(SeekFrom::Start(pos));
                let _ = f.read_exact(&mut buf);
            }
            self.byte_count = pos + c as u64;
            let n = self.seq_sent as u8;
            self.set_packet(io, n, !n, &buf);
            if self.seq_sent == self.win_end {
                self.timeout(T_SEND);
            }
            true
        } else if self.seq_sent == self.file_end && !self.enq_flag {
            let d = [self.file_end as u8, 0x30];
            self.set_packet(io, 0, 0x32, &d);
            self.timeout(T_SEND);
            self.enq_flag = true;
            true
        } else {
            false
        }
    }

    fn set_window(&mut self) {
        self.win_end = self.seq_num.saturating_add(self.win_size).min(self.file_end);
    }

    fn window7(w0: u16, w1: u16, b: u8) -> Option<u16> {
        (w0..=w1).find(|i| (*i & 0x7F) as u8 == b & 0x7F)
    }

    fn response(&mut self, len: usize, io: &mut XferOut) {
        let typ = self.pkt_in[1];
        match self.state {
            State::SendInit2 => {
                if typ == b'R' {
                    // RINIT
                    if self.pkt_in[2] != 0x80 {
                        return;
                    }
                    let mut ws = 0u16;
                    let mut ok = true;
                    for i in 0..4 {
                        let b = self.pkt_in[3 + i];
                        if !b.is_ascii_digit() {
                            ok = false;
                            continue;
                        }
                        let n = (b - 0x30) as u16;
                        match i {
                            0 => {
                                if n < self.ver {
                                    self.ver = n;
                                }
                            }
                            2 => ws = n,
                            3 => {
                                ws = ws * 10 + n;
                                if ws < self.win_size {
                                    self.win_size = ws;
                                }
                            }
                            _ => {}
                        }
                    }
                    if !ok || self.win_size == 0 {
                        self.do_cancel(io);
                        return;
                    }
                    self.retry = 10;
                    self.send_vfile(io);
                }
            }
            State::SendInit3 | State::SendNext => match typ {
                b'P' => {
                    // VRPOS: where to start
                    self.seq_num = 0;
                    if len >= 6 {
                        for i in 3..=len - 3 {
                            let b = self.pkt_in[i];
                            if !b.is_ascii_digit() {
                                self.do_cancel(io);
                                return;
                            }
                            self.seq_num = self.seq_num.wrapping_mul(10).wrapping_add((b - 0x30) as u16);
                        }
                    }
                    if self.seq_num >= self.file_end {
                        self.do_cancel(io);
                        return;
                    }
                    self.seq_sent = self.seq_num;
                    self.set_window();
                    self.enq_flag = false;
                    self.state = State::SendData;
                    self.deadline = never();
                }
                b'R' | b'T' => {
                    if (typ == b'R') == (self.state == State::SendInit3) && !self.count_retry(io) {
                        self.resend(io);
                    }
                }
                _ => {}
            },
            State::SendData | State::SendDataRetry => match typ {
                b'A' => {
                    if let Some(w) = Self::window7(self.seq_num + 1, self.seq_sent, self.pkt_in[2]) {
                        self.deadline = never();
                        self.seq_num = w;
                        self.set_window();
                        if self.state == State::SendDataRetry {
                            self.retry = 10;
                            self.state = State::SendData;
                        }
                    }
                }
                b'N' => {
                    if self.state == State::SendDataRetry && self.pkt_in[2] & 0x7F == ((self.seq_num + 1) & 0x7F) as u8 {
                        self.deadline = never();
                        if self.count_retry(io) {
                            return;
                        }
                        self.seq_sent = self.seq_num;
                        self.set_window();
                        self.enq_flag = false;
                        return;
                    }
                    if let Some(w) = Self::window7(self.seq_num + 1, self.seq_sent + 1, self.pkt_in[2]) {
                        self.deadline = never();
                        self.seq_num = w - 1;
                        self.seq_sent = self.seq_num;
                        self.set_window();
                        self.enq_flag = false;
                        self.retry = 10;
                        self.state = State::SendDataRetry;
                    }
                }
                b'T' => {
                    if self.enq_flag && self.pkt_in[3] == 0x30 {
                        self.file = None;
                        self.enq_flag = false;
                        self.retry = 10;
                        self.send_vfile(io);
                    } else {
                        self.do_cancel(io);
                    }
                }
                b'P' => {
                    if self.seq_num == 0 {
                        self.deadline = never();
                        if self.state == State::SendDataRetry && self.count_retry(io) {
                            return;
                        }
                        self.seq_sent = 0;
                        self.win_end = self.win_size.min(self.file_end);
                        self.enq_flag = false;
                        if self.state == State::SendData {
                            self.retry = 10;
                            self.state = State::SendDataRetry;
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn send_side(&mut self, data: &[u8], io: &mut XferOut) {
        let mut len = 0usize;
        for &b in data {
            if self.state == State::Close {
                return;
            }
            self.can_flag = b == CAN && self.pkt != Pkt::Cr;
            if b == NAK && self.pkt != Pkt::Cr {
                match self.state {
                    State::SendInit1 => {
                        self.retry = 10;
                        self.send_sinit(io);
                    }
                    State::SendInit2 => {
                        if self.count_retry(io) {
                            return;
                        }
                        self.send_sinit(io);
                    }
                    _ => {}
                }
            }
            if self.state == State::SendEnd {
                if b == ACK {
                    self.success = true;
                    self.close();
                    return;
                }
                self.send_eot(io);
                continue;
            }
            let mut got = false;
            match self.pkt {
                Pkt::Stx => {
                    if b == STX {
                        self.pkt_in[0] = b;
                        len = 1;
                        self.in_count = 1;
                        self.pkt = Pkt::Cr;
                    }
                }
                Pkt::Cr => {
                    let i = self.in_count;
                    self.pkt_in[i] = b;
                    self.in_count += 1;
                    got = b == CR;
                    if got || self.in_count >= 128 {
                        self.pkt = Pkt::Stx;
                    }
                    len = self.in_count;
                }
                _ => self.pkt = Pkt::Stx,
            }
            if got && len >= 5 {
                let sum = self.pkt_in[..len - 2].iter().fold(0u8, |s, x| s.wrapping_add(*x));
                if sum | 0x80 == self.pkt_in[len - 2] {
                    self.response(len, io);
                }
            }
        }
        if self.can_flag && matches!(self.state, State::SendData | State::SendDataRetry) {
            // the receiver cancelled
            self.write(io, &[EOT]);
            self.message = "Quick-VAN: cancelled by the receiver.".into();
            self.close();
            return;
        }
        self.pump(io);
    }

    fn pump(&mut self, io: &mut XferOut) {
        let mut budget = 256;
        while budget > 0 && io.pending() < 256 * 1024 && self.send_vdata(io) {
            budget -= 1;
        }
    }
}

impl Protocol for QuickVan {
    fn start(&mut self, io: &mut XferOut) {
        if self.sending {
            if self.files.is_empty() {
                self.message = "Quick-VAN: no file to send.".into();
                self.close();
                return;
            }
            self.timeout(T_SEND);
        } else {
            self.retry = 10;
            self.send_nak(io);
        }
    }

    fn on_data(&mut self, data: &[u8], io: &mut XferOut) {
        if self.state == State::Close {
            return;
        }
        self.log.received(data);
        if self.sending {
            self.send_side(data, io);
        } else {
            self.read_packets(data, io);
        }
    }

    fn on_tick(&mut self, io: &mut XferOut) {
        if self.state == State::Close {
            return;
        }
        if self.sending {
            self.pump(io);
        }
        if Instant::now() < self.deadline {
            return;
        }
        // QVTimeOutProc()
        if matches!(self.state, State::Cancel | State::RecvEot) {
            self.close();
            return;
        }
        if self.sending {
            self.message = "Quick-VAN: timeout.".into();
            self.do_cancel(io);
            return;
        }
        if self.can_flag {
            self.can_flag = false;
            self.message = "Quick-VAN: cancelled by the sender.".into();
            self.close();
            return;
        }
        if self.state != State::RecvData && self.count_retry(io) {
            self.message = "Quick-VAN: timeout.".into();
            return;
        }
        self.pkt = Pkt::Soh;
        match self.state {
            State::RecvInit1 => self.send_nak(io),
            State::RecvInit2 | State::RecvNext => self.resend(io),
            State::RecvData | State::RecvDataRetry => {
                if self.seq_num == 0 {
                    self.resend(io);
                } else {
                    self.send_vnak(io);
                }
            }
            _ => {}
        }
    }

    fn cancel(&mut self, io: &mut XferOut) {
        self.do_cancel(io);
        if !io.connected() {
            self.close();
        }
    }

    fn finished(&self) -> Option<(bool, String)> {
        (self.state == State::Close).then(|| (self.success, self.message.clone()))
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "Quick-VAN",
            sending: self.sending,
            file_name: self.name.clone(),
            bytes: self.byte_count,
            total: self.file_size,
            packet: if self.sending { self.seq_sent as u64 } else { self.seq_num as u64 },
            mode: "Quick-VAN".into(),
        }
    }

    fn next_deadline(&self) -> Instant {
        self.deadline
    }

    fn on_close(&mut self) {
        if self.state == State::SendEnd {
            self.success = true;
            self.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn batch(win: u16, sizes: &[usize], corrupt: impl FnMut(u8, &mut Vec<u8>)) -> Vec<(Vec<u8>, Vec<u8>)> {
        let dir = temp_dir(&format!("qv{win}{}{}", sizes.len(), sizes[0]));
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let mut files = Vec::new();
        let mut datas = Vec::new();
        for (i, len) in sizes.iter().enumerate() {
            let p = dir.join(format!("q{i}.bin"));
            let d = sample(*len);
            std::fs::write(&p, &d).unwrap();
            let f = File::options().write(true).open(&p).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(1_400_000_000)).unwrap();
            files.push(p);
            datas.push(d);
        }
        let mut s = QuickVan::sender(files, win, ProtoLog::none());
        let mut r = QuickVan::receiver(
            RecvDir {
                dir: out.clone(),
                auto_rename: false,
            },
            win,
            ProtoLog::none(),
        );
        let (rs, rr) = run_pair(&mut s, &mut r, corrupt);
        assert!(rs.0 && rr.0, "{rs:?} {rr:?}");
        assert_eq!(r.received.len(), sizes.len());
        assert_eq!(super::super::ymodem::mtime_of(&out.join("q0.bin")), 1_400_000_000);
        let res = datas
            .into_iter()
            .enumerate()
            .map(|(i, d)| (d, std::fs::read(out.join(format!("q{i}.bin"))).unwrap()))
            .collect();
        let _ = std::fs::remove_dir_all(dir);
        res
    }

    #[test]
    fn files_with_name_size_and_time() {
        for (want, got) in batch(8, &[1, 127, 128, 129, 5000, 40_000], |_, _| {}) {
            assert!(want == got, "{} vs {}", want.len(), got.len());
        }
    }

    #[test]
    fn window_sizes() {
        for win in [1, 2, 31] {
            for (want, got) in batch(win, &[9000], |_, _| {}) {
                assert!(want == got, "window {win}");
            }
        }
    }

    #[test]
    fn damaged_blocks_are_requested_again() {
        let mut n = 0;
        for (want, got) in batch(4, &[30_000], |dir, d| {
            if dir == 0 && d.len() >= 132 {
                n += 1;
                if n == 5 || n == 11 {
                    d[60] ^= 0x10;
                }
            }
        }) {
            assert!(want == got, "{} vs {}", want.len(), got.len());
        }
        assert!(n > 11);
    }
}
