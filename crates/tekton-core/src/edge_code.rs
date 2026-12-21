//! Moduł tłumaczący obrzeża (z czerwonych ścian STEP `Point2::banded` oraz z `EdgeBanding`)
//! na stolarski system oznaczeń `2K2D` / `2D2K`.
//!
//! Kluczowe zasady:
//! - `D` = bok równoległy (lub zbliżony kierunkiem) do dłuższego wymiaru gabarytu (`max(L, W)`),
//! - `K` = bok równoległy (lub zbliżony kierunkiem) do krótszego wymiaru gabarytu (`min(L, W)`),
//! - boki skośne i łukowe traktowane są w kodzie oklejania tak samo jak boki proste (`D` lub `K`, bez osobnego członu `S`),
//! - Ostatnia litera w parze `K`/`D` oznacza bok oklejany NA KOŃCU (DOMINUJĄCY / przykrywający narożniki):
//!   - `2K2D`: najpierw krótkie, potem długie (długie wystają za róg),
//!   - `2D2K`: najpierw długie, potem krótkie (krótkie wystają za róg — np. szuflady).
//! - **Zabezpieczenie agregatów zaoblających**: gdy oklejony jest tylko jeden typ boku (`cnt_d == 0` lub
//!   `cnt_k == 0`), aktywny bok ZAWSZE stoi na pierwszym miejscu (`1D0K`, `2D0K`, `1K0D`, `2K0D` — nigdy `0K1D`).
//! - **Rozróżnienie `BRAK` vs `0D0K`**:
//!   - `BRAK` — gdy w projekcie brak jakiegokolwiek źródła danych o obrzeżach (`has_edge_source == false`),
//!   - `0D0K` — gdy projekt ma źródło danych o obrzeżach, a ta konkretna formatka celowo nie ma okleiny.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use crate::csv_edges::CsvTableDocument;
use crate::model::{EdgeBanding, Point2};

/// Kolejność oklejania boków prostych (określa również, który bok dominuje na narożniku).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EdgeBandOrder {
    /// Krótkie → Długie (`K` przed `D`, np. `2K2D`, `2K1D`) — dłuższy bok dominuje.
    ShortThenLong,
    /// Długie → Krótkie (`D` przed `K`, np. `2D2K`, `2D1K`) — krótszy bok dominuje.
    LongThenShort,
}

impl EdgeBandOrder {
    pub fn label(self) -> &'static str {
        match self {
            Self::ShortThenLong => "K→D (długi dominuje, np. 2K2D)",
            Self::LongThenShort => "D→K (krótki dominuje, np. 2D2K)",
        }
    }
}

/// Szablon dopasowania typu formatki po słowach kluczowych w nazwie pliku.
#[derive(Debug, Clone)]
pub struct PartEdgeTemplate {
    pub name: String,
    pub keywords: Vec<String>,
    pub order: EdgeBandOrder,
}

/// Domyślne szablony typów formatek: wszędzie `K→D`, a dla Szuflad `D→K` (z możliwością przełączenia).
pub fn default_part_edge_templates(drawer_long_then_short: bool) -> Vec<PartEdgeTemplate> {
    let drawer_order = if drawer_long_then_short {
        EdgeBandOrder::LongThenShort
    } else {
        EdgeBandOrder::ShortThenLong
    };
    vec![
        // Szuflada przed Front/Bok, aby nazwy typu „Szuflada_front” / „Szuflada_bok” trafiały do Szuflady!
        PartEdgeTemplate {
            name: "Szuflada".to_string(),
            keywords: vec!["szuflad".into(), "szuf".into()],
            order: drawer_order,
        },
        PartEdgeTemplate {
            name: "Front / Drzwi".to_string(),
            keywords: vec![
                "front".into(),
                "drzwi".into(),
                "klapa".into(),
                "czolo".into(),
            ],
            order: EdgeBandOrder::ShortThenLong,
        },
        PartEdgeTemplate {
            name: "Bok / Przegroda".to_string(),
            keywords: vec!["bok".into(), "przegrod".into(), "sciank".into()],
            order: EdgeBandOrder::ShortThenLong,
        },
        PartEdgeTemplate {
            name: "Wieniec / Półka / Blat".to_string(),
            keywords: vec![
                "wieniec".into(),
                "polk".into(),
                "dno".into(),
                "blat".into(),
                "cokol".into(),
            ],
            order: EdgeBandOrder::ShortThenLong,
        },
        PartEdgeTemplate {
            name: "Listwa / Panel / Blenda".to_string(),
            keywords: vec![
                "listw".into(),
                "panel".into(),
                "blend".into(),
                "pas".into(),
            ],
            order: EdgeBandOrder::ShortThenLong,
        },
    ]
}

/// Rodzaj pojedynczego odcinka konturu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentEdgeKind {
    /// Bok równoległy do dłuższego wymiaru gabarytu (`D`).
    Long,
    /// Bok równoległy do krótszego wymiaru gabarytu (`K`).
    Short,
    /// Bok skośny lub łukowy (`S`).
    Slant,
}

/// Zliczone oklejone boki formatki.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClassifiedEdgeCounts {
    pub long_count: usize,
    pub short_count: usize,
    pub slant_count: usize,
}

impl ClassifiedEdgeCounts {
    pub fn total(self) -> usize {
        self.long_count + self.short_count + self.slant_count
    }
}

/// Wynik tłumaczenia obrzeży na kod oklejania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeCodeResult {
    pub code: String,
    pub counts: ClassifiedEdgeCounts,
    pub order: EdgeBandOrder,
    pub matched_template: Option<String>,
}

/// Klasyfikuje pojedynczy odcinek `a -> b` jako `Long` (`D`) lub `Short` (`K`).
/// Boki skośne i łukowe traktowane są tak samo jak proste — według dominującej osi rozpiętości (`dx` vs `dy`),
/// a przy równej rozpiętości (np. skos 45°) po bliższym wymiarze gabarytu.
pub fn classify_segment(a: Point2, b: Point2, length: f64, width: f64) -> SegmentEdgeKind {
    let dx = (b.x - a.x).abs();
    let dy = (b.y - a.y).abs();
    let len = dx.hypot(dy);
    let axis_tol = (len * 0.02).clamp(0.5, 2.0);
    if dy <= axis_tol && dx > axis_tol {
        // Odcinek poziomy (oś X -> długość `length`)
        if length >= width {
            SegmentEdgeKind::Long
        } else {
            SegmentEdgeKind::Short
        }
    } else if dx <= axis_tol && dy > axis_tol {
        // Odcinek pionowy (oś Y -> szerokość `width`)
        if width > length {
            SegmentEdgeKind::Long
        } else {
            SegmentEdgeKind::Short
        }
    } else if (dx - dy).abs() > 1.0 {
        // Bok skośny lub łuk: przypisz do tej osi gabarytu, wzdłuż której przeważnie biegnie
        if dx > dy {
            if length >= width {
                SegmentEdgeKind::Long
            } else {
                SegmentEdgeKind::Short
            }
        } else if width > length {
            SegmentEdgeKind::Long
        } else {
            SegmentEdgeKind::Short
        }
    } else {
        // Skos ~45° (dx ≈ dy): porównaj długość odcinka z wymiarami D i K gabarytu
        let long_dim = length.max(width);
        let short_dim = length.min(width);
        if (len - long_dim).abs() < (len - short_dim).abs() {
            SegmentEdgeKind::Long
        } else {
            SegmentEdgeKind::Short
        }
    }
}

/// Zlicza oklejone boki (`D`, `K`, `S`) z konturu `Point2` (z flagą `banded`).
pub fn classify_outline_edges(
    outline: &[Point2],
    length: f64,
    width: f64,
) -> ClassifiedEdgeCounts {
    let mut counts = ClassifiedEdgeCounts::default();
    let n = outline.len();
    if n < 3 {
        return counts;
    }
    for i in 0..n {
        let a = outline[i];
        if !a.banded {
            continue;
        }
        let b = outline[(i + 1) % n];
        if (b.x - a.x).hypot(b.y - a.y) < 1.0 {
            continue;
        }
        match classify_segment(a, b, length, width) {
            SegmentEdgeKind::Long => counts.long_count += 1,
            SegmentEdgeKind::Short => counts.short_count += 1,
            SegmentEdgeKind::Slant => counts.slant_count += 1,
        }
    }
    counts
}

/// Zlicza oklejone boki (`D`, `K`) z 4-stronnego `EdgeBanding` (`F1..F4`).
pub fn classify_rect_edges(
    edges: &EdgeBanding,
    length: f64,
    width: f64,
) -> ClassifiedEdgeCounts {
    let horiz = usize::from(edges.face1_bottom > 0.01) + usize::from(edges.face2_top > 0.01);
    let vert = usize::from(edges.face3_left > 0.01) + usize::from(edges.face4_right > 0.01);
    let (long_count, short_count) = if length >= width {
        (horiz, vert)
    } else {
        (vert, horiz)
    };
    ClassifiedEdgeCounts {
        long_count,
        short_count,
        slant_count: 0,
    }
}

/// Dopasowuje szablon kolejności oklejania po nazwie formatki (case-insensitive, bez polskich znaków).
pub fn match_part_edge_template<'a>(
    part_name: &str,
    templates: &'a [PartEdgeTemplate],
) -> Option<&'a PartEdgeTemplate> {
    let norm = normalize_pl_lower(part_name);
    templates
        .iter()
        .find(|t| t.keywords.iter().any(|kw| !kw.is_empty() && norm.contains(kw)))
}

/// Formatuje kod oklejania (`2K2D`, `2D2K`, `1D0K`, `1K0D`, `0D0K`, `BRAK`)
/// zgodnie z twardą regułą bezpieczeństwa agregatów zaoblających oraz rozróżnieniem `BRAK` vs `0D0K`.
/// Boki skośne traktowane są jak zwykłe boki `D` lub `K` (bez dodatkowego członu `S`).
pub fn format_edge_code(
    part_name: &str,
    outline: &[Point2],
    fallback_edges: &EdgeBanding,
    length: f64,
    width: f64,
    has_edge_source: bool,
    templates: &[PartEdgeTemplate],
) -> EdgeCodeResult {
    format_edge_code_with_order(
        part_name,
        outline,
        fallback_edges,
        length,
        width,
        has_edge_source,
        templates,
        None,
    )
}

/// Wariant `format_edge_code` z opcjonalnym ręcznym nadpisaniem kolejności oklejania (`K→D` / `D→K`).
#[allow(clippy::too_many_arguments)]
pub fn format_edge_code_with_order(
    part_name: &str,
    outline: &[Point2],
    fallback_edges: &EdgeBanding,
    length: f64,
    width: f64,
    has_edge_source: bool,
    templates: &[PartEdgeTemplate],
    order_override: Option<EdgeBandOrder>,
) -> EdgeCodeResult {
    let matched = match_part_edge_template(part_name, templates);
    let order = order_override.unwrap_or_else(|| {
        matched
            .map(|t| t.order)
            .unwrap_or(EdgeBandOrder::ShortThenLong)
    });
    let matched_template = matched.map(|t| t.name.clone());

    let counts = if outline.iter().any(|p| p.banded) {
        classify_outline_edges(outline, length, width)
    } else if fallback_edges.active_count() > 0 {
        classify_rect_edges(fallback_edges, length, width)
    } else {
        ClassifiedEdgeCounts::default()
    };

    let d = counts.long_count;
    let k = counts.short_count;

    let code = if d == 0 && k == 0 && counts.slant_count == 0 {
        if has_edge_source {
            "0D0K".to_string()
        } else {
            "BRAK".to_string()
        }
    } else if d > 0 && k == 0 {
        // Twarda reguła: aktywny bok zawsze pierwszy (nigdy 0K1D!)
        format!("{d}D0K")
    } else if k > 0 && d == 0 {
        // Twarda reguła: aktywny bok zawsze pierwszy (nigdy 0D1K!)
        format!("{k}K0D")
    } else if d == 0 && k == 0 {
        "0D0K".to_string()
    } else {
        // Oba typy boków obecne -> kolejność z szablonu
        match order {
            EdgeBandOrder::ShortThenLong => format!("{k}K{d}D"),
            EdgeBandOrder::LongThenShort => format!("{d}D{k}K"),
        }
    };

    EdgeCodeResult {
        code,
        counts,
        order,
        matched_template,
    }
}

/// Odczytuje z gotowego kodu tekstowego (np. `2K2D`, `2D2K`, `2K1D1S`, `GD`, `LP`),
/// która grupa boków dominuje na narożnikach (`D` czy `K`).
pub fn parse_edge_code_dominance(code: &str, fallback: EdgeBandOrder) -> EdgeBandOrder {
    let up = code.trim().trim_end_matches('*').trim().to_ascii_uppercase();
    if up.is_empty() || up == "BRAK" || up == "0" || up == "0D0K" || up == "0K0D" {
        return fallback;
    }
    if up == "GD" {
        return EdgeBandOrder::ShortThenLong;
    }
    if up == "LP" {
        return EdgeBandOrder::LongThenShort;
    }
    // Usuń końcowy człon skośny (np. "1S", "2S"), aby sprawdzić ostatnią literę z pary D/K
    let pos_d = up.rfind('D');
    let pos_k = up.rfind('K');
    match (pos_d, pos_k) {
        (Some(pd), Some(pk)) => {
            if pd > pk {
                EdgeBandOrder::ShortThenLong // D na końcu -> D dominuje (K→D)
            } else {
                EdgeBandOrder::LongThenShort // K na końcu -> K dominuje (D→K)
            }
        }
        (Some(_), None) => EdgeBandOrder::ShortThenLong,
        (None, Some(_)) => EdgeBandOrder::LongThenShort,
        (None, None) => fallback,
    }
}

fn normalize_pl_lower(s: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ConvertOptions;
    use crate::step_parser::parse_and_normalize_step;
    use std::path::Path;

    #[test]
    fn enforces_active_side_first_rule_and_brak_vs_0d0k() {
        let templates = default_part_edge_templates(true);

        // Brak źródła danych o obrzeżach -> BRAK
        let r_brak = format_edge_code(
            "S1_07_Plecy",
            &[],
            &EdgeBanding::default(),
            800.0,
            400.0,
            false,
            &templates,
        );
        assert_eq!(r_brak.code, "BRAK");

        // Jest źródło danych, ale 0 boków oklejonych -> 0D0K
        let r_zero = format_edge_code(
            "S1_07_Plecy",
            &[],
            &EdgeBanding::default(),
            800.0,
            400.0,
            true,
            &templates,
        );
        assert_eq!(r_zero.code, "0D0K");

        // 1 długi, 0 krótkich -> ZAWSZE 1D0K (nigdy 0K1D!)
        let e1d = EdgeBanding {
            face1_bottom: 0.8,
            face2_top: 0.0,
            face3_left: 0.0,
            face4_right: 0.0,
        };
        let r_1d = format_edge_code("S1_17_Polka", &[], &e1d, 600.0, 300.0, true, &templates);
        assert_eq!(r_1d.code, "1D0K");

        // 1 krótki, 0 długich -> ZAWSZE 1K0D
        let e1k = EdgeBanding {
            face1_bottom: 0.0,
            face2_top: 0.0,
            face3_left: 0.8,
            face4_right: 0.0,
        };
        let r_1k = format_edge_code("S1_17_Polka", &[], &e1k, 600.0, 300.0, true, &templates);
        assert_eq!(r_1k.code, "1K0D");
    }

    #[test]
    fn applies_part_type_templates_for_front_and_drawer_and_slants() {
        let templates = default_part_edge_templates(true);
        let all4 = EdgeBanding {
            face1_bottom: 0.8,
            face2_top: 0.8,
            face3_left: 0.8,
            face4_right: 0.8,
        };

        // Front / Drzwi -> K→D (2K2D)
        let r_front = format_edge_code("S1_08_Drzwi", &[], &all4, 1897.0, 407.0, true, &templates);
        assert_eq!(r_front.code, "2K2D");
        assert_eq!(r_front.order, EdgeBandOrder::ShortThenLong);
        assert_eq!(parse_edge_code_dominance(&r_front.code, EdgeBandOrder::LongThenShort), EdgeBandOrder::ShortThenLong);

        // Szuflada -> D→K (2D2K)
        let r_szuf = format_edge_code("S1_13_Szuflada_front", &[], &all4, 500.0, 200.0, true, &templates);
        assert_eq!(r_szuf.code, "2D2K");
        assert_eq!(r_szuf.order, EdgeBandOrder::LongThenShort);
        assert_eq!(parse_edge_code_dominance(&r_szuf.code, EdgeBandOrder::ShortThenLong), EdgeBandOrder::LongThenShort);

        // 5-bok ze ściętym narożnikiem (2 długie, 2 krótkie + skos 100×100 bliższy krótkiemu 300) -> 3K2D (bez członu S)
        let mut pent = vec![
            Point2::new(0.0, 0.0),
            Point2::new(600.0, 0.0),
            Point2::new(600.0, 200.0),
            Point2::new(500.0, 300.0),
            Point2::new(0.0, 300.0),
        ];
        for p in &mut pent {
            p.banded = true;
        }
        let r_pent = format_edge_code("S3_01_Blat_skos", &pent, &EdgeBanding::default(), 600.0, 300.0, true, &templates);
        assert_eq!(r_pent.code, "3K2D");
        assert_eq!(r_pent.counts.slant_count, 0);
        assert_eq!(r_pent.counts.total(), 5);
    }

    #[test]
    fn classifies_real_step_slanted_and_rect_edges_when_present() {
        let templates = default_part_edge_templates(true);
        let p_tri = Path::new(r"d:\WorkerResource\zamkio\paczka_WikiCNC_v5_c\2_STEP\SZ-00-02_Panel_174,3x230,6.step");
        if p_tri.exists() {
            let txt = std::fs::read_to_string(p_tri).expect("read triangle STEP");
            let solid = parse_and_normalize_step(&txt).expect("parse triangle STEP");
            let prog = crate::detector::detect_panel_program_raw(
                &solid,
                "SZ-00-02_Panel_174,3x230,6",
                &ConvertOptions::default(),
            );
            let res = format_edge_code(
                &prog.name,
                &prog.outline,
                &prog.edges,
                prog.length,
                prog.width,
                true,
                &templates,
            );
            assert_eq!(res.counts.total(), 3, "Trójkąt powinien zliczyć 3 boki: {res:?}");
            assert_eq!(res.counts.slant_count, 0, "Kod nie powinien wydzielać osobnego członu S");
            assert!(!res.code.contains('S'), "Kod nie może zawierać litery S: {}", res.code);
            assert_eq!(res.code, "1K2D");
        }

        let p_rect = Path::new(r"d:\WorkerResource\zamkio\paczka_WikiCNC_v5_c\2_STEP\SZ-00-05_Panel_100x2260.step");
        if p_rect.exists() {
            let txt = std::fs::read_to_string(p_rect).expect("read panel STEP");
            let solid = parse_and_normalize_step(&txt).expect("parse panel STEP");
            let prog = crate::detector::detect_panel_program_raw(
                &solid,
                "SZ-00-05_Panel_100x2260",
                &ConvertOptions::default(),
            );
            let res = format_edge_code(
                &prog.name,
                &prog.outline,
                &prog.edges,
                prog.length,
                prog.width,
                true,
                &templates,
            );
            assert!(res.counts.total() >= 3, "Powinien wykryć oklejone boki ze STEP: {res:?}");
        }
    }

    #[test]
    fn sums_banded_edges_per_material_and_thickness_with_waste_pct() {
        let mut p1_edges = EdgeBanding::default();
        p1_edges.face1_bottom = 0.8; // 800
        p1_edges.face3_left = 0.8;   // 400 -> 1200 mm / szt * 2 = 2.40 mb

        let p2_edges = EdgeBanding::default(); // pusta na tym samym materiale -> 0 mb

        // Formatka ze skosem S1 + 1 bokiem F2: F2=600, F4=300, S1=(600,300)->(500,400) sqrt(100^2+100^2)=141.421, F1=500, F3(nie istnieje na F3)
        let mut tri_poly = vec![
            Point2::new(0.0, 0.0),
            Point2::new(600.0, 0.0),
            Point2::new(600.0, 300.0),
            Point2::new(500.0, 400.0),
            Point2::new(0.0, 400.0),
        ];
        tri_poly[0].banded = true; // F2 (y=0), dlugosc 600
        tri_poly[2].banded = true; // skos S1, dlugosc 141.421356

        let mut p3_edges = EdgeBanding::default();
        p3_edges.face2_top = 0.8; // F2 = 600

        let inputs = vec![
            EdgeBandingPanelInput {
                name: "Drzwi_1",
                material: "Akryl Czarny",
                thickness_mm: 18.0,
                qty: 2,
                length: 800.0,
                width: 400.0,
                outline: &[],
                edges: &p1_edges,
            },
            EdgeBandingPanelInput {
                name: "Wieniec_1",
                material: "akryl czarny",
                thickness_mm: 18.0,
                qty: 1,
                length: 800.0,
                width: 400.0,
                outline: &[],
                edges: &p2_edges,
            },
            EdgeBandingPanelInput {
                name: "Blat_skos",
                material: "Dąb Halifax",
                thickness_mm: 36.0,
                qty: 3,
                length: 600.0,
                width: 400.0,
                outline: &tri_poly,
                edges: &p3_edges,
            },
        ];

        let mut waste = BTreeMap::new();
        waste.insert(edge_pair_key("Akryl Czarny", 18.0), 10.0);
        waste.insert(edge_pair_key("Dąb Halifax", 36.0), 15.0);

        let report = build_edge_banding_report(&inputs, &waste, 0.0);
        assert_eq!(report.groups.len(), 2);

        let g18 = &report.groups[0];
        assert!((g18.thickness_mm - 18.0).abs() < 1e-6);
        assert_eq!(g18.panel_types, 2);
        assert_eq!(g18.total_pieces, 3);
        assert!((g18.net_mb - 2.4).abs() < 1e-6);
        assert!((g18.gross_mb() - 2.64).abs() < 1e-6);

        let g36 = &report.groups[1];
        assert!((g36.thickness_mm - 36.0).abs() < 1e-6);
        let expected_p3_net = (600.0 + 100.0_f64.hypot(100.0)) * 3.0 / 1000.0;
        assert!((g36.net_mb - expected_p3_net).abs() < 1e-6);
        assert!((g36.gross_mb() - expected_p3_net * 1.15).abs() < 1e-6);

        let md = format_edge_banding_report_markdown(&report);
        assert!(md.contains("2.40 mb"));
        assert!(md.contains("2.64 mb"));
        let txt = format_edge_banding_report_text(&report);
        assert!(txt.contains("Akryl Czarny"));
        assert!(txt.contains("Dąb Halifax"));
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Zestawienie zużycia obrzeża (mb) per (Materiał, Grubość)
// ─────────────────────────────────────────────────────────────────────────────

/// Lekki rekord wejściowy pojedynczej formatki do wyliczenia sumy obrzeży.
#[derive(Debug, Clone)]
pub struct EdgeBandingPanelInput<'a> {
    pub name: &'a str,
    pub material: &'a str,
    pub thickness_mm: f64,
    pub qty: usize,
    pub length: f64,
    pub width: f64,
    pub outline: &'a [Point2],
    pub edges: &'a EdgeBanding,
}

/// Zsumowane obrzeże dla jednej pary `(Materiał, Grubość)`.
#[derive(Debug, Clone)]
pub struct EdgeBandingPairSummary {
    pub pair_key: String,
    pub material: String,
    pub thickness_mm: f64,
    pub panel_types: usize,
    pub total_pieces: usize,
    pub banded_edges_count: usize,
    pub long_mb: f64,
    pub short_mb: f64,
    pub slant_mb: f64,
    pub net_mb: f64,
    pub waste_pct: f64,
}

impl EdgeBandingPairSummary {
    pub fn gross_mb(&self) -> f64 {
        self.net_mb * (1.0 + self.waste_pct.max(0.0) / 100.0)
    }

    pub fn display_pair_label(&self) -> String {
        let thk_txt = if (self.thickness_mm - self.thickness_mm.round()).abs() < 0.05 {
            format!("{:.0} mm", self.thickness_mm.round())
        } else {
            format!("{:.1} mm", self.thickness_mm)
        };
        let thk_compact = thk_txt.replace(" mm", "mm").to_lowercase();
        let mat_low = self.material.trim().to_lowercase();
        if mat_low.starts_with(&thk_compact)
            || mat_low.starts_with(&thk_txt.to_lowercase())
        {
            self.material.trim().to_string()
        } else {
            format!("{thk_txt} · {}", self.material.trim())
        }
    }
}

/// Pełny raport zapotrzebowania na obrzeże pogrupowany per `(Materiał, Grubość)`.
#[derive(Debug, Clone, Default)]
pub struct EdgeBandingReport {
    pub groups: Vec<EdgeBandingPairSummary>,
    pub total_net_mb: f64,
    pub total_gross_mb: f64,
    pub total_pieces: usize,
    pub total_banded_edges: usize,
    pub source_label: String,
}

/// Kanoniczny klucz pary `(materiał, grubość)` do zapamiętywania zapasu `%`.
pub fn edge_pair_key(material: &str, thickness_mm: f64) -> String {
    let mat_clean = material.trim();
    let mat_norm = if mat_clean.is_empty() {
        "bez materiału".to_string()
    } else {
        mat_clean.to_lowercase()
    };
    let thk_tenths = (thickness_mm.max(0.0) * 10.0).round() as i64;
    format!("{thk_tenths}|{mat_norm}")
}

fn segment_real_length_mm(a: Point2, b: Point2) -> f64 {
    let chord = (b.x - a.x).hypot(b.y - a.y);
    if chord < 1e-6 {
        return 0.0;
    }
    if a.bulge.abs() <= 1e-4 {
        return chord;
    }
    let half_angle = 2.0 * a.bulge.abs().atan();
    let sin_h = half_angle.sin();
    if sin_h.abs() < 1e-6 {
        chord
    } else {
        chord * (half_angle / sin_h)
    }
}

/// Wylicza sumaryczne długości oklejonych krawędzi pojedynczej formatki w `mm`:
/// `(długie_mm, krótkie_mm, skośne_mm, liczba_oklejonych_odcinków)`.
pub fn compute_panel_banded_mm(
    length: f64,
    width: f64,
    outline: &[Point2],
    edges: &EdgeBanding,
) -> (f64, f64, f64, usize) {
    let mut long_mm = 0.0_f64;
    let mut short_mm = 0.0_f64;
    let mut slant_mm = 0.0_f64;
    let mut active_edges = 0usize;

    if outline.len() >= 3 {
        let n = outline.len();
        let tol = 1.0_f64;
        for i in 0..n {
            let a = outline[i];
            let b = outline[(i + 1) % n];
            let seg_len = segment_real_length_mm(a, b);
            if seg_len < 1.0 {
                continue;
            }
            let is_banded = if a.bulge.abs() > 1e-4 {
                a.banded
            } else if (a.y - width).abs() < tol && (b.y - width).abs() < tol {
                edges.get(1) > 0.01
            } else if a.y.abs() < tol && b.y.abs() < tol {
                edges.get(2) > 0.01
            } else if (a.x - length).abs() < tol && (b.x - length).abs() < tol {
                edges.get(3) > 0.01
            } else if a.x.abs() < tol && b.x.abs() < tol {
                edges.get(4) > 0.01
            } else {
                a.banded
            };
            if !is_banded {
                continue;
            }
            active_edges += 1;
            match classify_segment(a, b, length, width) {
                SegmentEdgeKind::Long => long_mm += seg_len,
                SegmentEdgeKind::Short => short_mm += seg_len,
                SegmentEdgeKind::Slant => slant_mm += seg_len,
            }
        }
    } else {
        let (l_is_horiz, l_val, w_val) = if length >= width {
            (true, length, width)
        } else {
            (false, width, length)
        };
        for (face, is_horiz, seg_len) in [
            (1u8, true, length),
            (2u8, true, length),
            (3u8, false, width),
            (4u8, false, width),
        ] {
            if edges.get(face) <= 0.01 || seg_len < 1.0 {
                continue;
            }
            active_edges += 1;
            if is_horiz == l_is_horiz {
                long_mm += l_val;
            } else {
                short_mm += w_val;
            }
        }
    }

    (long_mm, short_mm, slant_mm, active_edges)
}

#[derive(Default)]
struct PairAccum {
    material: String,
    thickness_mm: f64,
    panel_types: usize,
    total_pieces: usize,
    banded_edges_count: usize,
    long_mm: f64,
    short_mm: f64,
    slant_mm: f64,
}

fn finalize_edge_banding_report(
    acc: BTreeMap<String, PairAccum>,
    waste_pct_by_pair: &BTreeMap<String, f64>,
    default_waste_pct: f64,
    source_label: String,
) -> EdgeBandingReport {
    let mut groups: Vec<EdgeBandingPairSummary> = acc
        .into_iter()
        .map(|(pair_key, a)| {
            let long_mb = a.long_mm / 1000.0;
            let short_mb = a.short_mm / 1000.0;
            let slant_mb = a.slant_mm / 1000.0;
            let net_mb = (a.long_mm + a.short_mm + a.slant_mm) / 1000.0;
            let waste_pct = waste_pct_by_pair
                .get(&pair_key)
                .copied()
                .unwrap_or(default_waste_pct)
                .clamp(0.0, 200.0);
            EdgeBandingPairSummary {
                pair_key,
                material: a.material,
                thickness_mm: a.thickness_mm,
                panel_types: a.panel_types,
                total_pieces: a.total_pieces,
                banded_edges_count: a.banded_edges_count,
                long_mb,
                short_mb,
                slant_mb,
                net_mb,
                waste_pct,
            }
        })
        .collect();

    groups.sort_by(|a, b| {
        a.thickness_mm
            .partial_cmp(&b.thickness_mm)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.material.to_lowercase().cmp(&b.material.to_lowercase()))
    });

    let total_net_mb = groups.iter().map(|g| g.net_mb).sum();
    let total_gross_mb = groups.iter().map(|g| g.gross_mb()).sum();
    let total_pieces = groups.iter().map(|g| g.total_pieces).sum();
    let total_banded_edges = groups.iter().map(|g| g.banded_edges_count).sum();

    EdgeBandingReport {
        groups,
        total_net_mb,
        total_gross_mb,
        total_pieces,
        total_banded_edges,
        source_label,
    }
}

/// Buduje zestawienie obrzeży per `(Materiał, Grubość)` na podstawie wczytanych formatek STEP (+ wzbogacenia CSV).
pub fn build_edge_banding_report(
    panels: &[EdgeBandingPanelInput<'_>],
    waste_pct_by_pair: &BTreeMap<String, f64>,
    default_waste_pct: f64,
) -> EdgeBandingReport {
    let mut acc: BTreeMap<String, PairAccum> = BTreeMap::new();
    for p in panels {
        let qty = p.qty.max(1);
        let thk = if p.thickness_mm.is_finite() && p.thickness_mm > 0.0 {
            (p.thickness_mm * 10.0).round() / 10.0
        } else {
            0.0
        };
        let mat_disp = if p.material.trim().is_empty() {
            "Bez materiału"
        } else {
            p.material.trim()
        };
        let key = edge_pair_key(mat_disp, thk);
        let (l_mm, s_mm, sl_mm, edge_cnt) =
            compute_panel_banded_mm(p.length, p.width, p.outline, p.edges);

        let entry = acc.entry(key).or_insert_with(|| PairAccum {
            material: mat_disp.to_string(),
            thickness_mm: thk,
            ..Default::default()
        });
        // Preferuj pisownię z wielką literą jeśli bieżąca jest czysto małymi literami
        if entry
            .material
            .chars()
            .next()
            .is_some_and(|c| c.is_lowercase())
            && mat_disp.chars().next().is_some_and(|c| c.is_uppercase())
        {
            entry.material = mat_disp.to_string();
        }
        entry.panel_types += 1;
        entry.total_pieces += qty;
        entry.banded_edges_count += edge_cnt * qty;
        entry.long_mm += l_mm * qty as f64;
        entry.short_mm += s_mm * qty as f64;
        entry.slant_mm += sl_mm * qty as f64;
    }

    finalize_edge_banding_report(
        acc,
        waste_pct_by_pair,
        default_waste_pct,
        format!("STEP / projekt ({} formatek)", panels.len()),
    )
}

fn parse_csv_num_opt(s: &str) -> Option<f64> {
    let c = s.trim().replace(',', ".");
    if c.is_empty() {
        return None;
    }
    c.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn is_edge_marker_on(raw: &str) -> bool {
    let t = raw.trim().to_ascii_lowercase();
    if t.is_empty() || matches!(t.as_str(), "0" | "-" | "brak" | "nie" | "no" | "false") {
        return false;
    }
    true
}

fn parse_csv_dk_counts(raw: &str) -> Option<(usize, usize)> {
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
    let mut found = false;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && i + 1 < bytes.len() {
            let num = (bytes[i] - b'0') as usize;
            match bytes[i + 1] {
                b'D' | b'L' => {
                    d_cnt += num;
                    found = true;
                    i += 2;
                    continue;
                }
                b'K' | b'W' => {
                    k_cnt += num;
                    found = true;
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if found {
        Some((d_cnt.min(2), k_cnt.min(2)))
    } else {
        None
    }
}

/// Awaryjnie buduje zestawienie obrzeży z samego dokumentu CSV (gdy w projekcie nie ma jeszcze plików STEP).
pub fn build_edge_banding_report_from_csv(
    doc: &CsvTableDocument,
    waste_pct_by_pair: &BTreeMap<String, f64>,
    default_waste_pct: f64,
) -> EdgeBandingReport {
    let find_col = |names: &[&str]| -> Option<usize> {
        doc.headers.iter().position(|h| {
            let low = h.trim().to_ascii_lowercase();
            names.iter().any(|n| low == *n)
        })
    };
    let col_mat = find_col(&["faktyczny_material", "płyta", "plyta", "material", "materiał"])
        .or_else(|| (doc.headers.len() >= 24).then_some(23));
    let col_decor = find_col(&["dekor", "decor", "obrzeze_kolor", "kolor_obrzeza"]);
    let col_thk = find_col(&["lpz", "grubosc", "grubość", "thickness"])
        .or_else(|| (doc.headers.len() >= 4).then_some(3));
    let col_lpx = find_col(&["lpx", "dlugosc", "długość", "length"])
        .or_else(|| (doc.headers.len() >= 4).then_some(1));
    let col_lpy = find_col(&["lpy", "szerokosc", "szerokość", "width"])
        .or_else(|| (doc.headers.len() >= 4).then_some(2));
    let col_qty = find_col(&["ilosc", "ilość", "szt", "qty", "quantity"])
        .or_else(|| (doc.headers.len() >= 5).then_some(4));
    let col_zak = find_col(&["zakladka", "zakładka", "obrzeze", "obrzeże", "edge"])
        .or_else(|| (doc.headers.len() >= 23).then_some(22));
    let col_e1d = find_col(&["oklejanie 1dł.", "oklejanie 1dl.", "oklejanie 1dl", "1dł.", "1dl"]);
    let col_e2d = find_col(&["oklejanie 2dł.", "oklejanie 2dl.", "oklejanie 2dl", "2dł.", "2dl"]);
    let col_e1s = find_col(&["oklejanie 1szer.", "oklejanie 1szer", "1szer.", "1szer"]);
    let col_e2s = find_col(&["oklejanie 2szer.", "oklejanie 2szer", "2szer.", "2szer"]);

    let mut acc: BTreeMap<String, PairAccum> = BTreeMap::new();
    for row in &doc.rows {
        let cell = |c: Option<usize>| -> &str {
            c.and_then(|i| row.get(i)).map(String::as_str).unwrap_or("").trim()
        };
        let Some(lpx) = parse_csv_num_opt(cell(col_lpx)).filter(|&v| v > 1.0) else {
            continue;
        };
        let Some(lpy) = parse_csv_num_opt(cell(col_lpy)).filter(|&v| v > 1.0) else {
            continue;
        };
        let thk = parse_csv_num_opt(cell(col_thk))
            .filter(|&v| v > 0.1)
            .map(|v| (v * 10.0).round() / 10.0)
            .unwrap_or(18.0);
        let qty = parse_csv_num_opt(cell(col_qty))
            .map(|v| v.round().max(1.0) as usize)
            .unwrap_or(1);
        let mat_raw = cell(col_mat);
        let decor_raw = cell(col_decor);
        let mat_disp_owned: String = match (mat_raw.is_empty(), decor_raw.is_empty()) {
            (false, false) => format!("{mat_raw} · {decor_raw}"),
            (false, true) => mat_raw.to_string(),
            (true, false) => decor_raw.to_string(),
            (true, true) => "Bez materiału".to_string(),
        };
        let mat_disp = mat_disp_owned.as_str();

        let long_dim = lpx.max(lpy);
        let short_dim = lpx.min(lpy);

        let (d_cnt, k_cnt) = if col_e1d.is_some() || col_e2d.is_some() || col_e1s.is_some() || col_e2s.is_some() {
            let dc = usize::from(is_edge_marker_on(cell(col_e1d)))
                + usize::from(is_edge_marker_on(cell(col_e2d)));
            let kc = usize::from(is_edge_marker_on(cell(col_e1s)))
                + usize::from(is_edge_marker_on(cell(col_e2s)));
            if dc > 0 || kc > 0 {
                (dc, kc)
            } else {
                parse_csv_dk_counts(cell(col_zak)).unwrap_or((0, 0))
            }
        } else {
            parse_csv_dk_counts(cell(col_zak)).unwrap_or((0, 0))
        };

        let key = edge_pair_key(mat_disp, thk);
        let entry = acc.entry(key).or_insert_with(|| PairAccum {
            material: mat_disp.to_string(),
            thickness_mm: thk,
            ..Default::default()
        });
        entry.panel_types += 1;
        entry.total_pieces += qty;
        entry.banded_edges_count += (d_cnt + k_cnt) * qty;
        entry.long_mm += (d_cnt as f64) * long_dim * qty as f64;
        entry.short_mm += (k_cnt as f64) * short_dim * qty as f64;
    }

    finalize_edge_banding_report(
        acc,
        waste_pct_by_pair,
        default_waste_pct,
        format!("Tabela CSV ({} wierszy)", doc.rows.len()),
    )
}

fn fmt_thk_badge(thk: f64) -> String {
    if (thk - thk.round()).abs() < 0.05 {
        format!("{:.0} mm", thk.round())
    } else {
        format!("{:.1} mm", thk)
    }
}

/// Formatuje zestawienie obrzeży jako dokument Markdown (`.md`).
pub fn format_edge_banding_report_markdown(report: &EdgeBandingReport) -> String {
    let mut out = String::new();
    out.push_str("# Zestawienie zapotrzebowania na obrzeże\n\n");
    if !report.source_label.is_empty() {
        out.push_str(&format!("- **Źródło:** {}\n", report.source_label));
    }
    let active_groups: Vec<&EdgeBandingPairSummary> = report
        .groups
        .iter()
        .filter(|g| g.net_mb > 0.0001)
        .collect();
    out.push_str(&format!(
        "- **Pary materiał + grubość (z obrzeżem):** {}\n",
        active_groups.len()
    ));
    out.push_str(&format!(
        "- **Łącznie netto:** {:.2} mb\n",
        report.total_net_mb
    ));
    out.push_str(&format!(
        "- **Łącznie z zapasem:** {:.2} mb\n\n",
        report.total_gross_mb
    ));

    if active_groups.is_empty() {
        out.push_str("_Brak oklejonych boków w aktywnych formatkach._\n");
        return out;
    }

    out.push_str("| Grubość | Materiał | Pozycje | Szt. | Długie | Krótkie | Skośne | Netto | Zapas | Do zamówienia |\n");
    out.push_str("|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for g in &active_groups {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {:.2} mb | {:.2} mb | {:.2} mb | {:.2} mb | +{:.0}% | **{:.2} mb** |\n",
            fmt_thk_badge(g.thickness_mm),
            g.material.replace('|', "/"),
            g.panel_types,
            g.total_pieces,
            g.long_mb,
            g.short_mb,
            g.slant_mb,
            g.net_mb,
            g.waste_pct,
            g.gross_mb(),
        ));
    }
    out.push_str(&format!(
        "| **SUMA** | | | **{}** | | | | **{:.2} mb** | | **{:.2} mb** |\n",
        report.total_pieces, report.total_net_mb, report.total_gross_mb
    ));
    out
}

/// Formatuje czytelne zestawienie tekstowe (`.txt` i do schowka).
pub fn format_edge_banding_report_text(report: &EdgeBandingReport) -> String {
    let mut out = String::new();
    out.push_str("ZESTAWIENIE OBRZEŻY (mb)\n");
    if !report.source_label.is_empty() {
        out.push_str(&format!("Źródło: {}\n", report.source_label));
    }
    out.push_str(&"─".repeat(72));
    out.push('\n');

    let active_groups: Vec<&EdgeBandingPairSummary> = report
        .groups
        .iter()
        .filter(|g| g.net_mb > 0.0001)
        .collect();
    if active_groups.is_empty() {
        out.push_str("Brak oklejonych boków w aktywnych formatkach.\n");
        return out;
    }

    for g in &active_groups {
        let thk = fmt_thk_badge(g.thickness_mm);
        let extra_slant = if g.slant_mb > 0.001 {
            format!(", S: {:.2} mb", g.slant_mb)
        } else {
            String::new()
        };
        out.push_str(&format!(
            "{:<7} | {:<32} | {:>3} szt. | netto: {:>7.2} mb | zapas: {:>3.0}% | RAZEM: {:>7.2} mb  (D: {:.2}, K: {:.2}{})\n",
            thk,
            g.material,
            g.total_pieces,
            g.net_mb,
            g.waste_pct,
            g.gross_mb(),
            g.long_mb,
            g.short_mb,
            extra_slant,
        ));
    }
    out.push_str(&"─".repeat(72));
    out.push('\n');
    out.push_str(&format!(
        "SUMA CAŁKOWITA: netto {:.2} mb  |  do zamówienia (z zapasem): {:.2} mb\n",
        report.total_net_mb, report.total_gross_mb
    ));
    out
}
