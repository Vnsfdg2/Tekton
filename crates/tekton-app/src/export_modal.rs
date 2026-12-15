//! Wspólny moduł okna eksportu (`UnifiedExportModal`) dla Nestingu (DXF, raporty,
//! lista odznaczania, CSV, naklejki) oraz CIX (rozkrój Biesse).
//!
//! Korzysta z `tekton_core::export_paths::ProjectExportLayout` (Wariant A):
//! `<folder>\<PREFIX>\DXF\...`, `<folder>\<PREFIX>\CIX\...`,
//! `<folder>\<PREFIX>\<PREFIX>_nest_raport.html`, `<folder>\<PREFIX>\<PREFIX>_spis_formatek.html`,
//! `<folder>\<PREFIX>\Naklejki\...` + `<folder>\<PREFIX>\Wgraj_Naklejki.bat`.

use std::fs;
use std::path::PathBuf;

use egui::{Align2, Color32, FontId, Pos2, RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2};
use tekton_core::cix_writer::{CixExportOptions, CixMaterialPreset, render_sheet_cix};
use tekton_core::config::AppConfig;
use tekton_core::export_paths::{
    ExportCollisionReport, ProjectExportLayout, check_project_collisions, format_sheet_size_token,
};
use tekton_core::nesting::{NestInputPart, NestResult};
use tekton_core::sticker_labels::MAX_LABEL_FIELD_LEN;
use tekton_core::format_num;

use crate::cix_ui::CixCutState;
use crate::theme::*;
use crate::ui_kit::{self, BtnSpec, Icon, ToastKind, btn, show_modal_dlg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnifiedExportKind {
    NestingAll,
    Cix { single_sheet_idx: Option<usize> },
}

#[derive(Debug, Clone)]
pub struct UnifiedExportState {
    pub open: bool,
    pub kind: UnifiedExportKind,
}

impl Default for UnifiedExportState {
    fn default() -> Self {
        Self {
            open: false,
            kind: UnifiedExportKind::NestingAll,
        }
    }
}

pub fn existing_dir_opt(raw: &str) -> Option<PathBuf> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let p = PathBuf::from(t);
    if p.is_dir() { Some(p) } else { None }
}

/// Rysuje baner informujący o kolizji istniejących plików docelowych (bez możliwości nadpisania).
pub fn draw_collision_banner(
    ui: &mut egui::Ui,
    layout: &ProjectExportLayout,
    collision: &ExportCollisionReport,
) {
    if !collision.has_conflict() {
        return;
    }
    let warn_bg = Color32::from_rgba_unmultiplied(64, 34, 12, 220);
    let warn_stroke = Color32::from_rgb(235, 138, 36);
    egui::Frame::NONE
        .fill(warn_bg)
        .stroke(Stroke::new(1.0_f32, warn_stroke))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "UWAGA: Generowane pliki dla prefiksu \"{}\" już istnieją ({} kolizje/elementy).",
                    layout.prefix,
                    collision.existing_targets.len()
                ))
                .size(FS_SM)
                .color(WARN),
            );
            let preview_names: Vec<String> = collision
                .existing_targets
                .iter()
                .take(3)
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect();
            if !preview_names.is_empty() {
                let extra = collision.existing_targets.len().saturating_sub(preview_names.len());
                let suffix = if extra > 0 {
                    format!(" (+{extra} więcej)")
                } else {
                    String::new()
                };
                ui.label(
                    RichText::new(format!("Istniejące: {}{}", preview_names.join(", "), suffix))
                        .size(FS_SM)
                        .color(TX_2),
                );
            }
            ui.label(
                RichText::new(
                    "Nadpisywanie jest wyłączone. Zmień prefiks/sufiks powyżej lub wybierz inny folder, aby zapisać pod inną nazwą.",
                )
                .size(FS_SM)
                .color(TX_2),
            );
        });
    ui.add_space(4.0);
}

/// Wyświetla informację o aktywnym narzędziu rozkroju CIX (wiórowa / MDF).
fn draw_cix_tool_info_box(ui: &mut egui::Ui, opts: &CixExportOptions) {
    let active_tool = match opts.material_preset {
        CixMaterialPreset::Chipboard => &opts.chipboard_tool,
        CixMaterialPreset::Mdf => &opts.mdf_tool,
    };
    egui::Frame::NONE
        .fill(BG_0)
        .stroke(Stroke::new(1.0_f32, LINE_2))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "NARZĘDZIE ROZKROJU CIX · Preset: {} · Frez: {}",
                    opts.material_preset.label(),
                    active_tool.tnm
                ))
                .size(FS_SM)
                .color(ACC_2),
            );
            ui.label(
                RichText::new(format!(
                    "Parametry: DP={} mm · WSP={} · RSP={} · GIN/GOU={}/{}",
                    format_num(active_tool.dp),
                    format_num(active_tool.wsp),
                    format_num(active_tool.rsp),
                    format_num(active_tool.gin),
                    format_num(active_tool.gou),
                ))
                .size(FS_SM)
                .color(TX_2),
            );
        });
    ui.add_space(4.0);
}

fn cix_tool_name_for_sheet<'a>(opts: &'a CixExportOptions, _material_group: &str) -> &'a str {
    match opts.material_preset {
        CixMaterialPreset::Mdf => &opts.mdf_tool.tnm,
        CixMaterialPreset::Chipboard => &opts.chipboard_tool.tnm,
    }
}

/// Wspólne okno eksportu dla CIX (wszystkie płyty / aktywna płyta).
#[allow(clippy::too_many_arguments)]
pub fn draw_cix_unified_modal(
    ctx: &egui::Context,
    state: &mut UnifiedExportState,
    export_dir: &mut String,
    cfg: &mut AppConfig,
    cfg_changed: &mut bool,
    result: Option<&NestResult>,
    inputs: &[NestInputPart],
    cix: &mut CixCutState,
    single_sheet_idx: Option<usize>,
) -> Option<String> {
    let mut status_out: Option<String> = None;
    let mut pick_folder_clicked = false;
    let mut confirm_export = false;
    let mut cancel_export = false;

    let sheets_ref = result.map(|r| r.sheets.as_slice()).unwrap_or(&[]);
    let indices: Vec<usize> = match single_sheet_idx {
        Some(i) if i < sheets_ref.len() => vec![i],
        _ => (0..sheets_ref.len()).collect(),
    };
    let cix_opts = CixExportOptions::from_app_config(cfg);

    let base_dir = PathBuf::from(export_dir.trim());
    let layout = ProjectExportLayout::new(&base_dir, &cfg.nest_export_prefix);
    let planned_targets: Vec<PathBuf> = indices
        .iter()
        .map(|&idx| {
            let s = &sheets_ref[idx];
            layout.sheet_cix_path(idx, s.sheet_length, s.sheet_width, &s.material_group)
        })
        .collect();
    let collision = check_project_collisions(&layout, &planned_targets);
    let can_export = !indices.is_empty() && !collision.has_conflict();

    let title = if single_sheet_idx.is_some() {
        "Eksportuj aktywną płytę Biesse .CIX"
    } else {
        "Eksportuj wszystkie płyty Biesse .CIX"
    };

    let closed = show_modal_dlg(
        ctx,
        "dlg_cix_unified_export",
        title,
        660.0,
        |ui| {
            ui.label(RichText::new("KATALOG BAZOWY EKSPORTU").size(FS_SM).color(TX_3));
            ui.horizontal(|ui| {
                let avail_w = (ui.available_width() - 86.0).max(160.0);
                let (box_r, _) =
                    ui.allocate_exact_size(Vec2::new(avail_w, 26.0), Sense::hover());
                ui.painter().rect_filled(box_r, 0.0_f32, BG_0);
                ui.painter().rect_stroke(
                    box_r,
                    0.0_f32,
                    Stroke::new(1.0_f32, LINE_2),
                    StrokeKind::Inside,
                );
                let g = ui.painter().layout_no_wrap(
                    export_dir.clone(),
                    FontId::monospace(11.0),
                    TX,
                );
                ui.painter()
                    .with_clip_rect(box_r.shrink2(Vec2::new(6.0, 0.0)))
                    .galley(
                        Pos2::new(box_r.left() + 8.0, box_r.center().y - g.size().y * 0.5),
                        g,
                        TX,
                    );
                if btn(
                    ui,
                    BtnSpec::new("cix_dlg_pick_dir", "Zmień…")
                        .icon(Icon::Folder)
                        .height(26.0),
                )
                .clicked()
                {
                    pick_folder_clicked = true;
                }
            });

            ui.horizontal(|ui| {
                ui.label(RichText::new("Prefiks / Sufiks zadania:").size(FS_SM).color(TX_2));
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut cfg.nest_export_prefix)
                        .char_limit(MAX_LABEL_FIELD_LEN)
                        .desired_width(220.0)
                        .font(FontId::monospace(FS_MD))
                        .hint_text("np. KUCHNIA_18_A"),
                );
                if resp.changed() {
                    *cfg_changed = true;
                }
            });

            ui.label(
                RichText::new(format!(r"Folder docelowy: {}\CIX\", layout.project_dir.display()))
                    .size(FS_SM)
                    .color(TX_3),
            );
            ui.add_space(4.0);

            draw_cix_tool_info_box(ui, &cix_opts);
            draw_collision_banner(ui, &layout, &collision);

            let full_w = ui.available_width();
            let col_file_w = (full_w * 0.56).floor();
            let col_size_w = 110.0_f32;
            let (th_r, _) = ui.allocate_exact_size(Vec2::new(full_w, 24.0), Sense::hover());
            ui.painter().line_segment(
                [th_r.left_bottom(), th_r.right_bottom()],
                Stroke::new(1.0_f32, LINE_2),
            );
            ui.painter().text(
                Pos2::new(th_r.left() + 6.0, th_r.center().y),
                Align2::LEFT_CENTER,
                "Plik .CIX (z rozmiarem płyty)",
                FontId::monospace(11.0),
                TX_3,
            );
            ui.painter().text(
                Pos2::new(th_r.left() + col_file_w + 6.0, th_r.center().y),
                Align2::LEFT_CENTER,
                "Rozmiar",
                FontId::monospace(11.0),
                TX_3,
            );
            ui.painter().text(
                Pos2::new(th_r.left() + col_file_w + col_size_w + 6.0, th_r.center().y),
                Align2::LEFT_CENTER,
                "Narzędzie rozkroju",
                FontId::monospace(11.0),
                TX_3,
            );

            ScrollArea::vertical()
                .id_salt("dlg_cix_exp_scroll")
                .max_height(210.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for &idx in &indices {
                        let sheet = &sheets_ref[idx];
                        let rw = ui.available_width();
                        let (rr, _) =
                            ui.allocate_exact_size(Vec2::new(rw, 24.0), Sense::hover());
                        ui.painter().line_segment(
                            [rr.left_bottom(), rr.right_bottom()],
                            Stroke::new(1.0_f32, Color32::from_rgb(28, 28, 28)),
                        );
                        let fname = layout.sheet_cix_filename(
                            idx,
                            sheet.sheet_length,
                            sheet.sheet_width,
                            &sheet.material_group,
                        );
                        let size_s = format!(
                            "{} mm",
                            format_sheet_size_token(sheet.sheet_length, sheet.sheet_width)
                        );
                        let tool_s = cix_tool_name_for_sheet(&cix_opts, &sheet.material_group);
                        ui.painter().text(
                            Pos2::new(rr.left() + 6.0, rr.center().y),
                            Align2::LEFT_CENTER,
                            fname,
                            FontId::monospace(11.0),
                            TX_2,
                        );
                        ui.painter().text(
                            Pos2::new(rr.left() + col_file_w + 6.0, rr.center().y),
                            Align2::LEFT_CENTER,
                            size_s,
                            FontId::monospace(11.0),
                            TX_2,
                        );
                        ui.painter().text(
                            Pos2::new(rr.left() + col_file_w + col_size_w + 6.0, rr.center().y),
                            Align2::LEFT_CENTER,
                            tool_s,
                            FontId::monospace(11.0),
                            OK,
                        );
                    }
                });
        },
        |ui| {
            let cta = format!("Eksportuj {}× .CIX", indices.len());
            if btn(
                ui,
                BtnSpec::primary("dlg_cix_exp_ok", &cta)
                    .icon(Icon::Export)
                    .enabled(can_export),
            )
            .clicked()
            {
                confirm_export = true;
            }
            if btn(ui, BtnSpec::new("dlg_cix_exp_cancel", "Anuluj")).clicked() {
                cancel_export = true;
            }
        },
    );

    if pick_folder_clicked {
        let mut dlg =
            rfd::FileDialog::new().set_title("Wybierz bazowy folder eksportu dla plików Biesse .CIX");
        if let Some(dir) = existing_dir_opt(export_dir) {
            dlg = dlg.set_directory(dir);
        }
        if let Some(chosen) = dlg.pick_folder() {
            *export_dir = chosen.display().to_string();
            cfg.default_save_dir = export_dir.clone();
            *cfg_changed = true;
        }
        return None;
    }

    if confirm_export {
        state.open = false;
        if let Err(e) = fs::create_dir_all(&layout.cix_dir) {
            let err = format!("Nie można utworzyć folderu '{}': {e}", layout.cix_dir.display());
            ui_kit::push_toast(ctx, ToastKind::Error, err.clone());
            return Some(err);
        }

        let mut saved = 0usize;
        let mut total_drills = 0usize;
        let mut total_grooves = 0usize;
        let mut total_cutouts = 0usize;
        let mut total_warnings = 0usize;

        for idx in indices {
            let sheet = &sheets_ref[idx];
            cix.ensure_plan_for_sheet(idx, sheet, inputs, cfg);
            let Some(plan) = cix.plans.get(&idx) else {
                continue;
            };
            let (cix_text, summary) = render_sheet_cix(sheet, inputs, plan, &cix_opts);
            let path = layout.sheet_cix_path(
                idx,
                sheet.sheet_length,
                sheet.sheet_width,
                &sheet.material_group,
            );
            if let Err(e) = fs::write(&path, cix_text.as_bytes()) {
                let err = format!("Błąd zapisu '{}': {e}", path.display());
                ui_kit::push_toast(ctx, ToastKind::Error, err.clone());
                return Some(err);
            }
            saved += 1;
            total_drills += summary.drills.len();
            total_grooves += summary.grooves.len();
            total_cutouts += summary.cutouts.len();
            total_warnings += summary.warnings.len();
        }

        let msg = if total_warnings > 0 {
            format!(
                "CIX: zapisano {saved} plików (wiertła: {total_drills}, rowki: {total_grooves}, wycięcia: {total_cutouts}, ostrzeżenia: {total_warnings}) → {}",
                layout.cix_dir.display()
            )
        } else {
            format!(
                "CIX: zapisano {saved} plików (wiertła: {total_drills}, rowki: {total_grooves}, wycięcia: {total_cutouts}) → {}",
                layout.cix_dir.display()
            )
        };
        ui_kit::push_toast(ctx, ToastKind::Success, msg.clone());
        status_out = Some(msg);
    } else if closed || cancel_export {
        state.open = false;
    }

    status_out
}
