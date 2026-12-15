//! Lekki, nieblokujący sprawdzacz i instalator aktualizacji z GitHub Releases (`releases/latest`).
//! Działa w wątku roboczym przez wbudowany w Windows `curl.exe` (flaga `CREATE_NO_WINDOW`),
//! dzięki czemu nie wymaga dodatkowych bibliotek TLS i automatycznie respektuje proxy systemu Windows.
//!
//! Samodzielna aktualizacja:
//! 1. Pobiera plik `.exe` (`tekton.exe`, fallback `nanxing-converter.exe`) obok bieżącego pliku jako `*.new`,
//! 2. Weryfikuje rozmiar (> 100 KB) i nagłówek Windows PE (`MZ`),
//! 3. Tworzy tymczasowy skrypt `tekton_update.cmd`, który czeka na zamknięcie bieżącego procesu,
//!    podmienia plik `.exe`, uruchamia nową wersję i usuwa sam siebie,
//! 4. Zwraca `UpdateStatus::ReadyToRestart`, na co GUI natychmiast zamyka okno aplikacji.

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

/// Repozytorium GitHub, z którego sprawdzamy najnowsze wydania (`owner/repo`).
pub const GITHUB_REPO: &str = "Vnsfdg2/Tekton";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub name: String,
    pub html_url: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate { latest_tag: String },
    Available(ReleaseInfo),
    Downloading { tag_name: String },
    ReadyToRestart,
    Error(String),
}

pub struct UpdateChecker {
    state: Arc<Mutex<UpdateStatus>>,
}

impl Default for UpdateChecker {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(UpdateStatus::Idle)),
        }
    }
}

impl UpdateChecker {
    pub fn status(&self) -> UpdateStatus {
        self.state
            .lock()
            .map(|s| s.clone())
            .unwrap_or(UpdateStatus::Idle)
    }

    /// Uruchamia sprawdzenie najnowszego release w tle. Jeśli sprawdzanie/pobieranie już trwa, nic nie robi.
    pub fn check_in_background(&self, current_version: &'static str, ctx: Option<egui::Context>) {
        if let Ok(mut guard) = self.state.lock() {
            if matches!(
                *guard,
                UpdateStatus::Checking
                    | UpdateStatus::Downloading { .. }
                    | UpdateStatus::ReadyToRestart
            ) {
                return;
            }
            *guard = UpdateStatus::Checking;
        }

        let state_arc = Arc::clone(&self.state);
        std::thread::spawn(move || {
            let next = match fetch_latest_release(GITHUB_REPO) {
                Ok(info) => {
                    if is_newer_version(&info.tag_name, current_version) {
                        UpdateStatus::Available(info)
                    } else {
                        UpdateStatus::UpToDate {
                            latest_tag: info.tag_name,
                        }
                    }
                }
                Err(err) => UpdateStatus::Error(err),
            };
            if let Ok(mut guard) = state_arc.lock() {
                *guard = next;
            }
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    /// Pobiera najnowsze `.exe` z release, przygotowuje podmianę pliku i sygnalizuje zamknięcie aplikacji (`ReadyToRestart`).
    pub fn download_and_apply_update(&self, info: ReleaseInfo, ctx: Option<egui::Context>) {
        let Some(download_url) = info.download_url.clone() else {
            if let Ok(mut guard) = self.state.lock() {
                *guard = UpdateStatus::Error(
                    "Brak pliku .exe w załącznikach tego wydania na GitHub".to_string(),
                );
            }
            return;
        };

        if let Ok(mut guard) = self.state.lock() {
            if matches!(
                *guard,
                UpdateStatus::Downloading { .. } | UpdateStatus::ReadyToRestart
            ) {
                return;
            }
            *guard = UpdateStatus::Downloading {
                tag_name: info.tag_name.clone(),
            };
        }

        let state_arc = Arc::clone(&self.state);
        std::thread::spawn(move || {
            let next = match perform_self_update(&download_url) {
                Ok(()) => UpdateStatus::ReadyToRestart,
                Err(err) => UpdateStatus::Error(err),
            };
            if let Ok(mut guard) = state_arc.lock() {
                *guard = next;
            }
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }
}

fn fetch_latest_release(repo: &str) -> Result<ReleaseInfo, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-sS",
        "-L",
        "--max-time",
        "6",
        "-H",
        "User-Agent: Tekton-UpdateCheck",
        "-H",
        "Accept: application/vnd.github+json",
        &url,
    ]);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd
        .output()
        .map_err(|e| format!("Nie udało się uruchomić curl.exe: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr.trim();
        return Err(if msg.is_empty() {
            "Brak połączenia z GitHub Releases".to_string()
        } else {
            format!("Błąd połączenia: {msg}")
        });
    }

    let body = String::from_utf8_lossy(&output.stdout);
    let tag_name = extract_json_string_field(&body, "tag_name")
        .ok_or_else(|| "Brak pola tag_name w odpowiedzi GitHub API".to_string())?;
    let html_url = extract_json_string_field(&body, "html_url")
        .unwrap_or_else(|| format!("https://github.com/{repo}/releases/latest"));
    let name = extract_json_string_field(&body, "name").unwrap_or_else(|| tag_name.clone());
    let (asset_name, download_url) = match find_exe_release_asset(&body) {
        Some((an, du)) => (Some(an), Some(du)),
        None => (None, None),
    };

    Ok(ReleaseInfo {
        tag_name,
        name,
        html_url,
        download_url,
        asset_name,
    })
}

fn perform_self_update(download_url: &str) -> Result<(), String> {
    let cur_exe = std::env::current_exe()
        .map_err(|e| format!("Nie można ustalić ścieżki bieżącego pliku .exe: {e}"))?;
    let exe_dir = cur_exe
        .parent()
        .ok_or_else(|| "Brak folderu nadrzędnego pliku .exe".to_string())?;

    let staged_exe: PathBuf = exe_dir.join("Tekton.exe.new");
    let _ = fs::remove_file(&staged_exe);

    let mut dl_cmd = Command::new("curl.exe");
    dl_cmd.args([
        "-fSL",
        "--max-time",
        "120",
        "-H",
        "User-Agent: Tekton-Updater",
        "-o",
        &staged_exe.to_string_lossy(),
        download_url,
    ]);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        dl_cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let dl_out = dl_cmd
        .output()
        .map_err(|e| format!("Nie udało się uruchomić curl.exe do pobrania: {e}"))?;
    if !dl_out.status.success() {
        let _ = fs::remove_file(&staged_exe);
        let stderr = String::from_utf8_lossy(&dl_out.stderr);
        return Err(format!("Błąd pobierania aktualizacji: {}", stderr.trim()));
    }

    // Weryfikacja pobranego pliku: rozmiar > 100 KB oraz nagłówek Windows PE ("MZ")
    let meta = fs::metadata(&staged_exe)
        .map_err(|e| format!("Nie można odczytać pobranego pliku: {e}"))?;
    if meta.len() < 100_000 {
        let _ = fs::remove_file(&staged_exe);
        return Err("Pobrany plik jest zbyt mały — przerwano aktualizację".to_string());
    }
    let mut magic = [0u8; 2];
    {
        let mut f = fs::File::open(&staged_exe)
            .map_err(|e| format!("Nie można otworzyć pobranego pliku: {e}"))?;
        f.read_exact(&mut magic)
            .map_err(|e| format!("Błąd odczytu nagłówka pobranego pliku: {e}"))?;
    }
    if &magic != b"MZ" {
        let _ = fs::remove_file(&staged_exe);
        return Err("Pobrany plik nie jest prawidłowym programem Windows (.exe)".to_string());
    }

    // Skrypt .cmd: czeka na zwolnienie blokady pliku przez zamykany proces, podmienia .exe, uruchamia ponownie i usuwa sam siebie
    let script_path = exe_dir.join("tekton_update.cmd");
    let cur_str = cur_exe.to_string_lossy().replace('%', "%%");
    let new_str = staged_exe.to_string_lossy().replace('%', "%%");
    let script = format!(
        "@echo off\r\n\
         setlocal\r\n\
         set \"TARGET={cur_str}\"\r\n\
         set \"STAGED={new_str}\"\r\n\
         for /L %%i in (1,1,20) do (\r\n\
           move /Y \"%STAGED%\" \"%TARGET%\" >nul 2>&1\r\n\
           if not errorlevel 1 goto :launch\r\n\
           ping -n 2 127.0.0.1 >nul\r\n\
         )\r\n\
         :launch\r\n\
         start \"\" \"%TARGET%\"\r\n\
         del /F /Q \"%~f0\" >nul 2>&1\r\n"
    );
    fs::write(&script_path, script.as_bytes())
        .map_err(|e| format!("Nie można zapisać skryptu aktualizacji: {e}"))?;

    let mut run_cmd = Command::new("cmd.exe");
    run_cmd.args(["/C", &script_path.to_string_lossy()]);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        run_cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }

    run_cmd
        .spawn()
        .map_err(|e| format!("Nie udało się uruchomić instalatora aktualizacji: {e}"))?;

    Ok(())
}

/// Wyszukuje w JSON z GitHub Releases najlepszy plik `.exe` do pobrania:
/// preferuje `tekton.exe`, w przeciwnym razie `nanxing-converter.exe` (kompatybilność wsteczna).
pub fn find_exe_release_asset(json: &str) -> Option<(String, String)> {
    let urls = extract_all_json_string_fields(json, "browser_download_url");
    let mut fallback: Option<(String, String)> = None;
    for url in urls {
        let fname = url.rsplit('/').next().unwrap_or("").to_string();
        let low = fname.to_ascii_lowercase();
        if !low.ends_with(".exe") {
            continue;
        }
        if low == "tekton.exe" {
            return Some((fname, url));
        }
        if low == "nanxing-converter.exe" {
            fallback = Some((fname, url));
        } else if fallback.is_none() && !low.contains("cli") {
            fallback = Some((fname, url));
        }
    }
    fallback
}

/// Wyciąga wszystkie wystąpienia prostego pola tekstowego JSON `"key": "value"`.
pub fn extract_all_json_string_fields(json: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let mut out_all = Vec::new();
    let mut search_from = 0usize;
    while let Some(rel) = json[search_from..].find(&needle) {
        let after_key = search_from + rel + needle.len();
        let rest = json[after_key..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let after_ws = after_colon.trim_start();
            if let Some(quoted) = after_ws.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = quoted.chars();
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => {
                            out_all.push(out);
                            break;
                        }
                        '\\' => {
                            if let Some(esc) = chars.next() {
                                match esc {
                                    '"' => out.push('"'),
                                    '\\' => out.push('\\'),
                                    '/' => out.push('/'),
                                    'n' => out.push('\n'),
                                    'r' => out.push('\r'),
                                    't' => out.push('\t'),
                                    other => out.push(other),
                                }
                            }
                        }
                        other => out.push(other),
                    }
                }
            }
        }
        search_from = after_key;
    }
    out_all
}

/// Wyciąga pierwszą wartość tekstową prostego pola JSON `"key": "value"`.
pub fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    extract_all_json_string_fields(json, key).into_iter().next()
}

/// Parsuje wersję w formacie `v0.9.2` / `0.9.2` / `1.0.0-beta` na `(major, minor, patch)`.
pub fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let clean = s.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

/// Zwraca `true`, jeśli `latest` jest nowsze niż `current`.
pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("v0.9.3", "0.9.2"));
        assert!(is_newer_version("v1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.9.2", "0.9.2"));
        assert!(!is_newer_version("v0.9.1", "0.9.2"));
    }

    #[test]
    fn extracts_github_release_json_fields_and_prefers_tekton_exe() {
        let sample = r#"{
            "url": "https://api.github.com/repos/Vnsfdg2/Tekton/releases/1",
            "html_url": "https://github.com/Vnsfdg2/Tekton/releases/tag/v1.0.0",
            "tag_name": "v1.0.0",
            "name": "Tekton v1.0.0",
            "assets": [
                { "name": "tekton_cli.exe", "browser_download_url": "https://github.com/Vnsfdg2/Tekton/releases/download/v1.0.0/tekton_cli.exe" },
                { "name": "tekton.exe", "browser_download_url": "https://github.com/Vnsfdg2/Tekton/releases/download/v1.0.0/tekton.exe" }
            ]
        }"#;
        assert_eq!(
            extract_json_string_field(sample, "tag_name").as_deref(),
            Some("v1.0.0")
        );
        let (an, du) = find_exe_release_asset(sample).unwrap();
        assert_eq!(an, "tekton.exe");
        assert!(du.ends_with("/tekton.exe"));
    }
}
