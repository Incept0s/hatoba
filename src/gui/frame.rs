//! The window frame drawn by the application itself: title bar, window
//! buttons, border and resize handles.  Windows are created without server
//! or client side decorations so that the frame matches the colours of the
//! terminal instead of the desktop theme.

use super::theme::{mix, Palette, RADIUS};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Layout, PointerButton, Rect, ResizeDirection, RichText, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2, ViewportCommand,
};

pub const TITLE_BAR_HEIGHT: f32 = 30.0;
const RESIZE_EDGE: f32 = 5.0;
const RESIZE_CORNER: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Close,
    Maximize,
    Restore,
    Minimize,
}

/// Which resize handle the pointer is over, if any.
pub fn resize_direction(ctx: &egui::Context, maximized: bool) -> Option<ResizeDirection> {
    if maximized {
        return None;
    }
    let rect = ctx.content_rect();
    let pos = ctx.input(|i| i.pointer.hover_pos())?;
    if !rect.contains(pos) {
        return None;
    }
    let (l, r) = (pos.x - rect.left(), rect.right() - pos.x);
    let (t, b) = (pos.y - rect.top(), rect.bottom() - pos.y);
    let (e, c) = (RESIZE_EDGE, RESIZE_CORNER);
    use ResizeDirection::*;
    if (l <= e && t <= c) || (t <= e && l <= c) {
        Some(NorthWest)
    } else if (r <= e && t <= c) || (t <= e && r <= c) {
        Some(NorthEast)
    } else if (l <= e && b <= c) || (b <= e && l <= c) {
        Some(SouthWest)
    } else if (r <= e && b <= c) || (b <= e && r <= c) {
        Some(SouthEast)
    } else if l <= e {
        Some(West)
    } else if r <= e {
        Some(East)
    } else if t <= e {
        Some(North)
    } else if b <= e {
        Some(South)
    } else {
        None
    }
}

/// Show the resize cursor and start the resize on a press.
pub fn apply_resize(ctx: &egui::Context, dir: Option<ResizeDirection>) {
    let Some(dir) = dir else { return };
    use ResizeDirection::*;
    ctx.set_cursor_icon(match dir {
        North | South => CursorIcon::ResizeVertical,
        East | West => CursorIcon::ResizeHorizontal,
        NorthWest | SouthEast => CursorIcon::ResizeNwSe,
        NorthEast | SouthWest => CursorIcon::ResizeNeSw,
    });
    if ctx.input(|i| i.pointer.button_pressed(PointerButton::Primary)) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

/// A title bar button drawn with strokes, so it needs no icon font.
pub fn window_button(ui: &mut Ui, p: &Palette, glyph: Glyph, bar: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(30.0, 24.0), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let hovered = resp.hovered();
    let (bg, fg) = match (glyph, hovered) {
        (Glyph::Close, true) => (p.danger, Color32::WHITE),
        (_, true) => (mix(bar, p.text, 0.14), p.text),
        _ => (Color32::TRANSPARENT, p.dim),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(RADIUS), bg);
    let c = rect.center();
    let s = Stroke::new(1.2, fg);
    let r = 4.0;
    match glyph {
        Glyph::Close => {
            painter.line_segment([c + Vec2::new(-r, -r), c + Vec2::new(r, r)], s);
            painter.line_segment([c + Vec2::new(r, -r), c + Vec2::new(-r, r)], s);
        }
        Glyph::Maximize => {
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(2.0 * r)),
                CornerRadius::same(1),
                s,
                StrokeKind::Middle,
            );
        }
        Glyph::Restore => {
            let back = Rect::from_center_size(c + Vec2::new(1.5, -1.5), Vec2::splat(2.0 * r - 2.0));
            let front = Rect::from_center_size(c + Vec2::new(-1.5, 1.5), Vec2::splat(2.0 * r - 2.0));
            painter.rect_stroke(back, CornerRadius::same(1), s, StrokeKind::Middle);
            painter.rect(
                front,
                CornerRadius::same(1),
                if hovered { bg } else { bar },
                s,
                StrokeKind::Middle,
            );
        }
        Glyph::Minimize => {
            painter.line_segment([c + Vec2::new(-r, 0.0), c + Vec2::new(r, 0.0)], s);
        }
    }
    resp
}

pub struct TitleBar {
    pub close: bool,
    /// The bar was right-clicked (system menu of the Windows version).
    pub context: bool,
    pub rect: Rect,
}

pub struct TitleOpts<'a> {
    pub title: &'a str,
    pub icon: Option<&'a egui::TextureHandle>,
    pub min_max: bool,
    pub maximized: bool,
    /// Dragging and double click are disabled while a resize handle is hot.
    pub movable: bool,
}

pub fn title_bar(ui: &mut Ui, p: &Palette, o: TitleOpts<'_>) -> TitleBar {
    let ctx = ui.ctx().clone();
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), TITLE_BAR_HEIGHT),
        Sense::click_and_drag(),
    );
    let mut out = TitleBar {
        close: false,
        context: false,
        rect,
    };
    if o.movable {
        if resp.double_clicked() && o.min_max {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!o.maximized));
        } else if resp.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }
    if resp.secondary_clicked() {
        out.context = true;
    }
    let inner = rect.shrink2(Vec2::new(10.0, 0.0));
    let mut bar = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    bar.spacing_mut().item_spacing.x = 7.0;
    if let Some(icon) = o.icon {
        bar.add(egui::Image::new(icon).fit_to_exact_size(Vec2::splat(16.0)));
    }
    bar.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if window_button(ui, p, Glyph::Close, p.chrome).clicked() {
            out.close = true;
        }
        if o.min_max {
            let g = if o.maximized { Glyph::Restore } else { Glyph::Maximize };
            if window_button(ui, p, g, p.chrome).clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!o.maximized));
            }
            if window_button(ui, p, Glyph::Minimize, p.chrome).clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
        }
        ui.add_space(6.0);
        // the title takes what is left and is cut with an ellipsis
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add(
                egui::Label::new(RichText::new(o.title).size(12.5).color(p.text))
                    .truncate()
                    .selectable(false),
            );
        });
    });
    out
}

/// Outer frame of a window: rounded unless maximized.
pub fn window_shell(p: &Palette, maximized: bool, fill: Color32) -> egui::Frame {
    let radius = if maximized { 0 } else { super::theme::window_radius() };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(radius))
        .stroke(Stroke::new(1.0, if maximized || super::theme::classic() { fill } else { p.border }))
}

/// Frame, title bar and resize handling of a dialog window.  Returns true
/// when the close button was used.
pub fn dialog_window(
    ui: &mut Ui,
    p: &Palette,
    title: &str,
    icon: Option<&egui::TextureHandle>,
    resizable: bool,
    add: impl FnOnce(&mut Ui),
) -> bool {
    let ctx = ui.ctx().clone();
    if super::theme::classic() {
        // original look: the desktop draws the frame and the title bar
        egui::CentralPanel::default().frame(window_shell(p, true, p.bg)).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 7.0;
                add(ui);
            });
        });
        return false;
    }
    let dir = if resizable { resize_direction(&ctx, false) } else { None };
    let mut close = false;
    egui::CentralPanel::default()
        .frame(window_shell(p, false, p.bg))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // the title bar of a dialog has the chrome colour, like the main window
            let bar_rect = Rect::from_min_size(ui.max_rect().min, Vec2::new(ui.available_width(), TITLE_BAR_HEIGHT));
            ui.painter().rect_filled(
                bar_rect,
                CornerRadius {
                    nw: super::theme::window_radius(),
                    ne: super::theme::window_radius(),
                    sw: 0,
                    se: 0,
                },
                p.chrome,
            );
            let tb = title_bar(
                ui,
                p,
                TitleOpts {
                    title,
                    icon,
                    min_max: false,
                    maximized: false,
                    movable: dir.is_none(),
                },
            );
            close = tb.close;
            ui.painter().hline(
                bar_rect.x_range(),
                bar_rect.bottom(),
                Stroke::new(1.0, mix(p.chrome, p.border, 0.6)),
            );
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 14))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 7.0;
                    add(ui);
                });
        });
    apply_resize(&ctx, dir);
    close
}
