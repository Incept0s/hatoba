//! System fonts: discovery, the fallback chain for scripts the chosen font
//! lacks, and registration with egui.  Font files are memory mapped, not
//! read, so several Tera Term windows share them.

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontTweak};
use eframe::epaint::text::VariationCoords;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub struct Catalog {
    db: std::sync::RwLock<fontdb::Database>,
}

/// Fonts the user added for Tera Term alone (Setup > Font > Add font file).
pub fn user_font_dir() -> PathBuf {
    crate::settings::config_dir().join("fonts")
}

pub fn catalog() -> &'static Catalog {
    static C: OnceLock<Catalog> = OnceLock::new();
    C.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let home = crate::settings::home_dir();
        for extra in [
            home.join(".fonts"),
            home.join(".local/share/fonts"),
            crate::settings::data_dir().join("fonts"),
            user_font_dir(),
        ] {
            if extra.is_dir() {
                db.load_fonts_dir(extra);
            }
        }
        Catalog { db: std::sync::RwLock::new(db) }
    })
}

/// Copy a font file into the user's font folder and make it available at
/// once.  Returns the family names found in it.
pub fn add_font_file(file: &Path) -> Result<Vec<String>, String> {
    let name = file.file_name().ok_or("not a file")?;
    let dir = user_font_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dest = dir.join(name);
    if dest != file {
        std::fs::copy(file, &dest).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    let mut db = catalog().db.write().unwrap();
    let before: BTreeSet<fontdb::ID> = db.faces().map(|f| f.id).collect();
    db.load_font_file(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut names: Vec<String> = db
        .faces()
        .filter(|f| !before.contains(&f.id))
        .filter_map(|f| f.families.first().map(|x| x.0.clone()))
        .collect();
    names.dedup();
    if names.is_empty() {
        let _ = std::fs::remove_file(&dest);
        return Err(format!("{} is not a font file this program can use.", file.display()));
    }
    Ok(names)
}

#[derive(Clone, Debug)]
pub struct Face {
    pub path: PathBuf,
    pub index: u32,
    pub monospaced: bool,
}

impl Catalog {
    /// Family names, optionally only fixed pitch ones.
    pub fn families(&self, mono_only: bool) -> Vec<String> {
        let mut set = BTreeSet::new();
        let db = self.db.read().unwrap();
        for f in db.faces() {
            if mono_only && !f.monospaced {
                continue;
            }
            if let Some((name, _)) = f.families.first() {
                if !name.starts_with('.') {
                    set.insert(name.clone());
                }
            }
        }
        set.into_iter().collect()
    }

    pub fn has_family(&self, family: &str) -> bool {
        self.find(family, false).is_some()
    }

    pub fn find(&self, family: &str, bold: bool) -> Option<Face> {
        let q = fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            weight: if bold { fontdb::Weight::BOLD } else { fontdb::Weight::NORMAL },
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        let db = self.db.read().unwrap();
        let id = db.query(&q)?;
        let info = db.face(id)?;
        if bold && info.weight.0 < 600 {
            // the query returns the nearest face; a regular one is no bold
            return None;
        }
        let path = match &info.source {
            fontdb::Source::File(p) => p.clone(),
            fontdb::Source::SharedFile(p, _) => p.clone(),
            fontdb::Source::Binary(_) => return None,
        };
        Some(Face {
            path,
            index: info.index,
            monospaced: info.monospaced,
        })
    }
}

/// Map a font file for the life of the process.
fn map_file(path: &Path) -> Option<&'static [u8]> {
    static MAPPED: Mutex<Vec<(PathBuf, &'static [u8])>> = Mutex::new(Vec::new());
    let mut cache = MAPPED.lock().ok()?;
    if let Some((_, data)) = cache.iter().find(|(p, _)| p == path) {
        return Some(data);
    }
    use std::os::fd::AsRawFd;
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len() as usize;
    if len == 0 {
        return None;
    }
    // SAFETY: a private read-only mapping that is never unmapped; font
    // files are not modified in place by package managers (they replace).
    let data: &'static [u8] = unsafe {
        let p = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_PRIVATE,
            file.as_raw_fd(),
            0,
        );
        if p == libc::MAP_FAILED {
            return None;
        }
        std::slice::from_raw_parts(p as *const u8, len)
    };
    cache.push((path.to_path_buf(), data));
    Some(data)
}

fn font_data(face: &Face) -> Option<FontData> {
    let bytes = map_file(&face.path)?;
    let mut d = FontData::from_static(bytes);
    d.index = face.index;
    Some(d)
}

/// The desktop's default family for a generic name (`monospace`, `sans`).
fn fc_match(pattern: &str) -> Option<String> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{family[0]}", pattern])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!s.is_empty()).then_some(s)
}

const MONO: &[&str] = &[
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Noto Sans Mono",
    "Adwaita Mono",
    "Source Code Pro",
    "Cascadia Mono",
    "Ubuntu Mono",
    "Menlo",
    "SF Mono",
    "Monaco",
    "Courier New",
];

const UI: &[&str] = &[
    "Adwaita Sans",
    "Inter",
    "Cantarell",
    "Noto Sans",
    "Ubuntu",
    "DejaVu Sans",
    "Liberation Sans",
    "Helvetica Neue",
    "Helvetica",
    "Arial",
];

const CJK: &[&str] = &[
    "Noto Sans Mono CJK JP",
    "Noto Sans CJK JP",
    "Source Han Mono",
    "Source Han Sans",
    "Noto Sans Mono CJK SC",
    "Noto Sans CJK SC",
    "WenQuanYi Zen Hei Mono",
    "WenQuanYi Micro Hei Mono",
    "IPAGothic",
    "VL Gothic",
    "TakaoGothic",
    "Hiragino Sans",
    "PingFang SC",
    "Apple SD Gothic Neo",
    "Unifont",
];

const SCRIPTS: &[&str] = &[
    "Noto Sans Symbols 2",
    "Noto Sans Symbols2",
    "Noto Sans Symbols",
    "Noto Sans Math",
    "DejaVu Sans",
    "Noto Sans Arabic",
    "Noto Sans Hebrew",
    "Noto Sans Thai",
    "Noto Sans Devanagari",
    "Noto Sans Tamil",
    "Noto Sans Georgian",
    "Noto Sans Armenian",
    "Symbola",
    "Apple Symbols",
    "FreeMono",
];

/// What the terminal view needs to know about the installed fonts.
#[derive(Clone, Debug, PartialEq)]
pub struct TermFonts {
    /// Family actually used for the terminal.
    pub family: String,
    pub regular: FontFamily,
    pub bold: FontFamily,
    /// False when no bold face exists and bold has to be emulated.
    pub real_bold: bool,
}

/// Fonts of the Windows version that are used when they are installed.
/// (They are not free to redistribute, so none is shipped.)
const PREFERRED: &[&str] = &["Lucida Console", "Lucida Sans Typewriter"];

pub fn default_mono() -> String {
    let cat = catalog();
    if let Some(f) = PREFERRED.iter().find(|f| cat.has_family(f)) {
        return f.to_string();
    }
    if let Some(f) = fc_match("monospace") {
        if cat.has_family(&f) {
            return f;
        }
    }
    MONO.iter()
        .find(|f| cat.has_family(f))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn default_ui() -> Option<String> {
    let cat = catalog();
    if let Some(f) = fc_match("sans") {
        if cat.has_family(&f) {
            return Some(f);
        }
    }
    UI.iter().find(|f| cat.has_family(f)).map(|s| s.to_string())
}

/// Register the terminal font, the dialog font and the fallbacks.
/// `term_family` / `ui_family` may be empty to get the system defaults.
pub fn install(ctx: &egui::Context, term_family: &str, ui_family: &str) -> TermFonts {
    let cat = catalog();
    let mut defs = FontDefinitions::default();
    let builtin_mono: Vec<String> = defs.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let builtin_prop: Vec<String> = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();

    let mut add = |defs: &mut FontDefinitions, key: &str, face: &Face, tweak: Option<FontTweak>| -> bool {
        if defs.font_data.contains_key(key) {
            return true;
        }
        match font_data(face) {
            Some(mut d) => {
                if let Some(t) = tweak {
                    d.tweak = t;
                }
                defs.font_data.insert(key.to_owned(), Arc::new(d));
                true
            }
            None => false,
        }
    };

    // fallbacks shared by every family
    let mut fallbacks: Vec<String> = Vec::new();
    if let Some(name) = CJK.iter().find(|f| cat.has_family(f)) {
        if let Some(face) = cat.find(name, false) {
            if add(&mut defs, name, &face, None) {
                fallbacks.push(name.to_string());
            }
        }
    }
    for name in SCRIPTS {
        if let Some(face) = cat.find(name, false) {
            if add(&mut defs, name, &face, None) {
                fallbacks.push(name.to_string());
            }
        }
    }

    // terminal font
    let mut family = term_family.trim().to_owned();
    if family.is_empty() || !cat.has_family(&family) {
        family = default_mono();
    }
    let mut mono_chain: Vec<String> = Vec::new();
    let mut bold_chain: Vec<String> = Vec::new();
    let mut real_bold = false;
    if let Some(face) = cat.find(&family, false) {
        let key = format!("term:{family}");
        if add(&mut defs, &key, &face, None) {
            mono_chain.push(key.clone());
            // bold: a variable font's weight axis, else a separate face
            let has_wght = defs
                .font_data
                .get(&key)
                .map(|d| d.variation_axes().iter().any(|a| a.tag.to_string() == "wght"))
                .unwrap_or(false);
            let bkey = format!("term-bold:{family}");
            if has_wght {
                let tweak = FontTweak {
                    coords: VariationCoords::new([(b"wght", 700.0)]),
                    ..Default::default()
                };
                real_bold = add(&mut defs, &bkey, &face, Some(tweak));
            } else if let Some(bface) = cat.find(&family, true) {
                real_bold = add(&mut defs, &bkey, &bface, None);
            }
            if real_bold {
                bold_chain.push(bkey);
            } else {
                bold_chain.push(key);
            }
        }
    }
    if mono_chain.is_empty() {
        family = "Hack".into();
    }
    for chain in [&mut mono_chain, &mut bold_chain] {
        chain.extend(builtin_mono.iter().cloned());
        for f in &fallbacks {
            if !chain.contains(f) {
                chain.push(f.clone());
            }
        }
    }
    let bold_family = FontFamily::Name("term-bold".into());
    defs.families.insert(FontFamily::Monospace, mono_chain);
    defs.families.insert(bold_family.clone(), bold_chain);

    // dialog font
    let mut prop_chain: Vec<String> = Vec::new();
    let ui_name = if !ui_family.trim().is_empty() && cat.has_family(ui_family.trim()) {
        Some(ui_family.trim().to_owned())
    } else {
        default_ui()
    };
    if let Some(name) = ui_name {
        if let Some(face) = cat.find(&name, false) {
            let key = format!("ui:{name}");
            if add(&mut defs, &key, &face, None) {
                prop_chain.push(key);
            }
        }
    }
    prop_chain.extend(builtin_prop);
    for f in &fallbacks {
        if !prop_chain.contains(f) {
            prop_chain.push(f.clone());
        }
    }
    defs.families.insert(FontFamily::Proportional, prop_chain);

    ctx.set_fonts(defs);
    TermFonts {
        family,
        regular: FontFamily::Monospace,
        bold: bold_family,
        real_bold,
    }
}
