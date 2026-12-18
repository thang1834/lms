//! LMS Center Platform desktop shell (Tauri 2).
//!
//! Structural spike for issue #14/#15: the shell wraps the shared Vue
//! build from `apps/web` and talks to the same `/api/v1` backend through
//! `packages/api-client`; no business logic lives in this crate. Native
//! capabilities (notifications, QR camera, voice recording, OS keychain
//! token storage, signed auto-update) are intentionally not wired yet
//! and report as unavailable through `packages/shared` until each
//! plugin slice is verified on a real device.

use serde::Serialize;

/// Identity the shared UI can display and send for support diagnostics.
/// Contains no user or tenant data.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    shell: &'static str,
    operating_system: &'static str,
    version: &'static str,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        shell: "desktop",
        operating_system: std::env::consts::OS,
        version: env!("CARGO_PKG_VERSION"),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![app_info])
        .run(tauri::generate_context!())
        .expect("error while running the LMS desktop shell");
}
