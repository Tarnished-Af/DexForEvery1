use crate::audio::spawn_audio_thread;
use crate::clipboard;
use crate::crypto::{handshake_client, StreamCipher, NONCE_CTRL_C2S, NONCE_CTRL_S2C};
use crate::protocol::{
    decode_frame_bytes, decode_hex_16, encode_frame_bytes, HelloMsg, WelcomeMsg, MSG_BYE,
    MSG_CLIPBOARD_SET, MSG_FILE_ACK, MSG_HELLO, MSG_PING, MSG_PONG, MSG_REQUEST_KEYFRAME,
    MSG_SCREEN_POWER, MSG_WELCOME, PROTOCOL_VERSION, ROLE_AUD0, ROLE_CTRL, ROLE_VID0,
};
use crate::tokens::TokenStore;
use crate::video_d3d11::{set_hook_capture, spawn_video_session, TopBarControls, VideoSessionParams};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

/// Thread-safe encrypted CTRL writer (keeps the AES-256-GCM send sequence strictly ordered).
pub struct CtrlWriter {
    stream: TcpStream,
    cipher: StreamCipher,
}

impl CtrlWriter {
    pub fn new(stream: TcpStream, key: &[u8; 32]) -> Self {
        Self {
            stream,
            cipher: StreamCipher::new(key, NONCE_CTRL_C2S),
        }
    }

    pub fn send(&mut self, msg_type: u8, payload: &[u8]) -> io::Result<()> {
        let plain = encode_frame_bytes(msg_type, payload);
        self.cipher.write_encrypted(&mut self.stream, &plain)
    }

    pub fn shutdown(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectConfig {
    pub host: String,
    pub port: u16,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub fps: u32,
    pub codec: String,
    pub bitrate_mbps: u32,
    pub audio: bool,
    pub screen_off: bool,
    pub fullscreen: bool,
    pub pin: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionState {
    pub connected: bool,
    pub host: String,
    pub port: u16,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: String,
    pub audio_active: bool,
    pub screen_off: bool,
    pub rtt_ms: f32,
    pub decoded_fps: f32,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            connected: false,
            host: String::new(),
            port: 27183,
            width: 1920,
            height: 1080,
            fps: 60,
            codec: "h265".into(),
            audio_active: false,
            screen_off: false,
            rtt_ms: 0.0,
            decoded_fps: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectResult {
    pub status: String,
    pub message: String,
}

pub struct ActiveSession {
    pub stop: Arc<AtomicBool>,
    pub ctrl_writer: Arc<Mutex<CtrlWriter>>,
    pub audio_enabled: Arc<AtomicBool>,
    pub screen_off: Arc<AtomicBool>,
    pub topbar: Arc<TopBarControls>,
    pub state: Arc<Mutex<SessionState>>,
}

pub struct SessionManager {
    pub active: Mutex<Option<ActiveSession>>,
    pub tokens: Mutex<TokenStore>,
}

impl SessionManager {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
            tokens: Mutex::new(TokenStore::load()),
        }
    }

    pub fn get_state(&self) -> SessionState {
        let guard = self.active.lock().unwrap();
        match &*guard {
            Some(a) => a.state.lock().unwrap().clone(),
            None => SessionState::default(),
        }
    }

    pub fn disconnect(&self) {
        let active = self.active.lock().unwrap().take();
        if let Some(a) = active {
            a.stop.store(true, Ordering::Relaxed);
            if let Ok(mut w) = a.ctrl_writer.lock() {
                let _ = w.send(MSG_BYE, &[]);
                w.shutdown();
            }
        }
    }

    pub fn set_screen_off(&self, off: bool) {
        if let Some(a) = self.active.lock().unwrap().as_ref() {
            if let Ok(mut w) = a.ctrl_writer.lock() {
                let _ = w.send(MSG_SCREEN_POWER, &[if off { 0 } else { 1 }]);
            }
            a.state.lock().unwrap().screen_off = off;
        }
    }

    pub fn set_audio_enabled(&self, enabled: bool) {
        if let Some(a) = self.active.lock().unwrap().as_ref() {
            a.audio_enabled.store(enabled, Ordering::Relaxed);
            a.state.lock().unwrap().audio_active = enabled;
        }
    }

    pub fn request_keyframe(&self) {
        if let Some(a) = self.active.lock().unwrap().as_ref() {
            if let Ok(mut w) = a.ctrl_writer.lock() {
                let _ = w.send(MSG_REQUEST_KEYFRAME, &[]);
            }
        }
    }

    pub fn clear_tokens(&self) {
        self.tokens.lock().unwrap().clear_all();
    }

    pub fn topbar_action(&self, action: &str) {
        match action {
            "disconnect" => {
                self.disconnect();
                return;
            }
            _ => {}
        }
        if let Some(a) = self.active.lock().unwrap().as_ref() {
            match action {
                "pin" => {
                    let prev = a.topbar.pinned.load(Ordering::Relaxed);
                    a.topbar.pinned.store(!prev, Ordering::Relaxed);
                    a.topbar.focus_main_req.store(true, Ordering::Relaxed);
                }
                "keys" => {
                    let prev = a.topbar.keys_captured.load(Ordering::Relaxed);
                    let next = !prev;
                    a.topbar.keys_captured.store(next, Ordering::Relaxed);
                    set_hook_capture(next);
                    a.topbar.focus_main_req.store(true, Ordering::Relaxed);
                }
                "audio" => {
                    let prev = a.audio_enabled.load(Ordering::Relaxed);
                    a.audio_enabled.store(!prev, Ordering::Relaxed);
                    a.state.lock().unwrap().audio_active = !prev;
                    a.topbar.focus_main_req.store(true, Ordering::Relaxed);
                }
                "screen" => {
                    let prev = a.screen_off.load(Ordering::Relaxed);
                    let next = !prev;
                    a.screen_off.store(next, Ordering::Relaxed);
                    if let Ok(mut w) = a.ctrl_writer.lock() {
                        let _ = w.send(MSG_SCREEN_POWER, &[if next { 0 } else { 1 }]);
                    }
                    a.state.lock().unwrap().screen_off = next;
                    a.topbar.focus_main_req.store(true, Ordering::Relaxed);
                }
                "shot" => {
                    a.topbar.screenshot_req.store(true, Ordering::Relaxed);
                }
                "minimize" => {
                    a.topbar.minimize_req.store(true, Ordering::Relaxed);
                }
                "fullscreen" => {
                    a.topbar.fullscreen_toggle_req.store(true, Ordering::Relaxed);
                }
                _ => {}
            }
        }
    }

    pub fn connect(&self, app: AppHandle, cfg: ConnectConfig) -> ConnectResult {
        self.disconnect();

        let addr = format!("{}:{}", cfg.host, cfg.port);
        let mut ctrl = match TcpStream::connect(&addr) {
            Ok(s) => s,
            Err(e) => {
                return ConnectResult {
                    status: "error".into(),
                    message: format!("Could not reach {addr}: {e}"),
                }
            }
        };
        let _ = ctrl.set_nodelay(true);
        let _ = ctrl.set_read_timeout(Some(Duration::from_secs(10)));
        if ctrl.write_all(ROLE_CTRL).is_err() {
            return ConnectResult {
                status: "error".into(),
                message: "Failed to write CTRL header".into(),
            };
        }

        // End-to-end ECDH P-256 handshake before sending any PIN, token, or media.
        let keys = match handshake_client(&mut ctrl) {
            Ok(k) => k,
            Err(e) => {
                return ConnectResult {
                    status: "error".into(),
                    message: format!("Encrypted handshake failed: {e}"),
                }
            }
        };

        let mut ctrl_reader = match ctrl.try_clone() {
            Ok(s) => s,
            Err(e) => {
                return ConnectResult {
                    status: "error".into(),
                    message: format!("Failed to clone CTRL socket: {e}"),
                }
            }
        };
        let mut writer = CtrlWriter::new(ctrl, &keys.c2s_key);
        let mut recv_cipher = StreamCipher::new(&keys.s2c_key, NONCE_CTRL_S2C);

        let (client_id, saved_token) = {
            let t = self.tokens.lock().unwrap();
            (t.client_id.clone(), t.get(&cfg.host))
        };

        let hello = HelloMsg {
            protocol_version: PROTOCOL_VERSION,
            client_name: "DexForEvery1-Win",
            client_version: env!("CARGO_PKG_VERSION"),
            client_id: &client_id,
            token: &saved_token,
            pin: cfg.pin.as_deref().unwrap_or(""),
            width: cfg.width,
            height: cfg.height,
            dpi: cfg.dpi,
            fps: cfg.fps,
            codec: &cfg.codec,
            bitrate: cfg.bitrate_mbps.saturating_mul(1_000_000),
            audio: cfg.audio,
        };
        let hello_bytes = serde_json::to_vec(&hello).unwrap();
        if writer.send(MSG_HELLO, &hello_bytes).is_err() {
            return ConnectResult {
                status: "error".into(),
                message: "Failed to send encrypted HELLO".into(),
            };
        }

        let (mtype, payload) = match recv_cipher
            .read_encrypted(&mut ctrl_reader)
            .and_then(|raw| decode_frame_bytes(&raw))
        {
            Ok(v) => v,
            Err(e) => {
                return ConnectResult {
                    status: "error".into(),
                    message: format!("Encrypted handshake failed: {e}"),
                }
            }
        };
        if mtype != MSG_WELCOME {
            return ConnectResult {
                status: "error".into(),
                message: format!("Unexpected response type {mtype}"),
            };
        }
        let welcome: WelcomeMsg = match serde_json::from_slice(&payload) {
            Ok(w) => w,
            Err(e) => {
                return ConnectResult {
                    status: "error".into(),
                    message: format!("Invalid WELCOME JSON: {e}"),
                }
            }
        };

        if welcome.status != "ok" {
            return ConnectResult {
                status: welcome.status,
                message: welcome.message,
            };
        }

        if !welcome.token.is_empty() {
            self.tokens.lock().unwrap().set(&cfg.host, welcome.token.clone());
        }

        let sid = match decode_hex_16(&welcome.session_id) {
            Some(s) => s,
            None => {
                return ConnectResult {
                    status: "error".into(),
                    message: "Invalid session_id from phone".into(),
                }
            }
        };

        let mut vid = match TcpStream::connect(&addr) {
            Ok(s) => s,
            Err(e) => {
                return ConnectResult {
                    status: "error".into(),
                    message: format!("Failed to open VID0: {e}"),
                }
            }
        };
        let _ = vid.set_nodelay(true);
        if vid.write_all(ROLE_VID0).is_err() || vid.write_all(&sid).is_err() {
            return ConnectResult {
                status: "error".into(),
                message: "Failed to register VID0".into(),
            };
        }

        let aud_sock = if welcome.audio {
            match TcpStream::connect(&addr) {
                Ok(mut a) => {
                    let _ = a.set_nodelay(true);
                    if a.write_all(ROLE_AUD0).is_ok() && a.write_all(&sid).is_ok() {
                        Some(a)
                    } else {
                        None
                    }
                }
                Err(_) => None,
            }
        } else {
            None
        };

        let _ = ctrl_reader.set_read_timeout(Some(Duration::from_secs(10)));
        if cfg.screen_off {
            let _ = writer.send(MSG_SCREEN_POWER, &[0]);
        }

        let stop = Arc::new(AtomicBool::new(false));
        let ctrl_writer = Arc::new(Mutex::new(writer));
        let audio_enabled = Arc::new(AtomicBool::new(aud_sock.is_some()));
        let screen_off_flag = Arc::new(AtomicBool::new(cfg.screen_off));
        let decoded_fps_x10 = Arc::new(AtomicU32::new(0));
        let rtt_x10 = Arc::new(AtomicU32::new(0));
        let topbar = Arc::new(TopBarControls::new(cfg.fullscreen));
        let state = Arc::new(Mutex::new(SessionState {
            connected: true,
            host: cfg.host.clone(),
            port: cfg.port,
            width: welcome.width,
            height: welcome.height,
            fps: welcome.fps,
            codec: welcome.codec.clone(),
            audio_active: aud_sock.is_some(),
            screen_off: cfg.screen_off,
            rtt_ms: 0.0,
            decoded_fps: 0.0,
        }));

        let _ = app.emit("dex4e1://session", state.lock().unwrap().clone());

        let _vid_handle = spawn_video_session(
            vid,
            VideoSessionParams {
                app: app.clone(),
                width: welcome.width,
                height: welcome.height,
                codec: welcome.codec,
                fullscreen: cfg.fullscreen,
                media_key: keys.media_key,
                ctrl_writer: ctrl_writer.clone(),
                stop: stop.clone(),
                decoded_fps_x10: decoded_fps_x10.clone(),
                rtt_x10: rtt_x10.clone(),
                audio_enabled: audio_enabled.clone(),
                screen_off: screen_off_flag.clone(),
                topbar: topbar.clone(),
            },
        );

        if let Some(a) = aud_sock {
            let _aud_handle = spawn_audio_thread(a, keys.media_key, stop.clone(), audio_enabled.clone());
        }

        // Windows -> Phone clipboard watcher thread
        let stop_clip = stop.clone();
        let writer_clip = ctrl_writer.clone();
        let last_clip_sent = Arc::new(Mutex::new(String::new()));
        let last_clip_recv = last_clip_sent.clone();
        std::thread::spawn(move || {
            let mut last_seq = clipboard::sequence_number();
            while !stop_clip.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(400));
                let seq = clipboard::sequence_number();
                if seq != last_seq {
                    last_seq = seq;
                    if let Some(text) = clipboard::get_text() {
                        if !text.is_empty() {
                            let mut guard = last_clip_sent.lock().unwrap();
                            if *guard != text {
                                *guard = text.clone();
                                drop(guard);
                                if let Ok(mut w) = writer_clip.lock() {
                                    let _ = w.send(MSG_CLIPBOARD_SET, text.as_bytes());
                                }
                            }
                        }
                    }
                }
            }
        });

        // Encrypted PING/PONG RTT + phone->PC clipboard + file ACK loop
        let stop_ping = stop.clone();
        let writer_ping = ctrl_writer.clone();
        let state_ping = state.clone();
        let fps_ping = decoded_fps_x10.clone();
        let rtt_ping = rtt_x10.clone();
        let audio_ping = audio_enabled.clone();
        let screen_ping = screen_off_flag.clone();
        let app_ping = app.clone();
        std::thread::spawn(move || {
            let origin = Instant::now();
            while !stop_ping.load(Ordering::Relaxed) {
                let sent_us = origin.elapsed().as_micros() as i64;
                if let Ok(mut w) = writer_ping.lock() {
                    if w.send(MSG_PING, &sent_us.to_be_bytes()).is_err() {
                        break;
                    }
                }
                loop {
                    let frame = recv_cipher
                        .read_encrypted(&mut ctrl_reader)
                        .and_then(|raw| decode_frame_bytes(&raw));
                    match frame {
                        Ok((MSG_PONG, data)) if data.len() == 8 => {
                            let echoed = i64::from_be_bytes(data.try_into().unwrap());
                            let rtt = (origin.elapsed().as_micros() as i64 - echoed) as f32 / 1000.0;
                            let rtt_clamped = rtt.max(0.0);
                            rtt_ping.store((rtt_clamped * 10.0) as u32, Ordering::Relaxed);
                            let mut st = state_ping.lock().unwrap();
                            st.rtt_ms = rtt_clamped;
                            st.decoded_fps = fps_ping.load(Ordering::Relaxed) as f32 / 10.0;
                            st.audio_active = audio_ping.load(Ordering::Relaxed);
                            st.screen_off = screen_ping.load(Ordering::Relaxed);
                            let _ = app_ping.emit("dex4e1://session", st.clone());
                            break;
                        }
                        Ok((MSG_CLIPBOARD_SET, data)) => {
                            if let Ok(text) = String::from_utf8(data) {
                                if !text.is_empty() {
                                    *last_clip_recv.lock().unwrap() = text.clone();
                                    clipboard::set_text(&text);
                                }
                            }
                        }
                        Ok((MSG_FILE_ACK, _)) => {}
                        Ok((MSG_BYE, _)) => {
                            stop_ping.store(true, Ordering::Relaxed);
                            break;
                        }
                        Ok(_) => {}
                        Err(_) => {
                            stop_ping.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            stop_ping.store(true, Ordering::Relaxed);
            let mut st = state_ping.lock().unwrap();
            st.connected = false;
            let _ = app_ping.emit("dex4e1://session", st.clone());
        });

        *self.active.lock().unwrap() = Some(ActiveSession {
            stop,
            ctrl_writer,
            audio_enabled,
            screen_off: screen_off_flag,
            topbar,
            state,
        });

        ConnectResult {
            status: "ok".into(),
            message: String::new(),
        }
    }
}
