//! File > New connection (the TTSSH version of the dialog).

use super::{ok_cancel, Dialog};
use crate::comm::serial::{list_ports, PortInfo};
use crate::comm::Target;
use crate::gui::widgets as w;
use crate::gui::App;
use crate::i18n::{t, tl, tx};
use eframe::egui::{self, Ui, Vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Service {
    Telnet,
    Ssh,
    Other,
}

pub struct HostDlg {
    tcp: bool,
    host: String,
    hosts: Vec<String>,
    history: bool,
    service: Service,
    port: String,
    ip_version: usize,
    ports: Vec<PortInfo>,
    serial: usize,
    first: bool,
}

pub fn open(app: &mut App) {
    if super::is_open(app, "host") {
        return;
    }
    let ts = &app.s.ts;
    let ports = list_ports();
    let wanted = app.default_serial_device();
    let serial = ports.iter().position(|p| p.device == wanted).unwrap_or(0);
    let hosts = ts.hosts();
    let ssh_on = ts.int_in("TTSSH", "Enabled") != 0;
    let port = ts.int_or("TCPPort", 22);
    let tel_port = ts.int("TelPort");
    let service = if ssh_on && (port == 22 || port == 0) {
        Service::Ssh
    } else if ts.on("Telnet") && port == tel_port {
        Service::Telnet
    } else if ssh_on && ts.str("TCPPort").is_empty() {
        Service::Ssh
    } else {
        Service::Other
    };
    let d = HostDlg {
        tcp: !ts.str("Port").eq_ignore_ascii_case("serial") || ports.is_empty(),
        host: hosts.first().cloned().unwrap_or_default(),
        hosts,
        history: ts.on("HistoryList"),
        service,
        port: match service {
            Service::Ssh => "22".into(),
            Service::Telnet => tel_port.to_string(),
            Service::Other => if port > 0 { port.to_string() } else { "23".into() },
        },
        ip_version: 0,
        ports,
        serial,
        first: true,
    };
    app.dialogs.push(Box::new(d));
}

impl HostDlg {
    fn accept(&mut self, app: &mut App) -> bool {
        let mut ts = app.s.ts.clone();
        let args: Vec<String> = if self.tcp {
            let host = self.host.trim();
            if host.is_empty() {
                return false;
            }
            let mut a = crate::util::split_params(host);
            let plain = a.len() == 1 && !a[0].starts_with('/') && !a[0].contains("://");
            if plain {
                match self.service {
                    Service::Ssh => a.push("/ssh".into()),
                    Service::Telnet => {
                        a.push("/nossh".into());
                        a.push("/T=1".into());
                    }
                    Service::Other => {
                        a.push("/nossh".into());
                        a.push("/T=0".into());
                    }
                }
                // a port typed into the host field wins over the port box
                if crate::cmdline::parse_host(&a[0]).port.is_none() {
                    if let Ok(p) = self.port.trim().parse::<u16>() {
                        a.push(format!("/P={p}"));
                    }
                }
            }
            match self.ip_version {
                1 => a.push("/4".into()),
                2 => a.push("/6".into()),
                _ => {}
            }
            a
        } else {
            match self.ports.get(self.serial) {
                Some(p) => vec![format!("/C={}", p.device)],
                None => return false,
            }
        };
        let launch = crate::cmdline::parse(&args, &mut ts);
        let Some(target) = launch.target.clone() else {
            app.error_box(&t("MSG_INVALID_HOST_ERROR", "Invalid host"));
            return false;
        };
        if self.tcp {
            app.s.ts.set_on("HistoryList", self.history);
        }
        if app.s.conn.is_some() {
            // this window is in use: the new connection gets its own
            if let Err(e) = crate::util::spawn_self("hatoba", &args) {
                app.error_box(&format!("Cannot start Hatoba: {e}"));
            }
            return true;
        }
        // options given in the host field apply to this window
        app.s.ts = ts;
        app.s.apply_settings();
        let keep = (
            app.launch.keyboard_cnf.clone(),
            app.launch.macro_file.clone(),
            app.launch.link_topic.clone(),
        );
        app.launch = launch;
        app.launch.keyboard_cnf = keep.0;
        app.launch.macro_file = keep.1;
        app.launch.link_topic = keep.2;
        if let Target::Serial { .. } = &target {
            app.s.ts.set("Port", "serial");
        }
        app.connect(target);
        true
    }
}

impl Dialog for HostDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "host"
    }

    fn title(&self) -> String {
        tx("TTSSH", "DLG_HOST_TITLE", "Hatoba: New connection")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(500.0, 318.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        let lw = 96.0;
        let s = |k: &str, d: &str| crate::i18n::label(&tx("TTSSH", k, d));

        w::radio(ui, &p, &mut self.tcp, true, "TCP/IP");
        ui.indent("tcp", |ui| {
            ui.add_enabled_ui(self.tcp, |ui| {
                w::row(ui, &s("DLG_HOST_TCPIPHOST", "Hos&t:"), lw, |ui| {
                    let r = w::combo_edit(ui, "host-history", &mut self.host, &self.hosts, 330.0);
                    if self.first && self.tcp {
                        self.first = false;
                        r.request_focus();
                    }
                });
                w::row(ui, "", lw, |ui| {
                    w::checkbox(ui, &p, &mut self.history, s("DLG_HOST_TCPIPHISTORY", "Hist&ory"));
                });
                w::row(ui, &s("DLG_HOST_TCPIPSERVICE", "Service:"), lw, |ui| {
                    let before = self.service;
                    w::radio(ui, &p, &mut self.service, Service::Telnet, "Telnet");
                    w::radio(ui, &p, &mut self.service, Service::Ssh, "SSH");
                    w::radio(ui, &p, &mut self.service, Service::Other, s("DLG_HOST_TCPIPOTHER", "Other"));
                    if self.service != before {
                        match self.service {
                            Service::Telnet => self.port = app.s.ts.int("TelPort").to_string(),
                            Service::Ssh => self.port = "22".into(),
                            Service::Other => {}
                        }
                    }
                });
                w::row(ui, &s("DLG_HOST_TCPIPPORT", "TCP &port#:"), lw, |ui| {
                    w::number_field(ui, &mut self.port, 64.0);
                    ui.add_space(12.0);
                    ui.label(s("DLG_HOST_TCPIPPROTOCOL", "IP versio&n:"));
                    let items = ["AUTO".to_string(), "IPv4".to_string(), "IPv6".to_string()];
                    w::combo(ui, "ipver", &mut self.ip_version, &items, 80.0);
                });
            });
        });
        ui.add_space(2.0);
        ui.add_enabled_ui(!self.ports.is_empty(), |ui| {
            w::radio(ui, &p, &mut self.tcp, false, tl("DLG_HOST_SERIAL", "&Serial"));
        });
        ui.indent("serial", |ui| {
            ui.add_enabled_ui(!self.tcp, |ui| {
                w::row(ui, &tl("DLG_HOST_SERIALPORT", "Po&rt:"), lw, |ui| {
                    if self.ports.is_empty() {
                        ui.label(w::dim("No serial port found", &p));
                    } else {
                        let items: Vec<String> = self
                            .ports
                            .iter()
                            .map(|p| {
                                if p.description.is_empty() {
                                    p.device.clone()
                                } else {
                                    format!("{}: {}", p.device, p.description)
                                }
                            })
                            .collect();
                        w::combo(ui, "serial-port", &mut self.serial, &items, 330.0);
                    }
                });
            });
        });
        let enabled = if self.tcp { !self.host.trim().is_empty() } else { !self.ports.is_empty() };
        let (ok, cancel) = ok_cancel(ui, &p, enabled, Some("menu/file-new.html"), app);
        if ok && self.accept(app) {
            return false;
        }
        !cancel
    }
}
