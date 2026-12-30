use std::sync::atomic::{AtomicU32, Ordering};

// Configurable release keybind: default ScrollLock (0x91), mods bitmask: 1=Ctrl, 2=Alt, 4=Shift.
static RELEASE_VK: AtomicU32 = AtomicU32::new(0x91);
static RELEASE_MODS: AtomicU32 = AtomicU32::new(0);

pub fn set_release_keybind(vk: u32, mods: u32) {
    if vk != 0 {
        RELEASE_VK.store(vk, Ordering::Relaxed);
        RELEASE_MODS.store(mods & 0x7, Ordering::Relaxed);
    }
}

pub fn get_release_keybind() -> (u32, u32) {
    (
        RELEASE_VK.load(Ordering::Relaxed),
        RELEASE_MODS.load(Ordering::Relaxed),
    )
}

pub fn vk_mod_bit(vk: u32) -> u32 {
    match vk {
        0x11 | 0xA2 => 0x01, // LCtrl
        0xA3 => 0x02,        // RCtrl
        0x10 | 0xA0 => 0x04, // LShift
        0xA1 => 0x08,        // RShift
        0x12 | 0xA4 => 0x10, // LAlt
        0xA5 => 0x20,        // RAlt
        0x5B => 0x40,        // LWin
        0x5C => 0x80,        // RWin
        _ => 0,
    }
}

pub fn mod_bits_to_android_meta(bits: u32) -> u32 {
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

pub fn vk_to_android_keycode(vk: u32) -> u32 {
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

#[cfg(windows)]
pub mod win {
    use super::{
        get_release_keybind, mod_bits_to_android_meta, vk_mod_bit, vk_to_android_keycode,
    };
    use crate::protocol::{
        encode_key_event, encode_mouse_button, encode_mouse_move, encode_mouse_scroll,
        MSG_KEY_EVENT, MSG_MOUSE_BUTTON, MSG_MOUSE_MOVE, MSG_MOUSE_SCROLL,
    };
    use crate::session::CtrlSender;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::{
        GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
        RAWINPUTDEVICE_FLAGS, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, ClipCursor, DispatchMessageW, GetClientRect, GetForegroundWindow,
        GetMessageW, PeekMessageW, PostMessageW, PostThreadMessageW, SetWindowsHookExW, ShowCursor,
        TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE,
        WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    /// Posted from the WH_KEYBOARD_LL thread to the viewer UI thread when Release Key or
    /// emergency Ctrl+Alt+Pause is pressed, so cursor unclip + ShowCursor(true) + HUD show
    /// all execute on the UI thread that owns the cursor display counter.
    pub const WM_APP_UNGRAB: u32 = WM_APP + 1;
    /// Posted when F11 is pressed while grabbed so fullscreen toggles cleanly on the UI thread.
    pub const WM_APP_TOGGLE_FULLSCREEN: u32 = WM_APP + 2;

    const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
    const HID_USAGE_GENERIC_MOUSE: u16 = 0x02;
    const MOUSE_MOVE_ABSOLUTE_FLAG: u16 = 0x01;
    const MOUSE_COALESCE_INTERVAL: Duration = Duration::from_millis(8); // ~125 Hz

    static HOOK_MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
    static HOOK_GRABBED: AtomicBool = AtomicBool::new(false);
    static HOOK_MOD_BITS: AtomicU32 = AtomicU32::new(0);
    static HOOK_KEY_TX: Mutex<Option<mpsc::SyncSender<[u8; 10]>>> = Mutex::new(None);

    /// Registers Win32 Raw Input mouse (`WM_INPUT`) on the viewer HWND.
    pub unsafe fn register_raw_mouse(hwnd: HWND) {
        let rid = RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_MOUSE,
            dwFlags: RAWINPUTDEVICE_FLAGS(0),
            hwndTarget: hwnd,
        };
        let _ = RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
    }

    /// Sends key-up events for any modifiers tracked as held by the low-level keyboard hook.
    pub fn release_held_modifiers() {
        let bits = HOOK_MOD_BITS.swap(0, Ordering::SeqCst);
        if bits == 0 {
            return;
        }
        const MOD_KEYS: [(u32, u32); 8] = [
            (0x01, 113), // LCtrl
            (0x02, 114), // RCtrl
            (0x04, 59),  // LShift
            (0x08, 60),  // RShift
            (0x10, 57),  // LAlt
            (0x20, 58),  // RAlt
            (0x40, 117), // LWin
            (0x80, 118), // RWin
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

    /// Owns the dedicated `WH_KEYBOARD_LL` message loop thread and non-blocking key sender thread.
    pub struct KeyboardHookGuard {
        hook_tid: u32,
        hook_thread: Option<std::thread::JoinHandle<()>>,
        key_thread: Option<std::thread::JoinHandle<()>>,
    }

    impl KeyboardHookGuard {
        pub fn install(hwnd: HWND, ctrl_tx: CtrlSender, stop: Arc<AtomicBool>) -> Self {
            let (key_tx, key_rx) = mpsc::sync_channel::<[u8; 10]>(256);
            let key_thread = std::thread::spawn(move || {
                while let Ok(payload) = key_rx.recv() {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let _ = ctrl_tx.send_reliable(MSG_KEY_EVENT, payload.to_vec());
                }
            });

            HOOK_MAIN_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
            HOOK_GRABBED.store(false, Ordering::SeqCst);
            HOOK_MOD_BITS.store(0, Ordering::SeqCst);
            if let Ok(mut guard) = HOOK_KEY_TX.lock() {
                *guard = Some(key_tx);
            }

            let (tid_tx, tid_rx) = mpsc::sync_channel::<u32>(1);
            let hook_thread = std::thread::spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                // Force creation of this thread's Win32 message queue before sharing `tid`
                // so a quick drop's PostThreadMessageW(WM_QUIT) can never be lost.
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let hmod = GetModuleHandleW(None).unwrap_or_default();
                let kb_hook: Option<HHOOK> =
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), hmod, 0).ok();
                let _ = tid_tx.send(tid);
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if let Some(h) = kb_hook {
                    let _ = UnhookWindowsHookEx(h);
                }
            });
            let hook_tid = tid_rx.recv().unwrap_or(0);

            Self {
                hook_tid,
                hook_thread: Some(hook_thread),
                key_thread: Some(key_thread),
            }
        }
    }

    impl Drop for KeyboardHookGuard {
        fn drop(&mut self) {
            HOOK_GRABBED.store(false, Ordering::SeqCst);
            release_held_modifiers();
            HOOK_MAIN_HWND.store(0, Ordering::SeqCst);
            if self.hook_tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(self.hook_tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(h) = self.hook_thread.take() {
                let _ = h.join();
            }
            if let Ok(mut guard) = HOOK_KEY_TX.lock() {
                *guard = None;
            }
            if let Some(h) = self.key_thread.take() {
                let _ = h.join();
            }
        }
    }

    unsafe extern "system" fn ll_keyboard_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let main_raw = HOOK_MAIN_HWND.load(Ordering::Relaxed);
        if code >= 0 && HOOK_GRABBED.load(Ordering::Relaxed) && main_raw != 0 {
            let main_hwnd = HWND(main_raw as *mut c_void);
            // Strictly capture only when grabbed AND our viewer window is the foreground window.
            if GetForegroundWindow() == main_hwnd {
                let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                let vk = kb.vkCode;
                let msg = wparam.0 as u32;
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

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
                    let meta = mod_bits_to_android_meta(bits);

                    // Configured Release Key (default ScrollLock 0x91) or emergency Ctrl+Alt+Pause (0x13).
                    let (rel_vk, rel_mods) = get_release_keybind();
                    let held_mods = (if (bits & 0x03) != 0 { 1 } else { 0 })
                        | (if (bits & 0x30) != 0 { 2 } else { 0 })
                        | (if (bits & 0x0C) != 0 { 4 } else { 0 });
                    let user_release = down
                        && rel_vk != 0
                        && vk == rel_vk
                        && (held_mods & rel_mods) == rel_mods;
                    let emergency_release =
                        down && vk == 0x13 && (bits & 0x03) != 0 && (bits & 0x30) != 0;

                    if user_release || emergency_release {
                        HOOK_GRABBED.store(false, Ordering::SeqCst);
                        release_held_modifiers();
                        let _ = PostMessageW(main_hwnd, WM_APP_UNGRAB, WPARAM(0), LPARAM(0));
                        return CallNextHookEx(None, code, wparam, lparam);
                    }

                    // F11 toggles fullscreen cleanly even while grabbed.
                    if down && vk == 0x7A {
                        let _ =
                            PostMessageW(main_hwnd, WM_APP_TOGGLE_FULLSCREEN, WPARAM(0), LPARAM(0));
                        return LRESULT(1);
                    }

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

    /// UI-thread input & explicit-grab state: balanced ShowCursor tracker, ClipCursor,
    /// Raw Input mouse delta accumulator (~125 Hz coalescing), and virtual pointer coordinates.
    pub struct InputState {
        pub grabbed: bool,
        cursor_hidden: bool,
        cursor_clipped: bool,
        buttons: u32,
        virt_x: i32,
        virt_y: i32,
        pending_dx: i32,
        pending_dy: i32,
        last_mouse_send: Instant,
    }

    impl InputState {
        pub fn new(video_w: u32, video_h: u32) -> Self {
            Self {
                grabbed: false,
                cursor_hidden: false,
                cursor_clipped: false,
                buttons: 0,
                virt_x: (video_w / 2) as i32,
                virt_y: (video_h / 2) as i32,
                pending_dx: 0,
                pending_dy: 0,
                last_mouse_send: Instant::now() - MOUSE_COALESCE_INTERVAL,
            }
        }

        pub unsafe fn enter_grab(&mut self, hwnd: HWND) {
            if self.grabbed {
                return;
            }
            self.clip_to_client(hwnd);
            if !self.cursor_hidden {
                ShowCursor(false);
                self.cursor_hidden = true;
            }
            self.pending_dx = 0;
            self.pending_dy = 0;
            self.grabbed = true;
            HOOK_GRABBED.store(true, Ordering::SeqCst);
        }

        pub unsafe fn exit_grab(&mut self) {
            self.grabbed = false;
            HOOK_GRABBED.store(false, Ordering::SeqCst);
            release_held_modifiers();
            if self.cursor_clipped {
                let _ = ClipCursor(None);
                self.cursor_clipped = false;
            }
            if self.cursor_hidden {
                ShowCursor(true);
                self.cursor_hidden = false;
            }
            self.pending_dx = 0;
            self.pending_dy = 0;
        }

        pub unsafe fn update_clip_if_grabbed(&mut self, hwnd: HWND) {
            if self.grabbed {
                self.clip_to_client(hwnd);
            }
        }

        unsafe fn clip_to_client(&mut self, hwnd: HWND) {
            let mut rc = RECT::default();
            if GetClientRect(hwnd, &mut rc).is_ok() {
                let mut tl = POINT {
                    x: rc.left,
                    y: rc.top,
                };
                let mut br = POINT {
                    x: rc.right,
                    y: rc.bottom,
                };
                let _ = ClientToScreen(hwnd, &mut tl);
                let _ = ClientToScreen(hwnd, &mut br);
                let screen_rc = RECT {
                    left: tl.x,
                    top: tl.y,
                    right: br.x,
                    bottom: br.y,
                };
                if ClipCursor(Some(&screen_rc)).is_ok() {
                    self.cursor_clipped = true;
                }
            }
        }

        /// Processes a `WM_INPUT` raw mouse packet when grabbed & foreground,
        /// accumulating relative `(lLastX, lLastY)` deltas without ever calling `SetCursorPos`.
        pub unsafe fn handle_raw_input(&mut self, hwnd: HWND, lparam: LPARAM, ctrl_tx: &CtrlSender) {
            if !self.grabbed || GetForegroundWindow() != hwnd {
                return;
            }
            let hraw = HRAWINPUT(lparam.0 as *mut c_void);
            let hdr_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
            let mut size: u32 = 0;
            let _ = GetRawInputData(hraw, RID_INPUT, None, &mut size, hdr_size);
            if size == 0 || (size as usize) > 128 {
                return;
            }
            let mut buf = [0u8; 128];
            let read = GetRawInputData(
                hraw,
                RID_INPUT,
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut size,
                hdr_size,
            );
            if read == u32::MAX || read < hdr_size {
                return;
            }
            let raw = &*(buf.as_ptr() as *const RAWINPUT);
            if raw.header.dwType != RIM_TYPEMOUSE.0 {
                return;
            }
            let mouse = raw.data.mouse;
            // Only accumulate relative mouse motion (ignore absolute touch/tablet packets).
            if (mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE_FLAG) != 0 {
                return;
            }
            if mouse.lLastX != 0 || mouse.lLastY != 0 {
                self.pending_dx = self.pending_dx.saturating_add(mouse.lLastX);
                self.pending_dy = self.pending_dy.saturating_add(mouse.lLastY);
                if self.last_mouse_send.elapsed() >= MOUSE_COALESCE_INTERVAL {
                    self.flush_mouse(ctrl_tx);
                }
            }
        }

        /// Flushes accumulated relative mouse deltas if the 125 Hz interval has elapsed.
        pub fn flush_mouse_if_due(&mut self, ctrl_tx: &CtrlSender) {
            if self.grabbed
                && (self.pending_dx != 0 || self.pending_dy != 0)
                && self.last_mouse_send.elapsed() >= MOUSE_COALESCE_INTERVAL
            {
                self.flush_mouse(ctrl_tx);
            }
        }

        /// Immediately flushes any pending relative mouse deltas via non-blocking `try_send_mouse`.
        pub fn flush_mouse(&mut self, ctrl_tx: &CtrlSender) {
            if self.pending_dx == 0 && self.pending_dy == 0 {
                return;
            }
            let dx = self.pending_dx;
            let dy = self.pending_dy;
            self.pending_dx = 0;
            self.pending_dy = 0;
            self.virt_x = self.virt_x.wrapping_add(dx);
            self.virt_y = self.virt_y.wrapping_add(dy);
            self.last_mouse_send = Instant::now();
            let payload = encode_mouse_move(self.virt_x, self.virt_y, self.buttons);
            let _ = ctrl_tx.try_send_mouse(MSG_MOUSE_MOVE, payload.to_vec());
        }

        pub fn send_mouse_button(&mut self, btn: u8, down: u8, ctrl_tx: &CtrlSender) {
            self.flush_mouse(ctrl_tx);
            if down == 1 {
                self.buttons |= 1 << (btn - 1);
            } else {
                self.buttons &= !(1 << (btn - 1));
            }
            let payload = encode_mouse_button(down, btn, self.virt_x, self.virt_y);
            let _ = ctrl_tx.send_reliable(MSG_MOUSE_BUTTON, payload.to_vec());
        }

        pub fn send_mouse_wheel(&mut self, delta: i16, ctrl_tx: &CtrlSender) {
            self.flush_mouse(ctrl_tx);
            let payload = encode_mouse_scroll(self.virt_x, self.virt_y, 0, delta);
            let _ = ctrl_tx.send_reliable(MSG_MOUSE_SCROLL, payload.to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_keybind_default_and_update() {
        set_release_keybind(0x91, 0);
        assert_eq!(get_release_keybind(), (0x91, 0));
        set_release_keybind(0x78, 0xFF);
        assert_eq!(get_release_keybind(), (0x78, 0x7));
        // Restore default
        set_release_keybind(0x91, 0);
    }

    #[test]
    fn android_keycode_and_meta_mapping() {
        assert_eq!(vk_to_android_keycode(0x41), 29); // 'A'
        assert_eq!(vk_to_android_keycode(0x5B), 117); // LWin
        assert_eq!(mod_bits_to_android_meta(vk_mod_bit(0xA2)), 4096 | 8192);
    }
}
