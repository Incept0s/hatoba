//! Help: the HTML manual, opened in the desktop's browser.

use crate::gui::App;
use std::path::PathBuf;

const ONLINE: &str = "https://teratermproject.github.io/manual/5";

fn lang(app: &App) -> &'static str {
    let f = app.s.ts.str("UILanguageFile").to_ascii_lowercase();
    let loc = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).unwrap_or_default();
    if f.contains("ja_jp") || f.contains("japanese") || (f.is_empty() && loc.starts_with("ja")) {
        "ja"
    } else {
        "en"
    }
}

/// Where the manual is installed, if it is.
pub fn local_dir(lang: &str) -> Option<PathBuf> {
    let candidates = [
        crate::settings::data_dir().join("help").join(lang),
        // running from the source tree
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("upstream/doc").join(lang).join("html"),
    ];
    candidates.into_iter().find(|d| d.join("index.html").is_file())
}

pub fn open(app: &mut App, page: &str) {
    let lang = lang(app);
    let target = match local_dir(lang).or_else(|| local_dir("en")) {
        Some(dir) => {
            let f = dir.join(page);
            let f = if f.is_file() { f } else { dir.join("index.html") };
            format!("file://{}", f.display())
        }
        None => format!("{ONLINE}/{lang}/{page}"),
    };
    if let Err(e) = crate::util::open_external(&target) {
        app.error_box(&format!("Cannot open the manual ({target}): {e}"));
    }
}
