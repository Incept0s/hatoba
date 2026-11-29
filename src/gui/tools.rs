//! The two helper programs that ship with Tera Term, as modes of the one
//! binary: `--menu` (TeraTerm Menu, ttpmenu.exe: a launcher for stored
//! connections with a tray icon) and `--keycode` (keycode.exe: shows the
//! key codes KEYBOARD.CNF wants).

use super::{fonts, frame, theme, widgets as w};
use crate::ini::Ini;
use crate::settings::Settings;
use eframe::egui::{self, Ui, Vec2};
use std::path::PathBuf;
use std::sync::mpsc;

fn native(title: &str, size: [f32; 2], resizable: bool, ts: &Settings) -> eframe::NativeOptions {
    theme::set_classic(ts.on("ClassicLook"));
    let icon = eframe::icon_data::from_png_bytes(super::ICON_PNG).ok();
    let mut vp = egui::ViewportBuilder::default()
        .with_title(title)
        .with_app_id("hatoba")
        .with_inner_size(size)
        .with_decorations(theme::classic())
        .with_transparent(true)
        .with_resizable(resizable);
    if let Some(i) = icon {
        vp = vp.with_icon(std::sync::Arc::new(i));
    }
    eframe::NativeOptions { viewport: vp, ..Default::default() }
}

fn setup(cc: &eframe::CreationContext<'_>, ts: &Settings) -> theme::Palette {
    crate::i18n::init(ts);
    let (family, _) = super::term_font(ts);
    fonts::install(&cc.egui_ctx, &family, &ts.font("DlgFont").map(|f| f.name).unwrap_or_default());
    let (fg, bg) = ts.color_pair("VTColor");
    let p = theme::Palette::for_term(fg, bg);
    theme::apply(&cc.egui_ctx, &p);
    p
}

// ------------------------------------------------------------------- keycode

struct KeyCodeApp {
    p: theme::Palette,
    last: Option<(u16, String)>,
}

impl eframe::App for KeyCodeApp {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _f: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Ok(mut q) = egui_winit::RAW_KEYS.lock() {
            let (shift, ctrl, alt) = ctx.input(|i| (i.modifiers.shift, i.modifiers.ctrl, i.modifiers.alt));
            for k in q.drain(..) {
                let Some(code) = k.code else { continue };
                if !k.pressed || crate::keyboard::is_modifier(code) {
                    continue;
                }
                let mut scan = crate::keyboard::scan_code(code);
                if scan == 0 {
                    continue;
                }
                // modifier bits as KEYBOARD.CNF counts them
                if shift {
                    scan |= 512;
                }
                if ctrl {
                    scan |= 1024;
                }
                if alt {
                    scan |= 2048;
                }
                self.last = Some((scan, format!("{code:?}")));
            }
        }
        let p = self.p;
        let close = frame::dialog_window(ui, &p, "Hatoba key codes", None, false, |ui| {
            ui.add_space(14.0);
            ui.vertical_centered(|ui| match &self.last {
                Some((scan, name)) => {
                    ui.label(egui::RichText::new(format!("Key code is {scan}.")).size(22.0));
                    ui.label(w::dim(name.clone(), &p));
                }
                None => {
                    ui.label(egui::RichText::new("Push any key.").size(22.0));
                    ui.label(w::dim("The number is what KEYBOARD.CNF expects.", &p));
                }
            });
        });
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

pub fn run_keycode(ts: Settings) -> i32 {
    let r = eframe::run_native(
        "Hatoba key codes",
        native("Hatoba key codes", [340.0, 150.0], false, &ts),
        Box::new(move |cc| {
            let p = setup(cc, &ts);
            Ok(Box::new(KeyCodeApp { p, last: None }))
        }),
    );
    r.is_err() as i32
}

// ---------------------------------------------------------------------- menu

/// One stored connection; the keys are those of ttpmenu's registry / INI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    /// 0 auto login, 1 macro, 2 command line only
    pub mode: i64,
    pub host: String,
    pub user: String,
    pub password: String,
    pub ssh: bool,
    pub keyfile: String,
    pub challenge: bool,
    pub agent: bool,
    pub option: String,
    pub login_prompt: String,
    pub passwd_prompt: String,
    pub macro_file: String,
    pub ini_file: String,
    pub log: String,
    pub startup: bool,
}

pub fn menu_path() -> PathBuf {
    crate::settings::config_dir().join("ttpmenu.ini")
}

pub fn load_entries(ini: &Ini) -> Vec<Entry> {
    ini.section_names()
        .into_iter()
        .filter(|s| s != "TTermMenu")
        .map(|name| {
            let g = |k: &str| ini.get(&name, k).unwrap_or("").to_owned();
            let on = |k: &str| ini.get(&name, k).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0) != 0;
            Entry {
                mode: g("Mode").parse().unwrap_or(0),
                host: g("HostName"),
                user: g("UserName"),
                password: crate::ttl::pw::decrypt(&g("Password")),
                ssh: on("TTSSH"),
                keyfile: g("PrivateKeyFile"),
                challenge: on("Challenge"),
                agent: on("Pageant"),
                option: g("Option"),
                login_prompt: g("LoginPrompt"),
                passwd_prompt: g("PasswdPrompt"),
                macro_file: g("MacroFile"),
                ini_file: g("InitFile"),
                log: g("Log"),
                startup: on("Startup"),
                name,
            }
        })
        .collect()
}

pub fn store_entries(ini: &mut Ini, entries: &[Entry]) {
    for s in ini.section_names() {
        if s != "TTermMenu" {
            ini.remove_section(&s);
        }
    }
    let mut seed = std::process::id() as u8;
    for e in entries {
        let n = &e.name;
        let b = |v: bool| if v { "1" } else { "0" };
        ini.set(n, "Mode", &e.mode.to_string());
        ini.set(n, "HostName", &e.host);
        ini.set(n, "UserFlag", b(!e.user.is_empty()));
        ini.set(n, "UserName", &e.user);
        ini.set(n, "PasswdFlag", b(!e.password.is_empty()));
        ini.set(
            n,
            "Password",
            &crate::ttl::pw::encrypt(&e.password, || {
                seed = seed.wrapping_mul(73).wrapping_add(41);
                seed
            }),
        );
        ini.set(n, "TTSSH", b(e.ssh));
        ini.set(n, "PrivateKeyFile", &e.keyfile);
        ini.set(n, "Challenge", b(e.challenge));
        ini.set(n, "Pageant", b(e.agent));
        ini.set(n, "Option", &e.option);
        ini.set(n, "LoginPrompt", &e.login_prompt);
        ini.set(n, "PasswdPrompt", &e.passwd_prompt);
        ini.set(n, "MacroFile", &e.macro_file);
        ini.set(n, "InitFile", &e.ini_file);
        ini.set(n, "Log", &e.log);
        ini.set(n, "Startup", b(e.startup));
    }
}

fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'#39'"))
}

/// Arguments for a new Tera Term window (and the login macro, if one is needed).
pub fn launch_args(e: &Entry) -> (Vec<String>, Option<String>) {
    let mut args: Vec<String> = Vec::new();
    let mut script = None;
    if !e.ini_file.is_empty() {
        args.push(format!("/F={}", e.ini_file));
    }
    if !e.log.is_empty() {
        args.push(format!("/L={}", e.log));
    }
    args.extend(crate::util::split_params(&e.option));
    match e.mode {
        1 => {
            args.push(format!("/M={}", e.macro_file));
        }
        2 => {}
        _ => {
            if e.ssh {
                args.insert(0, e.host.clone());
                args.push("/ssh".into());
                if !e.user.is_empty() {
                    args.push(format!("/user={}", e.user));
                }
                if e.agent {
                    args.push("/auth=pageant".into());
                } else if e.challenge {
                    args.push("/auth=challenge".into());
                } else if !e.keyfile.is_empty() {
                    args.push("/auth=publickey".into());
                    args.push(format!("/keyfile={}", e.keyfile));
                } else if !e.password.is_empty() {
                    args.push("/auth=password".into());
                }
                // the password travels in the macro file, not on the command line
                if !e.password.is_empty() && !e.agent {
                    script = Some(
                        format!(
                            "p = {}\nsprintf2 c '%s /passwd=\"%s\"' {} p\nconnect c\n",
                            q(&e.password),
                            q(&args.join(" "))
                        ),
                    );
                    args.clear();
                }
            } else {
                let login = if e.login_prompt.is_empty() { "login:" } else { &e.login_prompt };
                let pass = if e.passwd_prompt.is_empty() { "Password:" } else { &e.passwd_prompt };
                let mut m = format!("connect {}\nif result <> 2 end\n", q(&format!("{} /nossh {}", e.host, args.join(" "))));
                if !e.user.is_empty() {
                    m.push_str(&format!("wait {}\nsendln {}\n", q(login), q(&e.user)));
                    if !e.password.is_empty() {
                        m.push_str(&format!("wait {}\nsendln {}\n", q(pass), q(&e.password)));
                    }
                    script = Some(m);
                    args.clear();
                } else {
                    args.insert(0, e.host.clone());
                    args.push("/nossh".into());
                }
            }
        }
    }
    (args, script)
}

pub fn launch(e: &Entry) -> std::io::Result<()> {
    let (mut args, script) = launch_args(e);
    if let Some(text) = script {
        use std::os::unix::fs::OpenOptionsExt;
        let path = crate::settings::runtime_dir().join(format!("ttpmenu-{}-{}.ttl", std::process::id(), e.name.len()));
        let _ = std::fs::remove_file(&path);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        use std::io::Write;
        // the macro removes itself: it holds a password
        writeln!(f, "filedelete {}", q(&path.to_string_lossy()))?;
        f.write_all(text.as_bytes())?;
        args.push(format!("/M={}", path.display()));
    }
    crate::util::spawn_self("hatoba", &args)
}

enum TrayMsg {
    Launch(usize),
    Show,
    Quit,
}

#[cfg(target_os = "linux")]
mod tray {
    use super::TrayMsg;
    use std::sync::mpsc::Sender;

    pub struct Tray {
        pub names: Vec<String>,
        pub tx: Sender<TrayMsg>,
        pub wake: Box<dyn Fn() + Send + Sync>,
        pub icon: Vec<ksni::Icon>,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "hatoba-menu".into()
        }

        fn title(&self) -> String {
            "Hatoba Menu".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.icon.clone()
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.tx.send(TrayMsg::Show);
            (self.wake)();
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::StandardItem;
            let mut v: Vec<ksni::MenuItem<Self>> = self
                .names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    StandardItem {
                        label: n.clone(),
                        activate: Box::new(move |t: &mut Self| {
                            let _ = t.tx.send(TrayMsg::Launch(i));
                            (t.wake)();
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect();
            v.push(ksni::MenuItem::Separator);
            for (label, quit) in [("List Configuration...", false), ("Exit", true)] {
                v.push(
                    StandardItem {
                        label: label.into(),
                        activate: Box::new(move |t: &mut Self| {
                            let _ = t.tx.send(if quit { TrayMsg::Quit } else { TrayMsg::Show });
                            (t.wake)();
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            v
        }
    }

    pub type Handle = ksni::blocking::Handle<Tray>;

    pub fn spawn(names: Vec<String>, tx: Sender<TrayMsg>, wake: Box<dyn Fn() + Send + Sync>) -> Option<Handle> {
        use ksni::blocking::TrayMethods;
        let icon = image::load_from_memory(crate::gui::ICON_PNG)
            .ok()
            .map(|i| {
                let i = i.resize(32, 32, image::imageops::FilterType::Lanczos3).to_rgba8();
                // ARGB32, network byte order
                let data = i.pixels().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
                vec![ksni::Icon { width: i.width() as i32, height: i.height() as i32, data }]
            })
            .unwrap_or_default();
        Tray { names, tx, wake, icon }.spawn().ok()
    }
}

struct MenuApp {
    p: theme::Palette,
    ini: Ini,
    entries: Vec<Entry>,
    sel: usize,
    edit: Entry,
    msg: String,
    rx: mpsc::Receiver<TrayMsg>,
    #[cfg(target_os = "linux")]
    tray: Option<tray::Handle>,
    has_tray: bool,
}

impl MenuApp {
    fn save(&mut self) {
        store_entries(&mut self.ini, &self.entries);
        let path = menu_path();
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = self.ini.save(&path) {
            self.msg = format!("{}: {e}", path.display());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        #[cfg(target_os = "linux")]
        if let Some(t) = &self.tray {
            let names: Vec<String> = self.entries.iter().map(|e| e.name.clone()).collect();
            t.update(move |t| t.names = names);
        }
    }

    fn start(&mut self, i: usize) {
        if let Some(e) = self.entries.get(i) {
            if let Err(err) = launch(e) {
                self.msg = format!("Cannot start Hatoba: {err}");
            }
        }
    }

    fn form(&mut self, ui: &mut Ui) {
        let p = self.p;
        let e = &mut self.edit;
        let lw = 120.0;
        w::row(ui, "Name", lw, |ui| {
            w::text_field(ui, &mut e.name, 250.0);
        });
        ui.horizontal(|ui| {
            w::radio(ui, &p, &mut e.mode, 0, "Auto login");
            w::radio(ui, &p, &mut e.mode, 1, "Macro");
            w::radio(ui, &p, &mut e.mode, 2, "Direct start");
        });
        ui.add_enabled_ui(e.mode == 0, |ui| {
            w::row(ui, "Host name", lw, |ui| {
                w::text_field(ui, &mut e.host, 250.0);
            });
            w::row(ui, "User name", lw, |ui| {
                w::text_field(ui, &mut e.user, 250.0);
            });
            w::row(ui, "Password", lw, |ui| {
                w::password_field(ui, &mut e.password, 250.0);
            });
            ui.horizontal(|ui| {
                w::checkbox(ui, &p, &mut e.ssh, "Use SSH");
                ui.add_enabled_ui(e.ssh, |ui| {
                    w::checkbox(ui, &p, &mut e.challenge, "Challenge");
                    w::checkbox(ui, &p, &mut e.agent, "Agent");
                });
            });
            ui.add_enabled_ui(e.ssh, |ui| {
                w::row(ui, "Private key file", lw, |ui| {
                    w::text_field(ui, &mut e.keyfile, 250.0);
                });
            });
            ui.add_enabled_ui(!e.ssh, |ui| {
                w::row(ui, "Login prompt", lw, |ui| {
                    w::text_field(ui, &mut e.login_prompt, 120.0);
                    w::text_field(ui, &mut e.passwd_prompt, 120.0);
                });
            });
        });
        ui.add_enabled_ui(e.mode == 1, |ui| {
            w::row(ui, "Macro file", lw, |ui| {
                w::text_field(ui, &mut e.macro_file, 250.0);
            });
        });
        w::row(ui, "Options", lw, |ui| {
            w::text_field(ui, &mut e.option, 250.0);
        });
        w::row(ui, "Setup file (INI)", lw, |ui| {
            w::text_field(ui, &mut e.ini_file, 250.0);
        });
        w::row(ui, "Log file", lw, |ui| {
            w::text_field(ui, &mut e.log, 250.0);
        });
        w::checkbox(ui, &p, &mut e.startup, "Start when the menu starts");
    }
}

impl eframe::App for MenuApp {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _f: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                TrayMsg::Launch(i) => self.start(i),
                TrayMsg::Show => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayMsg::Quit => std::process::exit(0),
            }
        }
        let p = self.p;
        let mut hide = false;
        let closed = frame::dialog_window(ui, &p, "Hatoba Menu", None, false, |ui| {
            ui.columns(2, |c| {
                let ui = &mut c[0];
                ui.label("List item");
                let mut start = None;
                w::list_frame(ui, &p, "menu-list", 330.0, |ui| {
                    for (i, e) in self.entries.iter().enumerate() {
                        let r = w::list_item(ui, &p, i == self.sel, &e.name);
                        if r.clicked() {
                            self.sel = i;
                            self.edit = e.clone();
                        }
                        if r.double_clicked() {
                            start = Some(i);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if w::small_button(ui, "▲").clicked() && self.sel > 0 && self.sel < self.entries.len() {
                        self.entries.swap(self.sel, self.sel - 1);
                        self.sel -= 1;
                        self.save();
                    }
                    if w::small_button(ui, "▼").clicked() && self.sel + 1 < self.entries.len() {
                        self.entries.swap(self.sel, self.sel + 1);
                        self.sel += 1;
                        self.save();
                    }
                    if w::small_button(ui, "Delete").clicked() && self.sel < self.entries.len() {
                        self.entries.remove(self.sel);
                        self.sel = self.sel.min(self.entries.len().saturating_sub(1));
                        self.save();
                    }
                    if w::primary_button(ui, &p, "Connect", self.sel < self.entries.len()).clicked() {
                        start = Some(self.sel);
                    }
                });
                if let Some(i) = start {
                    self.start(i);
                }
                let ui = &mut c[1];
                self.form(ui);
            });
            if !self.msg.is_empty() {
                ui.colored_label(p.danger, &self.msg);
            }
            w::button_row(ui, |ui| {
                if self.has_tray && w::button(ui, "Hide to tray").clicked() {
                    hide = true;
                }
                let name = self.edit.name.trim().to_owned();
                let valid = !name.is_empty() && name != "TTermMenu";
                if w::primary_button(ui, &p, "Add / Update", valid).clicked() {
                    self.edit.name = name.clone();
                    match self.entries.iter().position(|e| e.name == name) {
                        Some(i) => {
                            self.entries[i] = self.edit.clone();
                            self.sel = i;
                        }
                        None => {
                            self.entries.push(self.edit.clone());
                            self.sel = self.entries.len() - 1;
                        }
                    }
                    self.msg.clear();
                    self.save();
                }
            });
        });
        if closed || hide {
            if self.has_tray {
                // the menu lives on in the tray, as on Windows
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

pub fn run_menu(ts: Settings) -> i32 {
    let ini = Ini::load(&menu_path()).unwrap_or_default();
    let entries = load_entries(&ini);
    for e in entries.iter().filter(|e| e.startup) {
        let _ = launch(e);
    }
    let r = eframe::run_native(
        "Hatoba Menu",
        native("Hatoba Menu", [800.0, 520.0], false, &ts),
        Box::new(move |cc| {
            let p = setup(cc, &ts);
            let (tx, rx) = mpsc::channel();
            let _ = &tx;
            #[cfg(target_os = "linux")]
            let tray = {
                let ctx = cc.egui_ctx.clone();
                tray::spawn(entries.iter().map(|e| e.name.clone()).collect(), tx, Box::new(move || ctx.request_repaint()))
            };
            #[cfg(target_os = "linux")]
            let has_tray = tray.is_some();
            #[cfg(not(target_os = "linux"))]
            let has_tray = false;
            let edit = entries.first().cloned().unwrap_or_default();
            Ok(Box::new(MenuApp {
                p,
                ini,
                entries,
                sel: 0,
                edit,
                msg: String::new(),
                rx,
                #[cfg(target_os = "linux")]
                tray,
                has_tray,
            }))
        }),
    );
    r.is_err() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_round_trip() {
        let mut ini = Ini::default();
        let e = Entry {
            name: "server one".into(),
            host: "example.org".into(),
            user: "alice".into(),
            password: "s3cret".into(),
            ssh: true,
            startup: true,
            ..Entry::default()
        };
        let e2 = Entry { name: "serial".into(), mode: 2, option: "/C=1 /BAUD=115200".into(), ..Entry::default() };
        store_entries(&mut ini, &[e.clone(), e2.clone()]);
        assert!(!ini.to_text().contains("s3cret"));
        assert_eq!(load_entries(&Ini::parse(&ini.to_text())), [e, e2]);
    }

    #[test]
    fn launch_command_lines() {
        let direct = Entry { name: "x".into(), mode: 2, option: "/C=1 /BAUD=9600".into(), ..Entry::default() };
        assert_eq!(launch_args(&direct), (vec!["/C=1".to_owned(), "/BAUD=9600".to_owned()], None));
        let key = Entry { name: "k".into(), host: "h:2222".into(), user: "u".into(), ssh: true, keyfile: "/k/id".into(), ..Entry::default() };
        assert_eq!(launch_args(&key).0, ["h:2222", "/ssh", "/user=u", "/auth=publickey", "/keyfile=/k/id"]);
        let telnet = Entry { name: "t".into(), host: "h".into(), user: "u".into(), password: "p'w".into(), ..Entry::default() };
        let (args, script) = launch_args(&telnet);
        assert!(args.is_empty());
        let s = script.unwrap();
        assert!(s.contains("connect 'h /nossh '") && s.contains("wait 'login:'") && s.contains("sendln 'p'#39'w'"), "{s}");
        let pw = Entry { name: "p".into(), host: "h".into(), user: "u".into(), password: "pw".into(), ssh: true, ..Entry::default() };
        let (args, script) = launch_args(&pw);
        assert!(args.is_empty());
        let s = script.unwrap();
        assert!(s.contains("p = 'pw'") && s.contains("/auth=password") && s.contains("connect c"), "{s}");
    }
}
