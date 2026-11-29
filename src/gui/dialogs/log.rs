//! File > Log..., Comment to Log... and the logging status window
//! (logdlg.cpp, filesys_log.cpp).

use super::{ok_cancel, Dialog, InputDlg};
use crate::filelog::{LogCode, LogOptions, TimestampType};
use crate::gui::widgets as w;
use crate::gui::{App, PickKind};
use crate::i18n::{t, tl};
use crate::util;
use eframe::egui::{self, Ui, Vec2};
use std::path::PathBuf;

struct LogDlg {
    path: String,
    o: LogOptions,
    hide: bool,
    include_screen: bool,
    code: usize,
    focus: bool,
}

pub fn open(app: &mut App) {
    let ts = &app.s.ts;
    let (host, port) = app.s.host_and_port();
    let path = crate::filelog::default_path(ts, &host, &port);
    let o = LogOptions::from_settings(ts);
    app.dialogs.push(Box::new(LogDlg {
        path: path.to_string_lossy().into_owned(),
        hide: ts.on("LogHideDialog"),
        include_screen: ts.on("LogIncludeScreenBuffer"),
        code: 0,
        o,
        focus: true,
    }));
}

impl LogDlg {
    fn exists(&self) -> bool {
        std::path::Path::new(&self.path).is_file()
    }
}

impl Dialog for LogDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "log"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("DLG_FOPT_TITLE", "Log"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 400.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        // a file dropped on the dialog becomes the log file
        if let Some(f) = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.path = f.to_string_lossy().into_owned();
        }
        ui.label(tl("DLG_FOPT_FILENAME_TITLE", "&Filename (drop file in this dialog)"));
        ui.horizontal(|ui| {
            let r = w::text_field(ui, &mut self.path, 440.0);
            if self.focus {
                self.focus = false;
                r.request_focus();
            }
            if w::small_button(ui, "...").clicked() {
                let cur = PathBuf::from(&self.path);
                app.pick(
                    PickKind::Save,
                    &t("FILEDLG_LOG_TITLE", "specifying log file"),
                    cur.parent().map(|p| p.to_path_buf()),
                    cur.file_name().map(|n| n.to_string_lossy().into_owned()),
                    &[("log file (*.log)", &["log"]), ("all files", &["*"])],
                    |app, path| {
                        for d in app.dialogs.iter_mut() {
                            if let Some(x) = d.as_any().downcast_mut::<LogDlg>() {
                                x.path = path.to_string_lossy().into_owned();
                            }
                        }
                    },
                );
            }
        });
        let exists = self.exists();
        ui.label(w::dim(
            if exists {
                if self.o.append { "The file exists; new data is appended." } else { "The file exists and will be overwritten." }
            } else {
                "A new file is created."
            },
            &p,
        ));
        ui.add_space(4.0);
        ui.columns(2, |c| {
            w::group(&mut c[0], &p, &t("DLG_FOPT_APPEND_LABEL", "Write mode"), |ui| {
                w::radio(ui, &p, &mut self.o.append, false, tl("DLG_FOPT_NEW_OVERWRITE", "&New / Overwrite"));
                w::radio(ui, &p, &mut self.o.append, true, tl("DLG_FOPT_APPEND", "&Append"));
            });
            w::group(&mut c[1], &p, &t("DLG_FOPT_BINARY_LABEL", "Text or Binary mode"), |ui| {
                w::radio(ui, &p, &mut self.o.binary, false, tl("DLG_FOPT_TEXT", "T&ext"));
                w::radio(ui, &p, &mut self.o.binary, true, tl("DLG_FOPT_BINARY", "Bina&ry"));
            });
        });
        ui.add_enabled_ui(!self.o.binary, |ui| {
            ui.horizontal(|ui| {
                let codes: Vec<String> = ["UTF-8", "UTF-16LE", "UTF-16BE"].iter().map(|s| s.to_string()).collect();
                w::combo(ui, "log-code", &mut self.code, &codes, 110.0);
                w::checkbox(ui, &p, &mut self.o.bom, tl("DLG_FOPT_BOM", "&BOM"));
                w::checkbox(ui, &p, &mut self.o.plain_text, tl("DLG_FOPT_PLAIN", "&Plain text"));
            });
            ui.horizontal(|ui| {
                w::checkbox(ui, &p, &mut self.o.timestamp, tl("DLG_FOPT_TIMESTAMP", "&Timestamp"));
                ui.add_enabled_ui(self.o.timestamp, |ui| {
                    let labels = vec![
                        t("DLG_FOPT_TIMESTAMP_LOCAL", "Local Time"),
                        t("DLG_FOPT_TIMESTAMP_UTC", "UTC"),
                        t("DLG_FOPT_TIMESTAMP_ELAPSED_LOGGING", "Elapsed Time (Logging)"),
                        t("DLG_FOPT_TIMESTAMP_ELAPSED_CONNECTION", "Elapsed Time (Connection)"),
                    ];
                    let mut i = TimestampType::ALL.iter().position(|x| x.0 == self.o.timestamp_type).unwrap_or(0);
                    if w::combo(ui, "log-ts", &mut i, &labels, 220.0) {
                        self.o.timestamp_type = TimestampType::ALL[i].0;
                    }
                });
            });
        });
        ui.horizontal(|ui| {
            w::checkbox(ui, &p, &mut self.hide, tl("DLG_FOPT_HIDEDIALOG", "Hide &dialog"));
            w::checkbox(
                ui,
                &p,
                &mut self.include_screen,
                tl("DLG_FOPT_ALLBUFFINFIRST", "In&clude screen buffer"),
            );
        });
        let (ok, cancel) = ok_cancel(ui, &p, !self.path.trim().is_empty(), Some("menu/file-log.html"), app);
        if ok {
            self.o.code = [LogCode::Utf8, LogCode::Utf16Le, LogCode::Utf16Be][self.code.min(2)];
            let ts = &mut app.s.ts;
            ts.set_on("LogBinary", self.o.binary);
            ts.set_on("LogAppend", self.o.append);
            ts.set_on("LogTypePlainText", self.o.plain_text);
            ts.set_on("LogTimestamp", self.o.timestamp);
            ts.set("LogTimestampType", self.o.timestamp_type.ini());
            ts.set_on("LogHideDialog", self.hide);
            ts.set_on("LogIncludeScreenBuffer", self.include_screen);
            let path = crate::settings::expand_path(self.path.trim());
            if app.start_log(&path, Some(self.o.clone())) && !self.hide {
                show_status(app);
            }
            return false;
        }
        !cancel
    }
}

/// File > Comment to Log...
pub fn comment(app: &mut App) {
    if app.s.log.is_none() {
        return;
    }
    let d = InputDlg::new(
        &t("DLG_COMMENT_TITLE", "Comment to Log"),
        "",
        "",
        false,
        |app: &mut App, text: Option<String>| {
            if let (Some(text), Some(log)) = (text, app.s.log.as_mut()) {
                log.comment(&text);
            }
        },
    );
    app.dialogs.push(Box::new(d));
}

// ------------------------------------------------------------- status window

struct LogStatus;

pub fn show_status(app: &mut App) {
    if !app.tools.iter().any(|d| d.id() == "log-status") {
        app.tools.push(Box::new(LogStatus));
    }
}

impl Dialog for LogStatus {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "log-status"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("DLG_FOPT_TITLE", "Log"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(420.0, 170.0)
    }

    fn escape_closes(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let Some(log) = app.s.log.as_mut() else { return false };
        ui.horizontal(|ui| {
            w::field_label(ui, &t("DLG_FILETRANS_FILENAME", "Filename:"), 110.0);
            ui.add(egui::Label::new(log.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).truncate())
                .on_hover_text(log.path.to_string_lossy());
        });
        ui.horizontal(|ui| {
            w::field_label(ui, &t("DLG_FILETRANS_FULLPATH", "Fullpath:"), 110.0);
            ui.add(egui::Label::new(w::dim(log.path.to_string_lossy(), &p)).truncate());
        });
        ui.horizontal(|ui| {
            w::field_label(ui, &t("DLG_FILETRANS_TRNAFERED", "Bytes transferred:"), 110.0);
            ui.label(format!("{}  ({})", log.total_bytes, util::human_size(log.total_bytes)));
        });
        if let Some(e) = &log.error {
            ui.colored_label(p.danger, e);
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
        let mut keep = true;
        let mut view = false;
        w::button_row(ui, |ui| {
            if w::button(ui, &t("MENU_FILE_VIEWLOG", "View Log").replace('&', "")).clicked() {
                view = true;
            }
            let label = if log.paused { tl("DLG_FILETRANS_START", "&Start") } else { tl("DLG_FILETRANS_PAUSE", "Pau&se") };
            if w::button(ui, &label).clicked() {
                log.paused = !log.paused;
            }
            if w::button(ui, &tl("DLG_FILETRANS_CLOSE", "&Close")).clicked() {
                keep = false;
            }
        });
        if view {
            log.flush();
            let (editor, arg, path) = (
                app.s.ts.str("ViewlogEditor").to_owned(),
                app.s.ts.str("ViewlogEditorArg").to_owned(),
                log.path.to_string_lossy().into_owned(),
            );
            let _ = util::run_configured(&editor, &arg, &path);
        }
        if !keep {
            // closing the status window stops logging, as on Windows
            if let Some(mut l) = app.s.log.take() {
                l.flush();
            }
            app.s.apply_settings();
        }
        keep
    }

    fn cancelled(&mut self, _app: &mut App) {
        // the window's own close button only hides it
    }
}
