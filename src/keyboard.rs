//! Keyboard handling (keyboard.c): KEYBOARD.CNF key maps keyed by PC scan
//! codes, VT/xterm key sequences and user defined keys.

use crate::ini::Ini;
use std::collections::HashMap;
use std::path::Path;
use winit::keyboard::KeyCode;

pub const MOD_SHIFT: u16 = 0x200;
pub const MOD_CTRL: u16 = 0x400;
pub const MOD_ALT: u16 = 0x800;

// Tera Term key codes (tttypes_key.h)
pub const ID_UP: u16 = 1;
pub const ID_DOWN: u16 = 2;
pub const ID_RIGHT: u16 = 3;
pub const ID_LEFT: u16 = 4;
pub const ID_0: u16 = 5;
pub const ID_MINUS: u16 = 15;
pub const ID_COMMA: u16 = 16;
pub const ID_PERIOD: u16 = 17;
pub const ID_SLASH: u16 = 18;
pub const ID_ASTERISK: u16 = 19;
pub const ID_PLUS: u16 = 20;
pub const ID_ENTER: u16 = 21;
pub const ID_PF1: u16 = 22;
pub const ID_FIND: u16 = 26;
pub const ID_INSERT: u16 = 27;
pub const ID_REMOVE: u16 = 28;
pub const ID_SELECT: u16 = 29;
pub const ID_PREV: u16 = 30;
pub const ID_NEXT: u16 = 31;
pub const ID_F6: u16 = 32;
pub const ID_F11: u16 = 37;
pub const ID_F12: u16 = 38;
pub const ID_F13: u16 = 39;
pub const ID_F14: u16 = 40;
pub const ID_HELP: u16 = 41;
pub const ID_DO: u16 = 42;
pub const ID_F17: u16 = 43;
pub const ID_F20: u16 = 46;
pub const ID_XF1: u16 = 47;
pub const ID_UDK6: u16 = 52;
pub const ID_UDK20: u16 = 66;
pub const ID_HOLD: u16 = 67;
pub const ID_PRINT: u16 = 68;
pub const ID_BREAK: u16 = 69;
pub const ID_XBACKTAB: u16 = 70;
pub const ID_CMD_EDIT_COPY: u16 = 71;
pub const ID_CMD_EDIT_PASTE: u16 = 72;
pub const ID_CMD_EDIT_PASTE_CR: u16 = 73;
pub const ID_CMD_EDIT_CLS: u16 = 74;
pub const ID_CMD_EDIT_CLB: u16 = 75;
pub const ID_CMD_OPEN_TEK: u16 = 76;
pub const ID_CMD_CLOSE_TEK: u16 = 77;
pub const ID_CMD_LINE_UP: u16 = 78;
pub const ID_CMD_LINE_DOWN: u16 = 79;
pub const ID_CMD_PAGE_UP: u16 = 80;
pub const ID_CMD_PAGE_DOWN: u16 = 81;
pub const ID_CMD_BUFF_TOP: u16 = 82;
pub const ID_CMD_BUFF_BOTTOM: u16 = 83;
pub const ID_CMD_NEXT_WIN: u16 = 84;
pub const ID_CMD_PREV_WIN: u16 = 85;
pub const ID_CMD_NEXT_SWIN: u16 = 86;
pub const ID_CMD_PREV_SWIN: u16 = 87;
pub const ID_CMD_LOCAL_ECHO: u16 = 88;
pub const ID_CMD_SCROLL_LOCK: u16 = 89;
pub const ID_USER1: u16 = 90;
pub const NUM_USER_KEYS: u16 = 99;

/// Names used in KEYBOARD.CNF, in key code order starting at 1.
const KEY_NAMES: [&str; 89] = [
    "Up", "Down", "Right", "Left", "Num0", "Num1", "Num2", "Num3", "Num4", "Num5", "Num6", "Num7", "Num8", "Num9",
    "NumMinus", "NumComma", "NumPeriod", "NumSlash", "NumAsterisk", "NumPlus", "NumEnter", "PF1", "PF2", "PF3",
    "PF4", "Find", "Insert", "Remove", "Select", "Prev", "Next", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13",
    "F14", "Help", "Do", "F17", "F18", "F19", "F20", "XF1", "XF2", "XF3", "XF4", "XF5", "UDK6", "UDK7", "UDK8",
    "UDK9", "UDK10", "UDK11", "UDK12", "UDK13", "UDK14", "UDK15", "UDK16", "UDK17", "UDK18", "UDK19", "UDK20",
    "Hold", "Print", "Break", "XBackTab", "EditCopy", "EditPaste", "EditPasteCR", "EditCLS", "EditCLB",
    "ControlOpenTEK", "ControlCloseTEK", "LineUp", "LineDown", "PageUp", "PageDown", "BuffTop", "BuffBottom",
    "NextWin", "PrevWin", "NextShownWin", "PrevShownWin", "LocalEcho", "ScrollLock",
];

pub fn key_name(id: u16) -> Option<&'static str> {
    KEY_NAMES.get(id.checked_sub(1)? as usize).copied()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserKeyType {
    /// Sent as is.
    Binary,
    /// Sent with new-line conversion.
    Text,
    /// Name of a macro file to run.
    Macro,
    /// Menu command ID.
    Command,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UserKey {
    pub id: u16,
    pub kind: UserKeyType,
    pub string: String,
}

#[derive(Clone, Debug, Default)]
pub struct KeyMap {
    /// Scan code with modifier bits to Tera Term key code.
    map: HashMap<u16, u16>,
    pub user: Vec<UserKey>,
}

impl KeyMap {
    pub fn parse(text: &str) -> Self {
        let ini = Ini::parse(text);
        let mut km = KeyMap::default();
        for sec in ini.section_names() {
            for (k, v) in ini.entries(&sec) {
                let v = v.trim();
                if let Some(pos) = KEY_NAMES.iter().position(|n| n.eq_ignore_ascii_case(&k)) {
                    if let Ok(code) = v.parse::<u16>() {
                        if code != 0 {
                            km.map.insert(code, pos as u16 + 1);
                        }
                    }
                } else if k.len() > 4 && k[..4].eq_ignore_ascii_case("User") {
                    let Ok(n) = k[4..].parse::<u16>() else { continue };
                    if !(1..=NUM_USER_KEYS).contains(&n) {
                        continue;
                    }
                    let mut parts = v.splitn(3, ',');
                    let code = parts.next().and_then(|c| c.trim().parse::<u16>().ok());
                    let kind = match parts.next().map(str::trim) {
                        Some("0") => UserKeyType::Binary,
                        Some("1") => UserKeyType::Text,
                        Some("2") => UserKeyType::Macro,
                        Some("3") => UserKeyType::Command,
                        _ => continue,
                    };
                    let string = parts.next().unwrap_or("").to_owned();
                    if let Some(code) = code {
                        let id = ID_USER1 + n - 1;
                        km.map.insert(code, id);
                        km.user.push(UserKey { id, kind, string });
                    }
                }
            }
        }
        km
    }

    pub fn load(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        Some(Self::parse(&crate::ini::decode_text(&bytes).0))
    }

    pub fn lookup(&self, scan: u16) -> u16 {
        self.map.get(&scan).copied().unwrap_or(0)
    }

    /// Scan code a Tera Term key is bound to (for `sendkcode` and the like).
    pub fn scan_of(&self, id: u16) -> Option<u16> {
        self.map.iter().find(|(_, v)| **v == id).map(|(k, _)| *k)
    }
}

/// PC/AT scan code of a physical key, as KEYBOARD.CNF expects them.
pub fn scan_code(code: KeyCode) -> u16 {
    use KeyCode::*;
    match code {
        Escape => 1,
        Digit1 => 2,
        Digit2 => 3,
        Digit3 => 4,
        Digit4 => 5,
        Digit5 => 6,
        Digit6 => 7,
        Digit7 => 8,
        Digit8 => 9,
        Digit9 => 10,
        Digit0 => 11,
        Minus => 12,
        Equal => 13,
        Backspace => 14,
        Tab => 15,
        KeyQ => 16,
        KeyW => 17,
        KeyE => 18,
        KeyR => 19,
        KeyT => 20,
        KeyY => 21,
        KeyU => 22,
        KeyI => 23,
        KeyO => 24,
        KeyP => 25,
        BracketLeft => 26,
        BracketRight => 27,
        Enter => 28,
        ControlLeft => 29,
        KeyA => 30,
        KeyS => 31,
        KeyD => 32,
        KeyF => 33,
        KeyG => 34,
        KeyH => 35,
        KeyJ => 36,
        KeyK => 37,
        KeyL => 38,
        Semicolon => 39,
        Quote => 40,
        Backquote => 41,
        ShiftLeft => 42,
        Backslash => 43,
        KeyZ => 44,
        KeyX => 45,
        KeyC => 46,
        KeyV => 47,
        KeyB => 48,
        KeyN => 49,
        KeyM => 50,
        Comma => 51,
        Period => 52,
        Slash => 53,
        ShiftRight => 54,
        NumpadMultiply => 55,
        AltLeft => 56,
        Space => 57,
        CapsLock => 58,
        F1 => 59,
        F2 => 60,
        F3 => 61,
        F4 => 62,
        F5 => 63,
        F6 => 64,
        F7 => 65,
        F8 => 66,
        F9 => 67,
        F10 => 68,
        NumLock => 69,
        ScrollLock => 70,
        Numpad7 => 71,
        Numpad8 => 72,
        Numpad9 => 73,
        NumpadSubtract => 74,
        Numpad4 => 75,
        Numpad5 => 76,
        Numpad6 => 77,
        NumpadAdd => 78,
        Numpad1 => 79,
        Numpad2 => 80,
        Numpad3 => 81,
        Numpad0 => 82,
        NumpadDecimal => 83,
        IntlBackslash => 86,
        F11 => 87,
        F12 => 88,
        F13 => 100,
        F14 => 101,
        F15 => 102,
        F16 => 103,
        F17 => 104,
        F18 => 105,
        F19 => 106,
        F20 => 107,
        F21 => 108,
        F22 => 109,
        F23 => 110,
        F24 => 118,
        KanaMode => 112,
        IntlRo => 115,
        Convert => 121,
        NonConvert => 123,
        IntlYen => 125,
        NumpadComma => 126,
        NumpadEnter => 284,
        ControlRight => 285,
        NumpadDivide => 309,
        PrintScreen => 311,
        AltRight => 312,
        Pause => 325,
        Home => 327,
        ArrowUp => 328,
        PageUp => 329,
        ArrowLeft => 331,
        ArrowRight => 333,
        End => 335,
        ArrowDown => 336,
        PageDown => 337,
        Insert => 338,
        Delete => 339,
        SuperLeft => 347,
        SuperRight => 348,
        ContextMenu => 349,
        _ => 0,
    }
}

pub fn is_modifier(code: KeyCode) -> bool {
    use KeyCode::*;
    matches!(
        code,
        ShiftLeft | ShiftRight | ControlLeft | ControlRight | AltLeft | AltRight | SuperLeft | SuperRight | CapsLock
            | NumLock
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetaMode {
    Off,
    On,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meta8Bit {
    Off,
    Raw,
    Text,
}

/// Terminal and setup state the translation depends on.
#[derive(Clone, Debug)]
pub struct KbState {
    pub appl_keypad: bool,
    pub appl_cursor: bool,
    pub appl_escape: u8,
    pub send_8bit: bool,
    /// The Backspace key sends BS (otherwise DEL).
    pub bs_is_bs: bool,
    /// The Delete key sends the DEL character.
    pub del_is_del: bool,
    pub strict: bool,
    pub meta: MetaMode,
    pub meta_8bit: Meta8Bit,
    pub udk: HashMap<u8, Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub alt_left: bool,
    pub alt_right: bool,
}

impl Mods {
    pub fn bits(self) -> u16 {
        (if self.shift { MOD_SHIFT } else { 0 })
            | (if self.ctrl { MOD_CTRL } else { 0 })
            | (if self.alt { MOD_ALT } else { 0 })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum KeyAction {
    /// Not handled here: the text the key produces is to be sent.
    None,
    /// `text` asks for new-line conversion and local echo of the bytes.
    Send { bytes: Vec<u8>, text: bool },
    /// One of the `ID_CMD_*`, `ID_HOLD`, `ID_PRINT`, `ID_BREAK` codes.
    Command(u16),
    Macro(String),
    /// Menu command by its Windows resource ID.
    Menu(u32),
}

/// `$xx` hex escapes of user key strings.
pub fn hex2str(s: &str) -> Vec<u8> {
    crate::term::unescape_ini(s)
}

impl KbState {
    pub fn meta_active(&self, m: Mods) -> bool {
        match self.meta {
            MetaMode::Off => false,
            MetaMode::On => m.alt,
            MetaMode::Left => m.alt_left,
            MetaMode::Right => m.alt_right,
        }
    }

    fn csi(&self, s: &str) -> Vec<u8> {
        let mut v = if self.send_8bit { vec![0x9B] } else { vec![0x1B, b'['] };
        v.extend_from_slice(s.as_bytes());
        v
    }

    fn ss3(&self, s: &str) -> Vec<u8> {
        let mut v = if self.send_8bit { vec![0x8F] } else { vec![0x1B, b'O'] };
        v.extend_from_slice(s.as_bytes());
        v
    }

    /// GetKeyStr(): the sequence of a Tera Term key code.
    pub fn key_str(&self, id: u16, km: &KeyMap) -> KeyAction {
        let bin = |bytes: Vec<u8>| KeyAction::Send { bytes, text: false };
        let cursor = |c: &str| {
            if self.appl_cursor {
                self.ss3(c)
            } else {
                self.csi(c)
            }
        };
        let keypad = |appl: &str, normal: u8| {
            if self.appl_keypad {
                self.ss3(appl)
            } else {
                vec![normal]
            }
        };
        match id {
            ID_UP => bin(cursor("A")),
            ID_DOWN => bin(cursor("B")),
            ID_RIGHT => bin(cursor("C")),
            ID_LEFT => bin(cursor("D")),
            5..=14 => {
                let n = (id - ID_0) as u8;
                bin(keypad(&((b'p' + n) as char).to_string(), b'0' + n))
            }
            ID_MINUS => bin(keypad("m", b'-')),
            ID_COMMA => bin(keypad("l", b',')),
            ID_PERIOD => bin(keypad("n", b'.')),
            ID_SLASH => bin(keypad("o", b'/')),
            ID_ASTERISK => bin(keypad("j", b'*')),
            ID_PLUS => bin(keypad("k", b'+')),
            ID_ENTER => {
                if self.appl_keypad {
                    bin(self.ss3("M"))
                } else {
                    KeyAction::Send {
                        bytes: vec![0x0D],
                        text: true,
                    }
                }
            }
            22..=25 => bin(self.ss3(&((b'P' + (id - ID_PF1) as u8) as char).to_string())),
            ID_FIND => bin(self.csi("1~")),
            ID_INSERT => bin(self.csi("2~")),
            ID_REMOVE => bin(self.csi("3~")),
            ID_SELECT => bin(self.csi("4~")),
            ID_PREV => bin(self.csi("5~")),
            ID_NEXT => bin(self.csi("6~")),
            32..=46 => {
                // F6..F20 with the gaps of the VT220 layout
                const CODES: [u8; 15] = [17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34];
                bin(self.csi(&format!("{}~", CODES[(id - ID_F6) as usize])))
            }
            47..=51 => bin(self.csi(&format!("{}~", 11 + id - ID_XF1))),
            ID_UDK6..=ID_UDK20 => {
                let f = (id - ID_UDK6) as u8 + 6;
                match self.udk.get(&f) {
                    Some(b) if !b.is_empty() => bin(b.clone()),
                    // an undefined UDK acts as the plain function key
                    _ => self.key_str(ID_F6 + (id - ID_UDK6), km),
                }
            }
            ID_XBACKTAB => bin(self.csi("Z")),
            ID_HOLD | ID_PRINT | ID_BREAK | ID_CMD_EDIT_COPY..=ID_CMD_SCROLL_LOCK => KeyAction::Command(id),
            _ if id >= ID_USER1 && id < ID_USER1 + NUM_USER_KEYS => {
                let Some(u) = km.user.iter().find(|u| u.id == id) else {
                    return KeyAction::None;
                };
                match u.kind {
                    UserKeyType::Binary => bin(hex2str(&u.string)),
                    UserKeyType::Text => KeyAction::Send {
                        bytes: hex2str(&u.string),
                        text: true,
                    },
                    UserKeyType::Macro => KeyAction::Macro(u.string.clone()),
                    UserKeyType::Command => match u.string.trim().parse::<u32>() {
                        Ok(n) => KeyAction::Menu(n),
                        Err(_) => KeyAction::None,
                    },
                }
            }
            _ => KeyAction::None,
        }
    }

    /// VKey2KeyStr(): keys that are not in the key map.
    fn default_key(&self, code: KeyCode, m: Mods, km: &KeyMap) -> KeyAction {
        use KeyCode::*;
        let single = !m.shift && !m.ctrl && !m.alt;
        let shift = m.shift && !m.ctrl && !m.alt;
        let control = m.ctrl && !m.shift && !m.alt;
        let bin = |b: u8| KeyAction::Send {
            bytes: vec![b],
            text: false,
        };
        let relaxed = !self.strict;
        let ks = |id: u16| self.key_str(id, km);
        match code {
            Backspace => {
                if control {
                    bin(if self.bs_is_bs { 0x7F } else { 0x08 })
                } else if single {
                    bin(if self.bs_is_bs { 0x08 } else { 0x7F })
                } else {
                    KeyAction::None
                }
            }
            Enter if single => KeyAction::Send {
                bytes: vec![0x0D],
                text: true,
            },
            Escape if single => match self.appl_escape {
                1 => KeyAction::Send {
                    bytes: b"\x1bO[".to_vec(),
                    text: false,
                },
                2 => KeyAction::Send {
                    bytes: b"\x1b\x1b".to_vec(),
                    text: false,
                },
                3 => KeyAction::Send {
                    bytes: b"\x1b\x00".to_vec(),
                    text: false,
                },
                4 => KeyAction::Send {
                    bytes: b"\x1b\x1b[=27%~".to_vec(),
                    text: false,
                },
                _ => KeyAction::None,
            },
            Space if control => bin(0),
            Delete if single => {
                if self.del_is_del {
                    bin(0x7F)
                } else if relaxed {
                    ks(ID_REMOVE)
                } else {
                    KeyAction::None
                }
            }
            ArrowUp if single && relaxed => ks(ID_UP),
            ArrowDown if single && relaxed => ks(ID_DOWN),
            ArrowRight if single && relaxed => ks(ID_RIGHT),
            ArrowLeft if single && relaxed => ks(ID_LEFT),
            Insert if single && relaxed => ks(ID_INSERT),
            Home if single && relaxed => ks(ID_FIND),
            End if single && relaxed => ks(ID_SELECT),
            PageUp if single && relaxed => ks(ID_PREV),
            PageDown if single && relaxed => ks(ID_NEXT),
            F1 if single && relaxed => ks(ID_XF1),
            F2 if single && relaxed => ks(ID_XF1 + 1),
            F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 => {
                let n = match code {
                    F3 => 0,
                    F4 => 1,
                    F5 => 2,
                    F6 => 3,
                    F7 => 4,
                    F8 => 5,
                    F9 => 6,
                    _ => 7,
                };
                const PLAIN: [u16; 8] = [49, 50, 51, 32, 33, 34, 35, 36];
                const SHIFTED: [u16; 8] = [ID_F13, ID_F14, ID_HELP, ID_DO, ID_F17, 44, 45, ID_F20];
                if single {
                    ks(PLAIN[n])
                } else if shift {
                    ks(SHIFTED[n])
                } else {
                    KeyAction::None
                }
            }
            F11 if single && relaxed => ks(ID_F11),
            F12 if single && relaxed => ks(ID_F12),
            F13 if single && relaxed => ks(ID_F13),
            F14 if single && relaxed => ks(ID_F14),
            F15 if single && relaxed => ks(ID_HELP),
            F16 if single && relaxed => ks(ID_DO),
            F17 if single && relaxed => ks(ID_F17),
            F18 if single && relaxed => ks(44),
            F19 if single && relaxed => ks(45),
            F20 if single && relaxed => ks(ID_F20),
            Digit2 if control && relaxed => bin(0),
            Digit3 if control && relaxed => bin(0x1B),
            Digit4 if control && relaxed => bin(0x1C),
            Digit5 if control && relaxed => bin(0x1D),
            Digit6 if control && relaxed => bin(0x1E),
            Digit7 | Slash if control && relaxed => bin(0x1F),
            Digit8 if control && relaxed => bin(0x7F),
            IntlBackslash if m.ctrl && m.shift && relaxed => bin(0x7F),
            Backslash if control => bin(0x1C),
            _ => KeyAction::None,
        }
    }

    /// A key given by its PC scan code (the macro command `sendkcode`).
    pub fn key_scan(&self, scan: u16, km: &KeyMap) -> KeyAction {
        match km.lookup(scan) {
            0 => KeyAction::None,
            key => self.key_str(key, km),
        }
    }

    /// KeyDown(): translate a key press.
    pub fn key_down(&self, code: KeyCode, m: Mods, km: &KeyMap) -> KeyAction {
        if is_modifier(code) {
            return KeyAction::None;
        }
        let scan = scan_code(code);
        let mut key = 0;
        // the numeric keypad "." keeps its mapping even when Delete sends DEL
        if scan != 0 && (code != KeyCode::Delete || !self.del_is_del) {
            key = km.lookup(scan | m.bits());
        }
        if key == 0 {
            let mut mm = m;
            if self.meta_active(m) {
                mm.alt = false;
            }
            let a = self.default_key(code, mm, km);
            if let (true, KeyAction::Send { bytes, text }) = (self.meta_active(m), &a) {
                if bytes.len() == 1 {
                    return self.apply_meta(bytes[0], *text);
                }
            }
            return a;
        }
        self.key_str(key, km)
    }

    /// Alt as Meta: ESC prefix or the eighth bit.
    pub fn apply_meta(&self, b: u8, text: bool) -> KeyAction {
        match self.meta_8bit {
            Meta8Bit::Raw => KeyAction::Send {
                bytes: vec![b | 0x80],
                text: false,
            },
            Meta8Bit::Text => KeyAction::Send {
                bytes: vec![b | 0x80],
                text: true,
            },
            Meta8Bit::Off => KeyAction::Send {
                bytes: vec![0x1B, b],
                text,
            },
        }
    }
}

/// The control character Ctrl plus a printable key produces.
pub fn control_char(c: char) -> Option<u8> {
    match c {
        '@' | ' ' | '`' | '2' => Some(0),
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        '[' | '{' => Some(0x1B),
        '\\' | '|' => Some(0x1C),
        ']' | '}' => Some(0x1D),
        '^' | '~' | '6' => Some(0x1E),
        '_' | '/' | '-' => Some(0x1F),
        '?' => Some(0x7F),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> KbState {
        KbState {
            appl_keypad: false,
            appl_cursor: false,
            appl_escape: 0,
            send_8bit: false,
            bs_is_bs: true,
            del_is_del: true,
            strict: false,
            meta: MetaMode::Off,
            meta_8bit: Meta8Bit::Off,
            udk: HashMap::new(),
        }
    }

    fn km() -> KeyMap {
        KeyMap::parse(crate::settings::DEFAULT_KEYBOARD_CNF)
    }

    fn send(a: KeyAction) -> Vec<u8> {
        match a {
            KeyAction::Send { bytes, .. } => bytes,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn default_map_cursor_and_keypad() {
        let (km, mut s) = (km(), st());
        let none = Mods::default();
        assert_eq!(send(s.key_down(KeyCode::ArrowUp, none, &km)), b"\x1b[A");
        s.appl_cursor = true;
        assert_eq!(send(s.key_down(KeyCode::ArrowUp, none, &km)), b"\x1bOA");
        assert_eq!(send(s.key_down(KeyCode::Numpad5, none, &km)), b"5");
        s.appl_keypad = true;
        assert_eq!(send(s.key_down(KeyCode::Numpad5, none, &km)), b"\x1bOu");
        assert_eq!(send(s.key_down(KeyCode::NumpadEnter, none, &km)), b"\x1bOM");
        s.send_8bit = true;
        assert_eq!(send(s.key_down(KeyCode::Home, none, &km)), b"\x9b1~");
    }

    #[test]
    fn function_keys() {
        let (km, s) = (km(), st());
        let none = Mods::default();
        let shift = Mods {
            shift: true,
            ..Default::default()
        };
        // F1..F4 are the PF keys in the IBM key map, F5 the xterm F5
        assert_eq!(send(s.key_down(KeyCode::F1, none, &km)), b"\x1bOP");
        assert_eq!(send(s.key_down(KeyCode::F5, none, &km)), b"\x1b[15~");
        assert_eq!(send(s.key_down(KeyCode::F6, none, &km)), b"\x1b[17~");
        assert_eq!(send(s.key_down(KeyCode::F12, none, &km)), b"\x1b[24~");
        assert_eq!(send(s.key_down(KeyCode::F3, shift, &km)), b"\x1b[25~");
        assert_eq!(send(s.key_down(KeyCode::F10, shift, &km)), b"\x1b[34~");
        assert_eq!(send(s.key_down(KeyCode::Tab, shift, &km)), b"\x1b[Z");
        // without a key map the xterm sequences of F1..F4 are used
        let empty = KeyMap::default();
        assert_eq!(send(s.key_down(KeyCode::F1, none, &empty)), b"\x1b[11~");
        assert_eq!(send(s.key_down(KeyCode::F4, none, &empty)), b"\x1b[14~");
    }

    #[test]
    fn shortcuts_and_user_keys() {
        let s = st();
        let mut text = crate::settings::DEFAULT_KEYBOARD_CNF.to_owned();
        text.push_str("\r\nUser1=1083,0,telnet$20x\r\nUser2=1084,1,$0D\r\nUser3=1085,2,test.ttl\r\nUser4=1086,3,50110\r\n");
        let km = KeyMap::parse(&text);
        let ctrl = Mods {
            ctrl: true,
            ..Default::default()
        };
        let shift = Mods {
            shift: true,
            ..Default::default()
        };
        assert_eq!(s.key_down(KeyCode::Insert, ctrl, &km), KeyAction::Command(ID_CMD_EDIT_COPY));
        assert_eq!(s.key_down(KeyCode::Insert, shift, &km), KeyAction::Command(ID_CMD_EDIT_PASTE));
        assert_eq!(s.key_down(KeyCode::PageUp, ctrl, &km), KeyAction::Command(ID_CMD_PAGE_UP));
        assert_eq!(s.key_down(KeyCode::Tab, ctrl, &km), KeyAction::Command(ID_CMD_NEXT_WIN));
        assert_eq!(s.key_down(KeyCode::ScrollLock, Mods::default(), &km), KeyAction::Command(ID_CMD_SCROLL_LOCK));
        assert_eq!(send(s.key_down(KeyCode::F1, ctrl, &km)), b"telnet x");
        assert_eq!(
            s.key_down(KeyCode::F2, ctrl, &km),
            KeyAction::Send {
                bytes: vec![13],
                text: true
            }
        );
        assert_eq!(s.key_down(KeyCode::F3, ctrl, &km), KeyAction::Macro("test.ttl".into()));
        assert_eq!(s.key_down(KeyCode::F4, ctrl, &km), KeyAction::Menu(50110));
    }

    #[test]
    fn backspace_delete_and_control_digits() {
        let (km, mut s) = (km(), st());
        let none = Mods::default();
        let ctrl = Mods {
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(send(s.key_down(KeyCode::Backspace, none, &km)), [8]);
        assert_eq!(send(s.key_down(KeyCode::Backspace, ctrl, &km)), [0x7F]);
        s.bs_is_bs = false;
        assert_eq!(send(s.key_down(KeyCode::Backspace, none, &km)), [0x7F]);
        assert_eq!(send(s.key_down(KeyCode::Delete, none, &km)), [0x7F]);
        s.del_is_del = false;
        assert_eq!(send(s.key_down(KeyCode::Delete, none, &km)), b"\x1b[3~");
        assert_eq!(send(s.key_down(KeyCode::Digit3, ctrl, &km)), [0x1B]);
        assert_eq!(send(s.key_down(KeyCode::Space, ctrl, &km)), [0]);
        assert_eq!(s.key_down(KeyCode::KeyA, none, &km), KeyAction::None);
    }

    #[test]
    fn meta_and_udk() {
        let (km, mut s) = (km(), st());
        let alt = Mods {
            alt: true,
            alt_left: true,
            ..Default::default()
        };
        s.meta = MetaMode::On;
        assert_eq!(send(s.key_down(KeyCode::Backspace, alt, &km)), [0x1B, 8]);
        s.meta_8bit = Meta8Bit::Raw;
        assert_eq!(send(s.key_down(KeyCode::Backspace, alt, &km)), [0x88]);
        s.meta = MetaMode::Right;
        assert_eq!(s.key_down(KeyCode::Backspace, alt, &km), KeyAction::None);
        let ctrl = Mods {
            ctrl: true,
            ..Default::default()
        };
        // Ctrl+F6 is UDK6
        assert_eq!(send(s.key_down(KeyCode::F6, ctrl, &km)), b"\x1b[17~");
        s.udk.insert(6, b"hello".to_vec());
        assert_eq!(send(s.key_down(KeyCode::F6, ctrl, &km)), b"hello");
    }

    #[test]
    fn control_characters() {
        assert_eq!(control_char('c'), Some(3));
        assert_eq!(control_char('['), Some(0x1B));
        assert_eq!(control_char('1'), None);
        assert_eq!(key_name(ID_XBACKTAB), Some("XBackTab"));
        assert_eq!(key_name(ID_CMD_SCROLL_LOCK), Some("ScrollLock"));
    }
}
