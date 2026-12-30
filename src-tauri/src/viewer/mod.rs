pub mod hud;
pub mod input;
pub mod renderer;

use crate::session::CtrlSender;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Arc;

pub struct ViewerParams {
    pub width: u32,
    pub height: u32,
    pub codec: String,
    pub fullscreen: bool,
    pub media_key: [u8; 32],
    pub ctrl_tx: CtrlSender,
    pub stop: Arc<AtomicBool>,
    pub decoded_fps_x10: Arc<AtomicU32>,
    pub rtt_x10: Arc<AtomicU32>,
    pub audio_enabled: Arc<AtomicBool>,
    pub screen_off: Arc<AtomicBool>,
    pub on_state_change: Arc<dyn Fn() + Send + Sync>,
}

pub struct ViewerHandle {
    stop: Arc<AtomicBool>,
    #[cfg(windows)]
    hwnd: Arc<AtomicIsize>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ViewerHandle {
    pub fn request_close(&self) {
        self.stop.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        {
            let raw = self.hwnd.load(Ordering::Relaxed);
            if raw != 0 {
                unsafe {
                    use std::ffi::c_void;
                    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
                    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
                    let _ = PostMessageW(HWND(raw as *mut c_void), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    pub fn join(mut self) {
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

pub fn set_release_keybind(vk: u32, mods: u32) {
    input::set_release_keybind(vk, mods);
}

pub fn spawn_viewer_session(vid_stream: TcpStream, params: ViewerParams) -> ViewerHandle {
    let stop = params.stop.clone();
    let hwnd_slot = Arc::new(AtomicIsize::new(0));
    #[cfg(windows)]
    let hwnd_thread = hwnd_slot.clone();

    let thread = std::thread::spawn(move || {
        #[cfg(windows)]
        {
            win_impl::run_viewer(vid_stream, params, hwnd_thread);
        }
        #[cfg(not(windows))]
        {
            let _ = hwnd_slot;
            non_win_impl::run_viewer_stub(vid_stream, params);
        }
    });

    ViewerHandle {
        stop,
        #[cfg(windows)]
        hwnd: hwnd_slot,
        thread: Some(thread),
    }
}

#[cfg(not(windows))]
mod non_win_impl {
    use super::ViewerParams;
    use crate::crypto::{StreamCipher, NONCE_VID0};
    use std::net::TcpStream;
    use std::sync::atomic::Ordering;

    pub fn run_viewer_stub(mut vid_stream: TcpStream, params: ViewerParams) {
        let mut cipher = StreamCipher::new(&params.media_key, NONCE_VID0);
        while !params.stop.load(Ordering::Relaxed) {
            if cipher.read_encrypted(&mut vid_stream).is_err() {
                break;
            }
        }
        let _ = (
            params.width,
            params.height,
            &params.codec,
            params.fullscreen,
            &params.ctrl_tx,
            &params.decoded_fps_x10,
            &params.rtt_x10,
            &params.audio_enabled,
            &params.screen_off,
            &params.on_state_change,
        );
    }
}

#[cfg(windows)]
mod win_impl {
    use super::hud::win::HudRenderer;
    use super::hud::{HudButton, HudState, HudView};
    use super::input::win::{
        register_raw_mouse, InputState, KeyboardHookGuard, WM_APP_TOGGLE_FULLSCREEN, WM_APP_UNGRAB,
    };
    use super::renderer::win::D2DRenderer;
    use super::renderer::{
        compute_video_rect, spawn_screenshot_save, spawn_send_dropped_files, FrameDoubleBuffer,
        RectF,
    };
    use super::ViewerParams;
    use crate::crypto::{StreamCipher, NONCE_VID0};
    use crate::protocol::{MSG_BYE, MSG_SCREEN_POWER};
    use crate::session::CtrlSender;
    use std::ffi::c_void;
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::ValidateRect;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, LoadCursorW, PeekMessageW,
        PostMessageW, RegisterClassW, SetCursor, SetWindowLongPtrW, SetWindowPos, ShowWindow,
        TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA, GWL_STYLE,
        HTCLIENT, HWND_TOP, IDC_ARROW, IDC_HAND, MSG, PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN,
        SWP_FRAMECHANGED, SWP_SHOWWINDOW, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_DESTROY,
        WM_DROPFILES, WM_INPUT, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN,
        WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
    };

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

    struct WindowState {
        video_w: u32,
        video_h: u32,
        video_rect: RectF,
        fullscreen: bool,
        saved_window_rect: Option<RECT>,
        pending_resize: Option<(u32, u32)>,
        needs_redraw: bool,
        hud: HudState,
        input: InputState,
        frames: Arc<FrameDoubleBuffer>,
        ctrl_tx: CtrlSender,
        stop: Arc<AtomicBool>,
        audio_enabled: Arc<AtomicBool>,
        screen_off: Arc<AtomicBool>,
        on_state_change: Arc<dyn Fn() + Send + Sync>,
    }

    pub fn run_viewer(
        mut vid_stream: TcpStream,
        params: ViewerParams,
        hwnd_slot: Arc<AtomicIsize>,
    ) {
        let (frames, mut decode_buf) = FrameDoubleBuffer::new(params.width, params.height);
        let frames_dec = frames.clone();
        let stop_dec = params.stop.clone();
        let codec_name = params.codec.clone();
        let target_w = params.width;
        let target_h = params.height;
        let media_key = params.media_key;
        let fps_counter: Arc<AtomicU32> = params.decoded_fps_x10.clone();

        let dec_thread = std::thread::spawn(move || unsafe {
            let is_h264 = if codec_name.eq_ignore_ascii_case("h264") {
                1
            } else {
                0
            };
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
                let nal_len =
                    u32::from_be_bytes([plain[9], plain[10], plain[11], plain[12]]) as usize;
                if nal_len == 0 || plain.len() < 13 + nal_len {
                    continue;
                }
                let nal = &plain[13..13 + nal_len];
                let res = dex_dec_decode(
                    dec,
                    nal.as_ptr(),
                    nal_len as i32,
                    decode_buf.as_mut_ptr(),
                );
                if res > 0 {
                    frames_dec.publish(&mut decode_buf);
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
            let class_name = w!("DexForEvery1ViewerWindow");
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
                (
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    1280,
                    720,
                )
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

            hwnd_slot.store(hwnd.0 as isize, Ordering::SeqCst);
            DragAcceptFiles(hwnd, true);
            register_raw_mouse(hwnd);

            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let client_w = (rc.right - rc.left).max(1) as u32;
            let client_h = (rc.bottom - rc.top).max(1) as u32;

            let state = Box::new(WindowState {
                video_w: params.width,
                video_h: params.height,
                video_rect: compute_video_rect(client_w, client_h, params.width, params.height),
                fullscreen: params.fullscreen,
                saved_window_rect: None,
                pending_resize: None,
                needs_redraw: true,
                hud: HudState::new(client_w),
                input: InputState::new(params.width, params.height),
                frames: frames.clone(),
                ctrl_tx: params.ctrl_tx.clone(),
                stop: params.stop.clone(),
                audio_enabled: params.audio_enabled.clone(),
                screen_off: params.screen_off.clone(),
                on_state_change: params.on_state_change.clone(),
            });
            let state_ptr = Box::into_raw(state);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            let _ = ShowWindow(hwnd, SW_SHOW);

            let _kb_hook =
                KeyboardHookGuard::install(hwnd, params.ctrl_tx.clone(), params.stop.clone());

            if let Some(mut renderer) = D2DRenderer::create(hwnd, params.width, params.height) {
                if let Some(hud_renderer) = HudRenderer::create(&renderer.dwrite_factory) {
                    let mut msg = MSG::default();
                    let mut last_hud_refresh = Instant::now();

                    while !params.stop.load(Ordering::Relaxed) {
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }

                        let st = &mut *state_ptr;

                        if let Some((rw, rh)) = st.pending_resize.take() {
                            renderer.resize(rw, rh);
                            st.video_rect = renderer.video_rect();
                            st.needs_redraw = true;
                        }

                        st.input.flush_mouse_if_due(&st.ctrl_tx);

                        if frames.consume_if_dirty(|bgra| {
                            renderer.upload_frame(bgra);
                        }) {
                            st.needs_redraw = true;
                        }

                        if st.hud.tick(st.input.grabbed) {
                            st.needs_redraw = true;
                        }

                        if st.hud.visible
                            && last_hud_refresh.elapsed() >= Duration::from_millis(250)
                        {
                            last_hud_refresh = Instant::now();
                            st.needs_redraw = true;
                        }

                        if st.needs_redraw {
                            let view = HudView {
                                fps: params.decoded_fps_x10.load(Ordering::Relaxed) as f32 / 10.0,
                                rtt_ms: params.rtt_x10.load(Ordering::Relaxed) as f32 / 10.0,
                                audio_enabled: params.audio_enabled.load(Ordering::Relaxed),
                                screen_off: params.screen_off.load(Ordering::Relaxed),
                                fullscreen: st.fullscreen,
                                shot_saved: st.hud.is_shot_saved(),
                            };
                            renderer.render(&st.hud, &hud_renderer, &view);
                            st.needs_redraw = false;
                        } else {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                }
            }

            // Guarantee cursor & clip restoration on UI thread before destroying window.
            (*state_ptr).input.exit_grab();
            drop(_kb_hook);

            hwnd_slot.store(0, Ordering::SeqCst);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
            drop(Box::from_raw(state_ptr));
        }

        params.stop.store(true, Ordering::Relaxed);
        let _ = dec_thread.join();
    }

    unsafe fn toggle_fullscreen(hwnd: HWND, st: &mut WindowState) {
        if !st.fullscreen {
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                st.saved_window_rect = Some(rc);
            }
            st.fullscreen = true;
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
            st.fullscreen = false;
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize,
            );
            let (x, y, w, h) = match st.saved_window_rect {
                Some(rc) if (rc.right - rc.left) >= 320 && (rc.bottom - rc.top) >= 200 => {
                    (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
                }
                _ => (80, 60, 1280, 720),
            };
            let _ = SetWindowPos(
                hwnd,
                HWND_TOP,
                x,
                y,
                w,
                h,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
        }
        st.input.update_clip_if_grabbed(hwnd);
        st.needs_redraw = true;
    }

    unsafe fn handle_hud_click(hwnd: HWND, st: &mut WindowState, btn: HudButton) {
        match btn {
            HudButton::Grab => {
                st.input.enter_grab(hwnd);
                st.hud.on_grab_changed(true);
                st.needs_redraw = true;
            }
            HudButton::Audio => {
                let next = !st.audio_enabled.load(Ordering::Relaxed);
                st.audio_enabled.store(next, Ordering::Relaxed);
                (st.on_state_change)();
                st.needs_redraw = true;
            }
            HudButton::Screen => {
                let next = !st.screen_off.load(Ordering::Relaxed);
                st.screen_off.store(next, Ordering::Relaxed);
                let _ = st
                    .ctrl_tx
                    .send_reliable(MSG_SCREEN_POWER, vec![if next { 0 } else { 1 }]);
                (st.on_state_change)();
                st.needs_redraw = true;
            }
            HudButton::Shot => {
                if spawn_screenshot_save(&st.frames) {
                    st.hud.mark_shot_saved();
                    st.needs_redraw = true;
                }
            }
            HudButton::Fullscreen => {
                toggle_fullscreen(hwnd, st);
            }
            HudButton::Disconnect => {
                st.input.exit_grab();
                st.stop.store(true, Ordering::Relaxed);
                let _ = st.ctrl_tx.send_reliable(MSG_BYE, Vec::new());
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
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
                WM_SIZE => {
                    let w = (lparam.0 & 0xFFFF) as u32;
                    let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                    if w > 0 && h > 0 {
                        st.pending_resize = Some((w, h));
                        st.video_rect = compute_video_rect(w, h, st.video_w, st.video_h);
                        st.hud.recompute_layout(w);
                        st.input.update_clip_if_grabbed(hwnd);
                        st.needs_redraw = true;
                    }
                    return LRESULT(0);
                }
                WM_PAINT => {
                    let _ = ValidateRect(hwnd, None);
                    st.needs_redraw = true;
                    return LRESULT(0);
                }
                WM_SETCURSOR => {
                    if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                        if st.input.grabbed {
                            SetCursor(None);
                            return LRESULT(1);
                        } else if st.hud.hovered.is_some() {
                            if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                                SetCursor(hand);
                                return LRESULT(1);
                            }
                        }
                    }
                }
                WM_INPUT => {
                    st.input.handle_raw_input(hwnd, lparam, &st.ctrl_tx);
                    return LRESULT(0);
                }
                WM_APP_UNGRAB => {
                    st.input.exit_grab();
                    st.hud.on_grab_changed(false);
                    st.needs_redraw = true;
                    return LRESULT(0);
                }
                WM_APP_TOGGLE_FULLSCREEN => {
                    toggle_fullscreen(hwnd, st);
                    return LRESULT(0);
                }
                WM_KILLFOCUS => {
                    if st.input.grabbed {
                        st.input.exit_grab();
                        st.hud.on_grab_changed(false);
                        st.needs_redraw = true;
                    }
                }
                WM_ACTIVATE => {
                    if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE && st.input.grabbed {
                        st.input.exit_grab();
                        st.hud.on_grab_changed(false);
                        st.needs_redraw = true;
                    }
                }
                WM_CLOSE | WM_DESTROY => {
                    st.input.exit_grab();
                    st.stop.store(true, Ordering::Relaxed);
                    let _ = st.ctrl_tx.send_reliable(MSG_BYE, Vec::new());
                    return LRESULT(0);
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
                    spawn_send_dropped_files(paths, st.ctrl_tx.clone(), st.stop.clone());
                    return LRESULT(0);
                }
                WM_MOUSEMOVE => {
                    if !st.input.grabbed {
                        let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                        let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                        if st.hud.on_mouse_move(mx, my, false) {
                            st.needs_redraw = true;
                        }
                    }
                    return LRESULT(0);
                }
                WM_LBUTTONDOWN => {
                    if !st.input.grabbed {
                        let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                        let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                        if let Some(btn) = st.hud.hit_test(mx, my) {
                            handle_hud_click(hwnd, st, btn);
                            return LRESULT(0);
                        }
                        if st.hud.contains_point(mx, my) {
                            return LRESULT(0);
                        }
                        if st.video_rect.contains(mx, my) {
                            st.input.enter_grab(hwnd);
                            st.hud.on_grab_changed(true);
                            st.needs_redraw = true;
                        }
                        return LRESULT(0);
                    }
                    st.input.send_mouse_button(1, 1, &st.ctrl_tx);
                    return LRESULT(0);
                }
                WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
                    if st.input.grabbed {
                        let (btn, down) = match msg {
                            WM_LBUTTONUP => (1u8, 0u8),
                            WM_RBUTTONDOWN => (2, 1),
                            WM_RBUTTONUP => (2, 0),
                            WM_MBUTTONDOWN => (3, 1),
                            _ => (3, 0),
                        };
                        st.input.send_mouse_button(btn, down, &st.ctrl_tx);
                    }
                    return LRESULT(0);
                }
                WM_MOUSEWHEEL => {
                    if st.input.grabbed {
                        let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                        st.input.send_mouse_wheel(delta, &st.ctrl_tx);
                    }
                    return LRESULT(0);
                }
                WM_KEYDOWN => {
                    let vk = wparam.0 as u32;
                    if vk == 0x7A {
                        toggle_fullscreen(hwnd, st);
                        return LRESULT(0);
                    }
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}
