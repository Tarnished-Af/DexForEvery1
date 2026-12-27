export type ThemeId = "mica-dark" | "oneui-blue" | "amoled" | "light";
export type CodecId = "h265" | "h264";

export interface DiscoveredDevice {
  ip: string;
  port: number;
  device_name: string;
  model: string;
  flagshiplite_version: string;
  battery: number;
  transport: "wifi" | "usb" | string;
  pairing_required: boolean;
  protocol_version: number;
  last_seen_ms: number;
}

export interface ConnectConfig {
  host: string;
  port: number;
  width: number;
  height: number;
  dpi: number;
  fps: number;
  codec: CodecId;
  bitrate_mbps: number;
  audio: boolean;
  screen_off: boolean;
  fullscreen: boolean;
  pin?: string;
}

export interface SessionState {
  connected: boolean;
  host: string;
  port: number;
  width: number;
  height: number;
  fps: number;
  codec: string;
  audio_active: boolean;
  screen_off: boolean;
  rtt_ms: number;
  decoded_fps: number;
}

export interface ConnectResult {
  status: "ok" | "pin_required" | "pin_invalid" | "version_mismatch" | "error";
  message: string;
}
