#![allow(dead_code)]

use crate::cix_ui::NestSubView;
use crate::order_viewer::{CsvViewerAction, CsvViewerModal, OrderRowSeed};
use crate::layers::{self, LayerDock, LayerState};
use crate::pairing_modal::{
    PairingCsvEntry, PairingModalAction, PairingModalState, draw_pairing_modal,
};
use crate::mill_dialog::{MillEditorAction, MillEditorState};
use crate::mode_switcher::{ModeViewSwitcher, SwitcherConfig};
use crate::nesting_ui::{
    ClipboardEntry, InMemoryCsv, NestUndoPayload, NestingUiState, StandaloneDxfEntry,
    StepNestOverride,
};
use crate::settings::{SettingsAction, SettingsCategory, SettingsDialogState};
use crate::theme::*;
use crate::ui_kit::{
    self, BtnSpec, BtnVariant, Icon, ToastKind, btn, draw_icon, icon_btn, icon_widget,
    show_modal_dlg, show_popup_menu_at_width, split_button, split_button_down,
};
use crate::updater::{UpdateChecker, UpdateStatus};
use crate::viewport::{
    OpAssignMode, PartsCsvOverlay, Selection, ViewMode, ViewportAction, ViewportState,
    draw_cad_viewport, draw_dxf_viewport, dxf_preview_layer_rgb,
};
use egui::{Color32, CornerRadius, Frame, Key, Margin, RichText, ScrollArea, Stroke, Vec2};
use tekton_core::config::AppConfig;
use tekton_core::csv_edges::{
    CsvTableDocument, apply_csv_edges_from_file, match_panel_to_csv_doc, sync_panels_to_csv_doc,
};
use tekton_core::dxf_writer::build_dxf_scene;
use tekton_core::mill_planner::{
    is_editable_milling_op, plan_operation_passes, tessellate_open_chain,
};
use tekton_core::model::{
    GrainDirection, MachiningRoute, OpTarget, Operation, PanelProgram, groove_can_use_saw_width,
    groove_saw_passes, groove_uses_saw_blade, rabbet_saw_pass_offsets_from_edge, tessellate_loop,
};
use tekton_core::project_io::{
    SavedClipboardEntry, SavedCsvGroup, SavedFormatkaPart, SavedInMemoryCsv, SavedPartState,
    SavedProjectUiState, SavedStandaloneDxfEntry, SavedStepNestOverride, TEK_PARTS_FILENAME,
    TEK_PROJECT_EXT, TEK_PROJECT_SCHEMA_VERSION, TekProjectFile, current_unix_secs,
    hash_formatka_state, load_recent_projects, load_tek_parts, load_tek_project,
    merge_and_save_tek_parts, record_recent_project, save_recent_projects, save_tek_project,
    tek_parts_path_for_dir,
};
use tekton_core::scx_writer::{render_scx_xml_full_with_map, ScxLineTarget};
use tekton_core::transforms::{
    PanelTransform, build_scx_passes, ensure_saw_grooves_on_top_with_steps, format_transforms_chip,
    has_dual_scx_passes_with_saw, recompute_panel_warnings,
};
use tekton_core::{
    LoadedStepPanel, format_num, load_step_panel, resolve_export_dirs, save_program_dxf,
    save_program_scx_passes,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct LoadedCsvGroup {
    pub path: PathBuf,
    pub filename: String,
    pub doc: CsvTableDocument,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomTab {
    Operations,
    DxfLayers,
    ProgramCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppStage {
    /// Etap 1: Formatki & CSV (wizualna weryfikacja STEP ↔ CSV, etykiety trasy, obrzeża, eksport CSV)
    PartsCsv,
    /// Etap 2: Wiertarka SCX (formatki z trasą Wiertarka + przełącznik awaryjny, eksport SCX / DXF)
    DrillScx,
    /// Etap 3: Nesting & CIX (układanie płyt, Rozkrój CIX z B_GEO, naklejki, raporty)
    NestingCix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrillLeftTab {
    Parts,
    Inspector,
    Code,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportModalKind {
    Both,
    ScxOnly,
    DxfOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveModal {
    About,
    Shortcuts,
    Export(ExportModalKind),
}

#[derive(Clone)]
struct PendingStepConflict {
    panel_idx: usize,
    file_stem: String,
    saved: SavedFormatkaPart,
}

#[derive(Clone)]
struct UndoSnapshot {
    label: String,
    panels: Vec<LoadedStepPanel>,
    nest: NestUndoPayload,
}

pub struct NanxingStudioApp {
    pub cfg_path: PathBuf,
    pub cfg: AppConfig,
    pub settings_dlg: SettingsDialogState,
    pub mill_dlg: MillEditorState,
    pub csv_viewer: CsvViewerModal,
    pub nesting: NestingUiState,
    pub panels: Vec<LoadedStepPanel>,
    pub selected_idx: usize,
    pub active_scx_pass: usize,
    pub selection: Option<Selection>,
    pub hover_edge_from_inspector: Option<u8>,
    pub hover_outline_seg_from_inspector: Option<usize>,
    pub hover_dxf_layer: Option<String>,
    pub search_query: String,
    pub viewport: ViewportState,
    pub bottom_tab: BottomTab,
    pub drill_left_tab: DrillLeftTab,
    pub stage: AppStage,
    pub mode_switcher: ModeViewSwitcher,
    pub layer_dock: LayerDock,
    pub layers: LayerState,
    pub prev_parts_tool: crate::viewport::PartsCanvasTool,
    pub saved_layers_before_tool: Option<LayerState>,
    /// Przełącznik awaryjny w Etapie 2 (Wiertarka SCX): włącza do podglądu i eksportu SCX także formatki `Wiercenie Nesting`.
    pub drill_include_nesting_emergency: bool,
    /// Filtr trasy w lewym panelu Etapu 1 (`None` = wszystkie formatki).
    pub parts_route_filter: Option<MachiningRoute>,
    pub parts_custom_thk_buf: String,
    /// Czy przy aktualizacji / eksporcie CSV dopisywać kolumnę `TRASA_CNC` (lub aktualizować `Wiercenia`).
    pub csv_export_include_route_col: bool,
    pub active_folder_path: String,
    pub csv_matched_panels: usize,
    last_window_title: String,
    pub status_msg: String,
    pub status_msg_at: Option<std::time::Instant>,
    pub status_highlight: bool,
    active_modal: Option<ActiveModal>,
    pub left_panel_open: bool,
    pub right_panel_open: bool,
    pub left_panel_width: f32,
    pub nest_left_panel_width: f32,
    pub right_panel_width: f32,
    last_left_panel_rect: egui::Rect,
    last_center_panel_rect: egui::Rect,
    pub loaded_csv_groups: Vec<LoadedCsvGroup>,
    pub pairing_modal: Option<PairingModalState>,
    pub parts_drawer_open: bool,
    /// 0 = Auto (włącza skosy), 1 = Górny bok (X-Z), 2 = Boczny (Y-Z), 3 = Oba wyłączone
    pub parts_side_profile_cycle: u8,
    /// Domyślna szerokość listwy ochronnej w kącie rozwartym (mm, np. 100 mm)
    pub parts_strip_width_mm: f64,
    /// Domyślna długość listwy ochronnej w kącie rozwartym (mm, np. 250 mm)
    pub parts_strip_length_mm: f64,
    pub collapsed_csv_groups: HashSet<String>,
    pub edge_waste_pct_by_pair: std::collections::BTreeMap<String, f64>,
    left_panel_ppm: Option<(usize, egui::Pos2)>,
    focus_search_next: bool,
    undo_stack: Vec<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
    mill_pre_edit_snap: Option<UndoSnapshot>,
    recent_projects_path: PathBuf,
    recent_projects: Vec<PathBuf>,
    current_project_path: Option<PathBuf>,
    project_dirty: bool,
    last_seen_parts_hash: u64,
    last_saved_parts_hash: u64,
    parts_autosave_due_at: Option<Instant>,
    parts_last_saved_at: Option<Instant>,
    parts_last_saved_path: Option<PathBuf>,
    pending_step_conflicts: Vec<PendingStepConflict>,
    updater: UpdateChecker,
}

impl NanxingStudioApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_industrial_theme(&cc.egui_ctx);

        let cfg_path = resolve_config_path();
        let cfg = AppConfig::load_or_create(&cfg_path);
        let recent_projects_path = resolve_recent_projects_path();
        let recent_projects = load_recent_projects(&recent_projects_path);
        let start_path = if !cfg.default_open_dir.trim().is_empty() {
            cfg.default_open_dir.clone()
        } else {
            "Brak wczytanego folderu STEP".to_string()
        };

        let updater = UpdateChecker::default();
        updater.check_in_background(env!("CARGO_PKG_VERSION"), Some(cc.egui_ctx.clone()));

        let mut app = Self {
            cfg_path,
            cfg,
            settings_dlg: SettingsDialogState::default(),
            mill_dlg: MillEditorState::default(),
            csv_viewer: CsvViewerModal::default(),
            nesting: NestingUiState::default(),
            panels: Vec::new(),
            selected_idx: 0,
            active_scx_pass: 0,
            selection: None,
            hover_edge_from_inspector: None,
            hover_outline_seg_from_inspector: None,
            hover_dxf_layer: None,
            search_query: String::new(),
            viewport: ViewportState::default(),
            bottom_tab: BottomTab::Operations,
            drill_left_tab: DrillLeftTab::Parts,
            stage: AppStage::PartsCsv,
            mode_switcher: ModeViewSwitcher::default(),
            layer_dock: LayerDock::default(),
            layers: LayerState::default(),
            prev_parts_tool: crate::viewport::PartsCanvasTool::Select,
            saved_layers_before_tool: None,
            drill_include_nesting_emergency: false,
            parts_route_filter: None,
            parts_custom_thk_buf: String::new(),
            csv_export_include_route_col: true,
            active_folder_path: start_path,
            csv_matched_panels: 0,
            last_window_title: String::new(),
            status_msg: "Gotowy — otwórz plik lub folder STEP, aby wygenerować SCX i DXF".to_string(),
            status_msg_at: Some(std::time::Instant::now()),
            status_highlight: false,
            active_modal: None,
            left_panel_open: true,
            right_panel_open: false,
            left_panel_width: 360.0,
            nest_left_panel_width: 360.0,
            right_panel_width: 400.0,
            last_left_panel_rect: egui::Rect::NOTHING,
            last_center_panel_rect: egui::Rect::NOTHING,
            loaded_csv_groups: Vec::new(),
            pairing_modal: None,
            parts_drawer_open: false,
            parts_side_profile_cycle: 0,
            parts_strip_width_mm: 100.0,
            parts_strip_length_mm: 250.0,
            collapsed_csv_groups: HashSet::new(),
            edge_waste_pct_by_pair: std::collections::BTreeMap::new(),
            left_panel_ppm: None,
            focus_search_next: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            mill_pre_edit_snap: None,
            recent_projects_path,
            recent_projects,
            current_project_path: None,
            project_dirty: false,
            last_seen_parts_hash: 0,
            last_saved_parts_hash: 0,
            parts_autosave_due_at: None,
            parts_last_saved_at: None,
            parts_last_saved_path: None,
            pending_step_conflicts: Vec::new(),
            updater,
        };

        if let Some(arg_path) = std::env::args_os().nth(1).map(PathBuf::from) {
            if is_tek_file(&arg_path) {
                app.open_project_from_path(arg_path, None);
            }
        }

        app
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status_msg = msg.into();
        self.status_msg_at = Some(std::time::Instant::now());
        self.status_highlight = true;
    }

    /// Zwraca komunikat ostrzegawczy, jeśli wyeksportowywane formatki zawierają dezaktywowane operacje.
    fn disabled_ops_export_warning(&self, only_selected: bool) -> Option<String> {
        let mut parts_cnt = 0usize;
        let mut ops_cnt = 0usize;
        if only_selected {
            if let Some(p) = self.panels.get(self.selected_idx) {
                let c = p.program.disabled_ops_count();
                if c > 0 {
                    parts_cnt = 1;
                    ops_cnt = c;
                }
            }
        } else {
            for p in &self.panels {
                let c = p.program.disabled_ops_count();
                if c > 0 {
                    parts_cnt += 1;
                    ops_cnt += c;
                }
            }
        }
        if ops_cnt > 0 {
            Some(format!(
                "UWAGA: istnieją dezaktywowane operacje ({ops_cnt} szt. na {parts_cnt} formatkach) — bez obróbki (w DXF/CIX tylko linie GEO na warstwie DEZAKTYWOWANE)"
            ))
        } else {
            None
        }
    }

    /// Zwraca minimalną bezpieczną grubość formatki wynikającą z aktywnych (niedezaktywowanych)
    /// operacji nieprzelotowych — aby zmiana grubości w locie nie wypchnęła otworu/rowka/kieszeni
    /// poza formatkę ani nie zamieniła ślepej obróbki w przelotową.
    fn min_allowed_thickness_for_panel(panel: &PanelProgram) -> Option<(f64, String)> {
        let cur_thk = panel.thickness;
        let mut max_depth = 0.0_f64;
        let mut reason = String::new();
        for (idx, op) in panel.operations.iter().enumerate() {
            if panel.is_op_disabled(idx) {
                continue;
            }
            let (d, lbl) = match op {
                Operation::VerticalDrill {
                    diameter,
                    depth,
                    is_through,
                    ..
                } if !*is_through && *depth > 0.05 && *depth < cur_thk - 0.05 => {
                    (*depth, format!("otwór nieprzelotowy Ø{:.1} (gł. {:.1} mm)", diameter, depth))
                }
                Operation::Groove { depth, .. }
                    if *depth > 0.05 && *depth < cur_thk - 0.15 =>
                {
                    (*depth, format!("rowek/wręg nieprzelotowy (gł. {:.1} mm)", depth))
                }
                Operation::MillPocket {
                    depth, is_through, ..
                } if !*is_through && *depth > 0.05 && *depth < cur_thk - 0.15 => {
                    (*depth, format!("kieszeń nieprzelotowa (gł. {:.1} mm)", depth))
                }
                Operation::LamelloP14 {
                    face, max_depth, ..
                } if (*face == 5 || *face == 6) && *max_depth > 0.05 && *max_depth < cur_thk - 0.05 => {
                    (*max_depth, format!("Lamello P14 F{} (gł. {:.1} mm)", face, max_depth))
                }
                Operation::LamelloCabineo {
                    depth,
                    collar_depth,
                    ..
                } => {
                    let cd = depth.max(collar_depth.unwrap_or(0.0));
                    if cd > 0.05 && cd < cur_thk - 0.05 {
                        (cd, format!("Cabineo (gł. {:.1} mm)", cd))
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            if d > max_depth {
                max_depth = d;
                reason = lbl;
            }
        }
        if max_depth > 0.05 {
            Some((max_depth, reason))
        } else {
            None
        }
    }

    fn set_export_status(&mut self, base_msg: String, only_selected: bool) {
        if let Some(warn) = self.disabled_ops_export_warning(only_selected) {
            self.set_status(format!("{base_msg}  ·  {warn}"));
        } else {
            self.set_status(base_msg);
        }
    }

    fn push_disabled_ops_toast(&self, ctx: &egui::Context, only_selected: bool) {
        if let Some(warn) = self.disabled_ops_export_warning(only_selected) {
            ui_kit::push_toast(ctx, ToastKind::Warning, warn);
        }
    }

    fn build_tek_project(&self) -> TekProjectFile {
        let stage_id = match self.stage {
            AppStage::PartsCsv => "PartsCsv",
            AppStage::DrillScx => "DrillScx",
            AppStage::NestingCix => "NestingCix",
        }
        .to_string();

        let mut csv_groups: Vec<SavedCsvGroup> = self
            .loaded_csv_groups
            .iter()
            .map(|g| {
                let doc = if self
                    .csv_viewer
                    .file_path()
                    .is_some_and(|vp| vp == g.path.as_path())
                {
                    self.csv_viewer.document().cloned().unwrap_or_else(|| g.doc.clone())
                } else {
                    g.doc.clone()
                };
                SavedCsvGroup {
                    path: g.path.clone(),
                    filename: g.filename.clone(),
                    doc,
                }
            })
            .collect();
        if csv_groups.is_empty() {
            if let Some(doc) = self.csv_viewer.document() {
                let path = self
                    .csv_viewer
                    .file_path()
                    .map(Path::to_path_buf)
                    .or_else(|| self.nesting.loaded_csv_path.clone())
                    .unwrap_or_else(|| PathBuf::from("zamowienie.csv"));
                let filename = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("zamowienie.csv")
                    .to_string();
                csv_groups.push(SavedCsvGroup {
                    path,
                    filename,
                    doc: doc.clone(),
                });
            }
        }

        TekProjectFile {
            schema_version: TEK_PROJECT_SCHEMA_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            saved_at_unix_secs: current_unix_secs(),
            active_folder_path: self.active_folder_path.clone(),
            panels: self.panels.iter().map(SavedPartState::from_loaded).collect(),
            csv_groups,
            loaded_csv_path: self.nesting.loaded_csv_path.clone(),
            in_memory_csv: self.nesting.in_memory_csv.as_ref().map(|m| SavedInMemoryCsv {
                filename: m.filename.clone(),
                content: m.content.clone(),
                client: m.client.clone(),
                row_count: m.row_count,
            }),
            step_overrides: self
                .nesting
                .step_overrides
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        SavedStepNestOverride {
                            quantity: v.quantity,
                            grain_override: v.grain_override,
                            rotation_override: v.rotation_override,
                            mirror_override: v.mirror_override,
                            thickness_override: v.thickness_override,
                            frozen_flag: v.frozen_flag,
                            status_reset: v.status_reset,
                        },
                    )
                })
                .collect(),
            dxf_entries: self
                .nesting
                .dxf_entries
                .iter()
                .map(|e| SavedStandaloneDxfEntry {
                    id: e.id,
                    source_path: e.source_path.clone(),
                    is_manual_rect: e.is_manual_rect,
                    raw_manual_row: e.raw_manual_row.clone(),
                    enabled: e.enabled,
                    rotation_override: e.rotation_override,
                    frozen_flag: e.frozen_flag,
                    status_reset: e.status_reset,
                    part: e.part.clone(),
                })
                .collect(),
            nest_result: self.nesting.result.clone(),
            last_parts_snapshot: self.nesting.last_parts_snapshot.clone(),
            clipboard: self
                .nesting
                .clipboard
                .iter()
                .map(|c| SavedClipboardEntry {
                    part_id: c.part_id,
                    name: c.name.clone(),
                    length: c.length,
                    width: c.width,
                    selected: c.selected,
                })
                .collect(),
            cix_overrides: self.nesting.cix.overrides.clone(),
            ui: SavedProjectUiState {
                stage_id,
                selected_idx: self.selected_idx,
                drill_include_nesting_emergency: self.drill_include_nesting_emergency,
                csv_export_include_route_col: self.csv_export_include_route_col,
                parts_strip_width_mm: self.parts_strip_width_mm,
                parts_strip_length_mm: self.parts_strip_length_mm,
                collapsed_csv_groups: self.collapsed_csv_groups.iter().cloned().collect(),
                active_sheet_idx: self.nesting.active_sheet_idx,
                edge_waste_pct_by_pair: self.edge_waste_pct_by_pair.clone(),
                nest_group_mode: match self.nesting.group_mode {
                    crate::nesting_ui::NestGroupMode::Thickness
                    | crate::nesting_ui::NestGroupMode::Dimensions => "thickness",
                    crate::nesting_ui::NestGroupMode::ThicknessMaterial => "thickness_material",
                    crate::nesting_ui::NestGroupMode::None => "none",
                }
                .to_string(),
            },
        }
    }

    fn apply_tek_project(&mut self, project: TekProjectFile, project_path: PathBuf) {
        self.panels = project
            .panels
            .into_iter()
            .map(SavedPartState::into_loaded)
            .collect();
        self.loaded_csv_groups = project
            .csv_groups
            .into_iter()
            .map(|g| LoadedCsvGroup {
                path: g.path,
                filename: g.filename,
                doc: g.doc,
            })
            .collect();
        self.active_folder_path = if !project.active_folder_path.trim().is_empty() {
            project.active_folder_path
        } else {
            project_path
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        };

        self.nesting.loaded_csv_path = project.loaded_csv_path.or_else(|| {
            self.loaded_csv_groups.first().map(|g| g.path.clone())
        });
        if let Some(primary_grp) = self
            .nesting
            .loaded_csv_path
            .as_ref()
            .and_then(|lp| self.loaded_csv_groups.iter().find(|g| &g.path == lp))
            .or_else(|| self.loaded_csv_groups.first())
        {
            self.csv_viewer
                .replace_document(primary_grp.doc.clone(), Some(primary_grp.path.clone()));
        } else if let Some(ref lp) = self.nesting.loaded_csv_path {
            if lp.is_file() {
                if let Ok(doc) = CsvTableDocument::load_from_file(lp) {
                    let filename = lp
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("zamowienie.csv")
                        .to_string();
                    self.loaded_csv_groups.push(LoadedCsvGroup {
                        path: lp.clone(),
                        filename,
                        doc: doc.clone(),
                    });
                    self.csv_viewer.replace_document(doc, Some(lp.clone()));
                } else {
                    self.csv_viewer.clear();
                }
            } else {
                self.csv_viewer.clear();
            }
        } else {
            self.csv_viewer.clear();
        }
        self.nesting.in_memory_csv = project.in_memory_csv.map(|m| InMemoryCsv {
            filename: m.filename,
            content: m.content,
            client: m.client,
            row_count: m.row_count,
        });
        self.nesting.step_overrides = project
            .step_overrides
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    StepNestOverride {
                        quantity: v.quantity,
                        grain_override: v.grain_override,
                        rotation_override: v.rotation_override,
                        mirror_override: v.mirror_override,
                        thickness_override: v.thickness_override,
                        frozen_flag: v.frozen_flag,
                        status_reset: v.status_reset,
                    },
                )
            })
            .collect();
        self.nesting.dxf_entries = project
            .dxf_entries
            .into_iter()
            .map(|e| StandaloneDxfEntry {
                id: e.id,
                source_path: e.source_path,
                is_manual_rect: e.is_manual_rect,
                raw_manual_row: e.raw_manual_row,
                enabled: e.enabled,
                rotation_override: e.rotation_override,
                frozen_flag: e.frozen_flag,
                status_reset: e.status_reset,
                part: e.part,
            })
            .collect();
        self.nesting.sync_next_dxf_id();
        self.nesting.result = project.nest_result;
        self.nesting.last_parts_snapshot = project.last_parts_snapshot;
        self.nesting.clipboard = project
            .clipboard
            .into_iter()
            .map(|c| ClipboardEntry {
                part_id: c.part_id,
                name: c.name,
                length: c.length,
                width: c.width,
                selected: c.selected,
            })
            .collect();
        self.nesting.cix.invalidate_all();
        self.nesting.cix.overrides = project.cix_overrides;

        let max_sheet = self
            .nesting
            .result
            .as_ref()
            .map(|r| r.sheets.len().saturating_sub(1))
            .unwrap_or(0);
        self.nesting.active_sheet_idx = project.ui.active_sheet_idx.min(max_sheet);

        self.selected_idx = if self.panels.is_empty() {
            0
        } else {
            project.ui.selected_idx.min(self.panels.len() - 1)
        };
        self.active_scx_pass = 0;
        self.selection = None;
        self.drill_include_nesting_emergency = project.ui.drill_include_nesting_emergency;
        self.csv_export_include_route_col = project.ui.csv_export_include_route_col;
        self.parts_strip_width_mm = project.ui.parts_strip_width_mm.max(10.0);
        self.parts_strip_length_mm = project.ui.parts_strip_length_mm.max(20.0);
        self.collapsed_csv_groups = project.ui.collapsed_csv_groups.into_iter().collect();
        self.edge_waste_pct_by_pair = project.ui.edge_waste_pct_by_pair;
        self.nesting.group_mode = match project.ui.nest_group_mode.as_str() {
            "thickness_material" => crate::nesting_ui::NestGroupMode::ThicknessMaterial,
            "none" => crate::nesting_ui::NestGroupMode::None,
            _ => crate::nesting_ui::NestGroupMode::Thickness,
        };

        let target_stage = match project.ui.stage_id.as_str() {
            "DrillScx" => AppStage::DrillScx,
            "NestingCix" => AppStage::NestingCix,
            _ => AppStage::PartsCsv,
        };
        self.set_stage(target_stage);

        // Jeśli projekt zawiera zarówno formatki STEP, jak i CSV, ale przed zapisem nie było jeszcze
        // uruchomione parowanie STEP ↔ CSV (brak `csv_enrichment`), wykonaj automatyczne parowanie
        // na podstawie zapisanego dokumentu CSV (wykrywa AKRYL, HDF, obrzeża z CSV, materiały i kody).
        let needs_auto_pair = !self.panels.is_empty()
            && !self.loaded_csv_groups.is_empty()
            && self
                .panels
                .iter()
                .all(|p| p.csv_enrichment.code.is_none() && p.csv_enrichment.edge_code.is_none());
        if needs_auto_pair {
            let primary = self
                .nesting
                .loaded_csv_path
                .as_ref()
                .and_then(|lp| self.loaded_csv_groups.iter().find(|g| &g.path == lp))
                .or_else(|| self.loaded_csv_groups.first())
                .cloned();
            if let Some(grp) = primary {
                let inputs: Vec<tekton_core::step_csv_pairing::StepPanelInput<'_>> = self
                    .panels
                    .iter()
                    .enumerate()
                    .map(|(idx, p)| tekton_core::step_csv_pairing::StepPanelInput {
                        panel_idx: idx,
                        file_stem: &p.file_stem,
                        dxf_program: &p.dxf_program,
                        edges: &p.program.edges,
                        route: p.effective_route(),
                    })
                    .collect();
                let report = tekton_core::step_csv_pairing::run_step_csv_pairing(
                    &inputs,
                    &grp.doc,
                    &grp.filename,
                    self.cfg.sticker_drawer_order_dk,
                );
                self.apply_pairing_report(&report, "");
                let strip_words = self.cfg.material_strip_words_list();
                let std_doc =
                    tekton_core::step_csv_pairing::build_tekton_standard_csv_with_strip_words(
                        &report,
                        "",
                        "",
                        "",
                        &strip_words,
                    );
                if let Some(dst_grp) = self
                    .loaded_csv_groups
                    .iter_mut()
                    .find(|g| g.path == grp.path)
                {
                    dst_grp.doc = std_doc.clone();
                }
                self.csv_viewer
                    .replace_document(std_doc, Some(grp.path.clone()));
            }
        }

        self.csv_matched_panels = self
            .panels
            .iter()
            .filter(|p| {
                p.csv_enrichment.code.is_some()
                    || self.loaded_csv_groups.iter().any(|g| {
                        match_panel_to_csv_doc(
                            &g.doc,
                            &p.file_stem,
                            &p.dxf_program,
                            &p.program.edges,
                        )
                        .is_some()
                    })
            })
            .count();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.viewport.reset_camera();
        self.nesting.reset_camera();
        self.current_project_path = Some(project_path);
        self.project_dirty = false;
        self.sync_parts_hash_clean();
    }

    fn default_project_save_dir(&self) -> Option<PathBuf> {
        if let Some(ref cur) = self.current_project_path {
            if let Some(p) = cur.parent() {
                if p.is_dir() {
                    return Some(p.to_path_buf());
                }
            }
        }
        existing_dir(&self.cfg.default_projects_dir)
            .or_else(|| existing_dir(&self.active_folder_path))
            .or_else(|| existing_dir(&self.cfg.default_save_dir))
            .or_else(|| existing_dir(&self.cfg.default_open_dir))
    }

    fn default_project_file_name(&self) -> String {
        if let Some(ref cur) = self.current_project_path {
            if let Some(name) = cur.file_name().and_then(|n| n.to_str()) {
                return name.to_string();
            }
        }
        if let Some(dir) = existing_dir(&self.active_folder_path) {
            if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
                let clean = name.trim();
                if !clean.is_empty() {
                    return format!("{clean}.{TEK_PROJECT_EXT}");
                }
            }
        }
        format!("projekt.{TEK_PROJECT_EXT}")
    }

    fn save_project_to_path(&mut self, mut path: PathBuf, ctx: Option<&egui::Context>) {
        let has_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(TEK_PROJECT_EXT));
        if !has_ext {
            path.set_extension(TEK_PROJECT_EXT);
        }

        let project = self.build_tek_project();
        match save_tek_project(&path, &project) {
            Ok(()) => {
                self.current_project_path = Some(path.clone());
                self.project_dirty = false;
                self.recent_projects = record_recent_project(&self.recent_projects_path, &path);
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("projekt.tek");
                let msg = format!(
                    "Zapisano projekt '{}' ({} formatek)",
                    fname,
                    self.panels.len()
                );
                self.set_status(msg.clone());
                if let Some(ctx) = ctx {
                    ui_kit::push_toast(ctx, ToastKind::Success, msg);
                }
            }
            Err(err) => {
                self.set_status(err.clone());
                if let Some(ctx) = ctx {
                    ui_kit::push_toast(ctx, ToastKind::Error, err);
                }
            }
        }
    }

    fn save_project_interactive(&mut self, ctx: &egui::Context) {
        if let Some(path) = self.current_project_path.clone() {
            self.save_project_to_path(path, Some(ctx));
        } else {
            self.save_project_as_dialog(ctx);
        }
    }

    fn save_project_as_dialog(&mut self, ctx: &egui::Context) {
        let mut dlg = rfd::FileDialog::new()
            .set_title("Zapisz projekt Tekton (.tek)")
            .add_filter("Projekt Tekton (*.tek)", &[TEK_PROJECT_EXT])
            .set_file_name(self.default_project_file_name());
        if let Some(dir) = self.default_project_save_dir() {
            dlg = dlg.set_directory(dir);
        }
        if let Some(path) = dlg.save_file() {
            self.save_project_to_path(path, Some(ctx));
        }
    }

    fn open_project_dialog(&mut self, ctx: &egui::Context) {
        let mut dlg = rfd::FileDialog::new()
            .set_title("Otwórz projekt Tekton (.tek)")
            .add_filter("Projekt Tekton (*.tek)", &[TEK_PROJECT_EXT]);
        if let Some(dir) = existing_dir(&self.cfg.default_projects_dir)
            .or_else(|| self.default_project_save_dir())
        {
            dlg = dlg.set_directory(dir);
        }
        if let Some(path) = dlg.pick_file() {
            self.open_project_from_path(path, Some(ctx));
        }
    }

    fn open_project_from_path(&mut self, path: PathBuf, ctx: Option<&egui::Context>) {
        if !path.is_file() {
            let msg = format!("Plik projektu nie istnieje: {}", path.display());
            self.set_status(msg.clone());
            if let Some(ctx) = ctx {
                ui_kit::push_toast(ctx, ToastKind::Warning, msg);
            }
            return;
        }
        match load_tek_project(&path) {
            Ok(project) => {
                let n_panels = project.panels.len();
                let n_dxf = project.dxf_entries.len();
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("projekt.tek")
                    .to_string();
                self.apply_tek_project(project, path);
                let msg = if n_dxf > 0 {
                    format!("Wczytano projekt '{fname}' ({n_panels} formatek STEP + {n_dxf} DXF)")
                } else {
                    format!("Wczytano projekt '{fname}' ({n_panels} formatek)")
                };
                self.set_status(msg.clone());
                if let Some(ctx) = ctx {
                    ui_kit::push_toast(ctx, ToastKind::Success, msg);
                }
            }
            Err(err) => {
                self.set_status(err.clone());
                if let Some(ctx) = ctx {
                    ui_kit::push_toast(ctx, ToastKind::Error, err);
                }
            }
        }
    }

    fn clear_recent_projects(&mut self, ctx: &egui::Context) {
        self.recent_projects.clear();
        let _ = save_recent_projects(&self.recent_projects_path, &[]);
        self.set_status("Wyczyszczono listę ostatnich projektów");
        ui_kit::push_toast(ctx, ToastKind::Info, "Wyczyszczono listę ostatnich projektów");
    }

    fn sync_parts_hash_clean(&mut self) {
        let h = hash_formatka_state(&self.panels);
        self.last_seen_parts_hash = h;
        self.last_saved_parts_hash = h;
        self.parts_autosave_due_at = None;
    }

    /// Wykrywa zmiany stanu trybu Formatka i zarządza 3-sekundowym debounce auto-zapisu `tekton.tek-part`.
    fn tick_tek_parts_autosave(&mut self, ctx: &egui::Context) {
        if self.panels.is_empty() {
            self.parts_autosave_due_at = None;
            return;
        }
        let cur_hash = hash_formatka_state(&self.panels);
        if cur_hash != self.last_seen_parts_hash {
            self.last_seen_parts_hash = cur_hash;
            self.project_dirty = true;
            if cur_hash != self.last_saved_parts_hash {
                self.parts_autosave_due_at = Some(Instant::now() + Duration::from_secs(3));
            } else {
                self.parts_autosave_due_at = None;
            }
        }

        if let Some(due) = self.parts_autosave_due_at {
            let now = Instant::now();
            if now >= due {
                self.save_tek_parts_now(false, None);
            } else {
                let wait = due.saturating_duration_since(now).min(Duration::from_millis(250));
                ctx.request_repaint_after(wait);
            }
        }
    }

    /// Zapisuje natychmiast `tekton.tek-part` dla wszystkich katalogów zawierających wczytane pliki `.step`.
    fn save_tek_parts_now(&mut self, manual: bool, ctx: Option<&egui::Context>) {
        if self.panels.is_empty() {
            self.parts_autosave_due_at = None;
            return;
        }

        let mut dirs: Vec<PathBuf> = Vec::new();
        for p in &self.panels {
            if let Some(parent) = p.source_path.as_ref().and_then(|sp| sp.parent()) {
                if parent.is_dir() && !dirs.iter().any(|d| d == parent) {
                    dirs.push(parent.to_path_buf());
                }
            }
        }
        if dirs.is_empty() {
            if let Some(dir) = existing_dir(&self.active_folder_path) {
                dirs.push(dir);
            }
        }

        let mut total_saved = 0usize;
        let mut last_path: Option<PathBuf> = None;
        let mut first_err: Option<String> = None;

        for dir in dirs {
            match merge_and_save_tek_parts(&dir, &self.panels) {
                Ok((path, n)) if n > 0 => {
                    total_saved += n;
                    last_path = Some(path);
                }
                Ok(_) => {}
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }

        let cur_hash = hash_formatka_state(&self.panels);
        self.last_seen_parts_hash = cur_hash;
        self.last_saved_parts_hash = cur_hash;
        self.parts_autosave_due_at = None;

        if let Some(err) = first_err {
            if manual {
                self.set_status(err.clone());
                if let Some(ctx) = ctx {
                    ui_kit::push_toast(ctx, ToastKind::Error, err);
                }
            }
            return;
        }

        if total_saved > 0 {
            self.parts_last_saved_at = Some(Instant::now());
            self.parts_last_saved_path = last_path;
            if manual {
                let msg = format!("Zapisano {TEK_PARTS_FILENAME} ({total_saved} formatek)");
                self.set_status(msg.clone());
                if let Some(ctx) = ctx {
                    ui_kit::push_toast(ctx, ToastKind::Success, msg);
                }
            }
        }
    }

    fn flush_pending_tek_parts_save(&mut self) {
        if self.parts_autosave_due_at.is_some() {
            self.save_tek_parts_now(false, None);
        }
    }

    /// Wczytuje i nakłada `tekton.tek-part` dla nowo dodanych formatek w zakresie `start_idx..self.panels.len()`.
    /// Dla niezmienionych `.step` nakłada automatycznie; dla zmodyfikowanych na dysku zbiera konflikty do okna dialogowego.
    fn apply_tek_parts_for_range(&mut self, start_idx: usize) -> (usize, usize) {
        if start_idx >= self.panels.len() {
            return (0, 0);
        }
        let opts = self.cfg.to_convert_options();
        let mut cache: HashMap<PathBuf, Option<tekton_core::project_io::TekPartsFile>> =
            HashMap::new();
        let mut applied = 0usize;
        let mut conflicts = 0usize;

        for idx in start_idx..self.panels.len() {
            let Some(src_path) = self.panels[idx].source_path.clone() else {
                continue;
            };
            let Some(parent) = src_path.parent().map(Path::to_path_buf) else {
                continue;
            };
            let parts_path = tek_parts_path_for_dir(&parent);
            let loaded_file = cache.entry(parts_path.clone()).or_insert_with(|| {
                if parts_path.is_file() {
                    load_tek_parts(&parts_path).ok()
                } else {
                    None
                }
            });
            let Some(store) = loaded_file.as_ref() else {
                continue;
            };
            let stem = self.panels[idx].file_stem.clone();
            let Some(saved) = store.parts.get(&stem).cloned() else {
                continue;
            };

            if saved.step_changed_on_disk(&src_path) {
                self.pending_step_conflicts.push(PendingStepConflict {
                    panel_idx: idx,
                    file_stem: stem,
                    saved,
                });
                conflicts += 1;
            } else {
                saved.apply_to_loaded(&mut self.panels[idx], &opts);
                self.parts_last_saved_path = Some(parts_path);
                applied += 1;
            }
        }
        (applied, conflicts)
    }

    fn make_undo_snapshot(&self, label: impl Into<String>) -> UndoSnapshot {
        UndoSnapshot {
            label: label.into(),
            panels: self.panels.clone(),
            nest: self.nesting.snapshot_for_undo(),
        }
    }

    fn push_undo(&mut self, label: impl Into<String>) {
        let snap = self.make_undo_snapshot(label);
        self.undo_stack.push(snap);
        if self.undo_stack.len() > 30 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn drain_nesting_undo(&mut self) {
        if self.nesting.pending_undo_records.is_empty() {
            return;
        }
        let recs: Vec<_> = self.nesting.pending_undo_records.drain(..).collect();
        for (lbl, nest_payload) in recs {
            self.undo_stack.push(UndoSnapshot {
                label: lbl,
                panels: self.panels.clone(),
                nest: nest_payload,
            });
            if self.undo_stack.len() > 30 {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
    }

    fn perform_undo(&mut self, ctx: &egui::Context) {
        let Some(prev) = self.undo_stack.pop() else {
            self.set_status("Brak operacji do cofnięcia");
            return;
        };
        let cur = self.make_undo_snapshot(prev.label.clone());
        self.redo_stack.push(cur);
        self.panels = prev.panels;
        self.nesting.apply_undo_payload(prev.nest);
        if self.selected_idx >= self.panels.len() && !self.panels.is_empty() {
            self.selected_idx = self.panels.len() - 1;
        }
        let msg = format!("Cofnięto: {}", prev.label);
        ui_kit::push_toast(ctx, ToastKind::Info, msg.clone());
        self.set_status(msg);
    }

    fn perform_redo(&mut self, ctx: &egui::Context) {
        let Some(next) = self.redo_stack.pop() else {
            self.set_status("Brak operacji do ponowienia");
            return;
        };
        let cur = self.make_undo_snapshot(next.label.clone());
        self.undo_stack.push(cur);
        self.panels = next.panels;
        self.nesting.apply_undo_payload(next.nest);
        if self.selected_idx >= self.panels.len() && !self.panels.is_empty() {
            self.selected_idx = self.panels.len() - 1;
        }
        let msg = format!("Ponowiono: {}", next.label);
        ui_kit::push_toast(ctx, ToastKind::Info, msg.clone());
        self.set_status(msg);
    }

    fn save_config(&mut self) {
        if let Err(err) = self.cfg.save(&self.cfg_path) {
            self.set_status(format!("Uwaga: {err}"));
        }
    }

    fn redetect_all(&mut self) {
        let opts = self.cfg.to_convert_options();
        for p in &mut self.panels {
            p.redetect(&opts);
        }
    }

    fn stage_to_index(stage: AppStage) -> usize {
        match stage {
            AppStage::PartsCsv => 0,
            AppStage::DrillScx => 1,
            AppStage::NestingCix => 2,
        }
    }

    fn index_to_stage(idx: usize) -> AppStage {
        match idx {
            0 => AppStage::PartsCsv,
            1 => AppStage::DrillScx,
            _ => AppStage::NestingCix,
        }
    }

    fn current_view_index_for_stage(&self, stage: AppStage) -> usize {
        match stage {
            AppStage::PartsCsv => 0,
            AppStage::DrillScx => {
                if self.viewport.view_mode == ViewMode::Dxf2D {
                    1
                } else {
                    0
                }
            }
            AppStage::NestingCix => {
                if self.nesting.cix.sub_view == NestSubView::CixCut {
                    1
                } else {
                    0
                }
            }
        }
    }

    fn apply_switcher_view(&mut self, mode_idx: usize, view_idx: usize) {
        match mode_idx {
            0 => {
                self.viewport.view_mode = ViewMode::Cad;
            }
            1 => match view_idx {
                1 => {
                    // Podgląd DXF
                    self.viewport.view_mode = ViewMode::Dxf2D;
                    if self.drill_left_tab == DrillLeftTab::Code {
                        self.drill_left_tab = DrillLeftTab::Inspector;
                    }
                    if self.bottom_tab == BottomTab::Operations {
                        self.bottom_tab = BottomTab::DxfLayers;
                    }
                }
                _ => {
                    // Widok SCX
                    self.viewport.view_mode = ViewMode::Cad;
                    if self.bottom_tab == BottomTab::DxfLayers {
                        self.bottom_tab = BottomTab::Operations;
                    }
                }
            },
            2 => match view_idx {
                1 => {
                    self.nesting.manual_move_mode = false;
                    self.nesting.show_unplaced_tab = false;
                    self.nesting.cix.sub_view = NestSubView::CixCut;
                }
                _ => {
                    self.nesting.cix.sub_view = NestSubView::Layout;
                }
            },
            _ => {}
        }
    }

    fn sync_panel_materials_from_csv(&mut self) {
        for loaded in &mut self.panels {
            let has_mat = loaded
                .dxf_program
                .material
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            if has_mat {
                continue;
            }
            let csv_m = self
                .csv_viewer
                .document()
                .and_then(|doc| {
                    match_panel_to_csv_doc(
                        doc,
                        &loaded.file_stem,
                        &loaded.dxf_program,
                        &loaded.program.edges,
                    )
                })
                .or_else(|| {
                    self.loaded_csv_groups.iter().find_map(|g| {
                        match_panel_to_csv_doc(
                            &g.doc,
                            &loaded.file_stem,
                            &loaded.dxf_program,
                            &loaded.program.edges,
                        )
                    })
                });
            if let Some(mat) = csv_m
                .as_ref()
                .map(|m| m.csv_material.trim())
                .filter(|s| !s.is_empty())
            {
                loaded.program.material = Some(mat.to_string());
                loaded.dxf_program.material = Some(mat.to_string());
            }
        }
    }

    fn set_stage(&mut self, next: AppStage) {
        self.stage = next;
        self.nesting.mode_active = next == AppStage::NestingCix;
        if self.nesting.mode_active {
            self.sync_panel_materials_from_csv();
        }
        let m_idx = Self::stage_to_index(next);
        self.mode_switcher.sync_mode(m_idx);
        let saved_view = self.mode_switcher.view_cur[m_idx];
        self.apply_switcher_view(m_idx, saved_view);
        if next == AppStage::DrillScx {
            // Jeśli aktywna formatka nie kwalifikuje się do wiertarki, przeskocz na pierwszą pasującą
            let cur_ok = self
                .panels
                .get(self.selected_idx)
                .is_some_and(|p| p.should_export_scx(self.drill_include_nesting_emergency));
            if !cur_ok {
                if let Some(first_ok) = self
                    .panels
                    .iter()
                    .position(|p| p.should_export_scx(self.drill_include_nesting_emergency))
                {
                    self.selected_idx = first_ok;
                    self.active_scx_pass = 0;
                    self.selection = None;
                }
            }
        }
    }

    fn is_panel_skipped(&self, p: &LoadedStepPanel) -> bool {
        !p.should_export_scx(self.drill_include_nesting_emergency)
    }

    fn exportable_count(&self) -> usize {
        self.panels
            .iter()
            .filter(|p| {
                p.should_export_scx(self.drill_include_nesting_emergency)
                    && !p.program.operations.is_empty()
            })
            .count()
    }

    fn open_step_folder_dialog(&mut self) {
        let mut dlg = rfd::FileDialog::new().set_title("Wybierz folder z plikami .STEP / .STP");
        if let Some(dir) = existing_dir(&self.cfg.default_open_dir) {
            dlg = dlg.set_directory(dir);
        }
        let Some(folder) = dlg.pick_folder() else {
            return;
        };

        let mut paths: Vec<PathBuf> = Vec::new();
        if let Ok(entries) = fs::read_dir(&folder) {
            for entry in entries.flatten() {
                let p = entry.path();
                if is_step_file(&p) {
                    paths.push(p);
                }
            }
        }
        paths.sort();

        if paths.is_empty() {
            self.set_status("Nie znaleziono plików .step / .stp w wybranym folderze");
            return;
        }

        self.load_step_paths(&paths, Some(folder));
    }

    fn open_step_files_dialog(&mut self) {
        let mut dlg = rfd::FileDialog::new()
            .set_title("Wybierz pliki .STEP / .STP")
            .add_filter("STEP 3D CAD (*.step, *.stp)", &["step", "stp", "STEP", "STP"]);
        if let Some(dir) = existing_dir(&self.cfg.default_open_dir) {
            dlg = dlg.set_directory(dir);
        }
        let Some(files) = dlg.pick_files() else {
            return;
        };
        let parent = files.first().and_then(|f| f.parent()).map(Path::to_path_buf);
        self.load_step_paths(&files, parent);
    }

    fn load_step_paths(&mut self, paths: &[PathBuf], folder: Option<PathBuf>) {
        self.flush_pending_tek_parts_save();
        self.pending_step_conflicts.clear();
        let opts = self.cfg.to_convert_options();
        let mut loaded = Vec::new();
        let mut errors = 0usize;
        let mut last_err = String::new();

        for p in paths {
            match load_step_panel(p, &opts) {
                Ok(panel) => loaded.push(panel),
                Err(e) => {
                    errors += 1;
                    last_err = e;
                }
            }
        }

        if loaded.is_empty() {
            self.set_status(format!("Błąd odczytu STEP: {last_err}"));
            return;
        }

        if let Some(dir) = folder {
            self.active_folder_path = dir.display().to_string();
        }
        let count = loaded.len();
        let total_ops: usize = loaded.iter().map(|p| p.program.operations.len()).sum();
        self.panels = loaded;
        self.selected_idx = 0;
        self.selection = None;
        self.viewport.reset_camera();

        let mut csv_note = String::new();
        if !self.loaded_csv_groups.is_empty() {
            let mut total_matched = 0usize;
            for grp in &self.loaded_csv_groups {
                let mut programs: Vec<PanelProgram> =
                    self.panels.iter().map(|p| p.program.clone()).collect();
                if let Ok(matched) = apply_csv_edges_from_file(&grp.path, &mut programs) {
                    for (dst, prog) in self.panels.iter_mut().zip(programs.into_iter()) {
                        if prog.edges.active_count() > 0 {
                            dst.program.edges = prog.edges;
                            dst.edge_manual = [false; 4];
                        }
                    }
                    total_matched += matched;
                }
            }
            self.csv_matched_panels = total_matched.min(count);
            csv_note = format!(
                " · CSV ({} pl.) dopasowano {}/{count}",
                self.loaded_csv_groups.len(),
                self.csv_matched_panels
            );
        } else if let Some(csv_path) = self.nesting.loaded_csv_path.clone() {
            let mut programs: Vec<PanelProgram> =
                self.panels.iter().map(|p| p.program.clone()).collect();
            if let Ok(matched) = apply_csv_edges_from_file(&csv_path, &mut programs) {
                if matched > 0 {
                    for (dst, prog) in self.panels.iter_mut().zip(programs.into_iter()) {
                        if prog.edges.active_count() > 0 {
                            dst.program.edges = prog.edges.clone();
                            dst.dxf_program.edges = prog.edges;
                            dst.edge_manual = [false; 4];
                        }
                    }
                    self.csv_matched_panels = matched;
                    csv_note = format!(" · CSV dopasowano {matched}/{count}");
                }
            }
        }

        let (tek_part_applied, tek_part_conflicts) = self.apply_tek_parts_for_range(0);
        self.sync_parts_hash_clean();
        let mut tek_part_note = String::new();
        if tek_part_applied > 0 {
            tek_part_note.push_str(&format!(
                " · {TEK_PARTS_FILENAME}: odtworzono {tek_part_applied}/{count}"
            ));
        }
        if tek_part_conflicts > 0 {
            tek_part_note.push_str(&format!(
                " · zmienione STEP: {tek_part_conflicts} (do decyzji)"
            ));
        }

        if errors > 0 {
            self.set_status(format!(
                "Wczytano {count} plików STEP ({total_ops} operacji) · błędów: {errors}{csv_note}{tek_part_note}"
            ));
        } else {
            self.set_status(format!(
                "Wczytano {count} plików STEP · wykryto {total_ops} operacji{csv_note}{tek_part_note}"
            ));
        }
    }

    fn attach_csv_file(&mut self, file: PathBuf) -> Result<String, String> {
        let fname = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("plik.csv")
            .to_string();

        let doc = CsvTableDocument::load_from_file(&file)?;
        if let Some(existing) = self.loaded_csv_groups.iter_mut().find(|g| g.path == file) {
            existing.doc = doc;
        } else {
            self.loaded_csv_groups.push(LoadedCsvGroup {
                path: file.clone(),
                filename: fname.clone(),
                doc,
            });
        }

        let mut matched_edges: Option<usize> = None;
        if !self.panels.is_empty() {
            let mut programs: Vec<PanelProgram> =
                self.panels.iter().map(|p| p.program.clone()).collect();
            let matched = apply_csv_edges_from_file(&file, &mut programs)?;
            for (dst, prog) in self.panels.iter_mut().zip(programs.into_iter()) {
                if prog.edges.active_count() > 0 {
                    for face in 1..=4u8 {
                        if !dst.edge_manual[(face - 1) as usize] {
                            let v = prog.edges.get(face);
                            dst.program.edges.set(face, v);
                            dst.dxf_program.edges.set(face, v);
                        }
                    }
                }
            }
            // Zlicz łącznie dopasowane formatki ze wszystkich załadowanych CSV
            let total_matched = self
                .panels
                .iter()
                .filter(|p| {
                    self.loaded_csv_groups.iter().any(|g| {
                        match_panel_to_csv_doc(&g.doc, &p.file_stem, &p.dxf_program, &p.program.edges)
                            .is_some()
                    })
                })
                .count();
            self.csv_matched_panels = total_matched;
            matched_edges = Some(matched);
        } else {
            self.csv_matched_panels = 0;
        }

        self.nesting.loaded_csv_path = Some(file.clone());
        let _ = self.csv_viewer.load_file_silent(&file);
        self.sync_panel_materials_from_csv();

        let msg = if let Some(m) = matched_edges {
            format!(
                "Wczytano CSV {fname} (dopasowano {m} z {} formatek · łącznie {} CSV)",
                self.panels.len(),
                self.loaded_csv_groups.len()
            )
        } else {
            format!(
                "Dodano CSV: {fname} (łącznie {} CSV)",
                self.loaded_csv_groups.len()
            )
        };
        Ok(msg)
    }

    fn open_csv_edges_dialog(&mut self) {
        let mut dlg = rfd::FileDialog::new()
            .set_title("Wybierz pliki .CSV zamówienia (można zaznaczyć wiele)")
            .add_filter("CSV (*.csv)", &["csv", "CSV"]);
        if let Some(ref prev) = self.nesting.loaded_csv_path {
            if let Some(parent) = prev.parent() {
                if parent.is_dir() {
                    dlg = dlg.set_directory(parent);
                }
            }
        } else if let Some(dir) = existing_dir(&self.cfg.default_csv_dir) {
            dlg = dlg.set_directory(dir);
        }
        let Some(files) = dlg.pick_files() else {
            return;
        };

        let mut last_msg: Option<String> = None;
        for file in files {
            match self.attach_csv_file(file) {
                Ok(msg) => last_msg = Some(msg),
                Err(err) => last_msg = Some(format!("Błąd CSV: {err}")),
            }
        }
        if let Some(msg) = last_msg {
            self.set_status(msg);
        }
    }

    fn resolve_panel_edge_inputs_meta(&self) -> Vec<(String, f64, usize)> {
        let doc = self.csv_viewer.document();
        self.panels
            .iter()
            .map(|loaded| {
                let csv_m = doc
                    .and_then(|d| {
                        match_panel_to_csv_doc(
                            d,
                            &loaded.file_stem,
                            &loaded.dxf_program,
                            &loaded.program.edges,
                        )
                    })
                    .or_else(|| {
                        self.loaded_csv_groups.iter().find_map(|g| {
                            match_panel_to_csv_doc(
                                &g.doc,
                                &loaded.file_stem,
                                &loaded.dxf_program,
                                &loaded.program.edges,
                            )
                        })
                    });
                let qty = loaded
                    .csv_enrichment
                    .qty
                    .or_else(|| csv_m.as_ref().and_then(|m| m.csv_qty))
                    .unwrap_or(1)
                    .max(1);
                let mat = csv_m
                    .as_ref()
                    .map(|m| m.csv_material.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        loaded
                            .dxf_program
                            .material
                            .as_deref()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or_else(|| "Bez materiału".to_string());
                let thk = csv_m
                    .as_ref()
                    .and_then(|m| m.csv_thickness)
                    .filter(|&t| t > 0.1)
                    .unwrap_or(loaded.dxf_program.thickness);
                (mat, thk, qty)
            })
            .collect()
    }

    fn build_current_edge_banding_report(&self) -> tekton_core::edge_code::EdgeBandingReport {
        if !self.panels.is_empty() {
            let meta = self.resolve_panel_edge_inputs_meta();
            let inputs: Vec<tekton_core::edge_code::EdgeBandingPanelInput<'_>> = self
                .panels
                .iter()
                .zip(meta.iter())
                .map(|(p, (mat, thk, qty))| tekton_core::edge_code::EdgeBandingPanelInput {
                    name: &p.file_stem,
                    material: mat.as_str(),
                    thickness_mm: *thk,
                    qty: *qty,
                    length: p.dxf_program.length,
                    width: p.dxf_program.width,
                    outline: &p.dxf_program.outline,
                    edges: &p.program.edges,
                })
                .collect();
            tekton_core::edge_code::build_edge_banding_report(
                &inputs,
                &self.edge_waste_pct_by_pair,
                0.0,
            )
        } else if let Some(doc) = self.csv_viewer.document() {
            tekton_core::edge_code::build_edge_banding_report_from_csv(
                doc,
                &self.edge_waste_pct_by_pair,
                0.0,
            )
        } else {
            tekton_core::edge_code::EdgeBandingReport::default()
        }
    }

    fn save_edge_banding_report_dialog(&mut self) {
        let report = self.build_current_edge_banding_report();
        let mut dlg = rfd::FileDialog::new()
            .set_title("Zapisz zestawienie obrzeży (.md / .txt)")
            .add_filter("Markdown (*.md)", &["md"])
            .add_filter("Tekst (*.txt)", &["txt"])
            .set_file_name("zestawienie_obrzezy.md");
        if !self.cfg.default_csv_dir.trim().is_empty()
            && Path::new(self.cfg.default_csv_dir.trim()).is_dir()
        {
            dlg = dlg.set_directory(self.cfg.default_csv_dir.trim());
        } else if let Some(p) = self.csv_viewer.file_path().and_then(|p| p.parent()) {
            if p.is_dir() {
                dlg = dlg.set_directory(p);
            }
        }
        let Some(out_path) = dlg.save_file() else {
            return;
        };
        let is_txt = out_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
        let body = if is_txt {
            tekton_core::edge_code::format_edge_banding_report_text(&report)
        } else {
            tekton_core::edge_code::format_edge_banding_report_markdown(&report)
        };
        match fs::write(&out_path, body) {
            Ok(()) => {
                let fname = out_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("zestawienie_obrzezy");
                self.set_status(format!(
                    "Zapisano zestawienie obrzeży: {fname} ({:.2} mb)",
                    report.total_gross_mb
                ));
            }
            Err(e) => {
                self.set_status(format!("Błąd zapisu zestawienia obrzeży: {e}"));
            }
        }
    }

    fn match_panel_in_loaded_csvs(
        &self,
        loaded: &LoadedStepPanel,
    ) -> Option<(Option<usize>, tekton_core::csv_edges::CsvPartMatchInfo)> {
        for (gi, g) in self.loaded_csv_groups.iter().enumerate() {
            if let Some(m) = match_panel_to_csv_doc(
                &g.doc,
                &loaded.file_stem,
                &loaded.dxf_program,
                &loaded.program.edges,
            ) {
                return Some((Some(gi), m));
            }
        }
        self.csv_viewer.document().and_then(|doc| {
            match_panel_to_csv_doc(
                doc,
                &loaded.file_stem,
                &loaded.dxf_program,
                &loaded.program.edges,
            )
            .map(|m| (None, m))
        })
    }

    fn build_order_row_seeds(&self) -> Vec<OrderRowSeed> {
        let drawer_dk = self.cfg.sticker_drawer_order_dk;
        self.panels
            .iter()
            .map(|loaded| {
                let matched = self.match_panel_in_loaded_csvs(loaded);
                let csv_m = matched.as_ref().map(|(_, m)| m);
                let matched_doc_row: Option<(&tekton_core::csv_edges::CsvTableDocument, usize)> =
                    matched.as_ref().and_then(|(gi_opt, m)| {
                        let doc = match gi_opt {
                            Some(gi) => self.loaded_csv_groups.get(*gi).map(|g| &g.doc),
                            None => self.csv_viewer.document(),
                        }?;
                        Some((doc, m.row_idx))
                    });
                let csv_cell = |names: &[&str]| -> Option<String> {
                    let (doc, ri) = matched_doc_row?;
                    let row = doc.rows.get(ri)?;
                    let ci = doc.headers.iter().position(|h| {
                        let low = h.trim().to_ascii_lowercase().replace([' ', '-'], "_");
                        names.iter().any(|&n| low == n)
                    })?;
                    let v = row.get(ci)?.trim();
                    (!v.is_empty()).then(|| v.to_string())
                };
                let code = loaded
                    .csv_enrichment
                    .code
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(tekton_core::step_csv_pairing::extract_part_code)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| tekton_core::step_csv_pairing::extract_part_code(&loaded.file_stem));
                let qty = self
                    .nesting
                    .step_overrides
                    .get(&loaded.file_stem)
                    .map(|o| o.quantity)
                    .or(loaded.csv_enrichment.qty)
                    .or_else(|| csv_m.and_then(|m| m.csv_qty))
                    .unwrap_or(1)
                    .max(1);
                let material = loaded
                    .program
                    .material
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        csv_m
                            .map(|m| m.csv_material.trim().to_string())
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or_default();
                let client = csv_cell(&["klient", "client", "projekt", "odbiorca"]).unwrap_or_default();
                let order_no = csv_cell(&["nr_zlecenia", "zlecenie", "zamowienie", "order"]).unwrap_or_default();
                let description = loaded
                    .csv_enrichment
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| csv_cell(&["opis", "nazwa_elementu", "element", "nazwa"]))
                    .unwrap_or_else(|| loaded.program.name.clone());
                let cabinet = loaded
                    .csv_enrichment
                    .cabinet_no
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                let room = loaded
                    .csv_enrichment
                    .room
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                let edge_code = panel_edge_code_display(loaded, drawer_dk);
                OrderRowSeed {
                    file_stem: loaded.file_stem.clone(),
                    code,
                    length: loaded.program.length,
                    width: loaded.program.width,
                    thickness: loaded.program.thickness,
                    qty,
                    edge_code,
                    material,
                    grain: loaded.program.grain,
                    route: loaded.effective_route(),
                    client,
                    order_no,
                    description,
                    cabinet,
                    room,
                }
            })
            .collect()
    }

    fn open_csv_table_for_selected(&mut self) {
        if !self.panels.is_empty() {
            let seeds = self.build_order_row_seeds();
            let focus_stem = self
                .panels
                .get(self.selected_idx)
                .map(|p| p.file_stem.clone());
            self.csv_viewer
                .hydrate_from_app_panels(&seeds, focus_stem.as_deref());
            return;
        }
        if self.csv_viewer.document().is_none() && self.loaded_csv_groups.is_empty() {
            if let Some(path) = self.nesting.loaded_csv_path.clone() {
                if let Err(err) = self.csv_viewer.load_file_silent(&path) {
                    self.set_status(format!("Błąd otwarcia CSV: {err}"));
                    return;
                }
            } else {
                self.open_csv_edges_dialog();
                if self.csv_viewer.document().is_none() && self.loaded_csv_groups.is_empty() {
                    return;
                }
            }
        }
        self.csv_viewer.open_and_focus_row(None);
    }

    fn sync_step_to_loaded_csv(&mut self) -> Option<usize> {
        let panels_data: Vec<(String, PanelProgram, tekton_core::model::EdgeBanding, MachiningRoute)> = self
            .panels
            .iter()
            .map(|p| {
                (
                    p.file_stem.clone(),
                    p.dxf_program.clone(),
                    p.program.edges.clone(),
                    p.effective_route(),
                )
            })
            .collect();
        let include_route = self.csv_export_include_route_col;
        let doc = self.csv_viewer.document_mut()?;
        let refs: Vec<(String, &PanelProgram, &tekton_core::model::EdgeBanding, MachiningRoute)> =
            panels_data
                .iter()
                .map(|(s, p, e, r)| (s.clone(), p, e, *r))
                .collect();
        let updated = sync_panels_to_csv_doc(doc, &refs, include_route);
        if updated > 0 {
            self.csv_viewer.mark_dirty();
        }
        Some(updated)
    }

    fn save_or_create_production_csv(&mut self) {
        if let Some(path) = self
            .csv_viewer
            .file_path()
            .map(Path::to_path_buf)
            .or_else(|| self.nesting.loaded_csv_path.clone())
        {
            if self.csv_viewer.document().is_none() {
                let _ = self.csv_viewer.load_file_silent(&path);
            }
            let updated = self.sync_step_to_loaded_csv().unwrap_or(0);
            if let Some(doc) = self.csv_viewer.document() {
                match doc.save_to_file(&path) {
                    Ok(()) => {
                        self.set_export_status(
                            format!(
                                "Zapisano CSV produkcyjny ({updated} zaktualizowanych wierszy): {}",
                                path.display()
                            ),
                            false,
                        );
                    }
                    Err(err) => self.set_status(format!("Błąd zapisu CSV: {err}")),
                }
            }
        } else {
            self.create_production_csv_from_parts_dialog();
        }
    }

    fn create_production_csv_from_parts_dialog(&mut self) {
        let mut items: Vec<tekton_core::csv_edges::ProductionCsvPartInput> = Vec::new();
        for loaded in &self.panels {
            if loaded.manual_skip {
                continue;
            }
            let ov = self.nesting.step_overrides.get(&loaded.file_stem);
            let qty = ov.map(|o| o.quantity).unwrap_or(1);
            if qty == 0 {
                continue;
            }
            let thk = ov
                .and_then(|o| o.thickness_override)
                .unwrap_or(loaded.dxf_program.thickness);
            let mat = loaded
                .dxf_program
                .material
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("BIALA 18")
                .to_string();
            items.push(tekton_core::csv_edges::ProductionCsvPartInput {
                file_name: loaded.file_stem.clone(),
                length: loaded.dxf_program.length,
                width: loaded.dxf_program.width,
                thickness: thk,
                quantity: qty,
                material: mat,
                has_drills: !loaded.dxf_program.operations.is_empty(),
                route: Some(loaded.effective_route()),
                edges: loaded.program.edges.clone(),
                banded_outline: loaded.dxf_program.outline.clone(),
            });
        }
        for entry in &self.nesting.dxf_entries {
            if !entry.enabled || entry.part.quantity == 0 {
                continue;
            }
            let p = &entry.part;
            let mat = if p.material_group.trim().is_empty()
                || p.material_group.eq_ignore_ascii_case("DXF · Rozkrój")
            {
                self.nesting.export_manual_material.clone()
            } else {
                p.material_group.clone()
            };
            items.push(tekton_core::csv_edges::ProductionCsvPartInput {
                file_name: p.name.clone(),
                length: p.length,
                width: p.width,
                thickness: p.thickness,
                quantity: p.quantity,
                material: mat,
                has_drills: p.has_asymmetric_ops,
                route: p.route,
                edges: p.edges.clone(),
                banded_outline: p.banded_outline.clone(),
            });
        }

        if items.is_empty() {
            self.set_status("Brak wczytanych formatek STEP/DXF do utworzenia CSV produkcyjnego");
            return;
        }

        let pfx = self.cfg.nest_export_prefix.trim();
        let default_name = if pfx.is_empty() {
            "zlecenie_produkcyjne.csv".to_string()
        } else {
            format!("{pfx}_produkcyjne.csv")
        };
        let mut dlg = rfd::FileDialog::new()
            .set_title("Utwórz produkcyjny plik CSV z wczytanych formatek")
            .add_filter("Plik CSV (*.csv)", &["csv"])
            .set_file_name(&default_name);
        if !self.cfg.default_csv_dir.trim().is_empty()
            && Path::new(self.cfg.default_csv_dir.trim()).exists()
        {
            dlg = dlg.set_directory(self.cfg.default_csv_dir.trim());
        }
        let Some(out_path) = dlg.save_file() else {
            return;
        };

        let doc = tekton_core::csv_edges::build_production_csv_from_parts(
            &items,
            &self.nesting.export_manual_client,
            &self.nesting.export_manual_order_no,
        );
        if let Err(err) = doc.save_to_file(&out_path) {
            self.set_status(format!("Błąd zapisu CSV produkcyjnego: {err}"));
            return;
        }
        match self.attach_csv_file(out_path) {
            Ok(msg) => {
                self.set_export_status(
                    format!("Utworzono CSV produkcyjny ({} poz.) · {msg}", items.len()),
                    false,
                );
                self.open_csv_viewer();
            }
            Err(err) => self.set_status(format!("Zapisano CSV, ale błąd podpięcia: {err}")),
        }
    }

    fn open_csv_viewer(&mut self) {
        if self.csv_viewer.document().is_some() {
            self.csv_viewer.open = true;
            return;
        }
        if let Some(grp) = self.loaded_csv_groups.first().cloned() {
            self.csv_viewer
                .replace_document(grp.doc, Some(grp.path));
            self.csv_viewer.open = true;
            return;
        }
        if let Some(path) = self.nesting.loaded_csv_path.clone() {
            if let Err(err) = self.csv_viewer.open_file(&path) {
                self.set_status(format!("Błąd podglądu CSV: {err}"));
            }
            return;
        }
        if self.nesting.in_memory_csv.is_some() {
            self.nesting.mode_active = true;
            self.nesting.open_rect_table_dialog();
            return;
        }
        self.set_status("Najpierw wczytaj plik CSV zamówienia (Ctrl+L)");
    }

    fn clear_csv_from_project(&mut self) {
        if self.nesting.loaded_csv_path.is_none()
            && self.nesting.in_memory_csv.is_none()
            && self.loaded_csv_groups.is_empty()
        {
            return;
        }
        self.push_undo("Usunięcie CSV z projektu");
        self.nesting.loaded_csv_path = None;
        self.nesting.in_memory_csv = None;
        self.loaded_csv_groups.clear();
        self.collapsed_csv_groups.clear();
        self.csv_matched_panels = 0;
        for panel in &mut self.panels {
            for face in 1u8..=4u8 {
                if !panel.edge_manual[(face - 1) as usize] {
                    panel.program.edges.set(face, 0.0);
                }
            }
        }
        self.set_status("Usunięto CSV z projektu i wyzerowano obrzeża przypisane z CSV");
    }

    /// Zwraca parę katalogów `(<baza>\SCX, <baza>\DXF)` (zawsze 3-literowe nazwy folderów bez dopisków).
    fn export_dirs_for_panel(&self, panel: &LoadedStepPanel) -> (PathBuf, PathBuf) {
        if !self.cfg.default_save_dir.trim().is_empty() {
            return resolve_export_dirs(Path::new(self.cfg.default_save_dir.trim()));
        }
        if let Some(src) = &panel.source_path {
            if let Some(parent) = src.parent() {
                return resolve_export_dirs(parent);
            }
        }
        let cur = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        resolve_export_dirs(&cur)
    }

    fn export_current_scx(&mut self) {
        let Some(panel) = self.panels.get(self.selected_idx) else {
            self.set_status("Brak wybranej formatki do zapisu");
            return;
        };
        if panel.manual_skip {
            self.set_status("Pominięto — formatka oznaczona jako pomijana");
            return;
        }
        let (scx_dir, _) = self.export_dirs_for_panel(panel);
        let opts = self.cfg.to_convert_options();
        match save_program_scx_passes(&panel.program, &panel.file_stem, &scx_dir, &opts) {
            Ok(paths) if !paths.is_empty() => {
                if paths.len() == 1 {
                    self.set_export_status(format!("Zapisano SCX: {}", paths[0].display()), true);
                } else {
                    let names: Vec<String> = paths
                        .iter()
                        .filter_map(|p| p.file_name().and_then(|s| s.to_str()).map(String::from))
                        .collect();
                    self.set_export_status(
                        format!(
                            "Zapisano {} pliki SCX ({}) → {}",
                            paths.len(),
                            names.join(", "),
                            scx_dir.display()
                        ),
                        true,
                    );
                }
            }
            Ok(_) => self.set_status("Pominięto SCX — formatka pusta (0 operacji)"),
            Err(err) => self.set_status(format!("Błąd zapisu SCX: {err}")),
        }
    }

    fn export_current_dxf(&mut self) {
        let Some(panel) = self.panels.get(self.selected_idx) else {
            self.set_status("Brak wybranej formatki do zapisu");
            return;
        };
        if panel.manual_skip {
            self.set_status("Pominięto — formatka oznaczona jako pomijana");
            return;
        }
        let (_, dxf_dir) = self.export_dirs_for_panel(panel);
        let dxf_opts = self.cfg.to_dxf_options();
        match save_program_dxf(&panel.dxf_program, &panel.file_stem, &dxf_dir, &dxf_opts) {
            Ok(path) => {
                self.set_export_status(format!("Zapisano DXF: {}", path.display()), true);
            }
            Err(err) => self.set_status(format!("Błąd zapisu DXF: {err}")),
        }
    }

    /// Główny eksport automatyczny: zapisuje jednocześnie programy `.scx` (w tym `_STR2.scx` dla dwustronnych) do `SCX\`
    /// oraz pojedynczy wspólny `.dxf` na formatkę do `DXF\`.
    fn export_all_both(&mut self) {
        if self.panels.is_empty() {
            self.set_status("Najpierw wczytaj pliki STEP");
            return;
        }
        let opts = self.cfg.to_convert_options();
        let dxf_opts = self.cfg.to_dxf_options();
        let mut scx_saved = 0usize;
        let mut str2_cnt = 0usize;
        let mut scx_skipped = 0usize;
        let mut dxf_saved = 0usize;
        let mut last_scx_dir = PathBuf::new();
        let mut last_dxf_dir = PathBuf::new();

        for panel in &self.panels {
            let (scx_dir, dxf_dir) = self.export_dirs_for_panel(panel);
            last_scx_dir = scx_dir.clone();
            last_dxf_dir = dxf_dir.clone();
            if !panel.should_export_scx(self.drill_include_nesting_emergency)
                || panel.program.operations.is_empty()
            {
                scx_skipped += 1;
                if !panel.manual_skip {
                    if let Err(err) =
                        save_program_dxf(&panel.dxf_program, &panel.file_stem, &dxf_dir, &dxf_opts)
                    {
                        self.set_status(format!("Błąd zapisu DXF ({}): {err}", panel.file_stem));
                        return;
                    }
                    dxf_saved += 1;
                }
                continue;
            }
            match save_program_scx_passes(&panel.program, &panel.file_stem, &scx_dir, &opts) {
                Ok(paths) if !paths.is_empty() => {
                    scx_saved += paths.len();
                    if paths.len() > 1 {
                        str2_cnt += paths.len() - 1;
                    }
                }
                Ok(_) => scx_skipped += 1,
                Err(err) => {
                    self.set_status(format!("Błąd zapisu SCX ({}): {err}", panel.file_stem));
                    return;
                }
            }
            match save_program_dxf(&panel.dxf_program, &panel.file_stem, &dxf_dir, &dxf_opts) {
                Ok(_) => dxf_saved += 1,
                Err(err) => {
                    self.set_status(format!("Błąd zapisu DXF ({}): {err}", panel.file_stem));
                    return;
                }
            }
        }
        let str2_note = if str2_cnt > 0 {
            format!(" (w tym {str2_cnt}×_STR2)")
        } else {
            String::new()
        };
        self.set_export_status(
            format!(
                "Pełny eksport: {scx_saved} SCX{str2_note} → {} (pominięte: {scx_skipped}) · {dxf_saved} DXF → {}",
                last_scx_dir.display(),
                last_dxf_dir.display()
            ),
            false,
        );
    }

    fn export_all_scx(&mut self) {
        if self.panels.is_empty() {
            self.set_status("Najpierw wczytaj pliki STEP");
            return;
        }
        let opts = self.cfg.to_convert_options();
        let mut saved = 0usize;
        let mut str2_cnt = 0usize;
        let mut skipped = 0usize;
        let mut last_dir = PathBuf::new();

        for panel in &self.panels {
            let (scx_dir, _) = self.export_dirs_for_panel(panel);
            last_dir = scx_dir.clone();
            if !panel.should_export_scx(self.drill_include_nesting_emergency)
                || panel.program.operations.is_empty()
            {
                skipped += 1;
                continue;
            }
            match save_program_scx_passes(&panel.program, &panel.file_stem, &scx_dir, &opts) {
                Ok(paths) if !paths.is_empty() => {
                    saved += paths.len();
                    if paths.len() > 1 {
                        str2_cnt += paths.len() - 1;
                    }
                }
                Ok(_) => skipped += 1,
                Err(err) => {
                    self.set_status(format!("Błąd zapisu SCX ({}): {err}", panel.file_stem));
                    return;
                }
            }
        }
        let str2_note = if str2_cnt > 0 {
            format!(" (w tym {str2_cnt}×_STR2)")
        } else {
            String::new()
        };
        self.set_export_status(
            format!(
                "Zapisano {saved} plików SCX{str2_note} → {} (pominięte: {skipped})",
                last_dir.display()
            ),
            false,
        );
    }

    fn export_all_dxf(&mut self) {
        if self.panels.is_empty() {
            self.set_status("Najpierw wczytaj pliki STEP");
            return;
        }
        let dxf_opts = self.cfg.to_dxf_options();
        let mut saved = 0usize;
        let mut skipped = 0usize;
        let mut last_dir = PathBuf::new();

        for panel in &self.panels {
            let (_, dxf_dir) = self.export_dirs_for_panel(panel);
            last_dir = dxf_dir.clone();
            if !panel.should_export_scx(self.drill_include_nesting_emergency)
                || panel.program.operations.is_empty()
            {
                skipped += 1;
                continue;
            }
            match save_program_dxf(&panel.dxf_program, &panel.file_stem, &dxf_dir, &dxf_opts) {
                Ok(_) => saved += 1,
                Err(err) => {
                    self.set_status(format!("Błąd zapisu DXF ({}): {err}", panel.file_stem));
                    return;
                }
            }
        }
        self.set_export_status(
            format!(
                "Zapisano {saved} plików DXF -> {} (pominięte ręcznie: {skipped})",
                last_dir.display()
            ),
            false,
        );
    }

    fn open_export_modal(&mut self, kind: ExportModalKind) {
        if self.panels.is_empty() {
            self.set_status("Najpierw wczytaj pliki STEP");
            return;
        }
        self.active_modal = Some(ActiveModal::Export(kind));
    }

    /// Dopisuje kolejne pliki STEP (z przeciągnięcia na centralny obszar) do już wczytanych formatek,
    /// pomijając duplikaty tej samej ścieżki. Gdy lista jest pusta, działa jak `load_step_paths`.
    fn append_step_paths(&mut self, paths: &[PathBuf], folder: Option<PathBuf>) {
        if self.panels.is_empty() {
            self.load_step_paths(paths, folder);
            return;
        }
        let opts = self.cfg.to_convert_options();
        let existing: std::collections::HashSet<PathBuf> = self
            .panels
            .iter()
            .filter_map(|p| p.source_path.clone())
            .collect();

        let mut added = 0usize;
        let mut skipped_dup = 0usize;
        let mut errors = 0usize;
        let mut last_err = String::new();
        let first_new_idx = self.panels.len();

        for p in paths {
            if existing.contains(p) {
                skipped_dup += 1;
                continue;
            }
            match load_step_panel(p, &opts) {
                Ok(panel) => {
                    self.panels.push(panel);
                    added += 1;
                }
                Err(e) => {
                    errors += 1;
                    last_err = e;
                }
            }
        }

        if added == 0 {
            if errors > 0 {
                self.set_status(format!("Błąd odczytu STEP: {last_err}"));
            } else if skipped_dup > 0 {
                self.set_status(format!("Pliki STEP są już wczytane ({skipped_dup})"));
            }
            return;
        }

        if self.active_folder_path.is_empty() {
            if let Some(dir) = folder {
                self.active_folder_path = dir.display().to_string();
            }
        }
        self.selected_idx = first_new_idx.min(self.panels.len().saturating_sub(1));
        self.selection = None;
        let (tek_part_applied, tek_part_conflicts) = self.apply_tek_parts_for_range(first_new_idx);
        self.sync_parts_hash_clean();
        let total = self.panels.len();
        let mut msg = format!("Dodano {added} formatek STEP (łącznie: {total})");
        if skipped_dup > 0 {
            msg.push_str(&format!(" · pominięto {skipped_dup} duplikatów"));
        }
        if tek_part_applied > 0 {
            msg.push_str(&format!(
                " · {TEK_PARTS_FILENAME}: odtworzono {tek_part_applied}"
            ));
        }
        if tek_part_conflicts > 0 {
            msg.push_str(&format!(" · zmienione STEP: {tek_part_conflicts}"));
        }
        if errors > 0 {
            msg.push_str(&format!(" · błędów: {errors}"));
        }
        self.set_status(msg);
    }

    fn collect_dropped_dir_recursive(
        dir: &Path,
        step_paths: &mut Vec<PathBuf>,
        dxf_paths: &mut Vec<PathBuf>,
        csv_paths: &mut Vec<PathBuf>,
    ) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut subdirs: Vec<PathBuf> = Vec::new();
        let mut folder_steps = Vec::new();
        let mut folder_dxfs = Vec::new();
        let mut folder_csvs = Vec::new();

        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                subdirs.push(p);
            } else if is_step_file(&p) {
                folder_steps.push(p);
            } else if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("dxf"))
            {
                folder_dxfs.push(p);
            } else if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
            {
                folder_csvs.push(p);
            }
        }
        folder_steps.sort();
        folder_dxfs.sort();
        folder_csvs.sort();
        subdirs.sort();

        step_paths.extend(folder_steps);
        dxf_paths.extend(folder_dxfs);
        csv_paths.extend(folder_csvs);

        for sub in subdirs {
            Self::collect_dropped_dir_recursive(&sub, step_paths, dxf_paths, csv_paths);
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let (hovered_files, dropped) = ctx.input(|i| {
            (
                i.raw.hovered_files.clone(),
                i.raw.dropped_files.clone(),
            )
        });

        let center_rect = self.last_center_panel_rect;

        // Wizualna nakładka na centralnym obszarze roboczym po wykryciu przeciąganego pliku nad oknem
        // (upuszczanie jest przyjmowane w całym oknie, ponieważ Windows OLE Drag&Drop nie wysyła WM_MOUSEMOVE)
        if !hovered_files.is_empty() && center_rect.is_positive() {
            let area_rect = center_rect;
            egui::Area::new(egui::Id::new("center_panel_drop_overlay"))
                .order(egui::Order::Foreground)
                .interactable(false)
                .fixed_pos(area_rect.min)
                .show(ctx, |ui| {
                    let (r, _) = ui.allocate_exact_size(area_rect.size(), egui::Sense::hover());
                    let p = ui.painter_at(r);
                    p.rect_filled(r, 0.0_f32, ui_kit::with_alpha(BG_PRI, 0.72));
                    p.rect_stroke(
                        r.shrink(4.0),
                        0.0_f32,
                        Stroke::new(2.0_f32, ACC_2),
                        egui::StrokeKind::Inside,
                    );
                    let msg = if self.panels.is_empty() {
                        "Upuść pliki lub foldery (.STEP / .DXF / .CSV / .TEK) tutaj"
                    } else {
                        "Upuść kolejne pliki lub foldery, aby dodać do bieżącego projektu"
                    };
                    p.text(
                        r.center(),
                        egui::Align2::CENTER_CENTER,
                        msg,
                        egui::FontId::proportional(FS_LG),
                        Color32::WHITE,
                    );
                });
        }

        if dropped.is_empty() {
            return;
        }

        let mut step_paths: Vec<PathBuf> = Vec::new();
        let mut dxf_paths: Vec<PathBuf> = Vec::new();
        let mut csv_paths: Vec<PathBuf> = Vec::new();
        let mut tek_path: Option<PathBuf> = None;
        let mut first_dir: Option<PathBuf> = None;

        for df in dropped {
            let Some(path) = df.path else {
                continue;
            };
            if is_tek_file(&path) {
                tek_path = Some(path);
                break;
            }
            if path.is_dir() {
                if first_dir.is_none() {
                    first_dir = Some(path.clone());
                }
                Self::collect_dropped_dir_recursive(
                    &path,
                    &mut step_paths,
                    &mut dxf_paths,
                    &mut csv_paths,
                );
            } else if is_step_file(&path) {
                step_paths.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("dxf"))
            {
                dxf_paths.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
            {
                csv_paths.push(path);
            }
        }

        if let Some(tp) = tek_path {
            self.open_project_from_path(tp, Some(ctx));
            return;
        }

        if !step_paths.is_empty() {
            let parent = first_dir
                .clone()
                .or_else(|| step_paths.first().and_then(|p| p.parent().map(Path::to_path_buf)));
            self.append_step_paths(&step_paths, parent);
            ui_kit::push_toast(ctx, ToastKind::Success, self.status_msg.clone());
        }

        if !dxf_paths.is_empty() && (self.nesting.mode_active || step_paths.is_empty()) {
            self.nesting.mode_active = true;
            let msg = self.nesting.import_dropped_dxf_paths(&dxf_paths);
            self.set_status(msg.clone());
            ui_kit::push_toast(ctx, ToastKind::Success, msg);
        }

        for csv_file in csv_paths {
            match self.attach_csv_file(csv_file) {
                Ok(msg) => {
                    self.set_status(msg.clone());
                    ui_kit::push_toast(ctx, ToastKind::Success, msg);
                }
                Err(err) => {
                    let msg = format!("Błąd CSV: {err}");
                    self.set_status(msg.clone());
                    ui_kit::push_toast(ctx, ToastKind::Error, msg);
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.settings_dlg.open || self.mill_dlg.is_open() || self.csv_viewer.open {
            return;
        }

        // Skróty globalne działające także przy aktywnym polu tekstowym (Ctrl+K, Ctrl+Tab)
        let mut handled_global = false;
        ctx.input(|i| {
            if i.modifiers.ctrl && i.key_pressed(Key::K) {
                self.left_panel_open = true;
                self.focus_search_next = true;
                handled_global = true;
            } else if i.modifiers.ctrl && i.key_pressed(Key::Tab) {
                let next_stage = match self.stage {
                    AppStage::PartsCsv => AppStage::DrillScx,
                    AppStage::DrillScx => AppStage::NestingCix,
                    AppStage::NestingCix => AppStage::PartsCsv,
                };
                self.set_stage(next_stage);
                handled_global = true;
            } else if i.modifiers.ctrl && i.key_pressed(Key::Num1) {
                self.mode_switcher.cancel();
                self.set_stage(AppStage::PartsCsv);
                handled_global = true;
            } else if i.modifiers.ctrl && i.key_pressed(Key::Num2) {
                self.mode_switcher.cancel();
                self.set_stage(AppStage::DrillScx);
                handled_global = true;
            } else if i.modifiers.ctrl && i.key_pressed(Key::Num3) {
                self.mode_switcher.cancel();
                self.set_stage(AppStage::NestingCix);
                handled_global = true;
            }
        });
        if handled_global || ctx.wants_keyboard_input() {
            return;
        }
        // Zbieramy skróty wewnątrz `ctx.input(...)`, a akcje wykonujemy PO zwolnieniu blokady `egui::Context`
        // — inaczej `ui_kit::push_toast` / `ctx.data_mut` w środku `ctx.input` powoduje deadlock (Ctrl+S, Ctrl+Z, Ctrl+Y)!
        enum KbAct {
            None,
            Esc,
            Shortcuts,
            Undo,
            Redo,
            ToggleLeft,
            FocusSearch,
            OpenProject,
            OpenStepFolder,
            OpenCsv,
            SaveProject,
            SaveProjectAs,
            OpenSettings,
            RedetectAll,
            ToggleNestingStage,
            ViewCad,
            ViewDxf,
            ResetCam,
            ToggleGrid,
            SelNext,
            SelPrev,
        }
        let mut kb = KbAct::None;
        ctx.input(|i| {
            if i.key_pressed(Key::Escape) {
                kb = KbAct::Esc;
            } else if i.key_pressed(Key::F1) {
                kb = KbAct::Shortcuts;
            } else if i.modifiers.ctrl {
                if i.key_pressed(Key::Z) {
                    kb = if i.modifiers.shift { KbAct::Redo } else { KbAct::Undo };
                } else if i.key_pressed(Key::Y) {
                    kb = KbAct::Redo;
                } else if i.key_pressed(Key::B) {
                    kb = KbAct::ToggleLeft;
                } else if i.key_pressed(Key::F) {
                    kb = KbAct::FocusSearch;
                } else if i.key_pressed(Key::O) {
                    kb = if i.modifiers.shift { KbAct::OpenProject } else { KbAct::OpenStepFolder };
                } else if i.key_pressed(Key::L) {
                    kb = KbAct::OpenCsv;
                } else if i.key_pressed(Key::S) {
                    kb = if i.modifiers.shift { KbAct::SaveProjectAs } else { KbAct::SaveProject };
                } else if i.key_pressed(Key::Comma) {
                    kb = KbAct::OpenSettings;
                }
            } else if !i.modifiers.alt {
                if i.key_pressed(Key::F5) {
                    kb = KbAct::RedetectAll;
                } else if i.key_pressed(Key::F8) {
                    kb = KbAct::ToggleNestingStage;
                } else if i.key_pressed(Key::Num1) {
                    kb = KbAct::ViewCad;
                } else if i.key_pressed(Key::Num2) {
                    kb = KbAct::ViewDxf;
                } else if i.key_pressed(Key::F) {
                    kb = KbAct::ResetCam;
                } else if i.key_pressed(Key::G) && self.viewport.view_mode != ViewMode::Dxf2D {
                    kb = KbAct::ToggleGrid;
                } else if i.key_pressed(Key::ArrowDown) && !self.panels.is_empty() {
                    kb = KbAct::SelNext;
                } else if i.key_pressed(Key::ArrowUp) && self.selected_idx > 0 {
                    kb = KbAct::SelPrev;
                }
            }
        });
        match kb {
            KbAct::None => {}
            KbAct::Esc => {
                if self.mode_switcher.is_open() {
                    self.mode_switcher.cancel();
                } else {
                    self.active_modal = None;
                }
            }
            KbAct::Shortcuts => {
                self.active_modal = Some(ActiveModal::Shortcuts);
            }
            KbAct::Undo => {
                self.perform_undo(ctx);
            }
            KbAct::Redo => {
                self.perform_redo(ctx);
            }
            KbAct::ToggleLeft => {
                self.left_panel_open = !self.left_panel_open;
            }
            KbAct::FocusSearch => {
                self.left_panel_open = true;
                self.focus_search_next = true;
            }
            KbAct::OpenProject => {
                self.open_project_dialog(ctx);
            }
            KbAct::OpenStepFolder => {
                self.open_step_folder_dialog();
            }
            KbAct::OpenCsv => {
                self.open_csv_edges_dialog();
            }
            KbAct::SaveProject => {
                self.save_project_interactive(ctx);
            }
            KbAct::SaveProjectAs => {
                self.save_project_as_dialog(ctx);
            }
            KbAct::OpenSettings => {
                self.settings_dlg
                    .open_with(&self.cfg, SettingsCategory::Paths);
            }
            KbAct::RedetectAll => {
                self.redetect_all();
                self.set_status("Przeliczono geometrię B-Rep dla wszystkich formatek");
            }
            KbAct::ToggleNestingStage => {
                if self.stage == AppStage::NestingCix {
                    self.set_stage(AppStage::DrillScx);
                    self.set_status("Etap 2: Wiertarka SCX");
                } else {
                    self.set_stage(AppStage::NestingCix);
                    self.set_status("Etap 3: Nesting & CIX — ustaw płytę na dole i uruchom rozkrój");
                }
            }
            KbAct::ViewCad => {
                self.nesting.mode_active = false;
                self.viewport.view_mode = ViewMode::Cad;
                if self.bottom_tab == BottomTab::DxfLayers {
                    self.bottom_tab = BottomTab::Operations;
                }
            }
            KbAct::ViewDxf => {
                self.nesting.mode_active = false;
                self.viewport.view_mode = ViewMode::Dxf2D;
                if self.drill_left_tab == DrillLeftTab::Code {
                    self.drill_left_tab = DrillLeftTab::Inspector;
                }
                if self.bottom_tab == BottomTab::Operations {
                    self.bottom_tab = BottomTab::DxfLayers;
                }
            }
            KbAct::ResetCam => {
                if self.nesting.mode_active {
                    self.nesting.reset_camera();
                } else {
                    self.viewport.reset_camera();
                }
            }
            KbAct::ToggleGrid => {
                self.viewport.show_grid = !self.viewport.show_grid;
            }
            KbAct::SelNext => {
                self.selected_idx = (self.selected_idx + 1).min(self.panels.len() - 1);
                self.active_scx_pass = 0;
                self.selection = None;
                self.viewport.reset_camera();
            }
            KbAct::SelPrev => {
                self.selected_idx -= 1;
                self.active_scx_pass = 0;
                self.selection = None;
                self.viewport.reset_camera();
            }
        }
    }
}

impl eframe::App for NanxingStudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ui_kit::begin_frame(ctx);
        self.drain_nesting_undo();
        if ui_kit::take_toast_undo_clicked(ctx) {
            self.perform_undo(ctx);
        }
        self.handle_dropped_files(ctx);

        if let Some(nest_msg) = self.nesting.poll_worker() {
            self.set_status(nest_msg);
        }
        if self.nesting.is_running {
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        } else if self.nesting.is_in_finish_hold() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        if matches!(self.updater.status(), UpdateStatus::ReadyToRestart) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        let desired_title = if let Some(ref proj_path) = self.current_project_path {
            let fname = proj_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("projekt.tek");
            let dirty_mark = if self.project_dirty { " *" } else { "" };
            format!("Tekton v{} — {fname}{dirty_mark}", env!("CARGO_PKG_VERSION"))
        } else {
            format!("Tekton v{}", env!("CARGO_PKG_VERSION"))
        };
        if desired_title != self.last_window_title {
            self.last_window_title = desired_title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(desired_title));
        }

        self.hover_edge_from_inspector = None;
        self.hover_outline_seg_from_inspector = None;
        self.hover_dxf_layer = None;
        self.viewport.scx_hovered_op = None;

        self.handle_shortcuts(ctx);
        self.draw_top_bar(ctx);
        self.draw_statusbar(ctx);
        self.draw_left_panel(ctx);
        if !self.nesting.mode_active {
            self.draw_drill_bottom_bar(ctx);
        }
        self.draw_center_panel(ctx);
        self.draw_modals(ctx);
        self.draw_step_conflict_modal(ctx);
        self.tick_tek_parts_autosave(ctx);
        if let Some(rt_msg) = self.nesting.draw_rect_table_modal(ctx, &self.cfg) {
            self.set_status(rt_msg.clone());
            ui_kit::push_toast(ctx, ToastKind::Success, rt_msg);
        }

        if self.mill_dlg.is_open() && self.stage != AppStage::PartsCsv {
            let mut mill_act = MillEditorAction::None;
            if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                mill_act = self.mill_dlg.draw(ctx, &mut panel.program, &self.cfg);
                if matches!(mill_act, MillEditorAction::Saved) {
                    for (dst, src) in panel
                        .dxf_program
                        .operations
                        .iter_mut()
                        .zip(panel.program.operations.iter())
                    {
                        if let (
                            Operation::MillPocket {
                                informative_only: d_inf,
                                ..
                            },
                            Operation::MillPocket {
                                informative_only: s_inf,
                                ..
                            },
                        ) = (dst, src)
                        {
                            *d_inf = *s_inf;
                        }
                    }
                }
            }
            match mill_act {
                MillEditorAction::Saved => {
                    if let Some(snap) = self.mill_pre_edit_snap.take() {
                        self.undo_stack.push(snap);
                        self.redo_stack.clear();
                    }
                    self.set_status("Zastosowano ustawienia ścieżki frezowania");
                }
                MillEditorAction::Cancelled => {
                    self.mill_pre_edit_snap = None;
                    self.set_status("Anulowano edycję ścieżki frezowania");
                }
                MillEditorAction::ChangedLive | MillEditorAction::None => {}
            }
        }

        let edge_meta = if self.csv_viewer.open && !self.panels.is_empty() {
            self.resolve_panel_edge_inputs_meta()
        } else {
            Vec::new()
        };
        let edge_inputs: Vec<tekton_core::edge_code::EdgeBandingPanelInput<'_>> =
            if self.csv_viewer.open && !self.panels.is_empty() {
                self.panels
                    .iter()
                    .zip(edge_meta.iter())
                    .map(|(p, (mat, thk, qty))| tekton_core::edge_code::EdgeBandingPanelInput {
                        name: &p.file_stem,
                        material: mat.as_str(),
                        thickness_mm: *thk,
                        qty: *qty,
                        length: p.dxf_program.length,
                        width: p.dxf_program.width,
                        outline: &p.dxf_program.outline,
                        edges: &p.program.edges,
                    })
                    .collect()
            } else {
                Vec::new()
            };
        let default_csv_dir = (!self.cfg.default_csv_dir.trim().is_empty())
            .then(|| PathBuf::from(self.cfg.default_csv_dir.trim()))
            .filter(|p| p.is_dir());

        match self.csv_viewer.draw_with_panels(
            ctx,
            &edge_inputs,
            &mut self.edge_waste_pct_by_pair,
            default_csv_dir.as_deref(),
        ) {
            CsvViewerAction::ExportedAs(path) => {
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("plik.csv");
                self.set_status(format!("Wyeksportowano CSV do: {fname}"));
            }
            CsvViewerAction::RequestLoadCsv => {
                self.open_csv_edges_dialog();
            }
            CsvViewerAction::SyncOrders(sync_rows) => {
                let mut synced_panels = 0usize;
                let mut synced_nest = 0usize;
                for sr in &sync_rows {
                    let sr_stem = sr.file_stem.trim().to_ascii_lowercase();
                    let sr_code = sr.code.trim().to_ascii_lowercase();
                    let panel_opt = self.panels.iter_mut().find(|p| {
                        let ps = p.file_stem.trim().to_ascii_lowercase();
                        if !sr_stem.is_empty() && ps == sr_stem {
                            return true;
                        }
                        if !sr_code.is_empty() {
                            if p.csv_enrichment
                                .code
                                .as_deref()
                                .is_some_and(|c| c.trim().eq_ignore_ascii_case(&sr_code))
                            {
                                return true;
                            }
                            if tekton_core::step_csv_pairing::extract_part_code(&p.file_stem)
                                .eq_ignore_ascii_case(&sr_code)
                            {
                                return true;
                            }
                        }
                        false
                    });
                    if let Some(p) = panel_opt {
                        p.csv_enrichment.qty = Some(sr.qty.max(1));
                        if !sr.code.trim().is_empty() {
                            p.csv_enrichment.code = Some(sr.code.trim().to_string());
                        }
                        if !sr.description.trim().is_empty() {
                            p.csv_enrichment.description = Some(sr.description.trim().to_string());
                        }
                        if !sr.edge_code.trim().is_empty() {
                            p.csv_enrichment.edge_code = Some(sr.edge_code.trim().to_string());
                        }
                        if !sr.material.trim().is_empty() {
                            p.program.material = Some(sr.material.trim().to_string());
                            p.dxf_program.material = Some(sr.material.trim().to_string());
                        }
                        if let Some(gr) = sr.grain {
                            p.program.grain = gr;
                            p.dxf_program.grain = gr;
                        }
                        if let Some(rt) = sr.route {
                            p.route_override = Some(rt);
                        }
                        synced_panels += 1;

                        let ov = self
                            .nesting
                            .step_overrides
                            .entry(p.file_stem.clone())
                            .or_default();
                        ov.quantity = sr.qty.max(1);
                        if let Some(gr) = sr.grain {
                            ov.grain_override = Some(gr);
                        }
                        synced_nest += 1;
                    }
                }
                self.set_status(format!(
                    "Zsynchronizowano {synced_panels} formatek (Formatka + Nesting: {synced_nest} poz.)"
                ));
            }
            CsvViewerAction::None => {}
        }

        match self.settings_dlg.draw(ctx, &mut self.cfg) {
            SettingsAction::ChangedLive => {
                self.redetect_all();
            }
            SettingsAction::SaveAndClose => {
                self.redetect_all();
                self.save_config();
                self.set_status(format!(
                    "Zapisano ustawienia w {}",
                    self.cfg_path.display()
                ));
            }
            SettingsAction::CancelAndRevert => {
                self.redetect_all();
            }
            SettingsAction::None => {}
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_pending_tek_parts_save();
    }
}

impl NanxingStudioApp {
    fn draw_top_bar(&mut self, ctx: &egui::Context) {
        let has_panels = !self.panels.is_empty();
        let in_nest = self.nesting.mode_active;
        let _in_dxf = self.viewport.view_mode == ViewMode::Dxf2D;

        let mut act_open_project = false;
        let mut act_save_project = false;
        let mut act_save_project_as = false;
        let mut act_save_tek_parts = false;
        let mut act_open_recent: Option<PathBuf> = None;
        let mut act_clear_recent = false;
        let mut act_open_step_dir = false;
        let mut act_open_step_files = false;
        let mut act_open_dxf_files = false;
        let mut act_open_dxf_dir = false;
        let mut act_open_rect_table = false;
        let mut act_open_csv = false;
        let mut act_create_csv = false;
        let mut act_clear_csv = false;
        let mut act_export: Option<ExportModalKind> = None;
        let mut act_close_app = false;
        let mut act_undo = false;
        let mut act_redo = false;
        let mut act_focus_search = false;
        let mut act_set_view: Option<ViewMode> = None;
        let mut act_set_stage: Option<AppStage> = None;
        let mut act_toggle_nest = false;
        let mut act_fit_view = false;
        let mut act_toggle_grid = false;
        let mut act_toggle_left = false;
        let mut act_open_settings = false;
        let mut act_recalc = false;
        let mut act_open_shortcuts = false;
        let mut act_open_about = false;
        let mut act_check_updates = false;

        egui::TopBottomPanel::top("top_bar")
            .exact_height(H_TOP_BAR)
            .frame(
                Frame::NONE
                    .fill(BG_1)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .inner_margin(Margin::symmetric(10, 0)),
            )
            .show(ctx, |ui| {
                let bar_rect = ui.max_rect();
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0_f32;

                    // ── 0. Wektorowe logo Tekton (reference/tekton.svg, viewBox -15.74 -9 54 54) ──
                    {
                        let (logo_r, _) =
                            ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::hover());
                        let p = ui.painter();
                        let map = |x: f32, y: f32| -> egui::Pos2 {
                            egui::pos2(
                                logo_r.left() + (x + 15.74) / 54.0 * logo_r.width(),
                                logo_r.top() + (y + 9.0) / 54.0 * logo_r.height(),
                            )
                        };
                        let polys: &[(&[(f32, f32)], Color32)] = &[
                            (
                                &[(2.6, 12.5), (12.99, 18.5), (12.99, 39.5), (5.2, 44.0), (2.6, 42.5)],
                                Color32::from_rgb(0xCF, 0x65, 0x0C),
                            ),
                            (
                                &[(12.99, 18.5), (19.92, 14.5), (19.92, 35.5), (12.99, 39.5)],
                                Color32::from_rgb(0x86, 0x37, 0x06),
                            ),
                            (
                                &[(0.0, -8.0), (34.64, 12.0), (22.52, 19.0), (-12.12, -1.0)],
                                Color32::from_rgb(0xFF, 0x9A, 0x2E),
                            ),
                            (
                                &[(-12.12, -1.0), (22.52, 19.0), (22.52, 27.0), (-12.12, 7.0)],
                                Color32::from_rgb(0xE8, 0x77, 0x16),
                            ),
                            (
                                &[(22.52, 19.0), (34.64, 12.0), (34.64, 20.0), (22.52, 27.0)],
                                Color32::from_rgb(0x9C, 0x42, 0x0A),
                            ),
                        ];
                        for (pts, col) in polys {
                            p.add(egui::Shape::convex_polygon(
                                pts.iter().map(|&(x, y)| map(x, y)).collect(),
                                *col,
                                Stroke::NONE,
                            ));
                        }
                    }

                    // ── 1. Burger ☰ (kaskadowe menu główne) ──
                    let burger_pop_id = ui.make_persistent_id("tb_burger_menu");
                    let mut burger_open = ctx
                        .data_mut(|d| d.get_temp::<bool>(burger_pop_id).unwrap_or(false));
                    let burger_resp = btn(
                        ui,
                        BtnSpec::ghost("tb_burger_btn", "")
                            .icon(Icon::Menu)
                            .height(30.0)
                            .min_width(30.0)
                            .active(burger_open)
                            .hint("Menu główne: Plik, Edycja, Widok, Ustawienia, Narzędzia, Pomoc"),
                    );
                    if burger_resp.clicked() {
                        burger_open = !burger_open;
                    }
                    if burger_open {
                        let undo_lbl = match self.undo_stack.last() {
                            Some(s) => format!("Cofnij ({})", s.label),
                            None => "Cofnij".to_string(),
                        };
                        let redo_lbl = match self.redo_stack.last() {
                            Some(s) => format!("Ponów ({})", s.label),
                            None => "Ponów".to_string(),
                        };
                        let can_undo = !self.undo_stack.is_empty();
                        let can_redo = !self.redo_stack.is_empty();
                        let view_m = self.viewport.view_mode;
                        let show_grid = self.viewport.show_grid;
                        let left_open = self.left_panel_open;

                        let closed = show_popup_menu_at_width(
                            ctx,
                            burger_pop_id,
                            egui::pos2(burger_resp.rect.left(), burger_resp.rect.bottom() + 3.0),
                            burger_resp.rect,
                            false,
                            212.0,
                            |m| {
                                let can_save_proj = has_panels
                                    || !self.nesting.dxf_entries.is_empty()
                                    || self.current_project_path.is_some();
                                if m.item(Some(Icon::File), "Zapisz projekt", "Ctrl+S", can_save_proj) {
                                    act_save_project = true;
                                }
                                m.separator();
                                m.submenu_item("plik", Some(Icon::Folder), "Plik", "", "", 272.0, |s| {
                                    if s.item(Some(Icon::File), "Otwórz projekt (.tek)…", "Ctrl+Shift+O", true) {
                                        act_open_project = true;
                                    }
                                    if s.item(
                                        Some(Icon::File),
                                        "Zapisz projekt jako (.tek)…",
                                        "Ctrl+Shift+S",
                                        can_save_proj,
                                    ) {
                                        act_save_project_as = true;
                                    }
                                    if s.item(
                                        Some(Icon::File),
                                        "Zapisz stan formatek (tekton.tek-part)",
                                        "",
                                        has_panels,
                                    ) {
                                        act_save_tek_parts = true;
                                    }
                                    s.separator();
                                    if s.item(Some(Icon::Folder), "Otwórz folder STEP…", "Ctrl+O", true) {
                                        act_open_step_dir = true;
                                    }
                                    if s.item(Some(Icon::File), "Otwórz pliki STEP…", "", true) {
                                        act_open_step_files = true;
                                    }
                                    if s.item(Some(Icon::Csv), "Wczytaj CSV zamówienia…", "Ctrl+L", true) {
                                        act_open_csv = true;
                                    }
                                    if s.item(Some(Icon::Plus), "Dodaj pliki DXF do nestingu…", "", true) {
                                        act_open_dxf_files = true;
                                    }
                                    if s.item(Some(Icon::Folder), "Dodaj folder DXF do nestingu…", "", true) {
                                        act_open_dxf_dir = true;
                                    }
                                    s.separator();
                                    if s.item(Some(Icon::Export), "Eksportuj SCX + DXF…", "", has_panels) {
                                        act_export = Some(ExportModalKind::Both);
                                    }
                                    if s.item(Some(Icon::Export), "Eksportuj tylko SCX…", "", has_panels) {
                                        act_export = Some(ExportModalKind::ScxOnly);
                                    }
                                    if s.item(Some(Icon::Export), "Eksportuj tylko DXF…", "", has_panels) {
                                        act_export = Some(ExportModalKind::DxfOnly);
                                    }
                                    s.separator();
                                    if s.item(Some(Icon::Close), "Zakończ", "Alt+F4", true) {
                                        act_close_app = true;
                                    }
                                });
                                let recent_snapshot = self.recent_projects.clone();
                                let recent_badge = if recent_snapshot.is_empty() {
                                    String::new()
                                } else {
                                    format!("{}", recent_snapshot.len())
                                };
                                m.submenu_item(
                                    "recent",
                                    Some(Icon::File),
                                    "Recent",
                                    &recent_badge,
                                    "Ostatnie 10 zapisanych projektów (.tek)",
                                    320.0,
                                    |s| {
                                        if recent_snapshot.is_empty() {
                                            s.item(None, "Brak ostatnich plików", "", false);
                                        } else {
                                            for path in &recent_snapshot {
                                                let fname = path
                                                    .file_name()
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("projekt.tek");
                                                let parent_short = path
                                                    .parent()
                                                    .and_then(|p| p.file_name())
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("");
                                                let hint = path.display().to_string();
                                                if s.item_with_hint(
                                                    Some(Icon::File),
                                                    fname,
                                                    parent_short,
                                                    true,
                                                    &hint,
                                                ) {
                                                    act_open_recent = Some(path.clone());
                                                }
                                            }
                                            s.separator();
                                            if s.item(Some(Icon::Trash), "Wyczyść listę", "", true) {
                                                act_clear_recent = true;
                                            }
                                        }
                                    },
                                );
                                m.submenu_item("edycja", Some(Icon::Edit), "Edycja", "", "", 232.0, |s| {
                                    if s.item(Some(Icon::Undo), &undo_lbl, "Ctrl+Z", can_undo) {
                                        act_undo = true;
                                    }
                                    if s.item(Some(Icon::Redo), &redo_lbl, "Ctrl+Y", can_redo) {
                                        act_redo = true;
                                    }
                                    s.separator();
                                    if s.item(Some(Icon::Search), "Szukaj formatki", "Ctrl+K", true) {
                                        act_focus_search = true;
                                    }
                                });
                                m.submenu_item("widok", Some(Icon::Eye), "Widok", "", "", 224.0, |s| {
                                    if s.check_item(!in_nest && view_m == ViewMode::Cad, "Wiertarka (SCX)", "1", true) {
                                        act_set_view = Some(ViewMode::Cad);
                                    }
                                    if s.check_item(!in_nest && view_m == ViewMode::Dxf2D, "Podgląd 2D DXF", "2", true) {
                                        act_set_view = Some(ViewMode::Dxf2D);
                                    }
                                    if s.check_item(in_nest, "Rozkrój / Nesting 2D", "Ctrl+Tab", true) {
                                        act_toggle_nest = true;
                                    }
                                    s.separator();
                                    if s.item(Some(Icon::Fit), "Dopasuj widok", "F", true) {
                                        act_fit_view = true;
                                    }
                                    if view_m != ViewMode::Dxf2D && s.check_item(show_grid, "Siatka CAD", "G", true) {
                                        act_toggle_grid = true;
                                    }
                                    s.separator();
                                    if s.check_item(left_open, "Lewy panel boczny", "Ctrl+B", true) {
                                        act_toggle_left = true;
                                    }
                                });
                                if m.item(Some(Icon::Gear), "Ustawienia…", "Ctrl+,", true) {
                                    act_open_settings = true;
                                }
                                m.submenu_item("narzedzia", Some(Icon::Refresh), "Narzędzia", "", "", 210.0, |s| {
                                    if s.item(Some(Icon::Refresh), "Przelicz B-Rep", "F5", has_panels) {
                                        act_recalc = true;
                                    }
                                });
                                m.submenu_item("pomoc", Some(Icon::Help), "Pomoc", "", "", 206.0, |s| {
                                    if s.item(Some(Icon::Help), "Skróty klawiszowe", "F1", true) {
                                        act_open_shortcuts = true;
                                    }
                                    s.separator();
                                    if s.item(Some(Icon::Refresh), "Sprawdź aktualizacje…", "", true) {
                                        act_check_updates = true;
                                    }
                                    if s.item(None, "O programie", "", true) {
                                        act_open_about = true;
                                    }
                                });
                            },
                        );
                        if closed {
                            burger_open = false;
                        }
                    }
                    ctx.data_mut(|d| d.insert_temp(burger_pop_id, burger_open));

                    // Separator pionowy 1x22
                    let (sep_r, _) = ui.allocate_exact_size(Vec2::new(1.0, 22.0), egui::Sense::hover());
                    ui.painter().rect_filled(sep_r, 0.0, LINE_2);

                    // ── 2. Split-button Otwórz STEP ▾ (neutralny) ──
                    let step_resp = split_button_down(
                        ui,
                        "tb_step_split",
                        BtnSpec::new("tb_step_main", "Otwórz STEP")
                            .icon(Icon::Folder)
                            .height(30.0)
                            .hint(if in_nest {
                                "Otwórz folder STEP (Ctrl+O) · ▾: pliki STEP oraz pliki/folder DXF"
                            } else {
                                "Otwórz folder STEP (Ctrl+O) · ▾: pojedyncze pliki STEP"
                            }),
                        true,
                        216.0,
                        |m| {
                            if m.item(Some(Icon::Folder), "Folder STEP…", "Ctrl+O", true) {
                                act_open_step_dir = true;
                            }
                            if m.item(Some(Icon::File), "Pliki STEP…", "", true) {
                                act_open_step_files = true;
                            }
                            if in_nest {
                                m.separator();
                                if m.item(Some(Icon::Plus), "Pliki DXF…", "", true) {
                                    act_open_dxf_files = true;
                                }
                                if m.item(Some(Icon::Folder), "Folder DXF…", "", true) {
                                    act_open_dxf_dir = true;
                                }
                                m.separator();
                                if m.item(Some(Icon::Plus), "Tabela formatek…", "", true) {
                                    act_open_rect_table = true;
                                }
                            }
                        },
                    );
                    if step_resp.clicked() {
                        act_open_step_dir = true;
                    }

                    // ── 3. Wspólny przycisk CSV ▾ (stała etykieta, bez fioletowego znacznika) ──
                    let csv_pop_id = ui.make_persistent_id("tb_csv_menu");
                    let mut csv_open = ctx
                        .data_mut(|d| d.get_temp::<bool>(csv_pop_id).unwrap_or(false));
                    let has_csv = self.nesting.loaded_csv_path.is_some()
                        || self.nesting.in_memory_csv.is_some()
                        || !self.loaded_csv_groups.is_empty();

                    let csv_galley = ui.painter().layout_no_wrap(
                        "CSV".to_string(),
                        egui::FontId::proportional(FS_MD),
                        TX,
                    );
                    let csv_w = 10.0 + 13.0 + 6.0 + csv_galley.size().x + 6.0 + 11.0 + 8.0;
                    let (csv_rect, csv_resp) =
                        ui.allocate_exact_size(Vec2::new(csv_w, 30.0), egui::Sense::click());
                    let csv_hov_t = ctx.animate_bool_with_time(
                        csv_pop_id.with("hov"),
                        csv_resp.hovered() || csv_open,
                        0.12,
                    );
                    if ui.is_rect_visible(csv_rect) {
                        let p = ui.painter();
                        let bg = ui_kit::lerp_color(BG_SEC, BG_SEC_HOV, csv_hov_t);
                        let bd = ui_kit::lerp_color(LINE_2, ACC, csv_hov_t);
                        p.rect_filled(csv_rect, 0.0, bg);
                        p.rect_stroke(csv_rect, 0.0_f32, Stroke::new(1.0_f32, bd), egui::StrokeKind::Inside);

                        let cy = csv_rect.center().y;
                        let mut x = csv_rect.left() + 10.0;
                        let ir = egui::Rect::from_min_size(egui::pos2(x, cy - 6.5), Vec2::splat(13.0));
                        draw_icon(p, Icon::Csv, ir, if csv_resp.hovered() { Color32::WHITE } else { TX });
                        x += 19.0;
                        p.galley(
                            egui::pos2(x, cy - csv_galley.size().y * 0.5),
                            csv_galley,
                            TX,
                        );
                        let chev_r = egui::Rect::from_center_size(
                            egui::pos2(csv_rect.right() - 12.0, cy),
                            Vec2::splat(11.0),
                        );
                        draw_icon(
                            p,
                            if csv_open { Icon::ChevronUp } else { Icon::ChevronDown },
                            chev_r,
                            TX_2,
                        );
                    }
                    if csv_resp.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        if has_csv {
                            ui_kit::set_hint(
                                ctx,
                                format!(
                                    "CSV zamówienia wczytany ({} z {} formatek) · Klik: wczytaj, utwórz lub usuń CSV",
                                    self.csv_matched_panels,
                                    self.panels.len()
                                ),
                            );
                        } else {
                            ui_kit::set_hint(ctx, "Wczytaj CSV zamówienia (Ctrl+L) — obrzeża F1–F4 i pozycje nestingu");
                        }
                    }
                    if csv_resp.clicked() {
                        csv_open = !csv_open;
                    }
                    if csv_open {
                        let closed = show_popup_menu_at_width(
                            ctx,
                            csv_pop_id,
                            egui::pos2(csv_rect.left(), csv_rect.bottom() + 3.0),
                            csv_rect,
                            false,
                            210.0,
                            |m| {
                                if m.item(Some(Icon::Csv), "Wczytaj CSV…", "Ctrl+L", true) {
                                    act_open_csv = true;
                                }
                                let has_any_parts = !self.panels.is_empty()
                                    || !self.nesting.dxf_entries.is_empty();
                                if m.item(
                                    Some(Icon::File),
                                    "Utwórz CSV…",
                                    "",
                                    has_any_parts,
                                ) {
                                    act_create_csv = true;
                                }
                                m.separator();
                                if m.danger_item(Some(Icon::Close), "Usuń CSV", "", has_csv) {
                                    act_clear_csv = true;
                                }
                            },
                        );
                        if closed {
                            csv_open = false;
                        }
                    }
                    ctx.data_mut(|d| d.insert_temp(csv_pop_id, csv_open));

                    // ── Obliczenie szerokości prawej grupy ([TRYB] 214 + 8 + [WIDOK] 196 = 418), aby wyśrodkować wyszukiwarkę ──
                    let mode_w = 418.0_f32;
                    let view_w = if self.stage == AppStage::PartsCsv {
                        0.0_f32
                    } else {
                        126.0_f32 + 8.0_f32
                    };
                    let right_reserve = mode_w + view_w + 12.0_f32;
                    let left_cursor = ui.cursor().left();
                    let avail_mid = (bar_rect.right() - left_cursor - right_reserve).max(0.0);

                    if avail_mid >= 120.0 {
                        let search_w = avail_mid.clamp(120.0, 360.0);
                        let pad_left = ((avail_mid - search_w) * 0.5).max(8.0);
                        ui.add_space(pad_left);

                        // ── 4. Wyszukiwarka formatek (Ctrl+K / Ctrl+F) ──
                        let s_id = ui.make_persistent_id("tb_search_input");
                        let is_focused = ctx.memory(|m| m.has_focus(s_id));
                        let (s_rect, _) =
                            ui.allocate_exact_size(Vec2::new(search_w, 30.0), egui::Sense::hover());
                        if ui.is_rect_visible(s_rect) {
                            let p = ui.painter();
                            let bd = if is_focused {
                                ACC_2
                            } else if s_rect.contains(ctx.pointer_hover_pos().unwrap_or(egui::Pos2::new(-1.0, -1.0))) {
                                LINE_2
                            } else {
                                LINE
                            };
                            p.rect_filled(s_rect, 0.0, BG_0);
                            p.rect_stroke(s_rect, 0.0_f32, Stroke::new(1.0_f32, bd), egui::StrokeKind::Inside);

                            let ico_r = egui::Rect::from_center_size(
                                egui::pos2(s_rect.left() + 14.0, s_rect.center().y),
                                Vec2::splat(13.0),
                            );
                            draw_icon(p, Icon::Search, ico_r, if is_focused { ACC_2 } else { TX_3 });
                        }

                        let active_search: &mut String = if self.nesting.mode_active {
                            &mut self.nesting.search_query
                        } else {
                            &mut self.search_query
                        };
                        let trail_w = if active_search.is_empty() { 46.0 } else { 24.0 };
                        let edit_rect = egui::Rect::from_min_max(
                            egui::pos2(s_rect.left() + 26.0, s_rect.top() + 5.0),
                            egui::pos2(s_rect.right() - trail_w, s_rect.bottom() - 5.0),
                        );
                        let mut edit_ui = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect));
                        let te_resp = edit_ui.add(
                            egui::TextEdit::singleline(active_search)
                                .id(s_id)
                                .frame(false)
                                .hint_text(RichText::new("Szukaj (nazwa, mat, klient, skos, 2D2K…)").color(TX_3))
                                .desired_width(edit_rect.width()),
                        );
                        if self.focus_search_next {
                            te_resp.request_focus();
                            self.focus_search_next = false;
                        }
                        if te_resp.has_focus() && ctx.input(|i| i.key_pressed(Key::Escape)) {
                            if !active_search.is_empty() {
                                active_search.clear();
                            }
                            te_resp.surrender_focus();
                        }
                        if te_resp.hovered() {
                            ui_kit::set_hint(
                                ctx,
                                "Filtruj na żywo: nazwa, materiał, klient, 2D2K, skos, naddatek, listwa, akryl, wiertarka, rozkrój, !cecha (Ctrl+K · Esc: wyczyść)",
                            );
                        }

                        if active_search.is_empty() {
                            let kbd_r = egui::Rect::from_center_size(
                                egui::pos2(s_rect.right() - 24.0, s_rect.center().y),
                                Vec2::new(38.0, 17.0),
                            );
                            let p = ui.painter();
                            p.rect_filled(kbd_r, 0.0, BG_2);
                            p.rect_stroke(kbd_r, 0.0_f32, Stroke::new(1.0_f32, LINE_2), egui::StrokeKind::Inside);
                            p.text(
                                kbd_r.center(),
                                egui::Align2::CENTER_CENTER,
                                "Ctrl+K",
                                egui::FontId::monospace(FS_XS),
                                TX_2,
                            );
                        } else {
                            let clr_r = egui::Rect::from_center_size(
                                egui::pos2(s_rect.right() - 13.0, s_rect.center().y),
                                Vec2::splat(20.0),
                            );
                            let clr_resp = ui.interact(clr_r, s_id.with("clr"), egui::Sense::click());
                            if ui.is_rect_visible(clr_r) {
                                let p = ui.painter();
                                if clr_resp.hovered() {
                                    p.rect_filled(clr_r, 0.0, BG_3);
                                }
                                draw_icon(
                                    p,
                                    Icon::Close,
                                    egui::Rect::from_center_size(clr_r.center(), Vec2::splat(10.0)),
                                    if clr_resp.hovered() { Color32::WHITE } else { TX_2 },
                                );
                            }
                            if clr_resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                ui_kit::set_hint(ctx, "Wyczyść filtr wyszukiwania");
                            }
                            if clr_resp.clicked() {
                                active_search.clear();
                            }
                        }
                    }

                    // ── 5. Prawa strona: Przełączniki [TRYB] (214×30) i [WIDOK] (196×30) z MRU + zwłoką ──
                    let cur_stage_idx = Self::stage_to_index(self.stage);
                    let cur_view_idx = self.current_view_index_for_stage(self.stage);
                    self.mode_switcher.sync_mode(cur_stage_idx);
                    self.mode_switcher.sync_view(cur_stage_idx, cur_view_idx);

                    let mut sw_committed_view: Option<(usize, usize)> = None;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0_f32;
                        let sw_cfg = SwitcherConfig {
                            scroll_threshold: self.cfg.gui_switcher_scroll_threshold.clamp(5.0, 120.0) as f32,
                            mouse_flash_ms: self.cfg.gui_switcher_mouse_flash_ms.round().clamp(0.0, 400.0) as u64,
                            show_tooltip: self.cfg.gui_switcher_show_tooltip,
                        };
                        let sw_out = self.mode_switcher.show_in_rtl_toolbar(ui, &sw_cfg);
                        if let Some(m_idx) = sw_out.committed_mode {
                            act_set_stage = Some(Self::index_to_stage(m_idx));
                        }
                        if let Some(v_pair) = sw_out.committed_view {
                            sw_committed_view = Some(v_pair);
                        }
                    });
                    if let Some((m_idx, v_idx)) = sw_committed_view {
                        if act_set_stage.is_none() {
                            self.apply_switcher_view(m_idx, v_idx);
                        }
                    }
                });
            });

        // ── Wykonanie zebranych akcji z górnego paska ──
        if act_open_project {
            self.open_project_dialog(ctx);
        }
        if act_save_project {
            self.save_project_interactive(ctx);
        }
        if act_save_project_as {
            self.save_project_as_dialog(ctx);
        }
        if act_save_tek_parts {
            self.save_tek_parts_now(true, Some(ctx));
        }
        if let Some(recent_path) = act_open_recent {
            self.open_project_from_path(recent_path, Some(ctx));
        }
        if act_clear_recent {
            self.clear_recent_projects(ctx);
        }
        if act_open_step_dir {
            self.open_step_folder_dialog();
        }
        if act_open_step_files {
            self.open_step_files_dialog();
        }
        if act_open_dxf_files {
            self.nesting.mode_active = true;
            if let Some(msg) = self.nesting.open_dxf_files_dialog(&self.cfg.default_open_dir) {
                self.set_status(msg);
            }
        }
        if act_open_dxf_dir {
            self.nesting.mode_active = true;
            if let Some(msg) = self.nesting.open_dxf_folder_dialog(&self.cfg.default_open_dir) {
                self.set_status(msg);
            }
        }
        if act_open_rect_table {
            self.nesting.mode_active = true;
            self.nesting.open_rect_table_dialog();
        }
        if act_open_csv {
            self.open_csv_edges_dialog();
        }
        if act_create_csv {
            self.create_production_csv_from_parts_dialog();
        }
        if act_clear_csv {
            self.clear_csv_from_project();
        }
        if let Some(kind) = act_export {
            self.open_export_modal(kind);
        }
        if act_close_app {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if act_undo {
            self.perform_undo(ctx);
        }
        if act_redo {
            self.perform_redo(ctx);
        }
        if act_focus_search {
            self.left_panel_open = true;
            self.focus_search_next = true;
        }
        if let Some(vm) = act_set_view {
            self.nesting.mode_active = false;
            self.viewport.view_mode = vm;
            if vm == ViewMode::Dxf2D {
                if self.drill_left_tab == DrillLeftTab::Code {
                    self.drill_left_tab = DrillLeftTab::Inspector;
                }
                if self.bottom_tab == BottomTab::Operations {
                    self.bottom_tab = BottomTab::DxfLayers;
                }
            } else if self.bottom_tab == BottomTab::DxfLayers {
                self.bottom_tab = BottomTab::Operations;
            }
        }
        if let Some(st) = act_set_stage {
            self.set_stage(st);
        }
        if act_toggle_nest {
            if self.stage == AppStage::NestingCix {
                self.set_stage(AppStage::DrillScx);
                self.set_status("Etap 2: Wiertarka SCX — edycja i eksport programów .scx");
            } else {
                self.set_stage(AppStage::NestingCix);
                self.set_status("Etap 3: Nesting & CIX — wybierz formatki po lewej i uruchom rozkrój na dole");
            }
        }
        if act_fit_view {
            if self.nesting.mode_active {
                self.nesting.reset_camera();
            } else {
                self.viewport.reset_camera();
            }
        }
        if act_toggle_grid {
            self.viewport.show_grid = !self.viewport.show_grid;
        }
        if act_toggle_left {
            self.left_panel_open = !self.left_panel_open;
        }
        if act_open_settings {
            self.settings_dlg.open_with(&self.cfg, SettingsCategory::Paths);
        }
        if act_recalc {
            self.redetect_all();
            let n = self.panels.len();
            let ops: usize = self.panels.iter().map(|p| p.program.operations.len()).sum();
            self.set_status(format!("Przeliczono {n} formatek · {ops} operacji"));
        }
        if act_open_shortcuts {
            self.active_modal = Some(ActiveModal::Shortcuts);
        }
        if act_check_updates {
            self.updater
                .check_in_background(env!("CARGO_PKG_VERSION"), Some(ctx.clone()));
            self.active_modal = Some(ActiveModal::About);
            self.set_status("Sprawdzanie aktualizacji na GitHub Releases…");
        }
        if act_open_about {
            self.active_modal = Some(ActiveModal::About);
        }
    }

    fn draw_drill_bottom_bar(&mut self, ctx: &egui::Context) {
        let has_panels = !self.panels.is_empty();
        let has_csv = self.nesting.has_any_csv();
        let is_dxf = self.viewport.view_mode == ViewMode::Dxf2D;
        let is_parts_stage = self.stage == AppStage::PartsCsv;
        let mut export_kind: Option<ExportModalKind> = None;
        let mut do_save_csv = false;
        let mut do_create_csv = false;
        let mut do_sync_csv = false;
        let mut do_open_csv_table = false;
        let mut do_open_edge_summary = false;
        let mut do_copy_edge_summary = false;
        let mut do_save_edge_summary = false;
        let mut do_pair_step_csv = false;
        let mut do_export_cur_scx = false;
        let mut do_export_cur_dxf = false;
        let mut do_cycle_route = false;
        let mut do_recalc = false;
        let mut cfg_changed = false;

        egui::TopBottomPanel::bottom("drill_bottom_controls")
            .exact_height(H_NEST_BAR)
            .frame(
                Frame::NONE
                    .fill(BG_2)
                    .stroke(Stroke::new(1.0_f32, LINE_2))
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0_f32;

                    // ── Lewa strona (tylko Wiertarka DXF): Głęb. GW/GF; w Formatkach pole CSV rysowane po prawych przyciskach ──
                    if !is_parts_stage && has_panels && is_dxf {
                        if btn(
                            ui,
                            BtnSpec::new("bb_dxf_depth", "Głęb. GW/GF")
                                .height(30.0)
                                .active(self.cfg.dxf_depth_layers)
                                .hint("Włącz / wyłącz podział warstw DXF wg głębokości (GW / GF)"),
                        )
                        .clicked()
                        {
                            self.cfg.dxf_depth_layers = !self.cfg.dxf_depth_layers;
                            cfg_changed = true;
                        }
                    }

                    // ── Prawa strona: Etap 1 -> Eksport CSV ▾ + Tabela CSV | Etap 2 -> Eksportuj SCX ▾ + Przelicz ──
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0_f32;

                        if is_parts_stage {
                            if btn(
                                ui,
                                BtnSpec::new("bb_parts_pair_step_csv", "Paruj STEP ↔ CSV")
                                    .variant(BtnVariant::Success)
                                    .icon(Icon::Refresh)
                                    .height(H_BAR_CTRL)
                                    .enabled(has_panels)
                                    .disabled_reason("Wczytaj pliki STEP, aby uruchomić parowanie z CSV")
                                    .hint("Paruje formatki STEP z CSV po kodach, weryfikuje wymiary/obrzeża, generuje kody 2D2K i wykrywa naddatki"),
                            )
                            .clicked()
                            {
                                do_pair_step_csv = true;
                            }

                            if btn(
                                ui,
                                BtnSpec::new("bb_parts_csv_table", "Tabela CSV")
                                    .icon(Icon::Csv)
                                    .height(H_BAR_CTRL)
                                    .active(self.csv_viewer.open)
                                    .hint("Otwiera pełną tabelę CSV zamówienia (z zaznaczeniem wiersza aktywnej formatki)"),
                            )
                            .clicked()
                            {
                                do_open_csv_table = true;
                            }

                            if let Some(loaded) = self.panels.get(self.selected_idx) {
                                let r = loaded.effective_route();
                                let r_lbl = format!("Trasa: {}", r.full_label());
                                if btn(
                                    ui,
                                    BtnSpec::new("bb_parts_route_cycle", &r_lbl)
                                        .icon(Icon::Swap)
                                        .height(H_BAR_CTRL)
                                        .active(loaded.route_override.is_some())
                                        .hint("Kliknij, aby zmienić trasę aktywnej formatki (Auto / Wiertarka / Wiercenie Nesting / Tylko rozkrój)"),
                                )
                                .clicked()
                                {
                                    do_cycle_route = true;
                                }
                            }

                            let csv_exp_hint = if has_csv {
                                "Zapisuje bieżący CSV produkcyjny (z obrzeżami i trasą ze STEP)"
                            } else {
                                "Tworzy i zapisuje nowy plik CSV produkcyjny z wczytanych formatek"
                            };
                            let csv_exp_resp = split_button(
                                ui,
                                "bb_parts_csv_exp_split",
                                BtnSpec::new("bb_parts_csv_exp_main", "Eksport CSV")
                                    .variant(BtnVariant::Violet)
                                    .icon(Icon::Export)
                                    .height(H_BAR_CTRL)
                                    .enabled(has_panels || has_csv)
                                    .disabled_reason("Wczytaj pliki STEP lub CSV")
                                    .hint(csv_exp_hint),
                                has_panels || has_csv,
                                |m| {
                                    if m.item(Some(Icon::Csv), "Zapisz CSV", "", has_csv) {
                                        if has_panels {
                                            do_sync_csv = true;
                                        }
                                        do_save_csv = true;
                                    }
                                    if m.item(Some(Icon::File), "Zapisz CSV jako…", "", has_panels) {
                                        do_create_csv = true;
                                    }
                                    m.separator();
                                    if m.item_with_hint(
                                        Some(Icon::Clipboard),
                                        "Kopiuj zestawienie obrzeży",
                                        "",
                                        has_panels || has_csv,
                                        "Kopiuje sumę obrzeży (mb) per materiał i grubość do schowka",
                                    ) {
                                        do_copy_edge_summary = true;
                                    }
                                    if m.item_with_hint(
                                        Some(Icon::Export),
                                        "Zapisz obrzeża (.md / .txt)…",
                                        "",
                                        has_panels || has_csv,
                                        "Zapisuje zestawienie obrzeży jako plik Markdown (.md) lub tekstowy (.txt)",
                                    ) {
                                        do_save_edge_summary = true;
                                    }
                                    if m.item_with_hint(
                                        Some(Icon::Sheet),
                                        "Podsumowanie obrzeży…",
                                        "",
                                        has_panels || has_csv,
                                        "Otwiera kartę Obrzeża (mb) w oknie Tabela CSV z polami zapasu %",
                                    ) {
                                        do_open_edge_summary = true;
                                    }
                                },
                            );
                            if csv_exp_resp.clicked() && (has_panels || has_csv) {
                                if has_csv && has_panels {
                                    do_sync_csv = true;
                                }
                                do_save_csv = true;
                            }

                            // Ciemne pole z danymi CSV wypełniające DOKŁADNIE całą pozostałą szerokość od lewej do fioletowego Eksport CSV
                            let rem_w = ui.available_width();
                            if rem_w >= 64.0 && self.panels.get(self.selected_idx).is_some() {
                                let mut csv_parts: Vec<String> = Vec::new();
                                if let Some(loaded) = self.panels.get(self.selected_idx) {
                                    let csv_m = self
                                        .match_panel_in_loaded_csvs(loaded)
                                        .map(|(_, m)| m);
                                    if let Some(mat) = csv_m
                                        .as_ref()
                                        .map(|m| m.csv_material.trim())
                                        .filter(|s| !s.is_empty())
                                    {
                                        csv_parts.push(mat.to_string());
                                    }
                                    if let Some(room) = loaded
                                        .csv_enrichment
                                        .room
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        csv_parts.push(room.to_string());
                                    }
                                    if let Some(cab) = loaded
                                        .csv_enrichment
                                        .cabinet_no
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        csv_parts.push(format!("Szafka {cab}"));
                                    }
                                    if let Some(desc) = loaded
                                        .csv_enrichment
                                        .description
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        csv_parts.push(desc.to_string());
                                    }
                                    if let Some(cmt) = loaded
                                        .csv_enrichment
                                        .comment
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        csv_parts.push(cmt.to_string());
                                    }
                                }
                                let (info_txt, info_col) = if csv_parts.is_empty() {
                                    ("Brak danych CSV (materiał · klient · opis)".to_string(), TX_3)
                                } else {
                                    (csv_parts.join("  ·  "), TX)
                                };
                                let info_g = ui.painter().layout_no_wrap(
                                    info_txt,
                                    egui::FontId::proportional(FS_MD),
                                    info_col,
                                );
                                let text_w = info_g.size().x;
                                let (info_r, info_resp) = ui.allocate_exact_size(
                                    Vec2::new(rem_w, H_BAR_CTRL),
                                    egui::Sense::click_and_drag(),
                                );
                                let inner_w = (info_r.width() - 20.0).max(1.0);
                                let max_scroll = (text_w - inner_w).max(0.0);
                                let scroll_id = egui::Id::new("parts_bottom_csv_info_scroll");
                                let (mut ox, last_sel) = ctx.data_mut(|d| {
                                    (
                                        d.get_temp::<f32>(scroll_id.with("ox")).unwrap_or(0.0),
                                        d.get_temp::<usize>(scroll_id.with("sel")).unwrap_or(usize::MAX),
                                    )
                                });
                                if last_sel != self.selected_idx {
                                    ox = 0.0;
                                }
                                if max_scroll > 0.5 && (info_resp.hovered() || ui.rect_contains_pointer(info_r)) {
                                    let (wy, wx) = ui.input(|i| (i.smooth_scroll_delta.y, i.smooth_scroll_delta.x));
                                    if wy.abs() > 0.1 {
                                        ox -= wy * 1.2;
                                    }
                                    if wx.abs() > 0.1 {
                                        ox -= wx * 1.2;
                                    }
                                }
                                if max_scroll > 0.5 && info_resp.dragged() {
                                    ox -= info_resp.drag_delta().x;
                                }
                                ox = ox.clamp(0.0, max_scroll);
                                ctx.data_mut(|d| {
                                    d.insert_temp(scroll_id.with("ox"), ox);
                                    d.insert_temp(scroll_id.with("sel"), self.selected_idx);
                                });

                                if ui.is_rect_visible(info_r) {
                                    let p = ui.painter();
                                    p.rect_filled(info_r, 0.0_f32, BG_0);
                                    p.rect_stroke(
                                        info_r,
                                        0.0_f32,
                                        Stroke::new(1.0_f32, LINE_2),
                                        egui::StrokeKind::Inside,
                                    );
                                    let p_clip = p.with_clip_rect(info_r.shrink2(Vec2::new(8.0, 0.0)));
                                    p_clip.galley(
                                        egui::pos2(
                                            info_r.left() + 10.0 - ox,
                                            info_r.center().y - info_g.size().y * 0.5,
                                        ),
                                        info_g,
                                        info_col,
                                    );
                                    if ox > 1.0 {
                                        p.text(
                                            egui::pos2(info_r.left() + 4.0, info_r.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            "‹",
                                            egui::FontId::monospace(11.0_f32),
                                            ACC_2,
                                        );
                                    }
                                    if ox + 1.0 < max_scroll {
                                        p.text(
                                            egui::pos2(info_r.right() - 4.0, info_r.center().y),
                                            egui::Align2::RIGHT_CENTER,
                                            "›",
                                            egui::FontId::monospace(11.0_f32),
                                            ACC_2,
                                        );
                                    }
                                }
                                if info_resp.hovered() {
                                    if max_scroll > 0.5 {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                                        ui_kit::set_hint(ctx, "Kółko myszy lub przeciągnij: przewiń opis CSV w lewo / prawo");
                                    } else {
                                        ui_kit::set_hint(ctx, "Dane formatki z CSV: materiał · klient / pomieszczenie · opis");
                                    }
                                }
                            }
                        } else {
                            if btn(
                                ui,
                                BtnSpec::new("bb_drill_recalc", "Przelicz")
                                    .icon(Icon::Refresh)
                                    .height(H_BAR_CTRL)
                                    .enabled(has_panels)
                                    .disabled_reason("Brak wczytanych formatek STEP do przeliczenia")
                                    .hint("F5 · ponownie przelicza geometrię B-Rep dla wszystkich formatek"),
                            )
                            .clicked()
                            {
                                do_recalc = true;
                            }

                            let (exp_variant, exp_lbl, exp_hint) = if is_dxf {
                                let dxf_ready_cnt = self.panels.iter().filter(|p| !p.manual_skip).count();
                                let lbl = if dxf_ready_cnt > 0 {
                                    format!("Eksportuj DXF ({dxf_ready_cnt})")
                                } else {
                                    "Eksportuj DXF".to_string()
                                };
                                (
                                    BtnVariant::PastelNavy,
                                    lbl,
                                    "Eksport rysunków 2D .dxf (pozostałe warianty w rozwijanym menu)",
                                )
                            } else {
                                let scx_ready_cnt = self.exportable_count();
                                let lbl = if scx_ready_cnt > 0 {
                                    format!("Eksportuj SCX ({scx_ready_cnt})")
                                } else {
                                    "Eksportuj SCX".to_string()
                                };
                                (
                                    BtnVariant::Primary,
                                    lbl,
                                    "Eksport programów .scx na wiertarkę Nanxing (DXF dostępny w rozwijanym menu)",
                                )
                            };

                            let exp_resp = split_button(
                                ui,
                                "bb_drill_exp_split",
                                BtnSpec::new("bb_drill_exp_main", &exp_lbl)
                                    .variant(exp_variant)
                                    .icon(Icon::Export)
                                    .height(H_BAR_CTRL)
                                    .enabled(has_panels)
                                    .disabled_reason("Najpierw wczytaj pliki STEP")
                                    .hint(exp_hint),
                                has_panels,
                                |m| {
                                    if is_dxf {
                                        if m.item(Some(Icon::Export), "DXF · wszystkie", "", has_panels) {
                                            export_kind = Some(ExportModalKind::DxfOnly);
                                        }
                                        if m.item(Some(Icon::Export), "DXF · bieżąca", "", has_panels) {
                                            do_export_cur_dxf = true;
                                        }
                                        m.separator();
                                        if m.item(Some(Icon::Export), "SCX + DXF · wszystkie", "", has_panels) {
                                            export_kind = Some(ExportModalKind::Both);
                                        }
                                        m.separator();
                                        if m.item(Some(Icon::Export), "SCX · wszystkie", "", has_panels) {
                                            export_kind = Some(ExportModalKind::ScxOnly);
                                        }
                                        if m.item(Some(Icon::Export), "SCX · bieżąca", "", has_panels) {
                                            do_export_cur_scx = true;
                                        }
                                    } else {
                                        if m.item(Some(Icon::Export), "SCX · wszystkie", "", has_panels) {
                                            export_kind = Some(ExportModalKind::ScxOnly);
                                        }
                                        if m.item(Some(Icon::Export), "SCX · bieżąca", "", has_panels) {
                                            do_export_cur_scx = true;
                                        }
                                        m.separator();
                                        if m.item(Some(Icon::Export), "SCX + DXF · wszystkie", "", has_panels) {
                                            export_kind = Some(ExportModalKind::Both);
                                        }
                                        m.separator();
                                        if m.item(Some(Icon::Export), "DXF · wszystkie", "", has_panels) {
                                            export_kind = Some(ExportModalKind::DxfOnly);
                                        }
                                        if m.item(Some(Icon::Export), "DXF · bieżąca", "", has_panels) {
                                            do_export_cur_dxf = true;
                                        }
                                    }
                                },
                            );
                            if exp_resp.clicked() && has_panels {
                                export_kind = Some(if is_dxf {
                                    ExportModalKind::DxfOnly
                                } else {
                                    ExportModalKind::ScxOnly
                                });
                            }
                        }
                    });
                });
            });

        if cfg_changed {
            self.save_config();
        }
        if do_recalc {
            self.redetect_all();
            let n = self.panels.len();
            let ops: usize = self.panels.iter().map(|p| p.program.operations.len()).sum();
            self.set_status(format!("Przeliczono {n} formatek · {ops} operacji"));
        }
        if do_open_csv_table {
            self.open_csv_table_for_selected();
        }
        if do_open_edge_summary {
            if !self.panels.is_empty() {
                let seeds = self.build_order_row_seeds();
                self.csv_viewer.hydrate_from_app_panels(&seeds, None);
            }
            self.csv_viewer.open_edge_banding_tab();
        }
        if do_copy_edge_summary {
            let report = self.build_current_edge_banding_report();
            let txt = tekton_core::edge_code::format_edge_banding_report_text(&report);
            ctx.copy_text(txt);
            self.set_status(format!(
                "Skopiowano zestawienie obrzeży do schowka ({:.2} mb)",
                report.total_gross_mb
            ));
        }
        if do_save_edge_summary {
            self.save_edge_banding_report_dialog();
        }
        if do_pair_step_csv {
            self.launch_step_csv_pairing();
        }
        if do_cycle_route {
            self.push_undo("zmiana trasy formatki");
            if let Some(p) = self.panels.get_mut(self.selected_idx) {
                p.cycle_route_override();
                let lbl = p.effective_route().full_label();
                let name = p.program.name.clone();
                self.set_status(format!("Zmieniono trasę formatki {name} → {lbl}"));
            }
        }
        if do_sync_csv {
            if let Some(n) = self.sync_step_to_loaded_csv() {
                self.set_status(format!("Zaktualizowano {n} wierszy CSV danymi ze STEP (otwórz Tabelę CSV lub zapisz)"));
            }
        }
        if do_save_csv {
            self.save_or_create_production_csv();
            self.push_disabled_ops_toast(ctx, false);
        }
        if do_create_csv {
            self.create_production_csv_from_parts_dialog();
            self.push_disabled_ops_toast(ctx, false);
        }
        if do_export_cur_scx {
            self.export_current_scx();
            self.push_disabled_ops_toast(ctx, true);
        }
        if do_export_cur_dxf {
            self.export_current_dxf();
            self.push_disabled_ops_toast(ctx, true);
        }
        if let Some(kind) = export_kind {
            self.open_export_modal(kind);
        }
    }

    fn draw_statusbar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("statusbar")
            .exact_height(24.0_f32)
            .frame(
                Frame::NONE
                    .fill(BG_STATUS)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .inner_margin(Margin::symmetric(10, 3)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let status_max_w = (ui.available_width() * 0.56).max(160.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(status_max_w, 18.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            if self.nesting.mode_active && self.nesting.is_running {
                                let (sp_r, _) =
                                    ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::hover());
                                ui_kit::draw_spinner(
                                    ui.painter(),
                                    sp_r.center(),
                                    4.5,
                                    1.4,
                                    WARN,
                                    ctx.input(|i| i.time),
                                );
                                ui.add_space(4.0);
                                let line = self.nesting.current_status_line();
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(line)
                                            .monospace()
                                            .size(FS_SM)
                                            .color(WARN),
                                    )
                                    .truncate(),
                                );
                            } else if let Some(at) = self.status_msg_at {
                                const STATUS_TTL_SECS: f32 = 5.0;
                                let elapsed = at.elapsed().as_secs_f32();
                                if elapsed < STATUS_TTL_SECS {
                                    let rem = (STATUS_TTL_SECS - elapsed).max(0.05);
                                    ctx.request_repaint_after(Duration::from_secs_f32(rem));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&self.status_msg)
                                                .monospace()
                                                .size(FS_SM)
                                                .color(if self.status_highlight { ACC_2 } else { TX }),
                                        )
                                        .truncate(),
                                    );
                                }
                            }
                        },
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // ── Mini-badge .tek-part w prawym dolnym rogu (ramka -> soczysta zieleń po zapisie) ──
                        if !self.panels.is_empty() || self.parts_last_saved_at.is_some() {
                            let pending = self.parts_autosave_due_at.is_some();
                            let fill_t: f32 = if let Some(saved_at) = self.parts_last_saved_at {
                                let dt = saved_at.elapsed().as_secs_f32();
                                if dt < 0.22 {
                                    ctx.request_repaint_after(Duration::from_millis(25));
                                    (dt / 0.22).clamp(0.0, 1.0)
                                } else if dt < 2.0 {
                                    ctx.request_repaint_after(Duration::from_millis(50));
                                    1.0
                                } else if dt < 3.0 {
                                    ctx.request_repaint_after(Duration::from_millis(25));
                                    (1.0 - (dt - 2.0)).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                }
                            } else {
                                0.0
                            };

                            let lush_green = Color32::from_rgb(34, 197, 94);
                            let border_idle = if pending {
                                Color32::from_rgb(134, 239, 172)
                            } else {
                                Color32::from_rgb(66, 78, 70)
                            };
                            let border_col = ui_kit::lerp_color(border_idle, lush_green, fill_t);
                            let fill_col = ui_kit::with_alpha(lush_green, fill_t);
                            let txt_idle = if pending {
                                Color32::from_rgb(187, 247, 208)
                            } else {
                                TX_2
                            };
                            let txt_col = ui_kit::lerp_color(
                                txt_idle,
                                Color32::from_rgb(6, 30, 15),
                                fill_t,
                            );

                            let label = if fill_t > 0.35 {
                                "✓ .tek-part"
                            } else if pending {
                                ".tek-part…"
                            } else {
                                ".tek-part"
                            };
                            let tip = match (pending, &self.parts_last_saved_path) {
                                (true, Some(p)) => format!(
                                    "Oczekuje na auto-zapis (3 s) · kliknij, aby zapisać teraz\n{}",
                                    p.display()
                                ),
                                (true, None) => {
                                    "Oczekuje na auto-zapis tekton.tek-part (3 s) · kliknij, aby zapisać teraz".to_string()
                                }
                                (false, Some(p)) => format!(
                                    "Zapisano stan formatek · kliknij, aby zapisać ponownie\n{}",
                                    p.display()
                                ),
                                (false, None) => {
                                    "Stan formatek tekton.tek-part · kliknij, aby zapisać teraz".to_string()
                                }
                            };

                            let badge_resp = ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(label)
                                            .monospace()
                                            .size(10.0_f32)
                                            .strong()
                                            .color(txt_col),
                                    )
                                    .fill(fill_col)
                                    .stroke(Stroke::new(1.0_f32, border_col))
                                    .corner_radius(CornerRadius::same(2))
                                    .min_size(Vec2::new(66.0, 16.0)),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(tip);
                            if badge_resp.clicked() {
                                self.save_tek_parts_now(true, Some(ctx));
                            }
                            ui.add_space(10.0_f32);
                        }

                        let active_cursor = if self.nesting.mode_active {
                            self.nesting.cursor_mm
                        } else {
                            self.viewport.cursor_mm
                        };
                        let xy_text = match active_cursor {
                            Some((x, y)) => format!("X {:>7.1}   Y {:>7.1}", x, y),
                            None => "X —   Y —".to_string(),
                        };
                        ui.label(
                            RichText::new(xy_text)
                                .monospace()
                                .size(FS_SM)
                                .color(TX_2),
                        );

                        match self.updater.status() {
                            UpdateStatus::Available(_)
                            | UpdateStatus::Downloading { .. }
                            | UpdateStatus::ReadyToRestart => {
                                let status_now = self.updater.status();
                                let (is_busy, is_downloading, rel_opt, lbl, tip) = match status_now {
                                    UpdateStatus::Available(rel) => {
                                        let lbl = format!("⬆ {}", rel.tag_name);
                                        let tip = if rel.download_url.is_some() {
                                            format!(
                                                "Dostępna aktualizacja {} ({}) · kliknij, aby pobrać i uruchomić ponownie Tekton",
                                                rel.tag_name, rel.name
                                            )
                                        } else {
                                            format!(
                                                "Dostępna nowa wersja: {} · kliknij, aby otworzyć stronę wydania na GitHub",
                                                rel.name
                                            )
                                        };
                                        (false, false, Some(rel), lbl, tip)
                                    }
                                    UpdateStatus::Downloading { tag_name } => (
                                        true,
                                        true,
                                        None,
                                        format!("⬇ {tag_name}…"),
                                        format!("Pobieranie aktualizacji {tag_name} z GitHub Releases…"),
                                    ),
                                    UpdateStatus::ReadyToRestart => (
                                        true,
                                        true,
                                        None,
                                        "✓ Restart…".to_string(),
                                        "Aktualizacja pobrana — ponowne uruchamianie aplikacji Tekton…".to_string(),
                                    ),
                                    _ => unreachable!(),
                                };

                                ui.add_space(10.0_f32);
                                let badge_id = ui.make_persistent_id("status_updater_badge");
                                let prev_hov = ctx.data(|d| d.get_temp::<bool>(badge_id).unwrap_or(false));
                                let fill_t = ctx.animate_bool_with_time(
                                    badge_id.with("fill"),
                                    is_downloading || prev_hov,
                                    0.14,
                                );

                                let sky_blue = Color32::from_rgb(56, 189, 248);
                                let border_idle = Color32::from_rgb(86, 178, 224);
                                let border_col = ui_kit::lerp_color(border_idle, sky_blue, fill_t);
                                let fill_col = ui_kit::with_alpha(sky_blue, fill_t);
                                let txt_idle = Color32::from_rgb(165, 224, 252);
                                let txt_col = ui_kit::lerp_color(
                                    txt_idle,
                                    Color32::from_rgb(6, 24, 34),
                                    fill_t,
                                );

                                let rt = RichText::new(&lbl)
                                    .monospace()
                                    .size(10.0_f32)
                                    .strong()
                                    .color(txt_col);
                                let galley = egui::WidgetText::from(rt).into_galley(
                                    ui,
                                    Some(egui::TextWrapMode::Extend),
                                    f32::INFINITY,
                                    egui::FontSelection::Default,
                                );
                                let badge_w = (galley.size().x + 14.0_f32).max(66.0_f32);
                                let (badge_rect, mut badge_resp) = ui.allocate_exact_size(
                                    Vec2::new(badge_w, 16.0_f32),
                                    if is_busy {
                                        egui::Sense::hover()
                                    } else {
                                        egui::Sense::click()
                                    },
                                );
                                let now_hov = !is_downloading && badge_resp.hovered();
                                if now_hov != prev_hov {
                                    ctx.data_mut(|d| d.insert_temp(badge_id, now_hov));
                                    ctx.request_repaint();
                                }

                                if ui.is_rect_visible(badge_rect) {
                                    let p = ui.painter();
                                    p.rect_filled(badge_rect, CornerRadius::same(2), fill_col);
                                    p.rect_stroke(
                                        badge_rect,
                                        CornerRadius::same(2),
                                        Stroke::new(1.0_f32, border_col),
                                        egui::StrokeKind::Inside,
                                    );
                                    let text_pos = egui::pos2(
                                        badge_rect.center().x - galley.size().x * 0.5,
                                        badge_rect.center().y - galley.size().y * 0.5,
                                    );
                                    p.galley(text_pos, galley, txt_col);
                                }

                                if !is_busy {
                                    badge_resp = badge_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                }
                                badge_resp = badge_resp.on_hover_text(tip);

                                if let Some(rel) = rel_opt {
                                    if badge_resp.clicked() {
                                        if rel.download_url.is_some() {
                                            let tag = rel.tag_name.clone();
                                            self.updater
                                                .download_and_apply_update(rel, Some(ctx.clone()));
                                            self.set_status(format!(
                                                "Pobieranie aktualizacji {tag} z GitHub Releases…"
                                            ));
                                        } else {
                                            ctx.open_url(egui::OpenUrl::new_tab(&rel.html_url));
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }

                        if let Some((hint_txt, alpha)) = ui_kit::current_hint_animated(ctx) {
                            ui.add_space(14.0_f32);
                            let hint_col = ui_kit::with_alpha(ACC_2, alpha * 0.95);
                            let max_hint_w = (ui.available_width() - 8.0).max(60.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(max_hint_w, 18.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(hint_txt)
                                                .monospace()
                                                .size(FS_SM)
                                                .color(hint_col),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        }
                    });
                });
            });
    }

    fn draw_left_panel(&mut self, ctx: &egui::Context) {
        if !self.left_panel_open {
            // Dyskretny pasek rozwinięcia lewego panelu przy lewej krawędzi
            let col_resp = egui::SidePanel::left("left_panel_collapsed")
                .exact_width(22.0)
                .resizable(false)
                .frame(Frame::NONE.fill(BG_2).stroke(Stroke::new(1.0_f32, LINE)))
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    if icon_btn(
                        ui,
                        "expand_left_sidebar",
                        Icon::ChevronRight,
                        20.0,
                        false,
                        true,
                        Some("Rozwiń lewy panel (Ctrl+B)"),
                    )
                    .clicked()
                    {
                        self.left_panel_open = true;
                    }
                });
            self.last_left_panel_rect = col_resp.response.rect;
            return;
        }

        let left_w = if self.nesting.mode_active {
            self.nest_left_panel_width.clamp(310.0, 520.0)
        } else {
            self.left_panel_width.clamp(310.0, 520.0)
        };
        let panel_resp = egui::SidePanel::left("left_panel")
            .exact_width(left_w)
            .min_width(left_w)
            .max_width(left_w)
            .resizable(false)
            .frame(Frame::NONE.fill(BG_1).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ui.set_width(left_w);
                ui.set_max_width(left_w);

                if self.nesting.mode_active {
                    let mut nest_q = std::mem::take(&mut self.nesting.search_query);
                    let msg_opt = self.nesting.draw_left_panel_contents(
                        ui,
                        left_w,
                        &mut self.panels,
                        &mut self.selected_idx,
                        &mut nest_q,
                        &self.cfg,
                    );
                    self.nesting.search_query = nest_q;
                    if let Some(msg) = msg_opt {
                        let is_exp = msg.starts_with("Zapisano")
                            || msg.starts_with("Wyeksportowano")
                            || msg.starts_with("Utworzono");
                        if is_exp {
                            self.set_export_status(msg, false);
                            self.push_disabled_ops_toast(ctx, false);
                        } else {
                            self.set_status(msg);
                        }
                    }
                    return;
                }

                let is_parts_stage = self.stage == AppStage::PartsCsv;

                // W trybie Wiertarki SCX: 3 zakładki (Formatki | Inspektor | Kod .scx).
                // W podglądzie DXF: 2 zakładki (Formatki | Inspektor — bez zakładki Kod .dxf).
                // W trybie Formatki: tylko jedna karta (bez Inspektora i Kodu SCX).
                if !is_parts_stage {
                    let is_dxf_mode = self.viewport.view_mode == ViewMode::Dxf2D;
                    if is_dxf_mode && self.drill_left_tab == DrillLeftTab::Code {
                        self.drill_left_tab = DrillLeftTab::Inspector;
                    }
                    let drill_list_cnt = self
                        .panels
                        .iter()
                        .filter(|p| {
                            p.should_export_scx(self.drill_include_nesting_emergency)
                                && !p.program.operations.is_empty()
                        })
                        .count();
                    let parts_lbl = format!("Formatki {drill_list_cnt}");
                    let insp_cnt: usize = self
                        .panels
                        .get(self.selected_idx)
                        .map(|loaded| {
                            if is_dxf_mode {
                                build_dxf_scene(&loaded.dxf_program, &self.cfg.to_dxf_options())
                                    .layers
                                    .len()
                            } else {
                                let conv_opts = self.cfg.to_convert_options();
                                let passes = build_scx_passes(&loaded.program, &conv_opts);
                                let pass_idx = self.active_scx_pass.min(passes.len().saturating_sub(1));
                                let prog = &passes[pass_idx].scx_program;
                                prog.operations.len() + prog.edges.active_count()
                            }
                        })
                        .unwrap_or(0);
                    let insp_lbl = if insp_cnt > 0 {
                        format!("Inspektor {insp_cnt}")
                    } else {
                        "Inspektor".to_string()
                    };

                    let (tabs_rect, _) =
                        ui.allocate_exact_size(Vec2::new(left_w, 34.0_f32), egui::Sense::hover());
                    ui.painter().rect_filled(tabs_rect, 0.0_f32, BG_2);
                    ui.painter().line_segment(
                        [tabs_rect.left_bottom(), tabs_rect.right_bottom()],
                        Stroke::new(1.0_f32, LINE),
                    );
                    let mut tab_defs: Vec<(&str, egui::Rect, &str, DrillLeftTab)> = Vec::new();
                    if is_dxf_mode {
                        let w_tab = (left_w / 2.0_f32).floor();
                        let r_parts =
                            egui::Rect::from_min_size(tabs_rect.left_top(), Vec2::new(w_tab, 34.0));
                        let r_insp = egui::Rect::from_min_max(
                            egui::pos2(tabs_rect.left() + w_tab, tabs_rect.top()),
                            tabs_rect.right_bottom(),
                        );
                        tab_defs.push(("drill_tab_parts", r_parts, parts_lbl.as_str(), DrillLeftTab::Parts));
                        tab_defs.push(("drill_tab_insp", r_insp, insp_lbl.as_str(), DrillLeftTab::Inspector));
                    } else {
                        let w_tab = (left_w / 3.0_f32).floor();
                        let r_parts =
                            egui::Rect::from_min_size(tabs_rect.left_top(), Vec2::new(w_tab, 34.0));
                        let r_insp = egui::Rect::from_min_size(
                            egui::pos2(tabs_rect.left() + w_tab, tabs_rect.top()),
                            Vec2::new(w_tab, 34.0),
                        );
                        let r_code = egui::Rect::from_min_max(
                            egui::pos2(tabs_rect.left() + w_tab * 2.0, tabs_rect.top()),
                            tabs_rect.right_bottom(),
                        );
                        tab_defs.push(("drill_tab_parts", r_parts, parts_lbl.as_str(), DrillLeftTab::Parts));
                        tab_defs.push(("drill_tab_insp", r_insp, insp_lbl.as_str(), DrillLeftTab::Inspector));
                        tab_defs.push(("drill_tab_code", r_code, "Kod .scx", DrillLeftTab::Code));
                    }
                    let mut active_ul = (tabs_rect.left(), tabs_rect.width());
                    for &(tab_id, tab_rect, lbl, tab_val) in &tab_defs {
                        let resp = ui.interact(tab_rect, egui::Id::new(tab_id), egui::Sense::click());
                        let active = self.drill_left_tab == tab_val;
                        if active {
                            active_ul = (tab_rect.left(), tab_rect.width());
                        }
                        if resp.hovered() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            if !active {
                                ui.painter().rect_filled(tab_rect, 0.0_f32, BG_3);
                            }
                        }
                        ui.painter().text(
                            tab_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            lbl,
                            egui::FontId::proportional(FS_MD),
                            if active {
                                Color32::WHITE
                            } else if resp.hovered() {
                                TX
                            } else {
                                TX_2
                            },
                        );
                        if resp.clicked() {
                            self.drill_left_tab = tab_val;
                            active_ul = (tab_rect.left(), tab_rect.width());
                        }
                    }
                    let (target_x, target_w) = active_ul;
                    let anim_x = ctx.animate_value_with_time(
                        egui::Id::new("drill_left_tab_ul_x"),
                        target_x,
                        0.16,
                    );
                    ui.painter().line_segment(
                        [
                            egui::pos2(anim_x + 1.0, tabs_rect.bottom() - 1.0),
                            egui::pos2(anim_x + target_w - 1.0, tabs_rect.bottom() - 1.0),
                        ],
                        Stroke::new(2.2_f32, ACC_2),
                    );

                    match self.drill_left_tab {
                        DrillLeftTab::Inspector => {
                            self.draw_drill_inspector_or_code_in_left(ui, false);
                            return;
                        }
                        DrillLeftTab::Code => {
                            self.draw_drill_inspector_or_code_in_left(ui, true);
                            return;
                        }
                        DrillLeftTab::Parts => {}
                    }
                }

                let csv_doc_search = self.csv_viewer.document();
                let drawer_dk_search = self.cfg.sticker_drawer_order_dk;
                let include_emerg = self.drill_include_nesting_emergency;
                let matching_indices: Vec<usize> = self
                    .panels
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| {
                        let matched_doc = self
                            .loaded_csv_groups
                            .iter()
                            .map(|g| &g.doc)
                            .find(|doc| {
                                match_panel_to_csv_doc(
                                    doc,
                                    &p.file_stem,
                                    &p.dxf_program,
                                    &p.program.edges,
                                )
                                .is_some()
                            })
                            .or(csv_doc_search);
                        if !panel_matches_search_query(
                            p,
                            matched_doc,
                            &self.search_query,
                            drawer_dk_search,
                        ) {
                            return false;
                        }
                        if is_parts_stage {
                            true
                        } else {
                            p.should_export_scx(include_emerg) && !p.program.operations.is_empty()
                        }
                    })
                    .map(|(i, _)| i)
                    .collect();
                let drill_cnt = self
                    .panels
                    .iter()
                    .filter(|p| p.effective_route() == MachiningRoute::DrillMachine)
                    .count();
                let nest_drill_cnt = self
                    .panels
                    .iter()
                    .filter(|p| p.effective_route() == MachiningRoute::NestingDrill)
                    .count();
                let cut_only_cnt = self
                    .panels
                    .iter()
                    .filter(|p| p.effective_route() == MachiningRoute::CutOnly)
                    .count();

                // Nagłówek i przełącznik awaryjny wyłącznie w trybie Wiertarki
                if !is_parts_stage {
                    panel_header(
                        ui,
                        "WIERTARKA SCX",
                        &format!(
                            "{}/{} · W:{drill_cnt} · N:{nest_drill_cnt} · R:{cut_only_cnt}",
                            matching_indices.len(),
                            self.panels.len(),
                        ),
                    );
                    Frame::NONE
                        .fill(if self.drill_include_nesting_emergency {
                            Color32::from_rgb(38, 30, 14)
                        } else {
                            Color32::from_rgb(20, 22, 25)
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if self.drill_include_nesting_emergency { WARN } else { LINE },
                        ))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let mut emerg = self.drill_include_nesting_emergency;
                            let emerg_col = if emerg { WARN } else { TX_2 };
                            let cb = ui.checkbox(
                                &mut emerg,
                                RichText::new(format!(
                                    "Awaryjnie: + Wiercenie Nesting ({nest_drill_cnt})"
                                ))
                                .size(10.5_f32)
                                .color(emerg_col),
                            );
                            if cb.on_hover_text(
                                "Tymczasowo włącza formatki „Wiercenie Nesting” (same pionowe otwory) do listy i eksportu .scx na wiertarkę Nanxing",
                            ).changed() {
                                self.drill_include_nesting_emergency = emerg;
                            }
                        });
                }

                // Zbuduj listę pozycji do wyrenderowania (w trybie Formatki z grupami per plik CSV)
                enum LeftListEntry {
                    CsvHeader {
                        grp_idx: usize,
                        title: String,
                        matched_cnt: usize,
                        total_rows: usize,
                        collapsed: bool,
                    },
                    UnmatchedHeader {
                        cnt: usize,
                        collapsed: bool,
                    },
                    EmptyCsvNote {
                        total_rows: usize,
                    },
                    Panel(usize),
                }

                let mut entries: Vec<LeftListEntry> = Vec::new();
                if is_parts_stage {
                    if !self.loaded_csv_groups.is_empty() {
                        let mut per_grp: Vec<Vec<usize>> =
                            vec![Vec::new(); self.loaded_csv_groups.len()];
                        let mut unmatched: Vec<usize> = Vec::new();
                        for &idx in &matching_indices {
                            let p = &self.panels[idx];
                            let found = self.loaded_csv_groups.iter().position(|g| {
                                match_panel_to_csv_doc(
                                    &g.doc,
                                    &p.file_stem,
                                    &p.dxf_program,
                                    &p.program.edges,
                                )
                                .is_some()
                            });
                            if let Some(gi) = found {
                                per_grp[gi].push(idx);
                            } else {
                                unmatched.push(idx);
                            }
                        }
                        for (gi, grp) in self.loaded_csv_groups.iter().enumerate() {
                            let key = grp.path.to_string_lossy().to_string();
                            let collapsed = self.collapsed_csv_groups.contains(&key);
                            entries.push(LeftListEntry::CsvHeader {
                                grp_idx: gi,
                                title: grp.filename.clone(),
                                matched_cnt: per_grp[gi].len(),
                                total_rows: grp.doc.rows.len(),
                                collapsed,
                            });
                            if !collapsed {
                                if per_grp[gi].is_empty() {
                                    entries.push(LeftListEntry::EmptyCsvNote {
                                        total_rows: grp.doc.rows.len(),
                                    });
                                } else {
                                    for &idx in &per_grp[gi] {
                                        entries.push(LeftListEntry::Panel(idx));
                                    }
                                }
                            }
                        }
                        if !unmatched.is_empty() {
                            let collapsed = self.collapsed_csv_groups.contains("__no_csv__");
                            entries.push(LeftListEntry::UnmatchedHeader {
                                cnt: unmatched.len(),
                                collapsed,
                            });
                            if !collapsed {
                                for idx in unmatched {
                                    entries.push(LeftListEntry::Panel(idx));
                                }
                            }
                        }
                    } else {
                        // Brak załadowanego CSV — zawsze pokaż nagłówek grupy „Bez CSV” u góry listy
                        let collapsed = self.collapsed_csv_groups.contains("__no_csv__");
                        entries.push(LeftListEntry::UnmatchedHeader {
                            cnt: matching_indices.len(),
                            collapsed,
                        });
                        if !collapsed {
                            for &idx in &matching_indices {
                                entries.push(LeftListEntry::Panel(idx));
                            }
                        }
                    }
                } else {
                    for idx in matching_indices {
                        entries.push(LeftListEntry::Panel(idx));
                    }
                }

                let exportable = self.exportable_count();
                let list_h = (ui.available_height() - 28.0).max(80.0);
                let mut toggle_csv_collapse: Option<String> = None;
                let mut remove_csv_grp_idx: Option<usize> = None;
                ScrollArea::vertical()
                    .id_salt("left_panels_scroll")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let row_outer_w = ui.available_width().min(left_w);
                        ui.set_max_width(row_outer_w);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                        if entries.is_empty() {
                            ui.add_space(24.0_f32);
                            ui.vertical_centered(|ui| {
                                let txt = if self.panels.is_empty() {
                                    "Brak wczytanych formatek"
                                } else {
                                    "Brak wyników"
                                };
                                ui.label(RichText::new(txt).color(TX_3));
                            });
                        }
                        let mut dual_pass_select: Option<(usize, usize)> = None;
                        let mut tile_flip_edge_order: Option<usize> = None;
                        let mut tile_cycle_route: Option<usize> = None;
                        for entry in entries {
                            let idx = match entry {
                                LeftListEntry::CsvHeader {
                                    grp_idx,
                                    title,
                                    matched_cnt,
                                    total_rows,
                                    collapsed,
                                } => {
                                    let meta = format!("{matched_cnt} form. · {total_rows} poz.");
                                    let (clicked_hdr, clicked_rm) = draw_csv_group_header(
                                        ui,
                                        ("csv_grp_hdr", grp_idx),
                                        &title,
                                        &meta,
                                        row_outer_w,
                                        collapsed,
                                        true,
                                    );
                                    if clicked_hdr {
                                        if let Some(g) = self.loaded_csv_groups.get(grp_idx) {
                                            toggle_csv_collapse =
                                                Some(g.path.to_string_lossy().to_string());
                                        }
                                    }
                                    if clicked_rm {
                                        remove_csv_grp_idx = Some(grp_idx);
                                    }
                                    continue;
                                }
                                LeftListEntry::UnmatchedHeader { cnt, collapsed } => {
                                    let meta = format!("{cnt} form.");
                                    let (clicked_hdr, _) = draw_csv_group_header(
                                        ui,
                                        ("csv_grp_hdr", usize::MAX),
                                        "Bez CSV",
                                        &meta,
                                        row_outer_w,
                                        collapsed,
                                        false,
                                    );
                                    if clicked_hdr {
                                        toggle_csv_collapse = Some("__no_csv__".to_string());
                                    }
                                    continue;
                                }
                                LeftListEntry::EmptyCsvNote { total_rows } => {
                                    Frame::NONE
                                        .fill(BG_1)
                                        .inner_margin(Margin::symmetric(26, 7))
                                        .show(ui, |ui| {
                                            ui.set_width((row_outer_w - 52.0).max(80.0));
                                            ui.label(
                                                RichText::new(format!(
                                                    "Brak dopasowanych STEP ({total_rows} wierszy w CSV)"
                                                ))
                                                .size(10.5_f32)
                                                .color(TX_3),
                                            );
                                        });
                                    continue;
                                }
                                LeftListEntry::Panel(i) => i,
                            };
                            let loaded = &self.panels[idx];
                            let prog = &loaded.program;
                            let is_sel = idx == self.selected_idx;
                            if is_parts_stage {
                                // ── Kafelek A3 (tryb Formatki): 1fr (tekst + oddzielona stopka) | 30 px (szyna 5 ikon) ──
                                const TILE_H: f32 = 114.0;
                                const FOOT_H: f32 = 28.0;
                                const RAIL_W: f32 = 30.0;
                                let (r, row_resp) = ui.allocate_exact_size(
                                    Vec2::new(row_outer_w, TILE_H),
                                    egui::Sense::click(),
                                );
                                let is_hov = ui.rect_contains_pointer(r);
                                let row_bg = if is_sel {
                                    BG_SEL
                                } else if is_hov {
                                    Color32::from_rgb(28, 31, 36)
                                } else {
                                    BG_1
                                };
                                let rail_rect = egui::Rect::from_min_max(
                                    egui::pos2((r.right() - RAIL_W).max(r.left() + 80.0), r.top()),
                                    r.right_bottom(),
                                );
                                let left_rect = egui::Rect::from_min_max(r.min, egui::pos2(rail_rect.left(), r.bottom()));
                                let foot_rect = egui::Rect::from_min_max(
                                    egui::pos2(left_rect.left(), left_rect.bottom() - FOOT_H),
                                    left_rect.right_bottom(),
                                );
                                let body_rect = egui::Rect::from_min_max(
                                    left_rect.min,
                                    egui::pos2(left_rect.right(), foot_rect.top()),
                                );

                                // Dane kafelka
                                let csv_m = self
                                    .match_panel_in_loaded_csvs(loaded)
                                    .map(|(_, m)| m);
                                let qty = loaded
                                    .csv_enrichment
                                    .qty
                                    .or_else(|| csv_m.as_ref().and_then(|m| m.csv_qty))
                                    .unwrap_or(1);
                                let part_code = loaded
                                    .csv_enrichment
                                    .code
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(tekton_core::step_csv_pairing::extract_part_code)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or_else(|| format!("#{:02}", idx + 1));
                                let mat_str = csv_m
                                    .as_ref()
                                    .map(|m| m.csv_material.trim())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("");
                                let tpls_t = tekton_core::edge_code::default_part_edge_templates(
                                    self.cfg.sticker_drawer_order_dk,
                                );
                                let has_edges = loaded.program.edges.active_count() > 0
                                    || loaded.dxf_program.outline.iter().any(|pt| pt.banded);
                                let ec_res = tekton_core::edge_code::format_edge_code_with_order(
                                    &loaded.file_stem,
                                    &loaded.dxf_program.outline,
                                    &loaded.program.edges,
                                    loaded.dxf_program.length,
                                    loaded.dxf_program.width,
                                    has_edges || loaded.csv_enrichment.edge_code.is_some(),
                                    &tpls_t,
                                    loaded.edge_order_override,
                                );
                                let edge_code_txt = loaded
                                    .csv_enrichment
                                    .edge_code
                                    .as_deref()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or(ec_res.code.as_str());
                                let has_alw = !loaded.edge_allowances.is_empty()
                                    || loaded.csv_enrichment.allowance.is_some();
                                let has_lst = !loaded.slant_strips.is_empty();
                                let has_bev = !loaded.edge_bevels.is_empty();
                                let has_face = loaded.surface_face
                                    != tekton_core::step_csv_pairing::SurfaceFace::None;

                                let mut sub_clicked = false;
                                if ui.is_rect_visible(r) {
                                    let p = ui.painter();
                                    p.rect_filled(r, 0.0_f32, row_bg);
                                    p.rect_filled(foot_rect, 0.0_f32, Color32::from_rgba_unmultiplied(12, 14, 17, 190));
                                    p.rect_filled(rail_rect, 0.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 56));
                                    p.line_segment([foot_rect.left_top(), foot_rect.right_top()], Stroke::new(1.0_f32, Color32::from_rgb(34, 38, 46)));
                                    p.line_segment([rail_rect.left_top(), rail_rect.left_bottom()], Stroke::new(1.0_f32, LINE));
                                    p.line_segment(
                                        [egui::pos2(r.left(), r.bottom() - 0.75), egui::pos2(r.right(), r.bottom() - 0.75)],
                                        Stroke::new(1.5_f32, Color32::from_rgb(50, 54, 58)),
                                    );
                                    if is_sel {
                                        p.rect_filled(
                                            egui::Rect::from_min_size(r.min, Vec2::new(3.0, TILE_H)),
                                            0.0_f32,
                                            ACC_2,
                                        );
                                    }

                                    // ── Wiersz 1: [Kod] Nazwa | [×N] (szary prostokąt zmniejszony o 1/5, bez marginesu w rogu) ──
                                    let row1_y = body_rect.top() + 24.0;
                                    let qty_txt = format!("×{qty}");
                                    let qty_g = p.layout_no_wrap(qty_txt, egui::FontId::monospace(11.5_f32), Color32::from_rgb(241, 245, 249));
                                    let qty_w = (qty_g.size().x + 14.0).max(36.0);
                                    let qty_rect = egui::Rect::from_min_size(
                                        egui::pos2(body_rect.right() - qty_w, body_rect.top()),
                                        Vec2::new(qty_w, 24.0),
                                    );
                                    p.rect_filled(qty_rect, 0.0_f32, Color32::from_rgb(30, 36, 44));
                                    p.line_segment([qty_rect.left_top(), qty_rect.left_bottom()], Stroke::new(1.0_f32, Color32::from_rgb(56, 64, 76)));
                                    p.line_segment([qty_rect.left_bottom(), qty_rect.right_bottom()], Stroke::new(1.0_f32, Color32::from_rgb(56, 64, 76)));
                                    p.galley(
                                        egui::pos2(qty_rect.center().x - qty_g.size().x * 0.5, qty_rect.center().y - qty_g.size().y * 0.5),
                                        qty_g,
                                        Color32::from_rgb(241, 245, 249),
                                    );

                                    let code_g = p.layout_no_wrap(part_code.clone(), egui::FontId::monospace(10.5_f32), TX_2);
                                    let code_w = code_g.size().x + 10.0;
                                    let code_rect = egui::Rect::from_min_size(
                                        egui::pos2(body_rect.left() + 10.0, row1_y - 9.0),
                                        Vec2::new(code_w, 18.0),
                                    );
                                    p.rect_filled(code_rect, 0.0_f32, Color32::from_rgb(28, 34, 42));
                                    p.rect_stroke(code_rect, 0.0_f32, Stroke::new(1.0_f32, Color32::from_rgb(50, 58, 70)), egui::StrokeKind::Inside);
                                    p.galley(
                                        egui::pos2(code_rect.center().x - code_g.size().x * 0.5, code_rect.center().y - code_g.size().y * 0.5),
                                        code_g,
                                        TX_2,
                                    );

                                    let name_left = code_rect.right() + 6.0;
                                    let name_right = (qty_rect.left() - 6.0).max(name_left + 12.0);
                                    let name_clip = p.with_clip_rect(egui::Rect::from_min_max(
                                        egui::pos2(name_left, body_rect.top()),
                                        egui::pos2(name_right, row1_y + 11.0),
                                    ));
                                    let nm_g = name_clip.layout_no_wrap(
                                        prog.name.clone(),
                                        egui::FontId::monospace(11.5_f32),
                                        Color32::from_rgb(226, 232, 240),
                                    );
                                    name_clip.galley(
                                        egui::pos2(name_left, row1_y - nm_g.size().y * 0.5),
                                        nm_g,
                                        Color32::from_rgb(226, 232, 240),
                                    );

                                    // ── Wiersz 2: Wymiar · Materiał ──
                                    let row2_y = body_rect.top() + 56.0;
                                    let dim_txt = format!(
                                        "{}×{}×{}",
                                        format_num(prog.length),
                                        format_num(prog.width),
                                        format_num(prog.thickness),
                                    );
                                    let row2_clip = p.with_clip_rect(egui::Rect::from_min_max(
                                        egui::pos2(body_rect.left() + 10.0, row2_y - 10.0),
                                        egui::pos2(body_rect.right() - 8.0, row2_y + 10.0),
                                    ));
                                    let dg = row2_clip.layout_no_wrap(dim_txt, egui::FontId::monospace(11.0_f32), TX_2);
                                    let mut rx2 = body_rect.left() + 10.0;
                                    row2_clip.galley(egui::pos2(rx2, row2_y - dg.size().y * 0.5), dg.clone(), TX_2);
                                    rx2 += dg.size().x + 6.0;
                                    if !mat_str.is_empty() {
                                        let mg = row2_clip.layout_no_wrap(
                                            format!("·  {mat_str}"),
                                            egui::FontId::proportional(11.0_f32),
                                            Color32::from_rgb(198, 208, 220),
                                        );
                                        row2_clip.galley(
                                            egui::pos2(rx2, row2_y - mg.size().y * 0.5),
                                            mg,
                                            Color32::from_rgb(198, 208, 220),
                                        );
                                    }

                                    // ── Stopka: [2K2D] [W/N/R] [CSV]  ...  +10/+15 · ∠+45° · LST · AKR (równe marginesy góra/dół) ──
                                    let mut fx = foot_rect.left() + 10.0;
                                    let fcy = ((foot_rect.top() + 1.0 + foot_rect.bottom() - 1.5) * 0.5).round();
                                    let fh = 18.0_f32;

                                    // Chip 2K2D / 2D2K (biały, klikalny)
                                    let ec_empty = edge_code_txt == "0D0K" || edge_code_txt == "BRAK";
                                    let (ec_bg, ec_bd, ec_fg) = if ec_empty {
                                        (Color32::from_rgb(24, 27, 32), Color32::from_rgb(46, 51, 60), TX_3)
                                    } else {
                                        (
                                            Color32::from_rgb(32, 36, 42),
                                            Color32::from_rgba_unmultiplied(245, 248, 252, 145),
                                            Color32::from_rgb(245, 248, 252),
                                        )
                                    };
                                    let ec_g = p.layout_no_wrap(edge_code_txt.to_string(), egui::FontId::monospace(10.5_f32), ec_fg);
                                    let ec_rect = egui::Rect::from_min_size(
                                        egui::pos2(fx, fcy - fh * 0.5),
                                        Vec2::new(ec_g.size().x + 10.0, fh),
                                    );
                                    let ec_resp = ui
                                        .interact(ec_rect, egui::Id::new(("tile_ec", idx)), egui::Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text("Kod obrzeży · kliknij, aby przełączyć nakładanie (2K2D ↔ 2D2K)");
                                    p.rect_filled(ec_rect, 0.0_f32, if ec_resp.hovered() { ec_bg.linear_multiply(1.25) } else { ec_bg });
                                    p.rect_stroke(ec_rect, 0.0_f32, Stroke::new(1.0_f32, ec_bd), egui::StrokeKind::Inside);
                                    p.galley(
                                        egui::pos2(ec_rect.center().x - ec_g.size().x * 0.5, ec_rect.center().y - ec_g.size().y * 0.5),
                                        ec_g,
                                        ec_fg,
                                    );
                                    if ec_resp.clicked() {
                                        tile_flip_edge_order = Some(idx);
                                        sub_clicked = true;
                                    }
                                    fx = ec_rect.right() + 5.0;

                                    // Chip trasy (W / N / R — Rozkrój w kolorze czerwono-koralowym!)
                                    let route = loaded.effective_route();
                                    let (rt_lbl, rt_bg, rt_bd, rt_fg) = match route {
                                        MachiningRoute::DrillMachine => (
                                            if loaded.route_override.is_some() { "W*" } else { "W" },
                                            Color32::from_rgb(56, 38, 12),
                                            Color32::from_rgb(180, 83, 9),
                                            Color32::from_rgb(252, 211, 77),
                                        ),
                                        MachiningRoute::NestingDrill => (
                                            if loaded.route_override.is_some() { "N*" } else { "N" },
                                            Color32::from_rgb(13, 42, 44),
                                            Color32::from_rgb(15, 118, 110),
                                            Color32::from_rgb(94, 234, 212),
                                        ),
                                        MachiningRoute::CutOnly => (
                                            if loaded.route_override.is_some() { "R*" } else { "R" },
                                            Color32::from_rgb(62, 22, 28),
                                            Color32::from_rgb(225, 68, 88),
                                            Color32::from_rgb(253, 148, 160),
                                        ),
                                    };
                                    let rt_g = p.layout_no_wrap(rt_lbl.to_string(), egui::FontId::monospace(10.0_f32), rt_fg);
                                    let rt_rect = egui::Rect::from_min_size(
                                        egui::pos2(fx, fcy - fh * 0.5),
                                        Vec2::new((rt_g.size().x + 10.0).max(18.0), fh),
                                    );
                                    let rt_resp = ui
                                        .interact(rt_rect, egui::Id::new(("tile_rt", idx)), egui::Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text("Trasa formatki (W=Wiertarka, N=Nesting, R=Rozkrój) · kliknij, aby zmienić");
                                    p.rect_filled(rt_rect, 0.0_f32, if rt_resp.hovered() { rt_bg.linear_multiply(1.25) } else { rt_bg });
                                    p.rect_stroke(rt_rect, 0.0_f32, Stroke::new(1.0_f32, rt_bd), egui::StrokeKind::Inside);
                                    p.galley(
                                        egui::pos2(rt_rect.center().x - rt_g.size().x * 0.5, rt_rect.center().y - rt_g.size().y * 0.5),
                                        rt_g,
                                        rt_fg,
                                    );
                                    if rt_resp.clicked() {
                                        tile_cycle_route = Some(idx);
                                        sub_clicked = true;
                                    }
                                    fx = rt_rect.right() + 5.0;

                                    // Chip CSV ze zmiennym kolorem (zielony=OK, żółty=rozbieżność, szary=brak)
                                    if self.csv_viewer.document().is_some() {
                                        let (c_lbl, c_bg, c_bd, c_fg) = match csv_m.as_ref() {
                                            Some(m) if m.has_any_mismatch() => (
                                                "CSV!",
                                                Color32::from_rgb(58, 36, 12),
                                                Color32::from_rgb(202, 138, 4),
                                                Color32::from_rgb(253, 224, 71),
                                            ),
                                            Some(_) => (
                                                "CSV",
                                                Color32::from_rgb(14, 40, 26),
                                                Color32::from_rgb(34, 197, 94),
                                                Color32::from_rgb(134, 239, 172),
                                            ),
                                            None => (
                                                "CSV",
                                                Color32::from_rgb(27, 30, 35),
                                                Color32::from_rgb(58, 64, 74),
                                                TX_3,
                                            ),
                                        };
                                        let cg = p.layout_no_wrap(c_lbl.to_string(), egui::FontId::monospace(9.5_f32), c_fg);
                                        let c_rect = egui::Rect::from_min_size(
                                            egui::pos2(fx, fcy - fh * 0.5),
                                            Vec2::new(cg.size().x + 8.0, fh),
                                        );
                                        p.rect_filled(c_rect, 0.0_f32, c_bg);
                                        p.rect_stroke(c_rect, 0.0_f32, Stroke::new(1.0_f32, c_bd), egui::StrokeKind::Inside);
                                        p.galley(
                                            egui::pos2(c_rect.center().x - cg.size().x * 0.5, c_rect.center().y - cg.size().y * 0.5),
                                            cg,
                                            c_fg,
                                        );
                                        fx = c_rect.right() + 6.0;
                                    }

                                    // Prawa strona stopki (Wariant M1): +10/+15 · 2×∠45° · LST · AKR
                                    let mut right_items: Vec<(String, Color32)> = Vec::new();
                                    let alw_n = loaded.edge_allowances.len();
                                    if alw_n == 1 {
                                        right_items.push((
                                            format!("+{}", format_num(loaded.edge_allowances[0].amount_mm)),
                                            Color32::from_rgb(192, 132, 252),
                                        ));
                                    } else if alw_n == 2 {
                                        let a0 = loaded.edge_allowances[0].amount_mm;
                                        let a1 = loaded.edge_allowances[1].amount_mm;
                                        let txt = if (a0 - a1).abs() < 0.05 {
                                            format!("2×+{}", format_num(a0))
                                        } else {
                                            format!("+{}/+{}", format_num(a0), format_num(a1))
                                        };
                                        right_items.push((txt, Color32::from_rgb(192, 132, 252)));
                                    } else if alw_n >= 3 {
                                        let a0 = loaded.edge_allowances[0].amount_mm;
                                        let all_same = loaded.edge_allowances.iter().all(|x| (x.amount_mm - a0).abs() < 0.05);
                                        let txt = if all_same {
                                            format!("{alw_n}×+{}", format_num(a0))
                                        } else {
                                            format!("NAD×{alw_n}")
                                        };
                                        right_items.push((txt, Color32::from_rgb(192, 132, 252)));
                                    } else if loaded.csv_enrichment.allowance.is_some() {
                                        right_items.push(("NAD".to_string(), Color32::from_rgb(192, 132, 252)));
                                    }

                                    let fmt_bev = |b: &tekton_core::step_csv_pairing::EdgeBevel| -> String {
                                        let s = if b.positive { "+" } else { "−" };
                                        format!("{s}{}°", format_num(b.angle_deg))
                                    };
                                    let bev_n = loaded.edge_bevels.len();
                                    if bev_n == 1 {
                                        right_items.push((
                                            format!("∠{}", fmt_bev(&loaded.edge_bevels[0])),
                                            Color32::from_rgb(245, 158, 11),
                                        ));
                                    } else if bev_n == 2 {
                                        let b0 = &loaded.edge_bevels[0];
                                        let b1 = &loaded.edge_bevels[1];
                                        let same = b0.positive == b1.positive && (b0.angle_deg - b1.angle_deg).abs() < 0.1;
                                        let txt = if same {
                                            format!("2×∠{}", fmt_bev(b0))
                                        } else {
                                            format!("∠{}/{}", fmt_bev(b0), fmt_bev(b1))
                                        };
                                        right_items.push((txt, Color32::from_rgb(245, 158, 11)));
                                    } else if bev_n >= 3 {
                                        right_items.push((format!("∠×{bev_n}"), Color32::from_rgb(245, 158, 11)));
                                    }

                                    let lst_n = loaded.slant_strips.len();
                                    if lst_n == 1 {
                                        right_items.push(("LST".to_string(), Color32::from_rgb(0x9a, 0xa7, 0xb2)));
                                    } else if lst_n > 1 {
                                        right_items.push((format!("LST×{lst_n}"), Color32::from_rgb(0x9a, 0xa7, 0xb2)));
                                    }

                                    if has_face {
                                        right_items.push(("AKR".to_string(), Color32::from_rgb(56, 189, 248)));
                                    }
                                    let mut rx_end = foot_rect.right() - 8.0;
                                    for (ri_i, (txt, col)) in right_items.iter().rev().enumerate() {
                                        if ri_i > 0 {
                                            let sep_g = p.layout_no_wrap("·".to_string(), egui::FontId::monospace(10.0_f32), Color32::from_rgb(59, 66, 77));
                                            if rx_end - sep_g.size().x - 4.0 > fx {
                                                rx_end -= sep_g.size().x + 4.0;
                                                p.galley(egui::pos2(rx_end, fcy - sep_g.size().y * 0.5), sep_g, Color32::from_rgb(59, 66, 77));
                                                rx_end -= 4.0;
                                            }
                                        }
                                        let tg = p.layout_no_wrap(txt.clone(), egui::FontId::monospace(10.0_f32), *col);
                                        if rx_end - tg.size().x >= fx {
                                            rx_end -= tg.size().x;
                                            p.galley(egui::pos2(rx_end, fcy - tg.size().y * 0.5), tg, *col);
                                        }
                                    }

                                    // ── Prawa pionowa szyna 5 ikon aktywności narzędzi (30 px, bez hovera, równe marginesy góra/dół) ──
                                    const RAIL_PAD_Y: f32 = 6.0;
                                    let rail_inner_top = rail_rect.top() + RAIL_PAD_Y;
                                    let rail_inner_h = (rail_rect.height() - 1.5 - RAIL_PAD_Y * 2.0).max(50.0);
                                    let slot_h = rail_inner_h / 5.0;
                                    let rail_specs: [(bool, Color32); 5] = [
                                        (has_edges, Color32::from_rgb(245, 248, 252)),
                                        (has_alw, Color32::from_rgb(192, 132, 252)),
                                        (has_lst, Color32::from_rgb(0x9a, 0xa7, 0xb2)),
                                        (has_bev, Color32::from_rgb(245, 158, 11)),
                                        (has_face, Color32::from_rgb(56, 189, 248)),
                                    ];
                                    for (si, (active_on, col)) in rail_specs.into_iter().enumerate() {
                                        let sr = egui::Rect::from_min_size(
                                            egui::pos2(rail_rect.left(), rail_inner_top + (si as f32) * slot_h),
                                            Vec2::new(RAIL_W, slot_h),
                                        );
                                        let ic = if active_on {
                                            col
                                        } else {
                                            Color32::from_rgb(54, 59, 68)
                                        };
                                        draw_parts_tile_rail_icon(p, sr.center(), si, ic);
                                    }
                                }

                                if row_resp.hovered() {
                                    ui_kit::set_hint(ctx, "Klik: wybierz formatkę · PPM: menu formatki");
                                }
                                if row_resp.secondary_clicked() {
                                    self.selected_idx = idx;
                                    self.left_panel_ppm = row_resp.interact_pointer_pos().map(|pos| (idx, pos));
                                } else if !sub_clicked && row_resp.clicked() {
                                    self.selected_idx = idx;
                                    self.active_scx_pass = 0;
                                    self.selection = None;
                                    self.viewport.reset_camera();
                                }
                                continue;
                            }

                            // ── Tryb Wiertarka SCX: czysty kafelek bez materiału/ostrzeżeń/pomijania + połączone sekcje _STR2 ──
                            let conv_opts = self.cfg.to_convert_options();
                            let passes = build_scx_passes(prog, &conv_opts);
                            let xf_chip = format_transforms_chip(&loaded.user_transforms);
                            let part_code = loaded
                                .csv_enrichment
                                .code
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(tekton_core::step_csv_pairing::extract_part_code)
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| format!("#{:02}", idx + 1));
                            let edge_code_txt =
                                panel_edge_code_display(loaded, self.cfg.sticker_drawer_order_dk);
                            let route = loaded.effective_route();
                            let (rt_lbl, rt_bg, rt_bd, rt_fg) = match route {
                                MachiningRoute::DrillMachine => (
                                    if loaded.route_override.is_some() { "W*" } else { "W" },
                                    Color32::from_rgb(56, 38, 12),
                                    Color32::from_rgb(180, 83, 9),
                                    Color32::from_rgb(252, 211, 77),
                                ),
                                MachiningRoute::NestingDrill => (
                                    if loaded.route_override.is_some() { "N*" } else { "N" },
                                    Color32::from_rgb(13, 42, 44),
                                    Color32::from_rgb(15, 118, 110),
                                    Color32::from_rgb(94, 234, 212),
                                ),
                                MachiningRoute::CutOnly => (
                                    if loaded.route_override.is_some() { "R*" } else { "R" },
                                    Color32::from_rgb(62, 22, 28),
                                    Color32::from_rgb(225, 68, 88),
                                    Color32::from_rgb(253, 148, 160),
                                ),
                            };
                            let ec_empty = edge_code_txt == "0D0K" || edge_code_txt == "BRAK";
                            let (ec_bg, ec_bd, ec_fg) = if ec_empty {
                                (Color32::from_rgb(24, 27, 32), Color32::from_rgb(46, 51, 60), TX_3)
                            } else {
                                (
                                    Color32::from_rgb(32, 36, 42),
                                    Color32::from_rgba_unmultiplied(245, 248, 252, 145),
                                    Color32::from_rgb(245, 248, 252),
                                )
                            };

                            if passes.len() <= 1 {
                                let row_bg = if is_sel { BG_SEL } else { BG_1 };
                                let inner_w = (row_outer_w - 20.0_f32).max(160.0_f32);
                                let faces_lbl = drill_faces_summary(&prog.operations);
                                let aggs = drill_aggregates(
                                    &prog.operations,
                                    self.cfg.saw_blade_thickness,
                                    self.cfg.max_saw_groove_width,
                                );

                                let resp = Frame::NONE
                                    .fill(row_bg)
                                    .show(ui, |ui| {
                                        ui.set_width(row_outer_w);
                                        ui.set_max_width(row_outer_w);
                                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                                        Frame::NONE
                                            .inner_margin(Margin::symmetric(10, 8))
                                            .show(ui, |ui| {
                                                ui.set_width(inner_w);
                                                ui.set_max_width(inner_w);
                                                ui.spacing_mut().item_spacing.y = 4.0_f32;

                                                // Wiersz 1: [Kod] Nazwa (pełna szerokość, bez narożnika ilości SCX)
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0_f32;
                                                    draw_drill_chip_ui(
                                                        ui,
                                                        &part_code,
                                                        Color32::from_rgb(28, 34, 42),
                                                        Color32::from_rgb(50, 58, 70),
                                                        TX_2,
                                                    );
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&prog.name)
                                                                .monospace()
                                                                .size(11.5_f32)
                                                                .color(Color32::from_rgb(226, 232, 240)),
                                                        )
                                                        .truncate(),
                                                    );
                                                });

                                                // Wiersz 2: Wymiar SCX przy łapach (X×Y×T) · Obrabiane ściany
                                                ui.horizontal(|ui| {
                                                    let dim_txt = format!(
                                                        "{}×{}×{} mm",
                                                        format_num(prog.length),
                                                        format_num(prog.width),
                                                        format_num(prog.thickness),
                                                    );
                                                    ui.label(
                                                        RichText::new(dim_txt)
                                                            .monospace()
                                                            .size(11.0_f32)
                                                            .color(TX_2),
                                                    );
                                                    if !faces_lbl.is_empty() {
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(egui::Align::Center),
                                                            |ui| {
                                                                ui.label(
                                                                    RichText::new(&faces_lbl)
                                                                        .monospace()
                                                                        .size(10.5_f32)
                                                                        .color(TX_3),
                                                                );
                                                            },
                                                        );
                                                    }
                                                });

                                                // Wiersz 3: Status orientacji (Bazowa / Auto-obrót / Ręcznie)
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0_f32;
                                                    let (ori_col, ori_txt) = if let Some(ref xf_txt) = xf_chip {
                                                        (ACC_2, format!("● Ręcznie: {xf_txt}"))
                                                    } else if loaded.auto_z_rot_steps > 0 {
                                                        (WARN, "● Auto-obrót (łapy) · F5".to_string())
                                                    } else if prog.flipped_top_bottom {
                                                        (ACC_2, "● Auto F6→F5 (F5 u góry)".to_string())
                                                    } else {
                                                        (OK, "● Orientacja bazowa · F5".to_string())
                                                    };
                                                    ui.label(
                                                        RichText::new(ori_txt)
                                                            .size(10.5_f32)
                                                            .color(ori_col),
                                                    );
                                                });
                                            });

                                        // Stopka statusowa: Trasa · Obrzeża · Wymagane agregaty maszyny
                                        Frame::NONE
                                            .fill(Color32::from_rgba_unmultiplied(12, 14, 17, 190))
                                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 38, 46)))
                                            .inner_margin(Margin::symmetric(10, 5))
                                            .show(ui, |ui| {
                                                ui.set_width(inner_w);
                                                ui.set_max_width(inner_w);
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                                                    draw_drill_chip_ui(ui, rt_lbl, rt_bg, rt_bd, rt_fg);
                                                    draw_drill_chip_ui(ui, &edge_code_txt, ec_bg, ec_bd, ec_fg);
                                                    for (lbl, bg, bd, fg) in &aggs {
                                                        draw_drill_chip_ui(ui, lbl, *bg, *bd, *fg);
                                                    }
                                                });
                                            });
                                    })
                                    .response;

                                let r = resp.rect;
                                if ui.is_rect_visible(r) {
                                    if is_sel {
                                        ui.painter().rect_filled(
                                            egui::Rect::from_min_size(r.min, Vec2::new(3.0, r.height())),
                                            0.0_f32,
                                            ACC_2,
                                        );
                                    }
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(r.left(), r.bottom() - 0.75),
                                            egui::pos2(r.right(), r.bottom() - 0.75),
                                        ],
                                        Stroke::new(1.5_f32, Color32::from_rgb(50, 54, 58)),
                                    );
                                }

                                let row_click = resp.interact(egui::Sense::click());
                                if row_click.hovered() {
                                    ui_kit::set_hint(
                                        ctx,
                                        "Klik: wybierz formatkę · PPM: obrót, F5/F6 i szybki zapis",
                                    );
                                }
                                if row_click.secondary_clicked() {
                                    self.selected_idx = idx;
                                    self.active_scx_pass = 0;
                                    self.left_panel_ppm =
                                        row_click.interact_pointer_pos().map(|pos| (idx, pos));
                                } else if row_click.clicked() {
                                    self.selected_idx = idx;
                                    self.active_scx_pass = 0;
                                    self.selection = None;
                                    self.viewport.reset_camera();
                                }
                            } else {
                                // Kombinacja A + B dla podwójnego SCX (_1 + _STR2):
                                // Wspólny nagłówek [Kod] Nazwa + wymiar + trasa/obrzeże,
                                // a pod nim dwie wyższe sekcje odsunięte od lewej (bez dodatkowych znaczników po lewej)
                                let card_bg = if is_sel {
                                    Color32::from_rgb(20, 25, 31)
                                } else {
                                    BG_1
                                };
                                let inner_w = (row_outer_w - 20.0_f32).max(160.0_f32);
                                let xf_prefix = xf_chip
                                    .as_ref()
                                    .map(|x| format!("{x} · "))
                                    .unwrap_or_default();

                                let mut clicked_pass: Option<usize> = None;
                                let mut ppm_pos: Option<egui::Pos2> = None;
                                let mut hovered_any = false;

                                let card_resp = Frame::NONE
                                    .fill(card_bg)
                                    .show(ui, |ui| {
                                        ui.set_width(row_outer_w);
                                        ui.set_max_width(row_outer_w);
                                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                                        // Wspólny nagłówek formatki
                                        let hdr_resp = Frame::NONE
                                            .inner_margin(Margin::symmetric(10, 7))
                                            .show(ui, |ui| {
                                                ui.set_width(inner_w);
                                                ui.set_max_width(inner_w);
                                                ui.spacing_mut().item_spacing.y = 4.0_f32;

                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0_f32;
                                                    draw_drill_chip_ui(
                                                        ui,
                                                        &part_code,
                                                        Color32::from_rgb(28, 34, 42),
                                                        Color32::from_rgb(50, 58, 70),
                                                        TX_2,
                                                    );
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&prog.name)
                                                                .monospace()
                                                                .size(11.5_f32)
                                                                .color(Color32::from_rgb(226, 232, 240)),
                                                        )
                                                        .truncate(),
                                                    );
                                                });

                                                ui.horizontal(|ui| {
                                                    let dim_txt = format!(
                                                        "{}×{}×{} mm",
                                                        format_num(prog.length),
                                                        format_num(prog.width),
                                                        format_num(prog.thickness),
                                                    );
                                                    ui.label(
                                                        RichText::new(dim_txt)
                                                            .monospace()
                                                            .size(11.0_f32)
                                                            .color(TX_2),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.x = 5.0_f32;
                                                            draw_drill_chip_ui(ui, rt_lbl, rt_bg, rt_bd, rt_fg);
                                                            draw_drill_chip_ui(ui, &edge_code_txt, ec_bg, ec_bd, ec_fg);
                                                        },
                                                    );
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());

                                        if hdr_resp.hovered() {
                                            hovered_any = true;
                                        }
                                        if hdr_resp.secondary_clicked() {
                                            ppm_pos = hdr_resp.interact_pointer_pos();
                                        } else if hdr_resp.clicked() {
                                            clicked_pass = Some(0);
                                        }

                                        // Dwie wyższe sekcje odsunięte od lewej krawędzi (left = 22 px),
                                        // bez żadnych dodatkowych znaczników po lewej stronie
                                        const INDENT_L: f32 = 22.0;
                                        const PAD_R: f32 = 8.0;
                                        let box_w = (row_outer_w - INDENT_L - PAD_R).max(140.0);
                                        let sec_inner_w = (box_w - 20.0).max(110.0);

                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                                            ui.add_space(INDENT_L);
                                            Frame::NONE
                                                .fill(Color32::from_rgb(16, 18, 21))
                                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 47, 56)))
                                                .show(ui, |ui| {
                                                    ui.set_width(box_w);
                                                    ui.set_max_width(box_w);
                                                    ui.spacing_mut().item_spacing = Vec2::ZERO;

                                                    for (pass_i, pass) in passes.iter().take(2).enumerate() {
                                                        if pass_i > 0 {
                                                            let (sep_r, _) = ui.allocate_exact_size(
                                                                Vec2::new(box_w, 1.0_f32),
                                                                egui::Sense::hover(),
                                                            );
                                                            ui.painter().rect_filled(
                                                                sep_r,
                                                                0.0_f32,
                                                                Color32::from_rgb(37, 42, 50),
                                                            );
                                                        }

                                                        let pass_sel = is_sel && self.active_scx_pass == pass_i;
                                                        let sec_bg = if pass_sel {
                                                            Color32::from_rgb(17, 37, 48)
                                                        } else {
                                                            Color32::from_rgb(16, 18, 21)
                                                        };
                                                        let pass_fname = format!("{}{}.scx", loaded.file_stem, pass.file_suffix);
                                                        let (side_txt, side_bg, side_bd, side_fg) = if pass.is_second_side_pass {
                                                            (
                                                                "Odwrócona F6",
                                                                Color32::from_rgb(12, 58, 73),
                                                                ACC_2,
                                                                Color32::from_rgb(196, 236, 248),
                                                            )
                                                        } else {
                                                            (
                                                                "Strona F5",
                                                                Color32::from_rgb(16, 38, 24),
                                                                Color32::from_rgb(56, 118, 70),
                                                                OK,
                                                            )
                                                        };
                                                        let pass_aggs = drill_aggregates(
                                                            &pass.scx_program.operations,
                                                            self.cfg.saw_blade_thickness,
                                                            self.cfg.max_saw_groove_width,
                                                        );
                                                        let aggs_txt: String = pass_aggs
                                                            .iter()
                                                            .map(|(l, _, _, _)| *l)
                                                            .collect::<Vec<_>>()
                                                            .join(" · ");
                                                        let desc_txt = if pass.is_second_side_pass {
                                                            if aggs_txt.is_empty() {
                                                                "Przełóż wokół długiej krawędzi".to_string()
                                                            } else {
                                                                format!("Przełóż wokół długiej · {aggs_txt}")
                                                            }
                                                        } else if aggs_txt.is_empty() {
                                                            format!("{xf_prefix}Przebieg główny")
                                                        } else {
                                                            format!("{xf_prefix}{aggs_txt}")
                                                        };
                                                        let faces_pass = drill_faces_summary(&pass.scx_program.operations);
                                                        let right_sub = if faces_pass.is_empty() {
                                                            format!("{}/{}", pass_i + 1, passes.len().min(2))
                                                        } else {
                                                            format!("{faces_pass} · {}/{}", pass_i + 1, passes.len().min(2))
                                                        };

                                                        let sec_resp = Frame::NONE
                                                            .fill(sec_bg)
                                                            .inner_margin(Margin::symmetric(10, 8))
                                                            .show(ui, |ui| {
                                                                ui.set_width(sec_inner_w);
                                                                ui.set_max_width(sec_inner_w);
                                                                ui.spacing_mut().item_spacing.y = 4.0_f32;

                                                                ui.horizontal(|ui| {
                                                                    ui.with_layout(
                                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                                        |ui| {
                                                                            draw_drill_chip_ui(
                                                                                ui,
                                                                                side_txt,
                                                                                side_bg,
                                                                                side_bd,
                                                                                side_fg,
                                                                            );
                                                                            ui.add_space(6.0_f32);
                                                                            ui.with_layout(
                                                                                egui::Layout::left_to_right(egui::Align::Center),
                                                                                |ui| {
                                                                                    ui.add(
                                                                                        egui::Label::new(
                                                                                            RichText::new(&pass_fname)
                                                                                                .monospace()
                                                                                                .size(11.0_f32)
                                                                                                .color(if pass.is_second_side_pass {
                                                                                                    Color32::from_rgb(252, 211, 77)
                                                                                                } else {
                                                                                                    TX
                                                                                                }),
                                                                                        )
                                                                                        .truncate(),
                                                                                    );
                                                                                },
                                                                            );
                                                                        },
                                                                    );
                                                                });

                                                                ui.horizontal(|ui| {
                                                                    ui.with_layout(
                                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                                        |ui| {
                                                                            ui.label(
                                                                                RichText::new(&right_sub)
                                                                                    .monospace()
                                                                                    .size(10.0_f32)
                                                                                    .color(TX_3),
                                                                            );
                                                                            ui.add_space(6.0_f32);
                                                                            ui.with_layout(
                                                                                egui::Layout::left_to_right(egui::Align::Center),
                                                                                |ui| {
                                                                                    ui.add(
                                                                                        egui::Label::new(
                                                                                            RichText::new(&desc_txt)
                                                                                                .size(10.5_f32)
                                                                                                .color(TX_2),
                                                                                        )
                                                                                        .truncate(),
                                                                                    );
                                                                                },
                                                                            );
                                                                        },
                                                                    );
                                                                });
                                                            })
                                                            .response;

                                                        let sr = sec_resp.rect;
                                                        if pass_sel && ui.is_rect_visible(sr) {
                                                            ui.painter().rect_filled(
                                                                egui::Rect::from_min_size(sr.min, Vec2::new(2.0, sr.height())),
                                                                0.0_f32,
                                                                ACC_2,
                                                            );
                                                        }
                                                        let sec_click = sec_resp.interact(egui::Sense::click());
                                                        if sec_click.hovered() {
                                                            hovered_any = true;
                                                        }
                                                        if sec_click.secondary_clicked() {
                                                            ppm_pos = sec_click.interact_pointer_pos();
                                                            clicked_pass = Some(pass_i);
                                                        } else if sec_click.clicked() {
                                                            clicked_pass = Some(pass_i);
                                                        }
                                                    }
                                                });
                                        });
                                        ui.add_space(8.0_f32);
                                    })
                                    .response;

                                let cr = card_resp.rect;
                                if ui.is_rect_visible(cr) {
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(cr.left(), cr.bottom() - 0.75),
                                            egui::pos2(cr.right(), cr.bottom() - 0.75),
                                        ],
                                        Stroke::new(1.5_f32, Color32::from_rgb(50, 54, 58)),
                                    );
                                }
                                if hovered_any {
                                    ui_kit::set_hint(
                                        ctx,
                                        "Klik: wybierz przebieg (.scx lub _STR2) · PPM: obrót, F5/F6 i szybki zapis",
                                    );
                                }
                                if let Some(pos) = ppm_pos {
                                    self.selected_idx = idx;
                                    self.active_scx_pass = clicked_pass.unwrap_or(0);
                                    self.left_panel_ppm = Some((idx, pos));
                                } else if let Some(pi) = clicked_pass {
                                    dual_pass_select = Some((idx, pi));
                                }
                            }
                        }

                        if let Some((sel_i, pass_i)) = dual_pass_select {
                            let changed_panel = self.selected_idx != sel_i;
                            self.selected_idx = sel_i;
                            self.active_scx_pass = pass_i;
                            self.selection = None;
                            if changed_panel {
                                self.viewport.reset_camera();
                            }
                        }
                        if let Some(e_idx) = tile_flip_edge_order {
                            self.push_undo("kolejność obrzeży 2D2K");
                            let drawer_dk = self.cfg.sticker_drawer_order_dk;
                            if let Some(p) = self.panels.get_mut(e_idx) {
                                let tpls = tekton_core::edge_code::default_part_edge_templates(drawer_dk);
                                let base_ord = tekton_core::edge_code::format_edge_code(
                                    &p.file_stem,
                                    &p.dxf_program.outline,
                                    &p.program.edges,
                                    p.dxf_program.length,
                                    p.dxf_program.width,
                                    true,
                                    &tpls,
                                )
                                .order;
                                let cur_ord = p.edge_order_override.unwrap_or_else(|| {
                                    p.csv_enrichment
                                        .edge_code
                                        .as_deref()
                                        .map(|c| tekton_core::edge_code::parse_edge_code_dominance(c, base_ord))
                                        .unwrap_or(base_ord)
                                });
                                let next_ord = match cur_ord {
                                    tekton_core::edge_code::EdgeBandOrder::ShortThenLong => {
                                        tekton_core::edge_code::EdgeBandOrder::LongThenShort
                                    }
                                    tekton_core::edge_code::EdgeBandOrder::LongThenShort => {
                                        tekton_core::edge_code::EdgeBandOrder::ShortThenLong
                                    }
                                };
                                p.edge_order_override = Some(next_ord);
                                let has_edges = p.program.edges.active_count() > 0
                                    || p.dxf_program.outline.iter().any(|pt| pt.banded);
                                let new_code = tekton_core::edge_code::format_edge_code_with_order(
                                    &p.file_stem,
                                    &p.dxf_program.outline,
                                    &p.program.edges,
                                    p.dxf_program.length,
                                    p.dxf_program.width,
                                    has_edges,
                                    &tpls,
                                    p.edge_order_override,
                                )
                                .code;
                                p.csv_enrichment.edge_code = Some(new_code);
                            }
                        }
                        if let Some(r_idx) = tile_cycle_route {
                            self.push_undo("zmiana trasy formatki");
                            if let Some(p) = self.panels.get_mut(r_idx) {
                                p.route_override = match p.route_override {
                                    None => Some(MachiningRoute::DrillMachine),
                                    Some(MachiningRoute::DrillMachine) => Some(MachiningRoute::NestingDrill),
                                    Some(MachiningRoute::NestingDrill) => Some(MachiningRoute::CutOnly),
                                    Some(MachiningRoute::CutOnly) => None,
                                };
                            }
                        }
                });

                if let Some(key) = toggle_csv_collapse {
                    if !self.collapsed_csv_groups.remove(&key) {
                        self.collapsed_csv_groups.insert(key);
                    }
                }
                if let Some(rm_idx) = remove_csv_grp_idx {
                    if rm_idx < self.loaded_csv_groups.len() {
                        let removed = self.loaded_csv_groups.remove(rm_idx);
                        self.collapsed_csv_groups
                            .remove(&removed.path.to_string_lossy().to_string());
                        if self.loaded_csv_groups.is_empty() {
                            self.nesting.loaded_csv_path = None;
                            self.csv_matched_panels = 0;
                        } else {
                            let last_path = self.loaded_csv_groups.last().map(|g| g.path.clone());
                            self.nesting.loaded_csv_path = last_path.clone();
                            if let Some(lp) = last_path {
                                let _ = self.csv_viewer.load_file_silent(&lp);
                            }
                        }
                        self.set_status(format!("Usunięto grupę CSV: {}", removed.filename));
                    }
                }

                Frame::NONE
                    .fill(BG_2)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .inner_margin(Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!(
                                "Do eksportu: {exportable} / {}",
                                self.panels.len()
                            ))
                            .monospace()
                            .size(10.5_f32)
                            .color(TX_3),
                        );
                    });
            });

        let lp_rect = panel_resp.response.rect;
        self.last_left_panel_rect = lp_rect;
        if self.nesting.mode_active {
            draw_panel_resize_handle(
                ctx,
                "left_panel_resize_seam",
                lp_rect.right(),
                lp_rect.top(),
                lp_rect.bottom(),
                &mut self.nest_left_panel_width,
                360.0,
                310.0..=520.0,
                false,
            );
        } else {
            draw_panel_resize_handle(
                ctx,
                "left_panel_resize_seam",
                lp_rect.right(),
                lp_rect.top(),
                lp_rect.bottom(),
                &mut self.left_panel_width,
                360.0,
                310.0..=520.0,
                false,
            );
        }

        if let Some((p_idx, pos)) = self.left_panel_ppm {
            let mut open_pos = Some(pos);
            let mut do_rot_cw = false;
            let mut do_flip = false;
            let mut do_reset_ori = false;
            let mut do_exp_scx = false;
            let mut do_exp_dxf = false;
            let mut do_cycle_route = false;
            let mut do_reset_route = false;
            let mut do_clear_parts_ops = false;
            let mut do_clear_edges = false;
            let mut do_reveal_file = false;
            let mut do_reload_step = false;
            let mut do_delete_panel = false;
            let mut req_set_thickness: Option<f64> = None;

            let is_parts_mode = self.stage == AppStage::PartsCsv;
            let (has_user_xforms, has_route_ov, has_parts_ops, has_edges, has_src_file, cur_thk, min_thk_info) =
                match self.panels.get(p_idx) {
                    Some(p) => (
                        !p.user_transforms.is_empty(),
                        p.route_override.is_some(),
                        !p.edge_allowances.is_empty()
                            || !p.edge_bevels.is_empty()
                            || !p.slant_strips.is_empty()
                            || p.surface_face != tekton_core::step_csv_pairing::SurfaceFace::None
                            || p.edge_order_override.is_some(),
                        p.program.edges.active_count() > 0
                            || p.program.outline.iter().any(|pt| pt.banded)
                            || p.dxf_program.outline.iter().any(|pt| pt.banded),
                        p.source_path.as_ref().is_some_and(|sp| sp.exists()),
                        p.program.thickness,
                        Self::min_allowed_thickness_for_panel(&p.program),
                    ),
                    None => (false, false, false, false, false, 18.0, None),
                };
            let thk_right = format!("{} mm", format_num(cur_thk));

            ui_kit::show_context_menu_with_width(ctx, "step_left_row_ppm", &mut open_pos, 268.0, |m| {
                if is_parts_mode {
                    m.submenu_item(
                        "parts_thk_sub",
                        Some(Icon::Thickness),
                        "Zmień grubość",
                        &thk_right,
                        "Zmienia grubość formatki w locie (wyszarza wartości za cienkie dla ślepych obróbek)",
                        204.0,
                        |sub| {
                            sub.header_label("GRUBOŚĆ FORMATKI");
                            for &t in &[12.0_f64, 16.0, 18.0, 19.0, 25.0, 28.0, 36.0, 38.0] {
                                let is_cur = (t - cur_thk).abs() < 0.05;
                                let too_thin = min_thk_info
                                    .as_ref()
                                    .is_some_and(|(max_d, _)| t <= *max_d + 0.01);
                                let lbl = format!("{} mm", format_num(t));
                                let ht = if too_thin {
                                    let (_, ref rsn) = min_thk_info.as_ref().unwrap();
                                    format!("Niedostępna: za cienka — {rsn}")
                                } else {
                                    format!("Ustaw grubość {} mm", format_num(t))
                                };
                                if sub.item_with_hint(
                                    if is_cur { Some(Icon::Check) } else { None },
                                    &lbl,
                                    if too_thin { "za cienka" } else { "" },
                                    !too_thin,
                                    &ht,
                                ) {
                                    req_set_thickness = Some(t);
                                }
                            }
                            sub.separator();
                            let row_w = sub.ui.available_width().max(180.0);
                            sub.ui.allocate_ui_with_layout(
                                Vec2::new(row_w, 26.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add_space(10.0);
                                    ui.label(RichText::new("Inna").size(FS_MD).color(TX));
                                    ui.add_space(6.0);
                                    let te = ui.add_sized(
                                        [58.0, 20.0],
                                        egui::TextEdit::singleline(&mut self.parts_custom_thk_buf)
                                            .font(egui::FontId::monospace(FS_SM))
                                            .hint_text("mm"),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.add_space(8.0);
                                            ui.label(
                                                RichText::new("Enter")
                                                    .monospace()
                                                    .size(FS_XS)
                                                    .color(TX_3),
                                            );
                                        },
                                    );
                                    if te.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                        let parsed = self
                                            .parts_custom_thk_buf
                                            .trim()
                                            .replace(',', ".")
                                            .parse::<f64>();
                                        if let Ok(v) = parsed {
                                            if (3.0..=80.0).contains(&v) {
                                                req_set_thickness = Some(v);
                                                self.parts_custom_thk_buf.clear();
                                                sub.clicked_any = true;
                                            }
                                        }
                                    }
                                },
                            );
                        },
                    );
                    if m.item_with_hint(
                        Some(Icon::Refresh),
                        "Przeładuj model STEP",
                        "",
                        has_src_file,
                        "Wczytuje ponownie geometrię z pliku STEP na dysku bez przeładowywania projektu",
                    ) {
                        do_reload_step = true;
                    }
                    m.separator();
                    if m.item(Some(Icon::Refresh), "Zmień trasę (W / N / R)", "", true) {
                        do_cycle_route = true;
                    }
                    if m.item(Some(Icon::Reset), "Przywróć trasę automatyczną", "", has_route_ov) {
                        do_reset_route = true;
                    }
                    m.separator();
                    if m.item(
                        Some(Icon::Trash),
                        "Wyczyść naddatki, zacięcia i listwy",
                        "",
                        has_parts_ops,
                    ) {
                        do_clear_parts_ops = true;
                    }
                    if m.item(Some(Icon::Close), "Usuń obrzeża z formatki", "", has_edges) {
                        do_clear_edges = true;
                    }
                    m.separator();
                    if m.item(Some(Icon::Folder), "Pokaż plik w folderze…", "", has_src_file) {
                        do_reveal_file = true;
                    }
                    m.separator();
                    if m.danger_item_with_hint(
                        Some(Icon::Trash),
                        "Usuń formatkę z listy",
                        "Del",
                        true,
                        "Usuwa formatkę z bieżącego projektu (plik STEP na dysku zostaje)",
                    ) {
                        do_delete_panel = true;
                    }
                } else {
                    if m.item(Some(Icon::RotateCw), "Obróć +90°", "", true) {
                        do_rot_cw = true;
                    }
                    if m.item(Some(Icon::FlipV), "Odwróć stronę (F5/F6)", "", true) {
                        do_flip = true;
                    }
                    if m.item(Some(Icon::Reset), "Reset orientacji", "", has_user_xforms) {
                        do_reset_ori = true;
                    }
                    m.separator();
                    if m.item(Some(Icon::Export), "Zapisz tylko ten .scx", "", true) {
                        do_exp_scx = true;
                    }
                    if m.item(Some(Icon::File), "Zapisz tylko ten .dxf", "", true) {
                        do_exp_dxf = true;
                    }
                }
            });

            if let Some(new_thk) = req_set_thickness {
                if let Some((max_d, rsn)) = self
                    .panels
                    .get(p_idx)
                    .and_then(|p| Self::min_allowed_thickness_for_panel(&p.program))
                {
                    if new_thk <= max_d + 0.01 {
                        self.set_status(format!(
                            "Nie można ustawić grubości {} mm — za cienka: {rsn}",
                            format_num(new_thk)
                        ));
                    } else {
                        self.push_undo("zmiana grubości formatki");
                        let conv_opts = self.cfg.to_convert_options();
                        if let Some(p) = self.panels.get_mut(p_idx) {
                            p.program.thickness = new_thk;
                            p.dxf_program.thickness = new_thk;
                            recompute_panel_warnings(&mut p.program, &conv_opts);
                            let name = p.program.name.clone();
                            self.set_status(format!(
                                "Zmieniono grubość formatki {name} → {} mm",
                                format_num(new_thk)
                            ));
                        }
                    }
                } else {
                    self.push_undo("zmiana grubości formatki");
                    let conv_opts = self.cfg.to_convert_options();
                    if let Some(p) = self.panels.get_mut(p_idx) {
                        p.program.thickness = new_thk;
                        p.dxf_program.thickness = new_thk;
                        recompute_panel_warnings(&mut p.program, &conv_opts);
                        let name = p.program.name.clone();
                        self.set_status(format!(
                            "Zmieniono grubość formatki {name} → {} mm",
                            format_num(new_thk)
                        ));
                    }
                }
            } else if do_reload_step {
                let src_path = self.panels.get(p_idx).and_then(|p| p.source_path.clone());
                if let Some(sp) = src_path {
                    let conv_opts = self.cfg.to_convert_options();
                    match load_step_panel(&sp, &conv_opts) {
                        Ok(mut reloaded) => {
                            self.push_undo("przeładowanie modelu STEP");
                            if let Some(old) = self.panels.get_mut(p_idx) {
                                let saved_xforms = old.user_transforms.clone();
                                let saved_edges = old.program.edges.clone();
                                let saved_edge_manual = old.edge_manual;
                                let saved_csv_enr = old.csv_enrichment.clone();
                                let saved_allowances = old.edge_allowances.clone();
                                let saved_bevels = old.edge_bevels.clone();
                                let saved_strips = old.slant_strips.clone();
                                let saved_surface = old.surface_face;
                                let saved_edge_order = old.edge_order_override;
                                let saved_route_ov = old.route_override;
                                let saved_qty = old.csv_enrichment.qty;
                                let saved_disabled = old.program.disabled_ops.clone();

                                for xf in &saved_xforms {
                                    reloaded.apply_transform(*xf, &conv_opts);
                                }
                                if saved_edge_manual.iter().any(|&m| m) {
                                    for i in 0..4 {
                                        if saved_edge_manual[i] {
                                            let face = (i + 1) as u8;
                                            reloaded.program.edges.set(face, saved_edges.get(face));
                                            reloaded.dxf_program.edges.set(face, saved_edges.get(face));
                                            reloaded.edge_manual[i] = true;
                                        }
                                    }
                                } else if saved_edges.active_count() > 0
                                    && reloaded.program.edges.active_count() == 0
                                {
                                    reloaded.program.edges = saved_edges.clone();
                                    reloaded.dxf_program.edges = saved_edges;
                                }
                                reloaded.csv_enrichment = saved_csv_enr;
                                reloaded.csv_enrichment.qty = saved_qty;
                                reloaded.edge_allowances = saved_allowances;
                                reloaded.edge_bevels = saved_bevels;
                                reloaded.slant_strips = saved_strips;
                                reloaded.surface_face = saved_surface;
                                reloaded.edge_order_override = saved_edge_order;
                                reloaded.route_override = saved_route_ov;
                                let op_len = reloaded.program.operations.len();
                                reloaded.program.disabled_ops = saved_disabled
                                    .into_iter()
                                    .filter(|&i| i < op_len)
                                    .collect();
                                reloaded.dxf_program.disabled_ops =
                                    reloaded.program.disabled_ops.clone();
                                let name = reloaded.program.name.clone();
                                *old = reloaded;
                                self.set_status(format!("Przeładowano model STEP: {name}"));
                            }
                        }
                        Err(e) => {
                            self.set_status(format!("Błąd przeładowania STEP: {e}"));
                        }
                    }
                }
            } else if do_delete_panel {
                if p_idx < self.panels.len() {
                    self.push_undo("usunięcie formatki z listy");
                    let removed = self.panels.remove(p_idx);
                    if self.panels.is_empty() {
                        self.selected_idx = 0;
                        self.selection = None;
                    } else if self.selected_idx >= self.panels.len() {
                        self.selected_idx = self.panels.len() - 1;
                    }
                    self.set_status(format!("Usunięto formatkę z listy: {}", removed.program.name));
                }
            } else if do_rot_cw {
                self.push_undo("obrót formatki +90°");
                let opts = self.cfg.to_convert_options();
                if let Some(p) = self.panels.get_mut(p_idx) {
                    p.apply_transform(PanelTransform::Rotate90Plus, &opts);
                }
            } else if do_flip {
                self.push_undo("odwrócenie strony F5/F6");
                let opts = self.cfg.to_convert_options();
                if let Some(p) = self.panels.get_mut(p_idx) {
                    p.apply_transform(PanelTransform::FlipUpsideDown, &opts);
                }
            } else if do_reset_ori {
                self.push_undo("reset orientacji formatki");
                let opts = self.cfg.to_convert_options();
                if let Some(p) = self.panels.get_mut(p_idx) {
                    p.reset_transforms(&opts);
                }
            } else if do_exp_scx {
                self.selected_idx = p_idx;
                self.export_current_scx();
            } else if do_exp_dxf {
                self.selected_idx = p_idx;
                self.export_current_dxf();
            } else if do_cycle_route {
                self.push_undo("zmiana trasy formatki");
                if let Some(p) = self.panels.get_mut(p_idx) {
                    p.cycle_route_override();
                    let lbl = p.effective_route().full_label();
                    let name = p.program.name.clone();
                    self.set_status(format!("Zmieniono trasę formatki {name} → {lbl}"));
                }
            } else if do_reset_route {
                self.push_undo("przywrócenie automatycznej trasy");
                if let Some(p) = self.panels.get_mut(p_idx) {
                    p.route_override = None;
                    let lbl = p.effective_route().full_label();
                    let name = p.program.name.clone();
                    self.set_status(format!("Przywrócono automatyczną trasę {name} → {lbl}"));
                }
            } else if do_clear_parts_ops {
                self.push_undo("wyczyszczenie obróbek formatki");
                if let Some(p) = self.panels.get_mut(p_idx) {
                    p.edge_allowances.clear();
                    p.edge_bevels.clear();
                    p.slant_strips.clear();
                    p.surface_face = tekton_core::step_csv_pairing::SurfaceFace::None;
                    p.edge_order_override = None;
                    let name = p.program.name.clone();
                    self.set_status(format!("Wyczyszczono naddatki, zacięcia, listwy i akryl: {name}"));
                }
            } else if do_clear_edges {
                self.push_undo("usunięcie obrzeży z formatki");
                if let Some(p) = self.panels.get_mut(p_idx) {
                    p.program.edges = Default::default();
                    p.edge_manual = [false; 4];
                    for pt in &mut p.program.outline {
                        pt.banded = false;
                    }
                    for pt in &mut p.dxf_program.outline {
                        pt.banded = false;
                    }
                    let name = p.program.name.clone();
                    self.set_status(format!("Usunięto obrzeża z formatki: {name}"));
                }
            } else if do_reveal_file {
                if let Some(sp) = self.panels.get(p_idx).and_then(|p| p.source_path.as_ref()) {
                    #[cfg(windows)]
                    let _ = std::process::Command::new("explorer")
                        .arg(format!("/select,{}", sp.display()))
                        .spawn();
                }
            }
            if open_pos.is_none() {
                self.left_panel_ppm = None;
            }
        }
    }

    fn draw_drill_inspector_or_code_in_left(&mut self, ui: &mut egui::Ui, show_code: bool) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let is_dxf_mode = self.viewport.view_mode == ViewMode::Dxf2D;

        let Some(loaded) = self.panels.get(self.selected_idx).cloned() else {
            Frame::NONE.inner_margin(Margin::same(16)).show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "Wczytaj plik lub folder STEP, aby zobaczyć wykryte operacje, warstwy DXF oraz podgląd kodu.",
                    )
                    .color(TX_3),
                );
            });
            return;
        };

        let conv_opts = self.cfg.to_convert_options();
        let passes = build_scx_passes(&loaded.program, &conv_opts);
        let pass_idx = self.active_scx_pass.min(passes.len().saturating_sub(1));
        let active_pass = &passes[pass_idx];
        let prog = &active_pass.scx_program;
        let active_scx_filename =
            format!("{}{}.scx", loaded.file_stem, active_pass.file_suffix);

        let active_edges_cnt = prog.edges.active_count();
        let rows_total = prog.operations.len() + active_edges_cnt;
        let dxf_opts_ins = self.cfg.to_dxf_options();
        let dxf_scene_ins = build_dxf_scene(&loaded.dxf_program, &dxf_opts_ins);

        let effective_tab = if is_dxf_mode {
            BottomTab::DxfLayers
        } else if show_code {
            BottomTab::ProgramCode
        } else {
            BottomTab::Operations
        };

        let body_h = (ui.available_height() - 26.0).max(160.0);
        let mut pending_groove_tool_change: Option<(usize, bool)> = None;
        let mut pending_open_mill_editor: Option<usize> = None;
        let avail_w = ui.available_width();

        match effective_tab {
            BottomTab::Operations => {
                // Szerokości kolumn dopasowane do lewego panelu (domyślnie 360 px)
                let w_no: f32 = 34.0;
                let w_op: f32 = 96.0;
                let w_xy: f32 = 58.0;
                let w_pm: f32 = (avail_w - w_no - w_op - w_xy - 36.0).max(108.0);
                #[allow(non_snake_case)]
                let (W_NO, W_OP, W_XY, W_PM) = (w_no, w_op, w_xy, w_pm);

                            // Przypięty nagłówek kolumn
                            Frame::NONE
                                .fill(Color32::from_rgb(23, 23, 23))
                                .stroke(Stroke::new(1.0_f32, LINE))
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0_f32;
                                        col_header(ui, "#", W_NO);
                                        col_header(ui, "OPERACJA", W_OP);
                                        col_header(ui, "POZ. X / Y", W_XY);
                                        col_header(ui, "PARAMETRY", W_PM);
                                    });
                                });

                            ScrollArea::vertical()
                                .id_salt("ops_table_scroll")
                                .max_height((body_h - 24.0).max(120.0))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                                    if rows_total == 0 {
                                        ui.add_space(28.0_f32);
                                        ui.vertical_centered(|ui| {
                                            let msg = if self.cfg.skip_empty_panels {
                                                "Formatka bez obróbek.\nZostanie pominięta przy eksporcie."
                                            } else {
                                                "Formatka bez obróbek.\nZostanie wyeksportowana jako pusty program."
                                            };
                                            ui.label(RichText::new(msg).color(TX_3));
                                        });
                                    } else {
                                        for (idx, op) in prog.operations.iter().enumerate() {
                                            let kind = LayerKind::of_op(op);
                                            let is_sel = self.selection == Some(Selection::Op(idx));
                                            let (
                                                face_u8,
                                                op_col,
                                                op_label,
                                                x_line,
                                                y_line,
                                                p1,
                                                p2,
                                            ) = match op {
                                                Operation::VerticalDrill {
                                                    face,
                                                    x,
                                                    y,
                                                    diameter,
                                                    depth,
                                                    is_through,
                                                    ..
                                                } => (
                                                    *face,
                                                    if *is_through {
                                                        COL_VDRILL_THRU
                                                    } else {
                                                        kind.color()
                                                    },
                                                    kind.short_name(),
                                                    format!("{:.1}", x),
                                                    format!("{:.1}", y),
                                                    format!(
                                                        "Ø{} · gł. {:.1}",
                                                        format_num(*diameter),
                                                        depth
                                                    ),
                                                    if *is_through {
                                                        "przelot (góra+dół)".to_string()
                                                    } else if *face == 6 {
                                                        "od dołu (pierścień)".to_string()
                                                    } else {
                                                        String::new()
                                                    },
                                                ),
                                                Operation::HorizontalDrill {
                                                    face,
                                                    x,
                                                    y,
                                                    z,
                                                    diameter,
                                                    depth,
                                                } => (
                                                    *face,
                                                    kind.color(),
                                                    kind.short_name(),
                                                    format!("{:.1}", x),
                                                    format!("{:.1}", y),
                                                    format!(
                                                        "Ø{} · gł. {:.1}",
                                                        format_num(*diameter),
                                                        depth
                                                    ),
                                                    format!("Z {:.1}", z),
                                                ),
                                                Operation::LamelloP14 {
                                                    face,
                                                    direction,
                                                    x,
                                                    y,
                                                    z,
                                                    width,
                                                    max_depth,
                                                    ..
                                                } => (
                                                    *face,
                                                    if *face >= 5 {
                                                        COL_LAMELLO_FACE
                                                    } else {
                                                        COL_LAMELLO
                                                    },
                                                    kind.short_name(),
                                                    format!("{:.1}", x),
                                                    format!("{:.1}", y),
                                                    format!(
                                                        "dir {} · W{}",
                                                        direction,
                                                        format_num(*width)
                                                    ),
                                                    format!(
                                                        "gł. {} · Z {:.1}",
                                                        format_num(*max_depth),
                                                        z
                                                    ),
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
                                                } => (
                                                    *face,
                                                    COL_CABINEO,
                                                    "CABINEO",
                                                    format!("{:.1}", x),
                                                    format!("{:.1}", y),
                                                    format!(
                                                        "3×Ø{} · gł. {}",
                                                        format_num(*drill_diameter),
                                                        format_num(*depth)
                                                    ),
                                                    if let Some(cd) = collar_depth {
                                                        format!(
                                                            "+ kołnierz ATC gł. {} (kraw. F{edge_face})",
                                                            format_num(*cd)
                                                        )
                                                    } else {
                                                        format!("krawędź F{edge_face}")
                                                    },
                                                ),
                                                Operation::Groove {
                                                    face,
                                                    x,
                                                    y,
                                                    end_y,
                                                    width,
                                                    depth,
                                                    is_rabbet,
                                                    prefer_saw,
                                                    ..
                                                } => {
                                                    let uses_saw = groove_uses_saw_blade(
                                                        *face,
                                                        *y,
                                                        *end_y,
                                                        *width,
                                                        *is_rabbet,
                                                        *prefer_saw,
                                                        self.cfg.saw_blade_thickness,
                                                        self.cfg.max_saw_groove_width,
                                                    );
                                                    let passes_n = if *is_rabbet {
                                                        rabbet_saw_pass_offsets_from_edge(
                                                            *width,
                                                            self.cfg.saw_blade_thickness,
                                                        )
                                                        .len()
                                                    } else {
                                                        groove_saw_passes(
                                                            *width,
                                                            self.cfg.saw_blade_thickness,
                                                        )
                                                    };
                                                    let tool_info = if uses_saw {
                                                        format!("tarcza X · {passes_n} przej.")
                                                    } else {
                                                        let mp = plan_operation_passes(
                                                            op,
                                                            prog,
                                                            self.cfg.top_router_dia,
                                                            self.cfg.bottom_spindle_dia,
                                                            self.cfg.saw_blade_thickness,
                                                            self.cfg.max_saw_groove_width,
                                                        );
                                                        if mp.len() == 1 && !mp[0].pocket {
                                                            format!(
                                                                "1 linia Ø{} (klik: ścieżka)",
                                                                format_num(mp[0].cutter_dia)
                                                            )
                                                        } else {
                                                            format!(
                                                                "frez ATC · {} przej. (ścieżka)",
                                                                mp.len()
                                                            )
                                                        }
                                                    };
                                                    (
                                                        *face,
                                                        if uses_saw { COL_GROOVE } else { COL_MILL },
                                                        if *is_rabbet { "WRĘG" } else { "NUTA" },
                                                        format!("{:.1}", x),
                                                        format!("{:.1}", y),
                                                        format!(
                                                            "szer. {} · gł. {}",
                                                            format_num(*width),
                                                            format_num(*depth)
                                                        ),
                                                        tool_info,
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
                                                    if let Some((cx, cy, dia)) = *circle {
                                                        (
                                                            *face,
                                                            if *informative_only {
                                                                COL_EDGE
                                                            } else {
                                                                COL_MILL
                                                            },
                                                            if *informative_only {
                                                                "OTWÓR INF."
                                                            } else if *is_through {
                                                                "OTWÓR PRZEL."
                                                            } else {
                                                                "OTWÓR FREZ."
                                                            },
                                                            format!("{:.1}", cx),
                                                            format!("{:.1}", cy),
                                                            format!(
                                                                "Ø{} · gł. {}",
                                                                format_num(dia),
                                                                format_num(*depth)
                                                            ),
                                                            if *informative_only {
                                                                "wycięty w nestingu (bez Type=3)"
                                                                    .to_string()
                                                            } else if *is_through {
                                                                "Pocket=1 trociny (ścieżka)"
                                                                    .to_string()
                                                            } else if *face == 6 {
                                                                "od dołu F6 · Pocket=1".to_string()
                                                            } else {
                                                                "kieszeń Pocket=1 (ścieżka)"
                                                                    .to_string()
                                                            },
                                                        )
                                                    } else {
                                                        let pts = tessellate_loop(contour, 12.0);
                                                        let (mut x0, mut y0, mut x1, mut y1) = (
                                                            f64::INFINITY,
                                                            f64::INFINITY,
                                                            f64::NEG_INFINITY,
                                                            f64::NEG_INFINITY,
                                                        );
                                                        for q in &pts {
                                                            x0 = x0.min(q[0]);
                                                            y0 = y0.min(q[1]);
                                                            x1 = x1.max(q[0]);
                                                            y1 = y1.max(q[1]);
                                                        }
                                                        let (mx, my, sx_mm, sy_mm) =
                                                            if x0.is_finite() {
                                                                (
                                                                    0.5 * (x0 + x1),
                                                                    0.5 * (y0 + y1),
                                                                    x1 - x0,
                                                                    y1 - y0,
                                                                )
                                                            } else {
                                                                (0.0, 0.0, 0.0, 0.0)
                                                            };
                                                        (
                                                            *face,
                                                            if *informative_only {
                                                                COL_EDGE
                                                            } else {
                                                                COL_MILL
                                                            },
                                                            if *informative_only {
                                                                "WYCIĘCIE INF."
                                                            } else if *is_through {
                                                                "PRZELOT FREZ."
                                                            } else {
                                                                "GNIAZDO FREZ."
                                                            },
                                                            format!("{:.1}", mx),
                                                            format!("{:.1}", my),
                                                            format!(
                                                                "{:.0}×{:.0} · gł. {}",
                                                                sx_mm,
                                                                sy_mm,
                                                                format_num(*depth)
                                                            ),
                                                            if *informative_only {
                                                                "wycięty w nestingu (bez Type=3)"
                                                                    .to_string()
                                                            } else if *is_through {
                                                                "Pocket=1 trociny (ścieżka)"
                                                                    .to_string()
                                                            } else if *face == 6 {
                                                                "dół F6 · Pocket=1 (ścieżka)"
                                                                    .to_string()
                                                            } else {
                                                                "kieszeń Pocket=1 (ścieżka)"
                                                                    .to_string()
                                                            },
                                                        )
                                                    }
                                                }
                                                Operation::ContourCut {
                                                    chain,
                                                    entry_edge_face,
                                                    exit_edge_face,
                                                    ..
                                                } => {
                                                    let pts = tessellate_open_chain(chain, 8.0);
                                                    let (mut x0, mut y0, mut x1, mut y1) = (
                                                        f64::INFINITY,
                                                        f64::INFINITY,
                                                        f64::NEG_INFINITY,
                                                        f64::NEG_INFINITY,
                                                    );
                                                    for q in &pts {
                                                        x0 = x0.min(q[0]);
                                                        y0 = y0.min(q[1]);
                                                        x1 = x1.max(q[0]);
                                                        y1 = y1.max(q[1]);
                                                    }
                                                    let (mx, my, sx_mm, sy_mm) = if x0.is_finite() {
                                                        (
                                                            0.5 * (x0 + x1),
                                                            0.5 * (y0 + y1),
                                                            x1 - x0,
                                                            y1 - y0,
                                                        )
                                                    } else {
                                                        (0.0, 0.0, 0.0, 0.0)
                                                    };
                                                    let mp = plan_operation_passes(
                                                        op,
                                                        prog,
                                                        self.cfg.top_router_dia,
                                                        self.cfg.bottom_spindle_dia,
                                                        self.cfg.saw_blade_thickness,
                                                        self.cfg.max_saw_groove_width,
                                                    );
                                                    let dual = mp
                                                        .iter()
                                                        .any(|p| p.face == 5 && !p.pocket)
                                                        && mp
                                                            .iter()
                                                            .any(|p| p.face == 6 && !p.pocket);
                                                    let p2_txt = if dual {
                                                        "F5+F6 ochr. obrzeża (ścieżka)".to_string()
                                                    } else {
                                                        format!("{} przej. (klik: ścieżka)", mp.len())
                                                    };
                                                    (
                                                        5,
                                                        COL_MILL,
                                                        "PODCIĘCIE KONT.",
                                                        format!("{:.1}", mx),
                                                        format!("{:.1}", y0.max(0.0).min(my)),
                                                        format!(
                                                            "{:.0}×{:.0} · F{entry_edge_face}→F{exit_edge_face}",
                                                            sx_mm, sy_mm
                                                        ),
                                                        p2_txt,
                                                    )
                                                }
                                            };

                                                let groove_row_toggle =
                                                    if is_sel && !active_pass.is_second_side_pass {
                                                        if let Operation::Groove {
                                                            width,
                                                            is_rabbet,
                                                            prefer_saw,
                                                            ..
                                                        } = *op
                                                        {
                                                            if groove_can_use_saw_width(
                                                                width,
                                                                self.cfg.saw_blade_thickness,
                                                                self.cfg.max_saw_groove_width,
                                                            ) {
                                                                let pn = if is_rabbet {
                                                                    rabbet_saw_pass_offsets_from_edge(
                                                                        width,
                                                                        self.cfg.saw_blade_thickness,
                                                                    )
                                                                    .len()
                                                                } else {
                                                                    groove_saw_passes(
                                                                        width,
                                                                        self.cfg.saw_blade_thickness,
                                                                    )
                                                                };
                                                                Some((idx, prefer_saw, pn))
                                                            } else {
                                                                None
                                                            }
                                                        } else {
                                                            None
                                                        }
                                                    } else {
                                                        None
                                                    };

                                                let (row_resp, toggled_to) = draw_ops_row(
                                                    ui,
                                                    is_sel,
                                                    &format!("N{:03}", (idx + 1) * 10),
                                                    op_col,
                                                    op_label,
                                                    face_short_label(face_u8),
                                                    &x_line,
                                                    &y_line,
                                                    &p1,
                                                    &p2,
                                                    groove_row_toggle,
                                                    (W_NO, W_OP, W_XY, W_PM),
                                                );
                                                if let Some(new_pref) = toggled_to {
                                                    self.selection = Some(Selection::Op(idx));
                                                    pending_groove_tool_change =
                                                        Some((idx, new_pref));
                                                } else if row_resp.clicked() {
                                                    if is_sel
                                                        && !active_pass.is_second_side_pass
                                                        && is_editable_milling_op(
                                                            op,
                                                            self.cfg.saw_blade_thickness,
                                                            self.cfg.max_saw_groove_width,
                                                        )
                                                    {
                                                        pending_open_mill_editor = Some(idx);
                                                    } else {
                                                        self.selection = Some(Selection::Op(idx));
                                                    }
                                                }
                                            }

                                            for (face, m_idx) in
                                                [(1u8, 0usize), (2, 1), (3, 2), (4, 3)]
                                            {
                                                let th = prog.edges.get(face);
                                                if th <= 0.01 {
                                                    continue;
                                                }
                                                let is_sel =
                                                    self.selection == Some(Selection::Edge(face));
                                                let manual = loaded.edge_manual[m_idx];
                                                if draw_ops_row(
                                                    ui,
                                                    is_sel,
                                                    "OBRZ",
                                                    COL_EDGE,
                                                    "OBRZEŻE",
                                                    edge_face_label(face),
                                                    "—",
                                                    "",
                                                    prog.edges.code_label(face),
                                                    if manual { "ręcznie" } else { "CSV" },
                                                    None,
                                                    (W_NO, W_OP, W_XY, W_PM),
                                                )
                                                .0
                                                .clicked()
                                                {
                                                    self.selection = Some(Selection::Edge(face));
                                                }
                                            }
                                        }
                                    });
                        }
                        BottomTab::DxfLayers => {
                            Frame::NONE
                                .fill(Color32::from_rgb(23, 23, 23))
                                .stroke(Stroke::new(1.0_f32, LINE))
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0_f32;
                                        col_header(ui, "KOLOR", 48.0);
                                        col_header(ui, "WARSTWA DXF", 156.0);
                                        col_header(ui, "ELEMENTY", 96.0);
                                        col_header(ui, "WIDOK", 62.0);
                                    });
                                });

                            ScrollArea::vertical()
                                .id_salt("dxf_layers_scroll")
                                .max_height((body_h - 24.0).max(120.0))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                                    for lyr in &dxf_scene_ins.layers {
                                        let [r, g, b] = dxf_preview_layer_rgb(
                                            &lyr.name,
                                            lyr.color_aci,
                                            &self.cfg.dxf_layer_wiercenie,
                                            &self.cfg.dxf_layer_wiercenie_bok,
                                        );
                                        let col = Color32::from_rgb(r, g, b);
                                        let visible =
                                            self.viewport.is_dxf_layer_visible(&lyr.name);
                                        let ent_cnt = dxf_scene_ins
                                            .entities
                                            .iter()
                                            .filter(|e| e.layer().eq_ignore_ascii_case(&lyr.name))
                                            .count();
                                        let dashed_cnt = dxf_scene_ins
                                            .entities
                                            .iter()
                                            .filter(|e| {
                                                e.layer().eq_ignore_ascii_case(&lyr.name)
                                                    && e.is_dashed()
                                            })
                                            .count();

                                        let row_resp = Frame::NONE
                                            .fill(if visible {
                                                BG_1
                                            } else {
                                                Color32::from_rgb(15, 15, 15)
                                            })
                                            .inner_margin(Margin::symmetric(8, 6))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0_f32;
                                                    ui.allocate_ui_with_layout(
                                                        Vec2::new(48.0, 20.0),
                                                        egui::Layout::left_to_right(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.x = 4.0;
                                                            icon_widget(ui, Icon::Square, 10.0, if visible { col } else { TX_3 });
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "c{}",
                                                                    lyr.color_aci
                                                                ))
                                                                .monospace()
                                                                .size(9.5_f32)
                                                                .color(TX_3),
                                                            );
                                                        },
                                                    );
                                                    ui.allocate_ui_with_layout(
                                                        Vec2::new(156.0, 20.0),
                                                        egui::Layout::left_to_right(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            let mut rt = RichText::new(&lyr.name)
                                                                .monospace()
                                                                .size(10.8_f32)
                                                                .color(if visible {
                                                                    col
                                                                } else {
                                                                    TX_3
                                                                });
                                                            if !visible {
                                                                rt = rt.strikethrough();
                                                            }
                                                            ui.add(egui::Label::new(rt).truncate());
                                                        },
                                                    );
                                                    ui.allocate_ui_with_layout(
                                                        Vec2::new(96.0, 20.0),
                                                        egui::Layout::left_to_right(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            let info = if dashed_cnt > 0 {
                                                                format!(
                                                                    "{ent_cnt} ({dashed_cnt} przeryw.)"
                                                                )
                                                            } else {
                                                                format!("{ent_cnt} obiekt.")
                                                            };
                                                            ui.label(
                                                                RichText::new(info)
                                                                    .monospace()
                                                                    .size(10.0_f32)
                                                                    .color(TX_2),
                                                            );
                                                        },
                                                    );
                                                    icon_widget(ui, if visible { Icon::Eye } else { Icon::EyeOff }, 12.0, if visible { OK } else { TX_3 });
                                                    ui.label(
                                                        RichText::new(if visible { "Widoczna" } else { "Ukryta" })
                                                            .size(10.0_f32)
                                                            .color(if visible { OK } else { TX_3 }),
                                                    );
                                                });
                                            })
                                            .response;

                                        let r_rect = row_resp.rect;
                                        ui.painter().line_segment(
                                            [r_rect.left_bottom(), r_rect.right_bottom()],
                                            Stroke::new(1.0_f32, Color32::from_rgb(26, 26, 26)),
                                        );
                                        let interact = row_resp
                                            .interact(egui::Sense::click())
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(
                                                "Klik: pokaż / ukryj warstwę w podglądzie DXF",
                                            );
                                        if interact.hovered() {
                                            self.hover_dxf_layer = Some(lyr.name.clone());
                                        }
                                        if interact.clicked() {
                                            self.viewport.toggle_dxf_layer(&lyr.name);
                                            if self.viewport.view_mode != ViewMode::Dxf2D {
                                                self.viewport.view_mode = ViewMode::Dxf2D;
                                            }
                                        }
                                    }
                                });
                        }
                        BottomTab::ProgramCode => {
                            let (xml, line_map) = render_scx_xml_full_with_map(
                                prog,
                                self.cfg.saw_blade_thickness,
                                self.cfg.max_saw_groove_width,
                                self.cfg.top_router_dia,
                                self.cfg.bottom_spindle_dia,
                            );
                            let lines_cnt = xml.lines().count();
                            let (copy_clicked, save_clicked) = draw_code_header_bar(
                                ui,
                                "scx_code_hdr",
                                &format!("{active_scx_filename} · {lines_cnt} linii"),
                            );
                            if copy_clicked {
                                ui.ctx().copy_text(xml.clone());
                                self.set_status("Skopiowano kod SCX do schowka");
                            }
                            if save_clicked {
                                self.export_current_scx();
                            }

                            ScrollArea::both()
                                .id_salt("code_scroll")
                                .max_height((body_h - 30.0).max(80.0))
                                .show(ui, |ui| {
                                    Frame::NONE.inner_margin(Margin::symmetric(8, 6)).show(
                                        ui,
                                        |ui| {
                                            ui.spacing_mut().item_spacing.y = 0.0;
                                            let cur_sel = self.selection;
                                            for (i, line) in xml.lines().enumerate() {
                                                let target = line_map
                                                    .iter()
                                                    .find(|s| i >= s.line_start && i <= s.line_end)
                                                    .map(|s| s.target);
                                                let is_sel_line = match target {
                                                    Some(ScxLineTarget::Op(oi)) => {
                                                        cur_sel == Some(Selection::Op(oi))
                                                    }
                                                    Some(ScxLineTarget::Edge(f)) => {
                                                        cur_sel == Some(Selection::Edge(f))
                                                    }
                                                    None => false,
                                                };
                                                let row_resp = ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(format!("{:>3} ", i + 1))
                                                            .monospace()
                                                            .size(10.5_f32)
                                                            .color(Color32::from_rgb(68, 68, 68)),
                                                    );
                                                    let lcol = if is_sel_line {
                                                        Color32::WHITE
                                                    } else if line.contains("<Machining") {
                                                        ACC_2
                                                    } else if line.contains("<Panel")
                                                        || line.contains("<Root")
                                                    {
                                                        WARN
                                                    } else {
                                                        TX_2
                                                    };
                                                    ui.label(
                                                        RichText::new(line)
                                                            .monospace()
                                                            .size(10.5_f32)
                                                            .color(lcol),
                                                    );
                                                });
                                                if let Some(tgt) = target {
                                                    let interact = row_resp
                                                        .response
                                                        .interact(egui::Sense::click())
                                                        .on_hover_cursor(
                                                            egui::CursorIcon::PointingHand,
                                                        );
                                                    if is_sel_line {
                                                        ui.painter().rect_filled(
                                                            row_resp.response.rect,
                                                            0.0_f32,
                                                            Color32::from_rgba_unmultiplied(
                                                                ACC_2.r(),
                                                                ACC_2.g(),
                                                                ACC_2.b(),
                                                                38,
                                                            ),
                                                        );
                                                    } else if interact.hovered() {
                                                        ui.painter().rect_filled(
                                                            row_resp.response.rect,
                                                            0.0_f32,
                                                            Color32::from_rgba_unmultiplied(
                                                                ACC_2.r(),
                                                                ACC_2.g(),
                                                                ACC_2.b(),
                                                                24,
                                                            ),
                                                        );
                                                    }
                                                    if interact.hovered() {
                                                        match tgt {
                                                            ScxLineTarget::Op(oi) => {
                                                                self.viewport.scx_hovered_op =
                                                                    Some(oi);
                                                            }
                                                            ScxLineTarget::Edge(f) => {
                                                                self.hover_edge_from_inspector =
                                                                    Some(f);
                                                            }
                                                        }
                                                    }
                                                    if interact.clicked() {
                                                        self.selection = match tgt {
                                                            ScxLineTarget::Op(oi) => {
                                                                Some(Selection::Op(oi))
                                                            }
                                                            ScxLineTarget::Edge(f) => {
                                                                Some(Selection::Edge(f))
                                                            }
                                                        };
                                                    }
                                                }
                                            }
                                        },
                                    );
                                });
                        }
                    }

                    // Zastosuj zmianę narzędzia Nuta / Wręg z wiersza tabeli operacji (Tarcza <-> Frez ATC)
                    if let Some((pass_op_i, new_pref)) = pending_groove_tool_change {
                        self.push_undo("narzędzie nuty/wręgu");
                        let mut flipped_auto = false;
                        if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                            let real_i = map_pass1_idx_to_program_idx(
                                &panel.program,
                                pass_op_i,
                                self.cfg.saw_blade_thickness,
                                self.cfg.max_saw_groove_width,
                            );
                            if let Some(Operation::Groove { prefer_saw, .. }) =
                                panel.program.operations.get_mut(real_i)
                            {
                                *prefer_saw = new_pref;
                            }
                            if new_pref {
                                let steps = ensure_saw_grooves_on_top_with_steps(
                                    &mut panel.program,
                                    Some(&mut panel.edge_manual),
                                    &conv_opts,
                                );
                                flipped_auto = !steps.is_empty();
                                for xf in steps {
                                    tekton_core::transforms::push_simplified_transform(
                                        &mut panel.user_transforms,
                                        xf,
                                    );
                                }
                            }
                            recompute_panel_warnings(&mut panel.program, &conv_opts);
                        }
                        if flipped_auto {
                            self.set_status(
                                "Przełączono na tarczę X — formatka obrócona tarczą do góry (Face 5)",
                            );
                        }
                    }

                    if let Some(pass_op_i) = pending_open_mill_editor {
                        if let Some(panel) = self.panels.get(self.selected_idx) {
                            let real_i = map_pass1_idx_to_program_idx(
                                &panel.program,
                                pass_op_i,
                                self.cfg.saw_blade_thickness,
                                self.cfg.max_saw_groove_width,
                            );
                            self.mill_dlg.open_for(real_i, &panel.program);
                        }
                    }

                    Frame::NONE
                        .fill(BG_2)
                        .stroke(Stroke::new(1.0_f32, LINE))
                        .inner_margin(Margin::symmetric(12, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(format!(
                                    "{} operacji · {} obrzeża",
                                    prog.operations.len(),
                                    active_edges_cnt
                                ))
                                .monospace()
                                .size(10.5_f32)
                                .color(TX_3),
                            );
                        });
    }

    fn draw_center_panel(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG_0))
            .show(ctx, |ui| {
                self.last_center_panel_rect = ui.max_rect();
                if self.nesting.mode_active {
                    let (cfg_changed, msg_opt) = self.nesting.draw_center_nesting_panel(
                        ctx,
                        ui,
                        &mut self.panels,
                        &mut self.cfg,
                    );
                    if cfg_changed {
                        self.save_config();
                    }
                    if let Some(m) = msg_opt {
                        let is_exp = m.starts_with("Zapisano")
                            || m.starts_with("Wyeksportowano")
                            || m.starts_with("Utworzono");
                        if is_exp {
                            self.set_export_status(m, false);
                            self.push_disabled_ops_toast(ctx, false);
                        } else {
                            self.set_status(m);
                        }
                    }
                    return;
                }

                ui.spacing_mut().item_spacing = Vec2::ZERO;

                let is_dxf_mode = self.viewport.view_mode == ViewMode::Dxf2D;

                // Zintegrowany dolny pasek: kompaktowy przełącznik programów (Strona 1 / _STR2)
                // oraz połączone pojedyncze ostrzeżenia i status strony (tylko w Etapie 2: Wiertarka SCX)
                let conv_opts = self.cfg.to_convert_options();
                if !is_dxf_mode && self.stage == AppStage::DrillScx {
                    if let Some(loaded_ref) = self.panels.get(self.selected_idx) {
                    let passes_bar = build_scx_passes(&loaded_ref.program, &conv_opts);
                    let cur_pass = if passes_bar.len() > 1 {
                        self.active_scx_pass.min(passes_bar.len() - 1)
                    } else {
                        0
                    };
                    if passes_bar.len() <= 1 {
                        self.active_scx_pass = 0;
                    }
                    let active_pass_ref = &passes_bar[cur_pass];
                    let warnings_ref = &active_pass_ref.scx_program.warnings;
                    let show_bar = passes_bar.len() > 1 || !warnings_ref.is_empty();

                    if show_bar {
                        let mut next_pass = cur_pass;
                        egui::TopBottomPanel::bottom("viewport_bottom_info_bar")
                            .frame(
                                Frame::NONE
                                    .fill(Color32::from_rgb(19, 20, 22))
                                    .stroke(Stroke::new(1.0_f32, LINE))
                                    .inner_margin(Margin::symmetric(12, 5)),
                            )
                            .show_inside(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);

                                    if passes_bar.len() > 1 {
                                        for (p_i, p_item) in passes_bar.iter().enumerate() {
                                            let active = cur_pass == p_i;
                                            let short_lbl = if p_i == 0 {
                                                format!(
                                                    "Strona 1 ({})",
                                                    p_item.scx_program.operations.len()
                                                )
                                            } else {
                                                format!(
                                                    "Strona 2 · _STR2 ({})",
                                                    p_item.scx_program.operations.len()
                                                )
                                            };
                                            let fill = if active {
                                                if p_i == 0 {
                                                    BG_PRI
                                                } else {
                                                    Color32::from_rgb(66, 44, 18)
                                                }
                                            } else {
                                                Color32::from_rgb(26, 28, 30)
                                            };
                                            let border = if active {
                                                if p_i == 0 {
                                                    ACC_2
                                                } else {
                                                    WARN
                                                }
                                            } else {
                                                LINE_2
                                            };
                                            let fg = if active { Color32::WHITE } else { TX_2 };
                                            let resp = ui.add(
                                                egui::Button::new(
                                                    RichText::new(short_lbl)
                                                        .monospace()
                                                        .size(10.5_f32)
                                                        .color(fg),
                                                )
                                                .fill(fill)
                                                .stroke(Stroke::new(1.0_f32, border))
                                                .corner_radius(CornerRadius::ZERO),
                                            );
                                            if resp
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .on_hover_text(format!(
                                                    "{}{}.scx",
                                                    loaded_ref.file_stem, p_item.file_suffix
                                                ))
                                                .clicked()
                                            {
                                                next_pass = p_i;
                                            }
                                        }

                                        if !warnings_ref.is_empty() {
                                            ui.separator();
                                        }
                                    }

                                    if !warnings_ref.is_empty() {
                                        icon_widget(ui, Icon::Warning, 12.0, WARN);
                                        let combined = warnings_ref.join("   ·   ");
                                        ui.label(
                                            RichText::new(combined)
                                                .monospace()
                                                .size(10.5_f32)
                                                .color(WARN),
                                        );
                                    }
                                });
                            });

                        if next_pass != cur_pass {
                            self.active_scx_pass = next_pass;
                            self.selection = None;
                        }
                    }
                    }
                }

                // Płótno CAD (Maszyna SCX albo Bezpośredni Podgląd DXF)
                let combined_hover_dxf_layer = self.hover_dxf_layer.as_deref();
                let vp_action = if let Some(loaded) = self.panels.get(self.selected_idx) {
                    if is_dxf_mode {
                        let scene =
                            build_dxf_scene(&loaded.dxf_program, &self.cfg.to_dxf_options());
                        let disp_xfs = loaded.dxf_display_transforms();
                        let has_lamello_p14 = loaded
                            .program
                            .operations
                            .iter()
                            .any(|op| matches!(op, Operation::LamelloP14 { .. }));
                        draw_dxf_viewport(
                            ui,
                            &loaded.file_stem,
                            &scene,
                            &disp_xfs,
                            &mut self.viewport,
                            combined_hover_dxf_layer,
                            &self.cfg.dxf_layer_wiercenie,
                            &self.cfg.dxf_layer_wiercenie_bok,
                            !loaded.user_transforms.is_empty(),
                            has_lamello_p14,
                            loaded.manual_skip,
                        )
                    } else if self.stage == AppStage::PartsCsv {
                        let csv_match = self
                            .csv_viewer
                            .document()
                            .and_then(|doc| {
                                match_panel_to_csv_doc(
                                    doc,
                                    &loaded.file_stem,
                                    &loaded.dxf_program,
                                    &loaded.program.edges,
                                )
                            })
                            .or_else(|| {
                                self.loaded_csv_groups.iter().find_map(|g| {
                                    match_panel_to_csv_doc(
                                        &g.doc,
                                        &loaded.file_stem,
                                        &loaded.dxf_program,
                                        &loaded.program.edges,
                                    )
                                })
                            });
                        let base_profiles = loaded.solid.as_ref().map(|s| s.extract_side_profiles()).unwrap_or_else(|| {
                            tekton_core::step_parser::PanelSideProfiles {
                                thickness: loaded.dxf_program.thickness.max(1.0),
                                xz: tekton_core::step_parser::AxisSideProfile {
                                    top_min: 0.0,
                                    top_max: loaded.dxf_program.length,
                                    bot_min: 0.0,
                                    bot_max: loaded.dxf_program.length,
                                    min_bevel_deg: None,
                                    max_bevel_deg: None,
                                },
                                yz: tekton_core::step_parser::AxisSideProfile {
                                    top_min: 0.0,
                                    top_max: loaded.dxf_program.width,
                                    bot_min: 0.0,
                                    bot_max: loaded.dxf_program.width,
                                    min_bevel_deg: None,
                                    max_bevel_deg: None,
                                },
                            }
                        });
                        let side_profiles = Some(
                            tekton_core::step_csv_pairing::apply_manual_bevels_to_profiles(
                                base_profiles,
                                &loaded.edge_bevels,
                                loaded.dxf_program.length,
                                loaded.dxf_program.width,
                            ),
                        );
                        let auto_xz = side_profiles
                            .map(|p| p.xz.has_bevel())
                            .unwrap_or(false);
                        let auto_yz = side_profiles
                            .map(|p| p.yz.has_bevel())
                            .unwrap_or(false);
                        // 3-stanowy przełącznik: 0 = brak, 1 = górny (X-Z), 2 = górny (X-Z) + lewy (Y-Z).
                        // Jeśli na danej stronie są skosy, widok tej strony jest ZABLOKOWANY jako widoczny (nie można go ukryć).
                        let show_xz = auto_xz || self.parts_side_profile_cycle == 1 || self.parts_side_profile_cycle == 2;
                        let show_yz = auto_yz || self.parts_side_profile_cycle == 2;
                        let cycle_vis = self.parts_side_profile_cycle;
                        if !self.settings_dlg.open && !self.mill_dlg.is_open() && !self.csv_viewer.open {
                            layers::handle_keys(ctx, &mut self.layer_dock, &mut self.layers);
                        }
                        let tpls_ovl = tekton_core::edge_code::default_part_edge_templates(
                            self.cfg.sticker_drawer_order_dk,
                        );
                        let has_edge_src_ovl = loaded.program.edges.active_count() > 0
                            || loaded.dxf_program.outline.iter().any(|pt| pt.banded)
                            || loaded.csv_enrichment.edge_code.is_some();
                        let computed_ec = tekton_core::edge_code::format_edge_code_with_order(
                            &loaded.file_stem,
                            &loaded.dxf_program.outline,
                            &loaded.program.edges,
                            loaded.dxf_program.length,
                            loaded.dxf_program.width,
                            has_edge_src_ovl,
                            &tpls_ovl,
                            loaded.edge_order_override,
                        );
                        let eff_edge_order = loaded.edge_order_override.unwrap_or_else(|| {
                            loaded
                                .csv_enrichment
                                .edge_code
                                .as_deref()
                                .map(|c| {
                                    tekton_core::edge_code::parse_edge_code_dominance(
                                        c,
                                        computed_ec.order,
                                    )
                                })
                                .unwrap_or(computed_ec.order)
                        });
                        let eff_edge_code = loaded
                            .csv_enrichment
                            .edge_code
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(computed_ec.code.as_str());
                        // Synchronizuj skupienie warstwy TYLKO w momencie zmiany aktywnego narzędzia,
                        // dzięki czemu ręczne klikanie oczu i wierszy w karcie Warstw zawsze działa swobodnie.
                        if self.viewport.active_parts_tool != self.prev_parts_tool {
                            let tool_layer = |t: crate::viewport::PartsCanvasTool| match t {
                                crate::viewport::PartsCanvasTool::ToggleEdgeBand => {
                                    Some(crate::layers::Layer::Band)
                                }
                                crate::viewport::PartsCanvasTool::AddBevel => {
                                    Some(crate::layers::Layer::Bevel)
                                }
                                crate::viewport::PartsCanvasTool::AddAllowance => {
                                    Some(crate::layers::Layer::Allowance)
                                }
                                crate::viewport::PartsCanvasTool::AddSlantStrip => {
                                    Some(crate::layers::Layer::Strip)
                                }
                                crate::viewport::PartsCanvasTool::AssignOpTarget => {
                                    Some(crate::layers::Layer::Machining)
                                }
                                _ => None,
                            };
                            let prev_l = tool_layer(self.prev_parts_tool);
                            let next_l = tool_layer(self.viewport.active_parts_tool);
                            match (prev_l, next_l) {
                                (None, Some(tl)) => {
                                    self.saved_layers_before_tool = Some(self.layers.clone());
                                    self.layers.set_focus(Some(tl));
                                }
                                (Some(_), Some(tl)) => {
                                    self.layers.set_focus(Some(tl));
                                }
                                (Some(_), None) => {
                                    if let Some(saved) = self.saved_layers_before_tool.take() {
                                        self.layers = saved;
                                    } else {
                                        self.layers.focus = None;
                                    }
                                }
                                (None, None) => {}
                            }
                            self.prev_parts_tool = self.viewport.active_parts_tool;
                        }
                        let overlay = PartsCsvOverlay {
                            route: loaded.effective_route(),
                            is_manual_route: loaded.route_override.is_some(),
                            csv_loaded: self.csv_viewer.document().is_some()
                                || !self.loaded_csv_groups.is_empty(),
                            csv_match: csv_match.as_ref(),
                            allowance: loaded.csv_enrichment.allowance.as_ref(),
                            edge_allowances: &loaded.edge_allowances,
                            slant_strips: &loaded.slant_strips,
                            edge_bevels: &loaded.edge_bevels,
                            surface_face: loaded.surface_face,
                            edge_code: Some(eff_edge_code),
                            edge_order: eff_edge_order,
                            panel_name: &loaded.file_stem,
                            side_profiles,
                            show_profile_xz: show_xz,
                            show_profile_yz: show_yz,
                            side_profile_cycle_state: cycle_vis,
                            strip_width_mm: self.parts_strip_width_mm,
                            strip_length_mm: self.parts_strip_length_mm,
                            layers: Some(&self.layers),
                            layers_open: self.layer_dock.open,
                        };
                        let canvas_rect = ui.available_rect_before_wrap();
                        let act = draw_cad_viewport(
                            ui,
                            &loaded.program,
                            &[],
                            &self.cfg,
                            &mut self.viewport,
                            &mut self.selection,
                            self.hover_edge_from_inspector,
                            self.hover_outline_seg_from_inspector,
                            false,
                            loaded.manual_skip,
                            false,
                            false,
                            self.layer_dock.open,
                            Some(&overlay),
                        );
                        let layer_counts: [usize; 6] = [
                            loaded.program.edges.active_count(),
                            loaded.edge_bevels.len(),
                            loaded.edge_allowances.len(),
                            loaded.slant_strips.len(),
                            loaded.program.operations.len(),
                            2,
                        ];
                        self.layer_dock
                            .show(ctx, canvas_rect, &mut self.layers, &layer_counts);
                        act
                    } else {
                        if !self.settings_dlg.open && !self.mill_dlg.is_open() && !self.csv_viewer.open {
                            let wants_kb = ctx.wants_keyboard_input();
                            if !wants_kb {
                                ctx.input_mut(|i| {
                                    if i.consume_key(egui::Modifiers::NONE, egui::Key::L) {
                                        self.layer_dock.open = !self.layer_dock.open;
                                    }
                                });
                            }
                        }
                        let passes = build_scx_passes(&loaded.program, &conv_opts);
                        let pass_idx = self.active_scx_pass.min(passes.len().saturating_sub(1));
                        let active_pass = &passes[pass_idx];
                        let manual_flips = loaded
                            .user_transforms
                            .iter()
                            .filter(|&&xf| xf == PanelTransform::FlipUpsideDown)
                            .count();
                        let is_upside_down_side =
                            (manual_flips % 2 == 1) ^ active_pass.is_second_side_pass;

                        let canvas_rect = ui.available_rect_before_wrap();
                        let act = draw_cad_viewport(
                            ui,
                            &active_pass.scx_program,
                            &active_pass.ghost_operations,
                            &self.cfg,
                            &mut self.viewport,
                            &mut self.selection,
                            self.hover_edge_from_inspector,
                            self.hover_outline_seg_from_inspector,
                            !loaded.user_transforms.is_empty(),
                            loaded.manual_skip,
                            is_upside_down_side,
                            active_pass.is_second_side_pass,
                            self.layer_dock.open,
                            None,
                        );
                        let mut drill_counts = [0usize; 7];
                        for op in &active_pass.scx_program.operations {
                            let k = LayerKind::of_op(op);
                            if let Some(idx) = LayerKind::ALL.iter().position(|&x| x == k) {
                                drill_counts[idx] += 1;
                            }
                        }
                        if let Some(idx) = LayerKind::ALL.iter().position(|&x| x == LayerKind::Edge) {
                            drill_counts[idx] = active_pass.scx_program.edges.active_count();
                        }
                        self.layer_dock.show_drill_layers(
                            ctx,
                            canvas_rect,
                            &mut self.viewport,
                            &drill_counts,
                        );
                        act
                    }
                } else {
                    let avail = ui.available_rect_before_wrap();
                    let (rect, _) = ui.allocate_exact_size(avail.size(), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 0.0_f32, BG_CANVAS);
                    ui_kit::draw_subtle_empty_hint(
                        ui,
                        rect,
                        "Wczytaj plik lub folder STEP (Ctrl+O), aby wyświetlić podgląd formatki",
                        "Przeciągnij i upuść pliki .STEP, .DXF, .CSV lub całe foldery tutaj",
                    );
                    ViewportAction::None
                };

                let center_rect = ui.max_rect();
                ui_kit::draw_toast_overlay(ui, center_rect);

                match vp_action {
                    ViewportAction::Transform(xf) => {
                        let is_mirror = matches!(
                            xf,
                            PanelTransform::MirrorTopBottom | PanelTransform::MirrorLeftRight
                        );
                        let blocked_p14 = is_mirror
                            && self.panels.get(self.selected_idx).is_some_and(|p| {
                                p.program
                                    .operations
                                    .iter()
                                    .any(|op| matches!(op, Operation::LamelloP14 { .. }))
                            });
                        if blocked_p14 {
                            self.set_status(
                                "Odbicie lustrzane jest zablokowane dla formatek z gniazdami Lamello P14",
                            );
                        } else {
                            self.push_undo(format!("orientacja {}", xf.short_chip_label()));
                            let opts = self.cfg.to_convert_options();
                            if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                                panel.apply_transform(xf, &opts);
                                self.selection = None;
                                let name = panel.program.name.clone();
                                self.set_status(format!(
                                    "Zmieniono orientację ({}) dla: {}",
                                    xf.short_chip_label(),
                                    name
                                ));
                            }
                        }
                    }
                    ViewportAction::ResetTransforms => {
                        self.push_undo("reset orientacji");
                        let opts = self.cfg.to_convert_options();
                        if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                            panel.reset_transforms(&opts);
                            self.selection = None;
                            let name = panel.program.name.clone();
                            self.set_status(format!(
                                "Przywrócono orientację domyślną dla: {}",
                                name
                            ));
                        }
                    }
                    ViewportAction::OpenMillEditor(pass_op_i) => {
                        self.mill_pre_edit_snap = Some(self.make_undo_snapshot("edycja ścieżki frezowania"));
                        if let Some(panel) = self.panels.get(self.selected_idx) {
                            let real_i = map_pass1_idx_to_program_idx(
                                &panel.program,
                                pass_op_i,
                                self.cfg.saw_blade_thickness,
                                self.cfg.max_saw_groove_width,
                            );
                            self.mill_dlg.open_for(real_i, &panel.program);
                        }
                    }
                    ViewportAction::ApplyOpAssign { op_idx, mode } => {
                        let conv_opts = self.cfg.to_convert_options();
                        let mut status_ok: Option<String> = None;
                        let mut status_warn: Option<String> = None;
                        let mut did_mutate = false;
                        // Wstępna walidacja bez tworzenia wpisu Undo przy zablokowanej operacji.
                        let check_res = self
                            .panels
                            .get(self.selected_idx)
                            .and_then(|p| p.program.operations.get(op_idx))
                            .map(|op| match mode {
                                OpAssignMode::Auto
                                | OpAssignMode::DrillScx
                                | OpAssignMode::Disable => Ok(()),
                                OpAssignMode::Nesting => {
                                    op.can_assign_nesting().map_err(|s| s.to_string())
                                }
                                OpAssignMode::Holes => {
                                    if op.can_toggle_hole_to_mill() {
                                        Ok(())
                                    } else {
                                        Err("Tryb OTWORY działa tylko dla otworów Ø ≥ 12.5 mm"
                                            .to_string())
                                    }
                                }
                            });
                        match check_res {
                            Some(Err(err_msg)) => {
                                status_warn = Some(err_msg);
                            }
                            Some(Ok(())) => {
                                self.push_undo("przypisanie obróbki do maszyny");
                                if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                                    let p_name = panel.program.name.clone();
                                    match mode {
                                        OpAssignMode::Auto => {
                                            if let Some(op) =
                                                panel.program.operations.get_mut(op_idx)
                                            {
                                                if op.op_target() != OpTarget::Auto {
                                                    op.set_op_target(OpTarget::Auto);
                                                    if let Some(d_op) =
                                                        panel.dxf_program.operations.get_mut(op_idx)
                                                    {
                                                        d_op.set_op_target(OpTarget::Auto);
                                                    }
                                                    did_mutate = true;
                                                    status_ok = Some(format!(
                                                        "{p_name}: operacja N{:03} → AUTO",
                                                        (op_idx + 1) * 10
                                                    ));
                                                }
                                            }
                                        }
                                        OpAssignMode::Nesting => {
                                            if let Some(op) =
                                                panel.program.operations.get_mut(op_idx)
                                            {
                                                if op.op_target() != OpTarget::Nesting {
                                                    op.set_op_target(OpTarget::Nesting);
                                                    if let Some(d_op) =
                                                        panel.dxf_program.operations.get_mut(op_idx)
                                                    {
                                                        d_op.set_op_target(OpTarget::Nesting);
                                                    }
                                                    did_mutate = true;
                                                    status_ok = Some(format!(
                                                        "{p_name}: operacja N{:03} → NESTING (DXF/CIX)",
                                                        (op_idx + 1) * 10
                                                    ));
                                                }
                                            }
                                        }
                                        OpAssignMode::DrillScx => {
                                            if let Some(op) =
                                                panel.program.operations.get_mut(op_idx)
                                            {
                                                if op.op_target() != OpTarget::DrillScx {
                                                    op.set_op_target(OpTarget::DrillScx);
                                                    if let Some(d_op) =
                                                        panel.dxf_program.operations.get_mut(op_idx)
                                                    {
                                                        d_op.set_op_target(OpTarget::DrillScx);
                                                    }
                                                    did_mutate = true;
                                                    status_ok = Some(format!(
                                                        "{p_name}: operacja N{:03} → WIERTARKA (SCX)",
                                                        (op_idx + 1) * 10
                                                    ));
                                                }
                                            }
                                        }
                                        OpAssignMode::Holes => {
                                            if let Some(Operation::VerticalDrill {
                                                mill_as_pocket,
                                                diameter,
                                                ..
                                            }) = panel.program.operations.get_mut(op_idx)
                                            {
                                                *mill_as_pocket = !*mill_as_pocket;
                                                let now_mill = *mill_as_pocket;
                                                let dia = *diameter;
                                                if let Some(Operation::VerticalDrill {
                                                    mill_as_pocket: d_mill,
                                                    ..
                                                }) = panel.dxf_program.operations.get_mut(op_idx)
                                                {
                                                    *d_mill = now_mill;
                                                }
                                                did_mutate = true;
                                                status_ok = Some(if now_mill {
                                                    format!(
                                                        "{p_name}: otwór Ø{dia:.1} N{:03} → frezowanie",
                                                        (op_idx + 1) * 10
                                                    )
                                                } else {
                                                    format!(
                                                        "{p_name}: otwór Ø{dia:.1} N{:03} → wiercenie",
                                                        (op_idx + 1) * 10
                                                    )
                                                });
                                            }
                                        }
                                        OpAssignMode::Disable => {
                                            if op_idx < panel.program.operations.len() {
                                                let now_disabled = !panel.program.is_op_disabled(op_idx);
                                                panel.program.set_op_disabled(op_idx, now_disabled);
                                                panel.dxf_program.set_op_disabled(op_idx, now_disabled);
                                                did_mutate = true;
                                                status_ok = Some(if now_disabled {
                                                    format!(
                                                        "{p_name}: operacja N{:03} → DEZAKTYWOWANA (bez obróbki; linie GEO na warstwie DEZAKTYWOWANE w DXF/CIX)",
                                                        (op_idx + 1) * 10
                                                    )
                                                } else {
                                                    format!(
                                                        "{p_name}: operacja N{:03} → przywrócona",
                                                        (op_idx + 1) * 10
                                                    )
                                                });
                                            }
                                        }
                                    }
                                    if did_mutate {
                                        recompute_panel_warnings(&mut panel.program, &conv_opts);
                                    }
                                }
                            }
                            None => {}
                        }
                        if let Some(msg) = status_warn {
                            self.set_status(msg.clone());
                            ui_kit::push_toast(ctx, ToastKind::Warning, msg);
                        } else if let Some(msg) = status_ok {
                            self.set_status(msg);
                        }
                    }
                    ViewportAction::ToggleLayers => {
                        self.layer_dock.open = !self.layer_dock.open;
                    }
                    ViewportAction::CycleRoute => {
                        self.push_undo("zmiana trasy formatki");
                        if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                            panel.cycle_route_override();
                            let lbl = panel.effective_route().full_label();
                            let name = panel.program.name.clone();
                            self.set_status(format!("Zmieniono trasę formatki {name} → {lbl}"));
                        }
                    }
                    ViewportAction::OpenCsvTable => {
                        self.open_csv_table_for_selected();
                    }
                    ViewportAction::CycleSideProfileView => {
                        self.parts_side_profile_cycle = match self.parts_side_profile_cycle {
                            0 => 1, // 1. klik: górny bok (X-Z)
                            1 => 2, // 2. klik: górny (X-Z) + lewy (Y-Z)
                            _ => 0, // 3. klik: brak widoków (strony ze skosem pozostają zablokowane jako widoczne)
                        };
                        let st_lbl = match self.parts_side_profile_cycle {
                            1 => "Widok boku: Górny (X-Z)",
                            2 => "Widok boków: Górny (X-Z) + Lewy (Y-Z)",
                            _ => "Widok boków: wyłączony (skosy pozostają widoczne)",
                        };
                        self.set_status(st_lbl);
                    }
                    ViewportAction::CycleSurfaceFace => {
                        self.push_undo("zmiana strony powierzchni (AKRYL / PLECY)");
                        let msg = if let Some(p) = self.panels.get_mut(self.selected_idx) {
                            p.surface_face = p.surface_face.cycle();
                            Some(format!(
                                "Strona formatki {}: {}",
                                p.program.name,
                                p.surface_face.label()
                            ))
                        } else {
                            None
                        };
                        if let Some(m) = msg {
                            self.set_status(m);
                        }
                    }
                    ViewportAction::SetSurfaceFace(sf) => {
                        self.push_undo("strona powierzchni formatki");
                        let msg = if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                            panel.surface_face = sf;
                            Some(format!(
                                "Strona płyty ({}): {}",
                                panel.program.name,
                                sf.label()
                            ))
                        } else {
                            None
                        };
                        if let Some(m) = msg {
                            self.set_status(m);
                        }
                    }
                    ViewportAction::SetStripDims { width_mm, length_mm } => {
                        self.parts_strip_width_mm = width_mm.clamp(10.0, 300.0);
                        self.parts_strip_length_mm = length_mm.clamp(20.0, 1000.0);
                    }
                    ViewportAction::SetEdgeOrder(ord) => {
                        self.push_undo("kolejność obrzeży 2D2K");
                        let drawer_dk = self.cfg.sticker_drawer_order_dk;
                        let msg = if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                            panel.edge_order_override = Some(ord);
                            let tpls = tekton_core::edge_code::default_part_edge_templates(drawer_dk);
                            let has_edges = panel.program.edges.active_count() > 0
                                || panel.dxf_program.outline.iter().any(|pt| pt.banded);
                            let new_code = tekton_core::edge_code::format_edge_code_with_order(
                                &panel.file_stem,
                                &panel.dxf_program.outline,
                                &panel.program.edges,
                                panel.dxf_program.length,
                                panel.dxf_program.width,
                                has_edges,
                                &tpls,
                                panel.edge_order_override,
                            )
                            .code;
                            panel.csv_enrichment.edge_code = Some(new_code.clone());
                            Some(format!(
                                "Nakładanie obrzeży ({}): {} · {}",
                                panel.program.name,
                                new_code,
                                ord.label()
                            ))
                        } else {
                            None
                        };
                        if let Some(m) = msg {
                            self.set_status(m);
                        }
                    }
                    ViewportAction::SetAllEdges(on) => {
                        self.push_undo(if on { "oklej 4 boki" } else { "wyczyść obrzeża" });
                        let drawer_dk = self.cfg.sticker_drawer_order_dk;
                        let msg = if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                            let val = if on { 1.0 } else { 0.0 };
                            for f in 1..=4u8 {
                                panel.program.edges.set(f, val);
                                panel.dxf_program.edges.set(f, val);
                                panel.edge_manual[(f - 1) as usize] = true;
                            }
                            for prog_ref in [&mut panel.program, &mut panel.dxf_program] {
                                for pt in &mut prog_ref.outline {
                                    if pt.bulge.abs() <= 1e-4 {
                                        pt.banded = on;
                                    }
                                }
                            }
                            let tpls = tekton_core::edge_code::default_part_edge_templates(drawer_dk);
                            let new_code = tekton_core::edge_code::format_edge_code_with_order(
                                &panel.file_stem,
                                &panel.dxf_program.outline,
                                &panel.program.edges,
                                panel.dxf_program.length,
                                panel.dxf_program.width,
                                true,
                                &tpls,
                                panel.edge_order_override,
                            )
                            .code;
                            panel.csv_enrichment.edge_code = Some(new_code.clone());
                            Some(format!(
                                "Obrzeża ({}): {} → {}",
                                panel.program.name,
                                if on { "wszystkie włączone" } else { "wyczyszczone" },
                                new_code
                            ))
                        } else {
                            None
                        };
                        if let Some(m) = msg {
                            self.set_status(m);
                        }
                    }
                    ViewportAction::ToggleEdgeBand {
                        seg_idx,
                        face,
                        force_remove,
                    } => {
                        self.push_undo("obrzeże formatki");
                        let is_sec = self.stage != AppStage::PartsCsv
                            && self
                                .panels
                                .get(self.selected_idx)
                                .map(|p| {
                                    let passes = build_scx_passes(
                                        &p.program,
                                        &self.cfg.to_convert_options(),
                                    );
                                    let pi = self
                                        .active_scx_pass
                                        .min(passes.len().saturating_sub(1));
                                    passes[pi].is_second_side_pass
                                })
                                .unwrap_or(false);
                        let drawer_dk = self.cfg.sticker_drawer_order_dk;
                        let msg = if let Some(panel) = self.panels.get_mut(self.selected_idx) {
                            let tpls =
                                tekton_core::edge_code::default_part_edge_templates(drawer_dk);
                            let status_txt = if face != 0 {
                                let real_face =
                                    map_pass_edge_face(&panel.program, is_sec, face);
                                let cur = panel.program.edges.get(real_face);
                                let cur_on = cur > 0.01;
                                // Sprawdź, czy 2. klik na już oklejonym boku ma przełączyć nakładanie narożników (2K2D ↔ 2D2K)
                                let mut switched_overlap = false;
                                if cur_on && !force_remove && self.stage == AppStage::PartsCsv {
                                    let is_horiz = real_face == 1 || real_face == 2;
                                    let has_other_axis = if is_horiz {
                                        panel.program.edges.get(3) > 0.01
                                            || panel.program.edges.get(4) > 0.01
                                    } else {
                                        panel.program.edges.get(1) > 0.01
                                            || panel.program.edges.get(2) > 0.01
                                    };
                                    if has_other_axis {
                                        let long_is_horiz =
                                            panel.program.length >= panel.program.width;
                                        let clicked_is_long =
                                            (is_horiz && long_is_horiz) || (!is_horiz && !long_is_horiz);
                                        let desired_ord = if clicked_is_long {
                                            tekton_core::edge_code::EdgeBandOrder::ShortThenLong
                                        } else {
                                            tekton_core::edge_code::EdgeBandOrder::LongThenShort
                                        };
                                        let cur_ord = panel.edge_order_override.unwrap_or_else(|| {
                                            let base_ord = tekton_core::edge_code::format_edge_code(
                                                &panel.file_stem,
                                                &panel.dxf_program.outline,
                                                &panel.program.edges,
                                                panel.dxf_program.length,
                                                panel.dxf_program.width,
                                                true,
                                                &tpls,
                                            )
                                            .order;
                                            panel
                                                .csv_enrichment
                                                .edge_code
                                                .as_deref()
                                                .map(|c| {
                                                    tekton_core::edge_code::parse_edge_code_dominance(
                                                        c,
                                                        base_ord,
                                                    )
                                                })
                                                .unwrap_or(base_ord)
                                        });
                                        if cur_ord != desired_ord {
                                            panel.edge_order_override = Some(desired_ord);
                                            switched_overlap = true;
                                        }
                                    }
                                }

                                if switched_overlap {
                                    if self.stage != AppStage::PartsCsv {
                                        self.selection = Some(Selection::Edge(face));
                                    }
                                    format!(
                                        "Nakładanie narożników przełączone na F{real_face} ({})",
                                        panel.program.name
                                    )
                                } else {
                                    let new_on = !force_remove && !cur_on;
                                    let val = if new_on { 1.0 } else { 0.0 };
                                    panel.program.edges.set(real_face, val);
                                    panel.dxf_program.edges.set(real_face, val);
                                    panel.edge_manual[(real_face - 1) as usize] = true;
                                    for prog_ref in [&mut panel.program, &mut panel.dxf_program] {
                                        let n = prog_ref.outline.len();
                                        let l = prog_ref.length;
                                        let w = prog_ref.width;
                                        if n >= 3 {
                                            let tol = 1.0_f64;
                                            for i in 0..n {
                                                if prog_ref.outline[i].bulge.abs() > 1e-4 {
                                                    continue;
                                                }
                                                let a = prog_ref.outline[i];
                                                let b = prog_ref.outline[(i + 1) % n];
                                                let on_f = match real_face {
                                                    1 => (a.y - w).abs() < tol && (b.y - w).abs() < tol,
                                                    2 => a.y.abs() < tol && b.y.abs() < tol,
                                                    3 => (a.x - l).abs() < tol && (b.x - l).abs() < tol,
                                                    4 => a.x.abs() < tol && b.x.abs() < tol,
                                                    _ => false,
                                                };
                                                if on_f {
                                                    prog_ref.outline[i].banded = new_on;
                                                }
                                            }
                                        }
                                    }
                                    if self.stage != AppStage::PartsCsv {
                                        self.selection = Some(Selection::Edge(face));
                                    }
                                    format!(
                                        "Obrzeże F{real_face}: {} ({})",
                                        if new_on { "włączone" } else { "wyłączone" },
                                        panel.program.name
                                    )
                                }
                            } else if let Some(si) = seg_idx {
                                let n = panel.program.outline.len();
                                let mut new_on = false;
                                if n >= 3 && si < n {
                                    let real_idx = if is_sec {
                                        (2 * n - 2 - si) % n
                                    } else {
                                        si
                                    };
                                    new_on = !force_remove && !panel.program.outline[real_idx].banded;
                                    panel.program.outline[real_idx].banded = new_on;
                                    if real_idx < panel.dxf_program.outline.len() {
                                        panel.dxf_program.outline[real_idx].banded = new_on;
                                    }
                                }
                                format!(
                                    "Obrzeże skośne: {} ({})",
                                    if new_on { "włączone" } else { "wyłączone" },
                                    panel.program.name
                                )
                            } else {
                                String::new()
                            };

                            // Przelicz na bieżąco kod 2D2K po zmianie obrzeży lub nakładania
                            let has_edges = panel.program.edges.active_count() > 0
                                || panel.dxf_program.outline.iter().any(|pt| pt.banded);
                            let new_code = tekton_core::edge_code::format_edge_code_with_order(
                                &panel.file_stem,
                                &panel.dxf_program.outline,
                                &panel.program.edges,
                                panel.dxf_program.length,
                                panel.dxf_program.width,
                                has_edges,
                                &tpls,
                                panel.edge_order_override,
                            )
                            .code;
                            panel.csv_enrichment.edge_code = Some(new_code);
                            Some(status_txt)
                        } else {
                            None
                        };
                        if let Some(m) = msg.filter(|s| !s.is_empty()) {
                            self.set_status(m);
                        }
                    }
                    ViewportAction::ToggleEdgeAllowance {
                        seg_idx,
                        face,
                        amount_mm,
                    } => {
                        self.push_undo("naddatek na bok");
                        let msg = if let Some(p) = self.panels.get_mut(self.selected_idx) {
                            let existing_pos = p.edge_allowances.iter().position(|a| {
                                (seg_idx.is_some() && a.seg_idx == seg_idx)
                                    || (face != 0 && a.face == face)
                            });
                            let side_lbl = if face != 0 {
                                format!("F{face}")
                            } else {
                                "skos".to_string()
                            };
                            let pname = p.program.name.clone();
                            if let Some(pos) = existing_pos {
                                if (p.edge_allowances[pos].amount_mm - amount_mm).abs() < 0.5 {
                                    p.edge_allowances.remove(pos);
                                    Some(format!("Usunięto naddatek z boku {side_lbl} ({pname})"))
                                } else {
                                    p.edge_allowances[pos].amount_mm = amount_mm;
                                    Some(format!(
                                        "Zmieniono naddatek boku {side_lbl} → +{amount_mm:.0} mm ({pname})"
                                    ))
                                }
                            } else {
                                p.edge_allowances.push(
                                    tekton_core::step_csv_pairing::EdgeAllowance {
                                        seg_idx,
                                        face,
                                        amount_mm,
                                    },
                                );
                                Some(format!(
                                    "Dodano naddatek +{amount_mm:.0} mm na bok {side_lbl} ({pname})"
                                ))
                            }
                        } else {
                            None
                        };
                        if let Some(m) = msg {
                            self.set_status(m);
                        }
                    }
                    ViewportAction::ToggleSlantStrip { seg_idx, slant_no } => {
                        self.push_undo("listwa ochronna przy skosie");
                        let sw = self.parts_strip_width_mm.clamp(30.0, 250.0);
                        let sl = self.parts_strip_length_mm.clamp(80.0, 600.0);
                        let msg = if let Some(p) = self.panels.get_mut(self.selected_idx) {
                            let pname = p.program.name.clone();
                            if let Some(pos) =
                                p.slant_strips.iter().position(|s| s.seg_idx == seg_idx)
                            {
                                p.slant_strips.remove(pos);
                                Some(format!("Usunięto listwę ochronną S{slant_no} ({pname})"))
                            } else if let Some(st) =
                                tekton_core::step_csv_pairing::compute_obtuse_slant_strip(
                                    &p.program.outline,
                                    p.program.length,
                                    p.program.width,
                                    seg_idx,
                                    slant_no,
                                    sw,
                                    sl,
                                )
                            {
                                let ftag = if st.adj_face != 0 {
                                    format!("LST-F{}", st.adj_face)
                                } else {
                                    format!("LST-S{slant_no}")
                                };
                                p.slant_strips.push(st);
                                Some(format!(
                                    "Dodano listwę ochronną {ftag} ({sw:.0}×{sl:.0} mm) — trafi jako powiązany element do Nestingu"
                                ))
                            } else {
                                Some("Nie udało się wyznaczyć kąta rozwartego dla tego skosu".to_string())
                            }
                        } else {
                            None
                        };
                        if let Some(m) = msg {
                            self.set_status(m);
                        }
                    }
                    ViewportAction::ToggleEdgeBevel {
                        seg_idx,
                        face,
                        angle_deg,
                        positive,
                    } => {
                        self.push_undo("skos krawędzi przez grubość");
                        let drawer_dk = self.cfg.sticker_drawer_order_dk;
                        let apply_band = |p: &mut LoadedStepPanel, f: u8, si: Option<usize>, on: bool| {
                            if f != 0 {
                                let val = if on { 1.0 } else { 0.0 };
                                p.program.edges.set(f, val);
                                p.dxf_program.edges.set(f, val);
                                p.edge_manual[(f - 1) as usize] = true;
                                for prog_ref in [&mut p.program, &mut p.dxf_program] {
                                    let n = prog_ref.outline.len();
                                    let l = prog_ref.length;
                                    let w = prog_ref.width;
                                    if n >= 3 {
                                        let tol = 1.0_f64;
                                        for i in 0..n {
                                            if prog_ref.outline[i].bulge.abs() > 1e-4 {
                                                continue;
                                            }
                                            let a = prog_ref.outline[i];
                                            let b = prog_ref.outline[(i + 1) % n];
                                            let on_f = match f {
                                                1 => (a.y - w).abs() < tol && (b.y - w).abs() < tol,
                                                2 => a.y.abs() < tol && b.y.abs() < tol,
                                                3 => (a.x - l).abs() < tol && (b.x - l).abs() < tol,
                                                4 => a.x.abs() < tol && b.x.abs() < tol,
                                                _ => false,
                                            };
                                            if on_f {
                                                prog_ref.outline[i].banded = on;
                                            }
                                        }
                                    }
                                }
                            } else if let Some(idx) = si {
                                if idx < p.program.outline.len() {
                                    p.program.outline[idx].banded = on;
                                }
                                if idx < p.dxf_program.outline.len() {
                                    p.dxf_program.outline[idx].banded = on;
                                }
                            }
                            let tpls = tekton_core::edge_code::default_part_edge_templates(drawer_dk);
                            let has_edges = p.program.edges.active_count() > 0
                                || p.dxf_program.outline.iter().any(|pt| pt.banded);
                            let new_code = tekton_core::edge_code::format_edge_code_with_order(
                                &p.file_stem,
                                &p.dxf_program.outline,
                                &p.program.edges,
                                p.dxf_program.length,
                                p.dxf_program.width,
                                has_edges,
                                &tpls,
                                p.edge_order_override,
                            )
                            .code;
                            p.csv_enrichment.edge_code = Some(new_code);
                        };
                        let msg = if let Some(p) = self.panels.get_mut(self.selected_idx) {
                            let route_before = p.effective_route();
                            let pname = p.program.name.clone();
                            let side_lbl = if face != 0 {
                                format!("F{face}")
                            } else {
                                "skos".to_string()
                            };
                            let dir_lbl = if positive { "pozytywny (góra)" } else { "negatywny (dół)" };
                            let existing_pos = p.edge_bevels.iter().position(|b| {
                                (seg_idx.is_some() && b.seg_idx == seg_idx)
                                    || (face != 0 && b.face == face)
                            });
                            let base_msg = if angle_deg.abs() < 0.05 {
                                // Ustawienie 0° usuwa skos ze wskazanego boku (i przywraca obrzeże, jeśli wcześniej było)
                                if let Some(pos) = existing_pos {
                                    let removed = p.edge_bevels.remove(pos);
                                    if removed.had_edge_band {
                                        apply_band(p, removed.face, removed.seg_idx, true);
                                    }
                                    Some(format!("Usunięto skos z boku {side_lbl} ({pname})"))
                                } else {
                                    Some(format!("Bok {side_lbl} nie ma skosu do usunięcia"))
                                }
                            } else if let Some(pos) = existing_pos {
                                let cur = &p.edge_bevels[pos];
                                if (cur.angle_deg - angle_deg).abs() < 0.2 && cur.positive == positive {
                                    let removed = p.edge_bevels.remove(pos);
                                    if removed.had_edge_band {
                                        apply_band(p, removed.face, removed.seg_idx, true);
                                    }
                                    Some(format!("Usunięto skos z boku {side_lbl} ({pname})"))
                                } else {
                                    p.edge_bevels[pos].angle_deg = angle_deg;
                                    p.edge_bevels[pos].positive = positive;
                                    Some(format!(
                                        "Zmieniono skos boku {side_lbl} → {angle_deg:.1}° {dir_lbl} ({pname})"
                                    ))
                                }
                            } else {
                                let had_edge_band = if face != 0 {
                                    p.program.edges.get(face) > 0.01
                                } else if let Some(idx) = seg_idx {
                                    p.program.outline.get(idx).is_some_and(|pt| pt.banded)
                                } else {
                                    false
                                };
                                p.edge_bevels.push(tekton_core::step_csv_pairing::EdgeBevel {
                                    seg_idx,
                                    face,
                                    angle_deg,
                                    positive,
                                    had_edge_band,
                                });
                                if had_edge_band {
                                    apply_band(p, face, seg_idx, false);
                                }
                                // Jeśli użytkownik wcześniej ręcznie wyłączył widoki boków, wróć do Auto,
                                // aby od razu pokazać ścięcie na przekroju bocznym!
                                if self.parts_side_profile_cycle == 3 {
                                    self.parts_side_profile_cycle = 0;
                                }
                                Some(format!(
                                    "Dodano skos {angle_deg:.1}° {dir_lbl} na bok {side_lbl} ({pname})"
                                ))
                            };
                            let route_after = p.effective_route();
                            base_msg.map(|m| {
                                if route_before != route_after
                                    && route_after == MachiningRoute::DrillMachine
                                {
                                    format!("{m} · 2 zacięcia po przeciwnych stronach → trasa Wiertarka")
                                } else if route_before != route_after {
                                    format!("{m} · trasa → {}", route_after.full_label())
                                } else {
                                    m
                                }
                            })
                        } else {
                            None
                        };
                        if let Some(m) = msg {
                            self.set_status(m);
                        }
                    }
                    ViewportAction::None => {}
                }
            });
    }

    fn draw_step_conflict_modal(&mut self, ctx: &egui::Context) {
        if self.pending_step_conflicts.is_empty() {
            return;
        }
        let count = self.pending_step_conflicts.len();
        let stems: Vec<String> = self
            .pending_step_conflicts
            .iter()
            .map(|c| c.file_stem.clone())
            .collect();

        let mut act_apply = false;
        let mut act_discard = false;
        let apply_lbl = format!("Nałóż zapisane dane ({count})");

        let closed = show_modal_dlg(
            ctx,
            "dlg_tek_part_step_conflict",
            "Zmodyfikowane pliki STEP — wykryto zapis tekton.tek-part",
            520.0,
            |ui| {
                ui.label(
                    RichText::new(format!(
                        "Poniższe pliki .step ({count}) zostały zmienione na dysku od ostatniego zapisu {TEK_PARTS_FILENAME}:"
                    ))
                    .size(FS_MD)
                    .color(TX),
                );
                ui.add_space(6.0);
                Frame::NONE
                    .fill(BG_0)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ScrollArea::vertical()
                            .id_salt("tek_part_conflict_scroll")
                            .max_height(180.0)
                            .show(ui, |ui| {
                                for s in &stems {
                                    ui.label(
                                        RichText::new(format!("• {s}"))
                                            .monospace()
                                            .size(FS_SM)
                                            .color(WARN),
                                    );
                                }
                            });
                    });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Czy nałożyć wcześniej zapisane ustawienia z trybu Formatka (obrzeża, naddatki, skosy, listwy, trasa, strona) na nową geometrię STEP?",
                    )
                    .size(FS_SM)
                    .color(TX_2),
                );
            },
            |ui| {
                if btn(
                    ui,
                    BtnSpec::primary("btn_conflict_apply", &apply_lbl).icon(Icon::Check),
                )
                .clicked()
                {
                    act_apply = true;
                }
                if btn(
                    ui,
                    BtnSpec::ghost("btn_conflict_clean", "Wczytaj zmienione na czysto"),
                )
                .clicked()
                {
                    act_discard = true;
                }
            },
        );

        if act_apply {
            let opts = self.cfg.to_convert_options();
            let conflicts = std::mem::take(&mut self.pending_step_conflicts);
            let mut applied = 0usize;
            for c in conflicts {
                if let Some(panel) = self.panels.get_mut(c.panel_idx) {
                    c.saved.apply_to_loaded(panel, &opts);
                    applied += 1;
                }
            }
            self.save_tek_parts_now(false, None);
            let msg = format!(
                "Nałożono zapisane dane z {TEK_PARTS_FILENAME} na {applied} zmodyfikowanych plików STEP"
            );
            self.set_status(msg.clone());
            ui_kit::push_toast(ctx, ToastKind::Success, msg);
        } else if act_discard || closed {
            self.pending_step_conflicts.clear();
            self.sync_parts_hash_clean();
            self.set_status("Zmodyfikowane pliki STEP wczytano na czysto");
        }
    }

    fn draw_modals(&mut self, ctx: &egui::Context) {
        self.draw_pairing_modal_if_open(ctx);
        let Some(modal) = self.active_modal else {
            return;
        };

        match modal {
            ActiveModal::About => {
                let mut close_req = false;
                let upd_status = self.updater.status();
                let mut trigger_upd_check = false;
                let mut trigger_self_update: Option<crate::updater::ReleaseInfo> = None;
                let mut open_upd_url: Option<String> = None;
                let closed = show_modal_dlg(
                    ctx,
                    "dlg_about",
                    "O programie",
                    500.0,
                    |ui| {
                        ui.label(
                            RichText::new(format!("Tekton v{}", env!("CARGO_PKG_VERSION")))
                                .strong()
                                .color(TX),
                        );
                        ui.add_space(4.0_f32);
                        ui.label(
                            RichText::new(
                                "Natywna aplikacja produkcyjna CNC (STEP B-Rep, CSV, 6-stronna wiertarka SCX, True-Shape Nesting 2D, Rozkrój CIX, naklejki BiessePrint i raporty A4).",
                            )
                            .color(TX_2),
                        );
                        ui.add_space(8.0_f32);
                        match &upd_status {
                            UpdateStatus::Idle => {
                                ui.label(
                                    RichText::new("Aktualizacje: nie sprawdzano")
                                        .size(FS_SM)
                                        .color(TX_3),
                                );
                            }
                            UpdateStatus::Checking => {
                                ui.label(
                                    RichText::new("Sprawdzanie najnowszej wersji na GitHub Releases…")
                                        .size(FS_SM)
                                        .color(ACC_2),
                                );
                            }
                            UpdateStatus::Downloading { tag_name } => {
                                ui.label(
                                    RichText::new(format!(
                                        "Pobieranie {tag_name}… Po zakończeniu program zamknie się i uruchomi ponownie."
                                    ))
                                    .size(FS_SM)
                                    .color(ACC_2),
                                );
                            }
                            UpdateStatus::ReadyToRestart => {
                                ui.label(
                                    RichText::new("Instalowanie aktualizacji i restart…")
                                        .size(FS_SM)
                                        .color(OK),
                                );
                            }
                            UpdateStatus::UpToDate { latest_tag } => {
                                ui.label(
                                    RichText::new(format!(
                                        "Masz najnowszą wersję (GitHub: {latest_tag})"
                                    ))
                                    .size(FS_SM)
                                    .color(OK),
                                );
                            }
                            UpdateStatus::Available(rel) => {
                                ui.label(
                                    RichText::new(format!(
                                        "Dostępna nowa wersja: {} ({})",
                                        rel.tag_name, rel.name
                                    ))
                                    .strong()
                                    .size(FS_SM)
                                    .color(Color32::from_rgb(94, 234, 212)),
                                );
                            }
                            UpdateStatus::Error(err) => {
                                ui.label(
                                    RichText::new(format!("Nie udało się sprawdzić aktualizacji: {err}"))
                                        .size(FS_SM)
                                        .color(WARN),
                                );
                            }
                        }
                        ui.add_space(6.0_f32);
                        ui.label(
                            RichText::new(format!(
                                "Plik konfiguracji: {}",
                                self.cfg_path.display()
                            ))
                            .monospace()
                            .size(FS_SM)
                            .color(TX_3),
                        );
                    },
                    |ui| {
                        if let UpdateStatus::Available(ref rel) = upd_status {
                            if rel.download_url.is_some() {
                                if btn(
                                    ui,
                                    BtnSpec::primary(
                                        "dlg_about_inst",
                                        &format!("Aktualizuj teraz ({})", rel.tag_name),
                                    ),
                                )
                                .clicked()
                                {
                                    trigger_self_update = Some(rel.clone());
                                }
                            }
                            if btn(ui, BtnSpec::new("dlg_about_dl", "Strona GitHub")).clicked() {
                                open_upd_url = Some(rel.html_url.clone());
                            }
                        }
                        let busy = matches!(
                            upd_status,
                            UpdateStatus::Checking
                                | UpdateStatus::Downloading { .. }
                                | UpdateStatus::ReadyToRestart
                        );
                        if btn(
                            ui,
                            BtnSpec::new("dlg_about_chk", "Sprawdź aktualizacje")
                                .icon(Icon::Refresh)
                                .enabled(!busy),
                        )
                        .clicked()
                        {
                            trigger_upd_check = true;
                        }
                        if btn(ui, BtnSpec::new("dlg_about_ok", "Zamknij")).clicked() {
                            close_req = true;
                        }
                    },
                );
                if let Some(rel) = trigger_self_update {
                    let tag = rel.tag_name.clone();
                    self.updater
                        .download_and_apply_update(rel, Some(ctx.clone()));
                    self.set_status(format!("Pobieranie aktualizacji {tag} z GitHub Releases…"));
                }
                if trigger_upd_check {
                    self.updater
                        .check_in_background(env!("CARGO_PKG_VERSION"), Some(ctx.clone()));
                }
                if let Some(url) = open_upd_url {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
                if closed || close_req {
                    self.active_modal = None;
                }
            }
            ActiveModal::Shortcuts => {
                let mut close_req = false;
                let closed = show_modal_dlg(
                    ctx,
                    "dlg_shortcuts",
                    "Skróty klawiszowe i sterowanie myszą",
                    560.0,
                    |ui| {
                        let rows = [
                            ("Ctrl+O", "Otwórz folder z plikami STEP"),
                            ("Ctrl+Shift+O", "Otwórz projekt Tekton (.tek)"),
                            ("Ctrl+S", "Zapisz projekt Tekton (.tek)"),
                            ("Ctrl+Shift+S", "Zapisz projekt Tekton jako (.tek)…"),
                            ("Ctrl+L", "Wczytaj plik CSV obrzeży / pozycji"),
                            ("Ctrl+Z / Ctrl+Y", "Cofnij / Ponów ostatnią zmianę"),
                            ("Ctrl+,", "Otwórz Ustawienia programu"),
                            ("F5", "Przelicz ponownie geometrię B-Rep"),
                            ("F8", "Przełącz tryb Nesting 2D"),
                            ("1 / 2 / 3 / 4", "Widok X-Ray / Góra / Dół / Podgląd 2D DXF"),
                            ("F / Dwuklik ŚPM", "Dopasuj widok do ekranu"),
                            ("G", "Włącz / wyłącz siatkę CAD"),
                            ("Kółko myszy", "Zoom do pozycji kursora"),
                            ("ŚPM / Spacja+LPM", "Przesuwanie widoku (Pan)"),
                            ("PPM", "Menu kontekstowe obiektu pod kursorem"),
                            ("R (w Nestingu)", "Obrót formatki o 90°"),
                        ];
                        ScrollArea::vertical()
                            .id_salt("shortcuts_scroll")
                            .max_height(340.0)
                            .show(ui, |ui| {
                                for (k, desc) in rows {
                                    let w = ui.available_width();
                                    let (r, _) =
                                        ui.allocate_exact_size(Vec2::new(w, 24.0), egui::Sense::hover());
                                    ui.painter().line_segment(
                                        [r.left_bottom(), r.right_bottom()],
                                        Stroke::new(1.0_f32, Color32::from_rgb(28, 28, 28)),
                                    );
                                    ui.painter().text(
                                        egui::pos2(r.left() + 6.0, r.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        k,
                                        egui::FontId::monospace(FS_SM),
                                        ACC_2,
                                    );
                                    ui.painter().text(
                                        egui::pos2(r.left() + 150.0, r.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        desc,
                                        egui::FontId::proportional(FS_MD),
                                        TX,
                                    );
                                }
                            });
                    },
                    |ui| {
                        if btn(ui, BtnSpec::primary("dlg_sc_ok", "Zamknij")).clicked() {
                            close_req = true;
                        }
                    },
                );
                if closed || close_req {
                    self.active_modal = None;
                }
            }
            ActiveModal::Export(kind) => {
                self.draw_export_modal(ctx, kind);
            }
        }
    }

    fn launch_step_csv_pairing(&mut self) {
        if self.panels.is_empty() {
            self.set_status("Wczytaj najpierw pliki STEP, aby sparować je z CSV");
            return;
        }

        // Użyj aktualnie wczytanego CSV, a jeśli brak — otwórz okno wyboru pliku CSV
        if self.csv_viewer.document().is_none() && self.loaded_csv_groups.is_empty() {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Wybierz plik .CSV do parowania ze STEP")
                .add_filter("CSV (*.csv)", &["csv", "CSV"]);
            if let Some(dir) = existing_dir(&self.cfg.default_csv_dir) {
                dlg = dlg.set_directory(dir);
            } else if let Some(dir) = existing_dir(&self.cfg.default_open_dir) {
                dlg = dlg.set_directory(dir);
            }
            let Some(file) = dlg.pick_file() else {
                return;
            };
            if let Err(err) = self.attach_csv_file(file) {
                self.set_status(format!("Błąd wczytywania CSV: {err}"));
                return;
            }
        }

        let inputs: Vec<tekton_core::step_csv_pairing::StepPanelInput<'_>> = self
            .panels
            .iter()
            .enumerate()
            .map(|(idx, p)| tekton_core::step_csv_pairing::StepPanelInput {
                panel_idx: idx,
                file_stem: &p.file_stem,
                dxf_program: &p.dxf_program,
                edges: &p.program.edges,
                route: p.effective_route(),
            })
            .collect();

        if !self.loaded_csv_groups.is_empty() {
            if self.loaded_csv_groups.len() == 1 {
                let grp = &self.loaded_csv_groups[0];
                let report = tekton_core::step_csv_pairing::run_step_csv_pairing(
                    &inputs,
                    &grp.doc,
                    &grp.filename,
                    self.cfg.sticker_drawer_order_dk,
                );
                self.pairing_modal = Some(PairingModalState::new(
                    grp.doc.clone(),
                    report,
                    Some(grp.path.clone()),
                ));
            } else {
                let csv_refs: Vec<(
                    &CsvTableDocument,
                    &str,
                    Option<&tekton_core::step_csv_pairing::CsvColumnMap>,
                )> = self
                    .loaded_csv_groups
                    .iter()
                    .map(|g| (&g.doc, g.filename.as_str(), None))
                    .collect();
                let (per_csv, unmatched) =
                    tekton_core::step_csv_pairing::partition_panels_across_csvs(
                        &inputs,
                        &csv_refs,
                        self.cfg.sticker_drawer_order_dk,
                    );
                let mut entries = Vec::with_capacity(self.loaded_csv_groups.len());
                for (gi, grp) in self.loaded_csv_groups.iter().enumerate() {
                    let sub_inputs: Vec<tekton_core::step_csv_pairing::StepPanelInput<'_>> =
                        per_csv[gi]
                            .iter()
                            .filter_map(|&pi| inputs.get(pi).cloned())
                            .collect();
                    let report = tekton_core::step_csv_pairing::run_step_csv_pairing(
                        &sub_inputs,
                        &grp.doc,
                        &grp.filename,
                        self.cfg.sticker_drawer_order_dk,
                    );
                    entries.push(PairingCsvEntry {
                        filename: grp.filename.clone(),
                        column_map: report.column_map.clone(),
                        client_input: report.detected_client.clone(),
                        order_input: report.detected_order.clone(),
                        fallback_material_input: String::new(),
                        source_doc: grp.doc.clone(),
                        report,
                        source_csv_path: Some(grp.path.clone()),
                    });
                }
                self.pairing_modal =
                    Some(PairingModalState::from_entries(entries, unmatched.len()));
            }
            return;
        }

        let Some(doc) = self.csv_viewer.document() else {
            self.set_status("Brak wczytanego dokumentu CSV");
            return;
        };
        let doc_clone = doc.clone();
        let csv_path = self.nesting.loaded_csv_path.clone();
        let csv_name = csv_path
            .as_ref()
            .and_then(|pp| pp.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("zamowienie.csv")
            .to_string();

        let report = tekton_core::step_csv_pairing::run_step_csv_pairing(
            &inputs,
            &doc_clone,
            &csv_name,
            self.cfg.sticker_drawer_order_dk,
        );
        self.pairing_modal = Some(PairingModalState::new(doc_clone, report, csv_path));
    }

    fn apply_pairing_report(
        &mut self,
        report: &tekton_core::step_csv_pairing::StepCsvPairingReport,
        fallback_material: &str,
    ) {
        self.push_undo("parowanie STEP ↔ CSV");
        let mut updated = 0usize;
        let mut allow_cnt = 0usize;
        let mut hdf_cnt = 0usize;
        let mut acrylic_cnt = 0usize;
        let fallback_mat_trimmed = fallback_material.trim();
        for row in &report.rows {
            let Some(p_idx) = row.panel_idx else {
                continue;
            };
            let Some(panel) = self.panels.get_mut(p_idx) else {
                continue;
            };

            // Uzupełnij materiał z CSV (lub wpisany ręcznie domyślny materiał)
            let eff_mat = if !row.csv_material.trim().is_empty() {
                row.csv_material.trim()
            } else {
                fallback_mat_trimmed
            };
            if !eff_mat.is_empty() {
                panel.program.material = Some(eff_mat.to_string());
                panel.dxf_program.material = Some(eff_mat.to_string());
            }
            // Słój z CSV (jeśli ustawiony w CSV)
            if row.csv_grain != GrainDirection::None {
                panel.program.grain = row.csv_grain;
                panel.dxf_program.grain = row.csv_grain;
            }
            // Reguła 1: HDF / 3 mm — odgórne usunięcie obrzeży z STEP i CSV
            if row.force_no_edges_hdf {
                panel.program.edges = tekton_core::model::EdgeBanding::default();
                panel.dxf_program.edges = tekton_core::model::EdgeBanding::default();
                panel.edge_manual = [false; 4];
                for pt in &mut panel.program.outline {
                    pt.banded = false;
                }
                for pt in &mut panel.dxf_program.outline {
                    pt.banded = false;
                }
                hdf_cnt += 1;
            } else if let Some(ov_edges) = row.effective_edges_override() {
                // Obrzeża z CSV tylko przy CsvFallback lub ręcznym wyborze CSV w modalu
                panel.program.edges = ov_edges.clone();
                panel.dxf_program.edges = ov_edges;
            }

            // Reguła 2: AKRYL — automatyczne ustawienie górnej strony jako AKRYL
            if let Some(sf) = row.detected_surface_face {
                panel.surface_face = sf;
                acrylic_cnt += 1;
            }

            if row.allowance.is_some() {
                allow_cnt += 1;
            }

            panel.csv_enrichment = tekton_core::step_csv_pairing::StepCsvEnrichment {
                code: (!row.code.is_empty()).then(|| row.code.clone()),
                description: (!row.csv_description.is_empty()).then(|| row.csv_description.clone()),
                cabinet_no: (!row.csv_cabinet.is_empty()).then(|| row.csv_cabinet.clone()),
                room: (!row.csv_room.is_empty()).then(|| row.csv_room.clone()),
                comment: (!row.csv_comment.is_empty()).then(|| row.csv_comment.clone()),
                pdf_item_no: (!row.csv_pdf_no.is_empty()).then(|| row.csv_pdf_no.clone()),
                qty: row.csv_qty,
                edge_code: Some(row.resolved_edge_code.clone()),
                allowance: row.allowance.clone(),
            };
            updated += 1;
        }
        let mut extra_tags = Vec::new();
        if hdf_cnt > 0 {
            extra_tags.push(format!("HDF/3mm bez obrzeża: {hdf_cnt}"));
        }
        if acrylic_cnt > 0 {
            extra_tags.push(format!("AKRYL góra: {acrylic_cnt}"));
        }
        let extra_suffix = if extra_tags.is_empty() {
            String::new()
        } else {
            format!(" · {}", extra_tags.join(", "))
        };
        self.set_status(format!(
            "Zastosowano parowanie STEP ↔ CSV i przepisano CSV na standard Tekton: {updated} formatek (OK: {}, Naddatki: {allow_cnt}, Ostrzeżenia: {}{extra_suffix})",
            report.ok_count, report.warning_count
        ));
    }

    fn draw_pairing_modal_if_open(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.pairing_modal.take() else {
            return;
        };
        let act = draw_pairing_modal(ctx, &mut state);
        match act {
            PairingModalAction::None => {
                self.pairing_modal = Some(state);
            }
            PairingModalAction::Cancel => {
                // Zamknij bez zapisywania zmian
            }
            PairingModalAction::SelectPanel(p_idx) => {
                if p_idx < self.panels.len() {
                    self.selected_idx = p_idx;
                    self.selection = None;
                }
                self.pairing_modal = Some(state);
            }
            PairingModalAction::RecomputePairing => {
                state.sync_active_to_entries();
                let inputs: Vec<tekton_core::step_csv_pairing::StepPanelInput<'_>> = self
                    .panels
                    .iter()
                    .enumerate()
                    .map(|(idx, p)| tekton_core::step_csv_pairing::StepPanelInput {
                        panel_idx: idx,
                        file_stem: &p.file_stem,
                        dxf_program: &p.dxf_program,
                        edges: &p.program.edges,
                        route: p.effective_route(),
                    })
                    .collect();
                if state.entries.len() > 1 {
                    let csv_refs: Vec<(
                        &CsvTableDocument,
                        &str,
                        Option<&tekton_core::step_csv_pairing::CsvColumnMap>,
                    )> = state
                        .entries
                        .iter()
                        .map(|e| (&e.source_doc, e.filename.as_str(), Some(&e.column_map)))
                        .collect();
                    let (per_csv, unmatched) =
                        tekton_core::step_csv_pairing::partition_panels_across_csvs(
                            &inputs,
                            &csv_refs,
                            self.cfg.sticker_drawer_order_dk,
                        );
                    state.unmatched_step_count = unmatched.len();
                    for (ei, entry) in state.entries.iter_mut().enumerate() {
                        let sub_inputs: Vec<tekton_core::step_csv_pairing::StepPanelInput<'_>> =
                            per_csv[ei]
                                .iter()
                                .filter_map(|&pi| inputs.get(pi).cloned())
                                .collect();
                        entry.report = tekton_core::step_csv_pairing::run_step_csv_pairing_with_map(
                            &sub_inputs,
                            &entry.source_doc,
                            &entry.filename,
                            self.cfg.sticker_drawer_order_dk,
                            &entry.column_map,
                        );
                    }
                    if let Some(active) = state.entries.get(state.active_entry_idx) {
                        state.report = active.report.clone();
                    }
                } else {
                    state.report = tekton_core::step_csv_pairing::run_step_csv_pairing_with_map(
                        &inputs,
                        &state.source_doc,
                        &state.report.csv_filename,
                        self.cfg.sticker_drawer_order_dk,
                        &state.column_map,
                    );
                    state.sync_active_to_entries();
                }
                state.export_status = None;
                self.pairing_modal = Some(state);
            }
            PairingModalAction::ExportProductionCsv => {
                state.sync_active_to_entries();
                let default_name = state
                    .source_csv_path
                    .as_ref()
                    .and_then(|p| p.file_stem())
                    .and_then(|s| s.to_str())
                    .map(|stem| format!("{stem}_tekton.csv"))
                    .unwrap_or_else(|| "tekton_standard.csv".to_string());
                let mut dlg = rfd::FileDialog::new()
                    .set_title("Zapisz CSV (standard Tekton — 28 kolumn)")
                    .set_file_name(&default_name)
                    .add_filter("CSV (*.csv)", &["csv", "CSV"]);
                if let Some(parent) = state
                    .source_csv_path
                    .as_ref()
                    .and_then(|p| p.parent())
                    .filter(|d| d.is_dir())
                {
                    dlg = dlg.set_directory(parent);
                }
                if let Some(out_path) = dlg.save_file() {
                    match tekton_core::step_csv_pairing::export_production_csv(
                        &state.report,
                        &state.client_input,
                        &state.order_input,
                        &state.fallback_material_input,
                        &out_path,
                    ) {
                        Ok(n) => {
                            state.export_status = Some((
                                format!("Zapisano {n} pozycji (standard Tekton) → {}", out_path.display()),
                                false,
                            ));
                        }
                        Err(e) => {
                            state.export_status = Some((format!("Błąd zapisu: {e}"), true));
                        }
                    }
                }
                self.pairing_modal = Some(state);
            }
            PairingModalAction::ApplyAndClose => {
                state.sync_active_to_entries();
                let strip_words = self.cfg.material_strip_words_list();
                let fallback_client = state.client_input.trim().to_string();
                let fallback_order = state.order_input.trim().to_string();
                let fallback_mat_global = state.fallback_material_input.trim().to_string();

                let mut active_std_doc: Option<(CsvTableDocument, Option<PathBuf>)> = None;
                for (ei, entry) in state.entries.iter().enumerate() {
                    let eff_client = if !entry.client_input.trim().is_empty() {
                        entry.client_input.trim()
                    } else {
                        fallback_client.as_str()
                    };
                    let eff_order = if !entry.order_input.trim().is_empty() {
                        entry.order_input.trim()
                    } else {
                        fallback_order.as_str()
                    };
                    let eff_mat = if !entry.fallback_material_input.trim().is_empty() {
                        entry.fallback_material_input.trim()
                    } else {
                        fallback_mat_global.as_str()
                    };

                    self.apply_pairing_report(&entry.report, eff_mat);
                    let std_doc =
                        tekton_core::step_csv_pairing::build_tekton_standard_csv_with_strip_words(
                            &entry.report,
                            eff_client,
                            eff_order,
                            eff_mat,
                            &strip_words,
                        );
                    if let Some(ref src_path) = entry.source_csv_path {
                        if let Some(grp) = self
                            .loaded_csv_groups
                            .iter_mut()
                            .find(|g| &g.path == src_path)
                        {
                            grp.doc = std_doc.clone();
                        } else if let Some(grp) = self.loaded_csv_groups.get_mut(ei) {
                            grp.doc = std_doc.clone();
                        }
                    } else if let Some(grp) = self.loaded_csv_groups.get_mut(ei) {
                        grp.doc = std_doc.clone();
                    }
                    if ei == state.active_entry_idx || active_std_doc.is_none() {
                        active_std_doc = Some((std_doc, entry.source_csv_path.clone()));
                    }
                }
                if let Some((std_doc, src_path)) = active_std_doc {
                    self.csv_viewer.replace_document(std_doc, src_path);
                }
                self.csv_matched_panels = self
                    .panels
                    .iter()
                    .filter(|p| {
                        self.loaded_csv_groups.iter().any(|g| {
                            match_panel_to_csv_doc(
                                &g.doc,
                                &p.file_stem,
                                &p.dxf_program,
                                &p.program.edges,
                            )
                            .is_some()
                        })
                    })
                    .count();
            }
        }
    }

    /// Wspólna animowana szuflada (`crate::slide_drawer`) w trybie Formatki & CSV (Etap 1) —
    /// identyczny wygląd i zachowanie jak szuflada w trybie Nestingu.
    fn draw_parts_slide_up_drawer(&mut self, ctx: &egui::Context, center_rect: egui::Rect) {
        let drawer_spec = crate::slide_drawer::SlideDrawerSpec {
            id_salt: "parts_adv_drawer",
            label: "Zaawansowane",
            center_left_x: center_rect.left(),
            center_width: center_rect.width(),
            bottom_bar_top_y: center_rect.bottom(),
            full_height: 112.0_f32,
            ncols: 1,
            show_handle: true,
            hint_open: "Kliknij ponownie (lub Esc), aby schować szufladę ustawień formatki",
            hint_closed: "Rozwiń szufladę opcji CSV i obrzeży (2D2K)",
        };
        let drawer_geom = crate::slide_drawer::compute_drawer_geometry(
            ctx,
            self.parts_drawer_open,
            &drawer_spec,
        );

        let mut drawer_open_next = self.parts_drawer_open;
        let mut save_cfg_after = false;

        crate::slide_drawer::draw_slide_drawer(
            ctx,
            &mut drawer_open_next,
            &drawer_spec,
            &drawer_geom,
            |ui, _d_rect| {
                ScrollArea::vertical()
                    .id_salt("parts_adv_drawer_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        crate::slide_drawer::draw_drawer_section(
                            ui,
                            "OPCJE CSV I OBRZEŻY (2D2K)",
                            |ui| {
                                ui.checkbox(
                                    &mut self.csv_export_include_route_col,
                                    RichText::new(
                                        "Dołącz kolumnę trasy CNC (TRASA_CNC) przy eksporcie CSV",
                                    )
                                    .size(FS_MD)
                                    .color(TX),
                                );
                                if ui
                                    .checkbox(
                                        &mut self.cfg.sticker_drawer_order_dk,
                                        RichText::new(
                                            "Szuflady: kolejność obrzeży D→K (krótki bok dominuje)",
                                        )
                                        .size(FS_MD)
                                        .color(TX),
                                    )
                                    .changed()
                                {
                                    save_cfg_after = true;
                                }
                            },
                        );
                    });
            },
        );

        self.parts_drawer_open = drawer_open_next;
        if save_cfg_after {
            self.save_config();
        }
    }

    fn draw_export_modal(&mut self, ctx: &egui::Context, kind: ExportModalKind) {
        let title = match kind {
            ExportModalKind::Both => "Eksportuj wszystko (SCX + DXF)",
            ExportModalKind::ScxOnly => "Eksportuj programy (Tylko SCX)",
            ExportModalKind::DxfOnly => "Eksportuj rysunki 2D (Tylko DXF)",
        };
        let mode_tag = match kind {
            ExportModalKind::Both => "SCX + DXF",
            ExportModalKind::ScxOnly => "SCX",
            ExportModalKind::DxfOnly => "DXF",
        };

        let conv_opts = self.cfg.to_convert_options();
        let scx_eligible = |p: &LoadedStepPanel| {
            p.should_export_scx(self.drill_include_nesting_emergency)
                && !p.program.operations.is_empty()
        };
        let preview_panel = match kind {
            ExportModalKind::ScxOnly => self.panels.iter().find(|p| scx_eligible(p)).or_else(|| self.panels.first()),
            _ => self.panels.first(),
        };
        let out_dir_preview = if let Some(first) = preview_panel {
            let (scx_dir, dxf_dir) = self.export_dirs_for_panel(first);
            match kind {
                ExportModalKind::Both => format!("{}   ·   {}", scx_dir.display(), dxf_dir.display()),
                ExportModalKind::ScxOnly => scx_dir.display().to_string(),
                ExportModalKind::DxfOnly => dxf_dir.display().to_string(),
            }
        } else {
            String::new()
        };

        struct RowPreview {
            files_label: String,
            ops_label: String,
            status_kind: u8, // 0 = skipped, 1 = ok, 2 = warning
            status_text: String,
        }

        let mut rows: Vec<RowPreview> = Vec::with_capacity(self.panels.len());
        let mut total_files = 0usize;
        let mut active_panels = 0usize;

        for p in &self.panels {
            if matches!(kind, ExportModalKind::ScxOnly) && !scx_eligible(p) {
                continue;
            }
            let passes = build_scx_passes(&p.program, &conv_opts);
            let scx_files_for_panel = if p.program.operations.is_empty() && self.cfg.skip_empty_panels {
                0
            } else {
                passes.len()
            };

            let is_skipped_manual = p.manual_skip;
            let is_skipped_empty = !is_skipped_manual
                && p.program.operations.is_empty()
                && (self.cfg.skip_empty_panels || matches!(kind, ExportModalKind::ScxOnly));
            let is_route_no_scx = !is_skipped_manual
                && !p.should_export_scx(self.drill_include_nesting_emergency);

            let scx_part = if passes.len() > 1 {
                format!("{}.scx (+ _STR2)", p.file_stem)
            } else {
                format!("{}.scx", p.file_stem)
            };
            let dxf_part = format!("{}.dxf", p.file_stem);
            let files_label = match kind {
                ExportModalKind::Both => {
                    if is_skipped_empty || is_route_no_scx {
                        dxf_part.clone()
                    } else {
                        format!("{scx_part} · {dxf_part}")
                    }
                }
                ExportModalKind::ScxOnly => scx_part,
                ExportModalKind::DxfOnly => dxf_part,
            };

            if is_skipped_manual {
                rows.push(RowPreview {
                    files_label,
                    ops_label: "—".to_string(),
                    status_kind: 0,
                    status_text: "pominięta (ręcznie)".to_string(),
                });
                continue;
            }
            if is_route_no_scx && matches!(kind, ExportModalKind::Both) {
                total_files += 1;
                active_panels += 1;
                rows.push(RowPreview {
                    files_label,
                    ops_label: "—".to_string(),
                    status_kind: 0,
                    status_text: "poza wiertarką · tylko DXF".to_string(),
                });
                continue;
            }
            if is_skipped_empty && !matches!(kind, ExportModalKind::DxfOnly) {
                if matches!(kind, ExportModalKind::Both) {
                    // W trybie Both pusta formatka pomija SCX, ale zapisuje DXF jeśli nie jest ręcznie pominięta
                    total_files += 1;
                    active_panels += 1;
                    rows.push(RowPreview {
                        files_label,
                        ops_label: "—".to_string(),
                        status_kind: 0,
                        status_text: "pominięta SCX (pusta) · tylko DXF".to_string(),
                    });
                } else {
                    rows.push(RowPreview {
                        files_label,
                        ops_label: "—".to_string(),
                        status_kind: 0,
                        status_text: "pominięta (pusta)".to_string(),
                    });
                }
                continue;
            }

            let panel_file_cnt = match kind {
                ExportModalKind::Both => scx_files_for_panel.max(usize::from(!p.program.operations.is_empty())) + 1,
                ExportModalKind::ScxOnly => scx_files_for_panel.max(usize::from(!p.program.operations.is_empty())),
                ExportModalKind::DxfOnly => 1,
            };
            if panel_file_cnt > 0 {
                total_files += panel_file_cnt;
                active_panels += 1;
            }

            let ops_label = p.program.operations.len().to_string();
            if let Some(first_warn) = p.program.warnings.first() {
                rows.push(RowPreview {
                    files_label,
                    ops_label,
                    status_kind: 2,
                    status_text: first_warn.clone(),
                });
            } else {
                rows.push(RowPreview {
                    files_label,
                    ops_label,
                    status_kind: 1,
                    status_text: "OK".to_string(),
                });
            }
        }

        let mut cancel_clicked = false;
        let mut confirm_clicked = ctx.input(|i| i.key_pressed(Key::Enter)) && total_files > 0;
        let mut pick_dir_clicked = false;

        let closed = show_modal_dlg(
            ctx,
            "dlg_export_preview",
            title,
            620.0,
            |ui| {
                // .fld — Katalog wyjściowy
                ui.label(
                    RichText::new("KATALOG WYJŚCIOWY")
                        .size(FS_SM)
                        .color(TX_3),
                );
                ui.horizontal(|ui| {
                    let avail_w = (ui.available_width() - 86.0).max(160.0);
                    let (box_r, _) =
                        ui.allocate_exact_size(Vec2::new(avail_w, 26.0), egui::Sense::hover());
                    ui.painter().rect_filled(box_r, 0.0_f32, BG_0);
                    ui.painter().rect_stroke(
                        box_r,
                        0.0_f32,
                        Stroke::new(1.0_f32, LINE_2),
                        egui::StrokeKind::Inside,
                    );
                    let galley = ui.painter().layout_no_wrap(
                        out_dir_preview.clone(),
                        egui::FontId::monospace(11.0),
                        TX,
                    );
                    ui.painter().with_clip_rect(box_r.shrink2(Vec2::new(6.0, 0.0))).galley(
                        egui::pos2(box_r.left() + 8.0, box_r.center().y - galley.size().y * 0.5),
                        galley,
                        TX,
                    );

                    if btn(
                        ui,
                        BtnSpec::new("dlg_exp_pick_dir", "Zmień…")
                            .icon(Icon::Folder)
                            .height(26.0),
                    )
                    .clicked()
                    {
                        pick_dir_clicked = true;
                    }
                });

                ui.add_space(6.0_f32);

                // Nagłówek tabeli: Pliki | Op. | Status
                let full_w = ui.available_width();
                let col_files_w = (full_w * 0.52).floor();
                let col_ops_w = 48.0_f32;

                let (th_r, _) = ui.allocate_exact_size(Vec2::new(full_w, 24.0), egui::Sense::hover());
                ui.painter().line_segment(
                    [th_r.left_bottom(), th_r.right_bottom()],
                    Stroke::new(1.0_f32, LINE_2),
                );
                ui.painter().text(
                    egui::pos2(th_r.left() + 6.0, th_r.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Pliki",
                    egui::FontId::monospace(11.0),
                    TX_3,
                );
                ui.painter().text(
                    egui::pos2(th_r.left() + col_files_w + 6.0, th_r.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Op.",
                    egui::FontId::monospace(11.0),
                    TX_3,
                );
                ui.painter().text(
                    egui::pos2(th_r.left() + col_files_w + col_ops_w + 6.0, th_r.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Status",
                    egui::FontId::monospace(11.0),
                    TX_3,
                );

                // Ciało tabeli
                ScrollArea::vertical()
                    .id_salt("dlg_export_rows_scroll")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for row in &rows {
                            let rw = ui.available_width();
                            let (rr, _) =
                                ui.allocate_exact_size(Vec2::new(rw, 24.0), egui::Sense::hover());
                            ui.painter().line_segment(
                                [rr.left_bottom(), rr.right_bottom()],
                                Stroke::new(1.0_f32, Color32::from_rgb(28, 28, 28)),
                            );

                            let files_clip = egui::Rect::from_min_max(
                                rr.left_top(),
                                egui::pos2(rr.left() + col_files_w - 4.0, rr.bottom()),
                            );
                            let fg_file = if row.status_kind == 0 { TX_3 } else { TX_2 };
                            let fg_galley = ui.painter().layout_no_wrap(
                                row.files_label.clone(),
                                egui::FontId::monospace(11.0),
                                fg_file,
                            );
                            ui.painter().with_clip_rect(files_clip).galley(
                                egui::pos2(
                                    rr.left() + 6.0,
                                    rr.center().y - fg_galley.size().y * 0.5,
                                ),
                                fg_galley,
                                fg_file,
                            );

                            ui.painter().text(
                                egui::pos2(rr.left() + col_files_w + 6.0, rr.center().y),
                                egui::Align2::LEFT_CENTER,
                                &row.ops_label,
                                egui::FontId::monospace(11.0),
                                fg_file,
                            );

                            let st_x = rr.left() + col_files_w + col_ops_w + 6.0;
                            let st_clip = egui::Rect::from_min_max(
                                egui::pos2(st_x, rr.top()),
                                rr.right_bottom(),
                            );
                            match row.status_kind {
                                1 => {
                                    ui.painter().text(
                                        egui::pos2(st_x, rr.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        "OK",
                                        egui::FontId::monospace(11.0),
                                        OK,
                                    );
                                }
                                2 => {
                                    let ir = egui::Rect::from_center_size(
                                        egui::pos2(st_x + 6.0, rr.center().y),
                                        Vec2::new(11.0, 11.0),
                                    );
                                    draw_icon(ui.painter(), Icon::Warning, ir, WARN);
                                    let wg = ui.painter().layout_no_wrap(
                                        row.status_text.clone(),
                                        egui::FontId::monospace(11.0),
                                        WARN,
                                    );
                                    ui.painter().with_clip_rect(st_clip).galley(
                                        egui::pos2(st_x + 16.0, rr.center().y - wg.size().y * 0.5),
                                        wg,
                                        WARN,
                                    );
                                }
                                _ => {
                                    let mg = ui.painter().layout_no_wrap(
                                        row.status_text.clone(),
                                        egui::FontId::monospace(11.0),
                                        TX_3,
                                    );
                                    ui.painter().with_clip_rect(st_clip).galley(
                                        egui::pos2(st_x, rr.center().y - mg.size().y * 0.5),
                                        mg,
                                        TX_3,
                                    );
                                }
                            }
                        }
                    });

                ui.add_space(6.0_f32);
                ui.label(
                    RichText::new(format!(
                        "Do zapisu: {total_files} plików z {active_panels} formatek ({mode_tag})."
                    ))
                    .size(FS_MD)
                    .color(TX_3),
                );
                if let Some(warn) = self.disabled_ops_export_warning(false) {
                    ui.add_space(4.0);
                    ui.label(RichText::new(warn).size(FS_SM).color(WARN));
                }
            },
            |ui| {
                let cta_lbl = format!("Eksportuj {total_files} plików");
                if btn(
                    ui,
                    BtnSpec::primary("dlg_exp_confirm", &cta_lbl)
                        .icon(Icon::Export)
                        .enabled(total_files > 0)
                        .disabled_reason("Brak aktywnych plików do zapisu"),
                )
                .clicked()
                {
                    confirm_clicked = true;
                }
                if btn(ui, BtnSpec::new("dlg_exp_cancel", "Anuluj")).clicked() {
                    cancel_clicked = true;
                }
            },
        );

        if pick_dir_clicked {
            let mut dlg = rfd::FileDialog::new().set_title("Wybierz katalog bazowy zapisu (SCX / DXF)");
            if let Some(dir) = existing_dir(&self.cfg.default_save_dir) {
                dlg = dlg.set_directory(dir);
            }
            if let Some(chosen) = dlg.pick_folder() {
                self.cfg.default_save_dir = chosen.display().to_string();
                self.save_config();
            }
            return;
        }

        if confirm_clicked {
            match kind {
                ExportModalKind::Both => self.export_all_both(),
                ExportModalKind::ScxOnly => self.export_all_scx(),
                ExportModalKind::DxfOnly => self.export_all_dxf(),
            }
            ui_kit::push_toast(ctx, ToastKind::Success, self.status_msg.clone());
            self.push_disabled_ops_toast(ctx, false);
            self.active_modal = None;
        } else if closed || cancel_clicked {
            self.active_modal = None;
        }
    }
}

fn menu_state_row(
    ui: &mut egui::Ui,
    active: bool,
    radio_style: bool,
    label: &str,
    shortcut: &str,
) -> bool {
    let w = 220.0_f32;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0_f32, MENU_HOV);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if active {
        let ir = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 10.0, rect.center().y),
            Vec2::new(10.0, 10.0),
        );
        draw_icon(
            ui.painter(),
            if radio_style { Icon::Dot } else { Icon::Check },
            ir,
            ACC_2,
        );
    }
    let fg = if resp.hovered() { PRI_TX } else { TX };
    ui.painter().text(
        egui::pos2(rect.left() + 22.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(FS_MD),
        fg,
    );
    if !shortcut.is_empty() {
        ui.painter().text(
            egui::pos2(rect.right() - 6.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            shortcut,
            egui::FontId::monospace(FS_XS),
            TX_3,
        );
    }
    resp.clicked()
}

#[allow(clippy::too_many_arguments)]
fn draw_panel_resize_handle(
    ctx: &egui::Context,
    id_salt: &str,
    edge_x: f32,
    top_y: f32,
    bottom_y: f32,
    width: &mut f32,
    default_w: f32,
    range: std::ops::RangeInclusive<f32>,
    invert_delta: bool,
) {
    let h = (bottom_y - top_y).max(16.0);
    let handle_w = 6.0_f32;
    let rect = egui::Rect::from_min_size(
        egui::pos2(edge_x - handle_w * 0.5, top_y),
        Vec2::new(handle_w, h),
    );
    egui::Area::new(egui::Id::new(id_salt))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(rect.size(), egui::Sense::click_and_drag());
            let active = resp.hovered() || resp.dragged();
            if active {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                ui_kit::set_hint(
                    ctx,
                    "Przeciągnij krawędź, aby zmienić szerokość panelu · dwuklik = szerokość domyślna",
                );
                ui.painter().line_segment(
                    [
                        egui::pos2(r.center().x, r.top()),
                        egui::pos2(r.center().x, r.bottom()),
                    ],
                    Stroke::new(2.0_f32, ACC_2),
                );
            }
            if resp.double_clicked() {
                *width = default_w;
            } else if resp.dragged() {
                let dx = resp.drag_delta().x;
                let delta = if invert_delta { -dx } else { dx };
                *width = (*width + delta).clamp(*range.start(), *range.end());
            }
        });
}

/// Mapuje krawędź `face` (1..=4) z wyświetlanego przejścia (`Strona 1` albo `_STR2`) na krawędź w głównym `panel.program`.
fn map_pass_edge_face(panel: &PanelProgram, is_second_pass: bool, face: u8) -> u8 {
    if !is_second_pass {
        return face;
    }
    if panel.length + 1e-6 >= panel.width {
        match face {
            1 => 2,
            2 => 1,
            other => other,
        }
    } else {
        match face {
            3 => 4,
            4 => 3,
            other => other,
        }
    }
}

/// Odwzorowuje indeks operacji z 1. przejścia (`active_pass.scx_program.operations`) na indeks w głównym `panel.operations`
/// (uwzględniając ewentualne dolne gniazda Lamello/tarczy przeniesione do `_STR2`).
fn map_pass1_idx_to_program_idx(
    panel: &PanelProgram,
    pass1_idx: usize,
    saw_thickness: f64,
    max_saw_width: f64,
) -> usize {
    if !has_dual_scx_passes_with_saw(panel, saw_thickness, max_saw_width) {
        return pass1_idx;
    }
    let mut seen_pass1 = 0usize;
    for (real_i, op) in panel.operations.iter().enumerate() {
        let in_second_pass = tekton_core::transforms::op_needs_top_head_from_f6(
            op,
            saw_thickness,
            max_saw_width,
        );
        if !in_second_pass {
            if seen_pass1 == pass1_idx {
                return real_i;
            }
            seen_pass1 += 1;
        }
    }
    pass1_idx
}

fn resolve_config_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("tekton_config.ini");
        }
    }
    PathBuf::from("tekton_config.ini")
}

fn resolve_recent_projects_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("tekton_recent.json");
        }
    }
    PathBuf::from("tekton_recent.json")
}

fn is_tek_file(p: &Path) -> bool {
    p.is_file()
        && p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(TEK_PROJECT_EXT))
}

fn existing_dir(s: &str) -> Option<PathBuf> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(trimmed);
    if p.is_dir() { Some(p) } else { None }
}

fn is_step_file(p: &Path) -> bool {
    p.is_file()
        && p.extension()
            .and_then(|e| e.to_str())
            .map(|e| matches!(e.to_ascii_lowercase().as_str(), "step" | "stp"))
            .unwrap_or(false)
}

fn panel_header(ui: &mut egui::Ui, title: &str, sub: &str) {
    let max_w = ui.available_width();
    Frame::NONE
        .fill(BG_2)
        .stroke(Stroke::new(1.0_f32, LINE))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            let inner_w = (max_w - 24.0_f32).max(80.0_f32);
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(10.5_f32).strong().color(TX_2));
                if !sub.is_empty() {
                    let sub_max = (ui.available_width() - 4.0_f32).max(40.0_f32);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.set_max_width(sub_max);
                        ui.add(
                            egui::Label::new(
                                RichText::new(sub).monospace().size(10.5_f32).color(TX_3),
                            )
                            .truncate(),
                        );
                    });
                }
            });
        });
}

fn draw_h_line(ui: &mut egui::Ui) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0_f32, LINE));
}

fn toolbar_btn(ui: &mut egui::Ui, label: &str, primary: bool) -> egui::Response {
    let font = egui::FontId::proportional(11.5_f32);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), TX);
    let btn_w = galley.size().x + 22.0_f32;
    let btn_h = 28.0_f32;

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(btn_w, btn_h), egui::Sense::click());
    let down = resp.is_pointer_button_down_on();
    let hov = resp.hovered();

    let (fill, border, fg) = if primary {
        if down {
            (Color32::from_rgb(8, 38, 48), ACC_2, Color32::WHITE)
        } else if hov {
            (Color32::from_rgb(18, 78, 98), ACC_2, Color32::WHITE)
        } else {
            (BG_PRI, PRI_BORDER, PRI_TX)
        }
    } else if down {
        (Color32::from_rgb(14, 52, 66), ACC_2, PRI_TX)
    } else if hov {
        (Color32::from_rgb(36, 42, 46), ACC, Color32::WHITE)
    } else {
        (Color32::from_rgb(26, 26, 26), LINE_2, TX)
    };

    ui.painter().rect_filled(rect, 0.0_f32, fill);
    ui.painter().rect_stroke(
        rect,
        0.0_f32,
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let text_center = if down {
        rect.center() + Vec2::new(0.0_f32, 1.0_f32)
    } else {
        rect.center()
    };
    ui.painter().text(
        text_center,
        egui::Align2::CENTER_CENTER,
        label,
        font,
        fg,
    );

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn tab_button(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let resp = ui.add_sized(
        [0.0, 30.0],
        egui::Button::new(
            RichText::new(label)
                .size(11.5_f32)
                .color(if active { TX } else { TX_2 }),
        )
        .fill(if active { BG_1 } else { BG_2 })
        .stroke(Stroke::new(1.0_f32, LINE))
        .corner_radius(CornerRadius::ZERO),
    );
    if active {
        let r = resp.rect;
        ui.painter().line_segment(
            [r.left_bottom(), r.right_bottom()],
            Stroke::new(2.0_f32, ACC_2),
        );
    }
    resp
}

/// Pełnoszerokościowy, bezmarginesowy pasek 3 wymiarów formatki (`LENGTH`, `WIDTH`, `THICKNESS`).
fn draw_full_width_dimensions_strip(
    ui: &mut egui::Ui,
    full_w: f32,
    length: f64,
    width: f64,
    thickness: f64,
) {
    let cell_h = 46.0_f32;
    let (strip_rect, _) =
        ui.allocate_exact_size(Vec2::new(full_w, cell_h), egui::Sense::hover());
    ui.painter().rect_filled(strip_rect, 0.0_f32, BG_0);

    let items = [
        ("LENGTH", length),
        ("WIDTH", width),
        ("THICKNESS", thickness),
    ];
    let w3 = (full_w / 3.0_f32).floor();

    for (i, (label, val)) in items.into_iter().enumerate() {
        let x0 = strip_rect.left() + (i as f32) * w3;
        let x1 = if i == 2 {
            strip_rect.right()
        } else {
            x0 + w3
        };
        let crect = egui::Rect::from_min_max(
            egui::Pos2::new(x0, strip_rect.top()),
            egui::Pos2::new(x1, strip_rect.bottom()),
        );
        if i > 0 {
            ui.painter().line_segment(
                [crect.left_top(), crect.left_bottom()],
                Stroke::new(1.0_f32, LINE),
            );
        }
        ui.painter().text(
            egui::Pos2::new(crect.left() + 12.0_f32, crect.top() + 8.0_f32),
            egui::Align2::LEFT_TOP,
            label,
            egui::FontId::proportional(9.5_f32),
            TX_3,
        );
        let num_str = format_num(val);
        let galley = ui.painter().layout_no_wrap(
            num_str,
            egui::FontId::monospace(15.5_f32),
            TX,
        );
        let num_pos = egui::Pos2::new(crect.left() + 12.0_f32, crect.top() + 21.0_f32);
        let num_w = galley.size().x;
        ui.painter().galley(num_pos, galley, TX);
        ui.painter().text(
            egui::Pos2::new(num_pos.x + num_w + 4.0_f32, crect.top() + 25.0_f32),
            egui::Align2::LEFT_TOP,
            "mm",
            egui::FontId::proportional(10.0_f32),
            TX_3,
        );
    }
}

fn draw_dxf_opt_toggle(
    ui: &mut egui::Ui,
    title: &str,
    sub: &str,
    active: bool,
) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 38.0_f32), egui::Sense::click());
    let hov = resp.hovered();
    let fill = if active {
        BG_SEL
    } else if hov {
        Color32::from_rgb(24, 28, 32)
    } else {
        BG_0
    };
    let border = if active { ACC_2 } else if hov { ACC } else { LINE_2 };
    ui.painter().rect_filled(rect, 0.0_f32, fill);
    ui.painter().rect_stroke(
        rect,
        0.0_f32,
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        egui::Pos2::new(rect.left() + 8.0_f32, rect.top() + 6.0_f32),
        egui::Align2::LEFT_TOP,
        title,
        egui::FontId::proportional(10.5_f32),
        if active { TX } else { TX_2 },
    );
    ui.painter().text(
        egui::Pos2::new(rect.left() + 8.0_f32, rect.top() + 21.0_f32),
        egui::Align2::LEFT_TOP,
        sub,
        egui::FontId::monospace(9.5_f32),
        if active { ACC_2 } else { TX_3 },
    );
    draw_icon(
        ui.painter(),
        if active { Icon::Dot } else { Icon::Circle },
        egui::Rect::from_center_size(egui::pos2(rect.right() - 12.0_f32, rect.center().y), Vec2::new(11.0_f32, 11.0_f32)),
        if active { ACC_2 } else { TX_3 },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn draw_dxf_grain_btn(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0_f32), egui::Sense::click());
    let hov = resp.hovered();
    let fill = if active {
        BG_PRI
    } else if hov {
        Color32::from_rgb(28, 34, 40)
    } else {
        BG_0
    };
    let border = if active { ACC_2 } else if hov { ACC } else { LINE_2 };
    ui.painter().rect_filled(rect, 0.0_f32, fill);
    ui.painter().rect_stroke(
        rect,
        0.0_f32,
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(10.5_f32),
        if active { Color32::WHITE } else { TX_2 },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Nagłówek zakładek `Kod .scx` oraz `Kod .dxf` z dwoma pełnowysokościowymi przyciskami `Kopiuj` i `Zapisz`
/// (domyślnie w kolorze nagłówka, po najechaniu kursorem niebieskie tło).
fn draw_code_header_bar(
    ui: &mut egui::Ui,
    id_salt: &'static str,
    info_text: &str,
) -> (bool, bool) {
    const HDR_H: f32 = 28.0;
    const BTN_W: f32 = 62.0;
    let hdr_bg = Color32::from_rgb(23, 23, 23);
    let hover_blue = Color32::from_rgb(16, 104, 150);
    let down_blue = Color32::from_rgb(11, 74, 108);

    let full_w = ui.available_width();
    let (hdr_rect, _) = ui.allocate_exact_size(Vec2::new(full_w, HDR_H), egui::Sense::hover());
    ui.painter().rect_filled(hdr_rect, 0.0_f32, hdr_bg);

    ui.painter().text(
        egui::Pos2::new(hdr_rect.left() + 10.0_f32, hdr_rect.center().y),
        egui::Align2::LEFT_CENTER,
        info_text,
        egui::FontId::monospace(10.5_f32),
        TX_2,
    );

    let save_rect = egui::Rect::from_min_max(
        egui::Pos2::new(hdr_rect.right() - BTN_W, hdr_rect.top()),
        hdr_rect.right_bottom(),
    );
    let copy_rect = egui::Rect::from_min_max(
        egui::Pos2::new(save_rect.left() - BTN_W, hdr_rect.top()),
        egui::Pos2::new(save_rect.left(), hdr_rect.bottom()),
    );

    let draw_hdr_btn = |rect: egui::Rect, sub_id: &'static str, lbl: &str| -> bool {
        let resp = ui
            .interact(
                rect,
                egui::Id::new((id_salt, sub_id)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let down = resp.is_pointer_button_down_on();
        let hov = resp.hovered();
        let bg = if down {
            down_blue
        } else if hov {
            hover_blue
        } else {
            hdr_bg
        };
        ui.painter().rect_filled(rect, 0.0_f32, bg);
        ui.painter().line_segment(
            [rect.left_top(), rect.left_bottom()],
            Stroke::new(1.0_f32, LINE),
        );
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            lbl,
            egui::FontId::proportional(11.0_f32),
            if hov || down { Color32::WHITE } else { TX },
        );
        resp.clicked()
    };

    let copy_clicked = draw_hdr_btn(copy_rect, "copy", "Kopiuj");
    let save_clicked = draw_hdr_btn(save_rect, "save", "Zapisz");

    ui.painter().line_segment(
        [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
        Stroke::new(1.0_f32, LINE),
    );

    (copy_clicked, save_clicked)
}

/// Płaski chip w lewym panelu o z góry znanym dokładnym rozmiarze (nigdy nie łamie liter w pionowy słupek przy zawijaniu wiersza!).
fn draw_flat_tag(ui: &mut egui::Ui, text: &str, accent: Color32) {
    let max_tag_w = ui.max_rect().width().max(90.0_f32);
    let font = egui::FontId::proportional(10.0_f32);
    let mut galley = ui.painter().layout_no_wrap(text.to_string(), font.clone(), TX_2);
    if galley.size().x + 14.0_f32 > max_tag_w {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, TX_2);
        job.wrap.max_width = (max_tag_w - 14.0_f32).max(40.0_f32);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        galley = ui.fonts(|f| f.layout_job(job));
    }
    let tag_w = (galley.size().x + 13.0_f32).min(max_tag_w);
    let tag_h = 18.0_f32;
    let (r, _) = ui.allocate_exact_size(Vec2::new(tag_w, tag_h), egui::Sense::hover());

    ui.painter()
        .rect_filled(r, 0.0_f32, Color32::from_rgb(21, 21, 21));
    ui.painter().rect_stroke(
        r,
        0.0_f32,
        Stroke::new(1.0_f32, Color32::from_rgb(42, 42, 42)),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .line_segment([r.left_top(), r.left_bottom()], Stroke::new(2.0_f32, accent));
    ui.painter().galley(
        egui::Pos2::new(r.left() + 7.0_f32, r.center().y - galley.size().y * 0.5),
        galley,
        TX_2,
    );
}

fn col_header(ui: &mut egui::Ui, title: &str, width: f32) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 14.0_f32),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.label(RichText::new(title).size(9.5_f32).strong().color(TX_3));
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_ops_row(
    ui: &mut egui::Ui,
    selected: bool,
    no: &str,
    col: Color32,
    op_name: &str,
    face_sub: &str,
    x_line: &str,
    y_line: &str,
    param_line1: &str,
    param_line2: &str,
    groove_toggle: Option<(usize, bool, usize)>,
    widths: (f32, f32, f32, f32),
) -> (egui::Response, Option<bool>) {
    let (w_no, w_op, w_xy, w_pm) = widths;
    let bg = if selected { BG_SEL } else { BG_1 };
    let row_h = if groove_toggle.is_some() {
        32.0_f32
    } else {
        28.0_f32
    };
    let mut saw_btn_rect = egui::Rect::NOTHING;
    let mut mill_btn_rect = egui::Rect::NOTHING;

    let resp = Frame::NONE
        .fill(bg)
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0_f32;

                // Kolumna 1: #
                ui.allocate_ui_with_layout(
                    Vec2::new(w_no, row_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.label(RichText::new(no).monospace().size(10.5_f32).color(TX_3));
                    },
                );

                // Kolumna 2: Operacja + ściana
                ui.allocate_ui_with_layout(
                    Vec2::new(w_op, row_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0_f32;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0_f32;
                            icon_widget(ui, Icon::Square, 9.0, col);
                            ui.label(RichText::new(op_name).monospace().size(10.5_f32).color(col));
                        });
                        ui.label(RichText::new(face_sub).size(10.0_f32).color(TX_3));
                    },
                );

                // Kolumna 3: Poz. X / Y
                ui.allocate_ui_with_layout(
                    Vec2::new(w_xy, row_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0_f32;
                        ui.label(RichText::new(x_line).monospace().size(10.5_f32).color(TX_2));
                        if !y_line.is_empty() {
                            ui.label(RichText::new(y_line).monospace().size(10.5_f32).color(TX_2));
                        }
                    },
                );

                // Kolumna 4: Parametry po lewej + (po zaznaczeniu wiersza Nuty/Wręgu) dwa przyciski Piła / Frez jeden nad drugim po prawej
                if let Some((_, prefer_saw, _)) = groove_toggle {
                    let btn_w = 44.0_f32;
                    let text_w = (w_pm - btn_w - 6.0_f32).max(76.0_f32);
                    ui.allocate_ui_with_layout(
                        Vec2::new(text_w, row_h),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0_f32;
                            ui.add(
                                egui::Label::new(
                                    RichText::new(param_line1)
                                        .monospace()
                                        .size(10.5_f32)
                                        .color(TX_2),
                                )
                                .truncate(),
                            );
                            if !param_line2.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(param_line2)
                                            .monospace()
                                            .size(10.0_f32)
                                            .color(TX_3),
                                    )
                                    .truncate(),
                                );
                            }
                        },
                    );

                    let (stack_rect, _) =
                        ui.allocate_exact_size(Vec2::new(btn_w, row_h), egui::Sense::hover());
                    let bh = 15.0_f32;
                    saw_btn_rect = egui::Rect::from_min_size(stack_rect.left_top(), Vec2::new(btn_w, bh));
                    mill_btn_rect = egui::Rect::from_min_size(
                        egui::Pos2::new(stack_rect.left(), stack_rect.top() + bh + 2.0_f32),
                        Vec2::new(btn_w, bh),
                    );

                    let hov_saw = ui.rect_contains_pointer(saw_btn_rect);
                    let hov_mill = ui.rect_contains_pointer(mill_btn_rect);

                    let (s_bg, s_bd, s_fg) = if prefer_saw {
                        (Color32::from_rgb(64, 28, 26), COL_GROOVE, Color32::WHITE)
                    } else if hov_saw {
                        (Color32::from_rgb(32, 38, 44), ACC, TX)
                    } else {
                        (BG_0, LINE_2, TX_3)
                    };
                    ui.painter().rect_filled(saw_btn_rect, 0.0_f32, s_bg);
                    ui.painter().rect_stroke(
                        saw_btn_rect,
                        0.0_f32,
                        Stroke::new(1.0_f32, s_bd),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        saw_btn_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Piła",
                        egui::FontId::proportional(9.8_f32),
                        s_fg,
                    );

                    let (m_bg, m_bd, m_fg) = if !prefer_saw {
                        (Color32::from_rgb(56, 48, 18), COL_MILL, Color32::WHITE)
                    } else if hov_mill {
                        (Color32::from_rgb(32, 38, 44), ACC, TX)
                    } else {
                        (BG_0, LINE_2, TX_3)
                    };
                    ui.painter().rect_filled(mill_btn_rect, 0.0_f32, m_bg);
                    ui.painter().rect_stroke(
                        mill_btn_rect,
                        0.0_f32,
                        Stroke::new(1.0_f32, m_bd),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        mill_btn_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Frez",
                        egui::FontId::proportional(9.8_f32),
                        m_fg,
                    );
                } else {
                    ui.allocate_ui_with_layout(
                        Vec2::new(w_pm, row_h),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0_f32;
                            ui.label(
                                RichText::new(param_line1)
                                    .monospace()
                                    .size(10.5_f32)
                                    .color(TX_2),
                            );
                            if !param_line2.is_empty() {
                                ui.label(
                                    RichText::new(param_line2)
                                        .monospace()
                                        .size(10.0_f32)
                                        .color(TX_3),
                                );
                            }
                        },
                    );
                }
            });
        })
        .response;

    let r = resp.rect;
    if selected {
        ui.painter()
            .line_segment([r.left_top(), r.left_bottom()], Stroke::new(2.0_f32, ACC_2));
    }
    ui.painter().line_segment(
        [r.left_bottom(), r.right_bottom()],
        Stroke::new(1.0_f32, Color32::from_rgb(26, 26, 26)),
    );

    let row_click = resp.interact(egui::Sense::click());
    let mut toggled = None;
    if let Some((op_idx, _, _)) = groove_toggle {
        let saw_resp = ui
            .interact(
                saw_btn_rect,
                egui::Id::new(("ops_row_saw", op_idx)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Wykonaj tarczą piły 4 mm w osi X (automatycznie u góry Face 5)");
        let mill_resp = ui
            .interact(
                mill_btn_rect,
                egui::Id::new(("ops_row_mill", op_idx)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Wykonaj frezem wrzeciona ATC (możliwe z obu stron: góra i dół)");
        if saw_resp.clicked() {
            toggled = Some(true);
        } else if mill_resp.clicked() {
            toggled = Some(false);
        }
    }

    (row_click, toggled)
}

/// Zwijany nagłówek grupy CSV w lewym panelu trybu Formatki (styl identyczny jak grupy grubości w Nestingu).
fn draw_csv_group_header(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    title: &str,
    meta: &str,
    row_outer_w: f32,
    collapsed: bool,
    can_remove: bool,
) -> (bool, bool) {
    let (gr, _) = ui.allocate_exact_size(Vec2::new(row_outer_w, 26.0), egui::Sense::hover());
    let id_base = egui::Id::new(id_salt);
    let rm_r = egui::Rect::from_center_size(
        egui::pos2(gr.right() - 16.0, gr.center().y),
        Vec2::new(20.0, 20.0),
    );
    let hdr_right = if can_remove { rm_r.left() - 2.0 } else { gr.right() };
    let hdr_r = egui::Rect::from_min_max(gr.left_top(), egui::pos2(hdr_right, gr.bottom()));

    let hdr_resp = ui.interact(hdr_r, id_base.with("hdr"), egui::Sense::click());
    let rm_resp = if can_remove {
        Some(ui.interact(rm_r, id_base.with("rm"), egui::Sense::click()))
    } else {
        None
    };

    if ui.is_rect_visible(gr) {
        let p = ui.painter();
        p.rect_filled(gr, 0.0_f32, BG_3);
        p.line_segment(
            [gr.left_bottom(), gr.right_bottom()],
            Stroke::new(1.0_f32, LINE_2),
        );

        let ch_r = egui::Rect::from_center_size(
            egui::pos2(gr.left() + 14.0, gr.center().y),
            Vec2::splat(13.0),
        );
        draw_icon(
            p,
            if collapsed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            ch_r,
            TX_3,
        );

        let title_gal = p.layout_no_wrap(title.to_string(), egui::FontId::monospace(12.0_f32), TX);
        let tx_x = gr.left() + 26.0;
        let max_title_w = (hdr_right - tx_x - 84.0).max(60.0);
        let title_clip = egui::Rect::from_min_max(
            egui::pos2(tx_x, gr.top()),
            egui::pos2((tx_x + max_title_w).min(hdr_right - 4.0), gr.bottom()),
        );
        p.with_clip_rect(title_clip).galley(
            egui::pos2(tx_x, gr.center().y - title_gal.size().y * 0.5),
            title_gal.clone(),
            TX,
        );

        let meta_x = (tx_x + title_gal.size().x.min(max_title_w) + 8.0).min(hdr_right - 4.0);
        let max_meta_w = (hdr_right - meta_x - 4.0).max(0.0);
        if max_meta_w > 16.0 {
            let clip_p = p.with_clip_rect(egui::Rect::from_min_max(
                egui::pos2(meta_x, gr.top()),
                egui::pos2(hdr_right - 4.0, gr.bottom()),
            ));
            clip_p.text(
                egui::pos2(meta_x, gr.center().y),
                egui::Align2::LEFT_CENTER,
                meta,
                egui::FontId::monospace(10.5_f32),
                TX_2,
            );
        }

        if let Some(ref rr) = rm_resp {
            if rr.hovered() {
                p.rect_filled(rm_r, 0.0_f32, BAD_BG);
            }
            let ico_r = egui::Rect::from_center_size(rm_r.center(), Vec2::splat(10.0));
            draw_icon(
                p,
                Icon::Close,
                ico_r,
                if rr.hovered() { BAD_TX } else { TX_3 },
            );
        }
    }

    if hdr_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui_kit::set_hint(ui.ctx(), "Kliknij, aby zwinąć lub rozwinąć grupę CSV");
    }
    let clicked_rm = if let Some(rr) = rm_resp {
        if rr.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            ui_kit::set_hint(ui.ctx(), "Usuń ten plik CSV z listy");
        }
        rr.clicked()
    } else {
        false
    };

    (hdr_resp.clicked(), clicked_rm)
}

/// 5 ikon narzędzi (15×15 px, obrys 1.35 px) na prawej pionowej szynie kafelka A3 w trybie Formatki.
fn draw_parts_tile_rail_icon(p: &egui::Painter, c: egui::Pos2, idx: usize, col: Color32) {
    let sc = 15.0_f32 / 24.0_f32;
    let pt = |x: f32, y: f32| egui::pos2(c.x + (x - 12.0) * sc, c.y + (y - 12.0) * sc);
    let rc = |x: f32, y: f32, w: f32, h: f32| egui::Rect::from_min_size(pt(x, y), Vec2::new(w * sc, h * sc));
    let s = Stroke::new(1.35_f32, col);
    match idx {
        0 => {
            // Obrzeże
            p.add(egui::Shape::line(vec![pt(14.5, 5.0), pt(5.5, 5.0), pt(5.5, 19.0), pt(14.5, 19.0)], s));
            p.rect_stroke(rc(17.0, 5.0, 2.4, 14.0), 0.0_f32, s, egui::StrokeKind::Middle);
        }
        1 => {
            // Naddatek
            p.rect_stroke(rc(3.5, 5.5, 11.0, 13.0), 0.0_f32, s, egui::StrokeKind::Middle);
            p.add(egui::Shape::dashed_line(
                &[pt(14.5, 5.5), pt(20.5, 5.5), pt(20.5, 18.5), pt(14.5, 18.5)],
                s,
                2.0_f32,
                1.5_f32,
            ));
        }
        2 => {
            // Listwa LST
            p.add(egui::Shape::closed_line(vec![pt(3.0, 18.5), pt(3.0, 7.0), pt(11.0, 7.0), pt(16.5, 18.5)], s));
            p.add(egui::Shape::closed_line(vec![pt(13.0, 6.5), pt(21.0, 6.5), pt(21.0, 10.5), pt(14.8, 10.5)], s));
        }
        3 => {
            // Zacięcie (2XL)
            p.add(egui::Shape::closed_line(vec![pt(2.2, 4.8), pt(18.5, 4.8), pt(10.2, 19.2), pt(2.2, 19.2)], s));
            let mut arc_pts = Vec::with_capacity(9);
            let ac = pt(10.2, 19.2);
            let ar = 9.5 * sc;
            for k in 0..=8 {
                let a = -1.048_f32 * (k as f32) / 8.0_f32;
                arc_pts.push(egui::pos2(ac.x + ar * a.cos(), ac.y + ar * a.sin()));
            }
            p.add(egui::Shape::line(arc_pts, s));
        }
        _ => {
            // Strona płyty (ma znaczenie)
            p.rect_stroke(rc(4.0, 4.5, 16.0, 15.0), 0.0_f32, s, egui::StrokeKind::Middle);
            p.line_segment([pt(7.5, 11.5), pt(11.5, 7.5)], s);
            p.line_segment([pt(9.5, 15.0), pt(16.0, 8.5)], s);
        }
    }
}

fn panel_edge_code_display(loaded: &LoadedStepPanel, drawer_dk: bool) -> String {
    let tpls = tekton_core::edge_code::default_part_edge_templates(drawer_dk);
    let has_edges = loaded.program.edges.active_count() > 0
        || loaded.dxf_program.outline.iter().any(|pt| pt.banded);
    let ec_res = tekton_core::edge_code::format_edge_code_with_order(
        &loaded.file_stem,
        &loaded.dxf_program.outline,
        &loaded.program.edges,
        loaded.dxf_program.length,
        loaded.dxf_program.width,
        has_edges || loaded.csv_enrichment.edge_code.is_some(),
        &tpls,
        loaded.edge_order_override,
    );
    loaded
        .csv_enrichment
        .edge_code
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or(ec_res.code)
}

fn drill_faces_summary(ops: &[Operation]) -> String {
    let mut f5 = false;
    let mut f6 = false;
    let mut thru = false;
    let mut sides = [false; 4];

    for op in ops {
        match op {
            Operation::VerticalDrill { face, is_through, .. } => {
                if *is_through {
                    f5 = true;
                    thru = true;
                } else if *face == 6 {
                    f6 = true;
                } else {
                    f5 = true;
                }
            }
            Operation::HorizontalDrill { face, .. } => {
                if (1..=4).contains(face) {
                    sides[(*face - 1) as usize] = true;
                }
            }
            Operation::LamelloP14 { face, .. } => {
                if (1..=4).contains(face) {
                    sides[(*face - 1) as usize] = true;
                } else if *face == 6 {
                    f6 = true;
                } else {
                    f5 = true;
                }
            }
            Operation::LamelloCabineo { face, edge_face, .. } => {
                if *face == 6 {
                    f6 = true;
                } else {
                    f5 = true;
                }
                if (1..=4).contains(edge_face) {
                    sides[(*edge_face - 1) as usize] = true;
                }
            }
            Operation::Groove { face, .. } => {
                if *face == 6 {
                    f6 = true;
                } else {
                    f5 = true;
                }
            }
            Operation::MillPocket {
                face,
                is_through,
                informative_only,
                ..
            } => {
                if *informative_only {
                    // Wycięcie informacyjne nie generuje przejazdu freza na żadnej stronie
                } else if *is_through {
                    f5 = true;
                    thru = true;
                } else if *face == 6 {
                    f6 = true;
                } else {
                    f5 = true;
                }
            }
            Operation::ContourCut { .. } => {
                f5 = true;
                f6 = true;
            }
        }
    }

    let mut parts: Vec<String> = Vec::new();
    if f5 {
        parts.push("F5".to_string());
    }
    if f6 {
        parts.push("F6".to_string());
    } else if thru {
        parts.push("F6(p)".to_string());
    }
    let side_list: Vec<String> = sides
        .iter()
        .enumerate()
        .filter(|(_, on)| **on)
        .map(|(i, _)| format!("B{}", i + 1))
        .collect();
    if !side_list.is_empty() {
        parts.push(side_list.join("/"));
    }
    parts.join(" · ")
}

fn drill_aggregates(
    ops: &[Operation],
    saw_thickness: f64,
    max_saw_width: f64,
) -> Vec<(&'static str, Color32, Color32, Color32)> {
    let mut has_drill = false;
    let mut has_mill = false;
    let mut has_saw = false;
    let mut has_p14 = false;
    let mut has_cab = false;
    let mut has_cut = false;

    for op in ops {
        match op {
            Operation::VerticalDrill { .. } | Operation::HorizontalDrill { .. } => has_drill = true,
            Operation::LamelloP14 { .. } => has_p14 = true,
            Operation::LamelloCabineo { .. } => has_cab = true,
            Operation::Groove {
                face,
                y,
                end_y,
                width,
                is_rabbet,
                prefer_saw,
                ..
            } => {
                if groove_uses_saw_blade(
                    *face,
                    *y,
                    *end_y,
                    *width,
                    *is_rabbet,
                    *prefer_saw,
                    saw_thickness,
                    max_saw_width,
                ) {
                    has_saw = true;
                } else {
                    has_mill = true;
                }
            }
            Operation::MillPocket {
                informative_only: false,
                ..
            } => has_mill = true,
            Operation::MillPocket {
                informative_only: true,
                ..
            } => {}
            Operation::ContourCut { .. } => has_cut = true,
        }
    }

    let mut out = Vec::new();
    if has_drill {
        out.push((
            "Wiertła",
            Color32::from_rgb(18, 37, 51),
            Color32::from_rgb(43, 92, 122),
            Color32::from_rgb(124, 196, 237),
        ));
    }
    if has_mill {
        out.push((
            "Frez",
            Color32::from_rgb(46, 40, 16),
            Color32::from_rgb(125, 107, 36),
            Color32::from_rgb(232, 208, 107),
        ));
    }
    if has_saw {
        out.push((
            "Piła",
            Color32::from_rgb(51, 24, 22),
            Color32::from_rgb(125, 58, 53),
            Color32::from_rgb(232, 135, 127),
        ));
    }
    if has_p14 {
        out.push((
            "P14",
            Color32::from_rgb(34, 28, 54),
            Color32::from_rgb(91, 77, 138),
            Color32::from_rgb(184, 170, 235),
        ));
    }
    if has_cab {
        out.push((
            "Cabineo",
            Color32::from_rgb(54, 32, 16),
            Color32::from_rgb(138, 79, 38),
            Color32::from_rgb(240, 166, 110),
        ));
    }
    if has_cut {
        out.push((
            "Wycięcie F5+F6",
            Color32::from_rgb(18, 43, 35),
            Color32::from_rgb(40, 115, 88),
            Color32::from_rgb(102, 217, 168),
        ));
    }
    out
}

fn draw_drill_chip_ui(
    ui: &mut egui::Ui,
    label: &str,
    bg: Color32,
    bd: Color32,
    fg: Color32,
) {
    let font = egui::FontId::monospace(10.0_f32);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    let w = (galley.size().x + 10.0_f32).max(18.0_f32);
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 18.0_f32), egui::Sense::hover());
    if ui.is_rect_visible(r) {
        let p = ui.painter();
        p.rect_filled(r, 0.0_f32, bg);
        p.rect_stroke(r, 0.0_f32, Stroke::new(1.0_f32, bd), egui::StrokeKind::Inside);
        p.galley(
            egui::pos2(r.center().x - galley.size().x * 0.5, r.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
    }
}

/// Normalizuje tekst do wyszukiwania (małe litery + składanie polskich znaków diakrytycznych).
fn fold_pl_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(|c| c.to_lowercase()) {
        let mapped = match ch {
            'ą' => 'a',
            'ć' => 'c',
            'ę' => 'e',
            'ł' => 'l',
            'ń' => 'n',
            'ó' => 'o',
            'ś' => 's',
            'ź' | 'ż' => 'z',
            _ => ch,
        };
        out.push(mapped);
    }
    out
}

/// Wyciąga nazwę klienta z dopasowanego wiersza CSV (kolumna `klient`/`client`/`projekt`/`kolumna18`, fallback indeks `17`).
fn extract_csv_row_client(doc: &CsvTableDocument, row_idx: usize) -> Option<&str> {
    let row = doc.rows.get(row_idx)?;
    let col_idx = doc
        .headers
        .iter()
        .position(|h| {
            let hn = fold_pl_ascii(h.trim());
            matches!(hn.as_str(), "klient" | "client" | "projekt" | "kolumna18")
        })
        .or_else(|| (row.len() > 17).then_some(17))?;
    let val = row.get(col_idx)?.trim();
    (!val.is_empty()).then_some(val)
}

/// Sprawdza czy formatka pasuje do zapytania z wyszukiwarki lewego panelu.
/// Obsługuje: wiele tokenów (AND), negację `!token`, prefiksy `klucz:wartosc`
/// (`trasa:`, `mat:`/`material:`, `klient:`, `kod:`/`szafka:`, `obr:`/`obrzeze:`/`2d2k:`,
/// `gr:`/`grubosc:`, `csv:`, `narzedzie:`/`tool:`) oraz słowa kluczowe narzędzi, tras i tekstu.
fn panel_matches_search_query(
    p: &LoadedStepPanel,
    csv_doc: Option<&CsvTableDocument>,
    query: &str,
    drawer_dk: bool,
) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }

    let csv_match = csv_doc.and_then(|doc| {
        match_panel_to_csv_doc(doc, &p.file_stem, &p.dxf_program, &p.program.edges)
    });
    let csv_material = csv_match
        .as_ref()
        .map(|m| fold_pl_ascii(&m.csv_material))
        .unwrap_or_default();
    let csv_client = csv_doc
        .zip(csv_match.as_ref())
        .and_then(|(doc, m)| extract_csv_row_client(doc, m.row_idx))
        .map(fold_pl_ascii)
        .unwrap_or_default();

    let eff_edge_code = if let Some(ec) = p
        .csv_enrichment
        .edge_code
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        fold_pl_ascii(ec)
    } else {
        let tpls = tekton_core::edge_code::default_part_edge_templates(drawer_dk);
        let has_edges = p.program.edges.active_count() > 0
            || p.dxf_program.outline.iter().any(|pt| pt.banded);
        let res = tekton_core::edge_code::format_edge_code_with_order(
            &p.file_stem,
            &p.dxf_program.outline,
            &p.program.edges,
            p.dxf_program.length,
            p.dxf_program.width,
            has_edges,
            &tpls,
            p.edge_order_override,
        );
        fold_pl_ascii(&res.code)
    };

    let has_band = p.program.edges.active_count() > 0
        || p.program.outline.iter().any(|pt| pt.banded)
        || p.dxf_program.outline.iter().any(|pt| pt.banded);
    let has_allowance = !p.edge_allowances.is_empty() || p.csv_enrichment.allowance.is_some();
    let has_strip = !p.slant_strips.is_empty();
    let has_bevel = !p.edge_bevels.is_empty();
    let surf = p.surface_face;

    let has_lamello = p
        .program
        .operations
        .iter()
        .any(|op| matches!(op, Operation::LamelloP14 { .. }));
    let has_cabineo = p
        .program
        .operations
        .iter()
        .any(|op| matches!(op, Operation::LamelloCabineo { .. }));
    let has_groove = p
        .program
        .operations
        .iter()
        .any(|op| matches!(op, Operation::Groove { .. }));
    let has_mill = p.program.operations.iter().any(|op| {
        matches!(
            op,
            Operation::MillPocket {
                informative_only: false,
                ..
            } | Operation::ContourCut { .. }
        )
    });
    let has_drill = p.program.operations.iter().any(|op| {
        matches!(
            op,
            Operation::VerticalDrill { .. } | Operation::HorizontalDrill { .. }
        )
    });

    let route = p.effective_route();

    let name_f = fold_pl_ascii(&p.program.name);
    let stem_f = fold_pl_ascii(&p.file_stem);
    let id_f = fold_pl_ascii(&p.program.id);
    let code_f = p
        .csv_enrichment
        .code
        .as_deref()
        .map(fold_pl_ascii)
        .unwrap_or_default();
    let desc_f = p
        .csv_enrichment
        .description
        .as_deref()
        .map(fold_pl_ascii)
        .unwrap_or_default();
    let room_f = p
        .csv_enrichment
        .room
        .as_deref()
        .map(fold_pl_ascii)
        .unwrap_or_default();
    let cab_f = p
        .csv_enrichment
        .cabinet_no
        .as_deref()
        .map(fold_pl_ascii)
        .unwrap_or_default();
    let cmt_f = p
        .csv_enrichment
        .comment
        .as_deref()
        .map(fold_pl_ascii)
        .unwrap_or_default();
    let dims_f = format!(
        "{}x{} {}x{}x{} {}mm",
        format_num(p.program.length),
        format_num(p.program.width),
        format_num(p.program.length),
        format_num(p.program.width),
        format_num(p.program.thickness),
        format_num(p.program.thickness)
    )
    .to_lowercase();

    let match_tool_kw = |kw: &str| -> Option<bool> {
        match kw {
            "obrzeze" | "obrzeza" | "okleina" | "obr" => Some(has_band),
            "naddatek" | "naddatki" | "nad" => Some(has_allowance),
            "listwa" | "listwy" | "lst" => Some(has_strip),
            "zaciecie" | "zaciecia" | "skos" | "skosy" => Some(has_bevel),
            "akryl" | "akr" => Some(surf == tekton_core::step_csv_pairing::SurfaceFace::AcrylicTop),
            "plecy" | "plc" => Some(surf == tekton_core::step_csv_pairing::SurfaceFace::BackerTop),
            "strona" => Some(surf != tekton_core::step_csv_pairing::SurfaceFace::None),
            "lamello" | "p14" => Some(has_lamello),
            "cabineo" => Some(has_cabineo),
            "nuta" | "wreg" => Some(has_groove),
            "frez" | "frezowanie" => Some(has_mill),
            "wiercenia" | "otwory" => Some(has_drill),
            _ => None,
        }
    };

    for raw_tok in trimmed.split_whitespace() {
        let (negated, tok_body) = if let Some(rest) = raw_tok.strip_prefix('!') {
            (true, rest)
        } else {
            (false, raw_tok)
        };
        if tok_body.is_empty() {
            continue;
        }
        let tok = fold_pl_ascii(tok_body);

        let matched = if let Some((k, v)) = tok.split_once(':') {
            if v.is_empty() {
                true
            } else {
                match k {
                    "trasa" => match v {
                        "w" | "wiertarka" => route == MachiningRoute::DrillMachine,
                        "n" | "nesting" => route == MachiningRoute::NestingDrill,
                        "r" | "rozkroj" => route == MachiningRoute::CutOnly,
                        _ => false,
                    },
                    "mat" | "material" => csv_material.contains(v),
                    "klient" => csv_client.contains(v) || room_f.contains(v),
                    "kod" | "szafka" => {
                        code_f.contains(v) || cab_f.contains(v) || id_f.contains(v)
                    }
                    "obr" | "obrzeze" | "2d2k" => eff_edge_code.contains(v),
                    "gr" | "grubosc" => {
                        let thk_str = format_num(p.program.thickness);
                        thk_str == v
                            || v.parse::<f64>()
                                .is_ok_and(|n| (n - p.program.thickness).abs() < 0.2)
                    }
                    "csv" => match v {
                        "ok" => csv_match.as_ref().is_some_and(|m| !m.has_any_mismatch()),
                        "blad" | "warn" | "!" => {
                            csv_match.as_ref().is_some_and(|m| m.has_any_mismatch())
                        }
                        "brak" => csv_match.is_none(),
                        _ => false,
                    },
                    "narzedzie" | "tool" => match_tool_kw(v).unwrap_or(false),
                    _ => false,
                }
            }
        } else {
            let kw_hit = match tok.as_str() {
                "wiertarka" => route == MachiningRoute::DrillMachine,
                "nesting" => route == MachiningRoute::NestingDrill,
                "rozkroj" => route == MachiningRoute::CutOnly,
                "csv!" => csv_match.as_ref().is_some_and(|m| m.has_any_mismatch()),
                other => match_tool_kw(other).unwrap_or(false),
            };
            let text_hit = name_f.contains(&tok)
                || stem_f.contains(&tok)
                || id_f.contains(&tok)
                || code_f.contains(&tok)
                || desc_f.contains(&tok)
                || room_f.contains(&tok)
                || cab_f.contains(&tok)
                || cmt_f.contains(&tok)
                || csv_material.contains(&tok)
                || csv_client.contains(&tok)
                || eff_edge_code.contains(&tok)
                || dims_f.contains(&tok);
            kw_hit || text_hit
        };

        if negated {
            if matched {
                return false;
            }
        } else if !matched {
            return false;
        }
    }

    true
}
