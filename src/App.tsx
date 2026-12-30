import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AnimatePresence, motion } from "framer-motion";
import {
  Cable,
  KeyRound,
  Monitor,
  Power,
  RefreshCw,
  Settings,
  Smartphone,
  Trash2,
  Volume2,
  VolumeX,
  Wifi,
} from "lucide-react";
import type {
  CodecId,
  ConnectConfig,
  ConnectResult,
  DiscoveredDevice,
  SessionState,
  ThemeId,
} from "./types";

type TabId = "connect" | "session" | "settings";

const PRESETS = [
  { label: "1080p · 160 dpi", width: 1920, height: 1080, dpi: 160 },
  { label: "1440p · 240 dpi", width: 2560, height: 1440, dpi: 240 },
  { label: "720p · 120 dpi", width: 1280, height: 720, dpi: 120 },
];

const THEMES: { id: ThemeId; name: string }[] = [
  { id: "mica-dark", name: "Mica Dark" },
  { id: "oneui-blue", name: "One UI Blue" },
  { id: "amoled", name: "AMOLED" },
  { id: "light", name: "Light" },
];

const SPRING = { type: "spring", stiffness: 420, damping: 32 } as const;

export default function App() {
  const [tab, setTab] = useState<TabId>("connect");
  const [theme, setTheme] = useState<ThemeId>(
    () => (localStorage.getItem("dex4e1_theme") as ThemeId) || "mica-dark"
  );

  const [devices, setDevices] = useState<DiscoveredDevice[]>([]);
  const [manualHost, setManualHost] = useState(
    () => localStorage.getItem("dex4e1_host") || ""
  );
  const [port, setPort] = useState(
    () => Number(localStorage.getItem("dex4e1_port")) || 27183
  );
  const [presetIdx, setPresetIdx] = useState(
    () => Number(localStorage.getItem("dex4e1_preset")) || 0
  );
  const [customWidth, setCustomWidth] = useState(
    () => Number(localStorage.getItem("dex4e1_cw")) || 1920
  );
  const [customHeight, setCustomHeight] = useState(
    () => Number(localStorage.getItem("dex4e1_ch")) || 1080
  );
  const [customDpi, setCustomDpi] = useState(
    () => Number(localStorage.getItem("dex4e1_cdpi")) || 160
  );
  const [fps, setFps] = useState(
    () => Number(localStorage.getItem("dex4e1_fps")) || 60
  );
  const [codec, setCodec] = useState<CodecId>(
    () => (localStorage.getItem("dex4e1_codec") as CodecId) || "h265"
  );
  const [bitrateMbps, setBitrateMbps] = useState(
    () => Number(localStorage.getItem("dex4e1_bitrate")) || 30
  );
  const [audio, setAudio] = useState(true);
  const [screenOff, setScreenOff] = useState(false);
  const [fullscreen, setFullscreen] = useState(true);
  const [releaseKey, setReleaseKey] = useState<{ vk: number; mods: number; label: string }>(() => {
    try {
      const saved = localStorage.getItem("dex4e1_release_key");
      if (saved) {
        const parsed = JSON.parse(saved);
        if (typeof parsed.vk === "number" && typeof parsed.mods === "number" && typeof parsed.label === "string") {
          return parsed;
        }
      }
    } catch {}
    return { vk: 0x91, mods: 0, label: "ScrollLock" };
  });
  const [recordingRelease, setRecordingRelease] = useState(false);

  const [busy, setBusy] = useState(false);
  const [errorMsg, setErrorMsg] = useState("");
  const [pinModal, setPinModal] = useState<{ host: string; port: number; msg: string } | null>(null);
  const [pinValue, setPinValue] = useState("");

  const [session, setSession] = useState<SessionState>({
    connected: false,
    host: "",
    port: 27183,
    width: 1920,
    height: 1080,
    fps: 60,
    codec: "h265",
    audio_active: false,
    screen_off: false,
    rtt_ms: 0,
    decoded_fps: 0,
  });

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    localStorage.setItem("dex4e1_theme", theme);
  }, [theme]);

  useEffect(() => {
    localStorage.setItem("dex4e1_release_key", JSON.stringify(releaseKey));
    invoke("set_release_keybind", { vk: releaseKey.vk, mods: releaseKey.mods }).catch(() => {});
  }, [releaseKey]);

  useEffect(() => {
    if (!recordingRelease) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey) {
        setRecordingRelease(false);
        return;
      }
      // Map Right/Left modifiers to distinct Win32 VK codes so e.g. Right Ctrl can be bound alone.
      let vk = e.keyCode;
      if (e.code === "ControlRight") vk = 0xa3;
      else if (e.code === "ControlLeft") vk = 0xa2;
      else if (e.code === "AltRight") vk = 0xa5;
      else if (e.code === "AltLeft") vk = 0xa4;
      else if (e.code === "ShiftRight") vk = 0xa1;
      else if (e.code === "ShiftLeft") vk = 0xa0;
      if (!vk) return;

      const isModOnly = vk === 0xa0 || vk === 0xa1 || vk === 0xa2 || vk === 0xa3 || vk === 0xa4 || vk === 0xa5;
      const mods = isModOnly
        ? 0
        : (e.ctrlKey ? 1 : 0) | (e.altKey ? 2 : 0) | (e.shiftKey ? 4 : 0);
      const parts: string[] = [];
      if (mods & 1) parts.push("Ctrl");
      if (mods & 2) parts.push("Alt");
      if (mods & 4) parts.push("Shift");
      const keyLabel =
        e.code === "ControlRight" ? "Right Ctrl" :
        e.code === "ControlLeft" ? "Left Ctrl" :
        e.code === "AltRight" ? "Right Alt" :
        e.code === "AltLeft" ? "Left Alt" :
        e.code === "ShiftRight" ? "Right Shift" :
        e.code === "ShiftLeft" ? "Left Shift" :
        e.key.length === 1 ? e.key.toUpperCase() : e.code;
      parts.push(keyLabel);
      setReleaseKey({ vk, mods, label: parts.join("+") });
      setRecordingRelease(false);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [recordingRelease]);

  useEffect(() => {
    localStorage.setItem("dex4e1_port", String(port));
  }, [port]);

  useEffect(() => {
    localStorage.setItem("dex4e1_host", manualHost);
  }, [manualHost]);

  useEffect(() => {
    localStorage.setItem("dex4e1_preset", String(presetIdx));
    localStorage.setItem("dex4e1_cw", String(customWidth));
    localStorage.setItem("dex4e1_ch", String(customHeight));
    localStorage.setItem("dex4e1_cdpi", String(customDpi));
    localStorage.setItem("dex4e1_fps", String(fps));
    localStorage.setItem("dex4e1_codec", codec);
    localStorage.setItem("dex4e1_bitrate", String(bitrateMbps));
  }, [presetIdx, customWidth, customHeight, customDpi, fps, codec, bitrateMbps]);

  const activeRes =
    presetIdx === -1
      ? {
          width: Math.max(640, Math.min(3840, customWidth || 1920)),
          height: Math.max(480, Math.min(2160, customHeight || 1080)),
          dpi: Math.max(120, Math.min(480, customDpi || 160)),
        }
      : PRESETS[presetIdx] || PRESETS[0];
  const activeFps = Math.max(30, Math.min(120, fps || 60));

  useEffect(() => {
    let unlistenDevices: (() => void) | undefined;
    let unlistenSession: (() => void) | undefined;

    listen<DiscoveredDevice[]>("dex4e1://devices", (e) => setDevices(e.payload)).then(
      (fn) => (unlistenDevices = fn)
    );
    listen<SessionState>("dex4e1://session", (e) => {
      setSession((prev) => {
        if (!prev.connected && e.payload.connected) setTab("session");
        return e.payload;
      });
    }).then((fn) => (unlistenSession = fn));

    invoke<DiscoveredDevice[]>("list_devices").then(setDevices).catch(() => {});
    invoke<SessionState>("get_session_state").then(setSession).catch(() => {});

    return () => {
      unlistenDevices?.();
      unlistenSession?.();
    };
  }, []);

  async function launch(targetHost: string, targetPort: number, pin?: string) {
    if (!targetHost.trim()) {
      setErrorMsg("Select a discovered phone or enter its IP address.");
      return;
    }
    setBusy(true);
    setErrorMsg("");
    const cfg: ConnectConfig = {
      host: targetHost.trim(),
      port: targetPort,
      width: activeRes.width,
      height: activeRes.height,
      dpi: activeRes.dpi,
      fps: activeFps,
      codec,
      bitrate_mbps: bitrateMbps,
      audio,
      screen_off: screenOff,
      fullscreen,
      pin,
    };

    try {
      const res = await invoke<ConnectResult>("connect_dex", { config: cfg });
      if (res.status === "ok") {
        setPinModal(null);
        setPinValue("");
        setTab("session");
      } else if (res.status === "pin_required" || res.status === "pin_invalid") {
        setPinModal({ host: targetHost.trim(), port: targetPort, msg: res.message });
      } else {
        setPinModal(null);
        setErrorMsg(res.message || `Connection failed (${res.status})`);
      }
    } catch (e) {
      setErrorMsg(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function disconnect() {
    await invoke("disconnect_dex").catch(() => {});
    setTab("connect");
  }

  async function toggleScreenOff() {
    const next = !session.screen_off;
    await invoke("set_phone_screen_off", { off: next }).catch(() => {});
    setSession((s) => ({ ...s, screen_off: next }));
  }

  async function toggleAudioMute() {
    const next = !session.audio_active;
    await invoke("set_audio_enabled", { enabled: next }).catch(() => {});
    setSession((s) => ({ ...s, audio_active: next }));
  }

  async function clearTokens() {
    await invoke("clear_saved_tokens").catch(() => {});
    setErrorMsg("Cleared saved PC tokens. Next Wi-Fi connection will ask for a PIN.");
  }

  const primaryDevice = devices[0];

  return (
    <div className="min-h-screen flex flex-col p-5 gap-4">
      {/* Top Bar */}
      <header className="flex items-center justify-between gap-4 pb-3 border-b border-[var(--border)]">
        <div className="flex items-center gap-3">
          <div className="w-9 h-9 rounded-xl bg-[var(--accent)] text-[var(--accent-fg)] flex items-center justify-center font-bold text-base shadow-sm">
            D
          </div>
          <div>
            <div className="font-semibold text-base leading-tight">DexForEvery1</div>
            <div className="text-xs text-[var(--muted)]">
              FlagshipLite Low-Latency DeX · Protocol v1
            </div>
          </div>
        </div>

        {/* Animated Segmented Tabs */}
        <nav className="flex items-center gap-1 p-1 rounded-xl bg-[var(--surface)] border border-[var(--border)]">
          {(
            [
              { id: "connect", label: "Connect", icon: Smartphone },
              { id: "session", label: "Live DeX", icon: Monitor },
              { id: "settings", label: "Settings", icon: Settings },
            ] as const
          ).map(({ id, label, icon: Icon }) => {
            const active = tab === id;
            return (
              <button
                key={id}
                onClick={() => setTab(id)}
                className="relative px-3.5 py-1.5 rounded-lg text-xs font-medium cursor-pointer flex items-center gap-1.5 transition-colors"
                style={{ color: active ? "var(--accent-fg)" : "var(--muted)" }}
              >
                {active && (
                  <motion.span
                    layoutId="active-tab-pill"
                    transition={SPRING}
                    className="absolute inset-0 rounded-lg bg-[var(--accent)]"
                  />
                )}
                <Icon className="w-3.5 h-3.5 relative z-10" />
                <span className="relative z-10">{label}</span>
              </button>
            );
          })}
        </nav>
      </header>

      {errorMsg && (
        <motion.div
          initial={{ opacity: 0, y: -6 }}
          animate={{ opacity: 1, y: 0 }}
          className="px-3.5 py-2.5 rounded-xl text-xs border border-[var(--danger)]/40 bg-[var(--danger)]/10 text-[var(--fg)] flex items-center justify-between"
        >
          <span>{errorMsg}</span>
          <button
            onClick={() => setErrorMsg("")}
            className="text-[var(--muted)] hover:text-[var(--fg)] cursor-pointer ml-3"
          >
            ✕
          </button>
        </motion.div>
      )}

      {/* Main Content */}
      <main className="flex-1">
        <AnimatePresence mode="wait">
          {tab === "connect" && (
            <motion.section
              key="connect"
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -8 }}
              transition={{ duration: 0.16 }}
              className="grid grid-cols-1 md:grid-cols-5 gap-4"
            >
              {/* Left: Discovered Phones + Manual IP */}
              <div className="md:col-span-3 space-y-3">
                <div className="rounded-2xl p-4 bg-[var(--surface)] border border-[var(--border)] space-y-3">
                  <div className="flex items-center justify-between">
                    <span className="text-xs font-medium text-[var(--muted)]">
                      Discovered FlagshipLite Phones
                    </span>
                    <span className="inline-flex items-center gap-1.5 text-xs text-[var(--success)]">
                      <span className="w-2 h-2 rounded-full bg-[var(--success)] animate-pulse" />
                      Listening on UDP 27184
                    </span>
                  </div>

                  {devices.length === 0 ? (
                    <div className="py-6 text-center text-xs text-[var(--muted)] space-y-1">
                      <div>No phone listening yet.</div>
                      <div>
                        Open the <strong>DeX</strong> quick tile on your phone and tap{" "}
                        <strong>Start listening</strong>.
                      </div>
                    </div>
                  ) : (
                    <div className="space-y-2">
                      {devices.map((d) => (
                        <motion.div
                          key={`${d.ip}:${d.port}`}
                          layout
                          initial={{ opacity: 0, scale: 0.98 }}
                          animate={{ opacity: 1, scale: 1 }}
                          className="p-3.5 rounded-xl bg-[var(--surface-elevated)] border border-[var(--border)] flex items-center justify-between gap-3"
                        >
                          <div className="space-y-0.5">
                            <div className="font-semibold text-sm flex items-center gap-2">
                              {d.transport === "usb" ? (
                                <Cable className="w-4 h-4 text-[var(--accent)]" />
                              ) : (
                                <Wifi className="w-4 h-4 text-[var(--accent)]" />
                              )}
                              <span>{d.device_name}</span>
                              <span className="text-xs font-normal text-[var(--muted)]">
                                {d.model}
                              </span>
                            </div>
                            <div className="text-xs text-[var(--muted)] font-mono">
                              {d.ip}:{d.port} · {d.transport.toUpperCase()} · {d.battery}%
                            </div>
                          </div>
                          <button
                            disabled={busy}
                            onClick={() => launch(d.ip, d.port)}
                            className="px-4 py-2 rounded-xl bg-[var(--accent)] text-[var(--accent-fg)] text-xs font-semibold cursor-pointer hover:opacity-90 transition-opacity disabled:opacity-50"
                          >
                            {busy ? "Connecting..." : "Launch DeX"}
                          </button>
                        </motion.div>
                      ))}
                    </div>
                  )}
                </div>

                {/* Manual IP fallback */}
                <div className="rounded-2xl p-4 bg-[var(--surface)] border border-[var(--border)] space-y-2.5">
                  <div className="text-xs font-medium text-[var(--muted)]">
                    Direct IP / Custom Port
                  </div>
                  <div className="flex gap-2">
                    <input
                      value={manualHost}
                      onChange={(e) => setManualHost(e.target.value)}
                      placeholder="192.168.1.4 or 192.168.42.129"
                      className="flex-1 px-3 py-2 rounded-xl bg-[var(--surface-elevated)] border border-[var(--border)] text-xs font-mono outline-none focus:border-[var(--accent)]"
                    />
                    <input
                      type="number"
                      value={port}
                      onChange={(e) => setPort(Number(e.target.value) || 27183)}
                      className="w-24 px-3 py-2 rounded-xl bg-[var(--surface-elevated)] border border-[var(--border)] text-xs font-mono outline-none focus:border-[var(--accent)]"
                    />
                    <button
                      disabled={busy}
                      onClick={() => launch(manualHost || primaryDevice?.ip || "", port)}
                      className="px-4 py-2 rounded-xl bg-[var(--accent)] text-[var(--accent-fg)] text-xs font-semibold cursor-pointer hover:opacity-90 disabled:opacity-50"
                    >
                      Connect
                    </button>
                  </div>
                </div>
              </div>

              {/* Right: Quick Session Options */}
              <div className="md:col-span-2 rounded-2xl p-4 bg-[var(--surface)] border border-[var(--border)] flex flex-col justify-between gap-4">
                <div className="space-y-3">
                  <div className="text-xs font-medium text-[var(--muted)]">Quick Options</div>

                  <div className="space-y-2 text-xs">
                    <label className="flex items-center justify-between py-1 cursor-pointer">
                      <span>Forward 48 kHz audio</span>
                      <input
                        type="checkbox"
                        checked={audio}
                        onChange={(e) => setAudio(e.target.checked)}
                        className="accent-[var(--accent)]"
                      />
                    </label>
                    <label className="flex items-center justify-between py-1 cursor-pointer">
                      <span>Turn phone screen off</span>
                      <input
                        type="checkbox"
                        checked={screenOff}
                        onChange={(e) => setScreenOff(e.target.checked)}
                        className="accent-[var(--accent)]"
                      />
                    </label>
                    <label className="flex items-center justify-between py-1 cursor-pointer">
                      <span>Start in fullscreen</span>
                      <input
                        type="checkbox"
                        checked={fullscreen}
                        onChange={(e) => setFullscreen(e.target.checked)}
                        className="accent-[var(--accent)]"
                      />
                    </label>
                  </div>
                </div>

                <div className="pt-3 border-t border-[var(--border)] text-xs text-[var(--muted)] space-y-1">
                  <div className="flex justify-between">
                    <span>Stream</span>
                    <span className="font-mono text-[var(--fg)]">
                      {activeRes.width}×{activeRes.height} · {activeFps} fps
                    </span>
                  </div>
                  <div className="flex justify-between">
                    <span>Encoder</span>
                    <span className="font-mono text-[var(--fg)]">
                      {codec.toUpperCase()} · {bitrateMbps} Mbps
                    </span>
                  </div>
                </div>
              </div>
            </motion.section>
          )}

          {tab === "session" && (
            <motion.section
              key="session"
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -8 }}
              transition={{ duration: 0.16 }}
              className="rounded-2xl p-5 bg-[var(--surface)] border border-[var(--border)] space-y-5"
            >
              {!session.connected ? (
                <div className="py-10 text-center text-xs text-[var(--muted)] space-y-2">
                  <Monitor className="w-8 h-8 mx-auto opacity-50" />
                  <div>No active DeX session. Connect to a phone from the Connect tab.</div>
                </div>
              ) : (
                <>
                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <div>
                      <div className="text-sm font-semibold flex items-center gap-2">
                        <span className="w-2.5 h-2.5 rounded-full bg-[var(--success)]" />
                        <span>Connected to {session.host}:{session.port}</span>
                      </div>
                      <div className="text-xs text-[var(--muted)] font-mono mt-0.5">
                        {session.width}×{session.height} · {session.codec.toUpperCase()} ·{" "}
                        {session.decoded_fps.toFixed(0)} fps · RTT {session.rtt_ms.toFixed(1)} ms
                      </div>
                    </div>

                    <button
                      onClick={disconnect}
                      className="px-4 py-2 rounded-xl bg-[var(--danger)] text-white text-xs font-semibold flex items-center gap-1.5 cursor-pointer hover:opacity-90"
                    >
                      <Power className="w-3.5 h-3.5" />
                      End Session
                    </button>
                  </div>

                  <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 text-xs">
                    <button
                      onClick={toggleAudioMute}
                      className="p-3.5 rounded-xl bg-[var(--surface-elevated)] border border-[var(--border)] flex items-center justify-between cursor-pointer hover:border-[var(--accent)]"
                    >
                      <span>PC Audio</span>
                      {session.audio_active ? (
                        <Volume2 className="w-4 h-4 text-[var(--success)]" />
                      ) : (
                        <VolumeX className="w-4 h-4 text-[var(--muted)]" />
                      )}
                    </button>

                    <button
                      onClick={toggleScreenOff}
                      className="p-3.5 rounded-xl bg-[var(--surface-elevated)] border border-[var(--border)] flex items-center justify-between cursor-pointer hover:border-[var(--accent)]"
                    >
                      <span>Phone Screen</span>
                      <span className="font-mono text-[var(--muted)]">
                        {session.screen_off ? "Off" : "On"}
                      </span>
                    </button>

                    <button
                      onClick={() => invoke("request_keyframe").catch(() => {})}
                      className="p-3.5 rounded-xl bg-[var(--surface-elevated)] border border-[var(--border)] flex items-center justify-between cursor-pointer hover:border-[var(--accent)]"
                    >
                      <span>Refresh Frame</span>
                      <RefreshCw className="w-4 h-4 text-[var(--accent)]" />
                    </button>
                  </div>
                </>
              )}
            </motion.section>
          )}

          {tab === "settings" && (
            <motion.section
              key="settings"
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -8 }}
              transition={{ duration: 0.16 }}
              className="grid grid-cols-1 md:grid-cols-2 gap-4 text-xs"
            >
              <div className="rounded-2xl p-4 bg-[var(--surface)] border border-[var(--border)] space-y-3">
                <div className="font-semibold text-sm">Video & Network</div>

                <div className="flex items-center justify-between gap-2">
                  <span className="text-[var(--muted)]">Resolution & DPI</span>
                  <select
                    value={presetIdx}
                    onChange={(e) => setPresetIdx(Number(e.target.value))}
                    className="px-2.5 py-1.5 rounded-lg bg-[var(--surface-elevated)] border border-[var(--border)] outline-none"
                  >
                    {PRESETS.map((p, idx) => (
                      <option key={p.label} value={idx}>
                        {p.label}
                      </option>
                    ))}
                    <option value={-1}>Custom...</option>
                  </select>
                </div>

                {presetIdx === -1 && (
                  <div className="grid grid-cols-3 gap-2">
                    <label className="space-y-1">
                      <span className="text-[var(--muted)] block">Width</span>
                      <input
                        type="number"
                        min={640}
                        max={3840}
                        value={customWidth}
                        onChange={(e) => setCustomWidth(Number(e.target.value))}
                        className="w-full px-2 py-1.5 rounded-lg bg-[var(--surface-elevated)] border border-[var(--border)] font-mono outline-none"
                      />
                    </label>
                    <label className="space-y-1">
                      <span className="text-[var(--muted)] block">Height</span>
                      <input
                        type="number"
                        min={480}
                        max={2160}
                        value={customHeight}
                        onChange={(e) => setCustomHeight(Number(e.target.value))}
                        className="w-full px-2 py-1.5 rounded-lg bg-[var(--surface-elevated)] border border-[var(--border)] font-mono outline-none"
                      />
                    </label>
                    <label className="space-y-1">
                      <span className="text-[var(--muted)] block">DPI</span>
                      <input
                        type="number"
                        min={120}
                        max={480}
                        value={customDpi}
                        onChange={(e) => setCustomDpi(Number(e.target.value))}
                        className="w-full px-2 py-1.5 rounded-lg bg-[var(--surface-elevated)] border border-[var(--border)] font-mono outline-none"
                      />
                    </label>
                  </div>
                )}

                <div className="flex items-center justify-between gap-2">
                  <span className="text-[var(--muted)]">Codec</span>
                  <select
                    value={codec}
                    onChange={(e) => setCodec(e.target.value as CodecId)}
                    className="px-2.5 py-1.5 rounded-lg bg-[var(--surface-elevated)] border border-[var(--border)] outline-none"
                  >
                    <option value="h265">H.265 (HEVC · Recommended)</option>
                    <option value="h264">H.264 (AVC Fallback)</option>
                  </select>
                </div>

                <div className="flex items-center justify-between gap-2">
                  <span className="text-[var(--muted)]">Frame Rate (30–120)</span>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => setFps(60)}
                      className="px-2 py-1 rounded-lg border border-[var(--border)] cursor-pointer"
                      style={{
                        borderColor: fps === 60 ? "var(--accent)" : "var(--border)",
                      }}
                    >
                      60
                    </button>
                    <button
                      type="button"
                      onClick={() => setFps(120)}
                      className="px-2 py-1 rounded-lg border border-[var(--border)] cursor-pointer"
                      style={{
                        borderColor: fps === 120 ? "var(--accent)" : "var(--border)",
                      }}
                    >
                      120
                    </button>
                    <input
                      type="number"
                      min={30}
                      max={120}
                      value={fps}
                      onChange={(e) => setFps(Number(e.target.value))}
                      className="w-16 px-2 py-1 rounded-lg bg-[var(--surface-elevated)] border border-[var(--border)] font-mono outline-none text-center"
                    />
                  </div>
                </div>

                <div className="space-y-1">
                  <div className="flex justify-between">
                    <span className="text-[var(--muted)]">Bitrate</span>
                    <span className="font-mono">{bitrateMbps} Mbps</span>
                  </div>
                  <input
                    type="range"
                    min={10}
                    max={60}
                    value={bitrateMbps}
                    onChange={(e) => setBitrateMbps(Number(e.target.value))}
                    className="w-full accent-[var(--accent)]"
                  />
                </div>
              </div>

              <div className="rounded-2xl p-4 bg-[var(--surface)] border border-[var(--border)] space-y-4">
                <div className="font-semibold text-sm">Appearance & Trust</div>

                <div className="space-y-2">
                  <div className="text-[var(--muted)]">Theme</div>
                  <div className="grid grid-cols-2 gap-2">
                    {THEMES.map((t) => (
                      <button
                        key={t.id}
                        onClick={() => setTheme(t.id)}
                        className="px-3 py-2 rounded-xl border text-left cursor-pointer transition-colors"
                        style={{
                          borderColor:
                            theme === t.id ? "var(--accent)" : "var(--border)",
                          background:
                            theme === t.id
                              ? "var(--surface-elevated)"
                              : "transparent",
                        }}
                      >
                        {t.name}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="space-y-1.5 pt-2 border-t border-[var(--border)]">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-[var(--muted)]">Input Lock Release Key</span>
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() => setRecordingRelease((r) => !r)}
                        className="px-2.5 py-1.5 rounded-lg border font-mono text-xs cursor-pointer transition-colors"
                        style={{
                          borderColor: recordingRelease ? "var(--accent)" : "var(--border)",
                          background: "var(--surface-elevated)",
                        }}
                      >
                        {recordingRelease ? "Press any key..." : releaseKey.label}
                      </button>
                      {releaseKey.vk !== 0x91 || releaseKey.mods !== 0 ? (
                        <button
                          type="button"
                          onClick={() => {
                            setRecordingRelease(false);
                            setReleaseKey({ vk: 0x91, mods: 0, label: "ScrollLock" });
                          }}
                          className="px-2 py-1.5 rounded-lg border border-[var(--border)] text-[var(--muted)] hover:text-[var(--fg)] text-xs cursor-pointer"
                        >
                          Reset
                        </button>
                      ) : null}
                    </div>
                  </div>
                  <div className="text-[11px] text-[var(--muted)]">
                    Click inside DeX to grab mouse &amp; system keys; press Release Key or switch windows to release. Ctrl+Alt+Pause always works as fallback.
                  </div>
                </div>

                <div className="pt-2 border-t border-[var(--border)]">
                  <button
                    onClick={clearTokens}
                    className="w-full px-3 py-2 rounded-xl border border-[var(--danger)]/40 text-[var(--danger)] flex items-center justify-center gap-1.5 cursor-pointer hover:bg-[var(--danger)]/10"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                    Forget saved pairing tokens on this PC
                  </button>
                </div>
              </div>
            </motion.section>
          )}
        </AnimatePresence>
      </main>

      {/* 4-Digit PIN Pairing Modal */}
      <AnimatePresence>
        {pinModal && (
          <motion.div
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            className="fixed inset-0 bg-black/60 backdrop-blur-sm flex items-center justify-center p-4 z-50"
          >
            <motion.div
              initial={{ scale: 0.94, opacity: 0 }}
              animate={{ scale: 1, opacity: 1 }}
              exit={{ scale: 0.94, opacity: 0 }}
              transition={SPRING}
              className="w-full max-w-sm rounded-2xl p-5 bg-[var(--surface-elevated)] border border-[var(--border)] space-y-4"
            >
              <div className="flex items-center gap-2 font-semibold text-sm">
                <KeyRound className="w-4 h-4 text-[var(--accent)]" />
                <span>Pair with phone</span>
              </div>
              <p className="text-xs text-[var(--muted)]">{pinModal.msg}</p>
              <input
                autoFocus
                maxLength={4}
                value={pinValue}
                onChange={(e) => setPinValue(e.target.value.replace(/\D/g, ""))}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && pinValue.length === 4) {
                    launch(pinModal.host, pinModal.port, pinValue);
                  }
                }}
                placeholder="0000"
                className="w-full text-center tracking-[0.5em] text-2xl font-mono py-2.5 rounded-xl bg-[var(--bg)] border border-[var(--border)] outline-none focus:border-[var(--accent)]"
              />
              <div className="flex justify-end gap-2">
                <button
                  onClick={() => {
                    setPinModal(null);
                    setPinValue("");
                  }}
                  className="px-3.5 py-2 rounded-xl text-xs text-[var(--muted)] hover:text-[var(--fg)] cursor-pointer"
                >
                  Cancel
                </button>
                <button
                  disabled={busy || pinValue.length !== 4}
                  onClick={() => launch(pinModal.host, pinModal.port, pinValue)}
                  className="px-4 py-2 rounded-xl bg-[var(--accent)] text-[var(--accent-fg)] text-xs font-semibold cursor-pointer disabled:opacity-50"
                >
                  Pair & Launch
                </button>
              </div>
            </motion.div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
