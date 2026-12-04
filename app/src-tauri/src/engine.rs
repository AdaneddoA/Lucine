//! Motore degli effetti.
//!
//! Un effetto è una funzione `colore = f(posizione, tempo, parametri)`: ogni LED ha una posizione
//! (x, y) in [0, 1]. Ogni componente (scheda madre, RAM, tastiera…) ha le *sue* impostazioni:
//! effetto, colori, velocità e un interruttore che decide se il motore lo pilota davvero.
//! Il motore gira in un thread a ~30 fps, manda i colori all'anteprima nella finestra e, per i
//! componenti accesi, anche all'hardware. L'anteprima funziona anche senza hardware.

use std::{
    collections::BTreeMap,
    f32::consts::TAU,
    fs,
    rc::Rc,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    color::{hsv, lerp, scale},
    drivers::{
        Rgb,
        corsair_dram::{self, Dimm, EffectConfig},
        msi_mystic::MsiMystic,
        pawnio::{PawnIo, PawnIoError, PiixBus},
        razer_mouse::RazerMouse,
        sinowealth_kbd::SinowealthKbd,
        smbus::Smbus,
    },
    logging::data_dir,
};

const TARGET_FPS: f32 = 30.0;
const UI_FPS: f32 = 20.0;
const MAX_STRIP_LEDS: usize = 200;
/// Colore del LED del mouse (è verde e basta: del mouse si regola solo la luminosità).
const FIXED_GREEN: Rgb = [0, 255, 0];
/// LED predefiniti delle strisce della scheda madre (JRAINBOW1, JRAINBOW2): la configurazione
/// dell'utente. Vedi `MSI_STRIP_DEFAULT_NOTE` per il perché di ogni numero.
const MSI_STRIP_DEFAULTS: [usize; 2] = [70, 24];

/// Riga mostrata nella pagina per ricordare i predefiniti anche dopo averli cambiati.
const MSI_STRIP_DEFAULT_NOTE: &str = "Predefiniti: JRAINBOW1 70 (Lian Li 40 + dissipatore ~30) · JRAINBOW2 24 (3 Corsair × 8).";

// ---------------------------------------------------------------------------------------------
// Componenti
// ---------------------------------------------------------------------------------------------

/// Un componente del PC che Lucine conosce.
struct DeviceDef {
    id: &'static str,
    name: &'static str,
    subtitle: &'static str,
    /// Il driver esiste ed è utilizzabile.
    ready: bool,
    /// Per i componenti non ancora pronti: perché e cosa manca.
    note: &'static str,
    /// Nomi delle strisce LED regolabili (per la scheda MSI: JRAINBOW1 e JRAINBOW2).
    strip_names: &'static [&'static str],
    /// LED predefiniti di ciascuna striscia (stessa lunghezza di `strip_names`).
    strip_defaults: &'static [usize],
    /// Spiegazione dei valori predefiniti, mostrata nella pagina.
    strip_default_note: &'static str,
    /// Se presente, il componente non ha un effetto suo: copia quello di questo altro componente.
    sync_with: Option<&'static str>,
    /// La sincronizzazione si può accendere e spegnere (`DeviceSettings::sync`). Se è `false` e
    /// `sync_with` c'è, il componente è sempre sincronizzato.
    sync_optional: bool,
    /// Un solo LED di colore fisso (verde) di cui si regola solo la luminosità: niente effetti né colori.
    brightness_only: bool,
}

impl DeviceDef {
    /// Questo componente, con queste impostazioni, copia l'effetto di un altro componente?
    fn synced_with(&self, settings: &DeviceSettings) -> Option<&'static str> {
        self.sync_with.filter(|_| !self.sync_optional || settings.sync)
    }

    fn strips(&self) -> usize {
        self.strip_names.len()
    }
}

const DEVICES: &[DeviceDef] = &[
    DeviceDef {
        id: "msi-board",
        name: "Scheda madre",
        subtitle: "MSI B650 Gaming Plus WiFi · 2 × JRGB, 2 × JRAINBOW",
        ready: true,
        note: "",
        strip_names: &["JRAINBOW1", "JRAINBOW2"],
        strip_defaults: &MSI_STRIP_DEFAULTS,
        strip_default_note: MSI_STRIP_DEFAULT_NOTE,
        sync_with: None,
        sync_optional: false,
        brightness_only: false,
    },
    DeviceDef {
        id: "ram",
        name: "Memoria RAM",
        subtitle: "Corsair Vengeance RGB DDR5 · 2 moduli × 10 LED",
        ready: true,
        note: "",
        strip_names: &[],
        strip_defaults: &[],
        strip_default_note: "",
        sync_with: Some("msi-board"),
        sync_optional: true,
        brightness_only: false,
    },
    DeviceDef {
        id: "keyboard",
        name: "Tastiera",
        subtitle: "Sinowealth 258A:010C · segue la scheda madre",
        ready: true,
        note: "",
        strip_names: &[],
        strip_defaults: &[],
        strip_default_note: "",
        sync_with: Some("msi-board"),
        sync_optional: false,
        brightness_only: false,
    },
    DeviceDef {
        id: "mouse",
        name: "Mouse",
        subtitle: "Razer DeathAdder Essential · un LED verde",
        ready: true,
        note: "",
        strip_names: &[],
        strip_defaults: &[],
        strip_default_note: "",
        sync_with: None,
        sync_optional: false,
        brightness_only: true,
    },
];

fn device_def(id: &str) -> Option<&'static DeviceDef> {
    DEVICES.iter().find(|d| d.id == id)
}

// ---------------------------------------------------------------------------------------------
// Impostazioni
// ---------------------------------------------------------------------------------------------

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Params {
    /// Velocità dell'animazione (1.0 = normale).
    pub speed: f32,
    /// Luminosità globale, 0..1.
    pub brightness: f32,
    pub color_a: Rgb,
    pub color_b: Rgb,
    /// Dimensione/lunghezza dell'effetto (1.0 = normale).
    pub scale: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self { speed: 1.0, brightness: 1.0, color_a: [255, 0, 80], color_b: [0, 120, 255], scale: 1.0 }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    pub effect: String,
    pub params: Params,
    /// Il motore pilota davvero il componente (altrimenti solo anteprima). Si ricorda tra un avvio
    /// e l'altro; se il componente dà errore il motore lo spegne da solo.
    pub enabled: bool,
    /// Numero di LED di ciascuna striscia (scheda MSI: JRAINBOW1, JRAINBOW2).
    pub strip_leds: Vec<usize>,
    /// Copia l'effetto della scheda madre invece di usare il proprio (solo per i componenti che lo prevedono).
    pub sync: bool,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            effect: "rainbow".into(),
            params: Params::default(),
            enabled: false,
            strip_leds: MSI_STRIP_DEFAULTS.to_vec(),
            sync: false,
        }
    }
}

impl DeviceSettings {
    fn for_def(def: &DeviceDef) -> Self {
        let mut s = Self { strip_leds: def.strip_defaults.to_vec(), ..Self::default() };
        if def.brightness_only {
            s.force_fixed_green();
            s.params.brightness = 127.0 / 255.0; // come lo trovi di fabbrica
        }
        s
    }

    /// Un componente a luminosità sola ha sempre l'effetto "colore fisso" verde.
    fn force_fixed_green(&mut self) {
        self.effect = "solid".into();
        self.params.color_a = FIXED_GREEN;
    }

    fn sanitize(&mut self, def: &DeviceDef) -> Result<(), String> {
        if def.brightness_only {
            self.force_fixed_green();
        }
        if !EFFECTS.iter().any(|e| e.id == self.effect) {
            return Err(format!("effetto sconosciuto: {}", self.effect));
        }
        let p = &mut self.params;
        p.speed = p.speed.clamp(0.05, 8.0);
        p.brightness = p.brightness.clamp(0.0, 1.0);
        p.scale = p.scale.clamp(0.1, 5.0);
        if self.strip_leds.len() != def.strips() {
            tracing::warn!("{}: {} strisce invece di {}, uso i valori di default", def.id, self.strip_leds.len(), def.strips());
            self.strip_leds = def.strip_defaults.to_vec();
        }
        for n in &mut self.strip_leds {
            *n = (*n).clamp(1, MAX_STRIP_LEDS);
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    pub devices: BTreeMap<String, DeviceSettings>,
}

/// Formato della versione precedente: un solo effetto, solo per la scheda MSI.
#[derive(Deserialize)]
#[serde(default)]
struct LegacySettings {
    effect: String,
    params: Params,
    rainbow_leds: [usize; 2],
}

impl Default for LegacySettings {
    fn default() -> Self {
        Self { effect: "rainbow".into(), params: Params::default(), rainbow_leds: MSI_STRIP_DEFAULTS }
    }
}

impl Settings {
    /// Tiene solo i componenti pronti, aggiunge quelli mancanti e corregge i valori fuori range.
    fn sanitize(&mut self) {
        self.devices.retain(|id, _| device_def(id).is_some_and(|d| d.ready));
        for def in DEVICES.iter().filter(|d| d.ready) {
            let entry = self.devices.entry(def.id.to_string()).or_insert_with(|| DeviceSettings::for_def(def));
            if let Err(e) = entry.sanitize(def) {
                tracing::warn!("Impostazioni di {} non valide ({e}): uso quelle di default", def.id);
                *entry = DeviceSettings::for_def(def);
            }
        }
    }
}

fn parse_settings(text: &str) -> Result<Settings, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if value.get("devices").is_some() {
        return serde_json::from_value(value).map_err(|e| e.to_string());
    }
    let old: LegacySettings = serde_json::from_value(value).map_err(|e| e.to_string())?;
    tracing::info!("Impostazioni del vecchio formato: le converto");
    let mut settings = Settings::default();
    settings.devices.insert(
        "msi-board".into(),
        DeviceSettings { effect: old.effect, params: old.params, enabled: false, strip_leds: old.rainbow_leds.to_vec(), sync: false },
    );
    Ok(settings)
}

fn settings_path() -> std::path::PathBuf {
    data_dir().join("settings.json")
}

fn load_settings() -> Settings {
    let path = settings_path();
    let mut settings = match fs::read_to_string(&path) {
        Ok(text) => parse_settings(&text).unwrap_or_else(|e| {
            tracing::warn!("Impostazioni illeggibili in {}, uso quelle di default: {e}", path.display());
            Settings::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
        Err(e) => {
            tracing::warn!("Impostazioni non lette da {}: {e}", path.display());
            Settings::default()
        }
    };
    settings.sanitize();
    settings
}

fn save_settings(settings: &Settings) {
    let path = settings_path();
    let tmp = path.with_extension("json.tmp");
    let result = serde_json::to_string_pretty(settings)
        .map_err(|e| e.to_string())
        .and_then(|text| fs::create_dir_all(data_dir()).and_then(|()| fs::write(&tmp, text)).map_err(|e| e.to_string()))
        .and_then(|()| fs::rename(&tmp, &path).map_err(|e| e.to_string()));
    if let Err(e) = result {
        tracing::error!("Impostazioni non salvate in {}: {e}", path.display());
    }
}

// ---------------------------------------------------------------------------------------------
// Disposizione dei LED
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Serialize)]
pub struct LedSpec {
    pub zone: &'static str,
    pub index: usize,
    pub x: f32,
    pub y: f32,
}

/// Disposizione dei LED della scheda MSI: JRGB1, JRGB2, poi i due header ARGB come strisce.
/// L'ordine è quello usato da `MsiSink::push`.
fn msi_layout(counts: [usize; 2]) -> Vec<LedSpec> {
    let mut leds = vec![
        LedSpec { zone: "JRGB1", index: 0, x: 0.06, y: 0.12 },
        LedSpec { zone: "JRGB2", index: 0, x: 0.94, y: 0.12 },
    ];
    for (header, (zone, y)) in [("JRAINBOW1", 0.50), ("JRAINBOW2", 0.86)].into_iter().enumerate() {
        let n = counts[header];
        for index in 0..n {
            let x = if n == 1 { 0.5 } else { 0.03 + 0.94 * index as f32 / (n - 1) as f32 };
            leds.push(LedSpec { zone, index, x, y });
        }
    }
    leds
}

const RAM_MODULES: usize = 2;
const RAM_LEDS_PER_MODULE: usize = 10;

/// Due moduli da 10 LED: ogni modulo è una riga, gli effetti scorrono lungo la sua lunghezza.
/// L'ordine è quello usato da `RamSink::push` (moduli per indirizzo SMBus crescente).
fn ram_layout() -> Vec<LedSpec> {
    let mut leds = Vec::new();
    for (module, zone) in ["RAM 1", "RAM 2"].into_iter().enumerate().take(RAM_MODULES) {
        let y = 0.30 + 0.40 * module as f32;
        for index in 0..RAM_LEDS_PER_MODULE {
            leds.push(LedSpec { zone, index, x: 0.03 + 0.94 * index as f32 / (RAM_LEDS_PER_MODULE - 1) as f32, y });
        }
    }
    leds
}

/// Tastiera come griglia di tasti: stessa numerazione dei LED della tastiera (colonna × 6 + riga).
fn keyboard_layout() -> Vec<LedSpec> {
    use crate::drivers::sinowealth_kbd::{COLUMNS, LED_COUNT, ROWS};
    (0..LED_COUNT)
        .map(|i| {
            let (col, row) = (i / ROWS, i % ROWS);
            LedSpec { zone: "Tastiera", index: i, x: 0.03 + 0.94 * col as f32 / (COLUMNS - 1) as f32, y: 0.12 + 0.76 * row as f32 / (ROWS - 1) as f32 }
        })
        .collect()
}

fn layout_for(def: &DeviceDef, strips: &[usize]) -> Vec<LedSpec> {
    match def.id {
        "keyboard" => keyboard_layout(),
        "msi-board" if strips.len() == 2 => msi_layout([strips[0], strips[1]]),
        "ram" => ram_layout(),
        "mouse" => vec![LedSpec { zone: "Logo", index: 0, x: 0.5, y: 0.5 }],
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// Effetti
// ---------------------------------------------------------------------------------------------

type EffectFn = fn(&Params, f32, &LedSpec, usize) -> Rgb;

struct EffectDef {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    uses_color_a: bool,
    uses_color_b: bool,
    uses_scale: bool,
    render: EffectFn,
}

fn frac(x: f32) -> f32 {
    x - x.floor()
}

/// Numero pseudo-casuale in [0, 1] stabile per un dato intero.
fn hash01(i: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B1);
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    (x & 0xFFFF) as f32 / 65535.0
}

fn fx_solid(p: &Params, _t: f32, _l: &LedSpec, _i: usize) -> Rgb {
    p.color_a
}

fn fx_breathing(p: &Params, t: f32, _l: &LedSpec, _i: usize) -> Rgb {
    let k = 0.5 - 0.5 * (TAU * t * p.speed * 0.25).cos();
    scale(p.color_a, k * k)
}

fn fx_rainbow(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    hsv(l.x * p.scale + l.y * 0.15 - t * p.speed * 0.15)
}

fn fx_spectrum(p: &Params, t: f32, _l: &LedSpec, _i: usize) -> Rgb {
    hsv(t * p.speed * 0.08)
}

fn fx_gradient(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let w = frac(l.x * p.scale * 0.5 - t * p.speed * 0.1);
    lerp(p.color_a, p.color_b, 1.0 - (2.0 * w - 1.0).abs())
}

fn fx_comet(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let head = frac(t * p.speed * 0.25);
    let behind = (head - l.x).rem_euclid(1.0);
    let tail = (0.25 * p.scale).max(0.02);
    let k = if behind < tail { (1.0 - behind / tail).powi(2) } else { 0.0 };
    lerp([0, 0, 0], p.color_a, k)
}

fn fx_sparkle(p: &Params, t: f32, l: &LedSpec, i: usize) -> Rgb {
    // Ogni LED ha una fase casuale; lampeggia brevemente una volta per ciclo.
    let seed = i as u32 + (l.zone.len() as u32) * 1000;
    let phase = frac(t * p.speed * 0.35 + hash01(seed));
    let k = (1.0 - phase * 3.0 / p.scale.max(0.2)).max(0.0).powi(2);
    lerp([0, 0, 0], p.color_a, k)
}

/// Rumore morbido in [0, 1]: valori casuali agli interi, interpolati dolcemente in mezzo.
fn smooth_noise(x: f32, seed: u32) -> f32 {
    let i = x.floor();
    let f = x - i;
    let u = f * f * (3.0 - 2.0 * f);
    let k = i as i32 as u32;
    hash01(k.wrapping_add(seed)) * (1.0 - u) + hash01(k.wrapping_add(1).wrapping_add(seed)) * u
}

/// Fiamma: il "calore" 0..1 va dal nero al colore 2 (base) e poi al colore 1 (punte).
/// Con rosso e giallo è un fuoco classico; con altri colori, fiamme di quel colore.
fn fx_fire(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let flicker = smooth_noise(l.x * 3.0 * p.scale + t * p.speed * 0.8, 7) * 0.6 + smooth_noise(l.x * 7.0 * p.scale - t * p.speed * 2.0, 13) * 0.4;
    // Il rumore sta quasi sempre vicino a 0,5: lo si allarga per usare tutta la scala 0..1, altrimenti
    // il colore delle punte non comparirebbe mai. Dove c'è altezza (tastiera) il fuoco è più forte in basso.
    let raw = flicker * (0.88 + 0.12 * l.y);
    let heat = ((raw - 0.30) / 0.40).clamp(0.0, 1.0);
    if heat < 0.5 { lerp([0, 0, 0], p.color_b, heat * 2.0) } else { lerp(p.color_b, p.color_a, (heat - 0.5) * 2.0) }
}

/// Un punto luminoso che va avanti e indietro (come i fari di Supercar).
fn fx_scanner(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let phase = frac(t * p.speed * 0.2);
    let pos = 1.0 - (2.0 * phase - 1.0).abs();
    let width = (0.12 * p.scale).max(0.02);
    let k = (1.0 - (l.x - pos).abs() / width).max(0.0).powi(2);
    lerp([0, 0, 0], p.color_a, k)
}

/// Un anello che parte dal centro, si allarga fino ai bordi e poi torna indietro (senza stacchi).
fn fx_ripple(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let dist = ((l.x - 0.5) * 2.0).abs();
    // Andata e ritorno: 0 → 1 → 0, alla stessa velocità in entrambe le direzioni.
    let ring = 1.0 - (1.0 - 2.0 * frac(t * p.speed * 0.125)).abs();
    let width = (0.18 * p.scale).max(0.03);
    let k = (1.0 - (dist - ring).abs() / width).max(0.0).powi(2);
    lerp([0, 0, 0], p.color_a, k)
}

/// Due colori che si mescolano lentamente, come un'aurora.
fn fx_aurora(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let n = smooth_noise(l.x * 1.5 * p.scale + t * p.speed * 0.15, 3) * 0.6 + smooth_noise(l.x * 3.5 * p.scale - t * p.speed * 0.1, 9) * 0.4;
    lerp(p.color_a, p.color_b, n)
}

/// Tre comete equidistanti che corrono insieme.
fn fx_meteors(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let tail = (0.12 * p.scale).max(0.02);
    let mut k = 0.0f32;
    for n in 0..3 {
        let head = frac(t * p.speed * 0.2 + n as f32 / 3.0);
        let behind = (head - l.x).rem_euclid(1.0);
        if behind < tail {
            k = k.max((1.0 - behind / tail).powi(2));
        }
    }
    lerp([0, 0, 0], p.color_a, k)
}

/// Fasce alternate dei due colori che scorrono (luci del teatro).
fn fx_chase(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    if frac(l.x * 5.0 * p.scale - t * p.speed * 0.4) < 0.5 { p.color_a } else { p.color_b }
}

/// Arcobaleno che si accende e si spegne piano.
fn fx_rainbow_breath(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let k = 0.12 + 0.88 * (0.5 - 0.5 * (TAU * t * p.speed * 0.15).cos());
    scale(hsv(l.x * 0.5 * p.scale - t * p.speed * 0.08), k)
}

/// Sale a 1 con una curva dolce tra `lo` e `hi` (0 sotto `lo`, 1 sopra `hi`).
fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let u = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// Somma due colori senza superare 255.
fn add_rgb(a: Rgb, b: Rgb) -> Rgb {
    [a[0].saturating_add(b[0]), a[1].saturating_add(b[1]), a[2].saturating_add(b[2])]
}

/// Gocce che scorrono con una piccola scia: sulla tastiera cadono dall'alto in basso, sulle strisce
/// corrono lungo la striscia. Ogni corsia ha le sue gocce. Testa = colore 1, scia = colore 2.
fn fx_rain(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let vertical = l.zone == "Tastiera";
    let (u, lane) = if vertical { (l.y, l.x) } else { (l.x, l.y) };
    let lane = (lane * 1000.0) as u32;
    let tail = (0.18 * p.scale).max(0.03);
    let mut k = 0.0f32;
    for n in 0..2u32 {
        let seed = lane.wrapping_mul(3).wrapping_add(n);
        let speed = 0.18 + 0.14 * hash01(seed);
        let head = frac(hash01(seed.wrapping_add(101)) + t * p.speed * speed);
        let behind = (head - u).rem_euclid(1.0);
        if behind < tail {
            k = k.max((1.0 - behind / tail).powi(2));
        }
    }
    let trail = lerp([0, 0, 0], p.color_b, (k * 1.6).min(1.0));
    lerp(trail, p.color_a, ((k - 0.6) / 0.4).clamp(0.0, 1.0))
}

/// Lava: grandi macchie dei due colori che si spostano e si fondono molto lentamente.
fn fx_lava(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let n = smooth_noise(l.x * 1.3 * p.scale + t * p.speed * 0.05, 21) * 0.5 + smooth_noise(l.y * 2.0 + l.x * 0.8 * p.scale - t * p.speed * 0.07, 33) * 0.5;
    // Il rumore sta vicino a 0,5: lo si allarga per avere macchie ben distinte.
    lerp(p.color_a, p.color_b, smoothstep(0.35, 0.65, n))
}

/// Due onde che si incrociano: una nel colore 1 va a destra, una nel colore 2 va a sinistra.
fn fx_crossing_waves(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let a = (0.5 + 0.5 * (TAU * (l.x * 1.5 * p.scale + l.y * 0.2 - t * p.speed * 0.2)).sin()).powi(2);
    let b = (0.5 + 0.5 * (TAU * (l.x * 1.5 * p.scale - l.y * 0.2 + t * p.speed * 0.25)).sin()).powi(2);
    add_rgb(scale(p.color_a, a), scale(p.color_b, b))
}

/// Tramonto: il colore 1 sfuma piano nel colore 2 e torna indietro, con una pausa a ogni estremo.
fn fx_sunset(p: &Params, t: f32, l: &LedSpec, _i: usize) -> Rgb {
    let ph = frac(t * p.speed * 0.04);
    let tri = 1.0 - (2.0 * ph - 1.0).abs();
    let v = smoothstep(0.15, 0.85, tri);
    let pos = v * 1.4 - 0.2 + ((l.x - 0.5) + (l.y - 0.5) * 0.3) * 0.5 * p.scale;
    lerp(p.color_a, p.color_b, smoothstep(0.0, 1.0, pos))
}

const EFFECTS: &[EffectDef] = &[
    EffectDef {
        id: "rainbow",
        name: "Onda arcobaleno",
        description: "Un arcobaleno che scorre lungo tutti i LED.",
        uses_color_a: false,
        uses_color_b: false,
        uses_scale: true,
        render: fx_rainbow,
    },
    EffectDef {
        id: "spectrum",
        name: "Spettro",
        description: "Tutti i LED cambiano colore insieme, in ciclo.",
        uses_color_a: false,
        uses_color_b: false,
        uses_scale: false,
        render: fx_spectrum,
    },
    EffectDef {
        id: "solid",
        name: "Colore fisso",
        description: "Un solo colore, sempre acceso.",
        uses_color_a: true,
        uses_color_b: false,
        uses_scale: false,
        render: fx_solid,
    },
    EffectDef {
        id: "breathing",
        name: "Respiro",
        description: "Il colore si accende e si spegne piano.",
        uses_color_a: true,
        uses_color_b: false,
        uses_scale: false,
        render: fx_breathing,
    },
    EffectDef {
        id: "gradient",
        name: "Gradiente",
        description: "Sfumatura tra due colori che scorre.",
        uses_color_a: true,
        uses_color_b: true,
        uses_scale: true,
        render: fx_gradient,
    },
    EffectDef {
        id: "comet",
        name: "Cometa",
        description: "Una testa luminosa con la coda che corre sui LED.",
        uses_color_a: true,
        uses_color_b: false,
        uses_scale: true,
        render: fx_comet,
    },
    EffectDef {
        id: "sparkle",
        name: "Scintillio",
        description: "Lampi casuali su uno sfondo scuro.",
        uses_color_a: true,
        uses_color_b: false,
        uses_scale: true,
        render: fx_sparkle,
    },
    EffectDef {
        id: "fire",
        name: "Fuoco",
        description: "Fiamme che tremolano. Colore 2 è la base della fiamma, Colore 1 le punte: rosso e giallo per il fuoco classico, o qualsiasi altro colore.",
        uses_color_a: true,
        uses_color_b: true,
        uses_scale: true,
        render: fx_fire,
    },
    EffectDef {
        id: "scanner",
        name: "Scanner",
        description: "Un punto luminoso che va avanti e indietro.",
        uses_color_a: true,
        uses_color_b: false,
        uses_scale: true,
        render: fx_scanner,
    },
    EffectDef {
        id: "ripple",
        name: "Onda dal centro",
        description: "Un anello di luce che dal centro arriva ai bordi e poi torna indietro.",
        uses_color_a: true,
        uses_color_b: false,
        uses_scale: true,
        render: fx_ripple,
    },
    EffectDef {
        id: "aurora",
        name: "Aurora",
        description: "Due colori che si mescolano lentamente.",
        uses_color_a: true,
        uses_color_b: true,
        uses_scale: true,
        render: fx_aurora,
    },
    EffectDef {
        id: "meteors",
        name: "Meteore",
        description: "Tre comete che corrono insieme.",
        uses_color_a: true,
        uses_color_b: false,
        uses_scale: true,
        render: fx_meteors,
    },
    EffectDef {
        id: "chase",
        name: "Teatro",
        description: "Fasce dei due colori che scorrono, come le luci di un teatro.",
        uses_color_a: true,
        uses_color_b: true,
        uses_scale: true,
        render: fx_chase,
    },
    EffectDef {
        id: "rainbow-breath",
        name: "Arcobaleno che respira",
        description: "Un arcobaleno che si accende e si spegne piano.",
        uses_color_a: false,
        uses_color_b: false,
        uses_scale: true,
        render: fx_rainbow_breath,
    },
    EffectDef {
        id: "rain",
        name: "Pioggia",
        description: "Gocce che scorrono con una piccola scia. Colore 1 è la goccia, Colore 2 la scia.",
        uses_color_a: true,
        uses_color_b: true,
        uses_scale: true,
        render: fx_rain,
    },
    EffectDef {
        id: "lava",
        name: "Lava",
        description: "Grandi macchie dei due colori che si fondono lentamente, come una lava lamp.",
        uses_color_a: true,
        uses_color_b: true,
        uses_scale: true,
        render: fx_lava,
    },
    EffectDef {
        id: "crossing-waves",
        name: "Onde incrociate",
        description: "Due onde che si incrociano: una nel Colore 1 e una nel Colore 2.",
        uses_color_a: true,
        uses_color_b: true,
        uses_scale: true,
        render: fx_crossing_waves,
    },
    EffectDef {
        id: "sunset",
        name: "Tramonto",
        description: "Il Colore 1 sfuma piano nel Colore 2 e torna indietro, con una pausa a ogni estremo.",
        uses_color_a: true,
        uses_color_b: true,
        uses_scale: true,
        render: fx_sunset,
    },
];

#[derive(Serialize)]
pub struct EffectInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub uses_color_a: bool,
    pub uses_color_b: bool,
    pub uses_scale: bool,
}

fn effects() -> Vec<EffectInfo> {
    EFFECTS
        .iter()
        .map(|e| EffectInfo {
            id: e.id,
            name: e.name,
            description: e.description,
            uses_color_a: e.uses_color_a,
            uses_color_b: e.uses_color_b,
            uses_scale: e.uses_scale,
        })
        .collect()
}

fn render(effect: &str, params: &Params, t: f32, layout: &[LedSpec]) -> Vec<Rgb> {
    let def = EFFECTS.iter().find(|e| e.id == effect).unwrap_or(&EFFECTS[0]);
    layout
        .iter()
        .enumerate()
        .map(|(i, led)| scale((def.render)(params, t, led, i), params.brightness))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Uscita verso l'hardware
// ---------------------------------------------------------------------------------------------

/// Qualcosa che sa ricevere i colori calcolati dal motore. Il `Drop` rimette a posto l'hardware.
trait Sink {
    fn push(&mut self, colors: &[Rgb]) -> Result<(), String>;
}

struct MsiSink {
    board: MsiMystic,
    counts: [usize; 2],
}

impl MsiSink {
    fn open(strips: &[usize]) -> Result<Self, String> {
        let counts = [strips[0], strips[1]];
        let mut board = MsiMystic::open()?;
        board.set_rainbow_leds(counts);
        let mode = if board.info.sync_mode { "sincronizzata (1 pacchetto)" } else { "separata (3 pacchetti)" };
        tracing::info!("Invio alla scheda MSI: JRAINBOW {} + {} LED, modalità {mode}", counts[0], counts[1]);
        if !board.enable_direct()? {
            return Err("la scheda non conferma la modalità diretta: un altro programma la sta riportando indietro".into());
        }
        Ok(Self { board, counts })
    }
}

impl Sink for MsiSink {
    fn push(&mut self, colors: &[Rgb]) -> Result<(), String> {
        let [n0, n1] = self.counts;
        if colors.len() != 2 + n0 + n1 {
            return Err(format!("{} colori per una disposizione da {}", colors.len(), 2 + n0 + n1));
        }
        self.board.set_frame(&colors[..2], &colors[2..2 + n0], &colors[2 + n0..])
    }
}

/// Moduli RAM Corsair sul bus SMBus. Alla chiusura rimette l'effetto hardware che avevano prima.
struct RamSink {
    dimms: Vec<Dimm>,
    /// Effetto che ogni modulo stava eseguendo prima di prenderne il controllo (indice = `dimms`).
    saved: Vec<Option<EffectConfig>>,
}

impl RamSink {
    fn open() -> Result<Self, String> {
        let pawn = PawnIo::global().map_err(|e| e.to_string())?;
        let mut denied = false;
        for port in [0u64, 1] {
            let bus = match PiixBus::open(pawn, port) {
                Ok(b) => b,
                Err(PawnIoError::AccessDenied) => {
                    denied = true;
                    break;
                }
                Err(e) => {
                    tracing::debug!("[ram] porta SMBus {port} non utilizzabile: {e}");
                    continue;
                }
            };
            let infos = corsair_dram::probe(&bus);
            if infos.is_empty() {
                continue;
            }
            return Self::from_modules(Rc::new(bus), infos);
        }
        if denied {
            return Err(PawnIoError::AccessDenied.to_string());
        }
        Err("nessun modulo Corsair trovato sul bus SMBus (se un altro programma usa la RAM, chiudilo)".into())
    }

    fn from_modules(bus: Rc<PiixBus<'static>>, mut infos: Vec<corsair_dram::DimmInfo>) -> Result<Self, String> {
        infos.sort_by_key(|i| i.address);
        let mut dimms = Vec::new();
        for info in infos {
            dimms.push(Dimm::new(bus.clone() as Rc<dyn Smbus>, info)?);
        }
        let layout_ok = dimms.len() == RAM_MODULES && dimms.iter().all(|d| d.led_count() == RAM_LEDS_PER_MODULE);
        if !layout_ok {
            let found: Vec<String> = dimms.iter().map(|d| format!("{} ({} LED)", d.info.name(), d.led_count())).collect();
            return Err(format!("attesi {RAM_MODULES} moduli da {RAM_LEDS_PER_MODULE} LED, trovati: {}", found.join(", ")));
        }
        let saved: Vec<Option<EffectConfig>> = dimms
            .iter()
            .map(|d| match corsair_dram::read_effect_config(d.bus(), d.info.address) {
                Ok(Some(c)) => {
                    tracing::info!("[ram] {:#04x}: effetto hardware salvato: {:02X?}", d.info.address, c);
                    Some(c)
                }
                Ok(None) => {
                    tracing::warn!("[ram] {:#04x}: effetto hardware non leggibile (CRC): alla chiusura resteranno i colori dell'ultimo frame", d.info.address);
                    None
                }
                Err(e) => {
                    tracing::warn!("[ram] {:#04x}: effetto hardware non letto ({e}): alla chiusura resteranno i colori dell'ultimo frame", d.info.address);
                    None
                }
            })
            .collect();
        Ok(Self { dimms, saved })
    }
}

impl Sink for RamSink {
    fn push(&mut self, colors: &[Rgb]) -> Result<(), String> {
        if colors.len() != RAM_MODULES * RAM_LEDS_PER_MODULE {
            return Err(format!("{} colori per una disposizione da {}", colors.len(), RAM_MODULES * RAM_LEDS_PER_MODULE));
        }
        let started = Instant::now();
        for (dimm, chunk) in self.dimms.iter().zip(colors.chunks(RAM_LEDS_PER_MODULE)) {
            dimm.set_colors(chunk).map_err(|e| format!("{:#04x}: {e}", dimm.info.address))?;
        }
        // Un invio normale dura ~60 ms: se ne dura molti di più, qualcuno occupa il bus.
        let took = started.elapsed();
        if took > Duration::from_millis(250) {
            tracing::warn!("[ram] invio lento: {} ms per i due moduli (il bus è occupato da un altro programma?)", took.as_millis());
        }
        Ok(())
    }
}

impl Drop for RamSink {
    fn drop(&mut self) {
        for (dimm, saved) in self.dimms.iter().zip(&self.saved) {
            let addr = dimm.info.address;
            match saved {
                Some(config) => match corsair_dram::write_effect_config(dimm.bus(), addr, config) {
                    Ok(()) => tracing::info!("[ram] {addr:#04x}: effetto hardware ripristinato"),
                    Err(e) => tracing::error!("[ram] {addr:#04x}: ripristino dell'effetto fallito: {e}"),
                },
                None => tracing::warn!("[ram] {addr:#04x}: nessun effetto salvato da ripristinare"),
            }
        }
    }
}

/// Tastiera Sinowealth. Smettere di inviare frame la riporta alle sue impostazioni.
struct KeyboardSink {
    kbd: SinowealthKbd,
}

impl KeyboardSink {
    fn open() -> Result<Self, String> {
        let kbd = SinowealthKbd::open()?;
        tracing::info!("[tastiera] invio colori a {} ({})", kbd.model_name, if kbd.verified { "modello noto" } else { "modello NON verificato" });
        Ok(Self { kbd })
    }
}

impl Sink for KeyboardSink {
    fn push(&mut self, colors: &[Rgb]) -> Result<(), String> {
        self.kbd.set_frame(colors)
    }
}

impl Drop for KeyboardSink {
    fn drop(&mut self) {
        tracing::info!("[tastiera] invio interrotto: la tastiera torna alle sue impostazioni");
    }
}

/// Mouse Razer: un LED, si regola solo la luminosità (il verde del colore calcolato, 0..255).
/// Alla chiusura rimette la luminosità che aveva prima.
struct MouseSink {
    mouse: RazerMouse,
    original: Option<u8>,
    last: Option<u8>,
}

impl MouseSink {
    fn open() -> Result<Self, String> {
        let mouse = RazerMouse::open()?;
        let original = match mouse.brightness() {
            Ok(b) => Some(b),
            Err(e) => {
                tracing::warn!("[mouse] luminosità attuale non letta ({e}): alla chiusura resterà l'ultimo valore");
                None
            }
        };
        tracing::info!("[mouse] {}: luminosità di partenza {original:?}", mouse.name);
        Ok(Self { mouse, original, last: None })
    }
}

impl Sink for MouseSink {
    fn push(&mut self, colors: &[Rgb]) -> Result<(), String> {
        let level = colors.first().ok_or("nessun colore per il mouse")?[1];
        // Si scrive solo quando cambia: il mouse non ha bisogno di 30 comandi al secondo.
        if self.last != Some(level) {
            self.mouse.set_brightness(level)?;
            self.last = Some(level);
        }
        Ok(())
    }
}

impl Drop for MouseSink {
    fn drop(&mut self) {
        match self.original {
            Some(b) => match self.mouse.set_brightness(b) {
                Ok(()) => tracing::info!("[mouse] luminosità ripristinata a {b}"),
                Err(e) => tracing::error!("[mouse] ripristino della luminosità fallito: {e}"),
            },
            None => tracing::warn!("[mouse] nessuna luminosità salvata da ripristinare"),
        }
    }
}

fn open_sink(def: &DeviceDef, strips: &[usize]) -> Result<Box<dyn Sink>, String> {
    match def.id {
        "keyboard" => Ok(Box::new(KeyboardSink::open()?)),
        "msi-board" => Ok(Box::new(MsiSink::open(strips)?)),
        "ram" => Ok(Box::new(RamSink::open()?)),
        "mouse" => Ok(Box::new(MouseSink::open()?)),
        other => Err(format!("nessun driver per {other}")),
    }
}

// ---------------------------------------------------------------------------------------------
// Thread del motore
// ---------------------------------------------------------------------------------------------

struct Shared {
    settings: Mutex<Settings>,
    /// Ultimo errore per componente (id → messaggio).
    errors: Mutex<BTreeMap<String, String>>,
    stop: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Serialize, Clone)]
struct Frame {
    device: &'static str,
    /// R, G, B per ogni LED, uno dopo l'altro.
    colors: Vec<u8>,
    fps: f32,
    /// L'hardware sta ricevendo i colori in questo momento.
    sending: bool,
    /// L'interruttore del componente (può essere spento dal motore dopo un errore).
    enabled: bool,
    error: Option<String>,
}

/// Stato di un componente dentro il thread del motore.
struct Runtime {
    def: &'static DeviceDef,
    sink: Option<Box<dyn Sink>>,
    sink_strips: Vec<usize>,
    layout: Vec<LedSpec>,
    layout_strips: Vec<usize>,
}

fn run(app: AppHandle, shared: Arc<Shared>) {
    tracing::info!("Motore effetti avviato");
    let t0 = Instant::now();
    let frame_time = Duration::from_secs_f32(1.0 / TARGET_FPS);
    let ui_interval = Duration::from_secs_f32(1.0 / UI_FPS);

    let mut runtimes: Vec<Runtime> = DEVICES
        .iter()
        .filter(|d| d.ready)
        .map(|def| Runtime { def, sink: None, sink_strips: vec![], layout: vec![], layout_strips: vec![] })
        .collect();
    let mut last_ui = Instant::now().checked_sub(ui_interval).unwrap_or_else(Instant::now);
    let (mut fps_since, mut fps_frames, mut fps) = (Instant::now(), 0u32, 0.0f32);
    // Gli fps si misurano ogni secondo, ma nel log ne basta uno al minuto (altrimenti è il 90% del file).
    let mut fps_logged = Instant::now() - Duration::from_secs(60);

    while !shared.stop.load(Ordering::Relaxed) {
        let frame_start = Instant::now();
        let t = t0.elapsed().as_secs_f32();
        let emit_ui = last_ui.elapsed() >= ui_interval;
        let settings = lock(&shared.settings).clone();
        // Senza finestra aperta l'anteprima non serve a nessuno: si lavora solo per l'hardware acceso.
        let ui_open = app.get_webview_window("main").is_some();
        let mut any_active = false;

        for rt in &mut runtimes {
            let id = rt.def.id;
            let Some(ds) = settings.devices.get(id) else { continue };
            if !(ds.enabled || rt.sink.is_some() || ui_open) {
                continue;
            }
            any_active = true;

            if rt.layout_strips != ds.strip_leds || rt.layout.is_empty() {
                rt.layout = layout_for(rt.def, &ds.strip_leds);
                rt.layout_strips = ds.strip_leds.clone();
            }
            // Un componente "sincronizzato" copia effetto e parametri di un altro (anche se quello
            // è solo in anteprima): così la tastiera segue la scheda madre.
            let source = rt.def.synced_with(ds).and_then(|other| settings.devices.get(other)).unwrap_or(ds);
            let colors = render(&source.effect, &source.params, t, &rt.layout);

            // L'hardware si apre/chiude seguendo l'interruttore del componente.
            if rt.sink.is_some() && (!ds.enabled || rt.sink_strips != ds.strip_leds) {
                tracing::info!("[{id}] chiusura dell'invio all'hardware (si ripristina la configurazione)");
                rt.sink = None; // Drop → ripristino
            }
            if ds.enabled && rt.sink.is_none() {
                match open_sink(rt.def, &ds.strip_leds) {
                    Ok(s) => {
                        lock(&shared.errors).remove(id);
                        rt.sink = Some(s);
                        rt.sink_strips = ds.strip_leds.clone();
                    }
                    Err(e) => {
                        tracing::error!("[{id}] impossibile pilotare l'hardware: {e}");
                        lock(&shared.errors).insert(id.to_string(), e);
                        if let Some(d) = lock(&shared.settings).devices.get_mut(id) {
                            d.enabled = false;
                        }
                    }
                }
            }
            if let Some(sink) = &mut rt.sink
                && let Err(e) = sink.push(&colors) {
                    tracing::error!("[{id}] invio all'hardware interrotto: {e}");
                    lock(&shared.errors).insert(id.to_string(), e);
                    if let Some(d) = lock(&shared.settings).devices.get_mut(id) {
                        d.enabled = false;
                    }
                    rt.sink = None;
                }

            if emit_ui && ui_open {
                let frame = Frame {
                    device: id,
                    colors: colors.iter().flatten().copied().collect(),
                    fps,
                    sending: rt.sink.is_some(),
                    enabled: lock(&shared.settings).devices.get(id).is_some_and(|d| d.enabled),
                    error: lock(&shared.errors).get(id).cloned(),
                };
                if let Err(e) = app.emit("engine-frame", frame) {
                    tracing::debug!("Anteprima non inviata (finestra in chiusura?): {e}");
                }
            }
        }
        if emit_ui {
            last_ui = Instant::now();
        }

        // --- fps reali ---
        fps_frames += 1;
        if fps_since.elapsed() >= Duration::from_secs(1) {
            fps = fps_frames as f32 / fps_since.elapsed().as_secs_f32();
            (fps_since, fps_frames) = (Instant::now(), 0);
            // Solo mentre si pilota hardware: è lì che gli fps dipendono dal dispositivo.
            if fps_logged.elapsed() >= Duration::from_secs(60) {
                fps_logged = Instant::now();
                for rt in runtimes.iter().filter(|r| r.sink.is_some()) {
                    tracing::debug!("[{}] invio all'hardware: {fps:.1} fps", rt.def.id);
                }
            }
        }

        // Niente da fare (nessun componente acceso, nessuna finestra): si dorme a lungo.
        let period = if any_active { frame_time } else { Duration::from_millis(250) };
        if let Some(rest) = period.checked_sub(frame_start.elapsed()) {
            thread::sleep(rest);
        }
    }

    for rt in &runtimes {
        if rt.sink.is_some() {
            tracing::info!("Arresto del motore: ripristino {}", rt.def.id);
        }
    }
    drop(runtimes);
    tracing::info!("Motore effetti fermato");
}

static ENGINE: Mutex<Option<(Arc<Shared>, JoinHandle<()>)>> = Mutex::new(None);

pub fn start(app: AppHandle) {
    let mut engine = lock(&ENGINE);
    if engine.is_some() {
        return;
    }
    let shared = Arc::new(Shared {
        settings: Mutex::new(load_settings()),
        errors: Mutex::new(BTreeMap::new()),
        stop: AtomicBool::new(false),
    });
    let worker = shared.clone();
    match thread::Builder::new().name("engine".into()).spawn(move || run(app, worker)) {
        Ok(handle) => *engine = Some((shared, handle)),
        Err(e) => tracing::error!("Impossibile avviare il motore effetti: {e}"),
    }
}

/// Ferma il motore e aspetta che abbia rimesso a posto l'hardware.
pub fn shutdown() {
    let taken = lock(&ENGINE).take();
    if let Some((shared, handle)) = taken {
        shared.stop.store(true, Ordering::Relaxed);
        if handle.join().is_err() {
            tracing::error!("Il thread del motore è terminato con un panic");
        }
    }
}

#[derive(Serialize)]
pub struct DeviceState {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub ready: bool,
    pub note: &'static str,
    pub strip_names: &'static [&'static str],
    /// LED predefiniti di ciascuna striscia e perché (da mostrare, per ricordarli).
    pub strip_defaults: &'static [usize],
    pub strip_default_note: &'static str,
    /// Un solo LED verde di cui si regola solo la luminosità.
    pub brightness_only: bool,
    /// Id del componente di cui questo copia l'effetto (nessun effetto proprio).
    pub sync_with: Option<&'static str>,
    /// La sincronizzazione è un'opzione (altrimenti, se `sync_with` c'è, è sempre attiva).
    pub sync_optional: bool,
    /// `None` per i componenti senza driver.
    pub settings: Option<DeviceSettings>,
    pub layout: Vec<LedSpec>,
}

#[derive(Serialize)]
pub struct EngineState {
    pub devices: Vec<DeviceState>,
    pub effects: Vec<EffectInfo>,
}

fn shared() -> Result<Arc<Shared>, String> {
    lock(&ENGINE).as_ref().map(|(s, _)| s.clone()).ok_or_else(|| "il motore effetti non è in esecuzione".to_string())
}

fn device_state(def: &'static DeviceDef, settings: &Settings) -> DeviceState {
    let own = settings.devices.get(def.id).cloned();
    let layout = own.as_ref().map(|s| layout_for(def, &s.strip_leds)).unwrap_or_default();
    DeviceState {
        id: def.id,
        name: def.name,
        subtitle: def.subtitle,
        ready: def.ready,
        note: def.note,
        strip_names: def.strip_names,
        strip_defaults: def.strip_defaults,
        strip_default_note: def.strip_default_note,
        brightness_only: def.brightness_only,
        sync_with: def.sync_with,
        sync_optional: def.sync_optional,
        settings: own,
        layout,
    }
}

pub fn get_state() -> Result<EngineState, String> {
    let engine = shared()?;
    let settings = lock(&engine.settings).clone();
    Ok(EngineState { devices: DEVICES.iter().map(|d| device_state(d, &settings)).collect(), effects: effects() })
}

pub fn apply(device: &str, mut new: DeviceSettings) -> Result<DeviceState, String> {
    let engine = shared()?;
    let def = device_def(device).ok_or_else(|| format!("componente sconosciuto: {device}"))?;
    if !def.ready {
        return Err(format!("{} non ha ancora un driver", def.name));
    }
    new.sanitize(def)?;

    let snapshot = {
        let mut settings = lock(&engine.settings);
        if let Some(old) = settings.devices.get(device) {
            if old.effect != new.effect {
                tracing::info!("[{device}] effetto: {} → {}", old.effect, new.effect);
            }
            if old.enabled != new.enabled {
                tracing::info!("[{device}] invio all'hardware: {}", if new.enabled { "acceso" } else { "spento" });
            }
        }
        if new.enabled {
            lock(&engine.errors).remove(device);
        }
        settings.devices.insert(device.to_string(), new);
        settings.clone()
    };
    save_settings(&snapshot);
    Ok(device_state(def, &snapshot))
}

/// L'aspetto di un componente: effetto, colori e parametri (e se segue la scheda madre).
/// È ciò che salva un preset; l'interruttore "applica ai LED" e il numero di LED delle strisce,
/// che dipendono dall'hardware, restano come sono.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub effect: String,
    pub params: Params,
    pub sync: bool,
}

/// L'aspetto attuale di tutti i componenti che hanno un driver.
pub fn current_looks() -> Result<std::collections::BTreeMap<String, Look>, String> {
    let engine = shared()?;
    let settings = lock(&engine.settings).clone();
    Ok(DEVICES
        .iter()
        .filter(|d| d.ready)
        .filter_map(|d| settings.devices.get(d.id).map(|s| (d.id.to_string(), Look { effect: s.effect.clone(), params: s.params.clone(), sync: s.sync })))
        .collect())
}

/// Applica l'aspetto salvato a ogni componente. Un componente che non si può impostare (effetto
/// che non esiste più, componente sparito) viene saltato e segnalato; gli altri si applicano lo stesso.
pub fn apply_looks(looks: &std::collections::BTreeMap<String, Look>) -> Result<(EngineState, Vec<String>), String> {
    let engine = shared()?;
    let mut skipped = Vec::new();
    for (id, look) in looks {
        let Some(def) = device_def(id) else {
            skipped.push(format!("{id}: componente sconosciuto"));
            continue;
        };
        let mut new = lock(&engine.settings).devices.get(id).cloned().unwrap_or_else(|| DeviceSettings::for_def(def));
        new.effect = look.effect.clone();
        new.params = look.params.clone();
        new.sync = look.sync;
        if let Err(e) = apply(id, new) {
            tracing::warn!("Preset: {} saltato: {e}", def.name);
            skipped.push(format!("{}: {e}", def.name));
        }
    }
    Ok((get_state()?, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_defaults_match_the_strips_of_every_device() {
        for def in DEVICES {
            assert_eq!(def.strip_defaults.len(), def.strip_names.len(), "{}", def.id);
            assert!(def.strip_defaults.iter().all(|n| (1..=MAX_STRIP_LEDS).contains(n)), "{}", def.id);
            assert_eq!(DeviceSettings::for_def(def).strip_leds, def.strip_defaults, "{}", def.id);
        }
        assert_eq!(device_def("msi-board").map(|d| d.strip_defaults), Some(&[70usize, 24][..]));
    }

    #[test]
    fn a_wrong_number_of_strips_falls_back_to_the_defaults() {
        let def = device_def("msi-board").unwrap();
        let mut s = DeviceSettings { strip_leds: vec![5], ..DeviceSettings::default() };
        s.sanitize(def).unwrap();
        assert_eq!(s.strip_leds, vec![70, 24]);
    }

    #[test]
    fn mouse_is_a_single_green_led_driven_by_brightness_only() {
        let def = device_def("mouse").unwrap();
        assert!(def.brightness_only && def.ready);
        let mut s = DeviceSettings::for_def(def);
        assert_eq!(layout_for(def, &s.strip_leds).len(), 1);
        // Qualunque effetto sia stato salvato, si torna al verde fisso.
        s.effect = "rainbow".into();
        s.params.color_a = [255, 0, 0];
        s.sanitize(def).unwrap();
        assert_eq!((s.effect.as_str(), s.params.color_a), ("solid", FIXED_GREEN));
        // La luminosità di fabbrica (127/255) arriva al mouse come 127.
        let layout = layout_for(def, &s.strip_leds);
        assert_eq!(render(&s.effect, &DeviceSettings::for_def(def).params, 0.0, &layout), vec![[0, 127, 0]]);
        s.params.brightness = 1.0;
        assert_eq!(render(&s.effect, &s.params, 0.0, &layout), vec![[0, 255, 0]]);
        s.params.brightness = 0.0;
        assert_eq!(render(&s.effect, &s.params, 0.0, &layout), vec![[0, 0, 0]]);
    }

    #[test]
    fn effect_ids_are_unique_and_every_effect_renders_sane_colors() {
        let mut ids: Vec<&str> = EFFECTS.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), EFFECTS.len(), "id duplicati");

        let layouts = [msi_layout([30, 10]), ram_layout(), keyboard_layout()];
        for fx in EFFECTS {
            for (speed, size) in [(0.05, 0.1), (1.0, 1.0), (8.0, 5.0)] {
                let params = Params { speed, scale: size, ..Params::default() };
                for layout in &layouts {
                    // Tempi piccoli, grandi e "negativi" (il rumore deve reggere ogni valore).
                    for t in [0.0, 0.37, 12.5, 3600.0, 1.0e6] {
                        let colors = render(fx.id, &params, t, layout);
                        assert_eq!(colors.len(), layout.len(), "{}", fx.id);
                    }
                }
            }
        }
        // Il rumore resta in [0, 1], anche con ascisse negative o enormi.
        for x in [-1000.5, -3.2, -0.0001, 0.0, 0.5, 7.77, 123456.0] {
            let n = smooth_noise(x, 7);
            assert!((0.0..=1.0).contains(&n), "{x} → {n}");
        }
    }

    #[test]
    fn every_effect_shows_the_colors_it_claims_to_use() {
        // Colore 1 rosso puro, colore 2 blu puro: se l'effetto dice di usarli, devono comparire.
        let p = Params { color_a: [255, 0, 0], color_b: [0, 0, 255], ..Params::default() };
        let layouts = [msi_layout([70, 24]), ram_layout(), keyboard_layout()];
        for fx in EFFECTS.iter().filter(|e| e.uses_color_a || e.uses_color_b) {
            let (mut red, mut blue) = (false, false);
            for layout in &layouts {
                for step in 0..1500 {
                    for c in render(fx.id, &p, step as f32 * 0.11, layout) {
                        red |= c[0] >= 200 && c[2] <= 60;
                        blue |= c[2] >= 200 && c[0] <= 60;
                    }
                }
            }
            assert!(!fx.uses_color_a || red, "{}: il colore 1 non compare mai", fx.id);
            assert!(!fx.uses_color_b || blue, "{}: il colore 2 non compare mai", fx.id);
        }
    }

    #[test]
    fn fire_really_reaches_both_chosen_colors() {
        // Colore 1 bianco e colore 2 grigio: la luminosità dell'uscita coincide con il "calore".
        let p = Params { color_a: [255, 255, 255], color_b: [128, 128, 128], ..Params::default() };
        for (name, layout) in [("scheda madre", msi_layout([70, 24])), ("RAM", ram_layout()), ("tastiera", keyboard_layout())] {
            let mut heat = Vec::new();
            for step in 0..400 {
                heat.extend(render("fire", &p, step as f32 * 0.37, &layout).iter().map(|c| f32::from(c[0]) / 255.0));
            }
            let share = |lo: f32, hi: f32| heat.iter().filter(|h| **h >= lo && **h < hi).count() as f32 / heat.len() as f32;
            // Le punte (colore 1) e la base (colore 2) devono comparire entrambe, spesso.
            assert!(share(0.85, 1.01) > 0.08, "{name}: il colore 1 compare troppo poco ({:.1}%)", 100.0 * share(0.85, 1.01));
            assert!(share(0.30, 0.70) > 0.15, "{name}: il colore 2 compare troppo poco ({:.1}%)", 100.0 * share(0.30, 0.70));
        }
    }

    #[test]
    fn fire_takes_its_colors_from_the_two_chosen_colors() {
        let layout = keyboard_layout();
        // Fuoco blu: nessun rosso né verde, qualunque sia l'istante.
        let blue = Params { color_a: [0, 0, 255], color_b: [0, 0, 120], ..Params::default() };
        for t in [0.0, 1.0, 2.5, 10.0] {
            assert!(render("fire", &blue, t, &layout).iter().all(|c| c[0] == 0 && c[1] == 0), "t = {t}");
        }
        // Fuoco classico: rosso e giallo non sono mai blu.
        let classic = Params { color_a: [255, 200, 0], color_b: [255, 40, 0], ..Params::default() };
        assert!(render("fire", &classic, 3.0, &layout).iter().all(|c| c[2] == 0));
    }
}
