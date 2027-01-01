#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cix_ui;
mod order_viewer;
mod export_modal;
mod layers;
mod mill_dialog;
mod mode_switcher;
mod nesting_ui;
mod pairing_modal;
mod rect_table_dialog;
mod settings;
mod slide_drawer;
mod theme;
mod ui_kit;
mod updater;
mod viewport;

use app::NanxingStudioApp;

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    register_windows_file_associations();

    let title = format!("Tekton v{}", env!("CARGO_PKG_VERSION"));
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(&title)
        .with_inner_size([1440.0, 860.0])
        .with_min_inner_size([1180.0, 640.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../assets/icons/tekton_256.png"
    )) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        &title,
        native_options,
        Box::new(|cc| Ok(Box::new(NanxingStudioApp::new(cc)))),
    )
}

/// Rejestruje ikony i skojarzenia plików `.tek` (resource ID 2) oraz `.tek-part` (resource ID 3)
/// wyłącznie dla bieżącego użytkownika (`HKCU\Software\Classes`) — **bez uprawnień administratora**.
#[cfg(windows)]
fn register_windows_file_associations() {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0x0000;

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(
            w_event_id: i32,
            u_flags: u32,
            dw_item1: *const std::ffi::c_void,
            dw_item2: *const std::ffi::c_void,
        );
    }

    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe_path.to_string_lossy();
    let tek_icon = format!("\"{exe_str}\",-2");
    let tek_part_icon = format!("\"{exe_str}\",-3");
    let open_cmd = format!("\"{exe_str}\" \"%1\"");

    let query_matches = |key: &str, expected: &str| -> bool {
        Command::new("reg")
            .args(["query", key, "/ve"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .is_some_and(|o| {
                o.status.success() && String::from_utf8_lossy(&o.stdout).contains(expected)
            })
    };

    // Jeśli bieżąca lokalizacja .exe jest już zarejestrowana, nie dotykamy rejestru ani Explorera.
    if query_matches(r"HKCU\Software\Classes\Tekton.Project\DefaultIcon", &tek_icon)
        && query_matches(
            r"HKCU\Software\Classes\Tekton.PartState\DefaultIcon",
            &tek_part_icon,
        )
    {
        return;
    }

    let reg_set = |key: &str, val: &str| {
        let _ = Command::new("reg")
            .args(["add", key, "/ve", "/d", val, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    };

    reg_set(r"HKCU\Software\Classes\.tek", "Tekton.Project");
    reg_set(r"HKCU\Software\Classes\Tekton.Project", "Projekt Tekton");
    reg_set(r"HKCU\Software\Classes\Tekton.Project\DefaultIcon", &tek_icon);
    reg_set(
        r"HKCU\Software\Classes\Tekton.Project\shell\open\command",
        &open_cmd,
    );

    reg_set(r"HKCU\Software\Classes\.tek-part", "Tekton.PartState");
    reg_set(
        r"HKCU\Software\Classes\Tekton.PartState",
        "Stan formatek Tekton",
    );
    reg_set(
        r"HKCU\Software\Classes\Tekton.PartState\DefaultIcon",
        &tek_part_icon,
    );

    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}
