//! Generator natywnych, w pełni edytowalnych plików **Biesse `.CIX` (`CID3 REL=5.0`)** dla bSolid.
//!
//! Wzorzec parametrów zweryfikowany bezpośrednio na pliku `TEST.cix` z bSolid:
//! - Układ współrzędnych: jednolite `CRN="2"` (lewy dolny narożnik płyty, `X` w prawo, `Y` w górę), `ORLST="1"`.
//! - Wiercenia (`B_GEO`):
//!   - Formatki **wyłącznie z otworami pionowymi** (np. fronty pod zawiasy, bez `WIERCENIE_BOK` / `LAMELLO*` / `CABINEO`)
//!     dostają `GEO` + `CIRCLE_CR` + operację `B_GEO` (nazwa `ID` = średnica i głębokość, np. `FI35_G14`, `FI5_PRZELOT`, `FI8_PRZELOT`;
//!     przelot `THR=1 / DP=0` działa dla każdego wiertła — Ø5, Ø7, Ø8 itd.).
//!   - Dla pozostałych formatek (trafiających na wiertarkę Nanxing) otwory rysowane są jako **sama geometria `GEO`** bez operacji `B_GEO`.
//! - Rowki / frezowanie wewnętrzne: `GEO` + opcjonalnie `ROUTG` (`CRC=5`, kierunek **CW**, `TIN=4`, `AIN=45`).
//! - Rozkrój zewnętrzny: `GEO` (5-odcinkowy prostokąt lub wielokąt z `cix_planner`) + `ROUTG` (`CRC=6`, kierunek **CCW**, `THR=1`, `TIN=4`, `AIN=45`),
//!   gdzie `PARAM,NAME=ID` zawiera czysty **kod formatki** wyciągnięty przez `code_pattern`.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::cix_planner::{CixSheetPlan, polygon_signed_area};
use crate::code_pattern::detect_batch_code_pattern;
use crate::config::{AppConfig, CixDrillEntry};
use crate::dxf_reader::make_circle_dxf_vertices;
use crate::dxf_writer::{DxfEntity, tessellate_dxf_polyline, transform_dxf_entity_ex};
use crate::model::MachiningRoute;
use crate::nesting::{NestInputPart, NestedSheet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CixMaterialPreset {
    /// Płyta wiórowa (`ACRON_Z2`, `DP=0.3`, `RSP=22000`, `WSP=13000`, `GIN/GOU=1`).
    Chipboard,
    /// Płyta MDF (`ROZ-12X24-Z3`, `DP=0.15`, `RSP=20000`, `WSP=14000`, `GIN/GOU=0`).
    Mdf,
}

impl CixMaterialPreset {
    pub fn as_ini_str(self) -> &'static str {
        match self {
            Self::Chipboard => "chipboard",
            Self::Mdf => "mdf",
        }
    }

    pub fn from_ini_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "mdf" => Self::Mdf,
            _ => Self::Chipboard,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chipboard => "Wiórowa",
            Self::Mdf => "MDF",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CixRouterTool {
    pub tnm: String,
    pub dp: f64,
    pub rsp: f64,
    pub wsp: f64,
    pub ios: f64,
    pub dsp: f64,
    pub ims: f64,
    pub gin: f64,
    pub gou: f64,
}

#[derive(Debug, Clone)]
pub struct CixExportOptions {
    pub material_preset: CixMaterialPreset,
    /// Gdy `true`, generuje operacje `B_GEO` dla formatek wyłącznie z pionowymi otworami (pozostałe otwory trafiają jako sama geometria `GEO`).
    pub export_drills: bool,
    /// Gdy `true`, generuje operacje `ROUTG CRC=5 CW` dla rowków (gdy `false`, rowki trafiają jako sama geometria `GEO`).
    pub export_grooves: bool,
    pub chipboard_tool: CixRouterTool,
    pub mdf_tool: CixRouterTool,
    pub groove_tnm: String,
    pub groove_rsp: f64,
    pub groove_wsp: f64,
    pub groove_ios: f64,
    pub drills: Vec<CixDrillEntry>,
    pub layer_wiercenie: String,
    pub layer_wiercenie_bok: String,
    pub layer_lamello_bok: String,
    pub layer_lamello_pow: String,
    pub layer_cabineo: String,
    pub layer_nutowanie: String,
    pub layer_frezowanie: String,
    pub layer_rozkroj: String,
    pub layer_gabaryt: String,
}

impl CixExportOptions {
    pub fn from_app_config(cfg: &AppConfig) -> Self {
        Self {
            material_preset: CixMaterialPreset::from_ini_str(&cfg.cix_material_preset),
            export_drills: cfg.cix_export_drills,
            export_grooves: cfg.cix_export_grooves,
            chipboard_tool: CixRouterTool {
                tnm: cfg.cix_chip_tnm.clone(),
                dp: cfg.cix_chip_dp,
                rsp: cfg.cix_chip_rsp,
                wsp: cfg.cix_chip_wsp,
                ios: cfg.cix_chip_ios,
                dsp: cfg.cix_chip_dsp,
                ims: cfg.cix_chip_ims,
                gin: cfg.cix_chip_gin,
                gou: cfg.cix_chip_gou,
            },
            mdf_tool: CixRouterTool {
                tnm: cfg.cix_mdf_tnm.clone(),
                dp: cfg.cix_mdf_dp,
                rsp: cfg.cix_mdf_rsp,
                wsp: cfg.cix_mdf_wsp,
                ios: cfg.cix_mdf_ios,
                dsp: cfg.cix_mdf_dsp,
                ims: cfg.cix_mdf_ims,
                gin: cfg.cix_mdf_gin,
                gou: cfg.cix_mdf_gou,
            },
            groove_tnm: cfg.cix_groove_tnm.clone(),
            groove_rsp: cfg.cix_groove_rsp,
            groove_wsp: cfg.cix_groove_wsp,
            groove_ios: cfg.cix_groove_ios,
            drills: cfg.cix_drills.clone(),
            layer_wiercenie: cfg.dxf_layer_wiercenie.clone(),
            layer_wiercenie_bok: cfg.dxf_layer_wiercenie_bok.clone(),
            layer_lamello_bok: cfg.dxf_layer_lamello_bok.clone(),
            layer_lamello_pow: cfg.dxf_layer_lamello_pow.clone(),
            layer_cabineo: cfg.dxf_layer_cabineo.clone(),
            layer_nutowanie: cfg.dxf_layer_nutowanie.clone(),
            layer_frezowanie: cfg.dxf_layer_frezowanie.clone(),
            layer_rozkroj: cfg.dxf_layer_rozkroj.clone(),
            layer_gabaryt: cfg.dxf_layer_gabaryt.clone(),
        }
    }

    pub fn active_cutout_tool(&self) -> &CixRouterTool {
        match self.material_preset {
            CixMaterialPreset::Chipboard => &self.chipboard_tool,
            CixMaterialPreset::Mdf => &self.mdf_tool,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CixDrillOp {
    pub op_id: String,
    pub part_name: String,
    pub x: f64,
    pub y: f64,
    pub dia_mm: f64,
    pub depth_mm: f64,
    pub through: bool,
    pub tnm: String,
    pub ios: f64,
    pub wsp: f64,
}

#[derive(Debug, Clone)]
pub struct CixGrooveOp {
    pub part_name: String,
    pub layer: String,
    /// Zamknięta pętla w kierunku **CW** (zgodnie ze wskazówkami zegara).
    pub cw_points: Vec<[f64; 2]>,
    pub depth_mm: f64,
    pub tnm: String,
}

/// Wewnętrzne wycięcie przelotowe (`ROUTG CRC=5 CW THR=1`) wykonywane frezem rozkrojowym
/// (np. otwory przelotowe > Ø14 mm lub kieszenie oznaczone „Wytnij w Nestingu”).
#[derive(Debug, Clone)]
pub struct CixInnerCutoutOp {
    pub op_id: String,
    pub part_name: String,
    pub layer: String,
    /// Zamknięta pętla w kierunku **CW** (zgodnie ze wskazówkami zegara).
    pub cw_points: Vec<[f64; 2]>,
    pub tnm: String,
    pub dp: f64,
}

/// Geometria pomocnicza rysowana w `.CIX` (`GEO`) bez operacji obróbczej (np. otwory formatek idących na wiertarkę Nanxing).
#[derive(Debug, Clone)]
pub enum CixRefGeom {
    Circle { cx: f64, cy: f64, radius: f64 },
    ClosedPolyline { points: Vec<[f64; 2]> },
    /// Otwarta linia podglądu (np. podcięcie `ContourCut` przełączone na Wiertarkę) — tylko `GEO`, bez `ROUTG`.
    OpenPolyline { points: Vec<[f64; 2]> },
}

#[derive(Debug, Clone)]
pub struct CixCutoutOp {
    pub order_idx: usize,
    pub inst_idx: usize,
    pub part_code: String,
    pub part_name: String,
    /// Zamknięta ścieżka rozkroju w kierunku **CCW** (pierwszy punkt == ostatni == `START_POINT`).
    pub ccw_path: Vec<[f64; 2]>,
    pub tnm: String,
    pub dp: f64,
}

#[derive(Debug, Clone, Default)]
pub struct CixSheetOpsSummary {
    pub thickness_mm: f64,
    pub drills: Vec<CixDrillOp>,
    pub grooves: Vec<CixGrooveOp>,
    pub inner_cutouts: Vec<CixInnerCutoutOp>,
    pub cutouts: Vec<CixCutoutOp>,
    pub ref_geoms: Vec<CixRefGeom>,
    pub warnings: Vec<String>,
}

/// Wyciąga głębokość z nazwy warstwy DXF, np. `WIERCENIE GW12` -> `Some(12.0)`, `FREZOWANIE GF6.5` -> `Some(6.5)`, `NUTOWANIE_8` -> `Some(8.0)`.
fn parse_depth_from_layer(layer: &str) -> Option<f64> {
    let up = layer.trim().to_ascii_uppercase();
    for marker in ["GW", "GF", "GN", "DP", "G", "D"] {
        if let Some(pos) = up.rfind(marker) {
            let tail = &up[pos + marker.len()..];
            let num_str: String = tail
                .trim_start_matches(|c: char| c == ' ' || c == '_' || c == '=')
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
                .collect();
            if !num_str.is_empty() {
                if let Ok(v) = num_str.replace(',', ".").parse::<f64>() {
                    if v > 0.0 && v < 200.0 {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

fn find_drill_for_dia<'a>(drills: &'a [CixDrillEntry], dia_mm: f64) -> Option<&'a CixDrillEntry> {
    drills
        .iter()
        .min_by(|a, b| {
            (a.dia_mm - dia_mm)
                .abs()
                .partial_cmp(&(b.dia_mm - dia_mm).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .filter(|d| (d.dia_mm - dia_mm).abs() <= 0.15)
}

fn ensure_cw_loop(mut pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    while pts.len() > 1 {
        let f = pts[0];
        let l = *pts.last().unwrap();
        if (f[0] - l[0]).hypot(f[1] - l[1]) < 1e-4 {
            pts.pop();
        } else {
            break;
        }
    }
    if polygon_signed_area(&pts) > 0.0 {
        pts.reverse();
    }
    pts
}

fn is_layer_prefix(layer: &str, prefix: &str) -> bool {
    let l = layer.trim().to_ascii_uppercase();
    let p = prefix.trim().to_ascii_uppercase();
    !p.is_empty() && (l == p || l.starts_with(&format!("{p} ")) || l.starts_with(&format!("{p}_")))
}

fn entity_matches_nesting_cutout_bbox(part: &NestInputPart, ent: &DxfEntity) -> bool {
    if part.nesting_cutout_bboxes.is_empty() {
        return false;
    }
    let (ex0, ey0, ex1, ey1) = match ent {
        DxfEntity::Circle { cx, cy, radius, .. } => {
            (*cx - *radius, *cy - *radius, *cx + *radius, *cy + *radius)
        }
        DxfEntity::ClosedPolyline { vertices, .. } => {
            let pts = tessellate_dxf_polyline(vertices, 8.0);
            if pts.is_empty() {
                return false;
            }
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for [x, y] in pts {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
            (min_x, min_y, max_x, max_y)
        }
        _ => return false,
    };
    part.nesting_cutout_bboxes.iter().any(|&[bx0, by0, bx1, by1]| {
        (ex0 - bx0).abs() <= 2.5
            && (ey0 - by0).abs() <= 2.5
            && (ex1 - bx1).abs() <= 2.5
            && (ey1 - by1).abs() <= 2.5
    })
}

/// Bezpieczny identyfikator ASCII dla `PARAM,NAME=ID,VALUE="..."` w bSolid `.CIX`.
fn sanitize_cix_id(raw: &str, fallback: &str) -> String {
    let mut s: String = raw
        .trim()
        .chars()
        .map(|c| match c {
            'ą' | 'Ą' => 'A',
            'ć' | 'Ć' => 'C',
            'ę' | 'Ę' => 'E',
            'ł' | 'Ł' => 'L',
            'ń' | 'Ń' => 'N',
            'ó' | 'Ó' => 'O',
            'ś' | 'Ś' => 'S',
            'ź' | 'Ź' | 'ż' | 'Ż' => 'Z',
            c if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' => c,
            ' ' => '_',
            _ => '_',
        })
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let s = s.trim_matches('_').to_string();
    if s.is_empty() {
        fallback.to_string()
    } else if s.len() > 32 {
        s[..32].to_string()
    } else {
        s
    }
}

/// Sprawdza, czy formatka ma WYŁĄCZNIE otwory pionowe (jak front pod zawiasy — brak otworów bocznych/Lamello/Cabineo).
fn is_vertical_drills_only_part(part: &NestInputPart, opts: &CixExportOptions) -> bool {
    // Jeśli formatka pochodzi ze STEP i ma przypisaną trasę (auto lub ręcznie nadpisaną),
    // to etykieta trasy jest jedynym źródłem prawdy dla generowania B_GEO w CIX.
    if let Some(route) = part.route {
        return route == MachiningRoute::NestingDrill;
    }
    let mut has_vertical = false;
    for ent in &part.scene.entities {
        let layer = ent.layer();
        if is_layer_prefix(layer, &opts.layer_wiercenie_bok)
            || is_layer_prefix(layer, &opts.layer_lamello_bok)
            || is_layer_prefix(layer, &opts.layer_lamello_pow)
            || is_layer_prefix(layer, &opts.layer_cabineo)
        {
            return false;
        }
        if is_layer_prefix(layer, &opts.layer_wiercenie) {
            if matches!(ent, DxfEntity::Circle { .. }) {
                has_vertical = true;
            }
        }
    }
    has_vertical
}

fn format_drill_op_id(dia_mm: f64, depth_mm: f64, through: bool) -> String {
    let d_str = fmt_num(dia_mm);
    if through {
        format!("FI{d_str}_PRZELOT")
    } else {
        format!("FI{d_str}_G{}", fmt_num(depth_mm))
    }
}

/// Buduje pełną listę operacji CIX (wiercenia, rowki, rozkrój) + geometrie pomocnicze i ostrzeżenia dla arkusza.
pub fn extract_sheet_cix_ops(
    sheet: &NestedSheet,
    inputs: &[NestInputPart],
    plan: &CixSheetPlan,
    opts: &CixExportOptions,
) -> CixSheetOpsSummary {
    let parts_map: HashMap<u64, &NestInputPart> = inputs.iter().map(|p| (p.part_id, p)).collect();

    let thickness_mm = sheet
        .placed
        .iter()
        .filter_map(|inst| parts_map.get(&inst.part_id).map(|p| p.thickness))
        .find(|&t| t > 0.5)
        .unwrap_or(18.0);

    // Wykryj wzorzec kodów formatek z całej puli nazw na arkuszu (np. `SZ-04-44`, `S14_P15`, `03-01`)
    let all_names: Vec<&str> = if !inputs.is_empty() {
        inputs.iter().map(|p| p.name.as_str()).collect()
    } else {
        plan.steps.iter().map(|s| s.name.as_str()).collect()
    };
    let code_pattern = detect_batch_code_pattern(&all_names);

    let mut summary = CixSheetOpsSummary {
        thickness_mm,
        ..Default::default()
    };
    let cutout_tool = opts.active_cutout_tool();

    // 1. Otwory wiercone (`B_GEO` dla formatek tylko-pionowych, sama geometrię `GEO` dla pozostałych) oraz rowki/wycięcia
    for step in &plan.steps {
        let Some(inst) = sheet.placed.get(step.inst_idx) else {
            continue;
        };
        let Some(part) = parts_map.get(&inst.part_id) else {
            continue;
        };
        let vertical_only = is_vertical_drills_only_part(part, opts);
        let rot_rad = inst.rotation_deg.to_radians();

        for ent in &part.scene.entities {
            let layer = ent.layer();
            let transformed = transform_dxf_entity_ex(ent, inst.reflected, rot_rad, inst.tx, inst.ty);

            // A2) Otwory poziome / boczne (`WIERCENIE_BOK`) — wyłącznie geometria pomocnicza GEO dla orientacji
            if is_layer_prefix(layer, &opts.layer_wiercenie_bok) {
                match &transformed {
                    DxfEntity::ClosedPolyline { vertices, .. } => {
                        let pts = tessellate_dxf_polyline(vertices, 6.0);
                        if pts.len() >= 3 {
                            summary
                                .ref_geoms
                                .push(CixRefGeom::ClosedPolyline { points: pts });
                        }
                    }
                    DxfEntity::OpenPolyline { vertices, .. } => {
                        let pts = tessellate_dxf_polyline(vertices, 6.0);
                        if pts.len() >= 2 {
                            summary
                                .ref_geoms
                                .push(CixRefGeom::OpenPolyline { points: pts });
                        }
                    }
                    DxfEntity::Circle { cx, cy, radius, .. } if *radius > 0.05 => {
                        summary.ref_geoms.push(CixRefGeom::Circle {
                            cx: *cx,
                            cy: *cy,
                            radius: *radius,
                        });
                    }
                    _ => {}
                }
                continue;
            }

            // A) Otwory pionowe na warstwie WIERCENIE* (z wyłączeniem WIERCENIE_BOK!)
            if is_layer_prefix(layer, &opts.layer_wiercenie)
                && !is_layer_prefix(layer, &opts.layer_wiercenie_bok)
            {
                if let DxfEntity::Circle { cx, cy, radius, .. } = transformed {
                    let dia = radius * 2.0;
                    let parsed_dp = parse_depth_from_layer(layer);
                    let (through, depth_mm) = match parsed_dp {
                        Some(dp) if dp < thickness_mm - 0.1 => (false, dp),
                        _ => (true, 0.0),
                    };
                    let marked_for_nesting = entity_matches_nesting_cutout_bbox(part, ent);
                    let drill_in_nesting = vertical_only || marked_for_nesting;
                    if through && dia > 14.05 {
                        // Przelotowe otwory > Ø14 mm w nestingu frezujemy frezem rozkrojowym zamiast wiercić puszkowo.
                        if drill_in_nesting && !transformed.is_dashed() {
                            let verts = make_circle_dxf_vertices(cx, cy, radius);
                            let poly = tessellate_dxf_polyline(&verts, 6.0);
                            if poly.len() >= 3 {
                                summary.inner_cutouts.push(CixInnerCutoutOp {
                                    op_id: format!("FI{}_FREZ", fmt_num(dia)),
                                    part_name: inst.name.clone(),
                                    layer: layer.to_string(),
                                    cw_points: ensure_cw_loop(poly),
                                    tnm: cutout_tool.tnm.clone(),
                                    dp: cutout_tool.dp,
                                });
                            }
                        } else {
                            summary.ref_geoms.push(CixRefGeom::Circle { cx, cy, radius });
                        }
                        continue;
                    }
                    if opts.export_drills && drill_in_nesting {
                        if let Some(drill) = find_drill_for_dia(&opts.drills, dia) {
                            summary.drills.push(CixDrillOp {
                                op_id: format_drill_op_id(dia, depth_mm, through),
                                part_name: inst.name.clone(),
                                x: cx,
                                y: cy,
                                dia_mm: dia,
                                depth_mm,
                                through,
                                tnm: drill.tnm.clone(),
                                ios: drill.ios,
                                wsp: drill.wsp,
                            });
                        } else {
                            // Brak pasującego wiertła -> rysujemy jako samą geometrię GEO + ostrzeżenie
                            summary.ref_geoms.push(CixRefGeom::Circle { cx, cy, radius });
                            summary.warnings.push(format!(
                                "Brak wiertła Ø{:.1} mm w tabeli Biesse (formatka '{}', warstwa '{}') — zapisano jako samą geometrię GEO",
                                dia, inst.name, layer
                            ));
                        }
                    } else {
                        // Formatka z otworami bocznymi / Lamello (idzie na wiertarkę) lub wyłączone wiercenia:
                        // zapisujemy wyłącznie czystą geometrię GEO bez operacji B_GEO
                        summary.ref_geoms.push(CixRefGeom::Circle { cx, cy, radius });
                    }
                }
                continue;
            }

            // C) Otwarte linie podglądu dla `ContourCut` przypisanych na Wiertarkę (`FREZOWANIE_WIERTARKA`) — sama geometria GEO bez ROUTG
            if is_layer_prefix(layer, crate::dxf_writer::LAYER_FREZOWANIE_WIERTARKA) {
                if let DxfEntity::OpenPolyline { vertices, .. } = &transformed {
                    let pts = tessellate_dxf_polyline(vertices, 6.0);
                    if pts.len() >= 2 {
                        summary.ref_geoms.push(CixRefGeom::OpenPolyline { points: pts });
                    }
                }
                continue;
            }

            // D) Operacje dezaktywowane (`DEZAKTYWOWANE`) — wyłącznie geometria pomocnicza GEO (bez B_GEO / ROUTG / ostrzeżeń)
            if is_layer_prefix(layer, crate::dxf_writer::LAYER_DEZAKTYWOWANE) {
                match &transformed {
                    DxfEntity::Circle { cx, cy, radius, .. } if *radius > 0.05 => {
                        summary.ref_geoms.push(CixRefGeom::Circle {
                            cx: *cx,
                            cy: *cy,
                            radius: *radius,
                        });
                    }
                    DxfEntity::ClosedPolyline { vertices, .. } => {
                        let pts = tessellate_dxf_polyline(vertices, 6.0);
                        if pts.len() >= 3 {
                            summary.ref_geoms.push(CixRefGeom::ClosedPolyline { points: pts });
                        }
                    }
                    DxfEntity::OpenPolyline { vertices, .. } => {
                        let pts = tessellate_dxf_polyline(vertices, 6.0);
                        if pts.len() >= 2 {
                            summary.ref_geoms.push(CixRefGeom::OpenPolyline { points: pts });
                        }
                    }
                    _ => {}
                }
                continue;
            }

            // B) Rowki / frezowania wewnętrzne: zamknięte polilinie oraz okręgi na NUTOWANIE* / FREZOWANIE*
            if is_layer_prefix(layer, &opts.layer_nutowanie)
                || is_layer_prefix(layer, &opts.layer_frezowanie)
            {
                let (circle_dia_opt, poly_opt): (Option<f64>, Option<Vec<[f64; 2]>>) =
                    match &transformed {
                        DxfEntity::ClosedPolyline { vertices, .. } => {
                            let p = tessellate_dxf_polyline(vertices, 6.0);
                            (None, (p.len() >= 3).then_some(p))
                        }
                        DxfEntity::Circle { cx, cy, radius, .. } if *radius > 0.05 => {
                            let verts = make_circle_dxf_vertices(*cx, *cy, *radius);
                            let p = tessellate_dxf_polyline(&verts, 6.0);
                            (Some(*radius * 2.0), (p.len() >= 3).then_some(p))
                        }
                        _ => (None, None),
                    };

                if let Some(poly) = poly_opt {
                    let cw = ensure_cw_loop(poly);
                    let is_nut = is_layer_prefix(layer, &opts.layer_nutowanie);
                    let parsed_dp = parse_depth_from_layer(layer);
                    let is_blind = is_nut
                        || parsed_dp.is_some_and(|dp| dp < thickness_mm - 0.1)
                        || transformed.is_dashed();
                    if is_blind {
                        if !transformed.is_dashed() && opts.export_grooves {
                            let dp = parsed_dp
                                .unwrap_or_else(|| (thickness_mm * 0.5).clamp(4.0, 12.0));
                            let cw_final = if circle_dia_opt.is_none() {
                                extend_blind_groove_past_part_edges(
                                    &cw,
                                    &inst.transformed_contour,
                                    BLIND_GROOVE_EDGE_EXTENSION_MM,
                                )
                            } else {
                                cw
                            };
                            summary.grooves.push(CixGrooveOp {
                                part_name: inst.name.clone(),
                                layer: layer.to_string(),
                                cw_points: ensure_cw_loop(cw_final),
                                depth_mm: dp,
                                tnm: opts.groove_tnm.clone(),
                            });
                        } else {
                            summary.ref_geoms.push(CixRefGeom::ClosedPolyline { points: cw });
                        }
                    } else {
                        let marked_for_nesting = entity_matches_nesting_cutout_bbox(part, ent);
                        let cut_in_nesting =
                            part.route != Some(MachiningRoute::DrillMachine) || marked_for_nesting;
                        let cutter_fits = circle_dia_opt.is_none_or(|d| d > 12.05);
                        if cut_in_nesting && cutter_fits {
                            let op_id = match circle_dia_opt {
                                Some(d) => format!("FI{}_FREZ", fmt_num(d)),
                                None => "WYCIECIE".to_string(),
                            };
                            summary.inner_cutouts.push(CixInnerCutoutOp {
                                op_id,
                                part_name: inst.name.clone(),
                                layer: layer.to_string(),
                                cw_points: cw,
                                tnm: cutout_tool.tnm.clone(),
                                dp: cutout_tool.dp,
                            });
                        } else {
                            if let Some(d) = circle_dia_opt {
                                if cut_in_nesting && d <= 12.05 {
                                    summary.warnings.push(format!(
                                        "Otwór Ø{:.1} mm na warstwie '{}' jest mniejszy od frezu Ø12 — zapisano jako GEO (formatka '{}')",
                                        d, layer, inst.name
                                    ));
                                }
                            }
                            summary.ref_geoms.push(CixRefGeom::ClosedPolyline { points: cw });
                        }
                    }
                }
            }
        }
    }

    group_and_order_drills(&mut summary.drills);
    group_and_order_grooves(&mut summary.grooves);
    order_inner_cutouts(&mut summary.inner_cutouts);

    // 2. Rozkrój zewnętrzny (ROUTG CRC=6 CCW) w dokładnej kolejności z planu ILS; ID = sam kod formatki
    for (order_idx, step) in plan.steps.iter().enumerate() {
        if step.lead_in.path_pts.len() >= 4 {
            let extracted = code_pattern.extract(&step.name);
            let part_code = sanitize_cix_id(&extracted, &format!("FREZ_{}", order_idx + 1));
            summary.cutouts.push(CixCutoutOp {
                order_idx: order_idx + 1,
                inst_idx: step.inst_idx,
                part_code,
                part_name: step.name.clone(),
                ccw_path: step.lead_in.path_pts.clone(),
                tnm: cutout_tool.tnm.clone(),
                dp: cutout_tool.dp,
            });
        }
    }

    summary
}

/// Domyślne przedłużenie nieprzelotowego rowka / kieszeni w CIX poza krawędź formatki (połowa kerfu 14 mm).
const BLIND_GROOVE_EDGE_EXTENSION_MM: f64 = 7.0;

fn point_to_segment_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-9 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    let qx = a[0] + t * dx;
    let qy = a[1] + t * dy;
    (p[0] - qx).hypot(p[1] - qy)
}

/// Przedłuża o `ext_mm` na zewnątrz krawędzie nieprzelotowego rowka / kieszeni,
/// które stykają się z obrysem zewnętrznym formatki `part_contour`.
/// Działa dla dowolnego kąta obrotu formatki na płycie (rowek przelotowy na 2 końcach,
/// kieszeń pod profil otwarta z 1 strony, wręg narożny). Kieszenie wewnętrzne pozostają bez zmian.
fn extend_blind_groove_past_part_edges(
    groove_pts: &[[f64; 2]],
    part_contour: &[[f64; 2]],
    ext_mm: f64,
) -> Vec<[f64; 2]> {
    let gn = groove_pts.len();
    let pn = part_contour.len();
    if gn < 3 || pn < 3 || ext_mm <= 1e-4 {
        return groove_pts.to_vec();
    }

    let part_area = polygon_signed_area(part_contour);
    if part_area.abs() < 1e-3 {
        return groove_pts.to_vec();
    }
    // Dla konturu CCW (area > 0) normalna zewnętrzna krawędzi (dx, dy) to (dy, -dx);
    // dla CW (area < 0) to (-dy, dx).
    let out_sign = if part_area > 0.0 { 1.0_f64 } else { -1.0_f64 };

    let mut part_edges: Vec<([f64; 2], [f64; 2], [f64; 2])> = Vec::with_capacity(pn);
    for i in 0..pn {
        let p0 = part_contour[i];
        let p1 = part_contour[(i + 1) % pn];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = dx.hypot(dy);
        if len < 0.5 {
            continue;
        }
        let nx = out_sign * (dy / len);
        let ny = out_sign * (-dx / len);
        part_edges.push((p0, p1, [nx, ny]));
    }
    if part_edges.is_empty() {
        return groove_pts.to_vec();
    }

    let tol = 1.0_f64;
    let mut vert_normals: Vec<Vec<[f64; 2]>> = vec![Vec::new(); gn];

    for i in 0..gn {
        let j = (i + 1) % gn;
        let a = groove_pts[i];
        let b = groove_pts[j];
        if (b[0] - a[0]).hypot(b[1] - a[1]) < 0.5 {
            continue;
        }
        for &(p0, p1, out_n) in &part_edges {
            if point_to_segment_dist(a, p0, p1) <= tol && point_to_segment_dist(b, p0, p1) <= tol {
                for &vi in &[i, j] {
                    let exists = vert_normals[vi]
                        .iter()
                        .any(|n| n[0] * out_n[0] + n[1] * out_n[1] > 0.98);
                    if !exists {
                        vert_normals[vi].push(out_n);
                    }
                }
                break;
            }
        }
    }

    groove_pts
        .iter()
        .enumerate()
        .map(|(i, &p)| {
            if vert_normals[i].is_empty() {
                p
            } else {
                let mut sx = 0.0_f64;
                let mut sy = 0.0_f64;
                for n in &vert_normals[i] {
                    sx += n[0] * ext_mm;
                    sy += n[1] * ext_mm;
                }
                [p[0] + sx, p[1] + sy]
            }
        })
        .collect()
}

/// Grupuje wiercenia `B_GEO` według tego samego wiertła (`tnm`), trybu przelotu i głębokości,
/// aby maszyna wykonała wszystkie otwory jednym wiertłem naraz bez ciągłej zmiany narzędzia na głowicy.
/// W obrębie każdej grupy otwory są układane metodą najbliższego sąsiada (najkrótszy przejazd).
fn group_and_order_drills(drills: &mut Vec<CixDrillOp>) {
    if drills.len() <= 1 {
        return;
    }

    #[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
    struct DrillGroupKey {
        dia_tenths: i64,
        tnm: String,
        through: bool,
        depth_tenths: i64,
    }

    let mut groups: std::collections::BTreeMap<DrillGroupKey, Vec<CixDrillOp>> =
        std::collections::BTreeMap::new();
    for op in drills.drain(..) {
        let key = DrillGroupKey {
            dia_tenths: (op.dia_mm * 10.0).round() as i64,
            tnm: op.tnm.clone(),
            through: op.through,
            depth_tenths: if op.through {
                0
            } else {
                (op.depth_mm * 10.0).round() as i64
            },
        };
        groups.entry(key).or_default().push(op);
    }

    let mut cur_pos = (0.0_f64, 0.0_f64);
    for (_key, mut ops) in groups {
        while !ops.is_empty() {
            let mut best_idx = 0usize;
            let mut best_d2 = f64::INFINITY;
            for (i, op) in ops.iter().enumerate() {
                let dx = op.x - cur_pos.0;
                let dy = op.y - cur_pos.1;
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_idx = i;
                }
            }
            let next = ops.swap_remove(best_idx);
            cur_pos = (next.x, next.y);
            drills.push(next);
        }
    }
}

/// Grupuje rowki / frezowania wewnętrzne (`ROUTG CRC=5`) według narzędzia i głębokości
/// oraz układa je metodą najbliższego sąsiada po punkcie początkowym pętli.
fn group_and_order_grooves(grooves: &mut Vec<CixGrooveOp>) {
    if grooves.len() <= 1 {
        return;
    }

    #[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
    struct GrooveGroupKey {
        tnm: String,
        depth_tenths: i64,
    }

    let mut groups: std::collections::BTreeMap<GrooveGroupKey, Vec<CixGrooveOp>> =
        std::collections::BTreeMap::new();
    for g in grooves.drain(..) {
        let key = GrooveGroupKey {
            tnm: g.tnm.clone(),
            depth_tenths: (g.depth_mm * 10.0).round() as i64,
        };
        groups.entry(key).or_default().push(g);
    }

    let mut cur_pos = (0.0_f64, 0.0_f64);
    for (_key, mut ops) in groups {
        while !ops.is_empty() {
            let mut best_idx = 0usize;
            let mut best_d2 = f64::INFINITY;
            for (i, g) in ops.iter().enumerate() {
                let p = g.cw_points.first().copied().unwrap_or([0.0, 0.0]);
                let dx = p[0] - cur_pos.0;
                let dy = p[1] - cur_pos.1;
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_idx = i;
                }
            }
            let next = ops.swap_remove(best_idx);
            if let Some(p) = next.cw_points.first().copied() {
                cur_pos = (p[0], p[1]);
            }
            grooves.push(next);
        }
    }
}

fn order_inner_cutouts(cutouts: &mut Vec<CixInnerCutoutOp>) {
    if cutouts.len() <= 1 {
        return;
    }
    let mut remaining = std::mem::take(cutouts);
    let mut cur_pos = (0.0_f64, 0.0_f64);
    while !remaining.is_empty() {
        let mut best_idx = 0usize;
        let mut best_d2 = f64::INFINITY;
        for (i, c) in remaining.iter().enumerate() {
            let p = c.cw_points.first().copied().unwrap_or([0.0, 0.0]);
            let dx = p[0] - cur_pos.0;
            let dy = p[1] - cur_pos.1;
            let d2 = dx * dx + dy * dy;
            if d2 < best_d2 {
                best_d2 = d2;
                best_idx = i;
            }
        }
        let next = remaining.swap_remove(best_idx);
        if let Some(p) = next.cw_points.first().copied() {
            cur_pos = (p[0], p[1]);
        }
        cutouts.push(next);
    }
}

fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{:.4}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Renderuje kompletny plik Biesse `.CIX` (`CID3 REL=5.0`) oraz zwraca jego podsumowanie operacji.
pub fn render_sheet_cix(
    sheet: &NestedSheet,
    inputs: &[NestInputPart],
    plan: &CixSheetPlan,
    opts: &CixExportOptions,
) -> (String, CixSheetOpsSummary) {
    let summary = extract_sheet_cix_ops(sheet, inputs, plan, opts);
    let mut out = String::with_capacity(16 * 1024);

    // 1. Nagłówek CID3 + MAINDATA (zgodny z bSolid TEST.cix)
    let _ = writeln!(out, "BEGIN ID CID3\r");
    let _ = writeln!(out, "\tREL=5.0\r");
    let _ = writeln!(out, "END ID\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "BEGIN MAINDATA\r");
    let _ = writeln!(out, "\t'xml':<?xml version=\"1.0\" encoding=\"utf-8\" ?>\r");
    let _ = writeln!(out, "\t'xml':<!-- Created by NanxingConvertert for bSolid -->\r");
    let _ = writeln!(out, "\t'xml':<bSolid>\r");
    let _ = writeln!(out, "\t'xml':\t<Settings \r");
    let _ = writeln!(out, "\t'xml':\t\tMultiPanelEnabled=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\tMultiPanelOrigin=\"1\"\r");
    let _ = writeln!(out, "\t'xml':\t/>\r");
    let _ = writeln!(out, "\t'xml':\t<Panel>\r");
    let _ = writeln!(out, "\t'xml':\t\t<MachinePosition \r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXORIGIN=\"1\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXREFCORNER=\"1\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXOFFSETX=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXOFFSETY=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXOFFSETZ=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXROTX=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXROTY=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXROTZ=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXMIRRORX=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\t\tEXMIRRORY=\"0\"\r");
    let _ = writeln!(out, "\t'xml':\t\t/>\r");
    let _ = writeln!(out, "\t'xml':\t</Panel>\r");
    let _ = writeln!(out, "\t'xml':</bSolid>\r");
    let _ = writeln!(out, "\tLPX={}\r", fmt_num(sheet.sheet_length));
    let _ = writeln!(out, "\tLPY={}\r", fmt_num(sheet.sheet_width));
    let _ = writeln!(out, "\tLPZ={}\r", fmt_num(summary.thickness_mm));
    let _ = writeln!(out, "\tORLST=\"1\"\r");
    let _ = writeln!(out, "\tSIMMETRY=0\r");
    let _ = writeln!(out, "\tTLCHK=0\r");
    let _ = writeln!(out, "\tTOOLING=\"\"\r");
    let _ = writeln!(out, "\tCUSTSTR=\"\"\r");
    let _ = writeln!(out, "\tFCN=1\r");
    let _ = writeln!(out, "\tXCUT=0\r");
    let _ = writeln!(out, "\tYCUT=0\r");
    let _ = writeln!(out, "\tJIGTH=0\r");
    let _ = writeln!(out, "\tCKOP=0\r");
    let _ = writeln!(out, "\tUNIQUE=0\r");
    let _ = writeln!(out, "\tMATERIAL=\"\"\r");
    let _ = writeln!(out, "\tPUTLST=\"\"\r");
    let _ = writeln!(out, "\tOPPWKRS=0\r");
    let _ = writeln!(out, "\tUNICLAMP=0\r");
    let _ = writeln!(out, "\tWTPIANI=0\r");
    let _ = writeln!(out, "\tCOLLTOOL=0\r");
    let _ = writeln!(out, "\tCALCEDTH=0\r");
    let _ = writeln!(out, "\tENABLELABEL=0\r");
    let _ = writeln!(out, "\tLOCKWASTE=0\r");
    let _ = writeln!(out, "\tLOADEDGEOPT=0\r");
    let _ = writeln!(out, "\tITLTYPE=0\r");
    let _ = writeln!(out, "\tRUNPAV=0\r");
    let _ = writeln!(out, "\tFLIPEND=0\r");
    let _ = writeln!(out, "\tENABLEMACHLINKS=0\r");
    let _ = writeln!(out, "\tENABLEPURSUITS=0\r");
    let _ = writeln!(out, "\tENABLEFASTVERTBORINGS=0\r");
    let _ = writeln!(out, "\tFASTVERTBORINGSVALUE=0\r");
    let _ = writeln!(out, "END MAINDATA\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "BEGIN PUBLICVARS\r");
    let _ = writeln!(out, "END PUBLICVARS\r");

    let mut geo_seq = 1001u32;
    let mut drill_gids: Vec<String> = Vec::with_capacity(summary.drills.len());
    let mut groove_gids: Vec<String> = Vec::with_capacity(summary.grooves.len());
    let mut inner_cutout_gids: Vec<String> = Vec::with_capacity(summary.inner_cutouts.len());
    let mut cutout_gids: Vec<String> = Vec::with_capacity(summary.cutouts.len());

    // 2. Definicje geometrii (GEO) — wszystkie na SIDE=0, CRN="2"
    for d in &summary.drills {
        let gid = format!("G1001.{geo_seq}");
        geo_seq += 1;
        write_geo_header(&mut out, &gid);
        write_circle_macro(&mut out, d.x, d.y, d.dia_mm * 0.5);
        write_endpath(&mut out);
        drill_gids.push(gid);
    }

    for g in &summary.grooves {
        let gid = format!("G1001.{geo_seq}");
        geo_seq += 1;
        write_geo_header(&mut out, &gid);
        let mut closed = g.cw_points.clone();
        if let Some(&first) = closed.first() {
            closed.push(first);
        }
        write_polyline_path(&mut out, &closed);
        write_endpath(&mut out);
        groove_gids.push(gid);
    }

    // Geometrie pomocnicze bez operacji (np. otwory formatek idących na wiertarkę Nanxing)
    for rg in &summary.ref_geoms {
        let gid = format!("G1001.{geo_seq}");
        geo_seq += 1;
        write_geo_header(&mut out, &gid);
        match rg {
            CixRefGeom::Circle { cx, cy, radius } => {
                write_circle_macro(&mut out, *cx, *cy, *radius);
            }
            CixRefGeom::ClosedPolyline { points } => {
                let mut closed = points.clone();
                if let Some(&first) = closed.first() {
                    closed.push(first);
                }
                write_polyline_path(&mut out, &closed);
            }
            CixRefGeom::OpenPolyline { points } => {
                write_polyline_path(&mut out, points);
            }
        }
        write_endpath(&mut out);
    }

    for ic in &summary.inner_cutouts {
        let gid = format!("G1001.{geo_seq}");
        geo_seq += 1;
        write_geo_header(&mut out, &gid);
        let mut closed = ic.cw_points.clone();
        if let Some(&first) = closed.first() {
            closed.push(first);
        }
        write_polyline_path(&mut out, &closed);
        write_endpath(&mut out);
        inner_cutout_gids.push(gid);
    }

    for c in &summary.cutouts {
        let gid = format!("G1001.{geo_seq}");
        geo_seq += 1;
        write_geo_header(&mut out, &gid);
        write_polyline_path(&mut out, &c.ccw_path);
        write_endpath(&mut out);
        cutout_gids.push(gid);
    }

    // 3. Operacje obróbcze w kolejności: Wiercenia (B_GEO) -> Rowki (CRC=5) -> Rozkrój (CRC=6 wg kolejności ILS)
    for (d, gid) in summary.drills.iter().zip(drill_gids.iter()) {
        let _ = writeln!(out, "\r");
        let _ = writeln!(out, "\r");
        let _ = writeln!(out, "BEGIN MACRO\r");
        let _ = writeln!(out, "\tNAME=B_GEO\r");
        let _ = writeln!(out, "\tPARAM,NAME=LAY,VALUE=\"Layer 0\"\r");
        let _ = writeln!(out, "\tPARAM,NAME=ID,VALUE=\"{}\"\r", d.op_id);
        let _ = writeln!(out, "\tPARAM,NAME=GID,VALUE=\"{gid}\"\r");
        let _ = writeln!(out, "\tPARAM,NAME=SIL,VALUE=\"\"\r");
        let _ = writeln!(out, "\tPARAM,NAME=DP,VALUE={}\r", fmt_num(d.depth_mm));
        let _ = writeln!(out, "\tPARAM,NAME=TNM,VALUE=\"{}\"\r", d.tnm);
        let _ = writeln!(out, "\tPARAM,NAME=DIA,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=THR,VALUE={}\r", if d.through { 1 } else { 0 });
        let _ = writeln!(out, "\tPARAM,NAME=CKA,VALUE=3\r");
        let _ = writeln!(out, "\tPARAM,NAME=AZ,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=AR,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=OPT,VALUE=1\r");
        let _ = writeln!(out, "\tPARAM,NAME=RSP,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=IOS,VALUE={}\r", fmt_num(d.ios));
        let _ = writeln!(out, "\tPARAM,NAME=WSP,VALUE={}\r", fmt_num(d.wsp));
        let _ = writeln!(out, "\tPARAM,NAME=DDS,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=DSP,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=RMD,VALUE=1\r");
        let _ = writeln!(out, "\tPARAM,NAME=DQT,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=ERDW,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=DFW,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=TOS,VALUE=1\r");
        let _ = writeln!(out, "\tPARAM,NAME=VTR,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=TTP,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=SPI,VALUE=\"\"\r");
        let _ = writeln!(out, "\tPARAM,NAME=BFC,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=PRS,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=SHT,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=SHP,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=SHD,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=COPRES,VALUE=0\r");
        let _ = writeln!(out, "END MACRO\r");
    }

    for (g, gid) in summary.grooves.iter().zip(groove_gids.iter()) {
        let groove_tool = CixRouterTool {
            tnm: g.tnm.clone(),
            dp: g.depth_mm,
            rsp: opts.groove_rsp,
            wsp: opts.groove_wsp,
            ios: opts.groove_ios,
            dsp: opts.groove_ios,
            ims: opts.groove_ios,
            gin: 0.0,
            gou: 0.0,
        };
        write_routg(&mut out, "ROWKI", gid, 5, false, &groove_tool);
    }

    let cutout_tool = opts.active_cutout_tool();
    for (ic, gid) in summary.inner_cutouts.iter().zip(inner_cutout_gids.iter()) {
        write_routg(&mut out, &ic.op_id, gid, 5, true, cutout_tool);
    }

    for (c, gid) in summary.cutouts.iter().zip(cutout_gids.iter()) {
        write_routg(&mut out, &c.part_code, gid, 6, true, cutout_tool);
    }

    (out, summary)
}

fn write_geo_header(out: &mut String, gid: &str) {
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "BEGIN MACRO\r");
    let _ = writeln!(out, "\tNAME=GEO\r");
    let _ = writeln!(out, "\tPARAM,NAME=LAY,VALUE=\"Layer 0\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=ID,VALUE=\"{gid}\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=SIDE,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=CRN,VALUE=\"2\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=DP,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=RTY,VALUE=2\r");
    let _ = writeln!(out, "\tPARAM,NAME=NRP,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=DX,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=DY,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=RV,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=COW,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=CRC,VALUE=0\r");
    let _ = writeln!(out, "END MACRO\r");
}

fn write_circle_macro(out: &mut String, cx: f64, cy: f64, radius: f64) {
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "BEGIN MACRO\r");
    let _ = writeln!(out, "\tNAME=CIRCLE_CR\r");
    let _ = writeln!(out, "\tPARAM,NAME=LAY,VALUE=\"Layer 0\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=XC,VALUE={}\r", fmt_num(cx));
    let _ = writeln!(out, "\tPARAM,NAME=YC,VALUE={}\r", fmt_num(cy));
    let _ = writeln!(out, "\tPARAM,NAME=R,VALUE={}\r", fmt_num(radius));
    let _ = writeln!(out, "\tPARAM,NAME=AS,VALUE=90\r");
    let _ = writeln!(out, "\tPARAM,NAME=DIR,VALUE=2\r");
    let _ = writeln!(out, "\tPARAM,NAME=FD,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=SP,VALUE=0\r");
    let _ = writeln!(out, "END MACRO\r");
}

fn write_polyline_path(out: &mut String, pts: &[[f64; 2]]) {
    if pts.len() < 2 {
        return;
    }
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "BEGIN MACRO\r");
    let _ = writeln!(out, "\tNAME=START_POINT\r");
    let _ = writeln!(out, "\tPARAM,NAME=LAY,VALUE=\"Layer 0\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=X,VALUE={}\r", fmt_num(pts[0][0]));
    let _ = writeln!(out, "\tPARAM,NAME=Y,VALUE={}\r", fmt_num(pts[0][1]));
    let _ = writeln!(out, "END MACRO\r");

    for (idx, p) in pts.iter().skip(1).enumerate() {
        let _ = writeln!(out, "\r");
        let _ = writeln!(out, "\r");
        let _ = writeln!(out, "BEGIN MACRO\r");
        let _ = writeln!(out, "\tNAME=LINE_EP\r");
        let _ = writeln!(out, "\tPARAM,NAME=LAY,VALUE=\"Layer 0\"\r");
        let _ = writeln!(out, "\tPARAM,NAME=ID,VALUE={}\r", 100 + idx);
        let _ = writeln!(out, "\tPARAM,NAME=XE,VALUE={}\r", fmt_num(p[0]));
        let _ = writeln!(out, "\tPARAM,NAME=YE,VALUE={}\r", fmt_num(p[1]));
        let _ = writeln!(out, "\tPARAM,NAME=ZS,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=ZE,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=FD,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=SP,VALUE=0\r");
        let _ = writeln!(out, "\tPARAM,NAME=MVT,VALUE=0\r");
        let _ = writeln!(out, "END MACRO\r");
    }
}

fn write_endpath(out: &mut String) {
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "BEGIN MACRO\r");
    let _ = writeln!(out, "\tNAME=ENDPATH\r");
    let _ = writeln!(out, "END MACRO\r");
}

fn write_routg(
    out: &mut String,
    op_id: &str,
    gid: &str,
    crc: u8,
    through: bool,
    tool: &CixRouterTool,
) {
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "\r");
    let _ = writeln!(out, "BEGIN MACRO\r");
    let _ = writeln!(out, "\tNAME=ROUTG\r");
    let _ = writeln!(out, "\tPARAM,NAME=LAY,VALUE=\"Layer 0\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=ID,VALUE=\"{op_id}\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=GID,VALUE=\"{gid}\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=SIL,VALUE=\"\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=Z,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=DP,VALUE={}\r", fmt_num(tool.dp));
    let _ = writeln!(out, "\tPARAM,NAME=DIA,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=THR,VALUE={}\r", if through { 1 } else { 0 });
    let _ = writeln!(out, "\tPARAM,NAME=RV,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=CRC,VALUE={crc}\r");
    let _ = writeln!(out, "\tPARAM,NAME=CKA,VALUE=3\r");
    let _ = writeln!(out, "\tPARAM,NAME=AZ,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=AR,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=OPT,VALUE=1\r");
    let _ = writeln!(out, "\tPARAM,NAME=RSP,VALUE={}\r", fmt_num(tool.rsp));
    let _ = writeln!(out, "\tPARAM,NAME=IOS,VALUE={}\r", fmt_num(tool.ios));
    let _ = writeln!(out, "\tPARAM,NAME=WSP,VALUE={}\r", fmt_num(tool.wsp));
    let _ = writeln!(out, "\tPARAM,NAME=DSP,VALUE={}\r", fmt_num(tool.dsp));
    let _ = writeln!(out, "\tPARAM,NAME=IMS,VALUE={}\r", fmt_num(tool.ims));
    let _ = writeln!(out, "\tPARAM,NAME=VTR,VALUE=1\r");
    let _ = writeln!(out, "\tPARAM,NAME=DVR,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=INCSTP,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=OTR,VALUE=1\r");
    let _ = writeln!(out, "\tPARAM,NAME=SVR,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=COF,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=DOF,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=TIN,VALUE=4\r");
    let _ = writeln!(out, "\tPARAM,NAME=CIN,VALUE=1\r");
    let _ = writeln!(out, "\tPARAM,NAME=AIN,VALUE=45\r");
    let _ = writeln!(out, "\tPARAM,NAME=GIN,VALUE={}\r", fmt_num(tool.gin));
    let _ = writeln!(out, "\tPARAM,NAME=TLI,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=TQI,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=TBI,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=DIN,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=TOU,VALUE=4\r");
    let _ = writeln!(out, "\tPARAM,NAME=COU,VALUE=1\r");
    let _ = writeln!(out, "\tPARAM,NAME=AOU,VALUE=45\r");
    let _ = writeln!(out, "\tPARAM,NAME=GOU,VALUE={}\r", fmt_num(tool.gou));
    let _ = writeln!(out, "\tPARAM,NAME=TBO,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=TLO,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=TQO,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=DOU,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=PRP,VALUE=100\r");
    let _ = writeln!(out, "\tPARAM,NAME=SDS,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=SDSF,VALUE=2000\r");
    let _ = writeln!(out, "\tPARAM,NAME=UDT,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=TDT,VALUE=\"\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=DDT,VALUE=5\r");
    let _ = writeln!(out, "\tPARAM,NAME=SDT,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=IDT,VALUE=20\r");
    let _ = writeln!(out, "\tPARAM,NAME=FDT,VALUE=80\r");
    let _ = writeln!(out, "\tPARAM,NAME=RDT,VALUE=60\r");
    let _ = writeln!(out, "\tPARAM,NAME=CRR,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=GIP,VALUE=1\r");
    let _ = writeln!(out, "\tPARAM,NAME=OVM,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=SWI,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=BLW,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=TOS,VALUE=1\r");
    let _ = writeln!(out, "\tPARAM,NAME=TNM,VALUE=\"{}\"\r", tool.tnm);
    let _ = writeln!(out, "\tPARAM,NAME=TTP,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=SPI,VALUE=\"\"\r");
    let _ = writeln!(out, "\tPARAM,NAME=BFC,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=SHT,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=SHP,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=SHD,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=PRS,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=NEBS,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=ETB,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=FXD,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=FXDA,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=KDT,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=EML,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=CKT,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=ETG,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=ETGT,VALUE=0.1\r");
    let _ = writeln!(out, "\tPARAM,NAME=AJT,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=ION,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=LUBMNZ,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=LPR,VALUE=1\r");
    let _ = writeln!(out, "\tPARAM,NAME=LNG,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=ZS,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=ZE,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=RDIN,VALUE=0\r");
    let _ = writeln!(out, "\tPARAM,NAME=COPRES,VALUE=0\r");
    let _ = writeln!(out, "END MACRO\r");
    write_endpath(out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cix_planner::{
        CixPlannerConfig, PartCutClass, SheetCutOverrides, plan_sheet_cix_cut,
    };
    use crate::dxf_writer::{DxfScene, DxfVertex};
    use crate::model::{EdgeBanding, GrainDirection};
    use crate::nesting::NestedPartInstance;

    fn make_rect_part(
        part_id: u64,
        name: &str,
        w: f64,
        h: f64,
        entities: Vec<DxfEntity>,
    ) -> NestInputPart {
        NestInputPart {
            part_id,
            name: name.to_string(),
            material_group: "18mm".to_string(),
            length: w,
            width: h,
            thickness: 18.0,
            grain: GrainDirection::None,
            quantity: 1,
            outer_contour: vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
            inner_holes: Vec::new(),
            area_mm2: w * h,
            is_rectangular: true,
            has_slanted_edge: false,
            has_asymmetric_ops: false,
            mirror_override: None,
            finish_length: None,
            finish_width: None,
            allowance_count: 0,
            bevel_count: 0,
            rotation_90_override: None,
            edges: EdgeBanding::default(),
            banded_outline: Vec::new(),
            route: None,
            nesting_cutout_bboxes: Vec::new(),
            scene: DxfScene {
                width_x: w,
                height_y: h,
                layers: Vec::new(),
                entities,
            },
        }
    }

    fn place_rect(part_id: u64, name: &str, x: f64, y: f64, w: f64, h: f64) -> NestedPartInstance {
        NestedPartInstance {
            part_id,
            copy_index: 0,
            name: name.to_string(),
            reflected: false,
            rotation_deg: 0.0,
            tx: x,
            ty: y,
            transformed_contour: vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
            label_center: [x + w * 0.5, y + h * 0.5],
            bbox_w: w,
            bbox_h: h,
            area_mm2: w * h,
            paired_slant: false,
            inside_frame: false,
            frozen: false,
        }
    }

    #[test]
    fn plinth_uses_ccw_and_longest_final_segment() {
        let inputs = vec![
            make_rect_part(1, "Cokol", 2700.0, 100.0, vec![]),
            make_rect_part(2, "Bok", 1600.0, 600.0, vec![]),
            make_rect_part(3, "Drobnica", 200.0, 200.0, vec![]),
        ];
        let sheet = NestedSheet {
            sheet_index: 0,
            material_group: "18mm".to_string(),
            sheet_length: 2800.0,
            sheet_width: 2070.0,
            trim_mm: 10.0,
            placed: vec![
                place_rect(1, "Cokol", 20.0, 20.0, 2700.0, 100.0),
                place_rect(2, "Bok", 20.0, 140.0, 1600.0, 600.0),
                place_rect(3, "Drobnica", 1650.0, 140.0, 200.0, 200.0),
            ],
            used_area_mm2: 0.0,
            utilization_pct: 0.0,
            waste_m2: 0.0,
            paired_instances: 0,
            frame_nested_instances: 0,
            mirrored_instances: 0,
            stock_sheet_id: None,
            stock_sheet_name: None,
            sheet_contour: None,
            remnants: Vec::new(),
        };

        let cfg = CixPlannerConfig::default();
        let plan1 = plan_sheet_cix_cut(&sheet, &inputs, &cfg, &SheetCutOverrides::default());
        let plan2 = plan_sheet_cix_cut(&sheet, &inputs, &cfg, &SheetCutOverrides::default());
        assert_eq!(plan1.order, plan2.order, "ILS musi być deterministyczny");

        let plinth = plan1
            .steps
            .iter()
            .find(|s| s.class == PartCutClass::Plinth)
            .expect("Cokół powinien być sklasyfikowany jako Plinth");
        assert_eq!(plinth.lead_in.seg_lengths.len(), 5);
        assert!((plinth.lead_in.seg_lengths[0] - 100.0).abs() < 1e-3);
        assert!((plinth.lead_in.seg_lengths[4] - 2600.0).abs() < 1e-3);
        assert!(polygon_signed_area(&plinth.ccw_contour) > 0.0);
        assert_eq!(plan1.steps.last().unwrap().class, PartCutClass::Anchor);
    }

    #[test]
    fn cix_writer_uses_part_code_id_and_splits_vertical_only_vs_side_drilled_parts() {
        // 1) Front WYŁĄCZNIE z otworami pionowymi (Ø5 przelotowy + Ø35 GW14 + Ø12 nieznany)
        let front_entities = vec![
            DxfEntity::Circle {
                layer: "WIERCENIE".to_string(),
                color_aci: Some(4),
                linetype: None,
                cx: 50.0,
                cy: 50.0,
                radius: 2.5, // Ø5 przelotowe -> WNP-5X30, THR=1, DP=0, ID="FI5_PRZELOT"
            },
            DxfEntity::Circle {
                layer: "WIERCENIE GW14".to_string(),
                color_aci: Some(4),
                linetype: None,
                cx: 150.0,
                cy: 50.0,
                radius: 17.5, // Ø35 GW14 -> PUSZKI_35, THR=0, DP=14, ID="FI35_G14"
            },
            DxfEntity::Circle {
                layer: "WIERCENIE GW10".to_string(),
                color_aci: Some(4),
                linetype: None,
                cx: 200.0,
                cy: 50.0,
                radius: 6.0, // Ø12 -> brak wiertła -> sama GEO + ostrzeżenie
            },
            DxfEntity::ClosedPolyline {
                layer: "NUTOWANIE GN8".to_string(),
                color_aci: Some(5),
                linetype: None,
                vertices: vec![
                    DxfVertex::plain(20.0, 100.0),
                    DxfVertex::plain(300.0, 100.0),
                    DxfVertex::plain(300.0, 110.0),
                    DxfVertex::plain(20.0, 110.0),
                ],
            },
        ];

        // 2) Bok z otworem bocznym WIERCENIE_BOK (idzie na wiertarkę Nanxing) -> pionowy Ø8 tylko jako GEO, BEZ B_GEO!
        let bok_entities = vec![
            DxfEntity::Circle {
                layer: "WIERCENIE".to_string(),
                color_aci: Some(4),
                linetype: None,
                cx: 80.0,
                cy: 80.0,
                radius: 4.0, // Ø8 -> sama GEO (bo formatka ma WIERCENIE_BOK!)
            },
            DxfEntity::Circle {
                layer: "WIERCENIE_BOK".to_string(),
                color_aci: Some(3),
                linetype: None,
                cx: 0.0,
                cy: 50.0,
                radius: 4.0,
            },
        ];

        let inputs = vec![
            make_rect_part(1, "SZ-04-44_Front_500x300", 500.0, 300.0, front_entities),
            make_rect_part(2, "SZ-04-45_Bok_400x300", 400.0, 300.0, bok_entities),
        ];
        let sheet = NestedSheet {
            sheet_index: 0,
            material_group: "18mm".to_string(),
            sheet_length: 1000.0,
            sheet_width: 500.0,
            trim_mm: 10.0,
            placed: vec![
                place_rect(1, "SZ-04-44_Front_500x300", 20.0, 20.0, 500.0, 300.0),
                place_rect(2, "SZ-04-45_Bok_400x300", 540.0, 20.0, 400.0, 300.0),
            ],
            used_area_mm2: 0.0,
            utilization_pct: 0.0,
            waste_m2: 0.0,
            paired_instances: 0,
            frame_nested_instances: 0,
            mirrored_instances: 0,
            stock_sheet_id: None,
            stock_sheet_name: None,
            sheet_contour: None,
            remnants: Vec::new(),
        };

        let app_cfg = AppConfig::default();
        let planner_cfg = CixPlannerConfig::from_app_config(&app_cfg);
        let plan = plan_sheet_cix_cut(&sheet, &inputs, &planner_cfg, &SheetCutOverrides::default());
        let mut opts = CixExportOptions::from_app_config(&app_cfg);
        opts.export_drills = true;
        opts.export_grooves = true;
        let (cix, summary) = render_sheet_cix(&sheet, &inputs, &plan, &opts);

        // Tylko 2 wiercenia B_GEO (oba z Frontu: Ø5 przelot i Ø35 GW14), Ø8 z Boku NIE dostał B_GEO!
        assert_eq!(summary.drills.len(), 2);
        assert_eq!(summary.ref_geoms.len(), 3); // Ø12 nieznany z Frontu + Ø8 z Boku + poziomy otwór WIERCENIE_BOK jako czyste GEO
        assert_eq!(summary.grooves.len(), 1);
        assert_eq!(summary.cutouts.len(), 2);
        assert_eq!(summary.warnings.len(), 1);

        // Nazwy operacji B_GEO: średnica + głębokość/przelot
        assert!(cix.contains("PARAM,NAME=ID,VALUE=\"FI5_PRZELOT\""));
        assert!(cix.contains("PARAM,NAME=ID,VALUE=\"FI35_G14\""));
        assert!(cix.contains("PARAM,NAME=TNM,VALUE=\"WNP-5X30\""));
        assert!(cix.contains("PARAM,NAME=TNM,VALUE=\"PUSZKI_35\""));
        // Nazwy operacji ROUTG: czyste kody formatek!
        assert!(cix.contains("PARAM,NAME=ID,VALUE=\"SZ-04-44\""));
        assert!(cix.contains("PARAM,NAME=ID,VALUE=\"SZ-04-45\""));
        // Rowek CW, rozkrój CCW
        assert!(polygon_signed_area(&summary.grooves[0].cw_points) < 0.0);
        let cutout_loop = &summary.cutouts[0].ccw_path[..summary.cutouts[0].ccw_path.len() - 1];
        assert!(polygon_signed_area(cutout_loop) > 0.0);
    }

    #[test]
    fn cix_writer_groups_same_drills_together_across_parts() {
        let make_front = || {
            vec![
                DxfEntity::Circle {
                    layer: "WIERCENIE".to_string(),
                    color_aci: Some(4),
                    linetype: None,
                    cx: 40.0,
                    cy: 40.0,
                    radius: 2.5, // Ø5
                },
                DxfEntity::Circle {
                    layer: "WIERCENIE GW14".to_string(),
                    color_aci: Some(4),
                    linetype: None,
                    cx: 120.0,
                    cy: 40.0,
                    radius: 17.5, // Ø35
                },
            ]
        };

        let inputs = vec![
            make_rect_part(1, "F1_Front_A", 300.0, 200.0, make_front()),
            make_rect_part(2, "F2_Front_B", 300.0, 200.0, make_front()),
            make_rect_part(3, "F3_Front_C", 300.0, 200.0, make_front()),
        ];
        let sheet = NestedSheet {
            sheet_index: 0,
            material_group: "18mm".to_string(),
            sheet_length: 1200.0,
            sheet_width: 400.0,
            trim_mm: 10.0,
            placed: vec![
                place_rect(1, "F1_Front_A", 20.0, 20.0, 300.0, 200.0),
                place_rect(2, "F2_Front_B", 340.0, 20.0, 300.0, 200.0),
                place_rect(3, "F3_Front_C", 660.0, 20.0, 300.0, 200.0),
            ],
            used_area_mm2: 0.0,
            utilization_pct: 0.0,
            waste_m2: 0.0,
            paired_instances: 0,
            frame_nested_instances: 0,
            mirrored_instances: 0,
            stock_sheet_id: None,
            stock_sheet_name: None,
            sheet_contour: None,
            remnants: Vec::new(),
        };

        let app_cfg = AppConfig::default();
        let planner_cfg = CixPlannerConfig::from_app_config(&app_cfg);
        let plan = plan_sheet_cix_cut(&sheet, &inputs, &planner_cfg, &SheetCutOverrides::default());
        let mut opts = CixExportOptions::from_app_config(&app_cfg);
        opts.export_drills = true;
        let (_cix, summary) = render_sheet_cix(&sheet, &inputs, &plan, &opts);

        assert_eq!(summary.drills.len(), 6);
        // Pierwsze 3 wiercenia muszą być tym samym narzędziem (Ø5 -> WNP-5X30), a kolejne 3 drugim (Ø35 -> PUSZKI_35)
        assert!(summary.drills[..3].iter().all(|d| d.op_id == "FI5_PRZELOT"));
        assert!(summary.drills[3..].iter().all(|d| d.op_id == "FI35_G14"));
    }

    #[test]
    fn cix_writer_routes_through_holes_over_14mm_and_informative_cutouts_as_inner_routg() {
        // 1) Część NestingDrill: przelotowy Ø35 na FREZOWANIE (albo WIERCENIE) -> ROUTG FI35_FREZ, a nie B_GEO PUSZKI_35;
        //    ślepy Ø35 GW14 nadal idzie jako B_GEO FI35_G14.
        let mut p_nest = make_rect_part(
            1,
            "S1_01_Panel",
            500.0,
            300.0,
            vec![
                DxfEntity::Circle {
                    layer: "FREZOWANIE".to_string(),
                    color_aci: Some(2),
                    linetype: None,
                    cx: 150.0,
                    cy: 150.0,
                    radius: 17.5, // Ø35 przelotowy
                },
                DxfEntity::Circle {
                    layer: "WIERCENIE".to_string(),
                    color_aci: Some(4),
                    linetype: None,
                    cx: 250.0,
                    cy: 150.0,
                    radius: 10.0, // Ø20 przelotowy > 14 mm na WIERCENIE
                },
                DxfEntity::Circle {
                    layer: "WIERCENIE GW14".to_string(),
                    color_aci: Some(4),
                    linetype: None,
                    cx: 350.0,
                    cy: 150.0,
                    radius: 17.5, // Ø35 ślepy
                },
            ],
        );
        p_nest.route = Some(MachiningRoute::NestingDrill);

        // 2) Część DrillMachine (jedzie na Wiertarkę): ma dwa wycięcia Ø60 na FREZOWANIE —
        //    jedno oznaczone jako „Wytnij w Nestingu” (nesting_cutout_bboxes), drugie zwykłe (zostaje GEO).
        let mut p_drill = make_rect_part(
            2,
            "S1_02_Bok",
            400.0,
            300.0,
            vec![
                DxfEntity::Circle {
                    layer: "FREZOWANIE".to_string(),
                    color_aci: Some(2),
                    linetype: None,
                    cx: 100.0,
                    cy: 150.0,
                    radius: 30.0, // Ø60 oznaczony informative_only -> wycina Nesting
                },
                DxfEntity::Circle {
                    layer: "FREZOWANIE".to_string(),
                    color_aci: Some(2),
                    linetype: None,
                    cx: 280.0,
                    cy: 150.0,
                    radius: 30.0, // Ø60 dla Wiertarki -> sama GEO
                },
            ],
        );
        p_drill.route = Some(MachiningRoute::DrillMachine);
        p_drill.nesting_cutout_bboxes = vec![[70.0, 120.0, 130.0, 180.0]];

        let inputs = vec![p_nest, p_drill];
        let sheet = NestedSheet {
            sheet_index: 0,
            material_group: "18mm".to_string(),
            sheet_length: 1200.0,
            sheet_width: 500.0,
            trim_mm: 10.0,
            placed: vec![
                place_rect(1, "S1_01_Panel", 20.0, 20.0, 500.0, 300.0),
                place_rect(2, "S1_02_Bok", 540.0, 20.0, 400.0, 300.0),
            ],
            used_area_mm2: 0.0,
            utilization_pct: 0.0,
            waste_m2: 0.0,
            paired_instances: 0,
            frame_nested_instances: 0,
            mirrored_instances: 0,
            stock_sheet_id: None,
            stock_sheet_name: None,
            sheet_contour: None,
            remnants: Vec::new(),
        };

        let app_cfg = AppConfig::default();
        let planner_cfg = CixPlannerConfig::from_app_config(&app_cfg);
        let plan = plan_sheet_cix_cut(&sheet, &inputs, &planner_cfg, &SheetCutOverrides::default());
        let mut opts = CixExportOptions::from_app_config(&app_cfg);
        opts.export_drills = true;
        let (cix, summary) = render_sheet_cix(&sheet, &inputs, &plan, &opts);

        assert_eq!(summary.drills.len(), 1);
        assert_eq!(summary.drills[0].op_id, "FI35_G14");
        assert_eq!(summary.inner_cutouts.len(), 3); // FI35_FREZ, FI20_FREZ, FI60_FREZ
        assert!(summary.inner_cutouts.iter().all(|ic| polygon_signed_area(&ic.cw_points) < 0.0));
        assert_eq!(summary.ref_geoms.len(), 1); // Drugi Ø60 na DrillMachine został jako GEO

        let pos_inner = cix.find("PARAM,NAME=ID,VALUE=\"FI35_FREZ\"").unwrap();
        let pos_outer = cix
            .find(&format!(
                "PARAM,NAME=ID,VALUE=\"{}\"",
                summary.cutouts[0].part_code
            ))
            .unwrap();
        assert!(pos_inner < pos_outer, "Wycięcia wewnętrzne muszą iść przed rozkrojem zewnętrznym");
        assert!(cix.contains("PARAM,NAME=ID,VALUE=\"FI20_FREZ\""));
        assert!(cix.contains("PARAM,NAME=ID,VALUE=\"FI60_FREZ\""));
    }

    #[test]
    fn frezowanie_wiertarka_open_polyline_exports_as_ref_geom_only() {
        let mut p = make_rect_part(
            1,
            "CC_DRILL",
            400.0,
            300.0,
            vec![DxfEntity::OpenPolyline {
                layer: "FREZOWANIE_WIERTARKA".to_string(),
                color_aci: Some(30),
                linetype: None,
                vertices: vec![DxfVertex::plain(0.0, 50.0), DxfVertex::plain(50.0, 0.0)],
            }],
        );
        p.route = Some(MachiningRoute::DrillMachine);
        let inputs = vec![p];
        let sheet = NestedSheet {
            sheet_index: 0,
            material_group: "18mm".to_string(),
            sheet_length: 1200.0,
            sheet_width: 500.0,
            trim_mm: 10.0,
            placed: vec![place_rect(1, "CC_DRILL", 10.0, 10.0, 400.0, 300.0)],
            used_area_mm2: 0.0,
            utilization_pct: 0.0,
            waste_m2: 0.0,
            paired_instances: 0,
            frame_nested_instances: 0,
            mirrored_instances: 0,
            stock_sheet_id: None,
            stock_sheet_name: None,
            sheet_contour: None,
            remnants: Vec::new(),
        };
        let app_cfg = AppConfig::default();
        let planner_cfg = CixPlannerConfig::from_app_config(&app_cfg);
        let plan = plan_sheet_cix_cut(&sheet, &inputs, &planner_cfg, &SheetCutOverrides::default());
        let opts = CixExportOptions::from_app_config(&app_cfg);
        let (_cix, summary) = render_sheet_cix(&sheet, &inputs, &plan, &opts);
        assert!(summary.inner_cutouts.is_empty());
        assert!(summary
            .ref_geoms
            .iter()
            .any(|g| matches!(g, CixRefGeom::OpenPolyline { points } if points.len() == 2)));
    }

    #[test]
    fn dezaktywowane_layer_exports_only_ref_geoms_without_ops() {
        let mut p = make_rect_part(
            1,
            "DIS_PART",
            400.0,
            300.0,
            vec![
                DxfEntity::Circle {
                    layer: crate::dxf_writer::LAYER_DEZAKTYWOWANE.to_string(),
                    color_aci: Some(8),
                    linetype: Some("DASHED"),
                    cx: 100.0,
                    cy: 100.0,
                    radius: 17.5,
                },
                DxfEntity::ClosedPolyline {
                    layer: crate::dxf_writer::LAYER_DEZAKTYWOWANE.to_string(),
                    color_aci: Some(8),
                    linetype: Some("DASHED"),
                    vertices: vec![
                        DxfVertex::plain(40.0, 40.0),
                        DxfVertex::plain(140.0, 40.0),
                        DxfVertex::plain(140.0, 60.0),
                        DxfVertex::plain(40.0, 60.0),
                    ],
                },
                DxfEntity::OpenPolyline {
                    layer: crate::dxf_writer::LAYER_DEZAKTYWOWANE.to_string(),
                    color_aci: Some(8),
                    linetype: Some("DASHED"),
                    vertices: vec![DxfVertex::plain(0.0, 50.0), DxfVertex::plain(50.0, 0.0)],
                },
            ],
        );
        p.route = Some(MachiningRoute::NestingDrill);
        let inputs = vec![p];
        let sheet = NestedSheet {
            sheet_index: 0,
            material_group: "18mm".to_string(),
            sheet_length: 1200.0,
            sheet_width: 500.0,
            trim_mm: 10.0,
            placed: vec![place_rect(1, "DIS_PART", 10.0, 10.0, 400.0, 300.0)],
            used_area_mm2: 0.0,
            utilization_pct: 0.0,
            waste_m2: 0.0,
            paired_instances: 0,
            frame_nested_instances: 0,
            mirrored_instances: 0,
            stock_sheet_id: None,
            stock_sheet_name: None,
            sheet_contour: None,
            remnants: Vec::new(),
        };
        let app_cfg = AppConfig::default();
        let planner_cfg = CixPlannerConfig::from_app_config(&app_cfg);
        let plan = plan_sheet_cix_cut(&sheet, &inputs, &planner_cfg, &SheetCutOverrides::default());
        let opts = CixExportOptions::from_app_config(&app_cfg);
        let (_cix, summary) = render_sheet_cix(&sheet, &inputs, &plan, &opts);

        assert!(summary.drills.is_empty(), "DEZAKTYWOWANE nie tworzy B_GEO");
        assert!(summary.grooves.is_empty(), "DEZAKTYWOWANE nie tworzy rowków");
        assert!(summary.inner_cutouts.is_empty(), "DEZAKTYWOWANE nie tworzy ROUTG wewnętrznych");
        assert!(summary.warnings.is_empty(), "DEZAKTYWOWANE nie generuje ostrzeżeń o brakujących wiertłach");
        assert_eq!(summary.ref_geoms.len(), 3, "Wszystkie 3 geometrie mają zostać jako GEO");
        assert!(summary.ref_geoms.iter().any(|g| matches!(g, CixRefGeom::Circle { .. })));
        assert!(summary.ref_geoms.iter().any(|g| matches!(g, CixRefGeom::ClosedPolyline { .. })));
        assert!(summary.ref_geoms.iter().any(|g| matches!(g, CixRefGeom::OpenPolyline { .. })));
    }

    #[test]
    fn blind_groove_touching_part_edges_extends_7mm_outward() {
        let part_ccw = vec![[100.0, 50.0], [800.0, 50.0], [800.0, 450.0], [100.0, 450.0]];

        // 1. Rowek od lewej do prawej krawędzi (700 mm) -> przedłużenie z obu stron o 7 mm
        let full_groove = vec![[100.0, 62.0], [100.0, 66.0], [800.0, 66.0], [800.0, 62.0]];
        let ext_full = extend_blind_groove_past_part_edges(&full_groove, &part_ccw, 7.0);
        let min_x = ext_full.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        let max_x = ext_full.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
        let min_y = ext_full.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        let max_y = ext_full.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
        assert!((min_x - 93.0).abs() < 1e-6);
        assert!((max_x - 807.0).abs() < 1e-6);
        assert!((min_y - 62.0).abs() < 1e-6);
        assert!((max_y - 66.0).abs() < 1e-6);

        // 2. Kieszeń otwarta tylko na lewej krawędzi -> przedłużona tylko w lewo o 7 mm
        let one_side = vec![[100.0, 100.0], [100.0, 116.0], [500.0, 116.0], [500.0, 100.0]];
        let ext_one = extend_blind_groove_past_part_edges(&one_side, &part_ccw, 7.0);
        let min_x1 = ext_one.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        let max_x1 = ext_one.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
        assert!((min_x1 - 93.0).abs() < 1e-6);
        assert!((max_x1 - 500.0).abs() < 1e-6);

        // 3. Wręg wzdłuż górnej krawędzi (styka się z lewą, górną i prawą krawędzią)
        let rabbet = vec![[100.0, 440.0], [100.0, 450.0], [800.0, 450.0], [800.0, 440.0]];
        let ext_rab = extend_blind_groove_past_part_edges(&rabbet, &part_ccw, 7.0);
        let r_min_x = ext_rab.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        let r_max_x = ext_rab.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
        let r_min_y = ext_rab.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        let r_max_y = ext_rab.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
        assert!((r_min_x - 93.0).abs() < 1e-6);
        assert!((r_max_x - 807.0).abs() < 1e-6);
        assert!((r_min_y - 440.0).abs() < 1e-6);
        assert!((r_max_y - 457.0).abs() < 1e-6);

        // 4. Wewnętrzna kieszeń (nie dotyka obrysu) -> bez zmian
        let interior = vec![[200.0, 150.0], [200.0, 200.0], [350.0, 200.0], [350.0, 150.0]];
        let ext_int = extend_blind_groove_past_part_edges(&interior, &part_ccw, 7.0);
        assert_eq!(ext_int, interior);
    }
}
