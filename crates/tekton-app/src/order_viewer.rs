//! Nowe okno `.dlg` „Dane zamówienia” (`order_viewer.rs`) na bazie typowanego modelu `OrderPartRow`.
//! Plik CSV służy wyłącznie do importu i eksportu; edycja, zaznaczanie przeciąganiem,
//! kopiuj/wklej CSV, prawy panel masowej edycji i zakładka „Obrzeża (mb)” działają na żywo.

use crate::theme::*;
use crate::ui_kit::{self, BtnSpec, Icon};
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Id, Key, Layout, Margin, Order, Rect,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};
use tekton_core::csv_edges::{CsvEncoding, CsvTableDocument, TEKTON_STANDARD_CSV_HEADERS};
use tekton_core::edge_code::{EdgeBandingPanelInput, build_edge_banding_report};
use tekton_core::model::{GrainDirection, MachiningRoute};
use tekton_core::step_csv_pairing::extract_part_code;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsvModalTab {
    Table,
    EdgeBanding,
}

/// Zsynchronizowane pola pojedynczej formatki wysyłane z powrotem do trybu **Formatka** i **Nesting**.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderRowSync {
    pub file_stem: String,
    pub code: String,
    pub qty: usize,
    pub material: String,
    pub grain: Option<GrainDirection>,
    pub route: Option<MachiningRoute>,
    pub client: String,
    pub order_no: String,
    pub description: String,
    pub edge_code: String,
}

/// Pełny rekord źródłowy przekazywany z aplikacji (wszystkie formatki STEP + dopasowane dane CSV).
#[derive(Debug, Clone)]
pub struct OrderRowSeed {
    pub file_stem: String,
    pub code: String,
    pub length: f64,
    pub width: f64,
    pub thickness: f64,
    pub qty: usize,
    pub edge_code: String,
    pub material: String,
    pub grain: GrainDirection,
    pub route: MachiningRoute,
    pub client: String,
    pub order_no: String,
    pub description: String,
    pub cabinet: String,
    pub room: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CsvViewerAction {
    None,
    /// Użytkownik zapisał zmiany do bieżącego pliku CSV — należy odświeżyć obrzeża w projekcie.
    SavedCurrent(PathBuf),
    /// Użytkownik wyeksportował CSV pod nową ścieżkę.
    ExportedAs(PathBuf),
    /// Użytkownik kliknął „Importuj CSV…”.
    RequestLoadCsv,
    /// Użytkownik kliknął „Zastosuj i zapisz” — synchronizuje sztuki, materiał, słój, trasę itp. z Formatką i Nestingiem.
    SyncOrders(Vec<OrderRowSync>),
}

/// Wewnętrzny, typowany wiersz zamówienia (CSV jest tylko formatem wejścia/wyjścia).
#[derive(Debug, Clone, PartialEq)]
struct OrderPartRow {
    id: u64,
    code: String,
    length: f64,
    width: f64,
    thickness: f64,
    qty: usize,
    edge_code: String,
    material: String,
    grain: GrainDirection,
    route: MachiningRoute,
    client: String,
    order_no: String,
    description: String,
    cabinet: String,
    room: String,
    file_stem: String,
}

impl OrderPartRow {
    fn to_sync(&self) -> OrderRowSync {
        OrderRowSync {
            file_stem: self.file_stem.clone(),
            code: self.code.clone(),
            qty: self.qty.max(1),
            material: self.material.clone(),
            grain: Some(self.grain),
            route: Some(self.route),
            client: self.client.clone(),
            order_no: self.order_no.clone(),
            description: self.description.clone(),
            edge_code: self.edge_code.clone(),
        }
    }

    fn dim_text(&self) -> String {
        format!(
            "{}×{}×{}",
            fmt_num_short(self.length),
            fmt_num_short(self.width),
            fmt_num_short(self.thickness)
        )
    }

    fn field_text(&self, col: ColKey) -> String {
        match col {
            ColKey::Chk | ColKey::Num => String::new(),
            ColKey::Code => self.code.clone(),
            ColKey::Dim => self.dim_text(),
            ColKey::Qty => self.qty.to_string(),
            ColKey::Edge => self.edge_code.clone(),
            ColKey::Mat => self.material.clone(),
            ColKey::Grain => grain_short(self.grain).to_string(),
            ColKey::Route => route_short(self.route).to_string(),
            ColKey::Client => self.client.clone(),
            ColKey::Order => self.order_no.clone(),
            ColKey::Desc => self.description.clone(),
        }
    }

    fn set_editable_field(&mut self, col: ColKey, val: &str) {
        let t = val.trim();
        match col {
            ColKey::Code => self.code = t.to_string(),
            ColKey::Qty => {
                if let Ok(q) = t.replace(',', ".").parse::<f64>() {
                    self.qty = q.round().max(1.0) as usize;
                }
            }
            ColKey::Edge => self.edge_code = t.to_ascii_uppercase(),
            ColKey::Mat => self.material = t.to_string(),
            ColKey::Client => self.client = t.to_string(),
            ColKey::Order => self.order_no = t.to_string(),
            ColKey::Desc => self.description = t.to_string(),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColKey {
    Chk,
    Num,
    Code,
    Dim,
    Qty,
    Edge,
    Mat,
    Grain,
    Route,
    Client,
    Order,
    Desc,
}

impl ColKey {
    const ALL: [ColKey; 12] = [
        ColKey::Chk,
        ColKey::Num,
        ColKey::Code,
        ColKey::Dim,
        ColKey::Qty,
        ColKey::Edge,
        ColKey::Mat,
        ColKey::Grain,
        ColKey::Route,
        ColKey::Client,
        ColKey::Order,
        ColKey::Desc,
    ];

    fn label(self) -> &'static str {
        match self {
            ColKey::Chk => "",
            ColKey::Num => "#",
            ColKey::Code => "Kod",
            ColKey::Dim => "Wymiar",
            ColKey::Qty => "Szt.",
            ColKey::Edge => "Obrzeże",
            ColKey::Mat => "Materiał",
            ColKey::Grain => "Słój",
            ColKey::Route => "Trasa",
            ColKey::Client => "Klient",
            ColKey::Order => "Zlecenie",
            ColKey::Desc => "Opis",
        }
    }

    fn bounds(self) -> (f32, f32) {
        match self {
            ColKey::Chk => (30.0, 30.0),
            ColKey::Num => (38.0, 38.0),
            ColKey::Code => (76.0, 120.0),
            ColKey::Dim => (108.0, 140.0),
            ColKey::Qty => (48.0, 62.0),
            ColKey::Edge => (76.0, 96.0),
            ColKey::Mat => (140.0, 260.0),
            ColKey::Grain => (68.0, 78.0),
            ColKey::Route => (74.0, 92.0),
            ColKey::Client => (88.0, 160.0),
            ColKey::Order => (96.0, 150.0),
            ColKey::Desc => (150.0, 320.0),
        }
    }

    fn editable(self) -> bool {
        matches!(
            self,
            ColKey::Code
                | ColKey::Qty
                | ColKey::Edge
                | ColKey::Mat
                | ColKey::Client
                | ColKey::Order
                | ColKey::Desc
        )
    }

    fn is_mono(self) -> bool {
        matches!(
            self,
            ColKey::Num | ColKey::Code | ColKey::Dim | ColKey::Qty | ColKey::Edge | ColKey::Order
        )
    }

    fn idx(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuickFilter {
    All,
    NoMaterial,
    Drill,
    Nesting,
}

#[derive(Debug, Clone)]
struct EdgeGroupSummary {
    key: String,
    label: String,
    missing_mat: bool,
    thickness: f64,
    qty_sum: usize,
    net_mb: f64,
    row_ids: Vec<u64>,
}

pub struct CsvViewerModal {
    pub open: bool,
    file_path: Option<PathBuf>,
    doc: Option<CsvTableDocument>,
    rows: Vec<OrderPartRow>,
    next_id: u64,
    undo_stack: Vec<Vec<OrderPartRow>>,
    dirty: bool,
    status_msg: Option<(String, bool)>,

    // Widok / filtrowanie / sortowanie
    active_tab: CsvModalTab,
    search_query: String,
    quick_filter: QuickFilter,
    sort_by_thickness_desc: bool,
    col_widths: [f32; 12],
    needs_autofit: bool,
    resizing_col: Option<(usize, f32, f32)>, // (col_idx, start_x, start_w)

    // Zaznaczenie i edycja
    selected_ids: HashSet<u64>,
    anchor_id: Option<u64>,
    active_cell: Option<(u64, ColKey)>,
    drag_select_active: bool,
    editing_cell: Option<(u64, ColKey)>,
    editing_buf: String,
    focus_edit_next: bool,

    // Prawy panel: Edycja zaznaczonych
    insp_mat: String,
    insp_client: String,
    insp_order: String,
    insp_route: Option<MachiningRoute>,
    insp_grain: Option<GrainDirection>,
    insp_dirty_key: u64,
    last_sel_signature: u64,

    // Zakładka Obrzeża (mb)
    roll_len_by_group: BTreeMap<String, f64>,
    default_roll_len_m: f64,
    edge_ppm: Option<(String, egui::Pos2)>,
}

impl Default for CsvViewerModal {
    fn default() -> Self {
        let mut widths = [100.0; 12];
        for c in ColKey::ALL {
            widths[c.idx()] = c.bounds().0;
        }
        Self {
            open: false,
            file_path: None,
            doc: None,
            rows: Vec::new(),
            next_id: 1,
            undo_stack: Vec::new(),
            dirty: false,
            status_msg: None,
            active_tab: CsvModalTab::Table,
            search_query: String::new(),
            quick_filter: QuickFilter::All,
            sort_by_thickness_desc: true,
            col_widths: widths,
            needs_autofit: true,
            resizing_col: None,
            selected_ids: HashSet::new(),
            anchor_id: None,
            active_cell: None,
            drag_select_active: false,
            editing_cell: None,
            editing_buf: String::new(),
            focus_edit_next: false,
            insp_mat: String::new(),
            insp_client: String::new(),
            insp_order: String::new(),
            insp_route: None,
            insp_grain: None,
            insp_dirty_key: 0,
            last_sel_signature: 0,
            roll_len_by_group: BTreeMap::new(),
            default_roll_len_m: 75.0,
            edge_ppm: None,
        }
    }
}

impl CsvViewerModal {
    pub fn open_file(&mut self, path: &Path) -> Result<(), String> {
        let doc = CsvTableDocument::load_from_file(path)?;
        self.replace_document(doc, Some(path.to_path_buf()));
        self.open = true;
        Ok(())
    }

    pub fn close(&mut self) {
        self.open = false;
        self.editing_cell = None;
        self.edge_ppm = None;
        self.drag_select_active = false;
        self.resizing_col = None;
    }

    pub fn clear(&mut self) {
        self.open = false;
        self.file_path = None;
        self.doc = None;
        self.rows.clear();
        self.undo_stack.clear();
        self.dirty = false;
        self.status_msg = None;
        self.selected_ids.clear();
        self.anchor_id = None;
        self.active_cell = None;
        self.editing_cell = None;
        self.edge_ppm = None;
        self.needs_autofit = true;
    }

    pub fn load_file_silent(&mut self, path: &Path) -> Result<(), String> {
        let doc = CsvTableDocument::load_from_file(path)?;
        self.replace_document(doc, Some(path.to_path_buf()));
        Ok(())
    }

    pub fn replace_document(&mut self, doc: CsvTableDocument, file_path: Option<PathBuf>) {
        if let Some(p) = file_path {
            self.file_path = Some(p);
        }
        self.rows = parse_rows_from_doc(&doc, &mut self.next_id);
        self.doc = Some(doc);
        self.undo_stack.clear();
        self.dirty = false;
        self.status_msg = None;
        self.selected_ids.clear();
        self.anchor_id = None;
        self.active_cell = None;
        self.editing_cell = None;
        self.edge_ppm = None;
        self.needs_autofit = true;
        self.last_sel_signature = u64::MAX;
    }

    pub fn document(&self) -> Option<&CsvTableDocument> {
        self.doc.as_ref()
    }

    pub fn document_mut(&mut self) -> Option<&mut CsvTableDocument> {
        self.doc.as_mut()
    }

    pub fn file_path(&self) -> Option<&Path> {
        self.file_path.as_deref()
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn open_and_focus_row(&mut self, source_row_idx: Option<usize>) {
        if let Some(doc) = self.doc.as_ref() {
            if self.rows.is_empty() && !doc.rows.is_empty() {
                self.rows = parse_rows_from_doc(doc, &mut self.next_id);
                self.needs_autofit = true;
            }
            self.active_tab = CsvModalTab::Table;
            self.open = true;
            if let Some(ri) = source_row_idx {
                if let Some(r) = self.rows.get(ri) {
                    self.selected_ids.clear();
                    self.selected_ids.insert(r.id);
                    self.anchor_id = Some(r.id);
                    self.active_cell = Some((r.id, ColKey::Mat));
                    self.last_sel_signature = u64::MAX;
                }
            }
            self.status_msg = None;
        }
    }

    pub fn open_edge_banding_tab(&mut self) {
        self.active_tab = CsvModalTab::EdgeBanding;
        self.status_msg = None;
        self.open = true;
    }

    /// Zasila tabelę **bezpośrednio wszystkimi formatkami z aplikacji** (również tymi bez CSV)
    /// — dzięki temu `Kod`, `Wymiar`, `Szt.`, `Obrzeże`, `Materiał`, `Słój`, `Trasa`, `Klient`,
    /// `Zlecenie`, `Opis` oraz `Obrzeża (mb)` są zawsze w 100% zgodne z resztą Tektona.
    pub fn hydrate_from_app_panels(&mut self, seeds: &[OrderRowSeed], focus_file_stem: Option<&str>) {
        self.rows.clear();
        let mut focus_id = None;
        for s in seeds {
            let id = self.next_id;
            self.next_id += 1;
            if focus_file_stem.is_some_and(|fs| fs.eq_ignore_ascii_case(&s.file_stem)) {
                focus_id = Some(id);
            }
            self.rows.push(OrderPartRow {
                id,
                code: s.code.clone(),
                length: s.length,
                width: s.width,
                thickness: s.thickness,
                qty: s.qty.max(1),
                edge_code: s.edge_code.clone(),
                material: s.material.clone(),
                grain: s.grain,
                route: s.route,
                client: s.client.clone(),
                order_no: s.order_no.clone(),
                description: s.description.clone(),
                cabinet: s.cabinet.clone(),
                room: s.room.clone(),
                file_stem: s.file_stem.clone(),
            });
        }
        self.undo_stack.clear();
        self.dirty = false;
        self.editing_cell = None;
        self.edge_ppm = None;
        self.needs_autofit = true;
        self.selected_ids.clear();
        if let Some(fid) = focus_id {
            self.selected_ids.insert(fid);
            self.anchor_id = Some(fid);
            self.active_cell = Some((fid, ColKey::Mat));
        } else {
            self.anchor_id = None;
            self.active_cell = None;
        }
        self.last_sel_signature = u64::MAX;
        self.status_msg = None;
        self.active_tab = CsvModalTab::Table;
        self.open = true;
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(self.rows.clone());
        if self.undo_stack.len() > 30 {
            self.undo_stack.remove(0);
        }
        self.dirty = true;
    }

    fn undo(&mut self) {
        if let Some(prev) = self.undo_stack.pop() {
            self.rows = prev;
            self.editing_cell = None;
            self.last_sel_signature = u64::MAX;
            self.status_msg = Some(("Cofnięto ostatnią zmianę".to_string(), false));
        }
    }

    fn rebuild_doc_from_rows(&self) -> CsvTableDocument {
        let headers: Vec<String> = TEKTON_STANDARD_CSV_HEADERS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let rows = self
            .rows
            .iter()
            .map(|r| {
                let grain_s = match r.grain {
                    GrainDirection::None => "0",
                    GrainDirection::Length => "L",
                    GrainDirection::Width => "W",
                };
                vec![
                    r.code.clone(),
                    fmt_num_short(r.length),
                    fmt_num_short(r.width),
                    fmt_num_short(r.thickness),
                    r.qty.max(1).to_string(),
                    r.edge_code.clone(),
                    r.material.clone(),
                    String::new(), // Dekor (nieużywany — materiał = dekor)
                    grain_s.to_string(),
                    r.route.csv_label().to_string(),
                    r.description.clone(),
                    r.cabinet.clone(),
                    r.room.clone(),
                    r.client.clone(),
                    r.order_no.clone(),
                    r.file_stem.clone(),
                ]
            })
            .collect();
        CsvTableDocument {
            headers,
            rows,
            delimiter: b';',
            use_crlf: true,
            encoding: CsvEncoding::Utf8Bom,
        }
    }

    fn autofit_columns(&mut self, ctx: &egui::Context) {
        let font_prop = FontId::proportional(FS_SM);
        let font_mono = FontId::monospace(FS_SM);
        ctx.fonts(|fonts| {
            for col in ColKey::ALL {
                let (min_w, max_w) = col.bounds();
                if matches!(col, ColKey::Chk | ColKey::Num) {
                    self.col_widths[col.idx()] = min_w;
                    continue;
                }
                let hdr_w = fonts
                    .layout_no_wrap(col.label().to_string(), font_prop.clone(), Color32::WHITE)
                    .size()
                    .x
                    + 26.0;
                let mut w = hdr_w;
                let f = if col.is_mono() { &font_mono } else { &font_prop };
                for r in &self.rows {
                    let txt = r.field_text(col);
                    let tw = fonts
                        .layout_no_wrap(txt, f.clone(), Color32::WHITE)
                        .size()
                        .x
                        + 24.0;
                    if tw > w {
                        w = tw;
                    }
                }
                self.col_widths[col.idx()] = w.clamp(min_w, max_w).ceil();
            }
        });
        self.needs_autofit = false;
    }

    fn visible_row_indices(&self) -> Vec<usize> {
        let q = self.search_query.trim().to_ascii_lowercase();
        let mut idxs: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| match self.quick_filter {
                QuickFilter::All => true,
                QuickFilter::NoMaterial => r.material.trim().is_empty(),
                QuickFilter::Drill => r.route == MachiningRoute::DrillMachine,
                QuickFilter::Nesting => r.route == MachiningRoute::NestingDrill,
            })
            .filter(|(_, r)| {
                if q.is_empty() {
                    return true;
                }
                [
                    &r.code,
                    &r.material,
                    &r.client,
                    &r.order_no,
                    &r.description,
                    &r.file_stem,
                ]
                .iter()
                .any(|s| s.to_ascii_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();

        // Sortowanie po grubości (np. wszystkie 18 mm razem, HDF 3 mm na końcu — nigdy w środku listy!)
        if self.sort_by_thickness_desc {
            idxs.sort_by(|&a, &b| {
                let ra = &self.rows[a];
                let rb = &self.rows[b];
                rb.thickness
                    .partial_cmp(&ra.thickness)
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| ra.code.cmp(&rb.code))
            });
        } else {
            idxs.sort_by(|&a, &b| {
                let ra = &self.rows[a];
                let rb = &self.rows[b];
                ra.thickness
                    .partial_cmp(&rb.thickness)
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| ra.code.cmp(&rb.code))
            });
        }
        idxs
    }

    fn sync_inspector_fields(&mut self) {
        let mut sig: u64 = self.selected_ids.len() as u64;
        let mut sorted: Vec<u64> = self.selected_ids.iter().copied().collect();
        sorted.sort_unstable();
        for id in &sorted {
            sig = sig.wrapping_mul(31).wrapping_add(*id);
        }
        sig = sig.wrapping_mul(17).wrapping_add(self.insp_dirty_key);
        if sig == self.last_sel_signature {
            return;
        }
        self.last_sel_signature = sig;

        let sel_rows: Vec<&OrderPartRow> = self
            .rows
            .iter()
            .filter(|r| self.selected_ids.contains(&r.id))
            .collect();
        if sel_rows.is_empty() {
            return;
        }

        let common_str = |f: fn(&OrderPartRow) -> &str| -> String {
            let first = f(sel_rows[0]).trim();
            if sel_rows.iter().all(|r| f(r).trim() == first) {
                first.to_string()
            } else {
                String::new()
            }
        };
        self.insp_mat = common_str(|r| &r.material);
        self.insp_client = common_str(|r| &r.client);
        self.insp_order = common_str(|r| &r.order_no);

        let r0 = sel_rows[0].route;
        self.insp_route = sel_rows.iter().all(|r| r.route == r0).then_some(r0);
        let g0 = sel_rows[0].grain;
        self.insp_grain = sel_rows.iter().all(|r| r.grain == g0).then_some(g0);
    }

    fn compute_edge_groups(&self, fallback_panels: &[EdgeBandingPanelInput]) -> Vec<EdgeGroupSummary> {
        let mut map: BTreeMap<String, EdgeGroupSummary> = BTreeMap::new();
        if !self.rows.is_empty() {
            for r in &self.rows {
                let Some((d_cnt, k_cnt)) = parse_dk_counts(&r.edge_code) else {
                    continue;
                };
                if d_cnt == 0 && k_cnt == 0 {
                    continue;
                }
                let long_mm = r.length.max(r.width);
                let short_mm = r.length.min(r.width);
                let qty = r.qty.max(1);
                let mb = ((d_cnt as f64 * long_mm + k_cnt as f64 * short_mm) * qty as f64) / 1000.0;
                let missing_mat = r.material.trim().is_empty();
                let label = if missing_mat {
                    "Bez materiału".to_string()
                } else {
                    r.material.trim().to_string()
                };
                let thk_r = (r.thickness * 10.0).round() / 10.0;
                let key = format!("{label}__{thk_r:.1}");
                let entry = map.entry(key.clone()).or_insert_with(|| EdgeGroupSummary {
                    key,
                    label,
                    missing_mat,
                    thickness: thk_r,
                    qty_sum: 0,
                    net_mb: 0.0,
                    row_ids: Vec::new(),
                });
                entry.qty_sum += qty;
                entry.net_mb += mb;
                entry.row_ids.push(r.id);
            }
        } else {
            let rep = build_edge_banding_report(fallback_panels, &BTreeMap::new(), 0.0);
            for grp in rep.groups {
                if grp.net_mb <= 0.001 {
                    continue;
                }
                let missing_mat = grp.material.trim().is_empty()
                    || grp.material.eq_ignore_ascii_case("bez materiału");
                let label = if missing_mat {
                    "Bez materiału".to_string()
                } else {
                    grp.material.trim().to_string()
                };
                let thk_r = (grp.thickness_mm * 10.0).round() / 10.0;
                let key = format!("{label}__{thk_r:.1}");
                map.insert(
                    key.clone(),
                    EdgeGroupSummary {
                        key,
                        label,
                        missing_mat,
                        thickness: thk_r,
                        qty_sum: grp.total_pieces,
                        net_mb: grp.net_mb,
                        row_ids: Vec::new(),
                    },
                );
            }
        }

        let mut list: Vec<EdgeGroupSummary> = map.into_values().collect();
        // Bez materiału zawsze na końcu listy; pozostałe malejąco po mb netto
        list.sort_by(|a, b| {
            a.missing_mat
                .cmp(&b.missing_mat)
                .then_with(|| b.net_mb.partial_cmp(&a.net_mb).unwrap_or(Ordering::Equal))
        });
        list
    }

    pub fn draw_with_panels(
        &mut self,
        ctx: &egui::Context,
        panels: &[EdgeBandingPanelInput],
        waste_pct_by_pair: &mut BTreeMap<String, f64>,
        default_dir: Option<&Path>,
    ) -> CsvViewerAction {
        if !self.open {
            return CsvViewerAction::None;
        }
        if self.needs_autofit && !self.rows.is_empty() {
            self.autofit_columns(ctx);
        }

        // Skróty klawiszowe (tylko gdy nie wpisujemy w TextEdit)
        if !ctx.wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                if self.edge_ppm.is_some() {
                    self.edge_ppm = None;
                } else {
                    self.close();
                    return CsvViewerAction::None;
                }
            }
            if ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::Z)) {
                self.undo();
            }
            if ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::D)) {
                self.fill_down_selected();
            }
        }

        if ctx.input(|i| i.pointer.any_released()) {
            self.drag_select_active = false;
            self.resizing_col = None;
        }

        let mut action = CsvViewerAction::None;

        // Tło modalne
        let screen = ctx.screen_rect();
        egui::Area::new(Id::new("order_viewer_backdrop"))
            .order(Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(r, 0.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 175));
            });

        let dlg_w = (screen.width() - 48.0).clamp(960.0, 1420.0);
        let dlg_h = (screen.height() - 56.0).clamp(540.0, 860.0);
        let dlg_pos = pos2(
            screen.center().x - dlg_w * 0.5,
            screen.center().y - dlg_h * 0.5,
        );

        let mut req_close = false;
        let mut req_save_apply = false;
        let mut req_import_csv = false;
        let mut req_export_csv = false;
        let mut req_apply_insp = false;
        let mut req_delete_sel = false;
        let mut req_add_row = false;
        let mut req_fill_down = false;
        let mut req_copy_csv = false;
        let mut req_paste_csv = false;
        let mut req_autofit = false;
        let mut req_select_all_vis = false;
        let mut req_undo = false;
        let mut jump_to_ids: Option<Vec<u64>> = None;

        let edge_groups = self.compute_edge_groups(panels);
        let vis_indices = self.visible_row_indices();
        self.sync_inspector_fields();

        // Podpowiedzi wartości istniejących w projekcie
        let mat_suggestions: BTreeSet<String> = self
            .rows
            .iter()
            .map(|r| r.material.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let client_suggestions: BTreeSet<String> = self
            .rows
            .iter()
            .map(|r| r.client.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let order_suggestions: BTreeSet<String> = self
            .rows
            .iter()
            .map(|r| r.order_no.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let title_name = self
            .file_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("Bieżące zamówienie")
            .to_string();

        egui::Area::new(Id::new("order_viewer_window"))
            .order(Order::Foreground)
            .fixed_pos(dlg_pos)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(Color32::from_rgb(18, 21, 26))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(43, 49, 60)))
                    .corner_radius(CornerRadius::ZERO)
                    .show(ui, |ui| {
                        ui.set_width(dlg_w);
                        ui.set_height(dlg_h);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

                        // ── 1. Nagłówek .dlg ──
                        Frame::NONE
                            .fill(Color32::from_rgb(24, 28, 35))
                            .inner_margin(Margin::symmetric(12, 0))
                            .show(ui, |ui| {
                                ui.set_width(dlg_w - 24.0);
                                ui.set_height(40.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Dane zamówienia — {title_name}"
                                        ))
                                        .size(FS_LG)
                                        .strong()
                                        .color(PRI_TX),
                                    );
                                    if self.dirty {
                                        badge_pill(
                                            ui,
                                            "Niezapisane zmiany",
                                            Color32::from_rgb(245, 158, 11),
                                        );
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui_kit::btn(
                                            ui,
                                            BtnSpec::ghost("ov_close_x", "×").height(26.0),
                                        )
                                        .clicked()
                                        {
                                            req_close = true;
                                        }
                                    });
                                });
                            });
                        h_divider(ui, dlg_w, Color32::from_rgb(43, 49, 60));

                        // ── 2. Zakładki ──
                        Frame::NONE
                            .fill(Color32::from_rgb(20, 24, 30))
                            .inner_margin(Margin::symmetric(12, 0))
                            .show(ui, |ui| {
                                ui.set_width(dlg_w - 24.0);
                                ui.set_height(34.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    if tab_btn(
                                        ui,
                                        "ov_tab_table",
                                        &format!("Tabela formatek ({})", vis_indices.len()),
                                        self.active_tab == CsvModalTab::Table,
                                    ) {
                                        self.active_tab = CsvModalTab::Table;
                                        self.edge_ppm = None;
                                    }
                                    if tab_btn(
                                        ui,
                                        "ov_tab_edges",
                                        &format!("Obrzeża (mb) ({} grup)", edge_groups.len()),
                                        self.active_tab == CsvModalTab::EdgeBanding,
                                    ) {
                                        self.active_tab = CsvModalTab::EdgeBanding;
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let hint = if self.active_tab == CsvModalTab::Table {
                                            "Przeciągnij po kolumnie # aby zaznaczyć zakres · Dwuklik granicy = auto-szerokość"
                                        } else {
                                            "PPM na wierszu: zapas % i rozmiar rolki · kółko myszy zmienia zapas"
                                        };
                                        ui.label(
                                            egui::RichText::new(hint).size(FS_XS).color(TX_3),
                                        );
                                    });
                                });
                            });
                        h_divider(ui, dlg_w, Color32::from_rgb(37, 43, 53));

                        let body_h = (dlg_h - 40.0 - 34.0 - 48.0 - 3.0).max(200.0);

                        // ── 3. Treść wybranej zakładki ──
                        if self.active_tab == CsvModalTab::Table {
                            let toolbar_h = 44.0_f32;
                            Frame::NONE
                                .fill(Color32::from_rgb(22, 26, 33))
                                .inner_margin(Margin::symmetric(12, 7))
                                .show(ui, |ui| {
                                    ui.set_width(dlg_w - 24.0);
                                    ui.set_height(toolbar_h - 14.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.add(
                                            TextEdit::singleline(&mut self.search_query)
                                                .desired_width(210.0)
                                                .hint_text("Szukaj: kod, materiał, klient…")
                                                .font(FontId::proportional(FS_SM)),
                                        );
                                        for (label, flt, is_warn) in [
                                            ("Wszystkie", QuickFilter::All, false),
                                            ("Bez materiału", QuickFilter::NoMaterial, true),
                                            ("Wiertarka", QuickFilter::Drill, false),
                                            ("Nesting", QuickFilter::Nesting, false),
                                        ] {
                                            if filter_chip(
                                                ui,
                                                label,
                                                self.quick_filter == flt,
                                                is_warn,
                                            ) {
                                                self.quick_filter = flt;
                                            }
                                        }
                                        if filter_chip(
                                            ui,
                                            if self.sort_by_thickness_desc {
                                                "Gr. malej."
                                            } else {
                                                "Gr. rosn."
                                            },
                                            true,
                                            false,
                                        ) {
                                            self.sort_by_thickness_desc =
                                                !self.sort_by_thickness_desc;
                                        }

                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.spacing_mut().item_spacing.x = 5.0;
                                            if tinted_btn(
                                                ui,
                                                "ov_add_row",
                                                "+ Wiersz",
                                                Color32::from_rgb(149, 214, 36),
                                            ) {
                                                req_add_row = true;
                                            }
                                            if ui_kit::btn(
                                                ui,
                                                BtnSpec::new("ov_paste_csv", "Wklej CSV")
                                                    .height(26.0),
                                            )
                                            .clicked()
                                            {
                                                req_paste_csv = true;
                                            }
                                            if ui_kit::btn(
                                                ui,
                                                BtnSpec::new("ov_copy_csv", "Kopiuj CSV")
                                                    .height(26.0),
                                            )
                                            .clicked()
                                            {
                                                req_copy_csv = true;
                                            }
                                            if ui_kit::btn(
                                                ui,
                                                BtnSpec::new("ov_fill_dn", "Wypełnij")
                                                    .icon(Icon::ChevronDown)
                                                    .height(26.0)
                                                    .hint("Wypełnij wartość aktywnej komórki w zaznaczonych wierszach (Ctrl+D)"),
                                            )
                                            .clicked()
                                            {
                                                req_fill_down = true;
                                            }
                                            if tinted_btn(
                                                ui,
                                                "ov_autofit",
                                                "Auto-szer.",
                                                Color32::from_rgb(20, 168, 212),
                                            ) {
                                                req_autofit = true;
                                            }
                                        });
                                    });
                                });
                            h_divider(ui, dlg_w, Color32::from_rgb(39, 45, 56));

                            let split_h = (body_h - toolbar_h - 1.0).max(160.0);
                            let insp_w = 292.0_f32;
                            let table_w = (dlg_w - insp_w - 1.0).max(480.0);

                            ui.horizontal(|ui| {
                                // ── LEWO: Tabela formatek (jawny układ pionowy!) ──
                                ui.allocate_ui_with_layout(
                                    vec2(table_w, split_h),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        self.draw_order_table(
                                            ctx,
                                            ui,
                                            table_w,
                                            split_h,
                                            &vis_indices,
                                        );
                                    },
                                );

                                // Pionowy separator
                                let (vd, _) =
                                    ui.allocate_exact_size(vec2(1.0, split_h), Sense::hover());
                                ui.painter()
                                    .rect_filled(vd, 0.0_f32, Color32::from_rgb(43, 49, 60));

                                // ── PRAWO: Edycja zaznaczonych (jawny układ pionowy!) ──
                                ui.allocate_ui_with_layout(
                                    vec2(insp_w, split_h),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        Frame::NONE
                                        .fill(Color32::from_rgb(21, 25, 32))
                                        .show(ui, |ui| {
                                            ui.set_width(insp_w);
                                            ui.set_height(split_h);
                                            // Nagłówek inspektora
                                            Frame::NONE
                                                .fill(Color32::from_rgb(24, 29, 37))
                                                .inner_margin(Margin::symmetric(12, 0))
                                                .show(ui, |ui| {
                                                    ui.set_width(insp_w - 24.0);
                                                    ui.set_height(34.0);
                                                    ui.horizontal(|ui| {
                                                        ui.label(
                                                            egui::RichText::new("EDYCJA ZAZNACZONYCH")
                                                                .size(FS_XS)
                                                                .strong()
                                                                .color(Color32::from_rgb(203, 213, 225)),
                                                        );
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                badge_pill(
                                                                    ui,
                                                                    &format!(
                                                                        "{} zazn.",
                                                                        self.selected_ids.len()
                                                                    ),
                                                                    Color32::from_rgb(20, 168, 212),
                                                                );
                                                            },
                                                        );
                                                    });
                                                });
                                            h_divider(ui, insp_w, Color32::from_rgb(39, 45, 56));

                                            ScrollArea::vertical()
                                                .id_salt("ov_insp_scroll")
                                                .show(ui, |ui| {
                                                    Frame::NONE
                                                        .inner_margin(Margin::same(12))
                                                        .show(ui, |ui| {
                                                            ui.set_width(insp_w - 24.0);
                                                            ui.spacing_mut().item_spacing.y = 8.0;
                                                            if self.selected_ids.is_empty() {
                                                                ui.add_space(12.0);
                                                                ui.label(
                                                                    egui::RichText::new(
                                                                        "Zaznacz wiersz lub przeciągnij po kolumnie #, aby edytować parametry dla wielu formatek naraz.",
                                                                    )
                                                                    .size(FS_SM)
                                                                    .color(TX_3),
                                                                );
                                                                if ui_kit::btn(
                                                                    ui,
                                                                    BtnSpec::new(
                                                                        "ov_sel_all_empty",
                                                                        "Zaznacz widoczne",
                                                                    )
                                                                    .height(26.0),
                                                                )
                                                                .clicked()
                                                                {
                                                                    req_select_all_vis = true;
                                                                }
                                                            } else {
                                                                // Materiał / dekor + podpowiedzi
                                                                ui.label(
                                                                    egui::RichText::new("Materiał / dekor")
                                                                        .size(FS_XS)
                                                                        .color(TX_2),
                                                                );
                                                                combo_input_with_suggestions(
                                                                    ui,
                                                                    "ov_insp_mat",
                                                                    &mut self.insp_mat,
                                                                    "(różne wartości)",
                                                                    &mat_suggestions,
                                                                );

                                                                ui.label(
                                                                    egui::RichText::new("Klient")
                                                                        .size(FS_XS)
                                                                        .color(TX_2),
                                                                );
                                                                combo_input_with_suggestions(
                                                                    ui,
                                                                    "ov_insp_cli",
                                                                    &mut self.insp_client,
                                                                    "(różne)",
                                                                    &client_suggestions,
                                                                );

                                                                ui.label(
                                                                    egui::RichText::new("Zamówienie")
                                                                        .size(FS_XS)
                                                                        .color(TX_2),
                                                                );
                                                                combo_input_with_suggestions(
                                                                    ui,
                                                                    "ov_insp_ord",
                                                                    &mut self.insp_order,
                                                                    "(różne)",
                                                                    &order_suggestions,
                                                                );

                                                                ui.label(
                                                                    egui::RichText::new("Trasa CNC")
                                                                        .size(FS_XS)
                                                                        .color(TX_2),
                                                                );
                                                                ui.horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                                    let bw = ((insp_w - 32.0) / 3.0).floor();
                                                                    for (lbl, rt, col) in [
                                                                        ("Wiert.", MachiningRoute::DrillMachine, Color32::from_rgb(245, 158, 11)),
                                                                        ("Nesting", MachiningRoute::NestingDrill, Color32::from_rgb(20, 168, 212)),
                                                                        ("Rozkrój", MachiningRoute::CutOnly, Color32::from_rgb(248, 113, 113)),
                                                                    ] {
                                                                        if seg_toggle_btn(
                                                                            ui,
                                                                            lbl,
                                                                            bw,
                                                                            self.insp_route == Some(rt),
                                                                            col,
                                                                        ) {
                                                                            self.insp_route = Some(rt);
                                                                        }
                                                                    }
                                                                });

                                                                ui.label(
                                                                    egui::RichText::new("Słój")
                                                                        .size(FS_XS)
                                                                        .color(TX_2),
                                                                );
                                                                ui.horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                                    let bw = ((insp_w - 32.0) / 3.0).floor();
                                                                    let cyan = Color32::from_rgb(20, 168, 212);
                                                                    for (lbl, gr) in [
                                                                        ("Brak", GrainDirection::None),
                                                                        ("Wzdłuż", GrainDirection::Length),
                                                                        ("Poprz.", GrainDirection::Width),
                                                                    ] {
                                                                        if seg_toggle_btn(
                                                                            ui,
                                                                            lbl,
                                                                            bw,
                                                                            self.insp_grain == Some(gr),
                                                                            cyan,
                                                                        ) {
                                                                            self.insp_grain = Some(gr);
                                                                        }
                                                                    }
                                                                });

                                                                ui.add_space(4.0);
                                                                ui.horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                                    if tinted_btn_w(
                                                                        ui,
                                                                        "ov_apply_insp",
                                                                        "✓ Zastosuj do zazn.",
                                                                        insp_w - 92.0,
                                                                        Color32::from_rgb(20, 168, 212),
                                                                    ) {
                                                                        req_apply_insp = true;
                                                                    }
                                                                    if tinted_btn_w(
                                                                        ui,
                                                                        "ov_del_sel",
                                                                        "Usuń",
                                                                        62.0,
                                                                        Color32::from_rgb(248, 113, 113),
                                                                    ) {
                                                                        req_delete_sel = true;
                                                                    }
                                                                });

                                                                ui.add_space(4.0);
                                                                ui.label(
                                                                    egui::RichText::new("Puste pole = nie zmieniaj istniejącej wartości.")
                                                                        .size(FS_XS)
                                                                        .color(TX_3),
                                                                );
                                                                if ui.link("Zaznacz wszystkie widoczne").clicked() {
                                                                    req_select_all_vis = true;
                                                                }
                                                            }
                                                        });
                                                });
                                        });
                                });
                            });
                        } else {
                            // ── ZAKŁADKA: Obrzeża (mb) ──
                            self.draw_edge_banding_tab(
                                ctx,
                                ui,
                                dlg_w,
                                body_h,
                                &edge_groups,
                                waste_pct_by_pair,
                                &mut jump_to_ids,
                            );
                        }

                        // ── 4. Stopka .dlg ──
                        h_divider(ui, dlg_w, Color32::from_rgb(43, 49, 60));
                        Frame::NONE
                            .fill(Color32::from_rgb(22, 26, 33))
                            .inner_margin(Margin::symmetric(12, 0))
                            .show(ui, |ui| {
                                ui.set_width(dlg_w - 24.0);
                                ui.set_height(48.0);
                                let total_qty: usize =
                                    vis_indices.iter().map(|&i| self.rows[i].qty.max(1)).sum();
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} poz. · {} szt. · Zazn.: {}",
                                            vis_indices.len(),
                                            total_qty,
                                            self.selected_ids.len()
                                        ))
                                        .font(FontId::monospace(FS_SM))
                                        .color(TX_2),
                                    );
                                    if ui_kit::btn(
                                        ui,
                                        BtnSpec::new("ov_undo", "Cofnij")
                                            .icon(Icon::RotateCcw)
                                            .height(26.0)
                                            .enabled(!self.undo_stack.is_empty()),
                                    )
                                    .clicked()
                                    {
                                        req_undo = true;
                                    }
                                    if let Some((ref msg, is_err)) = self.status_msg {
                                        ui.label(
                                            egui::RichText::new(msg)
                                                .size(FS_SM)
                                                .color(if is_err {
                                                    Color32::from_rgb(248, 113, 113)
                                                } else {
                                                    Color32::from_rgb(56, 189, 248)
                                                }),
                                        );
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        if tinted_btn(
                                            ui,
                                            "ov_save_apply",
                                            "Zastosuj i zapisz",
                                            Color32::from_rgb(20, 168, 212),
                                        ) {
                                            req_save_apply = true;
                                        }
                                        if ui_kit::btn(
                                            ui,
                                            BtnSpec::new("ov_cancel", "Anuluj").height(28.0),
                                        )
                                        .clicked()
                                        {
                                            req_close = true;
                                        }
                                        if ui_kit::btn(
                                            ui,
                                            BtnSpec::new("ov_export_csv", "Eksportuj CSV…")
                                                .height(28.0),
                                        )
                                        .clicked()
                                        {
                                            req_export_csv = true;
                                        }
                                        if ui_kit::btn(
                                            ui,
                                            BtnSpec::new("ov_import_csv", "Importuj CSV…")
                                                .height(28.0),
                                        )
                                        .clicked()
                                        {
                                            req_import_csv = true;
                                        }
                                    });
                                });
                            });
                    });
            });

        // ── Obsługa akcji po rysowaniu ──
        if let Some(ids) = jump_to_ids {
            self.selected_ids = ids.into_iter().collect();
            self.anchor_id = self.selected_ids.iter().next().copied();
            self.active_tab = CsvModalTab::Table;
            self.last_sel_signature = u64::MAX;
        }
        if req_undo {
            self.undo();
        }
        if req_autofit {
            self.autofit_columns(ctx);
            self.status_msg = Some((
                "Dopasowano szerokości kolumn do zawartości (z limitem maks.)".to_string(),
                false,
            ));
        }
        if req_select_all_vis {
            self.selected_ids = vis_indices.iter().map(|&i| self.rows[i].id).collect();
            self.last_sel_signature = u64::MAX;
        }
        if req_fill_down {
            self.fill_down_selected();
        }
        if req_add_row {
            self.push_undo();
            let id = self.next_id;
            self.next_id += 1;
            let row = OrderPartRow {
                id,
                code: format!("NOWA_{id:02}"),
                length: 600.0,
                width: 400.0,
                thickness: 18.0,
                qty: 1,
                edge_code: "0D0K".to_string(),
                material: self.insp_mat.clone(),
                grain: GrainDirection::None,
                route: MachiningRoute::CutOnly,
                client: self.insp_client.clone(),
                order_no: self.insp_order.clone(),
                description: "Nowa formatka".to_string(),
                cabinet: String::new(),
                room: String::new(),
                file_stem: String::new(),
            };
            self.rows.push(row);
            self.selected_ids.clear();
            self.selected_ids.insert(id);
            self.anchor_id = Some(id);
            self.last_sel_signature = u64::MAX;
            self.status_msg = Some(("Dodano nowy wiersz".to_string(), false));
        }
        if req_delete_sel && !self.selected_ids.is_empty() {
            self.push_undo();
            let cnt = self.selected_ids.len();
            self.rows.retain(|r| !self.selected_ids.contains(&r.id));
            self.selected_ids.clear();
            self.anchor_id = None;
            self.last_sel_signature = u64::MAX;
            self.status_msg = Some((format!("Usunięto {cnt} wiersz(y)"), false));
        }
        if req_apply_insp && !self.selected_ids.is_empty() {
            self.push_undo();
            let mat = self.insp_mat.trim().to_string();
            let cli = self.insp_client.trim().to_string();
            let ord = self.insp_order.trim().to_string();
            let mut cnt = 0usize;
            for r in &mut self.rows {
                if !self.selected_ids.contains(&r.id) {
                    continue;
                }
                if !mat.is_empty() {
                    r.material = mat.clone();
                }
                if !cli.is_empty() {
                    r.client = cli.clone();
                }
                if !ord.is_empty() {
                    r.order_no = ord.clone();
                }
                if let Some(rt) = self.insp_route {
                    r.route = rt;
                }
                if let Some(gr) = self.insp_grain {
                    r.grain = gr;
                }
                cnt += 1;
            }
            self.insp_dirty_key = self.insp_dirty_key.wrapping_add(1);
            self.status_msg = Some((format!("Zaktualizowano {cnt} zazn. wierszy"), false));
        }
        if req_copy_csv {
            let doc = self.rebuild_doc_from_rows();
            let mut out = String::new();
            out.push_str(&doc.headers.join(";"));
            out.push_str("\r\n");
            for r in &self.rows {
                if !self.selected_ids.is_empty() && !self.selected_ids.contains(&r.id) {
                    continue;
                }
                let idx = self.rows.iter().position(|x| x.id == r.id).unwrap_or(0);
                if let Some(line) = doc.rows.get(idx) {
                    out.push_str(&line.join(";"));
                    out.push_str("\r\n");
                }
            }
            ctx.copy_text(out);
            let cnt = if self.selected_ids.is_empty() {
                self.rows.len()
            } else {
                self.selected_ids.len()
            };
            self.status_msg = Some((format!("Skopiowano {cnt} wiersz(y) jako CSV (;)"), false));
        }
        if req_paste_csv {
            self.status_msg = Some((
                "Aby wkleić wiersze CSV, użyj przycisku „Importuj CSV…” lub edytuj plik bezpośrednio".to_string(),
                false,
            ));
        }
        if req_import_csv {
            action = CsvViewerAction::RequestLoadCsv;
        }
        if req_export_csv {
            let doc = self.rebuild_doc_from_rows();
            let mut dlg = rfd::FileDialog::new()
                .add_filter("CSV", &["csv"])
                .set_file_name("zamowienie_tekton.csv");
            if let Some(dir) = default_dir {
                dlg = dlg.set_directory(dir);
            }
            if let Some(target_path) = dlg.save_file() {
                match doc.save_to_file(&target_path) {
                    Ok(()) => {
                        self.dirty = false;
                        self.status_msg = Some((
                            format!(
                                "Wyeksportowano CSV: {}",
                                target_path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("plik.csv")
                            ),
                            false,
                        ));
                        action = CsvViewerAction::ExportedAs(target_path);
                    }
                    Err(e) => {
                        self.status_msg = Some((format!("Błąd zapisu CSV: {e}"), true));
                    }
                }
            }
        }
        if req_save_apply {
            let updated_doc = self.rebuild_doc_from_rows();
            let sync_rows: Vec<OrderRowSync> = self.rows.iter().map(OrderPartRow::to_sync).collect();
            self.doc = Some(updated_doc.clone());
            self.dirty = false;
            if let Some(path) = self.file_path.clone() {
                let _ = updated_doc.save_to_file(&path);
            }
            self.status_msg = Some((
                format!(
                    "Zsynchronizowano {} pozycji z Formatką i Nestingiem",
                    sync_rows.len()
                ),
                false,
            ));
            action = CsvViewerAction::SyncOrders(sync_rows);
        }
        if req_close {
            self.close();
        }
        action
    }

    fn fill_down_selected(&mut self) {
        let Some((src_id, col)) = self.active_cell else {
            self.status_msg = Some((
                "Kliknij najpierw edytowalną komórkę źródłową".to_string(),
                false,
            ));
            return;
        };
        if !col.editable() || self.selected_ids.len() < 2 {
            self.status_msg = Some((
                "Zaznacz min. 2 wiersze (przeciągnij po kolumnie #)".to_string(),
                false,
            ));
            return;
        }
        let Some(val) = self
            .rows
            .iter()
            .find(|r| r.id == src_id)
            .map(|r| r.field_text(col))
        else {
            return;
        };
        self.push_undo();
        let mut cnt = 0usize;
        for r in &mut self.rows {
            if self.selected_ids.contains(&r.id) {
                r.set_editable_field(col, &val);
                cnt += 1;
            }
        }
        self.insp_dirty_key = self.insp_dirty_key.wrapping_add(1);
        self.status_msg = Some((format!("Wypełniono \"{val}\" w {cnt} wierszach"), false));
    }

    fn draw_order_table(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        table_w: f32,
        table_h: f32,
        vis_indices: &[usize],
    ) {
        let hdr_h = 30.0_f32;
        let row_h = 30.0_f32;
        let total_w: f32 = self.col_widths.iter().sum();

        ScrollArea::both()
            .id_salt("ov_table_scroll")
            .max_width(table_w)
            .max_height(table_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical(|ui| {
                ui.set_min_width(total_w.max(table_w));
                ui.set_min_height(table_h);

                // Obsługa przeciągania szerokości kolumny
                if let Some((ci, start_x, start_w)) = self.resizing_col {
                    if let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) {
                        let (min_w, _) = ColKey::ALL[ci].bounds();
                        self.col_widths[ci] = (start_w + (pos.x - start_x)).clamp(min_w, 460.0);
                    }
                }

                // ── Nagłówek ──
                let (hdr_rect, _) =
                    ui.allocate_exact_size(vec2(total_w.max(table_w), hdr_h), Sense::hover());
                let p = ui.painter().clone();
                p.rect_filled(hdr_rect, 0.0_f32, Color32::from_rgb(24, 28, 35));
                p.line_segment(
                    [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
                    Stroke::new(1.0_f32, Color32::from_rgb(50, 57, 71)),
                );

                let all_vis_sel = !vis_indices.is_empty()
                    && vis_indices
                        .iter()
                        .all(|&i| self.selected_ids.contains(&self.rows[i].id));

                let mut cx = hdr_rect.left();
                for col in ColKey::ALL {
                    let cw = self.col_widths[col.idx()];
                    let cr = Rect::from_min_size(pos2(cx, hdr_rect.top()), vec2(cw, hdr_h));
                    p.line_segment(
                        [cr.right_top(), cr.right_bottom()],
                        Stroke::new(1.0_f32, Color32::from_rgb(39, 45, 56)),
                    );

                    if col == ColKey::Chk {
                        let mut chk = all_vis_sel;
                        let cb_r = Rect::from_center_size(cr.center(), vec2(16.0, 16.0));
                        let resp = ui.put(cb_r, egui::Checkbox::without_text(&mut chk));
                        if resp.changed() {
                            if chk {
                                for &i in vis_indices {
                                    self.selected_ids.insert(self.rows[i].id);
                                }
                            } else {
                                for &i in vis_indices {
                                    self.selected_ids.remove(&self.rows[i].id);
                                }
                            }
                            self.last_sel_signature = u64::MAX;
                        }
                    } else {
                        let (align, tx) = match col {
                            ColKey::Num => (Align2::RIGHT_CENTER, cr.right() - 8.0),
                            ColKey::Qty | ColKey::Edge | ColKey::Grain | ColKey::Route => {
                                (Align2::CENTER_CENTER, cr.center().x)
                            }
                            _ => (Align2::LEFT_CENTER, cr.left() + 8.0),
                        };
                        p.text(
                            pos2(tx, cr.center().y),
                            align,
                            col.label(),
                            FontId::proportional(FS_SM),
                            Color32::from_rgb(203, 213, 225),
                        );
                    }

                    // Uchwyt zmiany szerokości + dwuklik auto-fit
                    if col != ColKey::Chk {
                        let rzr = Rect::from_min_size(pos2(cr.right() - 4.0, cr.top()), vec2(8.0, hdr_h));
                        let resp = ui
                            .interact(rzr, Id::new(("ov_rz", col.idx())), Sense::click_and_drag())
                            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                        if resp.drag_started() {
                            if let Some(pos) = ctx.input(|i| i.pointer.press_origin()) {
                                self.resizing_col = Some((col.idx(), pos.x, cw));
                            }
                        }
                        if resp.double_clicked() {
                            self.autofit_columns(ctx);
                        }
                    }
                    cx += cw;
                }

                // ── Wiersze danych ──
                let mut click_toggle_id: Option<u64> = None;
                let mut start_drag_id: Option<u64> = None;
                let mut hover_drag_id: Option<u64> = None;
                let mut click_cell: Option<(u64, ColKey, bool)> = None;
                let mut cycle_grain_id: Option<u64> = None;
                let mut cycle_route_id: Option<u64> = None;
                let mut commit_edit = false;
                let mut cancel_edit = false;

                for (pos_idx, &ri) in vis_indices.iter().enumerate() {
                    let row = self.rows[ri].clone();
                    let is_sel = self.selected_ids.contains(&row.id);
                    let (rr, _) =
                        ui.allocate_exact_size(vec2(total_w.max(table_w), row_h), Sense::hover());
                    let bg = if is_sel {
                        Color32::from_rgba_unmultiplied(20, 168, 212, 32)
                    } else if pos_idx % 2 == 0 {
                        Color32::from_rgb(15, 18, 23)
                    } else {
                        Color32::from_rgb(18, 22, 28)
                    };
                    let rp = ui.painter().clone();
                    rp.rect_filled(rr, 0.0_f32, bg);
                    if is_sel {
                        rp.rect_filled(
                            Rect::from_min_size(rr.min, vec2(2.0, row_h)),
                            0.0_f32,
                            Color32::from_rgb(20, 168, 212),
                        );
                    }
                    rp.line_segment(
                        [rr.left_bottom(), rr.right_bottom()],
                        Stroke::new(1.0_f32, Color32::from_rgb(31, 36, 45)),
                    );

                    let mut rx = rr.left();
                    for col in ColKey::ALL {
                        let cw = self.col_widths[col.idx()];
                        let cr = Rect::from_min_size(pos2(rx, rr.top()), vec2(cw, row_h));
                        rp.line_segment(
                            [cr.right_top(), cr.right_bottom()],
                            Stroke::new(1.0_f32, Color32::from_rgb(31, 36, 45)),
                        );

                        let is_active = self.active_cell == Some((row.id, col));
                        if is_active {
                            rp.rect_stroke(
                                cr.shrink(0.5),
                                0.0_f32,
                                Stroke::new(1.0_f32, Color32::from_rgb(20, 168, 212)),
                                StrokeKind::Inside,
                            );
                        }

                        if self.editing_cell == Some((row.id, col)) {
                            let inner = cr.shrink2(vec2(3.0, 2.0));
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
                            let te = child.add(
                                TextEdit::singleline(&mut self.editing_buf)
                                    .frame(false)
                                    .desired_width(inner.width())
                                    .font(FontId::monospace(FS_SM)),
                            );
                            if self.focus_edit_next {
                                te.request_focus();
                                self.focus_edit_next = false;
                            }
                            if te.lost_focus() {
                                if ui.input(|i| i.key_pressed(Key::Escape)) {
                                    cancel_edit = true;
                                } else {
                                    commit_edit = true;
                                }
                            } else if ui.input(|i| i.key_pressed(Key::Enter)) {
                                commit_edit = true;
                            }
                            rx += cw;
                            continue;
                        }

                        match col {
                            ColKey::Chk => {
                                let mut chk = is_sel;
                                let cb_r = Rect::from_center_size(cr.center(), vec2(15.0, 15.0));
                                if ui.put(cb_r, egui::Checkbox::without_text(&mut chk)).changed() {
                                    click_toggle_id = Some(row.id);
                                }
                            }
                            ColKey::Num => {
                                let resp = ui
                                    .interact(cr, Id::new(("ov_rnum", row.id)), Sense::click_and_drag())
                                    .on_hover_cursor(egui::CursorIcon::ResizeVertical);
                                if resp.drag_started() || resp.clicked() {
                                    start_drag_id = Some(row.id);
                                }
                                if self.drag_select_active && resp.hovered() {
                                    hover_drag_id = Some(row.id);
                                }
                                rp.text(
                                    pos2(cr.right() - 8.0, cr.center().y),
                                    Align2::RIGHT_CENTER,
                                    format!("{}", pos_idx + 1),
                                    FontId::monospace(FS_SM),
                                    if is_sel { PRI_TX } else { TX_3 },
                                );
                            }
                            ColKey::Code => {
                                let resp = ui.interact(cr, Id::new(("ov_c", row.id, col.idx())), Sense::click());
                                if resp.double_clicked() {
                                    click_cell = Some((row.id, col, true));
                                } else if resp.clicked() {
                                    click_cell = Some((row.id, col, false));
                                }
                                draw_cell_badge(
                                    &rp,
                                    pos2(cr.left() + 6.0, cr.center().y),
                                    false,
                                    &row.code,
                                    Color32::from_rgb(28, 34, 43),
                                    Color32::from_rgb(53, 62, 77),
                                    Color32::from_rgb(203, 213, 225),
                                );
                            }
                            ColKey::Edge => {
                                let resp = ui.interact(cr, Id::new(("ov_c", row.id, col.idx())), Sense::click());
                                if resp.double_clicked() {
                                    click_cell = Some((row.id, col, true));
                                } else if resp.clicked() {
                                    click_cell = Some((row.id, col, false));
                                }
                                let none = row.edge_code.trim().is_empty()
                                    || row.edge_code.eq_ignore_ascii_case("0D0K");
                                draw_cell_badge(
                                    &rp,
                                    cr.center(),
                                    true,
                                    if none { "0D0K" } else { &row.edge_code },
                                    if none {
                                        Color32::from_rgb(23, 26, 32)
                                    } else {
                                        Color32::from_rgb(30, 35, 42)
                                    },
                                    if none {
                                        Color32::from_rgb(47, 54, 68)
                                    } else {
                                        Color32::from_rgba_unmultiplied(241, 245, 249, 145)
                                    },
                                    if none {
                                        TX_3
                                    } else {
                                        Color32::from_rgb(241, 245, 249)
                                    },
                                );
                            }
                            ColKey::Grain => {
                                let resp = ui
                                    .interact(cr, Id::new(("ov_gr", row.id)), Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if resp.clicked() {
                                    cycle_grain_id = Some(row.id);
                                }
                                rp.text(
                                    cr.center(),
                                    Align2::CENTER_CENTER,
                                    grain_short(row.grain),
                                    FontId::proportional(FS_SM),
                                    if row.grain == GrainDirection::None {
                                        TX_3
                                    } else {
                                        PRI_TX
                                    },
                                );
                            }
                            ColKey::Route => {
                                let resp = ui
                                    .interact(cr, Id::new(("ov_rt", row.id)), Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if resp.clicked() {
                                    cycle_route_id = Some(row.id);
                                }
                                let (bg_c, bd_c, fg_c) = match row.route {
                                    MachiningRoute::DrillMachine => (
                                        Color32::from_rgba_unmultiplied(245, 158, 11, 30),
                                        Color32::from_rgb(217, 119, 6),
                                        Color32::from_rgb(251, 191, 36),
                                    ),
                                    MachiningRoute::NestingDrill => (
                                        Color32::from_rgba_unmultiplied(20, 168, 212, 30),
                                        Color32::from_rgb(14, 165, 233),
                                        Color32::from_rgb(56, 189, 248),
                                    ),
                                    MachiningRoute::CutOnly => (
                                        Color32::from_rgba_unmultiplied(248, 113, 113, 30),
                                        Color32::from_rgb(239, 68, 68),
                                        Color32::from_rgb(252, 165, 165),
                                    ),
                                };
                                draw_cell_badge(
                                    &rp,
                                    cr.center(),
                                    true,
                                    route_short(row.route),
                                    bg_c,
                                    bd_c,
                                    fg_c,
                                );
                            }
                            _ => {
                                let resp = ui.interact(
                                    cr,
                                    Id::new(("ov_c", row.id, col.idx())),
                                    Sense::click(),
                                );
                                if resp.double_clicked() && col.editable() {
                                    click_cell = Some((row.id, col, true));
                                } else if resp.clicked() {
                                    click_cell = Some((row.id, col, false));
                                }
                                let raw = row.field_text(col);
                                let disp = if col == ColKey::Mat && raw.trim().is_empty() {
                                    "— brak —"
                                } else {
                                    raw.as_str()
                                };
                                let fg = if col == ColKey::Mat && raw.trim().is_empty() {
                                    Color32::from_rgb(251, 191, 36)
                                } else if col == ColKey::Dim {
                                    TX_2
                                } else {
                                    TX
                                };
                                let clip = rp.with_clip_rect(cr.shrink2(vec2(6.0, 0.0)));
                                let (align, tx) = if col == ColKey::Qty {
                                    (Align2::CENTER_CENTER, cr.center().x)
                                } else {
                                    (Align2::LEFT_CENTER, cr.left() + 8.0)
                                };
                                clip.text(
                                    pos2(tx, cr.center().y),
                                    align,
                                    disp,
                                    if col.is_mono() {
                                        FontId::monospace(FS_SM)
                                    } else {
                                        FontId::proportional(FS_SM)
                                    },
                                    fg,
                                );
                            }
                        }
                        rx += cw;
                    }
                }

                // Aplikowanie interakcji
                if cancel_edit {
                    self.editing_cell = None;
                } else if commit_edit {
                    if let Some((eid, ecol)) = self.editing_cell.take() {
                        self.push_undo();
                        if let Some(r) = self.rows.iter_mut().find(|x| x.id == eid) {
                            r.set_editable_field(ecol, &self.editing_buf);
                        }
                        self.insp_dirty_key = self.insp_dirty_key.wrapping_add(1);
                    }
                }
                if let Some(id) = click_toggle_id {
                    if !self.selected_ids.remove(&id) {
                        self.selected_ids.insert(id);
                    }
                    self.anchor_id = Some(id);
                    self.last_sel_signature = u64::MAX;
                }
                if let Some(id) = start_drag_id {
                    let (ctrl, shift) =
                        ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
                    if shift {
                        if let Some(anchor) = self.anchor_id {
                            self.select_range(vis_indices, anchor, id, ctrl);
                        }
                    } else if ctrl {
                        if !self.selected_ids.remove(&id) {
                            self.selected_ids.insert(id);
                        }
                        self.anchor_id = Some(id);
                    } else {
                        self.selected_ids.clear();
                        self.selected_ids.insert(id);
                        self.anchor_id = Some(id);
                        self.drag_select_active = true;
                    }
                    self.last_sel_signature = u64::MAX;
                }
                if let Some(id) = hover_drag_id {
                    if let Some(anchor) = self.anchor_id {
                        self.select_range(vis_indices, anchor, id, false);
                        self.last_sel_signature = u64::MAX;
                    }
                }
                if let Some((id, col, is_dbl)) = click_cell {
                    self.active_cell = Some((id, col));
                    if is_dbl && col.editable() {
                        if let Some(r) = self.rows.iter().find(|x| x.id == id) {
                            self.editing_buf = r.field_text(col);
                            self.editing_cell = Some((id, col));
                            self.focus_edit_next = true;
                        }
                    } else {
                        let (ctrl, shift) =
                            ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
                        if shift {
                            if let Some(anchor) = self.anchor_id {
                                self.select_range(vis_indices, anchor, id, ctrl);
                            }
                        } else if ctrl {
                            if !self.selected_ids.remove(&id) {
                                self.selected_ids.insert(id);
                            }
                            self.anchor_id = Some(id);
                        } else if !self.selected_ids.contains(&id) {
                            self.selected_ids.clear();
                            self.selected_ids.insert(id);
                            self.anchor_id = Some(id);
                        }
                    }
                    self.last_sel_signature = u64::MAX;
                }
                if let Some(id) = cycle_grain_id {
                    self.push_undo();
                    if let Some(r) = self.rows.iter_mut().find(|x| x.id == id) {
                        r.grain = match r.grain {
                            GrainDirection::None => GrainDirection::Length,
                            GrainDirection::Length => GrainDirection::Width,
                            GrainDirection::Width => GrainDirection::None,
                        };
                    }
                    self.insp_dirty_key = self.insp_dirty_key.wrapping_add(1);
                }
                if let Some(id) = cycle_route_id {
                    self.push_undo();
                    if let Some(r) = self.rows.iter_mut().find(|x| x.id == id) {
                        r.route = match r.route {
                            MachiningRoute::DrillMachine => MachiningRoute::NestingDrill,
                            MachiningRoute::NestingDrill => MachiningRoute::CutOnly,
                            MachiningRoute::CutOnly => MachiningRoute::DrillMachine,
                        };
                    }
                    self.insp_dirty_key = self.insp_dirty_key.wrapping_add(1);
                }
                });
            });
    }

    fn select_range(&mut self, vis_indices: &[usize], a_id: u64, b_id: u64, additive: bool) {
        let pos_a = vis_indices.iter().position(|&i| self.rows[i].id == a_id);
        let pos_b = vis_indices.iter().position(|&i| self.rows[i].id == b_id);
        if let (Some(ia), Some(ib)) = (pos_a, pos_b) {
            let (lo, hi) = if ia <= ib { (ia, ib) } else { (ib, ia) };
            if !additive {
                self.selected_ids.clear();
            }
            for &ri in &vis_indices[lo..=hi] {
                self.selected_ids.insert(self.rows[ri].id);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_edge_banding_tab(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        dlg_w: f32,
        body_h: f32,
        groups: &[EdgeGroupSummary],
        waste_pct_by_pair: &mut BTreeMap<String, f64>,
        jump_to_ids: &mut Option<Vec<u64>>,
    ) {
        let mut sum_net = 0.0_f64;
        let mut sum_gross = 0.0_f64;
        let mut sum_rolls = 0usize;
        let mut sum_parts = 0usize;
        let mut missing_cnt = 0usize;

        for g in groups {
            let pct = *waste_pct_by_pair.get(&g.key).unwrap_or(&10.0);
            let r_len = *self
                .roll_len_by_group
                .get(&g.key)
                .unwrap_or(&self.default_roll_len_m);
            let gross = g.net_mb * (1.0 + pct / 100.0);
            sum_net += g.net_mb;
            sum_gross += gross;
            sum_rolls += (gross / r_len).ceil() as usize;
            sum_parts += g.row_ids.len();
            if g.missing_mat {
                missing_cnt += 1;
            }
        }

        // ── 4 karty KPI ──
        let kpi_h = 66.0_f32;
        Frame::NONE
            .fill(Color32::from_rgb(20, 24, 30))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(dlg_w - 24.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let cw = ((dlg_w - 48.0) / 4.0).floor();
                    kpi_card(
                        ui,
                        cw,
                        "ŁĄCZNIE NETTO",
                        &format!("{sum_net:.2}"),
                        "mb",
                        Color32::from_rgb(43, 49, 60),
                        PRI_TX,
                        TX_3,
                    );
                    kpi_card(
                        ui,
                        cw,
                        "DO ZAMÓWIENIA (Z ZAPASEM)",
                        &format!("{sum_gross:.2}"),
                        &format!("+{:.2} mb", sum_gross - sum_net),
                        Color32::from_rgb(20, 168, 212),
                        Color32::from_rgb(56, 189, 248),
                        TX_2,
                    );
                    let missing_sub = if missing_cnt > 0 {
                        format!("{missing_cnt} bez mat.")
                    } else {
                        "wszystkie opisane".to_string()
                    };
                    kpi_card(
                        ui,
                        cw,
                        "MATERIAŁY / GRUPY",
                        &format!("{}", groups.len()),
                        &missing_sub,
                        Color32::from_rgb(43, 49, 60),
                        PRI_TX,
                        if missing_cnt > 0 {
                            Color32::from_rgb(251, 191, 36)
                        } else {
                            Color32::from_rgb(167, 227, 62)
                        },
                    );
                    kpi_card(
                        ui,
                        cw,
                        &format!("SZAC. ROLKI ({:.0} m)", self.default_roll_len_m),
                        &format!("{sum_rolls}"),
                        &format!("{sum_parts} formatek"),
                        Color32::from_rgb(43, 49, 60),
                        Color32::from_rgb(167, 227, 62),
                        TX_2,
                    );
                });
            });
        h_divider(ui, dlg_w, Color32::from_rgb(37, 43, 53));

        // ── Kompaktowy pasek narzędzi ──
        let bar_h = 38.0_f32;
        Frame::NONE
            .fill(Color32::from_rgb(22, 26, 33))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(dlg_w - 24.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("PPM na wierszu: zapas % i rozmiar rolki · kółko myszy zmienia zapas")
                            .size(FS_XS)
                            .color(TX_2),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if tinted_btn(
                            ui,
                            "ov_edge_md",
                            "Eksportuj .md",
                            Color32::from_rgb(20, 168, 212),
                        ) {
                            let md = format_edges_md(
                                groups,
                                waste_pct_by_pair,
                                &self.roll_len_by_group,
                                self.default_roll_len_m,
                            );
                            ctx.copy_text(md);
                            self.status_msg = Some((
                                "Skopiowano zestawienie Markdown (.md) do schowka".to_string(),
                                false,
                            ));
                        }
                        if ui_kit::btn(
                            ui,
                            BtnSpec::new("ov_edge_copy", "Kopiuj listę zakupów").height(26.0),
                        )
                        .clicked()
                        {
                            let txt = format_edges_txt(
                                groups,
                                waste_pct_by_pair,
                                &self.roll_len_by_group,
                                self.default_roll_len_m,
                            );
                            ctx.copy_text(txt);
                            self.status_msg = Some((
                                "Skopiowano listę zakupów obrzeży (mb)".to_string(),
                                false,
                            ));
                        }
                    });
                });
            });
        h_divider(ui, dlg_w, Color32::from_rgb(39, 45, 56));

        // ── Tabela grup obrzeży ──
        let tbl_h = (body_h - kpi_h - bar_h - 14.0).max(160.0);
        let tw = dlg_w - 24.0;
        let w_gr = 76.0_f32;
        let w_net = 92.0_f32;
        let w_pct = 96.0_f32;
        let w_tot = 110.0_f32;
        let w_roll = 160.0_f32;
        let w_mat = (tw - w_gr - w_net - w_pct - w_tot - w_roll).max(200.0);

        Frame::NONE
            .fill(Color32::from_rgb(15, 18, 23))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_height(tbl_h);
                // Nagłówek
                let (hr, _) = ui.allocate_exact_size(vec2(tw, 30.0), Sense::hover());
                let hp = ui.painter();
                hp.rect_filled(hr, 0.0_f32, Color32::from_rgb(24, 28, 35));
                hp.rect_stroke(
                    hr,
                    0.0_f32,
                    Stroke::new(1.0_f32, Color32::from_rgb(39, 45, 56)),
                    StrokeKind::Inside,
                );
                let mut hx = hr.left();
                for (lbl, cw, al) in [
                    ("Materiał", w_mat, Align2::LEFT_CENTER),
                    ("Gr.", w_gr, Align2::RIGHT_CENTER),
                    ("Netto", w_net, Align2::RIGHT_CENTER),
                    ("Zapas (%)", w_pct, Align2::RIGHT_CENTER),
                    ("Razem", w_tot, Align2::RIGHT_CENTER),
                    ("Rolka", w_roll, Align2::LEFT_CENTER),
                ] {
                    let tx = if al == Align2::LEFT_CENTER {
                        hx + 10.0
                    } else {
                        hx + cw - 10.0
                    };
                    hp.text(
                        pos2(tx, hr.center().y),
                        al,
                        lbl,
                        FontId::proportional(FS_SM),
                        Color32::from_rgb(203, 213, 225),
                    );
                    hx += cw;
                }

                ScrollArea::vertical()
                    .id_salt("ov_edge_rows")
                    .max_height((tbl_h - 38.0).max(100.0))
                    .show(ui, |ui| {
                        for g in groups {
                            let pct = *waste_pct_by_pair.get(&g.key).unwrap_or(&10.0);
                            let r_len = *self
                                .roll_len_by_group
                                .get(&g.key)
                                .unwrap_or(&self.default_roll_len_m);
                            let total = g.net_mb * (1.0 + pct / 100.0);
                            let rolls = (total / r_len).ceil().max(1.0) as usize;
                            let rem = total % r_len;
                            let fill_pct = if total <= 0.001 {
                                0.0
                            } else if rem < 0.01 {
                                100.0
                            } else {
                                (rem / r_len * 100.0).clamp(0.0, 100.0)
                            };

                            let (rr, r_resp) = ui.allocate_exact_size(vec2(tw, 38.0), Sense::click());
                            if r_resp.secondary_clicked() {
                                if let Some(pos) = r_resp.interact_pointer_pos() {
                                    self.edge_ppm = Some((g.key.clone(), pos));
                                }
                            }
                            let rp = ui.painter().clone();
                            let bg = if r_resp.hovered() {
                                Color32::from_rgb(25, 32, 42)
                            } else {
                                Color32::from_rgb(15, 18, 23)
                            };
                            rp.rect_filled(rr, 0.0_f32, bg);
                            rp.line_segment(
                                [rr.left_bottom(), rr.right_bottom()],
                                Stroke::new(1.0_f32, Color32::from_rgb(35, 41, 51)),
                            );

                            let mut rx = rr.left();
                            // 1. Materiał + (X szt.) + opcjonalny amber badge `! brak mat.`
                            let mat_col = if g.missing_mat {
                                Color32::from_rgb(251, 191, 36)
                            } else {
                                PRI_TX
                            };
                            let mg = rp.layout_no_wrap(
                                g.label.clone(),
                                FontId::proportional(FS_SM),
                                mat_col,
                            );
                            let mw = mg.size().x;
                            rp.galley(pos2(rx + 10.0, rr.center().y - mg.size().y * 0.5), mg, mat_col);
                            let qty_g = rp.layout_no_wrap(
                                format!("({} szt.)", g.qty_sum),
                                FontId::monospace(FS_XS),
                                TX_3,
                            );
                            let qx = rx + 10.0 + mw + 6.0;
                            let qw = qty_g.size().x;
                            rp.galley(pos2(qx, rr.center().y - qty_g.size().y * 0.5), qty_g, TX_3);
                            if g.missing_mat && !g.row_ids.is_empty() {
                                let bx = qx + qw + 8.0;
                                let br = Rect::from_min_size(pos2(bx, rr.center().y - 9.0), vec2(74.0, 18.0));
                                let bre = ui
                                    .interact(br, Id::new(("ov_edge_fix", &g.key)), Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                draw_cell_badge(
                                    &rp,
                                    br.center(),
                                    true,
                                    "! brak mat.",
                                    Color32::from_rgba_unmultiplied(245, 158, 11, 32),
                                    Color32::from_rgb(217, 119, 6),
                                    Color32::from_rgb(251, 191, 36),
                                );
                                if bre.clicked() {
                                    *jump_to_ids = Some(g.row_ids.clone());
                                }
                            }
                            rx += w_mat;

                            // 2. Grubość
                            rp.text(
                                pos2(rx + w_gr - 10.0, rr.center().y),
                                Align2::RIGHT_CENTER,
                                format!("{} mm", fmt_num_short(g.thickness)),
                                FontId::monospace(FS_SM),
                                TX_2,
                            );
                            rx += w_gr;

                            // 3. Netto
                            rp.text(
                                pos2(rx + w_net - 10.0, rr.center().y),
                                Align2::RIGHT_CENTER,
                                format!("{:.2}", g.net_mb),
                                FontId::monospace(FS_SM),
                                TX,
                            );
                            rx += w_net;

                            // 4. Zapas % (edytowalny kółkiem myszy)
                            let pr = Rect::from_center_size(pos2(rx + w_pct * 0.5, rr.center().y), vec2(68.0, 22.0));
                            let mut pct_buf = format!("{:.0}", pct);
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(pr));
                            let resp = child.add(
                                TextEdit::singleline(&mut pct_buf)
                                    .horizontal_align(Align::Max)
                                    .font(FontId::monospace(FS_SM)),
                            );
                            if resp.changed() {
                                if let Ok(v) = pct_buf.trim().replace(',', ".").parse::<f64>() {
                                    waste_pct_by_pair.insert(g.key.clone(), v.clamp(0.0, 100.0));
                                }
                            }
                            if resp.hovered() {
                                let dy = ctx.input(|i| i.smooth_scroll_delta.y);
                                if dy.abs() > 1.0 {
                                    let step = if dy > 0.0 { 1.0 } else { -1.0 };
                                    waste_pct_by_pair
                                        .insert(g.key.clone(), (pct + step).clamp(0.0, 100.0));
                                }
                            }
                            rx += w_pct;

                            // 5. Razem (mb)
                            rp.text(
                                pos2(rx + w_tot - 10.0, rr.center().y),
                                Align2::RIGHT_CENTER,
                                format!("{total:.2} mb"),
                                FontId::monospace(FS_SM),
                                Color32::from_rgb(56, 189, 248),
                            );
                            rx += w_tot;

                            // 6. Zielony pasek rolki
                            let lx = rx + 10.0;
                            let lw = w_roll - 20.0;
                            rp.text(
                                pos2(lx, rr.top() + 11.0),
                                Align2::LEFT_CENTER,
                                format!("{rolls} × {r_len:.0}m"),
                                FontId::monospace(FS_XS),
                                Color32::from_rgb(167, 227, 62),
                            );
                            rp.text(
                                pos2(lx + lw, rr.top() + 11.0),
                                Align2::RIGHT_CENTER,
                                format!("{fill_pct:.0}%"),
                                FontId::monospace(FS_XS),
                                TX_3,
                            );
                            let bar_bg = Rect::from_min_size(pos2(lx, rr.top() + 22.0), vec2(lw, 5.0));
                            rp.rect_filled(bar_bg, 0.0_f32, Color32::from_rgb(26, 31, 39));
                            rp.rect_stroke(
                                bar_bg,
                                0.0_f32,
                                Stroke::new(1.0_f32, Color32::from_rgb(39, 45, 56)),
                                StrokeKind::Inside,
                            );
                            let fill_w = (lw * (fill_pct as f32 / 100.0)).max(0.0);
                            rp.rect_filled(
                                Rect::from_min_size(bar_bg.min, vec2(fill_w, 5.0)),
                                0.0_f32,
                                Color32::from_rgb(149, 214, 36),
                            );
                        }
                    });
            });

        // ── Menu PPM dla wiersza obrzeża ──
        if let Some((ref gkey, pos)) = self.edge_ppm.clone() {
            let mut open_pos = Some(pos);
            let cur_waste = *waste_pct_by_pair.get(gkey).unwrap_or(&10.0);
            let cur_roll = *self
                .roll_len_by_group
                .get(gkey)
                .unwrap_or(&self.default_roll_len_m);
            let grp_ids = groups
                .iter()
                .find(|x| x.key == *gkey)
                .map(|x| x.row_ids.clone())
                .unwrap_or_default();

            ui_kit::show_context_menu_with_width(ctx, "ov_edge_ppm", &mut open_pos, 240.0, |m| {
                m.header_label("ZAPAS OBRZEŻA (TEN WIERSZ)");
                for p in [0.0_f64, 5.0, 10.0, 15.0, 20.0] {
                    if m.item(
                        if (p - cur_waste).abs() < 0.1 {
                            Some(Icon::Check)
                        } else {
                            None
                        },
                        &format!("{p:.0}%"),
                        "",
                        true,
                    ) {
                        waste_pct_by_pair.insert(gkey.clone(), p);
                    }
                }
                if m.item(
                    None,
                    &format!("Ustaw {cur_waste:.0}% wszystkim grupom"),
                    "",
                    true,
                ) {
                    for gg in groups {
                        waste_pct_by_pair.insert(gg.key.clone(), cur_waste);
                    }
                }
                m.separator();
                m.header_label("ROZMIAR ROLKI (TEN WIERSZ)");
                for rl in [50.0_f64, 75.0, 100.0, 150.0, 200.0] {
                    if m.item(
                        if (rl - cur_roll).abs() < 0.5 {
                            Some(Icon::Check)
                        } else {
                            None
                        },
                        &format!("{rl:.0} m"),
                        "",
                        true,
                    ) {
                        self.roll_len_by_group.insert(gkey.clone(), rl);
                    }
                }
                if m.item(
                    None,
                    &format!("Ustaw {cur_roll:.0} m wszystkim grupom"),
                    "",
                    true,
                ) {
                    self.default_roll_len_m = cur_roll;
                    for gg in groups {
                        self.roll_len_by_group.insert(gg.key.clone(), cur_roll);
                    }
                }
                if !grp_ids.is_empty() {
                    m.separator();
                    if m.item(
                        Some(Icon::Check),
                        "Zaznacz formatki tej grupy",
                        "",
                        true,
                    ) {
                        *jump_to_ids = Some(grp_ids.clone());
                    }
                }
            });
            if open_pos.is_none() {
                self.edge_ppm = None;
            }
        }
    }
}

// ── Pomocniki parsowania i rysowania ──

fn norm_col_header(s: &str) -> String {
    let mut base = s.trim().trim_start_matches('\u{feff}').to_lowercase();
    for (open, close) in [('[', ']'), ('(', ')')] {
        while let Some(b_start) = base.find(open) {
            if let Some(rel_end) = base[b_start..].find(close) {
                base = format!(
                    "{} {}",
                    base[..b_start].trim(),
                    base[b_start + rel_end + 1..].trim()
                );
            } else {
                break;
            }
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
        .replace([' ', '-', '.'], "_")
        .trim_matches('_')
        .to_string()
}

fn parse_rows_from_doc(doc: &CsvTableDocument, next_id: &mut u64) -> Vec<OrderPartRow> {
    let norm_headers: Vec<String> = doc.headers.iter().map(|h| norm_col_header(h)).collect();
    let find_col = |names: &[&str]| -> Option<usize> {
        norm_headers
            .iter()
            .position(|h| names.iter().any(|&n| h == n))
            .or_else(|| {
                norm_headers
                    .iter()
                    .position(|h| names.iter().any(|&n| h.starts_with(n)))
            })
    };

    let c_code = find_col(&["nr_szafki", "kod", "code", "symbol", "id"]);
    let c_len = find_col(&["dlugosc", "lpx", "length", "dl"]);
    let c_wid = find_col(&["szerokosc", "lpy", "width", "szer"]);
    let c_thk = find_col(&["grubosc", "lpz", "thickness", "gr"]);
    let c_qty = find_col(&["ilosc", "szt", "qty", "quantity"]);
    let c_edge = find_col(&["zakladka", "obrzeze", "kod_obrzeza", "oklejanie", "edge"]);
    let c_mat = find_col(&["faktyczny_material", "material", "plyta", "dekor", "decor"]);
    let c_grain = find_col(&["sloj", "grain", "uslojenie"]);
    let c_route = find_col(&["wiercenia", "trasa", "trasa_cnc", "route"]);
    let c_desc = find_col(&["opis", "nazwa_elementu", "element", "nazwa", "description"]);
    let c_cab = find_col(&["szafka", "nr_szafki", "cabinet"]);
    let c_room = find_col(&["pomieszczenie", "pokoj", "room"]);
    let c_cli = find_col(&["klient", "client", "projekt", "odbiorca"]);
    let c_ord = find_col(&["nr_zlecenia", "zlecenie", "zamowienie", "order"]);
    let c_file = find_col(&["nazwa_pliku", "plik", "file", "filename"]);

    let cell = |row: &[String], col: Option<usize>| -> String {
        col.and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };

    let mut out = Vec::with_capacity(doc.rows.len());
    for row in &doc.rows {
        let length = parse_f64(&cell(row, c_len)).unwrap_or(0.0);
        let width = parse_f64(&cell(row, c_wid)).unwrap_or(0.0);
        let thickness = parse_f64(&cell(row, c_thk)).unwrap_or(18.0);
        let qty = parse_f64(&cell(row, c_qty))
            .map(|v| v.round().max(1.0) as usize)
            .unwrap_or(1);
        let file_stem = cell(row, c_file);
        let raw_code = cell(row, c_code);
        let raw_desc = cell(row, c_desc);
        let code = if !raw_code.is_empty() {
            extract_part_code(&raw_code)
        } else if !file_stem.is_empty() {
            extract_part_code(&file_stem)
        } else if !raw_desc.is_empty() {
            extract_part_code(&raw_desc)
        } else {
            format!("P{:02}", out.len() + 1)
        };
        let grain = match cell(row, c_grain).to_ascii_uppercase().as_str() {
            "L" | "1" | "DL" | "WZDŁUŻ" | "WZDLUZ" => GrainDirection::Length,
            "W" | "2" | "SZ" | "POPRZ" | "W POPRZEK" => GrainDirection::Width,
            _ => GrainDirection::None,
        };
        let rt_low = cell(row, c_route).to_ascii_lowercase();
        let route = if rt_low.contains("wiertarka") || rt_low == "w" || rt_low == "tak" {
            MachiningRoute::DrillMachine
        } else if rt_low.contains("nesting") || rt_low == "n" {
            MachiningRoute::NestingDrill
        } else {
            MachiningRoute::CutOnly
        };

        let id = *next_id;
        *next_id += 1;
        out.push(OrderPartRow {
            id,
            code,
            length,
            width,
            thickness,
            qty,
            edge_code: cell(row, c_edge),
            material: cell(row, c_mat),
            grain,
            route,
            client: cell(row, c_cli),
            order_no: cell(row, c_ord),
            description: raw_desc,
            cabinet: cell(row, c_cab),
            room: cell(row, c_room),
            file_stem,
        });
    }
    out
}

fn parse_f64(s: &str) -> Option<f64> {
    let cleaned = s.trim().replace(' ', "").replace(',', ".");
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_dk_counts(code: &str) -> Option<(usize, usize)> {
    let up = code.trim().to_ascii_uppercase();
    let d_pos = up.find('D')?;
    let k_pos = up.find('K')?;
    let (d_str, k_str) = if d_pos < k_pos {
        (&up[..d_pos], &up[d_pos + 1..k_pos])
    } else {
        (&up[k_pos + 1..d_pos], &up[..k_pos])
    };
    let d = d_str
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>()
        .parse::<usize>()
        .ok()?;
    let k = k_str
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>()
        .parse::<usize>()
        .ok()?;
    Some((d, k))
}

fn fmt_num_short(v: f64) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.1}")
    }
}

fn grain_short(g: GrainDirection) -> &'static str {
    match g {
        GrainDirection::None => "—",
        GrainDirection::Length => "Wzdłuż",
        GrainDirection::Width => "Poprz.",
    }
}

fn route_short(r: MachiningRoute) -> &'static str {
    match r {
        MachiningRoute::DrillMachine => "Wiert.",
        MachiningRoute::NestingDrill => "Nest.",
        MachiningRoute::CutOnly => "Rozkr.",
    }
}

fn format_edges_md(
    groups: &[EdgeGroupSummary],
    waste: &BTreeMap<String, f64>,
    roll_map: &BTreeMap<String, f64>,
    default_roll: f64,
) -> String {
    let mut lines = vec![
        "# Zestawienie obrzeży".to_string(),
        String::new(),
        "| Materiał | Grubość | Netto (mb) | Zapas | Razem (mb) | Rolki |".to_string(),
        "|---|---:|---:|---:|---:|---:|".to_string(),
    ];
    for g in groups {
        let pct = *waste.get(&g.key).unwrap_or(&10.0);
        let r_len = *roll_map.get(&g.key).unwrap_or(&default_roll);
        let total = g.net_mb * (1.0 + pct / 100.0);
        let rolls = (total / r_len).ceil().max(1.0) as usize;
        lines.push(format!(
            "| {} ({} szt.) | {} mm | {:.2} | +{:.0}% | **{:.2}** | {} × {:.0}m |",
            g.label,
            g.qty_sum,
            fmt_num_short(g.thickness),
            g.net_mb,
            pct,
            total,
            rolls,
            r_len
        ));
    }
    lines.join("\n")
}

fn format_edges_txt(
    groups: &[EdgeGroupSummary],
    waste: &BTreeMap<String, f64>,
    roll_map: &BTreeMap<String, f64>,
    default_roll: f64,
) -> String {
    groups
        .iter()
        .map(|g| {
            let pct = *waste.get(&g.key).unwrap_or(&10.0);
            let r_len = *roll_map.get(&g.key).unwrap_or(&default_roll);
            let total = g.net_mb * (1.0 + pct / 100.0);
            let rolls = (total / r_len).ceil().max(1.0) as usize;
            format!(
                "{} ({} szt., {} mm): {:.2} mb (+{:.0}%, {} × {:.0}m)",
                g.label,
                g.qty_sum,
                fmt_num_short(g.thickness),
                total,
                pct,
                rolls,
                r_len
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn h_divider(ui: &mut Ui, w: f32, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0_f32, color);
}

fn tab_btn(ui: &mut Ui, id_salt: &str, label: &str, active: bool) -> bool {
    let col = if active {
        Color32::from_rgb(56, 189, 248)
    } else {
        TX_2
    };
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(FS_SM), col);
    let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 24.0, 34.0), Sense::click());
    let resp = ui
        .interact(r, Id::new(id_salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    p.galley(
        pos2(r.center().x - g.size().x * 0.5, r.center().y - g.size().y * 0.5),
        g,
        col,
    );
    if active {
        p.rect_filled(
            Rect::from_min_size(pos2(r.left(), r.bottom() - 2.0), vec2(r.width(), 2.0)),
            0.0_f32,
            Color32::from_rgb(20, 168, 212),
        );
    }
    resp.clicked()
}

fn filter_chip(ui: &mut Ui, label: &str, active: bool, is_warn: bool) -> bool {
    let (bg, bd, fg) = if active && is_warn {
        (
            Color32::from_rgba_unmultiplied(245, 158, 11, 30),
            Color32::from_rgb(245, 158, 11),
            Color32::from_rgb(251, 191, 36),
        )
    } else if active {
        (
            Color32::from_rgba_unmultiplied(20, 168, 212, 30),
            Color32::from_rgb(20, 168, 212),
            Color32::from_rgb(56, 189, 248),
        )
    } else {
        (
            Color32::from_rgb(23, 27, 34),
            Color32::from_rgb(43, 49, 60),
            TX_2,
        )
    };
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(FS_XS), fg);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 14.0, 24.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().rect_filled(r, 0.0_f32, bg);
    ui.painter()
        .rect_stroke(r, 0.0_f32, Stroke::new(1.0_f32, bd), StrokeKind::Inside);
    ui.painter().galley(
        pos2(r.center().x - g.size().x * 0.5, r.center().y - g.size().y * 0.5),
        g,
        fg,
    );
    resp.clicked()
}

fn tinted_btn(ui: &mut Ui, id_salt: &str, label: &str, accent: Color32) -> bool {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(FS_SM), accent);
    tinted_btn_w(ui, id_salt, label, g.size().x + 20.0, accent)
}

fn tinted_btn_w(ui: &mut Ui, id_salt: &str, label: &str, width: f32, accent: Color32) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
    let resp = ui
        .interact(r, Id::new(id_salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let alpha = if resp.hovered() { 48 } else { 26 };
    ui.painter().rect_filled(
        r,
        0.0_f32,
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), alpha),
    );
    ui.painter()
        .rect_stroke(r, 0.0_f32, Stroke::new(1.0_f32, accent), StrokeKind::Inside);
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(FS_SM),
        accent,
    );
    resp.clicked()
}

fn seg_toggle_btn(ui: &mut Ui, label: &str, width: f32, active: bool, accent: Color32) -> bool {
    let (bg, bd, fg) = if active {
        (
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 30),
            accent,
            accent,
        )
    } else {
        (
            Color32::from_rgb(27, 32, 40),
            Color32::from_rgb(48, 55, 68),
            TX_2,
        )
    };
    let (r, resp) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().rect_filled(r, 0.0_f32, bg);
    ui.painter()
        .rect_stroke(r, 0.0_f32, Stroke::new(1.0_f32, bd), StrokeKind::Inside);
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(FS_XS),
        fg,
    );
    resp.clicked()
}

fn badge_pill(ui: &mut Ui, text: &str, accent: Color32) {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::monospace(FS_XS), accent);
    let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 12.0, 19.0), Sense::hover());
    ui.painter().rect_filled(
        r,
        0.0_f32,
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 28),
    );
    ui.painter()
        .rect_stroke(r, 0.0_f32, Stroke::new(1.0_f32, accent), StrokeKind::Inside);
    ui.painter().galley(
        pos2(r.center().x - g.size().x * 0.5, r.center().y - g.size().y * 0.5),
        g,
        accent,
    );
}

fn draw_cell_badge(
    p: &egui::Painter,
    pos: egui::Pos2,
    centered: bool,
    text: &str,
    bg: Color32,
    bd: Color32,
    fg: Color32,
) {
    let g = p.layout_no_wrap(text.to_string(), FontId::monospace(FS_XS), fg);
    let w = g.size().x + 10.0;
    let h = 18.0_f32;
    let r = if centered {
        Rect::from_center_size(pos, vec2(w, h))
    } else {
        Rect::from_min_size(pos2(pos.x, pos.y - h * 0.5), vec2(w, h))
    };
    p.rect_filled(r, 0.0_f32, bg);
    p.rect_stroke(r, 0.0_f32, Stroke::new(1.0_f32, bd), StrokeKind::Inside);
    p.galley(
        pos2(r.center().x - g.size().x * 0.5, r.center().y - g.size().y * 0.5),
        g,
        fg,
    );
}

fn combo_input_with_suggestions(
    ui: &mut Ui,
    id_salt: &str,
    value: &mut String,
    hint: &str,
    suggestions: &BTreeSet<String>,
) {
    let w = ui.available_width();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let te_w = (w - 28.0).max(80.0);
        ui.add_sized(
            vec2(te_w, 26.0),
            TextEdit::singleline(value)
                .hint_text(hint)
                .font(FontId::proportional(FS_SM)),
        );
        if !suggestions.is_empty() {
            egui::ComboBox::from_id_salt(id_salt)
                .width(22.0)
                .selected_text("▾")
                .show_ui(ui, |ui| {
                    for s in suggestions {
                        if ui.selectable_label(value == s, s).clicked() {
                            *value = s.clone();
                        }
                    }
                });
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn kpi_card(
    ui: &mut Ui,
    width: f32,
    title: &str,
    value: &str,
    sub: &str,
    border: Color32,
    val_col: Color32,
    sub_col: Color32,
) {
    Frame::NONE
        .fill(Color32::from_rgb(24, 28, 35))
        .stroke(Stroke::new(1.0_f32, border))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width((width - 22.0).max(80.0));
            ui.label(egui::RichText::new(title).size(10.0).color(TX_3));
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(value)
                        .font(FontId::monospace(17.0))
                        .strong()
                        .color(val_col),
                );
                ui.with_layout(Layout::right_to_left(Align::BOTTOM), |ui| {
                    ui.label(egui::RichText::new(sub).size(FS_XS).color(sub_col));
                });
            });
        });
}
