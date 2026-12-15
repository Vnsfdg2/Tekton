//! Wspólny moduł układu folderów eksportu (Wariant A) i wykrywania kolizji prefiksów.
//!
//! Dla zadań nestingu / rozkroju / raportów / naklejek tworzy katalog projektu `<baza>\<PREFIX>\`:
//! - `DXF\<PREFIX>_01.dxf` …
//! - `CIX\<PREFIX>_01_<LxW>_<mat>.cix` …
//! - `<PREFIX>_nest_raport.html`
//! - `<PREFIX>_spis_formatek.html`
//! - `<PREFIX>_01.csv` … (opcjonalnie podzielone CSV)
//! - `Naklejki\` (`<PREFIX>_lbl.xml`, `<PREFIX>.xml`, `<PREFIX>.mno`, `DrwP*.jpg`)
//! - `Wgraj_Naklejki.bat`

use std::path::{Path, PathBuf};

/// Czyści prefiks/nazwę projektu do bezpiecznej nazwy folderu i plików.
pub fn sanitize_export_prefix(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "ARKUSZ".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Czyści token do nazwy pliku CIX (wyłącznie ASCII alfanumeryczne, `_` i `-`).
pub fn sanitize_cix_ascii_token(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in raw.chars() {
        let mapped = match ch {
            'ą' | 'Ą' => 'A',
            'ć' | 'Ć' => 'C',
            'ę' | 'Ę' => 'E',
            'ł' | 'Ł' => 'L',
            'ń' | 'Ń' => 'N',
            'ó' | 'Ó' => 'O',
            'ś' | 'Ś' => 'S',
            'ź' | 'Ź' | 'ż' | 'Ż' => 'Z',
            c if c.is_ascii_alphanumeric() || c == '-' => c,
            _ => '_',
        };
        if mapped == '_' {
            if !prev_us && !out.is_empty() {
                out.push('_');
                prev_us = true;
            }
        } else {
            out.push(mapped);
            prev_us = false;
        }
    }
    out.trim_matches('_').to_string()
}

/// Formatuje rozmiar płyty do nazwy pliku (np. `2800x2070`).
pub fn format_sheet_size_token(length: f64, width: f64) -> String {
    let l = length.round().max(0.0) as u64;
    let w = width.round().max(0.0) as u64;
    format!("{l}x{w}")
}

/// Kompletny układ ścieżek eksportu w Wariancie A dla `<base_dir>\<prefix>\`.
#[derive(Debug, Clone)]
pub struct ProjectExportLayout {
    pub prefix: String,
    pub cix_prefix: String,
    pub base_dir: PathBuf,
    pub project_dir: PathBuf,
    pub dxf_dir: PathBuf,
    pub cix_dir: PathBuf,
    pub labels_dir: PathBuf,
    pub nest_report_path: PathBuf,
    pub parts_list_path: PathBuf,
}

impl ProjectExportLayout {
    pub fn new(base_dir: &Path, raw_prefix: &str) -> Self {
        let prefix = sanitize_export_prefix(raw_prefix);
        let cix_prefix = {
            let p = sanitize_cix_ascii_token(&prefix);
            if p.is_empty() {
                "ARKUSZ".to_string()
            } else {
                p
            }
        };
        let project_dir = base_dir.join(&prefix);
        let dxf_dir = project_dir.join("DXF");
        let cix_dir = project_dir.join("CIX");
        let labels_dir = project_dir.join("Naklejki");
        let nest_report_path = project_dir.join(format!("{prefix}_nest_raport.html"));
        let parts_list_path = project_dir.join(format!("{prefix}_spis_formatek.html"));

        Self {
            prefix,
            cix_prefix,
            base_dir: base_dir.to_path_buf(),
            project_dir,
            dxf_dir,
            cix_dir,
            labels_dir,
            nest_report_path,
            parts_list_path,
        }
    }

    pub fn sheet_dxf_filename(&self, sheet_idx: usize) -> String {
        format!("{}_{:02}.dxf", self.prefix, sheet_idx + 1)
    }

    pub fn sheet_dxf_path(&self, sheet_idx: usize) -> PathBuf {
        self.dxf_dir.join(self.sheet_dxf_filename(sheet_idx))
    }

    pub fn sheet_csv_filename(&self, sheet_idx: usize) -> String {
        format!("{}_{:02}.csv", self.prefix, sheet_idx + 1)
    }

    pub fn sheet_csv_path(&self, sheet_idx: usize) -> PathBuf {
        self.project_dir.join(self.sheet_csv_filename(sheet_idx))
    }

    /// Nazwa pliku CIX z rozmiarem płyty: `<PREFIX>_01_<LxW>_<mat>.cix` (lub `<PREFIX>_01_<LxW>.cix`).
    pub fn sheet_cix_filename(
        &self,
        sheet_idx: usize,
        sheet_length: f64,
        sheet_width: f64,
        material_group: &str,
    ) -> String {
        let size_tok = format_sheet_size_token(sheet_length, sheet_width);
        let mat_clean = sanitize_cix_ascii_token(material_group);
        if mat_clean.is_empty() {
            format!("{}_{:02}_{size_tok}.cix", self.cix_prefix, sheet_idx + 1)
        } else {
            format!(
                "{}_{:02}_{size_tok}_{mat_clean}.cix",
                self.cix_prefix,
                sheet_idx + 1
            )
        }
    }

    pub fn sheet_cix_path(
        &self,
        sheet_idx: usize,
        sheet_length: f64,
        sheet_width: f64,
        material_group: &str,
    ) -> PathBuf {
        self.cix_dir.join(self.sheet_cix_filename(
            sheet_idx,
            sheet_length,
            sheet_width,
            material_group,
        ))
    }
}

/// Informacja o kolizji istniejącego prefiksu/plików w folderze docelowym.
#[derive(Debug, Clone, Default)]
pub struct ExportCollisionReport {
    /// Czy sam folder `<baza>\<PREFIX>` już istnieje na dysku.
    pub project_dir_exists: bool,
    /// Konkretne pliki lub podfoldery z docelowej paczki, które już istnieją.
    pub existing_targets: Vec<PathBuf>,
}

impl ExportCollisionReport {
    /// Konflikt występuje tylko wtedy, gdy co najmniej jeden z generowanych plików/elementów już istnieje.
    /// Samo istnienie folderu projektu `<baza>\<PREFIX>` (np. z wcześniejszego eksportu DXF przed CIX) nie jest kolizją.
    pub fn has_conflict(&self) -> bool {
        !self.existing_targets.is_empty()
    }
}

/// Sprawdza, czy wskazany prefiks/sufiks lub konkretne pliki docelowe już istnieją w `layout.base_dir`.
pub fn check_project_collisions(
    layout: &ProjectExportLayout,
    planned_targets: &[PathBuf],
) -> ExportCollisionReport {
    let project_dir_exists = layout.project_dir.exists();
    let existing_targets = planned_targets
        .iter()
        .filter(|p| p.exists())
        .cloned()
        .collect();
    ExportCollisionReport {
        project_dir_exists,
        existing_targets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn builds_variant_a_layout_and_cix_size_filename() {
        let base = Path::new(r"D:\Eksport");
        let layout = ProjectExportLayout::new(base, "KUCHNIA 18_A");
        assert_eq!(layout.prefix, "KUCHNIA_18_A");
        assert_eq!(layout.project_dir, base.join("KUCHNIA_18_A"));
        assert_eq!(layout.dxf_dir, base.join("KUCHNIA_18_A").join("DXF"));
        assert_eq!(layout.cix_dir, base.join("KUCHNIA_18_A").join("CIX"));
        assert_eq!(
            layout.labels_dir,
            base.join("KUCHNIA_18_A").join("Naklejki")
        );
        assert_eq!(
            layout.nest_report_path,
            base.join("KUCHNIA_18_A")
                .join("KUCHNIA_18_A_nest_raport.html")
        );
        assert_eq!(
            layout.parts_list_path,
            base.join("KUCHNIA_18_A")
                .join("KUCHNIA_18_A_spis_formatek.html")
        );
        assert_eq!(
            layout.sheet_cix_filename(0, 2800.0, 2070.0, "BIAŁA 18"),
            "KUCHNIA_18_A_01_2800x2070_BIALA_18.cix"
        );
    }

    #[test]
    fn detects_existing_prefix_and_targets() {
        let tmp = std::env::temp_dir().join("tekton_export_paths_test");
        let _ = fs::remove_dir_all(&tmp);
        let layout = ProjectExportLayout::new(&tmp, "ZLECENIE_1");
        assert!(!check_project_collisions(&layout, &[layout.nest_report_path.clone()]).has_conflict());

        fs::create_dir_all(&layout.dxf_dir).unwrap();
        let dxf0 = layout.sheet_dxf_path(0);
        fs::write(&dxf0, b"test").unwrap();

        let report = check_project_collisions(&layout, &[dxf0.clone(), layout.nest_report_path.clone()]);
        assert!(report.has_conflict());
        assert!(report.project_dir_exists);
        assert_eq!(report.existing_targets, vec![dxf0]);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn existing_project_dir_without_target_files_has_no_conflict() {
        let tmp = std::env::temp_dir().join("tekton_export_paths_cix_test");
        let _ = fs::remove_dir_all(&tmp);
        let layout = ProjectExportLayout::new(&tmp, "ZLECENIE_2");

        // Folder projektu z eksportu nestingu (DXF) już istnieje, ale folder CIX jeszcze nie.
        fs::create_dir_all(&layout.dxf_dir).unwrap();
        fs::write(layout.sheet_dxf_path(0), b"dxf").unwrap();

        let cix0 = layout.sheet_cix_path(0, 2800.0, 2070.0, "BIALA_18");
        let report_before = check_project_collisions(&layout, &[cix0.clone()]);
        assert!(report_before.project_dir_exists);
        assert!(report_before.existing_targets.is_empty());
        assert!(!report_before.has_conflict());

        // Dopiero gdy generowany plik .cix faktycznie istnieje na dysku, zgłaszany jest konflikt.
        fs::create_dir_all(&layout.cix_dir).unwrap();
        fs::write(&cix0, b"cix").unwrap();
        let report_after = check_project_collisions(&layout, &[cix0.clone()]);
        assert!(report_after.has_conflict());
        assert_eq!(report_after.existing_targets, vec![cix0]);

        let _ = fs::remove_dir_all(&tmp);
    }
}
