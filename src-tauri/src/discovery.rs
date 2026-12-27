use crate::protocol::DEFAULT_UDP_PORT;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredDevice {
    pub ip: String,
    pub port: u16,
    pub device_name: String,
    pub model: String,
    pub flagshiplite_version: String,
    pub battery: i32,
    pub transport: String,
    pub pairing_required: bool,
    pub protocol_version: u32,
    pub last_seen_ms: u64,
}

#[derive(Debug, Deserialize)]
struct BeaconPacket {
    magic: String,
    protocol_version: u32,
    port: u16,
    device_name: String,
    model: String,
    flagshiplite_version: String,
    battery: i32,
    transport: String,
    pairing_required: bool,
}

pub type DeviceMap = Arc<Mutex<HashMap<String, DiscoveredDevice>>>;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn list_active(map: &DeviceMap) -> Vec<DiscoveredDevice> {
    let cutoff = now_ms().saturating_sub(5_000);
    let mut guard = map.lock().unwrap();
    guard.retain(|_, d| d.last_seen_ms >= cutoff);
    let mut list: Vec<_> = guard.values().cloned().collect();
    list.sort_by(|a, b| a.ip.cmp(&b.ip));
    list
}

pub fn start_discovery(app: AppHandle, map: DeviceMap) {
    std::thread::spawn(move || {
        let sock = match UdpSocket::bind(("0.0.0.0", DEFAULT_UDP_PORT)) {
            Ok(s) => s,
            Err(_) => return,
        };
        let _ = sock.set_read_timeout(Some(Duration::from_secs(1)));
        let mut buf = [0u8; 2048];
        loop {
            match sock.recv_from(&mut buf) {
                Ok((n, addr)) => {
                    if let Ok(pkt) = serde_json::from_slice::<BeaconPacket>(&buf[..n]) {
                        if pkt.magic == "DEX4E1" {
                            let ip = addr.ip().to_string();
                            let dev = DiscoveredDevice {
                                ip: ip.clone(),
                                port: pkt.port,
                                device_name: pkt.device_name,
                                model: pkt.model,
                                flagshiplite_version: pkt.flagshiplite_version,
                                battery: pkt.battery,
                                transport: pkt.transport,
                                pairing_required: pkt.pairing_required,
                                protocol_version: pkt.protocol_version,
                                last_seen_ms: now_ms(),
                            };
                            map.lock().unwrap().insert(ip, dev);
                            let _ = app.emit("dex4e1://devices", list_active(&map));
                        }
                    }
                }
                Err(_) => {
                    let _ = app.emit("dex4e1://devices", list_active(&map));
                }
            }
        }
    });
}
