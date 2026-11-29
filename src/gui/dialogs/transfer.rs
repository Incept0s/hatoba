//! File transfer dialogs: protocol options, progress, Send file, Receive
//! file, SCP and what to do with files dropped on the window.

use super::{ok_cancel, Dialog};
use crate::cmd::Cmd;
use crate::comm::ssh::{next_transfer_id, SshRequest};
use crate::comm::{Ctl, Target, TransferEvent};
use crate::gui::widgets as w;
use crate::gui::{App, PickKind};
use crate::i18n::{self, t, tl, tx};
use crate::xfer::kermit::KermitMode;
use crate::xfer::plain::DelayType;
use crate::xfer::start::{self, SendFileOpts};
use crate::xfer::xmodem::XOpt;
use eframe::egui::{self, RichText, Ui, Vec2};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn fmt_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

fn rate(bytes: u64, d: Duration) -> String {
    let secs = d.as_secs_f64();
    if secs < 0.5 || bytes == 0 {
        return String::new();
    }
    format!("({}/s)", crate::util::human_size((bytes as f64 / secs) as u64))
}

// ------------------------------------------------------------------ progress

struct ProgressDlg {
    paused: bool,
}

pub fn show_progress(app: &mut App) {
    if !super::is_open(app, "xfer") {
        app.tools.push(Box::new(ProgressDlg { paused: false }));
    }
}

impl Dialog for ProgressDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "xfer"
    }

    fn title(&self) -> String {
        "Hatoba: File transfer".into()
    }

    fn size(&self) -> Vec2 {
        Vec2::new(420.0, 236.0)
    }

    fn escape_closes(&self) -> bool {
        false
    }

    fn cancelled(&mut self, app: &mut App) {
        app.s.cancel_transfer();
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let Some(x) = &app.s.xfer else { return false };
        let pr = x.progress();
        let elapsed = x.started.elapsed();
        ui.ctx().request_repaint_after(Duration::from_millis(120));
        let title = match (pr.protocol, pr.sending) {
            ("XMODEM", true) => t("FILEDLG_TRANS_TITLE_XSEND", "XMODEM Send"),
            ("XMODEM", false) => t("FILEDLG_TRANS_TITLE_XRCV", "XMODEM Receive"),
            ("YMODEM", true) => t("FILEDLG_TRANS_TITLE_YSEND", "YMODEM Send"),
            ("YMODEM", false) => t("FILEDLG_TRANS_TITLE_YRCV", "YMODEM Receive"),
            ("ZMODEM", true) => t("FILEDLG_TRANS_TITLE_ZSEND", "ZMODEM Send"),
            ("ZMODEM", false) => t("FILEDLG_TRANS_TITLE_ZRCV", "ZMODEM Receive"),
            ("B-Plus", true) => t("FILEDLG_TRANS_TITLE_BPSEND", "B-Plus Send"),
            ("B-Plus", false) => t("FILEDLG_TRANS_TITLE_BPRCV", "B-Plus Receive"),
            ("Quick-VAN", true) => t("FILEDLG_TRANS_TITLE_QVSEND", "Quick-VAN Send"),
            ("Quick-VAN", false) => t("FILEDLG_TRANS_TITLE_QVRCV", "Quick-VAN Receive"),
            ("Send file", _) => t("FILEDLG_TRANS_TITLE_SENDFILE", "Sending file"),
            ("Receive file", _) => t("FILEDLG_TRANS_TITLE_RAWRCV", "Receiving file"),
            _ => pr.mode.clone(),
        };
        ui.label(RichText::new(title).size(14.5).color(p.text));
        egui::Grid::new("xfer-grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
            ui.label(w::dim(t("DLG_PROT_FILENAME", "Filename:"), &p));
            ui.add(egui::Label::new(&pr.file_name).truncate());
            ui.end_row();
            if !pr.mode.is_empty() {
                ui.label(w::dim(t("DLG_PROT_PROTO", "Protocol:"), &p));
                ui.label(&pr.mode);
                ui.end_row();
            }
            if pr.packet > 0 {
                ui.label(w::dim(t("DLG_PROT_PACKET", "Packet#:"), &p));
                ui.label(pr.packet.to_string());
                ui.end_row();
            }
            ui.label(w::dim(t("DLG_PROT_TRANS", "Bytes transferred:"), &p));
            let bytes = if pr.total > 0 {
                format!("{} / {}", pr.bytes, pr.total)
            } else {
                pr.bytes.to_string()
            };
            ui.label(bytes);
            ui.end_row();
            ui.label(w::dim(t("DLG_PROT_ELAPSED", "Elapsed time:"), &p));
            ui.label(format!("{} {}", fmt_elapsed(elapsed), rate(pr.bytes, elapsed)));
            ui.end_row();
        });
        ui.add_space(2.0);
        let frac = (pr.total > 0).then(|| (pr.bytes as f32 / pr.total as f32).clamp(0.0, 1.0));
        w::progress(ui, &p, frac, ui.available_width());
        let mut cancel = false;
        let can_pause = pr.protocol == "Send file";
        let is_recv = pr.protocol == "Receive file";
        w::button_row(ui, |ui| {
            let label = if is_recv { t("BTN_CLOSE", "Close") } else { t("BTN_CANCEL", "Cancel") };
            if w::button(ui, &label).clicked() {
                cancel = true;
            }
            if can_pause {
                let label = if self.paused {
                    tl("DLG_FILETRANS_START", "&Start")
                } else {
                    tl("DLG_FILETRANS_PAUSE", "Pau&se")
                };
                if w::button(ui, &label).clicked() {
                    self.paused = !self.paused;
                    if let Some(x) = &mut app.s.xfer {
                        x.set_paused(self.paused);
                    }
                }
            }
        });
        if cancel {
            app.s.cancel_transfer();
        }
        true
    }
}

// ------------------------------------------------------------ protocol menu

fn pick_files(app: &mut App, title: &str, done: impl FnOnce(&mut App, Vec<PathBuf>) + 'static) {
    let dir = app.s.ts.file_dir();
    app.pick_many(PickKind::OpenMany, title, Some(dir), None, &[], done);
}

struct XmodemDlg {
    send: bool,
    path: String,
    opt: XOpt,
    binary: bool,
}

/// File > Transfer > ...
pub fn protocol(app: &mut App, cmd: Cmd) {
    if !app.s.is_connected() || app.s.xfer.is_some() {
        return;
    }
    match cmd {
        Cmd::KermitRcv => start::kermit(app, KermitMode::Receive, false),
        Cmd::KermitGet => {
            let d = super::InputDlg::new(
                &t("DLG_GETFN_TITLE", "Hatoba: Kermit Get"),
                &tl("DLG_GETFN_FILENAME", "&Filename:"),
                "",
                false,
                |app, v| {
                    if let Some(name) = v.filter(|n| !n.trim().is_empty()) {
                        start::kermit(app, KermitMode::Get(name.trim().to_owned()), false);
                    }
                },
            );
            app.dialogs.push(Box::new(d));
        }
        Cmd::KermitSend => pick_files(app, &t("FILEDLG_TRANS_TITLE_KMTSEND", "Kermit Send"), |app, f| {
            start::kermit(app, KermitMode::Send(f), false)
        }),
        Cmd::KermitFinish => start::kermit(app, KermitMode::Finish, false),
        Cmd::XRcv | Cmd::XSend => {
            let opt = XOpt::from_ini(app.s.ts.str("XmodemOpt"));
            app.dialogs.push(Box::new(XmodemDlg {
                send: cmd == Cmd::XSend,
                path: String::new(),
                opt,
                binary: app.s.ts.on("XmodemBin"),
            }));
        }
        Cmd::YRcv => start::ymodem_recv(app, false),
        Cmd::YSend => pick_files(app, &t("FILEDLG_TRANS_TITLE_YSEND", "YMODEM Send"), |app, f| {
            start::ymodem_send(app, f, false)
        }),
        Cmd::ZRcv => start::zmodem_recv(app, false, false),
        Cmd::ZSend => pick_files(app, &t("FILEDLG_TRANS_TITLE_ZSEND", "ZMODEM Send"), |app, f| {
            let bin = app.s.ts.on("XmodemBin");
            start::zmodem_send(app, f, bin, false, false)
        }),
        Cmd::BpRcv => start::bplus(app, crate::xfer::bplus::BpMode::Receive, None, false),
        Cmd::BpSend => {
            let dir = app.s.ts.file_dir();
            app.pick(
                PickKind::Open,
                &t("FILEDLG_TRANS_TITLE_BPSEND", "B-Plus Send"),
                Some(dir),
                None,
                &[],
                |app, f| start::bplus(app, crate::xfer::bplus::BpMode::Send, Some(f), false),
            );
        }
        Cmd::QvRcv => start::quickvan_recv(app, false),
        Cmd::QvSend => pick_files(app, &t("FILEDLG_TRANS_TITLE_QVSEND", "Quick-VAN Send"), |app, f| {
            start::quickvan_send(app, f, false)
        }),
        _ => {}
    }
}

impl Dialog for XmodemDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "xmodem"
    }

    fn title(&self) -> String {
        if self.send {
            format!("Hatoba: {}", t("FILEDLG_TRANS_TITLE_XSEND", "XMODEM Send"))
        } else {
            format!("Hatoba: {}", t("FILEDLG_TRANS_TITLE_XRCV", "XMODEM Receive"))
        }
    }

    fn size(&self) -> Vec2 {
        Vec2::new(500.0, 232.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.label(tl("DLG_FOPT_FILENAME_TITLE", "&Filename (drop file in this dialog)"));
        ui.horizontal(|ui| {
            w::text_field(ui, &mut self.path, 390.0);
            if w::small_button(ui, "...").clicked() {
                let dir = app.s.ts.file_dir();
                let kind = if self.send { PickKind::Open } else { PickKind::Save };
                app.pick(kind, "XMODEM", Some(dir), None, &[], |app, path| {
                    for d in app.dialogs.iter_mut() {
                        if let Some(x) = d.as_any().downcast_mut::<XmodemDlg>() {
                            x.path = path.to_string_lossy().into_owned();
                        }
                    }
                });
            }
        });
        if let Some(f) = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.path = f.to_string_lossy().into_owned();
        }
        w::group(ui, &p, &t("DLG_XOPT", "Option"), |ui| {
            ui.horizontal(|ui| {
                w::radio(ui, &p, &mut self.opt, XOpt::Checksum, tl("DLG_XOPT_CHECKSUM", "Check&sum"));
                w::radio(ui, &p, &mut self.opt, XOpt::Crc, tl("DLG_XOPT_CRC", "&CRC"));
                w::radio(ui, &p, &mut self.opt, XOpt::Crc1k, tl("DLG_XOPT_1K", "1&K"));
                if !self.send {
                    ui.add_space(16.0);
                    w::checkbox(ui, &p, &mut self.binary, tl("DLG_XOPT_BINARY", "Bina&ry"));
                }
            });
        });
        let (ok, cancel) = ok_cancel(ui, &p, !self.path.trim().is_empty(), Some("menu/file-transfer-xmodem.html"), app);
        if ok {
            let mut path = crate::settings::expand_path(self.path.trim());
            if path.is_relative() {
                path = app.s.ts.file_dir().join(path);
            }
            app.s.ts.set("XmodemOpt", self.opt.ini());
            if self.send {
                start::xmodem_send(app, &path, self.opt, false);
            } else {
                app.s.ts.set_on("XmodemBin", self.binary);
                start::xmodem_recv(app, &path, self.opt, self.binary, false);
            }
            return false;
        }
        !cancel
    }
}

// -------------------------------------------------------- send / receive file

struct SendFileDlg {
    path: String,
    o: SendFileOpts,
    tick: String,
    size: String,
    delay_idx: usize,
}

pub fn send_file(app: &mut App) {
    send_file_with(app, String::new());
}

fn send_file_with(app: &mut App, path: String) {
    let o = SendFileOpts::from_settings(&app.s.ts);
    if app.s.ts.on("SendfileSkipOptionDialog") && path.is_empty() {
        let dir = app.s.ts.file_dir();
        app.pick(
            PickKind::Open,
            &t("FILEDLG_TRANS_TITLE_SENDFILE", "Sending file"),
            Some(dir),
            None,
            &[],
            move |app, f| {
                let o = SendFileOpts::from_settings(&app.s.ts);
                start::send_file(app, &f, &o);
            },
        );
        return;
    }
    let delay_idx = DelayType::ALL.iter().position(|x| x.0 == o.delay).unwrap_or(0);
    app.dialogs.push(Box::new(SendFileDlg {
        path,
        tick: o.tick_ms.to_string(),
        size: o.send_size.to_string(),
        delay_idx,
        o,
    }));
}

impl Dialog for SendFileDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "sendfile"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("DLG_FILETRANS_TITLE", "Send file"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 300.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.label(tl("DLG_FOPT_FILENAME_TITLE", "&Filename (drop file in this dialog)"));
        ui.horizontal(|ui| {
            w::text_field(ui, &mut self.path, 410.0);
            if w::small_button(ui, "...").clicked() {
                let dir = app.s.ts.file_dir();
                app.pick(PickKind::Open, "Send file", Some(dir), None, &[], |app, path| {
                    for d in app.dialogs.iter_mut() {
                        if let Some(x) = d.as_any().downcast_mut::<SendFileDlg>() {
                            x.path = path.to_string_lossy().into_owned();
                        }
                    }
                });
            }
        });
        if let Some(f) = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.path = f.to_string_lossy().into_owned();
        }
        w::checkbox(ui, &p, &mut self.o.binary, tl("DLG_SENDFILE_BINARY", "&Binary"));
        w::group(ui, &p, "Delay", |ui| {
            let lw = 130.0;
            w::row(ui, "Delay type", lw, |ui| {
                let items: Vec<String> = ["no delay", "per character", "per line", "per send size"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                w::combo(ui, "delay-type", &mut self.delay_idx, &items, 160.0);
            });
            ui.add_enabled_ui(self.delay_idx != 0, |ui| {
                w::row(ui, "Delay time (ms)", lw, |ui| {
                    w::number_field(ui, &mut self.tick, 80.0);
                });
            });
            ui.add_enabled_ui(self.delay_idx == 3, |ui| {
                w::row(ui, "Send size (bytes)", lw, |ui| {
                    w::number_field(ui, &mut self.size, 80.0);
                });
            });
        });
        let (ok, cancel) = ok_cancel(ui, &p, !self.path.trim().is_empty(), Some("menu/file-sendfile.html"), app);
        if ok {
            self.o.delay = DelayType::ALL[self.delay_idx].0;
            self.o.tick_ms = self.tick.trim().parse().unwrap_or(0);
            self.o.send_size = self.size.trim().parse().unwrap_or(4096);
            let ts = &mut app.s.ts;
            ts.set_on("TransBin", self.o.binary);
            ts.set("SendfileDelayType", self.o.delay.ini());
            ts.set_int("SendfileDelayTick", self.o.tick_ms as i64);
            ts.set_int("SendfileSize", self.o.send_size as i64);
            let path = crate::settings::expand_path(self.path.trim());
            let o = self.o.clone();
            return !start::send_file(app, &path, &o);
        }
        !cancel
    }
}

struct RecvFileDlg {
    path: String,
    binary: bool,
    wait: String,
}

pub fn recv_file(app: &mut App) {
    let dir = app.s.ts.file_dir();
    let wait = app.s.ts.int("ReceivefileAutoStopWaitTime").to_string();
    app.dialogs.push(Box::new(RecvFileDlg {
        path: dir.join("receive.dat").to_string_lossy().into_owned(),
        binary: true,
        wait,
    }));
}

impl Dialog for RecvFileDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "recvfile"
    }

    fn title(&self) -> String {
        format!("Hatoba: {}", t("FILEDLG_TRANS_TITLE_RECVFILE", "Receive file"))
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 230.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.label(tl("DLG_RECVFILE_FILENAME_TITLE", "&Filename (drop file in this dialog)"));
        ui.horizontal(|ui| {
            w::text_field(ui, &mut self.path, 410.0);
            if w::small_button(ui, "...").clicked() {
                let dir = app.s.ts.file_dir();
                app.pick(PickKind::Save, "Receive file", Some(dir), None, &[], |app, path| {
                    for d in app.dialogs.iter_mut() {
                        if let Some(x) = d.as_any().downcast_mut::<RecvFileDlg>() {
                            x.path = path.to_string_lossy().into_owned();
                        }
                    }
                });
            }
        });
        w::checkbox(ui, &p, &mut self.binary, tl("DLG_RECVFILE_BINARY", "&Binary"));
        w::row(ui, &tl("DLG_RECVFILE_AUTOSTOP_LABEL", "&Auto-stop wait time(sec)"), 190.0, |ui| {
            w::number_field(ui, &mut self.wait, 60.0);
            ui.label(w::dim("0: until Close is pressed", &p));
        });
        let (ok, cancel) = ok_cancel(ui, &p, !self.path.trim().is_empty(), Some("menu/file-receivefile.html"), app);
        if ok {
            let wait: u64 = self.wait.trim().parse().unwrap_or(0);
            app.s.ts.set_int("ReceivefileAutoStopWaitTime", wait as i64);
            let path = crate::settings::expand_path(self.path.trim());
            return !start::recv_file(app, &path, self.binary, wait, false);
        }
        !cancel
    }
}

pub fn change_dir(app: &mut App) {
    let dir = app.s.ts.file_dir();
    app.pick(
        PickKind::Folder,
        &t("DLG_SELECT_DIR_TITLE", "Select new directory"),
        Some(dir),
        None,
        &[],
        |app, path| app.s.ts.set("FileDir", path.to_string_lossy()),
    );
}

// ---------------------------------------------------------------------- SCP

struct ScpDlg {
    send_from: String,
    send_to: String,
    recv_from: String,
    recv_to: String,
}

fn ssh_connected(app: &App) -> bool {
    app.s.is_connected() && matches!(app.s.target, Some(Target::Ssh { .. }))
}

pub fn scp(app: &mut App) {
    if !ssh_connected(app) {
        return;
    }
    let to = app.s.ts.str("ScpSendDir").to_owned();
    let recv_to = app.s.ts.file_dir().to_string_lossy().into_owned();
    app.dialogs.push(Box::new(ScpDlg {
        send_from: String::new(),
        send_to: to,
        recv_from: String::new(),
        recv_to,
    }));
}

pub fn scp_send(app: &mut App, local: PathBuf, remote_dir: String) -> u32 {
    let id = next_transfer_id();
    if let Some(c) = &app.s.conn {
        c.ctl(Ctl::Ssh(SshRequest::ScpSend { id, local: local.clone(), remote_dir }));
    }
    app.scp_last = None;
    show_scp_progress(app, id, local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), true);
    id
}

pub fn scp_recv(app: &mut App, remote: String, local_dir: PathBuf) -> u32 {
    let id = next_transfer_id();
    if let Some(c) = &app.s.conn {
        c.ctl(Ctl::Ssh(SshRequest::ScpRecv {
            id,
            remote: remote.clone(),
            local_dir,
        }));
    }
    app.scp_last = None;
    show_scp_progress(app, id, remote.rsplit('/').next().unwrap_or("").to_owned(), false);
    id
}

impl Dialog for ScpDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "scp"
    }

    fn title(&self) -> String {
        tx("TTSSH", "DLG_SCP_TITLE", "TTSSH: Secure Copy Protocol (SCP)")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(540.0, 360.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let s = |k: &str, d: &str| i18n::label(&tx("TTSSH", k, d));
        let mut open = true;
        let lw = 54.0;
        w::group(ui, &p, "Send", |ui| {
            w::row(ui, &s("DLG_SCP_SENDFILE_FROM", "&From:"), lw, |ui| {
                w::text_field(ui, &mut self.send_from, 370.0);
                if w::small_button(ui, "...").clicked() {
                    let dir = app.s.ts.file_dir();
                    app.pick(
                        PickKind::Open,
                        &tx("TTSSH", "DLG_SCP_SELECT_FILE_TITLE", "Choose a sending file with SCP"),
                        Some(dir),
                        None,
                        &[],
                        |app, path| {
                            for d in app.dialogs.iter_mut() {
                                if let Some(x) = d.as_any().downcast_mut::<ScpDlg>() {
                                    x.send_from = path.to_string_lossy().into_owned();
                                }
                            }
                        },
                    );
                }
            });
            w::row(ui, &s("DLG_SCP_SENDFILE_TO", "To:"), lw, |ui| {
                w::text_field(ui, &mut self.send_to, 370.0);
            });
            ui.horizontal(|ui| {
                ui.label(w::dim(
                    tx("TTSSH", "DLG_SCP_SENDFILE_DRAG", "You can drag the file to this window."),
                    &p,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if w::primary_button(ui, &p, &s("DLG_SCP_SENDFILE_SEND", "&Send"), !self.send_from.trim().is_empty())
                        .clicked()
                    {
                        app.s.ts.set("ScpSendDir", self.send_to.trim());
                        scp_send(
                            app,
                            crate::settings::expand_path(self.send_from.trim()),
                            self.send_to.trim().to_owned(),
                        );
                        open = false;
                    }
                });
            });
        });
        if let Some(f) = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.send_from = f.to_string_lossy().into_owned();
        }
        w::group(ui, &p, "Receive", |ui| {
            w::row(ui, &s("DLG_SCP_RECEIVEFILE_FROM", "Fr&om:"), lw, |ui| {
                w::text_field(ui, &mut self.recv_from, 370.0);
            });
            w::row(ui, &s("DLG_SCP_RECEIVEFILE_TO", "To:"), lw, |ui| {
                w::text_field(ui, &mut self.recv_to, 370.0);
                if w::small_button(ui, "...").clicked() {
                    let dir = crate::settings::expand_path(&self.recv_to);
                    app.pick(
                        PickKind::Folder,
                        &tx("TTSSH", "DLG_SCP_SELECT_DEST_TITLE", "Choose destination directory"),
                        Some(dir),
                        None,
                        &[],
                        |app, path| {
                            for d in app.dialogs.iter_mut() {
                                if let Some(x) = d.as_any().downcast_mut::<ScpDlg>() {
                                    x.recv_to = path.to_string_lossy().into_owned();
                                }
                            }
                        },
                    );
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if w::primary_button(
                    ui,
                    &p,
                    &s("DLG_SCP_RECEIVEFILE_RECEIVE", "&Receive"),
                    !self.recv_from.trim().is_empty(),
                )
                .clicked()
                {
                    scp_recv(
                        app,
                        self.recv_from.trim().to_owned(),
                        crate::settings::expand_path(self.recv_to.trim()),
                    );
                    open = false;
                }
            });
        });
        w::button_row(ui, |ui| {
            if w::button(ui, &s("DLG_SCP_SENDFILE_CANCEL", "&Cancel")).clicked() {
                open = false;
            }
        });
        open
    }
}

struct ScpProgress {
    id: u32,
    name: String,
    sending: bool,
    done: u64,
    total: u64,
    started: Instant,
    finished: Option<Option<String>>,
}

fn show_scp_progress(app: &mut App, id: u32, name: String, sending: bool) {
    app.tools.push(Box::new(ScpProgress {
        id,
        name,
        sending,
        done: 0,
        total: 0,
        started: Instant::now(),
        finished: None,
    }));
}

/// Progress and result of an SCP transfer arrive from the SSH layer.
pub fn scp_event(app: &mut App, ev: TransferEvent) {
    let (id, error) = match &ev {
        TransferEvent::Progress { id, .. } => (*id, None),
        TransferEvent::Finished { id, error, .. } => (*id, Some(error.clone())),
    };
    for d in app.tools.iter_mut() {
        if let Some(sp) = d.as_any().downcast_mut::<ScpProgress>() {
            if sp.id == id {
                match &ev {
                    TransferEvent::Progress { done, total, .. } => {
                        sp.done = *done;
                        sp.total = *total;
                    }
                    TransferEvent::Finished { error, .. } => sp.finished = Some(error.clone()),
                }
            }
        }
    }
    if let Some(e) = error {
        app.scp_last = Some(e.is_none());
        if let Some(msg) = e {
            app.error_box(&format!("SCP: {msg}"));
        }
    }
}

impl Dialog for ScpProgress {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "scp-progress"
    }

    fn title(&self) -> String {
        if self.sending {
            tx("TTSSH", "DLG_SCP_PROGRESS_TITLE_SENDFILE", "TTSSH: SCP sending file")
        } else {
            tx("TTSSH", "DLG_SCP_PROGRESS_TITLE_RECEIVEFILE", "TTSSH: SCP receiving file")
        }
    }

    fn size(&self) -> Vec2 {
        Vec2::new(400.0, 180.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        if self.finished.is_some() {
            return false;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(150));
        let elapsed = self.started.elapsed();
        egui::Grid::new("scp-grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
            ui.label(w::dim(tx("TTSSH", "DLG_SCP_PROGRESS_FILENAME_LABEL", "Filename:"), &p));
            ui.add(egui::Label::new(&self.name).truncate());
            ui.end_row();
            ui.label(w::dim(tx("TTSSH", "DLG_SCP_PROGRESS_BYTES_LABEL", "Bytes transfered:"), &p));
            ui.label(format!("{} / {}", self.done, self.total));
            ui.end_row();
            ui.label(w::dim(tx("TTSSH", "DLG_SCP_PROGRESS_TIME_LABEL", "Time elapsed:"), &p));
            ui.label(format!("{} {}", fmt_elapsed(elapsed), rate(self.done, elapsed)));
            ui.end_row();
        });
        let frac = (self.total > 0).then(|| self.done as f32 / self.total as f32);
        w::progress(ui, &p, frac, ui.available_width());
        true
    }
}

// ------------------------------------------------------------- drag and drop

#[derive(Clone, Copy, PartialEq, Eq)]
enum DropAction {
    Scp,
    SendFile,
    Paste,
}

struct DropDlg {
    files: Vec<PathBuf>,
    action: DropAction,
    scp_dest: String,
    binary: bool,
    escape: bool,
    newline_sep: bool,
    same_for_rest: bool,
}

fn shell_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c) || !c.is_ascii() {
            out.push(c);
        } else {
            out.push('\\');
            out.push(c);
        }
    }
    out
}

fn do_drop(app: &mut App, d: &DropDlg, files: &[PathBuf]) {
    match d.action {
        DropAction::Scp => {
            for f in files {
                scp_send(app, f.clone(), d.scp_dest.trim().to_owned());
            }
        }
        DropAction::SendFile => {
            // one transfer runs at a time: the first file goes now, the
            // rest wait their turn
            let mut o = SendFileOpts::from_settings(&app.s.ts);
            o.binary = d.binary;
            let mut it = files.iter();
            if let Some(first) = it.next() {
                start::send_file(app, first, &o);
            }
            app.send_queue.extend(it.cloned().map(|f| (f, o.clone())));
        }
        DropAction::Paste => {
            let names: Vec<String> = files
                .iter()
                .map(|f| {
                    let s = f.to_string_lossy().into_owned();
                    if d.escape {
                        shell_escape(&s)
                    } else {
                        s
                    }
                })
                .collect();
            let text = names.join(if d.newline_sep { "\r" } else { " " });
            app.paste_text(text, false, false);
        }
    }
}

pub fn files_dropped(app: &mut App, files: Vec<PathBuf>) {
    if !app.s.is_connected() {
        return;
    }
    let ssh = ssh_connected(app);
    let d = DropDlg {
        files,
        action: if ssh { DropAction::Scp } else { DropAction::Paste },
        scp_dest: app.s.ts.str("ScpSendDir").to_owned(),
        binary: app.s.ts.on("TransBin"),
        escape: true,
        newline_sep: false,
        same_for_rest: true,
    };
    let ctrl = false;
    if !app.s.ts.on("ConfirmFileDragAndDrop") && !ctrl {
        // without confirmation the file names are pasted
        let mut d = d;
        d.action = DropAction::Paste;
        let files = d.files.clone();
        do_drop(app, &d, &files);
        return;
    }
    app.dialogs.push(Box::new(d));
}

impl Dialog for DropDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "drop"
    }

    fn title(&self) -> String {
        t("DLG_DANDD_TITLE", "Hatoba: File Drag and Drop")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 390.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let ssh = ssh_connected(app);
        let Some(first) = self.files.first().cloned() else { return false };
        ui.add(egui::Label::new(RichText::new(first.to_string_lossy()).monospace()).truncate());
        ui.label(w::dim(
            t("DLG_DANDD_TEXT", "Are you sure that you want to send the file content?"),
            &p,
        ));
        ui.add_enabled_ui(ssh, |ui| {
            w::radio(ui, &p, &mut self.action, DropAction::Scp, tl("DLG_DANDD_SCP_RADIO", "&SCP"));
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.label(tl("DLG_DANDD_SCP_DEST_LABEL", "des&t:"));
                w::text_field(ui, &mut self.scp_dest, 250.0);
                ui.label(w::dim(t("DLG_DANDD_SCP_DEST_NOTE", "dest is home directory if empty"), &p));
            });
        });
        w::radio(
            ui,
            &p,
            &mut self.action,
            DropAction::SendFile,
            tl("DLG_DANDD_SENDFILE_RADIO", "S&end File (Paste content of file)"),
        );
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            w::checkbox(ui, &p, &mut self.binary, tl("DLG_DANDD_SEND_BINARY_CHECK", "Bina&ry"));
        });
        w::radio(ui, &p, &mut self.action, DropAction::Paste, tl("DLG_DANDD_PASTE_RADIO", "&Paste Filename"));
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            w::checkbox(ui, &p, &mut self.escape, tl("DLG_DANDD_PASTE_ESCAPE_CHECK", "Es&cape"));
            w::radio(ui, &p, &mut self.newline_sep, false, tl("DLG_DANDD_PASTE_SPACE_RADIO", "Separat&or is Space"));
            w::radio(
                ui,
                &p,
                &mut self.newline_sep,
                true,
                tl("DLG_DANDD_PASTE_NEWLINE_RADIO", "Separator is &NewLine"),
            );
        });
        if self.files.len() > 1 {
            w::checkbox(
                ui,
                &p,
                &mut self.same_for_rest,
                i18n::fmt1(
                    &tl("DLG_DANDD_NEXTFILES", "&Do this for the next %d files"),
                    &(self.files.len() - 1).to_string(),
                ),
            );
        }
        let (ok, cancel) = ok_cancel(ui, &p, true, None, app);
        if ok {
            app.s.ts.set("ScpSendDir", self.scp_dest.trim());
            if self.same_for_rest || self.files.len() == 1 {
                let files = std::mem::take(&mut self.files);
                do_drop(app, self, &files);
                return false;
            }
            let one = vec![self.files.remove(0)];
            do_drop(app, self, &one);
            return !self.files.is_empty();
        }
        if cancel {
            // skip this file only
            self.files.remove(0);
            return !self.files.is_empty() && !self.same_for_rest;
        }
        true
    }
}
