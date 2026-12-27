import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { motion } from "framer-motion";
import {
  Camera,
  GripVertical,
  Keyboard,
  Maximize2,
  Minimize2,
  Minus,
  Pin,
  PinOff,
  Smartphone,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";

interface TopBarState {
  visible: boolean;
  pinned: boolean;
  keys_captured: boolean;
  audio_active: boolean;
  screen_off: boolean;
  fullscreen: boolean;
  rtt_ms: number;
  decoded_fps: number;
}

const SPRING = { type: "spring", stiffness: 460, damping: 34 } as const;

export default function TopBar() {
  const [st, setSt] = useState<TopBarState>({
    visible: true,
    pinned: false,
    keys_captured: false,
    audio_active: true,
    screen_off: false,
    fullscreen: true,
    rtt_ms: 0,
    decoded_fps: 60,
  });
  const [shotFlash, setShotFlash] = useState(false);

  useEffect(() => {
    document.documentElement.classList.add("topbar-transparent");
    let unlisten: (() => void) | undefined;
    listen<TopBarState>("dex4e1://topbar", (e) => setSt(e.payload)).then(
      (fn) => (unlisten = fn)
    );
    return () => {
      unlisten?.();
    };
  }, []);

  function act(name: string) {
    if (name === "shot") {
      setShotFlash(true);
      setTimeout(() => setShotFlash(false), 600);
    }
    invoke("topbar_action", { action: name }).catch(() => {});
  }

  return (
    <div className="w-full h-full flex justify-center items-start pt-2 bg-transparent overflow-hidden">
      <motion.div
        initial={false}
        animate={{
          y: st.visible || st.pinned ? 0 : -56,
          opacity: st.visible || st.pinned ? 1 : 0,
        }}
        transition={SPRING}
        className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-2xl border border-white/15 bg-[#121620]/85 backdrop-blur-xl shadow-[0_10px_30px_rgba(0,0,0,0.45)] text-xs text-slate-100"
      >
        {/* Drag Handle (drag anywhere along top edge like MSTSC) */}
        <div
          data-tauri-drag-region
          title="Drag to move bar"
          className="inline-flex items-center justify-center w-6 h-8 rounded-lg text-slate-400 hover:text-white cursor-grab active:cursor-grabbing"
        >
          <GripVertical className="w-3.5 h-3.5 pointer-events-none" />
        </div>

        {/* Pin */}
        <button
          onClick={() => act("pin")}
          title={st.pinned ? "Unpin (auto-hide)" : "Pin bar open"}
          className={`inline-flex items-center gap-1.5 h-8 px-2.5 rounded-xl cursor-pointer transition-colors ${
            st.pinned
              ? "bg-blue-600 text-white shadow-sm"
              : "text-slate-300 hover:bg-white/10 hover:text-white"
          }`}
        >
          {st.pinned ? <Pin className="w-3.5 h-3.5" /> : <PinOff className="w-3.5 h-3.5" />}
        </button>

        {/* Live Telemetry Pill */}
        <div className="inline-flex items-center gap-2 px-2.5 h-8 rounded-xl bg-white/5 border border-white/10 font-mono text-[11px] text-slate-200">
          <span className="w-2 h-2 rounded-full bg-emerald-400 shadow-[0_0_8px_#34d399]" />
          <span>{Math.round(st.decoded_fps || 60)} fps</span>
          <span className="text-white/25">·</span>
          <span>{st.rtt_ms > 0 ? `${st.rtt_ms.toFixed(0)} ms` : "E2E"}</span>
        </div>

        <span className="h-5 w-px bg-white/12 mx-0.5" />

        {/* Forward All Keybinds */}
        <button
          onClick={() => act("keys")}
          title="Forward Win, Alt+Tab, Alt+F4 to DeX (Ctrl+Alt+Pause to release)"
          className={`inline-flex items-center gap-1.5 h-8 px-3 rounded-xl font-medium cursor-pointer transition-colors ${
            st.keys_captured
              ? "bg-blue-600 text-white shadow-sm"
              : "text-slate-200 hover:bg-white/10 hover:text-white"
          }`}
        >
          <Keyboard className="w-3.5 h-3.5" />
          <span>{st.keys_captured ? "Keys On" : "Keys"}</span>
        </button>

        {/* Audio Mute */}
        <button
          onClick={() => act("audio")}
          title={st.audio_active ? "Mute PC audio" : "Unmute PC audio"}
          className={`inline-flex items-center gap-1.5 h-8 px-2.5 rounded-xl cursor-pointer transition-colors ${
            st.audio_active
              ? "text-slate-200 hover:bg-white/10 hover:text-white"
              : "text-slate-400 bg-white/5 hover:bg-white/10"
          }`}
        >
          {st.audio_active ? <Volume2 className="w-3.5 h-3.5" /> : <VolumeX className="w-3.5 h-3.5" />}
          <span>{st.audio_active ? "Audio" : "Muted"}</span>
        </button>

        {/* Phone Screen Off/On */}
        <button
          onClick={() => act("screen")}
          title={st.screen_off ? "Turn phone screen on" : "Turn phone screen off"}
          className={`inline-flex items-center gap-1.5 h-8 px-2.5 rounded-xl cursor-pointer transition-colors ${
            st.screen_off
              ? "text-slate-200 hover:bg-white/10 hover:text-white"
              : "text-amber-300 bg-amber-500/15 hover:bg-amber-500/25"
          }`}
        >
          <Smartphone className="w-3.5 h-3.5" />
          <span>{st.screen_off ? "Scr Off" : "Scr On"}</span>
        </button>

        {/* Screenshot */}
        <button
          onClick={() => act("shot")}
          title="Save PNG screenshot to Pictures/DexForEvery1"
          className={`inline-flex items-center gap-1.5 h-8 px-2.5 rounded-xl cursor-pointer transition-colors ${
            shotFlash
              ? "bg-emerald-600 text-white"
              : "text-slate-200 hover:bg-white/10 hover:text-white"
          }`}
        >
          <Camera className="w-3.5 h-3.5" />
          <span>{shotFlash ? "Saved" : "Shot"}</span>
        </button>

        <span className="h-5 w-px bg-white/12 mx-0.5" />

        {/* Window Controls */}
        <button
          onClick={() => act("minimize")}
          title="Minimize DeX window"
          className="inline-flex items-center justify-center w-8 h-8 rounded-xl text-slate-300 hover:bg-white/10 hover:text-white cursor-pointer transition-colors"
        >
          <Minus className="w-3.5 h-3.5" />
        </button>

        <button
          onClick={() => act("fullscreen")}
          title="Toggle Windowed / Fullscreen (F11)"
          className="inline-flex items-center justify-center w-8 h-8 rounded-xl text-slate-300 hover:bg-white/10 hover:text-white cursor-pointer transition-colors"
        >
          {st.fullscreen ? <Minimize2 className="w-3.5 h-3.5" /> : <Maximize2 className="w-3.5 h-3.5" />}
        </button>

        <button
          onClick={() => act("disconnect")}
          title="Disconnect DeX"
          className="inline-flex items-center justify-center w-8 h-8 rounded-xl bg-red-500/20 text-red-300 hover:bg-red-600 hover:text-white cursor-pointer transition-colors"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </motion.div>
    </div>
  );
}
