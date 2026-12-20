use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    pub fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }

    pub fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    pub fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    pub fn len(self) -> f64 {
        self.dot(self).sqrt()
    }

    pub fn normalized(self) -> Self {
        let l = self.len();
        if l > 1e-12 {
            Self::new(self.x / l, self.y / l, self.z / l)
        } else {
            Self::new(0.0, 0.0, 0.0)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point2 {
    pub x: f64,
    pub y: f64,
    pub radius2: Option<f64>,
    /// Parametr łuku CAD/DXF `tan(sweep / 4)` na odcinku od tego wierzchołka do następnego (`0.0` = odcinek prosty).
    pub bulge: f64,
    /// Czy odcinek od tego wierzchołka do następnego w `outline` jest oklejony obrzeżem (wykryte ze STEP — także dla skosów i 5. boku).
    pub banded: bool,
}

impl Point2 {
    pub const fn new(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            radius2: None,
            bulge: 0.0,
            banded: false,
        }
    }

    pub const fn with_bulge(x: f64, y: f64, bulge: f64) -> Self {
        Self {
            x,
            y,
            radius2: None,
            bulge,
            banded: false,
        }
    }
}

/// Rozwija zamkniętą pętlę `Point2` (wraz z łukami `bulge`) na gęstą polilinię 2D `[x, y]` do rysowania, pola powierzchni i bboxów.
pub fn tessellate_loop(pts: &[Point2], max_step_deg: f64) -> Vec<[f64; 2]> {
    let n = pts.len();
    if n == 0 {
        return Vec::new();
    }
    let step_rad = max_step_deg.clamp(2.0, 45.0).to_radians();
    let mut out = Vec::with_capacity(n * 2);

    for i in 0..n {
        let a = pts[i];
        let b_pt = pts[(i + 1) % n];
        let b = a.bulge;
        if b.abs() <= 1e-6 {
            out.push([a.x, a.y]);
            continue;
        }
        let dx = b_pt.x - a.x;
        let dy = b_pt.y - a.y;
        let chord2 = dx * dx + dy * dy;
        if chord2 < 1e-10 {
            out.push([a.x, a.y]);
            continue;
        }
        let theta = 4.0 * b.atan();
        let mx = 0.5 * (a.x + b_pt.x);
        let my = 0.5 * (a.y + b_pt.y);
        let k = (1.0 - b * b) / (4.0 * b);
        let cx = mx - dy * k;
        let cy = my + dx * k;
        let r = ((a.x - cx).powi(2) + (a.y - cy).powi(2)).sqrt();
        let a0 = (a.y - cy).atan2(a.x - cx);
        let steps = ((theta.abs() / step_rad).ceil() as usize).clamp(2, 48);
        for s in 0..steps {
            let ang = a0 + theta * (s as f64 / steps as f64);
            out.push([cx + r * ang.cos(), cy + r * ang.sin()]);
        }
    }
    out
}

/// Pole ze znakiem pętli 2D w układzie `(x, y)` (`> 0` dla obiegu CCW, `< 0` dla CW).
pub fn loop_signed_area_2d(pts: &[Point2]) -> f64 {
    let poly = tessellate_loop(pts, 12.0);
    if poly.len() < 3 {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..poly.len() {
        let p = poly[i];
        let q = poly[(i + 1) % poly.len()];
        s += p[0] * q[1] - q[0] * p[1];
    }
    0.5 * s
}

/// Odwraca kolejność wierzchołków zamkniętej pętli BEZ odbicia lustrzanego współrzędnych (`det = +1`):
/// ten sam geometrycznie kształt, ale przeciwny kierunek obiegu (`bulge` zmienia znak i przechodzi na koniec odwróconej krawędzi).
pub fn reverse_loop_same_coords(pts: &mut [Point2]) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let orig = pts.to_vec();
    for k in 0..n {
        let src_v = orig[n - 1 - k];
        let prev_edge_idx = (2 * n - 2 - k) % n;
        pts[k] = Point2 {
            x: src_v.x,
            y: src_v.y,
            radius2: src_v.radius2,
            bulge: -orig[prev_edge_idx].bulge,
            banded: orig[prev_edge_idx].banded,
        };
    }
}

/// Odwraca kolejność wierzchołków zamkniętej pętli PO odbiciu lustrzanym współrzędnych (`det = -1`):
/// odbicie lustrzane zmienia znak kąta łuku, a odwrócenie kierunku krawędzi zmienia go ponownie (`-(-b) = +b`).
pub fn reverse_loop_after_reflection(pts: &mut [Point2]) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let orig = pts.to_vec();
    for k in 0..n {
        let src_v = orig[n - 1 - k];
        let prev_edge_idx = (2 * n - 2 - k) % n;
        pts[k] = Point2 {
            x: src_v.x,
            y: src_v.y,
            radius2: src_v.radius2,
            bulge: orig[prev_edge_idx].bulge,
            banded: orig[prev_edge_idx].banded,
        };
    }
}

/// Buduje 4-ćwiartkowy obrys koła `Point2` (CCW w układzie `(x, y)`, każda ćwiartka `90°`, `bulge = tan(22.5°)`).
pub fn make_circle_loop(cx: f64, cy: f64, radius: f64) -> Vec<Point2> {
    let b = (std::f64::consts::FRAC_PI_8).tan(); // tan(22.5°) = sqrt(2) - 1
    vec![
        Point2::with_bulge(cx, cy - radius, b),
        Point2::with_bulge(cx + radius, cy, b),
        Point2::with_bulge(cx, cy + radius, b),
        Point2::with_bulge(cx - radius, cy, b),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GrainDirection {
    None,
    Length, // L
    Width,  // W
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EdgeBanding {
    /// Face="1" -> Dół (Y = 0)
    pub face1_bottom: f64,
    /// Face="2" -> Góra (Y = Width, przy łapach)
    pub face2_top: f64,
    /// Face="3" -> Lewo (X = 0)
    pub face3_left: f64,
    /// Face="4" -> Prawo (X = Length, przy bolcu)
    pub face4_right: f64,
}

impl EdgeBanding {
    pub fn get(&self, face: u8) -> f64 {
        match face {
            1 => self.face1_bottom,
            2 => self.face2_top,
            3 => self.face3_left,
            4 => self.face4_right,
            _ => 0.0,
        }
    }

    pub fn set(&mut self, face: u8, val: f64) {
        match face {
            1 => self.face1_bottom = val,
            2 => self.face2_top = val,
            3 => self.face3_left = val,
            4 => self.face4_right = val,
            _ => {}
        }
    }

    pub fn cycle_face_dir(&mut self, face: u8, forward: bool) {
        const STEPS: [f64; 4] = [0.0, 0.4, 0.8, 2.0];
        let cur = self.get(face);
        let idx = STEPS
            .iter()
            .position(|v| (v - cur).abs() < 0.05)
            .unwrap_or(0);
        let next_idx = if forward {
            (idx + 1) % STEPS.len()
        } else {
            (idx + STEPS.len() - 1) % STEPS.len()
        };
        self.set(face, STEPS[next_idx]);
    }

    pub fn code_label(&self, face: u8) -> &'static str {
        let v = self.get(face);
        if v <= 0.01 {
            "brak"
        } else if (v - 0.4).abs() < 0.1 {
            "PCV 0.4"
        } else if (v - 0.8).abs() < 0.15 {
            "ABS 0.8"
        } else if (v - 2.0).abs() < 0.2 {
            "ABS 2.0"
        } else {
            "OBRZ"
        }
    }

    pub fn active_count(&self) -> usize {
        [
            self.face1_bottom,
            self.face2_top,
            self.face3_left,
            self.face4_right,
        ]
        .into_iter()
        .filter(|&v| v > 0.01)
        .count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MillStrategy {
    /// Automatyczny dobór wg geometrii (Pocket dla gniazd wewnętrznych, 1 linia dla wręgu <= Øfrez, F5+F6 pod ochronę obrzeża na podcięciach)
    Auto,
    /// Zamknięta kieszeń — przerabia cały środek na trociny (`Pocket="1" Closed="1"`)
    PocketTrociny,
    /// Pojedyncza otwarta linia (`Pocket="0" Closed="0"`, np. wręg frezem Ø12 jednym przejazdem)
    SingleLine,
    /// Otwarty kontur jednym wrzecionem (`Pocket="0" Closed="0"`)
    ContourSingleSpindle,
    /// Kontur podzielony w płaszczyźnie XY na dwa wrzeciona (`F5 Góra` + `F6 Dół`) — oba wchodzą z zewnątrz, chroniąc obrzeże na wyjściu
    ContourDualSpindle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MillOffsetSide {
    /// Automatyczne odsunięcie (po stronie wręgu / odcinanego odpadu)
    Auto,
    /// Środek freza na linii bazowej
    Center,
    /// Frez po lewej stronie kierunku posuwu
    Left,
    /// Frez po prawej stronie kierunku posuwu
    Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MillPathConfig {
    pub strategy: MillStrategy,
    pub offset_side: MillOffsetSide,
    pub reverse_direction: bool,
    pub swap_spindles: bool,
    pub lead_ext_mm: f64,
    /// Odległość punktu podziału od krawędzi wyjścia (mm); `0.0` = automatycznie (w narożniku podcięcia lub 25 mm)
    pub split_from_exit_mm: f64,
    /// Zakładka (overlap) w miejscu spotkania obu wrzecion F5 i F6 (mm)
    pub split_overlap_mm: f64,
    /// `None` = auto (włącza rozbicie na trociny, gdy odcinany klocek przekracza średnicę freza)
    pub hog_scrap_to_sawdust: Option<bool>,
    /// `true` = konwerter sam przesuwa współrzędne X/Y o promień freza i zapisuje `ToolOffset="中"` (100% zgodności z podglądem)
    pub bake_geometric_offset: bool,
}

impl Default for MillPathConfig {
    fn default() -> Self {
        Self {
            strategy: MillStrategy::Auto,
            offset_side: MillOffsetSide::Auto,
            reverse_direction: false,
            swap_spindles: false,
            lead_ext_mm: 8.0,
            split_from_exit_mm: 0.0,
            split_overlap_mm: 4.0,
            hog_scrap_to_sawdust: None,
            bake_geometric_offset: true,
        }
    }
}

impl MillPathConfig {
    pub fn with_lead(lead_ext_mm: f64) -> Self {
        Self {
            lead_ext_mm,
            ..Self::default()
        }
    }

    pub fn is_customized(&self, default_lead: f64) -> bool {
        self.strategy != MillStrategy::Auto
            || self.offset_side != MillOffsetSide::Auto
            || self.reverse_direction
            || self.swap_spindles
            || (self.lead_ext_mm - default_lead).abs() > 0.05
            || self.split_from_exit_mm > 0.05
            || (self.split_overlap_mm - 4.0).abs() > 0.05
            || self.hog_scrap_to_sawdust.is_some()
            || !self.bake_geometric_offset
    }
}

/// Furtka w kodzie dla przyszłego drugiego frezu na nestingu: gdy `true`, `LamelloP14` na `Face 5`
/// będzie można ręcznie przełączyć na `NESTING`.
pub const ALLOW_FACE5_LAMELLO_IN_NESTING: bool = false;

/// Docelowa maszyna przypisana ręcznie (lub automatycznie) do operacji technologicznej.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OpTarget {
    /// Aktualne automatyczne reguły Tektona (dla `ContourCut` domyślnie `Nesting`).
    #[default]
    Auto,
    /// Wykonanie w Nestingu (`DXF`/`CIX`), pominięte w `.SCX` (`Wiertarka`).
    Nesting,
    /// Wykonanie na Wiertarce (`.SCX`), w `DXF`/`CIX` ewentualnie łatane do prostokąta (`ContourCut`).
    DrillScx,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Operation {
    /// Type="1" - horizontal drilling (Face 1..4)
    HorizontalDrill {
        face: u8,
        x: f64,
        y: f64,
        z: f64,
        diameter: f64,
        depth: f64,
    },
    /// Type="2" - vertical drilling (Face 5=top, Face 6=bottom)
    VerticalDrill {
        face: u8,
        x: f64,
        y: f64,
        diameter: f64,
        depth: f64,
        is_through: bool,
        #[serde(default)]
        target: OpTarget,
        /// Przełącznik narzędzia `OTWORY` (dla Ø ≥ 12.5 mm): `true` traktuje otwór jako żółte frezowanie kieszeniowe.
        #[serde(default)]
        mill_as_pocket: bool,
    },
    /// Type="1002" - Lamello P14
    LamelloP14 {
        face: u8,
        direction: char, // 'X' or 'Y'
        x: f64,
        y: f64,
        z: f64,
        length: f64,
        width: f64,
        max_depth: f64,
    },
    /// Złączka meblowa Lamello Cabineo:
    /// - w SCX rozwija się na 3 nakładające się wiercenia pionowe (np. Ø15) + opcjonalne frezowanie kołnierza pod zaślepkę (Type="3")
    /// - w DXF trafia na osobną warstwę `CABINEO`
    LamelloCabineo {
        face: u8,
        edge_face: u8,
        x: f64,
        y: f64,
        drills: [(f64, f64); 3],
        drill_diameter: f64,
        depth: f64,
        collar_depth: Option<f64>,
        body_contour: Vec<Point2>,
        collar_contour: Vec<Point2>,
    },
    /// Nutowanie / Wręg:
    /// - tarcza 4 mm w osi X (`Type="4"`) dla szerokości `4..=12 mm` (1–3 przejścia; zależnie od `prefer_saw`)
    /// - gdy frezem -> pojedyncza otwarta linia pod Ø12 lub kieszeń wg `mill_config` (`Type="3"`)
    Groove {
        face: u8,
        x: f64,
        y: f64,
        z: f64,
        end_x: f64,
        end_y: f64,
        end_z: f64,
        depth: f64,
        width: f64,
        tool_offset: String, // "中", "左", "右"
        is_rabbet: bool,
        prefer_saw: bool,
        mill_config: MillPathConfig,
        #[serde(default)]
        target: OpTarget,
    },
    /// Frezowanie wewnętrzne (`Type="3"`): duże okrągłe otwory (np. Ø60), okienka przelotowe oraz gniazda nieprzelotowe (domyślnie `Pocket="1"` na trociny)
    MillPocket {
        face: u8,
        depth: f64,
        is_through: bool,
        circle: Option<(f64, f64, f64)>,
        contour: Vec<Point2>,
        mill_config: MillPathConfig,
        /// Gdy `true`: wycięcie wykonano wcześniej w nestingu — nie generuje frezowania `Type="3"`,
        /// a jedynie otwór informacyjny w `<Outline>` (szczelina `0.01 mm`) oraz w podglądzie CAD.
        #[serde(default)]
        informative_only: bool,
        #[serde(default)]
        target: OpTarget,
    },
    /// Frezowanie podcięcia w konturze zewnętrznym (`<Outline>`): wycięcia narożne L, zaokrąglenia naroży, podcięcia cokołowe i wcięcia U
    /// Domyślnie (`OpTarget::Auto`) wycinane jest w Nestingu (`KONTUR`); po przestawieniu na `DrillScx`
    /// w DXF/CIX krawędź łatana jest do prostokąta z otwartą linią podglądu, a SCX generuje `Type="3"`.
    ContourCut {
        /// Otwarty łańcuch wierzchołków podcięcia od punktu A (na krawędzi `entry_edge_face`) do punktu B (na `exit_edge_face`),
        /// zorientowany tak, że właściwa formatka leży po PRAWEJ stronie idąc od A do B, a odcinany odpad po LEWEJ.
        chain: Vec<Point2>,
        entry_edge_face: u8,
        exit_edge_face: u8,
        scrap_poly: Vec<Point2>,
        mill_config: MillPathConfig,
        #[serde(default)]
        target: OpTarget,
    },
}

impl Operation {
    /// Zwraca aktualne jawne przypisanie maszyny (`Auto` / `Nesting` / `DrillScx`).
    pub fn op_target(&self) -> OpTarget {
        match self {
            Self::VerticalDrill { target, .. }
            | Self::Groove { target, .. }
            | Self::ContourCut { target, .. } => *target,
            Self::MillPocket {
                target,
                informative_only,
                ..
            } => {
                if *target != OpTarget::Auto {
                    *target
                } else if *informative_only {
                    OpTarget::Nesting
                } else {
                    OpTarget::Auto
                }
            }
            Self::HorizontalDrill { .. }
            | Self::LamelloP14 { .. }
            | Self::LamelloCabineo { .. } => OpTarget::Auto,
        }
    }

    /// Zwraca efektywną maszynę (`Nesting` lub `DrillScx`) po zastosowaniu reguł `Auto`.
    pub fn effective_op_target(&self) -> OpTarget {
        match self {
            Self::ContourCut { target, .. } => match target {
                OpTarget::DrillScx => OpTarget::DrillScx,
                OpTarget::Auto | OpTarget::Nesting => OpTarget::Nesting,
            },
            Self::MillPocket {
                target,
                informative_only,
                ..
            } => match target {
                OpTarget::Nesting => OpTarget::Nesting,
                OpTarget::DrillScx => OpTarget::DrillScx,
                OpTarget::Auto => {
                    if *informative_only {
                        OpTarget::Nesting
                    } else {
                        OpTarget::DrillScx
                    }
                }
            },
            Self::Groove { target, .. } => match target {
                OpTarget::Nesting => OpTarget::Nesting,
                OpTarget::Auto | OpTarget::DrillScx => OpTarget::DrillScx,
            },
            Self::VerticalDrill {
                target,
                face,
                is_through,
                ..
            } => match target {
                OpTarget::Nesting => OpTarget::Nesting,
                OpTarget::DrillScx => OpTarget::DrillScx,
                OpTarget::Auto => {
                    if *is_through || *face != 6 {
                        OpTarget::Nesting
                    } else {
                        OpTarget::DrillScx
                    }
                }
            },
            Self::HorizontalDrill { .. }
            | Self::LamelloP14 { .. }
            | Self::LamelloCabineo { .. } => OpTarget::DrillScx,
        }
    }

    /// Czy tę operację wolno ręcznie przypisać do `NESTING` (DXF/CIX).
    pub fn can_assign_nesting(&self) -> Result<(), &'static str> {
        match self {
            Self::HorizontalDrill { .. } => {
                Err("Otwór boczny można wykonać wyłącznie na Wiertarce.")
            }
            Self::LamelloP14 { face, .. } => {
                if *face <= 4 {
                    Err("Lamello w krawędzi można wykonać wyłącznie na Wiertarce.")
                } else if *face == 5 {
                    if ALLOW_FACE5_LAMELLO_IN_NESTING {
                        Ok(())
                    } else {
                        Err("Lamello na górnej powierzchni (Face 5) jest tymczasowo zablokowane dla Nestingu.")
                    }
                } else {
                    Err("Lamello od spodu (Face 6) można wykonać wyłącznie na Wiertarce.")
                }
            }
            Self::LamelloCabineo { face, .. } => {
                if *face == 6 {
                    Err("Cabineo od spodu (Face 6) wymaga Wiertarki.")
                } else if ALLOW_FACE5_LAMELLO_IN_NESTING {
                    Ok(())
                } else {
                    Err("Złączki Cabineo w Nestingu są tymczasowo zablokowane.")
                }
            }
            Self::VerticalDrill {
                face, is_through, ..
            }
            | Self::MillPocket {
                face, is_through, ..
            } => {
                if !*is_through && *face == 6 {
                    Err("Ślepa operacja od spodu (Face 6) nie może iść w jednostronny Nesting.")
                } else {
                    Ok(())
                }
            }
            Self::Groove { face, .. } => {
                if *face == 6 {
                    Err("Rowek od spodu (Face 6) nie może iść w jednostronny Nesting.")
                } else {
                    Ok(())
                }
            }
            Self::ContourCut { .. } => Ok(()),
        }
    }

    /// Czy przycisk `OTWORY` (toggle wiercenie ↔ żółte frezowanie) działa na tę operację.
    pub fn can_toggle_hole_to_mill(&self) -> bool {
        matches!(self, Self::VerticalDrill { diameter, .. } if *diameter >= 12.5 - 0.01)
    }

    /// Czy operacja jest traktowana jako frezowanie kieszeniowe w podglądzie / DXF.
    pub fn is_hole_milled(&self) -> bool {
        matches!(
            self,
            Self::VerticalDrill {
                mill_as_pocket: true,
                ..
            }
        )
    }

    /// Ustawia przypisanie maszyny (`target`) i utrzymuje zgodność `informative_only` dla `MillPocket`.
    pub fn set_op_target(&mut self, next: OpTarget) {
        match self {
            Self::VerticalDrill { target, .. }
            | Self::Groove { target, .. }
            | Self::ContourCut { target, .. } => *target = next,
            Self::MillPocket {
                target,
                informative_only,
                ..
            } => {
                *target = next;
                *informative_only = next == OpTarget::Nesting;
            }
            Self::HorizontalDrill { .. }
            | Self::LamelloP14 { .. }
            | Self::LamelloCabineo { .. } => {}
        }
    }
}

/// Sprawdza, czy szerokość nutowania / wręgu mieści się w zakresie obsługiwanym przez tarczę piły (`4..=12 mm`).
pub fn groove_can_use_saw_width(width: f64, saw_thickness: f64, max_saw_width: f64) -> bool {
    width >= saw_thickness - 0.05 && width <= max_saw_width + 0.05
}

/// Sprawdza, czy dane nutowanie / wręg zostanie wykonane tarczą piły w osi X (`Type="4"`), czy frezem (`Type="3"`).
pub fn groove_uses_saw_blade(
    face: u8,
    y: f64,
    end_y: f64,
    width: f64,
    is_rabbet: bool,
    prefer_saw: bool,
    saw_thickness: f64,
    max_saw_width: f64,
) -> bool {
    let _ = is_rabbet;
    if !prefer_saw {
        return false;
    }
    if face != 5 {
        return false;
    }
    if (end_y - y).abs() >= 0.05 {
        return false;
    }
    if !groove_can_use_saw_width(width, saw_thickness, max_saw_width) {
        return false;
    }
    true
}

/// Szacowana liczba przejść tarczy `4 mm` dla nutowania wewnętrznego wykonywanego piłą (`1..=3`).
pub fn groove_saw_passes(width: f64, saw_thickness: f64) -> usize {
    let blade = saw_thickness.max(1.0);
    ((width - 0.05) / blade).ceil().max(1.0) as usize
}

/// Wylicza kolejne pozycje środka tarczy (odległość od zewnętrznej krawędzi formatki w mm)
/// dla wieloprzejściowego nutowania wręgu tarczą:
/// - pierwsze przejście ma `1 mm` szerokości tarczy poza formatką (`c_first = B/2 - 1`),
/// - kolejne przejścia dodawane są z `1 mm` zakładką (`krok = B - 1`),
/// - ostatnie przejście domyka dokładnie pełną szerokość wręgu (`c_final = W - B/2`).
pub fn rabbet_saw_pass_offsets_from_edge(rabbet_width: f64, saw_thickness: f64) -> Vec<f64> {
    let b = saw_thickness.max(0.5);
    let overhang = 1.0_f64.min(b * 0.45);
    let overlap = 1.0_f64.min(b * 0.45);
    let step = (b - overlap).max(0.5);

    let c_first = b * 0.5 - overhang;
    let c_final = rabbet_width - b * 0.5;
    if c_final <= c_first + 0.05 {
        return vec![c_final];
    }

    let mut out = vec![c_first];
    let mut cur = c_first;
    while cur + step < c_final - 0.05 {
        cur += step;
        out.push(cur);
    }
    out.push(c_final);
    out
}

/// Przelicza pozycje środka tarczy z `rabbet_saw_pass_offsets_from_edge` na współrzędne `Y` w układzie formatki
/// (dla wręgu przy dolnej krawędzi `Y = panel_width` oraz przy górnej krawędzi `Y = 0`).
pub fn rabbet_saw_pass_y_coords(
    groove_center_y: f64,
    rabbet_width: f64,
    panel_width: f64,
    saw_thickness: f64,
) -> Vec<f64> {
    let offsets = rabbet_saw_pass_offsets_from_edge(rabbet_width, saw_thickness);
    let on_bottom_edge = groove_center_y > panel_width * 0.5;
    offsets
        .into_iter()
        .map(|d| if on_bottom_edge { panel_width - d } else { d })
        .collect()
}

#[derive(Debug, Clone)]
pub struct ConvertOptions {
    pub include_partial_holes: bool,
    pub swap_d11_to_d12: bool,
    pub auto_flip_top_bottom: bool,
    pub skip_empty_panels: bool,
    pub max_side_drill_depth: f64,
    pub horizontal_no_bottom_allowance: f64,
    pub drill_tip_118_max_dia: f64,
    pub max_drill_diameter: f64,
    pub saw_blade_thickness: f64,
    pub max_saw_groove_width: f64,
    pub rabbet_x_use_saw: bool,
    pub top_router_dia: f64,
    pub bottom_spindle_dia: f64,
    pub mill_lead_ext_mm: f64,
    pub detect_contour_undercuts: bool,
    pub lamello_surface_width: f64,
    pub lamello_surface_depth: f64,
    pub lamello_edge_width: f64,
    pub lamello_edge_depth: f64,
    pub lamello_slot_length: f64,
    pub lamello_imbus_diameter: f64,
    pub lamello_imbus_edge_offset: f64,
    pub min_panel_width: f64,
    pub anti_pinch_warning_width: f64,
    pub material: Option<String>,
    pub grain: GrainDirection,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            include_partial_holes: false,
            swap_d11_to_d12: false,
            auto_flip_top_bottom: true,
            skip_empty_panels: true,
            max_side_drill_depth: 50.0,
            horizontal_no_bottom_allowance: 2.0,
            drill_tip_118_max_dia: 12.5,
            max_drill_diameter: 36.0,
            saw_blade_thickness: 4.0,
            max_saw_groove_width: 12.0,
            rabbet_x_use_saw: true,
            top_router_dia: 12.0,
            bottom_spindle_dia: 12.0,
            mill_lead_ext_mm: 8.0,
            detect_contour_undercuts: true,
            lamello_surface_width: 9.8,
            lamello_surface_depth: 14.0,
            lamello_edge_width: 10.15,
            lamello_edge_depth: 14.0,
            lamello_slot_length: 66.0,
            lamello_imbus_diameter: 6.0,
            lamello_imbus_edge_offset: 7.5,
            min_panel_width: 45.0,
            anti_pinch_warning_width: 100.0,
            material: None,
            grain: GrainDirection::Length,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MachiningRoute {
    /// Wymaga 6-stronnej wiertarki Nanxing (poziome, Lamello P14, Cabineo, nuty/wręgi, dwustronne F5+F6)
    DrillMachine,
    /// Jednostronne wiercenia pionowe wykonywane głowicą wiertarską na nestingu (CIX B_GEO)
    NestingDrill,
    /// Tylko rozkrój / frezowanie konturu lub kieszeni na nestingu (bez plakietki wiertarki i bez SCX)
    CutOnly,
}

impl MachiningRoute {
    /// Tekst na plakietce (brak plakietki dla `CutOnly`).
    pub fn badge_label(self) -> Option<&'static str> {
        match self {
            Self::DrillMachine => Some("Wiertarka"),
            Self::NestingDrill => Some("Wiercenie Nesting"),
            Self::CutOnly => None,
        }
    }

    pub fn short_badge_label(self) -> Option<&'static str> {
        match self {
            Self::DrillMachine => Some("Wiertarka"),
            Self::NestingDrill => Some("Wierc. Nesting"),
            Self::CutOnly => None,
        }
    }

    pub fn full_label(self) -> &'static str {
        match self {
            Self::DrillMachine => "Wiertarka",
            Self::NestingDrill => "Wiercenie Nesting",
            Self::CutOnly => "Tylko rozkrój",
        }
    }

    /// Wartość wpisywana do kolumny `Wiercenia` / `TRASA_CNC` w pliku CSV standardu Tekton.
    pub fn csv_label(self) -> &'static str {
        match self {
            Self::DrillMachine => "Wiertarka",
            Self::NestingDrill => "Wiercenie Nesting",
            Self::CutOnly => "Tylko rozkrój",
        }
    }
}

/// Automatycznie wyznacza trasę technologiczną formatki na podstawie wykrytych operacji B-Rep.
/// - `DrillMachine`: poziome wiercenia, Lamello P14, Cabineo, nutowanie/wręgi (`Groove`),
///   lub dwustronne nieprzelotowe operacje (`Face 5` + `Face 6`).
/// - `NestingDrill`: jednostronne wiercenia pionowe (+ ewentualne kieszenie/kontury na nestingu).
/// - `CutOnly`: brak wierceń, nut/wręgów i Lamello (pusta formatka lub samo cięcie konturu/kieszeni).
pub fn classify_panel_route(panel: &PanelProgram) -> MachiningRoute {
    let mut has_vdrill_f5 = false;
    let mut has_vdrill_f6 = false;
    let mut has_vdrill_through = false;
    let mut has_pocket_f5 = false;
    let mut has_pocket_f6 = false;

    for (idx, op) in panel.operations.iter().enumerate() {
        if panel.is_op_disabled(idx) {
            continue;
        }
        match op {
            Operation::HorizontalDrill { .. }
            | Operation::LamelloP14 { .. }
            | Operation::LamelloCabineo { .. } => return MachiningRoute::DrillMachine,
            Operation::Groove { target, .. } => {
                if *target != OpTarget::Nesting {
                    return MachiningRoute::DrillMachine;
                }
            }
            Operation::VerticalDrill {
                face,
                is_through,
                target,
                ..
            } => {
                if *target == OpTarget::DrillScx {
                    return MachiningRoute::DrillMachine;
                }
                if *target == OpTarget::Nesting {
                    has_vdrill_through = true;
                } else if *is_through {
                    has_vdrill_through = true;
                } else if *face == 6 {
                    has_vdrill_f6 = true;
                } else {
                    has_vdrill_f5 = true;
                }
            }
            Operation::MillPocket {
                face,
                is_through,
                informative_only,
                target,
                ..
            } => {
                if *target == OpTarget::DrillScx {
                    return MachiningRoute::DrillMachine;
                }
                let is_nest = *target == OpTarget::Nesting || *informative_only;
                if !*is_through && !is_nest {
                    if *face == 6 {
                        has_pocket_f6 = true;
                    } else {
                        has_pocket_f5 = true;
                    }
                }
            }
            Operation::ContourCut { target, .. } => {
                if *target == OpTarget::DrillScx {
                    return MachiningRoute::DrillMachine;
                }
            }
        }
    }

    let has_top_blind = has_vdrill_f5 || has_pocket_f5;
    let has_bot_blind = has_vdrill_f6 || has_pocket_f6;
    if has_top_blind && has_bot_blind {
        return MachiningRoute::DrillMachine;
    }
    if has_vdrill_f5 || has_vdrill_f6 || has_vdrill_through {
        return MachiningRoute::NestingDrill;
    }
    MachiningRoute::CutOnly
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelProgram {
    pub id: String,
    pub name: String,
    pub length: f64,
    pub width: f64,
    pub thickness: f64,
    pub material: Option<String>,
    pub grain: GrainDirection,
    pub outline: Vec<Point2>,
    pub operations: Vec<Operation>,
    pub edges: EdgeBanding,
    pub warnings: Vec<String>,
    pub flipped_top_bottom: bool,
    /// Indeksy operacji z `operations` całkowicie dezaktywowanych przez użytkownika
    /// (wyszarzone na podglądzie, pomijane w SCX/DXF/CIX/klasyfikacji tras, zapisywane w `.tek-part`).
    #[serde(default)]
    pub disabled_ops: BTreeSet<usize>,
}

impl PanelProgram {
    pub fn is_op_disabled(&self, idx: usize) -> bool {
        self.disabled_ops.contains(&idx)
    }

    pub fn set_op_disabled(&mut self, idx: usize, disabled: bool) {
        if disabled {
            self.disabled_ops.insert(idx);
        } else {
            self.disabled_ops.remove(&idx);
        }
    }

    pub fn disabled_ops_count(&self) -> usize {
        self.disabled_ops
            .iter()
            .filter(|&&i| i < self.operations.len())
            .count()
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Operation::HorizontalDrill {
                face,
                x,
                y,
                z,
                diameter,
                depth,
            } => write!(
                f,
                "H-Drill F{face} Ø{diameter:.1} d={depth:.2} @ ({x:.2}, {y:.2}, Z={z:.2})"
            ),
            Operation::VerticalDrill {
                face,
                x,
                y,
                diameter,
                depth,
                is_through,
                ..
            } => write!(
                f,
                "V-Drill F{face} Ø{diameter:.1} d={depth:.2}{} @ ({x:.2}, {y:.2})",
                if *is_through { " [THRU]" } else { "" }
            ),
            Operation::LamelloP14 {
                face,
                direction,
                x,
                y,
                z,
                width,
                ..
            } => write!(
                f,
                "Lamello P14 F{face} dir={direction} W={width:.2} @ ({x:.2}, {y:.2}, Z={z:.2})"
            ),
            Operation::LamelloCabineo {
                face,
                edge_face,
                x,
                y,
                drill_diameter,
                depth,
                collar_depth,
                ..
            } => {
                if let Some(cd) = collar_depth {
                    write!(
                        f,
                        "Lamello Cabineo F{face} (kraw. F{edge_face}) 3×Ø{drill_diameter:.1} d={depth:.1} + kołnierz d={cd:.1} @ ({x:.1}, {y:.1})"
                    )
                } else {
                    write!(
                        f,
                        "Lamello Cabineo F{face} (kraw. F{edge_face}) 3×Ø{drill_diameter:.1} d={depth:.1} @ ({x:.1}, {y:.1})"
                    )
                }
            }
            Operation::Groove {
                face,
                x,
                y,
                end_x,
                end_y,
                width,
                depth,
                is_rabbet,
                prefer_saw,
                ..
            } => {
                let kind_lbl = if *is_rabbet { "Wręg" } else { "Nuta" };
                let uses_saw =
                    groove_uses_saw_blade(*face, *y, *end_y, *width, *is_rabbet, *prefer_saw, 4.0, 12.0);
                let tool_lbl = if uses_saw { "tarcza X" } else { "frez ATC" };
                write!(
                    f,
                    "{kind_lbl} ({tool_lbl}) F{face} W={width:.1} d={depth:.1} ({x:.1},{y:.1})->({end_x:.1},{end_y:.1})"
                )
            }
            Operation::MillPocket {
                face,
                depth,
                is_through,
                circle,
                contour,
                informative_only,
                ..
            } => {
                let thru = if *is_through { " [PRZELOT]" } else { "" };
                let kind_tag = if *informative_only {
                    "[INF. Z NESTINGU]"
                } else {
                    "[Pocket]"
                };
                if let Some((cx, cy, dia)) = circle {
                    write!(
                        f,
                        "Otwór frezowany F{face} Ø{dia:.1} d={depth:.1}{thru} @ ({cx:.1}, {cy:.1}) {kind_tag}"
                    )
                } else {
                    write!(
                        f,
                        "Frezowanie / Gniazdo F{face} ({} pkt) d={depth:.1}{thru} {kind_tag}",
                        contour.len()
                    )
                }
            }
            Operation::ContourCut {
                chain,
                entry_edge_face,
                exit_edge_face,
                ..
            } => write!(
                f,
                "Podcięcie konturu (kraw. F{entry_edge_face}->F{exit_edge_face}, {} pkt)",
                chain.len()
            ),
        }
    }
}

#[cfg(test)]
mod op_target_tests {
    use super::*;

    fn base_panel(ops: Vec<Operation>) -> PanelProgram {
        PanelProgram {
            id: "T".into(),
            name: "TEST".into(),
            length: 600.0,
            width: 400.0,
            thickness: 18.0,
            material: None,
            grain: GrainDirection::None,
            outline: vec![],
            operations: ops,
            edges: EdgeBanding::default(),
            warnings: vec![],
            flipped_top_bottom: false,
            disabled_ops: BTreeSet::new(),
        }
    }

    #[test]
    fn contour_cut_auto_defaults_to_nesting_and_one_drill_scx_elevates_route() {
        let mk_cut = |target| Operation::ContourCut {
            chain: vec![Point2::new(0.0, 40.0), Point2::new(40.0, 0.0)],
            entry_edge_face: 4,
            exit_edge_face: 1,
            scrap_poly: vec![],
            mill_config: MillPathConfig::default(),
            target,
        };
        let p_auto = base_panel(vec![mk_cut(OpTarget::Auto), mk_cut(OpTarget::Auto)]);
        assert_eq!(p_auto.operations[0].effective_op_target(), OpTarget::Nesting);
        assert_eq!(classify_panel_route(&p_auto), MachiningRoute::CutOnly);

        let p_drill = base_panel(vec![mk_cut(OpTarget::Auto), mk_cut(OpTarget::DrillScx)]);
        assert_eq!(classify_panel_route(&p_drill), MachiningRoute::DrillMachine);
    }

    #[test]
    fn can_assign_nesting_and_holes_rules() {
        let h_drill = Operation::HorizontalDrill {
            face: 1,
            x: 100.0,
            y: 0.0,
            z: 9.0,
            diameter: 8.0,
            depth: 30.0,
        };
        assert!(h_drill.can_assign_nesting().is_err());

        let lam_edge = Operation::LamelloP14 {
            face: 1,
            direction: 'X',
            x: 100.0,
            y: 0.0,
            z: 9.0,
            length: 66.0,
            width: 9.8,
            max_depth: 14.0,
        };
        assert!(lam_edge.can_assign_nesting().is_err());

        let lam_f5 = Operation::LamelloP14 {
            face: 5,
            direction: 'X',
            x: 100.0,
            y: 100.0,
            z: 18.0,
            length: 66.0,
            width: 9.8,
            max_depth: 14.0,
        };
        assert_eq!(lam_f5.can_assign_nesting().is_ok(), ALLOW_FACE5_LAMELLO_IN_NESTING);

        let v_f6_blind = Operation::VerticalDrill {
            face: 6,
            x: 100.0,
            y: 100.0,
            diameter: 15.0,
            depth: 12.0,
            is_through: false,
            target: OpTarget::Auto,
            mill_as_pocket: false,
        };
        assert!(v_f6_blind.can_assign_nesting().is_err());
        assert!(v_f6_blind.can_toggle_hole_to_mill());

        let v_small = Operation::VerticalDrill {
            face: 5,
            x: 100.0,
            y: 100.0,
            diameter: 12.0,
            depth: 12.0,
            is_through: false,
            target: OpTarget::Auto,
            mill_as_pocket: false,
        };
        assert!(v_small.can_assign_nesting().is_ok());
        assert!(!v_small.can_toggle_hole_to_mill());

        let v_12_5 = Operation::VerticalDrill {
            face: 5,
            x: 100.0,
            y: 100.0,
            diameter: 12.5,
            depth: 18.0,
            is_through: true,
            target: OpTarget::Auto,
            mill_as_pocket: false,
        };
        assert!(v_12_5.can_toggle_hole_to_mill());
    }

    #[test]
    fn disabled_ops_are_ignored_by_route_classifier() {
        let mut p = base_panel(vec![
            Operation::HorizontalDrill {
                face: 1,
                x: 100.0,
                y: 0.0,
                z: 9.0,
                diameter: 8.0,
                depth: 30.0,
            },
            Operation::VerticalDrill {
                face: 5,
                x: 200.0,
                y: 100.0,
                diameter: 5.0,
                depth: 12.0,
                is_through: false,
                target: OpTarget::Auto,
                mill_as_pocket: false,
            },
        ]);
        assert_eq!(classify_panel_route(&p), MachiningRoute::DrillMachine);
        p.set_op_disabled(0, true);
        assert_eq!(classify_panel_route(&p), MachiningRoute::NestingDrill);
        assert_eq!(p.disabled_ops_count(), 1);
        p.set_op_disabled(1, true);
        assert_eq!(classify_panel_route(&p), MachiningRoute::CutOnly);
        assert_eq!(p.disabled_ops_count(), 2);
    }
}
