//! Control > Broadcast command and Window > Window... (broadcast.cpp,
//! winlist of ttdlg).

use super::Dialog;
use crate::gui::widgets as w;
use crate::gui::App;
use crate::i18n::{t, tl};
use crate::ipc;
use eframe::egui::{self, Ui, Vec2};

struct BroadcastDlg {
    text: String,
    history: Vec<String>,
    enter: bool,
    this_only: bool,
    realtime: bool,
    submit_key: usize,
    selected: Vec<u32>,
    newline: usize,
    focus: bool,
}

const HIST_SECTION: &str = "BroadcastCommands";

pub fn open(app: &mut App) {
    if super::is_open(app, "broadcast") {
        return;
    }
    let ts = &app.s.ts;
    let history = if ts.on("BroadcastCommandHistory") { ts.ini.list(HIST_SECTION, "Command") } else { Vec::new() };
    let submit_key = match ts.str("BroadcastSubmitKey").to_ascii_lowercase().as_str() {
        "enter" => 1,
        "ctrl+m" => 2,
        _ => 0,
    };
    app.tools.push(Box::new(BroadcastDlg {
        text: String::new(),
        history,
        enter: true,
        this_only: false,
        realtime: false,
        submit_key,
        selected: ipc::windows().iter().map(|w| w.pid).collect(),
        newline: 0,
        focus: true,
    }));
}

impl BroadcastDlg {
    fn send(&mut self, app: &mut App, text: &str) {
        if text.is_empty() {
            return;
        }
        app.s.send_text(text);
        if !self.this_only {
            ipc::broadcast(&self.selected, text);
        }
    }

    fn submit(&mut self, app: &mut App) {
        let mut text = self.text.clone();
        if self.enter {
            text.push_str(["\r", "\r\n", "\n"][self.newline.min(2)]);
        }
        self.send(app, &text);
        if !self.text.is_empty() {
            self.history.retain(|h| h != &self.text);
            self.history.insert(0, self.text.clone());
            let max = app.s.ts.int_or("MaxBroadcatHistory", 99).clamp(1, 999) as usize;
            self.history.truncate(max);
            if app.s.ts.on("BroadcastCommandHistory") {
                app.s.ts.ini.set_list(HIST_SECTION, "Command", &self.history);
                let _ = app.s.ts.save();
            }
        }
        self.text.clear();
        self.focus = true;
    }
}

impl Dialog for BroadcastDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "broadcast"
    }

    fn title(&self) -> String {
        t("DLG_BROADCAST_TITLE", "Hatoba: Broadcast command")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 430.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let before = self.text.clone();
        let r = w::combo_edit(ui, "bc-hist", &mut self.text, &self.history, 490.0);
        if self.focus {
            self.focus = false;
            r.request_focus();
        }
        if self.realtime {
            // every key goes out as it is typed
            if self.text != before {
                if self.text.starts_with(&before) {
                    let add = self.text[before.len()..].to_owned();
                    self.send(app, &add);
                } else if before.starts_with(&self.text) {
                    let n = before[self.text.len()..].chars().count();
                    self.send(app, &"\x08".repeat(n));
                }
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.send(app, "\r");
                self.text.clear();
                self.focus = true;
            }
        } else if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let ctrl = ui.input(|i| i.modifiers.ctrl);
            if self.submit_key == 1 || (self.submit_key == 2 && ctrl) {
                self.submit(app);
            } else {
                self.focus = true;
            }
        }
        ui.horizontal(|ui| {
            w::checkbox(ui, &p, &mut self.realtime, t("DLG_BROADCAST_REALTIME", "Realtime mode"));
            ui.add_enabled_ui(!self.realtime, |ui| {
                w::checkbox(ui, &p, &mut self.enter, t("DLG_BROADCAST_ENTER", "Enter key"));
                let nl: Vec<String> = ["CR", "CRLF", "LF"].iter().map(|s| s.to_string()).collect();
                w::combo(ui, "bc-nl", &mut self.newline, &nl, 70.0);
            });
        });
        ui.horizontal(|ui| {
            ui.label(t("DLG_BROADCAST_SUBMIT_KEY_LABEL", "Submit key"));
            let keys = vec![
                t("DLG_BROADCAST_SUBMIT_KEY_NONE", "None"),
                t("DLG_BROADCAST_SUBMIT_KEY_ENTER", "Enter"),
                t("DLG_BROADCAST_SUBMIT_KEY_CTRLM", "Ctrl+M"),
            ];
            if w::combo(ui, "bc-key", &mut self.submit_key, &keys, 100.0) {
                app.s.ts.set("BroadcastSubmitKey", ["None", "Enter", "Ctrl+M"][self.submit_key.min(2)]);
            }
        });
        w::checkbox(
            ui,
            &p,
            &mut self.this_only,
            t("DLG_BROADCAST_PARENTONLY", "Send to this process only"),
        );
        ui.add_enabled_ui(!self.this_only, |ui| {
            let wins = ipc::windows();
            self.selected.retain(|pid| wins.iter().any(|w| w.pid == *pid));
            w::list_frame(ui, &p, "bc-wins", 150.0, |ui| {
                if wins.is_empty() {
                    ui.label(w::dim("No other Hatoba windows.", &p));
                }
                for win in &wins {
                    let sel = self.selected.contains(&win.pid);
                    if w::list_item(ui, &p, sel, &format!("{}  (pid {})", win.title, win.pid)).clicked() {
                        if sel {
                            self.selected.retain(|x| *x != win.pid);
                        } else {
                            self.selected.push(win.pid);
                        }
                    }
                }
            });
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(800));
        let mut keep = true;
        w::button_row(ui, |ui| {
            if w::button(ui, &t("DLG_BROADCAST_HELP", "Help")).clicked() {
                crate::help::open(app, "menu/control-broadcast.html");
            }
            if w::button(ui, &t("DLG_BROADCAST_CLOSE", "Close")).clicked() {
                keep = false;
            }
            if w::primary_button(ui, &p, &t("DLG_BROADCAST_SUBMIT", "Submit"), !self.realtime).clicked() {
                self.submit(app);
            }
        });
        keep
    }
}

// ---------------------------------------------------------------- window list

struct WinListDlg {
    sel: usize,
}

pub fn window_list(app: &mut App) {
    app.dialogs.push(Box::new(WinListDlg { sel: 0 }));
}

impl Dialog for WinListDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "winlist"
    }

    fn title(&self) -> String {
        t("DLG_WINLIST_TITLE", "Hatoba: Window list")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(460.0, 330.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let me = std::process::id();
        let mut wins = ipc::all_windows();
        for w in wins.iter_mut().filter(|w| w.pid == me) {
            w.title = app.ctx_title();
        }
        self.sel = self.sel.min(wins.len().saturating_sub(1));
        ui.label(tl("DLG_WINLIST_LABEL", "&Window:"));
        let mut open = false;
        w::list_frame(ui, &p, "winlist", 190.0, |ui| {
            for (i, win) in wins.iter().enumerate() {
                let r = w::list_item(ui, &p, i == self.sel, &win.title);
                if r.clicked() {
                    self.sel = i;
                }
                if r.double_clicked() {
                    self.sel = i;
                    open = true;
                }
            }
        });
        ui.input(|i| {
            if i.key_pressed(egui::Key::ArrowDown) {
                self.sel = (self.sel + 1).min(wins.len().saturating_sub(1));
            }
            if i.key_pressed(egui::Key::ArrowUp) {
                self.sel = self.sel.saturating_sub(1);
            }
            if i.key_pressed(egui::Key::Enter) {
                open = true;
            }
        });
        let mut keep = true;
        let mut close = false;
        w::button_row(ui, |ui| {
            if w::button(ui, &tl("BTN_HELP", "&Help")).clicked() {
                crate::help::open(app, "menu/window-window.html");
            }
            if w::button(ui, &t("BTN_CANCEL", "Cancel")).clicked() {
                keep = false;
            }
            if w::button(ui, &tl("DLG_WINLIST_CLOSEWIN", "&Close window")).clicked() {
                close = true;
            }
            if w::primary_button(ui, &p, &tl("DLG_WINLIST_OPEN", "&Open"), !wins.is_empty()).clicked() {
                open = true;
            }
        });
        if let Some(win) = wins.get(self.sel) {
            if open {
                if win.pid != me {
                    ipc::activate(win.pid);
                }
                return false;
            }
            if close {
                if win.pid == me {
                    app.request_close();
                    return false;
                }
                ipc::close_window(win.pid);
            }
        }
        keep
    }
}
