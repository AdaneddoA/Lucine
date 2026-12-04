export type Rgb = [number, number, number];

export interface Params {
  speed: number;
  brightness: number;
  color_a: Rgb;
  color_b: Rgb;
  scale: number;
}

export interface DeviceSettings {
  effect: string;
  params: Params;
  enabled: boolean;
  strip_leds: number[];
  /** Copia l'effetto della scheda madre invece di usare il proprio. */
  sync: boolean;
}

export interface LedSpec {
  zone: string;
  index: number;
  x: number;
  y: number;
}

export interface EffectInfo {
  id: string;
  name: string;
  description: string;
  uses_color_a: boolean;
  uses_color_b: boolean;
  uses_scale: boolean;
}

export interface DeviceState {
  id: string;
  name: string;
  subtitle: string;
  ready: boolean;
  note: string;
  /** Nomi delle strisce LED regolabili (es. JRAINBOW1, JRAINBOW2). */
  strip_names: string[];
  /** LED predefiniti di ciascuna striscia, e perché (per ricordarli dopo averli cambiati). */
  strip_defaults: number[];
  strip_default_note: string;
  /** Un solo LED verde: si regola solo la luminosità (niente effetti né colori). */
  brightness_only: boolean;
  /** Id del componente di cui questo copia l'effetto (nessun effetto proprio). */
  sync_with: string | null;
  /** La sincronizzazione è un'opzione che l'utente accende (altrimenti è sempre attiva). */
  sync_optional: boolean;
  settings: DeviceSettings | null;
  layout: LedSpec[];
}

export interface EngineState {
  devices: DeviceState[];
  effects: EffectInfo[];
}

export interface Frame {
  device: string;
  colors: number[];
  fps: number;
  sending: boolean;
  enabled: boolean;
  error: string | null;
}

export type FanProfile = "auto" | "silent" | "balanced" | "performance";
export type FanChannelMode = "profile" | "auto" | "fixed";

export interface FanChannelSetting {
  mode: FanChannelMode;
  fixed: number;
}

export interface FanSettings {
  profile: FanProfile;
  channels: FanChannelSetting[];
}

export interface FanChannelState {
  id: number;
  name: string;
  kind: "pump" | "fan";
  label: string;
  rpm: number;
  percent: number;
  connected: boolean;
  controlled: boolean;
  target: number | null;
  stalled: boolean;
  floor: number;
}

export interface FanSensor {
  name: string;
  celsius: number;
}

export interface FanState {
  settings: FanSettings;
  ready: boolean;
  error: string | null;
  needs_admin: boolean;
  needs_driver: boolean;
  temp: number;
  emergency: boolean;
  sensors: FanSensor[];
  channels: FanChannelState[];
}

export type LcdTheme = "system" | "clock" | "temps" | "load" | "hottest" | "rings" | "image";

/** Quale parte dell'immagine si vede: zoom 1 = il lato corto riempie lo schermo; x e y = punto al centro (0..1). */
export interface LcdPlacement {
  zoom: number;
  x: number;
  y: number;
}

export interface LcdSettings {
  enabled: boolean;
  theme: LcdTheme;
  brightness: number;
  rotation: number;
  placement: LcdPlacement;
}

export interface LcdMedia {
  name: string;
  width: number;
  height: number;
  animated: boolean;
  mime: string;
  bytes: number;
}

export interface LcdState {
  settings: LcdSettings;
  media: LcdMedia | null;
  connected: boolean;
  model: string | null;
  error: string | null;
  media_error: string | null;
  cpu_temp: number | null;
  gpu_temp: number | null;
  cpu_load: number | null;
  gpu_load: number | null;
}

/** Come è impostato un componente dentro un preset. */
export interface Look {
  effect: string;
  params: Params;
  sync: boolean;
}

export interface Preset {
  id: string;
  name: string;
  looks: Record<string, Look>;
}

export interface PresetList {
  presets: Preset[];
  /** Il preset uguale a quello che c'è adesso sui componenti, se esiste. */
  active: string | null;
}

export interface PresetApplied {
  engine: EngineState;
  skipped: string[];
  list: PresetList;
}

export type StartupKind = "run_user" | "run_system" | "folder_user" | "folder_system" | "task";

/** Un programma che parte con Windows. */
export interface StartupEntry {
  id: string;
  name: string;
  /** Nome tecnico (voce di registro, file o attività). */
  original: string;
  command: string;
  kind: StartupKind;
  enabled: boolean;
  /** Perché non si può cambiare da qui. */
  locked: string | null;
}
