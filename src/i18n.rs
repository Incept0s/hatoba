//! User interface language files (`lang/*.lng`): the same files and keys
//! as the Windows version, with the built-in English text as fallback.

use crate::ini::Ini;
use crate::settings::Settings;
use std::path::PathBuf;
use std::sync::RwLock;

static LANG: RwLock<Option<Ini>> = RwLock::new(None);

/// (locale prefix, file name, name shown in the General setup dialog)
pub const LANGUAGES: &[(&str, &str, &str)] = &[
    ("en", "en_US.lng", "English"),
    ("de", "de_DE.lng", "Deutsch"),
    ("es", "es_ES.lng", "Español"),
    ("fr", "fr_FR.lng", "Français"),
    ("it", "it_IT.lng", "Italiano"),
    ("ja", "ja_JP.lng", "日本語"),
    ("ko", "ko_KR.lng", "한국어"),
    ("pt", "pt_BR.lng", "Português (Brasil)"),
    ("ru", "ru_RU.lng", "Русский"),
    ("ta", "ta_IN.lng", "தமிழ்"),
    ("tr", "tr_TR.lng", "Türkçe"),
    ("zh_CN", "zh_CN.lng", "简体中文"),
    ("zh_TW", "zh_TW.lng", "繁體中文"),
];

pub fn lang_dir() -> PathBuf {
    crate::settings::data_dir().join("lang")
}

/// The language file a locale such as `de_DE.UTF-8` asks for.
pub fn file_for_locale(locale: &str) -> Option<&'static str> {
    let l = locale.split('.').next().unwrap_or("");
    LANGUAGES
        .iter()
        .find(|(p, _, _)| p.contains('_') && l.starts_with(p))
        .or_else(|| LANGUAGES.iter().find(|(p, _, _)| !p.contains('_') && l.starts_with(p)))
        .map(|x| x.1)
        .filter(|f| *f != "en_US.lng")
}

fn locate(name: &str, ts: &Settings) -> Option<PathBuf> {
    let rel = crate::settings::expand_path(name);
    let file = rel.file_name()?.to_owned();
    let candidates = [
        if rel.is_absolute() { rel.clone() } else { ts.resolve(name) },
        lang_dir().join(&file),
        crate::settings::data_dir().join(&rel),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// Load the language named by `UILanguageFile`, or the one matching the
/// locale when the setting is empty.
pub fn init(ts: &Settings) {
    let configured = ts.str("UILanguageFile").trim().to_owned();
    let path = if configured.is_empty() {
        let locale = std::env::var("LC_ALL")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|v| !v.is_empty()))
            .or_else(|| std::env::var("LANG").ok())
            .unwrap_or_default();
        file_for_locale(&locale).and_then(|f| locate(f, ts))
    } else {
        locate(&configured, ts)
    };
    let ini = path.and_then(|p| Ini::load(&p).ok());
    *LANG.write().unwrap() = ini;
}

fn unescape(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('0') => out.push('\0'),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Text of `key` in `section`, or `default`.
pub fn tx(section: &str, key: &str, default: &str) -> String {
    if let Ok(g) = LANG.read() {
        if let Some(v) = g.as_ref().and_then(|i| i.get(section, key)) {
            if !v.is_empty() {
                return brand(&unescape(v));
            }
        }
    }
    brand(default)
}

/// The language files are Tera Term's and name it in titles and messages;
/// this program shows its own name there instead.
pub fn brand(s: &str) -> String {
    s.replace("TeraTerm Menu", "Hatoba Menu").replace("Tera Term", "Hatoba")
}

/// Text from the `[Tera Term]` section.
pub fn t(key: &str, default: &str) -> String {
    tx("Tera Term", key, default)
}

/// A control label: the `&` mnemonic marker and the `\tShortcut` part removed.
pub fn label(s: &str) -> String {
    let s = s.split('\t').next().unwrap_or(s);
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '&' {
            if it.peek() == Some(&'&') {
                it.next();
                out.push('&');
            }
            continue;
        }
        out.push(c);
    }
    // "(&Q)" style mnemonics of East Asian translations
    let keep_dots = out.ends_with("...");
    let body = out.trim_end_matches("...").trim_end();
    if let Some(i) = body.rfind('(') {
        let tail = &body[i..];
        if tail.len() == 3 && tail.ends_with(')') && tail.as_bytes()[1].is_ascii_alphanumeric() {
            let mut t = body[..i].trim_end().to_owned();
            if keep_dots {
                t.push_str("...");
            }
            return t;
        }
    }
    out
}

/// The mnemonic letter of a menu text (the character after `&`).
pub fn mnemonic(s: &str) -> Option<char> {
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '&' {
            match it.next() {
                Some('&') => {}
                Some(m) => return Some(m.to_ascii_lowercase()),
                None => {}
            }
        }
    }
    None
}

/// The accelerator shown at the right of a menu item (`\tAlt+N`).
pub fn accel(s: &str) -> Option<String> {
    s.split_once('\t').map(|x| x.1.to_owned())
}

/// Label of a translated key.
pub fn tl(key: &str, default: &str) -> String {
    label(&t(key, default))
}

/// Replace the first `%s` / `%d` style placeholder.
pub fn fmt1(template: &str, arg: &str) -> String {
    for pat in ["%s", "%d", "%u", "%ls", "%hs"] {
        if let Some(i) = template.find(pat) {
            let mut s = template.to_owned();
            s.replace_range(i..i + pat.len(), arg);
            return s;
        }
    }
    template.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label("&New connection...\tAlt+N"), "New connection...");
        assert_eq!(label("Paste<C&R>\tAlt+R"), "Paste<CR>");
        assert_eq!(label("Stop Logging (&Q)"), "Stop Logging");
        assert_eq!(label("Receive file (&Z)..."), "Receive file...");
        assert_eq!(label("R&&D"), "R&D");
        assert_eq!(mnemonic("C&ontrol"), Some('o'));
        assert_eq!(accel("&Copy\tAlt+C").as_deref(), Some("Alt+C"));
        assert_eq!(fmt1("Cannot open %s.", "x"), "Cannot open x.");
    }

    #[test]
    fn locale_mapping() {
        assert_eq!(file_for_locale("ja_JP.UTF-8"), Some("ja_JP.lng"));
        assert_eq!(file_for_locale("zh_TW.UTF-8"), Some("zh_TW.lng"));
        assert_eq!(file_for_locale("zh_CN"), Some("zh_CN.lng"));
        assert_eq!(file_for_locale("de_AT.UTF-8"), Some("de_DE.lng"));
        assert_eq!(file_for_locale("en_GB.UTF-8"), None);
        assert_eq!(file_for_locale("C"), None);
    }

    #[test]
    fn escapes() {
        assert_eq!(unescape("a\\nb\\tc\\\\"), "a\nb\tc\\");
    }
}
