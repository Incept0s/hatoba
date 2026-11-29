//! XMODEM (xmodem.c): checksum, CRC and 1K variants, send and receive.

use super::*;
use std::fs::File;
use std::io::{Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XOpt {
    Checksum,
    Crc,
    Crc1k,
    /// 1K blocks with checksum (unofficial; negotiated, never chosen).
    Cksum1k,
}

impl XOpt {
    pub fn from_ini(s: &str) -> XOpt {
        match s.trim().to_ascii_lowercase().as_str() {
            "crc" => XOpt::Crc,
            "1k" => XOpt::Crc1k,
            _ => XOpt::Checksum,
        }
    }

    pub fn ini(self) -> &'static str {
        match self {
            XOpt::Checksum | XOpt::Cksum1k => "checksum",
            XOpt::Crc => "crc",
            XOpt::Crc1k => "1k",
        }
    }

    fn data_len(self) -> usize {
        match self {
            XOpt::Checksum | XOpt::Crc => 128,
            _ => 1024,
        }
    }

    fn check_len(self) -> usize {
        match self {
            XOpt::Checksum | XOpt::Cksum1k => 1,
            _ => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            XOpt::Checksum => "XMODEM (checksum)",
            XOpt::Crc => "XMODEM (CRC)",
            XOpt::Crc1k => "XMODEM (1k)",
            XOpt::Cksum1k => "XMODEM (1k*)",
        }
    }
}

/// `XmodemTimeouts=init,initCRC,short,long,very long` in seconds.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    pub init: i64,
    pub init_crc: i64,
    pub short: i64,
    pub long: i64,
    pub vlong: i64,
}

impl Timeouts {
    pub fn from_settings(ts: &crate::settings::Settings, key: &str) -> Self {
        let v = ts.ints(key);
        let g = |i: usize, d: i64| v.get(i).copied().filter(|x| *x > 0).unwrap_or(d);
        Self {
            init: g(0, 10),
            init_crc: g(1, 3),
            short: g(2, 10),
            long: g(3, 20),
            vlong: g(4, 60),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    Soh,
    Blk,
    Blk2,
    Data,
}

pub struct Xmodem {
    sending: bool,
    opt: XOpt,
    text: bool,
    path: PathBuf,
    file: Option<File>,
    file_size: u64,
    t: Timeouts,
    rcv_command: String,
    log: ProtoLog,

    nak_c: bool,
    nak_count: i32,
    pkt_num: u8,
    pkt_num_offset: u32,
    pkt_num_sent: u8,
    pkt_in: Vec<u8>,
    pkt_out: Vec<u8>,
    read_mode: ReadMode,
    remaining: usize,
    can_count: u32,
    cr_recv: bool,
    byte_count: u64,
    deadline: Instant,
    result: Option<(bool, String)>,
    tcp: bool,
    started: bool,
}

impl Xmodem {
    fn new(sending: bool, path: PathBuf, opt: XOpt, text: bool, t: Timeouts, log: ProtoLog) -> Self {
        Self {
            sending,
            opt,
            text,
            path,
            file: None,
            file_size: 0,
            t,
            rcv_command: String::new(),
            log,
            nak_c: false,
            nak_count: 0,
            pkt_num: 0,
            pkt_num_offset: 0,
            pkt_num_sent: 0,
            pkt_in: Vec::new(),
            pkt_out: Vec::new(),
            read_mode: ReadMode::Soh,
            remaining: 0,
            can_count: 0,
            cr_recv: false,
            byte_count: 0,
            deadline: never(),
            result: None,
            tcp: false,
            started: false,
        }
    }

    pub fn receiver(path: PathBuf, opt: XOpt, text: bool, t: Timeouts, log: ProtoLog) -> Self {
        Self::new(false, path, opt, text, t, log)
    }

    /// `rcv_command` is typed to the host first (`XmodemRcvCommand`).
    pub fn sender(path: PathBuf, opt: XOpt, t: Timeouts, rcv_command: &str, log: ProtoLog) -> Self {
        let mut x = Self::new(true, path, opt, false, t, log);
        x.rcv_command = rcv_command.to_owned();
        x
    }

    fn write(&mut self, io: &mut XferOut, data: &[u8]) {
        self.log.sent(data);
        io.write(data);
    }

    fn set_timeout(&mut self, s: i64) {
        self.deadline = Instant::now() + secs(s);
    }

    fn short(&self) -> i64 {
        if self.tcp {
            self.t.vlong
        } else {
            self.t.short
        }
    }

    fn long(&self) -> i64 {
        if self.tcp {
            self.t.vlong
        } else {
            self.t.long
        }
    }

    fn finish(&mut self, ok: bool, msg: &str) {
        if self.result.is_none() {
            if let Some(f) = &mut self.file {
                let _ = f.flush();
            }
            self.file = None;
            self.result = Some((ok, msg.to_owned()));
            self.deadline = never();
        }
    }

    fn do_cancel(&mut self, io: &mut XferOut, msg: &str) {
        self.write(io, &CANCEL_SEQ);
        self.finish(false, msg);
    }

    fn send_nak(&mut self, io: &mut XferOut) {
        self.nak_count -= 1;
        if self.nak_count < 0 {
            if self.nak_c {
                // no answer to 'C': fall back to checksum mode
                self.opt = XOpt::Checksum;
                self.nak_c = false;
                self.nak_count = 9;
            } else {
                self.do_cancel(io, "XMODEM: no response from the sender.");
                return;
            }
        }
        let (b, t) = if !self.nak_c {
            let t = if self.pkt_num == 0 && self.pkt_num_offset == 0 {
                self.t.init
            } else {
                self.long()
            };
            (NAK, t)
        } else {
            (b'C', self.t.init_crc)
        };
        self.write(io, &[b]);
        self.read_mode = ReadMode::Soh;
        self.set_timeout(t);
    }

    fn check(&self, pkt: &[u8]) -> u16 {
        let data = &pkt[3..3 + self.opt.data_len()];
        if self.opt.check_len() == 1 {
            data.iter().fold(0u16, |s, &b| s.wrapping_add(b as u16)) & 0xFF
        } else {
            crc16(data)
        }
    }

    fn write_data(&mut self) {
        let dl = self.opt.data_len();
        let mut c = dl;
        if self.text {
            while c > 0 && self.pkt_in[2 + c] == 0x1A {
                c -= 1;
            }
        }
        let data = self.pkt_in[3..3 + c].to_vec();
        let Some(f) = &mut self.file else { return };
        if self.text {
            let mut out = Vec::with_capacity(c + 8);
            for b in data {
                if b == LF && !self.cr_recv {
                    out.push(CR);
                }
                if self.cr_recv && b != LF {
                    out.push(LF);
                }
                self.cr_recv = b == CR;
                out.push(b);
            }
            let _ = f.write_all(&out);
        } else {
            let _ = f.write_all(&data);
        }
        self.byte_count += c as u64;
    }

    /// XReadPacket()
    fn receive(&mut self, data: &[u8], io: &mut XferOut) {
        for (i, &b) in data.iter().enumerate() {
            if self.result.is_some() {
                return;
            }
            match self.read_mode {
                ReadMode::Soh => match b {
                    SOH | STX => {
                        self.pkt_in.clear();
                        self.pkt_in.push(b);
                        self.read_mode = ReadMode::Blk;
                        self.opt = match (b, self.opt) {
                            (SOH, XOpt::Crc1k) => XOpt::Crc,
                            (SOH, XOpt::Cksum1k) => XOpt::Checksum,
                            (STX, XOpt::Crc) => XOpt::Crc1k,
                            (STX, XOpt::Checksum) => XOpt::Cksum1k,
                            (_, o) => o,
                        };
                        self.can_count = 0;
                        let t = self.short();
                        self.set_timeout(t);
                    }
                    EOT => {
                        self.write(io, &[ACK]);
                        self.finish(true, "");
                        return;
                    }
                    CAN => {
                        self.can_count += 1;
                        if self.can_count > 2 {
                            self.finish(false, "XMODEM: cancelled by the sender.");
                            return;
                        }
                    }
                    _ => {
                        // noise: drop what else arrived with it
                        let _ = i;
                        self.can_count = 0;
                        return;
                    }
                },
                ReadMode::Blk => {
                    self.pkt_in.push(b);
                    self.read_mode = ReadMode::Blk2;
                }
                ReadMode::Blk2 => {
                    self.pkt_in.push(b);
                    if b ^ self.pkt_in[1] == 0xFF {
                        self.remaining = self.opt.data_len() + self.opt.check_len();
                        self.read_mode = ReadMode::Data;
                    } else {
                        self.send_nak(io);
                        return;
                    }
                }
                ReadMode::Data => {
                    self.pkt_in.push(b);
                    self.remaining -= 1;
                    if self.remaining == 0 {
                        self.read_mode = ReadMode::Soh;
                        let t = self.long();
                        self.set_timeout(t);
                        if !self.packet_complete(io) {
                            return;
                        }
                    }
                }
            }
        }
    }

    /// Returns false when the rest of the input is to be discarded.
    fn packet_complete(&mut self, io: &mut XferOut) -> bool {
        if self.pkt_in[1] == 0 && self.pkt_num == 0 && self.pkt_num_offset == 0 {
            // block 0 before block 1: not XMODEM data
            self.nak_count = if self.nak_c { 3 } else { 10 };
            self.send_nak(io);
            return false;
        }
        let dl = self.opt.data_len();
        let check = self.check(&self.pkt_in);
        let ok = if self.opt.check_len() == 1 {
            check as u8 == self.pkt_in[dl + 3]
        } else {
            (check >> 8) as u8 == self.pkt_in[dl + 3] && check as u8 == self.pkt_in[dl + 4]
        };
        if !ok {
            self.send_nak(io);
            return false;
        }
        let d = self.pkt_in[1].wrapping_sub(self.pkt_num);
        if d > 1 {
            self.do_cancel(io, "XMODEM: block numbers are out of sequence.");
            return false;
        }
        self.write(io, &[ACK]);
        self.nak_c = false;
        self.nak_count = 10;
        if d == 0 {
            // a repeated block: acknowledged, not written again
            return true;
        }
        self.pkt_num = self.pkt_in[1];
        if self.pkt_num == 0 {
            self.pkt_num_offset += 256;
        }
        self.write_data();
        true
    }

    /// XSendPacket()
    fn send(&mut self, data: &[u8], io: &mut XferOut) {
        let mut send_flag = false;
        let mut c_received = false;
        let first = self.pkt_num == 0 && self.pkt_num_offset == 0 && self.pkt_num_sent == 0;
        for &b in data {
            match b {
                ACK => {
                    if self.file.is_none() && self.pkt_out.first() == Some(&EOT) {
                        self.finish(true, "");
                        return;
                    } else if self.pkt_num_sent == self.pkt_num.wrapping_add(1) {
                        self.pkt_num = self.pkt_num_sent;
                        if self.pkt_num == 0 {
                            self.pkt_num_offset += 256;
                        }
                        send_flag = true;
                    }
                }
                NAK => {
                    if first && !c_received {
                        self.opt = match self.opt {
                            XOpt::Crc => XOpt::Checksum,
                            XOpt::Crc1k => XOpt::Cksum1k,
                            o => o,
                        };
                    }
                    send_flag = true;
                }
                CAN => {
                    self.can_count += 1;
                    if self.can_count > 2 {
                        self.finish(false, "XMODEM: cancelled by the receiver.");
                        return;
                    }
                    continue;
                }
                b'C' => {
                    if first {
                        self.opt = match self.opt {
                            XOpt::Checksum => XOpt::Crc,
                            XOpt::Cksum1k => XOpt::Crc1k,
                            o => o,
                        };
                        send_flag = true;
                        c_received = true;
                    }
                }
                _ => {}
            }
            self.can_count = 0;
        }
        if !send_flag {
            return;
        }
        self.set_timeout(self.t.vlong);
        if self.pkt_num_sent == self.pkt_num {
            // make a new packet
            let dl = self.opt.data_len();
            let mut block = vec![0u8; dl];
            let mut n = 0;
            if let Some(f) = &mut self.file {
                while n < dl {
                    match f.read(&mut block[n..]) {
                        Ok(0) => break,
                        Ok(k) => n += k,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            }
            if n > 0 {
                self.pkt_num_sent = self.pkt_num_sent.wrapping_add(1);
                self.byte_count += n as u64;
                block[n..].fill(0x1A);
                let mut pkt = Vec::with_capacity(dl + 5);
                pkt.push(if dl == 128 { SOH } else { STX });
                pkt.push(self.pkt_num_sent);
                pkt.push(!self.pkt_num_sent);
                pkt.extend_from_slice(&block);
                let check = self.check(&pkt);
                if self.opt.check_len() == 1 {
                    pkt.push(check as u8);
                } else {
                    pkt.push((check >> 8) as u8);
                    pkt.push(check as u8);
                }
                self.pkt_out = pkt;
            } else {
                self.pkt_num_sent = self.pkt_num_sent.wrapping_add(1);
                self.file = None;
                self.pkt_out = vec![EOT];
            }
        }
        let out = self.pkt_out.clone();
        self.write(io, &out);
    }
}

impl Protocol for Xmodem {
    fn start(&mut self, io: &mut XferOut) {
        self.tcp = io.is_tcp();
        self.started = true;
        if self.sending {
            match File::open(&self.path) {
                Ok(f) => {
                    self.file_size = f.metadata().map(|m| m.len()).unwrap_or(0);
                    self.file = Some(f);
                }
                Err(e) => {
                    self.finish(false, &format!("Cannot open file\n{}\n{e}", self.path.display()));
                    return;
                }
            }
            if !self.rcv_command.is_empty() {
                let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let cmd = format!("{} {}\r", self.rcv_command, name);
                self.write(io, cmd.as_bytes());
            }
            self.set_timeout(self.t.vlong);
        } else {
            match File::create(&self.path) {
                Ok(f) => self.file = Some(f),
                Err(e) => {
                    self.finish(false, &format!("Cannot open file\n{}\n{e}", self.path.display()));
                    return;
                }
            }
            if matches!(self.opt, XOpt::Checksum | XOpt::Cksum1k) {
                self.nak_c = false;
                self.nak_count = 10;
            } else {
                self.nak_c = true;
                self.nak_count = 3;
            }
            self.send_nak(io);
        }
    }

    fn on_data(&mut self, data: &[u8], io: &mut XferOut) {
        if self.result.is_some() {
            return;
        }
        self.log.received(data);
        if self.sending {
            self.send(data, io);
        } else {
            self.receive(data, io);
        }
    }

    fn on_tick(&mut self, io: &mut XferOut) {
        if self.result.is_some() || Instant::now() < self.deadline {
            return;
        }
        if self.sending {
            self.finish(false, "XMODEM: timeout.");
        } else {
            self.send_nak(io);
        }
    }

    fn cancel(&mut self, io: &mut XferOut) {
        if self.result.is_none() {
            self.do_cancel(io, "");
        }
    }

    fn finished(&self) -> Option<(bool, String)> {
        self.result.clone()
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "XMODEM",
            sending: self.sending,
            file_name: self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            bytes: self.byte_count,
            total: self.file_size,
            packet: self.pkt_num_offset as u64 + self.pkt_num as u64,
            mode: self.opt.label().to_owned(),
        }
    }

    fn next_deadline(&self) -> Instant {
        self.deadline
    }

    fn on_close(&mut self) {
        // the receiver left right after the EOT without acknowledging it
        if self.sending && self.file.is_none() && self.pkt_out.first() == Some(&EOT) {
            self.finish(true, "");
        }
    }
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

    fn roundtrip(len: usize, send_opt: XOpt, recv_opt: XOpt, corrupt: impl FnMut(u8, &mut Vec<u8>)) -> (Vec<u8>, Vec<u8>, XOpt) {
        let dir = temp_dir(&format!("x{len}{send_opt:?}{recv_opt:?}"));
        let data = sample(len);
        std::fs::write(dir.join("src"), &data).unwrap();
        let mut s = Xmodem::sender(dir.join("src"), send_opt, t(), "", ProtoLog::none());
        let mut r = Xmodem::receiver(dir.join("dst"), recv_opt, false, t(), ProtoLog::none());
        let (rs, rr) = run_pair(&mut s, &mut r, corrupt);
        assert!(rs.0 && rr.0, "{rs:?} {rr:?}");
        let got = std::fs::read(dir.join("dst")).unwrap();
        let opt = s.opt;
        let _ = std::fs::remove_dir_all(dir);
        (data, got, opt)
    }

    #[test]
    fn all_variants_transfer_and_pad() {
        for (so, ro) in [
            (XOpt::Checksum, XOpt::Checksum),
            (XOpt::Crc, XOpt::Crc),
            (XOpt::Crc1k, XOpt::Crc1k),
            (XOpt::Checksum, XOpt::Crc),
            (XOpt::Crc, XOpt::Checksum),
        ] {
            let (data, got, _) = roundtrip(3000, so, ro, |_, _| {});
            // padded to the block size with SUB
            assert_eq!(&got[..data.len()], &data[..], "{so:?}/{ro:?}");
            assert!(got.len() % 128 == 0 && got.len() < data.len() + 1024);
            assert!(got[data.len()..].iter().all(|b| *b == 0x1A));
        }
    }

    #[test]
    fn negotiation_follows_the_receiver() {
        // receiver asks with 'C': a checksum sender switches to CRC
        let (_, _, opt) = roundtrip(500, XOpt::Checksum, XOpt::Crc, |_, _| {});
        assert_eq!(opt, XOpt::Crc);
        let (_, _, opt) = roundtrip(500, XOpt::Crc1k, XOpt::Checksum, |_, _| {});
        assert_eq!(opt, XOpt::Cksum1k);
    }

    #[test]
    fn corrupted_blocks_are_resent() {
        let mut n = 0;
        let (data, got, _) = roundtrip(4000, XOpt::Crc, XOpt::Crc, |dir, d| {
            if dir == 0 && d.len() > 100 {
                n += 1;
                if n == 3 || n == 7 {
                    d[50] ^= 0x55;
                }
            }
        });
        assert_eq!(&got[..data.len()], &data[..]);
        assert!(n > 7);
    }

    #[test]
    fn text_mode_strips_padding() {
        let dir = temp_dir("xtext");
        std::fs::write(dir.join("src"), b"line1\r\nline2\nend").unwrap();
        let mut s = Xmodem::sender(dir.join("src"), XOpt::Crc, t(), "", ProtoLog::none());
        let mut r = Xmodem::receiver(dir.join("dst"), XOpt::Crc, true, t(), ProtoLog::none());
        let (rs, rr) = run_pair(&mut s, &mut r, |_, _| {});
        assert!(rs.0 && rr.0);
        assert_eq!(std::fs::read(dir.join("dst")).unwrap(), b"line1\r\nline2\r\nend");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_and_receive_command() {
        let dir = temp_dir("xcan");
        std::fs::write(dir.join("f.bin"), sample(2000)).unwrap();
        let mut s = Xmodem::sender(dir.join("f.bin"), XOpt::Crc, t(), "rx", ProtoLog::none());
        let mut out = Vec::new();
        s.start(&mut XferOut::to_sink(&mut out));
        assert_eq!(out, b"rx f.bin\r");
        s.on_data(&[CAN, CAN, CAN], &mut XferOut::to_sink(&mut out));
        assert_eq!(s.finished().map(|r| r.0), Some(false));
        let mut r = Xmodem::receiver(dir.join("dst"), XOpt::Checksum, false, t(), ProtoLog::none());
        let mut out = Vec::new();
        r.start(&mut XferOut::to_sink(&mut out));
        assert_eq!(out, [NAK]);
        out.clear();
        r.cancel(&mut XferOut::to_sink(&mut out));
        assert_eq!(out, CANCEL_SEQ);
        let _ = std::fs::remove_dir_all(dir);
    }
}
