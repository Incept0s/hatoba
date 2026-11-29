//! TERATERM.INI: the same file, sections and key names as the Windows version.
//!
//! Values are kept in the INI document itself and read through typed
//! accessors, so every key of the original (and keys of future versions) is
//! preserved on save even where this port has no use for it.

use crate::ini::Ini;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const SECTION: &str = "Tera Term";
const UPSTREAM_INI: &str = include_str!("../upstream/installer/release/TERATERM.INI");

/// The shipped TERATERM.INI with this program's name as the window title.
pub fn default_ini() -> &'static str {
    static D: OnceLock<String> = OnceLock::new();
    D.get_or_init(|| UPSTREAM_INI.replacen("\nTitle=Tera Term", "\nTitle=Hatoba", 1))
}
pub const DEFAULT_KEYBOARD_CNF: &str = include_str!("../upstream/installer/release/IBMKEYB.CNF");

fn defaults() -> &'static Ini {
    static D: OnceLock<Ini> = OnceLock::new();
    D.get_or_init(|| {
        let mut ini = Ini::parse(default_ini());
        // values that only make sense on Windows
        ini.set(SECTION, "ViewlogEditor", "xdg-open");
        ini.set(SECTION, "MouseCursor", "IBEAM");
        // additions of this port
        ini.set(SECTION, "AutoSuggest", "on");
        ini.set(SECTION, "DisablePasteMouseMButton", "off");
        ini
    })
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home_dir().join(fallback),
    }
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Where TERATERM.INI, KEYBOARD.CNF and ssh_known_hosts live.  As on Windows,
/// a TERATERM.INI next to the executable selects portable mode.
pub fn config_dir() -> PathBuf {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| {
        if let Some(d) = std::env::var_os("HATOBA_HOME").or_else(|| std::env::var_os("TERATERM_HOME")) {
            return PathBuf::from(d);
        }
        let exe = exe_dir();
        if exe.join("TERATERM.INI").is_file() {
            return exe;
        }
        if cfg!(target_os = "macos") {
            home_dir().join("Library/Application Support/Hatoba")
        } else {
            xdg("XDG_CONFIG_HOME", ".config").join("hatoba")
        }
    })
    .clone()
}

/// Default directory of log files and other files this program writes.
pub fn log_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        home_dir().join("Library/Logs/Hatoba")
    } else {
        xdg("XDG_STATE_HOME", ".local/state").join("hatoba")
    }
}

pub fn runtime_dir() -> PathBuf {
    let base = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => std::env::temp_dir().join(format!("hatoba-{}", unsafe { libc::getuid() })),
    };
    let d = base.join("hatoba");
    let _ = std::fs::create_dir_all(&d);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    }
    d
}

/// Read-only files shipped with the program: lang/, theme/, help/, macros.
pub fn data_dir() -> PathBuf {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| {
        let exe = exe_dir();
        let mut candidates = Vec::new();
        if let Some(d) = std::env::var_os("HATOBA_DATA").or_else(|| std::env::var_os("TERATERM_DATA")) {
            candidates.push(PathBuf::from(d));
        }
        candidates.push(exe.join("../share/hatoba"));
        candidates.push(exe.join("../Resources/share/hatoba")); // macOS bundle
        candidates.push(exe.join("../Resources"));
        candidates.push(exe.join("share/hatoba"));
        candidates.push(PathBuf::from("/usr/share/hatoba"));
        candidates.push(PathBuf::from("/usr/local/share/hatoba"));
        candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/share"));
        candidates
            .into_iter()
            .find(|c| c.join("lang").is_dir() || c.join("help").is_dir())
            .map(|c| c.canonicalize().unwrap_or(c))
            .unwrap_or_else(|| exe.clone())
    })
    .clone()
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub ini: Ini,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Clone, Debug, PartialEq)]
pub struct FontSpec {
    pub name: String,
    /// Character height in pixels (Windows stores a negative LOGFONT height).
    pub size: f32,
    pub charset: i32,
}

impl FontSpec {
    pub fn parse(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.split(',').map(str::trim).collect();
        let name = parts.first()?.to_string();
        if name.is_empty() {
            return None;
        }
        let h: f32 = parts.get(2).and_then(|v| v.parse().ok()).unwrap_or(-16.0);
        let size = if h == 0.0 { 16.0 } else { h.abs() };
        Some(Self {
            name,
            size,
            charset: parts.get(3).and_then(|v| v.parse().ok()).unwrap_or(1),
        })
    }

    pub fn to_ini(&self) -> String {
        format!(
            "{},0,-{},{}",
            self.name,
            self.size.round() as i32,
            self.charset
        )
    }
}

impl Settings {
    pub fn default_path() -> PathBuf {
        config_dir().join("TERATERM.INI")
    }

    /// Load the given file (or the default one), creating the configuration
    /// directory with the shipped defaults on first start.
    pub fn load(path: Option<&Path>) -> Self {
        let path = path.map(Path::to_path_buf).unwrap_or_else(|| {
            let p = Self::default_path();
            first_run_setup(&p);
            p
        });
        let ini = Ini::load(&path).unwrap_or_else(|_| Ini::parse(default_ini()));
        Self { ini, path }
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_as(&self.path)
    }

    pub fn save_as(&self, path: &Path) -> std::io::Result<()> {
        if self.on("IniAutoBackup") && path.is_file() {
            backup_once(path);
        }
        self.ini.save(path)
    }

    /// Write only the given `(section, key)` values to the INI file, leaving
    /// everything else in the file as it is (used where a choice should
    /// stick without "Save setup", like the theme).
    pub fn save_keys(&self, keys: &[(&str, &str)]) -> std::io::Result<()> {
        let mut disk = Ini::load(&self.path).unwrap_or_default();
        for (section, key) in keys {
            match self.ini.get(section, key) {
                Some(v) => disk.set(section, key, v),
                None => disk.remove(section, key),
            }
        }
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        disk.save(&self.path)
    }

    /// Forget a value so that the shipped default applies again.
    pub fn unset(&mut self, key: &str) {
        self.ini.remove(SECTION, key);
    }

    pub fn get<'a>(&'a self, section: &str, key: &str) -> &'a str {
        match self.ini.get(section, key) {
            Some(v) => v,
            None => defaults().get(section, key).unwrap_or(""),
        }
    }

    pub fn get_or<'a>(&'a self, section: &str, key: &str, default: &'a str) -> &'a str {
        match self.ini.get(section, key) {
            Some(v) => v,
            None => defaults().get(section, key).unwrap_or(default),
        }
    }

    pub fn str(&self, key: &str) -> &str {
        self.get(SECTION, key)
    }

    pub fn set_in(&mut self, section: &str, key: &str, value: impl AsRef<str>) {
        self.ini.set(section, key, value.as_ref());
    }

    pub fn set(&mut self, key: &str, value: impl AsRef<str>) {
        self.ini.set(SECTION, key, value.as_ref());
    }

    pub fn is_on(v: &str) -> bool {
        v.eq_ignore_ascii_case("on") || v == "1" || v.eq_ignore_ascii_case("yes")
    }

    pub fn on(&self, key: &str) -> bool {
        Self::is_on(self.str(key))
    }

    pub fn on_in(&self, section: &str, key: &str) -> bool {
        Self::is_on(self.get(section, key))
    }

    pub fn set_on(&mut self, key: &str, v: bool) {
        self.set(key, if v { "on" } else { "off" });
    }

    pub fn int(&self, key: &str) -> i64 {
        self.int_in(SECTION, key)
    }

    pub fn int_in(&self, section: &str, key: &str) -> i64 {
        parse_int(self.get(section, key)).unwrap_or_else(|| {
            defaults()
                .get(section, key)
                .and_then(parse_int)
                .unwrap_or(0)
        })
    }

    pub fn int_or(&self, key: &str, default: i64) -> i64 {
        match self.ini.get(SECTION, key).and_then(parse_int) {
            Some(v) => v,
            None => defaults()
                .get(SECTION, key)
                .and_then(parse_int)
                .unwrap_or(default),
        }
    }

    pub fn set_int(&mut self, key: &str, v: i64) {
        self.set(key, v.to_string());
    }

    /// Comma separated integers (`TerminalSize=80,24`).
    pub fn ints(&self, key: &str) -> Vec<i64> {
        self.ints_in(SECTION, key)
    }

    pub fn ints_in(&self, section: &str, key: &str) -> Vec<i64> {
        self.get(section, key)
            .split(',')
            .filter_map(|p| parse_int(p.trim()))
            .collect()
    }

    pub fn set_ints(&mut self, key: &str, v: &[i64]) {
        let s: Vec<String> = v.iter().map(|i| i.to_string()).collect();
        self.set(key, s.join(","));
    }

    /// `VTColor=fr,fg,fb,br,bg,bb`
    pub fn color_pair(&self, key: &str) -> (Rgb, Rgb) {
        let v = self.ints(key);
        let d = defaults()
            .get(SECTION, key)
            .map(|s| {
                s.split(',')
                    .filter_map(|p| parse_int(p.trim()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let at = |i: usize| -> u8 {
            v.get(i)
                .or_else(|| d.get(i))
                .copied()
                .unwrap_or(0)
                .clamp(0, 255) as u8
        };
        (Rgb(at(0), at(1), at(2)), Rgb(at(3), at(4), at(5)))
    }

    pub fn set_color_pair(&mut self, key: &str, fg: Rgb, bg: Rgb) {
        self.set(
            key,
            format!("{},{},{},{},{},{}", fg.0, fg.1, fg.2, bg.0, bg.1, bg.2),
        );
    }

    /// The 16 ANSI colours from `ANSIColor=idx,r,g,b, ...`.
    pub fn ansi_colors(&self) -> [Rgb; 16] {
        let mut out = [Rgb(0, 0, 0); 16];
        for src in [defaults().get(SECTION, "ANSIColor").unwrap_or(""), self.str("ANSIColor")] {
            let v: Vec<i64> = src
                .split(',')
                .filter_map(|p| parse_int(p.trim()))
                .collect();
            for q in v.chunks_exact(4) {
                if (0..16).contains(&q[0]) {
                    out[q[0] as usize] = Rgb(
                        q[1].clamp(0, 255) as u8,
                        q[2].clamp(0, 255) as u8,
                        q[3].clamp(0, 255) as u8,
                    );
                }
            }
        }
        out
    }

    pub fn set_ansi_colors(&mut self, c: &[Rgb; 16]) {
        let parts: Vec<String> = c
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{},{},{},{}", i, c.0, c.1, c.2))
            .collect();
        self.set("ANSIColor", parts.join(", "));
    }

    pub fn font(&self, key: &str) -> Option<FontSpec> {
        FontSpec::parse(self.str(key))
    }

    pub fn terminal_size(&self) -> (usize, usize) {
        let v = self.ints("TerminalSize");
        let c = v.first().copied().unwrap_or(80).clamp(1, 1000) as usize;
        let r = v.get(1).copied().unwrap_or(24).clamp(1, 500) as usize;
        (c, r)
    }

    pub fn hosts(&self) -> Vec<String> {
        self.ini.list("Hosts", "Host")
    }

    /// Put `host` first in the history list, as the Windows version does.
    pub fn add_host(&mut self, host: &str) {
        if host.is_empty() || !self.on("HistoryList") {
            return;
        }
        let mut list = self.hosts();
        list.retain(|h| h != host);
        list.insert(0, host.to_owned());
        list.truncate(200);
        self.ini.set_list("Hosts", "Host", &list);
    }

    /// A file name relative to the configuration directory.
    pub fn resolve(&self, name: &str) -> PathBuf {
        resolve_path(self.path.parent().unwrap_or(Path::new(".")), name)
    }

    pub fn file_dir(&self) -> PathBuf {
        let d = self.str("FileDir");
        if d.is_empty() {
            home_dir()
        } else {
            expand_path(d)
        }
    }

    pub fn log_default_dir(&self) -> PathBuf {
        let d = self.str("LogDefaultPath");
        if d.is_empty() {
            let l = log_dir();
            let _ = std::fs::create_dir_all(&l);
            l
        } else {
            expand_path(d)
        }
    }
}

pub fn parse_int(s: &str) -> Option<i64> {
    let s = s.trim().trim_matches('"');
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).ok();
    }
    s.parse::<i64>().ok()
}

/// `~`, `$VAR`, `${VAR}` and `%VAR%` expansion plus backslash separators,
/// so paths written by the Windows version keep working.
pub fn expand_path(s: &str) -> PathBuf {
    let mut out = String::new();
    let s = s.trim().trim_matches('"');
    let mut rest = s;
    if let Some(r) = rest.strip_prefix('~') {
        if r.is_empty() || r.starts_with('/') || r.starts_with('\\') {
            out.push_str(&home_dir().to_string_lossy());
            rest = r;
        }
    }
    let chars: Vec<char> = rest.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '%' {
            if let Some(end) = chars[i + 1..].iter().position(|&x| x == '%') {
                let name: String = chars[i + 1..i + 1 + end].iter().collect();
                if !name.is_empty() {
                    if let Some(v) = env_compat(&name) {
                        out.push_str(&v);
                        i += end + 2;
                        continue;
                    }
                }
            }
        } else if c == '$' && i + 1 < chars.len() {
            let (name, skip) = if chars[i + 1] == '{' {
                match chars[i + 2..].iter().position(|&x| x == '}') {
                    Some(end) => (chars[i + 2..i + 2 + end].iter().collect::<String>(), end + 3),
                    None => (String::new(), 0),
                }
            } else {
                let n: String = chars[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                    .collect();
                let l = n.len();
                (n, l + 1)
            };
            if !name.is_empty() {
                if let Some(v) = env_compat(&name) {
                    out.push_str(&v);
                    i += skip;
                    continue;
                }
            }
        }
        out.push(if c == '\\' { '/' } else { c });
        i += 1;
    }
    PathBuf::from(out)
}

/// Environment lookup that also answers the Windows names macros and INI
/// files commonly use.
pub fn env_compat(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(name) {
        return Some(v);
    }
    let home = home_dir().to_string_lossy().into_owned();
    match name.to_ascii_uppercase().as_str() {
        "USERPROFILE" | "HOMEPATH" => Some(home),
        "HOMEDRIVE" => Some(String::new()),
        "APPDATA" | "LOCALAPPDATA" => Some(xdg("XDG_CONFIG_HOME", ".config").to_string_lossy().into_owned()),
        "TEMP" | "TMP" => Some(std::env::temp_dir().to_string_lossy().into_owned()),
        "USERNAME" => std::env::var("USER").ok(),
        "COMPUTERNAME" => nix::unistd::gethostname()
            .ok()
            .map(|h| h.to_string_lossy().into_owned()),
        "OS" => Some(std::env::consts::OS.to_owned()),
        _ => None,
    }
}

pub fn resolve_path(base: &Path, name: &str) -> PathBuf {
    let p = expand_path(name);
    if p.is_absolute() {
        p
    } else {
        base.join(p)
    }
}

fn backup_once(path: &Path) {
    // one backup per program version, like the Windows IniAutoBackup
    let bak = path.with_extension(format!("INI.{}.bak", env!("CARGO_PKG_VERSION")));
    if !bak.exists() {
        let _ = std::fs::copy(path, bak);
    }
}

fn first_run_setup(ini_path: &Path) {
    let Some(dir) = ini_path.parent() else { return };
    if ini_path.is_file() {
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let _ = std::fs::write(ini_path, default_ini());
    let kb = dir.join("KEYBOARD.CNF");
    if !kb.exists() {
        let _ = std::fs::write(kb, DEFAULT_KEYBOARD_CNF);
    }
    let kh = dir.join("ssh_known_hosts");
    if !kh.exists() {
        let _ = std::fs::write(kh, "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s() -> Settings {
        Settings {
            ini: Ini::default(),
            path: PathBuf::from("/tmp/x/TERATERM.INI"),
        }
    }

    #[test]
    fn defaults_come_from_shipped_ini() {
        let s = s();
        assert_eq!(s.terminal_size(), (80, 24));
        assert_eq!(s.str("TermType"), "xterm");
        assert!(s.on("Telnet"));
        assert_eq!(s.int("TelPort"), 23);
        assert_eq!(s.color_pair("VTColor"), (Rgb(255, 255, 255), Rgb(0, 0, 0)));
        assert_eq!(s.ansi_colors()[4], Rgb(128, 128, 255));
        assert_eq!(s.int_in("TTSSH", "HeartBeat"), 300);
    }

    #[test]
    fn overrides_and_lists() {
        let mut s = s();
        s.set("TerminalSize", "132,43");
        assert_eq!(s.terminal_size(), (132, 43));
        s.add_host("a");
        s.add_host("b");
        s.add_host("a");
        assert_eq!(&s.hosts()[..2], &["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn font_spec() {
        let f = FontSpec::parse("Terminal,0,-19,128").unwrap();
        assert_eq!(f.name, "Terminal");
        assert_eq!(f.size, 19.0);
        assert_eq!(f.to_ini(), "Terminal,0,-19,128");
        assert!(FontSpec::parse("").is_none());
    }

    #[test]
    fn path_expansion() {
        std::env::set_var("TT_TEST_VAR", "/x");
        assert_eq!(expand_path("%TT_TEST_VAR%\\a"), PathBuf::from("/x/a"));
        assert_eq!(expand_path("$TT_TEST_VAR/a"), PathBuf::from("/x/a"));
        assert_eq!(expand_path("${TT_TEST_VAR}b"), PathBuf::from("/xb"));
        assert_eq!(expand_path("theme\\a.ini"), PathBuf::from("theme/a.ini"));
    }
}
