# DexForEvery1 Protocol v1

Shared wire protocol between the phone-side server (`dex4e1`, shipped in FlagshipLite) and the Windows desktop client (`DexForEvery1`).

Both repos release on different schedules, so every connection starts with a versioned handshake. If either side is too old, the phone replies with `version_mismatch` and the supported version range so the desktop app can tell the user which side to update.

## Goals

- Near-native latency: `TCP_NODELAY`, raw Annex-B H.265/H.264 NAL units straight from Android `MediaCodec` to Windows D3D11VA.
- On-demand only: nothing listens on the phone until the user starts Wi-Fi or Wired mode in `DexButton`. The server stops when the session ends or after 120 s with no connection.
- Zero head-of-line blocking for input: control/input and video use separate TCP connections on the same port.
- Same protocol over 5 GHz Wi-Fi and USB (RNDIS/NCM).

## Ports & Discovery

- **TCP port:** `27183` (control, video, and audio connections).
- **UDP discovery beacon:** port `27184`. While waiting for a connection, the phone broadcasts a UTF-8 JSON packet once per second on the active interface's broadcast address (and stops as soon as a client connects):

```json
{
  "magic": "DEX4E1",
  "protocol_version": 1,
  "port": 27183,
  "device_name": "Galaxy A36 5G",
  "model": "SM-A366E",
  "flagshiplite_version": "2.1.0",
  "battery": 84,
  "transport": "wifi",
  "pairing_required": true
}
```

## Pairing, Lock Check & End-to-End Encryption

- **Unlocked phone required:** `DexServer` checks `KeyguardManager.isDeviceLocked()` and omits `VIRTUAL_DISPLAY_FLAG_ALWAYS_UNLOCKED`, refusing connections while the phone is locked.
- **End-to-end encryption (safe on public Wi-Fi):** Right after the 4-byte `CTRL` tag, client and server exchange 65-byte uncompressed SEC1 **ECDH P-256** ephemeral public keys (`client_pub`, `server_pub`) and derive three 32-byte **AES-256-GCM** keys via SHA-256 (`DEX4E1-C2S`, `DEX4E1-S2C`, `DEX4E1-VID`). Every `CTRL`, `VID0`, and `AUD0` frame is encrypted with a 12-byte counter nonce (`u32 prefix || u64 seq_be`) and 16-byte GCM authentication tag (`[u32 ct_len_be][ciphertext || tag]`). PINs, tokens, video, audio, keystrokes, clipboard, and transferred files are never sent in plaintext.
- On **Wi-Fi**, the server generates a random 4-digit PIN when listening starts and writes it to its status file for `DexButton` to display.
- First time a PC connects, it sends `HELLO` without a `token` or `pin`. The phone replies `WELCOME` with `"status": "pin_required"`.
- The user enters the 4-digit PIN in `DexForEvery1`. On a valid PIN, the phone generates a 32-byte hex `token`, saves `(client_id, token)` in `/data/adb/a36flagship/dex4e1_trusted.conf` (mode `0600`), and returns `token` in `WELCOME`.
- Future connections from that PC send `(client_id, token)` and connect with one click.
- **Revoke all known devices:** `DexButton` (and `a36ff` / `DexServer --revoke-all`) can clear `/data/adb/a36flagship/dex4e1_trusted.conf`, immediately invalidating all saved PC tokens so every PC must enter a new 4-digit PIN to reconnect.
- On **USB**, the server may accept connections without a PIN when bound exclusively to the USB point-to-point interface (`rndis0` / `ncm0`).

## Connection Multiplexing (Port 27183)

Every TCP connection starts with a 4-byte ASCII role tag sent by the client:

| Role tag | Followed by | Purpose |
| --- | --- | --- |
| `CTRL` | Framed control messages | Handshake, input, clipboard, ping/stats, disconnect |
| `VID0` | 16-byte raw `session_id` | Video stream (phone -> client) |
| `AUD0` | 16-byte raw `session_id` | Audio stream (phone -> client, optional) |

All multi-byte integers are **big-endian** unless noted otherwise.

## Control Channel (`CTRL`)

Every message on `CTRL` has a 5-byte header:

```
+--------+------------------+-------------------+
| u8 type| u32 payload_len  | payload bytes ... |
+--------+------------------+-------------------+
```

Maximum `payload_len` is `1048576` (1 MiB).

### Handshake

#### `0x01` `HELLO` (Client -> Phone, UTF-8 JSON)

```json
{
  "protocol_version": 1,
  "client_name": "My Windows PC",
  "client_version": "0.1.0",
  "client_id": "a1b2c3d4e5f6",
  "token": "",
  "pin": "",
  "width": 1920,
  "height": 1080,
  "dpi": 160,
  "fps": 60,
  "codec": "h265",
  "bitrate": 25000000,
  "audio": true
}
```

#### `0x02` `WELCOME` (Phone -> Client, UTF-8 JSON)

```json
{
  "status": "ok",
  "protocol_version": 1,
  "min_protocol_version": 1,
  "max_protocol_version": 1,
  "session_id": "0123456789abcdef0123456789abcdef",
  "token": "",
  "width": 1920,
  "height": 1080,
  "dpi": 160,
  "fps": 60,
  "codec": "h265",
  "audio_rate": 48000,
  "audio_channels": 2,
  "message": ""
}
```

`status` values:
- `ok`: session created; client may now open `VID0` (and `AUD0` if `audio` is true) using the 16-byte decoded `session_id`.
- `pin_required`: client should prompt for the 4-digit PIN shown on the phone and send `HELLO` again.
- `pin_invalid`: wrong PIN (rate-limited to 5 attempts per listen session).
- `version_mismatch`: client `protocol_version` is outside `[min_protocol_version, max_protocol_version]`.
- `busy`: another client is already connected.

### Input & Session Control

| Type | Name | Direction | Payload |
| --- | --- | --- | --- |
| `0x10` | `MOUSE_MOVE` | Client -> Phone | `i32 x`, `i32 y`, `u32 buttons_mask` (12 B) |
| `0x11` | `MOUSE_BUTTON` | Client -> Phone | `u8 action` (`0`=up, `1`=down), `u8 button` (`1`=left, `2`=right, `3`=middle, `4`=back, `5`=forward), `i32 x`, `i32 y` (10 B) |
| `0x12` | `MOUSE_SCROLL` | Client -> Phone | `i32 x`, `i32 y`, `i16 hscroll`, `i16 vscroll` (12 B; `120` = 1 notch) |
| `0x13` | `KEY_EVENT` | Client -> Phone | `u8 action` (`0`=up, `1`=down), `u32 android_keycode`, `u32 metastate`, `u8 repeat` (10 B) |
| `0x14` | `TEXT_INPUT` | Client -> Phone | UTF-8 string |
| `0x20` | `CLIPBOARD_SET` | Bidirectional | UTF-8 string |
| `0x21` | `SCREEN_POWER` | Client -> Phone | `u8 mode` (`0`=off/dim, `1`=normal) (1 B) |
| `0x22` | `REQUEST_KEYFRAME` | Client -> Phone | empty (0 B) |
| `0x30` | `PING` | Client -> Phone | `i64 client_time_us` (8 B) |
| `0x31` | `PONG` | Phone -> Client | `i64 client_time_us` echoed back (8 B) |
| `0x32` | `STATS` | Phone -> Client | UTF-8 JSON (`battery`, `charging`, `encode_ms`, `dropped_frames`) |
| `0x40` | `FILE_BEGIN` | Client -> Phone | UTF-8 JSON (`name`, `size`) — starts saving to `/sdcard/Download/DexForEvery1/` |
| `0x41` | `FILE_CHUNK` | Client -> Phone | Raw file chunk bytes (up to 256 KiB) |
| `0x42` | `FILE_END` | Client -> Phone | empty (0 B) — closes file and triggers MediaScanner |
| `0x43` | `FILE_ACK` | Phone -> Client | UTF-8 JSON (`status`, `path`, `message`) |
| `0xFF` | `BYE` | Bidirectional | empty (0 B) |

Coordinates `(x, y)` are in virtual display pixels (`0 .. width-1`, `0 .. height-1`).

## Video Channel (`VID0`)

After sending `VID0` + 16-byte `session_id`, the client reads continuous video frames:

```
+-----------+----------+------------------+---------------------+
| i64 pts_us| u8 flags | u32 payload_len  | Annex-B NAL bytes...|
+-----------+----------+------------------+---------------------+
```

- `pts_us`: presentation timestamp in microseconds (`0` for codec config packets).
- `flags`:
  - `0x01`: codec config packet (VPS/SPS/PPS for H.265, SPS/PPS for H.264).
  - `0x02`: keyframe (IDR).

## Audio Channel (`AUD0`, Optional)

After sending `AUD0` + 16-byte `session_id`, the client reads continuous audio frames:

```
+-----------+------------------+----------------------+
| i64 pts_us| u32 payload_len  | 48 kHz S16LE stereo  |
+-----------+------------------+----------------------+
```

Raw 48 kHz 16-bit signed little-endian stereo PCM (~1.54 Mbps, zero codec latency).
