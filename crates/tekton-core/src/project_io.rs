//! Zapis i odczyt plików projektu Tekton (`.tek`) oraz listy ostatnio zapisanych projektów (Recent).

use std::collections::{BTreeMap, HashMap};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::LoadedStepPanel;
use crate::cix_planner::SheetCutOverrides;
use crate::csv_edges::{CsvTableDocument, ManualRectCsvRow};
use crate::edge_code::EdgeBandOrder;
use crate::model::{ConvertOptions, EdgeBanding, GrainDirection, MachiningRoute, PanelProgram};
use crate::nesting::{NestInputPart, NestResult};
use crate::step_csv_pairing::{
    EdgeAllowance, EdgeBevel, SlantStrip, StepCsvEnrichment, SurfaceFace,
};
use crate::transforms::{PanelTransform, apply_panel_transform};

pub const TEK_PROJECT_SCHEMA_VERSION: u32 = 1;
pub const TEK_PROJECT_EXT: &str = "tek";
pub const TEK_PARTS_SCHEMA_VERSION: u32 = 1;
pub const TEK_PARTS_FILENAME: &str = "tekton.tek-part";
pub const MAX_RECENT_PROJECTS: usize = 10;

/// Zapisany stan pojedynczej formatki w pliku `.tek` (bez ciężkiej bryły B-Rep `solid`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPartState {
    pub source_path: Option<PathBuf>,
    pub file_stem: String,
    pub program: PanelProgram,
    pub dxf_program: PanelProgram,
    pub auto_z_rot_steps: usize,
    pub edge_manual: [bool; 4],
    pub user_transforms: Vec<PanelTransform>,
    pub manual_skip: bool,
    #[serde(default)]
    pub nest_skip: bool,
    pub route_override: Option<MachiningRoute>,
    pub csv_enrichment: StepCsvEnrichment,
    pub edge_allowances: Vec<EdgeAllowance>,
    pub slant_strips: Vec<SlantStrip>,
    pub edge_bevels: Vec<EdgeBevel>,
    pub surface_face: SurfaceFace,
    pub edge_order_override: Option<EdgeBandOrder>,
}

impl Default for SavedPartState {
    fn default() -> Self {
        let empty = PanelProgram {
            id: String::new(),
            name: String::new(),
            length: 0.0,
            width: 0.0,
            thickness: 18.0,
            material: None,
            grain: GrainDirection::None,
            outline: Vec::new(),
            operations: Vec::new(),
            edges: Default::default(),
            warnings: Vec::new(),
            flipped_top_bottom: false,
            disabled_ops: Default::default(),
        };
        Self {
            source_path: None,
            file_stem: String::new(),
            program: empty.clone(),
            dxf_program: empty,
            auto_z_rot_steps: 0,
            edge_manual: [false; 4],
            user_transforms: Vec::new(),
            manual_skip: false,
            nest_skip: false,
            route_override: None,
            csv_enrichment: StepCsvEnrichment::default(),
            edge_allowances: Vec::new(),
            slant_strips: Vec::new(),
            edge_bevels: Vec::new(),
            surface_face: SurfaceFace::None,
            edge_order_override: None,
        }
    }
}

impl SavedPartState {
    pub fn from_loaded(panel: &LoadedStepPanel) -> Self {
        Self {
            source_path: panel.source_path.clone(),
            file_stem: panel.file_stem.clone(),
            program: panel.program.clone(),
            dxf_program: panel.dxf_program.clone(),
            auto_z_rot_steps: panel.auto_z_rot_steps,
            edge_manual: panel.edge_manual,
            user_transforms: panel.user_transforms.clone(),
            manual_skip: panel.manual_skip,
            nest_skip: panel.nest_skip,
            route_override: panel.route_override,
            csv_enrichment: panel.csv_enrichment.clone(),
            edge_allowances: panel.edge_allowances.clone(),
            slant_strips: panel.slant_strips.clone(),
            edge_bevels: panel.edge_bevels.clone(),
            surface_face: panel.surface_face,
            edge_order_override: panel.edge_order_override,
        }
    }

    pub fn into_loaded(self) -> LoadedStepPanel {
        LoadedStepPanel {
            source_path: self.source_path,
            file_stem: self.file_stem,
            solid: None,
            program: self.program,
            dxf_program: self.dxf_program,
            auto_z_rot_steps: self.auto_z_rot_steps,
            edge_manual: self.edge_manual,
            user_transforms: self.user_transforms,
            manual_skip: self.manual_skip,
            nest_skip: self.nest_skip,
            route_override: self.route_override,
            csv_enrichment: self.csv_enrichment,
            edge_allowances: self.edge_allowances,
            slant_strips: self.slant_strips,
            edge_bevels: self.edge_bevels,
            surface_face: self.surface_face,
            edge_order_override: self.edge_order_override,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedCsvGroup {
    pub path: PathBuf,
    pub filename: String,
    pub doc: CsvTableDocument,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedInMemoryCsv {
    pub filename: String,
    pub content: String,
    pub client: String,
    pub row_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedStepNestOverride {
    pub quantity: usize,
    pub grain_override: Option<GrainDirection>,
    pub rotation_override: Option<bool>,
    pub mirror_override: Option<bool>,
    pub thickness_override: Option<f64>,
    pub frozen_flag: bool,
    pub status_reset: bool,
}

impl Default for SavedStepNestOverride {
    fn default() -> Self {
        Self {
            quantity: 1,
            grain_override: Some(GrainDirection::None),
            rotation_override: None,
            mirror_override: Some(false),
            thickness_override: None,
            frozen_flag: false,
            status_reset: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedStandaloneDxfEntry {
    pub id: u64,
    pub source_path: PathBuf,
    pub is_manual_rect: bool,
    pub raw_manual_row: Option<ManualRectCsvRow>,
    pub enabled: bool,
    pub rotation_override: Option<bool>,
    pub frozen_flag: bool,
    pub status_reset: bool,
    pub part: NestInputPart,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedClipboardEntry {
    pub part_id: u64,
    pub name: String,
    pub length: f64,
    pub width: f64,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedProjectUiState {
    pub stage_id: String,
    pub selected_idx: usize,
    pub drill_include_nesting_emergency: bool,
    pub csv_export_include_route_col: bool,
    pub parts_strip_width_mm: f64,
    pub parts_strip_length_mm: f64,
    pub collapsed_csv_groups: Vec<String>,
    pub active_sheet_idx: usize,
    pub edge_waste_pct_by_pair: BTreeMap<String, f64>,
    pub nest_group_mode: String,
}

impl Default for SavedProjectUiState {
    fn default() -> Self {
        Self {
            stage_id: "PartsCsv".to_string(),
            selected_idx: 0,
            drill_include_nesting_emergency: false,
            csv_export_include_route_col: true,
            parts_strip_width_mm: 100.0,
            parts_strip_length_mm: 250.0,
            collapsed_csv_groups: Vec::new(),
            active_sheet_idx: 0,
            edge_waste_pct_by_pair: BTreeMap::new(),
            nest_group_mode: "thickness".to_string(),
        }
    }
}

/// Pełny zapis projektu Tekton (`.tek`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TekProjectFile {
    pub schema_version: u32,
    pub app_version: String,
    pub saved_at_unix_secs: u64,
    pub active_folder_path: String,
    pub panels: Vec<SavedPartState>,
    pub csv_groups: Vec<SavedCsvGroup>,
    pub loaded_csv_path: Option<PathBuf>,
    pub in_memory_csv: Option<SavedInMemoryCsv>,
    pub step_overrides: HashMap<String, SavedStepNestOverride>,
    pub dxf_entries: Vec<SavedStandaloneDxfEntry>,
    pub nest_result: Option<NestResult>,
    pub last_parts_snapshot: HashMap<u64, NestInputPart>,
    pub clipboard: Vec<SavedClipboardEntry>,
    pub cix_overrides: HashMap<usize, SheetCutOverrides>,
    pub ui: SavedProjectUiState,
}

impl Default for TekProjectFile {
    fn default() -> Self {
        Self {
            schema_version: TEK_PROJECT_SCHEMA_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            saved_at_unix_secs: current_unix_secs(),
            active_folder_path: String::new(),
            panels: Vec::new(),
            csv_groups: Vec::new(),
            loaded_csv_path: None,
            in_memory_csv: None,
            step_overrides: HashMap::new(),
            dxf_entries: Vec::new(),
            nest_result: None,
            last_parts_snapshot: HashMap::new(),
            clipboard: Vec::new(),
            cix_overrides: HashMap::new(),
            ui: SavedProjectUiState::default(),
        }
    }
}

pub fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_file_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Nie można utworzyć katalogu '{}': {e}",
                    parent.display()
                )
            })?;
        }
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp_path = PathBuf::from(tmp);
    fs::write(&tmp_path, content)
        .map_err(|e| format!("Błąd zapisu pliku tymczasowego '{}': {e}", tmp_path.display()))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("Nie można zapisać pliku '{}': {e}", path.display())
    })
}

/// Normalizuje komponenty ścieżki (usuwa `.` i zwija `..` bez dostępu do dysku).
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn components_equal(a: &Component<'_>, b: &Component<'_>) -> bool {
    #[cfg(windows)]
    {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Konwertuje ścieżkę `target` na ścieżkę względną wobec `base_dir` (z separatorami `/`).
/// Jeśli nie da się wyznaczyć ścieżki względnej (np. inny dysk na Windows), zwraca `target`.
fn make_path_relative(target: &Path, base_dir: &Path) -> PathBuf {
    if target.as_os_str().is_empty() || !target.is_absolute() || !base_dir.is_absolute() {
        return target.to_path_buf();
    }

    let norm_target = normalize_path(target);
    let norm_base = normalize_path(base_dir);

    let t_comps: Vec<Component<'_>> = norm_target.components().collect();
    let b_comps: Vec<Component<'_>> = norm_base.components().collect();

    // Wymagaj zgodnego prefiksu / korzenia (np. ta sama litera dysku na Windows).
    let mut common = 0usize;
    while common < t_comps.len()
        && common < b_comps.len()
        && components_equal(&t_comps[common], &b_comps[common])
    {
        common += 1;
    }

    let has_same_root = match (t_comps.first(), b_comps.first()) {
        (Some(Component::Prefix(_)), Some(Component::Prefix(_))) => common >= 1,
        (Some(Component::RootDir), Some(Component::RootDir)) => common >= 1,
        _ => false,
    };
    if !has_same_root {
        return target.to_path_buf();
    }

    let mut parts: Vec<String> = Vec::new();
    for comp in &b_comps[common..] {
        if matches!(comp, Component::Normal(_)) {
            parts.push("..".to_string());
        }
    }
    for comp in &t_comps[common..] {
        if let Component::Normal(s) = comp {
            parts.push(s.to_string_lossy().into_owned());
        }
    }

    if parts.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(parts.join("/"))
    }
}

/// Rozwiązuje zapisaną ścieżkę (względną lub bezwzględną) wobec katalogu pliku `.tek`.
fn resolve_path_from_base(stored: &Path, base_dir: &Path) -> PathBuf {
    if stored.as_os_str().is_empty() || stored.is_absolute() {
        return stored.to_path_buf();
    }
    // Zamień separatory `/` i `\` na natywne przed połączeniem.
    let mut rel = PathBuf::new();
    for seg in stored.to_string_lossy().split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        rel.push(seg);
    }
    normalize_path(&base_dir.join(rel))
}

fn resolve_base_dir_for_project_file(path: &Path) -> Option<PathBuf> {
    let abs_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    abs_path.parent().map(normalize_path)
}

impl TekProjectFile {
    /// Zamienia wszystkie ścieżki w projekcie na względne względem katalogu pliku `.tek`.
    pub fn make_paths_relative(&mut self, base_dir: &Path) {
        if !self.active_folder_path.trim().is_empty() {
            let rel = make_path_relative(Path::new(&self.active_folder_path), base_dir);
            self.active_folder_path = rel.to_string_lossy().into_owned();
        }
        for p in &mut self.panels {
            if let Some(ref mut sp) = p.source_path {
                *sp = make_path_relative(sp, base_dir);
            }
        }
        for g in &mut self.csv_groups {
            g.path = make_path_relative(&g.path, base_dir);
        }
        if let Some(ref mut lp) = self.loaded_csv_path {
            *lp = make_path_relative(lp, base_dir);
        }
        for e in &mut self.dxf_entries {
            e.source_path = make_path_relative(&e.source_path, base_dir);
        }
    }

    /// Rozwiązuje ścieżki względne w projekcie względem katalogu wczytywanego pliku `.tek`.
    pub fn resolve_relative_paths(&mut self, base_dir: &Path) {
        if !self.active_folder_path.trim().is_empty() {
            let abs = resolve_path_from_base(Path::new(&self.active_folder_path), base_dir);
            self.active_folder_path = abs.to_string_lossy().into_owned();
        }
        for p in &mut self.panels {
            if let Some(ref mut sp) = p.source_path {
                *sp = resolve_path_from_base(sp, base_dir);
            }
        }
        for g in &mut self.csv_groups {
            g.path = resolve_path_from_base(&g.path, base_dir);
        }
        if let Some(ref mut lp) = self.loaded_csv_path {
            *lp = resolve_path_from_base(lp, base_dir);
        }
        for e in &mut self.dxf_entries {
            e.source_path = resolve_path_from_base(&e.source_path, base_dir);
        }
    }
}

/// Zapisuje projekt Tekton do pliku `.tek` (atomowo), ze ścieżkami względnymi wobec pliku `.tek`.
pub fn save_tek_project(path: &Path, project: &TekProjectFile) -> Result<(), String> {
    let mut to_save = project.clone();
    if let Some(base_dir) = resolve_base_dir_for_project_file(path) {
        to_save.make_paths_relative(&base_dir);
    }
    let json = serde_json::to_string_pretty(&to_save)
        .map_err(|e| format!("Błąd serializacji projektu .tek: {e}"))?;
    write_file_atomic(path, json.as_bytes())
}

/// Wczytuje projekt Tekton z pliku `.tek` i rozwiązuje ścieżki względne wobec jego lokalizacji.
pub fn load_tek_project(path: &Path) -> Result<TekProjectFile, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Nie można odczytać pliku projektu '{}': {e}", path.display()))?;
    let mut project: TekProjectFile = serde_json::from_str(&raw)
        .map_err(|e| format!("Nieprawidłowy format pliku .tek '{}': {e}", path.display()))?;
    if project.schema_version > TEK_PROJECT_SCHEMA_VERSION {
        return Err(format!(
            "Plik '{}' wymaga nowszej wersji Tektona (schema_version={} > {}).",
            path.display(),
            project.schema_version,
            TEK_PROJECT_SCHEMA_VERSION
        ));
    }
    if let Some(base_dir) = resolve_base_dir_for_project_file(path) {
        project.resolve_relative_paths(&base_dir);
    }
    Ok(project)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct RecentProjectsStore {
    files: Vec<PathBuf>,
}

fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Wczytuje listę ostatnio zapisanych plików `.tek` (maksymalnie `MAX_RECENT_PROJECTS`).
pub fn load_recent_projects(store_path: &Path) -> Vec<PathBuf> {
    let Ok(raw) = fs::read_to_string(store_path) else {
        return Vec::new();
    };
    let Ok(mut store) = serde_json::from_str::<RecentProjectsStore>(&raw) else {
        return Vec::new();
    };
    store.files.truncate(MAX_RECENT_PROJECTS);
    store.files
}

/// Dopisuje zapisany plik `.tek` na początek listy Recent (bez duplikatów, max 10) i zapisuje na dysk.
pub fn record_recent_project(store_path: &Path, project_path: &Path) -> Vec<PathBuf> {
    let mut list = load_recent_projects(store_path);
    list.retain(|p| !same_path(p, project_path));
    list.insert(0, project_path.to_path_buf());
    list.truncate(MAX_RECENT_PROJECTS);

    let store = RecentProjectsStore {
        files: list.clone(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&store) {
        let _ = write_file_atomic(store_path, json.as_bytes());
    }
    list
}

/// Zapisuje podaną listę plików Recent na dysk (np. po usunięciu nieistniejącego wpisu lub wyczyszczeniu listy).
pub fn save_recent_projects(store_path: &Path, files: &[PathBuf]) -> Result<(), String> {
    let mut trimmed = files.to_vec();
    trimmed.truncate(MAX_RECENT_PROJECTS);
    let store = RecentProjectsStore { files: trimmed };
    let json = serde_json::to_string_pretty(&store)
        .map_err(|e| format!("Błąd serializacji listy Recent: {e}"))?;
    write_file_atomic(store_path, json.as_bytes())
}

// ─────────────────────────────────────────────────────────────────────────────
// Zbiorczy plik stanu formatek `tekton.tek-part` w folderze ze STEP-ami
// ─────────────────────────────────────────────────────────────────────────────

/// Odcisk źródłowego pliku `.step` do wykrywania modyfikacji z CAD na dysku.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepFileFingerprint {
    pub file_size: u64,
    pub modified_unix_secs: u64,
}

impl StepFileFingerprint {
    pub fn from_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let modified_unix_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Some(Self {
            file_size: meta.len(),
            modified_unix_secs,
        })
    }
}

/// Zapisany stan operacji wykonywanych w trybie Formatka (`PartsCsv`) dla jednej formatki.
/// Zapisane w `.tek-part` nadpisania pojedynczej operacji (tryb `AUTO/NESTING/WIERTARKA`, `OTWORY`, `DEZAKTYWUJ`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SavedOpOverride {
    pub op_idx: usize,
    pub target: crate::model::OpTarget,
    pub mill_as_pocket: bool,
    pub disabled: bool,
}

impl Default for SavedOpOverride {
    fn default() -> Self {
        Self {
            op_idx: 0,
            target: crate::model::OpTarget::Auto,
            mill_as_pocket: false,
            disabled: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedFormatkaPart {
    pub source_filename: String,
    pub step_fingerprint: Option<StepFileFingerprint>,
    pub edges: EdgeBanding,
    pub edge_manual: [bool; 4],
    pub outline_banded: Vec<bool>,
    pub grain: GrainDirection,
    pub user_transforms: Vec<PanelTransform>,
    pub manual_skip: bool,
    #[serde(default)]
    pub nest_skip: bool,
    pub route_override: Option<MachiningRoute>,
    pub edge_allowances: Vec<EdgeAllowance>,
    pub slant_strips: Vec<SlantStrip>,
    pub edge_bevels: Vec<EdgeBevel>,
    pub surface_face: SurfaceFace,
    pub edge_order_override: Option<EdgeBandOrder>,
    pub csv_enrichment: StepCsvEnrichment,
    pub material: Option<String>,
    #[serde(default)]
    pub op_overrides: Vec<SavedOpOverride>,
}

impl Default for SavedFormatkaPart {
    fn default() -> Self {
        Self {
            source_filename: String::new(),
            step_fingerprint: None,
            edges: EdgeBanding::default(),
            edge_manual: [false; 4],
            outline_banded: Vec::new(),
            grain: GrainDirection::None,
            user_transforms: Vec::new(),
            manual_skip: false,
            nest_skip: false,
            route_override: None,
            edge_allowances: Vec::new(),
            slant_strips: Vec::new(),
            edge_bevels: Vec::new(),
            surface_face: SurfaceFace::None,
            edge_order_override: None,
            csv_enrichment: StepCsvEnrichment::default(),
            material: None,
            op_overrides: Vec::new(),
        }
    }
}

impl SavedFormatkaPart {
    pub fn from_loaded(panel: &LoadedStepPanel) -> Self {
        let source_filename = panel
            .source_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or(&panel.file_stem)
            .to_string();
        let step_fingerprint = panel
            .source_path
            .as_deref()
            .and_then(StepFileFingerprint::from_path);
        let outline_banded = panel
            .dxf_program
            .outline
            .iter()
            .map(|pt| pt.banded)
            .collect();

        let material = panel
            .dxf_program
            .material
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                panel
                    .program
                    .material
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_string);

        let mut op_overrides = Vec::new();
        for (op_idx, op) in panel.program.operations.iter().enumerate() {
            let target = op.op_target();
            let mill_as_pocket = op.is_hole_milled();
            let disabled = panel.program.is_op_disabled(op_idx);
            if target != crate::model::OpTarget::Auto || mill_as_pocket || disabled {
                op_overrides.push(SavedOpOverride {
                    op_idx,
                    target,
                    mill_as_pocket,
                    disabled,
                });
            }
        }

        Self {
            source_filename,
            step_fingerprint,
            edges: panel.program.edges.clone(),
            edge_manual: panel.edge_manual,
            outline_banded,
            grain: panel.dxf_program.grain,
            user_transforms: panel.user_transforms.clone(),
            manual_skip: panel.manual_skip,
            nest_skip: panel.nest_skip,
            route_override: panel.route_override,
            edge_allowances: panel.edge_allowances.clone(),
            slant_strips: panel.slant_strips.clone(),
            edge_bevels: panel.edge_bevels.clone(),
            surface_face: panel.surface_face,
            edge_order_override: panel.edge_order_override,
            csv_enrichment: panel.csv_enrichment.clone(),
            material,
            op_overrides,
        }
    }

    /// Zwraca `true`, jeśli plik `.step` na dysku ma inny rozmiar lub czas modyfikacji niż przy zapisie.
    pub fn step_changed_on_disk(&self, path: &Path) -> bool {
        let Some(saved_fp) = self.step_fingerprint else {
            return false;
        };
        let Some(disk_fp) = StepFileFingerprint::from_path(path) else {
            return false;
        };
        saved_fp != disk_fp
    }

    /// Nakłada zapisane ustawienia z trybu Formatka na świeżo wczytaną ze STEP formatkę.
    pub fn apply_to_loaded(&self, panel: &mut LoadedStepPanel, opts: &ConvertOptions) {
        panel.program.grain = self.grain;
        panel.dxf_program.grain = self.grain;

        if !self.user_transforms.is_empty() {
            for &xf in &self.user_transforms {
                apply_panel_transform(&mut panel.program, None, xf, opts);
            }
            panel.user_transforms = self.user_transforms.clone();
        }

        panel.program.edges = self.edges.clone();
        panel.dxf_program.edges = self.edges.clone();
        panel.edge_manual = self.edge_manual;

        if !self.outline_banded.is_empty()
            && self.outline_banded.len() == panel.dxf_program.outline.len()
        {
            for (pt, &b) in panel
                .dxf_program
                .outline
                .iter_mut()
                .zip(self.outline_banded.iter())
            {
                pt.banded = b;
            }
        }
        if !self.outline_banded.is_empty()
            && self.outline_banded.len() == panel.program.outline.len()
        {
            for (pt, &b) in panel
                .program
                .outline
                .iter_mut()
                .zip(self.outline_banded.iter())
            {
                pt.banded = b;
            }
        }

        panel.manual_skip = self.manual_skip;
        panel.nest_skip = self.nest_skip;
        panel.route_override = self.route_override;
        panel.edge_allowances = self.edge_allowances.clone();
        panel.slant_strips = self.slant_strips.clone();
        panel.edge_bevels = self.edge_bevels.clone();
        panel.surface_face = self.surface_face;
        panel.edge_order_override = self.edge_order_override;
        panel.csv_enrichment = self.csv_enrichment.clone();
        panel.program.disabled_ops.clear();
        panel.dxf_program.disabled_ops.clear();
        for ov in &self.op_overrides {
            if let Some(op) = panel.program.operations.get_mut(ov.op_idx) {
                op.set_op_target(ov.target);
                if let crate::model::Operation::VerticalDrill { mill_as_pocket, .. } = op {
                    *mill_as_pocket = ov.mill_as_pocket;
                }
            }
            if let Some(d_op) = panel.dxf_program.operations.get_mut(ov.op_idx) {
                d_op.set_op_target(ov.target);
                if let crate::model::Operation::VerticalDrill { mill_as_pocket, .. } = d_op {
                    *mill_as_pocket = ov.mill_as_pocket;
                }
            }
            if ov.disabled && ov.op_idx < panel.program.operations.len() {
                panel.program.set_op_disabled(ov.op_idx, true);
                panel.dxf_program.set_op_disabled(ov.op_idx, true);
            }
        }

        if let Some(ref mat) = self.material {
            if !mat.trim().is_empty() {
                panel.program.material = Some(mat.clone());
                panel.dxf_program.material = Some(mat.clone());
            }
        }
    }
}

/// Zbiorczy plik `tekton.tek-part` przechowywany w folderze obok plików `.step`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TekPartsFile {
    pub schema_version: u32,
    pub app_version: String,
    pub saved_at_unix_secs: u64,
    pub parts: BTreeMap<String, SavedFormatkaPart>,
}

impl Default for TekPartsFile {
    fn default() -> Self {
        Self {
            schema_version: TEK_PARTS_SCHEMA_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            saved_at_unix_secs: current_unix_secs(),
            parts: BTreeMap::new(),
        }
    }
}

pub fn tek_parts_path_for_dir(dir: &Path) -> PathBuf {
    dir.join(TEK_PARTS_FILENAME)
}

pub fn save_tek_parts(path: &Path, file: &TekPartsFile) -> Result<(), String> {
    let json = serde_json::to_string_pretty(file)
        .map_err(|e| format!("Błąd serializacji pliku {TEK_PARTS_FILENAME}: {e}"))?;
    write_file_atomic(path, json.as_bytes())
}

pub fn load_tek_parts(path: &Path) -> Result<TekPartsFile, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Nie można odczytać pliku '{}': {e}", path.display()))?;
    let file: TekPartsFile = serde_json::from_str(&raw)
        .map_err(|e| format!("Nieprawidłowy format pliku '{}': {e}", path.display()))?;
    if file.schema_version > TEK_PARTS_SCHEMA_VERSION {
        return Err(format!(
            "Plik '{}' wymaga nowszej wersji Tektona (schema_version={} > {}).",
            path.display(),
            file.schema_version,
            TEK_PARTS_SCHEMA_VERSION
        ));
    }
    Ok(file)
}

/// Scala stan wczytanych formatek z istniejącym `tekton.tek-part` w katalogu `dir`
/// (zachowując wpisy innych formatek z tego folderu) i zapisuje atomowo na dysk.
pub fn merge_and_save_tek_parts(dir: &Path, panels: &[LoadedStepPanel]) -> Result<(PathBuf, usize), String> {
    let path = tek_parts_path_for_dir(dir);
    let mut store = if path.is_file() {
        load_tek_parts(&path).unwrap_or_default()
    } else {
        TekPartsFile::default()
    };
    store.schema_version = TEK_PARTS_SCHEMA_VERSION;
    store.app_version = env!("CARGO_PKG_VERSION").to_string();
    store.saved_at_unix_secs = current_unix_secs();

    let mut updated = 0usize;
    for p in panels {
        let belongs = p
            .source_path
            .as_ref()
            .and_then(|sp| sp.parent())
            .map(|parent| same_path(parent, dir))
            .unwrap_or(true);
        if belongs && !p.file_stem.trim().is_empty() {
            store
                .parts
                .insert(p.file_stem.clone(), SavedFormatkaPart::from_loaded(p));
            updated += 1;
        }
    }

    if updated > 0 {
        save_tek_parts(&path, &store)?;
    }
    Ok((path, updated))
}

#[inline]
fn hash_f64(h: &mut DefaultHasher, v: f64) {
    v.to_bits().hash(h);
}

/// Szybki, bezalokacyjny hash stanu trybu Formatka dla wszystkich załadowanych formatek.
/// Służy do niezawodnego wykrywania zmian (debounce auto-zapisu `tekton.tek-part` oraz `*` dla `.tek`).
pub fn hash_formatka_state(panels: &[LoadedStepPanel]) -> u64 {
    let mut h = DefaultHasher::new();
    panels.len().hash(&mut h);
    for p in panels {
        p.file_stem.hash(&mut h);
        hash_f64(&mut h, p.program.edges.face1_bottom);
        hash_f64(&mut h, p.program.edges.face2_top);
        hash_f64(&mut h, p.program.edges.face3_left);
        hash_f64(&mut h, p.program.edges.face4_right);
        p.edge_manual.hash(&mut h);
        p.dxf_program.outline.len().hash(&mut h);
        for pt in &p.dxf_program.outline {
            pt.banded.hash(&mut h);
        }
        (p.dxf_program.grain as u8).hash(&mut h);
        p.user_transforms.len().hash(&mut h);
        for &xf in &p.user_transforms {
            (xf as u8).hash(&mut h);
        }
        p.manual_skip.hash(&mut h);
        p.route_override.hash(&mut h);
        p.program.disabled_ops.len().hash(&mut h);
        for &di in &p.program.disabled_ops {
            di.hash(&mut h);
        }
        for (oi, op) in p.program.operations.iter().enumerate() {
            let t = op.op_target();
            let m = op.is_hole_milled();
            if t != crate::model::OpTarget::Auto || m {
                oi.hash(&mut h);
                (t as u8).hash(&mut h);
                m.hash(&mut h);
            }
        }
        p.edge_allowances.len().hash(&mut h);
        for a in &p.edge_allowances {
            a.seg_idx.hash(&mut h);
            a.face.hash(&mut h);
            hash_f64(&mut h, a.amount_mm);
        }
        p.slant_strips.len().hash(&mut h);
        for s in &p.slant_strips {
            s.seg_idx.hash(&mut h);
            s.slant_no.hash(&mut h);
            s.adj_face.hash(&mut h);
            hash_f64(&mut h, s.width_mm);
            hash_f64(&mut h, s.length_mm);
        }
        p.edge_bevels.len().hash(&mut h);
        for b in &p.edge_bevels {
            b.seg_idx.hash(&mut h);
            b.face.hash(&mut h);
            hash_f64(&mut h, b.angle_deg);
            b.positive.hash(&mut h);
            b.had_edge_band.hash(&mut h);
        }
        (p.surface_face as u8).hash(&mut h);
        p.edge_order_override.map(|o| o as u8).hash(&mut h);
        p.dxf_program.material.hash(&mut h);
        p.csv_enrichment.code.hash(&mut h);
        p.csv_enrichment.description.hash(&mut h);
        p.csv_enrichment.cabinet_no.hash(&mut h);
        p.csv_enrichment.room.hash(&mut h);
        p.csv_enrichment.comment.hash(&mut h);
        p.csv_enrichment.pdf_item_no.hash(&mut h);
        p.csv_enrichment.qty.hash(&mut h);
        p.csv_enrichment.edge_code.hash(&mut h);
        if let Some(ref al) = p.csv_enrichment.allowance {
            true.hash(&mut h);
            hash_f64(&mut h, al.add_length_mm);
            hash_f64(&mut h, al.add_width_mm);
            al.reason.hash(&mut h);
            al.already_in_step.hash(&mut h);
            al.both_sides.hash(&mut h);
        } else {
            false.hash(&mut h);
        }
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EdgeBanding, Operation, Point2};

    #[test]
    fn roundtrip_tek_project_file() {
        let dir = std::env::temp_dir().join("tekton_test_project_io");
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("sample.tek");

        let mut part = SavedPartState::default();
        part.file_stem = "SZ-01-02".to_string();
        part.program.name = "SZ-01-02".to_string();
        part.program.length = 720.0;
        part.program.width = 560.0;
        part.program.thickness = 18.0;
        part.program.edges = EdgeBanding {
            face1_bottom: 0.8,
            face2_top: 2.0,
            face3_left: 0.0,
            face4_right: 0.8,
        };
        part.program.outline = vec![
            Point2::new(0.0, 0.0),
            Point2::new(720.0, 0.0),
            Point2::new(720.0, 560.0),
            Point2::new(0.0, 560.0),
        ];
        part.program.operations.push(Operation::VerticalDrill {
            face: 5,
            x: 37.0,
            y: 50.0,
            diameter: 5.0,
            depth: 12.0,
            is_through: false,
            target: Default::default(),
            mill_as_pocket: false,
        });
        part.edge_allowances.push(EdgeAllowance {
            seg_idx: Some(1),
            face: 4,
            amount_mm: 50.0,
        });
        part.edge_bevels.push(EdgeBevel {
            seg_idx: Some(0),
            face: 1,
            angle_deg: 45.0,
            positive: true,
            had_edge_band: false,
        });
        part.surface_face = SurfaceFace::AcrylicTop;
        part.edge_order_override = Some(EdgeBandOrder::LongThenShort);
        part.route_override = Some(MachiningRoute::DrillMachine);

        let mut proj = TekProjectFile::default();
        proj.active_folder_path = r"D:\Projekty\Kuchnia".to_string();
        proj.panels.push(part);

        save_tek_project(&file, &proj).expect("save_tek_project");
        let loaded = load_tek_project(&file).expect("load_tek_project");
        assert_eq!(loaded.schema_version, TEK_PROJECT_SCHEMA_VERSION);
        assert_eq!(loaded.panels.len(), 1);
        assert_eq!(loaded.panels[0].file_stem, "SZ-01-02");
        assert_eq!(loaded.panels[0].program.operations.len(), 1);
        assert_eq!(loaded.panels[0].edge_allowances.len(), 1);
        assert_eq!(loaded.panels[0].edge_bevels.len(), 1);
        assert_eq!(loaded.panels[0].surface_face, SurfaceFace::AcrylicTop);
        assert_eq!(
            loaded.panels[0].edge_order_override,
            Some(EdgeBandOrder::LongThenShort)
        );
        assert_eq!(
            loaded.panels[0].route_override,
            Some(MachiningRoute::DrillMachine)
        );

        let _ = fs::remove_file(&file);
    }

    #[test]
    fn recent_projects_caps_at_10_and_deduplicates() {
        let dir = std::env::temp_dir().join("tekton_test_recent_io");
        let _ = fs::create_dir_all(&dir);
        let store = dir.join("recent.json");
        let _ = fs::remove_file(&store);

        for i in 1..=12 {
            let p = PathBuf::from(format!(r"C:\Projekty\proj_{i:02}.tek"));
            record_recent_project(&store, &p);
        }
        let list = load_recent_projects(&store);
        assert_eq!(list.len(), MAX_RECENT_PROJECTS);
        assert_eq!(list[0], PathBuf::from(r"C:\Projekty\proj_12.tek"));
        assert_eq!(list[9], PathBuf::from(r"C:\Projekty\proj_03.tek"));

        // Ponowny zapis proj_05 przesuwa go na górę bez duplikatu
        let dup = PathBuf::from(r"C:\Projekty\proj_05.tek");
        let updated = record_recent_project(&store, &dup);
        assert_eq!(updated.len(), MAX_RECENT_PROJECTS);
        assert_eq!(updated[0], dup);
        assert_eq!(
            updated.iter().filter(|p| *p == &dup).count(),
            1
        );

        let _ = fs::remove_file(&store);
    }

    #[test]
    fn roundtrip_tek_parts_and_fingerprint_detection() {
        let dir = std::env::temp_dir().join("tekton_test_tek_part_io");
        let _ = fs::create_dir_all(&dir);
        let step_file = dir.join("SZ-01-02.step");
        fs::write(&step_file, "STEP_V1").expect("write dummy step");
        let parts_file = tek_parts_path_for_dir(&dir);
        let _ = fs::remove_file(&parts_file);

        let mut panel = SavedPartState::default().into_loaded();
        panel.file_stem = "SZ-01-02".to_string();
        panel.source_path = Some(step_file.clone());
        panel.program.edges = EdgeBanding {
            face1_bottom: 2.0,
            face2_top: 0.8,
            face3_left: 0.0,
            face4_right: 0.8,
        };
        panel.edge_manual = [true, true, false, true];
        panel.surface_face = SurfaceFace::AcrylicTop;
        panel.edge_order_override = Some(EdgeBandOrder::LongThenShort);
        panel.route_override = Some(MachiningRoute::DrillMachine);
        panel.edge_allowances.push(EdgeAllowance {
            seg_idx: Some(1),
            face: 4,
            amount_mm: 50.0,
        });

        let (_, saved_count) = merge_and_save_tek_parts(&dir, &[panel]).expect("save tek-part");
        assert_eq!(saved_count, 1);

        let loaded = load_tek_parts(&parts_file).expect("load tek-part");
        let entry = loaded.parts.get("SZ-01-02").expect("entry exists");
        assert!(!entry.step_changed_on_disk(&step_file));

        // Zmiana zawartości (rozmiaru) pliku STEP powinna zostać wykryta
        fs::write(&step_file, "STEP_V2_LONGER_CONTENT").expect("update dummy step");
        assert!(entry.step_changed_on_disk(&step_file));

        // Nałożenie na świeżo wczytaną formatkę odtwarza dane trybu Formatka
        let mut fresh = SavedPartState::default().into_loaded();
        fresh.file_stem = "SZ-01-02".to_string();
        fresh.source_path = Some(step_file.clone());
        entry.apply_to_loaded(&mut fresh, &ConvertOptions::default());
        assert_eq!(fresh.program.edges.face1_bottom, 2.0);
        assert_eq!(fresh.surface_face, SurfaceFace::AcrylicTop);
        assert_eq!(fresh.edge_allowances.len(), 1);
        assert_eq!(fresh.route_override, Some(MachiningRoute::DrillMachine));

        let _ = fs::remove_file(&parts_file);
        let _ = fs::remove_file(&step_file);
    }

    #[test]
    fn tek_project_saves_relative_paths_and_resolves_after_move() {
        let root = std::env::temp_dir().join("tekton_test_rel_paths");
        let dir_a = root.join("pc_a").join("Patryk");
        let dir_b = root.join("pc_b").join("Klienci").join("Patryk");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&dir_a).expect("create dir_a");
        fs::create_dir_all(&dir_b).expect("create dir_b");

        let tek_a = dir_a.join("projekt.tek");
        let step_a = dir_a.join("2_STEP").join("PA-01-17_Panel_917x948,5.step");
        let csv_a = dir_a.join("lista.csv");

        let mut part = SavedPartState::default();
        part.file_stem = "PA-01-17_Panel_917x948,5".to_string();
        part.source_path = Some(step_a);

        let mut proj = TekProjectFile::default();
        proj.active_folder_path = dir_a.to_string_lossy().into_owned();
        proj.loaded_csv_path = Some(csv_a);
        proj.panels.push(part);

        save_tek_project(&tek_a, &proj).expect("save_tek_project");

        // W pliku JSON na dysku ścieżki muszą być względne (bez pc_a)
        let raw = fs::read_to_string(&tek_a).expect("read raw json");
        assert!(raw.contains(r#""source_path": "2_STEP/PA-01-17_Panel_917x948,5.step""#), "raw:\n{raw}");
        assert!(raw.contains(r#""loaded_csv_path": "lista.csv""#), "raw:\n{raw}");
        assert!(raw.contains(r#""active_folder_path": ".""#), "raw:\n{raw}");
        assert!(!raw.contains("pc_a"), "raw should not leak pc_a:\n{raw}");

        // Przeniesienie pliku .tek do katalogu pc_b (symulacja innego PC)
        let tek_b = dir_b.join("projekt.tek");
        fs::copy(&tek_a, &tek_b).expect("copy tek to pc_b");

        let loaded = load_tek_project(&tek_b).expect("load_tek_project");
        assert_eq!(
            loaded.panels[0].source_path.as_deref(),
            Some(dir_b.join("2_STEP").join("PA-01-17_Panel_917x948,5.step").as_path())
        );
        assert_eq!(
            loaded.loaded_csv_path.as_deref(),
            Some(dir_b.join("lista.csv").as_path())
        );
        assert_eq!(PathBuf::from(&loaded.active_folder_path), dir_b);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tek_part_roundtrips_op_overrides_and_disabled_ops() {
        let mut loaded = SavedPartState::default().into_loaded();
        loaded.file_stem = "OP_OV".to_string();
        let op = Operation::VerticalDrill {
            face: 5,
            x: 100.0,
            y: 100.0,
            diameter: 35.0,
            depth: 18.0,
            is_through: true,
            target: crate::model::OpTarget::Auto,
            mill_as_pocket: false,
        };
        loaded.program.operations.push(op.clone());
        loaded.dxf_program.operations.push(op);

        let h_before = hash_formatka_state(&[loaded.clone()]);
        loaded.program.set_op_disabled(0, true);
        loaded.dxf_program.set_op_disabled(0, true);
        loaded.program.operations[0].set_op_target(crate::model::OpTarget::Nesting);
        loaded.dxf_program.operations[0].set_op_target(crate::model::OpTarget::Nesting);
        if let Operation::VerticalDrill { mill_as_pocket, .. } = &mut loaded.program.operations[0] {
            *mill_as_pocket = true;
        }
        let h_after = hash_formatka_state(&[loaded.clone()]);
        assert_ne!(h_before, h_after, "Hash powinien wykryć zmianę op_overrides / disabled_ops");

        let saved = SavedFormatkaPart::from_loaded(&loaded);
        assert_eq!(saved.op_overrides.len(), 1);
        assert!(saved.op_overrides[0].disabled);
        assert_eq!(saved.op_overrides[0].target, crate::model::OpTarget::Nesting);
        assert!(saved.op_overrides[0].mill_as_pocket);

        let json = serde_json::to_string(&saved).expect("serialize");
        let back: SavedFormatkaPart = serde_json::from_str(&json).expect("deserialize");

        let mut fresh = SavedPartState::default().into_loaded();
        let op2 = Operation::VerticalDrill {
            face: 5,
            x: 100.0,
            y: 100.0,
            diameter: 35.0,
            depth: 18.0,
            is_through: true,
            target: crate::model::OpTarget::Auto,
            mill_as_pocket: false,
        };
        fresh.program.operations.push(op2.clone());
        fresh.dxf_program.operations.push(op2);
        back.apply_to_loaded(&mut fresh, &ConvertOptions::default());

        assert!(fresh.program.is_op_disabled(0));
        assert!(fresh.dxf_program.is_op_disabled(0));
        assert_eq!(fresh.program.operations[0].op_target(), crate::model::OpTarget::Nesting);
        assert!(fresh.program.operations[0].is_hole_milled());
        assert!(fresh.dxf_program.operations[0].is_hole_milled());
    }
}
