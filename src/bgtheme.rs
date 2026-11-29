//! Background image themes and colour themes (themefile.cpp, the "BG"
//! section of TERATERM.INI and the files below `theme/`).

use crate::ini::Ini;
use crate::settings::{parse_int, Rgb, Settings};
use eframe::egui::{self, Color32, Rect, TextureHandle, Vec2};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pattern {
    Stretch,
    Tile,
    Center,
    FitWidth,
    FitHeight,
    AutoFit,
}

impl Pattern {
    fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "stretch" => Self::Stretch,
            "tile" => Self::Tile,
            "center" => Self::Center,
            "fitwidth" => Self::FitWidth,
            "fitheight" => Self::FitHeight,
            "autofit" => Self::AutoFit,
            _ => return None,
        })
    }

    pub const NAMES: [&'static str; 6] = ["Stretch", "Tile", "Center", "FitWidth", "FitHeight", "AutoFit"];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn from_index(i: usize) -> Self {
        [Self::Stretch, Self::Tile, Self::Center, Self::FitWidth, Self::FitHeight, Self::AutoFit][i.min(5)]
    }
}

/// A background theme as read from a theme file.
#[derive(Clone, Debug, PartialEq)]
pub struct BgTheme {
    pub enable: bool,
    pub file: String,
    pub pattern: Pattern,
    pub base: Rgb,
    /// Opacity of the picture over the base colour.
    pub alpha: u8,
    pub wallpaper: bool,
    pub wallpaper_alpha: u8,
    pub fade: Rgb,
    pub fade_alpha: u8,
    pub reverse_text_alpha: u8,
}

impl Default for BgTheme {
    fn default() -> Self {
        Self {
            enable: false,
            file: String::new(),
            pattern: Pattern::Stretch,
            base: Rgb(0, 0, 0),
            alpha: 255,
            wallpaper: false,
            wallpaper_alpha: 255,
            fade: Rgb(0, 0, 0),
            fade_alpha: 0,
            reverse_text_alpha: 255,
        }
    }
}

fn rgb(s: &str) -> Option<Rgb> {
    let v: Vec<i64> = s.split(',').filter_map(|p| parse_int(p.trim())).collect();
    (v.len() >= 3).then(|| Rgb(v[0].clamp(0, 255) as u8, v[1].clamp(0, 255) as u8, v[2].clamp(0, 255) as u8))
}

/// Values in theme files may carry a trailing `; comment`.
fn val<'a>(ini: &'a Ini, section: &str, key: &str) -> Option<&'a str> {
    let v = ini.get(section, key)?;
    let v = v.split(';').next().unwrap_or("").trim();
    (!v.is_empty()).then_some(v)
}

/// Pick one file for a pattern that may contain `*` / `?` in its last part.
pub fn pick_file(base: &Path, pattern: &str) -> Option<PathBuf> {
    let pattern = pattern.replace('\\', "/");
    let full = if Path::new(&pattern).is_absolute() { PathBuf::from(&pattern) } else { base.join(&pattern) };
    if !pattern.contains(['*', '?']) {
        if full.exists() {
            return Some(full);
        }
        // Windows file systems are case-insensitive
        let dir = full.parent()?;
        let want = full.file_name()?.to_string_lossy().to_lowercase();
        return std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).find(|p| {
            p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == want)
        });
    }
    let dir = full.parent()?;
    let pat = full.file_name()?.to_string_lossy().to_lowercase();
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.file_name().is_some_and(|n| wild(&pat, &n.to_string_lossy().to_lowercase())))
        .collect();
    if found.is_empty() {
        return None;
    }
    found.sort();
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize ^ d.as_secs() as usize)
        .unwrap_or(0);
    Some(found.swap_remove(n % found.len()))
}

/// `*` and `?` matching.
pub fn wild(pat: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), text.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

impl BgTheme {
    pub fn load(path: &Path) -> Option<Self> {
        let ini = Ini::load(path).ok()?;
        let s = "BG Theme";
        if !ini.has_section(s) {
            return None;
        }
        let mut t = Self::default();
        let int = |k: &str| val(&ini, s, k).and_then(parse_int);
        t.enable = int("BGDestEnable").unwrap_or(0) != 0;
        let dir = path.parent().unwrap_or(Path::new("."));
        // simple form first, the advanced keys override it
        if let Some(f) = val(&ini, s, "BGPictureFile").or(val(&ini, s, "BGDestFile")) {
            t.file = pick_file(dir, f).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        }
        if let Some(p) = val(&ini, s, "BGPicturePattern").or(val(&ini, s, "BGDestPattern")).and_then(Pattern::parse) {
            t.pattern = p;
        }
        if let Some(c) = val(&ini, s, "BGPictureBaseColor").or(val(&ini, s, "BGDestColor")).and_then(rgb) {
            t.base = c;
        }
        if let Some(a) = int("BGDestAlpha") {
            t.alpha = a.clamp(0, 255) as u8;
        }
        if val(&ini, s, "BGDestType").is_some_and(|v| v.eq_ignore_ascii_case("color")) {
            t.file.clear();
        }
        // Src1: the desktop wallpaper
        let src1 = int("BGSrc1Enable").unwrap_or(1) != 0;
        t.wallpaper = src1 && val(&ini, s, "BGSrc1Type").is_some_and(|v| v.eq_ignore_ascii_case("wallpaper"));
        if let Some(a) = int("BGPictureTone") {
            t.wallpaper_alpha = 255 - a.clamp(0, 255) as u8;
        }
        if let Some(a) = int("BGSrc1Alpha") {
            t.wallpaper_alpha = a.clamp(0, 255) as u8;
        }
        // Src2: a colour laid over everything
        if let Some(a) = int("BGFadeTone") {
            t.fade_alpha = 255 - a.clamp(0, 255) as u8;
        }
        if let Some(a) = int("BGSrc2Alpha") {
            t.fade_alpha = a.clamp(0, 255) as u8;
        }
        if let Some(c) = val(&ini, s, "BGFadeColor").and_then(rgb) {
            t.fade = c;
        }
        if let Some(c) = val(&ini, s, "BGSrc2Color").and_then(rgb) {
            t.fade = c;
        }
        if int("BGSrc2Enable") == Some(0) {
            t.fade_alpha = 0;
        }
        if let Some(a) = int("BGReverseTextTone") {
            t.reverse_text_alpha = a.clamp(0, 255) as u8;
        }
        if let Some(a) = int("BGReverseTextAlpha") {
            t.reverse_text_alpha = a.clamp(0, 255) as u8;
        }
        Some(t)
    }

    /// Write the theme in the format the Windows theme editor writes.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut ini = Ini::load(path).unwrap_or_default();
        let s = "BG Theme";
        let c = |c: Rgb| format!("{},{},{}", c.0, c.1, c.2);
        ini.set(s, "BGDestEnable", if self.enable { "1" } else { "0" });
        ini.set(s, "BGDestFile", &self.file);
        ini.set(s, "BGDestType", if self.file.is_empty() { "color" } else { "picture" });
        ini.set(s, "BGDestPattern", Pattern::NAMES[self.pattern.index()]);
        ini.set(s, "BGDestColor", &c(self.base));
        ini.set(s, "BGDestAlpha", &self.alpha.to_string());
        ini.set(s, "BGSrc1Enable", if self.wallpaper { "1" } else { "0" });
        ini.set(s, "BGSrc1Type", "wallpaper");
        ini.set(s, "BGSrc1Alpha", &self.wallpaper_alpha.to_string());
        ini.set(s, "BGSrc2Enable", if self.fade_alpha > 0 { "1" } else { "0" });
        ini.set(s, "BGSrc2Type", "color");
        ini.set(s, "BGSrc2Alpha", &self.fade_alpha.to_string());
        ini.set(s, "BGSrc2Color", &c(self.fade));
        ini.set(s, "BGReverseTextAlpha", &self.reverse_text_alpha.to_string());
        ini.save(path)
    }
}

/// The TERATERM.INI key for a colour of a theme file: theme files say
/// `BoldColor` where the INI file says `VTBoldColor`.
fn ini_key(theme_key: &str) -> &str {
    match theme_key {
        "BoldColor" => "VTBoldColor",
        "BlinkColor" => "VTBlinkColor",
        "ReverseColor" => "VTReverseColor",
        k => k,
    }
}

/// Text colours a BG theme file may override (`VTFore=` ... in "BG Theme").
pub fn apply_bg_colors(ts: &mut Settings, path: &Path) {
    let Ok(ini) = Ini::load(path) else { return };
    let s = "BG Theme";
    for (key, f, b) in [
        ("VTColor", "VTFore", "VTBack"),
        ("BoldColor", "VTBoldFore", "VTBoldBack"),
        ("BlinkColor", "VTBlinkFore", "VTBlinkBack"),
        ("ReverseColor", "VTReverseFore", "VTReverseBack"),
        ("URLColor", "URLFore", "URLBack"),
        ("VTUnderlineColor", "VTUnderlineFore", "VTUnderlineBack"),
    ] {
        let key = ini_key(key);
        let (mut fg, mut bg) = ts.color_pair(key);
        let (nf, nb) = (val(&ini, s, f).and_then(rgb), val(&ini, s, b).and_then(rgb));
        if nf.is_none() && nb.is_none() {
            continue;
        }
        fg = nf.unwrap_or(fg);
        bg = nb.unwrap_or(bg);
        ts.set_color_pair(key, fg, bg);
    }
    // ANSI colours by name, in wire order
    const NAMES: [&str; 16] = [
        "Back", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "Fore", "DarkBack", "DarkRed", "DarkGreen",
        "DarkYellow", "DarkBlue", "DarkMagenta", "DarkCyan", "DarkFore",
    ];
    let mut ansi = ts.ansi_colors();
    let mut changed = false;
    for (i, name) in NAMES.iter().enumerate() {
        if let Some(c) = val(&ini, s, name).and_then(rgb) {
            // the theme file numbers them like the INI file does
            ansi[i] = c;
            changed = true;
        }
    }
    if changed {
        ts.set_ansi_colors(&ansi);
    }
}

/// Load a colour theme (`[Color Theme]`) into the settings.
pub fn apply_color_theme(ts: &mut Settings, path: &Path) -> bool {
    let Ok(ini) = Ini::load(path) else { return false };
    let s = "Color Theme";
    if !ini.has_section(s) {
        return false;
    }
    let nums = |key: &str| -> Vec<i64> {
        val(&ini, s, key)
            .map(|v| v.split(',').filter_map(|p| parse_int(p.trim())).collect())
            .unwrap_or_default()
    };
    let c = |v: &[i64], i: usize| Rgb(v[i].clamp(0, 255) as u8, v[i + 1].clamp(0, 255) as u8, v[i + 2].clamp(0, 255) as u8);
    for (key, attr) in [
        ("VTColor", ""),
        ("BoldColor", "EnableBoldAttrColor"),
        ("BlinkColor", "EnableBlinkAttrColor"),
        ("ReverseColor", "EnableReverseAttrColor"),
        ("URLColor", "EnableURLColor"),
        ("VTUnderlineColor", "UnderlineAttrColor"),
    ] {
        let v = nums(key);
        if v.first().copied().unwrap_or(0) == 0 {
            continue;
        }
        let enable = v.get(1).copied().unwrap_or(0) != 0;
        if !attr.is_empty() {
            ts.set_on(attr, enable);
        }
        if enable && v.len() >= 8 {
            ts.set_color_pair(ini_key(key), c(&v, 2), c(&v, 5));
        }
    }
    let v = nums("ANSIColor");
    if v.first().copied().unwrap_or(0) != 0 && v.len() >= 2 + 48 {
        // the theme lists them in wire order (0-7 dark, 8-15 bright); the
        // INI file keeps bright and dark swapped
        let th: Vec<Rgb> = (0..16).map(|i| c(&v, 2 + i * 3)).collect();
        let mut ansi = [Rgb(0, 0, 0); 16];
        ansi[0] = th[0];
        ansi[15] = th[7];
        ansi[8] = th[8];
        ansi[7] = th[15];
        for i in 1..7 {
            ansi[i] = th[i + 8];
            ansi[i + 8] = th[i];
        }
        ts.set_ansi_colors(&ansi);
    }
    true
}

/// Save the current colours as a colour theme file.
pub fn save_color_theme(ts: &Settings, path: &Path, name: &str) -> std::io::Result<()> {
    let mut ini = Ini::default();
    let s = "Color Theme";
    ini.set(s, "Theme", name);
    for (key, attr) in [
        ("VTColor", ""),
        ("BoldColor", "EnableBoldAttrColor"),
        ("BlinkColor", "EnableBlinkAttrColor"),
        ("ReverseColor", "EnableReverseAttrColor"),
        ("URLColor", "EnableURLColor"),
        ("VTUnderlineColor", "UnderlineAttrColor"),
    ] {
        let (f, b) = ts.color_pair(ini_key(key));
        let en = attr.is_empty() || ts.on(attr);
        ini.set(
            s,
            key,
            &format!("1,{}, {},{},{}, {},{},{}", en as u8, f.0, f.1, f.2, b.0, b.1, b.2),
        );
    }
    let a = ts.ansi_colors();
    let mut th = [Rgb(0, 0, 0); 16];
    th[0] = a[0];
    th[7] = a[15];
    th[8] = a[8];
    th[15] = a[7];
    for i in 1..7 {
        th[i] = a[i + 8];
        th[i + 8] = a[i];
    }
    let list: Vec<String> = th.iter().map(|c| format!("{},{},{}", c.0, c.1, c.2)).collect();
    ini.set(s, "ANSIColor", &format!("1,1, {}", list.join(", ")));
    ini.save(path)
}

/// A theme file offered in the Theme menu.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeEntry {
    pub name: String,
    pub path: PathBuf,
    /// The file has a `[BG Theme]` section (background image).
    pub background: bool,
}

fn themes_in(dir: &Path, out: &mut Vec<ThemeEntry>) {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ini")))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    for path in files {
        let Ok(ini) = Ini::load(&path) else { continue };
        let (bg, color) = (ini.has_section("BG Theme"), ini.has_section("Color Theme"));
        if !bg && !color {
            continue;
        }
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if out.iter().any(|e| e.name == name) {
            continue;
        }
        out.push(ThemeEntry { name, path, background: bg });
    }
}

/// Every theme that can be chosen: the shipped colour themes, the user's
/// own (`<config>/theme`) and the shipped background samples.
pub fn list_themes() -> Vec<ThemeEntry> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Vec<ThemeEntry>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap();
    if let Some((at, list)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(3) {
            return list.clone();
        }
    }
    let mut out = Vec::new();
    let data = crate::settings::data_dir().join("theme");
    themes_in(&crate::settings::config_dir().join("theme"), &mut out);
    themes_in(&data.join("color"), &mut out);
    themes_in(&data, &mut out);
    // colour themes first, then those with a background image
    out.sort_by_key(|e| e.background);
    out.truncate(250);
    *cache = Some((Instant::now(), out.clone()));
    out
}

/// The settings a theme changes, as `(section, key)` for `Settings::save_keys`.
pub const THEME_KEYS: [(&str, &str); 15] = [
    ("Tera Term", "VTColor"),
    ("Tera Term", "VTBoldColor"),
    ("Tera Term", "VTBlinkColor"),
    ("Tera Term", "VTReverseColor"),
    ("Tera Term", "URLColor"),
    ("Tera Term", "VTUnderlineColor"),
    ("Tera Term", "ANSIColor"),
    ("Tera Term", "EnableBoldAttrColor"),
    ("Tera Term", "EnableBlinkAttrColor"),
    ("Tera Term", "EnableReverseAttrColor"),
    ("Tera Term", "EnableURLColor"),
    ("Tera Term", "UnderlineAttrColor"),
    ("Tera Term", "ThemeName"),
    ("BG", "BGEnable"),
    ("BG", "BGThemeFile"),
];

/// The desktop wallpaper, where the desktop tells us.
fn wallpaper_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("osascript")
            .args(["-e", "tell application \"System Events\" to get picture of current desktop"])
            .output()
            .ok()?;
        let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        return p.is_file().then_some(p);
    }
    #[cfg(not(target_os = "macos"))]
    {
        for key in ["picture-uri-dark", "picture-uri"] {
            let Ok(out) = std::process::Command::new("gsettings")
                .args(["get", "org.gnome.desktop.background", key])
                .output()
            else {
                continue;
            };
            let s = String::from_utf8_lossy(&out.stdout);
            let s = s.trim().trim_matches('\'');
            let p = PathBuf::from(s.strip_prefix("file://").unwrap_or(s));
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }
}

fn load_image(path: &Path) -> Option<egui::ColorImage> {
    let img = image::open(path).ok()?;
    // keep huge photos from eating video memory
    let img = if img.width().max(img.height()) > 4096 { img.thumbnail(4096, 4096) } else { img };
    let rgba = img.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

/// What the terminal view paints behind the text.
#[derive(Default)]
pub struct Background {
    pub theme: Option<BgTheme>,
    pub theme_path: Option<PathBuf>,
    tex: Option<TextureHandle>,
    wall: Option<TextureHandle>,
    loaded: Option<BgTheme>,
    /// `BGEnable` and `BGThemeFile` this was loaded for.
    key: (i64, String),
}

impl Background {
    /// Follow the "BG" section: 0 = off, 1 = that theme, 2 = a random one.
    pub fn from_settings(ts: &mut Settings) -> Self {
        let mut bg = Self::default();
        let mode = ts.int_in("BG", "BGEnable");
        bg.key = Self::settings_key(ts);
        if mode == 0 {
            return bg;
        }
        let spec = ts.get("BG", "BGThemeFile").to_owned();
        let spec = if spec.is_empty() { "theme/*.ini".to_owned() } else { spec };
        let path = [ts.path.parent().map(Path::to_path_buf), Some(crate::settings::data_dir())]
            .into_iter()
            .flatten()
            .find_map(|base| pick_file(&base, &spec));
        if let Some(path) = path {
            bg.load_theme(ts, &path);
        }
        bg
    }

    fn settings_key(ts: &Settings) -> (i64, String) {
        (ts.int_in("BG", "BGEnable"), ts.get("BG", "BGThemeFile").to_owned())
    }

    /// Reload when the BG settings were edited.
    pub fn sync(&mut self, ts: &mut Settings) -> bool {
        if self.key == Self::settings_key(ts) {
            return false;
        }
        *self = Self::from_settings(ts);
        true
    }

    pub fn load_theme(&mut self, ts: &mut Settings, path: &Path) -> bool {
        let Some(theme) = BgTheme::load(path) else {
            return apply_color_theme(ts, path);
        };
        apply_bg_colors(ts, path);
        apply_color_theme(ts, path);
        self.theme = Some(theme);
        self.theme_path = Some(path.to_owned());
        true
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn active(&self) -> bool {
        self.theme.as_ref().is_some_and(|t| t.enable)
    }

    pub fn reverse_alpha(&self) -> u8 {
        self.theme.as_ref().filter(|t| t.enable).map_or(255, |t| t.reverse_text_alpha)
    }

    fn ensure_loaded(&mut self, ctx: &egui::Context) {
        if self.loaded == self.theme {
            return;
        }
        self.loaded = self.theme.clone();
        self.tex = None;
        self.wall = None;
        let Some(t) = &self.theme else { return };
        let opts = |tile: bool| egui::TextureOptions {
            wrap_mode: if tile { egui::TextureWrapMode::Repeat } else { egui::TextureWrapMode::ClampToEdge },
            ..egui::TextureOptions::LINEAR
        };
        if !t.file.is_empty() {
            if let Some(img) = load_image(Path::new(&t.file)) {
                self.tex = Some(ctx.load_texture("bg-picture", img, opts(t.pattern == Pattern::Tile)));
            }
        }
        if t.wallpaper {
            if let Some(img) = wallpaper_path().and_then(|p| load_image(&p)) {
                self.wall = Some(ctx.load_texture("bg-wallpaper", img, opts(false)));
            }
        }
    }

    /// Paint the background. `screen` is the monitor size for the wallpaper.
    pub fn paint(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect, opacity: f32) {
        self.ensure_loaded(ctx);
        let Some(t) = &self.theme else { return };
        let a = |v: u8| (v as f32 * opacity).round() as u8;
        let col = |c: Rgb, alpha: u8| Color32::from_rgba_unmultiplied(c.0, c.1, c.2, a(alpha));
        painter.rect_filled(rect, 0.0, col(t.base, 255));
        if let Some(tex) = &self.tex {
            let tint = Color32::from_rgba_unmultiplied(255, 255, 255, a(t.alpha));
            let (dst, uv) = place(t.pattern, rect, tex.size_vec2());
            painter.with_clip_rect(rect.intersect(painter.clip_rect())).image(tex.id(), dst, uv, tint);
        }
        if let Some(tex) = &self.wall {
            let tint = Color32::from_rgba_unmultiplied(255, 255, 255, a(t.wallpaper_alpha));
            let (dst, uv) = place(Pattern::AutoFit, rect, tex.size_vec2());
            painter.with_clip_rect(rect.intersect(painter.clip_rect())).image(tex.id(), dst, uv, tint);
        }
        if t.fade_alpha > 0 {
            painter.rect_filled(rect, 0.0, col(t.fade, t.fade_alpha));
        }
    }
}

/// Destination rectangle and texture coordinates for a pattern.
fn place(pattern: Pattern, rect: Rect, img: Vec2) -> (Rect, Rect) {
    let full = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    let scaled = |s: f32| Rect::from_center_size(rect.center(), img * s);
    match pattern {
        Pattern::Stretch => (rect, full),
        Pattern::Tile => (
            rect,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(rect.width() / img.x, rect.height() / img.y)),
        ),
        Pattern::Center => (scaled(1.0), full),
        Pattern::FitWidth => (scaled(rect.width() / img.x), full),
        Pattern::FitHeight => (scaled(rect.height() / img.y), full),
        // cover the whole area, cropping what sticks out
        Pattern::AutoFit => (scaled((rect.width() / img.x).max(rect.height() / img.y)), full),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard() {
        assert!(wild("*.jpg", "23.jpg"));
        assert!(wild("a?c*", "abcdef"));
        assert!(!wild("*.bmp", "23.jpg"));
        assert!(wild("*", ""));
    }

    #[test]
    fn shipped_themes_load() {
        let dir = crate::settings::data_dir().join("theme");
        let t = BgTheme::load(&dir.join("Scale.INI")).expect("Scale.INI");
        assert!(t.enable);
        assert_eq!(t.pattern, Pattern::AutoFit);
        assert_eq!(t.alpha, 128);
        assert_eq!(t.fade_alpha, 255 - 176);
        assert!(t.file.ends_with(".jpg"), "{}", t.file);
        let mut ts = Settings::load(Some(Path::new("/nonexistent/TERATERM.INI")));
        assert!(apply_color_theme(&mut ts, &dir.join("color/Dracula.ini")));
        assert_eq!(ts.color_pair("VTColor"), (Rgb(255, 255, 255), Rgb(33, 34, 44)));
        // the terminal reads the reverse colours under their INI name
        assert_eq!(ts.color_pair("VTReverseColor"), (Rgb(33, 34, 44), Rgb(255, 255, 255)));
        assert!(ts.ini.get("Tera Term", "ReverseColor").is_none());
        let a = ts.ansi_colors();
        assert_eq!(a[9], Rgb(255, 85, 85)); // dark red on the wire = INI slot 9
        assert_eq!(a[1], Rgb(255, 110, 110));
    }

    #[test]
    fn color_theme_round_trip() {
        let dir = crate::xfer::testing::temp_dir("theme");
        let mut ts = Settings::load(Some(Path::new("/nonexistent/TERATERM.INI")));
        ts.set_color_pair("VTColor", Rgb(1, 2, 3), Rgb(4, 5, 6));
        let before = ts.ansi_colors();
        let f = dir.join("x.ini");
        save_color_theme(&ts, &f, "x").unwrap();
        let mut ts2 = Settings::load(Some(Path::new("/nonexistent/TERATERM.INI")));
        assert!(apply_color_theme(&mut ts2, &f));
        assert_eq!(ts2.color_pair("VTColor"), (Rgb(1, 2, 3), Rgb(4, 5, 6)));
        assert_eq!(ts2.ansi_colors(), before);
    }
}
