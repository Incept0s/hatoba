//! CompuServe B-Plus (bplus.c).  Tera Term is the terminal side of the
//! protocol: the host starts the dialogue with ENQ, sends its transport
//! parameters and then asks for a download ('D') or an upload ('U').

use super::*;
use std::fs::File;
use std::io::{Read, Write};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BpMode {
    Send,
    Receive,
    /// Started by the `DLE B` the terminal saw (BPAuto).
    Auto,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Init,
    RecvFile,
    RecvData,
    SendFile,
    SendData,
    SendClose,
    Failure,
    Close,
    AutoFile,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pkt {
    GetDle,
    DleSeen,
    GetData,
    GetCheck,
}

pub struct BPlus {
    mode: BpMode,
    state: State,
    pkt: Pkt,
    send_path: Option<PathBuf>,
    dir: RecvDir,
    log: ProtoLog,
    ctl_esc: bool,
    max_bs: u8,
    timeout: i64,

    q: [u8; 8],
    cm: u8,
    pkt_num: u8,
    pkt_num_sent: u8,
    pkt_num_offset: u32,
    pkt_out: Vec<u8>,
    /// A packet is waiting for its acknowledgement.
    out_pending: bool,
    pkt_size: usize,
    pkt_in: Vec<u8>,
    quoted: bool,
    check: u32,
    check_calc: u32,
    check_count: i32,
    enq_sent: bool,

    file: Option<File>,
    name: String,
    path: PathBuf,
    file_size: u64,
    byte_count: u64,
    deadline: Instant,
    success: bool,
    message: String,
    pub received: Vec<PathBuf>,
}

impl BPlus {
    pub fn new(mode: BpMode, send_path: Option<PathBuf>, dir: RecvDir, ctl_esc: bool, baud: u32, log: ProtoLog) -> Self {
        let max_bs = match baud {
            0 => 16,
            1..=300 => 1,
            301..=600 => 2,
            601..=1200 => 4,
            1201..=2400 => 8,
            _ => 16,
        };
        Self {
            mode,
            state: State::Init,
            pkt: Pkt::GetDle,
            send_path,
            dir,
            log,
            ctl_esc,
            max_bs,
            timeout: if baud > 0 && baud <= 110 { 20 } else { 10 },
            q: [0xFF; 8],
            cm: 0,
            pkt_num: 0,
            pkt_num_sent: 0,
            pkt_num_offset: 0,
            pkt_out: Vec::new(),
            out_pending: false,
            pkt_size: 512,
            pkt_in: Vec::new(),
            quoted: false,
            check: 0,
            check_calc: 0,
            check_count: 0,
            enq_sent: false,
            file: None,
            name: String::new(),
            path: PathBuf::new(),
            file_size: 0,
            byte_count: 0,
            deadline: never(),
            success: false,
            message: String::new(),
            received: Vec::new(),
        }
    }

    fn write(&mut self, io: &mut XferOut, data: &[u8]) {
        self.log.sent(data);
        io.write(data);
    }

    fn arm(&mut self) {
        self.deadline = if self.timeout > 0 { Instant::now() + secs(self.timeout) } else { never() };
    }

    fn open_send_file(&mut self) -> bool {
        if self.file.is_some() {
            return true;
        }
        let Some(path) = self.send_path.clone() else { return false };
        match File::open(&path) {
            Ok(f) => {
                self.file_size = f.metadata().map(|m| m.len()).unwrap_or(0);
                self.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.file = Some(f);
                true
            }
            Err(_) => false,
        }
    }

    fn update_check(&mut self, b: u8) {
        match self.cm {
            0 => {
                let mut w = (self.check_calc & 0xFFFF) << 1;
                if w > 0xFF {
                    w = (w & 0xFF) + 1;
                }
                w += b as u32;
                if w > 0xFF {
                    w = (w & 0xFF) + 1;
                }
                self.check_calc = w;
            }
            1 => self.check_calc = update_crc16(b, self.check_calc as u16) as u32,
            _ => self.check_calc = 0,
        }
    }

    fn send_ack(&mut self, io: &mut XferOut) {
        if self.state != State::Failure && self.state != State::Close {
            let t = [DLE, self.pkt_num % 10 + 0x30];
            self.write(io, &t);
        }
        self.pkt = Pkt::GetDle;
    }

    fn send_nak(&mut self, io: &mut XferOut) {
        if self.state != State::Failure && self.state != State::Close {
            self.write(io, &[NAK]);
        }
        self.pkt = Pkt::GetDle;
    }

    /// Append a byte to the packet body, quoting it when the mask says so.
    fn put1(&self, out: &mut Vec<u8>, b: u8) {
        let mq = 0x80u8 >> (b % 8);
        let (iq, mq) = if b <= 0x1F {
            ((b / 8) as usize, mq)
        } else if (0x80..=0x9F).contains(&b) {
            ((b / 8 - 12) as usize, mq)
        } else {
            (0, 0)
        };
        if mq & self.q[iq] != 0 {
            out.push(DLE);
            out.push(if b <= 0x1F { b + 0x40 } else { b - 0x20 });
        } else {
            out.push(b);
        }
    }

    /// Frame `body` (already quoted) as packet `kind` and send it.
    fn make_packet(&mut self, io: &mut XferOut, kind: u8, body: &[u8]) {
        self.pkt_num_sent = (self.pkt_num + 1) % 10;
        let mut p = vec![DLE, b'B', self.pkt_num_sent + 0x30, kind];
        p.extend_from_slice(body);
        p.push(ETX);
        self.check_calc = if self.cm == 1 { 0xFFFF } else { 0 };
        let mut qflag = false;
        let span = p[2..].to_vec();
        for mut b in span {
            if b == DLE {
                qflag = true;
                continue;
            }
            if qflag {
                if (0x40..=0x5F).contains(&b) {
                    b -= 0x40;
                } else if (0x60..=0x7F).contains(&b) {
                    b += 0x20;
                }
                qflag = false;
            }
            self.update_check(b);
        }
        let mut tail = Vec::new();
        if self.cm == 1 {
            self.put1(&mut tail, (self.check_calc >> 8) as u8);
            self.put1(&mut tail, self.check_calc as u8);
        } else {
            self.put1(&mut tail, self.check_calc as u8);
        }
        p.extend_from_slice(&tail);
        self.pkt_out = p.clone();
        self.out_pending = true;
        self.write(io, &p);
        self.pkt = Pkt::GetDle;
        self.arm();
    }

    fn send_failure(&mut self, io: &mut XferOut, code: u8) {
        let mut body = Vec::new();
        self.put1(&mut body, code);
        self.make_packet(io, b'F', &body);
        self.state = State::Failure;
    }

    /// Answer the host's transport parameters.
    fn send_init(&mut self, io: &mut XferOut) {
        let d = self.pkt_in.clone();
        let g = |i: usize| d.get(i + 1).copied().unwrap_or(0);
        let (ws, mut bs, mut cm, dq) = (g(1), g(3), g(4), g(5));
        let _ = ws;
        let wr = g(2);
        let fi = g(17);
        let mut q = [0u8; 8];
        for (i, item) in q.iter_mut().enumerate() {
            *item = g(7 + i);
        }
        if bs == 0 {
            bs = 4;
        }
        if bs > self.max_bs {
            bs = self.max_bs;
        }
        if cm > 1 {
            cm = 1;
        }
        if d.len() < 7 {
            q[0] = 0x14;
            q[2] = 0xD4;
            match dq {
                1 => {}
                2 => q[6] = 0x50,
                3 => q = [0xFF; 8],
                _ => q[0] = 0x94,
            }
        }
        if self.ctl_esc {
            q = [0xFF; 8];
        } else {
            q[0] |= 0x14;
            q[1] |= 0x04;
            q[2] |= 0xD4;
        }
        // the answer itself is sent with everything quoted
        self.q = [0xFF; 8];
        let mut body = Vec::new();
        for b in [0, wr, bs, cm, dq, 0] {
            self.put1(&mut body, b);
        }
        for b in q {
            self.put1(&mut body, b);
        }
        for b in [0, 0, fi] {
            self.put1(&mut body, b);
        }
        self.make_packet(io, b'+', &body);
        self.pkt_size = bs as usize * 128;
        self.cm = cm;
        self.q = q;
    }

    fn send_n_packet(&mut self, io: &mut XferOut) {
        let mut body = Vec::with_capacity(self.pkt_size + 16);
        let mut one = [0u8; 1];
        // the size limit counts the quoted form, as the original does
        while body.len() < self.pkt_size - 1 {
            let n = self.file.as_mut().map(|f| f.read(&mut one).unwrap_or(0)).unwrap_or(0);
            if n == 0 {
                self.file = None;
                break;
            }
            self.put1(&mut body, one[0]);
            self.byte_count += 1;
        }
        self.make_packet(io, b'N', &body);
    }

    fn send_tc_packet(&mut self, io: &mut XferOut) {
        let mut body = Vec::new();
        self.put1(&mut body, b'C');
        self.make_packet(io, b'T', &body);
        self.state = State::SendClose;
    }

    fn close(&mut self, ok: bool, msg: &str) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        self.success = ok;
        if !msg.is_empty() {
            self.message = msg.to_owned();
        }
        self.state = State::Close;
        self.deadline = never();
    }

    fn parse_t_packet(&mut self, io: &mut XferOut) {
        match self.pkt_in.get(2).copied() {
            Some(b'C') => {
                if self.file.take().is_some() && self.mode != BpMode::Send {
                    self.received.push(self.path.clone());
                }
                self.close(true, "");
            }
            Some(b'D') => {
                if self.state != State::RecvFile && self.state != State::AutoFile {
                    self.send_failure(io, b'E');
                    return;
                }
                self.mode = BpMode::Receive;
                self.state = State::RecvFile;
                let name: Vec<u8> = self.pkt_in.get(4..).unwrap_or(&[]).iter().copied().take(80).collect();
                self.name = String::from_utf8_lossy(&name).trim_end_matches('\0').to_owned();
                self.path = self.dir.path_for(&self.name);
                match File::create(&self.path) {
                    Ok(f) => {
                        self.file = Some(f);
                        self.byte_count = 0;
                        self.file_size = 0;
                    }
                    Err(_) => self.send_failure(io, b'E'),
                }
            }
            Some(b'I') => {
                self.file_size = 0;
                for &b in self.pkt_in.get(5..).unwrap_or(&[]) {
                    if b.is_ascii_digit() {
                        self.file_size = self.file_size * 10 + (b - b'0') as u64;
                    } else {
                        break;
                    }
                }
            }
            Some(b'U') => {
                if self.state != State::SendFile && self.state != State::AutoFile {
                    self.send_failure(io, b'E');
                    return;
                }
                self.mode = BpMode::Send;
                if self.file.is_none() {
                    // the host names the file it wants
                    let name: Vec<u8> = self.pkt_in.get(4..).unwrap_or(&[]).iter().copied().take(80).collect();
                    let name = String::from_utf8_lossy(&name).trim_end_matches('\0').to_owned();
                    if self.send_path.is_none() {
                        self.send_path = Some(self.dir.dir.join(crate::util::sanitize_filename(&name, '_')));
                    }
                    if !self.open_send_file() {
                        self.send_failure(io, b'E');
                        return;
                    }
                }
                self.byte_count = 0;
                self.state = State::SendData;
                self.send_n_packet(io);
            }
            _ => {}
        }
    }

    fn parse_packet(&mut self, io: &mut XferOut) {
        match self.pkt_in.get(1).copied() {
            Some(b'+') => {
                if self.state == State::Init {
                    self.send_init(io);
                } else {
                    self.send_failure(io, b'E');
                }
            }
            Some(b'F') => self.close(false, "B-Plus: transfer failure."),
            Some(b'N') => {
                if self.state == State::RecvFile && self.file.is_some() {
                    self.state = State::RecvData;
                } else if self.state != State::RecvData {
                    self.send_failure(io, b'E');
                    return;
                }
                let data = self.pkt_in[2..].to_vec();
                if let Some(f) = &mut self.file {
                    let _ = f.write_all(&data);
                }
                self.byte_count += data.len() as u64;
            }
            Some(b'T') => self.parse_t_packet(io),
            _ => {}
        }
    }

    fn check_packet(&mut self, io: &mut XferOut) {
        if self.check != self.check_calc {
            self.send_nak(io);
            return;
        }
        if (self.pkt_num + 1) % 10 + 0x30 != self.pkt_in[0] {
            self.send_nak(io);
            return;
        }
        self.pkt_num += 1;
        if self.pkt_num == 10 {
            self.pkt_num = 0;
            self.pkt_num_offset += 10;
        }
        if self.pkt_in.get(1) != Some(&b'+') {
            self.send_ack(io);
        }
        self.parse_packet(io);
    }

    fn parse_ack(&mut self, b: u8, io: &mut XferOut) {
        let b = (b - 0x30) % 10;
        if self.enq_sent {
            self.deadline = never();
            self.enq_sent = false;
            if self.out_pending && b == self.pkt_num {
                // the last packet did not arrive: again
                let p = self.pkt_out.clone();
                self.write(io, &p);
                self.arm();
                return;
            }
        }
        if !self.out_pending {
            return;
        }
        if b == self.pkt_num_sent {
            self.out_pending = false;
        } else {
            return;
        }
        self.deadline = never();
        self.pkt_num = b;
        if b == 0 {
            self.pkt_num_offset += 10;
        }
        match self.state {
            State::Init => {
                self.state = match self.mode {
                    BpMode::Send => State::SendFile,
                    BpMode::Receive => State::RecvFile,
                    BpMode::Auto => State::AutoFile,
                };
            }
            State::SendData => {
                if self.file.is_some() {
                    self.send_n_packet(io);
                } else {
                    self.send_tc_packet(io);
                }
            }
            State::SendClose => self.close(true, ""),
            State::Failure => self.close(false, "B-Plus: transfer failure."),
            _ => {}
        }
    }

    fn dequote(b: u8) -> u8 {
        if (0x40..=0x5F).contains(&b) {
            b - 0x40
        } else if (0x60..=0x7F).contains(&b) {
            b + 0x20
        } else {
            b
        }
    }
}

impl Protocol for BPlus {
    fn start(&mut self, _io: &mut XferOut) {
        if self.mode == BpMode::Send {
            self.open_send_file();
        }
        if self.mode == BpMode::Auto {
            // the terminal consumed "DLE B": continue inside that packet
            self.pkt_in.clear();
            self.quoted = false;
            self.pkt = Pkt::GetData;
            self.check_calc = 0;
            self.check_count = 1;
        }
        self.arm();
    }

    fn on_data(&mut self, data: &[u8], io: &mut XferOut) {
        self.log.received(data);
        for &b in data {
            if self.state == State::Close {
                return;
            }
            match self.pkt {
                Pkt::GetDle => match b {
                    ETX => self.send_nak(io),
                    ENQ => {
                        if self.state == State::Init {
                            self.write(io, b"\x10++\x100");
                        } else {
                            self.send_ack(io);
                        }
                    }
                    DLE => self.pkt = Pkt::DleSeen,
                    NAK => {
                        self.write(io, &[ENQ, ENQ]);
                        self.arm();
                        self.enq_sent = true;
                    }
                    _ => {}
                },
                Pkt::DleSeen => match b {
                    ENQ => {
                        self.send_ack(io);
                        self.pkt = Pkt::GetDle;
                    }
                    0x3B => self.pkt = Pkt::GetDle,
                    b'B' => {
                        self.pkt_in.clear();
                        self.quoted = false;
                        self.pkt = Pkt::GetData;
                        if self.cm == 1 {
                            self.check_calc = 0xFFFF;
                            self.check_count = 2;
                        } else {
                            self.check_calc = 0;
                            self.check_count = 1;
                        }
                    }
                    b'0'..=b'9' => {
                        self.pkt = Pkt::GetDle;
                        self.parse_ack(b, io);
                    }
                    _ => self.pkt = Pkt::GetDle,
                },
                Pkt::GetData => match b {
                    ETX => {
                        self.update_check(b);
                        self.quoted = false;
                        self.check = 0;
                        self.pkt = Pkt::GetCheck;
                    }
                    ENQ => {
                        self.send_ack(io);
                        self.pkt = Pkt::GetDle;
                    }
                    DLE => self.quoted = true,
                    _ => {
                        let v = if self.quoted { Self::dequote(b) } else { b };
                        self.quoted = false;
                        if self.pkt_in.len() < 2066 {
                            self.update_check(v);
                            self.pkt_in.push(v);
                        }
                    }
                },
                Pkt::GetCheck => match b {
                    DLE => self.quoted = true,
                    _ => {
                        let v = if self.quoted { Self::dequote(b) } else { b };
                        self.quoted = false;
                        self.check = (self.check << 8) + v as u32;
                        self.check_count -= 1;
                        if self.check_count <= 0 {
                            self.pkt = Pkt::GetDle;
                            if self.pkt_in.len() >= 2 {
                                self.check_packet(io);
                            } else {
                                self.send_nak(io);
                            }
                        }
                    }
                },
            }
        }
    }

    fn on_tick(&mut self, io: &mut XferOut) {
        if self.state != State::Close && Instant::now() >= self.deadline {
            self.write(io, &[ENQ, ENQ]);
            self.arm();
            self.enq_sent = true;
        }
    }

    fn cancel(&mut self, io: &mut XferOut) {
        if self.state != State::Failure && self.state != State::Close {
            self.send_failure(io, b'A');
        }
        self.close(false, "");
    }

    fn finished(&self) -> Option<(bool, String)> {
        (self.state == State::Close).then(|| (self.success, self.message.clone()))
    }

    fn progress(&self) -> Progress {
        Progress {
            protocol: "B-Plus",
            sending: self.mode == BpMode::Send,
            file_name: self.name.clone(),
            bytes: self.byte_count,
            total: self.file_size,
            packet: self.pkt_num_offset as u64 + self.pkt_num as u64,
            mode: "B-Plus".into(),
        }
    }

    fn next_deadline(&self) -> Instant {
        self.deadline
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    /// The host side, just enough of it to drive the terminal side.
    struct Host {
        seq: u8,
        out: Vec<u8>,
    }

    impl Host {
        fn packet(&mut self, kind: u8, body: &[u8]) -> Vec<u8> {
            self.seq = (self.seq + 1) % 10;
            let mut raw = vec![self.seq + 0x30, kind];
            raw.extend_from_slice(body);
            raw.push(ETX);
            // standard checksum over the unquoted bytes
            let mut c: u32 = 0;
            for &b in &raw {
                c <<= 1;
                if c > 0xFF {
                    c = (c & 0xFF) + 1;
                }
                c += b as u32;
                if c > 0xFF {
                    c = (c & 0xFF) + 1;
                }
            }
            let mut p = vec![DLE, b'B'];
            for &b in &raw[..raw.len() - 1] {
                if b < 0x20 {
                    p.push(DLE);
                    p.push(b + 0x40);
                } else if (0x80..=0x9F).contains(&b) {
                    p.push(DLE);
                    p.push(b - 0x20);
                } else {
                    p.push(b);
                }
            }
            p.push(ETX);
            let c = c as u8;
            if c < 0x20 {
                p.push(DLE);
                p.push(c + 0x40);
            } else if (0x80..=0x9F).contains(&c) {
                p.push(DLE);
                p.push(c - 0x20);
            } else {
                p.push(c);
            }
            p
        }

        /// Split what the terminal sent into packets (type, unquoted body).
        fn read(&mut self, input: &[u8]) -> Vec<(u8, u8, Vec<u8>)> {
            self.out.extend_from_slice(input);
            let mut pkts = Vec::new();
            loop {
                let Some(start) = self.out.windows(2).position(|w| w == [DLE, b'B']) else { break };
                let mut body = Vec::new();
                let mut i = start + 2;
                let mut done = None;
                while i < self.out.len() {
                    let b = self.out[i];
                    if b == ETX {
                        // one check byte, possibly quoted
                        let need = if self.out.get(i + 1) == Some(&DLE) { 3 } else { 2 };
                        if i + need <= self.out.len() {
                            done = Some(i + need);
                        }
                        break;
                    } else if b == DLE {
                        if let Some(&n) = self.out.get(i + 1) {
                            body.push(BPlus::dequote(n));
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    body.push(b);
                    i += 1;
                }
                let Some(end) = done else { break };
                self.out.drain(..end);
                if body.len() >= 2 {
                    pkts.push((body[0], body[1], body[2..].to_vec()));
                }
            }
            pkts
        }
    }

    fn feed(bp: &mut BPlus, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        bp.on_data(data, &mut XferOut::to_sink(&mut out));
        out
    }

    #[test]
    fn download_from_host() {
        let dir = temp_dir("bpd");
        let data = sample(3000);
        let rd = RecvDir {
            dir: dir.clone(),
            auto_rename: false,
        };
        let mut bp = BPlus::new(BpMode::Receive, None, rd, false, 0, ProtoLog::none());
        let mut out = Vec::new();
        bp.start(&mut XferOut::to_sink(&mut out));
        let mut host = Host { seq: 0, out: Vec::new() };
        // ENQ: the terminal identifies itself as B-Plus capable
        assert_eq!(feed(&mut bp, &[ENQ]), b"\x10++\x100");
        // transport parameters; the reply is a '+' packet we acknowledge
        let p = host.packet(b'+', &[1, 1, 8, 0, 1, 0]);
        let reply = feed(&mut bp, &p);
        let pk = host.read(&reply);
        assert_eq!(pk.len(), 1);
        assert_eq!((pk[0].0, pk[0].1), (b'2', b'+'));
        assert_eq!(pk[0].2[2], 8); // block size accepted
        // both directions share one sequence: the host continues after 2
        assert!(feed(&mut bp, &[DLE, b'2']).is_empty());
        host.seq = 2;
        // download request, then the data in two blocks, then close
        let mut body = b"DBhello.bin".to_vec();
        body.push(0);
        let p = host.packet(b'T', &body);
        assert_eq!(feed(&mut bp, &p), [DLE, b'3']);
        let p = host.packet(b'N', &data[..1000]);
        assert_eq!(feed(&mut bp, &p), [DLE, b'4']);
        // a damaged block is refused and accepted when repeated
        let mut bad = host.packet(b'N', &data[1000..]);
        let good = bad.clone();
        let k = bad.len() / 2;
        bad[k] ^= 1;
        assert_eq!(feed(&mut bp, &bad), [NAK]);
        assert_eq!(feed(&mut bp, &good), [DLE, b'5']);
        let p = host.packet(b'T', b"C");
        assert_eq!(feed(&mut bp, &p), [DLE, b'6']);
        assert_eq!(bp.finished(), Some((true, String::new())));
        assert!(std::fs::read(dir.join("hello.bin")).unwrap() == data);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn upload_to_host() {
        let dir = temp_dir("bpu");
        let data = sample(2500);
        std::fs::write(dir.join("up.bin"), &data).unwrap();
        let rd = RecvDir {
            dir: dir.clone(),
            auto_rename: false,
        };
        let mut bp = BPlus::new(BpMode::Send, Some(dir.join("up.bin")), rd, false, 0, ProtoLog::none());
        let mut out = Vec::new();
        bp.start(&mut XferOut::to_sink(&mut out));
        let mut host = Host { seq: 0, out: Vec::new() };
        feed(&mut bp, &[ENQ]);
        let p = host.packet(b'+', &[1, 1, 4, 0, 1, 0]);
        let reply = feed(&mut bp, &p);
        assert_eq!(host.read(&reply).len(), 1);
        feed(&mut bp, &[DLE, b'2']);
        host.seq = 2;
        let p = host.packet(b'T', b"UBup.bin");
        let mut reply = feed(&mut bp, &p);
        assert_eq!(&reply[..2], [DLE, b'3']);
        let mut got = Vec::new();
        let mut closed = false;
        for _ in 0..200 {
            let pk = host.read(&reply);
            reply.clear();
            if pk.is_empty() {
                break;
            }
            for (seq, kind, body) in pk {
                match kind {
                    b'N' => got.extend_from_slice(&body),
                    b'T' => closed = body == b"C",
                    _ => {}
                }
                reply = feed(&mut bp, &[DLE, seq]);
            }
            if bp.finished().is_some() {
                break;
            }
        }
        assert!(closed);
        assert_eq!(bp.finished(), Some((true, String::new())));
        assert!(got == data, "{} vs {}", got.len(), data.len());
        let _ = std::fs::remove_dir_all(dir);
    }
}
