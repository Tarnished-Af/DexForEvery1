use crate::protocol::{
    encode_key_event, encode_mouse_button, encode_mouse_move, encode_mouse_scroll, write_frame,
    MSG_BYE, MSG_KEY_EVENT, MSG_MOUSE_BUTTON, MSG_MOUSE_MOVE, MSG_MOUSE_SCROLL, MSG_SCREEN_POWER,
};
use std::io::Read;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub struct VideoSessionParams {
    pub width: u32,
    pub height: u32,
    pub codec: String,
    pub fullscreen: bool,
    pub ctrl_writer: Arc<Mutex<TcpStream>>,
    pub stop: Arc<AtomicBool>,
    pub decoded_fps_x10: Arc<AtomicU32>,
    pub audio_enabled: Arc<AtomicBool>,
    pub screen_off: Arc<AtomicBool>,
}

/// Spawns the native video decoder + Win32/D3D11 display & Remote Desktop top bar.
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
            let mut hdr = [0u8; 13];
            let mut buf = Vec::new();
            while !params.stop.load(Ordering::Relaxed) {
                if stream.read_exact(&mut hdr).is_err() {
                    break;
                }
                let len = u32::from_be_bytes([hdr[9], hdr[10], hdr[11], hdr[12]]) as usize;
                buf.resize(len, 0);
                if stream.read_exact(&mut buf).is_err() {
                    break;
                }
            }
            let _ = (
                &encode_key_event,
                &encode_mouse_button,
                &encode_mouse_move,
                &encode_mouse_scroll,
                &write_frame,
            );
            let _ = (
                MSG_BYE,
                MSG_KEY_EVENT,
                MSG_MOUSE_BUTTON,
                MSG_MOUSE_MOVE,
                MSG_MOUSE_SCROLL,
                MSG_SCREEN_POWER,
            );
        }
    })
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::fs::{self, File};
    use std::io::BufWriter;
    use std::ptr;
    use std::sync::mpsc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use windows::core::{w, Interface};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    };
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_SCALING_STRETCH,
        DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
        FillRect, InvalidateRect, RoundRect, SelectObject, SetBkMode, SetTextColor,
        CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_CENTER, DT_SINGLELINE,
        DT_VCENTER, FF_SWISS, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW,
        LoadCursorW, PeekMessageW, RegisterClassW, SetCursor, SetLayeredWindowAttributes,
        SetWindowLongPtrW, SetWindowPos, SetWindowsHookExW, ShowWindow, TranslateMessage,
        UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWL_STYLE, GWLP_USERDATA,
        HHOOK, HTCLIENT, HWND_TOP, HWND_TOPMOST, IDC_ARROW, KBDLLHOOKSTRUCT, LWA_ALPHA, MSG,
        PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SW_HIDE, SW_MINIMIZE, SW_SHOW, SW_SHOWNOACTIVATE, WH_KEYBOARD_LL, WM_CLOSE, WM_DESTROY,
        WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
        WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR,
        WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
    };

    // Minimal FFmpeg C FFI (linked from FFMPEG_DIR\lib via build.rs).
    const AV_CODEC_ID_H264: i32 = 27;
    const AV_CODEC_ID_HEVC: i32 = 173;
    const AV_PIX_FMT_BGRA: i32 = 28;
    const SWS_FAST_BILINEAR: i32 = 1;

    const BAR_W: i32 = 584;
    const BAR_H: i32 = 38;
    const BAR_Y: i32 = 8;

    #[repr(C)]
    struct AVCodec {
        _priv: [u8; 0],
    }
    #[repr(C)]
    struct AVCodecContext {
        _priv: [u8; 0],
    }
    #[repr(C)]
    struct AVPacket {
        _priv: [u8; 0],
    }
    #[repr(C)]
    struct SwsContext {
        _priv: [u8; 0],
    }
    #[repr(C)]
    struct AVFrame {
        data: [*mut u8; 8],
        linesize: [i32; 8],
        extended_data: *mut *mut u8,
        width: i32,
        height: i32,
        nb_samples: i32,
        format: i32,
    }

    extern "C" {
        fn avcodec_find_decoder(id: i32) -> *const AVCodec;
        fn avcodec_alloc_context3(codec: *const AVCodec) -> *mut AVCodecContext;
        fn avcodec_open2(avctx: *mut AVCodecContext, codec: *const AVCodec, options: *mut *mut c_void) -> i32;
        fn avcodec_free_context(avctx: *mut *mut AVCodecContext);
        fn avcodec_send_packet(avctx: *mut AVCodecContext, avpkt: *const AVPacket) -> i32;
        fn avcodec_receive_frame(avctx: *mut AVCodecContext, frame: *mut AVFrame) -> i32;
        fn av_packet_alloc() -> *mut AVPacket;
        fn av_packet_free(pkt: *mut *mut AVPacket);
        fn av_new_packet(pkt: *mut AVPacket, size: i32) -> i32;
        fn av_packet_unref(pkt: *mut AVPacket);
        fn av_frame_alloc() -> *mut AVFrame;
        fn av_frame_free(frame: *mut *mut AVFrame);
        fn sws_getContext(
            src_w: i32, src_h: i32, src_fmt: i32,
            dst_w: i32, dst_h: i32, dst_fmt: i32,
            flags: i32, src_f: *mut c_void, dst_f: *mut c_void, param: *const f64,
        ) -> *mut SwsContext;
        fn sws_scale(
            c: *mut SwsContext,
            src_slice: *const *const u8, src_stride: *const i32,
            src_slice_y: i32, src_slice_h: i32,
            dst: *const *mut u8, dst_stride: *const i32,
        ) -> i32;
        fn sws_freeContext(c: *mut SwsContext);
    }

    struct BgraFrame {
        width: u32,
        height: u32,
        data: Vec<u8>,
    }

    struct WindowState {
        main_hwnd: HWND,
        bar_hwnd: HWND,
        width: u32,
        height: u32,
        buttons: u32,
        fullscreen: bool,
        bar_pinned: bool,
        bar_visible: bool,
        bar_hover_slot: i32,
        bar_last_hover: Instant,
        capture_keys: Arc<AtomicBool>,
        audio_enabled: Arc<AtomicBool>,
        screen_off: Arc<AtomicBool>,
        screenshot_req: Arc<AtomicBool>,
        ctrl: Arc<Mutex<TcpStream>>,
        stop: Arc<AtomicBool>,
    }

    // Global state for the optional WH_KEYBOARD_LL keybind-capture hook (active only while Keys=ON & DeX focused).
    static HOOK_MAIN_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    static HOOK_CAPTURE: AtomicBool = AtomicBool::new(false);
    static HOOK_CTRL: Mutex<Option<Arc<Mutex<TcpStream>>>> = Mutex::new(None);

    pub fn run_video_window(mut vid_stream: TcpStream, params: VideoSessionParams) {
        let (tx, rx) = mpsc::sync_channel::<BgraFrame>(2);
        let stop_dec = params.stop.clone();
        let codec_name = params.codec.clone();
        let target_w = params.width;
        let target_h = params.height;
        let fps_counter = params.decoded_fps_x10.clone();

        let dec_thread = std::thread::spawn(move || unsafe {
            let codec_id = if codec_name.eq_ignore_ascii_case("h264") {
                AV_CODEC_ID_H264
            } else {
                AV_CODEC_ID_HEVC
            };
            let codec = avcodec_find_decoder(codec_id);
            if codec.is_null() {
                stop_dec.store(true, Ordering::Relaxed);
                return;
            }
            let mut ctx = avcodec_alloc_context3(codec);
            if ctx.is_null() || avcodec_open2(ctx, codec, ptr::null_mut()) < 0 {
                if !ctx.is_null() {
                    avcodec_free_context(&mut ctx);
                }
                stop_dec.store(true, Ordering::Relaxed);
                return;
            }
            let mut pkt = av_packet_alloc();
            let mut frame = av_frame_alloc();
            let mut sws: *mut SwsContext = ptr::null_mut();
            let mut last_fmt = -1;
            let mut last_w = 0;
            let mut last_h = 0;

            let mut hdr = [0u8; 13];
            let mut nal = Vec::new();
            let mut frames_in_window = 0u32;
            let mut fps_start = Instant::now();

            while !stop_dec.load(Ordering::Relaxed) {
                if vid_stream.read_exact(&mut hdr).is_err() {
                    break;
                }
                let len = u32::from_be_bytes([hdr[9], hdr[10], hdr[11], hdr[12]]) as usize;
                if len == 0 || len > 4 * 1024 * 1024 {
                    break;
                }
                nal.resize(len, 0);
                if vid_stream.read_exact(&mut nal).is_err() {
                    break;
                }

                if av_new_packet(pkt, len as i32) < 0 {
                    break;
                }
                let pkt_data_ptr = *(pkt as *const *mut u8).add(3);
                ptr::copy_nonoverlapping(nal.as_ptr(), pkt_data_ptr, len);

                if avcodec_send_packet(ctx, pkt) >= 0 {
                    while avcodec_receive_frame(ctx, frame) >= 0 {
                        let fw = (*frame).width;
                        let fh = (*frame).height;
                        let ffmt = (*frame).format;
                        if fw <= 0 || fh <= 0 {
                            continue;
                        }
                        if sws.is_null() || ffmt != last_fmt || fw != last_w || fh != last_h {
                            if !sws.is_null() {
                                sws_freeContext(sws);
                            }
                            sws = sws_getContext(
                                fw, fh, ffmt,
                                target_w as i32, target_h as i32, AV_PIX_FMT_BGRA,
                                SWS_FAST_BILINEAR, ptr::null_mut(), ptr::null_mut(), ptr::null(),
                            );
                            last_fmt = ffmt;
                            last_w = fw;
                            last_h = fh;
                        }
                        if !sws.is_null() {
                            let mut bgra = vec![0u8; (target_w * target_h * 4) as usize];
                            let dst_ptrs = [bgra.as_mut_ptr()];
                            let dst_strides = [(target_w * 4) as i32];
                            let src_ptrs: [*const u8; 8] = (*frame).data.map(|p| p as *const u8);
                            sws_scale(
                                sws,
                                src_ptrs.as_ptr(),
                                (*frame).linesize.as_ptr(),
                                0,
                                fh,
                                dst_ptrs.as_ptr(),
                                dst_strides.as_ptr(),
                            );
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
                }
                av_packet_unref(pkt);
            }

            if !sws.is_null() {
                sws_freeContext(sws);
            }
            av_frame_free(&mut frame);
            av_packet_free(&mut pkt);
            avcodec_free_context(&mut ctx);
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

            let bar_class = w!("DexForEvery1TopBar");
            let bar_wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(bar_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: bar_class,
                ..Default::default()
            };
            let _ = RegisterClassW(&bar_wc);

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

            let bar_x = (screen_w - BAR_W) / 2;
            let bar_hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                bar_class,
                w!("DexForEvery1 Bar"),
                WS_POPUP,
                bar_x,
                BAR_Y,
                BAR_W,
                BAR_H,
                hwnd,
                None,
                hinst,
                None,
            )
            .unwrap_or_default();

            if !bar_hwnd.0.is_null() {
                let _ = SetLayeredWindowAttributes(bar_hwnd, COLORREF(0), 224, LWA_ALPHA);
                let dark: i32 = 1;
                let _ = DwmSetWindowAttribute(
                    bar_hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    &dark as *const i32 as *const c_void,
                    std::mem::size_of::<i32>() as u32,
                );
                let round = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    bar_hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &round as *const _ as *const c_void,
                    std::mem::size_of_val(&round) as u32,
                );
            }

            let capture_keys = Arc::new(AtomicBool::new(false));
            let screenshot_req = Arc::new(AtomicBool::new(false));

            let state = Box::new(WindowState {
                main_hwnd: hwnd,
                bar_hwnd,
                width: params.width,
                height: params.height,
                buttons: 0,
                fullscreen: params.fullscreen,
                bar_pinned: false,
                bar_visible: true,
                bar_hover_slot: -1,
                bar_last_hover: Instant::now(),
                capture_keys: capture_keys.clone(),
                audio_enabled: params.audio_enabled.clone(),
                screen_off: params.screen_off.clone(),
                screenshot_req: screenshot_req.clone(),
                ctrl: params.ctrl_writer.clone(),
                stop: params.stop.clone(),
            });
            let state_ptr = Box::into_raw(state);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            if !bar_hwnd.0.is_null() {
                SetWindowLongPtrW(bar_hwnd, GWLP_USERDATA, state_ptr as isize);
                let _ = ShowWindow(bar_hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(bar_hwnd, None, true);
            }
            let _ = ShowWindow(hwnd, SW_SHOW);

            // Install low-level keyboard hook (only forwards when Keys=ON and DeX window is active).
            HOOK_MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
            HOOK_CAPTURE.store(false, Ordering::Relaxed);
            *HOOK_CTRL.lock().unwrap() = Some(params.ctrl_writer.clone());
            let kb_hook: Option<HHOOK> = SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0).ok();

            let mut last_frame: Option<BgraFrame> = None;

            if let Some((_dev, ctx, swap)) = create_d3d11(hwnd, params.width, params.height) {
                let mut msg = MSG::default();
                while !params.stop.load(Ordering::Relaxed) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }

                    // Auto-hide / reveal Remote Desktop top bar when cursor hits top-center edge.
                    update_top_bar(&mut *state_ptr, screen_w);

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
                        if screenshot_req.swap(false, Ordering::Relaxed) {
                            save_screenshot_png(&frame);
                        }
                        last_frame = Some(frame);
                    } else {
                        if screenshot_req.swap(false, Ordering::Relaxed) {
                            if let Some(ref f) = last_frame {
                                save_screenshot_png(f);
                            }
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }

            if let Some(h) = kb_hook {
                let _ = UnhookWindowsHookEx(h);
            }
            HOOK_CAPTURE.store(false, Ordering::Relaxed);
            HOOK_MAIN_HWND.store(0, Ordering::Relaxed);
            *HOOK_CTRL.lock().unwrap() = None;

            if !bar_hwnd.0.is_null() {
                SetWindowLongPtrW(bar_hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(bar_hwnd);
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
            drop(Box::from_raw(state_ptr));
        }

        params.stop.store(true, Ordering::Relaxed);
        let _ = dec_thread.join();
    }

    unsafe fn update_top_bar(st: &mut WindowState, screen_w: i32) {
        if st.bar_hwnd.0.is_null() {
            return;
        }
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return;
        }
        let bar_left = (screen_w - BAR_W) / 2;
        let bar_right = bar_left + BAR_W;
        let in_trigger = pt.x >= bar_left
            && pt.x <= bar_right
            && pt.y <= if st.bar_visible { BAR_Y + BAR_H + 8 } else { 8 };

        if in_trigger {
            st.bar_last_hover = Instant::now();
            if !st.bar_visible {
                st.bar_visible = true;
                let _ = SetWindowPos(
                    st.bar_hwnd,
                    HWND_TOPMOST,
                    bar_left,
                    BAR_Y,
                    BAR_W,
                    BAR_H,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = InvalidateRect(st.bar_hwnd, None, true);
            }
        } else {
            if st.bar_hover_slot != -1 {
                st.bar_hover_slot = -1;
                let _ = InvalidateRect(st.bar_hwnd, None, true);
            }
            if !st.bar_pinned && st.bar_visible && st.bar_last_hover.elapsed() > Duration::from_millis(2200) {
                st.bar_visible = false;
                let _ = ShowWindow(st.bar_hwnd, SW_HIDE);
            }
        }
    }

    fn save_screenshot_png(frame: &BgraFrame) {
        let mut dir = dirs::picture_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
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
        // Convert BGRA -> RGBA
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
            0x08 => 67,  // Backspace
            0x09 => 61,  // Tab
            0x0D => 66,  // Enter
            0x10 => 59,  // Shift
            0x11 => 113, // Ctrl
            0x12 => 57,  // Alt
            0x1B => 111, // Escape
            0x20 => 62,  // Space
            0x21 => 92,  // Page Up
            0x22 => 93,  // Page Down
            0x23 => 123, // End
            0x24 => 122, // Home
            0x25 => 21,  // Left
            0x26 => 19,  // Up
            0x27 => 22,  // Right
            0x28 => 20,  // Down
            0x2E => 112, // Delete
            0x30..=0x39 => 7 + (vk - 0x30),
            0x41..=0x5A => 29 + (vk - 0x41),
            0x5B => 117, // Left Win -> META_LEFT
            0x5C => 118, // Right Win -> META_RIGHT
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
            meta |= 1 | 64; // META_SHIFT_ON | META_SHIFT_LEFT_ON
        }
        if (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
            meta |= 2 | 16; // META_ALT_ON | META_ALT_LEFT_ON
        }
        if (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
            meta |= 4096 | 8192; // META_CTRL_ON | META_CTRL_LEFT_ON
        }
        meta
    }

    unsafe fn toggle_fullscreen(hwnd: HWND, st: &mut WindowState) {
        st.fullscreen = !st.fullscreen;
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
            let fg = GetForegroundWindow();
            let target = HOOK_MAIN_HWND.load(Ordering::Relaxed);
            if target != 0 && fg.0 as isize == target {
                let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                let vk = kb.vkCode;
                let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
                let up = wparam.0 as u32 == WM_KEYUP || wparam.0 as u32 == WM_SYSKEYUP;
                // Ctrl+Alt+Pause/Break releases keybind capture immediately.
                if down && vk == 0x13 && (current_metastate() & (2 | 4096)) == (2 | 4096) {
                    HOOK_CAPTURE.store(false, Ordering::Relaxed);
                    return CallNextHookEx(None, code, wparam, lparam);
                }
                // Intercept system keys (Win, Alt+Tab, Alt+F4) so they go straight to Samsung DeX.
                let is_win = vk == 0x5B || vk == 0x5C;
                let alt_down = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                let is_alt_combo = alt_down && (vk == 0x09 || vk == 0x73);
                if (is_win || is_alt_combo) && (down || up) {
                    let kc = vk_to_android_keycode(vk);
                    if kc != 0 {
                        let meta = current_metastate()
                            | if is_win && down { 65536 | 131072 } else { 0 }
                            | if is_alt_combo { 2 | 16 } else { 0 };
                        let payload = encode_key_event(if down { 1 } else { 0 }, kc, meta, 0);
                        if let Ok(guard) = HOOK_CTRL.lock() {
                            if let Some(ref ctrl) = *guard {
                                if let Ok(mut s) = ctrl.lock() {
                                    let _ = write_frame(&mut *s, MSG_KEY_EVENT, &payload);
                                }
                            }
                        }
                        return LRESULT(1);
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    // 8 equal slots across BAR_W (560 / 8 = 70 px each)
    const BAR_SLOTS: i32 = 8;

    unsafe extern "system" fn bar_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
        if !ptr.is_null() {
            let st = &mut *ptr;
            match msg {
                WM_MOUSEMOVE => {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let slot = (x / (BAR_W / BAR_SLOTS)).clamp(0, BAR_SLOTS - 1);
                    if st.bar_hover_slot != slot {
                        st.bar_hover_slot = slot;
                        let _ = InvalidateRect(hwnd, None, true);
                    }
                    return LRESULT(0);
                }
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    // Frosted dark glass base (BGR: #161A22) + subtle border
                    let bg = CreateSolidBrush(COLORREF(0x00221A16));
                    let full = RECT { left: 0, top: 0, right: BAR_W, bottom: BAR_H };
                    FillRect(hdc, &full, bg);
                    let _ = DeleteObject(bg);

                    let font = CreateFontW(
                        -13,
                        0,
                        0,
                        0,
                        600,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET.0 as u32,
                        OUT_DEFAULT_PRECIS.0 as u32,
                        CLIP_DEFAULT_PRECIS.0 as u32,
                        CLEARTYPE_QUALITY.0 as u32,
                        FF_SWISS.0 as u32,
                        w!("Segoe UI"),
                    );
                    let old_font = SelectObject(hdc, font);

                    let slot_w = BAR_W / BAR_SLOTS;
                    let keys_on = HOOK_CAPTURE.load(Ordering::Relaxed);
                    let aud_on = st.audio_enabled.load(Ordering::Relaxed);
                    let scr_off = st.screen_off.load(Ordering::Relaxed);
                    let labels = [
                        if st.bar_pinned { "Pinned" } else { "Pin" },
                        if keys_on { "Keys On" } else { "Keys" },
                        if aud_on { "Audio" } else { "Muted" },
                        if scr_off { "Scr Off" } else { "Scr On" },
                        "Shot",
                        "─",
                        if st.fullscreen { "❐" } else { "□" },
                        "✕",
                    ];

                    SetBkMode(hdc, TRANSPARENT);
                    for (i, label) in labels.iter().enumerate() {
                        let left = i as i32 * slot_w + 4;
                        let right = (i as i32 + 1) * slot_w - 4;
                        let top = 5;
                        let bottom = BAR_H - 5;
                        let active = (i == 0 && st.bar_pinned) || (i == 1 && keys_on);
                        let hovered = st.bar_hover_slot == i as i32;

                        let pill_color = if i == 7 {
                            if hovered { Some(COLORREF(0x004444EF)) } else { Some(COLORREF(0x00322E8C)) }
                        } else if active {
                            Some(COLORREF(0x00E67525)) // Vibrant One UI blue (BGR)
                        } else if hovered {
                            Some(COLORREF(0x003D342C)) // Subtle glass hover highlight
                        } else {
                            None
                        };

                        if let Some(c) = pill_color {
                            let brush = CreateSolidBrush(c);
                            let pen = CreatePen(PS_SOLID, 1, c);
                            let old_b = SelectObject(hdc, brush);
                            let old_p = SelectObject(hdc, pen);
                            let _ = RoundRect(hdc, left, top, right, bottom, 10, 10);
                            SelectObject(hdc, old_b);
                            SelectObject(hdc, old_p);
                            let _ = DeleteObject(brush);
                            let _ = DeleteObject(pen);
                        }

                        let text_color = if active || hovered || i == 7 {
                            COLORREF(0x00FFFFFF)
                        } else {
                            COLORREF(0x00D8DEE9)
                        };
                        SetTextColor(hdc, text_color);
                        let mut rc = RECT { left, top, right, bottom };
                        let mut wide: Vec<u16> = label.encode_utf16().collect();
                        DrawTextW(hdc, &mut wide, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    }
                    SelectObject(hdc, old_font);
                    let _ = DeleteObject(font);
                    let _ = EndPaint(hwnd, &ps);
                    return LRESULT(0);
                }
                WM_LBUTTONDOWN => {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let slot = (x / (BAR_W / BAR_SLOTS)).clamp(0, BAR_SLOTS - 1);
                    match slot {
                        0 => {
                            st.bar_pinned = !st.bar_pinned;
                        }
                        1 => {
                            let next = !HOOK_CAPTURE.load(Ordering::Relaxed);
                            HOOK_CAPTURE.store(next, Ordering::Relaxed);
                            st.capture_keys.store(next, Ordering::Relaxed);
                        }
                        2 => {
                            let next = !st.audio_enabled.load(Ordering::Relaxed);
                            st.audio_enabled.store(next, Ordering::Relaxed);
                        }
                        3 => {
                            let next = !st.screen_off.load(Ordering::Relaxed);
                            st.screen_off.store(next, Ordering::Relaxed);
                            if let Ok(mut s) = st.ctrl.lock() {
                                let _ = write_frame(&mut *s, MSG_SCREEN_POWER, &[if next { 0 } else { 1 }]);
                            }
                        }
                        4 => {
                            st.screenshot_req.store(true, Ordering::Relaxed);
                        }
                        5 => {
                            let _ = ShowWindow(st.main_hwnd, SW_MINIMIZE);
                        }
                        6 => {
                            toggle_fullscreen(st.main_hwnd, st);
                        }
                        7 => {
                            st.stop.store(true, Ordering::Relaxed);
                            if let Ok(mut s) = st.ctrl.lock() {
                                let _ = write_frame(&mut *s, MSG_BYE, &[]);
                                let _ = s.shutdown(std::net::Shutdown::Both);
                            }
                        }
                        _ => {}
                    }
                    let _ = InvalidateRect(hwnd, None, true);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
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
                    // Hide Windows cursor over DeX canvas so only the native Samsung DeX cursor shows.
                    if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                        SetCursor(None);
                        return LRESULT(1);
                    }
                }
                WM_CLOSE | WM_DESTROY => {
                    st.stop.store(true, Ordering::Relaxed);
                    if let Ok(mut s) = st.ctrl.lock() {
                        let _ = write_frame(&mut *s, MSG_BYE, &[]);
                        let _ = s.shutdown(std::net::Shutdown::Both);
                    }
                }
                WM_MOUSEMOVE => {
                    let (x, y) = map_coords(hwnd, lparam, st.width, st.height);
                    let payload = encode_mouse_move(x, y, st.buttons);
                    if let Ok(mut s) = st.ctrl.lock() {
                        let _ = write_frame(&mut *s, MSG_MOUSE_MOVE, &payload);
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
                    let (x, y) = map_coords(hwnd, lparam, st.width, st.height);
                    let payload = encode_mouse_button(down, btn, x, y);
                    if let Ok(mut s) = st.ctrl.lock() {
                        let _ = write_frame(&mut *s, MSG_MOUSE_BUTTON, &payload);
                    }
                }
                WM_MOUSEWHEEL => {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                    let (x, y) = map_coords(hwnd, lparam, st.width, st.height);
                    let payload = encode_mouse_scroll(x, y, 0, delta);
                    if let Ok(mut s) = st.ctrl.lock() {
                        let _ = write_frame(&mut *s, MSG_MOUSE_SCROLL, &payload);
                    }
                }
                WM_KEYDOWN | WM_KEYUP => {
                    let vk = wparam.0 as u32;
                    if msg == WM_KEYDOWN && vk == 0x7A {
                        toggle_fullscreen(hwnd, st);
                        return LRESULT(0);
                    }
                    let kc = vk_to_android_keycode(vk);
                    if kc != 0 {
                        let action = if msg == WM_KEYDOWN { 1 } else { 0 };
                        let meta = current_metastate();
                        let payload = encode_key_event(action, kc, meta, 0);
                        if let Ok(mut s) = st.ctrl.lock() {
                            let _ = write_frame(&mut *s, MSG_KEY_EVENT, &payload);
                        }
                    }
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}
