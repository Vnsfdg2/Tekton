//! Karta warstw (otwierana z przycisku Warstwy na pionowym pasku narzędzi w prawym dolnym rogu)
//! dla trybów Formatki oraz Wiertarka (egui 0.31).

#![allow(dead_code)]

use egui::{
    Align2, Area, Color32, Context, CornerRadius, FontId, Frame, Id, Key, Modifiers, Order,
    Painter, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2,
};

use crate::theme::LayerKind;
use crate::viewport::ViewportState;

// ───────────── Warstwy (Tryb Formatki) ─────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layer {
    Band,
    Bevel,
    Allowance,
    Strip,
    Machining,
    Dims,
}

impl Layer {
    pub const ALL: [Layer; 6] = [
        Layer::Band,
        Layer::Bevel,
        Layer::Allowance,
        Layer::Strip,
        Layer::Machining,
        Layer::Dims,
    ];

    pub fn idx(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Layer::Band => "Obrzeża",
            Layer::Bevel => "Zacięcia",
            Layer::Allowance => "Naddatki",
            Layer::Strip => "Listwy",
            Layer::Machining => "Obróbki",
            Layer::Dims => "Wymiary",
        }
    }

    pub fn color(self) -> Color32 {
        match self {
            Layer::Band => Color32::from_rgb(0xf5, 0xf8, 0xfc),      // biały (obrzeża)
            Layer::Bevel => Color32::from_rgb(0xf5, 0x9e, 0x0b),     // żółty (zacięcia)
            Layer::Allowance => Color32::from_rgb(0xc0, 0x84, 0xfc), // fioletowy (naddatki)
            Layer::Strip => Color32::from_rgb(0x9a, 0xa7, 0xb2),     // stalowo-błękitny neutralny (listwy)
            Layer::Machining => Color32::from_rgb(0x4a, 0xde, 0x80), // jasny zielony (obróbki)
            Layer::Dims => Color32::from_rgb(0x73, 0x7c, 0x88),      // szary (wymiary)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerState {
    pub visible: [bool; 6],
    pub focus: Option<Layer>,
}

impl Default for LayerState {
    fn default() -> Self {
        Self {
            visible: [true; 6],
            focus: None,
        }
    }
}

impl LayerState {
    /// 0.0 = ukryta (wyłączone oko), 0.12 = mocno zgaszona (inna warstwa w skupieniu lub aktywne narzędzie),
    /// 1.0 = pełna widoczność.
    pub fn alpha(&self, l: Layer) -> f32 {
        if !self.visible[l.idx()] {
            0.0
        } else if self.focus.is_some_and(|f| f != l) {
            0.12
        } else {
            1.0
        }
    }

    /// Etykiety wartości (+5,0, ∠15°, PCV) rysuj tylko dla warstwy w skupieniu.
    pub fn show_labels(&self, l: Layer) -> bool {
        self.focus == Some(l)
    }

    pub fn tint(&self, l: Layer, c: Color32) -> Color32 {
        c.gamma_multiply(self.alpha(l))
    }

    pub fn hidden_count(&self) -> usize {
        self.visible.iter().filter(|v| !**v).count()
    }

    pub fn set_focus(&mut self, l: Option<Layer>) {
        self.focus = l;
        if let Some(l) = l {
            self.visible[l.idx()] = true;
        }
    }

    pub fn toggle_focus(&mut self, l: Layer) {
        self.set_focus(if self.focus == Some(l) {
            None
        } else {
            Some(l)
        });
    }

    /// Tab / Shift+Tab: None → Band → … → Dims → None. Przywraca widoczność wszystkich.
    pub fn cycle(&mut self, dir: i32) {
        let order: Vec<Option<Layer>> = std::iter::once(None)
            .chain(Layer::ALL.iter().copied().map(Some))
            .collect();
        let i = order.iter().position(|x| *x == self.focus).unwrap_or(0) as i32;
        self.focus = order[(i + dir).rem_euclid(order.len() as i32) as usize];
        self.visible = [true; 6];
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

// ───────────── Karta Warstw (bez bocznej strzałki — sterowana ikoną na pasku narzędzi) ─────────────

pub struct LayerDock {
    pub open: bool,
}

impl Default for LayerDock {
    fn default() -> Self {
        Self { open: false }
    }
}

impl LayerDock {
    /// Karta warstw dla trybu Formatki (kompaktowa, w prawym górnym rogu pod paskiem stanu formatki).
    pub fn show(&mut self, ctx: &Context, canvas: Rect, st: &mut LayerState, counts: &[usize; 6]) {
        if !self.open {
            return;
        }
        const BODY_W: f32 = 128.0;
        const ROW_H: f32 = 25.0;

        let bg = Color32::from_rgb(0x11, 0x12, 0x14);
        let line = Color32::from_rgb(0x33, 0x36, 0x3c);
        let x = (canvas.right() - 14.0 - BODY_W).max(canvas.left() + 8.0);
        let y = canvas.top() + 40.0;

        Area::new(Id::new("layer_dock"))
            .order(Order::Foreground)
            .fixed_pos(pos2(x, y))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, line))
                    .show(ui, |ui| {
                        ui.set_width(BODY_W);
                        let (hdr_rect, _) = ui.allocate_exact_size(vec2(BODY_W, 26.0), Sense::hover());
                        let p = ui.painter();
                        p.text(
                            pos2(hdr_rect.left() + 8.0, hdr_rect.center().y),
                            Align2::LEFT_CENTER,
                            "WARSTWY",
                            FontId::proportional(10.5),
                            Color32::from_rgb(130, 138, 148),
                        );
                        let all_eye_rect = Rect::from_min_size(
                            pos2(hdr_rect.right() - 24.0, hdr_rect.center().y - 10.0),
                            vec2(20.0, 20.0),
                        );
                        let all_resp = ui
                            .interact(all_eye_rect, ui.id().with("layers_all_eye"), Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Pokaż wszystkie warstwy (0)");
                        let has_filtered = st.hidden_count() > 0 || st.focus.is_some();
                        let eye_col = if all_resp.hovered() {
                            Color32::WHITE
                        } else if has_filtered {
                            Color32::from_rgb(56, 189, 248)
                        } else {
                            Color32::from_rgb(140, 148, 158)
                        };
                        paint_eye(p, all_eye_rect.center(), true, eye_col);
                        if all_resp.clicked() {
                            st.reset();
                        }
                        p.line_segment(
                            [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
                            Stroke::new(1.0_f32, Color32::from_rgb(0x23, 0x26, 0x2b)),
                        );

                        for l in Layer::ALL {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(BODY_W, ROW_H), Sense::hover());
                            let eye_hit = Rect::from_min_max(
                                rect.min,
                                pos2(rect.left() + 26.0, rect.bottom()),
                            );
                            let body_hit = Rect::from_min_max(
                                pos2(rect.left() + 26.0, rect.top()),
                                rect.max,
                            );
                            let eye_resp = ui.interact(
                                eye_hit,
                                ui.id().with(("layer_eye", l.idx())),
                                Sense::click(),
                            );
                            let body_resp = ui.interact(
                                body_hit,
                                ui.id().with(("layer_body", l.idx())),
                                Sense::click(),
                            );

                            let hovered = eye_resp.hovered() || body_resp.hovered();
                            if hovered {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }

                            // klik w oko = pokaż/ukryj; klik w nazwę wiersza = skupienie
                            if eye_resp.clicked() {
                                st.visible[l.idx()] = !st.visible[l.idx()];
                                if !st.visible[l.idx()] && st.focus == Some(l) {
                                    st.focus = None;
                                }
                            } else if body_resp.clicked() {
                                st.toggle_focus(l);
                            }

                            let p = ui.painter();
                            let on = st.focus == Some(l);
                            if on || hovered {
                                p.rect_filled(
                                    rect,
                                    CornerRadius::ZERO,
                                    Color32::from_rgb(0x14, 0x22, 0x2a),
                                );
                            }
                            if on {
                                p.rect_filled(
                                    Rect::from_min_size(rect.min, vec2(3.0, ROW_H)),
                                    CornerRadius::ZERO,
                                    l.color(),
                                );
                            }
                            let dim = if st.visible[l.idx()] { 1.0 } else { 0.45 };
                            paint_eye(
                                p,
                                eye_hit.center(),
                                st.visible[l.idx()],
                                Color32::GRAY.gamma_multiply(dim),
                            );
                            p.rect_filled(
                                Rect::from_center_size(
                                    pos2(rect.left() + 31.0, rect.center().y),
                                    vec2(8.0, 8.0),
                                ),
                                CornerRadius::same(2),
                                l.color().gamma_multiply(dim),
                            );
                            p.text(
                                pos2(rect.left() + 41.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                l.name(),
                                FontId::proportional(11.5),
                                Color32::LIGHT_GRAY.gamma_multiply(dim),
                            );
                            p.text(
                                pos2(rect.right() - 7.0, rect.center().y),
                                Align2::RIGHT_CENTER,
                                counts[l.idx()].to_string(),
                                FontId::monospace(10.5),
                                Color32::DARK_GRAY,
                            );
                        }
                    });
            });
    }

    /// Karta warstw dla trybu Wiertarka (kompaktowa, w prawym górnym rogu płótna).
    pub fn show_drill_layers(
        &mut self,
        ctx: &Context,
        canvas: Rect,
        vp: &mut ViewportState,
        counts: &[usize; 7],
    ) {
        if !self.open {
            return;
        }
        const BODY_W: f32 = 148.0;
        const ROW_H: f32 = 25.0;

        let bg = Color32::from_rgb(0x11, 0x12, 0x14);
        let line = Color32::from_rgb(0x33, 0x36, 0x3c);
        let x = (canvas.right() - 14.0 - BODY_W).max(canvas.left() + 8.0);
        let y = canvas.top() + 14.0;

        Area::new(Id::new("drill_layer_dock"))
            .order(Order::Foreground)
            .fixed_pos(pos2(x, y))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, line))
                    .show(ui, |ui| {
                        ui.set_width(BODY_W);
                        let (hdr_rect, _) = ui.allocate_exact_size(vec2(BODY_W, 26.0), Sense::hover());
                        let p = ui.painter();
                        p.text(
                            pos2(hdr_rect.left() + 8.0, hdr_rect.center().y),
                            Align2::LEFT_CENTER,
                            "WARSTWY",
                            FontId::proportional(10.5),
                            Color32::from_rgb(130, 138, 148),
                        );
                        let all_eye_rect = Rect::from_min_size(
                            pos2(hdr_rect.right() - 24.0, hdr_rect.center().y - 10.0),
                            vec2(20.0, 20.0),
                        );
                        let all_resp = ui
                            .interact(all_eye_rect, ui.id().with("drill_layers_all_eye"), Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Pokaż wszystkie warstwy");
                        let has_hidden = !vp.hidden_layers.is_empty();
                        let eye_col = if all_resp.hovered() {
                            Color32::WHITE
                        } else if has_hidden {
                            Color32::from_rgb(56, 189, 248)
                        } else {
                            Color32::from_rgb(140, 148, 158)
                        };
                        paint_eye(p, all_eye_rect.center(), true, eye_col);
                        if all_resp.clicked() {
                            vp.hidden_layers.clear();
                        }
                        p.line_segment(
                            [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
                            Stroke::new(1.0_f32, Color32::from_rgb(0x23, 0x26, 0x2b)),
                        );

                        for (idx, kind) in LayerKind::ALL.into_iter().enumerate() {
                            let vis = vp.is_layer_visible(kind);
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(BODY_W, ROW_H), Sense::click());
                            let eye = Rect::from_min_size(
                                rect.min + vec2(4.0, 2.5),
                                vec2(20.0, 20.0),
                            );

                            if resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                vp.toggle_layer(kind);
                            }

                            let p = ui.painter();
                            if resp.hovered() {
                                p.rect_filled(
                                    rect,
                                    CornerRadius::ZERO,
                                    Color32::from_rgb(0x14, 0x22, 0x2a),
                                );
                            }
                            let dim = if vis { 1.0 } else { 0.45 };
                            paint_eye(p, eye.center(), vis, Color32::GRAY.gamma_multiply(dim));
                            p.rect_filled(
                                Rect::from_center_size(
                                    pos2(rect.left() + 31.0, rect.center().y),
                                    vec2(8.0, 8.0),
                                ),
                                CornerRadius::same(2),
                                kind.color().gamma_multiply(dim),
                            );
                            let short_name = match kind {
                                LayerKind::VDrill => "Wierc. pion.",
                                LayerKind::SDrill => "Wierc. bocz.",
                                LayerKind::Lamello => "Lamello P14",
                                LayerKind::Cabineo => "Cabineo",
                                LayerKind::Groove => "Nuta / Wręg",
                                LayerKind::Mill => "Frezowanie",
                                LayerKind::Edge => "Obrzeże",
                            };
                            p.text(
                                pos2(rect.left() + 41.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                short_name,
                                FontId::proportional(11.5),
                                Color32::LIGHT_GRAY.gamma_multiply(dim),
                            );
                            p.text(
                                pos2(rect.right() - 7.0, rect.center().y),
                                Align2::RIGHT_CENTER,
                                counts[idx].to_string(),
                                FontId::monospace(10.5),
                                Color32::DARK_GRAY,
                            );
                        }
                    });
            });
    }
}

fn paint_eye(p: &Painter, c: Pos2, on: bool, col: Color32) {
    let s = Stroke::new(1.3_f32, col);
    p.circle_stroke(c, 5.0_f32, s);
    if on {
        p.circle_filled(c, 1.8_f32, col);
    } else {
        p.line_segment([c + vec2(-6.0, 6.0), c + vec2(6.0, -6.0)], s);
    }
}

// ───────────── Skróty ─────────────

pub fn handle_keys(ctx: &Context, dock: &mut LayerDock, st: &mut LayerState) {
    // UWAGA: `wants_keyboard_input()` zawsze POZA `ctx.input_mut(...)` (egui 0.31)!
    if ctx.wants_keyboard_input() {
        return;
    }
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::SHIFT, Key::Tab) {
            st.cycle(-1);
        } else if i.consume_key(Modifiers::NONE, Key::Tab) {
            st.cycle(1);
        }
        if i.consume_key(Modifiers::NONE, Key::Num0) {
            st.reset();
        }
        for (k, l) in [
            (Key::Num1, Layer::Band),
            (Key::Num2, Layer::Bevel),
            (Key::Num3, Layer::Allowance),
            (Key::Num4, Layer::Strip),
            (Key::Num5, Layer::Machining),
            (Key::Num6, Layer::Dims),
        ] {
            if i.consume_key(Modifiers::NONE, k) {
                st.set_focus(Some(l));
            }
        }
        if i.consume_key(Modifiers::NONE, Key::L) {
            dock.open = !dock.open;
        }
    });
}
