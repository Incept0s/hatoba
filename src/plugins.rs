//! The features the Windows version ships as TTX plugins: ttyrec/ttyplay,
//! TTXViewMode, TTXRecurringCommand, TTXResizeMenu, TTXChangeFontSize and
//! TTXAdditionalTitle.  (Always on top, the Kanji menu and the SSH/proxy
//! plugins live with the menus and connections they belong to.)

use crate::gui::dialogs::{self, Dialog, InputDlg};
use crate::gui::widgets as w;
use crate::gui::{App, PickKind};
use crate::i18n::tx;
use crate::settings::Settings;
use eframe::egui::{self, Ui, Vec2};
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Player {
    data: Vec<u8>,
    pos: usize,
    /// Power of two speed factor, -8..=8.
    speed: i32,
    paused: bool,
    /// Time stamp of the frame shown last.
    last: Option<(u32, u32)>,
    due: Option<Instant>,
    name: String,
    no_wait: bool,
}

#[derive(Default)]
struct State {
    view_mode: bool,
    player: Option<Player>,
    recurring_at: Option<Instant>,
    recurring: Option<bool>,
}

static STATE: Mutex<State> = Mutex::new(State {
    view_mode: false,
    player: None,
    recurring_at: None,
    recurring: None,
});

// ------------------------------------------------------------------- ttyrec

/// One ttyrec frame: seconds, microseconds, length (little endian) + data.
pub fn ttyrec_frame(out: &mut impl Write, data: &[u8]) -> std::io::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    out.write_all(&(now.as_secs() as u32).to_le_bytes())?;
    out.write_all(&now.subsec_micros().to_le_bytes())?;
    out.write_all(&(data.len() as u32).to_le_bytes())?;
    out.write_all(data)
}

pub fn ttyrec_active(app: &App) -> bool {
    app.s.ttyrec.is_some()
}

fn ttyrec_start(app: &mut App, path: &std::path::Path) {
    match std::fs::File::create(path) {
        Ok(mut f) => {
            if app.s.ts.on_in("ttyrec", "RecordStartSize") {
                // let the player restore the terminal size
                let seq = format!("\x1b[8;{};{}t", app.s.term.rows, app.s.term.cols);
                let _ = ttyrec_frame(&mut f, seq.as_bytes());
            }
            app.s.ttyrec = Some(f);
        }
        Err(e) => app.error_box(&format!("{}: {e}", path.display())),
    }
}

pub fn ttyrec_toggle(app: &mut App) {
    if app.s.ttyrec.take().is_some() {
        return;
    }
    let (host, port) = app.s.host_and_port();
    let pattern = app.s.ts.get("ttyrec", "RecordDefaultName").to_owned();
    let name = crate::filelog::expand_name(if pattern.is_empty() { "&h_%Y%m%d_%H%M%S.tty" } else { &pattern }, &host, &port);
    let dir = app.s.ts.get("ttyrec", "RecordDefaultPath").to_owned();
    let dir = if dir.is_empty() { app.s.ts.log_default_dir() } else { crate::settings::expand_path(&dir) };
    app.pick(
        PickKind::Save,
        "TTY Record",
        Some(dir),
        Some(name),
        &[("ttyrec (*.tty)", &["tty"]), ("all files", &["*"])],
        |app, path| ttyrec_start(app, &path),
    );
}

/// `RecordAutoStart=on`: start recording when the connection is up.
pub fn on_connected(app: &mut App) {
    if app.s.ts.on_in("ttyrec", "RecordAutoStart") && app.s.ttyrec.is_none() {
        let (host, port) = app.s.host_and_port();
        let pattern = app.s.ts.get("ttyrec", "RecordDefaultName").to_owned();
        let name = crate::filelog::expand_name(if pattern.is_empty() { "&h_%Y%m%d_%H%M%S.tty" } else { &pattern }, &host, &port);
        let dir = app.s.ts.get("ttyrec", "RecordDefaultPath").to_owned();
        let dir = if dir.is_empty() { app.s.ts.log_default_dir() } else { crate::settings::expand_path(&dir) };
        ttyrec_start(app, &dir.join(name));
    }
}

// ------------------------------------------------------------------ ttyplay

pub fn ttyplay(app: &mut App) {
    if app.s.is_connected() {
        app.notice_box("Disconnect before replaying a TTY record.");
        return;
    }
    app.pick(
        PickKind::Open,
        "TTY Replay",
        None,
        None,
        &[("ttyrec (*.tty)", &["tty"]), ("all files", &["*"])],
        |app, path| ttyplay_file(app, &path, false),
    );
}

pub fn ttyplay_file(app: &mut App, path: &std::path::Path, no_wait: bool) {
    match std::fs::read(path) {
        Ok(data) => {
            let ts = &app.s.ts;
            let name = match ts.int_in("ttyplay", "TitlePathMode") {
                0 => path.to_string_lossy().into_owned(),
                n => {
                    let parts: Vec<String> = path.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                    let keep = (n as usize).min(parts.len());
                    parts[parts.len() - keep..].join("/")
                }
            };
            STATE.lock().unwrap().player = Some(Player { data, name, no_wait, ..Player::default() });
            app.s.term.reset_terminal();
            app.s.term.clear_buffer();
        }
        Err(e) => app.error_box(&format!("{}: {e}", path.display())),
    }
}

pub fn ttyplay_active() -> bool {
    STATE.lock().unwrap().player.is_some()
}

/// Keys while a record plays: 1 normal speed, f/+ faster, s/- slower,
/// p pause, space or . next frame now, q stop.
pub fn ttyplay_key(bytes: &[u8]) -> bool {
    let mut st = STATE.lock().unwrap();
    let Some(pl) = st.player.as_mut() else { return false };
    match bytes.first().copied() {
        Some(b'1') => pl.speed = 0,
        Some(b'f' | b'F' | b'+') => pl.speed = (pl.speed + 1).min(8),
        Some(b's' | b'S' | b'-') => pl.speed = (pl.speed - 1).max(-8),
        Some(b'p' | b'P') => pl.paused = !pl.paused,
        Some(b' ' | b'.') => pl.due = Some(Instant::now()),
        Some(b'q' | b'Q') => st.player = None,
        _ => {}
    }
    true
}

fn play_tick(app: &mut App, ctx: &egui::Context) {
    let mut st = STATE.lock().unwrap();
    let Some(pl) = st.player.as_mut() else { return };
    if pl.paused {
        return;
    }
    let now = Instant::now();
    let mut fed = 0usize;
    loop {
        if pl.pos + 12 > pl.data.len() {
            st.player = None;
            break;
        }
        let rd = |o: usize| u32::from_le_bytes(pl.data[pl.pos + o..pl.pos + o + 4].try_into().unwrap());
        let (sec, usec, len) = (rd(0), rd(4), rd(8) as usize);
        if pl.pos + 12 + len > pl.data.len() {
            st.player = None;
            break;
        }
        if pl.due.is_none() {
            let wait = match pl.last {
                Some((ls, lu)) if !pl.no_wait => {
                    let d = (sec as f64 - ls as f64) + (usec as f64 - lu as f64) / 1e6;
                    let d = d.clamp(0.0, 10.0) / 2f64.powi(pl.speed);
                    Duration::from_secs_f64(d)
                }
                _ => Duration::ZERO,
            };
            pl.due = Some(now + wait);
        }
        let due = pl.due.unwrap();
        if due > now {
            ctx.request_repaint_after(due - now);
            break;
        }
        let chunk = pl.data[pl.pos + 12..pl.pos + 12 + len].to_vec();
        app.s.recv_hold.push_back(chunk);
        pl.pos += 12 + len;
        pl.last = Some((sec, usec));
        pl.due = None;
        fed += len;
        if fed > 256 * 1024 {
            ctx.request_repaint();
            break;
        }
    }
    if fed > 0 {
        ctx.request_repaint();
    }
}

// ----------------------------------------------------------------- view mode

pub fn view_mode(_app: &App) -> bool {
    STATE.lock().unwrap().view_mode
}

pub fn view_mode_password(app: &mut App) {
    let d = InputDlg::new(
        &tx("TTXViewMode", "DLG_SETPASS_TITLE", "ViewMode password"),
        &tx("TTXViewMode", "DLG_SETPASS_LABEL", "Password needed to leave the view mode:"),
        "",
        true,
        |app: &mut App, text: Option<String>| {
            if let Some(t) = text {
                app.s.ts.set_in("TTXViewMode", "Password", t);
            }
        },
    );
    app.dialogs.push(Box::new(d));
}

pub fn view_mode_toggle(app: &mut App) {
    let on = view_mode(app);
    let pw = app.s.ts.get("TTXViewMode", "Password").to_owned();
    if !on || pw.is_empty() {
        STATE.lock().unwrap().view_mode = !on;
        return;
    }
    let d = InputDlg::new(
        &tx("TTXViewMode", "DLG_VIEWMODE_TITLE", "View mode"),
        &tx("TTXViewMode", "DLG_VIEWMODE_LABEL", "Password:"),
        "",
        true,
        move |app: &mut App, text: Option<String>| match text {
            Some(t) if t == pw => STATE.lock().unwrap().view_mode = false,
            Some(_) => app.error_box(&tx("TTXViewMode", "MSG_PASSWORD_ERROR", "Invalid Password")),
            None => {}
        },
    );
    app.dialogs.push(Box::new(d));
}

// --------------------------------------------------------- recurring command

const RC: &str = "TTXRecurringCommand";

pub fn recurring_enabled(app: &App) -> bool {
    STATE.lock().unwrap().recurring.unwrap_or_else(|| app.s.ts.on_in(RC, "Enable"))
}

pub fn recurring_set(app: &mut App, v: Option<bool>) {
    let v = v.unwrap_or(!recurring_enabled(app));
    let mut st = STATE.lock().unwrap();
    st.recurring = Some(v);
    st.recurring_at = None;
}

/// `\n`, `\t`, `\e`, `\x41`, `\101` ... of the command string.
pub fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match b[i] {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'e' => out.push(0x1b),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'x' => {
                let h: String = s[i + 1..].chars().take(2).take_while(|c| c.is_ascii_hexdigit()).collect();
                if let Ok(v) = u8::from_str_radix(&h, 16) {
                    out.push(v);
                    i += h.len();
                }
            }
            b'0'..=b'7' => {
                let o: String = s[i..].chars().take(3).take_while(|c| ('0'..='7').contains(c)).collect();
                out.push(u32::from_str_radix(&o, 8).unwrap_or(0) as u8);
                i += o.len() - 1;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

fn recurring_tick(app: &mut App, ctx: &egui::Context) {
    if !recurring_enabled(app) || !app.s.is_connected() {
        STATE.lock().unwrap().recurring_at = None;
        return;
    }
    let interval = Duration::from_secs(app.s.ts.int_in(RC, "Interval").max(1) as u64);
    let now = Instant::now();
    let mut st = STATE.lock().unwrap();
    // the timer restarts whenever something is typed, as the plugin does
    let at = *st.recurring_at.get_or_insert(now + interval);
    if now < at {
        ctx.request_repaint_after(at - now);
        return;
    }
    st.recurring_at = Some(now + interval);
    drop(st);
    let mut cmd = unescape(app.s.ts.get(RC, "Command"));
    if app.s.ts.on_in(RC, "AddNewLine") {
        cmd.push(b'\r');
    }
    if !cmd.is_empty() {
        app.s.send_text(&String::from_utf8_lossy(&cmd));
    }
    ctx.request_repaint_after(interval);
}

/// Typing postpones the next recurring command.
pub fn key_typed() {
    STATE.lock().unwrap().recurring_at = None;
}

struct RecurringDlg {
    enable: bool,
    command: String,
    interval: String,
    newline: bool,
}

pub fn recurring_setup(app: &mut App) {
    let ts = &app.s.ts;
    app.dialogs.push(Box::new(RecurringDlg {
        enable: recurring_enabled(app),
        command: ts.get(RC, "Command").to_owned(),
        interval: ts.int_in(RC, "Interval").max(1).to_string(),
        newline: ts.on_in(RC, "AddNewLine"),
    }));
}

impl Dialog for RecurringDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "recurring"
    }

    fn title(&self) -> String {
        tx(RC, "DLG_TITLE", "Recurring Command")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(440.0, 230.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        w::checkbox(ui, &p, &mut self.enable, crate::i18n::label(&tx(RC, "DLG_ENABLE", "&Enable")));
        w::row(ui, &crate::i18n::label(&tx(RC, "DLG_COMMAND", "&Command")), 90.0, |ui| {
            w::text_field(ui, &mut self.command, 310.0);
        });
        w::row(ui, &crate::i18n::label(&tx(RC, "DLG_INTERVAL", "&Interval(sec)")), 90.0, |ui| {
            w::number_field(ui, &mut self.interval, 80.0);
        });
        w::checkbox(ui, &p, &mut self.newline, crate::i18n::label(&tx(RC, "DLG_ADD_NEWLINE", "Add &NewLine")));
        let (ok, cancel) = dialogs::ok_cancel(ui, &p, true, None, app);
        if ok {
            let ts = &mut app.s.ts;
            ts.set_in(RC, "Enable", if self.enable { "on" } else { "off" });
            ts.set_in(RC, "Command", &self.command);
            ts.set_in(RC, "Interval", self.interval.trim().parse::<u32>().unwrap_or(300).max(1).to_string());
            ts.set_in(RC, "AddNewLine", if self.newline { "on" } else { "off" });
            recurring_set(app, Some(self.enable));
            return false;
        }
        !cancel
    }
}

// ------------------------------------------------------------- menu entries

/// `[Resize Menu] ResizeMenuN = columns, rows` (0 keeps the current value).
pub fn resize_entries(ts: &Settings) -> Vec<(usize, usize)> {
    (1..=20)
        .filter_map(|i| {
            let v = ts.ints_in("Resize Menu", &format!("ResizeMenu{i}"));
            (v.len() >= 2 && (v[0] > 0 || v[1] > 0)).then(|| (v[0].clamp(0, 1000) as usize, v[1].clamp(0, 1000) as usize))
        })
        .collect()
}

/// `[Change Font Size] FontSizeN = -15` (negative: pixels, positive: points).
pub fn font_size_entries(ts: &Settings) -> Vec<f32> {
    (1..=20)
        .filter_map(|i| {
            let v = ts.int_in("Change Font Size", &format!("FontSize{i}"));
            match v {
                0 => None,
                v if v < 0 => Some(-v as f32),
                v => Some((v as f32 * 96.0 / 72.0).round()),
            }
        })
        .collect()
}

// --------------------------------------------------------------------- hooks

pub fn tick(app: &mut App, ctx: &egui::Context) {
    play_tick(app, ctx);
    recurring_tick(app, ctx);
}

/// TTXAdditionalTitle and the status of the player.
pub fn decorate_title(app: &App, title: &mut String) {
    let ts = &app.s.ts;
    let add = ts.get("AdditionalTitle", "AdditionalTitle");
    if !add.is_empty() {
        match ts.get("AdditionalTitle", "AddMode").to_ascii_lowercase().as_str() {
            "top" => *title = format!("{add}{title}"),
            "bottom" => title.push_str(add),
            _ => {}
        }
    }
    let st = STATE.lock().unwrap();
    if let Some(pl) = &st.player {
        let flag = ts.int_in("ttyplay", "ModeFlag");
        if flag & 4 == 0 {
            let mut s = format!("{} - Speed: {:+} {}", pl.name, pl.speed, if pl.paused { "(pause)" } else { "" });
            if flag & 1 != 0 {
                if let Some((sec, usec)) = pl.last {
                    let fmt = ts.get("ttyplay", "TimeFormat");
                    let fmt = if fmt.is_empty() { "%Y/%m/%d %H:%M:%S" } else { fmt };
                    s.push_str(" - ");
                    s.push_str(&crate::util::strftime_at(fmt, std::time::UNIX_EPOCH + Duration::from_secs(sec as u64), false));
                    if flag & 2 != 0 {
                        s.push_str(&format!(".{:03}", usec / 1000));
                    }
                }
            }
            *title = if flag & 8 != 0 { format!("{title} - {s}") } else { s };
        }
    }
    if st.view_mode {
        title.push_str(" [View mode]");
    }
}

pub fn overlay(_app: &mut App, _ui: &mut Ui, _rect: egui::Rect) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes() {
        assert_eq!(unescape(r"ls\n"), b"ls\n");
        assert_eq!(unescape(r"\x41\102\e[0m\\"), b"AB\x1b[0m\\");
    }

    #[test]
    fn frame_layout() {
        let mut v = Vec::new();
        ttyrec_frame(&mut v, b"hello").unwrap();
        assert_eq!(v.len(), 17);
        assert_eq!(u32::from_le_bytes(v[8..12].try_into().unwrap()), 5);
        assert_eq!(&v[12..], b"hello");
    }

    #[test]
    fn menu_entries() {
        let mut ts = Settings::load(Some(std::path::Path::new("/nonexistent/TERATERM.INI")));
        ts.set_in("Resize Menu", "ResizeMenu1", "80, 24");
        ts.set_in("Resize Menu", "ResizeMenu2", "0, 52");
        assert_eq!(resize_entries(&ts), [(80, 24), (0, 52)]);
        ts.set_in("Change Font Size", "FontSize1", "-15");
        ts.set_in("Change Font Size", "FontSize2", "12");
        assert_eq!(font_size_entries(&ts), [15.0, 16.0]);
    }
}
