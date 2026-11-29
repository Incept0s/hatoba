//! The theme editor (themedlg.cpp): background image, its blending and the
//! colour theme, with load / save of theme files and a live preview.

use super::Dialog;
use crate::bgtheme::{self, BgTheme, Pattern};
use crate::gui::widgets as w;
use crate::gui::{App, PickKind};
use crate::i18n::t;
use crate::settings::{Rgb, Settings};
use eframe::egui::{self, Ui, Vec2};
use std::path::PathBuf;

/// Bumped whenever the editor changed the colours in the running settings,
/// so that an open Additional settings dialog can take them over.
pub static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub const COLOR_KEYS: [&str; 12] = [
    "VTColor",
    "VTBoldColor",
    "VTBlinkColor",
    "VTReverseColor",
    "URLColor",
    "VTUnderlineColor",
    "ANSIColor",
    "EnableBoldAttrColor",
    "EnableBlinkAttrColor",
    "EnableReverseAttrColor",
    "EnableURLColor",
    "UnderlineAttrColor",
];

struct ThemeDlg {
    tab: usize,
    theme: BgTheme,
    /// State to return to on Cancel.
    before: (Option<BgTheme>, Option<PathBuf>, Settings),
    live: bool,
}

pub fn open(app: &mut App) {
    if super::is_open(app, "theme-editor") {
        return;
    }
    let theme = app.bg.theme.clone().unwrap_or_default();
    let before = (app.bg.theme.clone(), app.bg.theme_path.clone(), app.s.ts.clone());
    app.dialogs.push(Box::new(ThemeDlg { tab: 0, theme, before, live: true }));
}

fn with_dlg(app: &mut App, f: impl FnOnce(&mut ThemeDlg, &mut App)) {
    let mut stack = std::mem::take(&mut app.dialogs);
    for d in stack.iter_mut() {
        if let Some(x) = d.as_any().downcast_mut::<ThemeDlg>() {
            f(x, app);
            break;
        }
    }
    stack.append(&mut app.dialogs);
    app.dialogs = stack;
}

fn rgb_row(ui: &mut Ui, label: &str, c: &mut Rgb) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        w::field_label(ui, label, 150.0);
        let mut col = [c.0, c.1, c.2];
        if ui.color_edit_button_srgb(&mut col).changed() {
            *c = Rgb(col[0], col[1], col[2]);
            changed = true;
        }
        for v in [&mut c.0, &mut c.1, &mut c.2] {
            let mut x = *v as i32;
            if ui.add(egui::DragValue::new(&mut x).range(0..=255)).changed() {
                *v = x as u8;
                changed = true;
            }
        }
    });
    changed
}

fn alpha_row(ui: &mut Ui, label: &str, v: &mut u8) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        w::field_label(ui, label, 270.0);
        let mut x = *v as i32;
        if ui.add(egui::Slider::new(&mut x, 0..=255)).changed() {
            *v = x as u8;
            changed = true;
        }
    });
    changed
}

impl ThemeDlg {
    fn preview(&self, app: &mut App) {
        app.bg.theme = Some(self.theme.clone());
        app.s.apply_settings();
        REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn background(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let th = &mut self.theme;
        let mut ch = false;
        ch |= w::checkbox(ui, &p, &mut th.enable, t("DLG_THEME_BG_IMAGE", "Background image")).changed();
        ui.horizontal(|ui| {
            ch |= w::text_field(ui, &mut th.file, 430.0).changed();
            if w::small_button(ui, "...").clicked() {
                let dir = crate::settings::data_dir().join("theme");
                app.pick(
                    PickKind::Open,
                    "Background image",
                    Some(dir),
                    None,
                    &[("images", &["png", "jpg", "jpeg", "bmp", "gif"]), ("all files", &["*"])],
                    |app, path| {
                        with_dlg(app, |d, app| {
                            d.theme.file = path.to_string_lossy().into_owned();
                            d.theme.enable = true;
                            if d.live {
                                d.preview(app);
                            }
                        })
                    },
                );
            }
        });
        ui.horizontal(|ui| {
            w::field_label(ui, "Pattern", 150.0);
            let names: Vec<String> = Pattern::NAMES.iter().map(|s| s.to_string()).collect();
            let mut i = th.pattern.index();
            if w::combo(ui, "theme-pattern", &mut i, &names, 130.0) {
                th.pattern = Pattern::from_index(i);
                ch = true;
            }
        });
        ch |= rgb_row(ui, "Base colour", &mut th.base);
        w::group(ui, &p, &t("DLG_THEME_BG_ALPHA_TITLE", "Background image alpha"), |ui| {
            ch |= alpha_row(ui, "Image opacity over the base colour:", &mut th.alpha);
            let mut tone = 255 - th.fade_alpha;
            if alpha_row(ui, &t("DLG_THEME_BG_ALPHA_TEXT_BACK_ALPHA_TITLE", "Normal back alpha (Opaque right direction):"), &mut tone) {
                th.fade_alpha = 255 - tone;
                ch = true;
            }
            ch |= alpha_row(ui, &t("DLG_THEME_BG_ALPHA_REVERSE_TEXT_BACK_ALPHA_TITLE", "Reverse back alpha:"), &mut th.reverse_text_alpha);
        });
        ch |= rgb_row(ui, "Fade colour", &mut th.fade);
        ui.horizontal(|ui| {
            ch |= w::checkbox(ui, &p, &mut th.wallpaper, "Blend the desktop wallpaper").changed();
            ui.add_enabled_ui(th.wallpaper, |ui| {
                let mut x = th.wallpaper_alpha as i32;
                if ui.add(egui::Slider::new(&mut x, 0..=255)).changed() {
                    th.wallpaper_alpha = x as u8;
                    ch = true;
                }
            });
        });
        ch
    }

    fn colors(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let mut ch = false;
        for (key, label, attr) in [
            ("VTColor", "Normal", ""),
            ("VTBoldColor", "Bold", "EnableBoldAttrColor"),
            ("VTBlinkColor", "Blink", "EnableBlinkAttrColor"),
            ("VTReverseColor", "Reverse", "EnableReverseAttrColor"),
            ("URLColor", "URL", "EnableURLColor"),
            ("VTUnderlineColor", "Underline", "UnderlineAttrColor"),
        ] {
            let (mut fg, mut bg) = app.s.ts.color_pair(key);
            let mut row = false;
            ui.horizontal(|ui| {
                w::field_label(ui, label, 80.0);
                if !attr.is_empty() {
                    let mut on = app.s.ts.on(attr);
                    if w::checkbox(ui, &p, &mut on, "").changed() {
                        app.s.ts.set_on(attr, on);
                        ch = true;
                    }
                } else {
                    ui.add_space(26.0);
                }
                for c in [&mut fg, &mut bg] {
                    let mut col = [c.0, c.1, c.2];
                    if ui.color_edit_button_srgb(&mut col).changed() {
                        *c = Rgb(col[0], col[1], col[2]);
                        row = true;
                    }
                }
                ui.label(w::dim("text / background", &p));
            });
            if row {
                app.s.ts.set_color_pair(key, fg, bg);
                ch = true;
            }
        }
        ui.add_space(4.0);
        ui.label("ANSI colours");
        let mut ansi = app.s.ts.ansi_colors();
        let mut ansi_changed = false;
        for half in 0..2 {
            ui.horizontal(|ui| {
                for i in 0..8 {
                    let c = &mut ansi[half * 8 + i];
                    let mut col = [c.0, c.1, c.2];
                    if ui.color_edit_button_srgb(&mut col).changed() {
                        *c = Rgb(col[0], col[1], col[2]);
                        ansi_changed = true;
                    }
                }
            });
        }
        if ansi_changed {
            app.s.ts.set_ansi_colors(&ansi);
            ch = true;
        }
        ch
    }

    fn files(&mut self, ui: &mut Ui, app: &mut App) {
        let p = app.palette;
        let dir = crate::settings::config_dir().join("theme");
        ui.label(match &app.bg.theme_path {
            Some(f) => format!("Theme file: {}", f.display()),
            None => "No theme file loaded.".to_owned(),
        });
        ui.horizontal(|ui| {
            if w::button(ui, &t("DLG_THEME_PREVIEW_FILE_LOAD", "Load")).clicked() {
                app.pick(
                    PickKind::Open,
                    "Theme file",
                    Some(crate::settings::data_dir().join("theme")),
                    None,
                    &[("theme files (*.ini)", &["ini", "INI"])],
                    |app, path| {
                        let mut ts = app.s.ts.clone();
                        if app.bg.load_theme(&mut ts, &path) {
                            app.s.ts = ts;
                            app.s.apply_settings();
                            let loaded = app.bg.theme.clone();
                            with_dlg(app, |d, _| {
                                if let Some(t) = loaded {
                                    d.theme = t;
                                }
                            });
                        } else {
                            app.error_box(&format!("{} is not a theme file.", path.display()));
                        }
                    },
                );
            }
            if w::button(ui, &t("DLG_THEME_PREVIEW_FILE_SAVE", "Save")).clicked() {
                let _ = std::fs::create_dir_all(&dir);
                let theme = self.theme.clone();
                app.pick(
                    PickKind::Save,
                    "Save theme file",
                    Some(dir.clone()),
                    Some("mytheme.ini".into()),
                    &[("theme files (*.ini)", &["ini"])],
                    move |app, path| {
                        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        // background and colours go into one file, as the Windows editor writes it
                        let r = bgtheme::save_color_theme(&app.s.ts, &path, &name).and_then(|_| theme.save(&path));
                        match r {
                            Ok(()) => app.bg.theme_path = Some(path),
                            Err(e) => app.error_box(&format!("{}: {e}", path.display())),
                        }
                    },
                );
            }
        });
        ui.add_space(6.0);
        w::checkbox(ui, &p, &mut self.live, "Preview changes at once");
        ui.label(w::dim(
            "To use a saved theme at startup choose it in Additional settings > Theme (fixed theme file).",
            &p,
        ));
    }
}

impl Dialog for ThemeDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "theme-editor"
    }

    fn title(&self) -> String {
        "Hatoba: Theme editor".into()
    }

    fn size(&self) -> Vec2 {
        Vec2::new(560.0, 470.0)
    }

    fn cancelled(&mut self, app: &mut App) {
        app.bg.theme = self.before.0.clone();
        app.bg.theme_path = self.before.1.clone();
        app.s.ts = self.before.2.clone();
        app.needs_refit = true;
        REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let titles = vec![
            t("DLG_THEME_BG_TITLE", "Background"),
            t("DLG_THEME_COLOR_TITLE", "Text color"),
            t("DLG_THEME_PREVIEW_FILE_TITLE", "Preview/File"),
        ];
        w::tabs(ui, &p, &mut self.tab, &titles);
        ui.add_space(4.0);
        let changed = match self.tab {
            0 => self.background(ui, app),
            1 => self.colors(ui, app),
            _ => {
                self.files(ui, app);
                false
            }
        };
        if changed && self.live {
            self.preview(app);
        } else if changed {
            REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let mut keep = true;
        let mut cancel = false;
        w::button_row(ui, |ui| {
            if w::button(ui, &t("BTN_CANCEL", "Cancel")).clicked() {
                cancel = true;
            }
            if w::button(ui, "Preview").clicked() {
                self.preview(app);
            }
            if w::primary_button(ui, &p, &t("BTN_OK", "OK"), true).clicked() {
                self.preview(app);
                keep = false;
            }
        });
        if cancel {
            self.cancelled(app);
            return false;
        }
        keep
    }
}
