mod audio;
mod clipboard;
mod crypto;
mod discovery;
mod protocol;
mod session;
mod tokens;
mod video_d3d11;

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
fn get_session_state(mgr: State<'_, SessionManager>) -> SessionState {
    mgr.get_state()
}

#[tauri::command]
fn connect_dex(
    app: AppHandle,
    mgr: State<'_, SessionManager>,
    config: ConnectConfig,
) -> ConnectResult {
    mgr.connect(app, config)
}

#[tauri::command]
fn disconnect_dex(mgr: State<'_, SessionManager>) {
    mgr.disconnect();
}

#[tauri::command]
fn set_phone_screen_off(mgr: State<'_, SessionManager>, off: bool) {
    mgr.set_screen_off(off);
}

#[tauri::command]
fn set_audio_enabled(mgr: State<'_, SessionManager>, enabled: bool) {
    mgr.set_audio_enabled(enabled);
}

#[tauri::command]
fn request_keyframe(mgr: State<'_, SessionManager>) {
    mgr.request_keyframe();
}

#[tauri::command]
fn clear_saved_tokens(mgr: State<'_, SessionManager>) {
    mgr.clear_tokens();
}

#[tauri::command]
fn topbar_action(mgr: State<'_, SessionManager>, action: String) {
    mgr.topbar_action(&action);
}

#[tauri::command]
fn set_release_keybind(vk: u32, mods: u32) {
    video_d3d11::set_release_keybind(vk, mods);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let devices: DeviceMap = Arc::new(Mutex::new(HashMap::new()));
    let devices_setup = devices.clone();

    tauri::Builder::default()
        .manage(devices)
        .manage(SessionManager::new())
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
            topbar_action,
            set_release_keybind,
        ])
        .run(tauri::generate_context!())
        .expect("error while running DexForEvery1");
}
