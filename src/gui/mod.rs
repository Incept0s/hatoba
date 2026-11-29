//! The VT window (vtwin.cpp): window frame, menus, keyboard handling and
//! the glue between the session and the dialogs.

pub mod boxdraw;
pub mod dialogs;
pub mod fonts;
pub mod frame;
pub mod menu;
pub mod termview;
pub mod theme;
pub mod tools;
pub mod widgets;

use crate::cmd::Cmd;
use crate::cmdline::Launch;
use crate::comm::Target;
use crate::i18n::{self, t};
use crate::keyboard::{self, KbState, KeyAction, KeyMap, Meta8Bit, MetaMode, Mods};
use crate::session::{Session, State, UiEvent};
use crate::settings::{FontSpec, Settings};
use crate::term::{Beep, WinOp};
use dialogs::Dialog;
use eframe::egui::{self, CornerRadius, Rect, Stroke, Ui, Vec2, ViewportCommand};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use termview::{TermView, ViewAction, ViewCfg};
use theme::Palette;
use winit::keyboard::KeyCode;

pub const ICON_PNG: &[u8] = include_bytes!("../../assets/icons/hatoba.png");
pub const MENU_BAR_HEIGHT: f32 = 26.0;
const DEFAULT_FONT_SIZE: f32 = 15.0;

/// A file dialog running on its own thread.
struct Pick {
    rx: mpsc::Receiver<Vec<PathBuf>>,
    done: Box<dyn FnOnce(&mut App, Vec<PathBuf>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    Open,
    OpenMany,
    Save,
    Folder,
}

pub struct Toast {
    pub title: String,
    pub text: String,
    pub warn: bool,
    pub until: Instant,
}

pub struct App {
    pub s: Session,
    pub view: TermView,
    pub palette: Palette,
    pub keymap: KeyMap,
    pub keymap_path: PathBuf,
    pub launch: Launch,
    pub icon: Option<egui::TextureHandle>,
    pub icon_data: Option<std::sync::Arc<egui::IconData>>,
    clipboard: Option<arboard::Clipboard>,
    mods: Mods,
    /// Modal dialogs, the last one on top.
    pub dialogs: Vec<Box<dyn Dialog>>,
    /// Windows that stay open next to the terminal (transfer progress...).
    pub tools: Vec<Box<dyn Dialog>>,
    pick: Option<Pick>,
    /// Window size we asked for and are waiting to get.
    wanted_size: Option<(Vec2, Instant)>,
    frames: u64,
    title: String,
    popup_at: Option<egui::Pos2>,
    close_confirmed: bool,
    pub toasts: Vec<Toast>,
    palette_key: (crate::settings::Rgb, crate::settings::Rgb, bool),
    pub menu_visible: bool,
    pub title_visible: bool,
    pub always_on_top: bool,
    last_focus: bool,
    resize_dir: Option<egui::ResizeDirection>,
    last_grid: (usize, usize),
    pub started: Instant,
    last_printer_data: Vec<u8>,
    pub exit_code: i32,
    last_area: Vec2,
    pub needs_refit: bool,
    /// Result of the last SCP transfer (for macros).
    pub scp_last: Option<bool>,
    /// Files waiting to be sent after the current one.
    pub send_queue: std::collections::VecDeque<(PathBuf, crate::xfer::start::SendFileOpts)>,
    /// Font chosen in the font dialog, applied at the start of the next frame.
    pub pending_font: Option<(String, f32)>,
    /// Background image / theme (BG section of the INI file).
    pub bg: crate::bgtheme::Background,
    /// The macro that is running, if any.
    pub macro_run: Option<crate::ttl::host::Running>,
    /// The desktop draws the window frame (original look).
    native_frame: bool,
    /// Greyed-out suggestions from the history of typed lines.
    pub suggest: crate::suggest::Suggest,
}

fn load_keymap(ts: &Settings, launch: &Launch) -> (KeyMap, PathBuf) {
    let path = launch
        .keyboard_cnf
        .clone()
        .unwrap_or_else(|| ts.path.with_file_name("KEYBOARD.CNF"));
    let km = KeyMap::load(&path).unwrap_or_else(|| KeyMap::parse(crate::settings::DEFAULT_KEYBOARD_CNF));
    (km, path)
}

pub fn term_font(ts: &Settings) -> (String, f32) {
    match ts.font("VTFont") {
        Some(f) => (f.name, f.size.clamp(6.0, 96.0)),
        None => (String::new(), DEFAULT_FONT_SIZE),
    }
}

fn ui_font(ts: &Settings) -> String {
    ts.font("DlgFont").map(|f| f.name).unwrap_or_default()
}

pub fn run(ts: Settings, launch: Launch) -> i32 {
    theme::set_classic(ts.on("ClassicLook"));
    let icon = eframe::icon_data::from_png_bytes(ICON_PNG).ok().map(std::sync::Arc::new);
    let (cols, rows) = ts.terminal_size();
    let (_, size) = term_font(&ts);
    // first guess; corrected once the font is measured
    let guess = Vec2::new(
        cols as f32 * (size * 0.6).round() + 2.0 * termview::PAD + termview::SCROLLBAR_W + 2.0,
        rows as f32 * (size * 1.25).round() + 2.0 * termview::PAD + frame::TITLE_BAR_HEIGHT + MENU_BAR_HEIGHT + 2.0,
    );
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Hatoba")
        .with_app_id("hatoba")
        .with_inner_size(guess)
        .with_min_inner_size([160.0, 90.0])
        .with_decorations(theme::classic() && !ts.on("HideTitle"))
        .with_transparent(true)
        .with_drag_and_drop(true)
        .with_visible(!launch.hide_window);
    let pos = ts.ints("VTPos");
    if pos.len() == 2 && pos[0] != i32::MIN as i64 && pos[1] != i32::MIN as i64 {
        viewport = viewport.with_position([pos[0] as f32, pos[1] as f32]);
    }
    if let Some(icon) = &icon {
        viewport = viewport.with_icon(icon.clone());
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let code = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
    let code2 = code.clone();
    let result = eframe::run_native(
        "hatoba",
        options,
        Box::new(move |cc| Ok(Box::new(Root(App::new(cc, ts, launch, icon), code2)))),
    );
    match result {
        Ok(()) => code.load(std::sync::atomic::Ordering::SeqCst),
        Err(e) => {
            eprintln!("hatoba: cannot open the window: {e}");
            1
        }
    }
}

struct Root(App, std::sync::Arc<std::sync::atomic::AtomicI32>);

impl eframe::App for Root {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // the rounded window corners stay see-through
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.0.frame(ui);
        self.1.store(self.0.exit_code, std::sync::atomic::Ordering::SeqCst);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.0.on_exit();
    }
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        ts: Settings,
        launch: Launch,
        icon_data: Option<std::sync::Arc<egui::IconData>>,
    ) -> Self {
        let ctx = cc.egui_ctx.clone();
        i18n::init(&ts);
        let (family, size) = term_font(&ts);
        let fonts = fonts::install(&ctx, &family, &ui_font(&ts));
        let (fg, bg) = ts.color_pair("VTColor");
        let palette = Palette::for_term(fg, bg);
        theme::apply(&ctx, &palette);
        let icon = image::load_from_memory(ICON_PNG).ok().map(|img| {
            let img = img.resize(64, 64, image::imageops::FilterType::Lanczos3).to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            ctx.load_texture(
                "icon",
                egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()),
                egui::TextureOptions::LINEAR,
            )
        });
        let wake_ctx = ctx.clone();
        let wake: crate::comm::Wake = std::sync::Arc::new(move || wake_ctx.request_repaint());
        let view = TermView::new(fonts, size, ViewCfg::from_settings(&ts));
        let (keymap, keymap_path) = load_keymap(&ts, &launch);
        let menu_visible = !ts.on("PopupMenu") && !ts.on("HideTitle");
        let title_visible = !ts.on("HideTitle");
        let suggest = crate::suggest::Suggest::load(&ts);
        let s = Session::new(ts, wake);
        let mut app = Self {
            s,
            view,
            palette,
            keymap,
            keymap_path,
            launch,
            icon,
            icon_data,
            clipboard: arboard::Clipboard::new().ok(),
            mods: Mods::default(),
            dialogs: Vec::new(),
            tools: Vec::new(),
            pick: None,
            wanted_size: None,
            frames: 0,
            title: String::new(),
            popup_at: None,
            close_confirmed: false,
            toasts: Vec::new(),
            palette_key: (fg, bg, false),
            menu_visible,
            title_visible,
            always_on_top: false,
            last_focus: true,
            resize_dir: None,
            last_grid: (0, 0),
            started: Instant::now(),
            last_printer_data: Vec::new(),
            exit_code: 0,
            last_area: Vec2::ZERO,
            needs_refit: false,
            scp_last: None,
            send_queue: std::collections::VecDeque::new(),
            pending_font: None,
            bg: crate::bgtheme::Background::default(),
            macro_run: None,
            native_frame: theme::classic() && title_visible,
            suggest,
        };
        app.bg = crate::bgtheme::Background::from_settings(&mut app.s.ts);
        if app.bg.theme.is_some() {
            app.s.apply_settings();
        }
        app.startup();
        app
    }

    fn startup(&mut self) {
        for e in std::mem::take(&mut self.launch.errors) {
            self.error_box(&e);
        }
        if let Some(target) = self.launch.target.clone() {
            self.connect(target);
        } else if self.s.ts.str("Port").eq_ignore_ascii_case("serial") && self.launch.macro_file.is_none() {
            // serial is the default port: open it right away as Windows does
            let dev = self.default_serial_device();
            if !dev.is_empty() && std::path::Path::new(&dev).exists() {
                self.connect(Target::Serial { device: dev });
            } else if self.s.ts.on("HostDialogOnStartup") {
                self.exec(Cmd::NewConnection);
            }
        } else if self.s.ts.on("HostDialogOnStartup") && self.launch.macro_file.is_none() {
            self.exec(Cmd::NewConnection);
        }
        if let Some(log) = self.launch.log_file.clone() {
            self.start_log(&log, None);
        }
        if let Some(m) = self.launch.macro_file.clone() {
            self.run_macro(Some(m));
        }
    }

    pub fn default_serial_device(&self) -> String {
        let named = self.s.ts.str("ComPortDevice").to_owned();
        if !named.is_empty() {
            return named;
        }
        crate::comm::serial::device_for_number(self.s.ts.int("ComPort").max(1) as u32)
    }

    fn on_exit(&mut self) {
        if self.s.ts.on("SaveVTWinPos") {
            let _ = self.s.ts.save();
        }
        self.s.log = None;
        self.s.disconnect();
        crate::ipc::shutdown();
    }

    // ------------------------------------------------------------- helpers

    pub fn ctx_title(&self) -> String {
        self.title.clone()
    }

    pub fn msg_box(&mut self, title: &str, text: &str, kind: dialogs::MsgKind) {
        self.dialogs
            .push(Box::new(dialogs::MessageDlg::new(title, text, kind)));
    }

    pub fn error_box(&mut self, text: &str) {
        self.msg_box(&t("MSG_TT_ERROR", "Hatoba: Error"), text, dialogs::MsgKind::Error);
    }

    pub fn notice_box(&mut self, text: &str) {
        self.msg_box(&t("MSG_TT_NOTICE", "Hatoba: Notice"), text, dialogs::MsgKind::Info);
    }

    pub fn confirm(&mut self, title: &str, text: &str, done: impl FnOnce(&mut App, bool) + 'static) {
        self.dialogs
            .push(Box::new(dialogs::ConfirmDlg::new(title, text, Box::new(done))));
    }

    pub fn toast(&mut self, title: &str, text: &str, warn: bool) {
        self.toasts.push(Toast {
            title: title.to_owned(),
            text: text.to_owned(),
            warn,
            until: Instant::now() + Duration::from_secs(6),
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// Open a native file dialog; `done` runs with the chosen path.
    pub fn pick(
        &mut self,
        kind: PickKind,
        title: &str,
        dir: Option<PathBuf>,
        name: Option<String>,
        filters: &[(&str, &[&str])],
        done: impl FnOnce(&mut App, PathBuf) + 'static,
    ) {
        self.pick_many(kind, title, dir, name, filters, move |app, mut v| {
            if !v.is_empty() {
                done(app, v.remove(0));
            }
        });
    }

    /// Like `pick`, for dialogs that may return several files.
    pub fn pick_many(
        &mut self,
        kind: PickKind,
        title: &str,
        dir: Option<PathBuf>,
        name: Option<String>,
        filters: &[(&str, &[&str])],
        done: impl FnOnce(&mut App, Vec<PathBuf>) + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let title = title.to_owned();
        let filters: Vec<(String, Vec<String>)> = filters
            .iter()
            .map(|(n, e)| (n.to_string(), e.iter().map(|x| x.to_string()).collect()))
            .collect();
        let wake = self.s.wake.clone();
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new().set_title(&title);
            if let Some(dir) = dir.filter(|d| d.is_dir()) {
                d = d.set_directory(dir);
            }
            if let Some(n) = name {
                d = d.set_file_name(n);
            }
            for (n, e) in &filters {
                d = d.add_filter(n, e);
            }
            let r: Vec<PathBuf> = match kind {
                PickKind::Open => d.pick_file().into_iter().collect(),
                PickKind::OpenMany => d.pick_files().unwrap_or_default(),
                PickKind::Save => d.save_file().into_iter().collect(),
                PickKind::Folder => d.pick_folder().into_iter().collect(),
            };
            let _ = tx.send(r);
            wake();
        });
        self.pick = Some(Pick {
            rx,
            done: Box::new(done),
        });
    }

    pub fn clipboard_text(&mut self) -> Option<String> {
        self.clipboard.as_mut()?.get_text().ok().filter(|s| !s.is_empty())
    }

    pub fn set_clipboard_image(&mut self, width: usize, height: usize, rgba: Vec<u8>) {
        if let Some(cb) = &mut self.clipboard {
            let _ = cb.set_image(arboard::ImageData { width, height, bytes: rgba.into() });
        }
    }

    pub fn set_clipboard(&mut self, text: &str) {
        if let Some(cb) = &mut self.clipboard {
            let _ = cb.set_text(text.to_owned());
            #[cfg(target_os = "linux")]
            {
                use arboard::{LinuxClipboardKind, SetExtLinux};
                let _ = cb.set().clipboard(LinuxClipboardKind::Primary).text(text.to_owned());
            }
        }
    }

    pub fn copy_selection(&mut self, table: bool) {
        if let Some(mut text) = self.view.selected_text(&self.s.term) {
            if table {
                text = termview::to_table(&text);
            }
            self.set_clipboard(&text);
        }
    }

    pub fn paste(&mut self, add_cr: bool) {
        let Some(text) = self.clipboard_text() else { return };
        self.paste_text(text, add_cr, true);
    }

    pub fn paste_text(&mut self, text: String, add_cr: bool, may_confirm: bool) {
        if self.s.conn.is_none() {
            return;
        }
        let multi = text.contains('\n') || text.contains('\r');
        let confirm = may_confirm && self.s.ts.on("ConfirmChangePaste") && multi;
        if confirm {
            self.dialogs.push(Box::new(dialogs::ClipboardDlg::new(text, add_cr)));
        } else {
            self.view.scroll_to_bottom();
            if multi || add_cr {
                self.suggest.reset();
            } else {
                self.suggest.key(&self.s.term, None);
            }
            self.s.paste(&text, add_cr);
        }
    }

    pub fn connect(&mut self, target: Target) {
        let mut opts = self.s.options();
        opts.ip_version = self.launch.ip_version;
        if let Some(p) = &self.launch.proxy {
            opts.proxy = p.clone();
        }
        let l = &self.launch;
        let o = &mut opts.ssh;
        if let Some(u) = &l.ssh_user {
            o.user = u.clone();
        }
        if let Some(pw) = &l.ssh_password {
            o.password = Some(pw.clone());
        } else if let Some(pw) = l.password_fd.and_then(crate::ipc::read_password_fd) {
            // handed over by "Duplicate session"
            o.password = Some(pw);
        }
        if let Some(a) = l.ssh_auth {
            o.auth = a;
            o.auto_login = true;
        }
        if let Some(k) = &l.ssh_keyfile {
            o.keyfile = k.clone();
        }
        o.ask4passwd = l.ssh_ask4passwd;
        if !l.ssh_forwards.is_empty() {
            o.forwards = l.ssh_forwards.clone();
        }
        if let Some(a) = l.ssh_agent {
            o.forward_agent = a;
        }
        if let Some(c) = l.ssh_compress {
            o.compression_level = c;
            if c > 0 {
                o.compression = vec!["zlib@openssh.com".into(), "zlib".into(), "none".into()];
            }
        }
        o.no_security_warning = l.ssh_no_warning;
        self.s.connect_with(target, Some(opts));
        self.view.scroll_to_bottom();
    }

    pub fn start_log(&mut self, path: &std::path::Path, opts: Option<crate::filelog::LogOptions>) -> bool {
        let opts = opts.unwrap_or_else(|| crate::filelog::LogOptions::from_settings(&self.s.ts));
        match crate::filelog::Logger::open(path, opts, self.s.connected_at) {
            Ok(mut l) => {
                if self.s.ts.on("LogIncludeScreenBuffer") {
                    let mut text = String::new();
                    for i in 0..self.s.term.total_lines() {
                        if let Some(line) = self.s.term.line(i) {
                            text.push_str(&line.text(0, usize::MAX, true));
                            text.push('\n');
                        }
                    }
                    l.write_screen(&text);
                }
                self.s.log = Some(l);
                self.s.apply_settings();
                true
            }
            Err(e) => {
                self.msg_box(
                    &t("MSG_TT_FILE_OPEN_ERROR", "Hatoba: File open error"),
                    &e,
                    dialogs::MsgKind::Error,
                );
                false
            }
        }
    }

    /// Settings were edited: bring everything in line.
    pub fn settings_changed(&mut self, ctx: &egui::Context) {
        self.bg.sync(&mut self.s.ts);
        self.suggest.apply_settings(&self.s.ts);
        self.s.apply_settings();
        self.view.cfg = ViewCfg::from_settings(&self.s.ts);
        let (family, size) = term_font(&self.s.ts);
        let ui_family = ui_font(&self.s.ts);
        if family != self.view.fonts.family && !(family.is_empty()) || size != self.view.font_size {
            self.view.fonts = fonts::install(ctx, &family, &ui_family);
            self.view.font_size = size;
        }
        self.view.remeasure();
        self.view.measure(ctx);
        self.menu_visible = !self.s.ts.on("PopupMenu") && !self.s.ts.on("HideTitle");
        self.title_visible = !self.s.ts.on("HideTitle");
        self.fit_window(ctx);
        i18n::init(&self.s.ts);
    }

    pub fn set_font(&mut self, ctx: &egui::Context, family: &str, size: f32) {
        let spec = FontSpec {
            name: if family.is_empty() { self.view.fonts.family.clone() } else { family.to_owned() },
            size,
            charset: 1,
        };
        self.s.ts.set("VTFont", spec.to_ini());
        let ui_family = ui_font(&self.s.ts);
        self.view.fonts = fonts::install(ctx, &spec.name, &ui_family);
        self.view.font_size = size.clamp(6.0, 96.0);
        self.view.remeasure();
        self.view.measure(ctx);
        self.fit_window(ctx);
    }

    /// The title bar is ours to draw (themed look, title not hidden).
    fn own_title_bar(&self) -> bool {
        self.title_visible && !theme::classic()
    }

    /// Follow `ClassicLook`: switch between the themed and the original look.
    fn sync_look(&mut self, ctx: &egui::Context) {
        let want = self.s.ts.on("ClassicLook");
        let native = want && self.title_visible;
        if want == theme::classic() && native == self.native_frame {
            return;
        }
        theme::set_classic(want);
        self.native_frame = native;
        ctx.send_viewport_cmd(ViewportCommand::Decorations(native));
        let c = &self.s.term.colors;
        let (fg, bg) = if self.s.term.reverse_video { (c.bg, c.fg) } else { (c.fg, c.bg) };
        self.palette = Palette::for_term(fg, bg);
        theme::apply(ctx, &self.palette);
        self.fit_window(ctx);
    }

    fn chrome_size(&self, maximized: bool) -> Vec2 {
        let border = if maximized || theme::classic() { 0.0 } else { 1.0 };
        Vec2::new(
            2.0 * border,
            2.0 * border
                + if self.own_title_bar() { frame::TITLE_BAR_HEIGHT } else { 0.0 }
                + if self.menu_visible { MENU_BAR_HEIGHT } else { 0.0 },
        )
    }

    /// Resize the window so that it shows exactly the terminal's size.
    pub fn fit_window(&mut self, ctx: &egui::Context) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if maximized {
            return;
        }
        let rows = self.s.term.visible_rows();
        let size = self.view.area_for(self.s.term.cols, rows) + self.chrome_size(false);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        self.wanted_size = Some((size, Instant::now() + Duration::from_millis(700)));
    }

    fn sync_palette(&mut self, ctx: &egui::Context) {
        let c = &self.s.term.colors;
        let key = (c.fg, c.bg, self.s.term.reverse_video);
        if key != self.palette_key {
            self.palette_key = key;
            let (fg, bg) = if key.2 { (c.bg, c.fg) } else { (c.fg, c.bg) };
            self.palette = Palette::for_term(fg, bg);
            theme::apply(ctx, &self.palette);
        }
    }

    pub fn key_state(&self) -> KbState {
        self.kb_state()
    }

    fn kb_state(&self) -> KbState {
        let ts = &self.s.ts;
        let term = &self.s.term;
        KbState {
            appl_keypad: term.appl_keypad && !ts.on("DisableAppKeypad"),
            appl_cursor: term.appl_cursor && !ts.on("DisableAppCursor"),
            appl_escape: term.appl_escape,
            send_8bit: term.send_8bit,
            bs_is_bs: term
                .bs_key_bs
                .unwrap_or_else(|| !ts.str("BSKey").eq_ignore_ascii_case("DEL")),
            del_is_del: ts.on("DeleteKey"),
            strict: ts.on("StrictKeyMapping"),
            meta: match ts.str("MetaKey").to_ascii_lowercase().as_str() {
                "on" => MetaMode::On,
                "left" => MetaMode::Left,
                "right" => MetaMode::Right,
                _ => MetaMode::Off,
            },
            meta_8bit: match ts.str("Meta8Bit").to_ascii_lowercase().as_str() {
                "raw" => Meta8Bit::Raw,
                "text" => Meta8Bit::Text,
                _ => Meta8Bit::Off,
            },
            udk: term.udk.clone(),
        }
    }

    // ------------------------------------------------------------ keyboard

    fn handle_keys(&mut self, ctx: &egui::Context, active: bool) {
        let raw: Vec<egui_winit::RawKey> = match egui_winit::RAW_KEYS.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => return,
        };
        let egui_mods = ctx.input(|i| i.modifiers);
        self.mods.shift = egui_mods.shift;
        self.mods.ctrl = egui_mods.ctrl;
        self.mods.alt = egui_mods.alt;
        if !egui_mods.alt {
            self.mods.alt_left = false;
            self.mods.alt_right = false;
        }
        let mut ime_text = String::new();
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Ime(egui::ImeEvent::Commit(s)) => ime_text.push_str(s),
                    egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => self.view.preedit = text.clone(),
                    egui::Event::Ime(egui::ImeEvent::Disabled) => self.view.preedit.clear(),
                    _ => {}
                }
            }
        });
        for k in raw {
            if k.viewport != egui::ViewportId::ROOT {
                continue;
            }
            match k.code {
                Some(KeyCode::AltLeft) => self.mods.alt_left = k.pressed,
                Some(KeyCode::AltRight) => self.mods.alt_right = k.pressed,
                _ => {}
            }
            if !k.pressed || !active {
                continue;
            }
            if k.repeat && !self.s.term.auto_repeat {
                continue;
            }
            self.key_down(ctx, &k);
        }
        if active && !ime_text.is_empty() {
            self.view.preedit.clear();
            self.type_text(&ime_text);
        }
    }

    /// Tell the suggestion engine about a key that goes to the host.
    fn suggest_key(&mut self, bytes: &[u8], text: bool) {
        let term = &self.s.term;
        match bytes {
            b"\r" | b"\n" | b"\r\n" => self.suggest.enter(term),
            // Ctrl+C, Ctrl+D, Ctrl+Z: the line is gone
            [3] | [4] | [26] => self.suggest.reset(),
            [8] | [127] => self.suggest.backspace(term),
            _ => {
                let printable = text.then(|| std::str::from_utf8(bytes).ok()).flatten();
                let plain = printable.filter(|t| !t.chars().any(|c| c.is_control()));
                self.suggest.key(term, plain);
            }
        }
    }

    fn type_text(&mut self, text: &str) {
        if crate::plugins::ttyplay_key(text.as_bytes()) || crate::plugins::view_mode(self) {
            return;
        }
        if self.s.keyboard_locked || !self.s.term.keyb_enabled {
            return;
        }
        crate::plugins::key_typed();
        self.suggest.key(&self.s.term, Some(text));
        self.view.scroll_to_bottom();
        self.view.reset_blink();
        self.s.send_text(text);
    }

    fn key_down(&mut self, ctx: &egui::Context, k: &egui_winit::RawKey) {
        let m = self.mods;
        let st = self.kb_state();
        let Some(code) = k.code else {
            if let Some(tx) = &k.text {
                self.type_text(tx);
            }
            return;
        };
        if keyboard::is_modifier(code) {
            return;
        }
        // debug mode: Shift+Esc steps through the display modes
        if self.s.ts.on("Debug") && code == KeyCode::Escape && m.shift {
            self.s.term.debug_mode = (self.s.term.debug_mode + 1) % 4;
            return;
        }
        // accelerators of the menu (Alt+letter) unless Alt is the Meta key
        if m.alt && !m.ctrl && !st.meta_active(m) {
            if let Some(cmd) = self.accelerator(code) {
                self.exec_ctx(ctx, cmd);
                return;
            }
            if menu::open_by_mnemonic(ctx, code) {
                return;
            }
        }
        // Right / End take the greyed-out suggestion, Ctrl+Right one word of it
        if matches!(code, KeyCode::ArrowRight | KeyCode::End) && !m.shift && !m.alt && self.s.is_connected() {
            if let Some(sug) = self.suggest.suggestion(&self.s.term) {
                let part = if m.ctrl && code == KeyCode::ArrowRight {
                    crate::suggest::Suggest::first_word(&sug).to_owned()
                } else {
                    sug
                };
                self.suggest.key(&self.s.term, Some(&part));
                self.view.scroll_to_bottom();
                self.s.send_text(&part);
                return;
            }
        }
        match st.key_down(code, m, &self.keymap) {
            KeyAction::Send { bytes, text } => {
                if crate::plugins::ttyplay_key(&bytes) || crate::plugins::view_mode(self) {
                    return;
                }
                if self.s.keyboard_locked || !self.s.term.keyb_enabled {
                    return;
                }
                crate::plugins::key_typed();
                self.suggest_key(&bytes, text);
                self.view.scroll_to_bottom();
                self.view.reset_blink();
                if text {
                    self.s.send_text(&String::from_utf8_lossy(&bytes));
                } else {
                    self.s.send_bytes(&bytes);
                }
            }
            KeyAction::Command(id) => self.key_command(ctx, id),
            KeyAction::Macro(file) => self.run_macro(Some(file)),
            KeyAction::Menu(id) => {
                if let Some(cmd) = Cmd::from_id(id) {
                    self.exec_ctx(ctx, cmd);
                }
            }
            KeyAction::None => {
                if self.s.keyboard_locked || !self.s.term.keyb_enabled {
                    return;
                }
                // ordinary keys: what the key types, with Ctrl and Meta applied
                let ch = match &k.logical {
                    winit::keyboard::Key::Character(s) => s.chars().next(),
                    _ => None,
                };
                let meta = st.meta_active(m);
                if m.ctrl && !(m.alt && !meta) {
                    if let Some(b) = ch.and_then(keyboard::control_char) {
                        self.view.scroll_to_bottom();
                        self.view.reset_blink();
                        if meta {
                            if let KeyAction::Send { bytes, .. } = st.apply_meta(b, false) {
                                self.s.send_bytes(&bytes);
                            }
                        } else {
                            self.s.send_bytes(&[b]);
                        }
                        return;
                    }
                }
                let Some(text) = k.text.clone().filter(|s| !s.is_empty()) else { return };
                if m.alt && !meta && cfg!(not(target_os = "macos")) {
                    // Alt without a binding does nothing, as on Windows
                    return;
                }
                if meta {
                    let b = text.as_bytes();
                    if b.len() == 1 {
                        if let KeyAction::Send { bytes, text } = st.apply_meta(b[0], true) {
                            self.view.scroll_to_bottom();
                            if text && bytes.len() == 2 {
                                self.s.send_bytes(&bytes);
                            } else {
                                self.s.send_bytes(&bytes);
                            }
                        }
                        return;
                    }
                    self.s.send_bytes(&[0x1B]);
                }
                self.type_text(&text);
            }
        }
    }

    fn accelerator(&self, code: KeyCode) -> Option<Cmd> {
        let ts = &self.s.ts;
        Some(match code {
            KeyCode::KeyN if ts.on("AcceleratorNewConnection") => Cmd::NewConnection,
            KeyCode::KeyD if !ts.on("DisableAcceleratorDuplicateSession") => Cmd::Duplicate,
            KeyCode::KeyG if ts.on("AcceleratorCygwinConnection") => Cmd::LocalShell,
            KeyCode::KeyC => Cmd::Copy,
            KeyCode::KeyV => Cmd::Paste,
            KeyCode::KeyR => Cmd::PasteCr,
            KeyCode::KeyI => Cmd::Disconnect,
            KeyCode::KeyQ => Cmd::Exit,
            KeyCode::KeyT => Cmd::AreYouThere,
            KeyCode::KeyB if !ts.on("DisableAcceleratorSendBreak") => Cmd::SendBreak,
            KeyCode::KeyP => Cmd::Print,
            KeyCode::KeyL => Cmd::ThemeNext,
            _ => return None,
        })
    }

    fn key_command(&mut self, ctx: &egui::Context, id: u16) {
        use keyboard::*;
        let page = self.s.term.rows.saturating_sub(1).max(1) as isize;
        match id {
            ID_CMD_EDIT_COPY => self.exec_ctx(ctx, Cmd::Copy),
            ID_CMD_EDIT_PASTE => self.exec_ctx(ctx, Cmd::Paste),
            ID_CMD_EDIT_PASTE_CR => self.exec_ctx(ctx, Cmd::PasteCr),
            ID_CMD_EDIT_CLS => self.exec_ctx(ctx, Cmd::ClearScreen),
            ID_CMD_EDIT_CLB => self.exec_ctx(ctx, Cmd::ClearBuffer),
            ID_CMD_OPEN_TEK => self.exec_ctx(ctx, Cmd::OpenTek),
            ID_CMD_CLOSE_TEK => self.exec_ctx(ctx, Cmd::CloseTek),
            ID_CMD_LINE_UP => self.view.scroll_lines(&self.s.term, 1),
            ID_CMD_LINE_DOWN => self.view.scroll_lines(&self.s.term, -1),
            ID_CMD_PAGE_UP => self.view.scroll_lines(&self.s.term, page),
            ID_CMD_PAGE_DOWN => self.view.scroll_lines(&self.s.term, -page),
            ID_CMD_BUFF_TOP => self.view.scroll_to_top(&self.s.term),
            ID_CMD_BUFF_BOTTOM => self.view.scroll_to_bottom(),
            ID_CMD_NEXT_WIN | ID_CMD_NEXT_SWIN => crate::ipc::activate_neighbour(1),
            ID_CMD_PREV_WIN | ID_CMD_PREV_SWIN => crate::ipc::activate_neighbour(-1),
            ID_CMD_LOCAL_ECHO => self.s.local_echo = !self.s.local_echo,
            ID_CMD_SCROLL_LOCK => self.view.scroll_locked = !self.view.scroll_locked,
            ID_BREAK => self.exec_ctx(ctx, Cmd::SendBreak),
            ID_PRINT => self.exec_ctx(ctx, Cmd::Print),
            ID_HOLD => self.view.scroll_locked = !self.view.scroll_locked,
            _ => {}
        }
    }

    // -------------------------------------------------------------- events

    fn handle_events(&mut self, ctx: &egui::Context) {
        let events = self.s.poll();
        for ev in events {
            match ev {
                UiEvent::Bell(kind) => self.bell(kind),
                UiEvent::Title => {}
                UiEvent::Resized => self.fit_window(ctx),
                UiEvent::Window(op) => self.window_op(ctx, op),
                UiEvent::ClipboardSet(text) => self.set_clipboard(&text),
                UiEvent::ClipboardGet { prefix, suffix } => {
                    let text = self.clipboard_text().unwrap_or_default();
                    let mut out = prefix;
                    out.extend_from_slice(crate::term::b64encode(text.as_bytes()).as_bytes());
                    out.extend_from_slice(&suffix);
                    self.s.send_raw(&out);
                }
                UiEvent::Notice { title, text, warn } => self.toast(&title, &text, warn),
                UiEvent::Prompt(p) => dialogs::ssh::open_prompt(self, p),
                UiEvent::Connected => self.on_connected(),
                UiEvent::Closed(err) => self.on_closed(ctx, err),
                UiEvent::EnterTek => self.exec_ctx(ctx, Cmd::OpenTek),
                UiEvent::PrintScreen { region_only } => {
                    let text = if region_only {
                        self.s.term.region_text()
                    } else {
                        self.s.term.screen_text()
                    };
                    crate::print::print_text(self, &text);
                }
                UiEvent::PrinterData(d) => self.last_printer_data.extend_from_slice(&d),
                UiEvent::PrinterClose => {
                    let data = std::mem::take(&mut self.last_printer_data);
                    crate::print::passthrough(self, data);
                }
                UiEvent::Colors => {}
                UiEvent::TransferDone { ok, message } => {
                    if !ok && !message.is_empty() {
                        self.error_box(&message);
                    }
                }
                UiEvent::Scp(ev) => dialogs::transfer::scp_event(self, ev),
                UiEvent::ZmodemAutoRecv => crate::xfer::start::zmodem_receive(self, true),
                UiEvent::ZmodemAutoSend => {
                    let dir = self.s.ts.file_dir();
                    self.pick_many(
                        PickKind::OpenMany,
                        &t("FILEDLG_TRANS_TITLE_ZSEND", "ZMODEM Send"),
                        Some(dir),
                        None,
                        &[],
                        |app, files| {
                            let bin = app.s.ts.on("XmodemBin");
                            crate::xfer::start::zmodem_send(app, files, bin, true, false);
                        },
                    );
                }
                UiEvent::BPlusAutoRecv => crate::xfer::start::bplus_receive(self, true),
            }
        }
        // printer data without an explicit close (auto print) goes out after a pause
        if let Some(d) = self.s.next_deadline() {
            let wait = d.saturating_duration_since(Instant::now());
            ctx.request_repaint_after(wait.max(Duration::from_millis(1)));
        }
        if self.s.xfer.is_some() {
            ctx.request_repaint_after(Duration::from_millis(20));
        } else if let Some((path, o)) = self.send_queue.pop_front() {
            crate::xfer::start::send_file(self, &path, &o);
        }
    }

    fn bell(&mut self, kind: Beep) {
        match kind {
            Beep::Visual => {
                self.view.visual_bell = Some(Instant::now() + Duration::from_millis(60 + self.view.cfg.beep_vbell_wait));
            }
            Beep::Sound => crate::sound::beep(&self.s.ts),
        }
    }

    fn window_op(&mut self, ctx: &egui::Context, op: WinOp) {
        match op {
            WinOp::Restore => {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
            }
            WinOp::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
            WinOp::Raise => ctx.send_viewport_cmd(ViewportCommand::Focus),
            WinOp::Lower => {}
            WinOp::Refresh => ctx.request_repaint(),
            WinOp::Maximize => ctx.send_viewport_cmd(ViewportCommand::Maximized(true)),
            WinOp::ToggleMaximize => {
                let m = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!m));
            }
            WinOp::Move(x, y) => ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(x as f32, y as f32))),
            WinOp::ResizePixels(w, h) => {
                if w > 0 && h > 0 {
                    let ppp = ctx.pixels_per_point();
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(w as f32 / ppp, h as f32 / ppp)));
                }
            }
        }
    }

    fn on_connected(&mut self) {
        let host = match &self.s.target {
            Some(Target::Tcp { host, port, telnet }) => {
                let tel_port = self.s.ts.int("TelPort") as u16;
                let mut h = host.clone();
                if *port != tel_port || !*telnet {
                    h = format!("{host}:{port}");
                }
                if !*telnet {
                    h.push_str(" /T=0");
                }
                Some(h)
            }
            Some(Target::Ssh { host, port }) => Some(if *port == 22 {
                format!("{host} /ssh")
            } else {
                format!("{host}:{port} /ssh")
            }),
            _ => None,
        };
        if let Some(h) = host {
            if self.s.ts.on("HistoryList") && !self.launch.duplicate {
                self.s.ts.add_host(&h);
                let _ = self.s.ts.save();
            }
        }
        if self.s.ts.on("LogAutoStart") && self.s.log.is_none() && !self.launch.no_log {
            let port = match &self.s.target {
                Some(Target::Tcp { port, .. }) | Some(Target::Ssh { port, .. }) => port.to_string(),
                Some(Target::Serial { device }) => device.rsplit('/').next().unwrap_or("").to_owned(),
                _ => String::new(),
            };
            let path = crate::filelog::default_path(&self.s.ts, &self.s.host, &port);
            self.start_log(&path, None);
        }
        crate::ipc::on_connected(self);
        crate::ttl::host::on_event(self, 8);
        crate::plugins::on_connected(self);
    }

    fn on_closed(&mut self, ctx: &egui::Context, err: Option<String>) {
        let was_tcp = self.s.target.as_ref().is_some_and(|t| !t.is_serial());
        match err {
            Some(e) if !e.is_empty() => {
                self.error_box(&e);
            }
            _ => {
                if self.s.ts.on("AutoWinClose") && was_tcp && self.s.connected_at.is_some() && !self.s.macro_linked {
                    self.close_confirmed = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if self.s.ts.on("BeepOnConnect") && was_tcp {
            crate::sound::beep(&self.s.ts);
        }
        crate::ipc::on_disconnected(self);
        self.suggest.reset();
        crate::ttl::host::on_event(self, 4);
    }

    // ---------------------------------------------------------------- frame

    fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.frames += 1;
        if self.frames == 3 && self.launch.minimize {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        self.handle_events(&ctx);
        self.sync_look(&ctx);
        self.sync_palette(&ctx);
        crate::ipc::poll(self, &ctx);
        crate::plugins::tick(self, &ctx);
        crate::ttl::host::poll(self, &ctx);
        if let Some((family, size)) = self.pending_font.take() {
            self.set_font(&ctx, &family, size);
        }
        if self.needs_refit {
            self.needs_refit = false;
            self.settings_changed(&ctx);
        }

        if let Some(p) = &self.pick {
            if let Ok(res) = p.rx.try_recv() {
                let p = self.pick.take().unwrap();
                if !res.is_empty() {
                    (p.done)(self, res);
                } else {
                    crate::ttl::host::pick_cancelled(self);
                }
            }
        }

        let (maximized, focused, close_req) = ctx.input(|i| {
            let v = i.viewport();
            (v.maximized.unwrap_or(false), i.focused, v.close_requested())
        });
        if close_req && !self.close_confirmed {
            if self.s.is_connected() && self.s.ts.on("ConfirmDisconnect") && !self.launch.hide_window {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                if !self.dialogs.iter().any(|d| d.id() == "confirm-exit") {
                    let mut d = dialogs::ConfirmDlg::new(
                        "Hatoba",
                        &t("MSG_DISCONNECT_CONF", "Disconnect?"),
                        Box::new(|app: &mut App, yes| {
                            if yes {
                                app.close_confirmed = true;
                            }
                        }),
                    );
                    d.tag = "confirm-exit";
                    self.dialogs.push(Box::new(d));
                }
            }
        }
        if self.close_confirmed {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if focused != self.last_focus {
            self.last_focus = focused;
            self.s.term.focus_changed(focused);
            if !self.s.term.reply.is_empty() {
                let r = std::mem::take(&mut self.s.term.reply);
                self.s.send_raw(&r);
            }
            self.view.reset_blink();
        }
        let modal = !self.dialogs.is_empty();
        self.view.focused = focused && !modal;

        let p = self.palette;
        // with the desktop's own frame the desktop also resizes the window
        self.resize_dir = if self.native_frame { None } else { frame::resize_direction(&ctx, maximized) };
        let hide_frame = !self.title_visible || theme::classic();
        theme::SQUARE_CORNERS.store(self.s.ts.on("WindowCornerDontround"), std::sync::atomic::Ordering::Relaxed);
        let radius = if maximized || hide_frame { 0 } else { theme::window_radius() };
        let alpha = self.s.ts.int_or(if focused { "AlphaBlendActive" } else { "AlphaBlend" }, 255).clamp(20, 255);
        self.view.opacity = alpha as f32 / 255.0;
        self.view.bg_image = self.bg.active();
        self.view.bg_reverse_alpha = self.bg.reverse_alpha();
        let shell = egui::Frame::new()
            .fill(p.chrome.gamma_multiply(self.view.opacity))
            .corner_radius(CornerRadius::same(radius))
            .stroke(if theme::classic() {
                // the desktop's frame is the border
                Stroke::NONE
            } else {
                Stroke::new(1.0, if maximized { p.chrome } else { p.border })
            });
        let mut menu_open = false;
        egui::CentralPanel::default().frame(shell).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if self.own_title_bar() {
                let title = self.compose_title();
                if title != self.title {
                    self.title = title.clone();
                    ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
                }
                let tb = frame::title_bar(
                    ui,
                    &p,
                    frame::TitleOpts {
                        title: &title,
                        icon: self.icon.as_ref(),
                        min_max: true,
                        maximized,
                        movable: self.resize_dir.is_none(),
                    },
                );
                if tb.close {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                if tb.context {
                    self.popup_at = ctx.input(|i| i.pointer.interact_pos());
                }
            } else {
                let title = self.compose_title();
                if title != self.title {
                    self.title = title.clone();
                    ctx.send_viewport_cmd(ViewportCommand::Title(title));
                }
            }
            if self.menu_visible {
                menu_open = menu::bar(self, ui);
            }
            let rect = ui.available_rect_before_wrap();
            let inner = if maximized { rect } else { rect.shrink2(Vec2::new(0.0, 0.0)) };
            self.terminal_area(ui, inner, radius, modal || menu_open);
        });
        menu_open |= menu::popup(self, &ctx);

        // keyboard goes to the terminal unless a menu or dialog has it
        let wants_kb = ctx.memory(|m| m.focused().is_some()) || menu_open;
        self.handle_keys(&ctx, !modal && !wants_kb);
        if !modal && !wants_kb && focused {
            // tell the input method where the cursor is
            let r = self.view.cursor_rect(&self.s.term);
            ctx.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Terminal,
                    rect: self.view.grid,
                    cursor_rect: r,
                    should_interrupt_composition: false,
                });
            });
        }
        self.dropped_files(&ctx);
        dialogs::show_all(self, &ctx);
        self.toasts_ui(&ctx);
        if !modal {
            frame::apply_resize(&ctx, self.resize_dir);
        }
        if self.s.term.dirty {
            self.s.term.dirty = false;
        }
    }

    fn compose_title(&self) -> String {
        let mut title = match self.s.state {
            State::Connecting => format!(
                "{} - {}",
                self.s.term.display_title(),
                t("DLG_MAIN_TITLE_CONNECTING", "[connecting...]")
            ),
            State::Connected => self.s.window_title("VT"),
            _ => format!(
                "{} - {} VT",
                self.s.term.display_title(),
                t("DLG_MAIN_TITLE_DISCONNECTED", "[disconnected]")
            ),
        };
        crate::plugins::decorate_title(self, &mut title);
        title
    }

    fn terminal_area(&mut self, ui: &mut Ui, rect: Rect, radius: u8, blocked: bool) {
        let ctx = ui.ctx().clone();
        self.view.measure(&ctx);
        let area = rect.size();
        let term_is_win = self.s.ts.on("TermIsWin");
        let status = self.s.term.status_shown as usize;
        // first frames: make the window fit the configured terminal size
        if self.frames == 2 || (self.frames > 2 && self.last_grid == (0, 0)) {
            self.last_grid = (self.s.term.cols, self.s.term.rows);
            self.fit_window(&ctx);
        }
        let mut waiting = false;
        if let Some((size, deadline)) = self.wanted_size {
            let have = ctx.content_rect().size();
            if (have - size).length() < 1.5 || Instant::now() > deadline {
                self.wanted_size = None;
            } else {
                waiting = true;
                ctx.request_repaint_after(Duration::from_millis(30));
            }
        }
        if !waiting && self.frames > 3 && term_is_win && area != self.last_area {
            let (cols, rows) = self.view.grid_for(area);
            let rows = rows.saturating_sub(status).max(1);
            if (cols, rows) != (self.s.term.cols, self.s.term.rows) {
                let px = (area * ctx.pixels_per_point()).round();
                self.s.resize(cols, rows, px.x as u32, px.y as u32);
                self.view.size_tip = Some((format!("{cols} x {rows}"), Instant::now() + Duration::from_millis(900)));
                self.last_grid = (cols, rows);
            }
        }
        self.last_area = area;
        // facts the host may ask for
        let ppp = ctx.pixels_per_point();
        let vp = ctx.input(|i| i.viewport().clone());
        let w = &mut self.s.term.win;
        w.cell_px = ((self.view.cell.x * ppp).round() as i32, (self.view.cell.y * ppp).round() as i32);
        w.client_px = ((area.x * ppp) as i32, (area.y * ppp) as i32);
        if let Some(o) = vp.outer_rect {
            w.pos = ((o.left() * ppp) as i32, (o.top() * ppp) as i32);
            w.size_px = ((o.width() * ppp) as i32, (o.height() * ppp) as i32);
            w.client_pos = (w.pos.0 + (rect.left() * ppp) as i32, w.pos.1 + (rect.top() * ppp) as i32);
        }
        if let Some(m) = vp.monitor_size {
            w.screen_px = ((m.x * ppp) as i32, (m.y * ppp) as i32);
        }
        w.iconified = vp.minimized.unwrap_or(false);

        let rounding = CornerRadius {
            nw: 0,
            ne: 0,
            sw: radius.saturating_sub(1),
            se: radius.saturating_sub(1),
        };
        let interactive = !blocked && self.resize_dir.is_none();
        let palette = self.palette;
        if self.bg.active() {
            let painter = ui.painter_at(rect);
            self.bg.paint(&ctx, &painter, rect, self.view.opacity);
        }
        self.view.ghost = if self.s.is_connected() && self.view.scroll == 0 && self.view.preedit.is_empty() {
            self.suggest.ghost(&self.s.term).unwrap_or_default()
        } else {
            String::new()
        };
        let actions = self.view.ui(ui, rect, &mut self.s, &palette, interactive, rounding);
        crate::plugins::overlay(self, ui, rect);
        for a in actions {
            match a {
                ViewAction::Paste { add_cr } => {
                    let Some(text) = self.clipboard_text() else { continue };
                    let confirm = self.s.ts.on("ConfirmPasteMouseRButton");
                    if confirm {
                        self.dialogs.push(Box::new(dialogs::ClipboardDlg::new(text, add_cr)));
                    } else {
                        self.paste_text(text, add_cr, true);
                    }
                }
                ViewAction::SelectionDone => {
                    if self.s.ts.on("AutoTextCopy") {
                        self.copy_selection(false);
                    }
                }
                ViewAction::OpenUrl(url) => {
                    let browser = self.s.ts.str("ClickableUrlBrowser").to_owned();
                    let arg = self.s.ts.str("ClickableUrlBrowserArg").to_owned();
                    if let Err(e) = crate::util::run_configured(&browser, &arg, &url) {
                        self.error_box(&format!("Cannot open {url}\n{e}"));
                    }
                }
                ViewAction::PopupMenu(pos) => self.popup_at = Some(pos),
            }
        }
    }

    pub fn popup_request(&mut self) -> Option<egui::Pos2> {
        self.popup_at.take()
    }

    fn dropped_files(&mut self, ctx: &egui::Context) {
        let files: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if files.is_empty() || !self.dialogs.is_empty() {
            return;
        }
        dialogs::transfer::files_dropped(self, files);
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        if self.toasts.is_empty() {
            return;
        }
        let p = self.palette;
        let area = ctx.content_rect();
        let mut y = area.bottom() - 12.0;
        let mut dismiss = None;
        for (i, toast) in self.toasts.iter().enumerate().rev() {
            let id = egui::Id::new(("toast", i));
            let resp = egui::Area::new(id)
                .order(egui::Order::Foreground)
                .pivot(egui::Align2::RIGHT_BOTTOM)
                .fixed_pos(egui::pos2(area.right() - 16.0, y))
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(p.bg)
                        .stroke(Stroke::new(1.0, if toast.warn { p.warn } else { p.border }))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width((area.width() - 60.0).clamp(120.0, 380.0));
                            ui.label(
                                egui::RichText::new(&toast.title)
                                    .color(if toast.warn { p.warn } else { p.accent })
                                    .size(11.5),
                            );
                            ui.label(egui::RichText::new(&toast.text).color(p.text));
                        })
                        .response
                });
            if resp.response.interact(egui::Sense::click()).clicked() {
                dismiss = Some(i);
            }
            y -= resp.response.rect.height() + 8.0;
        }
        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
        ctx.request_repaint_after(Duration::from_millis(300));
    }

    pub fn exec(&mut self, cmd: Cmd) {
        menu::exec(self, None, cmd);
    }

    pub fn exec_ctx(&mut self, ctx: &egui::Context, cmd: Cmd) {
        menu::exec(self, Some(ctx), cmd);
    }

    pub fn run_macro(&mut self, file: Option<String>) {
        crate::ipc::run_macro(self, file);
    }

    pub fn request_close(&mut self) {
        self.close_confirmed = true;
    }
}
