#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub const PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_TCP_PORT: u16 = 27183;
pub const DEFAULT_UDP_PORT: u16 = 27184;
pub const MAX_PAYLOAD: usize = 1024 * 1024;

pub const ROLE_CTRL: &[u8; 4] = b"CTRL";
pub const ROLE_VID0: &[u8; 4] = b"VID0";
pub const ROLE_AUD0: &[u8; 4] = b"AUD0";

pub const MSG_HELLO: u8 = 0x01;
pub const MSG_WELCOME: u8 = 0x02;
pub const MSG_MOUSE_MOVE: u8 = 0x10;
pub const MSG_MOUSE_BUTTON: u8 = 0x11;
pub const MSG_MOUSE_SCROLL: u8 = 0x12;
pub const MSG_KEY_EVENT: u8 = 0x13;
pub const MSG_TEXT_INPUT: u8 = 0x14;
pub const MSG_CLIPBOARD_SET: u8 = 0x20;
pub const MSG_SCREEN_POWER: u8 = 0x21;
pub const MSG_REQUEST_KEYFRAME: u8 = 0x22;
pub const MSG_PING: u8 = 0x30;
pub const MSG_PONG: u8 = 0x31;
pub const MSG_FILE_BEGIN: u8 = 0x40;
pub const MSG_FILE_CHUNK: u8 = 0x41;
pub const MSG_FILE_END: u8 = 0x42;
pub const MSG_FILE_ACK: u8 = 0x43;
pub const MSG_BYE: u8 = 0xFF;

#[derive(Debug, Serialize)]
pub struct HelloMsg<'a> {
    pub protocol_version: u32,
    pub client_name: &'a str,
    pub client_version: &'a str,
    pub client_id: &'a str,
    pub token: &'a str,
    pub pin: &'a str,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub fps: u32,
    pub codec: &'a str,
    pub bitrate: u32,
    pub audio: bool,
}

#[derive(Debug, Deserialize)]
pub struct WelcomeMsg {
    pub status: String,
    #[serde(default)]
    pub protocol_version: u32,
    #[serde(default)]
    pub min_protocol_version: u32,
    #[serde(default)]
    pub max_protocol_version: u32,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub dpi: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub codec: String,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub audio_rate: u32,
    #[serde(default)]
    pub audio_channels: u32,
    #[serde(default)]
    pub message: String,
}

pub fn encode_frame_bytes(msg_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(msg_type);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn decode_frame_bytes(raw: &[u8]) -> io::Result<(u8, Vec<u8>)> {
    if raw.len() < 5 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "short frame"));
    }
    let msg_type = raw[0];
    let len = u32::from_be_bytes([raw[1], raw[2], raw[3], raw[4]]) as usize;
    if len != raw.len() - 5 || len > MAX_PAYLOAD {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "mismatched frame len"));
    }
    Ok((msg_type, raw[5..].to_vec()))
}

pub fn write_frame<W: Write>(w: &mut W, msg_type: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_PAYLOAD {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "payload too large"));
    }
    let mut hdr = [0u8; 5];
    hdr[0] = msg_type;
    hdr[1..5].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    w.write_all(&hdr)?;
    if !payload.is_empty() {
        w.write_all(payload)?;
    }
    w.flush()
}

pub fn read_frame<R: Read>(r: &mut R) -> io::Result<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 5];
    r.read_exact(&mut hdr)?;
    let msg_type = hdr[0];
    let len = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut payload)?;
    }
    Ok((msg_type, payload))
}

pub fn decode_hex_16(hex: &str) -> Option<[u8; 16]> {
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        let byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
        out[i] = byte;
    }
    Some(out)
}

pub fn encode_mouse_move(x: i32, y: i32, buttons_mask: u32) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0..4].copy_from_slice(&x.to_be_bytes());
    b[4..8].copy_from_slice(&y.to_be_bytes());
    b[8..12].copy_from_slice(&buttons_mask.to_be_bytes());
    b
}

pub fn encode_mouse_button(action: u8, button: u8, x: i32, y: i32) -> [u8; 10] {
    let mut b = [0u8; 10];
    b[0] = action;
    b[1] = button;
    b[2..6].copy_from_slice(&x.to_be_bytes());
    b[6..10].copy_from_slice(&y.to_be_bytes());
    b
}

pub fn encode_mouse_scroll(x: i32, y: i32, hscroll: i16, vscroll: i16) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0..4].copy_from_slice(&x.to_be_bytes());
    b[4..8].copy_from_slice(&y.to_be_bytes());
    b[8..10].copy_from_slice(&hscroll.to_be_bytes());
    b[10..12].copy_from_slice(&vscroll.to_be_bytes());
    b
}

pub fn encode_key_event(action: u8, keycode: u32, metastate: u32, repeat: u8) -> [u8; 10] {
    let mut b = [0u8; 10];
    b[0] = action;
    b[1..5].copy_from_slice(&keycode.to_be_bytes());
    b[5..9].copy_from_slice(&metastate.to_be_bytes());
    b[9] = repeat;
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn round_trip_frame() {
        let mut buf = Vec::new();
        write_frame(&mut buf, MSG_PING, &42i64.to_be_bytes()).unwrap();
        let (ty, payload) = read_frame(&mut Cursor::new(buf)).unwrap();
        assert_eq!(ty, MSG_PING);
        assert_eq!(payload, 42i64.to_be_bytes());
    }

    #[test]
    fn hex_session_id() {
        let sid = decode_hex_16("0123456789abcdef0123456789abcdef").unwrap();
        assert_eq!(sid[0], 0x01);
        assert_eq!(sid[15], 0xef);
        assert!(decode_hex_16("short").is_none());
    }
}
