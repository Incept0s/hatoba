//! Telnet protocol (telnet.c): option negotiation after RFC 1143 and the
//! filter that separates commands from data.

use super::Shared;
use std::io::Write;
use std::sync::atomic::Ordering;

pub const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const AYT: u8 = 246;
const BREAK: u8 = 243;
const NOP: u8 = 241;
const SE: u8 = 240;

pub const BINARY: u8 = 0;
pub const ECHO: u8 = 1;
pub const SGA: u8 = 3;
pub const TERMTYPE: u8 = 24;
pub const NAWS: u8 = 31;
pub const TERMSPEED: u8 = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    No,
    Yes,
    WantNo,
    WantYes,
}

#[derive(Clone, Copy, Debug)]
struct Opt {
    accept: bool,
    status: St,
    /// A request for the opposite state is queued.
    opposite: bool,
}

impl Default for Opt {
    fn default() -> Self {
        Self {
            accept: false,
            status: St::No,
            opposite: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rx {
    Data,
    Iac,
    Will,
    Wont,
    Do,
    Dont,
    Sb,
    SbIac,
}

pub struct Telnet {
    my: [Opt; 256],
    his: [Opt; 256],
    rx: Rx,
    sub: Vec<u8>,
    cr_flag: bool,
    pub win: (u16, u16),
    pub term_type: String,
    pub speed: u32,
    /// Bytes to send to the peer (negotiation answers).
    pub out: Vec<u8>,
    log: Option<std::fs::File>,
    pub echo_changed: Option<bool>,
}

impl Telnet {
    pub fn new(cols: usize, rows: usize, term_type: &str, speed: u32, log: Option<std::fs::File>) -> Self {
        let mut t = Self {
            my: [Opt::default(); 256],
            his: [Opt::default(); 256],
            rx: Rx::Data,
            sub: Vec::new(),
            cr_flag: false,
            win: (cols as u16, rows as u16),
            term_type: term_type.to_owned(),
            speed,
            out: Vec::new(),
            log,
            echo_changed: None,
        };
        for o in [BINARY, SGA, TERMTYPE, TERMSPEED, NAWS] {
            t.my[o as usize].accept = true;
        }
        for o in [BINARY, SGA, ECHO, NAWS] {
            t.his[o as usize].accept = true;
        }
        t
    }

    fn log(&mut self, dir: &str, cmd: u8, opt: u8) {
        if let Some(f) = &mut self.log {
            let c = match cmd {
                DO => "DO",
                DONT => "DONT",
                WILL => "WILL",
                WONT => "WONT",
                SB => "SB",
                _ => "?",
            };
            let o = match opt {
                BINARY => "BINARY".to_owned(),
                ECHO => "ECHO".to_owned(),
                SGA => "SGA".to_owned(),
                TERMTYPE => "TERMTYPE".to_owned(),
                NAWS => "NAWS".to_owned(),
                TERMSPEED => "TERMSPEED".to_owned(),
                n => n.to_string(),
            };
            let _ = writeln!(f, "{dir} IAC {c} {o}");
        }
    }

    fn send(&mut self, cmd: u8, opt: u8) {
        self.out.extend_from_slice(&[IAC, cmd, opt]);
        self.log(">", cmd, opt);
    }

    /// Actively open the negotiation (connection to the telnet port).
    pub fn start(&mut self, tel_echo_local: Option<bool>, tel_bin: bool) {
        self.enable_my(TERMTYPE);
        self.enable_his(SGA);
        self.enable_my(SGA);
        match tel_echo_local {
            Some(true) => self.disable_his(ECHO),
            _ => self.enable_his(ECHO),
        }
        self.enable_my(NAWS);
        if tel_bin {
            self.enable_my(BINARY);
            self.enable_his(BINARY);
        }
        self.enable_my(TERMSPEED);
    }

    pub fn enable_his(&mut self, o: u8) {
        let h = &mut self.his[o as usize];
        match h.status {
            St::No => {
                h.status = St::WantYes;
                self.send(DO, o);
            }
            St::WantNo => h.opposite = true,
            St::WantYes => h.opposite = false,
            St::Yes => {}
        }
    }

    pub fn disable_his(&mut self, o: u8) {
        let h = &mut self.his[o as usize];
        match h.status {
            St::Yes => {
                h.status = St::WantNo;
                self.send(DONT, o);
            }
            St::WantNo => h.opposite = false,
            St::WantYes => h.opposite = true,
            St::No => {}
        }
    }

    pub fn enable_my(&mut self, o: u8) {
        let m = &mut self.my[o as usize];
        match m.status {
            St::No => {
                m.status = St::WantYes;
                self.send(WILL, o);
            }
            St::WantNo => m.opposite = true,
            St::WantYes => m.opposite = false,
            St::Yes => {}
        }
    }

    fn his_state_changed(&mut self, o: u8, shared: &Shared) {
        let on = self.his[o as usize].status == St::Yes;
        match o {
            ECHO => {
                self.echo_changed = Some(on);
                self.update_line_mode(shared);
            }
            SGA => self.update_line_mode(shared),
            BINARY => shared.tel_bin_recv.store(on, Ordering::SeqCst),
            _ => {}
        }
    }

    fn my_state_changed(&mut self, o: u8, shared: &Shared) {
        let on = self.my[o as usize].status == St::Yes;
        match o {
            BINARY => shared.tel_bin_send.store(on, Ordering::SeqCst),
            NAWS => {
                if on {
                    self.send_win_size();
                }
            }
            SGA => self.update_line_mode(shared),
            _ => {}
        }
    }

    fn update_line_mode(&self, shared: &Shared) {
        let char_mode =
            self.his[ECHO as usize].status == St::Yes || self.his[SGA as usize].status == St::Yes;
        shared.tel_line_mode.store(!char_mode, Ordering::SeqCst);
    }

    fn recv_will(&mut self, o: u8, shared: &Shared) {
        self.log("<", WILL, o);
        let h = self.his[o as usize];
        match h.status {
            St::No => {
                if h.accept {
                    self.his[o as usize].status = St::Yes;
                    self.send(DO, o);
                } else {
                    self.send(DONT, o);
                }
            }
            St::WantNo => {
                self.his[o as usize].status = if h.opposite { St::Yes } else { St::No };
                self.his[o as usize].opposite = false;
            }
            St::WantYes => {
                if h.opposite {
                    self.his[o as usize].status = St::WantNo;
                    self.his[o as usize].opposite = false;
                    self.send(DONT, o);
                } else {
                    self.his[o as usize].status = St::Yes;
                }
            }
            St::Yes => {}
        }
        self.his_state_changed(o, shared);
    }

    fn recv_wont(&mut self, o: u8, shared: &Shared) {
        self.log("<", WONT, o);
        let h = self.his[o as usize];
        match h.status {
            St::Yes => {
                self.his[o as usize].status = St::No;
                self.send(DONT, o);
            }
            St::WantNo => {
                if h.opposite {
                    self.his[o as usize].status = St::WantYes;
                    self.his[o as usize].opposite = false;
                    self.send(DO, o);
                } else {
                    self.his[o as usize].status = St::No;
                }
            }
            St::WantYes => {
                self.his[o as usize].status = St::No;
                self.his[o as usize].opposite = false;
            }
            St::No => {}
        }
        self.his_state_changed(o, shared);
    }

    fn recv_do(&mut self, o: u8, shared: &Shared) {
        self.log("<", DO, o);
        let m = self.my[o as usize];
        match m.status {
            St::No => {
                if m.accept {
                    self.my[o as usize].status = St::Yes;
                    self.send(WILL, o);
                } else {
                    self.send(WONT, o);
                }
            }
            St::WantNo => {
                self.my[o as usize].status = if m.opposite { St::Yes } else { St::No };
                self.my[o as usize].opposite = false;
            }
            St::WantYes => {
                if m.opposite {
                    self.my[o as usize].status = St::WantNo;
                    self.my[o as usize].opposite = false;
                    self.send(WONT, o);
                } else {
                    self.my[o as usize].status = St::Yes;
                }
            }
            St::Yes => {}
        }
        self.my_state_changed(o, shared);
    }

    fn recv_dont(&mut self, o: u8, shared: &Shared) {
        self.log("<", DONT, o);
        let m = self.my[o as usize];
        match m.status {
            St::Yes => {
                self.my[o as usize].status = St::No;
                self.send(WONT, o);
            }
            St::WantNo => {
                if m.opposite {
                    self.my[o as usize].status = St::WantYes;
                    self.my[o as usize].opposite = false;
                    self.send(WILL, o);
                } else {
                    self.my[o as usize].status = St::No;
                }
            }
            St::WantYes => {
                self.my[o as usize].status = St::No;
                self.my[o as usize].opposite = false;
            }
            St::No => {}
        }
        self.my_state_changed(o, shared);
    }

    fn send_win_size(&mut self) {
        let (x, y) = self.win;
        let mut s = vec![IAC, SB, NAWS];
        for b in [(x >> 8) as u8, x as u8, (y >> 8) as u8, y as u8] {
            s.push(b);
            if b == IAC {
                s.push(IAC);
            }
        }
        s.extend_from_slice(&[IAC, SE]);
        self.out.extend_from_slice(&s);
        self.log(">", SB, NAWS);
    }

    pub fn inform_win_size(&mut self, cols: usize, rows: usize) {
        let w = (cols as u16, rows as u16);
        if self.my[NAWS as usize].status == St::Yes && w != self.win {
            self.win = w;
            self.send_win_size();
        } else {
            self.win = w;
        }
    }

    fn sub_option(&mut self) {
        let sub = std::mem::take(&mut self.sub);
        if sub.len() <= 1 {
            return;
        }
        match sub[0] {
            TERMTYPE if self.my[TERMTYPE as usize].status == St::Yes && sub[1] == 1 => {
                let mut s = vec![IAC, SB, TERMTYPE, 0];
                s.extend_from_slice(self.term_type.as_bytes());
                s.extend_from_slice(&[IAC, SE]);
                self.out.extend_from_slice(&s);
                self.log(">", SB, TERMTYPE);
            }
            TERMSPEED if self.my[TERMSPEED as usize].status == St::Yes && sub[1] == 1 => {
                let mut s = vec![IAC, SB, TERMSPEED, 0];
                s.extend_from_slice(format!("{0},{0}", self.speed).as_bytes());
                s.extend_from_slice(&[IAC, SE]);
                self.out.extend_from_slice(&s);
                self.log(">", SB, TERMSPEED);
            }
            _ => {}
        }
    }

    /// Process received bytes; returns the data part.  `seen_iac` reports
    /// whether a command was found (for auto detection).
    pub fn receive(&mut self, input: &[u8], shared: &Shared, seen_iac: &mut bool) -> Vec<u8> {
        let mut data = Vec::with_capacity(input.len());
        let bin = shared.tel_bin_recv.load(Ordering::Relaxed);
        for &b in input {
            match self.rx {
                Rx::Data => {
                    if b == IAC {
                        self.rx = Rx::Iac;
                        *seen_iac = true;
                    } else if self.cr_flag {
                        // CR NUL is a bare carriage return
                        self.cr_flag = false;
                        if b != 0 {
                            data.push(b);
                            self.cr_flag = b == 0x0D && !bin;
                        }
                    } else {
                        data.push(b);
                        if b == 0x0D && !bin {
                            self.cr_flag = true;
                        }
                    }
                }
                Rx::Iac => {
                    self.rx = Rx::Data;
                    match b {
                        IAC => data.push(IAC),
                        WILL => self.rx = Rx::Will,
                        WONT => self.rx = Rx::Wont,
                        DO => self.rx = Rx::Do,
                        DONT => self.rx = Rx::Dont,
                        SB => {
                            self.sub.clear();
                            self.rx = Rx::Sb;
                        }
                        _ => {}
                    }
                }
                Rx::Will => {
                    self.rx = Rx::Data;
                    self.recv_will(b, shared);
                }
                Rx::Wont => {
                    self.rx = Rx::Data;
                    self.recv_wont(b, shared);
                }
                Rx::Do => {
                    self.rx = Rx::Data;
                    self.recv_do(b, shared);
                }
                Rx::Dont => {
                    self.rx = Rx::Data;
                    self.recv_dont(b, shared);
                }
                Rx::Sb => {
                    if b == IAC {
                        self.rx = Rx::SbIac;
                    } else if self.sub.len() < 50 {
                        self.sub.push(b);
                    } else {
                        self.sub.clear();
                        self.rx = Rx::Data;
                    }
                }
                Rx::SbIac => match b {
                    SE => {
                        self.rx = Rx::Data;
                        self.sub_option();
                    }
                    IAC => {
                        self.sub.push(IAC);
                        self.rx = Rx::Sb;
                    }
                    other => {
                        self.sub.push(IAC);
                        self.sub.push(other);
                        self.rx = Rx::Sb;
                    }
                },
            }
        }
        data
    }

    pub fn ayt() -> [u8; 2] {
        [IAC, AYT]
    }

    pub fn brk() -> [u8; 2] {
        [IAC, BREAK]
    }

    pub fn nop() -> [u8; 2] {
        [IAC, NOP]
    }
}

/// Escape outgoing data: IAC is doubled; in text mode without BINARY a
/// lone CR becomes CR NUL.
pub fn escape(data: &[u8], text: bool, bin_send: bool, out: &mut Vec<u8>) {
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        out.push(b);
        if b == IAC {
            out.push(IAC);
        } else if b == 0x0D && !bin_send {
            if text && data.get(i + 1) == Some(&0x0A) {
                out.push(0x0A);
                i += 1;
            } else {
                out.push(0);
            }
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiation_and_data() {
        let shared = Shared::default();
        let mut t = Telnet::new(80, 24, "xterm", 38400, None);
        let mut seen = false;
        // server: WILL ECHO, WILL SGA, DO TERMTYPE, DO NAWS, then data
        let input = [IAC, WILL, ECHO, IAC, WILL, SGA, IAC, DO, TERMTYPE, IAC, DO, NAWS, b'h', b'i'];
        let d = t.receive(&input, &shared, &mut seen);
        assert!(seen);
        assert_eq!(d, b"hi");
        assert_eq!(t.echo_changed, Some(true));
        assert!(!shared.tel_line_mode.load(Ordering::SeqCst));
        let out = std::mem::take(&mut t.out);
        assert_eq!(
            out,
            [
                IAC, DO, ECHO, IAC, DO, SGA, IAC, WILL, TERMTYPE, IAC, WILL, NAWS, IAC, SB, NAWS, 0, 80, 0, 24, IAC,
                SE
            ]
        );
        // terminal type request
        let d = t.receive(&[IAC, SB, TERMTYPE, 1, IAC, SE], &shared, &mut seen);
        assert!(d.is_empty());
        assert_eq!(t.out, [&[IAC, SB, TERMTYPE, 0][..], b"xterm", &[IAC, SE]].concat());
        t.out.clear();
        // unsupported options are refused
        t.receive(&[IAC, DO, 39, IAC, WILL, 5], &shared, &mut seen);
        assert_eq!(t.out, [IAC, WONT, 39, IAC, DONT, 5]);
    }

    #[test]
    fn cr_nul_and_iac_data() {
        let shared = Shared::default();
        let mut t = Telnet::new(80, 24, "vt100", 9600, None);
        let mut seen = false;
        let d = t.receive(&[b'a', 13, 0, b'b', 13, 10, IAC, IAC], &shared, &mut seen);
        assert_eq!(d, [b'a', 13, b'b', 13, 10, 255]);
        let mut out = Vec::new();
        escape(&[b'x', 13, 255, 13, 10], true, false, &mut out);
        assert_eq!(out, [b'x', 13, 0, 255, 255, 13, 10]);
        out.clear();
        escape(&[13, 10], false, false, &mut out);
        assert_eq!(out, [13, 0, 10]);
        out.clear();
        escape(&[13], true, true, &mut out);
        assert_eq!(out, [13]);
    }

    #[test]
    fn window_size_change() {
        let shared = Shared::default();
        let mut t = Telnet::new(80, 24, "vt100", 9600, None);
        let mut seen = false;
        t.inform_win_size(100, 30);
        assert!(t.out.is_empty());
        t.receive(&[IAC, DO, NAWS], &shared, &mut seen);
        assert_eq!(&t.out[t.out.len() - 9..], [IAC, SB, NAWS, 0, 100, 0, 30, IAC, SE]);
        t.out.clear();
        t.inform_win_size(255, 30);
        assert_eq!(t.out, [IAC, SB, NAWS, 0, 255, 255, 0, 30, IAC, SE]);
    }
}
