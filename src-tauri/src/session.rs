use crate::audio::spawn_audio_thread;
use crate::clipboard;
use crate::crypto::{handshake_client, StreamCipher, NONCE_CTRL_C2S, NONCE_CTRL_S2C};
use crate::protocol::{
    decode_frame_bytes, decode_hex_16, encode_frame_bytes, HelloMsg, WelcomeMsg, MSG_BYE,
    MSG_CLIPBOARD_SET, MSG_FILE_ACK, MSG_HELLO, MSG_PING, MSG_PONG, MSG_REQUEST_KEYFRAME,
    MSG_SCREEN_POWER, MSG_WELCOME, PROTOCOL_VERSION, ROLE_AUD0, ROLE_CTRL, ROLE_VID0,
};
use crate::tokens::TokenStore;
use crate::viewer::{spawn_viewer_session, ViewerHandle, ViewerParams};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const CTRL_CHANNEL_BOUND: usize = 256;

#[derive(Debug, Clone)]
pub struct CtrlPacket {
    pub msg_type: u8,
    pub payload: Vec<u8>,
}

/// Lock-free producer handle for the dedicated encrypted CTRL writer thread.
#[derive(Clone)]
pub struct CtrlSender {
    tx: mpsc::SyncSender<CtrlPacket>,
}

impl CtrlSender {
    /// Blocking send for reliable control messages (keys, buttons, scroll, file, screen, bye, ping).
    pub fn send_reliable(&self, msg_type: u8, payload: Vec<u8>) -> bool {
        self.tx.send(CtrlPacket { msg_type, payload }).is_ok()
    }

    /// Non-blocking send so high-rate mouse moves never stall the UI thread or block keys/ping.
    pub fn try_send_mouse(&self, msg_type: u8, payload: Vec<u8>) -> bool {
        self.tx.try_send(CtrlPacket { msg_type, payload }).is_ok()
    }

    fn try_send_bye(&self) -> Result<(), mpsc::TrySendError<CtrlPacket>> {
        self.tx.try_send(CtrlPacket {
            msg_type: MSG_BYE,
            payload: Vec::new(),
        })
    }
}

/// Encrypted CTRL writer owned exclusively by the handshake or the dedicated CTRL writer thread.
struct CtrlWriter {
    stream: TcpStream,
    cipher: StreamCipher,
}

impl CtrlWriter {
    fn new(stream: TcpStream, key: &[u8; 32]) -> Self {
        Self {
            stream,
            cipher: StreamCipher::new(key, NONCE_CTRL_C2S),
        }
    }

    fn send(&mut self, msg_type: u8, payload: &[u8]) -> io::Result<()> {
        let plain = encode_frame_bytes(msg_type, payload);
        self.cipher.write_encrypted(&mut self.stream, &plain)
    }

    fn shutdown(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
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
    pub ctrl_tx: CtrlSender,
    pub audio_enabled: Arc<AtomicBool>,
    pub screen_off: Arc<AtomicBool>,
    pub state: Arc<Mutex<SessionState>>,
    pub on_state_change: Arc<dyn Fn() + Send + Sync>,
    ctrl_sock: TcpStream,
    vid_sock: Option<TcpStream>,
    aud_sock: Option<TcpStream>,
    viewer: ViewerHandle,
    audio_handle: Option<JoinHandle<()>>,
    clipboard_handle: JoinHandle<()>,
    ping_handle: JoinHandle<()>,
    ctrl_writer_handle: JoinHandle<()>,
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
            Some(a) => {
                let mut st = a.state.lock().unwrap().clone();
                st.audio_active = a.audio_enabled.load(Ordering::Relaxed);
                st.screen_off = a.screen_off.load(Ordering::Relaxed);
                st
            }
            None => SessionState::default(),
        }
    }

    pub fn disconnect(&self) {
        let active = self.active.lock().unwrap().take();
        if let Some(a) = active {
            a.stop.store(true, Ordering::Relaxed);
            a.viewer.request_close();

            // Queue MSG_BYE for the dedicated writer thread. If the bounded channel is full
            // (e.g. stalled TCP socket), shut down CTRL immediately so the writer unblocks.
            if matches!(a.ctrl_tx.try_send_bye(), Err(mpsc::TrySendError::Full(_))) {
                let _ = a.ctrl_sock.shutdown(Shutdown::Both);
            }
            let _ = a.ctrl_writer_handle.join();

            let _ = a.ctrl_sock.shutdown(Shutdown::Both);
            if let Some(s) = &a.vid_sock {
                let _ = s.shutdown(Shutdown::Both);
            }
            if let Some(s) = &a.aud_sock {
                let _ = s.shutdown(Shutdown::Both);
            }

            a.viewer.join();
            if let Some(h) = a.audio_handle {
                let _ = h.join();
            }
            let _ = a.clipboard_handle.join();
            let _ = a.ping_handle.join();
        }
    }

    pub fn set_screen_off(&self, off: bool) {
        let cb = {
            let guard = self.active.lock().unwrap();
            if let Some(a) = guard.as_ref() {
                a.screen_off.store(off, Ordering::Relaxed);
                let _ = a
                    .ctrl_tx
                    .send_reliable(MSG_SCREEN_POWER, vec![if off { 0 } else { 1 }]);
                Some(a.on_state_change.clone())
            } else {
                None
            }
        };
        if let Some(cb) = cb {
            cb();
        }
    }

    pub fn set_audio_enabled(&self, enabled: bool) {
        let cb = {
            let guard = self.active.lock().unwrap();
            if let Some(a) = guard.as_ref() {
                a.audio_enabled.store(enabled, Ordering::Relaxed);
                Some(a.on_state_change.clone())
            } else {
                None
            }
        };
        if let Some(cb) = cb {
            cb();
        }
    }

    pub fn request_keyframe(&self) {
        if let Some(a) = self.active.lock().unwrap().as_ref() {
            let _ = a.ctrl_tx.send_reliable(MSG_REQUEST_KEYFRAME, Vec::new());
        }
    }

    pub fn clear_tokens(&self) {
        self.tokens.lock().unwrap().clear_all();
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
        let _ = ctrl.set_write_timeout(Some(Duration::from_secs(3)));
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
        let ctrl_sock_shutdown = match ctrl.try_clone() {
            Ok(s) => s,
            Err(e) => {
                return ConnectResult {
                    status: "error".into(),
                    message: format!("Failed to clone CTRL shutdown socket: {e}"),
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
        let vid_sock_shutdown = vid.try_clone().ok();
        let vid_sock_ping = vid.try_clone().ok();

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
        let aud_sock_shutdown = aud_sock.as_ref().and_then(|s| s.try_clone().ok());
        let aud_sock_ping = aud_sock.as_ref().and_then(|s| s.try_clone().ok());

        let _ = ctrl_reader.set_read_timeout(Some(Duration::from_secs(10)));
        if cfg.screen_off {
            let _ = writer.send(MSG_SCREEN_POWER, &[0]);
        }

        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<CtrlPacket>(CTRL_CHANNEL_BOUND);
        let ctrl_tx = CtrlSender { tx };

        // Dedicated CTRL writer thread: single owner of the C2S AES-GCM stream, zero lock contention.
        let stop_writer = stop.clone();
        let ctrl_writer_handle = std::thread::spawn(move || {
            let mut bye_sent = false;
            let mut write_failed = false;
            while let Ok(pkt) = rx.recv() {
                let is_bye = pkt.msg_type == MSG_BYE;
                if writer.send(pkt.msg_type, &pkt.payload).is_err() {
                    write_failed = true;
                    stop_writer.store(true, Ordering::Relaxed);
                    break;
                }
                if is_bye {
                    bye_sent = true;
                    break;
                }
                if stop_writer.load(Ordering::Relaxed) {
                    break;
                }
            }
            if !bye_sent && !write_failed {
                let _ = writer.send(MSG_BYE, &[]);
            }
            writer.shutdown();
        });

        let audio_enabled = Arc::new(AtomicBool::new(aud_sock.is_some()));
        let screen_off_flag = Arc::new(AtomicBool::new(cfg.screen_off));
        let decoded_fps_x10 = Arc::new(AtomicU32::new(0));
        let rtt_x10 = Arc::new(AtomicU32::new(0));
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

        let on_state_change: Arc<dyn Fn() + Send + Sync> = {
            let state = state.clone();
            let audio_enabled = audio_enabled.clone();
            let screen_off = screen_off_flag.clone();
            let decoded_fps_x10 = decoded_fps_x10.clone();
            let rtt_x10 = rtt_x10.clone();
            let app = app.clone();
            Arc::new(move || {
                let snapshot = {
                    let mut st = state.lock().unwrap();
                    st.audio_active = audio_enabled.load(Ordering::Relaxed);
                    st.screen_off = screen_off.load(Ordering::Relaxed);
                    st.decoded_fps = decoded_fps_x10.load(Ordering::Relaxed) as f32 / 10.0;
                    st.rtt_ms = rtt_x10.load(Ordering::Relaxed) as f32 / 10.0;
                    st.clone()
                };
                let _ = app.emit("dex4e1://session", snapshot);
            })
        };

        (on_state_change)();

        let viewer = spawn_viewer_session(
            vid,
            ViewerParams {
                width: welcome.width,
                height: welcome.height,
                codec: welcome.codec,
                fullscreen: cfg.fullscreen,
                media_key: keys.media_key,
                ctrl_tx: ctrl_tx.clone(),
                stop: stop.clone(),
                decoded_fps_x10: decoded_fps_x10.clone(),
                rtt_x10: rtt_x10.clone(),
                audio_enabled: audio_enabled.clone(),
                screen_off: screen_off_flag.clone(),
                on_state_change: on_state_change.clone(),
            },
        );

        let audio_handle = aud_sock
            .map(|a| spawn_audio_thread(a, keys.media_key, stop.clone(), audio_enabled.clone()));

        // Windows -> Phone clipboard watcher thread
        let stop_clip = stop.clone();
        let ctrl_tx_clip = ctrl_tx.clone();
        let last_clip_sent = Arc::new(Mutex::new(String::new()));
        let last_clip_recv = last_clip_sent.clone();
        let clipboard_handle = std::thread::spawn(move || {
            let mut last_seq = clipboard::sequence_number();
            while !stop_clip.load(Ordering::Relaxed) {
                for _ in 0..8 {
                    if stop_clip.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let seq = clipboard::sequence_number();
                if seq != last_seq {
                    last_seq = seq;
                    if let Some(text) = clipboard::get_text() {
                        if !text.is_empty() {
                            let mut guard = last_clip_sent.lock().unwrap();
                            if *guard != text {
                                *guard = text.clone();
                                drop(guard);
                                if !ctrl_tx_clip
                                    .send_reliable(MSG_CLIPBOARD_SET, text.into_bytes())
                                {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        });

        // Encrypted PING/PONG RTT + phone->PC clipboard + file ACK loop
        let stop_ping = stop.clone();
        let ctrl_tx_ping = ctrl_tx.clone();
        let state_ping = state.clone();
        let rtt_ping = rtt_x10.clone();
        let on_state_change_ping = on_state_change.clone();
        let app_ping = app.clone();
        let ping_handle = std::thread::spawn(move || {
            let origin = Instant::now();
            while !stop_ping.load(Ordering::Relaxed) {
                let sent_us = origin.elapsed().as_micros() as i64;
                if !ctrl_tx_ping.send_reliable(MSG_PING, sent_us.to_be_bytes().to_vec()) {
                    break;
                }
                loop {
                    let frame = recv_cipher
                        .read_encrypted(&mut ctrl_reader)
                        .and_then(|raw| decode_frame_bytes(&raw));
                    match frame {
                        Ok((MSG_PONG, data)) if data.len() == 8 => {
                            let echoed = i64::from_be_bytes(data.try_into().unwrap());
                            let rtt =
                                (origin.elapsed().as_micros() as i64 - echoed) as f32 / 1000.0;
                            let rtt_clamped = rtt.max(0.0);
                            rtt_ping.store((rtt_clamped * 10.0) as u32, Ordering::Relaxed);
                            (on_state_change_ping)();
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
                for _ in 0..20 {
                    if stop_ping.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            stop_ping.store(true, Ordering::Relaxed);
            let _ = ctrl_tx_ping.try_send_bye();
            if let Some(s) = &vid_sock_ping {
                let _ = s.shutdown(Shutdown::Both);
            }
            if let Some(s) = &aud_sock_ping {
                let _ = s.shutdown(Shutdown::Both);
            }
            let snapshot = {
                let mut st = state_ping.lock().unwrap();
                st.connected = false;
                st.clone()
            };
            let _ = app_ping.emit("dex4e1://session", snapshot);
        });

        *self.active.lock().unwrap() = Some(ActiveSession {
            stop,
            ctrl_tx,
            audio_enabled,
            screen_off: screen_off_flag,
            state,
            on_state_change,
            ctrl_sock: ctrl_sock_shutdown,
            vid_sock: vid_sock_shutdown,
            aud_sock: aud_sock_shutdown,
            viewer,
            audio_handle,
            clipboard_handle,
            ping_handle,
            ctrl_writer_handle,
        });

        ConnectResult {
            status: "ok".into(),
            message: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{MSG_KEY_EVENT, MSG_MOUSE_MOVE};

    #[test]
    fn ctrl_sender_reliable_and_nonblocking_mouse() {
        let (tx, rx) = mpsc::sync_channel::<CtrlPacket>(2);
        let sender = CtrlSender { tx };

        assert!(sender.send_reliable(MSG_KEY_EVENT, vec![1, 2]));
        assert!(sender.try_send_mouse(MSG_MOUSE_MOVE, vec![3, 4]));
        // Channel is now full (capacity 2); mouse move must not block and returns false.
        assert!(!sender.try_send_mouse(MSG_MOUSE_MOVE, vec![5, 6]));

        let p1 = rx.recv().unwrap();
        assert_eq!(p1.msg_type, MSG_KEY_EVENT);
        assert_eq!(p1.payload, vec![1, 2]);

        let p2 = rx.recv().unwrap();
        assert_eq!(p2.msg_type, MSG_MOUSE_MOVE);
        assert_eq!(p2.payload, vec![3, 4]);
    }
}
