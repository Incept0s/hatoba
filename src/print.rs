//! Printing (teraprn.cpp): File > Print, the print-screen sequences and the
//! printer controller mode.  Jobs go to CUPS through `lp`.

use crate::gui::dialogs::{self, Dialog};
use crate::gui::widgets as w;
use crate::gui::{App, PickKind};
use crate::i18n::{t, tl};
use eframe::egui::{Ui, Vec2};
use std::io::Write;
use std::process::{Command, Stdio};

/// Printers CUPS knows, the default one first.
pub fn printers() -> Vec<String> {
    let run = |args: &[&str]| -> String {
        Command::new("lpstat")
            .args(args)
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    let mut list: Vec<String> = run(&["-e"]).lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
    let default = run(&["-d"]);
    if let Some(d) = default.rsplit(':').next().map(str::trim).filter(|d| !d.is_empty() && !d.contains(' ')) {
        if let Some(i) = list.iter().position(|p| p == d) {
            let p = list.remove(i);
            list.insert(0, p);
        }
    }
    list
}

/// `PrnMargin=left,right,top,bottom` in 1/100 inch → lp options in points.
fn margin_opts(ts: &crate::settings::Settings) -> Vec<String> {
    let m = ts.ints("PrnMargin");
    let pt = |i: usize| (m.get(i).copied().unwrap_or(50).clamp(0, 500) as f32 * 0.72).round() as i32;
    vec![
        "-o".into(),
        format!("page-left={}", pt(0)),
        "-o".into(),
        format!("page-right={}", pt(1)),
        "-o".into(),
        format!("page-top={}", pt(2)),
        "-o".into(),
        format!("page-bottom={}", pt(3)),
    ]
}

fn lp(printer: &str, opts: &[String], data: &[u8]) -> Result<(), String> {
    let mut cmd = Command::new("lp");
    if !printer.is_empty() {
        cmd.arg("-d").arg(printer);
    }
    cmd.args(opts).arg("-t").arg("Hatoba");
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("lp: {e}"))?;
    child.stdin.take().unwrap().write_all(data).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

fn prepare(ts: &crate::settings::Settings, text: &str) -> Vec<u8> {
    let mut s = text.replace("\r\n", "\n");
    if ts.on("PrnConvFF") {
        s = s.replace('\x0c', "\n");
    }
    s.into_bytes()
}

/// Print text on the default printer without asking (print screen sequences).
pub fn print_text(app: &mut App, text: &str) {
    let data = prepare(&app.s.ts, text);
    let opts = margin_opts(&app.s.ts);
    if let Err(e) = lp("", &opts, &data) {
        app.msg_box(&t("MSG_TT_ERROR", "Hatoba: Error"), &format!("{}\n{e}", t("MSG_PRINT_ERROR", "Cannot print")), dialogs::MsgKind::Error);
    }
}

/// Data the host sent in printer controller mode: straight to the printer.
pub fn passthrough(app: &mut App, data: Vec<u8>) {
    if data.is_empty() {
        return;
    }
    let data = if app.s.ts.on("PrnConvFF") {
        data.iter().map(|b| if *b == 0x0c { b'\n' } else { *b }).collect()
    } else {
        data
    };
    if let Err(e) = lp("", &["-o".into(), "raw".into()], &data) {
        app.toast(&t("MSG_PRINT_ERROR", "Cannot print"), &e, true);
    }
}

struct PrintDlg {
    printers: Vec<String>,
    sel: usize,
    selection: bool,
    has_selection: bool,
    whole_buffer: bool,
    copies: String,
    landscape: bool,
}

pub fn print_dialog(app: &mut App) {
    let has = app.view.has_selection();
    let mut printers = printers();
    printers.push("Print to file...".into());
    app.dialogs.push(Box::new(PrintDlg {
        printers,
        sel: 0,
        selection: has,
        has_selection: has,
        whole_buffer: false,
        copies: "1".into(),
        landscape: false,
    }));
}

impl PrintDlg {
    fn text(&self, app: &App) -> String {
        if self.selection {
            app.view.selected_text(&app.s.term).unwrap_or_default()
        } else if self.whole_buffer {
            let term = &app.s.term;
            let mut s = String::new();
            for i in 0..term.total_lines() {
                if let Some(l) = term.line(i) {
                    s.push_str(l.text(0, usize::MAX, true).trim_end());
                    s.push('\n');
                }
            }
            s
        } else {
            app.s.term.screen_text()
        }
    }
}

impl Dialog for PrintDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "print"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", tl("MENU_FILE_PRINT", "&Print...").trim_end_matches('.'))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(430.0, 300.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        w::row(ui, "Printer", 90.0, |ui| {
            w::combo(ui, "prn", &mut self.sel, &self.printers, 290.0);
        });
        if self.printers.len() == 1 {
            ui.label(w::dim("No CUPS printer was found; the text can be saved to a file.", &p));
        }
        w::group(ui, &p, "Print range", |ui| {
            let mut mode = if self.selection { 2 } else if self.whole_buffer { 1 } else { 0 };
            w::radio(ui, &p, &mut mode, 0, "Screen");
            w::radio(ui, &p, &mut mode, 1, "Screen and scroll buffer");
            ui.add_enabled_ui(self.has_selection, |ui| {
                w::radio(ui, &p, &mut mode, 2, "Selection");
            });
            self.selection = mode == 2;
            self.whole_buffer = mode == 1;
        });
        let to_file = self.sel + 1 == self.printers.len();
        ui.add_enabled_ui(!to_file, |ui| {
            ui.horizontal(|ui| {
                ui.label("Copies");
                w::number_field(ui, &mut self.copies, 50.0);
                w::checkbox(ui, &p, &mut self.landscape, "Landscape");
            });
        });
        let (ok, cancel) = dialogs::ok_cancel(ui, &p, true, Some("menu/file-print.html"), app);
        if ok {
            let text = self.text(app);
            let data = prepare(&app.s.ts, &text);
            if to_file {
                app.pick(
                    PickKind::Save,
                    "Print to file",
                    None,
                    Some("hatoba.txt".into()),
                    &[("text", &["txt"])],
                    move |app, path| {
                        if let Err(e) = std::fs::write(&path, &data) {
                            app.error_box(&format!("{}: {e}", path.display()));
                        }
                    },
                );
                return false;
            }
            let mut opts = margin_opts(&app.s.ts);
            let n = self.copies.trim().parse::<u32>().unwrap_or(1).clamp(1, 99);
            opts.push("-n".into());
            opts.push(n.to_string());
            if self.landscape {
                opts.push("-o".into());
                opts.push("landscape".into());
            }
            // fit the terminal width on the page
            let cols = text.lines().map(|l| l.chars().count()).max().unwrap_or(80).max(80);
            if cols > 80 {
                opts.push("-o".into());
                opts.push(format!("cpi={}", (cols as f32 / 7.5).ceil()));
            }
            if let Err(e) = lp(&self.printers[self.sel], &opts, &data) {
                app.msg_box(&t("MSG_TT_ERROR", "Hatoba: Error"), &format!("{}\n{e}", t("MSG_PRINT_ERROR", "Cannot print")), dialogs::MsgKind::Error);
            }
            return false;
        }
        !cancel
    }
}
