# DexForEvery1

Low-latency Windows desktop client for Samsung DeX over Wi-Fi (5 GHz) and USB, built for [FlagshipLite-A36](https://github.com/Tarnished-Af/FlagshipLite-A36) users.

No Developer Options or USB Debugging required.

## Highlights

- **Built for FlagshipLite:** Auto-discovers your phone when you start listening in `DexButton`, pairs once with a 4-digit PIN, and remembers your PC with a saved token.
- **Native hardware video:** Renders the phone's 1080p60 / 1440p60 H.265 (HEVC) or H.264 stream in a dedicated Win32 + Direct3D 11 window with D3D11VA hardware decoding (FFmpeg) — never routed through the WebView.
- **Low-latency input & audio:** Separate `CTRL`, `VID0`, and `AUD0` channels on one port (`27183`, configurable) with `TCP_NODELAY`, mouse/scroll/keyboard injection, physical phone screen-off toggle, and 48 kHz stereo WASAPI audio.
- **Fast, themeable UI:** Tauri v2 + React + Framer Motion launcher with Mica Dark, One UI Blue, AMOLED, and Light themes.

## Protocol

Implements **DexForEvery1 Protocol v1** (`docs/protocol.md`). Both `DexForEvery1` and `FlagshipLite-A36` negotiate `protocol_version` in `HELLO`/`WELCOME` so mismatched versions report clearly which side to update.

## Building on Windows

### Prerequisites
- Windows 10/11 (x64)
- Node.js 20+ (LTS)
- Rust (`rustup`, `x86_64-pc-windows-msvc`)
- Visual Studio Build Tools (*Desktop development with C++*)
- FFmpeg shared dev build (set `FFMPEG_DIR` to the extracted `ffmpeg-...-win64-gpl-shared` folder containing `include/`, `lib/`, and `bin/`)

### Run in dev mode
```powershell
npm install
npm run tauri dev
```

### Build release installer / exe
```powershell
npm install
npm run tauri build
```

You can also trigger the **Build Windows** GitHub Actions workflow to get a ready-to-run build without setting up local toolchains.
