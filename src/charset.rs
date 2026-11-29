//! Character encodings: the receive decoder with ISO-2022 shift states, the
//! transmit encoder and Unicode cell width, following charset.cpp/unicode.cpp.

use crate::sbcs::SBCS;
use crate::unitbl;
use encoding_rs as er;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enc {
    Utf8,
    /// Index into `SBCS`.
    Single(usize),
    Sjis,
    Euc,
    Jis,
    Cp949,
    Gb2312,
    Big5,
}

/// INI name, name shown in dialogs.
pub const ENCODINGS: &[(&str, &str)] = &[
    ("UTF-8", "UTF-8"),
    ("ISO8859-1", "ISO8859-1 Latin-1 Western European"),
    ("ISO8859-2", "ISO8859-2 Latin-2 Central European"),
    ("ISO8859-3", "ISO8859-3 Latin-3 South European"),
    ("ISO8859-4", "ISO8859-4 Latin-4 North European"),
    ("ISO8859-5", "ISO8859-5 Latin/Cyrillic"),
    ("ISO8859-6", "ISO8859-6 Latin/Arabic"),
    ("ISO8859-7", "ISO8859-7 Latin/Greek"),
    ("ISO8859-8", "ISO8859-8 Latin/Hebrew"),
    ("ISO8859-9", "ISO8859-9 Latin-5 Turkish"),
    ("ISO8859-10", "ISO8859-10 Latin-6 Nordic"),
    ("ISO8859-11", "ISO8859-11 Latin/Thai"),
    ("ISO8859-13", "ISO8859-13 Latin-7 Baltic Rim"),
    ("ISO8859-14", "ISO8859-14 Latin-8 Celtic"),
    ("ISO8859-15", "ISO8859-15 Latin-9"),
    ("ISO8859-16", "ISO8859-16 Latin-10 South-Eastern European"),
    ("SJIS", "SJIS (CP932)"),
    ("EUC", "EUC"),
    ("JIS", "JIS"),
    ("Windows-1251", "CP1251 Windows-1251"),
    ("KOI8-R", "KOI8-R (RFC 1489)"),
    ("CP866", "CP866 Cyrillic Russian"),
    ("KS5601", "KS5601 (CP949)"),
    ("GB2312", "GB2312 (CP936)"),
    ("BIG5", "Big5 (CP950)"),
    ("CP437", "CP437 Latin (US)"),
    ("CP737", "CP737 Greek (A)"),
    ("CP775", "CP775 BaltRim"),
    ("CP850", "CP850 Latin (A)"),
    ("CP852", "CP852 Latin (B)"),
    ("CP855", "CP855 Cyrillic (A)"),
    ("CP857", "CP857 Turkish"),
    ("CP860", "CP860 Portuguese"),
    ("CP861", "CP861 Icelandic"),
    ("CP862", "CP862 Hebrew"),
    ("CP863", "CP863 Canada F"),
    ("CP864", "CP864 Arabic"),
    ("CP865", "CP865 Nordic"),
    ("CP869", "CP869 Greek (B)"),
    ("CP874", "CP874 Thai"),
    ("CP1250", "CP1250 Central European"),
    ("CP1252", "CP1252 Latin 1"),
    ("CP1253", "CP1253 Greek"),
    ("CP1254", "CP1254 Turkish"),
    ("CP1255", "CP1255 Hebrew"),
    ("CP1256", "CP1256 Arabic"),
    ("CP1257", "CP1257 Baltic"),
    ("CP1258", "CP1258 Vietnamese"),
];

impl Enc {
    pub fn from_ini(name: &str) -> Enc {
        let n = name.trim().to_ascii_uppercase();
        match n.as_str() {
            "UTF-8" | "UTF8" | "UTF-8M" | "" => Enc::Utf8,
            "SJIS" => Enc::Sjis,
            "EUC" | "EUC-JP" => Enc::Euc,
            "JIS" => Enc::Jis,
            "KS5601" | "CP949" => Enc::Cp949,
            "GB2312" | "CP936" => Enc::Gb2312,
            "BIG5" | "CP950" => Enc::Big5,
            "WINDOWS-1251" | "WINDOWS" => Enc::single("CP1251"),
            "KOI8" => Enc::single("KOI8-R"),
            "866" => Enc::single("CP866"),
            "ISO" => Enc::single("ISO8859-5"),
            other => Enc::single(other),
        }
    }

    fn single(name: &str) -> Enc {
        SBCS.iter()
            .position(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(Enc::Single)
            .unwrap_or(Enc::Utf8)
    }

    pub fn ini_name(self) -> &'static str {
        match self {
            Enc::Utf8 => "UTF-8",
            Enc::Sjis => "SJIS",
            Enc::Euc => "EUC",
            Enc::Jis => "JIS",
            Enc::Cp949 => "KS5601",
            Enc::Gb2312 => "GB2312",
            Enc::Big5 => "BIG5",
            Enc::Single(i) => match SBCS[i].0 {
                "CP1251" => "Windows-1251",
                n => n,
            },
        }
    }

    pub fn is_japanese(self) -> bool {
        matches!(self, Enc::Sjis | Enc::Euc | Enc::Jis)
    }

    pub fn is_dbcs(self) -> bool {
        !matches!(self, Enc::Utf8 | Enc::Single(_))
    }

    fn is_iso8859(self) -> bool {
        matches!(self, Enc::Single(i) if SBCS[i].0.starts_with("ISO"))
    }

    fn dbcs_codec(self) -> Option<&'static er::Encoding> {
        match self {
            Enc::Sjis => Some(er::SHIFT_JIS),
            Enc::Euc | Enc::Jis => Some(er::EUC_JP),
            Enc::Cp949 => Some(er::EUC_KR),
            Enc::Gb2312 => Some(er::GBK),
            Enc::Big5 => Some(er::BIG5),
            _ => None,
        }
    }
}

/// Graphic character sets that can be designated to G0..G3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cs {
    Ascii,
    Katakana,
    Kanji,
    Special,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoded {
    Char(char),
    /// C0 or C1 control code.
    Ctrl(u8),
}

/// DEC Special Graphics (0x5F..=0x7E).
pub const DEC_SPECIAL: [char; 32] = [
    '\u{00A0}', '\u{25C6}', '\u{2592}', '\u{2409}', '\u{240C}', '\u{240D}', '\u{240A}', '\u{00B0}',
    '\u{00B1}', '\u{2424}', '\u{240B}', '\u{2518}', '\u{2510}', '\u{250C}', '\u{2514}', '\u{253C}',
    '\u{23BA}', '\u{23BB}', '\u{2500}', '\u{23BC}', '\u{23BD}', '\u{251C}', '\u{2524}', '\u{2534}',
    '\u{252C}', '\u{2502}', '\u{2264}', '\u{2265}', '\u{03C0}', '\u{2260}', '\u{00A3}', '\u{00B7}',
];

pub fn dec_special(b: u8) -> char {
    if (0x5F..=0x7E).contains(&b) {
        DEC_SPECIAL[(b - 0x5F) as usize]
    } else {
        b as char
    }
}

/// The DEC special position of a Unicode character, for the
/// "Unicode -> DEC special" mapping option.
pub fn unicode_to_dec_special(c: char, mapping: u32) -> Option<u8> {
    let cp = c as u32;
    if mapping & 1 != 0 && (0x2500..=0x257F).contains(&cp) {
        let b = match cp {
            0x2500 | 0x2501 => b'q',
            0x2502 | 0x2503 => b'x',
            0x250C..=0x250F => b'l',
            0x2510..=0x2513 => b'k',
            0x2514..=0x2517 => b'm',
            0x2518..=0x251B => b'j',
            0x251C..=0x2523 => b't',
            0x2524..=0x252B => b'u',
            0x252C..=0x2533 => b'w',
            0x2534..=0x253B => b'v',
            0x253C..=0x254B => b'n',
            _ => return None,
        };
        return Some(b);
    }
    if mapping & 2 != 0 {
        match cp {
            0x2022 | 0x2027 | 0x25AA | 0x2B1D => return Some(b'~'),
            0x2591..=0x2593 => return Some(b'a'),
            0x25AE => return Some(b'a'),
            _ => {}
        }
    }
    if mapping & 4 != 0 && matches!(cp, 0xB7 | 0x2024 | 0x2219) {
        return Some(b'~');
    }
    None
}

const ISO2022_ALL: u16 = 0x1FF;
pub const SHIFT_SI: u16 = 1;
pub const SHIFT_SO: u16 = 2;
pub const SHIFT_LS2: u16 = 4;
pub const SHIFT_LS3: u16 = 8;
pub const SHIFT_LS1R: u16 = 16;
pub const SHIFT_LS2R: u16 = 32;
pub const SHIFT_LS3R: u16 = 64;
pub const SHIFT_SS2: u16 = 128;
pub const SHIFT_SS3: u16 = 256;

/// `ISO2022ShiftFunction=on/off/SI,SO,...`
pub fn parse_shift_flags(s: &str) -> u16 {
    let t = s.trim();
    if t.eq_ignore_ascii_case("on") || t.is_empty() {
        return ISO2022_ALL;
    }
    if t.eq_ignore_ascii_case("off") {
        return 0;
    }
    let mut f = 0;
    for p in t.split(',') {
        f |= match p.trim().to_ascii_uppercase().as_str() {
            "SI" => SHIFT_SI,
            "SO" => SHIFT_SO,
            "LS2" => SHIFT_LS2,
            "LS3" => SHIFT_LS3,
            "LS1R" | "LSR1" => SHIFT_LS1R,
            "LS2R" | "LSR2" => SHIFT_LS2R,
            "LS3R" | "LSR3" => SHIFT_LS3R,
            "SS2" => SHIFT_SS2,
            "SS3" => SHIFT_SS3,
            _ => 0,
        };
    }
    f
}

#[derive(Clone, Debug)]
pub struct Decoder {
    pub enc: Enc,
    pub g: [Cs; 4],
    pub gl: usize,
    pub gr: usize,
    ss: Option<usize>,
    /// Pending lead bytes of a multi-byte character.
    pend: [u8; 4],
    npend: usize,
    need: usize,
    /// First byte of a 7-bit JIS X 0208 pair is waiting in `pend[0]`.
    kanji7: bool,
    /// JIS 7-bit katakana (`KatakanaReceive=7`).
    pub jis7_katakana: bool,
    pub fallback_cp932: bool,
}

impl Decoder {
    pub fn new(enc: Enc) -> Self {
        let mut d = Self {
            enc,
            g: [Cs::Ascii; 4],
            gl: 0,
            gr: 0,
            ss: None,
            pend: [0; 4],
            npend: 0,
            need: 0,
            kanji7: false,
            jis7_katakana: false,
            fallback_cp932: false,
        };
        d.reset();
        d
    }

    /// Initial designation, as CharSetInit2().
    pub fn reset(&mut self) {
        self.ss = None;
        self.npend = 0;
        self.need = 0;
        self.kanji7 = false;
        if self.enc.is_japanese() {
            self.g = [Cs::Ascii, Cs::Katakana, Cs::Katakana, Cs::Kanji];
            self.gl = 0;
            self.gr = if self.enc == Enc::Jis && !self.jis7_katakana {
                2
            } else {
                3
            };
        } else {
            self.g = [Cs::Ascii, Cs::Special, Cs::Ascii, Cs::Ascii];
            self.gl = 0;
            self.gr = 0;
        }
    }

    pub fn designate(&mut self, gn: usize, cs: Cs) {
        self.g[gn & 3] = cs;
    }

    pub fn invoke_gl(&mut self, gn: usize) {
        self.gl = gn & 3;
    }

    pub fn invoke_gr(&mut self, gn: usize) {
        self.gr = gn & 3;
    }

    pub fn single_shift(&mut self, gn: usize) {
        self.ss = Some(gn & 3);
    }

    /// Printable ASCII maps to itself and nothing is pending.
    #[inline]
    pub fn is_plain(&self) -> bool {
        self.npend == 0 && !self.kanji7 && self.ss.is_none() && self.g[self.gl] == Cs::Ascii
    }

    /// True while a multi-byte character is incomplete.
    pub fn pending(&self) -> bool {
        self.npend > 0 || self.kanji7
    }

    pub fn flush(&mut self) {
        self.npend = 0;
        self.need = 0;
        self.kanji7 = false;
    }

    fn gl_set(&mut self) -> Cs {
        let n = self.ss.take().unwrap_or(self.gl);
        self.g[n]
    }

    fn jis_pair(&self, b1: u8, b2: u8) -> char {
        let pair = [b1 | 0x80, b2 | 0x80];
        let (s, _, bad) = er::EUC_JP.decode(&pair);
        match (bad, s.chars().next()) {
            (false, Some(c)) => c,
            _ => '\u{FFFD}',
        }
    }

    fn pair(&self, codec: &'static er::Encoding, bytes: &[u8]) -> char {
        let (s, bad) = codec.decode_without_bom_handling(bytes);
        match (bad, s.chars().next()) {
            (false, Some(c)) => c,
            _ => '\u{FFFD}',
        }
    }

    /// Decode one received byte.  `out` is called zero or more times.
    pub fn feed(&mut self, b: u8, out: &mut impl FnMut(Decoded)) {
        if b < 0x20 {
            // control characters abort a multi-byte character
            self.flush();
            out(Decoded::Ctrl(b));
            return;
        }
        if self.enc == Enc::Utf8 {
            self.feed_utf8(b, out);
            return;
        }
        if b < 0x80 {
            if self.kanji7 {
                self.feed_gl(b, out);
                return;
            }
            if self.npend > 0 && self.need > 0 && self.enc != Enc::Jis && self.enc != Enc::Euc {
                // trail byte of SJIS / CP949 / GBK / Big5 may be in the ASCII range
                self.push_dbcs(b, out);
                return;
            }
            if self.enc == Enc::Euc {
                self.npend = 0;
                self.need = 0;
            }
            self.feed_gl(b, out);
            return;
        }
        match self.enc {
            Enc::Single(i) => {
                if b < 0xA0 && self.enc.is_iso8859() {
                    out(Decoded::Ctrl(b));
                } else {
                    let cp = SBCS[i].1[(b - 0x80) as usize];
                    out(Decoded::Char(if cp == 0 {
                        '\u{FFFD}'
                    } else {
                        char::from_u32(cp as u32).unwrap_or('\u{FFFD}')
                    }));
                }
            }
            Enc::Sjis => {
                if self.npend > 0 {
                    self.push_dbcs(b, out);
                } else if (0x81..=0x9F).contains(&b) || (0xE0..=0xFC).contains(&b) {
                    self.pend[0] = b;
                    self.npend = 1;
                    self.need = 2;
                } else if (0xA1..=0xDF).contains(&b) {
                    out(Decoded::Char(
                        char::from_u32(0xFF61 + (b - 0xA1) as u32).unwrap(),
                    ));
                } else if b < 0xA0 {
                    out(Decoded::Ctrl(b));
                } else {
                    out(Decoded::Char('\u{FFFD}'));
                }
            }
            Enc::Euc => {
                if self.npend > 0 {
                    if b < 0xA1 {
                        self.npend = 0;
                        self.need = 0;
                        out(Decoded::Char('\u{FFFD}'));
                        return;
                    }
                    self.pend[self.npend] = b;
                    self.npend += 1;
                    if self.npend == self.need {
                        let c = self.pair(er::EUC_JP, &self.pend[..self.npend]);
                        self.npend = 0;
                        self.need = 0;
                        out(Decoded::Char(c));
                    }
                } else if b == 0x8E {
                    self.pend[0] = b;
                    self.npend = 1;
                    self.need = 2;
                } else if b == 0x8F {
                    self.pend[0] = b;
                    self.npend = 1;
                    self.need = 3;
                } else if b >= 0xA1 {
                    self.pend[0] = b;
                    self.npend = 1;
                    self.need = 2;
                } else {
                    out(Decoded::Ctrl(b));
                }
            }
            Enc::Jis => {
                if b < 0xA0 {
                    out(Decoded::Ctrl(b));
                } else {
                    // GR area
                    match self.g[self.gr] {
                        Cs::Katakana if (0xA1..=0xDF).contains(&b) => out(Decoded::Char(
                            char::from_u32(0xFF61 + (b - 0xA1) as u32).unwrap(),
                        )),
                        Cs::Kanji => {
                            if self.npend == 0 {
                                self.pend[0] = b & 0x7F;
                                self.npend = 1;
                                self.need = 2;
                            } else {
                                let c = self.jis_pair(self.pend[0], b & 0x7F);
                                self.npend = 0;
                                self.need = 0;
                                out(Decoded::Char(c));
                            }
                        }
                        _ => out(Decoded::Char('\u{FFFD}')),
                    }
                }
            }
            Enc::Cp949 | Enc::Gb2312 | Enc::Big5 => {
                if self.npend > 0 {
                    self.push_dbcs(b, out);
                } else if (0x81..=0xFE).contains(&b) {
                    self.pend[0] = b;
                    self.npend = 1;
                    self.need = 2;
                } else {
                    out(Decoded::Char('\u{FFFD}'));
                }
            }
            Enc::Utf8 => unreachable!(),
        }
    }

    fn push_dbcs(&mut self, b: u8, out: &mut impl FnMut(Decoded)) {
        self.pend[self.npend] = b;
        self.npend += 1;
        if self.npend >= self.need {
            let codec = self.enc.dbcs_codec().unwrap_or(er::SHIFT_JIS);
            let c = self.pair(codec, &self.pend[..self.npend]);
            self.npend = 0;
            self.need = 0;
            out(Decoded::Char(c));
        }
    }

    /// A byte in 0x20..=0x7F interpreted through the set invoked into GL.
    fn feed_gl(&mut self, b: u8, out: &mut impl FnMut(Decoded)) {
        if b == 0x7F {
            self.flush();
            out(Decoded::Ctrl(b));
            return;
        }
        if b == 0x20 {
            self.ss = None;
            self.flush();
            out(Decoded::Char(' '));
            return;
        }
        if self.kanji7 {
            self.kanji7 = false;
            let c = self.jis_pair(self.pend[0], b);
            out(Decoded::Char(c));
            return;
        }
        match self.gl_set() {
            Cs::Ascii => out(Decoded::Char(b as char)),
            Cs::Special => out(Decoded::Char(dec_special(b))),
            Cs::Katakana => {
                if (0x21..=0x5F).contains(&b) {
                    out(Decoded::Char(
                        char::from_u32(0xFF61 + (b - 0x21) as u32).unwrap(),
                    ));
                } else {
                    out(Decoded::Char(b as char));
                }
            }
            Cs::Kanji => {
                if self.enc.is_japanese() {
                    // the second byte arrives through feed_gl again
                    self.pend[0] = b;
                    self.kanji7 = true;
                } else {
                    out(Decoded::Char(b as char));
                }
            }
        }
    }

    fn feed_utf8(&mut self, b: u8, out: &mut impl FnMut(Decoded)) {
        if self.npend > 0 {
            if b & 0xC0 == 0x80 {
                self.pend[self.npend] = b;
                self.npend += 1;
                if self.npend == self.need {
                    let n = self.npend;
                    self.npend = 0;
                    self.need = 0;
                    match std::str::from_utf8(&self.pend[..n])
                        .ok()
                        .and_then(|s| s.chars().next())
                    {
                        Some(c) if (0x80..0xA0).contains(&(c as u32)) => {
                            out(Decoded::Ctrl(c as u32 as u8))
                        }
                        Some(c) => out(Decoded::Char(c)),
                        None => out(Decoded::Char('\u{FFFD}')),
                    }
                }
                return;
            }
            // broken sequence: show what was collected, then go on with `b`
            let n = self.npend;
            self.npend = 0;
            self.need = 0;
            for i in 0..n {
                let p = self.pend[i];
                self.bad_utf8(p, out);
            }
        }
        match b {
            0x20..=0x7E => {
                let cs = self.gl_set();
                out(Decoded::Char(if cs == Cs::Special {
                    dec_special(b)
                } else {
                    b as char
                }));
            }
            0x7F => out(Decoded::Ctrl(b)),
            0xC2..=0xDF => self.start(b, 2),
            0xE0..=0xEF => self.start(b, 3),
            0xF0..=0xF4 => self.start(b, 4),
            _ => self.bad_utf8(b, out),
        }
    }

    fn start(&mut self, b: u8, need: usize) {
        self.pend[0] = b;
        self.npend = 1;
        self.need = need;
    }

    /// A byte that is not valid UTF-8.  Tera Term shows it as the character
    /// of the fallback code page rather than dropping it.
    fn bad_utf8(&mut self, b: u8, out: &mut impl FnMut(Decoded)) {
        if self.fallback_cp932 && (0xA1..=0xDF).contains(&b) {
            out(Decoded::Char(
                char::from_u32(0xFF61 + (b - 0xA1) as u32).unwrap(),
            ));
        } else if b >= 0xA0 {
            out(Decoded::Char(b as char)); // ISO8859-1
        } else {
            out(Decoded::Char('\u{FFFD}'));
        }
    }
}

/// Transmit side: Unicode text to the bytes of `KanjiSend`.
#[derive(Clone, Debug)]
pub struct Encoder {
    pub enc: Enc,
    /// `KanjiIn` final byte (`@` or `B`) and `KanjiOut` (`J`, `B` or `H`).
    pub kanji_in: u8,
    pub kanji_out: u8,
    pub jis7_katakana: bool,
    in_kanji: bool,
    in_kana: bool,
}

impl Encoder {
    pub fn new(enc: Enc) -> Self {
        Self {
            enc,
            kanji_in: b'B',
            kanji_out: b'B',
            jis7_katakana: false,
            in_kanji: false,
            in_kana: false,
        }
    }

    pub fn encode(&mut self, text: &str, out: &mut Vec<u8>) {
        match self.enc {
            Enc::Utf8 => out.extend_from_slice(text.as_bytes()),
            Enc::Single(i) => {
                let table = &SBCS[i].1;
                for c in text.chars() {
                    let cp = c as u32;
                    if cp < 0x80 {
                        out.push(cp as u8);
                    } else if let Some(p) = table.iter().position(|&u| u as u32 == cp) {
                        out.push(0x80 + p as u8);
                    } else if cp < 0xA0 && self.enc.is_iso8859() {
                        out.push(cp as u8);
                    } else {
                        out.push(b'?');
                    }
                }
            }
            Enc::Jis => self.encode_jis(text, out),
            Enc::Sjis | Enc::Euc | Enc::Cp949 | Enc::Gb2312 | Enc::Big5 => {
                let codec = self.enc.dbcs_codec().unwrap();
                let mut buf = [0u8; 4];
                for c in text.chars() {
                    if (c as u32) < 0x80 {
                        out.push(c as u8);
                        continue;
                    }
                    let s = c.encode_utf8(&mut buf);
                    let (bytes, _, bad) = codec.encode(s);
                    if bad {
                        out.push(b'?');
                    } else {
                        out.extend_from_slice(&bytes);
                    }
                }
            }
        }
    }

    /// Return to ASCII, for the end of a line or a control character.
    pub fn reset_jis(&mut self, out: &mut Vec<u8>) {
        if self.in_kanji {
            out.extend_from_slice(&[0x1B, b'(', self.kanji_out]);
            self.in_kanji = false;
        }
        if self.in_kana {
            out.push(0x0F);
            self.in_kana = false;
        }
    }

    fn encode_jis(&mut self, text: &str, out: &mut Vec<u8>) {
        let mut buf = [0u8; 4];
        for c in text.chars() {
            let cp = c as u32;
            if cp < 0x80 {
                self.reset_jis(out);
                out.push(cp as u8);
            } else if (0xFF61..=0xFF9F).contains(&cp) {
                let k = (cp - 0xFF61) as u8;
                if self.in_kanji {
                    out.extend_from_slice(&[0x1B, b'(', self.kanji_out]);
                    self.in_kanji = false;
                }
                if self.jis7_katakana {
                    if !self.in_kana {
                        out.push(0x0E);
                        self.in_kana = true;
                    }
                    out.push(0x21 + k);
                } else {
                    out.push(0xA1 + k);
                }
            } else {
                let s = c.encode_utf8(&mut buf);
                let (bytes, _, bad) = er::EUC_JP.encode(s);
                if bad || bytes.len() != 2 {
                    self.reset_jis(out);
                    out.push(b'?');
                    continue;
                }
                if self.in_kana {
                    out.push(0x0F);
                    self.in_kana = false;
                }
                if !self.in_kanji {
                    out.extend_from_slice(&[0x1B, b'$', self.kanji_in]);
                    self.in_kanji = true;
                }
                out.push(bytes[0] & 0x7F);
                out.push(bytes[1] & 0x7F);
            }
        }
    }
}

fn search3(table: &[(u32, u32, u8)], cp: u32) -> Option<u8> {
    let i = table.partition_point(|&(_, last, _)| last < cp);
    table
        .get(i)
        .filter(|&&(first, _, _)| first <= cp)
        .map(|t| t.2)
}

fn search2(table: &[(u32, u32)], cp: u32) -> bool {
    let i = table.partition_point(|&(_, last)| last < cp);
    table.get(i).is_some_and(|&(first, _)| first <= cp)
}

/// 0 = not combining, 1 = zero advance, 2 = spacing mark.
pub fn combining_class(c: char) -> u8 {
    let cp = c as u32;
    if cp < 0x300 {
        return 0;
    }
    if cp == 0x200D || (0xFE00..=0xFE0F).contains(&cp) || (0xE0100..=0xE01EF).contains(&cp) {
        return 1;
    }
    search3(unitbl::COMBINING, cp).unwrap_or(0)
}

pub fn is_emoji(c: char) -> bool {
    search2(unitbl::EMOJI, c as u32)
}

pub fn is_virama(c: char) -> bool {
    search2(unitbl::VIRAMA, c as u32)
}

/// Settings that decide how many cells a character takes.
#[derive(Clone, Debug)]
pub struct WidthCfg {
    pub utf8: bool,
    pub dbcs: bool,
    /// `UnicodeAmbiguousWidth` (1 or 2)
    pub ambiguous: u8,
    pub emoji_override: bool,
    pub emoji_width: u8,
    /// `[UnicodeOverrideCharWidth]` entries: (first, last, width)
    pub overrides: Vec<(u32, u32, u8)>,
}

impl Default for WidthCfg {
    fn default() -> Self {
        Self {
            utf8: true,
            dbcs: false,
            ambiguous: 1,
            emoji_override: false,
            emoji_width: 1,
            overrides: Vec::new(),
        }
    }
}

impl WidthCfg {
    /// Cell width (1 or 2) of a spacing character, as BuffIsHalfWidthFromCode().
    pub fn width(&self, c: char) -> usize {
        let cp = c as u32;
        if cp < 0x7F {
            return 1;
        }
        if self.utf8 {
            for &(a, b, w) in &self.overrides {
                if a <= cp && cp <= b {
                    return w.clamp(1, 2) as usize;
                }
            }
            if self.emoji_override && is_emoji(c) {
                return if cp < 0x1F000 {
                    self.emoji_width.clamp(1, 2) as usize
                } else {
                    2
                };
            }
        } else if self.dbcs && is_emoji(c) {
            return 2;
        }
        match search3(unitbl::WIDTH, cp).unwrap_or(b'H') {
            b'W' | b'F' => 2,
            b'A' => {
                if (self.utf8 && self.ambiguous == 2) || self.dbcs {
                    2
                } else {
                    1
                }
            }
            _ => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(enc: Enc, bytes: &[u8]) -> String {
        let mut d = Decoder::new(enc);
        let mut s = String::new();
        for &b in bytes {
            d.feed(b, &mut |x| match x {
                Decoded::Char(c) => s.push(c),
                Decoded::Ctrl(c) => s.push_str(&format!("<{c:02X}>")),
            });
        }
        s
    }

    #[test]
    fn utf8() {
        assert_eq!(decode(Enc::Utf8, "aé漢😀".as_bytes()), "aé漢😀");
        assert_eq!(decode(Enc::Utf8, &[0xC2, 0x9B]), "<9B>");
        assert_eq!(decode(Enc::Utf8, &[0xE9, b'a']), "éa");
        assert_eq!(decode(Enc::Utf8, &[0x80]), "\u{FFFD}");
    }

    #[test]
    fn japanese() {
        assert_eq!(decode(Enc::Sjis, &[0x8A, 0xBF, 0x41, 0xB1]), "漢Aｱ");
        assert_eq!(decode(Enc::Euc, &[0xB4, 0xC1, 0x8E, 0xB1]), "漢ｱ");
        let mut d = Decoder::new(Enc::Jis);
        d.designate(0, Cs::Kanji);
        let mut s = String::new();
        for b in [0x34u8, 0x41] {
            d.feed(b, &mut |x| {
                if let Decoded::Char(c) = x {
                    s.push(c)
                }
            });
        }
        assert_eq!(s, "漢");
    }

    #[test]
    fn single_byte() {
        assert_eq!(decode(Enc::from_ini("ISO8859-1"), &[0xE9, 0x9B]), "é<9B>");
        assert_eq!(decode(Enc::from_ini("CP437"), &[0x9B, 0xB0]), "¢░");
        assert_eq!(decode(Enc::from_ini("KOI8-R"), &[0xC1]), "а");
        assert_eq!(decode(Enc::from_ini("Windows-1251"), &[0xE0]), "а");
    }

    #[test]
    fn dec_special_through_so() {
        let mut d = Decoder::new(Enc::Utf8);
        d.invoke_gl(1);
        let mut s = String::new();
        d.feed(b'q', &mut |x| {
            if let Decoded::Char(c) = x {
                s.push(c)
            }
        });
        assert_eq!(s, "─");
    }

    #[test]
    fn encoder() {
        let mut out = Vec::new();
        Encoder::new(Enc::Sjis).encode("漢A", &mut out);
        assert_eq!(out, [0x8A, 0xBF, 0x41]);
        out.clear();
        let mut e = Encoder::new(Enc::Jis);
        e.encode("漢A", &mut out);
        assert_eq!(out, [0x1B, b'$', b'B', 0x34, 0x41, 0x1B, b'(', b'B', 0x41]);
        out.clear();
        Encoder::new(Enc::from_ini("CP437")).encode("é░", &mut out);
        assert_eq!(out, [0x82, 0xB0]);
    }

    #[test]
    fn widths() {
        let w = WidthCfg::default();
        assert_eq!(w.width('a'), 1);
        assert_eq!(w.width('漢'), 2);
        assert_eq!(w.width('ｱ'), 1);
        assert_eq!(w.width('α'), 1);
        let w2 = WidthCfg {
            ambiguous: 2,
            ..Default::default()
        };
        assert_eq!(w2.width('α'), 2);
        assert_eq!(combining_class('\u{0301}'), 1);
        assert_eq!(combining_class('a'), 0);
    }

    #[test]
    fn names_roundtrip() {
        for (ini, _) in ENCODINGS {
            let e = Enc::from_ini(ini);
            assert_eq!(Enc::from_ini(e.ini_name()), e, "{ini}");
        }
        assert_ne!(Enc::from_ini("CP437"), Enc::Utf8);
    }
}
