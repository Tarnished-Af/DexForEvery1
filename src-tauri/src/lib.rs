mod audio;
mod clipboard;
mod crypto;
mod discovery;
mod protocol;
mod session;
mod tokens;
mod viewer;

use discovery::{list_active, start_discovery, DeviceMap, DiscoveredDevice};
use session::{ConnectConfig, ConnectResult, SessionManager, SessionState};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, State};

#[tauri::command]
fn list_devices(devices: State<'_, DeviceMap>) -> Vec<DiscoveredDevice> {
    list_active(&devices)
}

#[tauri::command]
fn get_session_state(mgr: State<'_, Arc<SessionManager>>) -> SessionState {
    mgr.get_state()
}

#[tauri::command]
async fn connect_dex(
    app: AppHandle,
    mgr: State<'_, Arc<SessionManager>>,
    config: ConnectConfig,
) -> Result<ConnectResult, String> {
    let mgr = Arc::clone(mgr.inner());
    match tauri::async_runtime::spawn_blocking(move || mgr.connect(app, config)).await {
        Ok(res) => Ok(res),
        Err(e) => Ok(ConnectResult {
            status: "error".into(),
            message: format!("Connection task failed: {e}"),
        }),
    }
}

#[tauri::command]
async fn disconnect_dex(mgr: State<'_, Arc<SessionManager>>) -> Result<(), String> {
    let mgr = Arc::clone(mgr.inner());
    let _ = tauri::async_runtime::spawn_blocking(move || mgr.disconnect()).await;
    Ok(())
}

#[tauri::command]
fn set_phone_screen_off(mgr: State<'_, Arc<SessionManager>>, off: bool) {
    mgr.set_screen_off(off);
}

#[tauri::command]
fn set_audio_enabled(mgr: State<'_, Arc<SessionManager>>, enabled: bool) {
    mgr.set_audio_enabled(enabled);
}

#[tauri::command]
fn request_keyframe(mgr: State<'_, Arc<SessionManager>>) {
    mgr.request_keyframe();
}

#[tauri::command]
fn clear_saved_tokens(mgr: State<'_, Arc<SessionManager>>) {
    mgr.clear_tokens();
}

#[tauri::command]
fn set_release_keybind(vk: u32, mods: u32) {
    viewer::set_release_keybind(vk, mods);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let devices: DeviceMap = Arc::new(Mutex::new(HashMap::new()));
    let devices_setup = devices.clone();
    let session_mgr = Arc::new(SessionManager::new());

    tauri::Builder::default()
        .manage(devices)
        .manage(session_mgr)
        .setup(move |app| {
            start_discovery(app.handle().clone(), devices_setup);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_devices,
            get_session_state,
            connect_dex,
            disconnect_dex,
            set_phone_screen_off,
            set_audio_enabled,
            request_keyframe,
            clear_saved_tokens,
            set_release_keybind,
        ])
        .run(tauri::generate_context!())
        .expect("error while running DexForEvery1");
}
