use crate::theme::*;
use crate::ui_kit::{self, Icon, show_context_menu};
use egui::{
    Align2, Color32, FontId, Key, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};
use tekton_core::clamps::{compute_clamps, op_bbox_mm};
use tekton_core::config::AppConfig;
use tekton_core::csv_edges::CsvPartMatchInfo;
use tekton_core::dxf_writer::{
    DxfEntity, DxfScene, aci_to_rgb, tessellate_dxf_open_polyline, tessellate_dxf_polyline,
};
use tekton_core::format_num;
use tekton_core::lamello_p14::{self, Edge, P14, Pt};
use tekton_core::mill_planner::{
    is_editable_milling_op, plan_operation_passes, tessellate_open_chain,
};
use tekton_core::model::{
    GrainDirection, MachiningRoute, OpTarget, Operation, PanelProgram, groove_saw_passes,
    groove_uses_saw_blade, tessellate_loop,
};
use tekton_core::transforms::PanelTransform;
use std::collections::HashSet;
use std::f64::consts::PI;

/// Kolor limonkowego narzędzia przypisywania obróbek (AUTO / NESTING / WIERTARKA / OTWORY)
/// oraz warstwy `Layer::Machining`.
pub const COL_OP_TOOL: Color32 = Color32::from_rgb(0x95, 0xd6, 0x24);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpAssignMode {
    #[default]
    Auto,
    Nesting,
    DrillScx,
    Holes,
    Disable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PartsCanvasTool {
    #[default]
    Select,
    /// Narzędzie dodawania / usuwania obrzeża na wskazanym boku (prosty F1–F4 lub skośny S1…).
    ToggleEdgeBand,
    /// Narzędzie dodawania naddatku prostopadłego na wskazany bok (prosty F1–F4 lub skośny S1…).
    AddAllowance,
    /// Narzędzie dodawania listwy ochronnej (100 mm) w kącie rozwartym równolegle do skosu.
    AddSlantStrip,
    /// Narzędzie rysowania skosu krawędzi przez grubość (pozytywny z góry / negatywny od dołu).
    AddBevel,
    /// Narzędzie oznaczania strony powierzchni płyty (AKRYL / PLECY / Brak) — kliknięcie w środek formatki.
    ToggleSurfaceFace,
    /// Limonkowane narzędzie przypisywania obróbek do maszyny (AUTO / NESTING / WIERTARKA / OTWORY).
    AssignOpTarget,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewportAction {
    None,
    Transform(PanelTransform),
    ResetTransforms,
    OpenMillEditor(usize),
    ApplyOpAssign {
        op_idx: usize,
        mode: OpAssignMode,
    },
    CycleRoute,
    OpenCsvTable,
    CycleSideProfileView,
    CycleSurfaceFace,
    SetSurfaceFace(tekton_core::step_csv_pairing::SurfaceFace),
    ToggleLayers,
    SetEdgeOrder(tekton_core::edge_code::EdgeBandOrder),
    SetAllEdges(bool),
    SetStripDims {
        width_mm: f64,
        length_mm: f64,
    },
    ToggleEdgeBand {
        seg_idx: Option<usize>,
        face: u8,
        force_remove: bool,
    },
    ToggleEdgeAllowance {
        seg_idx: Option<usize>,
        face: u8,
        amount_mm: f64,
    },
    ToggleSlantStrip {
        seg_idx: usize,
        slant_no: usize,
    },
    ToggleEdgeBevel {
        seg_idx: Option<usize>,
        face: u8,
        angle_deg: f64,
        positive: bool,
    },
}

/// Konfiguracja wizualnej nakładki dla Etapu 1 („Formatki & CSV”) — wyłącza elementy wiertarki
/// (łapy, bolec, gizmo `(0,0)`, obracanie pod łapy) i rysuje dane STEP ↔ CSV bezpośrednio na formatce.
pub struct PartsCsvOverlay<'a> {
    pub route: MachiningRoute,
    pub is_manual_route: bool,
    pub csv_loaded: bool,
    pub csv_match: Option<&'a CsvPartMatchInfo>,
    pub allowance: Option<&'a tekton_core::step_csv_pairing::NestingAllowance>,
    pub edge_allowances: &'a [tekton_core::step_csv_pairing::EdgeAllowance],
    pub slant_strips: &'a [tekton_core::step_csv_pairing::SlantStrip],
    pub edge_bevels: &'a [tekton_core::step_csv_pairing::EdgeBevel],
    pub surface_face: tekton_core::step_csv_pairing::SurfaceFace,
    pub edge_code: Option<&'a str>,
    pub edge_order: tekton_core::edge_code::EdgeBandOrder,
    pub panel_name: &'a str,
    pub side_profiles: Option<tekton_core::step_parser::PanelSideProfiles>,
    pub show_profile_xz: bool,
    pub show_profile_yz: bool,
    /// 0 = wył./auto, 1 = górny bok (X-Z), 2 = boczny (Y-Z)
    pub side_profile_cycle_state: u8,
    pub strip_width_mm: f64,
    pub strip_length_mm: f64,
    pub layers: Option<&'a crate::layers::LayerState>,
    pub layers_open: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Cad,
    Dxf2D,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    Op(usize),
    Edge(u8),
}

pub struct ViewportState {
    pub zoom: f32,
    pub pan: Vec2,
    pub view_mode: ViewMode,
    pub show_grid: bool,
    pub cursor_mm: Option<(f64, f64)>,
    pub hovered_op: Option<usize>,
    pub hovered_edge: Option<u8>,
    pub hovered_dxf_entity: Option<usize>,
    pub selected_dxf_entity: Option<usize>,
    pub hidden_layers: HashSet<LayerKind>,
    pub hidden_dxf_layers: HashSet<String>,
    pub ctx_menu_pos: Option<Pos2>,
    pub ctx_menu_op: Option<usize>,
    pub active_parts_tool: PartsCanvasTool,
    pub allowance_input_mm: f64,
    /// Kąt skosu ze znakiem: `+10°..+89°` = pozytywny (widoczny z góry), `-89°..-10°` = negatywny (ścięty w dół).
    pub bevel_signed_angle_deg: f64,
    pub op_assign_mode: OpAssignMode,
}

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            view_mode: ViewMode::Cad,
            show_grid: true,
            cursor_mm: None,
            hovered_op: None,
            hovered_edge: None,
            hovered_dxf_entity: None,
            selected_dxf_entity: None,
            hidden_layers: HashSet::new(),
            hidden_dxf_layers: HashSet::new(),
            ctx_menu_pos: None,
            ctx_menu_op: None,
            active_parts_tool: PartsCanvasTool::Select,
            allowance_input_mm: 50.0,
            bevel_signed_angle_deg: 45.0,
            op_assign_mode: OpAssignMode::Auto,
        }
    }
}

impl ViewportState {
    pub fn reset_camera(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    pub fn is_layer_visible(&self, kind: LayerKind) -> bool {
        !self.hidden_layers.contains(&kind)
    }

    pub fn toggle_layer(&mut self, kind: LayerKind) {
        if !self.hidden_layers.remove(&kind) {
            self.hidden_layers.insert(kind);
        }
    }

    pub fn is_dxf_layer_visible(&self, name: &str) -> bool {
        !self.hidden_dxf_layers.contains(&name.to_ascii_uppercase())
    }

    pub fn toggle_dxf_layer(&mut self, name: &str) {
        let key = name.to_ascii_uppercase();
        if !self.hidden_dxf_layers.remove(&key) {
            self.hidden_dxf_layers.insert(key);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_cad_viewport(
    ui: &mut egui::Ui,
    panel: &PanelProgram,
    ghost_ops: &[Operation],
    cfg: &AppConfig,
    vp: &mut ViewportState,
    selection: &mut Option<Selection>,
    external_hover_edge: Option<u8>,
    external_hover_outline_seg: Option<usize>,
    has_user_transforms: bool,
    manual_skip: bool,
    is_upside_down_side: bool,
    is_second_pass: bool,
    layers_open: bool,
    parts_csv_overlay: Option<&PartsCsvOverlay<'_>>,
) -> ViewportAction {
    let available = ui.available_rect_before_wrap();
    let (response, painter) = ui.allocate_painter(available.size(), Sense::click_and_drag());
    let rect = response.rect;
    let is_parts_csv_stage = parts_csv_overlay.is_some();

    painter.rect_filled(rect, 0.0_f32, BG_CANVAS);

    // Stałe marginesy w Etapie 1 — włączanie/wyłączanie widoków z boków NIE przesuwa formatki (zero mignięcia!)
    let pad_l = if is_parts_csv_stage { 126.0_f32 } else { 74.0_f32 };
    let pad_r = 74.0_f32;
    let pad_t = if is_parts_csv_stage { 98.0_f32 } else { 68.0_f32 };
    let pad_b = if is_parts_csv_stage || is_upside_down_side {
        92.0_f32
    } else {
        72.0_f32
    };
    let ex_t = if is_parts_csv_stage { 10.0_f32 } else { 68.0_f32 };
    let ex_r = if is_parts_csv_stage {
        10.0_f32
    } else {
        (cfg.pin_dx_mm as f32 + cfg.pin_dia_mm as f32 * 0.5).max(20.0) + 12.0
    };

    let pl = panel.length.max(1.0) as f32;
    let pw = panel.width.max(1.0) as f32;

    let usable_w = (rect.width() - pad_l - pad_r).max(80.0);
    let usable_h = (rect.height() - pad_t - pad_b).max(80.0);
    let zoom_pivot = Pos2::new(
        rect.left() + pad_l + usable_w * 0.5,
        rect.top() + pad_t + usable_h * 0.5,
    );

    if response.double_clicked_by(PointerButton::Middle) {
        vp.reset_camera();
    }

    if response.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.1 {
            let old_zoom = vp.zoom;
            let factor = if scroll > 0.0 { 1.14_f32 } else { 1.0 / 1.14_f32 };
            let new_zoom = (old_zoom * factor).clamp(0.45, 8.0);
            let ratio = new_zoom / old_zoom;
            let anchor = response.hover_pos().unwrap_or(zoom_pivot);
            vp.pan = (anchor - zoom_pivot) * (1.0 - ratio) + vp.pan * ratio;
            vp.zoom = new_zoom;
        }
    }

    let is_panning = response.dragged_by(PointerButton::Middle)
        || response.dragged_by(PointerButton::Primary)
        || (ui.input(|i| i.key_down(Key::Space)) && response.dragged());
    if is_panning {
        vp.pan += response.drag_delta();
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    let base_scale = (usable_w / (pl + ex_r)).min(usable_h / (pw + ex_t)).max(0.02);
    let scale = base_scale * vp.zoom;

    let cw_px = (pl + ex_r) * scale;
    let ch_px = (pw + ex_t) * scale;
    // Punkt zerowy (0,0) w prawym górnym narożniku formatki (zgodnie z NangXinPCDrillCAM przy MachiningPoint="1"):
    // X rośnie od prawej (0) w lewo (Length), Y rośnie od góry (0) w dół (Width).
    let ox_left = rect.left() + pad_l + (usable_w - cw_px) * 0.5 + vp.pan.x;
    let ox_right = ox_left + pl * scale;
    let oy_top = rect.top() + pad_t + (usable_h - ch_px) * 0.5 + ex_t * scale + vp.pan.y;
    let oy_bottom = oy_top + pw * scale;

    let sx = |x_mm: f64| -> f32 { ox_right - (x_mm as f32) * scale };
    let sy = |y_mm: f64| -> f32 { oy_top + (y_mm as f32) * scale };

    let pointer_pos = response.hover_pos();
    if let Some(pointer) = pointer_pos {
        let mx = ((ox_right - pointer.x) / scale) as f64;
        let my = ((pointer.y - oy_top) / scale) as f64;
        vp.cursor_mm = Some((mx, my));
    } else {
        vp.cursor_mm = None;
    }

    // 1. Siatka zakotwiczona w punkcie (0,0) w prawym górnym narożniku
    if vp.show_grid {
        draw_metric_grid(&painter, rect, ox_right, oy_top, scale, cfg.grid_step_mm as f32);
    }

    let board_rect = Rect::from_min_max(
        Pos2::new(ox_left, oy_top),
        Pos2::new(ox_right, oy_bottom),
    );

    // 2. Realny kontur <Outline> formatki (albo prostokąt L×W) — w trybie Wiertarki odwrócona strona ma turkusowe oznaczenie
    let show_upside_down = !is_parts_csv_stage && is_upside_down_side;
    let (board_fill, board_stroke) = if show_upside_down {
        (
            Color32::from_rgb(16, 30, 31),
            Stroke::new(1.8_f32, Color32::from_rgb(56, 198, 182)),
        )
    } else {
        (
            Color32::from_rgb(22, 25, 28),
            Stroke::new(1.1_f32, Color32::from_rgb(64, 72, 80)),
        )
    };

    let board_poly_pts: Vec<Pos2> = if panel.outline.len() >= 3 {
        let outline_mm = tessellate_loop(&panel.outline, 8.0);
        outline_mm
            .iter()
            .map(|p| Pos2::new(sx(p[0]), sy(p[1])))
            .collect()
    } else {
        vec![
            board_rect.left_top(),
            board_rect.right_top(),
            board_rect.right_bottom(),
            board_rect.left_bottom(),
        ]
    };

    if panel.outline.len() >= 3 {
        draw_filled_concave_poly(&painter, &board_poly_pts, board_fill);
    } else {
        painter.rect_filled(board_rect, 0.0_f32, board_fill);
    }

    // 2a. Warstwa powierzchni AKRYL (połysk przycięty dokładnie do wielokąta formatki) lub PLECY (kropki)
    //     Rysowana bezpośrednio nad wypełnieniem płyty, POD obrysem konturu, słojem, obrzeżami i wszystkimi otworami.
    if let Some(ovl) = parts_csv_overlay {
        use tekton_core::step_csv_pairing::SurfaceFace;
        if board_rect.width() > 24.0 && board_rect.height() > 24.0 {
            let wm_center = polygon_visual_center(&board_poly_pts).unwrap_or(board_rect.center());
            let wm_size =
                (board_rect.width().min(board_rect.height()) * 0.19).clamp(13.0, 38.0);
            match ovl.surface_face {
                SurfaceFace::AcrylicTop => {
                    draw_diagonal_gloss_gradient_poly(&painter, &board_poly_pts, board_rect);
                    painter.text(
                        wm_center,
                        Align2::CENTER_CENTER,
                        "AKRYL",
                        FontId::monospace(wm_size),
                        Color32::from_rgba_unmultiplied(56, 189, 248, 36),
                    );
                }
                SurfaceFace::BackerTop => {
                    // Kropkowanie pleców (strona przeciwprężna) przycięte do konturu formatki
                    let inner_clip = board_rect.shrink(3.0);
                    let dot_col = Color32::from_rgba_unmultiplied(148, 163, 184, 34);
                    let step = 14.0_f32;
                    let mut y = inner_clip.top() + step * 0.5;
                    while y < inner_clip.bottom() {
                        let mut x = inner_clip.left() + step * 0.5;
                        while x < inner_clip.right() {
                            let pt = Pos2::new(x, y);
                            if point_in_poly_screen(pt, &board_poly_pts) {
                                painter.circle_filled(pt, 1.1_f32, dot_col);
                            }
                            x += step;
                        }
                        y += step;
                    }
                    painter.text(
                        wm_center,
                        Align2::CENTER_CENTER,
                        "PLECY",
                        FontId::monospace(wm_size),
                        Color32::from_rgba_unmultiplied(148, 163, 184, 42),
                    );
                }
                SurfaceFace::None => {}
            }
        }
    }

    if panel.outline.len() >= 3 {
        if !board_poly_pts.is_empty() {
            let mut closed = board_poly_pts.clone();
            closed.push(closed[0]);
            painter.add(Shape::line(closed, board_stroke));
        }
    } else {
        painter.rect_stroke(board_rect, 0.0_f32, board_stroke, StrokeKind::Outside);
    }

    if show_upside_down {
        let inner_r = board_rect.shrink(4.0);
        if inner_r.width() > 16.0 && inner_r.height() > 16.0 {
            let dash_col = Color32::from_rgba_unmultiplied(56, 198, 182, 85);
            let corners = [
                inner_r.left_top(),
                inner_r.right_top(),
                inner_r.right_bottom(),
                inner_r.left_bottom(),
            ];
            draw_dashed_closed_poly(&painter, &corners, 7.0, 6.0, Stroke::new(1.0_f32, dash_col));
        }
    }

    if !is_parts_csv_stage && panel.operations.is_empty() && ghost_ops.is_empty() {
        draw_diagonal_hatch(&painter, board_rect, 12.0, Color32::from_rgb(44, 49, 53));
        let txt = if cfg.skip_empty_panels {
            "FORMATKA PUSTA — POMINIĘTA PRZY EKSPORCIE"
        } else {
            "FORMATKA PUSTA"
        };
        painter.text(
            board_rect.center(),
            Align2::CENTER_CENTER,
            txt,
            FontId::monospace(12.5_f32),
            Color32::from_rgb(122, 130, 136),
        );
    }

    // 2b. Ręczne naddatki, listwy ochronne (LST), skosy oraz interaktywne narzędzia krawędzi (w tym Obrzeża)
    let mut tool_action = ViewportAction::None;
    let mut top_visual_y = oy_top;
    let mut left_visual_x = ox_left;

    // Zbuduj listę odcinków konturu w mm z zewnętrzną normalną (nx, ny) — używana zarówno w Etapie 1, jak i dla narzędzia Obrzeży w Etapie 2
    let poly_mm: Vec<tekton_core::model::Point2> = if panel.outline.len() >= 3 {
        panel.outline.clone()
    } else {
        vec![
            tekton_core::model::Point2::new(0.0, 0.0),
            tekton_core::model::Point2::new(panel.length, 0.0),
            tekton_core::model::Point2::new(panel.length, panel.width),
            tekton_core::model::Point2::new(0.0, panel.width),
        ]
    };
    let n_poly = poly_mm.len();
    let ccw = tekton_core::model::loop_signed_area_2d(&poly_mm) >= 0.0;
    let tol_seg = 1.0_f64;

    struct SegGeom {
        seg_idx: usize,
        face: u8,
        slant_no: usize,
        a: (f64, f64),
        b: (f64, f64),
        n_out: (f64, f64),
        scr_a: Pos2,
        scr_b: Pos2,
    }

    let mut segs: Vec<SegGeom> = Vec::with_capacity(n_poly);
    let mut slant_counter = 0usize;
    for i in 0..n_poly {
        let a = poly_mm[i];
        if a.bulge.abs() > 1e-4 {
            continue;
        }
        let b = poly_mm[(i + 1) % n_poly];
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let len_mm = dx.hypot(dy);
        if len_mm < 5.0 {
            continue;
        }
        let ux = dx / len_mm;
        let uy = dy / len_mm;
        let n_out = if ccw { (uy, -ux) } else { (-uy, ux) };
        let face: u8 = if (a.y - panel.width).abs() < tol_seg && (b.y - panel.width).abs() < tol_seg {
            1
        } else if a.y.abs() < tol_seg && b.y.abs() < tol_seg {
            2
        } else if (a.x - panel.length).abs() < tol_seg && (b.x - panel.length).abs() < tol_seg {
            3
        } else if a.x.abs() < tol_seg && b.x.abs() < tol_seg {
            4
        } else {
            0
        };
        let slant_no = if face == 0 {
            slant_counter += 1;
            slant_counter
        } else {
            0
        };
        segs.push(SegGeom {
            seg_idx: i,
            face,
            slant_no,
            a: (a.x, a.y),
            b: (b.x, b.y),
            n_out,
            scr_a: Pos2::new(sx(a.x), sy(a.y)),
            scr_b: Pos2::new(sx(b.x), sy(b.y)),
        });
    }

    // Narzędzie Obrzeży działa w obu etapach (Etap 1 i Etap 2)
    if vp.active_parts_tool == PartsCanvasTool::ToggleEdgeBand {
        if let Some(ptr) = pointer_pos {
            let mut best: Option<(usize, f32)> = None;
            for (si, sg) in segs.iter().enumerate() {
                let dist = dist_point_to_seg_px(ptr, sg.scr_a, sg.scr_b);
                if dist <= 18.0 && best.map_or(true, |(_, bd)| dist < bd) {
                    best = Some((si, dist));
                }
            }
            if let Some((si, _)) = best {
                let sg = &segs[si];
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                // Uwaga: sx odwraca X (-x), sy zachowuje Y (+y), więc zewnętrzna normalna na ekranie to (-nx, +ny)!
                let out_scr = Vec2::new(-(sg.n_out.0 as f32), sg.n_out.1 as f32).normalized();
                let gap_px = (2.0_f32 * vp.zoom).clamp(1.5, 3.5);
                let band_t = (5.4_f32 * vp.zoom.sqrt()).clamp(4.4, 7.2);
                let prev_col = Color32::from_rgba_unmultiplied(255, 255, 255, 230);
                let p0 = sg.scr_a + out_scr * gap_px;
                let p1 = sg.scr_b + out_scr * gap_px;
                let p2 = sg.scr_b + out_scr * (gap_px + band_t);
                let p3 = sg.scr_a + out_scr * (gap_px + band_t);
                painter.add(Shape::convex_polygon(vec![p0, p1, p2, p3], prev_col, Stroke::NONE));
                if response.clicked() || response.secondary_clicked() {
                    tool_action = ViewportAction::ToggleEdgeBand {
                        seg_idx: if panel.outline.len() >= 3 {
                            Some(sg.seg_idx)
                        } else {
                            None
                        },
                        face: sg.face,
                        force_remove: response.secondary_clicked(),
                    };
                }
            }
        }
    }

    if let Some(ovl) = parts_csv_overlay {

        // Rysuj ciągły, połączony na narożnikach naddatek (bardzo delikatny fiolet + kreskowany środek + kreskowana krawędź)
        let al_alpha = ovl
            .layers
            .map_or(1.0_f32, |ls| ls.alpha(crate::layers::Layer::Allowance));
        if al_alpha > 0.0 && !ovl.edge_allowances.is_empty() {
            let expanded_raw = tekton_core::step_csv_pairing::compute_expanded_vertices_raw(
                &poly_mm,
                panel.length,
                panel.width,
                ovl.edge_allowances,
            );
            // Przesuń kotwice widoków bocznych poza strefę naddatku, aby przekrój NIGDY nie nachodził na naddatek!
            for pt in &expanded_raw {
                top_visual_y = top_visual_y.min(sy(pt.y));
                left_visual_x = left_visual_x.min(sx(pt.x));
            }
            let allow_fill = Color32::from_rgba_unmultiplied(168, 85, 247, 16).gamma_multiply(al_alpha);
            let allow_hatch = Color32::from_rgba_unmultiplied(192, 132, 252, 58).gamma_multiply(al_alpha);
            let allow_stroke = Stroke::new(1.5_f32, Color32::from_rgb(192, 132, 252).gamma_multiply(al_alpha));
            let allow_tx = Color32::from_rgb(216, 180, 254).gamma_multiply(al_alpha);

            for sg in &segs {
                let al_opt = ovl.edge_allowances.iter().find(|al| {
                    al.amount_mm > 0.5
                        && (al.seg_idx == Some(sg.seg_idx)
                            || (al.face != 0 && sg.face == al.face))
                });
                let Some(al) = al_opt else {
                    continue;
                };
                let i0 = sg.seg_idx;
                let i1 = (sg.seg_idx + 1) % n_poly;
                let c0 = Pos2::new(sx(poly_mm[i0].x), sy(poly_mm[i0].y));
                let c1 = Pos2::new(sx(poly_mm[i1].x), sy(poly_mm[i1].y));
                let c2 = Pos2::new(sx(expanded_raw[i1].x), sy(expanded_raw[i1].y));
                let c3 = Pos2::new(sx(expanded_raw[i0].x), sy(expanded_raw[i0].y));
                let quad = vec![c0, c1, c2, c3];
                draw_filled_concave_poly(&painter, &quad, allow_fill);
                draw_diagonal_hatch_poly(&painter, &quad, 9.0, allow_hatch);

                // Rysuj fioletową kreskowaną krawędź TYLKO na zewnętrznych krawędziach strefy naddatku
                // (nigdy dookoła nierozszerzonych boków formatki!)
                draw_dashed_segment(&painter, c3, c2, 6.0, 4.5, allow_stroke);
                let prev_idx = (i0 + n_poly - 1) % n_poly;
                let next_idx = i1;
                let has_prev = ovl.edge_allowances.iter().any(|a| {
                    a.amount_mm > 0.5
                        && (a.seg_idx == Some(prev_idx)
                            || segs.iter().any(|s| s.seg_idx == prev_idx && a.face != 0 && s.face == a.face))
                });
                let has_next = ovl.edge_allowances.iter().any(|a| {
                    a.amount_mm > 0.5
                        && (a.seg_idx == Some(next_idx)
                            || segs.iter().any(|s| s.seg_idx == next_idx && a.face != 0 && s.face == a.face))
                });
                if !has_prev {
                    draw_dashed_segment(&painter, c0, c3, 6.0, 4.5, allow_stroke);
                }
                if !has_next {
                    draw_dashed_segment(&painter, c1, c2, 6.0, 4.5, allow_stroke);
                }

                let mid = Pos2::new(
                    (c0.x + c1.x + c2.x + c3.x) * 0.25,
                    (c0.y + c1.y + c2.y + c3.y) * 0.25,
                );
                // Przesuń etykietę naddatku (+mm) wzdłuż krawędzi (w bok na poziomych, w górę na pionowych/skośnych),
                // aby nigdy nie nakładała się na oznaczenie boku F1–F4 / S1 na środku krawędzi.
                let edge_vec = c1 - c0;
                let edge_len = edge_vec.length();
                let shift_px = (edge_len * 0.22).min(30.0);
                let tan_u = if edge_len > 1.0 {
                    let u = edge_vec / edge_len;
                    if u.x.abs() >= u.y.abs() {
                        if u.x >= 0.0 { u } else { -u } // w prawo na bokach poziomych
                    } else if u.y <= 0.0 {
                        u // w górę na bokach pionowych/skośnych
                    } else {
                        -u
                    }
                } else {
                    Vec2::ZERO
                };
                painter.text(
                    mid + tan_u * shift_px,
                    Align2::CENTER_CENTER,
                    format!("+{}", format_num(al.amount_mm)),
                    FontId::monospace(9.5_f32),
                    allow_tx,
                );
            }
        }

        // Rysuj listwy ochronne w kącie rozwartym (LST-F3 100×250 — delikatny fiolet z kreskowanym środkiem)
        let st_alpha = ovl
            .layers
            .map_or(1.0_f32, |ls| ls.alpha(crate::layers::Layer::Strip));
        // Listwa LST — neutralny stalowo-błękitny (#9AA7B2)
        let strip_fill = Color32::from_rgba_unmultiplied(0x9a, 0xa7, 0xb2, 24).gamma_multiply(st_alpha);
        let strip_hatch = Color32::from_rgba_unmultiplied(0x9a, 0xa7, 0xb2, 60).gamma_multiply(st_alpha);
        let strip_stroke = Stroke::new(1.4_f32, Color32::from_rgb(0x9a, 0xa7, 0xb2).gamma_multiply(st_alpha));
        let strip_title_col = Color32::from_rgb(210, 218, 226).gamma_multiply(st_alpha);
        let strip_tx = Color32::from_rgb(0x9a, 0xa7, 0xb2).gamma_multiply(st_alpha);
        for st in ovl.slant_strips {
            if st_alpha <= 0.0 {
                break;
            }
            let quad: Vec<Pos2> = st
                .poly_mm
                .iter()
                .map(|p| {
                    let sp = Pos2::new(sx(p[0]), sy(p[1]));
                    top_visual_y = top_visual_y.min(sp.y);
                    left_visual_x = left_visual_x.min(sp.x);
                    sp
                })
                .collect();
            draw_filled_concave_poly(&painter, &quad, strip_fill);
            draw_diagonal_hatch_poly(&painter, &quad, 8.0, strip_hatch);
            draw_dashed_closed_poly(&painter, &quad, 5.0, 4.0, strip_stroke);
            let mid = Pos2::new(
                quad.iter().map(|p| p.x).sum::<f32>() * 0.25,
                quad.iter().map(|p| p.y).sum::<f32>() * 0.25,
            );
            let ftag = if st.adj_face != 0 {
                format!("LST-F{}", st.adj_face)
            } else {
                format!("LST-S{}", st.slant_no)
            };
            painter.text(
                Pos2::new(mid.x, mid.y - 6.0),
                Align2::CENTER_CENTER,
                ftag,
                FontId::monospace(10.0_f32),
                strip_title_col,
            );
            painter.text(
                Pos2::new(mid.x, mid.y + 6.0),
                Align2::CENTER_CENTER,
                format!("{}×{}", format_num(st.width_mm), format_num(st.length_mm)),
                FontId::monospace(9.5_f32),
                strip_tx,
            );
        }

        // Wariant 2: Kreskowanie ciągłymi liniami dla obu kierunków (przeciwny kąt dla negatywnego)
        // + pomarańczowa linia przerywana na końcu widocznej krawędzi skosu.
        // Kąt pochylenia wyświetlany jest wyłącznie na widoku z boku (X–Z / Y–Z).
        let bv_alpha = ovl
            .layers
            .map_or(1.0_f32, |ls| ls.alpha(crate::layers::Layer::Bevel));
        let orange_dash = Stroke::new(2.0_f32, Color32::from_rgb(245, 158, 11).gamma_multiply(bv_alpha));
        for bv in ovl.edge_bevels {
            if bv_alpha <= 0.0 {
                break;
            }
            let matched = segs.iter().find(|sg| {
                bv.seg_idx == Some(sg.seg_idx)
                    || (bv.face != 0 && sg.face == bv.face)
            });
            if let Some(sg) = matched {
                let run = bv.bevel_run_mm(panel.thickness);
                let nin = (-sg.n_out.0, -sg.n_out.1);
                let c0 = sg.scr_a;
                let c1 = sg.scr_b;
                let c2 = Pos2::new(sx(sg.b.0 + nin.0 * run), sy(sg.b.1 + nin.1 * run));
                let c3 = Pos2::new(sx(sg.a.0 + nin.0 * run), sy(sg.a.1 + nin.1 * run));
                let quad = vec![c0, c1, c2, c3];
                if bv.positive {
                    // Pozytywny (+): delikatne jasne tło + ciągłe ukośne kreskowanie (+45°)
                    draw_filled_concave_poly(
                        &painter,
                        &quad,
                        Color32::from_rgba_unmultiplied(226, 232, 240, 28),
                    );
                    draw_diagonal_hatch_poly_dir(
                        &painter,
                        &quad,
                        7.5,
                        Color32::from_rgba_unmultiplied(203, 213, 225, 120),
                        false,
                    );
                } else {
                    // Negatywny (−): ciemniejsze tło + ciągłe ukośne kreskowanie pod kątem przeciwnym (−45°)
                    draw_filled_concave_poly(
                        &painter,
                        &quad,
                        Color32::from_rgba_unmultiplied(5, 7, 10, 128),
                    );
                    draw_diagonal_hatch_poly_dir(
                        &painter,
                        &quad,
                        7.5,
                        Color32::from_rgba_unmultiplied(148, 163, 184, 110),
                        true,
                    );
                }
                // Pomarańczowa linia przerywana wyznaczająca koniec krawędzi skosu (dla obu wariantów)
                draw_dashed_segment(&painter, c3, c2, 6.0, 4.0, orange_dash);
            }
        }

        // Interaktywne narzędzie AKRYL / PLECY / Brak — kliknięcie na środek formatki przełącza stan
        if vp.active_parts_tool == PartsCanvasTool::ToggleSurfaceFace {
            if let Some(ptr) = pointer_pos {
                if board_rect.contains(ptr) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    painter.rect_stroke(
                        board_rect.shrink(3.0),
                        0.0_f32,
                        Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(56, 189, 248, 140)),
                        StrokeKind::Inside,
                    );
                    if response.clicked() {
                        tool_action = ViewportAction::CycleSurfaceFace;
                    }
                }
            }
        }

        // Interaktywne wskazywanie boku dla aktywnego narzędzia (Naddatek / Listwa ochronna / Skos)
        if !matches!(
            vp.active_parts_tool,
            PartsCanvasTool::Select
                | PartsCanvasTool::ToggleSurfaceFace
                | PartsCanvasTool::ToggleEdgeBand
                | PartsCanvasTool::AssignOpTarget
        ) {
            if let Some(ptr) = pointer_pos {
                let mut best: Option<(usize, f32)> = None;
                for (si, sg) in segs.iter().enumerate() {
                    if vp.active_parts_tool == PartsCanvasTool::AddSlantStrip && sg.face != 0 {
                        continue;
                    }
                    let dist = dist_point_to_seg_px(ptr, sg.scr_a, sg.scr_b);
                    if dist <= 18.0 && best.map_or(true, |(_, bd)| dist < bd) {
                        best = Some((si, dist));
                    }
                }
                if let Some((si, _)) = best {
                    let sg = &segs[si];
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                    match vp.active_parts_tool {
                        PartsCanvasTool::AddAllowance => {
                            let mut preview_al = ovl.edge_allowances.to_vec();
                            let d = vp.allowance_input_mm.clamp(1.0, 500.0);
                            preview_al.push(tekton_core::step_csv_pairing::EdgeAllowance {
                                seg_idx: if panel.outline.len() >= 3 {
                                    Some(sg.seg_idx)
                                } else {
                                    None
                                },
                                face: sg.face,
                                amount_mm: d,
                            });
                            let exp = tekton_core::step_csv_pairing::compute_expanded_vertices_raw(
                                &poly_mm,
                                panel.length,
                                panel.width,
                                &preview_al,
                            );
                            let i0 = sg.seg_idx;
                            let i1 = (sg.seg_idx + 1) % n_poly;
                            let quad = vec![
                                Pos2::new(sx(poly_mm[i0].x), sy(poly_mm[i0].y)),
                                Pos2::new(sx(poly_mm[i1].x), sy(poly_mm[i1].y)),
                                Pos2::new(sx(exp[i1].x), sy(exp[i1].y)),
                                Pos2::new(sx(exp[i0].x), sy(exp[i0].y)),
                            ];
                            draw_filled_concave_poly(
                                &painter,
                                &quad,
                                Color32::from_rgba_unmultiplied(192, 132, 252, 28),
                            );
                            draw_dashed_closed_poly(
                                &painter,
                                &quad,
                                4.0,
                                3.0,
                                Stroke::new(1.8_f32, Color32::from_rgb(216, 180, 254)),
                            );
                            painter.line_segment(
                                [sg.scr_a, sg.scr_b],
                                Stroke::new(3.0_f32, Color32::from_rgb(216, 180, 254)),
                            );
                        }
                        PartsCanvasTool::AddSlantStrip => {
                            if let Some(prev_st) =
                                tekton_core::step_csv_pairing::compute_obtuse_slant_strip(
                                    &poly_mm,
                                    panel.length,
                                    panel.width,
                                    sg.seg_idx,
                                    sg.slant_no.max(1),
                                    ovl.strip_width_mm,
                                    ovl.strip_length_mm,
                                )
                            {
                                let quad: Vec<Pos2> = prev_st
                                    .poly_mm
                                    .iter()
                                    .map(|p| Pos2::new(sx(p[0]), sy(p[1])))
                                    .collect();
                                draw_filled_concave_poly(
                                    &painter,
                                    &quad,
                                    Color32::from_rgba_unmultiplied(192, 132, 252, 34),
                                );
                                draw_dashed_closed_poly(
                                    &painter,
                                    &quad,
                                    4.0,
                                    3.0,
                                    Stroke::new(1.8_f32, Color32::from_rgb(216, 180, 254)),
                                );
                            }
                            painter.line_segment(
                                [sg.scr_a, sg.scr_b],
                                Stroke::new(3.0_f32, Color32::from_rgb(216, 180, 254)),
                            );
                        }
                        PartsCanvasTool::AddBevel => {
                            let s_ang = vp.bevel_signed_angle_deg;
                            if s_ang.abs() >= 0.05 {
                                let positive = s_ang >= 0.0;
                                let abs_ang = s_ang.abs().clamp(1.0, 89.0);
                                let tmp_bv = tekton_core::step_csv_pairing::EdgeBevel {
                                    seg_idx: None,
                                    face: sg.face,
                                    angle_deg: abs_ang,
                                    positive,
                                    had_edge_band: false,
                                };
                                let run = tmp_bv.bevel_run_mm(panel.thickness);
                                let nin = (-sg.n_out.0, -sg.n_out.1);
                                let c0 = sg.scr_a;
                                let c1 = sg.scr_b;
                                let c2 = Pos2::new(sx(sg.b.0 + nin.0 * run), sy(sg.b.1 + nin.1 * run));
                                let c3 = Pos2::new(sx(sg.a.0 + nin.0 * run), sy(sg.a.1 + nin.1 * run));
                                let quad = vec![c0, c1, c2, c3];
                                if positive {
                                    draw_filled_concave_poly(
                                        &painter,
                                        &quad,
                                        Color32::from_rgba_unmultiplied(226, 232, 240, 38),
                                    );
                                    draw_diagonal_hatch_poly_dir(
                                        &painter,
                                        &quad,
                                        7.5,
                                        Color32::from_rgba_unmultiplied(203, 213, 225, 130),
                                        false,
                                    );
                                } else {
                                    draw_filled_concave_poly(
                                        &painter,
                                        &quad,
                                        Color32::from_rgba_unmultiplied(5, 7, 10, 145),
                                    );
                                    draw_diagonal_hatch_poly_dir(
                                        &painter,
                                        &quad,
                                        7.5,
                                        Color32::from_rgba_unmultiplied(148, 163, 184, 125),
                                        true,
                                    );
                                }
                                draw_dashed_segment(
                                    &painter,
                                    c3,
                                    c2,
                                    6.0,
                                    4.0,
                                    Stroke::new(2.0_f32, Color32::from_rgb(245, 158, 11)),
                                );
                            }
                            painter.line_segment(
                                [sg.scr_a, sg.scr_b],
                                Stroke::new(3.0_f32, Color32::from_rgb(245, 158, 11)),
                            );
                        }
                            PartsCanvasTool::Select
                            | PartsCanvasTool::ToggleSurfaceFace
                            | PartsCanvasTool::ToggleEdgeBand
                            | PartsCanvasTool::AssignOpTarget => {}
                    }

                    if response.clicked() {
                        tool_action = match vp.active_parts_tool {
                            PartsCanvasTool::AddAllowance => ViewportAction::ToggleEdgeAllowance {
                                seg_idx: if panel.outline.len() >= 3 {
                                    Some(sg.seg_idx)
                                } else {
                                    None
                                },
                                face: sg.face,
                                amount_mm: vp.allowance_input_mm.clamp(1.0, 500.0),
                            },
                            PartsCanvasTool::AddSlantStrip => ViewportAction::ToggleSlantStrip {
                                seg_idx: sg.seg_idx,
                                slant_no: sg.slant_no.max(1),
                            },
                            PartsCanvasTool::AddBevel => {
                                let s_ang = vp.bevel_signed_angle_deg;
                                ViewportAction::ToggleEdgeBevel {
                                    seg_idx: if panel.outline.len() >= 3 {
                                        Some(sg.seg_idx)
                                    } else {
                                        None
                                    },
                                    face: sg.face,
                                    angle_deg: if s_ang.abs() < 0.05 { 0.0 } else { s_ang.abs().clamp(1.0, 89.0) },
                                    positive: s_ang >= 0.0,
                                }
                            }
                            PartsCanvasTool::Select
                            | PartsCanvasTool::ToggleSurfaceFace
                            | PartsCanvasTool::ToggleEdgeBand
                            | PartsCanvasTool::AssignOpTarget => ViewportAction::None,
                        };
                    }
                }
            }
        }
    }

    // 2c. Przekroje boczne X–Z (nad formatką) oraz Y–Z (po lewej stronie formatki) ze STEP + otwory boczne
    if let Some(ovl) = parts_csv_overlay {
        if let Some(profs) = ovl.side_profiles {
            let side_bv_a = ovl.layers.map_or(1.0_f32, |ls| ls.alpha(crate::layers::Layer::Bevel));
            let side_al_a = ovl.layers.map_or(1.0_f32, |ls| ls.alpha(crate::layers::Layer::Allowance));
            let side_mc_a = ovl.layers.map_or(1.0_f32, |ls| ls.alpha(crate::layers::Layer::Machining));
            let side_body_a = side_bv_a;

            let prof_fill = Color32::from_rgb(24, 30, 36).gamma_multiply(side_body_a);
            let prof_stroke = Stroke::new(1.3_f32, Color32::from_rgb(132, 144, 156).gamma_multiply(side_body_a));
            let bevel_col = Color32::from_rgb(245, 158, 11).gamma_multiply(side_bv_a);
            let bevel_stroke = Stroke::new(2.6_f32, bevel_col);
            let guide_stroke = Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(120, 130, 145, 55).gamma_multiply(side_body_a),
            );
            let side_al_fill = Color32::from_rgba_unmultiplied(168, 85, 247, 28).gamma_multiply(side_al_a);
            let side_al_hatch = Color32::from_rgba_unmultiplied(192, 132, 252, 70).gamma_multiply(side_al_a);
            let side_al_stroke = Stroke::new(1.4_f32, Color32::from_rgb(192, 132, 252).gamma_multiply(side_al_a));
            let side_sdrill_fill = Color32::from_rgba_unmultiplied(COL_SDRILL.r(), COL_SDRILL.g(), COL_SDRILL.b(), 155).gamma_multiply(side_mc_a);
            let side_sdrill_stroke = Stroke::new(1.1_f32, COL_SDRILL.gamma_multiply(side_mc_a));

            // Przekrój X–Z (wyrównany 1:1 do osi X formatki, nad górną krawędzią F2 lub nad jej naddatkiem!)
            // Skala grubości Z jest DOKŁADNIE 1:1 (`thickness * scale` bez clampowania), więc kąty zacięć
            // zachowują 100% wierność geometryczną przy dowolnym powiększeniu widoku!
            if ovl.show_profile_xz {
                let p = profs.xz;
                let prof_h = ((profs.thickness as f32) * scale).max(1.0);
                let y_bot = top_visual_y - 24.0;
                let y_top = y_bot - prof_h;

                // p_bl/p_br = górne lico (Z=T, bliżej formatki); p_tl/p_tr = dolne lico (Z=0, dalej)
                let p_bl = Pos2::new(sx(p.top_max), y_bot);
                let p_br = Pos2::new(sx(p.top_min), y_bot);
                let p_tr = Pos2::new(sx(p.bot_min), y_top);
                let p_tl = Pos2::new(sx(p.bot_max), y_top);

                // Linie rzutujące końców
                painter.line_segment([Pos2::new(ox_left, oy_top - 4.0), Pos2::new(ox_left, y_bot + 2.0)], guide_stroke);
                painter.line_segment([Pos2::new(ox_right, oy_top - 4.0), Pos2::new(ox_right, y_bot + 2.0)], guide_stroke);

                let poly = vec![p_tl, p_tr, p_br, p_bl];
                draw_filled_concave_poly(&painter, &poly, prof_fill);
                painter.line_segment([p_tl, p_tr], prof_stroke);
                painter.line_segment([p_bl, p_br], prof_stroke);

                // Fioletowa strefa naddatku w przekroju X–Z (uwzględnia skos!)
                let allow_f3 = ovl.edge_allowances.iter().find(|a| a.face == 3 && a.amount_mm > 0.5).map(|a| a.amount_mm);
                let allow_f4 = ovl.edge_allowances.iter().find(|a| a.face == 4 && a.amount_mm > 0.5).map(|a| a.amount_mm);
                let mut left_outer_x = p_tl.x.min(p_bl.x);
                let mut right_outer_x = p_tr.x.max(p_br.x);
                if let Some(d_mm) = allow_f3 {
                    let ext_x = ox_left - (d_mm as f32) * scale;
                    let al_quad = vec![Pos2::new(ext_x, y_top), p_tl, p_bl, Pos2::new(ext_x, y_bot)];
                    draw_filled_concave_poly(&painter, &al_quad, side_al_fill);
                    draw_diagonal_hatch_poly(&painter, &al_quad, 6.5, side_al_hatch);
                    draw_dashed_segment(&painter, Pos2::new(ext_x, y_top), p_tl, 4.0, 3.0, side_al_stroke);
                    draw_dashed_segment(&painter, Pos2::new(ext_x, y_bot), p_bl, 4.0, 3.0, side_al_stroke);
                    draw_dashed_segment(&painter, Pos2::new(ext_x, y_top), Pos2::new(ext_x, y_bot), 4.0, 3.0, side_al_stroke);
                    left_outer_x = ext_x;
                }
                if let Some(d_mm) = allow_f4 {
                    let ext_x = ox_right + (d_mm as f32) * scale;
                    let al_quad = vec![p_tr, Pos2::new(ext_x, y_top), Pos2::new(ext_x, y_bot), p_br];
                    draw_filled_concave_poly(&painter, &al_quad, side_al_fill);
                    draw_diagonal_hatch_poly(&painter, &al_quad, 6.5, side_al_hatch);
                    draw_dashed_segment(&painter, p_tr, Pos2::new(ext_x, y_top), 4.0, 3.0, side_al_stroke);
                    draw_dashed_segment(&painter, p_br, Pos2::new(ext_x, y_bot), 4.0, 3.0, side_al_stroke);
                    draw_dashed_segment(&painter, Pos2::new(ext_x, y_top), Pos2::new(ext_x, y_bot), 4.0, 3.0, side_al_stroke);
                    right_outer_x = ext_x;
                }

                // Lewy koniec na ekranie (X = max = F3)
                if let Some(deg) = p.max_bevel_deg {
                    painter.line_segment([p_tl, p_bl], bevel_stroke);
                    let sign = if p.top_max + 0.1 < p.bot_max { "+" } else { "−" };
                    painter.text(
                        Pos2::new(left_outer_x - 8.0, (y_top + y_bot) * 0.5),
                        Align2::RIGHT_CENTER,
                        format!("{sign}{deg:.1}°"),
                        FontId::monospace(10.0_f32),
                        bevel_col,
                    );
                } else {
                    painter.line_segment([p_tl, p_bl], prof_stroke);
                }

                // Prawy koniec na ekranie (X = min = 0 = F4)
                let ap_extra_x = if ovl.surface_face != tekton_core::step_csv_pairing::SurfaceFace::None { 16.0 } else { 0.0 };
                if let Some(deg) = p.min_bevel_deg {
                    painter.line_segment([p_tr, p_br], bevel_stroke);
                    let sign = if p.top_min > p.bot_min + 0.1 { "+" } else { "−" };
                    painter.text(
                        Pos2::new(right_outer_x + 8.0 + ap_extra_x, (y_top + y_bot) * 0.5),
                        Align2::LEFT_CENTER,
                        format!("{sign}{deg:.1}°"),
                        FontId::monospace(10.0_f32),
                        bevel_col,
                    );
                } else {
                    painter.line_segment([p_tr, p_br], prof_stroke);
                }

                // Otwory boczne widoczne wyłącznie na oglądanej krawędzi F2
                let z_to_xz_y = |z_mm: f64| -> f32 {
                    let frac = (z_mm / profs.thickness.max(1.0)).clamp(0.0, 1.0) as f32;
                    y_top + frac * prof_h
                };
                for op in &panel.operations {
                    if let Operation::HorizontalDrill { face: 2, x, z, diameter, .. } = op {
                        let zy = z_to_xz_y(*z);
                        let r_px = ((*diameter as f32 * 0.5) * scale).max(1.0);
                        painter.circle_filled(Pos2::new(sx(*x), zy), r_px, side_sdrill_fill);
                        painter.circle_stroke(Pos2::new(sx(*x), zy), r_px, side_sdrill_stroke);
                    }
                }

                // Warstwa folii AKRYL / PLECY w przekroju X–Z
                if ovl.surface_face != tekton_core::step_csv_pairing::SurfaceFace::None {
                    let acrylic_col = Color32::from_rgb(56, 189, 248);
                    let acrylic_near =
                        ovl.surface_face == tekton_core::step_csv_pairing::SurfaceFace::AcrylicTop;
                    let (a_p0, a_p1, a_y, p_y) = if acrylic_near {
                        (p_bl, p_br, y_bot, y_top)
                    } else {
                        (p_tl, p_tr, y_top, y_bot)
                    };
                    painter.line_segment([a_p0, a_p1], Stroke::new(3.2_f32, acrylic_col));
                    painter.text(
                        Pos2::new(right_outer_x + 6.0, a_y),
                        Align2::LEFT_CENTER,
                        "A",
                        FontId::monospace(9.5_f32),
                        acrylic_col,
                    );
                    painter.text(
                        Pos2::new(right_outer_x + 6.0, p_y),
                        Align2::LEFT_CENTER,
                        "P",
                        FontId::monospace(9.5_f32),
                        TX_3,
                    );
                }

                let tag_col = if p.has_bevel() { bevel_col } else { TX_3.gamma_multiply(side_body_a) };
                painter.text(
                    Pos2::new((ox_left + ox_right) * 0.5, y_top - 8.0),
                    Align2::CENTER_CENTER,
                    format!("PRZEKRÓJ X-Z ({} mm)", format_num(profs.thickness)),
                    FontId::monospace(9.5_f32),
                    tag_col,
                );
            }

            // Przekrój Y–Z (wyrównany 1:1 do osi Y formatki, po LEWEJ stronie krawędzi F3 lub poza jej naddatkiem!)
            if ovl.show_profile_yz {
                let p = profs.yz;
                let prof_w = ((profs.thickness as f32) * scale).max(1.0);
                let x_right = left_visual_x - 24.0;
                let x_left = x_right - prof_w;

                // Z = T (górne lico) na prawej krawędzi paska (bliżej formatki), Z = 0 na lewej
                let p_tr = Pos2::new(x_right, sy(p.top_min));
                let p_br = Pos2::new(x_right, sy(p.top_max));
                let p_bl = Pos2::new(x_left, sy(p.bot_max));
                let p_tl = Pos2::new(x_left, sy(p.bot_min));

                painter.line_segment([Pos2::new(x_right + 2.0, oy_top), Pos2::new(ox_left - 4.0, oy_top)], guide_stroke);
                painter.line_segment([Pos2::new(x_right + 2.0, oy_bottom), Pos2::new(ox_left - 4.0, oy_bottom)], guide_stroke);

                let poly = vec![p_tl, p_tr, p_br, p_bl];
                draw_filled_concave_poly(&painter, &poly, prof_fill);
                painter.line_segment([p_tl, p_bl], prof_stroke);
                painter.line_segment([p_tr, p_br], prof_stroke);

                // Fioletowa strefa naddatku w przekroju Y–Z (uwzględnia skos na F2/F1!)
                let allow_f2 = ovl.edge_allowances.iter().find(|a| a.face == 2 && a.amount_mm > 0.5).map(|a| a.amount_mm);
                let allow_f1 = ovl.edge_allowances.iter().find(|a| a.face == 1 && a.amount_mm > 0.5).map(|a| a.amount_mm);
                let mut top_outer_y = p_tl.y.min(p_tr.y);
                let mut bot_outer_y = p_bl.y.max(p_br.y);
                if let Some(d_mm) = allow_f2 {
                    let ext_y = oy_top - (d_mm as f32) * scale;
                    let al_quad = vec![Pos2::new(x_left, ext_y), Pos2::new(x_right, ext_y), p_tr, p_tl];
                    draw_filled_concave_poly(&painter, &al_quad, side_al_fill);
                    draw_diagonal_hatch_poly(&painter, &al_quad, 6.5, side_al_hatch);
                    draw_dashed_segment(&painter, Pos2::new(x_left, ext_y), p_tl, 4.0, 3.0, side_al_stroke);
                    draw_dashed_segment(&painter, Pos2::new(x_right, ext_y), p_tr, 4.0, 3.0, side_al_stroke);
                    draw_dashed_segment(&painter, Pos2::new(x_left, ext_y), Pos2::new(x_right, ext_y), 4.0, 3.0, side_al_stroke);
                    top_outer_y = ext_y;
                }
                if let Some(d_mm) = allow_f1 {
                    let ext_y = oy_bottom + (d_mm as f32) * scale;
                    let al_quad = vec![p_bl, p_br, Pos2::new(x_right, ext_y), Pos2::new(x_left, ext_y)];
                    draw_filled_concave_poly(&painter, &al_quad, side_al_fill);
                    draw_diagonal_hatch_poly(&painter, &al_quad, 6.5, side_al_hatch);
                    draw_dashed_segment(&painter, p_bl, Pos2::new(x_left, ext_y), 4.0, 3.0, side_al_stroke);
                    draw_dashed_segment(&painter, p_br, Pos2::new(x_right, ext_y), 4.0, 3.0, side_al_stroke);
                    draw_dashed_segment(&painter, Pos2::new(x_left, ext_y), Pos2::new(x_right, ext_y), 4.0, 3.0, side_al_stroke);
                    bot_outer_y = ext_y;
                }

                // Górny koniec na ekranie (Y = min = 0 = F2)
                if let Some(deg) = p.min_bevel_deg {
                    painter.line_segment([p_tl, p_tr], bevel_stroke);
                    let sign = if p.top_min > p.bot_min + 0.1 { "+" } else { "−" };
                    painter.text(
                        Pos2::new((x_left + x_right) * 0.5, top_outer_y - 8.0),
                        Align2::CENTER_CENTER,
                        format!("{sign}{deg:.1}°"),
                        FontId::monospace(10.0_f32),
                        bevel_col,
                    );
                } else {
                    painter.line_segment([p_tl, p_tr], prof_stroke);
                }

                // Dolny koniec na ekranie (Y = max = W = F1)
                if let Some(deg) = p.max_bevel_deg {
                    painter.line_segment([p_bl, p_br], bevel_stroke);
                    let sign = if p.top_max + 0.1 < p.bot_max { "+" } else { "−" };
                    painter.text(
                        Pos2::new((x_left + x_right) * 0.5, bot_outer_y + 9.0),
                        Align2::CENTER_CENTER,
                        format!("{sign}{deg:.1}°"),
                        FontId::monospace(10.0_f32),
                        bevel_col,
                    );
                } else {
                    painter.line_segment([p_bl, p_br], prof_stroke);
                }

                // Otwory boczne widoczne wyłącznie na oglądanej lewej krawędzi F3
                let z_to_yz_x = |z_mm: f64| -> f32 {
                    let frac = (z_mm / profs.thickness.max(1.0)).clamp(0.0, 1.0) as f32;
                    x_left + frac * prof_w
                };
                for op in &panel.operations {
                    if let Operation::HorizontalDrill { face: 3, y, z, diameter, .. } = op {
                        let zx = z_to_yz_x(*z);
                        let r_px = ((*diameter as f32 * 0.5) * scale).max(1.0);
                        painter.circle_filled(Pos2::new(zx, sy(*y)), r_px, side_sdrill_fill);
                        painter.circle_stroke(Pos2::new(zx, sy(*y)), r_px, side_sdrill_stroke);
                    }
                }

                // Warstwa folii AKRYL / PLECY w przekroju Y–Z (po lewej):
                // Gdy AKRYL jest na górze, błękitna linia leży BLIŻEJ formatki (x_right),
                // a gdy PLECY są na górze — błękitna linia leży DALEJ (x_left).
                if ovl.surface_face != tekton_core::step_csv_pairing::SurfaceFace::None {
                    let acrylic_col = Color32::from_rgb(56, 189, 248);
                    let acrylic_near =
                        ovl.surface_face == tekton_core::step_csv_pairing::SurfaceFace::AcrylicTop;
                    let (a_p0, a_p1, a_x, p_x) = if acrylic_near {
                        (p_tr, p_br, x_right, x_left)
                    } else {
                        (p_tl, p_bl, x_left, x_right)
                    };
                    painter.line_segment([a_p0, a_p1], Stroke::new(3.2_f32, acrylic_col));
                    painter.text(
                        Pos2::new(a_x, oy_bottom + 12.0),
                        Align2::CENTER_CENTER,
                        "A",
                        FontId::monospace(9.5_f32),
                        acrylic_col,
                    );
                    painter.text(
                        Pos2::new(p_x, oy_bottom + 12.0),
                        Align2::CENTER_CENTER,
                        "P",
                        FontId::monospace(9.5_f32),
                        TX_3,
                    );
                }

                let tag_col = if p.has_bevel() { bevel_col } else { TX_3.gamma_multiply(side_body_a) };
                painter.text(
                    Pos2::new((x_left + x_right) * 0.5, oy_top - 22.0),
                    Align2::CENTER_CENTER,
                    "Y-Z",
                    FontId::monospace(9.5_f32),
                    tag_col,
                );
            }
        }
    }

    // 3. Obrzeża <EdgeGroup> (zweryfikowane mapowanie: 1=Dół, 2=Góra, 3=Lewo, 4=Prawo)
    vp.hovered_edge = None;
    let clicked = response.clicked();
    let has_any_edge =
        panel.edges.active_count() > 0 || panel.outline.iter().any(|p| p.banded);
    let f_lbl_off = if is_parts_csv_stage || has_any_edge {
        let gap_px = (2.0_f32 * vp.zoom).clamp(1.5, 3.5);
        let band_t = (5.6_f32 * vp.zoom.sqrt()).clamp(4.6, 7.6);
        (gap_px + band_t + 11.0).max(20.0)
    } else {
        13.0_f32
    };
    let edge_defs = [
        (
            1u8,
            Pos2::new(ox_left, oy_bottom),
            Pos2::new(ox_right, oy_bottom),
            Vec2::new(0.0, f_lbl_off),
        ),
        (
            2u8,
            Pos2::new(ox_left, oy_top),
            Pos2::new(ox_right, oy_top),
            Vec2::new(0.0, -f_lbl_off),
        ),
        (
            3u8,
            Pos2::new(ox_left, oy_top),
            Pos2::new(ox_left, oy_bottom),
            Vec2::new(-(f_lbl_off + 2.0), 0.0),
        ),
        (
            4u8,
            Pos2::new(ox_right, oy_top),
            Pos2::new(ox_right, oy_bottom),
            Vec2::new(f_lbl_off + 2.0, 0.0),
        ),
    ];

    let band_visible = parts_csv_overlay
        .and_then(|o| o.layers)
        .map_or(true, |ls| ls.alpha(crate::layers::Layer::Band) > 0.0);
    for (face, p1, p2, label_off) in edge_defs {
        if !band_visible {
            break;
        }
        let th = panel.edges.get(face);

        // Zbierz rzeczywiste proste odcinki konturu leżące na tym boku (pomijamy łuki)
        let mut face_segs: Vec<[Pos2; 2]> = Vec::new();
        if panel.outline.len() >= 3 {
            let n = panel.outline.len();
            let tol = 1.0_f64;
            for i in 0..n {
                let a = &panel.outline[i];
                if a.bulge.abs() > 1e-4 {
                    continue;
                }
                let b = &panel.outline[(i + 1) % n];
                if (b.x - a.x).hypot(b.y - a.y) < 5.0 {
                    continue;
                }
                let on_face = match face {
                    1 => (a.y - panel.width).abs() < tol && (b.y - panel.width).abs() < tol,
                    2 => a.y.abs() < tol && b.y.abs() < tol,
                    3 => (a.x - panel.length).abs() < tol && (b.x - panel.length).abs() < tol,
                    4 => a.x.abs() < tol && b.x.abs() < tol,
                    _ => false,
                };
                if on_face {
                    face_segs.push([Pos2::new(sx(a.x), sy(a.y)), Pos2::new(sx(b.x), sy(b.y))]);
                }
            }
        }
        // Jeśli formatka ma nieprostokątny kontur i ten bok fizycznie nie istnieje (np. został ścięty skosem S1),
        // nigdy nie rysuj fantomowej krawędzi ani etykiety F1..F4 w pustym powietrzu!
        if panel.outline.len() >= 3 && face_segs.is_empty() {
            continue;
        }

        let is_sel = !is_parts_csv_stage && *selection == Some(Selection::Edge(face));
        let edge_hit = if let Some(seg) = face_segs.first() {
            Rect::from_two_pos(seg[0], seg[1]).expand(7.0)
        } else {
            Rect::from_two_pos(p1, p2).expand(7.0)
        };
        if !is_parts_csv_stage {
            if let Some(pos) = pointer_pos {
                if edge_hit.contains(pos) {
                    vp.hovered_edge = Some(face);
                }
            }
        }
        let is_hov = !is_parts_csv_stage
            && (vp.hovered_edge == Some(face) || external_hover_edge == Some(face));

        let sw = if th <= 0.01 {
            1.0_f32
        } else if (th - 0.4).abs() < 0.1 {
            2.5_f32
        } else if (th - 0.8).abs() < 0.15 {
            3.5_f32
        } else {
            5.0_f32
        };

        if is_sel || is_hov {
            let hi_stroke = Stroke::new(
                sw + 5.0_f32,
                Color32::from_rgba_unmultiplied(ACC_2.r(), ACC_2.g(), ACC_2.b(), 140),
            );
            if !face_segs.is_empty() {
                for seg in &face_segs {
                    painter.line_segment(*seg, hi_stroke);
                }
            } else {
                painter.line_segment([p1, p2], hi_stroke);
            }
        }
        let band_alpha = parts_csv_overlay
            .and_then(|ovl| ovl.layers)
            .map_or(1.0_f32, |ls| ls.alpha(crate::layers::Layer::Band));
        if th > 0.01 && vp.is_layer_visible(LayerKind::Edge) && band_alpha > 0.0 {
            // Wariant W4 (biały gruby zewnętrzny pasek, skalowane do widoku wcięcia narożne — wspólny dla Formatki i Wiertarki)
            let long_is_horiz = panel.length >= panel.width;
            let has_h = panel.edges.get(1) > 0.01 || panel.edges.get(2) > 0.01;
            let has_v = panel.edges.get(3) > 0.01 || panel.edges.get(4) > 0.01;
            let both_axes = has_h && has_v;
            let edge_order = parts_csv_overlay
                .map(|ovl| ovl.edge_order)
                .unwrap_or(tekton_core::edge_code::EdgeBandOrder::LongThenShort);
            let d_dom = edge_order == tekton_core::edge_code::EdgeBandOrder::ShortThenLong;
            let is_horiz = face == 1 || face == 2;
            let is_dom = if !both_axes {
                true
            } else if is_horiz {
                if long_is_horiz { d_dom } else { !d_dom }
            } else if long_is_horiz {
                !d_dom
            } else {
                d_dom
            };

            let gap_px = (2.0_f32 * vp.zoom).clamp(1.5, 3.5);
            let band_t = if is_dom {
                (5.6_f32 * vp.zoom.sqrt()).clamp(4.6, 7.6)
            } else {
                (3.6_f32 * vp.zoom.sqrt()).clamp(3.0, 5.2)
            };
            let trim_px = (10.0_f32 * vp.zoom).clamp(6.5, 19.0);
            let w4_col = Color32::from_rgb(248, 250, 252).gamma_multiply(band_alpha);
            // Prawdziwe normalne zewnętrzne na ekranie (układ SCX: F1=dół, F2=góra, F3=lewo, F4=prawo!)
            let out_nrm = match face {
                1 => Vec2::new(0.0, 1.0),
                2 => Vec2::new(0.0, -1.0),
                3 => Vec2::new(-1.0, 0.0),
                _ => Vec2::new(1.0, 0.0),
            };
            let draw_w4_seg = |a: Pos2, b: Pos2| {
                let d_vec = b - a;
                let len = d_vec.length();
                if len < 2.0 {
                    return;
                }
                let u = d_vec / len;
                // Sąsiednie krawędzie na ekranie: lewo=F3, prawo=F4, góra=F2, dół=F1
                let adj_a_banded = if is_horiz {
                    if a.x <= b.x { panel.edges.get(3) > 0.01 } else { panel.edges.get(4) > 0.01 }
                } else if a.y <= b.y {
                    panel.edges.get(2) > 0.01
                } else {
                    panel.edges.get(1) > 0.01
                };
                let adj_b_banded = if is_horiz {
                    if a.x <= b.x { panel.edges.get(4) > 0.01 } else { panel.edges.get(3) > 0.01 }
                } else if a.y <= b.y {
                    panel.edges.get(1) > 0.01
                } else {
                    panel.edges.get(2) > 0.01
                };
                let ext_px = gap_px + (3.6_f32 * vp.zoom.sqrt()).clamp(3.0, 5.2);
                let t_cap = trim_px.min(len * 0.32);
                let pa = if is_dom {
                    if adj_a_banded { a - u * ext_px } else { a }
                } else if adj_a_banded {
                    a + u * t_cap
                } else {
                    a
                };
                let pb = if is_dom {
                    if adj_b_banded { b + u * ext_px } else { b }
                } else if adj_b_banded {
                    b - u * t_cap
                } else {
                    b
                };
                let q0 = pa + out_nrm * gap_px;
                let q1 = pb + out_nrm * gap_px;
                let q2 = pb + out_nrm * (gap_px + band_t);
                let q3 = pa + out_nrm * (gap_px + band_t);
                painter.add(Shape::convex_polygon(vec![q0, q1, q2, q3], w4_col, Stroke::NONE));
            };
            if !face_segs.is_empty() {
                for seg in &face_segs {
                    draw_w4_seg(seg[0], seg[1]);
                }
            } else {
                draw_w4_seg(p1, p2);
            }
        }

        let mid = if let Some(seg) = face_segs.first() {
            Pos2::new((seg[0].x + seg[1].x) * 0.5, (seg[0].y + seg[1].y) * 0.5) + label_off
        } else {
            Pos2::new((p1.x + p2.x) * 0.5, (p1.y + p2.y) * 0.5) + label_off
        };
        let lbl = format!("F{face}");
        painter.text(
            mid,
            Align2::CENTER_CENTER,
            lbl,
            FontId::monospace(10.0_f32),
            if th > 0.01 {
                Color32::from_rgb(174, 180, 184)
            } else {
                TX_3
            },
        );
    }

    // 3b. Skośne i 5-te (ścięty narożnik) proste krawędzie konturu (bez łuków)
    if panel.outline.len() >= 3 {
        let n = panel.outline.len();
        let tol = 1.0_f64;
        let mut slanted_indices: Vec<usize> = Vec::new();
        for i in 0..n {
            let a = &panel.outline[i];
            if a.bulge.abs() > 1e-4 {
                continue; // łuków nie oklejamy
            }
            let b = &panel.outline[(i + 1) % n];
            if (b.x - a.x).hypot(b.y - a.y) < 5.0 {
                continue;
            }
            let is_bbox_straight = ((a.y - panel.width).abs() < tol && (b.y - panel.width).abs() < tol)
                || (a.y.abs() < tol && b.y.abs() < tol)
                || ((a.x - panel.length).abs() < tol && (b.x - panel.length).abs() < tol)
                || (a.x.abs() < tol && b.x.abs() < tol);
            if !is_bbox_straight {
                slanted_indices.push(i);
            }
        }
        let center_scr = board_rect.center();
        for (ord, i) in slanted_indices.into_iter().enumerate() {
            let a = &panel.outline[i];
            let b = &panel.outline[(i + 1) % n];
            let sp1 = Pos2::new(sx(a.x), sy(a.y));
            let sp2 = Pos2::new(sx(b.x), sy(b.y));
            let is_hov = external_hover_outline_seg == Some(i);
            let sw = if a.banded { 3.5_f32 } else { 1.0_f32 };
            if is_hov {
                painter.line_segment(
                    [sp1, sp2],
                    Stroke::new(
                        sw + 5.0_f32,
                        Color32::from_rgba_unmultiplied(ACC_2.r(), ACC_2.g(), ACC_2.b(), 140),
                    ),
                );
            }
            let mid = Pos2::new((sp1.x + sp2.x) * 0.5, (sp1.y + sp2.y) * 0.5);
            let dir = sp2 - sp1;
            let nrm = Vec2::new(-dir.y, dir.x).normalized();
            let to_out = if (mid - center_scr).dot(nrm) >= 0.0 {
                nrm
            } else {
                -nrm
            };
            let slant_band_alpha = parts_csv_overlay
                .and_then(|ovl| ovl.layers)
                .map_or(1.0_f32, |ls| ls.alpha(crate::layers::Layer::Band));
            if a.banded && vp.is_layer_visible(LayerKind::Edge) && slant_band_alpha > 0.0 {
                // Wariant W4 dla skosów: biały gruby zewnętrzny pasek ze skalowanymi wcięciami (wspólny dla Formatki i Wiertarki)
                let gap_px = (2.0_f32 * vp.zoom).clamp(1.5, 3.5);
                let band_t = (4.8_f32 * vp.zoom.sqrt()).clamp(3.8, 6.6);
                let trim_px = (10.0_f32 * vp.zoom).clamp(6.5, 19.0);
                let w4_col = Color32::from_rgb(248, 250, 252).gamma_multiply(slant_band_alpha);
                let prev_banded = panel.outline[(i + n - 1) % n].banded;
                let next_banded = panel.outline[(i + 1) % n].banded;
                let dv = sp2 - sp1;
                let len = dv.length();
                if len >= 2.0 {
                    let u = dv / len;
                    let t_cap = trim_px.min(len * 0.30);
                    let qa = if prev_banded { sp1 + u * t_cap } else { sp1 };
                    let qb = if next_banded { sp2 - u * t_cap } else { sp2 };
                    let q0 = qa + to_out * gap_px;
                    let q1 = qb + to_out * gap_px;
                    let q2 = qb + to_out * (gap_px + band_t);
                    let q3 = qa + to_out * (gap_px + band_t);
                    painter.add(Shape::convex_polygon(vec![q0, q1, q2, q3], w4_col, Stroke::NONE));
                }
            }
            // Etykieta na zewnątrz skośnego boku (S1, S2, ...) — odsunięta za zewnętrzne obrzeże
            let lbl = format!("S{}", ord + 1);
            painter.text(
                mid + to_out * (if parts_csv_overlay.is_some() || has_any_edge { f_lbl_off + 3.0 } else { 14.0 }),
                Align2::CENTER_CENTER,
                lbl,
                FontId::monospace(10.0_f32),
                if a.banded {
                    Color32::from_rgb(174, 180, 184)
                } else {
                    TX_3
                },
            );
        }
    }

    // 4. Wymiary X / Y + napis pod formatką (dla drugiej strony w Wiertarce lub wizualnej weryfikacji CSV w Etapie 1)
    let allow_left_shift = (ox_left - left_visual_x).max(0.0);
    let yz_shift = if let Some(ovl) = parts_csv_overlay {
        if ovl.show_profile_yz {
            if let Some(pr) = ovl.side_profiles {
                ((pr.thickness as f32) * scale).max(1.0) + 28.0
            } else {
                0.0
            }
        } else {
            0.0
        }
    } else {
        0.0
    };
    let y_dim_extra = allow_left_shift + yz_shift;
    draw_dimensions(&painter, panel, board_rect, y_dim_extra);

    // W Etapie 1 („Formatki & CSV”) rysujemy subtelną strzałkę usłojenia wewnątrz formatki
    if is_parts_csv_stage && panel.grain != GrainDirection::None {
        let gc = board_rect.center();
        let half = (board_rect.width().min(board_rect.height()) * 0.16).clamp(16.0, 42.0);
        let gs = Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(120, 134, 146, 95));
        match panel.grain {
            GrainDirection::Length => {
                let p0 = Pos2::new(gc.x - half, gc.y);
                let p1 = Pos2::new(gc.x + half, gc.y);
                painter.line_segment([p0, p1], gs);
                painter.line_segment([p1, p1 + Vec2::new(-6.0, -3.5)], gs);
                painter.line_segment([p1, p1 + Vec2::new(-6.0, 3.5)], gs);
            }
            GrainDirection::Width => {
                let p0 = Pos2::new(gc.x, gc.y + half);
                let p1 = Pos2::new(gc.x, gc.y - half);
                painter.line_segment([p0, p1], gs);
                painter.line_segment([p1, p1 + Vec2::new(-3.5, 6.0)], gs);
                painter.line_segment([p1, p1 + Vec2::new(3.5, 6.0)], gs);
            }
            GrainDirection::None => {}
        }
    }

    if show_upside_down {
        let side_txt = if is_second_pass {
            "DRUGA STRONA FORMATKI (_STR2)"
        } else {
            "DRUGA STRONA FORMATKI"
        };
        let turq = Color32::from_rgb(72, 214, 198);
        let galley = painter.layout_no_wrap(
            side_txt.to_string(),
            FontId::monospace(11.0_f32),
            turq,
        );
        let badge_center = Pos2::new(board_rect.center().x, board_rect.bottom() + 72.0);
        let badge_rect = Rect::from_center_size(badge_center, galley.size() + Vec2::new(14.0, 6.0));
        painter.rect_filled(badge_rect, 0.0_f32, Color32::from_rgb(14, 34, 35));
        painter.rect_stroke(
            badge_rect,
            0.0_f32,
            Stroke::new(1.0_f32, Color32::from_rgb(56, 198, 182)),
            StrokeKind::Inside,
        );
        painter.galley(
            Pos2::new(
                badge_center.x - galley.size().x * 0.5,
                badge_center.y - galley.size().y * 0.5,
            ),
            galley,
            turq,
        );
    }

    // 4b. Półprzezroczyste duchy operacji z drugiej strony / drugiego programu
    for gop in ghost_ops {
        let gkind = LayerKind::of_op(gop);
        if !vp.is_layer_visible(gkind) {
            continue;
        }
        draw_ghost_operation(&painter, gop, panel, scale, &sx, &sy);
    }

    // 5. Wykryte operacje B-Rep (wiercenia, Lamello P14, nuty)
    let mach_visible = parts_csv_overlay
        .and_then(|o| o.layers)
        .map_or(true, |ls| ls.alpha(crate::layers::Layer::Machining) > 0.0);
    let assign_active =
        is_parts_csv_stage && vp.active_parts_tool == PartsCanvasTool::AssignOpTarget;
    let col_target_nest = Color32::from_rgb(56, 189, 248);
    let col_target_drill = Color32::from_rgb(245, 158, 11);
    let col_dim_op = Color32::from_rgba_unmultiplied(115, 124, 136, 75);
    vp.hovered_op = None;
    for (idx, op) in panel.operations.iter().enumerate() {
        if !mach_visible {
            break;
        }
        let kind = LayerKind::of_op(op);
        if !vp.is_layer_visible(kind) {
            continue;
        }
        let op_face = match op {
            Operation::VerticalDrill { face, .. }
            | Operation::HorizontalDrill { face, .. }
            | Operation::LamelloP14 { face, .. }
            | Operation::LamelloCabineo { face, .. }
            | Operation::Groove { face, .. }
            | Operation::MillPocket { face, .. } => *face,
            Operation::ContourCut { .. } => 5,
        };

        let is_sel = *selection == Some(Selection::Op(idx));
        let is_disabled = panel.is_op_disabled(idx);
        let eff_target = op.effective_op_target();
        let col_disabled = Color32::from_rgba_unmultiplied(115, 124, 136, 95);
        let assign_tint: Option<Color32> = if is_disabled {
            Some(col_disabled)
        } else if assign_active {
            match vp.op_assign_mode {
                OpAssignMode::Holes => {
                    if op.can_toggle_hole_to_mill() {
                        Some(COL_OP_TOOL)
                    } else {
                        Some(col_dim_op)
                    }
                }
                OpAssignMode::Disable => Some(Color32::from_rgb(248, 113, 113)),
                OpAssignMode::Auto | OpAssignMode::Nesting | OpAssignMode::DrillScx => {
                    Some(match eff_target {
                        OpTarget::Nesting | OpTarget::Auto => col_target_nest,
                        OpTarget::DrillScx => col_target_drill,
                    })
                }
            }
        } else if !is_parts_csv_stage && op.op_target() == OpTarget::Nesting {
            // W trybie WIERTARKA operacje przypisane wyłącznie do Nestingu są wyszarzone/przygaszone
            // (nie trafiają do programu SCX).
            Some(Color32::from_rgba_unmultiplied(56, 189, 248, 95))
        } else {
            None
        };
        let col = assign_tint.unwrap_or_else(|| kind.color());
        let is_ghost = op_face == 6;

        let hit_rect = match op {
            Operation::VerticalDrill {
                face,
                x,
                y,
                diameter,
                is_through,
                mill_as_pocket,
                ..
            } => {
                let c = Pos2::new(sx(*x), sy(*y));
                let r_mm = (*diameter as f32) * 0.5;
                let r = (r_mm * scale).max(1.2_f32);
                let is_lamello_imbus = !*is_through
                    && !*mill_as_pocket
                    && (*face == 5 || *face == 6)
                    && is_edge_lamello_key_hole(panel, *x, *y, *diameter);

                if *mill_as_pocket {
                    // Otwór zamieniony w trybie OTWORY na żółte frezowanie kieszeni / konturu
                    let mcol = assign_tint.unwrap_or(COL_MILL);
                    let sw = if is_sel { 2.0_f32 } else { 1.35_f32 };
                    if *is_through {
                        painter.circle_filled(c, r.max(1.8_f32), BG_CANVAS);
                        painter.circle_stroke(c, r.max(1.8_f32), Stroke::new(sw, mcol));
                        let inner_r = (r_mm - 1.5_f32) * scale;
                        if inner_r > 2.5_f32 && r - inner_r > 0.5_f32 {
                            painter.circle_stroke(
                                c,
                                inner_r,
                                Stroke::new(
                                    (scale * 0.45_f32).clamp(0.55_f32, 0.95_f32),
                                    Color32::from_rgba_unmultiplied(
                                        mcol.r(),
                                        mcol.g(),
                                        mcol.b(),
                                        95,
                                    ),
                                ),
                            );
                        }
                    } else if is_ghost {
                        painter.circle_filled(
                            c,
                            r.max(1.8_f32),
                            Color32::from_rgba_unmultiplied(mcol.r(), mcol.g(), mcol.b(), 14),
                        );
                        draw_dashed_circle(&painter, c, r.max(1.8_f32), Stroke::new(sw, mcol));
                    } else {
                        painter.circle_filled(
                            c,
                            r.max(1.8_f32),
                            Color32::from_rgba_unmultiplied(mcol.r(), mcol.g(), mcol.b(), 54),
                        );
                        painter.circle_stroke(c, r.max(1.8_f32), Stroke::new(sw, mcol));
                    }
                    Rect::from_center_size(c, Vec2::splat((r + 5.0) * 2.0))
                } else if is_lamello_imbus {
                    // Otwór pod klucz Clamex z lamello_p14_spec.md (#0a0a0a fill, #ecd2f7 stroke, kropka r=1.4px, bez linii krzyżyka)
                    let kcol = assign_tint.unwrap_or(COL_LAMELLO_KEY);
                    painter.circle(
                        c,
                        r.max(2.2_f32),
                        Color32::from_rgb(10, 10, 10),
                        Stroke::new(if is_sel { 2.0_f32 } else { 1.1_f32 }, kcol),
                    );
                    painter.circle_filled(c, (1.4_f32).min(r * 0.65), kcol);
                    Rect::from_center_size(c, Vec2::splat((r + 5.0) * 2.0))
                } else if *is_through {
                    // Otwór przelotowy: pierścień skaluje się wyłącznie w milimetrach świata (bez puchnięcia przy oddalaniu!)
                    let tcol = assign_tint.unwrap_or(COL_VDRILL_THRU);
                    let r_thru = (r_mm * scale).max(0.65_f32);
                    let r_ring = (r_mm + 1.45_f32) * scale;
                    let fill_alpha = if assign_active && vp.op_assign_mode == OpAssignMode::Holes && !op.can_toggle_hole_to_mill() {
                        65
                    } else {
                        230
                    };
                    let fill_thru =
                        Color32::from_rgba_unmultiplied(tcol.r(), tcol.g(), tcol.b(), fill_alpha);
                    painter.circle_filled(c, r_thru, fill_thru);
                    let ring_sw = if is_sel {
                        (1.9_f32).min((scale * 0.9).max(1.05_f32))
                    } else {
                        (scale * 0.48_f32).clamp(0.55_f32, 1.35_f32)
                    };
                    if r_ring > r_thru + 0.35_f32 {
                        painter.circle_stroke(c, r_ring, Stroke::new(ring_sw, tcol));
                    }
                    Rect::from_center_size(c, Vec2::splat((r_ring.max(r_thru) + 4.0) * 2.0))
                } else if *face == 6 {
                    // Otwór nieprzelotowy robiony od dołu formatki (Face 6): pierścień (w X-Ray lekko przygaszony jako druga strona)
                    let base_col = assign_tint.unwrap_or(COL_VDRILL);
                    let ring_w = (1.5_f32).min((r * 0.55).max(0.95_f32));
                    let ring_col = if is_ghost && !is_sel && assign_tint.is_none() {
                        Color32::from_rgba_unmultiplied(
                            base_col.r(),
                            base_col.g(),
                            base_col.b(),
                            135,
                        )
                    } else {
                        base_col
                    };
                    painter.circle_stroke(
                        c,
                        r,
                        Stroke::new(if is_sel { 2.1_f32 } else { ring_w }, ring_col),
                    );
                    Rect::from_center_size(c, Vec2::splat((r + 5.0) * 2.0))
                } else {
                    // Otwór nieprzelotowy z góry (Face 5): pełne kółko średnicy otworu
                    let base_col = assign_tint.unwrap_or(COL_VDRILL);
                    let fill_alpha = if assign_active && vp.op_assign_mode == OpAssignMode::Holes && !op.can_toggle_hole_to_mill() {
                        65
                    } else {
                        225
                    };
                    let fill_top = Color32::from_rgba_unmultiplied(
                        base_col.r(),
                        base_col.g(),
                        base_col.b(),
                        fill_alpha,
                    );
                    painter.circle_filled(c, r, fill_top);
                    if is_sel {
                        painter.circle_stroke(c, r, Stroke::new(1.8_f32, Color32::WHITE));
                    }
                    Rect::from_center_size(c, Vec2::splat((r + 5.0) * 2.0))
                }
            }
            Operation::HorizontalDrill {
                face,
                x,
                y,
                diameter,
                depth,
                ..
            } => {
                // Otwór boczny: czysty prostokątny kanał o średnicy otworu — bez kółka na krawędzi i bez linii środkowej
                let p1 = Pos2::new(sx(*x), sy(*y));
                let p2 = match face {
                    4 => Pos2::new(sx(*x + depth), sy(*y)),
                    3 => Pos2::new(sx(*x - depth), sy(*y)),
                    2 => Pos2::new(sx(*x), sy(*y + depth)),
                    1 => Pos2::new(sx(*x), sy(*y - depth)),
                    _ => p1,
                };
                let half_w = ((*diameter as f32) * 0.5 * scale).max(1.4_f32);
                let bar_rect = if (p1.y - p2.y).abs() < 0.5 {
                    Rect::from_min_max(
                        Pos2::new(p1.x.min(p2.x), p1.y - half_w),
                        Pos2::new(p1.x.max(p2.x), p1.y + half_w),
                    )
                } else {
                    Rect::from_min_max(
                        Pos2::new(p1.x - half_w, p1.y.min(p2.y)),
                        Pos2::new(p1.x + half_w, p1.y.max(p2.y)),
                    )
                };
                painter.rect_filled(
                    bar_rect,
                    0.0_f32,
                    Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 105),
                );
                painter.rect_stroke(
                    bar_rect,
                    0.0_f32,
                    Stroke::new(if is_sel { 1.8_f32 } else { 1.0_f32 }, col),
                    StrokeKind::Inside,
                );
                bar_rect.expand(4.0)
            }
            Operation::LamelloP14 {
                face,
                direction,
                x,
                y,
                max_depth,
                ..
            } => {
                let mut p14 = P14::default();
                let stroke_w = if is_sel { 2.0_f32 } else { 1.0_f32 };
                let lam_edge_col = assign_tint.unwrap_or(COL_LAMELLO);
                let lam_face_col = assign_tint.unwrap_or(COL_LAMELLO_FACE);
                if (1..=4).contains(face) {
                    // Nuta w krawędzi — odcinek koła (21 pkt, cięciwa 69,56 mm przy h=14 mm), kolor #a98bd4
                    p14.edge_depth = *max_depth;
                    let (edge, s0) = match face {
                        1 => (Edge::F3, *x), // Tył (Y = W)
                        2 => (Edge::F1, *x), // Przód (Y = 0)
                        3 => (Edge::F2, *y), // Prawo (X = L)
                        _ => (Edge::F4, *y), // Lewo (X = 0)
                    };
                    let raw_pts = lamello_p14::edge_slot(&p14, edge, panel.length, panel.width, s0, 20);
                    let screen_pts: Vec<Pos2> =
                        raw_pts.iter().map(|q| Pos2::new(sx(q[0]), sy(q[1]))).collect();
                    let fill_col = Color32::from_rgba_unmultiplied(
                        lam_edge_col.r(),
                        lam_edge_col.g(),
                        lam_edge_col.b(),
                        51,
                    );
                    painter.add(Shape::convex_polygon(
                        screen_pts.clone(),
                        fill_col,
                        Stroke::NONE,
                    ));
                    painter.add(Shape::closed_line(
                        screen_pts.clone(),
                        Stroke::new(stroke_w, lam_edge_col),
                    ));
                    screen_bounds(&screen_pts).expand(4.0)
                } else {
                    // Gniazdo w powierzchni — kształt „kości” osadzony idealnie na środku (x, y)
                    let axis_along_u = *direction == 'X';
                    let fill_col = if is_ghost {
                        Color32::from_rgba_unmultiplied(lam_face_col.r(), lam_face_col.g(), lam_face_col.b(), 8)
                    } else {
                        Color32::from_rgba_unmultiplied(
                            lam_face_col.r(),
                            lam_face_col.g(),
                            lam_face_col.b(),
                            52,
                        )
                    };
                    for part in face_socket_convex_parts(&p14, *x, *y, axis_along_u) {
                        let pts: Vec<Pos2> =
                            part.iter().map(|q| Pos2::new(sx(q[0]), sy(q[1]))).collect();
                        painter.add(Shape::convex_polygon(pts, fill_col, Stroke::NONE));
                    }
                    let outline_pts: Vec<Pos2> = lamello_p14::face_socket(&p14, *x, *y, axis_along_u)
                        .iter()
                        .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                        .collect();
                    if is_ghost {
                        let ghost_stroke = Color32::from_rgba_unmultiplied(lam_face_col.r(), lam_face_col.g(), lam_face_col.b(), 48);
                        draw_dashed_closed_poly(
                            &painter,
                            &outline_pts,
                            4.5,
                            4.5,
                            Stroke::new(0.95_f32, ghost_stroke),
                        );
                    } else {
                        painter.add(Shape::closed_line(
                            outline_pts.clone(),
                            Stroke::new(stroke_w, lam_face_col),
                        ));
                    }
                    screen_bounds(&outline_pts).expand(4.0)
                }
            }
            Operation::LamelloCabineo {
                collar_depth,
                body_contour,
                collar_contour,
                ..
            } => {
                let stroke_w = if is_sel {
                    2.0_f32
                } else if is_ghost {
                    0.95_f32
                } else {
                    1.2_f32
                };
                let mut bounds = Rect::NOTHING;

                // 1. Opcjonalny płytki kołnierz pod zaślepkę (np. 1 mm górnym wrzecionem ATC) — sam kontur bez wypełnienia i bez kreskowania
                let cab_col = assign_tint.unwrap_or(COL_CABINEO);
                if collar_depth.is_some() && collar_contour.len() >= 2 {
                    let c_pts: Vec<Pos2> = tessellate_loop(collar_contour, 8.0)
                        .iter()
                        .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                        .collect();
                    if is_ghost {
                        let c_ghost = Stroke::new(
                            0.95_f32,
                            Color32::from_rgba_unmultiplied(
                                cab_col.r(),
                                cab_col.g(),
                                cab_col.b(),
                                if is_sel { 145 } else { 56 },
                            ),
                        );
                        draw_dashed_closed_poly(&painter, &c_pts, 4.5, 3.8, c_ghost);
                    } else {
                        let c_stroke = Stroke::new(
                            if is_sel { 1.7_f32 } else { 1.05_f32 },
                            Color32::from_rgba_unmultiplied(
                                cab_col.r(),
                                cab_col.g(),
                                cab_col.b(),
                                if is_disabled { 95 } else { 210 },
                            ),
                        );
                        painter.add(Shape::closed_line(c_pts.clone(), c_stroke));
                    }
                    bounds = bounds.union(screen_bounds(&c_pts));
                }

                // 2. Pojedynczy kontur wynikowy z połączenia 3 okręgów Ø15 (jeden scalony obiekt bez 3 osobnych kół)
                let b_pts: Vec<Pos2> = tessellate_loop(body_contour, 7.0)
                    .iter()
                    .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                    .collect();
                if b_pts.len() >= 3 {
                    let b_fill = if is_ghost || is_disabled {
                        Color32::from_rgba_unmultiplied(
                            cab_col.r(),
                            cab_col.g(),
                            cab_col.b(),
                            10,
                        )
                    } else {
                        Color32::from_rgba_unmultiplied(
                            cab_col.r(),
                            cab_col.g(),
                            cab_col.b(),
                            58,
                        )
                    };
                    draw_filled_concave_poly(&painter, &b_pts, b_fill);
                    if is_ghost {
                        let ghost_col = Color32::from_rgba_unmultiplied(
                            cab_col.r(),
                            cab_col.g(),
                            cab_col.b(),
                            if is_sel { 155 } else { 62 },
                        );
                        draw_dashed_closed_poly(
                            &painter,
                            &b_pts,
                            4.5,
                            3.8,
                            Stroke::new(stroke_w, ghost_col),
                        );
                    } else {
                        painter.add(Shape::closed_line(
                            b_pts.clone(),
                            Stroke::new(stroke_w, cab_col),
                        ));
                    }
                    bounds = bounds.union(screen_bounds(&b_pts));
                }
                bounds.expand(4.0)
            }
            Operation::Groove {
                face,
                x,
                y,
                end_x,
                end_y,
                width,
                is_rabbet,
                prefer_saw,
                ..
            } => {
                let p1 = Pos2::new(sx(*x), sy(*y));
                let p2 = Pos2::new(sx(*end_x), sy(*end_y));
                let half_w = ((*width as f32) * 0.5 * scale).max(1.6_f32);
                let uses_saw = groove_uses_saw_blade(
                    *face,
                    *y,
                    *end_y,
                    *width,
                    *is_rabbet,
                    *prefer_saw,
                    cfg.saw_blade_thickness,
                    cfg.max_saw_groove_width,
                );
                let gcol = assign_tint.unwrap_or(if uses_saw { COL_GROOVE } else { COL_MILL });

                let bar_rect = if (p1.y - p2.y).abs() < 0.5 {
                    Rect::from_min_max(
                        Pos2::new(p1.x.min(p2.x), p1.y - half_w),
                        Pos2::new(p1.x.max(p2.x), p1.y + half_w),
                    )
                } else if (p1.x - p2.x).abs() < 0.5 {
                    Rect::from_min_max(
                        Pos2::new(p1.x - half_w, p1.y.min(p2.y)),
                        Pos2::new(p1.x + half_w, p1.y.max(p2.y)),
                    )
                } else {
                    Rect::from_two_pos(p1, p2).expand(half_w)
                };

                painter.rect_filled(
                    bar_rect,
                    0.0_f32,
                    Color32::from_rgba_unmultiplied(
                        gcol.r(),
                        gcol.g(),
                        gcol.b(),
                        if is_ghost { 10 } else { 68 },
                    ),
                );
                let sw = if is_sel {
                    1.9_f32
                } else if is_ghost {
                    0.95_f32
                } else {
                    1.1_f32
                };
                if is_ghost {
                    let ghost_col = Color32::from_rgba_unmultiplied(
                        gcol.r(),
                        gcol.g(),
                        gcol.b(),
                        if is_sel { 155 } else { 62 },
                    );
                    let corners = [
                        bar_rect.left_top(),
                        bar_rect.right_top(),
                        bar_rect.right_bottom(),
                        bar_rect.left_bottom(),
                    ];
                    draw_dashed_closed_poly(
                        &painter,
                        &corners,
                        4.5,
                        3.8,
                        Stroke::new(sw, ghost_col),
                    );
                } else {
                    painter.rect_stroke(
                        bar_rect,
                        0.0_f32,
                        Stroke::new(sw, gcol),
                        StrokeKind::Inside,
                    );
                }
                let _ = groove_saw_passes(*width, cfg.saw_blade_thickness);
                bar_rect.expand(4.0)
            }
            Operation::MillPocket {
                is_through,
                circle,
                contour,
                informative_only,
                ..
            } => {
                let sw = if is_sel {
                    2.0_f32
                } else if is_ghost && !*is_through && !*informative_only {
                    0.95_f32
                } else {
                    1.2_f32
                };
                let mill_col = assign_tint.unwrap_or(COL_MILL);
                if *informative_only {
                    // Otwór informacyjny (już wycięty w nestingu): traci żółty obrys frezowania i stanowi otwór w formatce.
                    let info_stroke_col = assign_tint.unwrap_or(if is_sel { ACC_2 } else { COL_EDGE });
                    if let Some((cx, cy, dia)) = *circle {
                        let c = Pos2::new(sx(cx), sy(cy));
                        let r_mm = (dia as f32) * 0.5;
                        let r = (r_mm * scale).max(1.8_f32);
                        painter.circle_filled(c, r, BG_CANVAS);
                        painter.circle_stroke(c, r, Stroke::new(sw, info_stroke_col));
                        Rect::from_center_size(c, Vec2::splat((r + 4.0) * 2.0))
                    } else {
                        let pts: Vec<Pos2> = tessellate_loop(contour, 8.0)
                            .iter()
                            .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                            .collect();
                        if pts.len() >= 3 {
                            draw_filled_concave_poly(&painter, &pts, BG_CANVAS);
                            painter.add(Shape::closed_line(
                                pts.clone(),
                                Stroke::new(sw, info_stroke_col),
                            ));
                        }
                        screen_bounds(&pts).expand(4.0)
                    }
                } else if let Some((cx, cy, dia)) = *circle {
                    let c = Pos2::new(sx(cx), sy(cy));
                    let r_mm = (dia as f32) * 0.5;
                    let r = (r_mm * scale).max(1.8_f32);
                    if *is_through {
                        painter.circle_filled(c, r, BG_CANVAS);
                        painter.circle_stroke(c, r, Stroke::new(sw, mill_col));
                        let inner_r = (r_mm - 1.5_f32) * scale;
                        if inner_r > 2.5_f32 && r - inner_r > 0.5_f32 {
                            painter.circle_stroke(
                                c,
                                inner_r,
                                Stroke::new(
                                    (scale * 0.45_f32).clamp(0.55_f32, 0.95_f32),
                                    Color32::from_rgba_unmultiplied(
                                        mill_col.r(),
                                        mill_col.g(),
                                        mill_col.b(),
                                        95,
                                    ),
                                ),
                            );
                        }
                    } else if is_ghost {
                        // Frezowanie z drugiej strony (Face 6 w X-Ray): półprzezroczysty, wyraźnie przygaszony duch z linią przerywaną
                        painter.circle_filled(
                            c,
                            r,
                            Color32::from_rgba_unmultiplied(
                                mill_col.r(),
                                mill_col.g(),
                                mill_col.b(),
                                10,
                            ),
                        );
                        let ghost_col = Color32::from_rgba_unmultiplied(
                            mill_col.r(),
                            mill_col.g(),
                            mill_col.b(),
                            if is_sel { 155 } else { 62 },
                        );
                        draw_dashed_circle(&painter, c, r, Stroke::new(sw, ghost_col));
                    } else {
                        painter.circle_filled(
                            c,
                            r,
                            Color32::from_rgba_unmultiplied(
                                mill_col.r(),
                                mill_col.g(),
                                mill_col.b(),
                                52,
                            ),
                        );
                        painter.circle_stroke(c, r, Stroke::new(sw, mill_col));
                    }
                    Rect::from_center_size(c, Vec2::splat((r + 4.0) * 2.0))
                } else {
                    let pts: Vec<Pos2> = tessellate_loop(contour, 8.0)
                        .iter()
                        .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                        .collect();
                    if pts.len() >= 3 {
                        if *is_through {
                            draw_filled_concave_poly(&painter, &pts, BG_CANVAS);
                            painter.add(Shape::closed_line(pts.clone(), Stroke::new(sw, mill_col)));
                        } else if is_ghost {
                            // Gniazdo frezowane z drugiej strony: przygaszony półprzezroczysty duch + styl przerywany
                            let gfill = Color32::from_rgba_unmultiplied(
                                mill_col.r(),
                                mill_col.g(),
                                mill_col.b(),
                                10,
                            );
                            let ghost_col = Color32::from_rgba_unmultiplied(
                                mill_col.r(),
                                mill_col.g(),
                                mill_col.b(),
                                if is_sel { 155 } else { 62 },
                            );
                            draw_filled_concave_poly(&painter, &pts, gfill);
                            draw_dashed_closed_poly(
                                &painter,
                                &pts,
                                4.5,
                                3.8,
                                Stroke::new(sw, ghost_col),
                            );
                        } else {
                            let fill = Color32::from_rgba_unmultiplied(
                                mill_col.r(),
                                mill_col.g(),
                                mill_col.b(),
                                52,
                            );
                            draw_filled_concave_poly(&painter, &pts, fill);
                            painter.add(Shape::closed_line(pts.clone(), Stroke::new(sw, mill_col)));
                        }
                    }
                    screen_bounds(&pts).expand(4.0)
                }
            }
            Operation::ContourCut {
                chain, scrap_poly, ..
            } => {
                // Podcięcie konturu (ContourCut):
                // - w trybie `Operacje` rysujemy zawsze wg koloru przypisania (błękitny/żółty/szary),
                // - w trybie `WIERTARKA` i `FORMATKA` pokazujemy nakładkę żółtą TYLKO wtedy, gdy podcięcie
                //   faktycznie jest ustawione na `DrillScx` (albo jest dezaktywowane).
                let show_contour_overlay =
                    assign_active || is_disabled || eff_target == OpTarget::DrillScx;
                let pts: Vec<Pos2> = tessellate_open_chain(chain, 6.0)
                    .iter()
                    .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                    .collect();
                if show_contour_overlay {
                    let ccol = assign_tint.unwrap_or(COL_MILL);
                    if scrap_poly.len() >= 3 {
                        let s_pts: Vec<Pos2> = tessellate_loop(scrap_poly, 8.0)
                            .iter()
                            .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                            .collect();
                        draw_filled_concave_poly(
                            &painter,
                            &s_pts,
                            Color32::from_rgba_unmultiplied(
                                ccol.r(),
                                ccol.g(),
                                ccol.b(),
                                if is_sel { 36 } else { 20 },
                            ),
                        );
                    }
                    if pts.len() >= 2 {
                        painter.add(Shape::line(
                            pts.clone(),
                            Stroke::new(
                                if is_sel || assign_active {
                                    2.3_f32
                                } else {
                                    1.45_f32
                                },
                                ccol,
                            ),
                        ));
                    }
                }
                screen_bounds(&pts).expand(5.0)
            }
        };

        let editable_mill =
            is_editable_milling_op(op, cfg.saw_blade_thickness, cfg.max_saw_groove_width);

        if is_sel {
            if editable_mill && !is_parts_csv_stage && !is_disabled && eff_target == OpTarget::DrillScx {
                let passes = plan_operation_passes(
                    op,
                    panel,
                    cfg.top_router_dia,
                    cfg.bottom_spindle_dia,
                    cfg.saw_blade_thickness,
                    cfg.max_saw_groove_width,
                );
                draw_selected_mill_passes_overlay(&painter, &passes, &sx, &sy);
            }

            let (bx0, by0, bx1, by1) = op_bbox_mm(op, panel);
            let sel_rect =
                Rect::from_two_pos(Pos2::new(sx(bx0), sy(by0)), Pos2::new(sx(bx1), sy(by1)))
                    .expand(6.0);
            painter.rect_stroke(
                sel_rect,
                0.0_f32,
                Stroke::new(1.1_f32, Color32::WHITE),
                StrokeKind::Outside,
            );
            let sel_lbl = if is_disabled {
                format!("N{:03} · {}  [DEZAKTYWOWANA]", (idx + 1) * 10, kind.short_name())
            } else if editable_mill && !is_second_pass && !is_parts_csv_stage {
                format!(
                    "N{:03} · {}  [kliknij ponownie: ścieżka]",
                    (idx + 1) * 10,
                    kind.short_name()
                )
            } else {
                format!("N{:03} · {}", (idx + 1) * 10, kind.short_name())
            };
            painter.text(
                Pos2::new(sel_rect.left(), sel_rect.top() - 4.0),
                Align2::LEFT_BOTTOM,
                sel_lbl,
                FontId::monospace(10.0_f32),
                Color32::WHITE,
            );
        }

        if let Some(pos) = pointer_pos {
            let hits = if let Operation::ContourCut { chain, .. } = op {
                let pts: Vec<Pos2> = tessellate_open_chain(chain, 8.0)
                    .iter()
                    .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                    .collect();
                is_near_open_poly(pos, &pts, 7.5)
                    || (vp.hovered_op.is_none() && hit_rect.contains(pos))
            } else {
                hit_rect.contains(pos)
            };
            if hits {
                vp.hovered_op = Some(idx);
            }
        }
    }

    // Obszar pływających przycisków w prawym dolnym rogu:
    // - na dole: kontrolki widoku [+][-][Centruj][Siatka]
    // - bezpośrednio nad nimi (8 px odstępu): pionowy pasek narzędzi + separator + widok/warstwy (36×36 px)
    const CTRL_MARGIN: f32 = 14.0;
    const BAR_W: f32 = 36.0;
    const CTRL_BTN_H: f32 = 36.0;
    const TOOL_BTN: f32 = 36.0;
    const TOOL_SEP_H: f32 = 7.0;
    let ctrl_bar_rect = Rect::from_min_size(
        Pos2::new(
            rect.right() - CTRL_MARGIN - BAR_W,
            rect.bottom() - CTRL_MARGIN - CTRL_BTN_H * 4.0,
        ),
        Vec2::new(BAR_W, CTRL_BTN_H * 4.0),
    );
    let tool_bar_h = TOOL_BTN * 8.0 + TOOL_SEP_H;
    let tool_bar_rect = Rect::from_min_size(
        Pos2::new(
            rect.right() - CTRL_MARGIN - BAR_W,
            ctrl_bar_rect.top() - 8.0 - tool_bar_h,
        ),
        Vec2::new(BAR_W, tool_bar_h),
    );
    let pointer_on_ctrl = pointer_pos.is_some_and(|p| {
        ctrl_bar_rect.contains(p) || tool_bar_rect.contains(p)
    });

    let mut click_mill_editor_op: Option<usize> = None;
    let mut click_assign_op: Option<usize> = None;
    if clicked && !pointer_on_ctrl {
        if let Some(op_idx) = vp.hovered_op {
            if is_parts_csv_stage && vp.active_parts_tool == PartsCanvasTool::AssignOpTarget {
                *selection = Some(Selection::Op(op_idx));
                click_assign_op = Some(op_idx);
            } else {
                let already_selected = *selection == Some(Selection::Op(op_idx));
                if already_selected
                    && !is_second_pass
                    && !is_parts_csv_stage
                    && panel.operations.get(op_idx).is_some_and(|op| {
                        is_editable_milling_op(op, cfg.saw_blade_thickness, cfg.max_saw_groove_width)
                    })
                {
                    click_mill_editor_op = Some(op_idx);
                } else {
                    *selection = Some(Selection::Op(op_idx));
                }
            }
        } else if let Some(edge_face) = vp.hovered_edge {
            *selection = Some(Selection::Edge(edge_face));
        } else {
            *selection = None;
        }
    }

    // 6–8. Elementy maszyny (łapy, bolec, gizmo (0,0)) wyświetlane wyłącznie w Etapie 2 (Wiertarka SCX)
    if !is_parts_csv_stage {
        // 6. Łapy zaciskowe — stała proporcja wysokości i szerokości, odsunięte powyżej formatki i napisu F2
        let clamps = compute_clamps(panel, cfg);
        for (i, c) in clamps.iter().enumerate() {
            let raw_rect =
                Rect::from_two_pos(Pos2::new(sx(c.x0), sy(c.y0)), Pos2::new(sx(c.x1), sy(c.y1)));
            // Dopilnuj minimalnego odstępu ponad górną krawędzią formatki (aby nigdy nie najść na F2, obrzeże ani otwory)
            let min_clear_bottom = oy_top - (f_lbl_off + 8.0_f32).max(24.0_f32);
            let shift_up = (raw_rect.bottom() - min_clear_bottom).max(0.0_f32);
            let crect = raw_rect.translate(Vec2::new(0.0_f32, -shift_up));

            let lip_h = (crect.height() * 0.16_f32).clamp(2.0_f32, 6.0_f32);
            let lip_rect = Rect::from_min_max(
                Pos2::new(crect.left(), crect.bottom() - lip_h),
                crect.right_bottom(),
            );
            let fill = Color32::from_rgba_unmultiplied(35, 39, 42, 238);
            let stroke = Color32::from_rgb(90, 99, 106);
            let lip_col = Color32::from_rgb(58, 65, 72);
            painter.rect_filled(crect, 0.0_f32, fill);
            painter.rect_filled(lip_rect, 0.0_f32, lip_col);
            painter.rect_stroke(crect, 0.0_f32, Stroke::new(1.0_f32, stroke), StrokeKind::Inside);

            let body_h = (crect.height() - lip_h).max(0.0_f32);
            if crect.width() >= 28.0 && body_h >= 10.0 {
                let fsz = (crect.width() * 0.115).clamp(7.0_f32, 12.5_f32);
                painter.text(
                    Pos2::new(crect.center().x, crect.top() + body_h * 0.5),
                    Align2::CENTER_CENTER,
                    format!("Łapa {}", i + 1),
                    FontId::monospace(fsz),
                    TX_2,
                );
            }
        }

        // 7. Bolec pozycjonujący — czerwono-różowy okrąg, skalowany proporcjonalnie, bez linii środkowych i bez podpisu
        let pin_center = Pos2::new(
            ox_right + (cfg.pin_dx_mm as f32) * scale,
            oy_top + (cfg.pin_dy_mm.min(panel.width * 0.5) as f32) * scale,
        );
        let pin_r = (((cfg.pin_dia_mm * 0.5) as f32) * scale).max(2.0_f32);
        painter.circle(
            pin_center,
            pin_r,
            Color32::from_rgba_unmultiplied(242, 134, 156, 215),
            Stroke::new(1.3_f32, Color32::from_rgb(224, 66, 96)),
        );

        // 8. Punkt zerowy (0,0) w prawym górnym narożniku formatki — skalowany i odsunięty na zewnątrz krawędzi
        draw_origin_gizmo(&painter, Pos2::new(ox_right, oy_top), board_rect);
    }

    // 9. Nakładka lewa górna (tylko w trybie Wiertarka; w Formatkach zastąpiona górnym paskiem stanu)
    if !is_parts_csv_stage {
        let ovl_pos = rect.left_top() + Vec2::new(12.0, 10.0);
        painter.text(
            ovl_pos,
            Align2::LEFT_TOP,
            panel.name.clone(),
            FontId::monospace(11.5_f32),
            TX,
        );
        let side_tag = if is_upside_down_side {
            if is_second_pass {
                "  ·  Druga strona (_STR2)"
            } else {
                "  ·  Druga strona"
            }
        } else {
            ""
        };
        painter.text(
            ovl_pos + Vec2::new(0.0, 16.0),
            Align2::LEFT_TOP,
            format!(
                "{} × {} × {} mm{}",
                format_num(panel.length),
                format_num(panel.width),
                format_num(panel.thickness),
                side_tag
            ),
            FontId::monospace(10.5_f32),
            if is_upside_down_side {
                Color32::from_rgb(72, 214, 198)
            } else {
                TX_2
            },
        );
        if manual_skip {
            painter.text(
                ovl_pos + Vec2::new(0.0, 32.0),
                Align2::LEFT_TOP,
                "POMIJANA PRZY EKSPORCIE",
                FontId::monospace(10.5_f32),
                WARN,
            );
        }
    }

    // 11a. W Etapie 2: pływające przyciski obracania; w Etapie 1: klikalna plakietka trasy i wizualny status CSV na rysunku
    let mut action = if let Some(ovl) = parts_csv_overlay {
        let mut act = ViewportAction::None;

        // Górny pasek stanu formatki (lewo: nazwa · wymiary · materiał/wzór | prawo: ważne stany i plakietki)
        let top_bar_h = 30.0_f32;
        let top_bar_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), top_bar_h));
        painter.rect_filled(top_bar_rect, 0.0_f32, Color32::from_rgb(18, 19, 22));
        painter.line_segment(
            [top_bar_rect.left_bottom(), top_bar_rect.right_bottom()],
            Stroke::new(1.0_f32, LINE),
        );

        // Lewa strona paska: nazwa · wymiary · wzór / materiał
        let mut left_x = top_bar_rect.left() + 12.0;
        let bar_cy = top_bar_rect.center().y;
        let name_g = painter.layout_no_wrap(
            ovl.panel_name.to_string(),
            FontId::monospace(11.5_f32),
            Color32::from_rgb(235, 240, 246),
        );
        painter.galley(
            Pos2::new(left_x, bar_cy - name_g.size().y * 0.5),
            name_g.clone(),
            Color32::from_rgb(235, 240, 246),
        );
        left_x += name_g.size().x + 10.0;

        let dim_txt = format!(
            "·  {} × {} × {} mm",
            format_num(panel.length),
            format_num(panel.width),
            format_num(panel.thickness)
        );
        let dim_g = painter.layout_no_wrap(dim_txt, FontId::monospace(11.0_f32), TX_2);
        painter.galley(Pos2::new(left_x, bar_cy - dim_g.size().y * 0.5), dim_g, TX_2);

        // Prawa strona paska: ważne stany i klikalne plakietki (od prawej do lewej)
        let mut right_x = top_bar_rect.right() - 10.0;
        let badge_h = 20.0_f32;
        let badge_y = bar_cy - badge_h * 0.5;

        // 1) Plakietka trasy (klikalna -> CycleRoute)
        let (r_txt, r_fg, r_bg, r_bd) = match ovl.route {
            MachiningRoute::DrillMachine => (
                if ovl.is_manual_route { "WIERTARKA*" } else { "WIERTARKA" },
                Color32::from_rgb(252, 211, 77),
                Color32::from_rgb(56, 38, 12),
                Color32::from_rgb(217, 119, 6),
            ),
            MachiningRoute::NestingDrill => (
                if ovl.is_manual_route { "WIERC. NESTING*" } else { "WIERC. NESTING" },
                Color32::from_rgb(94, 234, 212),
                Color32::from_rgb(13, 42, 44),
                Color32::from_rgb(20, 184, 166),
            ),
            MachiningRoute::CutOnly => (
                if ovl.is_manual_route { "ROZKRÓJ*" } else { "ROZKRÓJ" },
                Color32::from_rgb(253, 148, 160),
                Color32::from_rgb(62, 22, 28),
                Color32::from_rgb(225, 68, 88),
            ),
        };
        let r_galley = painter.layout_no_wrap(r_txt.to_string(), FontId::monospace(10.0_f32), r_fg);
        let r_w = r_galley.size().x + 14.0;
        right_x -= r_w;
        let r_rect = Rect::from_min_size(Pos2::new(right_x, badge_y), Vec2::new(r_w, badge_h));
        let r_resp = ui
            .interact(r_rect, egui::Id::new("parts_csv_route_badge"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Kliknij, aby przełączyć trasę formatki (Auto / Wiertarka / Wiercenie Nesting / Rozkrój)");
        painter.rect_filled(r_rect, 0.0_f32, if r_resp.hovered() { r_bg.linear_multiply(1.25) } else { r_bg });
        painter.rect_stroke(r_rect, 0.0_f32, Stroke::new(1.0_f32, r_bd), StrokeKind::Inside);
        painter.galley(
            Pos2::new(r_rect.center().x - r_galley.size().x * 0.5, r_rect.center().y - r_galley.size().y * 0.5),
            r_galley,
            r_fg,
        );
        if r_resp.clicked() {
            act = ViewportAction::CycleRoute;
        }
        right_x -= 6.0;

        // 2) Plakietka kodu obrzeży 2K2D / 2D2K (biała, klikalna -> przełącza dominację narożników!)
        if let Some(ec) = ovl.edge_code.filter(|s| !s.trim().is_empty()) {
            let ec_empty = ec == "BRAK" || ec == "0D0K";
            let ec_fg = if ec_empty { TX_2 } else { Color32::from_rgb(245, 248, 252) };
            let ec_bg = if ec_empty { Color32::from_rgb(24, 27, 32) } else { Color32::from_rgb(32, 36, 42) };
            let ec_bd = if ec_empty { LINE_2 } else { Color32::from_rgba_unmultiplied(245, 248, 252, 145) };
            let ec_galley = painter.layout_no_wrap(ec.to_string(), FontId::monospace(10.5_f32), ec_fg);
            let ec_w = ec_galley.size().x + 14.0;
            right_x -= ec_w;
            let ec_rect = Rect::from_min_size(Pos2::new(right_x, badge_y), Vec2::new(ec_w, badge_h));
            let ec_resp = ui
                .interact(ec_rect, egui::Id::new("parts_top_edge_code_badge"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Kod oklejania (2K2D / 2D2K) · kliknij, aby przełączyć nakładanie narożników");
            painter.rect_filled(ec_rect, 0.0_f32, if ec_resp.hovered() { ec_bg.linear_multiply(1.25) } else { ec_bg });
            painter.rect_stroke(ec_rect, 0.0_f32, Stroke::new(1.0_f32, ec_bd), StrokeKind::Inside);
            painter.galley(
                Pos2::new(ec_rect.center().x - ec_galley.size().x * 0.5, ec_rect.center().y - ec_galley.size().y * 0.5),
                ec_galley,
                ec_fg,
            );
            if ec_resp.clicked() {
                let next_ord = match ovl.edge_order {
                    tekton_core::edge_code::EdgeBandOrder::ShortThenLong => {
                        tekton_core::edge_code::EdgeBandOrder::LongThenShort
                    }
                    tekton_core::edge_code::EdgeBandOrder::LongThenShort => {
                        tekton_core::edge_code::EdgeBandOrder::ShortThenLong
                    }
                };
                act = ViewportAction::SetEdgeOrder(next_ord);
            }
            right_x -= 6.0;
        }

        // 3) Plakietka strony płyty (AKRYL / PLECY — tylko gdy ustawiona)
        if ovl.surface_face != tekton_core::step_csv_pairing::SurfaceFace::None {
            let (sf_txt, sf_fg, sf_bg, sf_bd) = match ovl.surface_face {
                tekton_core::step_csv_pairing::SurfaceFace::AcrylicTop => (
                    "AKRYL",
                    Color32::from_rgb(125, 211, 252),
                    Color32::from_rgb(14, 42, 56),
                    Color32::from_rgb(56, 189, 248),
                ),
                tekton_core::step_csv_pairing::SurfaceFace::BackerTop => (
                    "PLECY",
                    Color32::from_rgb(214, 169, 122),
                    Color32::from_rgb(44, 34, 24),
                    Color32::from_rgb(180, 130, 82),
                ),
                tekton_core::step_csv_pairing::SurfaceFace::None => unreachable!(),
            };
            let sf_g = painter.layout_no_wrap(sf_txt.to_string(), FontId::monospace(10.0_f32), sf_fg);
            let sf_w = sf_g.size().x + 12.0;
            right_x -= sf_w;
            let sf_rect = Rect::from_min_size(Pos2::new(right_x, badge_y), Vec2::new(sf_w, badge_h));
            let sf_resp = ui
                .interact(sf_rect, egui::Id::new("parts_top_face_badge"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Strona płyty · kliknij, aby zmienić (AKRYL / PLECY / Brak)");
            painter.rect_filled(sf_rect, 0.0_f32, if sf_resp.hovered() { sf_bg.linear_multiply(1.25) } else { sf_bg });
            painter.rect_stroke(sf_rect, 0.0_f32, Stroke::new(1.0_f32, sf_bd), StrokeKind::Inside);
            painter.galley(
                Pos2::new(sf_rect.center().x - sf_g.size().x * 0.5, sf_rect.center().y - sf_g.size().y * 0.5),
                sf_g,
                sf_fg,
            );
            if sf_resp.clicked() {
                act = ViewportAction::CycleSurfaceFace;
            }
            right_x -= 6.0;
        }

        // 4) Plakietka naddatku (CSV lub ręczny)
        if let Some(al) = ovl.allowance {
            let al_txt = al.badge_text().to_uppercase();
            let (al_fg, al_bg, al_bd) = if al.has_extra_mm() {
                (
                    Color32::from_rgb(216, 180, 254),
                    Color32::from_rgb(44, 22, 68),
                    Color32::from_rgb(168, 85, 247),
                )
            } else {
                (
                    Color32::from_rgb(253, 224, 71),
                    Color32::from_rgb(52, 36, 12),
                    Color32::from_rgb(202, 138, 4),
                )
            };
            let al_g = painter.layout_no_wrap(al_txt, FontId::monospace(10.0_f32), al_fg);
            let al_w = al_g.size().x + 12.0;
            right_x -= al_w;
            let al_rect = Rect::from_min_size(Pos2::new(right_x, badge_y), Vec2::new(al_w, badge_h));
            let _ = ui
                .interact(al_rect, egui::Id::new("parts_csv_allowance_badge"), Sense::hover())
                .on_hover_text("Naddatek rozkrojowy / zapas z CSV");
            painter.rect_filled(al_rect, 0.0_f32, al_bg);
            painter.rect_stroke(al_rect, 0.0_f32, Stroke::new(1.0_f32, al_bd), StrokeKind::Inside);
            painter.galley(
                Pos2::new(al_rect.center().x - al_g.size().x * 0.5, al_rect.center().y - al_g.size().y * 0.5),
                al_g,
                al_fg,
            );
            right_x -= 6.0;
        }

        // 5) Plakietka zgodności CSV (klikalna -> otwiera Tabelę CSV)
        let (csv_txt, csv_tip, csv_fg, csv_bg, csv_bd) = if let Some(m) = ovl.csv_match {
            let mut tip_parts: Vec<String> = Vec::new();
            if let Some(q) = m.csv_qty {
                tip_parts.push(format!("Ilość: ×{q}"));
            }
            if m.dim_mismatch || m.thk_mismatch {
                let cl = m.csv_length.map(format_num).unwrap_or_else(|| "?".into());
                let cw = m.csv_width.map(format_num).unwrap_or_else(|| "?".into());
                let ct = m.csv_thickness.map(format_num).unwrap_or_else(|| "?".into());
                tip_parts.push(format!("Różnica wymiaru CSV: {cl}×{cw}×{ct}"));
            }
            if m.edge_mismatch {
                let se = if m.step_edge_code.is_empty() { "brak" } else { &m.step_edge_code };
                tip_parts.push(format!("Obrzeże STEP:{se} ≠ CSV:{}", m.csv_edge_code));
            }
            if m.has_any_mismatch() {
                (
                    format!("CSV #{} !", m.row_idx + 1),
                    format!("Rozbieżności z CSV ({}) · kliknij, aby otworzyć Tabelę CSV", tip_parts.join(" · ")),
                    Color32::from_rgb(253, 224, 71),
                    Color32::from_rgb(58, 36, 12),
                    Color32::from_rgb(234, 179, 8),
                )
            } else {
                let qty_s = m.csv_qty.map(|q| format!(" ×{q}")).unwrap_or_default();
                (
                    format!("CSV #{} OK{qty_s}", m.row_idx + 1),
                    "Zgodne z CSV · kliknij, aby otworzyć Tabelę CSV".to_string(),
                    Color32::from_rgb(134, 239, 172),
                    Color32::from_rgb(14, 40, 26),
                    Color32::from_rgb(34, 197, 94),
                )
            }
        } else if ovl.csv_loaded {
            (
                "CSV: brak".to_string(),
                "Brak dopasowanego wiersza w CSV · kliknij, aby otworzyć Tabelę CSV".to_string(),
                TX_2,
                Color32::from_rgb(32, 30, 36),
                Color32::from_rgb(110, 96, 130),
            )
        } else {
            (String::new(), String::new(), TX_3, BG_2, LINE_2)
        };

        if !csv_txt.is_empty() {
            let cg = painter.layout_no_wrap(csv_txt, FontId::monospace(10.0_f32), csv_fg);
            let cw = cg.size().x + 12.0;
            right_x -= cw;
            let c_rect = Rect::from_min_size(Pos2::new(right_x, badge_y), Vec2::new(cw, badge_h));
            let c_resp = ui
                .interact(c_rect, egui::Id::new("parts_csv_status_badge"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(csv_tip);
            painter.rect_filled(c_rect, 0.0_f32, if c_resp.hovered() { csv_bg.linear_multiply(1.25) } else { csv_bg });
            painter.rect_stroke(c_rect, 0.0_f32, Stroke::new(1.0_f32, csv_bd), StrokeKind::Inside);
            painter.galley(
                Pos2::new(c_rect.center().x - cg.size().x * 0.5, c_rect.center().y - cg.size().y * 0.5),
                cg,
                csv_fg,
            );
            if c_resp.clicked() {
                act = ViewportAction::OpenCsvTable;
            }
        }
        act
    } else {
        let has_lamello_p14 = panel
            .operations
            .iter()
            .chain(ghost_ops.iter())
            .any(|op| matches!(op, Operation::LamelloP14 { .. }));
        draw_floating_orient_controls(
            ui,
            &painter,
            tool_bar_rect,
            has_user_transforms,
            is_upside_down_side,
            has_lamello_p14,
            true,
            layers_open,
        )
    };
    if matches!(action, ViewportAction::None) && !matches!(tool_action, ViewportAction::None) {
        action = tool_action;
    }
    if matches!(action, ViewportAction::None) {
        if let Some(assign_idx) = click_assign_op {
            action = ViewportAction::ApplyOpAssign {
                op_idx: assign_idx,
                mode: vp.op_assign_mode,
            };
        } else if let Some(ed_idx) = click_mill_editor_op {
            action = ViewportAction::OpenMillEditor(ed_idx);
        }
    }

    // 11b. Pływające przyciski w prawym dolnym rogu: [+] [-] [Centruj] [Siatka]
    draw_floating_viewport_controls(ui, &painter, ctrl_bar_rect, vp, true);

    // 11c. Pływające narzędzia Etapu 1 (Formatki) w prawym dolnym rogu nad [+][-][Centruj][Siatka]:
    //      [Obrzeże] [Naddatek] [Listwa] [Zacięcie] [Strona] — separator — [Przekroje] [Warstwy]
    //      + pasek pól wartości aktywnego narzędzia u dołu po lewej.
    if let Some(ovl) = parts_csv_overlay {
        let bar_act = draw_floating_parts_tools_right(
            ui,
            &painter,
            rect,
            tool_bar_rect,
            vp,
            ovl,
        );
        if !matches!(bar_act, ViewportAction::None) {
            action = bar_act;
        }
    } else if vp.active_parts_tool != PartsCanvasTool::Select {
        vp.active_parts_tool = PartsCanvasTool::Select;
    }

    // 12. Podpowiedź na pasku stanu + wąskie menu kontekstowe PPM
    if response.hovered() && !pointer_on_ctrl {
        let can_edit_hov = vp.hovered_op.is_some_and(|oi| {
            !is_second_pass
                && !is_parts_csv_stage
                && panel.operations.get(oi).is_some_and(|op| {
                    is_editable_milling_op(op, cfg.saw_blade_thickness, cfg.max_saw_groove_width)
                })
        });
        if is_parts_csv_stage && vp.active_parts_tool == PartsCanvasTool::AssignOpTarget {
            ui_kit::set_hint(
                ui.ctx(),
                "Kliknij operację: AUTO / NESTING / WIERTARKA / OTWORY / DEZAKTYWUJ (błękitny = Nesting, żółty = Wiertarka, szary = wył.) · Esc: wyjście",
            );
        } else if can_edit_hov {
            ui_kit::set_hint(
                ui.ctx(),
                "Kliknij ponownie lub PPM: edytuj ścieżkę frezowania · Kółko: zoom do kursora",
            );
        } else {
            ui_kit::set_hint(
                ui.ctx(),
                "Kółko: zoom do kursora · ŚPM / przeciągnij: przesuń · Dwuklik ŚPM / F: dopasuj · PPM: menu",
            );
        }
    }

    if response.secondary_clicked() && !pointer_on_ctrl {
        vp.ctx_menu_pos = response.interact_pointer_pos().or(pointer_pos);
        vp.ctx_menu_op = vp.hovered_op;
        if let Some(op_i) = vp.hovered_op {
            *selection = Some(Selection::Op(op_i));
        }
    }

    let editable_ctx_op = vp.ctx_menu_op.filter(|&oi| {
        !is_second_pass
            && !is_parts_csv_stage
            && panel.operations.get(oi).is_some_and(|op| {
                is_editable_milling_op(op, cfg.saw_blade_thickness, cfg.max_saw_groove_width)
            })
    });
    let mut menu_pos = vp.ctx_menu_pos;
    let ctx_clone = ui.ctx().clone();
    show_context_menu(&ctx_clone, "cad_vp_ppm", &mut menu_pos, |m| {
        if let Some(ed_op) = editable_ctx_op {
            if m.item(Some(Icon::Edit), "Edytuj ścieżkę frezu…", "", true) {
                action = ViewportAction::OpenMillEditor(ed_op);
            }
            m.separator();
        }
        if m.item(Some(Icon::Fit), "Dopasuj widok", "F", true) {
            vp.reset_camera();
        }
        if m.item(Some(Icon::Search), "Powiększenie 100%", "", (vp.zoom - 1.0).abs() > 0.01) {
            vp.zoom = 1.0;
            vp.pan = Vec2::ZERO;
        }
        let grid_lbl = if vp.show_grid {
            "Ukryj siatkę CAD"
        } else {
            "Pokaż siatkę CAD"
        };
        if m.item(Some(Icon::Grid), grid_lbl, "G", true) {
            vp.show_grid = !vp.show_grid;
        }
        m.separator();
        if m.item(Some(Icon::RotateCw), "Obróć +90°", "", true) {
            action = ViewportAction::Transform(PanelTransform::Rotate90Plus);
        }
        if m.item(Some(Icon::RotateCcw), "Obróć -90°", "", true) {
            action = ViewportAction::Transform(PanelTransform::Rotate90Minus);
        }
        if m.item(Some(Icon::FlipV), "Odwróć stronę (F5/F6)", "", true) {
            action = ViewportAction::Transform(PanelTransform::FlipUpsideDown);
        }
        if m.item(Some(Icon::Reset), "Resetuj orientację", "", has_user_transforms) {
            action = ViewportAction::ResetTransforms;
        }
    });
    vp.ctx_menu_pos = menu_pos;

    // 13. Tooltip
    if !pointer_on_ctrl && vp.ctx_menu_pos.is_none() {
        if let Some(pos) = pointer_pos {
            if let Some(op_idx) = vp.hovered_op {
                if let Some(op) = panel.operations.get(op_idx) {
                    let dis_tag = if panel.is_op_disabled(op_idx) {
                        " [DEZAKTYWOWANA]"
                    } else {
                        ""
                    };
                    let tip = format!("N{:03} · {}{}", (op_idx + 1) * 10, op, dis_tag);
                    draw_tooltip(&painter, pos + Vec2::new(14.0, 14.0), &tip);
                }
            } else if let Some(edge_face) = vp.hovered_edge {
                let code = panel.edges.code_label(edge_face);
                let tip = format!("{}\n{}", edge_face_label(edge_face), code);
                draw_tooltip(&painter, pos + Vec2::new(14.0, 14.0), &tip);
            }
        }
    }

    action
}

fn draw_floating_orient_controls(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    bar_rect: Rect,
    has_user_transforms: bool,
    is_upside_down_side: bool,
    has_lamello_p14: bool,
    show_layers_btn: bool,
    layers_open: bool,
) -> ViewportAction {
    let mut action = ViewportAction::None;
    let btn_w = bar_rect.width();
    let btn_h = btn_w; // 36×36 px
    let sep_h = 7.0_f32;

    painter.rect_filled(bar_rect, 0.0_f32, Color32::from_rgb(20, 20, 20));

    let items: [(Option<PanelTransform>, &str); 6] = [
        (
            Some(PanelTransform::Rotate90Plus),
            "Obróć o +90° (zgodnie z ruchem wskazówek zegara)",
        ),
        (
            Some(PanelTransform::Rotate90Minus),
            "Obróć o −90° (przeciwnie do ruchu wskazówek zegara)",
        ),
        (
            Some(PanelTransform::MirrorTopBottom),
            "Odbicie lustrzane Góra / Dół (tylko XY — bez zamiany stron F5/F6)",
        ),
        (
            Some(PanelTransform::MirrorLeftRight),
            "Odbicie lustrzane Lewo / Prawo (tylko XY — bez zamiany stron F5/F6)",
        ),
        (
            Some(PanelTransform::FlipUpsideDown),
            "Odwróć stronę Góra ↔ Dół (F5 ↔ F6) — zamienia wiercenia F5 na F6 i F6 na F5",
        ),
        (
            None,
            "Reset orientacji — przywróć domyślne ułożenie wyznaczone przez silnik",
        ),
    ];

    for (idx, (xf_opt, tip)) in items.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(bar_rect.left(), bar_rect.top() + (idx as f32) * btn_h),
            Vec2::new(btn_w, btn_h),
        );
        let is_reset = xf_opt.is_none();
        let is_flip_z = matches!(xf_opt, Some(PanelTransform::FlipUpsideDown));
        let is_mirror = matches!(
            xf_opt,
            Some(PanelTransform::MirrorTopBottom | PanelTransform::MirrorLeftRight)
        );
        let mirror_blocked = is_mirror && has_lamello_p14;
        let enabled = (!is_reset || has_user_transforms) && !mirror_blocked;
        let active_on = (is_reset && has_user_transforms) || (is_flip_z && is_upside_down_side);

        let mut resp = ui.interact(r, egui::Id::new(("vp_orient_btn", idx)), Sense::click());
        if enabled {
            resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        let eff_tip = if mirror_blocked {
            "Zablokowane: formatka zawiera gniazda Lamello P14 (odbicie lustrzane jest niedozwolone)"
        } else {
            *tip
        };
        resp = resp.on_hover_text(eff_tip);

        let down = enabled && resp.is_pointer_button_down_on();
        let hov = enabled && resp.hovered();

        let bg = if down {
            Color32::from_rgb(14, 58, 73)
        } else if hov {
            Color32::from_rgb(34, 40, 44)
        } else if active_on {
            BG_SEL
        } else {
            Color32::from_rgb(20, 20, 20)
        };
        painter.rect_filled(r, 0.0_f32, bg);

        if idx > 0 {
            painter.line_segment([r.left_top(), r.right_top()], Stroke::new(1.0_f32, LINE));
        }

        let icon_col = if !enabled {
            Color32::from_rgba_unmultiplied(TX_3.r(), TX_3.g(), TX_3.b(), 110)
        } else if down || hov {
            Color32::WHITE
        } else if active_on {
            ACC_2
        } else {
            TX_2
        };
        let c = if down {
            r.center() + Vec2::new(0.0_f32, 1.0_f32)
        } else {
            r.center()
        };

        draw_orient_icon(painter, c, idx, icon_col, bg);

        if enabled && resp.clicked() {
            action = match xf_opt {
                Some(xf) => ViewportAction::Transform(*xf),
                None => ViewportAction::ResetTransforms,
            };
        }
    }

    if show_layers_btn {
        // Delikatna pozioma kreska rozdzielająca narzędzia od widoków/warstw
        let sep_y = bar_rect.top() + 6.0 * btn_h + sep_h * 0.5;
        painter.line_segment(
            [
                Pos2::new(bar_rect.left() + 6.0, sep_y),
                Pos2::new(bar_rect.right() - 6.0, sep_y),
            ],
            Stroke::new(1.0_f32, LINE_2),
        );

        let r = Rect::from_min_size(
            Pos2::new(bar_rect.left(), bar_rect.top() + 6.0 * btn_h + sep_h),
            Vec2::new(btn_w, btn_h),
        );
        let resp = ui
            .interact(r, egui::Id::new("vp_drill_layers_btn"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Warstwy widoku (L): przełączaj widoczność obróbek i obrzeży");
        let hov = resp.hovered();
        let bg = if layers_open {
            Color32::from_rgba_unmultiplied(ACC_2.r(), ACC_2.g(), ACC_2.b(), 44)
        } else if hov {
            Color32::from_rgb(34, 40, 44)
        } else {
            Color32::from_rgb(20, 20, 20)
        };
        painter.rect_filled(r, 0.0_f32, bg);
        let fg = if layers_open {
            ACC_2
        } else if hov {
            Color32::WHITE
        } else {
            TX_2
        };
        draw_layers_stack_icon(painter, r.center(), fg);
        if resp.clicked() {
            action = ViewportAction::ToggleLayers;
        }
    }

    painter.rect_stroke(
        bar_rect,
        0.0_f32,
        Stroke::new(1.0_f32, LINE_2),
        StrokeKind::Inside,
    );

    action
}

#[inline]
fn icon_pt(c: Pos2, x: f32, y: f32) -> Pos2 {
    Pos2::new(c.x + (x - 12.0), c.y + (y - 12.0))
}

#[inline]
fn icon_rect(c: Pos2, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(icon_pt(c, x, y), Vec2::new(w, h))
}

fn draw_quad_bezier(painter: &egui::Painter, p0: Pos2, p1: Pos2, p2: Pos2, stroke: Stroke) {
    const STEPS: usize = 10;
    let mut pts = Vec::with_capacity(STEPS + 1);
    for i in 0..=STEPS {
        let t = (i as f32) / (STEPS as f32);
        let u = 1.0 - t;
        let x = u * u * p0.x + 2.0 * u * t * p1.x + t * t * p2.x;
        let y = u * u * p0.y + 2.0 * u * t * p1.y + t * t * p2.y;
        pts.push(Pos2::new(x, y));
    }
    painter.add(Shape::line(pts, stroke));
}

fn draw_layers_stack_icon(painter: &egui::Painter, c: Pos2, col: Color32) {
    let s = Stroke::new(1.5_f32, col);
    painter.add(Shape::closed_line(
        vec![
            icon_pt(c, 12.0, 4.5),
            icon_pt(c, 3.5, 9.0),
            icon_pt(c, 12.0, 13.5),
            icon_pt(c, 20.5, 9.0),
        ],
        s,
    ));
    painter.add(Shape::line(
        vec![
            icon_pt(c, 3.5, 13.0),
            icon_pt(c, 12.0, 17.5),
            icon_pt(c, 20.5, 13.0),
        ],
        s,
    ));
    painter.add(Shape::line(
        vec![
            icon_pt(c, 3.5, 16.8),
            icon_pt(c, 12.0, 21.3),
            icon_pt(c, 20.5, 16.8),
        ],
        s,
    ));
}

fn draw_orient_icon(painter: &egui::Painter, c: Pos2, idx: usize, col: Color32, bg: Color32) {
    let s = Stroke::new(1.5_f32, col);
    match idx {
        0 => {
            // Obróć +90° (Wariant A: prostokąt formatki + łuk CW + grot)
            painter.rect_stroke(icon_rect(c, 4.0, 10.5, 9.0, 9.0), 0.0_f32, s, StrokeKind::Middle);
            draw_quad_bezier(
                painter,
                icon_pt(c, 9.0, 7.5),
                icon_pt(c, 17.2, 6.2),
                icon_pt(c, 18.5, 13.0),
                s,
            );
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 15.8, 11.8),
                    icon_pt(c, 18.5, 13.0),
                    icon_pt(c, 19.6, 10.3),
                ],
                s,
            ));
        }
        1 => {
            // Obróć −90° (Wariant A: lustro +90° — prostokąt po prawej + łuk CCW + grot)
            painter.rect_stroke(icon_rect(c, 11.0, 10.5, 9.0, 9.0), 0.0_f32, s, StrokeKind::Middle);
            draw_quad_bezier(
                painter,
                icon_pt(c, 15.0, 7.5),
                icon_pt(c, 6.8, 6.2),
                icon_pt(c, 5.5, 13.0),
                s,
            );
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 8.2, 11.8),
                    icon_pt(c, 5.5, 13.0),
                    icon_pt(c, 4.4, 10.3),
                ],
                s,
            ));
        }
        2 => {
            // Lustro Góra / Dół (Wariant C: przerywana oś pozioma + pionowa strzałka góra↔dół)
            painter.add(Shape::dashed_line(
                &[icon_pt(c, 4.0, 12.0), icon_pt(c, 20.0, 12.0)],
                Stroke::new(1.3_f32, col),
                2.5_f32,
                2.0_f32,
            ));
            painter.line_segment([icon_pt(c, 12.0, 4.5), icon_pt(c, 12.0, 19.5)], s);
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 9.0, 7.5),
                    icon_pt(c, 12.0, 4.5),
                    icon_pt(c, 15.0, 7.5),
                ],
                s,
            ));
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 9.0, 16.5),
                    icon_pt(c, 12.0, 19.5),
                    icon_pt(c, 15.0, 16.5),
                ],
                s,
            ));
        }
        3 => {
            // Lustro Lewo / Prawo (Wariant C: przerywana oś pionowa + pozioma strzałka lewo↔prawo)
            painter.add(Shape::dashed_line(
                &[icon_pt(c, 12.0, 4.0), icon_pt(c, 12.0, 20.0)],
                Stroke::new(1.3_f32, col),
                2.5_f32,
                2.0_f32,
            ));
            painter.line_segment([icon_pt(c, 4.5, 12.0), icon_pt(c, 19.5, 12.0)], s);
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 7.5, 9.0),
                    icon_pt(c, 4.5, 12.0),
                    icon_pt(c, 7.5, 15.0),
                ],
                s,
            ));
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 16.5, 9.0),
                    icon_pt(c, 19.5, 12.0),
                    icon_pt(c, 16.5, 15.0),
                ],
                s,
            ));
        }
        4 => {
            // Przewrót Z F5↔F6 (Wariant A: przekrój płyty + dwie strzałki łukowe góra i dół)
            painter.rect_stroke(icon_rect(c, 4.0, 10.2, 16.0, 3.6), 0.0_f32, s, StrokeKind::Middle);
            draw_quad_bezier(
                painter,
                icon_pt(c, 7.0, 7.5),
                icon_pt(c, 12.0, 3.5),
                icon_pt(c, 17.0, 7.5),
                s,
            );
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 14.8, 7.5),
                    icon_pt(c, 17.0, 7.5),
                    icon_pt(c, 16.6, 5.1),
                ],
                s,
            ));
            draw_quad_bezier(
                painter,
                icon_pt(c, 17.0, 16.5),
                icon_pt(c, 12.0, 20.5),
                icon_pt(c, 7.0, 16.5),
                s,
            );
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 9.2, 16.5),
                    icon_pt(c, 7.0, 16.5),
                    icon_pt(c, 7.4, 18.9),
                ],
                s,
            ));
        }
        _ => {
            // Reset orientacji (Wariant D: formatka + kółko bazy (0,0) w prawym górnym rogu + strzałka powrotu)
            painter.rect_stroke(icon_rect(c, 4.5, 5.5, 14.0, 14.0), 0.0_f32, s, StrokeKind::Middle);
            let corner = icon_pt(c, 18.5, 5.5);
            painter.circle_filled(corner, 2.1_f32, bg);
            painter.circle_stroke(corner, 2.1_f32, s);
            painter.line_segment([icon_pt(c, 8.5, 15.5), icon_pt(c, 15.0, 9.0)], s);
            painter.add(Shape::line(
                vec![
                    icon_pt(c, 11.5, 9.0),
                    icon_pt(c, 15.0, 9.0),
                    icon_pt(c, 15.0, 12.5),
                ],
                s,
            ));
        }
    }
}

fn draw_arc_poly(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    a0: f32,
    a1: f32,
    stroke: Stroke,
) {
    let steps = 14usize;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = (i as f32) / (steps as f32);
            let a = a0 + (a1 - a0) * t;
            center + Vec2::new(radius * a.cos(), radius * a.sin())
        })
        .collect();
    painter.add(Shape::line(pts, stroke));
}

fn draw_floating_viewport_controls(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    bar_rect: Rect,
    vp: &mut ViewportState,
    show_grid_btn: bool,
) {
    let count = if show_grid_btn { 4usize } else { 3usize };
    let btn_h = bar_rect.height() / (count as f32);
    let btn_w = bar_rect.width();

    painter.rect_filled(bar_rect, 0.0_f32, Color32::from_rgb(20, 20, 20));

    let tips = [
        "Przybliż (+)",
        "Oddal (−)",
        "Wycentruj i dopasuj widok (F)",
        "Pokaż / ukryj siatkę (G)",
    ];

    for (idx, tip) in tips[..count].iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(bar_rect.left(), bar_rect.top() + (idx as f32) * btn_h),
            Vec2::new(btn_w, btn_h),
        );
        let resp = ui
            .interact(r, egui::Id::new(("vp_float_btn", idx)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(*tip);

        let down = resp.is_pointer_button_down_on();
        let hov = resp.hovered();
        let toggled_on = idx == 3 && vp.show_grid;

        let bg = if down {
            Color32::from_rgb(14, 58, 73)
        } else if hov {
            Color32::from_rgb(34, 40, 44)
        } else if toggled_on {
            BG_SEL
        } else {
            Color32::from_rgb(20, 20, 20)
        };
        painter.rect_filled(r, 0.0_f32, bg);

        if idx > 0 {
            painter.line_segment(
                [r.left_top(), r.right_top()],
                Stroke::new(1.0_f32, LINE_2),
            );
        }

        let icon_col = if down || hov {
            Color32::WHITE
        } else if toggled_on {
            ACC_2
        } else {
            TX
        };
        let c = if down {
            r.center() + Vec2::new(0.0_f32, 1.0_f32)
        } else {
            r.center()
        };
        let stroke = Stroke::new(1.5_f32, icon_col);

        match idx {
            0 => {
                // + (Przybliż)
                painter.line_segment([c - Vec2::new(6.0, 0.0), c + Vec2::new(6.0, 0.0)], stroke);
                painter.line_segment([c - Vec2::new(0.0, 6.0), c + Vec2::new(0.0, 6.0)], stroke);
            }
            1 => {
                // − (Oddal)
                painter.line_segment([c - Vec2::new(6.0, 0.0), c + Vec2::new(6.0, 0.0)], stroke);
            }
            2 => {
                // Ikona centrowania / dopasowania widoku (4 narożniki kadru + punkt centralny, 1.5 px)
                let d = 7.0_f32;
                let a = 3.8_f32;
                let s = stroke;
                // Lewy górny
                painter.line_segment(
                    [c + Vec2::new(-d, -d), c + Vec2::new(-d + a, -d)],
                    s,
                );
                painter.line_segment(
                    [c + Vec2::new(-d, -d), c + Vec2::new(-d, -d + a)],
                    s,
                );
                // Prawy górny
                painter.line_segment([c + Vec2::new(d, -d), c + Vec2::new(d - a, -d)], s);
                painter.line_segment([c + Vec2::new(d, -d), c + Vec2::new(d, -d + a)], s);
                // Lewy dolny
                painter.line_segment([c + Vec2::new(-d, d), c + Vec2::new(-d + a, d)], s);
                painter.line_segment([c + Vec2::new(-d, d), c + Vec2::new(-d, d - a)], s);
                // Prawy dolny
                painter.line_segment([c + Vec2::new(d, d), c + Vec2::new(d - a, d)], s);
                painter.line_segment([c + Vec2::new(d, d), c + Vec2::new(d, d - a)], s);
                // Środek kadru
                painter.circle_filled(c, 1.6_f32, icon_col);
            }
            _ => {
                // Kratka z 4 linii (2 pionowe + 2 poziome, 1.5 px) do ukrywania / pokazywania siatki
                let ext = 7.5_f32;
                let off = 2.8_f32;
                let gs = stroke;
                painter.line_segment(
                    [c + Vec2::new(-off, -ext), c + Vec2::new(-off, ext)],
                    gs,
                );
                painter.line_segment(
                    [c + Vec2::new(off, -ext), c + Vec2::new(off, ext)],
                    gs,
                );
                painter.line_segment(
                    [c + Vec2::new(-ext, -off), c + Vec2::new(ext, -off)],
                    gs,
                );
                painter.line_segment(
                    [c + Vec2::new(-ext, off), c + Vec2::new(ext, off)],
                    gs,
                );
            }
        }

        if resp.clicked() {
            match idx {
                0 => vp.zoom = (vp.zoom * 1.25).clamp(0.45, 8.0),
                1 => vp.zoom = (vp.zoom / 1.25).clamp(0.45, 8.0),
                2 => vp.reset_camera(),
                _ => vp.show_grid = !vp.show_grid,
            }
        }
    }

    painter.rect_stroke(
        bar_rect,
        0.0_f32,
        Stroke::new(1.0_f32, LINE_2),
        StrokeKind::Inside,
    );

    // Klikalny wskaźnik powiększenia % po lewej od dolnej krawędzi paska zoomu (klik = powrót do 100%)
    let pct_rect = Rect::from_min_size(
        Pos2::new(bar_rect.left() - 50.0, bar_rect.bottom() - 24.0),
        Vec2::new(46.0, 24.0),
    );
    let pct_resp = ui
        .interact(
            pct_rect,
            ui.id().with(("vp_zoom_pct_chip", show_grid_btn)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Aktualny zoom — kliknij, aby przywrócić 100%");
    let pct_hov = pct_resp.hovered();
    painter.rect_filled(
        pct_rect,
        0.0_f32,
        if pct_hov { BG_3 } else { Color32::from_rgb(20, 20, 20) },
    );
    painter.rect_stroke(
        pct_rect,
        0.0_f32,
        Stroke::new(1.0_f32, if pct_hov { ACC } else { LINE_2 }),
        StrokeKind::Inside,
    );
    painter.text(
        pct_rect.center(),
        Align2::CENTER_CENTER,
        format!("{:.0}%", vp.zoom * 100.0),
        FontId::monospace(FS_XS),
        if (vp.zoom - 1.0).abs() > 0.01 { ACC_2 } else { TX_2 },
    );
    if pct_resp.clicked() {
        vp.zoom = 1.0;
        vp.pan = Vec2::ZERO;
    }
}

fn draw_metric_grid(
    painter: &egui::Painter,
    rect: Rect,
    ox_right: f32,
    oy_top: f32,
    scale: f32,
    cfg_step_mm: f32,
) {
    let base_step = cfg_step_mm.clamp(10.0, 500.0);
    let step_mm = if base_step * scale < 14.0 {
        base_step * 5.0
    } else {
        base_step
    };
    let major_step = step_mm * 5.0;

    // x_mm rośnie w lewo od ox_right: sx = ox_right - x_mm * scale
    let x_min_mm = (ox_right - rect.right()) / scale;
    let x_max_mm = (ox_right - rect.left()) / scale;
    // y_mm rośnie w dół od oy_top: sy = oy_top + y_mm * scale
    let y_min_mm = (rect.top() - oy_top) / scale;
    let y_max_mm = (rect.bottom() - oy_top) / scale;

    let mut x = (x_min_mm / step_mm).ceil() * step_mm;
    while x <= x_max_mm {
        let sx = ox_right - x * scale;
        let is_major = (x / major_step - (x / major_step).round()).abs() < 0.01;
        let col = if is_major {
            Color32::from_rgb(30, 30, 30)
        } else {
            Color32::from_rgb(22, 22, 22)
        };
        painter.line_segment(
            [Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())],
            Stroke::new(1.0_f32, col),
        );
        x += step_mm;
    }

    let mut y = (y_min_mm / step_mm).ceil() * step_mm;
    while y <= y_max_mm {
        let sy = oy_top + y * scale;
        let is_major = (y / major_step - (y / major_step).round()).abs() < 0.01;
        let col = if is_major {
            Color32::from_rgb(30, 30, 30)
        } else {
            Color32::from_rgb(22, 22, 22)
        };
        painter.line_segment(
            [Pos2::new(rect.left(), sy), Pos2::new(rect.right(), sy)],
            Stroke::new(1.0_f32, col),
        );
        y += step_mm;
    }
}

fn draw_diagonal_hatch(painter: &egui::Painter, rect: Rect, step: f32, col: Color32) {
    let stroke = Stroke::new(1.0_f32, col);
    let mut d = -rect.height();
    while d < rect.width() {
        let x1 = (rect.left() + d).max(rect.left());
        let y1 = rect.top() + (x1 - (rect.left() + d));
        let y2 = rect.bottom().min(rect.top() + (rect.right() - (rect.left() + d)));
        let x2 = rect.left() + d + (y2 - rect.top());
        if x1 <= rect.right() && y1 <= rect.bottom() && x2 >= rect.left() && y2 >= rect.top() {
            painter.line_segment([Pos2::new(x1, y1), Pos2::new(x2, y2)], stroke);
        }
        d += step;
    }
}

/// Rysuje zamkniętą linię przerywaną z ciągłym przenoszeniem fazy łuku wzdłuż wszystkich wierzchołków
/// (dzięki czemu gęsto teselowane półkola np. na główkach kości Lamello P14 mają identyczny duchowy wzór kreskowania jak proste odcinki).
fn draw_dashed_closed_poly(
    painter: &egui::Painter,
    pts: &[Pos2],
    dash_len: f32,
    gap_len: f32,
    stroke: Stroke,
) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let dash = dash_len.max(1.0);
    let gap = gap_len.max(1.0);
    let period = dash + gap;

    let mut phase = 0.0_f32;
    let mut cur_dash: Vec<Pos2> = Vec::with_capacity(8);

    for i in 0..n {
        let mut a = pts[i];
        let b = pts[(i + 1) % n];
        let mut seg_rem = (b - a).length();
        if seg_rem < 1e-3 {
            continue;
        }
        let dir = (b - a) / seg_rem;

        while seg_rem > 1e-3 {
            if phase < dash {
                let take = (dash - phase).min(seg_rem);
                if cur_dash.is_empty() {
                    cur_dash.push(a);
                }
                let next_p = a + dir * take;
                cur_dash.push(next_p);
                a = next_p;
                seg_rem -= take;
                phase += take;
                if phase >= dash - 1e-4 {
                    if cur_dash.len() >= 2 {
                        painter.add(Shape::line(std::mem::take(&mut cur_dash), stroke));
                    } else {
                        cur_dash.clear();
                    }
                }
            } else {
                let take = (period - phase).min(seg_rem);
                a += dir * take;
                seg_rem -= take;
                phase += take;
                if phase >= period - 1e-4 {
                    phase = 0.0_f32;
                }
            }
        }
    }

    if cur_dash.len() >= 2 {
        painter.add(Shape::line(cur_dash, stroke));
    }
}

/// Rysuje półprzezroczysty „duch” operacji znajdującej się po drugiej stronie formatki
/// (np. dolne gniazda Lamello w widoku strony głównej albo operacje 1. programu w podglądzie `_STR2`).
fn draw_ghost_operation(
    painter: &egui::Painter,
    op: &Operation,
    panel: &PanelProgram,
    scale: f32,
    sx: &dyn Fn(f64) -> f32,
    sy: &dyn Fn(f64) -> f32,
) {
    match op {
        Operation::LamelloP14 {
            face,
            direction,
            x,
            y,
            max_depth,
            ..
        } => {
            let mut p14 = P14::default();
            if (1..=4).contains(face) {
                p14.edge_depth = *max_depth;
                let (edge, s0) = match face {
                    1 => (Edge::F3, *x),
                    2 => (Edge::F1, *x),
                    3 => (Edge::F2, *y),
                    _ => (Edge::F4, *y),
                };
                let raw_pts = lamello_p14::edge_slot(&p14, edge, panel.length, panel.width, s0, 20);
                let screen_pts: Vec<Pos2> =
                    raw_pts.iter().map(|q| Pos2::new(sx(q[0]), sy(q[1]))).collect();
                let fill_col = Color32::from_rgba_unmultiplied(118, 114, 198, 7);
                let stroke_col = Color32::from_rgba_unmultiplied(124, 120, 206, 44);
                painter.add(Shape::convex_polygon(
                    screen_pts.clone(),
                    fill_col,
                    Stroke::NONE,
                ));
                draw_dashed_closed_poly(
                    painter,
                    &screen_pts,
                    4.5,
                    4.5,
                    Stroke::new(0.95_f32, stroke_col),
                );
            } else {
                let axis_along_u = *direction == 'X';
                let fill_col = Color32::from_rgba_unmultiplied(122, 118, 206, 7);
                let stroke_col = Color32::from_rgba_unmultiplied(126, 122, 210, 46);
                for part in face_socket_convex_parts(&p14, *x, *y, axis_along_u) {
                    let pts: Vec<Pos2> =
                        part.iter().map(|q| Pos2::new(sx(q[0]), sy(q[1]))).collect();
                    painter.add(Shape::convex_polygon(pts, fill_col, Stroke::NONE));
                }
                let outline_pts: Vec<Pos2> = lamello_p14::face_socket(&p14, *x, *y, axis_along_u)
                    .iter()
                    .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                    .collect();
                draw_dashed_closed_poly(
                    painter,
                    &outline_pts,
                    4.5,
                    4.5,
                    Stroke::new(0.95_f32, stroke_col),
                );
            }
        }
        Operation::VerticalDrill {
            x, y, diameter, ..
        } => {
            let c = Pos2::new(sx(*x), sy(*y));
            let r = (((*diameter as f32) * 0.5) * scale).max(1.8_f32);
            let col = Color32::from_rgba_unmultiplied(
                COL_VDRILL.r(),
                COL_VDRILL.g(),
                COL_VDRILL.b(),
                70,
            );
            painter.circle_stroke(c, r, Stroke::new(1.0_f32, col));
        }
        Operation::HorizontalDrill {
            face,
            x,
            y,
            diameter,
            depth,
            ..
        } => {
            let p1 = Pos2::new(sx(*x), sy(*y));
            let p2 = match face {
                4 => Pos2::new(sx(*x + depth), sy(*y)),
                3 => Pos2::new(sx(*x - depth), sy(*y)),
                2 => Pos2::new(sx(*x), sy(*y + depth)),
                1 => Pos2::new(sx(*x), sy(*y - depth)),
                _ => p1,
            };
            let half_w = ((*diameter as f32) * 0.5 * scale).max(1.4_f32);
            let r = if (p1.y - p2.y).abs() < 0.5 {
                Rect::from_min_max(
                    Pos2::new(p1.x.min(p2.x), p1.y - half_w),
                    Pos2::new(p1.x.max(p2.x), p1.y + half_w),
                )
            } else {
                Rect::from_min_max(
                    Pos2::new(p1.x - half_w, p1.y.min(p2.y)),
                    Pos2::new(p1.x + half_w, p1.y.max(p2.y)),
                )
            };
            let stroke_col = Color32::from_rgba_unmultiplied(
                COL_SDRILL.r(),
                COL_SDRILL.g(),
                COL_SDRILL.b(),
                75,
            );
            let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
            draw_dashed_closed_poly(painter, &pts, 4.0, 3.0, Stroke::new(1.0_f32, stroke_col));
        }
        Operation::LamelloCabineo {
            body_contour,
            ..
        } => {
            let pts: Vec<Pos2> = tessellate_loop(body_contour, 10.0)
                .iter()
                .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                .collect();
            let col = Color32::from_rgba_unmultiplied(
                COL_CABINEO.r(),
                COL_CABINEO.g(),
                COL_CABINEO.b(),
                58,
            );
            draw_dashed_closed_poly(painter, &pts, 4.0, 3.5, Stroke::new(1.0_f32, col));
        }
        Operation::Groove {
            x,
            y,
            end_x,
            end_y,
            width,
            ..
        } => {
            let p1 = Pos2::new(sx(*x), sy(*y));
            let p2 = Pos2::new(sx(*end_x), sy(*end_y));
            let gw = ((*width as f32) * scale).max(3.0);
            let col = Color32::from_rgba_unmultiplied(
                COL_GROOVE.r(),
                COL_GROOVE.g(),
                COL_GROOVE.b(),
                45,
            );
            painter.line_segment([p1, p2], Stroke::new(gw, col));
        }
        Operation::MillPocket {
            circle, contour, ..
        } => {
            let col = Color32::from_rgba_unmultiplied(
                COL_MILL.r(),
                COL_MILL.g(),
                COL_MILL.b(),
                58,
            );
            if let Some((cx, cy, dia)) = *circle {
                let c = Pos2::new(sx(cx), sy(cy));
                let r = (((dia as f32) * 0.5) * scale).max(2.0_f32);
                draw_dashed_circle(painter, c, r, Stroke::new(1.0_f32, col));
            } else {
                let pts: Vec<Pos2> = tessellate_loop(contour, 10.0)
                    .iter()
                    .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                    .collect();
                draw_dashed_closed_poly(painter, &pts, 4.0, 3.5, Stroke::new(1.0_f32, col));
            }
        }
        Operation::ContourCut { chain, .. } => {
            let pts: Vec<Pos2> = tessellate_open_chain(chain, 10.0)
                .iter()
                .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
                .collect();
            if pts.len() >= 2 {
                let col = Color32::from_rgba_unmultiplied(
                    COL_MILL.r(),
                    COL_MILL.g(),
                    COL_MILL.b(),
                    58,
                );
                painter.add(Shape::line(pts, Stroke::new(1.0_f32, col)));
            }
        }
    }
}

fn draw_selected_mill_passes_overlay(
    painter: &egui::Painter,
    passes: &[tekton_core::mill_planner::MillPass],
    sx: &dyn Fn(f64) -> f32,
    sy: &dyn Fn(f64) -> f32,
) {
    for pass in passes {
        let pts: Vec<Pos2> = pass
            .centerline_pts
            .iter()
            .map(|q| Pos2::new(sx(q[0]), sy(q[1])))
            .collect();
        if pts.len() < 2 {
            continue;
        }
        let col = if pass.pocket {
            Color32::from_rgb(236, 204, 84)
        } else if pass.face == 6 {
            Color32::from_rgb(206, 132, 252)
        } else {
            Color32::from_rgb(38, 206, 248)
        };
        painter.add(Shape::line(pts.clone(), Stroke::new(1.65_f32, col)));

        // Rysuj grot kierunku w połowie długości przejścia
        let mut total = 0.0_f32;
        for i in 0..(pts.len() - 1) {
            total += (pts[i + 1] - pts[i]).length();
        }
        if total >= 12.0 {
            let half = total * 0.5;
            let mut acc = 0.0_f32;
            for i in 0..(pts.len() - 1) {
                let seg = pts[i + 1] - pts[i];
                let sl = seg.length();
                if acc + sl >= half && sl > 1e-3 {
                    let t = (half - acc) / sl;
                    let p = pts[i] + seg * t;
                    let u = seg / sl;
                    let n = Vec2::new(-u.y, u.x);
                    painter.add(Shape::convex_polygon(
                        vec![p + u * 4.8, p - u * 4.0 + n * 3.5, p - u * 4.0 - n * 3.5],
                        col,
                        Stroke::NONE,
                    ));
                    break;
                }
                acc += sl;
            }
        }
    }
}

fn is_near_open_poly(p: Pos2, pts: &[Pos2], tol: f32) -> bool {
    if pts.len() < 2 {
        return false;
    }
    let tol2 = tol * tol;
    for i in 0..(pts.len() - 1) {
        let a = pts[i];
        let b = pts[i + 1];
        let ab = b - a;
        let l2 = ab.length_sq();
        let d2 = if l2 < 1e-6 {
            (p - a).length_sq()
        } else {
            let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
            (p - (a + ab * t)).length_sq()
        };
        if d2 <= tol2 {
            return true;
        }
    }
    false
}

fn draw_dashed_circle(painter: &egui::Painter, center: Pos2, radius: f32, stroke: Stroke) {
    let steps = ((radius * 0.9).ceil() as usize).clamp(16, 64);
    let mut pts = Vec::with_capacity(steps);
    for i in 0..steps {
        let a = (i as f32 / steps as f32) * std::f32::consts::TAU;
        pts.push(Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin()));
    }
    draw_dashed_closed_poly(painter, &pts, 4.5, 3.5, stroke);
}

/// Trianguluje dowolny wielokąt prosty (w tym wklęsły) metodą ear-clipping.
fn triangulate_concave_poly(raw_pts: &[Pos2]) -> (Vec<Pos2>, Vec<[u32; 3]>) {
    let mut pts: Vec<Pos2> = Vec::with_capacity(raw_pts.len());
    for &p in raw_pts {
        if pts.last().is_none_or(|last| (*last - p).length_sq() > 0.09) {
            pts.push(p);
        }
    }
    if pts.len() >= 2 && (pts[0] - *pts.last().unwrap()).length_sq() <= 0.09 {
        pts.pop();
    }
    if pts.len() < 3 {
        return (Vec::new(), Vec::new());
    }

    let mut area2 = 0.0_f32;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        area2 += a.x * b.y - b.x * a.y;
    }
    if area2.abs() < 1e-2 {
        return (Vec::new(), Vec::new());
    }
    let orient = if area2 > 0.0 { 1.0_f32 } else { -1.0_f32 };

    let mut idx_list: Vec<u32> = (0..pts.len() as u32).collect();
    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(pts.len().saturating_sub(2));
    let mut guard = 0usize;
    let max_guard = pts.len() * pts.len() + 16;

    while idx_list.len() > 3 && guard < max_guard {
        guard += 1;
        let m = idx_list.len();
        let mut ear_found = false;

        for i in 0..m {
            let ia = idx_list[(i + m - 1) % m];
            let ib = idx_list[i];
            let ic = idx_list[(i + 1) % m];
            let a = pts[ia as usize];
            let b = pts[ib as usize];
            let c = pts[ic as usize];

            let cross = ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)) * orient;
            if cross <= 1e-4 {
                continue;
            }

            let mut any_inside = false;
            for &ip in &idx_list {
                if ip == ia || ip == ib || ip == ic {
                    continue;
                }
                if point_in_tri_screen(pts[ip as usize], a, b, c, orient) {
                    any_inside = true;
                    break;
                }
            }
            if !any_inside {
                tris.push([ia, ib, ic]);
                idx_list.remove(i);
                ear_found = true;
                break;
            }
        }

        if !ear_found {
            tris.push([idx_list[0], idx_list[1], idx_list[2]]);
            idx_list.remove(1);
        }
    }

    if idx_list.len() == 3 {
        tris.push([idx_list[0], idx_list[1], idx_list[2]]);
    }
    (pts, tris)
}

/// Wypełnia dowolny wielokąt prosty (w tym wklęsły: wycięcia narożne R20, komory Cabineo, fasolki) metodą ear-clipping.
pub(crate) fn draw_filled_concave_poly(painter: &egui::Painter, raw_pts: &[Pos2], fill: Color32) {
    let (pts, tris) = triangulate_concave_poly(raw_pts);
    if tris.is_empty() {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for &p in &pts {
        mesh.colored_vertex(p, fill);
    }
    for [a, b, c] in tris {
        mesh.add_triangle(a, b, c);
    }
    painter.add(Shape::mesh(mesh));
}

fn point_in_poly_screen(p: Pos2, poly: &[Pos2]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let a = poly[i];
        let b = poly[j];
        let crosses_y = (a.y > p.y) != (b.y > p.y);
        if crosses_y {
            let x_int = a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
            if p.x < x_int {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

fn polygon_visual_center(raw_pts: &[Pos2]) -> Option<Pos2> {
    let (pts, tris) = triangulate_concave_poly(raw_pts);
    if tris.is_empty() {
        return None;
    }
    let mut sum_a = 0.0_f32;
    let mut cx = 0.0_f32;
    let mut cy = 0.0_f32;
    let mut best_tri_area = 0.0_f32;
    let mut best_tri_center = pts[0];
    for [ia, ib, ic] in tris {
        let a = pts[ia as usize];
        let b = pts[ib as usize];
        let c = pts[ic as usize];
        let tri_a = ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() * 0.5;
        let tc = Pos2::new((a.x + b.x + c.x) / 3.0, (a.y + b.y + c.y) / 3.0);
        if tri_a > best_tri_area {
            best_tri_area = tri_a;
            best_tri_center = tc;
        }
        sum_a += tri_a;
        cx += tc.x * tri_a;
        cy += tc.y * tri_a;
    }
    if sum_a > 1e-2 {
        let centroid = Pos2::new(cx / sum_a, cy / sum_a);
        if point_in_poly_screen(centroid, &pts) {
            return Some(centroid);
        }
    }
    Some(best_tri_center)
}

fn point_in_tri_screen(p: Pos2, a: Pos2, b: Pos2, c: Pos2, orient: f32) -> bool {
    let c1 = ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)) * orient;
    let c2 = ((c.x - b.x) * (p.y - b.y) - (c.y - b.y) * (p.x - b.x)) * orient;
    let c3 = ((a.x - c.x) * (p.y - c.y) - (a.y - c.y) * (p.x - c.x)) * orient;
    c1 >= -1e-3 && c2 >= -1e-3 && c3 >= -1e-3
}

fn draw_dimensions(painter: &egui::Painter, panel: &PanelProgram, board_rect: Rect, y_dim_extra_left: f32) {
    let dim_stroke = Stroke::new(1.0_f32, Color32::from_rgb(58, 64, 70));
    let ox = board_rect.left();
    let oy_top = board_rect.top();
    let oy_bot = board_rect.bottom();
    let bw = board_rect.width();
    let bh = board_rect.height();

    let dy = oy_bot + 40.0;
    painter.line_segment([Pos2::new(ox, dy), Pos2::new(ox + bw, dy)], dim_stroke);
    painter.line_segment([Pos2::new(ox, dy - 4.0), Pos2::new(ox, dy + 4.0)], dim_stroke);
    painter.line_segment(
        [Pos2::new(ox + bw, dy - 4.0), Pos2::new(ox + bw, dy + 4.0)],
        dim_stroke,
    );
    painter.text(
        Pos2::new(ox + bw * 0.5, dy + 12.0),
        Align2::CENTER_CENTER,
        format!("X = {} mm", format_num(panel.length)),
        FontId::monospace(10.5_f32),
        TX_2,
    );

    let dx = ox - 42.0 - y_dim_extra_left;
    painter.line_segment([Pos2::new(dx, oy_top), Pos2::new(dx, oy_bot)], dim_stroke);
    painter.line_segment([Pos2::new(dx - 4.0, oy_top), Pos2::new(dx + 4.0, oy_top)], dim_stroke);
    painter.line_segment([Pos2::new(dx - 4.0, oy_bot), Pos2::new(dx + 4.0, oy_bot)], dim_stroke);
    painter.text(
        Pos2::new(dx - 6.0, oy_top + bh * 0.5),
        Align2::RIGHT_CENTER,
        format!("Y = {}", format_num(panel.width)),
        FontId::monospace(10.5_f32),
        TX_2,
    );
}

fn draw_axis_badge(painter: &egui::Painter, center: Pos2, label: &str, font_px: f32, col: Color32) {
    let galley = painter.layout_no_wrap(label.to_string(), FontId::monospace(font_px), col);
    let pad = Vec2::new(3.0, 1.5);
    let bg_rect = Rect::from_center_size(center, galley.size() + pad * 2.0);
    painter.rect_filled(
        bg_rect,
        2.0_f32,
        Color32::from_rgba_unmultiplied(8, 10, 12, 215),
    );
    painter.galley(bg_rect.min + pad, galley, col);
}

fn draw_origin_gizmo(painter: &egui::Painter, origin: Pos2, board_rect: Rect) {
    // Punkt (0,0) w prawym górnym narożniku: strzałki +X (w lewo) i +Y (w dół) odsunięte NA ZEWNĄTRZ krawędzi formatki
    // oraz skalowane proporcjonalnie przy oddalaniu widoku.
    let min_px = board_rect.width().min(board_rect.height());
    let k = (min_px / 135.0_f32).clamp(0.42_f32, 1.0_f32);

    let off = (10.5_f32 * k).max(5.5_f32);
    let al = 34.0_f32 * k;
    let ah = (5.2_f32 * k).max(3.0_f32);
    let sw = (1.65_f32 * k).max(1.1_f32);
    let font_px = (11.0_f32 * k.max(0.76_f32)).max(8.5_f32);

    let x_col = Color32::from_rgb(255, 98, 98);
    let y_col = Color32::from_rgb(92, 232, 122);
    let o_col = Color32::from_rgb(56, 206, 248);

    // Strzałka X powyżej górnej krawędzi formatki
    let x_start = origin + Vec2::new(0.0, -off);
    let x_tip = x_start - Vec2::new(al, 0.0);
    painter.line_segment([x_start, x_tip], Stroke::new(sw, x_col));
    painter.add(Shape::convex_polygon(
        vec![
            x_tip,
            x_tip + Vec2::new(ah, -ah * 0.58),
            x_tip + Vec2::new(ah, ah * 0.58),
        ],
        x_col,
        Stroke::NONE,
    ));
    draw_axis_badge(
        painter,
        x_tip + Vec2::new(-8.0 * k.max(0.75), 0.0),
        "X",
        font_px,
        x_col,
    );

    // Strzałka Y na prawo od prawej krawędzi formatki
    let y_start = origin + Vec2::new(off, 0.0);
    let y_tip = y_start + Vec2::new(0.0, al);
    painter.line_segment([y_start, y_tip], Stroke::new(sw, y_col));
    painter.add(Shape::convex_polygon(
        vec![
            y_tip,
            y_tip + Vec2::new(-ah * 0.58, -ah),
            y_tip + Vec2::new(ah * 0.58, -ah),
        ],
        y_col,
        Stroke::NONE,
    ));
    draw_axis_badge(
        painter,
        y_tip + Vec2::new(0.0, 9.0 * k.max(0.75)),
        "Y",
        font_px,
        y_col,
    );

    // Precyzyjny punkt zerowy (0,0) w samym narożniku + czytelna etykieta po przekątnej na zewnątrz
    let r0 = (3.4_f32 * k).max(1.9_f32);
    painter.circle(origin, r0, BG_CANVAS, Stroke::new((1.4_f32 * k).max(1.0_f32), o_col));
    painter.circle_filled(origin, (1.3_f32 * k).max(0.8_f32), o_col);
    draw_axis_badge(
        painter,
        origin + Vec2::new(18.0 * k.max(0.75), -11.0 * k.max(0.75)),
        "(0,0)",
        (10.2_f32 * k.max(0.78_f32)).max(8.2_f32),
        o_col,
    );
}

fn draw_tooltip(painter: &egui::Painter, pos: Pos2, text: &str) {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::monospace(10.5_f32), TX);
    let rect = Rect::from_min_size(pos, galley.size() + Vec2::new(14.0, 8.0));
    painter.rect_filled(rect, 0.0_f32, Color32::from_rgb(26, 31, 34));
    painter.rect_stroke(
        rect,
        0.0_f32,
        Stroke::new(1.0_f32, Color32::from_rgb(47, 58, 64)),
        StrokeKind::Outside,
    );
    painter.galley(pos + Vec2::new(7.0, 4.0), galley, TX);
}

fn screen_bounds(pts: &[Pos2]) -> Rect {
    let mut r = Rect::NOTHING;
    for &p in pts {
        r.extend_with(p);
    }
    r
}

fn is_edge_lamello_key_hole(panel: &PanelProgram, x: f64, y: f64, diameter: f64) -> bool {
    panel.operations.iter().any(|op| {
        if let Operation::LamelloP14 {
            face,
            x: lx,
            y: ly,
            ..
        } = *op
        {
            (1..=4).contains(&face)
                && tekton_core::detector::is_hole_in_edge_lamello_zone(
                    face,
                    lx,
                    ly,
                    x,
                    y,
                    diameter,
                    panel.length,
                    panel.width,
                )
        } else {
            false
        }
    })
}

/// Rozkłada kształt „kości” gniazda powierzchniowego Lamello P14 na 3 wypukłe wielokąty
/// (środkowy wąski pas + lewy i prawy zaokrąglony koniec) dla bezbłędnego wypełnienia w egui.
fn face_socket_convex_parts(p: &P14, u0: f64, v0: f64, axis_along_u: bool) -> [Vec<Pt>; 3] {
    let l = lamello_p14::chord(p.cutter_d / 2.0, p.face_depth);
    let (h, nw, e2) = (l / 2.0, p.sock_w / 2.0, p.end_w / 2.0);
    let el = p.end_len;
    let r = p.end_r.min(el).min(e2).max(0.0);

    let map_pt = |q: Pt| -> Pt {
        if axis_along_u {
            [u0 + q[0], v0 + q[1]]
        } else {
            [u0 + q[1], v0 + q[0]]
        }
    };

    let arc = |dst: &mut Vec<Pt>, cx: f64, cy: f64, a0: f64, a1: f64| {
        if r <= 0.0 {
            return;
        }
        for i in 0..=5 {
            let a = a0 + (a1 - a0) * i as f64 / 5.0;
            dst.push(map_pt([cx + r * a.cos(), cy + r * a.sin()]));
        }
    };

    // 1. Środkowy prostokąt (wąska szyjka 7 mm)
    let center = vec![
        map_pt([-h + el, -nw]),
        map_pt([h - el, -nw]),
        map_pt([h - el, nw]),
        map_pt([-h + el, nw]),
    ];

    // 2. Prawy koniec (10 mm z pełnym półkolem)
    let mut right = Vec::with_capacity(16);
    right.push(map_pt([h - el, -e2]));
    if r > 0.0 {
        right.push(map_pt([h - r, -e2]));
        arc(&mut right, h - r, -e2 + r, -PI / 2.0, 0.0);
        arc(&mut right, h - r, e2 - r, 0.0, PI / 2.0);
        right.push(map_pt([h - el, e2]));
    } else {
        right.push(map_pt([h, -e2]));
        right.push(map_pt([h, e2]));
        right.push(map_pt([h - el, e2]));
    }

    // 3. Lewy koniec (10 mm z pełnym półkolem)
    let mut left = Vec::with_capacity(16);
    left.push(map_pt([-h + el, e2]));
    if r > 0.0 {
        left.push(map_pt([-h + r, e2]));
        arc(&mut left, -h + r, e2 - r, PI / 2.0, PI);
        arc(&mut left, -h + r, -e2 + r, PI, 1.5 * PI);
        left.push(map_pt([-h + el, -e2]));
    } else {
        left.push(map_pt([-h, e2]));
        left.push(map_pt([-h, -e2]));
        left.push(map_pt([-h + el, -e2]));
    }

    [center, right, left]
}

fn dxf_display_dims(width_x: f64, height_y: f64, xfs: &[PanelTransform]) -> (f64, f64) {
    let mut bw = width_x;
    let mut bh = height_y;
    for &xf in xfs {
        if matches!(xf, PanelTransform::Rotate90Plus | PanelTransform::Rotate90Minus) {
            std::mem::swap(&mut bw, &mut bh);
        }
    }
    (bw, bh)
}

fn map_dxf_pt_to_display(
    dx: f64,
    dy: f64,
    width_x: f64,
    height_y: f64,
    xfs: &[PanelTransform],
) -> (f64, f64) {
    let mut u = dx;
    let mut v = dy;
    let mut bw = width_x;
    let mut bh = height_y;
    for &xf in xfs {
        match xf {
            PanelTransform::Rotate90Plus => {
                let (nu, nv) = (v, bw - u);
                u = nu;
                v = nv;
                std::mem::swap(&mut bw, &mut bh);
            }
            PanelTransform::Rotate90Minus => {
                let (nu, nv) = (bh - v, u);
                u = nu;
                v = nv;
                std::mem::swap(&mut bw, &mut bh);
            }
            PanelTransform::MirrorTopBottom | PanelTransform::FlipUpsideDown => {
                v = bh - v;
            }
            PanelTransform::MirrorLeftRight => {
                u = bw - u;
            }
        }
    }
    (u, v)
}

fn unmap_display_pt_to_dxf(
    u_disp: f64,
    v_disp: f64,
    disp_w: f64,
    disp_h: f64,
    xfs: &[PanelTransform],
) -> (f64, f64) {
    let mut u = u_disp;
    let mut v = v_disp;
    let mut bw = disp_w;
    let mut bh = disp_h;
    for &xf in xfs.iter().rev() {
        match xf {
            PanelTransform::Rotate90Plus => {
                // Odwrotność (u', v') = (v, old_bw - u), gdzie bw = old_bh, bh = old_bw
                let (old_u, old_v) = (bh - v, u);
                u = old_u;
                v = old_v;
                std::mem::swap(&mut bw, &mut bh);
            }
            PanelTransform::Rotate90Minus => {
                let (old_u, old_v) = (v, bw - u);
                u = old_u;
                v = old_v;
                std::mem::swap(&mut bw, &mut bh);
            }
            PanelTransform::MirrorTopBottom | PanelTransform::FlipUpsideDown => {
                v = bh - v;
            }
            PanelTransform::MirrorLeftRight => {
                u = bw - u;
            }
        }
    }
    (u, v)
}

/// Bezpośredni, interaktywny podgląd wygenerowanego rysunku 2D DXF (standard AutoCAD R12 `AC1009`):
/// - czarne tło bez siatki i bez wypełnień obrysów,
/// - dokładne kolory warstw AutoCAD Color Index (`ACI`),
/// - układ współrzędnych `(0,0)`, `X`, `Y` przyklejony na stałe do krawędzi formatki (obraca/odbija się wraz z formatką).
/// Zwraca kolor RGB warstwy w podglądzie 2D DXF:
/// - otwory przelotowe (`WIERCENIE`) na zielono jak w widoku SCX,
/// - otwory poziome (`WIERCENIE_BOK`) na żółto,
/// - pozostałe warstwy wg standardowego ACI.
pub fn dxf_preview_layer_rgb(
    layer_name: &str,
    aci: i32,
    lyr_wiercenie: &str,
    lyr_wiercenie_bok: &str,
) -> [u8; 3] {
    let trimmed = layer_name.trim();
    if trimmed.eq_ignore_ascii_case(lyr_wiercenie.trim())
        || trimmed.eq_ignore_ascii_case("WIERCENIE")
    {
        return [62, 207, 142];
    }
    if trimmed.eq_ignore_ascii_case(lyr_wiercenie_bok.trim())
        || trimmed.eq_ignore_ascii_case("WIERCENIE_BOK")
    {
        return [245, 218, 66];
    }
    aci_to_rgb(aci)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_dxf_viewport(
    ui: &mut egui::Ui,
    file_stem: &str,
    scene: &DxfScene,
    display_transforms: &[PanelTransform],
    vp: &mut ViewportState,
    external_hover_layer: Option<&str>,
    lyr_wiercenie: &str,
    lyr_wiercenie_bok: &str,
    has_user_transforms: bool,
    has_lamello_p14: bool,
    manual_skip: bool,
) -> ViewportAction {
    let available = ui.available_rect_before_wrap();
    let (response, painter) = ui.allocate_painter(available.size(), Sense::click_and_drag());
    let rect = response.rect;

    // Tło #0c0c0c (BG_CANVAS) w trybie DXF — bez siatki i bez wypełnień obrysów
    painter.rect_filled(rect, 0.0_f32, BG_CANVAS);

    let pad_l = 82.0_f32;
    let pad_r = 82.0_f32;
    let pad_t = 68.0_f32;
    let pad_b = 80.0_f32;

    let (disp_w_mm, disp_h_mm) =
        dxf_display_dims(scene.width_x.max(1.0), scene.height_y.max(1.0), display_transforms);
    let wx = disp_w_mm as f32;
    let wy = disp_h_mm as f32;

    let usable_w = (rect.width() - pad_l - pad_r).max(80.0);
    let usable_h = (rect.height() - pad_t - pad_b).max(80.0);
    let zoom_pivot = Pos2::new(
        rect.left() + pad_l + usable_w * 0.5,
        rect.top() + pad_t + usable_h * 0.5,
    );

    if response.double_clicked_by(PointerButton::Middle) {
        vp.reset_camera();
    }

    if response.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.1 {
            let old_zoom = vp.zoom;
            let factor = if scroll > 0.0 { 1.14_f32 } else { 1.0 / 1.14_f32 };
            let new_zoom = (old_zoom * factor).clamp(0.45, 10.0);
            let ratio = new_zoom / old_zoom;
            let anchor = response.hover_pos().unwrap_or(zoom_pivot);
            vp.pan = (anchor - zoom_pivot) * (1.0 - ratio) + vp.pan * ratio;
            vp.zoom = new_zoom;
        }
    }

    let is_panning = response.dragged_by(PointerButton::Middle)
        || response.dragged_by(PointerButton::Primary)
        || (ui.input(|i| i.key_down(Key::Space)) && response.dragged());
    if is_panning {
        vp.pan += response.drag_delta();
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    let base_scale = (usable_w / wx).min(usable_h / wy).max(0.02);
    let scale = base_scale * vp.zoom;

    let cw_px = wx * scale;
    let ch_px = wy * scale;
    let ox_left = rect.left() + pad_l + (usable_w - cw_px) * 0.5 + vp.pan.x;
    let ox_right = ox_left + cw_px;
    let oy_top = rect.top() + pad_t + (usable_h - ch_px) * 0.5 + vp.pan.y;
    let oy_bottom = oy_top + ch_px;

    let to_screen = |dxf_x: f64, dxf_y: f64| -> Pos2 {
        let (u, v) = map_dxf_pt_to_display(
            dxf_x,
            dxf_y,
            scene.width_x,
            scene.height_y,
            display_transforms,
        );
        Pos2::new(ox_left + (u as f32) * scale, oy_bottom - (v as f32) * scale)
    };

    let pointer_pos = response.hover_pos();
    if let Some(pointer) = pointer_pos {
        let u_mm = ((pointer.x - ox_left) / scale) as f64;
        let v_mm = ((oy_bottom - pointer.y) / scale) as f64;
        let (mx, my) =
            unmap_display_pt_to_dxf(u_mm, v_mm, disp_w_mm, disp_h_mm, display_transforms);
        vp.cursor_mm = Some((mx, my));
    } else {
        vp.cursor_mm = None;
    }

    let sheet_rect = Rect::from_min_max(Pos2::new(ox_left, oy_top), Pos2::new(ox_right, oy_bottom));

    // 1. Linie wymiarowe aktualnego rzutu na ekranie (z oznaczeniem, która oś DXF leży na którym boku)
    let (_, _, x_is_horiz) = dxf_axes_screen_vectors(scene, display_transforms);
    draw_dxf_dimensions(
        &painter,
        disp_w_mm,
        disp_h_mm,
        x_is_horiz,
        sheet_rect,
    );

    // 2. Renderowanie warstw i encji z DxfScene (bez wypełnień obrysów, z delikatną poświatą na hover)
    let layer_aci_of = |layer_name: &str| -> i32 {
        scene
            .layers
            .iter()
            .find(|l| l.name.eq_ignore_ascii_case(layer_name))
            .map(|l| l.color_aci)
            .unwrap_or(7)
    };

    vp.hovered_dxf_entity = None;

    for (e_idx, ent) in scene.entities.iter().enumerate() {
        let lyr_name = ent.layer();
        if !vp.is_dxf_layer_visible(lyr_name) {
            continue;
        }
        let aci = ent.color_aci().unwrap_or_else(|| layer_aci_of(lyr_name));
        let [r, g, b] = dxf_preview_layer_rgb(lyr_name, aci, lyr_wiercenie, lyr_wiercenie_bok);

        let is_layer_ext_hov =
            external_hover_layer.is_some_and(|hl| hl.eq_ignore_ascii_case(lyr_name));
        let is_ent_sel = vp.selected_dxf_entity == Some(e_idx);
        let dashed = ent.is_dashed();

        let stroke_col = if dashed && !is_layer_ext_hov && !is_ent_sel {
            Color32::from_rgba_unmultiplied(r, g, b, 138)
        } else {
            Color32::from_rgb(r, g, b)
        };

        let stroke_w = if is_ent_sel {
            1.95_f32
        } else if is_layer_ext_hov {
            1.65_f32
        } else if dashed {
            1.05_f32
        } else {
            1.25_f32
        };

        match ent {
            DxfEntity::Circle { cx, cy, radius, .. } => {
                let c = to_screen(*cx, *cy);
                let rad_px = ((*radius as f32) * scale).max(1.2_f32);

                if is_layer_ext_hov || is_ent_sel {
                    painter.circle_stroke(
                        c,
                        rad_px,
                        Stroke::new(
                            stroke_w + 1.5_f32,
                            Color32::from_rgba_unmultiplied(r, g, b, 24),
                        ),
                    );
                }
                if dashed {
                    draw_dashed_circle(&painter, c, rad_px, Stroke::new(stroke_w, stroke_col));
                } else {
                    painter.circle_stroke(c, rad_px, Stroke::new(stroke_w, stroke_col));
                }

                if let Some(ptr) = pointer_pos {
                    let dist = (ptr - c).length();
                    if (dist - rad_px).abs() <= 5.5 || (rad_px <= 6.0 && dist <= rad_px + 4.0) {
                        vp.hovered_dxf_entity = Some(e_idx);
                    }
                }
            }
            DxfEntity::ClosedPolyline { vertices, .. } => {
                let poly_mm = tessellate_dxf_polyline(vertices, 8.0);
                let pts: Vec<Pos2> = poly_mm
                    .iter()
                    .map(|q| to_screen(q[0], q[1]))
                    .collect();
                if pts.len() < 2 {
                    continue;
                }

                if is_layer_ext_hov || is_ent_sel {
                    painter.add(Shape::closed_line(
                        pts.clone(),
                        Stroke::new(
                            stroke_w + 1.5_f32,
                            Color32::from_rgba_unmultiplied(r, g, b, 24),
                        ),
                    ));
                }

                if dashed {
                    draw_dashed_closed_poly(
                        &painter,
                        &pts,
                        5.0,
                        3.8,
                        Stroke::new(stroke_w, stroke_col),
                    );
                } else {
                    painter.add(Shape::closed_line(
                        pts.clone(),
                        Stroke::new(stroke_w, stroke_col),
                    ));
                }

                if let Some(ptr) = pointer_pos {
                    if is_near_closed_poly(ptr, &pts, 5.5) {
                        vp.hovered_dxf_entity = Some(e_idx);
                    }
                }
            }
            DxfEntity::OpenPolyline { vertices, .. } => {
                let poly_mm = tessellate_dxf_open_polyline(vertices, 8.0);
                let pts: Vec<Pos2> = poly_mm
                    .iter()
                    .map(|q| to_screen(q[0], q[1]))
                    .collect();
                if pts.len() < 2 {
                    continue;
                }

                if is_layer_ext_hov || is_ent_sel {
                    painter.add(Shape::line(
                        pts.clone(),
                        Stroke::new(
                            stroke_w + 1.5_f32,
                            Color32::from_rgba_unmultiplied(r, g, b, 24),
                        ),
                    ));
                }
                painter.add(Shape::line(pts.clone(), Stroke::new(stroke_w, stroke_col)));

                if let Some(ptr) = pointer_pos {
                    for seg in pts.windows(2) {
                        let ab = seg[1] - seg[0];
                        let l2 = ab.length_sq();
                        let d2 = if l2 < 1e-6 {
                            (ptr - seg[0]).length_sq()
                        } else {
                            let t = ((ptr - seg[0]).dot(ab) / l2).clamp(0.0, 1.0);
                            (ptr - (seg[0] + ab * t)).length_sq()
                        };
                        if d2 <= 30.25 {
                            vp.hovered_dxf_entity = Some(e_idx);
                            break;
                        }
                    }
                }
            }
        }
    }

    // 3. Znacznik punktu zerowego (0,0) oraz osi X i Y przyklejonych do formatki — odsunięty na zewnątrz krawędzi
    let o_screen = to_screen(0.0, 0.0);
    let x1_screen = to_screen(10.0, 0.0);
    let y1_screen = to_screen(0.0, 10.0);
    let x_dir = (x1_screen - o_screen).normalized();
    let y_dir = (y1_screen - o_screen).normalized();
    draw_dxf_origin_gizmo(&painter, o_screen, x_dir, y_dir, sheet_rect);

    // 4. Nakładka informacyjna u góry po lewej (wyłącznie nazwa pliku oraz wymiar)
    let ovl_pos = rect.left_top() + Vec2::new(12.0, 10.0);
    painter.text(
        ovl_pos,
        Align2::LEFT_TOP,
        format!("{file_stem}.dxf"),
        FontId::monospace(11.5_f32),
        TX,
    );
    painter.text(
        ovl_pos + Vec2::new(0.0, 16.0),
        Align2::LEFT_TOP,
        format!(
            "{} × {} mm",
            format_num(scene.width_x),
            format_num(scene.height_y),
        ),
        FontId::monospace(10.5_f32),
        TX_2,
    );
    if manual_skip {
        painter.text(
            ovl_pos + Vec2::new(0.0, 32.0),
            Align2::LEFT_TOP,
            "POMIJANA PRZY EKSPORCIE",
            FontId::monospace(10.5_f32),
            WARN,
        );
    }

    // 5. Pływające kontrolki orientacji (prawy dolny róg nad zoomem) oraz zoom/centrowanie BEZ przycisku siatki
    const CTRL_MARGIN: f32 = 14.0;
    const BAR_W: f32 = 36.0;
    const CTRL_BTN_H: f32 = 36.0;
    const TOOL_BTN: f32 = 36.0;
    let ctrl_bar_rect = Rect::from_min_size(
        Pos2::new(
            rect.right() - CTRL_MARGIN - BAR_W,
            rect.bottom() - CTRL_MARGIN - CTRL_BTN_H * 3.0,
        ),
        Vec2::new(BAR_W, CTRL_BTN_H * 3.0),
    );
    let orient_bar_rect = Rect::from_min_size(
        Pos2::new(
            rect.right() - CTRL_MARGIN - BAR_W,
            ctrl_bar_rect.top() - 8.0 - TOOL_BTN * 6.0,
        ),
        Vec2::new(BAR_W, TOOL_BTN * 6.0),
    );
    let pointer_on_ctrl =
        pointer_pos.is_some_and(|p| ctrl_bar_rect.contains(p) || orient_bar_rect.contains(p));

    if response.clicked() && !pointer_on_ctrl {
        vp.selected_dxf_entity = vp.hovered_dxf_entity;
    }

    let mut action = draw_floating_orient_controls(
        ui,
        &painter,
        orient_bar_rect,
        has_user_transforms,
        false,
        has_lamello_p14,
        false,
        false,
    );
    draw_floating_viewport_controls(ui, &painter, ctrl_bar_rect, vp, false);

    if response.hovered() && !pointer_on_ctrl {
        ui_kit::set_hint(
            ui.ctx(),
            "Kółko: zoom do kursora · ŚPM / przeciągnij: przesuń · Dwuklik ŚPM / F: dopasuj · PPM: menu",
        );
    }

    if response.secondary_clicked() && !pointer_on_ctrl {
        vp.ctx_menu_pos = response.interact_pointer_pos().or(pointer_pos);
    }

    let mut menu_pos = vp.ctx_menu_pos;
    let ctx_clone = ui.ctx().clone();
    show_context_menu(&ctx_clone, "dxf_vp_ppm", &mut menu_pos, |m| {
        if m.item(Some(Icon::Fit), "Dopasuj widok", "F", true) {
            vp.reset_camera();
        }
        if m.item(Some(Icon::Search), "Powiększenie 100%", "", (vp.zoom - 1.0).abs() > 0.01) {
            vp.zoom = 1.0;
            vp.pan = Vec2::ZERO;
        }
        m.separator();
        if m.item(Some(Icon::RotateCw), "Obróć +90°", "", true) {
            action = ViewportAction::Transform(PanelTransform::Rotate90Plus);
        }
        if m.item(Some(Icon::RotateCcw), "Obróć -90°", "", true) {
            action = ViewportAction::Transform(PanelTransform::Rotate90Minus);
        }
        if m.item(Some(Icon::FlipV), "Odwróć stronę (F5/F6)", "", true) {
            action = ViewportAction::Transform(PanelTransform::FlipUpsideDown);
        }
        if m.item(Some(Icon::Reset), "Resetuj orientację", "", has_user_transforms) {
            action = ViewportAction::ResetTransforms;
        }
    });
    vp.ctx_menu_pos = menu_pos;

    // 6. Tooltip encji DXF pod kursorem
    if !pointer_on_ctrl && vp.ctx_menu_pos.is_none() {
        if let (Some(pos), Some(e_idx)) = (pointer_pos, vp.hovered_dxf_entity) {
            if let Some(ent) = scene.entities.get(e_idx) {
                let lyr = ent.layer();
                let aci = ent.color_aci().unwrap_or_else(|| layer_aci_of(lyr));
                let lt_str = if ent.is_dashed() {
                    "DASHED (przerywana — dół)"
                } else {
                    "CONTINUOUS (ciągła)"
                };
                let tip = match ent {
                    DxfEntity::Circle { cx, cy, radius, .. } => format!(
                        "Warstwa: {lyr} (ACI {aci})\nCIRCLE Ø{} @ ({}, {})\nLinia: {lt_str}",
                        format_num(radius * 2.0),
                        format_num(*cx),
                        format_num(*cy)
                    ),
                    DxfEntity::ClosedPolyline { vertices, .. } => {
                        let has_bulge = vertices.iter().any(|v| v.bulge.abs() > 1e-6);
                        let arc_note = if has_bulge { " + łuki bulge" } else { "" };
                        format!(
                            "Warstwa: {lyr} (ACI {aci})\nPOLYLINE zamknięta ({} wierzch.{arc_note})\nLinia: {lt_str}",
                            vertices.len()
                        )
                    }
                    DxfEntity::OpenPolyline { vertices, .. } => {
                        let has_bulge = vertices.iter().any(|v| v.bulge.abs() > 1e-6);
                        let arc_note = if has_bulge { " + łuki bulge" } else { "" };
                        format!(
                            "Warstwa: {lyr} (ACI {aci})\nPOLYLINE otwarta ({} wierzch.{arc_note})\nLinia: {lt_str}",
                            vertices.len()
                        )
                    }
                };
                draw_tooltip(&painter, pos + Vec2::new(14.0, 14.0), &tip);
            }
        }
    }

    action
}

fn dxf_axes_screen_vectors(
    scene: &DxfScene,
    xfs: &[PanelTransform],
) -> ((f64, f64), (f64, f64), bool) {
    let o = map_dxf_pt_to_display(0.0, 0.0, scene.width_x, scene.height_y, xfs);
    let px = map_dxf_pt_to_display(1.0, 0.0, scene.width_x, scene.height_y, xfs);
    let py = map_dxf_pt_to_display(0.0, 1.0, scene.width_x, scene.height_y, xfs);
    let vx = (px.0 - o.0, px.1 - o.1);
    let vy = (py.0 - o.0, py.1 - o.1);
    let x_is_horiz = vx.0.abs() >= vx.1.abs();
    (vx, vy, x_is_horiz)
}

fn is_near_closed_poly(p: Pos2, pts: &[Pos2], tol: f32) -> bool {
    let n = pts.len();
    if n < 2 {
        return false;
    }
    let tol2 = tol * tol;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        let ab = b - a;
        let l2 = ab.length_sq();
        let d2 = if l2 < 1e-6 {
            (p - a).length_sq()
        } else {
            let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
            (p - (a + ab * t)).length_sq()
        };
        if d2 <= tol2 {
            return true;
        }
    }
    false
}

fn draw_dxf_dimensions(
    painter: &egui::Painter,
    disp_w: f64,
    disp_h: f64,
    x_is_horiz: bool,
    sheet_rect: Rect,
) {
    let dim_stroke = Stroke::new(1.0_f32, Color32::from_rgb(56, 62, 68));
    let ox = sheet_rect.left();
    let oy_top = sheet_rect.top();
    let oy_bot = sheet_rect.bottom();
    let bw = sheet_rect.width();
    let bh = sheet_rect.height();

    let (horiz_axis, vert_axis) = if x_is_horiz { ("X", "Y") } else { ("Y", "X") };

    let dy = oy_bot + 40.0;
    painter.line_segment([Pos2::new(ox, dy), Pos2::new(ox + bw, dy)], dim_stroke);
    painter.line_segment([Pos2::new(ox, dy - 4.0), Pos2::new(ox, dy + 4.0)], dim_stroke);
    painter.line_segment(
        [Pos2::new(ox + bw, dy - 4.0), Pos2::new(ox + bw, dy + 4.0)],
        dim_stroke,
    );
    painter.text(
        Pos2::new(ox + bw * 0.5, dy + 12.0),
        Align2::CENTER_CENTER,
        format!("DXF {horiz_axis} = {} mm", format_num(disp_w)),
        FontId::monospace(10.5_f32),
        TX_2,
    );

    let dx = ox - 42.0;
    painter.line_segment([Pos2::new(dx, oy_top), Pos2::new(dx, oy_bot)], dim_stroke);
    painter.line_segment([Pos2::new(dx - 4.0, oy_top), Pos2::new(dx + 4.0, oy_top)], dim_stroke);
    painter.line_segment([Pos2::new(dx - 4.0, oy_bot), Pos2::new(dx + 4.0, oy_bot)], dim_stroke);
    painter.text(
        Pos2::new(dx - 6.0, oy_top + bh * 0.5),
        Align2::RIGHT_CENTER,
        format!("{vert_axis} = {}", format_num(disp_h)),
        FontId::monospace(10.5_f32),
        TX_2,
    );
}

fn draw_dxf_origin_gizmo(
    painter: &egui::Painter,
    origin: Pos2,
    x_dir: Vec2,
    y_dir: Vec2,
    sheet_rect: Rect,
) {
    let min_px = sheet_rect.width().min(sheet_rect.height());
    let k = (min_px / 135.0_f32).clamp(0.42_f32, 1.0_f32);

    let off = (10.5_f32 * k).max(5.5_f32);
    let al = 35.0_f32 * k;
    let ah = (5.2_f32 * k).max(3.0_f32);
    let sw = (1.65_f32 * k).max(1.1_f32);
    let font_px = (11.0_f32 * k.max(0.76_f32)).max(8.5_f32);

    let x_col = Color32::from_rgb(255, 98, 98);
    let y_col = Color32::from_rgb(92, 232, 122);
    let o_col = Color32::from_rgb(56, 206, 248);

    let ux = if x_dir.length_sq() > 1e-4 {
        x_dir.normalized()
    } else {
        Vec2::new(1.0, 0.0)
    };
    let uy = if y_dir.length_sq() > 1e-4 {
        y_dir.normalized()
    } else {
        Vec2::new(0.0, -1.0)
    };

    // Kierunek na zewnątrz krawędzi X to `-uy`, a na zewnątrz krawędzi Y to `-ux`
    let x_start = origin - uy * off;
    let x_tip = x_start + ux * al;
    let x_perp = Vec2::new(-ux.y, ux.x);
    painter.line_segment([x_start, x_tip], Stroke::new(sw, x_col));
    painter.add(Shape::convex_polygon(
        vec![
            x_tip,
            x_tip - ux * ah + x_perp * (ah * 0.58),
            x_tip - ux * ah - x_perp * (ah * 0.58),
        ],
        x_col,
        Stroke::NONE,
    ));
    draw_axis_badge(
        painter,
        x_tip + ux * (9.5 * k.max(0.75)),
        "X",
        font_px,
        x_col,
    );

    let y_start = origin - ux * off;
    let y_tip = y_start + uy * al;
    let y_perp = Vec2::new(-uy.y, uy.x);
    painter.line_segment([y_start, y_tip], Stroke::new(sw, y_col));
    painter.add(Shape::convex_polygon(
        vec![
            y_tip,
            y_tip - uy * ah + y_perp * (ah * 0.58),
            y_tip - uy * ah - y_perp * (ah * 0.58),
        ],
        y_col,
        Stroke::NONE,
    ));
    draw_axis_badge(
        painter,
        y_tip + uy * (9.5 * k.max(0.75)),
        "Y",
        font_px,
        y_col,
    );

    // Punkt zerowy (0,0) w narożniku + etykieta odsunięta po przekątnej na zewnątrz formatki
    let r0 = (3.4_f32 * k).max(1.9_f32);
    painter.circle(
        origin,
        r0,
        BG_CANVAS,
        Stroke::new((1.4_f32 * k).max(1.0_f32), o_col),
    );
    painter.circle_filled(origin, (1.3_f32 * k).max(0.8_f32), o_col);
    let out_diag = (-ux - uy).normalized();
    draw_axis_badge(
        painter,
        origin + out_diag * (19.0 * k.max(0.75)),
        "(0,0)",
        (10.2_f32 * k.max(0.78_f32)).max(8.2_f32),
        o_col,
    );
}

fn dist_point_to_seg_px(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq < 1e-4 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.distance(proj)
}

/// Rysuje płynny ukośny gradient refleksu połysku akrylowego w `egui::epaint::Mesh`
/// przycięty dokładnie do dowolnego (również wklęsłego lub trójkątnego) wielokąta formatki.
fn draw_diagonal_gloss_gradient_poly(painter: &egui::Painter, poly_pts: &[Pos2], rect: Rect) {
    let w = rect.width();
    let h = rect.height();
    if w < 8.0 || h < 8.0 {
        return;
    }
    let (pts, tris) = triangulate_concave_poly(poly_pts);
    if tris.is_empty() {
        return;
    }

    let slant = h * 0.45;
    let total_span = w + slant;
    if total_span <= 1.0 {
        return;
    }
    let slope_per_y = slant / h;
    let t_of = |p: Pos2| -> f32 {
        ((p.x - rect.left()) + (p.y - rect.top()) * slope_per_y) / total_span
    };

    // Stonowane przezroczystości refleksu połysku akrylowego
    let stops: [(f32, f32); 7] = [
        (0.00, 2.0),
        (0.24, 3.0),
        (0.36, 20.0),
        (0.45, 5.0),
        (0.55, 12.0),
        (0.66, 2.0),
        (1.00, 2.0),
    ];

    fn clip_halfplane(poly: &[Pos2], keep_ge: bool, bound: f32, eval: &dyn Fn(Pos2) -> f32) -> Vec<Pos2> {
        if poly.is_empty() {
            return Vec::new();
        }
        let is_in = |v: f32| if keep_ge { v >= bound } else { v <= bound };
        let mut out = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            let va = eval(a);
            let vb = eval(b);
            let ina = is_in(va);
            let inb = is_in(vb);
            if ina && inb {
                out.push(b);
            } else if ina && !inb {
                let denom = vb - va;
                let k = if denom.abs() > 1e-6 { ((bound - va) / denom).clamp(0.0, 1.0) } else { 0.5 };
                out.push(a + (b - a) * k);
            } else if !ina && inb {
                let denom = vb - va;
                let k = if denom.abs() > 1e-6 { ((bound - va) / denom).clamp(0.0, 1.0) } else { 0.5 };
                out.push(a + (b - a) * k);
                out.push(b);
            }
        }
        out
    }

    let mut mesh = egui::epaint::Mesh::default();
    for [ia, ib, ic] in tris {
        let tri = [pts[ia as usize], pts[ib as usize], pts[ic as usize]];
        let t_tri_min = t_of(tri[0]).min(t_of(tri[1])).min(t_of(tri[2]));
        let t_tri_max = t_of(tri[0]).max(t_of(tri[1])).max(t_of(tri[2]));

        for s in 0..(stops.len() - 1) {
            let (t0, a0) = stops[s];
            let (t1, a1) = stops[s + 1];
            if t_tri_max < t0 - 1e-5 || t_tri_min > t1 + 1e-5 {
                continue;
            }
            let clipped_low = if s == 0 {
                tri.to_vec()
            } else {
                clip_halfplane(&tri, true, t0, &t_of)
            };
            let slab_poly = if s + 1 == stops.len() - 1 {
                clipped_low
            } else {
                clip_halfplane(&clipped_low, false, t1, &t_of)
            };
            if slab_poly.len() < 3 {
                continue;
            }
            let base = mesh.vertices.len() as u32;
            let dt = (t1 - t0).max(1e-5);
            for &v in &slab_poly {
                let f = ((t_of(v) - t0) / dt).clamp(0.0, 1.0);
                let alpha = (a0 + (a1 - a0) * f).round().clamp(0.0, 255.0) as u8;
                mesh.colored_vertex(v, Color32::from_rgba_unmultiplied(186, 230, 253, alpha));
            }
            for k in 1..(slab_poly.len() - 1) {
                mesh.add_triangle(base, base + k as u32, base + (k + 1) as u32);
            }
        }
    }

    if !mesh.indices.is_empty() {
        painter.add(Shape::mesh(mesh));
    }
}

/// Rysuje pojedynczy odcinek linią przerywaną.
fn draw_dashed_segment(
    painter: &egui::Painter,
    a: Pos2,
    b: Pos2,
    dash_len: f32,
    gap_len: f32,
    stroke: Stroke,
) {
    let d = b - a;
    let total = d.length();
    if total < 1.0 {
        return;
    }
    let u = d / total;
    let step = (dash_len + gap_len).max(2.0);
    let mut t = 0.0_f32;
    while t < total {
        let t1 = (t + dash_len).min(total);
        painter.line_segment([a + u * t, a + u * t1], stroke);
        t += step;
    }
}

/// Rysuje ukośne kreskowanie 45° (`neg_slope = false`) lub −45° (`neg_slope = true`)
/// przycięte dokładnie do dowolnego wielokąta 2D.
fn draw_diagonal_hatch_poly_dir(
    painter: &egui::Painter,
    poly: &[Pos2],
    spacing: f32,
    color: Color32,
    neg_slope: bool,
) {
    if poly.len() < 3 || spacing < 2.0 {
        return;
    }
    let min_x = poly.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    let max_x = poly.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
    let min_y = poly.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let max_y = poly.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
    if (max_x - min_x) < 2.0 || (max_y - min_y) < 2.0 {
        return;
    }
    let (c_min, c_max) = if neg_slope {
        (min_y + min_x, max_y + max_x)
    } else {
        (min_y - max_x, max_y - min_x)
    };
    let stroke = Stroke::new(1.0_f32, color);
    let n = poly.len();
    let mut c = c_min + spacing * 0.5;
    while c < c_max {
        let mut xs: Vec<f32> = Vec::with_capacity(4);
        for i in 0..n {
            let a = poly[i];
            let b = poly[(i + 1) % n];
            let fa = if neg_slope { (a.y + a.x) - c } else { (a.y - a.x) - c };
            let fb = if neg_slope { (b.y + b.x) - c } else { (b.y - b.x) - c };
            if (fa <= 0.0 && fb > 0.0) || (fb <= 0.0 && fa > 0.0) {
                let t = fa / (fa - fb);
                xs.push(a.x + t * (b.x - a.x));
            }
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        for pair in xs.chunks_exact(2) {
            let x0 = pair[0];
            let x1 = pair[1];
            if (x1 - x0).abs() > 0.5 {
                let (y0, y1) = if neg_slope {
                    (c - x0, c - x1)
                } else {
                    (x0 + c, x1 + c)
                };
                painter.line_segment([Pos2::new(x0, y0), Pos2::new(x1, y1)], stroke);
            }
        }
        c += spacing;
    }
}

fn draw_diagonal_hatch_poly(
    painter: &egui::Painter,
    poly: &[Pos2],
    spacing: f32,
    color: Color32,
) {
    draw_diagonal_hatch_poly_dir(painter, poly, spacing, color, false);
}

/// Pływający pasek narzędzi Etapu 1 (Formatki) w prawym dolnym rogu nad [+][-][Centruj][Siatka]:
/// 5 narzędzi [Obrzeże, Naddatek, Listwa, Zacięcie, Strona] — separator — 2 widoki [Przekroje X/Y, Warstwy].
fn draw_floating_parts_tools_right(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    canvas_rect: Rect,
    bar_rect: Rect,
    vp: &mut ViewportState,
    ovl: &PartsCsvOverlay<'_>,
) -> ViewportAction {
    let side_profile_cycle_state = ovl.side_profile_cycle_state;
    let surface_face = ovl.surface_face;
    let layers_open = ovl.layers_open;
    if vp.active_parts_tool != PartsCanvasTool::Select
        && ui.input(|i| i.key_pressed(Key::Escape))
    {
        vp.active_parts_tool = PartsCanvasTool::Select;
    }

    let mut action = ViewportAction::None;
    let btn_w = bar_rect.width();
    let btn_h = btn_w; // 36×36 px
    let sep_h = 7.0_f32;
    painter.rect_filled(bar_rect, 0.0_f32, Color32::from_rgb(20, 20, 20));

    let side_tip = match side_profile_cycle_state {
        1 => "Przekroje X/Y: Górny (X-Z) · kliknij, aby włączyć Górny + Lewy (Y-Z)",
        2 => "Przekroje X/Y: Górny (X-Z) + Lewy (Y-Z) · kliknij, aby wyłączyć (strony ze skosem pozostają widoczne)",
        _ => "Przekroje X/Y: Brak (strony ze skosem zawsze widoczne) · kliknij, aby włączyć Górny (X-Z)",
    };

    // Delikatna pozioma kreska rozdzielająca narzędzia (0..6) od widoków/warstw (6..8)
    let sep_y = bar_rect.top() + 6.0 * btn_h + sep_h * 0.5;
    painter.line_segment(
        [
            Pos2::new(bar_rect.left() + 6.0, sep_y),
            Pos2::new(bar_rect.right() - 6.0, sep_y),
        ],
        Stroke::new(1.0_f32, LINE_2),
    );

    for idx in 0..8usize {
        let y_off = if idx < 6 {
            (idx as f32) * btn_h
        } else {
            (idx as f32) * btn_h + sep_h
        };
        let r = Rect::from_min_size(
            Pos2::new(bar_rect.left(), bar_rect.top() + y_off),
            Vec2::new(btn_w, btn_h),
        );
        let (id_s, tip, active, accent) = match idx {
            0 => (
                "parts_tool_edge_band",
                "Narzędzie obrzeży: kliknij dowolny bok formatki (F1–F4 lub skos S1), aby włączyć/wyłączyć oklejanie",
                vp.active_parts_tool == PartsCanvasTool::ToggleEdgeBand,
                ACC_2,
            ),
            1 => (
                "parts_tool_allowance",
                "Narzędzie naddatku: kliknij dowolny bok formatki (F1–F4 lub skos S1), aby dodać/usunąć naddatek",
                vp.active_parts_tool == PartsCanvasTool::AddAllowance,
                Color32::from_rgb(192, 132, 252),
            ),
            2 => (
                "parts_tool_slant_strip",
                "Narzędzie listwy ochronnej (LST): kliknij skośny bok (S1…), aby dodać/usunąć listwę w kącie rozwartym",
                vp.active_parts_tool == PartsCanvasTool::AddSlantStrip,
                Color32::from_rgb(0x9a, 0xa7, 0xb2),
            ),
            3 => (
                "parts_tool_edge_bevel",
                "Narzędzie zacięcia (skos przez grubość): wpisz kąt (+pozytywny / −negatywny / 0°=usuń) i kliknij krawędź",
                vp.active_parts_tool == PartsCanvasTool::AddBevel,
                Color32::from_rgb(245, 158, 11),
            ),
            4 => (
                "parts_tool_surface_face",
                "Narzędzie strony płyty (AKRYL / PLECY / Brak): kliknij środek formatki, aby przełączyć oznaczenie strony",
                vp.active_parts_tool == PartsCanvasTool::ToggleSurfaceFace,
                Color32::from_rgb(56, 189, 248),
            ),
            5 => (
                "parts_tool_op_assign",
                "Narzędzie Operacje (AUTO / NESTING / WIERTARKA / OTWORY / DEZAKTYWUJ): kliknij otwór lub obróbkę",
                vp.active_parts_tool == PartsCanvasTool::AssignOpTarget,
                COL_OP_TOOL,
            ),
            6 => (
                "parts_tool_side_profile_3state",
                side_tip,
                side_profile_cycle_state > 0,
                Color32::from_rgb(245, 158, 11),
            ),
            _ => (
                "parts_tool_layers",
                "Warstwy (L): otwórz lub zamknij panel warstw",
                layers_open,
                ACC_2,
            ),
        };

        let resp = ui
            .interact(r, egui::Id::new(id_s), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);

        if active {
            painter.rect_filled(
                r,
                0.0_f32,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 44),
            );
        } else if resp.hovered() {
            painter.rect_filled(r, 0.0_f32, Color32::from_rgb(36, 40, 46));
        }

        let fg = if active {
            accent
        } else if resp.hovered() {
            Color32::WHITE
        } else {
            TX_2
        };
        let s = Stroke::new(1.5_f32, fg);
        let c = r.center();
        match idx {
            0 => {
                // Obrzeże (24×24, 1.5px): M14.5 5 H5.5 V19 H14.5 + pasek (17, 5, 2.2, 14)
                painter.add(Shape::line(
                    vec![
                        icon_pt(c, 14.5, 5.0),
                        icon_pt(c, 5.5, 5.0),
                        icon_pt(c, 5.5, 19.0),
                        icon_pt(c, 14.5, 19.0),
                    ],
                    s,
                ));
                painter.rect_stroke(icon_rect(c, 17.0, 5.0, 2.2, 14.0), 0.0_f32, s, StrokeKind::Middle);
            }
            1 => {
                // Naddatek (24×24, 1.5px, bez kreskowania i bez strzałki)
                painter.rect_stroke(icon_rect(c, 3.5, 5.5, 11.0, 13.0), 0.0_f32, s, StrokeKind::Middle);
                painter.add(Shape::dashed_line(
                    &[
                        icon_pt(c, 14.5, 5.5),
                        icon_pt(c, 20.5, 5.5),
                        icon_pt(c, 20.5, 18.5),
                        icon_pt(c, 14.5, 18.5),
                    ],
                    s,
                    2.4_f32,
                    1.8_f32,
                ));
            }
            2 => {
                // Listwa LST (formatka trapez po lewej + wystająca listwa pozioma po prawej)
                painter.add(Shape::closed_line(
                    vec![
                        icon_pt(c, 3.0, 18.5),
                        icon_pt(c, 3.0, 7.0),
                        icon_pt(c, 11.0, 7.0),
                        icon_pt(c, 16.5, 18.5),
                    ],
                    s,
                ));
                painter.add(Shape::closed_line(
                    vec![
                        icon_pt(c, 13.0, 6.5),
                        icon_pt(c, 21.0, 6.5),
                        icon_pt(c, 21.0, 10.5),
                        icon_pt(c, 14.8, 10.5),
                    ],
                    s,
                ));
            }
            3 => {
                // Zacięcie (°) — Wariant 1 · 2XL (r = 9.5)
                painter.add(Shape::closed_line(
                    vec![
                        icon_pt(c, 2.2, 4.8),
                        icon_pt(c, 18.5, 4.8),
                        icon_pt(c, 10.2, 19.2),
                        icon_pt(c, 2.2, 19.2),
                    ],
                    s,
                ));
                painter.add(Shape::dashed_line(
                    &[icon_pt(c, 10.2, 19.2), icon_pt(c, 21.2, 19.2)],
                    Stroke::new(1.3_f32, fg),
                    2.0_f32,
                    1.8_f32,
                ));
                draw_arc_poly(painter, icon_pt(c, 10.2, 19.2), 9.5_f32, 0.0_f32, -1.048_f32, s);
            }
            4 => {
                // Strona (Akryl) — stała ikona z dwoma ukośnymi kreskami połysku
                painter.rect_stroke(icon_rect(c, 4.0, 4.5, 16.0, 15.0), 0.0_f32, s, StrokeKind::Middle);
                painter.line_segment([icon_pt(c, 7.5, 11.5), icon_pt(c, 11.5, 7.5)], s);
                painter.line_segment([icon_pt(c, 9.5, 15.0), icon_pt(c, 16.0, 8.5)], s);
            }
            5 => {
                // Operacje — Wariant B3 (Frez w gnieździe, 24×24, 1.5px)
                painter.add(Shape::closed_line(
                    vec![
                        icon_pt(c, 9.2, 3.2),
                        icon_pt(c, 14.8, 3.2),
                        icon_pt(c, 14.8, 7.8),
                        icon_pt(c, 13.8, 14.0),
                        icon_pt(c, 10.2, 14.0),
                        icon_pt(c, 9.2, 7.8),
                    ],
                    s,
                ));
                painter.line_segment([icon_pt(c, 9.4, 7.8), icon_pt(c, 14.6, 9.6)], s);
                painter.line_segment([icon_pt(c, 9.9, 11.0), icon_pt(c, 14.1, 12.4)], s);
                painter.add(Shape::closed_line(
                    vec![
                        icon_pt(c, 3.5, 13.0),
                        icon_pt(c, 8.0, 13.0),
                        icon_pt(c, 8.0, 16.5),
                        icon_pt(c, 16.0, 16.5),
                        icon_pt(c, 16.0, 13.0),
                        icon_pt(c, 20.5, 13.0),
                        icon_pt(c, 20.5, 19.5),
                        icon_pt(c, 3.5, 19.5),
                    ],
                    s,
                ));
            }
            6 => {
                // Przekroje X/Y — wyraźny odstęp między formatką a przekrojami; aktywny widok jest wypełniony
                let panel_r = icon_rect(c, 10.0, 10.0, 10.5, 10.5);
                let top_r = icon_rect(c, 10.0, 3.0, 10.5, 3.0);
                let left_r = icon_rect(c, 3.0, 10.0, 3.0, 10.5);
                let top_on = side_profile_cycle_state >= 1;
                let left_on = side_profile_cycle_state == 2;

                painter.rect_stroke(panel_r, 0.0_f32, s, StrokeKind::Middle);
                if top_on {
                    painter.rect_filled(top_r, 0.0_f32, accent);
                }
                painter.rect_stroke(
                    top_r,
                    0.0_f32,
                    Stroke::new(1.5_f32, if top_on { accent } else { fg }),
                    StrokeKind::Middle,
                );
                if left_on {
                    painter.rect_filled(left_r, 0.0_f32, accent);
                }
                painter.rect_stroke(
                    left_r,
                    0.0_f32,
                    Stroke::new(1.5_f32, if left_on { accent } else { fg }),
                    StrokeKind::Middle,
                );
            }
            _ => {
                // Warstwy — 3-warstwowy stos
                draw_layers_stack_icon(painter, c, fg);
            }
        }

        if idx > 0 && idx != 6 {
            painter.line_segment(
                [Pos2::new(r.left(), r.top()), Pos2::new(r.right(), r.top())],
                Stroke::new(1.0_f32, LINE),
            );
        }

        if resp.clicked() {
            match idx {
                0 => {
                    vp.active_parts_tool =
                        if vp.active_parts_tool == PartsCanvasTool::ToggleEdgeBand {
                            PartsCanvasTool::Select
                        } else {
                            PartsCanvasTool::ToggleEdgeBand
                        };
                }
                1 => {
                    vp.active_parts_tool = if vp.active_parts_tool == PartsCanvasTool::AddAllowance {
                        PartsCanvasTool::Select
                    } else {
                        PartsCanvasTool::AddAllowance
                    };
                }
                2 => {
                    vp.active_parts_tool = if vp.active_parts_tool == PartsCanvasTool::AddSlantStrip {
                        PartsCanvasTool::Select
                    } else {
                        PartsCanvasTool::AddSlantStrip
                    };
                }
                3 => {
                    vp.active_parts_tool = if vp.active_parts_tool == PartsCanvasTool::AddBevel {
                        PartsCanvasTool::Select
                    } else {
                        PartsCanvasTool::AddBevel
                    };
                }
                4 => {
                    vp.active_parts_tool =
                        if vp.active_parts_tool == PartsCanvasTool::ToggleSurfaceFace {
                            PartsCanvasTool::Select
                        } else {
                            PartsCanvasTool::ToggleSurfaceFace
                        };
                }
                5 => {
                    vp.active_parts_tool =
                        if vp.active_parts_tool == PartsCanvasTool::AssignOpTarget {
                            PartsCanvasTool::Select
                        } else {
                            PartsCanvasTool::AssignOpTarget
                        };
                }
                6 => {
                    action = ViewportAction::CycleSideProfileView;
                }
                _ => {
                    action = ViewportAction::ToggleLayers;
                }
            }
        }
    }
    painter.rect_stroke(bar_rect, 0.0_f32, Stroke::new(1.0_f32, LINE_2), StrokeKind::Inside);

    // Dolny pasek pól wartości aktywnego narzędzia po lewej stronie (nad paskiem stanu) —
    // ustandaryzowany: kolorowe tło nazwy narzędzia, ciemne pole z ramką, pełnowysokościowe przyciski.
    if vp.active_parts_tool != PartsCanvasTool::Select {
        const HUD_H: f32 = 30.0;
        let (tool_name, accent) = match vp.active_parts_tool {
            PartsCanvasTool::ToggleEdgeBand => ("Obrzeże", ACC_2),
            PartsCanvasTool::AddAllowance => ("Naddatek", Color32::from_rgb(192, 132, 252)),
            PartsCanvasTool::AddSlantStrip => ("Listwa LST", Color32::from_rgb(0x9a, 0xa7, 0xb2)),
            PartsCanvasTool::AddBevel => ("Zacięcie", Color32::from_rgb(245, 158, 11)),
            PartsCanvasTool::ToggleSurfaceFace => ("Strona płyty", Color32::from_rgb(56, 189, 248)),
            PartsCanvasTool::AssignOpTarget => ("Operacje", COL_OP_TOOL),
            PartsCanvasTool::Select => ("", ACC_2),
        };

        let hud_seg_btn = |ui: &mut egui::Ui, _id: &str, lbl: &str, active: bool, acc: Color32| -> bool {
            let g = ui.painter().layout_no_wrap(
                lbl.to_string(),
                FontId::monospace(11.0_f32),
                Color32::WHITE,
            );
            let w = (g.size().x + 20.0).max(40.0);
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, HUD_H), Sense::click());
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let down = resp.is_pointer_button_down_on();
            let hov = resp.hovered();
            let p = ui.painter();

            if active || down {
                p.rect_filled(
                    r,
                    0.0_f32,
                    Color32::from_rgba_unmultiplied(acc.r(), acc.g(), acc.b(), 20),
                );
                p.rect_stroke(r, 0.0_f32, Stroke::new(1.0_f32, acc), StrokeKind::Inside);
            } else {
                if hov {
                    p.rect_filled(r, 0.0_f32, Color32::from_rgb(28, 32, 38));
                }
                p.line_segment([r.left_top(), r.left_bottom()], Stroke::new(1.0_f32, LINE));
            }
            let fg = if active || down {
                acc
            } else if hov {
                Color32::WHITE
            } else {
                TX_2
            };
            p.text(r.center(), Align2::CENTER_CENTER, lbl, FontId::monospace(11.0_f32), fg);
            resp.clicked()
        };

        let hud_pos = Pos2::new(canvas_rect.left() + 14.0, canvas_rect.bottom() - 14.0 - HUD_H);
        egui::Area::new(egui::Id::new("parts_tool_bottom_left_hud"))
            .order(egui::Order::Foreground)
            .fixed_pos(hud_pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::NONE
                    .fill(Color32::from_rgb(18, 20, 24))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(47, 53, 64)))
                    .inner_margin(egui::Margin::ZERO)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        ui.horizontal(|ui| {
                            // 1) Segment nazwy narzędzia z tłem w kolorze narzędzia (pełna wysokość)
                            let title_g = ui.painter().layout_no_wrap(
                                tool_name.to_string(),
                                FontId::proportional(11.5_f32),
                                accent,
                            );
                            let (title_r, _) = ui.allocate_exact_size(
                                Vec2::new(title_g.size().x + 22.0, HUD_H),
                                Sense::hover(),
                            );
                            let p = ui.painter();
                            p.rect_filled(
                                title_r,
                                0.0_f32,
                                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 20),
                            );
                            p.rect_stroke(
                                title_r,
                                0.0_f32,
                                Stroke::new(1.0_f32, accent),
                                StrokeKind::Inside,
                            );
                            p.text(
                                title_r.center(),
                                Align2::CENTER_CENTER,
                                tool_name,
                                FontId::proportional(11.5_f32),
                                accent,
                            );

                            // Styl ciemnych pól wpisywania z ramką
                            ui.scope(|ui| {
                                let vis = &mut ui.style_mut().visuals;
                                let field_bg = Color32::from_rgb(11, 13, 16);
                                let field_bd = Color32::from_rgb(54, 60, 70);
                                vis.extreme_bg_color = field_bg;
                                vis.widgets.inactive.weak_bg_fill = field_bg;
                                vis.widgets.inactive.bg_fill = field_bg;
                                vis.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, field_bd);
                                vis.widgets.inactive.corner_radius = egui::CornerRadius::ZERO;
                                vis.widgets.hovered.weak_bg_fill = field_bg;
                                vis.widgets.hovered.bg_fill = field_bg;
                                vis.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, accent);
                                vis.widgets.hovered.corner_radius = egui::CornerRadius::ZERO;
                                vis.widgets.active.weak_bg_fill = field_bg;
                                vis.widgets.active.bg_fill = field_bg;
                                vis.widgets.active.bg_stroke = Stroke::new(1.0_f32, accent);
                                vis.widgets.active.corner_radius = egui::CornerRadius::ZERO;

                                match vp.active_parts_tool {
                                    PartsCanvasTool::ToggleEdgeBand => {
                                        let code_lbl = ovl.edge_code.unwrap_or("0D0K");
                                        let cg = ui.painter().layout_no_wrap(
                                            code_lbl.to_string(),
                                            FontId::monospace(11.5_f32),
                                            Color32::WHITE,
                                        );
                                        let (cr, _) = ui.allocate_exact_size(
                                            Vec2::new(cg.size().x + 18.0, HUD_H),
                                            Sense::hover(),
                                        );
                                        ui.painter().text(
                                            cr.center(),
                                            Align2::CENTER_CENTER,
                                            code_lbl,
                                            FontId::monospace(11.5_f32),
                                            Color32::WHITE,
                                        );
                                        let is_kd = ovl.edge_order
                                            == tekton_core::edge_code::EdgeBandOrder::ShortThenLong;
                                        if hud_seg_btn(ui, "hud_ord_kd", "K→D (2K2D)", is_kd, accent) {
                                            action = ViewportAction::SetEdgeOrder(
                                                tekton_core::edge_code::EdgeBandOrder::ShortThenLong,
                                            );
                                        }
                                        if hud_seg_btn(ui, "hud_ord_dk", "D→K (2D2K)", !is_kd, accent) {
                                            action = ViewportAction::SetEdgeOrder(
                                                tekton_core::edge_code::EdgeBandOrder::LongThenShort,
                                            );
                                        }
                                        if hud_seg_btn(ui, "hud_edge_all", "4 boki", false, accent) {
                                            action = ViewportAction::SetAllEdges(true);
                                        }
                                        if hud_seg_btn(ui, "hud_edge_clr", "Wyczyść", false, accent) {
                                            action = ViewportAction::SetAllEdges(false);
                                        }
                                    }
                                    PartsCanvasTool::AddAllowance => {
                                        ui.add_space(8.0);
                                        ui.add_sized(
                                            Vec2::new(72.0, 22.0),
                                            egui::DragValue::new(&mut vp.allowance_input_mm)
                                                .range(1.0..=300.0)
                                                .speed(1.0)
                                                .suffix(" mm"),
                                        );
                                        ui.add_space(8.0);
                                        for preset in [5.0_f64, 10.0_f64, 20.0_f64] {
                                            let lbl = format!("{preset:.0}");
                                            if hud_seg_btn(ui, &lbl, &lbl, false, accent) {
                                                vp.allowance_input_mm = preset;
                                            }
                                        }
                                    }
                                    PartsCanvasTool::AddSlantStrip => {
                                        let mut sw = ovl.strip_width_mm;
                                        let mut sl = ovl.strip_length_mm;
                                        ui.add_space(8.0);
                                        ui.label(egui::RichText::new("Szer:").size(11.0).color(TX_2));
                                        ui.add_space(4.0);
                                        let r1 = ui.add_sized(
                                            Vec2::new(68.0, 22.0),
                                            egui::DragValue::new(&mut sw)
                                                .range(10.0..=300.0)
                                                .speed(1.0)
                                                .suffix(" mm"),
                                        );
                                        ui.add_space(8.0);
                                        ui.label(egui::RichText::new("Dł:").size(11.0).color(TX_2));
                                        ui.add_space(4.0);
                                        let r2 = ui.add_sized(
                                            Vec2::new(74.0, 22.0),
                                            egui::DragValue::new(&mut sl)
                                                .range(20.0..=1000.0)
                                                .speed(2.0)
                                                .suffix(" mm"),
                                        );
                                        ui.add_space(8.0);
                                        if r1.changed() || r2.changed() {
                                            action = ViewportAction::SetStripDims {
                                                width_mm: sw,
                                                length_mm: sl,
                                            };
                                        }
                                    }
                                    PartsCanvasTool::AddBevel => {
                                        ui.add_space(8.0);
                                        ui.add_sized(
                                            Vec2::new(68.0, 22.0),
                                            egui::DragValue::new(&mut vp.bevel_signed_angle_deg)
                                                .range(-89.0..=89.0)
                                                .speed(0.5)
                                                .fixed_decimals(1)
                                                .suffix("°"),
                                        );
                                        ui.add_space(8.0);
                                        for (lbl, deg) in [("+45°", 45.0_f64), ("−45°", -45.0_f64), ("+30°", 30.0_f64), ("0°", 0.0_f64)] {
                                            if hud_seg_btn(ui, lbl, lbl, false, accent) {
                                                vp.bevel_signed_angle_deg = deg;
                                            }
                                        }
                                    }
                                    PartsCanvasTool::ToggleSurfaceFace => {
                                        for (lbl, sf) in [
                                            ("AKRYL", tekton_core::step_csv_pairing::SurfaceFace::AcrylicTop),
                                            ("PLECY", tekton_core::step_csv_pairing::SurfaceFace::BackerTop),
                                            ("Brak", tekton_core::step_csv_pairing::SurfaceFace::None),
                                        ] {
                                            let on = surface_face == sf;
                                            if hud_seg_btn(ui, lbl, lbl, on, accent) {
                                                action = ViewportAction::SetSurfaceFace(sf);
                                            }
                                        }
                                    }
                                    PartsCanvasTool::AssignOpTarget => {
                                        for (lbl, mode) in [
                                            ("AUTO", OpAssignMode::Auto),
                                            ("NESTING", OpAssignMode::Nesting),
                                            ("WIERTARKA", OpAssignMode::DrillScx),
                                            ("OTWORY", OpAssignMode::Holes),
                                            ("DEZAKTYWUJ", OpAssignMode::Disable),
                                        ] {
                                            let on = vp.op_assign_mode == mode;
                                            let btn_acc = if mode == OpAssignMode::Disable {
                                                Color32::from_rgb(248, 113, 113)
                                            } else {
                                                accent
                                            };
                                            if hud_seg_btn(ui, lbl, lbl, on, btn_acc) {
                                                vp.op_assign_mode = mode;
                                            }
                                        }
                                    }
                                    PartsCanvasTool::Select => {}
                                }
                            });
                        });
                    });
            });
    }

    action
}
