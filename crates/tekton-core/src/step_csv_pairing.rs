//! Moduł parowania, weryfikacji krzyżowej i wzbogacania danych **STEP ↔ CSV**.
//!
//! Kluczowe zasady:
//! 1. **Parowanie po kodzie formatki** (np. `SZ-01-02`, `SZ-01-18`, `PA-01-17`) z automatycznym
//!    rozpoznawaniem schematu CSV:
//!    - 17-kolumnowy schemat projektowy (`Kod`, `Pomieszczenie`, `Płyta`, `Grubość`, `Długość`,
//!      `Szerokość`, `Ilość`, `Oklejanie 1dł.`, `Oklejanie 2dł.`, `Oklejanie 1szer.`,
//!      `Oklejanie 2szer.`, `Opis`, `Numer szafki`, `Komentarz`, `m2`, `Słój`, `Nr elementu w PDF`),
//!    - 28-kolumnowy schemat ERP (`FORMATKA_WIOR`, `LPX/LPY/LPZ`, `Zakladka`, `Faktyczny_Material`,
//!      `Nr_Szafki`, `TRASA_CNC`, `Nazwa_Pliku`).
//! 2. **STEP ma wyższy priorytet**, ale CSV potwierdza wymiary i obrzeża:
//!    - dla każdej formatki STEP odgórnie uruchamiany jest generator kodów `2D2K` / `1D1K`
//!      (`crate::edge_code::format_edge_code`),
//!    - gdy STEP nie ma obrzeży, a CSV je deklaruje → uzupełnienie z CSV z flagą do sprawdzenia.
//! 3. **Naddatki (`NestingAllowance`)**:
//!    - formatka zachowuje wymiar docelowy ze STEP (dla wiertarki i dokumentacji),
//!    - jeśli CSV ma wymiar większy o naddatek (np. `+50 mm` na skosy lub sklejenie blatu),
//!      wykryty naddatek zapisywany jest jako plakietka i doliczany przy nestingu.

use serde::{Deserialize, Serialize};
use crate::code_pattern::normalize_equivalent_code;
use crate::csv_edges::{CsvEncoding, CsvTableDocument};
use crate::edge_code::{
    ClassifiedEdgeCounts, default_part_edge_templates, format_edge_code,
};
use crate::model::{EdgeBanding, GrainDirection, MachiningRoute, PanelProgram};
use std::collections::HashSet;
use std::path::Path;

/// Oznaczenie strony powierzchni dla płyt jednostronnych (np. płyta akrylowa: AKRYL z folią vs PLECY przeciwprężne).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfaceFace {
    /// Brak oznaczenia strony (zwykła płyta obustronna — bez efektów i bez linii warstwy w przekrojach).
    #[default]
    None,
    /// Górna widoczna strona to AKRYL (lico z folią ochronną), dolna to PLECY.
    AcrylicTop,
    /// Górna widoczna strona to PLECY (przeciwprężna), dolna to AKRYL.
    BackerTop,
}

impl SurfaceFace {
    pub fn cycle(self) -> Self {
        match self {
            Self::None => Self::AcrylicTop,
            Self::AcrylicTop => Self::BackerTop,
            Self::BackerTop => Self::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Brak",
            Self::AcrylicTop => "AKRYL (lico na górze)",
            Self::BackerTop => "PLECY (spód na górze)",
        }
    }
}

/// Ręcznie oznaczony skos krawędzi przez grubość (pozytywny = widoczny z góry, negatywny = pod spodem).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeBevel {
    /// Indeks odcinka `outline[seg_idx]` (gdy kontur ma ≥ 3 pkt), lub `None`.
    pub seg_idx: Option<usize>,
    /// Numer boku `1..=4` (`F1..F4`) lub `0` dla boku skośnego (`S1`…).
    pub face: u8,
    /// Kąt ścięcia do lica w stopniach (np. `45.0`, `52.9`, `71.5`).
    pub angle_deg: f64,
    /// `true` = skos pozytywny (lico górne krótsze — ścięta powierzchnia widoczna z góry),
    /// `false` = skos negatywny (lico dolne krótsze — ścięcie skierowane w dół).
    pub positive: bool,
    /// Czy przed dodaniem zacięcia krawędź miała obrzeże (jeśli tak, usunięcie zacięcia je przywróci).
    pub had_edge_band: bool,
}

impl EdgeBevel {
    /// Rzut poziomy ścięcia do wewnątrz formatki (mm) dla zadanej grubości `thickness_mm`.
    pub fn bevel_run_mm(&self, thickness_mm: f64) -> f64 {
        let ang = self.angle_deg.abs().clamp(1.0, 89.0).to_radians();
        let run = thickness_mm.max(1.0) / ang.tan();
        run.clamp(2.0, thickness_mm.max(1.0) * 4.0)
    }
}

/// Nakłada ręcznie dodane skosy (`EdgeBevel`) na przekroje boczne `PanelSideProfiles`,
/// dzięki czemu przekrój X–Z / Y–Z natychmiast pokazuje ściętą krawędź pod kątem i automatycznie się włącza.
pub fn apply_manual_bevels_to_profiles(
    mut profs: crate::step_parser::PanelSideProfiles,
    bevels: &[EdgeBevel],
    panel_l: f64,
    panel_w: f64,
) -> crate::step_parser::PanelSideProfiles {
    let t = profs.thickness.max(1.0);
    for b in bevels {
        let run = b.bevel_run_mm(t);
        match b.face {
            // F3 = X = max (lewy bok na ekranie)
            3 => {
                profs.xz.max_bevel_deg = Some(b.angle_deg);
                if b.positive {
                    profs.xz.top_max = (panel_l - run).max(0.0);
                    profs.xz.bot_max = panel_l;
                } else {
                    profs.xz.top_max = panel_l;
                    profs.xz.bot_max = (panel_l - run).max(0.0);
                }
            }
            // F4 = X = 0 (prawy bok na ekranie)
            4 => {
                profs.xz.min_bevel_deg = Some(b.angle_deg);
                if b.positive {
                    profs.xz.top_min = run.min(panel_l);
                    profs.xz.bot_min = 0.0;
                } else {
                    profs.xz.top_min = 0.0;
                    profs.xz.bot_min = run.min(panel_l);
                }
            }
            // F2 = Y = 0 (górny bok na ekranie)
            2 => {
                profs.yz.min_bevel_deg = Some(b.angle_deg);
                if b.positive {
                    profs.yz.top_min = run.min(panel_w);
                    profs.yz.bot_min = 0.0;
                } else {
                    profs.yz.top_min = 0.0;
                    profs.yz.bot_min = run.min(panel_w);
                }
            }
            // F1 = Y = max (dolny bok na ekranie)
            1 => {
                profs.yz.max_bevel_deg = Some(b.angle_deg);
                if b.positive {
                    profs.yz.top_max = (panel_w - run).max(0.0);
                    profs.yz.bot_max = panel_w;
                } else {
                    profs.yz.top_max = panel_w;
                    profs.yz.bot_max = (panel_w - run).max(0.0);
                }
            }
            _ => {}
        }
    }
    profs
}

/// Ręczny naddatek dodany przez operatora na wskazany bok formatki (prosty `F1..F4` lub skośny `S1`…).
/// Prostopadle powiększa formatkę z krawędzią równoległą do wskazanego boku.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeAllowance {
    /// Indeks odcinka `outline[seg_idx] -> outline[(seg_idx+1)%n]` (gdy dostępny kontur).
    pub seg_idx: Option<usize>,
    /// Numer boku `1..=4` dla boków osiowych (`F1..F4`) lub `0` dla boku skośnego (`S1`…).
    pub face: u8,
    /// Wielkość naddatku prostopadłego (mm), np. `50.0`.
    pub amount_mm: f64,
}

/// Listwa ochronna (domyślnie `100 × 250 mm`) dodana w kącie rozwartym przy skosie,
/// przedłużająca sąsiedni bok prosty (`F1..F4`), aby w okleinarce agregat obcinający
/// skaleczył ten pasek zamiast właściwej formatki.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlantStrip {
    /// Indeks odcinka skośnego w `outline`.
    pub seg_idx: usize,
    /// Numer skosu (1-based: `S1`, `S2`…).
    pub slant_no: usize,
    /// Sąsiedni bok prosty (`1..=4`), który listwa przedłuża (np. `3` → `LST-F3`).
    pub adj_face: u8,
    /// Szerokość listwy (mm, domyślnie `100.0`).
    pub width_mm: f64,
    /// Długość listwy przedłużającej bok (mm, domyślnie `250.0`).
    pub length_mm: f64,
    /// 4 narożniki trapezu listwy w układzie współrzędnych formatki `(x, y)` w mm.
    pub poly_mm: [[f64; 2]; 4],
}

/// Wyznacza 4-punktowy trapez listwy ochronnej (`LST-F{adj}`) w kącie rozwartym przy skosie `seg_idx`,
/// przedłużającej sąsiedni bok prosty o `length_mm` i szerokości `width_mm` (jak na rysunku `LST-F3 100×250`).
pub fn compute_obtuse_slant_strip(
    outline: &[crate::model::Point2],
    panel_l: f64,
    panel_w: f64,
    seg_idx: usize,
    slant_no: usize,
    width_mm: f64,
    length_mm: f64,
) -> Option<SlantStrip> {
    use crate::model::loop_signed_area_2d;
    let n = outline.len();
    if n < 3 || seg_idx >= n {
        return None;
    }
    let ccw = loop_signed_area_2d(outline) >= 0.0;
    let tol = 1.0_f64;

    let face_of = |a: crate::model::Point2, b: crate::model::Point2| -> u8 {
        if (a.y - panel_w).abs() < tol && (b.y - panel_w).abs() < tol {
            1
        } else if a.y.abs() < tol && b.y.abs() < tol {
            2
        } else if (a.x - panel_l).abs() < tol && (b.x - panel_l).abs() < tol {
            3
        } else if a.x.abs() < tol && b.x.abs() < tol {
            4
        } else {
            0
        }
    };

    let va = outline[seg_idx];
    let vb = outline[(seg_idx + 1) % n];
    let prev_v = outline[(seg_idx + n - 1) % n];
    let next_v = outline[(seg_idx + 2) % n];

    // Sprawdź oba końce skosu (va i vb) — wybierz koniec z kątem rozwartym (dot > 0 między wektorami od wierzchołka)
    // Dla wierzchołka V: e_adj to kierunek wzdłuż sąsiedniego boku W GŁĄB formatki od V, e_sl to kierunek wzdłuż skosu od V.
    // Kąt wewnętrzny > 90° <=> dot(e_adj, e_sl) < 0 (czyli u_out = -e_adj ma dot(u_out, e_sl) > 0).
    let make_candidate = |v: crate::model::Point2,
                          adj_other: crate::model::Point2,
                          sl_other: crate::model::Point2,
                          adj_a: crate::model::Point2,
                          adj_b: crate::model::Point2|
     -> Option<(f64, u8, [[f64; 2]; 4])> {
        let ax = adj_other.x - v.x;
        let ay = adj_other.y - v.y;
        let alen = ax.hypot(ay);
        let sx = sl_other.x - v.x;
        let sy = sl_other.y - v.y;
        let slen = sx.hypot(sy);
        if alen < 5.0 || slen < 5.0 {
            return None;
        }
        // Kierunek przedłużenia boku prostego POZA wierzchołek V
        let ux = -ax / alen;
        let uy = -ay / alen;
        // Kierunek wzdłuż skosu od V
        let sux = sx / slen;
        let suy = sy / slen;
        let dot_out_slant = ux * sux + uy * suy; // > 0 oznacza kąt rozwarty!

        // Normalna do boku sąsiedniego skierowana DO WNĘTRZA formatki
        let e_dx = adj_b.x - adj_a.x;
        let e_dy = adj_b.y - adj_a.y;
        let e_len = e_dx.hypot(e_dy).max(1e-6);
        let (n_out_x, n_out_y) = if ccw {
            (e_dy / e_len, -e_dx / e_len)
        } else {
            (-e_dy / e_len, e_dx / e_len)
        };
        let (nin_x, nin_y) = (-n_out_x, -n_out_y);

        // Punkt na skosie odległy o width_mm od linii przedłużanego boku
        let proj = sux * nin_x + suy * nin_y;
        if proj.abs() < 0.08 {
            return None;
        }
        let t_slant = (width_mm / proj).clamp(10.0, slen);
        let p0 = [v.x, v.y];
        let p3 = [v.x + sux * t_slant, v.y + suy * t_slant];
        // Długość przedłużenia wzdłuż boku: co najmniej length_mm (ale zawsze dłuższa niż rzut p3 na oś u)
        let p3_along_u = (p3[0] - v.x) * ux + (p3[1] - v.y) * uy;
        let eff_len = length_mm.max(p3_along_u + 20.0);
        let p1 = [v.x + ux * eff_len, v.y + uy * eff_len];
        let p2 = [p1[0] + nin_x * width_mm, p1[1] + nin_y * width_mm];

        let adj_f = face_of(adj_a, adj_b);
        Some((dot_out_slant, adj_f, [p0, p1, p2, p3]))
    };

    let c1 = make_candidate(va, prev_v, vb, prev_v, va);
    let c2 = make_candidate(vb, next_v, va, vb, next_v);

    let chosen = match (c1, c2) {
        (Some(a), Some(b)) => {
            if a.0 >= b.0 {
                a
            } else {
                b
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };

    Some(SlantStrip {
        seg_idx,
        slant_no,
        adj_face: chosen.1,
        width_mm,
        length_mm,
        poly_mm: chosen.2,
    })
}

/// Zwraca surowe przesunięte wierzchołki wielokąta (w tym samym układzie współrzędnych co `outline`,
/// BEZ normalizacji do `(0,0)`) — używane do rysowania ciągłego, połączonego na narożnikach naddatku.
pub fn compute_expanded_vertices_raw(
    outline: &[crate::model::Point2],
    length: f64,
    width: f64,
    allowances: &[EdgeAllowance],
) -> Vec<crate::model::Point2> {
    use crate::model::{Point2, loop_signed_area_2d};

    let base: Vec<Point2> = if outline.len() >= 3 {
        outline.to_vec()
    } else {
        vec![
            Point2::new(0.0, 0.0),
            Point2::new(length, 0.0),
            Point2::new(length, width),
            Point2::new(0.0, width),
        ]
    };

    if allowances.is_empty() {
        return base;
    }

    let n = base.len();
    let ccw = loop_signed_area_2d(&base) >= 0.0;
    let tol = 1.0_f64;

    let mut lines: Vec<((f64, f64), (f64, f64))> = Vec::with_capacity(n);
    for i in 0..n {
        let a = base[i];
        let b = base[(i + 1) % n];
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let len = dx.hypot(dy).max(1e-6);
        let ux = dx / len;
        let uy = dy / len;
        let (nx, ny) = if ccw { (uy, -ux) } else { (-uy, ux) };

        let face_of_seg: u8 = if (a.y - width).abs() < tol && (b.y - width).abs() < tol {
            1
        } else if a.y.abs() < tol && b.y.abs() < tol {
            2
        } else if (a.x - length).abs() < tol && (b.x - length).abs() < tol {
            3
        } else if a.x.abs() < tol && b.x.abs() < tol {
            4
        } else {
            0
        };

        let d = allowances
            .iter()
            .find(|al| {
                al.seg_idx == Some(i)
                    || (al.seg_idx.is_none() && al.face != 0 && al.face == face_of_seg)
                    || (al.face != 0 && al.face == face_of_seg)
            })
            .map(|al| al.amount_mm.max(0.0))
            .unwrap_or(0.0);

        lines.push(((a.x + nx * d, a.y + ny * d), (ux, uy)));
    }

    let mut shifted: Vec<Point2> = Vec::with_capacity(n);
    for i in 0..n {
        let (p1, u1) = lines[(i + n - 1) % n];
        let (p2, u2) = lines[i];
        let cross = u1.0 * u2.1 - u1.1 * u2.0;
        let (ix, iy) = if cross.abs() > 1e-6 {
            let rx = p2.0 - p1.0;
            let ry = p2.1 - p1.1;
            let t = (rx * u2.1 - ry * u2.0) / cross;
            (p1.0 + t * u1.0, p1.1 + t * u1.1)
        } else {
            p2
        };
        let mut pt = base[i];
        pt.x = ix;
        pt.y = iy;
        shifted.push(pt);
    }
    shifted
}

/// Rozszerza zamknięty kontur `outline` o prostopadłe naddatki `allowances` na wskazanych bokach
/// (z zachowaniem równoległości krawędzi zarówno dla boków prostych, jak i skośnych).
/// Zwraca `(nowy_kontur_znormalizowany_do_0_0, nowa_dlugosc, nowa_szerokosc, przesuniecie_x, przesuniecie_y)`.
pub fn expand_outline_with_edge_allowances(
    outline: &[crate::model::Point2],
    length: f64,
    width: f64,
    allowances: &[EdgeAllowance],
) -> (Vec<crate::model::Point2>, f64, f64, f64, f64) {
    let mut shifted = compute_expanded_vertices_raw(outline, length, width, allowances);
    if allowances.is_empty() {
        return (shifted, length, width, 0.0, 0.0);
    }

    let min_x = shifted.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let min_y = shifted.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let max_x = shifted.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let max_y = shifted.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);

    let shift_x = -min_x;
    let shift_y = -min_y;
    for pt in &mut shifted {
        pt.x += shift_x;
        pt.y += shift_y;
    }

    let new_l = (max_x - min_x).max(1.0);
    let new_w = (max_y - min_y).max(1.0);
    (shifted, new_l, new_w, shift_x, shift_y)
}

/// Naddatek rozkrojowy (np. zapas na skosy, sklejenie dwóch arkuszy w blat, docinanie na montażu).
/// Wymiar docelowy formatki w STEP pozostaje niezmieniony; naddatek jest prezentowany jako
/// plakietka i doliczany do gabarytu w trybie Nestingu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NestingAllowance {
    /// Naddatek dokładany do osi długości formatki (mm). `0.0` jeśli zapas jest już w bryle STEP.
    pub add_length_mm: f64,
    /// Naddatek dokładany do osi szerokości formatki (mm). `0.0` jeśli zapas jest już w bryle STEP.
    pub add_width_mm: f64,
    /// Krótki powód / typ naddatku (np. `"skos"`, `"blat / sklejenie"`, `"docinanie montażowe"`, `"zapas CSV"`).
    pub reason: String,
    /// `true`, gdy wymiar STEP jest już powiększony (równy CSV), a jedynie komentarz opisuje zapas.
    pub already_in_step: bool,
    /// `true` dla blatów klejonych (np. 2×18) — naddatek rysowany po obu przeciwległych stronach;
    /// `false` (domyślnie dla skosów / zapasu) — naddatek rysowany wyłącznie z lewej i/lub z dołu.
    pub both_sides: bool,
}

impl NestingAllowance {
    pub fn has_extra_mm(&self) -> bool {
        self.add_length_mm > 0.5 || self.add_width_mm > 0.5
    }

    pub fn badge_text(&self) -> String {
        if self.already_in_step && !self.has_extra_mm() {
            if self.reason.is_empty() {
                "Zapas w STEP".to_string()
            } else {
                format!("Zapas w STEP · {}", self.reason)
            }
        } else {
            let dims = match (self.add_length_mm > 0.5, self.add_width_mm > 0.5) {
                (true, true) => format!(
                    "+{}×+{} mm",
                    fmt_mm(self.add_length_mm),
                    fmt_mm(self.add_width_mm)
                ),
                (true, false) => format!("+{} mm", fmt_mm(self.add_length_mm)),
                (false, true) => format!("+{} mm", fmt_mm(self.add_width_mm)),
                (false, false) => "naddatek".to_string(),
            };
            if self.reason.is_empty() {
                format!("Naddatek {dims}")
            } else {
                format!("Naddatek {dims} · {}", self.reason)
            }
        }
    }
}

/// Metadane wzbogacone z CSV przypięte do `LoadedStepPanel`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepCsvEnrichment {
    pub code: Option<String>,
    pub description: Option<String>,
    pub cabinet_no: Option<String>,
    pub room: Option<String>,
    pub comment: Option<String>,
    pub pdf_item_no: Option<String>,
    pub qty: Option<usize>,
    pub edge_code: Option<String>,
    pub allowance: Option<NestingAllowance>,
}

/// Wykryty schemat pliku CSV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsvSchemaKind {
    /// 17-kolumnowy arkusz projektowy (`Kod`, `Płyta`, `Oklejanie 1dł..2szer`, `Opis`, `Komentarz`...).
    Project17Col,
    /// 28-kolumnowy arkusz ERP (`FORMATKA_WIOR`, `LPX/LPY/LPZ`, `Zakladka`, `Faktyczny_Material`...).
    Erp28Col,
    /// Inny format z nagłówkami dopasowanymi dynamicznie.
    Generic,
}

impl CsvSchemaKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Project17Col => "CSV projektowy (Kod / Płyta / Oklejanie 1dł..2szer)",
            Self::Erp28Col => "CSV ERP (28 kol. / Zakładka)",
            Self::Generic => "CSV ogólny (nagłówki dynamiczne)",
        }
    }
}

/// Status weryfikacji wymiarów L×W.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DimVerifyStatus {
    Ok,
    OkSwapped,
    Mismatch,
    NoCsvDims,
}

/// Status weryfikacji obrzeży STEP vs CSV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeVerifyStatus {
    /// STEP i CSV są zgodne (w tym oba = brak obrzeży).
    Confirmed,
    /// STEP i CSV różnią się — STEP ma priorytet, możliwa ręczna korekta.
    Mismatch,
    /// STEP nie posiadał metadanych obrzeży — uzupełniono z CSV (do sprawdzenia).
    CsvFallback,
    /// Brak danych o obrzeżach w CSV (użyto wyłącznie STEP).
    StepOnly,
}

/// Ogólny status wiersza parowania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingRowStatus {
    /// Pełna zgodność STEP ↔ CSV.
    Ok,
    /// Zgodność + wykryty naddatek do nestingu.
    Allowance,
    /// Rozbieżność wymiarów, grubości lub obrzeży, albo uzupełnienie obrzeży z CSV do sprawdzenia.
    Warning,
    /// Plik STEP bez pasującego wiersza w CSV.
    StepOnly,
    /// Wiersz CSV bez pasującego pliku STEP.
    CsvOnly,
}

/// Lekkie wejście panelu STEP przekazywane do silnika parowania.
#[derive(Clone, Copy)]
pub struct StepPanelInput<'a> {
    pub panel_idx: usize,
    pub file_stem: &'a str,
    pub dxf_program: &'a PanelProgram,
    pub edges: &'a EdgeBanding,
    pub route: MachiningRoute,
}

/// Wynik parowania pojedynczej pozycji (para STEP↔CSV, sam STEP lub sam CSV).
#[derive(Debug, Clone)]
pub struct PairingRowResult {
    pub status: PairingRowStatus,
    pub code: String,
    pub panel_idx: Option<usize>,
    pub file_stem: String,
    pub csv_row_idx: Option<usize>,

    // Dane STEP
    pub step_length: Option<f64>,
    pub step_width: Option<f64>,
    pub step_thickness: Option<f64>,
    pub step_edge_code: String,
    pub step_edge_counts: ClassifiedEdgeCounts,
    pub has_step_edges: bool,
    pub route: Option<MachiningRoute>,

    // Dane CSV
    pub csv_length: Option<f64>,
    pub csv_width: Option<f64>,
    pub csv_thickness: Option<f64>,
    pub csv_qty: Option<usize>,
    pub csv_material: String,
    pub csv_description: String,
    pub csv_cabinet: String,
    pub csv_room: String,
    pub csv_comment: String,
    pub csv_grain: GrainDirection,
    pub csv_pdf_no: String,
    pub csv_client: String,
    pub csv_order: String,
    pub csv_edge_display: String,
    pub csv_edge_long: usize,
    pub csv_edge_short: usize,
    pub csv_has_edge_info: bool,

    // Wynik weryfikacji
    pub dim_status: DimVerifyStatus,
    pub thk_mismatch: bool,
    pub edge_status: EdgeVerifyStatus,
    pub allowance: Option<NestingAllowance>,
    /// Syntetyczne obrzeża wyznaczone z CSV (dla `CsvFallback` lub ręcznego wyboru CSV przy konflikcie).
    pub csv_synthesized_edges: Option<EdgeBanding>,
    /// Czy użytkownik w oknie podsumowania zdecydował się użyć obrzeży z CSV zamiast STEP.
    pub use_csv_edges_override: bool,
    /// Odgórnie usunięto obrzeże z powodu wykrycia płyty HDF lub grubości ~3 mm.
    pub force_no_edges_hdf: bool,
    /// Automatycznie rozpoznana strona powierzchni (np. `AKRYL` -> górny widok jako `AcrylicTop`).
    pub detected_surface_face: Option<SurfaceFace>,
    /// Finalny wygenerowany kod obrzeży (`2D2K`, `1D0K`, `0D0K`, `BRAK`).
    pub resolved_edge_code: String,
    /// Krótki opis statusu do tabeli w oknie podsumowania.
    pub status_summary: String,
}

impl PairingRowResult {
    /// Zwraca finalny `EdgeBanding` do zapisania w `LoadedStepPanel` po kliknięciu „Zastosuj”.
    pub fn effective_edges_override(&self) -> Option<EdgeBanding> {
        if self.force_no_edges_hdf {
            Some(EdgeBanding::default())
        } else if self.edge_status == EdgeVerifyStatus::CsvFallback || self.use_csv_edges_override {
            self.csv_synthesized_edges.clone()
        } else {
            None
        }
    }
}

/// Pełny raport z uruchomienia parowania STEP ↔ CSV.
#[derive(Debug, Clone)]
pub struct StepCsvPairingReport {
    pub csv_filename: String,
    pub schema: CsvSchemaKind,
    pub column_map: CsvColumnMap,
    pub has_material_col: bool,
    pub has_client_col: bool,
    pub detected_client: String,
    pub detected_order: String,
    pub rows: Vec<PairingRowResult>,
    pub ok_count: usize,
    pub allowance_count: usize,
    pub warning_count: usize,
    pub step_only_count: usize,
    pub csv_only_count: usize,
}

impl StepCsvPairingReport {
    pub fn recompute_counts(&mut self) {
        self.ok_count = 0;
        self.allowance_count = 0;
        self.warning_count = 0;
        self.step_only_count = 0;
        self.csv_only_count = 0;
        for r in &self.rows {
            match r.status {
                PairingRowStatus::Ok => self.ok_count += 1,
                PairingRowStatus::Allowance => self.allowance_count += 1,
                PairingRowStatus::Warning => self.warning_count += 1,
                PairingRowStatus::StepOnly => self.step_only_count += 1,
                PairingRowStatus::CsvOnly => self.csv_only_count += 1,
            }
        }
    }
}

/// Jawne mapowanie kolumn dowolnego pliku CSV na pola standardu Tekton.
/// Może zostać wyznaczone automatycznie (`detect_csv_columns_smart`) lub poprawione przez użytkownika w oknie `.dlg`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CsvColumnMap {
    pub schema: Option<CsvSchemaKind>,
    pub col_code: Option<usize>,
    pub col_file: Option<usize>,
    pub col_room: Option<usize>,
    pub col_material: Option<usize>,
    pub col_client: Option<usize>,
    pub col_order: Option<usize>,
    pub col_thk: Option<usize>,
    pub col_len: Option<usize>,
    pub col_wid: Option<usize>,
    pub col_qty: Option<usize>,
    pub col_desc: Option<usize>,
    pub col_cabinet: Option<usize>,
    pub col_comment: Option<usize>,
    pub col_grain: Option<usize>,
    pub col_pdf_no: Option<usize>,
    // Obrzeża 4-kolumnowe (np. 17-kol. CSV projektowy)
    pub col_e1d: Option<usize>,
    pub col_e2d: Option<usize>,
    pub col_e1s: Option<usize>,
    pub col_e2s: Option<usize>,
    // Obrzeża 1-kolumnowe (standard Tekton / ERP Zakladka)
    pub col_zakladka: Option<usize>,
}

impl CsvColumnMap {
    /// `true`, gdy brakuje kluczowych kolumn do sparowania (kod/plik lub wymiary L/W) —
    /// wówczas okno `.dlg` automatycznie otwiera sekcję mapowania kolumn.
    pub fn needs_manual_mapping(&self) -> bool {
        (self.col_code.is_none() && self.col_file.is_none())
            || self.col_len.is_none()
            || self.col_wid.is_none()
    }

    /// Lista brakujących pól (do komunikatu ostrzegawczego w oknie `.dlg`).
    pub fn missing_info_labels(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.col_code.is_none() && self.col_file.is_none() {
            out.push("Kod formatki");
        }
        if self.col_len.is_none() {
            out.push("Długość");
        }
        if self.col_wid.is_none() {
            out.push("Szerokość");
        }
        if self.col_material.is_none() {
            out.push("Materiał");
        }
        if self.col_client.is_none() {
            out.push("Klient");
        }
        out
    }
}

fn norm_header(s: &str) -> String {
    let mut base = s
        .trim()
        .trim_start_matches('\u{feff}')
        .to_lowercase();
    if let Some(b_start) = base.find('[') {
        if let Some(b_end) = base[b_start..].find(']') {
            base = format!(
                "{}{}",
                base[..b_start].trim(),
                base[b_start + b_end + 1..].trim()
            );
        }
    }
    base.replace('ł', "l")
        .replace('ó', "o")
        .replace('ś', "s")
        .replace('ć', "c")
        .replace('ń', "n")
        .replace('ź', "z")
        .replace('ż', "z")
        .replace('ą', "a")
        .replace('ę', "e")
        .trim()
        .to_string()
}

fn detect_csv_columns(doc: &CsvTableDocument) -> CsvColumnMap {
    let norm_headers: Vec<String> = doc.headers.iter().map(|h| norm_header(h)).collect();
    let find_exact = |names: &[&str]| -> Option<usize> {
        norm_headers
            .iter()
            .position(|h| names.iter().any(|n| h == n))
    };
    let find_contains = |needles: &[&str]| -> Option<usize> {
        norm_headers
            .iter()
            .position(|h| needles.iter().any(|n| h.contains(n)))
    };

    let col_e1d = find_exact(&["oklejanie 1dl.", "oklejanie 1dl", "1dl.", "1dl"])
        .or_else(|| find_contains(&["1dl"]));
    let col_e2d = find_exact(&["oklejanie 2dl.", "oklejanie 2dl", "2dl.", "2dl"])
        .or_else(|| find_contains(&["2dl"]));
    let col_e1s = find_exact(&["oklejanie 1szer.", "oklejanie 1szer", "1szer.", "1szer"])
        .or_else(|| find_contains(&["1szer"]));
    let col_e2s = find_exact(&["oklejanie 2szer.", "oklejanie 2szer", "2szer.", "2szer"])
        .or_else(|| find_contains(&["2szer"]));

    let has_4_edge_cols = col_e1d.is_some() || col_e1s.is_some();
    let is_erp = doc.headers.len() >= 25
        || find_exact(&["zakladka", "faktyczny_material", "nazwa_pliku"]).is_some();

    let schema = if has_4_edge_cols {
        CsvSchemaKind::Project17Col
    } else if is_erp {
        CsvSchemaKind::Erp28Col
    } else {
        CsvSchemaKind::Generic
    };

    let col_code = find_exact(&[
        "kod",
        "code",
        "id",
        "nr_szafki",
        "panelcode",
        "panel_code",
        "kod formatki",
        "kod_formatki",
    ])
    .or_else(|| (is_erp && doc.headers.len() >= 25).then_some(24));
    let col_file = find_exact(&["nazwa_pliku", "plik", "file", "filename"])
        .or_else(|| (is_erp && doc.headers.len() >= 28).then_some(27));
    let col_room = find_exact(&["pomieszczenie", "pokoj", "room", "strefa"]);
    let col_material = find_exact(&[
        "plyta",
        "faktyczny_material",
        "material",
        "dekor",
        "decor",
        "kolor",
    ])
    .or_else(|| (is_erp && doc.headers.len() >= 24).then_some(23));
    let col_client = find_exact(&["klient", "client", "odbiorca", "zamawiajacy", "inwestor"])
        .or_else(|| (is_erp && doc.headers.len() >= 18).then_some(17));
    let col_order = find_exact(&[
        "zlecenie",
        "nr zlecenia",
        "nr_zlecenia",
        "zamowienie",
        "nr zamowienia",
        "order",
        "projekt",
    ])
    .or_else(|| (is_erp && doc.headers.len() >= 14).then_some(13));
    let col_thk = find_exact(&["grubosc", "lpz", "thickness", "gr", "gr."])
        .or_else(|| (is_erp && doc.headers.len() >= 4).then_some(3));
    let col_len = find_exact(&["dlugosc", "lpx", "length", "dl", "dl."])
        .or_else(|| (is_erp && doc.headers.len() >= 4).then_some(1));
    let col_wid = find_exact(&["szerokosc", "lpy", "width", "szer", "szer."])
        .or_else(|| (is_erp && doc.headers.len() >= 4).then_some(2));
    let col_qty = find_exact(&["ilosc", "szt", "szt.", "qty", "quantity"])
        .or_else(|| (is_erp && doc.headers.len() >= 5).then_some(4));
    let col_desc = find_exact(&[
        "opis",
        "nazwa",
        "name",
        "formatka",
        "element",
        "customname",
        "custom_name",
    ])
    .or_else(|| (is_erp && doc.headers.len() >= 6).then_some(5));
    let col_cabinet = find_exact(&[
        "numer szafki",
        "nr szafki",
        "nr_szafki",
        "szafka",
        "modul",
        "cabinet",
    ]);
    let col_comment = find_exact(&["komentarz", "uwagi", "notatka", "comment", "notes"]);
    let col_grain = find_exact(&["sloj", "uslojenie", "grain", "kierunek"]);
    let col_pdf_no = find_exact(&[
        "nr elementu w pdf",
        "nr pdf",
        "pdf",
        "lp",
        "nr",
        "no",
        "panelno",
        "panel_no",
    ]);
    let col_zakladka = find_exact(&["zakladka", "obrzeze", "edge", "edgeband", "okleina"])
        .or_else(|| (is_erp && doc.headers.len() >= 23).then_some(22));

    CsvColumnMap {
        schema: Some(schema),
        col_code,
        col_file,
        col_room,
        col_material,
        col_client,
        col_order,
        col_thk,
        col_len,
        col_wid,
        col_qty,
        col_desc,
        col_cabinet,
        col_comment,
        col_grain,
        col_pdf_no,
        col_e1d,
        col_e2d,
        col_e1s,
        col_e2s,
        col_zakladka,
    }
}

/// Automatycznie wykrywa mapowanie kolumn dowolnego pliku CSV na podstawie nagłówków,
/// a dla nierozpoznanych kolumn uruchamia heurystykę zawartości względem wczytanych plików STEP.
pub fn detect_csv_columns_smart(
    doc: &CsvTableDocument,
    panels: &[StepPanelInput<'_>],
) -> CsvColumnMap {
    let mut map = detect_csv_columns(doc);
    let ncols = doc.headers.len();
    if ncols == 0 || doc.rows.is_empty() {
        return map;
    }

    // 1) Heurystyka kodu formatki: znajdź kolumnę o największej liczbie dopasowań do kodów STEP
    if map.col_code.is_none() && map.col_file.is_none() && !panels.is_empty() {
        let step_codes: HashSet<String> = panels
            .iter()
            .map(|p| extract_part_code(p.file_stem).to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let mut best_col: Option<(usize, usize)> = None;
        for c in 0..ncols {
            let mut hits = 0usize;
            for row in doc.rows.iter().take(80) {
                if let Some(cell) = row.get(c) {
                    let v = cell.trim().trim_matches('"').to_lowercase();
                    if !v.is_empty()
                        && (step_codes.contains(&v)
                            || step_codes.contains(&extract_part_code(&v).to_lowercase()))
                    {
                        hits += 1;
                    }
                }
            }
            if hits > 0 && best_col.map_or(true, |(_, bh)| hits > bh) {
                best_col = Some((c, hits));
            }
        }
        if let Some((c, _)) = best_col {
            map.col_code = Some(c);
        }
    }

    // 2) Heurystyka wymiarów L / W / Grubość na podstawie kolumn liczbowych
    if map.col_len.is_none() || map.col_wid.is_none() || map.col_thk.is_none() {
        let mut numeric_cols: Vec<(usize, f64, f64)> = Vec::new(); // (col, median_like_avg, valid_ratio)
        let sample_n = doc.rows.len().min(40);
        for c in 0..ncols {
            if Some(c) == map.col_code
                || Some(c) == map.col_file
                || Some(c) == map.col_qty
                || Some(c) == map.col_pdf_no
            {
                continue;
            }
            let mut vals = Vec::new();
            for row in doc.rows.iter().take(sample_n) {
                if let Some(cell) = row.get(c) {
                    if let Some(v) = parse_csv_f64(cell) {
                        if v > 0.0 {
                            vals.push(v);
                        }
                    }
                }
            }
            let ratio = (vals.len() as f64) / (sample_n.max(1) as f64);
            if ratio >= 0.7 && !vals.is_empty() {
                let avg = vals.iter().sum::<f64>() / (vals.len() as f64);
                numeric_cols.push((c, avg, ratio));
            }
        }
        if map.col_thk.is_none() {
            let is_seq_idx = |vals: &[f64]| -> bool {
                vals.len() >= 3
                    && (vals[0] - 1.0).abs() < 1e-4
                    && vals.windows(2).all(|w| (w[1] - w[0] - 1.0).abs() < 1e-4)
            };
            let thk_cand = numeric_cols
                .iter()
                .filter(|&&(c, avg, _)| {
                    if !(2.5..=42.0).contains(&avg) {
                        return false;
                    }
                    let mut col_vals = Vec::new();
                    for row in doc.rows.iter().take(sample_n) {
                        if let Some(v) = row.get(c).and_then(|s| parse_csv_f64(s)) {
                            col_vals.push(v);
                        }
                    }
                    !is_seq_idx(&col_vals)
                })
                .map(|&(c, _, _)| c)
                .next();
            if let Some(c) = thk_cand {
                map.col_thk = Some(c);
            }
        }
        let dim_candidates: Vec<usize> = numeric_cols
            .iter()
            .filter(|&&(c, avg, _)| {
                avg >= 50.0 && Some(c) != map.col_thk && Some(c) != map.col_qty
            })
            .map(|&(c, _, _)| c)
            .collect();
        if map.col_len.is_none() {
            if let Some(&c) = dim_candidates.first() {
                map.col_len = Some(c);
            }
        }
        if map.col_wid.is_none() {
            if let Some(&c) = dim_candidates.iter().find(|&&c| Some(c) != map.col_len) {
                map.col_wid = Some(c);
            }
        }
    }

    map
}

fn is_dim_token(seg: &str) -> bool {
    let parts: Vec<&str> = seg.split(['x', 'X', '×']).collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && parse_csv_f64(p).is_some())
}

/// Usuwa końcowy sufiks wymiarów z nazwy pliku STEP (np. `S05_09_drawer_01_18x476x589` → `S05_09_drawer_01`).
pub fn strip_trailing_dim_suffix(stem: &str) -> String {
    let trimmed = stem.trim();
    if let Some((head, tail)) = trimmed.rsplit_once('_') {
        if is_dim_token(tail) {
            return head.trim().to_string();
        }
    }
    trimmed.to_string()
}

/// Ekstrahuje kod formatki z nazwy pliku STEP (np. `SZ-01-18_Panel_425,7x740` → `SZ-01-18`,
/// `S05_01_18x560x780` → `S05_01`, `S14_P15_Polka` → `S14_P15`).
pub fn extract_part_code(file_stem: &str) -> String {
    let trimmed = file_stem.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let segs: Vec<&str> = trimmed
        .split(|c: char| c == '_' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    let Some(&first) = segs.first() else {
        return String::new();
    };
    if first.chars().any(|c| c.is_ascii_digit()) {
        if let Some(&second) = segs.get(1) {
            if !first.contains('-')
                && second.len() <= 8
                && second.chars().any(|c| c.is_ascii_digit())
                && !is_dim_token(second)
            {
                return format!("{first}_{second}");
            }
        }
        first.to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_csv_f64(raw: &str) -> Option<f64> {
    let cleaned = raw
        .trim()
        .trim_matches('"')
        .replace('\u{a0}', "")
        .replace(' ', "")
        .replace(',', ".");
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn is_edge_flag_active(raw: &str) -> bool {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() || matches!(s.as_str(), "0" | "-" | "brak" | "nie" | "no" | "false") {
        return false;
    }
    true
}

fn parse_grain_cell(raw: &str) -> GrainDirection {
    let low = norm_header(raw);
    if low.is_empty() || matches!(low.as_str(), "brak" | "0" | "-" | "nie" | "dowolny") {
        GrainDirection::None
    } else if low.contains("szer") || low == "y" || low == "w" || low == "krotki" {
        GrainDirection::Width
    } else {
        // Domyślnie „tak” / „1” / „x” / „dlugosc” -> słój po długości (Length)
        GrainDirection::Length
    }
}

/// Parsuje z tekstu `Zakladka` (np. `2D1K`, `1K2D`, `2D0K`, `1D`) liczby długich i krótkich obrzeży.
fn parse_edge_code_counts(raw: &str) -> Option<(usize, usize)> {
    let up = raw.trim().to_ascii_uppercase().replace(' ', "");
    if up.is_empty() || up == "BRAK" || up == "-" {
        return None;
    }
    if up == "0" || up == "0D0K" || up == "0K0D" {
        return Some((0, 0));
    }
    let bytes = up.as_bytes();
    let mut d_cnt = 0usize;
    let mut k_cnt = 0usize;
    let mut found_any = false;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let num = (bytes[i] - b'0') as usize;
            if i + 1 < bytes.len() {
                match bytes[i + 1] {
                    b'D' | b'L' => {
                        d_cnt += num;
                        found_any = true;
                        i += 2;
                        continue;
                    }
                    b'K' | b'W' | b'S' => {
                        if bytes[i + 1] != b'S' {
                            k_cnt += num;
                            found_any = true;
                        }
                        i += 2;
                        continue;
                    }
                    _ => {}
                }
            }
        }
        i += 1;
    }
    if found_any {
        Some((d_cnt.min(2), k_cnt.min(2)))
    } else {
        None
    }
}

fn fmt_mm(v: f64) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.1}")
    }
}

/// Tworzy syntetyczne `EdgeBanding` na podstawie liczby oklejanych krawędzi długich i krótkich.
fn synthesize_edges_from_counts(
    length: f64,
    width: f64,
    long_cnt: usize,
    short_cnt: usize,
) -> EdgeBanding {
    let thk = 0.8_f64;
    let mut e = EdgeBanding::default();
    let long_is_x = length >= width;
    if long_is_x {
        // Długie boki to face1_bottom (Y=0) i face2_top (Y=W)
        if long_cnt >= 1 {
            e.face1_bottom = thk;
        }
        if long_cnt >= 2 {
            e.face2_top = thk;
        }
        // Krótkie boki to face3_left (X=0) i face4_right (X=L)
        if short_cnt >= 1 {
            e.face3_left = thk;
        }
        if short_cnt >= 2 {
            e.face4_right = thk;
        }
    } else {
        // Długie boki to face3_left (X=0) i face4_right (X=L)
        if long_cnt >= 1 {
            e.face3_left = thk;
        }
        if long_cnt >= 2 {
            e.face4_right = thk;
        }
        if short_cnt >= 1 {
            e.face1_bottom = thk;
        }
        if short_cnt >= 2 {
            e.face2_top = thk;
        }
    }
    e
}

/// Uruchamia pełne parowanie i weryfikację krzyżową listy formatek STEP z dokumentem CSV
/// (z automatycznym rozpoznawaniem kolumn).
pub fn run_step_csv_pairing(
    panels: &[StepPanelInput<'_>],
    doc: &CsvTableDocument,
    csv_filename: &str,
    drawer_long_then_short: bool,
) -> StepCsvPairingReport {
    let cols = detect_csv_columns_smart(doc, panels);
    run_step_csv_pairing_with_map(panels, doc, csv_filename, drawer_long_then_short, &cols)
}

/// Uruchamia parowanie STEP ↔ CSV z jawnym mapowaniem kolumn `CsvColumnMap`
/// (używane również po ręcznej korekcie kolumn przez użytkownika w oknie `.dlg`).
pub fn run_step_csv_pairing_with_map(
    panels: &[StepPanelInput<'_>],
    doc: &CsvTableDocument,
    csv_filename: &str,
    drawer_long_then_short: bool,
    cols: &CsvColumnMap,
) -> StepCsvPairingReport {
    let schema = cols.schema.unwrap_or(CsvSchemaKind::Generic);
    let edge_templates = default_part_edge_templates(drawer_long_then_short);

    let cell_of = |row: &[String], col: Option<usize>| -> String {
        col.and_then(|i| row.get(i))
            .map(|s| s.trim().trim_matches('"').to_string())
            .unwrap_or_default()
    };

    // Zbuduj indeks wierszy CSV po kodzie i nazwie pliku
    struct CsvRowParsed {
        row_idx: usize,
        code: String,
        code_low: String,
        code_norm: String,
        file_low: String,
        length: Option<f64>,
        width: Option<f64>,
        thickness: Option<f64>,
        qty: Option<usize>,
        material: String,
        description: String,
        cabinet: String,
        room: String,
        comment: String,
        grain: GrainDirection,
        pdf_no: String,
        client: String,
        order: String,
        edge_raw_d: usize,
        edge_raw_s: usize,
        edge_zakladka: String,
        has_edge_info: bool,
    }

    let mut csv_rows: Vec<CsvRowParsed> = Vec::with_capacity(doc.rows.len());
    for (idx, row) in doc.rows.iter().enumerate() {
        let code = cell_of(row, cols.col_code);
        let file = cell_of(row, cols.col_file);
        let desc = cell_of(row, cols.col_desc);
        let code_eff = if !code.is_empty() {
            extract_part_code(&code)
        } else if !file.is_empty() {
            extract_part_code(&file)
        } else {
            extract_part_code(&desc)
        };
        if code_eff.is_empty() && desc.is_empty() {
            continue;
        }

        let len = parse_csv_f64(&cell_of(row, cols.col_len));
        let wid = parse_csv_f64(&cell_of(row, cols.col_wid));
        let thk = parse_csv_f64(&cell_of(row, cols.col_thk));
        let qty = parse_csv_f64(&cell_of(row, cols.col_qty))
            .map(|v| v.round().max(0.0) as usize)
            .filter(|&q| q > 0);

        let (edge_raw_d, edge_raw_s, edge_zakladka, has_edge_info) =
            if cols.col_e1d.is_some() || cols.col_e1s.is_some() {
                let d = usize::from(is_edge_flag_active(&cell_of(row, cols.col_e1d)))
                    + usize::from(is_edge_flag_active(&cell_of(row, cols.col_e2d)));
                let s = usize::from(is_edge_flag_active(&cell_of(row, cols.col_e1s)))
                    + usize::from(is_edge_flag_active(&cell_of(row, cols.col_e2s)));
                (d, s, String::new(), true)
            } else if let Some(cz) = cols.col_zakladka {
                let z = cell_of(row, Some(cz));
                if let Some((d, k)) = parse_edge_code_counts(&z) {
                    (d, k, z, true)
                } else {
                    (0, 0, z, false)
                }
            } else {
                (0, 0, String::new(), false)
            };

        let file_stem_clean = Path::new(&file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file)
            .trim()
            .to_lowercase();

        csv_rows.push(CsvRowParsed {
            row_idx: idx,
            code_low: code_eff.to_lowercase(),
            code_norm: normalize_equivalent_code(&code_eff),
            code: code_eff,
            file_low: file_stem_clean,
            length: len,
            width: wid,
            thickness: thk,
            qty,
            material: cell_of(row, cols.col_material),
            description: desc,
            cabinet: cell_of(row, cols.col_cabinet),
            room: cell_of(row, cols.col_room),
            comment: cell_of(row, cols.col_comment),
            grain: parse_grain_cell(&cell_of(row, cols.col_grain)),
            pdf_no: cell_of(row, cols.col_pdf_no),
            client: cell_of(row, cols.col_client),
            order: cell_of(row, cols.col_order),
            edge_raw_d,
            edge_raw_s,
            edge_zakladka,
            has_edge_info,
        });
    }

    let mut matched_csv_indices: HashSet<usize> = HashSet::new();
    let mut rows_out: Vec<PairingRowResult> = Vec::with_capacity(panels.len() + 8);

    for p in panels {
        let step_code = extract_part_code(p.file_stem);
        let step_code_low = step_code.to_lowercase();
        let step_code_norm = normalize_equivalent_code(&step_code);
        let stem_low = p.file_stem.trim().to_lowercase();
        let stem_no_dims = strip_trailing_dim_suffix(&stem_low);

        // 1) Dopasowanie wiersza CSV (pełna nazwa / pełny kod, potem krótki kod, potem znormalizowany, potem prefiks)
        let matched_csv = csv_rows
            .iter()
            .enumerate()
            .find(|(ci, cr)| {
                !matched_csv_indices.contains(ci)
                    && ((!cr.file_low.is_empty()
                        && (cr.file_low == stem_low || cr.file_low == stem_no_dims))
                        || (!cr.code_low.is_empty()
                            && (cr.code_low == stem_no_dims || cr.code_low == step_code_low)))
            })
            .or_else(|| {
                csv_rows.iter().enumerate().find(|(ci, cr)| {
                    !matched_csv_indices.contains(ci)
                        && !cr.code_low.is_empty()
                        && extract_part_code(&cr.code).to_lowercase() == step_code_low
                })
            })
            .or_else(|| {
                csv_rows.iter().enumerate().find(|(ci, cr)| {
                    !matched_csv_indices.contains(ci)
                        && !cr.code_norm.is_empty()
                        && cr.code_norm == step_code_norm
                })
            })
            .or_else(|| {
                // Prefix match np. stem zaczyna się od kodu CSV + "_"
                csv_rows.iter().enumerate().find(|(ci, cr)| {
                    !matched_csv_indices.contains(ci)
                        && !cr.code_low.is_empty()
                        && (stem_low.starts_with(&format!("{}_", cr.code_low))
                            || stem_low.starts_with(&format!("{} ", cr.code_low)))
                })
            });

        // Odgórne wykrycie reguł materiałowych ze STEP (HDF / 3 mm, AKRYL)
        let step_mat_str = p.dxf_program.material.as_deref().unwrap_or("");
        let step_only_hdf = is_hdf_or_3mm_back(
            Some(p.dxf_program.thickness),
            None,
            &[step_mat_str, p.file_stem],
        );
        let step_only_acrylic = !step_only_hdf && is_acrylic_material_or_desc(&[step_mat_str, p.file_stem]);

        // Odgórne wyliczenie kodu obrzeży 2D2K ze STEP
        let has_step_edges = !step_only_hdf
            && (p.edges.active_count() > 0 || p.dxf_program.outline.iter().any(|pt| pt.banded));
        let step_edge_res = format_edge_code(
            p.file_stem,
            &p.dxf_program.outline,
            p.edges,
            p.dxf_program.length,
            p.dxf_program.width,
            has_step_edges,
            &edge_templates,
        );

        let Some((ci, cr)) = matched_csv else {
            let mut step_summary = Vec::new();
            if step_only_hdf {
                step_summary.push("HDF/3mm: usunięto obrzeże".to_string());
            } else if step_only_acrylic {
                step_summary.push("AKRYL".to_string());
            }
            step_summary.push("Brak wiersza w CSV".to_string());
            rows_out.push(PairingRowResult {
                status: PairingRowStatus::StepOnly,
                code: step_code,
                panel_idx: Some(p.panel_idx),
                file_stem: p.file_stem.to_string(),
                csv_row_idx: None,
                step_length: Some(p.dxf_program.length),
                step_width: Some(p.dxf_program.width),
                step_thickness: Some(p.dxf_program.thickness),
                step_edge_code: if step_only_hdf {
                    "0D0K".to_string()
                } else {
                    step_edge_res.code.clone()
                },
                step_edge_counts: if step_only_hdf {
                    ClassifiedEdgeCounts::default()
                } else {
                    step_edge_res.counts
                },
                has_step_edges,
                route: Some(p.route),
                csv_length: None,
                csv_width: None,
                csv_thickness: None,
                csv_qty: None,
                csv_material: String::new(),
                csv_description: String::new(),
                csv_cabinet: String::new(),
                csv_room: String::new(),
                csv_comment: String::new(),
                csv_grain: GrainDirection::None,
                csv_pdf_no: String::new(),
                csv_client: String::new(),
                csv_order: String::new(),
                csv_edge_display: "—".to_string(),
                csv_edge_long: 0,
                csv_edge_short: 0,
                csv_has_edge_info: false,
                dim_status: DimVerifyStatus::NoCsvDims,
                thk_mismatch: false,
                edge_status: EdgeVerifyStatus::StepOnly,
                allowance: None,
                csv_synthesized_edges: step_only_hdf.then(EdgeBanding::default),
                use_csv_edges_override: false,
                force_no_edges_hdf: step_only_hdf,
                detected_surface_face: step_only_acrylic.then_some(SurfaceFace::AcrylicTop),
                resolved_edge_code: if step_only_hdf {
                    "0D0K".to_string()
                } else {
                    step_edge_res.code
                },
                status_summary: step_summary.join(" · "),
            });
            continue;
        };

        matched_csv_indices.insert(ci);

        // 2) Weryfikacja wymiarów L×W (z automatycznym sprawdzeniem zamiany długości z szerokością L ↔ W;
        //    naddatków NIE wykrywamy automatycznie z CSV — operator dodaje je świadomie narzędziem na rysunku)
        let step_l = p.dxf_program.length;
        let step_w = p.dxf_program.width;
        let step_t = p.dxf_program.thickness;

        let dim_status = match (cr.length, cr.width) {
            (Some(cl), Some(cw)) if cl > 1.0 && cw > 1.0 => {
                let tol = 1.0_f64;
                let same_ok = (cl - step_l).abs() <= tol && (cw - step_w).abs() <= tol;
                let swap_ok = (cl - step_w).abs() <= tol && (cw - step_l).abs() <= tol;
                if same_ok {
                    DimVerifyStatus::Ok
                } else if swap_ok {
                    DimVerifyStatus::OkSwapped
                } else {
                    DimVerifyStatus::Mismatch
                }
            }
            _ => DimVerifyStatus::NoCsvDims,
        };
        let allowance: Option<NestingAllowance> = None;

        let thk_mismatch = cr
            .thickness
            .map(|ct| ct > 0.5 && (ct - step_t).abs() > 0.6)
            .unwrap_or(false);

        let is_hdf_3mm = is_hdf_or_3mm_back(
            Some(step_t),
            cr.thickness,
            &[
                &cr.material,
                &cr.description,
                &cr.comment,
                step_mat_str,
                p.file_stem,
            ],
        );
        let is_acrylic = !is_hdf_3mm
            && is_acrylic_material_or_desc(&[
                &cr.material,
                &cr.description,
                &cr.comment,
                step_mat_str,
                p.file_stem,
            ]);
        let detected_surface_face = is_acrylic.then_some(SurfaceFace::AcrylicTop);

        // 3) Weryfikacja obrzeży STEP vs CSV + kod 2D2K
        // Uwaga: w CSV typu Patryk kolumna `Długość` bywa krótsza niż `Szerokość` (np. 425,7 × 740).
        // Mapujemy `edge_raw_d` / `edge_raw_s` na geometrycznie długie (`D`) i krótkie (`K`),
        // z tolerancją gdy autor wpisał `1dł.` jako geometrycznie długi bok.
        let (csv_geom_long, csv_geom_short, csv_alt_long, csv_alt_short) =
            if is_hdf_3mm {
                (0, 0, 0, 0)
            } else if cols.col_e1d.is_some() || cols.col_e1s.is_some() {
                match (cr.length, cr.width) {
                    (Some(cl), Some(cw)) if cl + 0.6 < cw => {
                        // Długość < Szerokość -> 1dł. to krótszy wymiar geometrycznie, ale sprawdzamy też wariant odwrotny
                        (cr.edge_raw_s, cr.edge_raw_d, cr.edge_raw_d, cr.edge_raw_s)
                    }
                    _ => (cr.edge_raw_d, cr.edge_raw_s, cr.edge_raw_d, cr.edge_raw_s),
                }
            } else {
                (cr.edge_raw_d, cr.edge_raw_s, cr.edge_raw_d, cr.edge_raw_s)
            };

        let had_any_raw_edge = has_step_edges || (cr.has_edge_info && (cr.edge_raw_d > 0 || cr.edge_raw_s > 0));

        let csv_edge_display = if is_hdf_3mm {
            "0D0K (HDF)".to_string()
        } else if !cr.edge_zakladka.is_empty() {
            cr.edge_zakladka.clone()
        } else if cr.has_edge_info {
            format!("{}D{}K", csv_geom_long, csv_geom_short)
        } else {
            "—".to_string()
        };

        let csv_synth = if is_hdf_3mm {
            Some(EdgeBanding::default())
        } else if cr.has_edge_info && (csv_geom_long > 0 || csv_geom_short > 0) {
            Some(synthesize_edges_from_counts(
                step_l,
                step_w,
                csv_geom_long,
                csv_geom_short,
            ))
        } else {
            None
        };

        let (edge_status, resolved_edge_code) = if is_hdf_3mm {
            (EdgeVerifyStatus::Confirmed, "0D0K".to_string())
        } else if !cr.has_edge_info {
            (EdgeVerifyStatus::StepOnly, step_edge_res.code.clone())
        } else if has_step_edges {
            let sc = step_edge_res.counts;
            let matches_primary =
                sc.long_count == csv_geom_long && sc.short_count == csv_geom_short;
            let matches_alt = sc.long_count == csv_alt_long && sc.short_count == csv_alt_short;
            // Jeśli formatka ma skosy (slant_count > 0), w CSV 4-kolumnowym skos bywa doliczany do 1dł/1szer
            let matches_with_slant = sc.slant_count > 0
                && sc.total() == (csv_geom_long + csv_geom_short);
            if matches_primary || matches_alt || matches_with_slant {
                (EdgeVerifyStatus::Confirmed, step_edge_res.code.clone())
            } else {
                (EdgeVerifyStatus::Mismatch, step_edge_res.code.clone())
            }
        } else if let Some(ref synth) = csv_synth {
            // STEP bez obrzeży, CSV ma obrzeża -> uzupełniamy z CSV i wyliczamy 2D2K
            let fallback_code = format_edge_code(
                p.file_stem,
                &[],
                synth,
                step_l,
                step_w,
                true,
                &edge_templates,
            )
            .code;
            (EdgeVerifyStatus::CsvFallback, fallback_code)
        } else {
            // Oba nie mają obrzeży
            (EdgeVerifyStatus::Confirmed, "0D0K".to_string())
        };

        // 4) Ogólny status wiersza i krótki opis
        let mut notes: Vec<String> = Vec::new();
        if thk_mismatch {
            notes.push(format!(
                "Grubość STEP {} ≠ CSV {}",
                fmt_mm(step_t),
                cr.thickness.map(fmt_mm).unwrap_or_default()
            ));
        }
        match dim_status {
            DimVerifyStatus::Mismatch => {
                let cl = cr.length.map(fmt_mm).unwrap_or_else(|| "?".into());
                let cw = cr.width.map(fmt_mm).unwrap_or_else(|| "?".into());
                notes.push(format!("Różnica L×W (CSV {cl}×{cw})"));
            }
            _ => {}
        }
        match edge_status {
            EdgeVerifyStatus::Mismatch => {
                notes.push(format!("Obrzeża STEP {} ≠ CSV {}", step_edge_res.code, csv_edge_display));
            }
            EdgeVerifyStatus::CsvFallback => {
                notes.push(format!("Obrzeża z CSV ({resolved_edge_code}) — sprawdź"));
            }
            _ => {}
        }

        let has_warning = thk_mismatch
            || dim_status == DimVerifyStatus::Mismatch
            || matches!(
                edge_status,
                EdgeVerifyStatus::Mismatch | EdgeVerifyStatus::CsvFallback
            );

        let status = if has_warning {
            PairingRowStatus::Warning
        } else if allowance.is_some() {
            PairingRowStatus::Allowance
        } else {
            PairingRowStatus::Ok
        };

        let mut tags: Vec<&'static str> = Vec::new();
        if is_hdf_3mm && had_any_raw_edge {
            tags.push("HDF/3mm: usunięto obrzeże");
        } else if is_hdf_3mm {
            tags.push("HDF/3mm");
        }
        if is_acrylic {
            tags.push("AKRYL");
        }

        let status_summary = if notes.is_empty() {
            let base = if dim_status == DimVerifyStatus::OkSwapped {
                format!("OK (obrócone L↔W) · {resolved_edge_code}")
            } else {
                format!("OK · {resolved_edge_code}")
            };
            if tags.is_empty() {
                base
            } else {
                format!("{base} · {}", tags.join(" · "))
            }
        } else if tags.is_empty() {
            notes.join(" · ")
        } else {
            format!("{} · {}", tags.join(" · "), notes.join(" · "))
        };

        rows_out.push(PairingRowResult {
            status,
            code: cr.code.clone(),
            panel_idx: Some(p.panel_idx),
            file_stem: p.file_stem.to_string(),
            csv_row_idx: Some(cr.row_idx),
            step_length: Some(step_l),
            step_width: Some(step_w),
            step_thickness: Some(step_t),
            step_edge_code: if is_hdf_3mm {
                "0D0K".to_string()
            } else {
                step_edge_res.code
            },
            step_edge_counts: if is_hdf_3mm {
                ClassifiedEdgeCounts::default()
            } else {
                step_edge_res.counts
            },
            has_step_edges: has_step_edges && !is_hdf_3mm,
            route: Some(p.route),
            csv_length: cr.length,
            csv_width: cr.width,
            csv_thickness: cr.thickness,
            csv_qty: cr.qty,
            csv_material: cr.material.clone(),
            csv_description: cr.description.clone(),
            csv_cabinet: cr.cabinet.clone(),
            csv_room: cr.room.clone(),
            csv_comment: cr.comment.clone(),
            csv_grain: cr.grain,
            csv_pdf_no: cr.pdf_no.clone(),
            csv_client: cr.client.clone(),
            csv_order: cr.order.clone(),
            csv_edge_display,
            csv_edge_long: csv_geom_long,
            csv_edge_short: csv_geom_short,
            csv_has_edge_info: !is_hdf_3mm && cr.has_edge_info,
            dim_status,
            thk_mismatch,
            edge_status,
            allowance,
            csv_synthesized_edges: csv_synth,
            use_csv_edges_override: false,
            force_no_edges_hdf: is_hdf_3mm,
            detected_surface_face,
            resolved_edge_code,
            status_summary,
        });
    }

    // Dodaj wiersze CSV bez odpowiadającego pliku STEP
    for (ci, cr) in csv_rows.iter().enumerate() {
        if matched_csv_indices.contains(&ci) {
            continue;
        }
        let csv_only_hdf = is_hdf_or_3mm_back(
            None,
            cr.thickness,
            &[&cr.material, &cr.description, &cr.comment],
        );
        let csv_only_acrylic =
            !csv_only_hdf && is_acrylic_material_or_desc(&[&cr.material, &cr.description, &cr.comment]);
        let csv_edge_display = if csv_only_hdf {
            "0D0K (HDF)".to_string()
        } else if !cr.edge_zakladka.is_empty() {
            cr.edge_zakladka.clone()
        } else if cr.has_edge_info {
            format!("{}D{}K", cr.edge_raw_d, cr.edge_raw_s)
        } else {
            "—".to_string()
        };
        rows_out.push(PairingRowResult {
            status: PairingRowStatus::CsvOnly,
            code: cr.code.clone(),
            panel_idx: None,
            file_stem: String::new(),
            csv_row_idx: Some(cr.row_idx),
            step_length: None,
            step_width: None,
            step_thickness: None,
            step_edge_code: "—".to_string(),
            step_edge_counts: ClassifiedEdgeCounts::default(),
            has_step_edges: false,
            route: None,
            csv_length: cr.length,
            csv_width: cr.width,
            csv_thickness: cr.thickness,
            csv_qty: cr.qty,
            csv_material: cr.material.clone(),
            csv_description: cr.description.clone(),
            csv_cabinet: cr.cabinet.clone(),
            csv_room: cr.room.clone(),
            csv_comment: cr.comment.clone(),
            csv_grain: cr.grain,
            csv_pdf_no: cr.pdf_no.clone(),
            csv_client: cr.client.clone(),
            csv_order: cr.order.clone(),
            csv_edge_display: csv_edge_display.clone(),
            csv_edge_long: if csv_only_hdf { 0 } else { cr.edge_raw_d },
            csv_edge_short: if csv_only_hdf { 0 } else { cr.edge_raw_s },
            csv_has_edge_info: !csv_only_hdf && cr.has_edge_info,
            dim_status: DimVerifyStatus::NoCsvDims,
            thk_mismatch: false,
            edge_status: EdgeVerifyStatus::StepOnly,
            allowance: None,
            csv_synthesized_edges: None,
            use_csv_edges_override: false,
            force_no_edges_hdf: csv_only_hdf,
            detected_surface_face: csv_only_acrylic.then_some(SurfaceFace::AcrylicTop),
            resolved_edge_code: if csv_only_hdf {
                "0D0K".to_string()
            } else {
                csv_edge_display
            },
            status_summary: "Brak pliku STEP".to_string(),
        });
    }

    let detected_client = csv_rows
        .iter()
        .find_map(|r| (!r.client.is_empty()).then(|| r.client.clone()))
        .unwrap_or_default();
    let detected_order = csv_rows
        .iter()
        .find_map(|r| (!r.order.is_empty()).then(|| r.order.clone()))
        .unwrap_or_default();

    let mut report = StepCsvPairingReport {
        csv_filename: csv_filename.to_string(),
        schema,
        column_map: cols.clone(),
        has_material_col: cols.col_material.is_some(),
        has_client_col: cols.col_client.is_some(),
        detected_client,
        detected_order,
        rows: rows_out,
        ok_count: 0,
        allowance_count: 0,
        warning_count: 0,
        step_only_count: 0,
        csv_only_count: 0,
    };
    report.recompute_counts();
    report
}

/// Rozdziela wczytane formatki STEP pomiędzy wiele załadowanych plików CSV tak,
/// aby każde CSV dostało do parowania wyłącznie swoje dopasowane formatki (bez dublowania
/// niesparowanych STEP-ów z innych szafek). Zwraca indeksy STEP-ów przypisanych do każdego CSV
/// oraz indeksy STEP-ów niepasujących do żadnego CSV.
pub fn partition_panels_across_csvs(
    panels: &[StepPanelInput<'_>],
    csvs: &[(&CsvTableDocument, &str, Option<&CsvColumnMap>)],
    drawer_long_then_short: bool,
) -> (Vec<Vec<usize>>, Vec<usize>) {
    let mut assigned: Vec<Option<usize>> = vec![None; panels.len()];
    let mut per_csv: Vec<Vec<usize>> = vec![Vec::new(); csvs.len()];

    for (ci, &(doc, name, map_opt)) in csvs.iter().enumerate() {
        let map = map_opt
            .cloned()
            .unwrap_or_else(|| detect_csv_columns_smart(doc, panels));
        let probe = run_step_csv_pairing_with_map(panels, doc, name, drawer_long_then_short, &map);
        for row in &probe.rows {
            if let Some(p_idx) = row.panel_idx {
                if row.csv_row_idx.is_some()
                    && assigned.get(p_idx).is_some_and(|a| a.is_none())
                {
                    assigned[p_idx] = Some(ci);
                    per_csv[ci].push(p_idx);
                }
            }
        }
    }

    let unmatched: Vec<usize> = assigned
        .iter()
        .enumerate()
        .filter_map(|(i, a)| a.is_none().then_some(i))
        .collect();
    (per_csv, unmatched)
}

/// Przepisuje dowolny sparowany CSV na pełny **standard produkcyjny Tekton** (28 kolumn):
/// - kol. 1..22: `FORMATKA_WIOR`, `L`, `W`, `T`, `Ilość`, `Opis`, …, kol. 14 `Zlecenie`, kol. 17 `Typ`, kol. 18 `Klient`, kol. 22 `Słój`,
/// - kol. 23 (`Zakladka`): kod obrzeży `2D2K` / `1K0D` / `0D0K`,
/// - kol. 24 (`Faktyczny_Material`): materiał płyty (z CSV lub ręcznie dopisany domyślny),
/// - kol. 25 (`Nr_Szafki`): **kod formatki** (np. `SZ-00-02`),
/// - kol. 26 (`Wiercenia`): **trasa formatki** (`Wiertarka` / `Wiercenie Nesting` / `Tylko rozkrój`),
/// - kol. 27 (`Obrot_Nesting`): `0`,
/// - kol. 28 (`Nazwa_Pliku`): **pełna nazwa pliku STEP**.
pub fn build_tekton_standard_csv(
    report: &StepCsvPairingReport,
    client_override: &str,
    order_override: &str,
    fallback_material: &str,
) -> CsvTableDocument {
    build_tekton_standard_csv_with_strip_words(
        report,
        client_override,
        order_override,
        fallback_material,
        &[],
    )
}

pub fn build_tekton_standard_csv_with_strip_words(
    report: &StepCsvPairingReport,
    client_override: &str,
    order_override: &str,
    fallback_material: &str,
    strip_words: &[String],
) -> CsvTableDocument {
    let headers: Vec<String> = crate::csv_edges::TEKTON_STANDARD_CSV_HEADERS
        .iter()
        .map(|s| (*s).to_string())
        .collect();

    let mut rows: Vec<Vec<String>> = Vec::with_capacity(report.rows.len());
    for r in &report.rows {
        let target_l = r.step_length.or(r.csv_length).unwrap_or(0.0);
        let target_w = r.step_width.or(r.csv_width).unwrap_or(0.0);
        let thk = r.step_thickness.or(r.csv_thickness).unwrap_or(0.0);
        if target_l <= 0.5 || target_w <= 0.5 {
            continue;
        }
        let mat_eff = if !r.csv_material.trim().is_empty() {
            r.csv_material.trim()
        } else {
            fallback_material.trim()
        };
        let client_eff = if !client_override.trim().is_empty() {
            client_override.trim()
        } else {
            r.csv_client.trim()
        };
        let order_eff = if !order_override.trim().is_empty() {
            order_override.trim()
        } else {
            r.csv_order.trim()
        };
        let code_eff = if !r.code.trim().is_empty() {
            extract_part_code(r.code.trim())
        } else {
            extract_part_code(&r.file_stem)
        };
        let desc_eff = if !r.csv_description.trim().is_empty() {
            r.csv_description.trim().to_string()
        } else if !r.file_stem.is_empty() {
            r.file_stem.clone()
        } else {
            code_eff.clone()
        };
        let route_str = r
            .route
            .map(|rt| rt.csv_label().to_string())
            .unwrap_or_else(|| "Tylko rozkrój".to_string());
        let grain_flag = if r.csv_grain == GrainDirection::None {
            "0"
        } else {
            "1"
        };
        let mat_fmt = if mat_eff.is_empty() {
            String::new()
        } else {
            crate::format_material_with_thickness(mat_eff, thk, strip_words)
        };
        let rec = vec![
            code_eff,                     // 0: Nr_Szafki (krótki kod formatki)
            fmt_mm(target_l),             // 1: Dlugosc
            fmt_mm(target_w),             // 2: Szerokosc
            fmt_mm(thk),                  // 3: Grubosc
            r.csv_qty.unwrap_or(1).to_string(), // 4: Ilosc
            r.resolved_edge_code.clone(), // 5: Zakladka (kod obrzeży)
            mat_fmt,                      // 6: Faktyczny_Material
            String::new(),                // 7: Dekor (do ręcznego rozdzielenia obrzeży)
            grain_flag.to_string(),       // 8: Sloj
            route_str,                    // 9: Wiercenia (trasa CNC)
            desc_eff,                     // 10: Opis
            r.csv_cabinet.clone(),        // 11: Szafka
            r.csv_room.clone(),           // 12: Pomieszczenie
            client_eff.to_string(),       // 13: Klient
            order_eff.to_string(),        // 14: Nr_Zlecenia
            r.file_stem.clone(),          // 15: Nazwa_Pliku
        ];
        rows.push(rec);
    }

    CsvTableDocument {
        headers,
        rows,
        delimiter: b';',
        use_crlf: true,
        encoding: CsvEncoding::Utf8Bom,
    }
}

/// Zapisuje przepisany plik CSV w standardzie produkcyjnym Tekton (28 kolumn, średnikowy, UTF-8 BOM)
/// obok pliku źródłowego (bez nadpisywania oryginału).
pub fn export_production_csv(
    report: &StepCsvPairingReport,
    client_override: &str,
    order_override: &str,
    fallback_material: &str,
    path: &Path,
) -> Result<usize, String> {
    let doc = build_tekton_standard_csv(report, client_override, order_override, fallback_material);
    let count = doc.rows.len();
    doc.save_to_file(path)?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EdgeBanding, PanelProgram, Point2};

    fn make_panel(id: &str, l: f64, w: f64, t: f64, edges: EdgeBanding) -> PanelProgram {
        PanelProgram {
            id: id.to_string(),
            name: id.to_string(),
            length: l,
            width: w,
            thickness: t,
            material: None,
            grain: GrainDirection::None,
            edges,
            outline: vec![
                Point2::new(0.0, 0.0),
                Point2::new(l, 0.0),
                Point2::new(l, w),
                Point2::new(0.0, w),
            ],
            operations: Vec::new(),
            warnings: Vec::new(),
            flipped_top_bottom: false,
            disabled_ops: Default::default(),
        }
    }

    #[test]
    fn patryk_17col_pairs_by_code_confirms_edges_and_accepts_swapped_dims() {
        let csv_raw = concat!(
            "Kod,Pomieszczenie,Płyta,Grubość,Długość,Szerokość,Ilość,Oklejanie 1dł.,Oklejanie 2dł.,Oklejanie 1szer.,Oklejanie 2szer.,Opis,Numer szafki,Komentarz,m2,Słój,Nr elementu w PDF\r\n",
            "SZ-01-18,Skos,16mm płyta czarna,16,\"425,7\",740,1,1,,,,Cargo 1 – bok prawy,1c,,\"0,315\",,18\r\n",
            "SZ-01-11,Skos,18mm płyta czarna,18,\"215,4\",\"948,5\",1,1,,,,Moduł 1 – bok lewy,1,,\"0,2043\",,11\r\n",
            "PA-01-17,Skos,18mm płyta czarna,18,917,\"948,5\",1,1,,,,moduł 4 – bok prawy,4,,\"0,8698\",,17\r\n",
        );
        let doc = CsvTableDocument::parse_str(csv_raw, CsvEncoding::Utf8).unwrap();

        // SZ-01-18: STEP ma 740 x 425.7 (obrócone L<->W względem CSV 425,7 x 740!) -> powinno przejść jako OK (obrócone L↔W)
        let p1_edges = EdgeBanding {
            face3_left: 0.8,
            ..Default::default()
        };
        let p1 = make_panel("SZ-01-18", 740.0, 425.7, 16.0, p1_edges.clone());

        // SZ-01-11: STEP ma 165.4 x 948.5, CSV ma 215.4 x 948.5 -> teraz Warning (brak auto-naddatków z CSV)
        let p2_edges = EdgeBanding {
            face3_left: 0.8,
            ..Default::default()
        };
        let p2 = make_panel("SZ-01-11", 165.4, 948.5, 18.0, p2_edges.clone());

        // Brak pliku STEP dla PA-01-17 -> powinien trafić jako CsvOnly
        let inputs = vec![
            StepPanelInput {
                panel_idx: 0,
                file_stem: "SZ-01-18_Panel_740x425,7",
                dxf_program: &p1,
                edges: &p1_edges,
                route: MachiningRoute::DrillMachine,
            },
            StepPanelInput {
                panel_idx: 1,
                file_stem: "SZ-01-11_Panel_165,4x948,5",
                dxf_program: &p2,
                edges: &p2_edges,
                route: MachiningRoute::CutOnly,
            },
        ];

        let report = run_step_csv_pairing(&inputs, &doc, "Patryk_formatki_v5 - Dane.csv", true);
        assert_eq!(report.schema, CsvSchemaKind::Project17Col);
        assert_eq!(report.ok_count, 1);
        assert_eq!(report.allowance_count, 0);
        assert_eq!(report.warning_count, 1);
        assert_eq!(report.csv_only_count, 1);

        let r1 = &report.rows[0];
        assert_eq!(r1.code, "SZ-01-18");
        assert_eq!(r1.status, PairingRowStatus::Ok);
        assert_eq!(r1.dim_status, DimVerifyStatus::OkSwapped);
        assert_eq!(r1.csv_material, "16mm płyta czarna");
        assert_eq!(r1.edge_status, EdgeVerifyStatus::Confirmed);
        assert!(r1.allowance.is_none());

        let r2 = &report.rows[1];
        assert_eq!(r2.code, "SZ-01-11");
        assert_eq!(r2.status, PairingRowStatus::Warning);
        assert_eq!(r2.dim_status, DimVerifyStatus::Mismatch);
        assert!(r2.allowance.is_none());

        let r3 = &report.rows[2];
        assert_eq!(r3.code, "PA-01-17");
        assert_eq!(r3.status, PairingRowStatus::CsvOnly);
    }

    #[test]
    fn empty_step_edges_falls_back_to_csv_and_generates_2d2k_code() {
        let csv_raw = concat!(
            "Kod,Płyta,Grubość,Długość,Szerokość,Ilość,Oklejanie 1dł.,Oklejanie 2dł.,Oklejanie 1szer.,Oklejanie 2szer.\r\n",
            "SZ-03-51,18mm akryl,18,929,\"410,7\",2,1,1,1,1\r\n",
        );
        let doc = CsvTableDocument::parse_str(csv_raw, CsvEncoding::Utf8).unwrap();
        let p = make_panel("SZ-03-51", 929.0, 410.7, 18.0, EdgeBanding::default());
        let empty = EdgeBanding::default();
        let inputs = vec![StepPanelInput {
            panel_idx: 0,
            file_stem: "SZ-03-51_Front_929x410,7",
            dxf_program: &p,
            edges: &empty,
            route: MachiningRoute::DrillMachine,
        }];

        let report = run_step_csv_pairing(&inputs, &doc, "test.csv", true);
        assert_eq!(report.warning_count, 1);
        let r = &report.rows[0];
        assert_eq!(r.edge_status, EdgeVerifyStatus::CsvFallback);
        assert_eq!(r.resolved_edge_code, "2K2D");
        assert!(r.effective_edges_override().is_some());
        assert_eq!(r.csv_qty, Some(2));
    }

    #[test]
    fn arbitrary_csv_rewrites_to_tekton_28col_standard_with_overrides() {
        // Dowolny CSV z niestandardowymi nagłówkami, bez kolumny Materiał i bez kolumny Klient
        let csv_raw = concat!(
            "A;B;C;D;E\r\n",
            "SZ-00-02;720;500;18;2\r\n",
            "SZ-00-05;600;400;18;1\r\n",
        );
        let doc = CsvTableDocument::parse_str(csv_raw, CsvEncoding::Utf8).unwrap();

        let e1 = EdgeBanding {
            face1_bottom: 0.8,
            face2_top: 0.8,
            ..Default::default()
        };
        let p1 = make_panel("SZ-00-02", 720.0, 500.0, 18.0, e1.clone());
        let e2 = EdgeBanding::default();
        let p2 = make_panel("SZ-00-05", 600.0, 400.0, 18.0, e2.clone());

        let inputs = vec![
            StepPanelInput {
                panel_idx: 0,
                file_stem: "SZ-00-02_Bok_720x500",
                dxf_program: &p1,
                edges: &e1,
                route: MachiningRoute::DrillMachine,
            },
            StepPanelInput {
                panel_idx: 1,
                file_stem: "SZ-00-05_Polka_600x400",
                dxf_program: &p2,
                edges: &e2,
                route: MachiningRoute::NestingDrill,
            },
        ];

        let report = run_step_csv_pairing(&inputs, &doc, "obcy.csv", false);
        assert!(!report.has_material_col);
        assert!(!report.has_client_col);
        assert_eq!(report.column_map.col_code, Some(0));
        assert_eq!(report.column_map.col_len, Some(1));
        assert_eq!(report.column_map.col_wid, Some(2));
        assert_eq!(report.column_map.col_thk, Some(3));

        let std_doc = build_tekton_standard_csv(
            &report,
            "Jan Kowalski",
            "ZL-2026-99",
            "18mm MDF Biały Mat",
        );
        assert_eq!(std_doc.headers.len(), 16);
        assert_eq!(std_doc.headers[0], "Nr_Szafki");
        assert_eq!(std_doc.headers[5], "Zakladka");
        assert_eq!(std_doc.headers[6], "Faktyczny_Material");
        assert_eq!(std_doc.headers[7], "Dekor");
        assert_eq!(std_doc.headers[9], "Wiercenia");
        assert_eq!(std_doc.headers[13], "Klient");
        assert_eq!(std_doc.headers[14], "Nr_Zlecenia");
        assert_eq!(std_doc.headers[15], "Nazwa_Pliku");
        assert_eq!(std_doc.rows.len(), 2);

        let r0 = &std_doc.rows[0];
        assert_eq!(r0[0], "SZ-00-02");
        assert_eq!(r0[1], "720");
        assert_eq!(r0[2], "500");
        assert_eq!(r0[3], "18");
        assert_eq!(r0[5], "2D0K");
        assert_eq!(r0[6], "18mm MDF Biały Mat");
        assert_eq!(r0[7], "");
        assert_eq!(r0[9], "Wiertarka");
        assert_eq!(r0[13], "Jan Kowalski");
        assert_eq!(r0[14], "ZL-2026-99");
        assert_eq!(r0[15], "SZ-00-02_Bok_720x500");

        let r1 = &std_doc.rows[1];
        assert_eq!(r1[0], "SZ-00-05");
        assert_eq!(r1[9], "Wiercenie Nesting");
        assert_eq!(r1[15], "SZ-00-05_Polka_600x400");
    }

    #[test]
    fn strips_edges_for_hdf_or_3mm_and_marks_acrylic_top_face() {
        let mut e_hdf = EdgeBanding::default();
        e_hdf.face1_bottom = 0.8;
        e_hdf.face2_top = 0.8;
        let mut p_hdf = make_panel("SZ-01-01", 720.0, 500.0, 3.0, e_hdf.clone());
        for pt in p_hdf.outline.iter_mut().take(2) {
            pt.banded = true;
        }

        let mut e_akr = EdgeBanding::default();
        e_akr.face1_bottom = 0.8;
        e_akr.face2_top = 0.8;
        e_akr.face3_left = 0.8;
        e_akr.face4_right = 0.8;
        let p_akr = make_panel("SZ-01-02", 716.0, 396.0, 18.0, e_akr.clone());

        let e_akr_short = e_akr.clone();
        let p_akr_short = make_panel("SZ-01-03", 100.0, 600.0, 18.0, e_akr_short.clone());

        let csv_raw = concat!(
            "Kod;Płyta;Grubość;Długość;Szerokość;Ilość;Oklejanie 1dł.;Oklejanie 2dł.;Oklejanie 1szer.;Oklejanie 2szer.;Opis\r\n",
            "SZ-01-01;HDF Biały;3;720;500;1;PVC;PVC;;;Plecy HDF\r\n",
            "SZ-01-02;18mm Akryl Czarny Połysk;18;716;396;1;1;1;1;1;Front górny\r\n",
            "SZ-01-03;18mm AKR biały mat;18;600;100;1;1;1;1;1;Cokół acrylic\r\n",
        );
        let doc = CsvTableDocument::parse_str(csv_raw, CsvEncoding::Utf8).unwrap();
        let inputs = vec![
            StepPanelInput {
                panel_idx: 0,
                file_stem: "SZ-01-01_Plecy",
                dxf_program: &p_hdf,
                edges: &e_hdf,
                route: MachiningRoute::CutOnly,
            },
            StepPanelInput {
                panel_idx: 1,
                file_stem: "SZ-01-02_Front",
                dxf_program: &p_akr,
                edges: &e_akr,
                route: MachiningRoute::DrillMachine,
            },
            StepPanelInput {
                panel_idx: 2,
                file_stem: "SZ-01-03_Cokol",
                dxf_program: &p_akr_short,
                edges: &e_akr_short,
                route: MachiningRoute::CutOnly,
            },
        ];

        let report = run_step_csv_pairing(&inputs, &doc, "test_reguly.csv", true);
        assert_eq!(report.rows.len(), 3);

        // Reguła 1: HDF 3mm ma całkowicie usunięte obrzeże mimo flag w STEP i CSV
        let r0 = &report.rows[0];
        assert!(r0.force_no_edges_hdf);
        assert_eq!(r0.resolved_edge_code, "0D0K");
        assert_eq!(r0.edge_status, EdgeVerifyStatus::Confirmed);
        assert_eq!(r0.status, PairingRowStatus::Ok);
        let ov0 = r0.effective_edges_override().expect("HDF musi wyczyścić obrzeża");
        assert_eq!(ov0.active_count(), 0);
        assert_eq!(r0.detected_surface_face, None);

        // Reguła 2: AKRYL oraz skrót AKR / acrylic ustawia górną stronę na AcrylicTop
        let r1 = &report.rows[1];
        assert!(!r1.force_no_edges_hdf);
        assert_eq!(r1.detected_surface_face, Some(SurfaceFace::AcrylicTop));

        let r2 = &report.rows[2];
        assert!(!r2.force_no_edges_hdf);
        assert_eq!(r2.detected_surface_face, Some(SurfaceFace::AcrylicTop));
    }

    #[test]
    fn solidcraft_multi_csv_matches_panel_code_and_thickness_before_and_after_pairing() {
        let csv_5 = concat!(
            "No;Cabinet;PanelNo;CustomName;PanelCode;Length [mm];Width [mm];Thickness [mm];Edgeband;Decor;Grain;Qty [pcs];Area [m2]\r\n",
            "1;S05;01;;S05_01;780.0;560.0;18.0;1D0K;Alpine White W980;Solid;1;0.437\r\n",
            "2;S05;02;;S05_02;780.0;560.0;18.0;1D0K;Alpine White W980;Solid;1;0.437\r\n",
            "3;S05;03;;S05_03;664.0;558.0;18.0;1D0K;Alpine White W980;Solid;1;0.371\r\n",
            "8;S05;09;drawer_01_bottom_vbox_slim_500_h210;S05_09_drawer_01_bottom_vbox_slim_500_h210;589.0;476.0;18.0;0D0K;Alpine White W980;Solid;1;0.280\r\n",
        );
        let csv_6 = concat!(
            "No;Cabinet;PanelNo;CustomName;PanelCode;Length [mm];Width [mm];Thickness [mm];Edgeband;Decor;Grain;Qty [pcs];Area [m2]\r\n",
            "1;S06;01;;S06_01;780.0;560.0;18.0;1D0K;Alpine White W980;Solid;1;0.437\r\n",
        );
        let csv_7 = concat!(
            "No;Cabinet;PanelNo;CustomName;PanelCode;Length [mm];Width [mm];Thickness [mm];Edgeband;Decor;Grain;Qty [pcs];Area [m2]\r\n",
            "1;S07;585;;S07_585;558.0;544.0;18.0;0D1K;Alpine White W980;Solid;1;0.304\r\n",
        );
        let d5 = CsvTableDocument::parse_str(csv_5, CsvEncoding::Utf8).unwrap();
        let d6 = CsvTableDocument::parse_str(csv_6, CsvEncoding::Utf8).unwrap();
        let d7 = CsvTableDocument::parse_str(csv_7, CsvEncoding::Utf8).unwrap();

        let p5_3 = make_panel("S05_03_18x558x664", 664.0, 558.0, 18.0, EdgeBanding::default());
        let p5_9 = make_panel(
            "S05_09_drawer_01_bottom_vbox_slim_500_h210_18x476x589",
            589.0,
            476.0,
            18.0,
            EdgeBanding::default(),
        );
        let p6_1 = make_panel("S06_01_18x560x780", 780.0, 560.0, 18.0, EdgeBanding::default());
        let p7_1 = make_panel("S07_585_18x544x558", 558.0, 544.0, 18.0, EdgeBanding::default());

        // 1) Dopasowanie PRZED parowaniem trafia od razu do właściwych grup CSV
        assert!(crate::csv_edges::match_panel_to_csv_doc(&d5, &p5_3.id, &p5_3, &p5_3.edges).is_some());
        assert!(crate::csv_edges::match_panel_to_csv_doc(&d6, &p5_3.id, &p5_3, &p5_3.edges).is_none());
        let m5_3 = crate::csv_edges::match_panel_to_csv_doc(&d5, &p5_3.id, &p5_3, &p5_3.edges).unwrap();
        assert_eq!(m5_3.csv_thickness, Some(18.0), "Nie wolno brać numeru Lp/No jako grubości!");
        assert!(!m5_3.thk_mismatch);
        assert!(crate::csv_edges::match_panel_to_csv_doc(&d5, &p5_9.id, &p5_9, &p5_9.edges).is_some());
        assert!(crate::csv_edges::match_panel_to_csv_doc(&d6, &p6_1.id, &p6_1, &p6_1.edges).is_some());
        assert!(crate::csv_edges::match_panel_to_csv_doc(&d7, &p7_1.id, &p7_1, &p7_1.edges).is_some());

        // 2) partycjonowanie między 3 CSV + przepisanie na standard Tekton
        let panels = vec![
            StepPanelInput {
                panel_idx: 0,
                file_stem: &p5_3.id,
                dxf_program: &p5_3,
                edges: &p5_3.edges,
                route: MachiningRoute::NestingDrill,
            },
            StepPanelInput {
                panel_idx: 1,
                file_stem: &p5_9.id,
                dxf_program: &p5_9,
                edges: &p5_9.edges,
                route: MachiningRoute::CutOnly,
            },
            StepPanelInput {
                panel_idx: 2,
                file_stem: &p6_1.id,
                dxf_program: &p6_1,
                edges: &p6_1.edges,
                route: MachiningRoute::NestingDrill,
            },
            StepPanelInput {
                panel_idx: 3,
                file_stem: &p7_1.id,
                dxf_program: &p7_1,
                edges: &p7_1.edges,
                route: MachiningRoute::NestingDrill,
            },
        ];
        let (per_csv, unmatched) = partition_panels_across_csvs(
            &panels,
            &[(&d5, "d5.csv", None), (&d6, "d6.csv", None), (&d7, "d7.csv", None)],
            true,
        );
        assert!(unmatched.is_empty());
        assert_eq!(per_csv[0], vec![0, 1]);
        assert_eq!(per_csv[1], vec![2]);
        assert_eq!(per_csv[2], vec![3]);

        let sub0: Vec<_> = per_csv[0].iter().map(|&i| panels[i].clone()).collect();
        let rep0 = run_step_csv_pairing(&sub0, &d5, "d5.csv", true);
        assert_eq!(rep0.step_only_count, 0);
        for r in &rep0.rows {
            if r.panel_idx.is_some() {
                assert_eq!(r.csv_thickness, Some(18.0));
                assert!(!r.thk_mismatch);
                assert!(!r.force_no_edges_hdf, "Wiersz No=3 z grubością 18 nie jest HDF/3mm!");
            }
        }

        // 3) Prawdziwy katalog Kuchnia_Zlew jeśli istnieje na dysku (44 STEP + 3 CSV = 19 / 10 / 15)
        let dir = Path::new(r"f:\User\vnsfdg2\Documents\Solid_Dock\STEP\Kuchnia_Zlew");
        if dir.is_dir()
            && dir.join("szafka_700_rozkroj.csv").is_file()
            && dir.join("Szafka_780_zlew_rozkroj.csv").is_file()
            && dir.join("szafka_580_rozkroj.csv").is_file()
        {
            let f5 = CsvTableDocument::load_from_file(&dir.join("szafka_700_rozkroj.csv")).unwrap();
            let f6 = CsvTableDocument::load_from_file(&dir.join("Szafka_780_zlew_rozkroj.csv")).unwrap();
            let f7 = CsvTableDocument::load_from_file(&dir.join("szafka_580_rozkroj.csv")).unwrap();
            let mut stems: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let p = e.path();
                    p.extension()
                        .and_then(|s| s.to_str())
                        .filter(|ext| ext.eq_ignore_ascii_case("step"))
                        .and_then(|_| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
                })
                .collect();
            stems.sort();
            let dummy_progs: Vec<PanelProgram> = stems
                .iter()
                .map(|s| make_panel(s, 780.0, 560.0, 18.0, EdgeBanding::default()))
                .collect();
            let real_inputs: Vec<StepPanelInput<'_>> = stems
                .iter()
                .zip(dummy_progs.iter())
                .enumerate()
                .map(|(i, (s, pr))| StepPanelInput {
                    panel_idx: i,
                    file_stem: s,
                    dxf_program: pr,
                    edges: &pr.edges,
                    route: MachiningRoute::CutOnly,
                })
                .collect();
            let (real_per, real_unmatched) = partition_panels_across_csvs(
                &real_inputs,
                &[
                    (&f5, "szafka_700_rozkroj.csv", None),
                    (&f6, "Szafka_780_zlew_rozkroj.csv", None),
                    (&f7, "szafka_580_rozkroj.csv", None),
                ],
                true,
            );
            assert!(real_unmatched.is_empty(), "Wszystkie 44 STEP powinny dopasować swój CSV");
            assert_eq!(real_per[0].len(), 19);
            assert_eq!(real_per[1].len(), 10);
            assert_eq!(real_per[2].len(), 15);
        }
    }
}

fn fold_pl_lower(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'ą' | 'Ą' => 'a',
            'ć' | 'Ć' => 'c',
            'ę' | 'Ę' => 'e',
            'ł' | 'Ł' => 'l',
            'ń' | 'Ń' => 'n',
            'ó' | 'Ó' => 'o',
            'ś' | 'Ś' => 's',
            'ź' | 'Ź' | 'ż' | 'Ż' => 'z',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

/// Wykrywa płytę HDF lub cienką płytę plecową (~3 mm, np. 2.4–3.6 mm), która nie powinna mieć obrzeży.
pub fn is_hdf_or_3mm_back(
    thickness_step: Option<f64>,
    thickness_csv: Option<f64>,
    texts: &[&str],
) -> bool {
    let is_3mm = [thickness_step, thickness_csv]
        .into_iter()
        .flatten()
        .any(|t| t > 0.5 && (t - 3.0).abs() <= 0.6);
    if is_3mm {
        return true;
    }

    for raw in texts {
        let low = fold_pl_lower(raw);
        if low.is_empty() {
            continue;
        }
        for tok in low.split(|c: char| !c.is_alphanumeric()) {
            if tok == "hdf" || tok.starts_with("hdf") || tok.ends_with("hdf") {
                return true;
            }
        }
    }
    false
}

/// Wykrywa materiał lub opis wskazujący na płytę akrylową (`AKRYL`, `AKR`, `acrylic`, `acrylat`, `PMMA`).
pub fn is_acrylic_material_or_desc(texts: &[&str]) -> bool {
    for raw in texts {
        let low = fold_pl_lower(raw);
        if low.is_empty() {
            continue;
        }
        if low.contains("akryl") || low.contains("acryl") {
            return true;
        }
        for tok in low.split(|c: char| !c.is_alphanumeric()) {
            if tok.is_empty() {
                continue;
            }
            if matches!(tok, "akr" | "akry" | "akrl" | "pmma")
                || (tok.starts_with("akr")
                    && tok.len() > 3
                    && tok[3..].chars().all(|c| c.is_ascii_digit()))
                || (tok.ends_with("akr")
                    && tok.len() > 3
                    && tok[..tok.len() - 3].chars().all(|c| c.is_ascii_digit()))
            {
                return true;
            }
        }
    }
    false
}
