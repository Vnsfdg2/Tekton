//! Wspólny komponent wysuwanej szuflady (`Zaawansowane`) dla wszystkich trybów aplikacji
//! (Formatki & CSV, Nesting, CIX).
//!
//! Zapewnia w każdym trybie identyczny wygląd i zachowanie:
//! - animacja `180 ms` (`ease_out_cubic`),
//! - 8-pikselowy cień nad górną krawędzią + akcentowa linia `1.5 px` (`ACC_2`),
//! - tło `rgb(18, 20, 23)` z subtelnymi pionowymi separatorami kolumn (`rgb(38, 42, 47)`),
//! - warstwa szuflady `Order::Middle`, a uchwyt `Zaawansowane` zawsze na `Order::Foreground`
//!   (dzięki czemu wysunięta szuflada nigdy nie zasłania przycisku uchwytu),
//! - zamykanie klawiszem `Esc` oraz kliknięciem w płótno powyżej szuflady.

use crate::theme::*;
use crate::ui_kit::{self, Icon, draw_icon, ease_out_cubic, lerp_color};
use egui::{
    Align2, Color32, FontId, Frame, Margin, Order, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

pub struct SlideDrawerSpec<'a> {
    pub id_salt: &'a str,
    pub label: &'a str,
    pub center_left_x: f32,
    pub center_width: f32,
    pub bottom_bar_top_y: f32,
    pub full_height: f32,
    pub ncols: usize,
    pub show_handle: bool,
    pub hint_open: &'a str,
    pub hint_closed: &'a str,
}

pub struct SlideDrawerGeometry {
    pub pull_rect: Rect,
    pub drawer_rect: Option<Rect>,
    pub content_alpha: f32,
}

/// Wylicza animowaną geometrię szuflady i uchwytu (do przekazania m.in. jako strefa przesłonięcia płótna).
pub fn compute_drawer_geometry(
    ctx: &egui::Context,
    open: bool,
    spec: &SlideDrawerSpec<'_>,
) -> SlideDrawerGeometry {
    let raw_t = ctx.animate_bool_with_time(
        egui::Id::new((spec.id_salt, "anim")),
        open,
        0.18,
    );
    let eased_t = ease_out_cubic(raw_t);
    let max_h = spec.full_height.min(ctx.screen_rect().height() * 0.45);
    let cur_h = max_h * eased_t;

    let pull_w = 126.0_f32;
    let pull_h = 19.0_f32;
    let pull_rect = Rect::from_center_size(
        Pos2::new(
            spec.center_left_x + spec.center_width * 0.5,
            spec.bottom_bar_top_y - 1.0,
        ),
        Vec2::new(pull_w, pull_h),
    );

    let drawer_rect = (cur_h > 1.0).then(|| {
        Rect::from_min_max(
            Pos2::new(
                spec.center_left_x,
                (spec.bottom_bar_top_y - cur_h).max(40.0_f32),
            ),
            Pos2::new(spec.center_left_x + spec.center_width, spec.bottom_bar_top_y),
        )
    });
    let content_alpha = ((raw_t - 0.35) / 0.65).clamp(0.0, 1.0);

    SlideDrawerGeometry {
        pull_rect,
        drawer_rect,
        content_alpha,
    }
}

/// Rysuje panel wysuwanej szuflady (`Order::Middle`) oraz uchwyt (`Order::Foreground`).
/// Zwraca `true`, jeśli szuflada była w tej klatce narysowana.
pub fn draw_slide_drawer<F>(
    ctx: &egui::Context,
    open: &mut bool,
    spec: &SlideDrawerSpec<'_>,
    geom: &SlideDrawerGeometry,
    draw_contents: F,
) where
    F: FnOnce(&mut Ui, Rect),
{
    if *open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        *open = false;
    }

    if let Some(d_rect) = geom.drawer_rect {
        let area_resp = egui::Area::new(egui::Id::new((spec.id_salt, "panel")))
            .order(Order::Middle)
            .fixed_pos(d_rect.left_top())
            .show(ctx, |ui| {
                ui.set_min_size(d_rect.size());
                ui.set_max_size(d_rect.size());
                ui.set_clip_rect(d_rect.expand2(Vec2::new(0.0, 10.0)));

                // Subtelny cień 8 px nad górną krawędzią szuflady
                let p = ui.painter();
                for band in 0..4 {
                    let y0 = d_rect.top() - (band as f32 + 1.0) * 2.0;
                    let a = (38_u8).saturating_sub(band * 9);
                    p.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(d_rect.left(), y0),
                            Pos2::new(d_rect.right(), y0 + 2.0),
                        ),
                        0.0_f32,
                        Color32::from_rgba_unmultiplied(0, 0, 0, a),
                    );
                }

                Frame::NONE
                    .fill(Color32::from_rgb(18, 20, 23))
                    .stroke(Stroke::NONE)
                    .inner_margin(Margin::ZERO)
                    .show(ui, |ui| {
                        ui.set_width(d_rect.width().max(200.0_f32));
                        ui.set_height(d_rect.height().max(40.0_f32));
                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                        ui.painter().line_segment(
                            [d_rect.left_top(), d_rect.right_top()],
                            Stroke::new(1.5_f32, ACC_2),
                        );

                        // Subtelne pionowe linie podziału 1 px między kolumnami
                        let div_col = Color32::from_rgb(38, 42, 47);
                        let ncols = spec.ncols.max(1);
                        for di in 1..ncols {
                            let x = d_rect.left()
                                + (d_rect.width() * di as f32 / ncols as f32).round();
                            ui.painter().line_segment(
                                [Pos2::new(x, d_rect.top() + 1.5), Pos2::new(x, d_rect.bottom())],
                                Stroke::new(1.0_f32, div_col),
                            );
                        }

                        if geom.content_alpha <= 0.02 {
                            return;
                        }
                        ui.multiply_opacity(geom.content_alpha);
                        draw_contents(ui, d_rect);
                    });
            });

        // Kliknięcie poza szufladą (w płótno powyżej) zamyka szufladę
        if *open && ctx.input(|i| i.pointer.primary_clicked()) {
            if let Some(ptr) = ctx.input(|i| i.pointer.interact_pos()) {
                let win_r = area_resp.response.rect;
                if ptr.y < win_r.top() && !geom.pull_rect.contains(ptr) {
                    *open = false;
                }
            }
        }
    }

    // Uchwyt wysuwania na Order::Foreground — zawsze nad szufladą, nigdy nie zasłonięty
    if spec.show_handle {
        egui::Area::new(egui::Id::new((spec.id_salt, "pull_handle")))
            .order(Order::Foreground)
            .fixed_pos(geom.pull_rect.min)
            .show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(geom.pull_rect.size(), Sense::click());
                let hov = resp.hovered();
                let hov_t = ctx.animate_bool_with_time(
                    egui::Id::new((spec.id_salt, "pull_hov")),
                    hov || *open,
                    0.12,
                );
                let bg = lerp_color(BG_2, BG_PRI, hov_t * 0.85);
                let bd = lerp_color(LINE_2, ACC_2, hov_t);
                let fg = lerp_color(TX_2, PRI_TX, hov_t);

                let p = ui.painter();
                p.rect_filled(r, 0.0_f32, bg);
                p.rect_stroke(r, 0.0_f32, Stroke::new(1.0_f32, bd), StrokeKind::Inside);

                let font = FontId::proportional(FS_SM);
                let txt_w = p
                    .layout_no_wrap(spec.label.to_string(), font.clone(), fg)
                    .size()
                    .x;
                let content_w = 10.0 + 5.0 + txt_w;
                let mut x = r.center().x - content_w * 0.5;
                let cy = r.center().y;
                let chev_r = Rect::from_min_size(Pos2::new(x, cy - 5.0), Vec2::new(10.0, 10.0));
                draw_icon(
                    p,
                    if *open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronUp
                    },
                    chev_r,
                    fg,
                );
                x += 15.0;

                p.text(
                    Pos2::new(x, cy),
                    Align2::LEFT_CENTER,
                    spec.label,
                    font,
                    fg,
                );

                if hov {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    ui_kit::set_hint(
                        ctx,
                        if *open {
                            spec.hint_open
                        } else {
                            spec.hint_closed
                        },
                    );
                }
                if resp.clicked() {
                    *open = !*open;
                }
            });
    }
}

/// Wspólna karta sekcji w szufladzie (identyczna z `draw_adv_card` z Nestingu).
pub fn draw_drawer_section<F>(ui: &mut Ui, title: &str, body: F)
where
    F: FnOnce(&mut Ui),
{
    Frame::NONE
        .inner_margin(Margin {
            left: 14,
            right: 14,
            top: 10,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            ui.label(
                egui::RichText::new(title)
                    .size(10.0_f32)
                    .strong()
                    .color(TX_3),
            );
            body(ui);
        });
}
