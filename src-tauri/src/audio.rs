use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use std::collections::VecDeque;
use std::io::Read;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Plays incoming 48 kHz 16-bit signed LE stereo PCM from AUD0 over WASAPI (cpal).
pub fn spawn_audio_thread(
    mut stream: TcpStream,
    stop: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let ring: Arc<Mutex<VecDeque<i16>>> = Arc::new(Mutex::new(VecDeque::with_capacity(48000)));
        let ring_cb = ring.clone();
        let enabled_cb = enabled.clone();

        let _cpal_stream = start_output_stream(ring_cb, enabled_cb);

        let mut hdr = [0u8; 12];
        let mut buf = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            if stream.read_exact(&mut hdr).is_err() {
                break;
            }
            let len = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
            if len == 0 || len > 256 * 1024 {
                break;
            }
            buf.resize(len, 0);
            if stream.read_exact(&mut buf).is_err() {
                break;
            }
            if !enabled.load(Ordering::Relaxed) {
                continue;
            }
            let mut q = ring.lock().unwrap();
            // Cap buffer to ~120 ms (48000 * 2 * 0.12 = 11520 samples) so latency never drifts.
            while q.len() > 11520 {
                q.pop_front();
            }
            for chunk in buf.chunks_exact(2) {
                q.push_back(i16::from_le_bytes([chunk[0], chunk[1]]));
            }
        }
    })
}

fn start_output_stream(
    ring: Arc<Mutex<VecDeque<i16>>>,
    enabled: Arc<AtomicBool>,
) -> Option<cpal::Stream> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let config = StreamConfig {
        channels: 2,
        sample_rate: cpal::SampleRate(48_000),
        buffer_size: cpal::BufferSize::Default,
    };

    let stream = match supported.sample_format() {
        SampleFormat::F32 => device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    let mut q = ring.lock().unwrap();
                    let on = enabled.load(Ordering::Relaxed);
                    for sample in data.iter_mut() {
                        let v = q.pop_front().unwrap_or(0);
                        *sample = if on { v as f32 / 32768.0 } else { 0.0 };
                    }
                },
                |_| {},
                None,
            )
            .ok()?,
        SampleFormat::I16 => device
            .build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    let mut q = ring.lock().unwrap();
                    let on = enabled.load(Ordering::Relaxed);
                    for sample in data.iter_mut() {
                        let v = q.pop_front().unwrap_or(0);
                        *sample = if on { v } else { 0 };
                    }
                },
                |_| {},
                None,
            )
            .ok()?,
        _ => return None,
    };
    let _ = stream.play();
    Some(stream)
}
