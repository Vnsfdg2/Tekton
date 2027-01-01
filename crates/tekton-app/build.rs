use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ref_dir = manifest_dir.join("../../assets/icons");

    let icons = [
        (1u32, "tekton.ico"),
        (2u32, "tek.ico"),
        (3u32, "tek_part.ico"),
    ];

    let mut rc_content = String::new();
    for (id, file) in icons {
        let ico_path = ref_dir.join(file);
        println!("cargo:rerun-if-changed={}", ico_path.display());
        match fs::canonicalize(&ico_path) {
            Ok(ico_abs) => {
                let ico_clean = strip_verbatim_prefix(&ico_abs).replace('\\', "/");
                rc_content.push_str(&format!("{id} ICON \"{ico_clean}\"\r\n"));
            }
            Err(_) => {
                println!("cargo:warning=Nie znaleziono ikony {}", ico_path.display());
            }
        }
    }
    if rc_content.is_empty() {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("tekton_app_icon.rc");
    let res_path = out_dir.join("tekton_app_icon.res");

    fs::write(&rc_path, rc_content).expect("nie można zapisać pliku .rc");

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=Nie znaleziono rc.exe — pomijam osadzanie ikony Tekton.exe");
        return;
    };

    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status();

    match status {
        Ok(s) if s.success() && res_path.exists() => {
            println!("cargo:rustc-link-arg-bin=Tekton={}", res_path.display());
        }
        Ok(s) => println!("cargo:warning=rc.exe zakończył się kodem {s} dla Tekton.exe"),
        Err(e) => println!("cargo:warning=Błąd uruchamiania rc.exe: {e}"),
    }
}

fn strip_verbatim_prefix(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where").arg("rc.exe").output() {
        if output.status.success() {
            if let Some(first) = String::from_utf8_lossy(&output.stdout).lines().next() {
                let p = PathBuf::from(first.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if kits_bin.is_dir() {
        let mut versions: Vec<PathBuf> = fs::read_dir(kits_bin)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path().join("x64").join("rc.exe")))
            .filter(|p| p.exists())
            .collect();
        versions.sort();
        return versions.pop();
    }
    None
}
