use crate::crypto::{StreamCipher, NONCE_VID0};
use crate::protocol::{
    encode_key_event, encode_mouse_button, encode_mouse_move, encode_mouse_scroll, MSG_BYE,
    MSG_FILE_BEGIN, MSG_FILE_CHUNK, MSG_FILE_END, MSG_KEY_EVENT, MSG_MOUSE_BUTTON, MSG_MOUSE_MOVE,
    MSG_MOUSE_SCROLL,
};
use crate::session::CtrlWriter;
use serde::Serialize;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Serialize)]
pub struct TopBarPayload {
    pub visible: bool,
    pub pinned: bool,
    pub keys_captured: bool,
    pub audio_active: bool,
    pub screen_off: bool,
    pub fullscreen: bool,
    pub rtt_ms: f32,
    pub decoded_fps: f32,
}

pub struct TopBarControls {
    pub pinned: AtomicBool,
    pub keys_captured: AtomicBool,
    pub screenshot_req: AtomicBool,
    pub minimize_req: AtomicBool,
    pub fullscreen_toggle_req: AtomicBool,
    pub focus_main_req: AtomicBool,
    pub fullscreen_now: AtomicBool,
}

impl TopBarControls {
    pub fn new(initial_fullscreen: bool) -> Self {
        Self {
            pinned: AtomicBool::new(false),
            keys_captured: AtomicBool::new(false),
            screenshot_req: AtomicBool::new(false),
            minimize_req: AtomicBool::new(false),
            fullscreen_toggle_req: AtomicBool::new(false),
            focus_main_req: AtomicBool::new(false),
            fullscreen_now: AtomicBool::new(initial_fullscreen),
        }
    }
}

pub struct VideoSessionParams {
    pub app: AppHandle,
    pub width: u32,
    pub height: u32,
    pub codec: String,
    pub fullscreen: bool,
    pub media_key: [u8; 32],
    pub ctrl_writer: Arc<Mutex<CtrlWriter>>,
    pub stop: Arc<AtomicBool>,
    pub decoded_fps_x10: Arc<AtomicU32>,
    pub rtt_x10: Arc<AtomicU32>,
    pub audio_enabled: Arc<AtomicBool>,
    pub screen_off: Arc<AtomicBool>,
    pub topbar: Arc<TopBarControls>,
}

/// Spawns the native D3D11VA video decoder + Win32/D3D11 display & Fluent Pill topbar driver.
pub fn spawn_video_session(
    vid_stream: TcpStream,
    params: VideoSessionParams,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        #[cfg(windows)]
        {
            win_impl::run_video_window(vid_stream, params);
        }
        #[cfg(not(windows))]
        {
            let mut stream = vid_stream;
            let mut cipher = StreamCipher::new(&params.media_key, NONCE_VID0);
            while !params.stop.load(Ordering::Relaxed) {
                if cipher.read_encrypted(&mut stream).is_err() {
                    break;
                }
            }
            let _ = (
                &encode_key_event,
                &encode_mouse_button,
                &encode_mouse_move,
                &encode_mouse_scroll,
            );
            let _ = (
                MSG_BYE,
                MSG_FILE_BEGIN,
                MSG_FILE_CHUNK,
                MSG_FILE_END,
                MSG_KEY_EVENT,
                MSG_MOUSE_BUTTON,
                MSG_MOUSE_MOVE,
                MSG_MOUSE_SCROLL,
            );
            let _ = (&params.app, &params.rtt_x10, &params.topbar);
        }
    })
}

pub fn set_hook_capture(enabled: bool) {
    #[cfg(windows)]
    win_impl::set_hook_capture(enabled);
    #[cfg(not(windows))]
    let _ = enabled;
}

pub fn set_release_keybind(vk: u32, mods: u32) {
    #[cfg(windows)]
    win_impl::set_release_keybind(vk, mods);
    #[cfg(not(windows))]
    let _ = (vk, mods);
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::fs::{self, File};
    use std::io::{BufWriter, Read};
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use tauri::{PhysicalPosition, Position};
    use windows::core::{w, Interface};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_SCALING_STRETCH,
        DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    };
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{
        AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, ClipCursor, CreateWindowExW, DefWindowProcW, DestroyWindow,
        DispatchMessageW, GetClientRect, GetCursorPos, GetForegroundWindow, GetMessageW,
        GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, LoadCursorW,
        PeekMessageW, PostThreadMessageW, RegisterClassW, SetCursor, SetCursorPos,
        SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowsHookExW, ShowWindow,
        TranslateMessage, UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWL_EXSTYLE, GWL_STYLE,
        GWLP_USERDATA, HHOOK, HTCLIENT, HWND_TOP, IDC_ARROW, KBDLLHOOKSTRUCT, MSG, PM_REMOVE,
        SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_SHOWWINDOW, SW_MINIMIZE, SW_SHOW,
        WH_KEYBOARD_LL, WM_CLOSE, WM_DESTROY, WM_DROPFILES, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
        WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW,
        WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
    };

    const BAR_W: i32 = 700;

    #[repr(C)]
    struct DexDecoder {
        _priv: [u8; 0],
    }

    extern "C" {
        fn dex_dec_create(is_h264: i32, dst_w: i32, dst_h: i32) -> *mut DexDecoder;
        fn dex_dec_decode(
            d: *mut DexDecoder,
            nal: *const u8,
            nal_len: i32,
            out_bgra: *mut u8,
        ) -> i32;
        fn dex_dec_free(d: *mut DexDecoder);
    }

    struct BgraFrame {
        width: u32,
        height: u32,
        data: Vec<u8>,
    }

    struct WindowState {
        width: u32,
        height: u32,
        buttons: u32,
        virt_x: i32,
        virt_y: i32,
        fullscreen: bool,
        last_mouse_send: Instant,
        topbar: Arc<TopBarControls>,
        ctrl: Arc<Mutex<CtrlWriter>>,
        stop: Arc<AtomicBool>,
    }

    static HOOK_MAIN_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    static HOOK_TOPBAR_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    static HOOK_PID: AtomicU32 = AtomicU32::new(0);
    static HOOK_CAPTURE: AtomicBool = AtomicBool::new(false);
    static HOOK_MOD_BITS: AtomicU32 = AtomicU32::new(0);
    // Configurable Input Lock release keybind: default ScrollLock (0x91), mods bitmask: 1=Ctrl, 2=Alt, 4=Shift.
    static HOOK_RELEASE_VK: AtomicU32 = AtomicU32::new(0x91);
    static HOOK_RELEASE_MODS: AtomicU32 = AtomicU32::new(0);
    static HOOK_KEY_TX: Mutex<Option<mpsc::SyncSender<[u8; 10]>>> = Mutex::new(None);

    unsafe fn force_focus(hwnd: HWND) {
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return;
        }
        let fg_tid = GetWindowThreadProcessId(fg, None);
        let cur_tid = GetCurrentThreadId();
        if fg_tid != 0 && fg_tid != cur_tid {
            let _ = AttachThreadInput(fg_tid, cur_tid, true);
            let _ = SetForegroundWindow(hwnd);
            let _ = AttachThreadInput(fg_tid, cur_tid, false);
        } else {
            let _ = SetForegroundWindow(hwnd);
        }
    }

    unsafe fn recenter_cursor(hwnd: HWND) -> (i32, i32) {
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_ok() {
            let cx = (rc.right - rc.left) / 2;
            let cy = (rc.bottom - rc.top) / 2;
            let mut pt = POINT { x: cx, y: cy };
            let _ = ClientToScreen(hwnd, &mut pt);
            let _ = SetCursorPos(pt.x, pt.y);
            (cx, cy)
        } else {
            (0, 0)
        }
    }

    pub fn set_hook_capture(enabled: bool) {
        HOOK_CAPTURE.store(enabled, Ordering::Relaxed);
        if !enabled {
            release_held_hook_modifiers();
        }
    }

    pub fn set_release_keybind(vk: u32, mods: u32) {
        if vk != 0 {
            HOOK_RELEASE_VK.store(vk, Ordering::Relaxed);
            HOOK_RELEASE_MODS.store(mods & 0x7, Ordering::Relaxed);
        }
    }

    fn vk_mod_bit(vk: u32) -> u32 {
        match vk {
            0x11 | 0xA2 => 0x01,
            0xA3 => 0x02,
            0x10 | 0xA0 => 0x04,
            0xA1 => 0x08,
            0x12 | 0xA4 => 0x10,
            0xA5 => 0x20,
            0x5B => 0x40,
            0x5C => 0x80,
            _ => 0,
        }
    }

    fn hook_mods_to_metastate(bits: u32) -> u32 {
        let mut meta = 0u32;
        if (bits & 0x03) != 0 {
            meta |= 4096 | 8192;
        }
        if (bits & 0x0C) != 0 {
            meta |= 1 | 64;
        }
        if (bits & 0x30) != 0 {
            meta |= 2 | 16;
        }
        if (bits & 0xC0) != 0 {
            meta |= 65536 | 131072;
        }
        meta
    }

    fn release_held_hook_modifiers() {
        let bits = HOOK_MOD_BITS.swap(0, Ordering::Relaxed);
        if bits == 0 {
            return;
        }
        const MOD_KEYS: [(u32, u32); 8] = [
            (0x01, 113),
            (0x02, 114),
            (0x04, 59),
            (0x08, 60),
            (0x10, 57),
            (0x20, 58),
            (0x40, 117),
            (0x80, 118),
        ];
        if let Ok(guard) = HOOK_KEY_TX.try_lock() {
            if let Some(ref tx) = *guard {
                for &(bit, kc) in &MOD_KEYS {
                    if (bits & bit) != 0 {
                        let _ = tx.try_send(encode_key_event(0, kc, 0, 0));
                    }
                }
            }
        }
    }

    pub fn run_video_window(mut vid_stream: TcpStream, params: VideoSessionParams) {
        let (tx, rx) = mpsc::sync_channel::<BgraFrame>(2);
        let stop_dec = params.stop.clone();
        let codec_name = params.codec.clone();
        let target_w = params.width;
        let target_h = params.height;
        let media_key = params.media_key;
        let fps_counter = params.decoded_fps_x10.clone();

        let dec_thread = std::thread::spawn(move || unsafe {
            let is_h264 = if codec_name.eq_ignore_ascii_case("h264") { 1 } else { 0 };
            let dec = dex_dec_create(is_h264, target_w as i32, target_h as i32);
            if dec.is_null() {
                stop_dec.store(true, Ordering::Relaxed);
                return;
            }

            let mut cipher = StreamCipher::new(&media_key, NONCE_VID0);
            let mut frames_in_window = 0u32;
            let mut fps_start = Instant::now();

            while !stop_dec.load(Ordering::Relaxed) {
                let plain = match cipher.read_encrypted(&mut vid_stream) {
                    Ok(p) => p,
                    Err(_) => break,
                };
                if plain.len() < 13 {
                    continue;
                }
                let nal_len = u32::from_be_bytes([plain[9], plain[10], plain[11], plain[12]]) as usize;
                if nal_len == 0 || plain.len() < 13 + nal_len {
                    continue;
                }
                let nal = &plain[13..13 + nal_len];
                let mut bgra = vec![0u8; (target_w * target_h * 4) as usize];
                let res = dex_dec_decode(dec, nal.as_ptr(), nal_len as i32, bgra.as_mut_ptr());
                if res > 0 {
                    let _ = tx.try_send(BgraFrame {
                        width: target_w,
                        height: target_h,
                        data: bgra,
                    });
                    frames_in_window += 1;
                    let elapsed = fps_start.elapsed().as_secs_f32();
                    if elapsed >= 1.0 {
                        let fps_x10 = ((frames_in_window as f32 / elapsed) * 10.0) as u32;
                        fps_counter.store(fps_x10, Ordering::Relaxed);
                        frames_in_window = 0;
                        fps_start = Instant::now();
                    }
                }
            }

            dex_dec_free(dec);
            stop_dec.store(true, Ordering::Relaxed);
        });

        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("DexForEvery1Window");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);
            let (style, wx, wy, ww, wh) = if params.fullscreen {
                (WS_POPUP | WS_VISIBLE, 0, 0, screen_w, screen_h)
            } else {
                (WS_OVERLAPPEDWINDOW | WS_VISIBLE, CW_USEDEFAULT, CW_USEDEFAULT, 1280, 720)
            };

            let hwnd = match CreateWindowExW(
                Default::default(),
                class_name,
                w!("DexForEvery1 — Samsung DeX"),
                style,
                wx,
                wy,
                ww,
                wh,
                None,
                None,
                hinst,
                None,
            ) {
                Ok(h) => h,
                Err(_) => {
                    params.stop.store(true, Ordering::Relaxed);
                    let _ = dec_thread.join();
                    return;
                }
            };

            DragAcceptFiles(hwnd, true);

            let state = Box::new(WindowState {
                width: params.width,
                height: params.height,
                buttons: 0,
                virt_x: (params.width / 2) as i32,
                virt_y: (params.height / 2) as i32,
                fullscreen: params.fullscreen,
                last_mouse_send: Instant::now() - Duration::from_millis(20),
                topbar: params.topbar.clone(),
                ctrl: params.ctrl_writer.clone(),
                stop: params.stop.clone(),
            });
            let state_ptr = Box::into_raw(state);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            let _ = ShowWindow(hwnd, SW_SHOW);

            // Position & show the transparent Fluent Pill Tauri overlay centered at the top.
            // Mark it WS_EX_NOACTIVATE so showing/clicking the pill does not steal focus from DeX.
            HOOK_TOPBAR_HWND.store(0, Ordering::Relaxed);
            if let Some(bar_win) = params.app.get_webview_window("topbar") {
                if let Ok(bh) = bar_win.hwnd() {
                    let raw = bh.0 as isize;
                    HOOK_TOPBAR_HWND.store(raw, Ordering::Relaxed);
                    let bar_hwnd = HWND(raw as *mut c_void);
                    let ex = GetWindowLongPtrW(bar_hwnd, GWL_EXSTYLE);
                    SetWindowLongPtrW(bar_hwnd, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
                }
                let x = ((screen_w - BAR_W) / 2).max(0);
                let _ = bar_win.set_position(Position::Physical(PhysicalPosition::new(x, 0)));
                let _ = bar_win.show();
                force_focus(hwnd);
            }

            let (key_tx, key_rx) = mpsc::sync_channel::<[u8; 10]>(256);
            let key_ctrl = params.ctrl_writer.clone();
            let key_stop = params.stop.clone();
            let key_thread = std::thread::spawn(move || {
                while let Ok(payload) = key_rx.recv() {
                    if key_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(mut w) = key_ctrl.lock() {
                        let _ = w.send(MSG_KEY_EVENT, &payload);
                    }
                }
            });

            HOOK_MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
            HOOK_PID.store(GetCurrentProcessId(), Ordering::Relaxed);
            HOOK_CAPTURE.store(false, Ordering::Relaxed);
            HOOK_MOD_BITS.store(0, Ordering::Relaxed);
            *HOOK_KEY_TX.lock().unwrap() = Some(key_tx);

            // Install WH_KEYBOARD_LL on a dedicated GetMessageW thread with zero rendering/sleep
            // so Windows never stalls or skips the hook under LowLevelHooksTimeout.
            let (tid_tx, tid_rx) = mpsc::sync_channel::<u32>(1);
            let hook_thread = std::thread::spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                let hmod = GetModuleHandleW(None).unwrap_or_default();
                let kb_hook: Option<HHOOK> =
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), hmod, 0).ok();
                let _ = tid_tx.send(tid);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if let Some(h) = kb_hook {
                    let _ = UnhookWindowsHookEx(h);
                }
            });
            let hook_tid = tid_rx.recv().unwrap_or(0);

            let mut last_frame: Option<BgraFrame> = None;
            let mut bar_visible = true;
            let mut bar_last_hover = Instant::now();
            let mut last_emit = Instant::now();
            let mut cursor_clipped = false;

            if let Some((_dev, ctx, swap)) = create_d3d11(hwnd, params.width, params.height) {
                let mut msg = MSG::default();
                while !params.stop.load(Ordering::Relaxed) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }

                    // Input Lock: clip & center-lock mouse inside DeX window while Keys=ON & focused.
                    let want_clip = HOOK_CAPTURE.load(Ordering::Relaxed)
                        && GetForegroundWindow() == hwnd
                        && !bar_visible;
                    if want_clip && !cursor_clipped {
                        let mut rc = RECT::default();
                        if GetWindowRect(hwnd, &mut rc).is_ok() {
                            let _ = ClipCursor(Some(&rc));
                            let _ = recenter_cursor(hwnd);
                            cursor_clipped = true;
                        }
                    } else if !want_clip && cursor_clipped {
                        let _ = ClipCursor(None);
                        cursor_clipped = false;
                        // Pop the top bar back in when releasing Input Lock so controls are immediately accessible.
                        if !HOOK_CAPTURE.load(Ordering::Relaxed) {
                            bar_last_hover = Instant::now();
                            bar_visible = true;
                            if let Some(bar_win) = params.app.get_webview_window("topbar") {
                                let _ = bar_win.show();
                            }
                        }
                    }

                    // Handle window commands requested by the Fluent Pill Tauri buttons.
                    if params.topbar.focus_main_req.swap(false, Ordering::Relaxed) {
                        if HOOK_CAPTURE.load(Ordering::Relaxed) && bar_visible && !params.topbar.pinned.load(Ordering::Relaxed) {
                            bar_visible = false;
                            if let Some(bar_win) = params.app.get_webview_window("topbar") {
                                let _ = bar_win.hide();
                            }
                        }
                        force_focus(hwnd);
                    }
                    if params.topbar.minimize_req.swap(false, Ordering::Relaxed) {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    if params.topbar.fullscreen_toggle_req.swap(false, Ordering::Relaxed) {
                        toggle_fullscreen(hwnd, &mut *state_ptr);
                    }

                    // Generous hover zone tracks wherever the user dragged the Fluent Pill.
                    // Disabled while mouse is center-locked (Keys On) so moving up never opens the bar.
                    let pinned = params.topbar.pinned.load(Ordering::Relaxed);
                    let mut pt = POINT::default();
                    let in_zone = if cursor_clipped {
                        false
                    } else if GetCursorPos(&mut pt).is_ok() {
                        let (z_left, z_right, z_top, z_bottom) =
                            if let Some(bar_win) = params.app.get_webview_window("topbar") {
                                if let Ok(pos) = bar_win.outer_position() {
                                    let left = (pos.x - 40).max(0);
                                    let right = (pos.x + BAR_W + 40).min(screen_w);
                                    let top = (pos.y - 16).max(0);
                                    let bottom = pos.y + if bar_visible { 80 } else { 20 };
                                    (left, right, top, bottom)
                                } else {
                                    (screen_w / 4, (screen_w * 3) / 4, 0, if bar_visible { 78 } else { 14 })
                                }
                            } else {
                                (screen_w / 4, (screen_w * 3) / 4, 0, if bar_visible { 78 } else { 14 })
                            };
                        pt.x >= z_left && pt.x <= z_right && pt.y >= z_top && pt.y <= z_bottom
                    } else {
                        false
                    };

                    let mut changed = false;
                    if in_zone || pinned {
                        bar_last_hover = Instant::now();
                        if !bar_visible {
                            bar_visible = true;
                            changed = true;
                            if let Some(bar_win) = params.app.get_webview_window("topbar") {
                                let _ = bar_win.show();
                            }
                        }
                    } else if bar_visible && bar_last_hover.elapsed() > Duration::from_millis(1800) {
                        bar_visible = false;
                        changed = true;
                        let was_ours = {
                            let mut fg_pid = 0u32;
                            let _ = GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut fg_pid));
                            fg_pid == HOOK_PID.load(Ordering::Relaxed)
                        };
                        if let Some(bar_win) = params.app.get_webview_window("topbar") {
                            let _ = bar_win.hide();
                        }
                        if was_ours {
                            force_focus(hwnd);
                        }
                    }

                    if changed || last_emit.elapsed() > Duration::from_millis(250) {
                        last_emit = Instant::now();
                        let payload = TopBarPayload {
                            visible: bar_visible,
                            pinned,
                            keys_captured: HOOK_CAPTURE.load(Ordering::Relaxed),
                            audio_active: params.audio_enabled.load(Ordering::Relaxed),
                            screen_off: params.screen_off.load(Ordering::Relaxed),
                            fullscreen: (*state_ptr).fullscreen,
                            rtt_ms: params.rtt_x10.load(Ordering::Relaxed) as f32 / 10.0,
                            decoded_fps: params.decoded_fps_x10.load(Ordering::Relaxed) as f32 / 10.0,
                        };
                        let _ = params.app.emit("dex4e1://topbar", payload);
                    }

                    if let Ok(frame) = rx.try_recv() {
                        if let Ok(backbuf) = swap.GetBuffer::<ID3D11Texture2D>(0) {
                            ctx.UpdateSubresource(
                                &backbuf,
                                0,
                                None,
                                frame.data.as_ptr() as *const c_void,
                                frame.width * 4,
                                0,
                            );
                            let _ = swap.Present(0, Default::default());
                        }
                        if params.topbar.screenshot_req.swap(false, Ordering::Relaxed) {
                            save_screenshot_png(&frame);
                        }
                        last_frame = Some(frame);
                    } else {
                        if params.topbar.screenshot_req.swap(false, Ordering::Relaxed) {
                            if let Some(ref f) = last_frame {
                                save_screenshot_png(f);
                            }
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }

            if cursor_clipped {
                let _ = ClipCursor(None);
            }
            if let Some(bar_win) = params.app.get_webview_window("topbar") {
                let _ = bar_win.hide();
            }

            if hook_tid != 0 {
                let _ = PostThreadMessageW(hook_tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            let _ = hook_thread.join();
            HOOK_CAPTURE.store(false, Ordering::Relaxed);
            HOOK_MAIN_HWND.store(0, Ordering::Relaxed);
            HOOK_TOPBAR_HWND.store(0, Ordering::Relaxed);
            HOOK_PID.store(0, Ordering::Relaxed);
            HOOK_MOD_BITS.store(0, Ordering::Relaxed);
            *HOOK_KEY_TX.lock().unwrap() = None;
            let _ = key_thread.join();

            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
            drop(Box::from_raw(state_ptr));
        }

        params.stop.store(true, Ordering::Relaxed);
        let _ = dec_thread.join();
    }

    fn send_dropped_files(paths: Vec<PathBuf>, ctrl: Arc<Mutex<CtrlWriter>>, stop: Arc<AtomicBool>) {
        std::thread::spawn(move || {
            let mut chunk = vec![0u8; 256 * 1024];
            for path in paths {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(meta) = fs::metadata(&path) else { continue };
                if !meta.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
                let Ok(mut f) = File::open(&path) else { continue };
                let header = serde_json::json!({ "name": name, "size": meta.len() }).to_string();
                if let Ok(mut w) = ctrl.lock() {
                    if w.send(MSG_FILE_BEGIN, header.as_bytes()).is_err() {
                        break;
                    }
                }
                let mut ok = true;
                while !stop.load(Ordering::Relaxed) {
                    match f.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut w) = ctrl.lock() {
                                if w.send(MSG_FILE_CHUNK, &chunk[..n]).is_err() {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    if let Ok(mut w) = ctrl.lock() {
                        let _ = w.send(MSG_FILE_END, &[]);
                    }
                }
            }
        });
    }

    fn save_screenshot_png(frame: &BgraFrame) {
        let mut dir = dirs::picture_dir().unwrap_or_else(|| PathBuf::from("."));
        dir.push("DexForEvery1");
        let _ = fs::create_dir_all(&dir);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("dex_{ts}.png"));
        let Ok(file) = File::create(path) else { return };
        let w = BufWriter::new(file);
        let mut enc = png::Encoder::new(w, frame.width, frame.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let Ok(mut writer) = enc.write_header() else { return };
        let mut rgba = frame.data.clone();
        for px in rgba.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        let _ = writer.write_image_data(&rgba);
    }

    unsafe fn create_d3d11(
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> Option<(ID3D11Device, ID3D11DeviceContext, IDXGISwapChain1)> {
        let mut device = None;
        let mut context = None;
        let levels = [D3D_FEATURE_LEVEL_11_0];
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .ok()?;
        let device = device?;
        let context = context?;
        let dxgi_dev: IDXGIDevice = device.cast().ok()?;
        let adapter = dxgi_dev.GetAdapter().ok()?;
        let factory: IDXGIFactory2 = adapter.GetParent().ok()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let swap = factory
            .CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)
            .ok()?;
        Some((device, context, swap))
    }

    fn map_coords(hwnd: HWND, lparam: LPARAM, w: u32, h: u32) -> (i32, i32) {
        let x = (lparam.0 & 0xFFFF) as i16 as i32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        let cw = (rc.right - rc.left).max(1);
        let ch = (rc.bottom - rc.top).max(1);
        let vx = ((x as i64 * w as i64) / cw as i64).clamp(0, (w - 1) as i64) as i32;
        let vy = ((y as i64 * h as i64) / ch as i64).clamp(0, (h - 1) as i64) as i32;
        (vx, vy)
    }

    fn vk_to_android_keycode(vk: u32) -> u32 {
        match vk {
            0x08 => 67,
            0x09 => 61,
            0x0D => 66,
            0x10 | 0xA0 => 59,  // LShift
            0xA1 => 60,         // RShift
            0x11 | 0xA2 => 113, // LCtrl
            0xA3 => 114,        // RCtrl
            0x12 | 0xA4 => 57,  // LAlt
            0xA5 => 58,         // RAlt
            0x1B => 111,
            0x20 => 62,
            0x21 => 92,
            0x22 => 93,
            0x23 => 123,
            0x24 => 122,
            0x25 => 21,
            0x26 => 19,
            0x27 => 22,
            0x28 => 20,
            0x2E => 112,
            0x30..=0x39 => 7 + (vk - 0x30),
            0x41..=0x5A => 29 + (vk - 0x41),
            0x5B => 117,
            0x5C => 118,
            0x70..=0x7B => 131 + (vk - 0x70),
            0xBA => 74,
            0xBB => 70,
            0xBC => 55,
            0xBD => 69,
            0xBE => 56,
            0xBF => 76,
            0xC0 => 68,
            0xDB => 71,
            0xDC => 73,
            0xDD => 72,
            0xDE => 75,
            _ => 0,
        }
    }

    unsafe fn current_metastate() -> u32 {
        let mut meta = 0u32;
        if (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
            meta |= 1 | 64;
        }
        if (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
            meta |= 2 | 16;
        }
        if (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
            meta |= 4096 | 8192;
        }
        if (GetKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
            || (GetKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0
        {
            meta |= 65536 | 131072;
        }
        meta
    }

    unsafe fn toggle_fullscreen(hwnd: HWND, st: &mut WindowState) {
        st.fullscreen = !st.fullscreen;
        st.topbar.fullscreen_now.store(st.fullscreen, Ordering::Relaxed);
        if st.fullscreen {
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOP,
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
        } else {
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOP,
                80,
                60,
                1280,
                720,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
        }
    }

    unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && HOOK_CAPTURE.load(Ordering::Relaxed) {
            let fg_hwnd = GetForegroundWindow();
            let fg = fg_hwnd.0 as isize;
            let target = HOOK_MAIN_HWND.load(Ordering::Relaxed);
            let bar = HOOK_TOPBAR_HWND.load(Ordering::Relaxed);
            let my_pid = HOOK_PID.load(Ordering::Relaxed);
            let mut fg_pid = 0u32;
            let _ = GetWindowThreadProcessId(fg_hwnd, Some(&mut fg_pid));
            if target != 0 && (fg == target || (bar != 0 && fg == bar) || (my_pid != 0 && fg_pid == my_pid)) {
                let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                let vk = kb.vkCode;
                let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
                let up = wparam.0 as u32 == WM_KEYUP || wparam.0 as u32 == WM_SYSKEYUP;
                if down || up {
                    let mod_bit = vk_mod_bit(vk);
                    let bits = if mod_bit != 0 {
                        if down {
                            HOOK_MOD_BITS.fetch_or(mod_bit, Ordering::Relaxed) | mod_bit
                        } else {
                            HOOK_MOD_BITS.fetch_and(!mod_bit, Ordering::Relaxed) & !mod_bit
                        }
                    } else {
                        HOOK_MOD_BITS.load(Ordering::Relaxed)
                    };
                    let meta = hook_mods_to_metastate(bits);

                    // User-configured release keybind (default ScrollLock) or emergency Ctrl+Alt+Pause releases Input Lock.
                    let rel_vk = HOOK_RELEASE_VK.load(Ordering::Relaxed);
                    let rel_mods = HOOK_RELEASE_MODS.load(Ordering::Relaxed);
                    let held_mods = (if (bits & 0x03) != 0 { 1 } else { 0 })
                        | (if (bits & 0x30) != 0 { 2 } else { 0 })
                        | (if (bits & 0x0C) != 0 { 4 } else { 0 });
                    let user_release = down && rel_vk != 0 && vk == rel_vk && (held_mods & rel_mods) == rel_mods;
                    let emergency_release = down && vk == 0x13 && (meta & (2 | 4096)) == (2 | 4096);
                    if user_release || emergency_release {
                        HOOK_CAPTURE.store(false, Ordering::Relaxed);
                        release_held_hook_modifiers();
                        let _ = ClipCursor(None);
                        return CallNextHookEx(None, code, wparam, lparam);
                    }

                    // Queue non-blockingly so WH_KEYBOARD_LL never hits Windows's LowLevelHooksTimeout.
                    let kc = vk_to_android_keycode(vk);
                    if kc != 0 {
                        let payload = encode_key_event(if down { 1 } else { 0 }, kc, meta, 0);
                        if let Ok(guard) = HOOK_KEY_TX.try_lock() {
                            if let Some(ref tx) = *guard {
                                let _ = tx.try_send(payload);
                            }
                        }
                        return LRESULT(1);
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
        if !ptr.is_null() {
            let st = &mut *ptr;
            match msg {
                WM_SETCURSOR => {
                    if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                        SetCursor(None);
                        return LRESULT(1);
                    }
                }
                WM_DROPFILES => {
                    let hdrop = HDROP(wparam.0 as *mut c_void);
                    let count = DragQueryFileW(hdrop, u32::MAX, None);
                    let mut paths = Vec::new();
                    for i in 0..count {
                        let len = DragQueryFileW(hdrop, i, None) as usize;
                        if len > 0 {
                            let mut buf = vec![0u16; len + 1];
                            DragQueryFileW(hdrop, i, Some(&mut buf));
                            let s = String::from_utf16_lossy(&buf[..len]);
                            paths.push(PathBuf::from(s));
                        }
                    }
                    DragFinish(hdrop);
                    if !paths.is_empty() {
                        send_dropped_files(paths, st.ctrl.clone(), st.stop.clone());
                    }
                    return LRESULT(0);
                }
                WM_KILLFOCUS => {
                    release_held_hook_modifiers();
                    let _ = ClipCursor(None);
                }
                WM_CLOSE | WM_DESTROY => {
                    st.stop.store(true, Ordering::Relaxed);
                    if let Ok(mut w) = st.ctrl.lock() {
                        let _ = w.send(MSG_BYE, &[]);
                        w.shutdown();
                    }
                }
                WM_MOUSEMOVE => {
                    if HOOK_CAPTURE.load(Ordering::Relaxed) && GetForegroundWindow() == hwnd {
                        let mx = (lparam.0 & 0xFFFF) as i16 as i32;
                        let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                        let mut rc = RECT::default();
                        let (cx, cy) = if GetClientRect(hwnd, &mut rc).is_ok() {
                            ((rc.right - rc.left) / 2, (rc.bottom - rc.top) / 2)
                        } else {
                            (mx, my)
                        };
                        let dx = mx - cx;
                        let dy = my - cy;
                        if dx == 0 && dy == 0 {
                            return LRESULT(0);
                        }
                        st.virt_x = st.virt_x.wrapping_add(dx);
                        st.virt_y = st.virt_y.wrapping_add(dy);
                        let _ = recenter_cursor(hwnd);
                        if st.last_mouse_send.elapsed() < Duration::from_millis(8) {
                            return LRESULT(0);
                        }
                        st.last_mouse_send = Instant::now();
                        let payload = encode_mouse_move(st.virt_x, st.virt_y, st.buttons);
                        if let Ok(mut w) = st.ctrl.lock() {
                            let _ = w.send(MSG_MOUSE_MOVE, &payload);
                        }
                        return LRESULT(0);
                    }
                    // Coalesce high-polling-rate mice (500-1000 Hz) to 125 Hz (8 ms) so CTRL never backs up.
                    if st.last_mouse_send.elapsed() < Duration::from_millis(8) {
                        return LRESULT(0);
                    }
                    st.last_mouse_send = Instant::now();
                    let (x, y) = map_coords(hwnd, lparam, st.width, st.height);
                    st.virt_x = x;
                    st.virt_y = y;
                    let payload = encode_mouse_move(x, y, st.buttons);
                    if let Ok(mut w) = st.ctrl.lock() {
                        let _ = w.send(MSG_MOUSE_MOVE, &payload);
                    }
                }
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
                    let (btn, down) = match msg {
                        WM_LBUTTONDOWN => (1u8, 1u8),
                        WM_LBUTTONUP => (1, 0),
                        WM_RBUTTONDOWN => (2, 1),
                        WM_RBUTTONUP => (2, 0),
                        WM_MBUTTONDOWN => (3, 1),
                        _ => (3, 0),
                    };
                    if down == 1 {
                        st.buttons |= 1 << (btn - 1);
                    } else {
                        st.buttons &= !(1 << (btn - 1));
                    }
                    let (x, y) = if HOOK_CAPTURE.load(Ordering::Relaxed) && GetForegroundWindow() == hwnd {
                        (st.virt_x, st.virt_y)
                    } else {
                        let p = map_coords(hwnd, lparam, st.width, st.height);
                        st.virt_x = p.0;
                        st.virt_y = p.1;
                        p
                    };
                    let payload = encode_mouse_button(down, btn, x, y);
                    if let Ok(mut w) = st.ctrl.lock() {
                        let _ = w.send(MSG_MOUSE_BUTTON, &payload);
                    }
                }
                WM_MOUSEWHEEL => {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                    let (x, y) = if HOOK_CAPTURE.load(Ordering::Relaxed) && GetForegroundWindow() == hwnd {
                        (st.virt_x, st.virt_y)
                    } else {
                        map_coords(hwnd, lparam, st.width, st.height)
                    };
                    let payload = encode_mouse_scroll(x, y, 0, delta);
                    if let Ok(mut w) = st.ctrl.lock() {
                        let _ = w.send(MSG_MOUSE_SCROLL, &payload);
                    }
                }
                WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                    let vk = wparam.0 as u32;
                    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                    if msg == WM_SYSKEYDOWN && vk == 0x73 && !HOOK_CAPTURE.load(Ordering::Relaxed) {
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                    if down && vk == 0x7A {
                        toggle_fullscreen(hwnd, st);
                        return LRESULT(0);
                    }
                    let kc = vk_to_android_keycode(vk);
                    if kc != 0 {
                        let meta = current_metastate();
                        let payload = encode_key_event(if down { 1 } else { 0 }, kc, meta, 0);
                        if let Ok(mut w) = st.ctrl.lock() {
                            let _ = w.send(MSG_KEY_EVENT, &payload);
                        }
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}
