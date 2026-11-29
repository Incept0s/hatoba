//! Setup > Proxy... and About TTProxy (TTProxy's dialogs).

use super::{ok_cancel, Dialog};
use crate::comm::proxy::{ProxyCfg, ProxyType, Resolve};
use crate::gui::widgets as w;
use crate::gui::App;
use crate::i18n::{label, tx};
use eframe::egui::{Ui, Vec2};

fn s(key: &str, default: &str) -> String {
    label(&tx("TTProxy", key, default))
}

const KINDS: [(ProxyType, &str, u16); 5] = [
    (ProxyType::None, "", 0),
    (ProxyType::Http, "http", 8080),
    (ProxyType::Telnet, "telnet", 23),
    (ProxyType::Socks4, "socks4", 1080),
    (ProxyType::Socks5, "socks5", 1080),
];

struct ProxyDlg {
    c: ProxyCfg,
    kind: usize,
    port: String,
    timeout: String,
    other: bool,
    err: String,
}

pub fn setup(app: &mut App) {
    let c = ProxyCfg::from_settings(&app.s.ts);
    let kind = KINDS.iter().position(|k| k.0 == c.kind).unwrap_or(0);
    app.dialogs.push(Box::new(ProxyDlg {
        port: if c.port == 0 { String::new() } else { c.port.to_string() },
        timeout: c.timeout.to_string(),
        kind,
        c,
        other: false,
        err: String::new(),
    }));
}

impl ProxyDlg {
    fn url(&self) -> String {
        let k = KINDS[self.kind];
        let name = crate::comm::proxy::type_name(k.0, self.c.tls);
        if k.0 == ProxyType::None {
            return format!("{name}:///");
        }
        let mut u = format!("{name}://");
        if !self.c.user.is_empty() {
            u.push_str(&self.c.user);
            if !self.c.pass.is_empty() {
                u.push_str(":********");
            }
            u.push('@');
        }
        u.push_str(&self.c.host);
        if !self.port.is_empty() {
            u.push(':');
            u.push_str(&self.port);
        }
        u.push('/');
        u
    }
}

impl Dialog for ProxyDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "proxy"
    }

    fn title(&self) -> String {
        if self.other { s("DLG_OTHER_TITLE", "Other Setup") } else { s("DLG_SETUP_TITLE", "Proxy Setup") }
    }

    fn size(&self) -> Vec2 {
        if self.other { Vec2::new(460.0, 430.0) } else { Vec2::new(460.0, 320.0) }
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let lw = 150.0;
        if self.other {
            w::group(ui, &p, &s("DLG_OTHER_COMMON", "Common setup"), |ui| {
                w::row(ui, &s("DLG_OTHER_TIMEOUT", "Connection &Timeout"), lw, |ui| {
                    w::number_field(ui, &mut self.timeout, 60.0);
                    ui.label(s("DLG_OTHER_SECOND", "seconds"));
                });
            });
            w::group(ui, &p, &s("DLG_OTHER_SOCKS", "SOCKS proxy setup"), |ui| {
                w::row(ui, &s("DLG_OTHER_RESOLV", "Name &Resolving"), lw, |ui| {
                    let labels = vec![
                        s("DLG_OTHER_RESOLV_AUTO", "auto resolve"),
                        s("DLG_OTHER_RESOLV_REMOTE", "resolve remote"),
                        s("DLG_OTHER_RESOLV_LOCAL", "resolve local"),
                    ];
                    let all = [Resolve::Auto, Resolve::Remote, Resolve::Local];
                    let mut i = all.iter().position(|r| *r == self.c.resolve).unwrap_or(0);
                    if w::combo(ui, "px-resolve", &mut i, &labels, 180.0) {
                        self.c.resolve = all[i];
                    }
                });
            });
            w::group(ui, &p, &s("DLG_OTHER_TELNET", "TELNET Proxy setup"), |ui| {
                for (i, (key, def)) in [
                    ("DLG_OTHER_HOST", "&Hostname prompt"),
                    ("DLG_OTHER_USER", "&Username prompt"),
                    ("DLG_OTHER_PASS", "&Password prompt"),
                    ("DLG_OTHER_CONNECT", "&Connected message"),
                    ("DLG_OTHER_ERROR", "&Error message"),
                ]
                .iter()
                .enumerate()
                {
                    w::row(ui, &s(key, def), lw, |ui| {
                        w::text_field(ui, &mut self.c.prompts[i], 230.0);
                    });
                }
            });
            let mut back = false;
            w::button_row(ui, |ui| {
                if w::primary_button(ui, &p, &crate::i18n::t("BTN_OK", "OK"), true).clicked() {
                    back = true;
                }
            });
            if back {
                self.other = false;
            }
            return true;
        }

        w::row(ui, &s("DLG_SETUP_URL", "URL"), lw, |ui| {
            ui.label(w::dim(self.url(), &p));
        });
        w::row(ui, &s("DLG_SETUP_TYPE", "&Type"), lw, |ui| {
            let labels: Vec<String> = KINDS
                .iter()
                .map(|k| if k.1.is_empty() { s("MSG_TYPE_NONE", "Without Proxy") } else { k.1.to_owned() })
                .collect();
            let before = self.kind;
            if w::combo(ui, "px-type", &mut self.kind, &labels, 180.0) {
                // follow the default port of the type unless it was changed
                if self.port.is_empty() || self.port == KINDS[before].2.to_string() {
                    self.port = if KINDS[self.kind].2 == 0 { String::new() } else { KINDS[self.kind].2.to_string() };
                }
            }
        });
        let on = KINDS[self.kind].0 != ProxyType::None;
        w::row(ui, "", lw, |ui| {
            let label = if on { "TLS to the proxy (+ssl)" } else { "TLS to the host (ssl)" };
            w::checkbox(ui, &p, &mut self.c.tls, label);
        });
        ui.add_enabled_ui(on, |ui| {
            w::row(ui, &s("DLG_SETUP_HOST", "&Hostname"), lw, |ui| {
                w::text_field(ui, &mut self.c.host, 230.0);
            });
            w::row(ui, &s("DLG_SETUP_PORT", "Port &number"), lw, |ui| {
                w::number_field(ui, &mut self.port, 80.0);
            });
            w::row(ui, &s("DLG_SETUP_USER", "&Username"), lw, |ui| {
                w::text_field(ui, &mut self.c.user, 230.0);
            });
            w::row(ui, &s("DLG_SETUP_PASS", "&Password"), lw, |ui| {
                w::password_field(ui, &mut self.c.pass, 230.0);
            });
        });
        if w::button(ui, &s("DLG_SETUP_OTHER", "&Other setup...")).clicked() {
            self.other = true;
        }
        if !self.err.is_empty() {
            ui.colored_label(p.danger, &self.err);
        }
        ui.label(w::dim("Used for new Telnet, raw TCP and SSH connections.", &p));
        let (ok, cancel) = ok_cancel(ui, &p, true, None, app);
        if ok {
            self.c.kind = KINDS[self.kind].0;
            if on && self.c.host.trim().is_empty() {
                self.err = s("MSG_EMPTY_HOSTNAME", "Hostname is empty!");
                return true;
            }
            let port = self.port.trim().parse::<u16>().unwrap_or(0);
            if on && port == 0 {
                self.err = s("MSG_ILLEGAL_PORT", "Illegal port number!");
                return true;
            }
            self.c.port = port;
            self.c.host = self.c.host.trim().to_owned();
            self.c.timeout = self.timeout.trim().parse().unwrap_or(10);
            self.c.store(&mut app.s.ts);
            return false;
        }
        !cancel
    }
}

pub fn about(app: &mut App) {
    let c = ProxyCfg::from_settings(&app.s.ts);
    let state = if c.kind == ProxyType::None {
        s("MSG_TYPE_NONE", "Without Proxy")
    } else {
        format!("{:?} proxy {}:{}", c.kind, c.host, c.port).to_lowercase()
    };
    let text = format!(
        "{}\n\nTTProxy, built in\nHTTP CONNECT (Basic authentication), SOCKS4/4a, SOCKS5 and Telnet proxies.\n\nOriginal: {} — https://yebisuya.dip.jp/Software/TTProxy/\n\nCurrent setting: {}",
        s("DLG_ABOUT_EXTENSION", "Hatoba proxy extension"),
        s("DLG_ABOUT_YEBISUYA", "YebisuyaHompo"),
        state
    );
    app.msg_box(&s("DLG_ABOUT_TITLE", "About TTProxy"), &text, super::MsgKind::Info);
}
