//! Building blocks shared by the dialogs.

use super::theme::{Palette, RADIUS, UI_FONT_SIZE};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Response, RichText, Sense, Stroke, StrokeKind, Ui,
    Vec2,
};

pub fn dim(text: impl Into<String>, p: &Palette) -> RichText {
    RichText::new(text).color(p.dim)
}

/// The default button of a dialog.
pub fn primary_button(ui: &mut Ui, p: &Palette, text: &str, enabled: bool) -> Response {
    let button = egui::Button::new(RichText::new(text).color(if enabled { p.on_accent } else { p.dim }))
        .fill(if enabled { p.accent } else { p.raised })
        .stroke(Stroke::NONE)
        .min_size(Vec2::new(76.0, 0.0));
    ui.add_enabled(enabled, button)
}

pub fn button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).min_size(Vec2::new(76.0, 0.0)))
}

pub fn small_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text))
}

pub fn button_enabled(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    ui.add_enabled(enabled, egui::Button::new(text).min_size(Vec2::new(76.0, 0.0)))
}

/// A label of fixed width, so the fields of a form line up.
pub fn field_label(ui: &mut Ui, text: &str, width: f32) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, ui.spacing().interact_size.y),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.add(egui::Label::new(text).truncate());
        },
    );
}

/// `label  [field]` on one line.
pub fn row(ui: &mut Ui, label: &str, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        field_label(ui, label, width);
        add(ui);
    });
}

/// A titled group, the equivalent of a Windows group box.
pub fn group(ui: &mut Ui, p: &Palette, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(2.0);
    if !title.is_empty() {
        ui.label(RichText::new(title).color(p.dim).size(11.5));
    }
    egui::Frame::new()
        .fill(p.tint(p.text, 0.035))
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(RADIUS + 1))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui);
        });
}

pub fn text_field(ui: &mut Ui, value: &mut String, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .desired_width(width)
            .margin(Margin::symmetric(6, 4)),
    )
}

pub fn password_field(ui: &mut Ui, value: &mut String, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .password(true)
            .desired_width(width)
            .margin(Margin::symmetric(6, 4)),
    )
}

/// Numeric entry kept as text while it is edited.
pub fn number_field(ui: &mut Ui, value: &mut String, width: f32) -> Response {
    let r = text_field(ui, value, width);
    if r.changed() {
        value.retain(|c| c.is_ascii_digit() || c == '-');
    }
    r
}

/// Check box with a square outline in the accent colour.
pub fn checkbox(ui: &mut Ui, p: &Palette, checked: &mut bool, text: impl Into<String>) -> Response {
    let text = text.into();
    let enabled = ui.is_enabled();
    let ink = if enabled { p.text } else { p.dim };
    let galley = ui
        .painter()
        .layout_no_wrap(text.clone(), FontId::proportional(UI_FONT_SIZE), ink);
    let box_size = 15.0;
    let size = Vec2::new(
        box_size + 7.0 + galley.size().x,
        ui.spacing().interact_size.y.max(galley.size().y),
    );
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, *checked, &text));
    if ui.is_rect_visible(rect) {
        let square = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.center().y - box_size / 2.0),
            Vec2::splat(box_size),
        );
        let radius = CornerRadius::same(4);
        let painter = ui.painter();
        if *checked {
            painter.rect_filled(square, radius, if enabled { p.accent } else { p.tint(p.text, 0.25) });
            let s = Stroke::new(1.7, p.on_accent);
            let c = square.center();
            painter.line_segment([c + Vec2::new(-3.8, 0.0), c + Vec2::new(-1.2, 2.8)], s);
            painter.line_segment([c + Vec2::new(-1.2, 2.8), c + Vec2::new(4.0, -3.0)], s);
        } else {
            let outline = if resp.hovered() {
                p.accent
            } else {
                p.tint(p.text, if p.dark { 0.36 } else { 0.40 })
            };
            painter.rect(square, radius, p.surface, Stroke::new(1.2, outline), StrokeKind::Inside);
        }
        if resp.has_focus() {
            painter.rect_stroke(
                square.expand(2.0),
                CornerRadius::same(6),
                Stroke::new(1.0, p.accent),
                StrokeKind::Outside,
            );
        }
        painter.galley(
            egui::pos2(square.right() + 7.0, rect.center().y - galley.size().y / 2.0),
            galley,
            ink,
        );
    }
    resp
}

/// Radio button for one value of an enumeration.
pub fn radio<T: PartialEq>(ui: &mut Ui, p: &Palette, current: &mut T, value: T, text: impl Into<String>) -> Response {
    let text = text.into();
    let enabled = ui.is_enabled();
    let ink = if enabled { p.text } else { p.dim };
    let selected = *current == value;
    let galley = ui
        .painter()
        .layout_no_wrap(text.clone(), FontId::proportional(UI_FONT_SIZE), ink);
    let d = 15.0;
    let size = Vec2::new(d + 7.0 + galley.size().x, ui.spacing().interact_size.y.max(galley.size().y));
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() && !selected {
        *current = value;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, selected, &text));
    if ui.is_rect_visible(rect) {
        let c = egui::pos2(rect.left() + d / 2.0, rect.center().y);
        let painter = ui.painter();
        let outline = if selected || resp.hovered() {
            p.accent
        } else {
            p.tint(p.text, if p.dark { 0.36 } else { 0.40 })
        };
        painter.circle(c, d / 2.0 - 0.6, p.surface, Stroke::new(1.2, outline));
        if selected {
            painter.circle_filled(c, 3.6, if enabled { p.accent } else { p.dim });
        }
        painter.galley(
            egui::pos2(rect.left() + d + 7.0, rect.center().y - galley.size().y / 2.0),
            galley,
            ink,
        );
    }
    resp
}

/// Drop-down list over string items; returns true when the choice changed.
pub fn combo(ui: &mut Ui, id: &str, current: &mut usize, items: &[String], width: f32) -> bool {
    let mut changed = false;
    let text = items.get(*current).cloned().unwrap_or_default();
    egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(text)
        .show_ui(ui, |ui| {
            for (i, item) in items.iter().enumerate() {
                if ui.selectable_label(i == *current, item).clicked() && i != *current {
                    *current = i;
                    changed = true;
                }
            }
        });
    changed
}

/// Editable combo box: a text field with a list of suggestions.
pub fn combo_edit(ui: &mut Ui, id: &str, value: &mut String, items: &[String], width: f32) -> Response {
    let mut resp = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let r = text_field(ui, value, width - 26.0);
        egui::ComboBox::from_id_salt(id)
            .width(18.0)
            .selected_text("")
            .show_ui(ui, |ui| {
                ui.set_min_width(width);
                for item in items {
                    if ui.selectable_label(item == value, item).clicked() {
                        *value = item.clone();
                    }
                }
            });
        resp = Some(r);
    });
    resp.unwrap()
}

/// Thin progress bar in the accent colour; `None` shows activity only.
pub fn progress(ui: &mut Ui, p: &Palette, fraction: Option<f32>, width: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 6.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let radius = CornerRadius::same(3);
        ui.painter().rect_filled(rect, radius, p.tint(p.text, 0.12));
        match fraction {
            Some(f) => {
                let mut fill = rect;
                fill.set_width((rect.width() * f.clamp(0.0, 1.0)).max(if f > 0.0 { 6.0 } else { 0.0 }));
                ui.painter().rect_filled(fill, radius, p.accent);
            }
            None => {
                let t = ui.input(|i| i.time) as f32;
                let w = rect.width() * 0.3;
                let phase = (t * 0.9).fract();
                let pos = if phase < 0.5 { phase * 2.0 } else { 2.0 - phase * 2.0 };
                let x = rect.left() + (rect.width() - w) * pos;
                let block = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(w, rect.height()));
                ui.painter().rect_filled(block, radius, p.accent);
                ui.ctx().request_repaint();
            }
        }
    }
    resp
}

/// A colour sample; click target for colour editors.
pub fn swatch(ui: &mut Ui, p: &Palette, color: Color32, size: Vec2, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        ui.painter().rect(
            rect,
            CornerRadius::same(4),
            color,
            Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { p.accent } else { p.border }),
            StrokeKind::Inside,
        );
    }
    resp
}

/// The row of buttons at the bottom of a dialog, right aligned.
pub fn button_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        add(ui);
    });
}

/// Pill style tab strip; returns the index that was clicked.
pub fn tabs(ui: &mut Ui, p: &Palette, current: &mut usize, titles: &[String]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
        for (i, t) in titles.iter().enumerate() {
            let selected = *current == i;
            let text = RichText::new(t).color(if selected { p.on_accent } else { p.text });
            let b = egui::Button::new(text)
                .fill(if selected { p.accent } else { p.tint(p.text, 0.07) })
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(RADIUS + 6));
            if ui.add(b).clicked() {
                *current = i;
            }
        }
    });
}

/// Selectable row of a list box.
pub fn list_item(ui: &mut Ui, p: &Palette, selected: bool, text: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if selected {
            p.tint(p.accent, if p.dark { 0.40 } else { 0.28 })
        } else if resp.hovered() {
            p.tint(p.text, 0.08)
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(UI_FONT_SIZE), p.text);
        ui.painter()
            .with_clip_rect(rect.shrink2(Vec2::new(6.0, 0.0)))
            .galley(
                egui::pos2(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0),
                galley,
                p.text,
            );
    }
    resp
}

/// Frame of a list box with scrolling.
pub fn list_frame(ui: &mut Ui, p: &Palette, id: &str, height: f32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, false])
                .max_height(height)
                .min_scrolled_height(height)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    add(ui);
                });
        });
}
