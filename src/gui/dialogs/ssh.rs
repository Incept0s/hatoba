//! TTSSH dialogs: host key warnings, authentication, setup, forwarding,
//! key generator and "About TTSSH".

use super::{ok_cancel, Dialog};
use crate::comm::ssh::{
    self, AuthChoice, AuthMethod, Forward, FwdKind, SshRequest, CIPHER_TABLE, COMP_TABLE, HOSTKEY_TABLE, KEX_TABLE,
    MAC_TABLE,
};
use crate::comm::{Ctl, HostKeyChange, Prompt, PromptKind, PromptReply, Target};
use crate::gui::widgets as w;
use crate::gui::{App, PickKind};
use crate::i18n::{self, fmt1, tx};
use eframe::egui::{self, RichText, Ui, Vec2};
use std::sync::mpsc::{self, Sender};

fn s(key: &str, default: &str) -> String {
    i18n::label(&tx("TTSSH", key, default))
}

fn raw(key: &str, default: &str) -> String {
    tx("TTSSH", key, default)
}

/// Open the dialog that answers a question of the SSH layer.
pub fn open_prompt(app: &mut App, p: Prompt) {
    let Prompt { kind, reply } = p;
    match kind {
        PromptKind::HostKey {
            host,
            key_type,
            fingerprint_sha256,
            fingerprint_md5,
            randomart,
            changed,
        } => app.dialogs.push(Box::new(HostKeyDlg {
            host,
            key_type,
            sha256: fingerprint_sha256,
            md5: fingerprint_md5,
            randomart,
            changed,
            add: true,
            hash: 0,
            reply: Some(reply),
        })),
        PromptKind::Auth {
            host,
            user,
            methods,
            failed,
            ..
        } => {
            let o = crate::comm::ssh::SshOptions::from_settings(&app.s.ts);
            let l = &app.launch;
            let remembered = ssh::remembered().lock().ok().and_then(|r| r.clone());
            let mut d = AuthDlg {
                host,
                user: if !user.is_empty() { user } else { l.ssh_user.clone().unwrap_or(o.user.clone()) },
                password: l.ssh_password.clone().unwrap_or_default(),
                show: false,
                method: l.ssh_auth.unwrap_or(o.auth),
                keyfile: l.ssh_keyfile.clone().unwrap_or(o.keyfile.clone()),
                remember: o.remember_password,
                forward_agent: l.ssh_agent.unwrap_or(o.forward_agent),
                methods,
                failed,
                reply: Some(reply),
                first: true,
            };
            if let Some(r) = remembered {
                if d.user.is_empty() || d.user == r.user {
                    d.user = r.user;
                    d.method = r.method;
                    d.keyfile = r.keyfile;
                    if !failed {
                        d.password = r.password;
                    }
                }
            }
            app.dialogs.push(Box::new(d));
        }
        PromptKind::Interactive {
            name,
            instructions,
            prompts,
        } => app.dialogs.push(Box::new(InteractiveDlg {
            host: app.s.host.clone(),
            name,
            instructions,
            answers: vec![String::new(); prompts.len()],
            prompts,
            reply: Some(reply),
            first: true,
        })),
        PromptKind::Passphrase { key_file, failed } => {
            let label = if failed {
                format!("Enter the passphrase for the key\n{key_file}")
            } else {
                format!("Enter the passphrase for the key\n{key_file}")
            };
            let mut d = super::InputDlg::new(
                &raw("DLG_AUTH_TITLE", "SSH Authentication"),
                &label,
                "",
                true,
                move |_app, v| {
                    let _ = reply.send(match v {
                        Some(p) => PromptReply::Passphrase(p),
                        None => PromptReply::Cancel,
                    });
                },
            );
            d.tall = true;
            app.dialogs.push(Box::new(d));
        }
        PromptKind::ChangePassword { .. } => {
            let _ = reply.send(PromptReply::Cancel);
        }
        PromptKind::Confirm { title, text } => {
            app.confirm(&title, &text, move |_app, yes| {
                let _ = reply.send(PromptReply::Confirm(yes));
            });
        }
    }
}

// ------------------------------------------------------------------ host key

struct HostKeyDlg {
    host: String,
    key_type: String,
    sha256: String,
    md5: String,
    randomart: String,
    changed: Option<HostKeyChange>,
    add: bool,
    hash: usize,
    reply: Option<Sender<PromptReply>>,
}

impl Dialog for HostKeyDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "ssh-hostkey"
    }

    fn title(&self) -> String {
        raw("DLG_UNKNOWNHOST_TITLE", "SECURITY WARNING")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 500.0)
    }

    fn cancelled(&mut self, _app: &mut App) {
        if let Some(r) = self.reply.take() {
            let _ = r.send(PromptReply::Cancel);
        }
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let (warn_key, warn_def, warn2_key, warn2_def, add_key, add_def) = match self.changed {
            None => (
                "DLG_UNKNOWNHOST_WARNING",
                "There is no entry for the server \"%s\" in your list of known hosts. The machine you have contacted may be a hostile machine pretending to be the server.",
                "DLG_UNKNOWNHOST_WARNING2",
                "If you choose to add this machine to the known hosts list and continue, then you will not receive this warning again.",
                "DLG_UNKNOWNHOST_ADD",
                "&Add this machine and its key to the known hosts list",
            ),
            Some(HostKeyChange::Different) => (
                "DLG_DIFFERENTKEY_WARNING",
                "Your known hosts list has an entry for the server \"%s\", but the machine you have contacted has presented a DIFFERENT KEY to the one in your known hosts list. A hostile machine may be pretending to be the server.",
                "DLG_DIFFERENTKEY_WARNING2",
                "If you choose to replace this new key to the known hosts list and continue, then you will not receive this warning again.",
                "DLG_DIFFERENTKEY_REPLACE",
                "&Replace the existing key with this new key",
            ),
            Some(HostKeyChange::DifferentType) => (
                "DLG_DIFFERENTTYPEKEY_WARNING",
                "Your known hosts list has an entry for the server \"%s\", but the machine you have contacted has presented a DIFFERENT TYPE KEY to the one in your known hosts list. A hostile machine may be pretending to be the server.",
                "DLG_DIFFERENTTYPEKEY_WARNING2",
                "If you choose to add this new key to the known hosts list and continue, then you will not receive this warning again.",
                "DLG_DIFFERENTTYPEKEY_ADD",
                "&Add this machine and its key to the known hosts list",
            ),
        };
        let danger = self.changed == Some(HostKeyChange::Different);
        ui.label(
            RichText::new(fmt1(&raw(warn_key, warn_def), &self.host)).color(if danger { p.danger } else { p.text }),
        );
        ui.label(w::dim(raw(warn2_key, warn2_def), &p));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(raw("DLG_UNKNOWNHOST_FINGERPRINT", "The server's host key fingerprint is:"));
        });
        ui.horizontal(|ui| {
            ui.label(w::dim(raw("DLG_UNKNOWNHOST_FP_HASH_ALGORITHM", "Fingerprint hash algorithm:"), &p));
            w::radio(ui, &p, &mut self.hash, 0, "SHA256");
            w::radio(ui, &p, &mut self.hash, 1, "MD5");
        });
        let fp = if self.hash == 0 { &self.sha256 } else { &self.md5 };
        egui::Frame::new()
            .fill(p.surface)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("{} {}", self.key_type, fp)).monospace().color(p.text));
                ui.label(RichText::new(self.randomart.trim_end()).monospace().size(11.0).color(p.dim));
            });
        w::checkbox(ui, &p, &mut self.add, i18n::label(&raw(add_key, add_def)));
        let mut done = None;
        w::button_row(ui, |ui| {
            if w::button(ui, &s("BTN_DISCONNECT", "&Disconnect")).clicked() {
                done = Some(false);
            }
            if w::primary_button(ui, &p, &s("BTN_CONTINUE", "&Continue"), true).clicked() {
                done = Some(true);
            }
        });
        match done {
            Some(true) => {
                if let Some(r) = self.reply.take() {
                    let replace = self.changed == Some(HostKeyChange::Different) && self.add;
                    let _ = r.send(PromptReply::HostKey {
                        remember: self.add && !replace,
                        replace,
                    });
                }
                false
            }
            Some(false) => {
                self.cancelled(app);
                false
            }
            None => true,
        }
    }
}

// -------------------------------------------------------------------- auth

struct AuthDlg {
    host: String,
    user: String,
    password: String,
    show: bool,
    method: AuthMethod,
    keyfile: String,
    remember: bool,
    forward_agent: bool,
    methods: Vec<String>,
    failed: bool,
    reply: Option<Sender<PromptReply>>,
    first: bool,
}

impl AuthDlg {
    fn allowed(&self, m: AuthMethod) -> bool {
        if self.methods.is_empty() {
            return true;
        }
        let name = match m {
            AuthMethod::Password => "password",
            AuthMethod::PublicKey | AuthMethod::Agent => "publickey",
            AuthMethod::KeyboardInteractive => "keyboard-interactive",
        };
        self.methods.iter().any(|x| x == name)
    }
}

impl Dialog for AuthDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "ssh-auth"
    }

    fn title(&self) -> String {
        if self.failed {
            raw("DLG_AUTH_TITLE_FAILED", "Retrying SSH Authentication")
        } else {
            raw("DLG_AUTH_TITLE", "SSH Authentication")
        }
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 430.0)
    }

    fn cancelled(&mut self, _app: &mut App) {
        if let Some(r) = self.reply.take() {
            let _ = r.send(PromptReply::Cancel);
        }
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let lw = 100.0;
        ui.label(fmt1(&raw("DLG_AUTH_BANNER", "Logging in to %s"), &self.host));
        if self.failed {
            ui.label(
                RichText::new(raw("DLG_AUTH_BANNER2_FAILED", "Authentication failed. Please retry.")).color(p.danger),
            );
        } else {
            ui.label(w::dim(raw("DLG_AUTH_BANNER2", "Authentication required."), &p));
        }
        ui.add_space(2.0);
        w::row(ui, &s("DLG_AUTH_USERNAME", "User &name:"), lw, |ui| {
            let r = w::text_field(ui, &mut self.user, 300.0);
            if self.first && self.user.is_empty() {
                r.request_focus();
                self.first = false;
            }
        });
        w::row(ui, &s("DLG_AUTH_PASSWORD", "&Passphrase:"), lw, |ui| {
            let r = if self.show {
                w::text_field(ui, &mut self.password, 300.0)
            } else {
                w::password_field(ui, &mut self.password, 300.0)
            };
            if self.first {
                r.request_focus();
                self.first = false;
            }
        });
        w::row(ui, "", lw, |ui| {
            ui.vertical(|ui| {
                w::checkbox(ui, &p, &mut self.show, s("DLG_AUTH_SHOW_PASSPHRASE", "&Show passphrase"));
                w::checkbox(
                    ui,
                    &p,
                    &mut self.remember,
                    s("DLG_AUTH_REMEMBER_PASSWORD", "Remember password on &memory"),
                );
                w::checkbox(ui, &p, &mut self.forward_agent, s("DLG_AUTH_FWDAGENT", "F&orward agent"));
            });
        });
        w::group(ui, &p, &raw("DLG_AUTH_METHOD", "Authentication methods"), |ui| {
            let ok = |m| self.methods.is_empty() || {
                let name = match m {
                    AuthMethod::Password => "password",
                    AuthMethod::PublicKey | AuthMethod::Agent => "publickey",
                    AuthMethod::KeyboardInteractive => "keyboard-interactive",
                };
                self.methods.iter().any(|x| x == name)
            };
            let (a, b, c, d) = (
                ok(AuthMethod::Password),
                ok(AuthMethod::PublicKey),
                ok(AuthMethod::KeyboardInteractive),
                ok(AuthMethod::Agent),
            );
            ui.add_enabled_ui(a, |ui| {
                w::radio(
                    ui,
                    &p,
                    &mut self.method,
                    AuthMethod::Password,
                    s("DLG_AUTH_METHOD_PASSWORD", "Use p&lain password to log in"),
                );
            });
            ui.add_enabled_ui(b, |ui| {
                w::radio(
                    ui,
                    &p,
                    &mut self.method,
                    AuthMethod::PublicKey,
                    s("DLG_AUTH_METHOD_RSA", "Use &RSA/DSA/ECDSA/ED25519 key to log in"),
                );
            });
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_enabled_ui(self.method == AuthMethod::PublicKey, |ui| {
                    ui.label(s("DLG_AUTH_PRIVATEKEY", "Private &key file:"));
                    w::text_field(ui, &mut self.keyfile, 230.0);
                    if w::small_button(ui, "...").clicked() {
                        let dir = crate::settings::home_dir().join(".ssh");
                        app.pick(
                            PickKind::Open,
                            &raw(
                                "FILEDLG_OPEN_PRIVATEKEY_TITLE",
                                "Choose a file with the RSA/DSA/ECDSA/ED25519 private key",
                            ),
                            Some(dir),
                            None,
                            &[],
                            |app, path| {
                                for d in app.dialogs.iter_mut() {
                                    if let Some(a) = d.as_any().downcast_mut::<AuthDlg>() {
                                        a.keyfile = path.to_string_lossy().into_owned();
                                    }
                                }
                            },
                        );
                    }
                });
            });
            ui.add_enabled_ui(c, |ui| {
                w::radio(
                    ui,
                    &p,
                    &mut self.method,
                    AuthMethod::KeyboardInteractive,
                    s("DLG_AUTH_METHOD_CHALLENGE2", "Use keyboard-&interactive to log in"),
                );
            });
            ui.add_enabled_ui(d, |ui| {
                w::radio(
                    ui,
                    &p,
                    &mut self.method,
                    AuthMethod::Agent,
                    "Use the SSH agent to log in (Pageant on Windows)",
                );
            });
        });
        let _ = self.allowed(self.method);
        let mut done = None;
        w::button_row(ui, |ui| {
            if w::button(ui, &s("BTN_DISCONNECT", "&Disconnect")).clicked() {
                done = Some(false);
            }
            if w::primary_button(ui, &p, &s("BTN_OK", "OK"), !self.user.trim().is_empty()).clicked() {
                done = Some(true);
            }
        });
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !self.user.trim().is_empty() {
            done = Some(true);
        }
        match done {
            Some(true) => {
                if let Some(r) = self.reply.take() {
                    let _ = r.send(PromptReply::Auth(AuthChoice {
                        user: self.user.trim().to_owned(),
                        method: self.method,
                        password: self.password.clone(),
                        keyfile: self.keyfile.clone(),
                        forward_agent: self.forward_agent,
                        remember: self.remember,
                    }));
                }
                false
            }
            Some(false) => {
                self.cancelled(app);
                false
            }
            None => true,
        }
    }
}

struct InteractiveDlg {
    host: String,
    name: String,
    instructions: String,
    prompts: Vec<(String, bool)>,
    answers: Vec<String>,
    reply: Option<Sender<PromptReply>>,
    first: bool,
}

impl Dialog for InteractiveDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "ssh-tis"
    }

    fn title(&self) -> String {
        raw("DLG_TIS_TITLE", "SSH Authentication Challenge")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(460.0, 170.0 + 58.0 * self.prompts.len() as f32)
    }

    fn cancelled(&mut self, _app: &mut App) {
        if let Some(r) = self.reply.take() {
            let _ = r.send(PromptReply::Cancel);
        }
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.label(fmt1(&raw("DLG_TIS_BANNER", "Logging in to %s"), &self.host));
        if !self.name.is_empty() {
            ui.label(&self.name);
        }
        if !self.instructions.is_empty() {
            ui.label(w::dim(self.instructions.clone(), &p));
        }
        for (i, (prompt, echo)) in self.prompts.iter().enumerate() {
            ui.label(prompt.trim_end());
            let r = if *echo {
                w::text_field(ui, &mut self.answers[i], 400.0)
            } else {
                w::password_field(ui, &mut self.answers[i], 400.0)
            };
            if self.first && i == 0 {
                r.request_focus();
            }
        }
        self.first = false;
        let mut done = None;
        w::button_row(ui, |ui| {
            if w::button(ui, &s("BTN_DISCONNECT", "&Disconnect")).clicked() {
                done = Some(false);
            }
            if w::primary_button(ui, &p, &s("BTN_OK", "OK"), true).clicked() {
                done = Some(true);
            }
        });
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            done = Some(true);
        }
        match done {
            Some(true) => {
                if let Some(r) = self.reply.take() {
                    let _ = r.send(PromptReply::Answers(std::mem::take(&mut self.answers)));
                }
                false
            }
            Some(false) => {
                self.cancelled(app);
                false
            }
            None => true,
        }
    }
}

// ------------------------------------------------------------------- setup

struct OrderList {
    title: String,
    border: String,
    table: &'static [(char, &'static str)],
    kind: &'static str,
    key: &'static str,
    order: Vec<char>,
    sel: usize,
}

impl OrderList {
    fn new(ts: &crate::settings::Settings, key: &'static str, kind: &'static str, table: &'static [(char, &'static str)], title: String, border: String) -> Self {
        let mut order: Vec<char> = ts
            .get("TTSSH", key)
            .chars()
            .filter(|c| *c == '0' || table.iter().any(|t| t.0 == *c))
            .collect();
        // entries the INI does not mention go to the disabled part
        if !order.contains(&'0') {
            order.push('0');
        }
        for (c, _) in table {
            if !order.contains(c) {
                order.push(*c);
            }
        }
        Self {
            title,
            border,
            table,
            kind,
            key,
            order,
            sel: 0,
        }
    }

    fn name(&self, c: char) -> String {
        if c == '0' {
            return self.border.clone();
        }
        let n = self.table.iter().find(|t| t.0 == c).map(|t| t.1).unwrap_or("?");
        if ssh::supported(self.kind, n) {
            n.to_owned()
        } else {
            format!("{n}  (not available in this version)")
        }
    }

    fn ui(&mut self, ui: &mut Ui, p: &crate::gui::theme::Palette, height: f32) {
        ui.label(&self.title);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 104.0);
                w::list_frame(ui, p, self.key, height, |ui| {
                    for i in 0..self.order.len() {
                        let label = self.name(self.order[i]);
                        if w::list_item(ui, p, i == self.sel, &label).clicked() {
                            self.sel = i;
                        }
                    }
                });
            });
            ui.vertical(|ui| {
                if ui
                    .add_enabled(self.sel > 0, egui::Button::new("Move Up").min_size(Vec2::new(92.0, 0.0)))
                    .clicked()
                {
                    self.order.swap(self.sel, self.sel - 1);
                    self.sel -= 1;
                }
                if ui
                    .add_enabled(
                        self.sel + 1 < self.order.len(),
                        egui::Button::new("Move Down").min_size(Vec2::new(92.0, 0.0)),
                    )
                    .clicked()
                {
                    self.order.swap(self.sel, self.sel + 1);
                    self.sel += 1;
                }
            });
        });
    }

    fn store(&self, ts: &mut crate::settings::Settings) {
        ts.set_in("TTSSH", self.key, self.order.iter().collect::<String>());
    }
}

struct SetupDlg {
    tab: usize,
    compression: i64,
    lists: Vec<OrderList>,
    known_rw: String,
    known_ro: String,
    heartbeat: String,
    remember: bool,
    forward_agent: bool,
    agent_confirm: bool,
    agent_notify: bool,
    verify_dns: bool,
    rotation: usize,
    log_level: String,
    banner: usize,
}

pub fn setup(app: &mut App) {
    let ts = &app.s.ts;
    let g = |k: &str| ts.get("TTSSH", k).to_owned();
    let files = g("KnownHostsFiles");
    let (rw, ro) = match files.split_once(';') {
        Some((a, b)) => (a.to_owned(), b.to_owned()),
        None => (files.clone(), String::new()),
    };
    let lists = vec![
        OrderList::new(
            ts,
            "CipherOrder",
            "cipher",
            CIPHER_TABLE,
            s("DLG_SSHSETUP_CIPHER", "&Preferred cipher order"),
            raw("DLG_SSHSETUP_CIPHER_BORDER", "<ciphers below this line are disabled>"),
        ),
        OrderList::new(
            ts,
            "KexOrder",
            "kex",
            KEX_TABLE,
            s("DLG_SSHSETUP_KEX", "K&EX order (SSH2 only)"),
            raw("DLG_SSHSETUP_KEX_BORDER", "<KEXs below this line are disabled>"),
        ),
        OrderList::new(
            ts,
            "HostKeyOrder",
            "hostkey",
            HOSTKEY_TABLE,
            s("DLG_SSHSETUP_HOST_KEY", "Ho&st Key order (SSH2 only)"),
            raw("DLG_SSHSETUP_HOST_KEY_BORDER", "<Host Keys below this line are disabled>"),
        ),
        OrderList::new(
            ts,
            "MacOrder",
            "mac",
            MAC_TABLE,
            s("DLG_SSHSETUP_MAC", "MAC or&der (SSH2 only)"),
            raw("DLG_SSHSETUP_MAC_BORDER", "<MACs below this line are disabled>"),
        ),
        OrderList::new(
            ts,
            "CompOrder",
            "comp",
            COMP_TABLE,
            s("DLG_SSHSETUP_COMP", "Compress&ion order (SSH2 only)"),
            raw("DLG_SSHSETUP_COMP_BORDER", "<Compression methods below this line are disabled>"),
        ),
    ];
    app.dialogs.push(Box::new(SetupDlg {
        tab: 0,
        compression: ts.int_in("TTSSH", "Compression").clamp(0, 9),
        lists,
        known_rw: rw,
        known_ro: ro,
        heartbeat: g("HeartBeat"),
        remember: ts.int_in("TTSSH", "RememberPassword") != 0,
        forward_agent: ts.int_in("TTSSH", "ForwardAgent") != 0,
        agent_confirm: ts.int_in("TTSSH", "ForwardAgentConfirm") != 0,
        agent_notify: ts.int_in("TTSSH", "ForwardAgentNotify") != 0,
        verify_dns: ts.int_in("TTSSH", "VerifyHostKeyDNS") != 0,
        rotation: ts.int_in("TTSSH", "UpdateHostkeys").clamp(0, 2) as usize,
        log_level: g("LogLevel"),
        banner: ts.int_in("TTSSH", "AuthBanner").clamp(0, 3) as usize,
    }));
}

impl Dialog for SetupDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "ssh-setup"
    }

    fn title(&self) -> String {
        raw("DLG_SSHSETUP_TITLE", "TTSSH: Setup")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(580.0, 560.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let titles: Vec<String> = ["General", "Cipher", "KEX", "Host key", "MAC", "Compression"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        w::tabs(ui, &p, &mut self.tab, &titles);
        ui.add_space(4.0);
        let body_h = 372.0;
        ui.allocate_ui(Vec2::new(ui.available_width(), body_h), |ui| {
            ui.set_min_height(body_h);
            if self.tab == 0 {
                ui.horizontal(|ui| {
                    ui.label(s("DLG_SSHSETUP_COMPRESS", "&Compression level:"));
                    ui.label(w::dim(raw("DLG_SSHSETUP_COMPRESS_NONE", "None"), &p));
                    ui.add(egui::Slider::new(&mut self.compression, 0..=9).show_value(true));
                    ui.label(w::dim(raw("DLG_SSHSETUP_COMPRESS_HIGHEST", "Highest"), &p));
                });
                w::group(ui, &p, &raw("DLG_SSHSETUP_KNOWNHOST", "SSH Known Hosts"), |ui| {
                    w::row(ui, &s("DLG_SSHSETUP_KNOWNHOST_RW", "Read/&write file:"), 120.0, |ui| {
                        w::text_field(ui, &mut self.known_rw, 340.0);
                    });
                    w::row(ui, &s("DLG_SSHSETUP_KNOWNHOST_RO", "&Read-only files:"), 120.0, |ui| {
                        w::text_field(ui, &mut self.known_ro, 340.0);
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(s("DLG_SSHSETUP_HEARTBEAT", "&Keepalive"));
                    w::number_field(ui, &mut self.heartbeat, 60.0);
                    ui.label(w::dim(raw("DLG_SSHSETUP_HEARTBEAT_UNIT", "sec.(0 to turn off)"), &p));
                });
                w::checkbox(ui, &p, &mut self.remember, s("DLG_SSHSETUP_PASSWORD", "Remember password on &memory"));
                w::checkbox(ui, &p, &mut self.forward_agent, s("DLG_SSHSETUP_FORWARDAGENT", "Enable &agent forwarding"));
                ui.indent("agent", |ui| {
                    ui.add_enabled_ui(self.forward_agent, |ui| {
                        w::checkbox(
                            ui,
                            &p,
                            &mut self.agent_confirm,
                            s("DLG_SSHSETUP_FORWARDAGENTCONFIRM", "C&onfirm agent forwarding"),
                        );
                        w::checkbox(
                            ui,
                            &p,
                            &mut self.agent_notify,
                            s("DLG_SSHSETUP_FORWARDAGENTNOTIFY", "No&tify access to the forwarded agent"),
                        );
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("Authentication banner:");
                    let items: Vec<String> = ["ignore", "show in the VT window", "message box", "notification"]
                        .iter()
                        .map(|s| s.to_string())
                        .collect();
                    w::combo(ui, "ssh-banner", &mut self.banner, &items, 190.0);
                });
                ui.add_space(4.0);
                ui.label(w::dim(
                    raw("DLG_SSHSETUP_NOTICE", "All options take effect the next time a session is started."),
                    &p,
                ));
            } else {
                let l = &mut self.lists[self.tab - 1];
                l.ui(ui, &p, 300.0);
            }
        });
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-ssh.html"), app);
        if ok {
            let ts = &mut app.s.ts;
            ts.set_in("TTSSH", "Compression", self.compression.to_string());
            for l in &self.lists {
                l.store(ts);
            }
            let files = if self.known_ro.trim().is_empty() {
                self.known_rw.trim().to_owned()
            } else {
                format!("{};{}", self.known_rw.trim(), self.known_ro.trim())
            };
            ts.set_in("TTSSH", "KnownHostsFiles", files);
            ts.set_in("TTSSH", "HeartBeat", self.heartbeat.trim());
            let b = |v: bool| if v { "1" } else { "0" };
            ts.set_in("TTSSH", "RememberPassword", b(self.remember));
            ts.set_in("TTSSH", "ForwardAgent", b(self.forward_agent));
            ts.set_in("TTSSH", "ForwardAgentConfirm", b(self.agent_confirm));
            ts.set_in("TTSSH", "ForwardAgentNotify", b(self.agent_notify));
            ts.set_in("TTSSH", "VerifyHostKeyDNS", b(self.verify_dns));
            ts.set_in("TTSSH", "UpdateHostkeys", self.rotation.to_string());
            ts.set_in("TTSSH", "LogLevel", self.log_level.trim());
            ts.set_in("TTSSH", "AuthBanner", self.banner.to_string());
            return false;
        }
        !cancel
    }
}

struct AuthSetupDlg {
    user_type: i64,
    user: String,
    method: AuthMethod,
    keyfile: String,
    check_first: bool,
}

pub fn auth_setup(app: &mut App) {
    let ts = &app.s.ts;
    app.dialogs.push(Box::new(AuthSetupDlg {
        user_type: ts.int_in("TTSSH", "DefaultUserType").clamp(0, 2),
        user: ts.get("TTSSH", "DefaultUserName").to_owned(),
        method: AuthMethod::from_ini(ts.int_in("TTSSH", "DefaultAuthMethod")),
        keyfile: ts.get("TTSSH", "DefaultRSAPrivateKeyFile").to_owned(),
        check_first: ts.int_in("TTSSH", "CheckAuthListFirst") != 0,
    }));
}

impl Dialog for AuthSetupDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "ssh-authsetup"
    }

    fn title(&self) -> String {
        raw("DLG_AUTHSETUP_TITLE", "TTSSH: Authentication Setup")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 430.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        ui.label(raw("DLG_AUTHSETUP_BANNER", "Select defaults for authentication:"));
        w::group(ui, &p, &raw("DLG_AUTHSETUP_USERNAME", "User name"), |ui| {
            w::radio(ui, &p, &mut self.user_type, 0, s("DLG_AUTHSETUP_NO_USERNAME", "&Do not enter username"));
            ui.horizontal(|ui| {
                w::radio(ui, &p, &mut self.user_type, 1, s("DLG_AUTHSETUP_DEFAULT_USERNAME", "U&se default username"));
                ui.add_enabled_ui(self.user_type == 1, |ui| {
                    w::text_field(ui, &mut self.user, 200.0);
                });
            });
            ui.horizontal(|ui| {
                w::radio(ui, &p, &mut self.user_type, 2, s("DLG_AUTHSETUP_LOGON_USERNAME", "Us&e logon username"));
                ui.label(w::dim(
                    fmt1(
                        &raw("DLG_AUTHSETUP_LOGON_USERNAME_TEXT", "Current username is \"%s\""),
                        &crate::util::username(),
                    ),
                    &p,
                ));
            });
        });
        w::group(ui, &p, &raw("DLG_AUTHSETUP_METHOD", "Authentication methods"), |ui| {
            w::radio(
                ui,
                &p,
                &mut self.method,
                AuthMethod::Password,
                s("DLG_AUTHSETUP_METHOD_PASSWORD", "Use p&lain password to log in"),
            );
            w::radio(
                ui,
                &p,
                &mut self.method,
                AuthMethod::PublicKey,
                s("DLG_AUTHSETUP_METHOD_RSA", "Use &RSA/DSA/ECDSA/ED25519 key to log in"),
            );
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.label(s("DLG_AUTHSETUP_PRIVATEKEY", "Private &key file:"));
                w::text_field(ui, &mut self.keyfile, 250.0);
            });
            w::radio(
                ui,
                &p,
                &mut self.method,
                AuthMethod::KeyboardInteractive,
                "Use keyboard-interactive to log in",
            );
            w::radio(ui, &p, &mut self.method, AuthMethod::Agent, "Use the SSH agent (Pageant)");
        });
        w::checkbox(
            ui,
            &p,
            &mut self.check_first,
            s(
                "DLG_AUTHSETUP_CHECKAUTH",
                "&Check the enabled authentication methods before login (SSH2)",
            ),
        );
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-sshauth.html"), app);
        if ok {
            let ts = &mut app.s.ts;
            ts.set_in("TTSSH", "DefaultUserType", self.user_type.to_string());
            ts.set_in("TTSSH", "DefaultUserName", self.user.trim());
            ts.set_in("TTSSH", "DefaultAuthMethod", self.method.to_ini().to_string());
            ts.set_in("TTSSH", "DefaultRSAPrivateKeyFile", self.keyfile.trim());
            ts.set_in("TTSSH", "CheckAuthListFirst", if self.check_first { "1" } else { "0" });
            return false;
        }
        !cancel
    }
}

// -------------------------------------------------------------- forwarding

struct FwdDlg {
    list: Vec<Forward>,
    sel: usize,
    x11: bool,
    edit: Option<FwdEdit>,
}

struct FwdEdit {
    index: Option<usize>,
    kind: FwdKind,
    bind: String,
    from: String,
    host: String,
    to: String,
}

pub fn forwarding(app: &mut App) {
    let all = Forward::parse_list(app.s.ts.get("TTSSH", "DefaultForwarding"));
    let x11 = all.iter().any(|f| f.kind == FwdKind::X11);
    let list = all.into_iter().filter(|f| f.kind != FwdKind::X11).collect();
    app.dialogs.push(Box::new(FwdDlg {
        list,
        sel: 0,
        x11,
        edit: None,
    }));
}

impl Dialog for FwdDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "ssh-fwd"
    }

    fn title(&self) -> String {
        if self.edit.is_some() {
            raw("DLG_FWD_TITLE", "SSH Port Forwarding")
        } else {
            raw("DLG_FWDSETUP_TITLE", "TTSSH: Forwarding Setup")
        }
    }

    fn size(&self) -> Vec2 {
        Vec2::new(540.0, 400.0)
    }

    fn escape_closes(&self) -> bool {
        self.edit.is_none()
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        if let Some(e) = &mut self.edit {
            ui.label(raw("DLG_FWD_BANNER", "Select direction for forwarded port:"));
            w::radio(ui, &p, &mut e.kind, FwdKind::Local, s("DLG_FWD_LOCAL_PORT", "Forward &local port"));
            w::radio(
                ui,
                &p,
                &mut e.kind,
                FwdKind::Remote,
                s("DLG_FWD_REMOTE_PORT", "Forward &remote server port"),
            );
            w::radio(ui, &p, &mut e.kind, FwdKind::Dynamic, s("DLG_FWD_DYNAMIC_PORT", "Forward &dynamic port"));
            ui.add_space(4.0);
            let lw = 150.0;
            w::row(ui, "Port", lw, |ui| {
                w::number_field(ui, &mut e.from, 80.0);
            });
            w::row(ui, &s("DLG_FWD_LOCAL_LISTEN", "l&isten"), lw, |ui| {
                w::text_field(ui, &mut e.bind, 200.0);
                ui.label(w::dim("(empty: this machine only)", &p));
            });
            ui.add_enabled_ui(e.kind != FwdKind::Dynamic, |ui| {
                let label = if e.kind == FwdKind::Remote {
                    s("DLG_FWD_REMOTE_LOCAL", "to local m&achine")
                } else {
                    s("DLG_FWD_LOCAL_REMOTE", "to remote &machine")
                };
                w::row(ui, &label, lw, |ui| {
                    w::text_field(ui, &mut e.host, 200.0);
                });
                w::row(ui, &s("DLG_FWD_LOCAL_REMOTE_PORT", "&port"), lw, |ui| {
                    w::number_field(ui, &mut e.to, 80.0);
                });
            });
            let from = e.from.trim().parse::<u16>().ok().filter(|p| *p > 0);
            let to = e.to.trim().parse::<u16>().ok().filter(|p| *p > 0);
            let valid = from.is_some() && (e.kind == FwdKind::Dynamic || (to.is_some() && !e.host.trim().is_empty()));
            let (ok, cancel) = ok_cancel(ui, &p, valid, None, app);
            if ok {
                let f = Forward {
                    kind: e.kind,
                    bind_addr: e.bind.trim().to_owned(),
                    from_port: from.unwrap_or(0),
                    to_host: if e.kind == FwdKind::Dynamic { String::new() } else { e.host.trim().to_owned() },
                    to_port: if e.kind == FwdKind::Dynamic { 0 } else { to.unwrap_or(0) },
                };
                match e.index {
                    Some(i) => self.list[i] = f,
                    None => self.list.push(f),
                }
                self.edit = None;
            } else if cancel || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.edit = None;
            }
            return true;
        }
        ui.label(s("DLG_FWDSETUP_LIST", "&Port Forwarding"));
        w::list_frame(ui, &p, "fwd-list", 170.0, |ui| {
            for (i, f) in self.list.iter().enumerate() {
                if w::list_item(ui, &p, i == self.sel, &f.describe()).clicked() {
                    self.sel = i;
                }
            }
        });
        ui.horizontal(|ui| {
            if w::button(ui, &s("DLG_FWDSETUP_ADD", "&Add...")).clicked() {
                self.edit = Some(FwdEdit {
                    index: None,
                    kind: FwdKind::Local,
                    bind: String::new(),
                    from: String::new(),
                    host: String::new(),
                    to: String::new(),
                });
            }
            let has = self.sel < self.list.len();
            if w::button_enabled(ui, &s("DLG_FWDSETUP_EDIT", "&Edit..."), has).clicked() {
                let f = &self.list[self.sel];
                self.edit = Some(FwdEdit {
                    index: Some(self.sel),
                    kind: f.kind,
                    bind: f.bind_addr.clone(),
                    from: f.from_port.to_string(),
                    host: f.to_host.clone(),
                    to: if f.to_port > 0 { f.to_port.to_string() } else { String::new() },
                });
            }
            if w::button_enabled(ui, &s("DLG_FWDSETUP_REMOVE", "&Remove"), has).clicked() {
                self.list.remove(self.sel);
                self.sel = self.sel.min(self.list.len().saturating_sub(1));
            }
        });
        w::group(ui, &p, &raw("DLG_FWDSETUP_X", "X Forwarding"), |ui| {
            w::checkbox(
                ui,
                &p,
                &mut self.x11,
                s("DLG_FWDSETUP_XAPP", "Display remote &X applications on local X server"),
            );
        });
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-sshforward.html"), app);
        if ok {
            let mut all = self.list.clone();
            if self.x11 {
                all.extend(Forward::parse("X"));
            }
            app.s.ts.set_in("TTSSH", "DefaultForwarding", Forward::list_to_spec(&all));
            // a running SSH session takes the new port forwardings at once
            if let (Some(c), Some(Target::Ssh { .. })) = (&app.s.conn, &app.s.target) {
                c.ctl(Ctl::Ssh(SshRequest::SetForwards(all)));
            }
            return false;
        }
        !cancel
    }
}

// ---------------------------------------------------------------- key generator

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyType {
    Rsa,
    Dsa,
    Ecdsa256,
    Ecdsa384,
    Ecdsa521,
    Ed25519,
}

struct Generated {
    private: ssh::keys_mod::PrivateKey,
}

struct KeygenDlg {
    kind: KeyType,
    bits: String,
    comment: String,
    pass1: String,
    pass2: String,
    rounds: String,
    key: Option<Generated>,
    busy: Option<mpsc::Receiver<Result<ssh::keys_mod::PrivateKey, String>>>,
    status: String,
    started: std::time::Instant,
}

pub fn keygen(app: &mut App) {
    app.dialogs.push(Box::new(KeygenDlg {
        kind: KeyType::Ed25519,
        bits: "3072".into(),
        comment: format!("{}@{}", crate::util::username(), crate::util::hostname()),
        pass1: String::new(),
        pass2: String::new(),
        rounds: "16".into(),
        key: None,
        busy: None,
        status: String::new(),
        started: std::time::Instant::now(),
    }));
}

impl KeygenDlg {
    fn default_name(&self) -> &'static str {
        match self.kind {
            KeyType::Rsa => "id_rsa",
            KeyType::Dsa => "id_dsa",
            KeyType::Ecdsa256 | KeyType::Ecdsa384 | KeyType::Ecdsa521 => "id_ecdsa",
            KeyType::Ed25519 => "id_ed25519",
        }
    }
}

impl Dialog for KeygenDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "ssh-keygen"
    }

    fn title(&self) -> String {
        raw("DLG_KEYGEN_TITLE", "TTSSH: Key Generator")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 430.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let mut open = true;
        if let Some(rx) = &self.busy {
            match rx.try_recv() {
                Ok(Ok(k)) => {
                    self.status = format!(
                        "Key generated in {:.1} s.  {}",
                        self.started.elapsed().as_secs_f32(),
                        k.public_key().fingerprint(ssh::keys_mod::HashAlg::Sha256)
                    );
                    self.key = Some(Generated { private: k });
                    self.busy = None;
                }
                Ok(Err(e)) => {
                    self.status = format!("Key generation failed: {e}");
                    self.busy = None;
                }
                Err(mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(std::time::Duration::from_millis(80)),
                Err(_) => self.busy = None,
            }
        }
        let busy = self.busy.is_some();
        w::group(ui, &p, &raw("DLG_KEYGEN_KEYTYPE", "Key type"), |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let before = self.kind;
                    w::radio(ui, &p, &mut self.kind, KeyType::Rsa, "RSA");
                    w::radio(ui, &p, &mut self.kind, KeyType::Dsa, "DSA");
                    w::radio(ui, &p, &mut self.kind, KeyType::Ecdsa256, "ECDSA-256");
                    w::radio(ui, &p, &mut self.kind, KeyType::Ecdsa384, "ECDSA-384");
                    w::radio(ui, &p, &mut self.kind, KeyType::Ecdsa521, "ECDSA-521");
                    w::radio(ui, &p, &mut self.kind, KeyType::Ed25519, "ED25519");
                    if before != self.kind {
                        self.key = None;
                        self.status.clear();
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(self.kind == KeyType::Rsa, |ui| {
                        ui.label(s("DLG_KEYGEN_BITS", "Key &Bits:"));
                        w::number_field(ui, &mut self.bits, 70.0);
                    });
                    ui.add_space(12.0);
                    if w::primary_button(ui, &p, &s("DLG_KEYGEN_GENERATE", "&Generate"), !busy).clicked() {
                        let kind = self.kind;
                        let bits = self.bits.trim().parse::<usize>().unwrap_or(3072).clamp(1024, 16384);
                        let (tx, rx) = mpsc::channel();
                        let wake = app.s.wake.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(generate(kind, bits));
                            wake();
                        });
                        self.busy = Some(rx);
                        self.key = None;
                        self.started = std::time::Instant::now();
                        self.status = "Generating the key...".into();
                    }
                });
            });
        });
        if busy {
            w::progress(ui, &p, None, ui.available_width());
        }
        if !self.status.is_empty() {
            ui.label(w::dim(self.status.clone(), &p));
        }
        let have = self.key.is_some();
        ui.add_enabled_ui(have, |ui| {
            let lw = 130.0;
            w::row(ui, &s("DLG_KEYGEN_PASSPHRASE", "Key passphrase:"), lw, |ui| {
                w::password_field(ui, &mut self.pass1, 280.0);
            });
            w::row(ui, &s("DLG_KEYGEN_PASSPHRASE2", "Confirm passphrase:"), lw, |ui| {
                w::password_field(ui, &mut self.pass2, 280.0);
            });
            w::row(ui, &s("DLG_KEYGEN_COMMENT", "C&omment:"), lw, |ui| {
                w::text_field(ui, &mut self.comment, 280.0);
            });
            w::row(ui, &s("DLG_KEYGEN_BCRYPT_ROUNDS", "&Number of rounds:"), lw, |ui| {
                w::number_field(ui, &mut self.rounds, 60.0);
                ui.label(w::dim("bcrypt KDF, OpenSSH private key format", &p));
            });
            ui.horizontal(|ui| {
                if w::button(ui, &s("DLG_KEYGEN_SAVEPUBLIC", "Save publ&ic key")).clicked() {
                    if let Some(g) = &self.key {
                        let mut public = g.private.public_key().clone();
                        public.set_comment(self.comment.clone());
                        let name = format!("{}.pub", self.default_name());
                        app.pick(
                            PickKind::Save,
                            &raw("FILEDLG_SAVE_PUBLICKEY_TITLE", "Save public key as:"),
                            Some(crate::settings::home_dir().join(".ssh")),
                            Some(name),
                            &[],
                            move |app, path| match public.to_openssh() {
                                Ok(text) => {
                                    if let Err(e) = std::fs::write(&path, format!("{text}\n")) {
                                        app.error_box(&format!("Can't open key file\n{}\n{e}", path.display()));
                                    }
                                }
                                Err(e) => app.error_box(&e.to_string()),
                            },
                        );
                    }
                }
                if w::button(ui, &s("DLG_KEYGEN_SAVEPRIVATE", "Save &private key")).clicked() {
                    if self.pass1 != self.pass2 {
                        app.error_box("Two passphrases don't match.");
                    } else if let Some(g) = &self.key {
                        let mut key = g.private.clone();
                        key.set_comment(self.comment.clone());
                        let pass = self.pass1.clone();
                        let rounds = self.rounds.trim().parse::<u32>().unwrap_or(16).clamp(1, 1000);
                        let name = self.default_name().to_owned();
                        let save = move |app: &mut App| {
                            app.pick(
                                PickKind::Save,
                                &raw("FILEDLG_SAVE_PRIVATEKEY_TITLE", "Save private key as:"),
                                Some(crate::settings::home_dir().join(".ssh")),
                                Some(name),
                                &[],
                                move |app, path| {
                                    if let Err(e) = save_private(&key, &pass, rounds, &path) {
                                        app.error_box(&format!("Can't open key file\n{}\n{e}", path.display()));
                                    }
                                },
                            );
                        };
                        if self.pass1.is_empty() {
                            app.confirm(
                                "TTSSH",
                                "Are you sure that you want to use a empty passphrase?",
                                move |app, yes| {
                                    if yes {
                                        save(app);
                                    }
                                },
                            );
                        } else {
                            save(app);
                        }
                    }
                }
            });
        });
        w::button_row(ui, |ui| {
            if w::button(ui, &s("BTN_CLOSE", "Close")).clicked() {
                open = false;
            }
        });
        open
    }
}

fn generate(kind: KeyType, bits: usize) -> Result<ssh::keys_mod::PrivateKey, String> {
    use ssh::keys_mod::ssh_key::private::{KeypairData, RsaKeypair};
    use ssh::keys_mod::{Algorithm, EcdsaCurve, PrivateKey};
    let mut rng = rand::rng();
    let alg = match kind {
        KeyType::Rsa => {
            let pair = RsaKeypair::random(&mut rng, bits).map_err(|e| e.to_string())?;
            return PrivateKey::new(KeypairData::from(pair), "").map_err(|e| e.to_string());
        }
        KeyType::Dsa => Algorithm::Dsa,
        KeyType::Ecdsa256 => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
        KeyType::Ecdsa384 => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP384,
        },
        KeyType::Ecdsa521 => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP521,
        },
        KeyType::Ed25519 => Algorithm::Ed25519,
    };
    PrivateKey::random(&mut rng, alg).map_err(|e| e.to_string())
}

fn save_private(key: &ssh::keys_mod::PrivateKey, pass: &str, rounds: u32, path: &std::path::Path) -> Result<(), String> {
    use rand::Rng;
    use ssh::keys_mod::ssh_key::{Cipher, Kdf, LineEnding};
    let out = if pass.is_empty() {
        key.clone()
    } else {
        let mut rng = rand::rng();
        let mut salt = vec![0u8; 16];
        rng.fill_bytes(&mut salt);
        let kdf = Kdf::Bcrypt { salt, rounds };
        key.encrypt_with(Cipher::Aes256Ctr, kdf, rng.next_u32(), pass)
            .map_err(|e| e.to_string())?
    };
    let text = out.to_openssh(LineEnding::LF).map_err(|e| e.to_string())?;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| e.to_string())?;
    use std::io::Write;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------- about

struct AboutDlg;

pub fn about(app: &mut App) {
    app.dialogs.push(Box::new(AboutDlg));
}

impl Dialog for AboutDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "ssh-about"
    }

    fn title(&self) -> String {
        tx("TTSSH", "DLG_ABOUT_TITLE", "About TTSSH")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(520.0, 380.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let mut open = true;
        ui.label(RichText::new("TTSSH").size(18.0).color(p.text));
        ui.label(w::dim(
            "Secure Shell (SSH2), after TTSSH of Tera Term. In this program the protocol is provided by the russh library.",
            &p,
        ));
        ui.add_space(6.0);
        let connected = app.s.is_connected() && matches!(app.s.target, Some(Target::Ssh { .. }));
        if connected {
            let info = ssh::info_slot().lock().map(|i| i.clone()).unwrap_or_default();
            egui::Grid::new("ssh-about").num_columns(2).spacing([14.0, 5.0]).show(ui, |ui| {
                ui.label(w::dim(raw("DLG_ABOUT_PROTOCOL", "Using protocol:"), &p));
                ui.label("SSH2");
                ui.end_row();
                ui.label(w::dim(raw("DLG_ABOUT_HOSTKEY", "Host Key:"), &p));
                ui.label(&info.host_key);
                ui.end_row();
                ui.label(w::dim("Fingerprint:", &p));
                ui.label(RichText::new(&info.fingerprint).monospace());
                ui.end_row();
                ui.label(w::dim(raw("DLG_ABOUT_AUTH", "Authentication:"), &p));
                ui.label(format!("{} ({})", info.auth_method, info.user));
                ui.end_row();
                ui.label(w::dim("Port forwarding:", &p));
                ui.label(if info.forwards.is_empty() {
                    "none".to_owned()
                } else {
                    info.forwards.join("\n")
                });
                ui.end_row();
            });
        } else {
            ui.label(w::dim("Not connected with SSH.", &p));
        }
        w::button_row(ui, |ui| {
            if w::primary_button(ui, &p, &s("BTN_OK", "OK"), true).clicked() {
                open = false;
            }
        });
        open
    }
}
