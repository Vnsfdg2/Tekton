//! Okno dialogowe podsumowania parowania **STEP ↔ CSV** w układzie `.dlg`
//! (identyczny układ wizualny jak okno eksportu DXF w trybie Nestingu),
//! z wbudowanym mapowaniem kolumn dowolnego pliku CSV na standard produkcyjny Tekton
//! oraz uzupełnianiem brakującego Klienta / Materiału / Zlecenia.

use crate::theme::*;
use crate::ui_kit::{BtnSpec, BtnVariant, Icon, btn, show_modal_dlg};
use egui::{Align2, Color32, FontId, Pos2, RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2};
use std::path::PathBuf;
use tekton_core::csv_edges::CsvTableDocument;
use tekton_core::step_csv_pairing::{
    CsvColumnMap, EdgeVerifyStatus, PairingRowStatus, StepCsvPairingReport,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingFilter {
    All,
    Ok,
    Warning,
    StepOnly,
    CsvOnly,
}

#[derive(Clone)]
pub struct PairingCsvEntry {
    pub filename: String,
    pub source_doc: CsvTableDocument,
    pub column_map: CsvColumnMap,
    pub report: StepCsvPairingReport,
    pub source_csv_path: Option<PathBuf>,
    pub client_input: String,
    pub order_input: String,
    pub fallback_material_input: String,
}

pub struct PairingModalState {
    pub entries: Vec<PairingCsvEntry>,
    pub active_entry_idx: usize,
    pub unmatched_step_count: usize,
    pub source_doc: CsvTableDocument,
    pub column_map: CsvColumnMap,
    pub report: StepCsvPairingReport,
    pub source_csv_path: Option<PathBuf>,
    pub filter: PairingFilter,
    pub show_mapper: bool,
    pub client_input: String,
    pub order_input: String,
    pub fallback_material_input: String,
    pub export_status: Option<(String, bool)>,
}

impl PairingModalState {
    pub fn from_entries(
        entries: Vec<PairingCsvEntry>,
        unmatched_step_count: usize,
    ) -> Self {
        let first = entries.first().cloned().expect("entries non-empty");
        let show_mapper = entries
            .iter()
            .any(|e| e.column_map.needs_manual_mapping());
        Self {
            entries,
            active_entry_idx: 0,
            unmatched_step_count,
            source_doc: first.source_doc,
            column_map: first.column_map,
            report: first.report,
            source_csv_path: first.source_csv_path,
            filter: PairingFilter::All,
            show_mapper,
            client_input: first.client_input,
            order_input: first.order_input,
            fallback_material_input: first.fallback_material_input,
            export_status: None,
        }
    }

    pub fn new(
        source_doc: CsvTableDocument,
        report: StepCsvPairingReport,
        source_csv_path: Option<PathBuf>,
    ) -> Self {
        let filename = source_csv_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| report.csv_filename.clone());
        let entry = PairingCsvEntry {
            filename,
            column_map: report.column_map.clone(),
            client_input: report.detected_client.clone(),
            order_input: report.detected_order.clone(),
            fallback_material_input: String::new(),
            source_doc,
            report,
            source_csv_path,
        };
        Self::from_entries(vec![entry], 0)
    }

    pub fn sync_active_to_entries(&mut self) {
        if let Some(slot) = self.entries.get_mut(self.active_entry_idx) {
            slot.source_doc = self.source_doc.clone();
            slot.column_map = self.column_map.clone();
            slot.report = self.report.clone();
            slot.source_csv_path = self.source_csv_path.clone();
            slot.client_input = self.client_input.clone();
            slot.order_input = self.order_input.clone();
            slot.fallback_material_input = self.fallback_material_input.clone();
        }
    }

    pub fn switch_entry(&mut self, next_idx: usize) {
        if next_idx >= self.entries.len() || next_idx == self.active_entry_idx {
            return;
        }
        self.sync_active_to_entries();
        let e = self.entries[next_idx].clone();
        self.active_entry_idx = next_idx;
        self.source_doc = e.source_doc;
        self.column_map = e.column_map;
        self.report = e.report;
        self.source_csv_path = e.source_csv_path;
        self.client_input = e.client_input;
        self.order_input = e.order_input;
        self.fallback_material_input = e.fallback_material_input;
        self.show_mapper = self.column_map.needs_manual_mapping();
        self.export_status = None;
    }
}

pub enum PairingModalAction {
    None,
    Cancel,
    ApplyAndClose,
    ExportProductionCsv,
    RecomputePairing,
    SelectPanel(usize),
}

fn fmt_dim(v: f64) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.1}")
    }
}

fn col_option_label(doc: &CsvTableDocument, idx: usize) -> String {
    let hdr = doc
        .headers
        .get(idx)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("—");
    let sample = doc
        .rows
        .first()
        .and_then(|r| r.get(idx))
        .map(|s| s.trim().trim_matches('"'))
        .unwrap_or("");
    let sample_short: String = sample.chars().take(18).collect();
    if sample_short.is_empty() {
        format!("#{}: {hdr}", idx + 1)
    } else {
        format!("#{}: {hdr} (np. \"{sample_short}\")", idx + 1)
    }
}

fn draw_col_combo(
    ui: &mut egui::Ui,
    id_salt: &str,
    label: &str,
    required_missing: bool,
    doc: &CsvTableDocument,
    val: &mut Option<usize>,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let lbl_col = if required_missing { WARN } else { TX_2 };
        ui.allocate_ui_with_layout(
            Vec2::new(112.0, 22.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.label(RichText::new(label).size(FS_SM).color(lbl_col));
            },
        );
        let selected_txt = match *val {
            Some(i) if i < doc.headers.len() => col_option_label(doc, i),
            _ => "— brak —".to_string(),
        };
        egui::ComboBox::from_id_salt(id_salt)
            .width(210.0)
            .selected_text(RichText::new(selected_txt).monospace().size(10.5_f32))
            .show_ui(ui, |ui| {
                if ui.selectable_value(val, None, "— brak —").changed() {
                    changed = true;
                }
                for ci in 0..doc.headers.len() {
                    let lbl = col_option_label(doc, ci);
                    if ui.selectable_value(val, Some(ci), lbl).changed() {
                        changed = true;
                    }
                }
            });
    });
    changed
}

/// Rysuje modal podsumowania parowania STEP ↔ CSV w stylu `.dlg` (układ eksportu DXF),
/// z możliwością mapowania kolumn obcego CSV na standard Tekton oraz uzupełnienia Klienta / Materiału.
pub fn draw_pairing_modal(
    ctx: &egui::Context,
    state: &mut PairingModalState,
) -> PairingModalAction {
    let mut action = PairingModalAction::None;
    let mut select_panel: Option<usize> = None;
    let mut toggle_override_row: Option<usize> = None;
    let mut recompute_requested = false;
    let mut switch_tab: Option<usize> = None;

    let total_cnt = state.report.rows.len();
    let ok_cnt = state.report.ok_count;
    let warn_cnt = state.report.warning_count;
    let step_only_cnt = state.report.step_only_count;
    let csv_only_cnt = state.report.csv_only_count;

    let any_missing_mat = !state.report.has_material_col
        || state
            .report
            .rows
            .iter()
            .any(|r| r.panel_idx.is_some() && r.csv_material.trim().is_empty());
    let missing_client = !state.report.has_client_col && state.client_input.trim().is_empty();

    let closed = show_modal_dlg(
        ctx,
        "dlg_step_csv_pairing",
        "Parowanie STEP ↔ CSV → Standard Tekton",
        760.0,
        |ui| {
            if state.entries.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (ei, entry) in state.entries.iter().enumerate() {
                        let active = ei == state.active_entry_idx;
                        let matched_n = if active {
                            state.report.rows.iter().filter(|r| r.panel_idx.is_some()).count()
                        } else {
                            entry.report.rows.iter().filter(|r| r.panel_idx.is_some()).count()
                        };
                        let total_r = entry.source_doc.rows.len();
                        let lbl = format!("{} ({matched_n}/{total_r})", entry.filename);
                        let id_str = format!("dlg_pair_tab_{ei}");
                        if btn(
                            ui,
                            BtnSpec::new(&id_str, &lbl)
                                .icon(Icon::Csv)
                                .active(active)
                                .height(22.0),
                        )
                        .clicked()
                        {
                            switch_tab = Some(ei);
                        }
                    }
                    if state.unmatched_step_count > 0 {
                        ui.label(
                            RichText::new(format!(
                                "· Poza CSV: {} STEP",
                                state.unmatched_step_count
                            ))
                            .size(FS_SM)
                            .color(WARN),
                        );
                    }
                });
                ui.add_space(5.0);
            }

            // 1. Pasek źródła CSV + przycisk przełączania mapowania kolumn
            ui.horizontal(|ui| {
                ui.label(RichText::new("ŹRÓDŁO CSV").size(FS_SM).color(TX_3));
                ui.label(
                    RichText::new(format!("· {}", state.report.schema.label()))
                        .size(FS_SM)
                        .color(ACC_2),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let map_lbl = if state.show_mapper {
                        "Ukryj mapowanie kolumn"
                    } else {
                        "Mapuj kolumny…"
                    };
                    if btn(
                        ui,
                        BtnSpec::new("dlg_pair_toggle_mapper", map_lbl)
                            .icon(Icon::Gear)
                            .active(state.show_mapper)
                            .height(22.0),
                    )
                    .clicked()
                    {
                        state.show_mapper = !state.show_mapper;
                    }
                });
            });

            let avail_w = ui.available_width();
            let (box_r, _) = ui.allocate_exact_size(Vec2::new(avail_w, 24.0), Sense::hover());
            ui.painter().rect_filled(box_r, 0.0_f32, BG_0);
            ui.painter().rect_stroke(
                box_r,
                0.0_f32,
                Stroke::new(1.0_f32, LINE_2),
                StrokeKind::Inside,
            );
            let path_txt = state
                .source_csv_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| state.report.csv_filename.clone());
            let g = ui
                .painter()
                .layout_no_wrap(path_txt, FontId::monospace(10.5_f32), TX);
            ui.painter()
                .with_clip_rect(box_r.shrink2(Vec2::new(6.0, 0.0)))
                .galley(
                    Pos2::new(box_r.left() + 8.0, box_r.center().y - g.size().y * 0.5),
                    g,
                    TX,
                );

            ui.add_space(5.0);

            // 2. Pasek uzupełniania danych standardu Tekton (Klient / Zlecenie / brakujący Materiał)
            let warn_missing_bar = missing_client || (any_missing_mat && state.fallback_material_input.trim().is_empty());
            egui::Frame::NONE
                .fill(if warn_missing_bar {
                    Color32::from_rgb(36, 28, 16)
                } else {
                    BG_0
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if warn_missing_bar { WARN } else { LINE_2 },
                ))
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if warn_missing_bar {
                        let mut miss_parts = Vec::new();
                        if !state.report.has_client_col && state.client_input.trim().is_empty() {
                            miss_parts.push("Klient");
                        }
                        if any_missing_mat && state.fallback_material_input.trim().is_empty() {
                            miss_parts.push("Materiał");
                        }
                        ui.label(
                            RichText::new(format!(
                                "Brak w CSV: {} — możesz dopisać poniżej przed przepisaniem na standard Tekton:",
                                miss_parts.join(", ")
                            ))
                            .size(FS_XS)
                            .color(WARN),
                        );
                        ui.add_space(3.0);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new("Klient:").size(FS_SM).color(if missing_client { WARN } else { TX_2 }));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.client_input)
                                .desired_width(135.0)
                                .font(FontId::monospace(11.0))
                                .hint_text("np. Patryk"),
                        );
                        ui.label(RichText::new("Zlecenie:").size(FS_SM).color(TX_2));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.order_input)
                                .desired_width(110.0)
                                .font(FontId::monospace(11.0))
                                .hint_text("np. 2026-01"),
                        );
                        ui.label(
                            RichText::new("Domyślny materiał:")
                                .size(FS_SM)
                                .color(if any_missing_mat && state.fallback_material_input.trim().is_empty() { WARN } else { TX_2 }),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut state.fallback_material_input)
                                .desired_width(165.0)
                                .font(FontId::monospace(11.0))
                                .hint_text("gdy brak w wierszu CSV"),
                        );
                    });
                });

            // 3. Opcjonalny / automatyczny panel ręcznego mapowania kolumn CSV → Standard Tekton
            if state.show_mapper {
                ui.add_space(5.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(16, 18, 22))
                    .stroke(Stroke::new(1.0_f32, ACC_2))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("MAPOWANIE KOLUMN CSV → STANDARD TEKTON")
                                    .size(FS_SM)
                                    .strong()
                                    .color(ACC_2),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if btn(
                                    ui,
                                    BtnSpec::new("dlg_pair_recompute", "Przelicz parowanie")
                                        .variant(BtnVariant::Primary)
                                        .icon(Icon::Refresh)
                                        .height(22.0),
                                )
                                .clicked()
                                {
                                    recompute_requested = true;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        let mut map_changed = false;
                        ui.columns(2, |cols| {
                            let need_code = state.column_map.col_code.is_none()
                                && state.column_map.col_file.is_none();
                            map_changed |= draw_col_combo(
                                &mut cols[0],
                                "map_code",
                                "Kod formatki:",
                                need_code,
                                &state.source_doc,
                                &mut state.column_map.col_code,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[0],
                                "map_len",
                                "Długość (L):",
                                state.column_map.col_len.is_none(),
                                &state.source_doc,
                                &mut state.column_map.col_len,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[0],
                                "map_wid",
                                "Szerokość (W):",
                                state.column_map.col_wid.is_none(),
                                &state.source_doc,
                                &mut state.column_map.col_wid,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[0],
                                "map_thk",
                                "Grubość (T):",
                                false,
                                &state.source_doc,
                                &mut state.column_map.col_thk,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[0],
                                "map_qty",
                                "Ilość (szt.):",
                                false,
                                &state.source_doc,
                                &mut state.column_map.col_qty,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[0],
                                "map_mat",
                                "Materiał / Płyta:",
                                state.column_map.col_material.is_none(),
                                &state.source_doc,
                                &mut state.column_map.col_material,
                            );

                            map_changed |= draw_col_combo(
                                &mut cols[1],
                                "map_file",
                                "Nazwa pliku:",
                                false,
                                &state.source_doc,
                                &mut state.column_map.col_file,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[1],
                                "map_desc",
                                "Opis / Nazwa:",
                                false,
                                &state.source_doc,
                                &mut state.column_map.col_desc,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[1],
                                "map_client",
                                "Klient:",
                                false,
                                &state.source_doc,
                                &mut state.column_map.col_client,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[1],
                                "map_zak",
                                "Obrzeża (kod):",
                                false,
                                &state.source_doc,
                                &mut state.column_map.col_zakladka,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[1],
                                "map_e1d",
                                "Oklejanie 1dł.:",
                                false,
                                &state.source_doc,
                                &mut state.column_map.col_e1d,
                            );
                            map_changed |= draw_col_combo(
                                &mut cols[1],
                                "map_e1s",
                                "Oklejanie 1szer.:",
                                false,
                                &state.source_doc,
                                &mut state.column_map.col_e1s,
                            );
                        });
                        if map_changed {
                            recompute_requested = true;
                        }
                    });
            }

            ui.add_space(6.0);

            // 4. Pasek filtrów / statystyk
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let chips: [(PairingFilter, String, Color32); 5] = [
                    (PairingFilter::All, format!("Wszystkie ({total_cnt})"), TX),
                    (PairingFilter::Ok, format!("OK ({ok_cnt})"), OK),
                    (PairingFilter::Warning, format!("Ostrzeżenia ({warn_cnt})"), WARN),
                    (
                        PairingFilter::StepOnly,
                        format!("Brak w CSV ({step_only_cnt})"),
                        TX_2,
                    ),
                    (
                        PairingFilter::CsvOnly,
                        format!("Brak STEP ({csv_only_cnt})"),
                        BAD,
                    ),
                ];
                for (flt, lbl, col) in chips {
                    let active = state.filter == flt;
                    let fill = if active {
                        Color32::from_rgb(32, 38, 46)
                    } else {
                        BG_0
                    };
                    let bd = if active { col } else { LINE_2 };
                    let galley =
                        ui.painter()
                            .layout_no_wrap(lbl, FontId::monospace(10.5_f32), col);
                    let sz = galley.size() + Vec2::new(14.0, 9.0);
                    let (r, resp) = ui.allocate_exact_size(sz, Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().rect_filled(r, 0.0_f32, fill);
                    ui.painter().rect_stroke(
                        r,
                        0.0_f32,
                        Stroke::new(if active { 1.3_f32 } else { 1.0_f32 }, bd),
                        StrokeKind::Inside,
                    );
                    ui.painter().galley(
                        Pos2::new(
                            r.center().x - galley.size().x * 0.5,
                            r.center().y - galley.size().y * 0.5,
                        ),
                        galley,
                        col,
                    );
                    if resp.clicked() {
                        state.filter = flt;
                    }
                }
            });

            ui.add_space(5.0);

            // 5. Nagłówek tabeli (3 kolumny jak w oknie eksportu DXF)
            let full_w = ui.available_width();
            let col1_w = (full_w * 0.30).floor();
            let col2_w = (full_w * 0.35).floor();
            let (th_r, _) = ui.allocate_exact_size(Vec2::new(full_w, 24.0), Sense::hover());
            ui.painter().line_segment(
                [th_r.left_bottom(), th_r.right_bottom()],
                Stroke::new(1.0_f32, LINE_2),
            );
            ui.painter().text(
                Pos2::new(th_r.left() + 6.0, th_r.center().y),
                Align2::LEFT_CENTER,
                "Kod (Nr_Szafki) / Plik",
                FontId::monospace(11.0),
                TX_3,
            );
            ui.painter().text(
                Pos2::new(th_r.left() + col1_w + 6.0, th_r.center().y),
                Align2::LEFT_CENTER,
                "Wymiary · Obrzeża · Trasa",
                FontId::monospace(11.0),
                TX_3,
            );
            ui.painter().text(
                Pos2::new(th_r.left() + col1_w + col2_w + 6.0, th_r.center().y),
                Align2::LEFT_CENTER,
                "Status (STEP ↔ CSV)",
                FontId::monospace(11.0),
                TX_3,
            );

            // 6. Przewijana lista wyników
            let list_h = if state.show_mapper { 185.0 } else { 275.0 };
            ScrollArea::vertical()
                .id_salt("dlg_pairing_rows_scroll")
                .max_height(list_h)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (idx, row) in state.report.rows.iter().enumerate() {
                        let visible = match state.filter {
                            PairingFilter::All => true,
                            PairingFilter::Ok => row.status == PairingRowStatus::Ok,
                            PairingFilter::Warning => row.status == PairingRowStatus::Warning,
                            PairingFilter::StepOnly => row.status == PairingRowStatus::StepOnly,
                            PairingFilter::CsvOnly => row.status == PairingRowStatus::CsvOnly,
                        };
                        if !visible {
                            continue;
                        }

                        let rw = ui.available_width();
                        let row_h = 25.0_f32;
                        let (rr, resp) = ui.allocate_exact_size(
                            Vec2::new(rw, row_h),
                            if row.panel_idx.is_some() {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        );
                        if resp.hovered() && row.panel_idx.is_some() {
                            ui.painter()
                                .rect_filled(rr, 0.0_f32, Color32::from_rgb(24, 28, 34));
                        }
                        ui.painter().line_segment(
                            [rr.left_bottom(), rr.right_bottom()],
                            Stroke::new(1.0_f32, Color32::from_rgb(28, 28, 28)),
                        );

                        let col1_txt = if row.file_stem.is_empty() {
                            format!("{} (tylko CSV)", row.code)
                        } else if row.code.is_empty() {
                            row.file_stem.clone()
                        } else if row.file_stem.starts_with(&row.code) {
                            row.file_stem.clone()
                        } else {
                            format!("{} · {}", row.code, row.file_stem)
                        };
                        let c1_clip = egui::Rect::from_min_max(
                            rr.min,
                            Pos2::new(rr.left() + col1_w - 4.0, rr.max.y),
                        );
                        ui.painter().with_clip_rect(c1_clip).text(
                            Pos2::new(rr.left() + 6.0, rr.center().y),
                            Align2::LEFT_CENTER,
                            col1_txt,
                            FontId::monospace(10.5_f32),
                            if row.panel_idx.is_some() { TX } else { TX_3 },
                        );

                        let dims_str = match (
                            row.step_length.or(row.csv_length),
                            row.step_width.or(row.csv_width),
                            row.step_thickness.or(row.csv_thickness),
                        ) {
                            (Some(l), Some(w), Some(t)) => {
                                format!("{}×{}×{}", fmt_dim(l), fmt_dim(w), fmt_dim(t))
                            }
                            _ => "—".to_string(),
                        };
                        let qty_str = row
                            .csv_qty
                            .filter(|&q| q > 1)
                            .map(|q| format!(" ×{q}"))
                            .unwrap_or_default();
                        let route_short = row
                            .route
                            .map(|rt| format!(" · {}", rt.csv_label()))
                            .unwrap_or_default();
                        let col2_txt = format!(
                            "{dims_str}{qty_str} · {}{route_short}",
                            row.resolved_edge_code
                        );
                        let c2_clip = egui::Rect::from_min_max(
                            Pos2::new(rr.left() + col1_w, rr.min.y),
                            Pos2::new(rr.left() + col1_w + col2_w - 4.0, rr.max.y),
                        );
                        ui.painter().with_clip_rect(c2_clip).text(
                            Pos2::new(rr.left() + col1_w + 6.0, rr.center().y),
                            Align2::LEFT_CENTER,
                            col2_txt,
                            FontId::monospace(10.5_f32),
                            TX_2,
                        );

                        let status_col = match row.status {
                            PairingRowStatus::Ok => OK,
                            PairingRowStatus::Allowance => Color32::from_rgb(192, 132, 252),
                            PairingRowStatus::Warning => WARN,
                            PairingRowStatus::StepOnly => TX_3,
                            PairingRowStatus::CsvOnly => BAD,
                        };
                        let has_edge_toggle = row.edge_status == EdgeVerifyStatus::Mismatch
                            && row.csv_synthesized_edges.is_some();
                        let status_right_limit = if has_edge_toggle {
                            rr.right() - 78.0
                        } else {
                            rr.right() - 4.0
                        };
                        let c3_clip = egui::Rect::from_min_max(
                            Pos2::new(rr.left() + col1_w + col2_w, rr.min.y),
                            Pos2::new(status_right_limit, rr.max.y),
                        );
                        let st_txt = if row.use_csv_edges_override {
                            format!("CSV ({}) · ręcznie", row.csv_edge_display)
                        } else {
                            row.status_summary.clone()
                        };
                        ui.painter().with_clip_rect(c3_clip).text(
                            Pos2::new(rr.left() + col1_w + col2_w + 6.0, rr.center().y),
                            Align2::LEFT_CENTER,
                            st_txt,
                            FontId::monospace(10.5_f32),
                            status_col,
                        );

                        if has_edge_toggle {
                            let btn_r = egui::Rect::from_min_size(
                                Pos2::new(rr.right() - 74.0, rr.top() + 3.0),
                                Vec2::new(70.0, row_h - 6.0),
                            );
                            let t_lbl = if row.use_csv_edges_override {
                                "Użyj STEP"
                            } else {
                                "Użyj CSV"
                            };
                            let t_resp = ui
                                .interact(
                                    btn_r,
                                    egui::Id::new(("pair_edge_ovr", idx)),
                                    Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(
                                    "Przełącz źródło obrzeży dla tej formatki (domyślnie STEP ma wyższy priorytet)",
                                );
                            ui.painter().rect_filled(
                                btn_r,
                                0.0_f32,
                                if t_resp.hovered() {
                                    Color32::from_rgb(48, 54, 64)
                                } else {
                                    BG_0
                                },
                            );
                            ui.painter().rect_stroke(
                                btn_r,
                                0.0_f32,
                                Stroke::new(1.0_f32, WARN),
                                StrokeKind::Inside,
                            );
                            ui.painter().text(
                                btn_r.center(),
                                Align2::CENTER_CENTER,
                                t_lbl,
                                FontId::monospace(9.5_f32),
                                WARN,
                            );
                            if t_resp.clicked() {
                                toggle_override_row = Some(idx);
                            }
                        }

                        if resp.clicked() {
                            if let Some(p_idx) = row.panel_idx {
                                select_panel = Some(p_idx);
                            }
                        }
                    }
                });

            ui.add_space(5.0);
            if let Some((ref msg, is_err)) = state.export_status {
                ui.label(
                    RichText::new(msg)
                        .size(FS_SM)
                        .color(if is_err { BAD } else { OK }),
                );
            } else {
                ui.label(
                    RichText::new(
                        "„Zastosuj i zamknij” przepisuje CSV w pamięci na standard Tekton (kol. 25 Nr_Szafki = kod, kol. 26 Wiercenia = trasa, kol. 28 Nazwa_Pliku = STEP).",
                    )
                    .size(FS_XS)
                    .color(TX_3),
                );
            }
        },
        |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                if btn(
                    ui,
                    BtnSpec::new("dlg_pair_apply", "Zastosuj i przepisz CSV")
                        .variant(BtnVariant::Success)
                        .icon(Icon::Check)
                        .min_width(165.0),
                )
                .clicked()
                {
                    action = PairingModalAction::ApplyAndClose;
                }

                if btn(
                    ui,
                    BtnSpec::new("dlg_pair_export_csv", "Zapisz CSV (standard Tekton)…")
                        .icon(Icon::Csv)
                        .hint("Zapisuje przepisany plik CSV w standardzie Tekton obok oryginału"),
                )
                .clicked()
                {
                    action = PairingModalAction::ExportProductionCsv;
                }

                if btn(
                    ui,
                    BtnSpec::new("dlg_pair_cancel", "Anuluj").min_width(84.0),
                )
                .clicked()
                {
                    action = PairingModalAction::Cancel;
                }
            });
        },
    );

    if let Some(ei) = switch_tab {
        state.switch_entry(ei);
    }

    if let Some(r_idx) = toggle_override_row {
        if let Some(row) = state.report.rows.get_mut(r_idx) {
            row.use_csv_edges_override = !row.use_csv_edges_override;
        }
    }

    if closed && matches!(action, PairingModalAction::None) {
        return PairingModalAction::Cancel;
    }
    if matches!(action, PairingModalAction::None) {
        if recompute_requested {
            return PairingModalAction::RecomputePairing;
        }
        if let Some(p_idx) = select_panel {
            return PairingModalAction::SelectPanel(p_idx);
        }
    }

    action
}
