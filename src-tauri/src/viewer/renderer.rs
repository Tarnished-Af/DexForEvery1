use crate::protocol::{MSG_FILE_BEGIN, MSG_FILE_CHUNK, MSG_FILE_END};
use crate::session::CtrlSender;
use std::fs::{self, File};
use std::io::{BufWriter, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub const ZERO: Self = Self {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    };

    pub fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(&self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

/// Computes an exact aspect-preserving letterbox rectangle for `video_w x video_h`
/// centered inside `client_w x client_h` (black bars, zero stretching).
pub fn compute_video_rect(client_w: u32, client_h: u32, video_w: u32, video_h: u32) -> RectF {
    if client_w == 0 || client_h == 0 || video_w == 0 || video_h == 0 {
        return RectF::ZERO;
    }
    let cw = client_w as f32;
    let ch = client_h as f32;
    let vw = video_w as f32;
    let vh = video_h as f32;
    let scale = (cw / vw).min(ch / vh);
    let rw = (vw * scale).clamp(1.0, cw);
    let rh = (vh * scale).clamp(1.0, ch);
    let left = ((cw - rw) * 0.5).floor();
    let top = ((ch - rh) * 0.5).floor();
    RectF::new(left, top, left + rw, top + rh)
}

/// Reusable 2-slot double-buffered BGRA frame exchange between the FFmpeg decode thread
/// and the render loop. Buffer 1 stays in the decoder; Buffer 2 lives inside `shared`.
/// Swapping the two `Vec<u8>` headers on each decoded frame avoids any per-frame heap allocation.
pub struct FrameDoubleBuffer {
    pub width: u32,
    pub height: u32,
    shared: Mutex<SharedFrameSlot>,
}

struct SharedFrameSlot {
    buf: Vec<u8>,
    dirty: bool,
    has_frame: bool,
}

impl FrameDoubleBuffer {
    pub fn new(width: u32, height: u32) -> (Arc<Self>, Vec<u8>) {
        let len = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        let shared = Arc::new(Self {
            width,
            height,
            shared: Mutex::new(SharedFrameSlot {
                buf: vec![0u8; len],
                dirty: false,
                has_frame: false,
            }),
        });
        let decode_buf = vec![0u8; len];
        (shared, decode_buf)
    }

    /// Publishes a newly decoded frame by swapping buffers in O(1) without allocating.
    pub fn publish(&self, decode_buf: &mut Vec<u8>) {
        if let Ok(mut guard) = self.shared.lock() {
            std::mem::swap(decode_buf, &mut guard.buf);
            guard.dirty = true;
            guard.has_frame = true;
        }
    }

    /// Invokes `f` with the latest BGRA bytes if a new frame has arrived since the last upload.
    pub fn consume_if_dirty<F: FnOnce(&[u8])>(&self, f: F) -> bool {
        if let Ok(mut guard) = self.shared.lock() {
            if guard.dirty {
                guard.dirty = false;
                f(&guard.buf);
                return true;
            }
        }
        false
    }

    /// Copies the latest frame (if any) for asynchronous PNG screenshot encoding.
    pub fn clone_latest_frame(&self) -> Option<(u32, u32, Vec<u8>)> {
        let guard = self.shared.lock().ok()?;
        if !guard.has_frame {
            return None;
        }
        Some((self.width, self.height, guard.buf.clone()))
    }
}

/// Saves the latest BGRA frame to `Pictures/DexForEvery1/dex_<ts>.png` on a background thread.
/// Returns `true` if a frame was available and queued for saving.
pub fn spawn_screenshot_save(frames: &FrameDoubleBuffer) -> bool {
    let Some((width, height, mut bgra)) = frames.clone_latest_frame() else {
        return false;
    };
    std::thread::spawn(move || {
        let mut dir = dirs::picture_dir().unwrap_or_else(|| PathBuf::from("."));
        dir.push("DexForEvery1");
        let _ = fs::create_dir_all(&dir);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("dex_{ts}.png"));
        let Ok(file) = File::create(path) else {
            return;
        };
        let w = BufWriter::new(file);
        let mut enc = png::Encoder::new(w, width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let Ok(mut writer) = enc.write_header() else {
            return;
        };
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        let _ = writer.write_image_data(&bgra);
    });
    true
}

/// Streams dropped files to the phone in 256 KiB chunks over the reliable CTRL channel.
pub fn spawn_send_dropped_files(
    paths: Vec<PathBuf>,
    ctrl_tx: CtrlSender,
    stop: Arc<AtomicBool>,
) {
    if paths.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let mut chunk = vec![0u8; 256 * 1024];
        for path in paths {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(mut f) = File::open(&path) else {
                continue;
            };
            let header = serde_json::json!({ "name": name, "size": meta.len() }).to_string();
            if !ctrl_tx.send_reliable(MSG_FILE_BEGIN, header.into_bytes()) {
                break;
            }
            let mut ok = true;
            while !stop.load(Ordering::Relaxed) {
                match f.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        if !ctrl_tx.send_reliable(MSG_FILE_CHUNK, chunk[..n].to_vec()) {
                            ok = false;
                            break;
                        }
                    }
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && !stop.load(Ordering::Relaxed) {
                let _ = ctrl_tx.send_reliable(MSG_FILE_END, Vec::new());
            }
        }
    });
}

#[cfg(windows)]
pub mod win {
    use super::{compute_video_rect, RectF};
    use crate::viewer::hud::win::HudRenderer;
    use crate::viewer::hud::{HudState, HudView};
    use std::ffi::c_void;
    use windows::core::Interface;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
        D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
        D2D1_FACTORY_TYPE_SINGLE_THREADED, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext,
        ID2D1Factory1, ID2D1RenderTarget, ID2D1SolidColorBrush,
    };
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_SDK_VERSION,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_SCALING_STRETCH,
        DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    pub struct D2DRenderer {
        _d3d_device: ID3D11Device,
        d3d_ctx: ID3D11DeviceContext,
        swap_chain: IDXGISwapChain1,
        _d2d_factory: ID2D1Factory1,
        _d2d_device: ID2D1Device,
        d2d_ctx: ID2D1DeviceContext,
        pub dwrite_factory: IDWriteFactory,
        target_bitmap: Option<ID2D1Bitmap1>,
        frame_bitmap: ID2D1Bitmap1,
        brush: ID2D1SolidColorBrush,
        video_w: u32,
        video_h: u32,
        client_w: u32,
        client_h: u32,
        video_rect: RectF,
        has_frame: bool,
    }

    impl D2DRenderer {
        pub unsafe fn create(hwnd: HWND, video_w: u32, video_h: u32) -> Option<Self> {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let client_w = (rc.right - rc.left).max(1) as u32;
            let client_h = (rc.bottom - rc.top).max(1) as u32;

            let mut d3d_device = None;
            let mut d3d_ctx = None;
            let levels = [D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                Some(&mut d3d_ctx),
            )
            .ok()?;
            let d3d_device = d3d_device?;
            let d3d_ctx = d3d_ctx?;

            let dxgi_dev: IDXGIDevice = d3d_device.cast().ok()?;
            let adapter = dxgi_dev.GetAdapter().ok()?;
            let factory: IDXGIFactory2 = adapter.GetParent().ok()?;

            let swap_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: client_w,
                Height: client_h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let swap_chain = factory
                .CreateSwapChainForHwnd(&d3d_device, hwnd, &swap_desc, None, None)
                .ok()?;

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_dev).ok()?;
            let d2d_ctx = d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .ok()?;
            let dwrite_factory: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;

            let target_bitmap = Self::bind_backbuffer(&d2d_ctx, &swap_chain)?;

            let frame_props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                ..Default::default()
            };
            let frame_bitmap = d2d_ctx
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: video_w.max(1),
                        height: video_h.max(1),
                    },
                    None,
                    0,
                    &frame_props,
                )
                .ok()?;

            let white = D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            };
            let brush = d2d_ctx.CreateSolidColorBrush(&white, None).ok()?;
            let video_rect = compute_video_rect(client_w, client_h, video_w, video_h);

            Some(Self {
                _d3d_device: d3d_device,
                d3d_ctx,
                swap_chain,
                _d2d_factory: d2d_factory,
                _d2d_device: d2d_device,
                d2d_ctx,
                dwrite_factory,
                target_bitmap: Some(target_bitmap),
                frame_bitmap,
                brush,
                video_w,
                video_h,
                client_w,
                client_h,
                video_rect,
                has_frame: false,
            })
        }

        unsafe fn bind_backbuffer(
            d2d_ctx: &ID2D1DeviceContext,
            swap_chain: &IDXGISwapChain1,
        ) -> Option<ID2D1Bitmap1> {
            let surface: IDXGISurface = swap_chain.GetBuffer(0).ok()?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bmp = d2d_ctx
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                .ok()?;
            d2d_ctx.SetTarget(&bmp);
            Some(bmp)
        }

        pub fn video_rect(&self) -> RectF {
            self.video_rect
        }

        /// Releases the D2D target bitmap ref to the DXGI backbuffer, resizes swapchain buffers,
        /// and recreates the target bitmap and aspect-preserving letterbox rect.
        pub unsafe fn resize(&mut self, new_w: u32, new_h: u32) {
            if new_w == 0 || new_h == 0 || (new_w == self.client_w && new_h == self.client_h) {
                return;
            }
            // Drop every COM reference to the backbuffer before ResizeBuffers.
            self.d2d_ctx.SetTarget(None);
            self.target_bitmap = None;
            self.d3d_ctx.Flush();

            if self
                .swap_chain
                .ResizeBuffers(0, new_w, new_h, DXGI_FORMAT_UNKNOWN, Default::default())
                .is_ok()
            {
                self.target_bitmap = Self::bind_backbuffer(&self.d2d_ctx, &self.swap_chain);
                self.client_w = new_w;
                self.client_h = new_h;
                self.video_rect = compute_video_rect(new_w, new_h, self.video_w, self.video_h);
            } else {
                // Restore previous target if ResizeBuffers failed transiently.
                self.target_bitmap = Self::bind_backbuffer(&self.d2d_ctx, &self.swap_chain);
            }
        }

        /// Updates the single reusable `ID2D1Bitmap1` in-place from BGRA frame bytes.
        pub unsafe fn upload_frame(&mut self, bgra: &[u8]) {
            let expected = (self.video_w as usize)
                .saturating_mul(self.video_h as usize)
                .saturating_mul(4);
            if bgra.len() < expected {
                return;
            }
            if self
                .frame_bitmap
                .CopyFromMemory(None, bgra.as_ptr() as *const c_void, self.video_w * 4)
                .is_ok()
            {
                self.has_frame = true;
            }
        }

        /// Renders the letterboxed DeX frame and optional in-window Fluent Pill HUD
        /// in a single Direct2D BeginDraw/EndDraw pass.
        pub unsafe fn render(&self, hud: &HudState, hud_renderer: &HudRenderer, view: &HudView) {
            if self.target_bitmap.is_none() {
                return;
            }
            self.d2d_ctx.BeginDraw();
            let black = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            };
            self.d2d_ctx.Clear(Some(&black));

            if self.has_frame {
                let dst = D2D_RECT_F {
                    left: self.video_rect.left,
                    top: self.video_rect.top,
                    right: self.video_rect.right,
                    bottom: self.video_rect.bottom,
                };
                let src = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: self.video_w as f32,
                    bottom: self.video_h as f32,
                };
                let rt: &ID2D1RenderTarget = &self.d2d_ctx;
                rt.DrawBitmap(
                    &self.frame_bitmap,
                    Some(&dst),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    Some(&src),
                );
            }

            if hud.visible {
                hud_renderer.draw(&self.d2d_ctx, &self.brush, hud, view);
            }

            let _ = self.d2d_ctx.EndDraw(None, None);
            let _ = self.swap_chain.Present(0, Default::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_16_9_in_ultrawide() {
        let r = compute_video_rect(2560, 1080, 1920, 1080);
        assert_eq!(r.left, 320.0);
        assert_eq!(r.top, 0.0);
        assert_eq!(r.width(), 1920.0);
        assert_eq!(r.height(), 1080.0);
    }

    #[test]
    fn letterbox_16_9_in_tall_window() {
        let r = compute_video_rect(1000, 1000, 1920, 1080);
        assert_eq!(r.left, 0.0);
        assert_eq!(r.width(), 1000.0);
        assert!((r.height() - 562.5).abs() < 0.01);
        assert!((r.top - 218.0).abs() <= 1.0);
    }

    #[test]
    fn double_buffer_reuses_two_slots_without_allocating() {
        let (frames, mut dec_buf) = FrameDoubleBuffer::new(4, 4);
        let p1 = dec_buf.as_ptr();
        dec_buf[0] = 42;
        frames.publish(&mut dec_buf);
        let p2 = dec_buf.as_ptr();
        assert_ne!(p1, p2);

        let mut seen = 0u8;
        assert!(frames.consume_if_dirty(|b| seen = b[0]));
        assert_eq!(seen, 42);
        assert!(!frames.consume_if_dirty(|_| {}));

        dec_buf[0] = 99;
        frames.publish(&mut dec_buf);
        // Swapped back to the original allocation.
        assert_eq!(dec_buf.as_ptr(), p1);
    }
}
