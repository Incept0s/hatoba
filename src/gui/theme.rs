//! Look of the application.  The window chrome (title bar, menu bar,
//! borders) and the dialogs take their colours from the terminal's own
//! text and background colour, so everything follows the colour scheme the
//! user picked in Setup > Window.

use crate::settings::Rgb;
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Vec2};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub dark: bool,
    /// Terminal background and text colour the palette was derived from.
    pub term_bg: Color32,
    pub term_fg: Color32,
    /// Title bar, menu bar and window border.
    pub chrome: Color32,
    /// Dialog background.
    pub bg: Color32,
    /// Inputs, lists and cards.
    pub surface: Color32,
    pub raised: Color32,
    pub border: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub warn: Color32,
}

pub fn c32(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 * (1.0 - t) + y as f32 * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Relative luminance (0 = black, 1 = white).
pub fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let x = v as f32 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `ClassicLook=on`: the original look, with the window frame of the
/// desktop and neutral grey menus and dialogs as on Windows.
static CLASSIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn classic() -> bool {
    CLASSIC.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_classic(on: bool) {
    CLASSIC.store(on, std::sync::atomic::Ordering::Relaxed);
}

impl Palette {
    /// The palette of the current look.
    pub fn for_term(fg: Rgb, bg: Rgb) -> Self {
        if classic() {
            Self::classic(fg, bg)
        } else {
            Self::from_term(fg, bg)
        }
    }

    /// The colours of the Windows version: independent of the terminal.
    pub fn classic(fg: Rgb, bg: Rgb) -> Self {
        let g = |v: u8| Color32::from_rgb(v, v, v);
        Self {
            dark: false,
            term_bg: c32(bg),
            term_fg: c32(fg),
            chrome: Color32::WHITE,
            bg: g(0xF0),
            surface: Color32::WHITE,
            raised: g(0xE1),
            border: g(0xAD),
            text: Color32::BLACK,
            dim: g(0x6D),
            accent: Color32::from_rgb(0x00, 0x78, 0xD7),
            on_accent: Color32::WHITE,
            danger: Color32::from_rgb(0xC4, 0x2B, 0x1C),
            warn: Color32::from_rgb(0x9D, 0x5D, 0x00),
        }
    }

    pub fn from_term(fg: Rgb, bg: Rgb) -> Self {
        let term_bg = c32(bg);
        let term_fg = c32(fg);
        let dark = luminance(term_bg) < 0.4;
        let white = Color32::WHITE;
        let black = Color32::BLACK;
        // the chrome is the terminal background, lifted a little so the
        // terminal area still reads as a recessed surface
        let chrome = if dark {
            mix(term_bg, white, 0.075)
        } else {
            mix(term_bg, black, 0.065)
        };
        let bg = if dark {
            mix(term_bg, white, 0.095)
        } else {
            mix(term_bg, black, 0.045)
        };
        let surface = if dark {
            mix(term_bg, white, 0.045)
        } else {
            mix(term_bg, white, 0.75)
        };
        let raised = if dark {
            mix(term_bg, white, 0.16)
        } else {
            mix(term_bg, black, 0.11)
        };
        let border = if dark {
            mix(term_bg, white, 0.20)
        } else {
            mix(term_bg, black, 0.20)
        };
        // text: the terminal's own colour when it is readable on the chrome
        let ideal = if dark { Color32::from_rgb(0xE8, 0xEA, 0xED) } else { Color32::from_rgb(0x1E, 0x21, 0x25) };
        let text = if contrast(term_fg, bg) >= 7.0 { mix(term_fg, ideal, 0.5) } else { ideal };
        let dim = mix(text, bg, 0.42);
        let accent = if dark {
            Color32::from_rgb(0x5B, 0x9D, 0xF9)
        } else {
            Color32::from_rgb(0x1F, 0x63, 0xD8)
        };
        Self {
            dark,
            term_bg,
            term_fg,
            chrome,
            bg,
            surface,
            raised,
            border,
            text,
            dim,
            accent,
            on_accent: if dark { Color32::from_rgb(0x06, 0x14, 0x2B) } else { Color32::WHITE },
            danger: if dark {
                Color32::from_rgb(0xF2, 0x6D, 0x6D)
            } else {
                Color32::from_rgb(0xD1, 0x3A, 0x3A)
            },
            warn: if dark {
                Color32::from_rgb(0xF0, 0xB4, 0x4C)
            } else {
                Color32::from_rgb(0xA8, 0x6A, 0x08)
            },
        }
    }

    /// `color` blended over the dialog background.
    pub fn tint(&self, color: Color32, amount: f32) -> Color32 {
        mix(self.bg, color, amount)
    }
}

pub const RADIUS: u8 = 6;
/// Corner radius of the windows themselves.
pub const WINDOW_RADIUS: u8 = 10;

/// `WindowCornerDontround=on`: square window corners (useful on X11
/// without a compositor, where rounded corners cannot be see-through).
pub static SQUARE_CORNERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Corner radius of top level windows.
pub fn window_radius() -> u8 {
    if classic() || SQUARE_CORNERS.load(std::sync::atomic::Ordering::Relaxed) {
        0
    } else {
        WINDOW_RADIUS
    }
}
pub const UI_FONT_SIZE: f32 = 13.0;

pub fn apply(ctx: &egui::Context, p: &Palette) {
    ctx.set_theme(if p.dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(15.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(UI_FONT_SIZE, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(UI_FONT_SIZE, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
        ]
        .into();
        let s = &mut style.spacing;
        s.item_spacing = Vec2::new(8.0, 6.0);
        s.button_padding = Vec2::new(10.0, 4.0);
        s.interact_size = Vec2::new(36.0, 26.0);
        s.window_margin = Margin::same(14);
        s.menu_margin = Margin::same(5);
        s.combo_width = 110.0;
        s.icon_width = 16.0;
        s.icon_spacing = 6.0;
        s.scroll.bar_width = 8.0;
        s.scroll.floating = true;
        style.interaction.selectable_labels = false;

        let v = &mut style.visuals;
        v.dark_mode = p.dark;
        v.override_text_color = None;
        v.panel_fill = p.bg;
        v.window_fill = p.bg;
        v.extreme_bg_color = p.surface;
        v.text_edit_bg_color = Some(p.surface);
        v.faint_bg_color = p.tint(p.text, 0.04);
        v.code_bg_color = p.raised;
        v.window_stroke = Stroke::new(1.0, p.border);
        v.window_corner_radius = CornerRadius::same(WINDOW_RADIUS);
        v.menu_corner_radius = CornerRadius::same(RADIUS + 2);
        v.hyperlink_color = p.accent;
        v.warn_fg_color = p.warn;
        v.error_fg_color = p.danger;
        v.selection.bg_fill = p.tint(p.accent, if p.dark { 0.42 } else { 0.30 });
        v.selection.stroke = Stroke::new(1.0, p.accent);
        v.window_shadow = egui::Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(if p.dark { 110 } else { 45 }),
        };
        v.popup_shadow = egui::Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: Color32::from_black_alpha(if p.dark { 100 } else { 40 }),
        };

        let radius = CornerRadius::same(RADIUS);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = p.bg;
        w.noninteractive.weak_bg_fill = p.bg;
        w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
        w.noninteractive.corner_radius = radius;

        w.inactive.bg_fill = p.raised;
        w.inactive.weak_bg_fill = p.raised;
        w.inactive.bg_stroke = Stroke::new(1.0, p.tint(p.text, if p.dark { 0.24 } else { 0.28 }));
        w.inactive.fg_stroke = Stroke::new(1.0, p.text);
        w.inactive.corner_radius = radius;
        w.inactive.expansion = 0.0;

        let hover = p.tint(p.text, if p.dark { 0.17 } else { 0.13 });
        w.hovered.bg_fill = hover;
        w.hovered.weak_bg_fill = hover;
        w.hovered.bg_stroke = Stroke::new(1.0, p.tint(p.text, 0.34));
        w.hovered.fg_stroke = Stroke::new(1.0, p.text);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;

        let active = p.tint(p.text, if p.dark { 0.24 } else { 0.19 });
        w.active.bg_fill = active;
        w.active.weak_bg_fill = active;
        w.active.bg_stroke = Stroke::new(1.0, p.accent);
        w.active.fg_stroke = Stroke::new(1.0, p.text);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;

        w.open.bg_fill = hover;
        w.open.weak_bg_fill = hover;
        w.open.bg_stroke = Stroke::new(1.0, p.accent);
        w.open.fg_stroke = Stroke::new(1.0, p.text);
        w.open.corner_radius = radius;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_follows_terminal_colours() {
        let d = Palette::from_term(Rgb(255, 255, 255), Rgb(0, 0, 0));
        assert!(d.dark);
        assert!(contrast(d.text, d.chrome) > 7.0);
        assert!(luminance(d.chrome) > luminance(d.term_bg));
        let l = Palette::from_term(Rgb(0, 0, 0), Rgb(255, 255, 255));
        assert!(!l.dark);
        assert!(contrast(l.text, l.chrome) > 7.0);
        // Solarized dark keeps its hue in the chrome
        let s = Palette::from_term(Rgb(131, 148, 150), Rgb(0, 43, 54));
        assert!(s.dark && s.chrome.b() > s.chrome.r());
        // unreadable combinations fall back to a readable text colour
        let odd = Palette::from_term(Rgb(10, 10, 10), Rgb(0, 0, 0));
        assert!(contrast(odd.text, odd.bg) > 7.0);
    }
}
