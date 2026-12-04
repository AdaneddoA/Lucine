//! Schermo LCD del dissipatore: un thread che ogni secondo legge temperature e carico, disegna
//! l'immagine del tema scelto e la manda allo schermo (che altrimenti torna al suo logo).
//!
//! Il thread è leggero: una lettura, un disegno 320×320 in software e un trasferimento USB al secondo.

use std::{
    fs,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    drivers::thermalright_lcd::Display,
    fans,
    gpu::Gpu,
    lcd_media::{self, MediaInfo, Placement, Player},
    lcd_render::{self, Canvas, Clock, Fonts, Metrics, Theme},
    logging::data_dir,
};

/// Dimensioni usate per l'anteprima quando lo schermo non è collegato.
const DEFAULT_SIZE: usize = 320;
const FRAME_EVERY: Duration = Duration::from_secs(1);
/// Stato mostrato mentre lo schermo viene riavviato (il thread lo scrive quando ha lasciato libero lo schermo).
const HOLD_MESSAGE: &str = "riavvio in corso…";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LcdSettings {
    pub enabled: bool,
    pub theme: Theme,
    /// 10-100
    pub brightness: u8,
    /// 0, 90, 180 o 270
    pub rotation: u16,
    /// Ritaglio dell'immagine scelta (tema Immagine).
    pub placement: Placement,
}

impl Default for LcdSettings {
    fn default() -> Self {
        Self { enabled: true, theme: Theme::System, brightness: 100, rotation: 0, placement: Placement::default() }
    }
}

impl LcdSettings {
    fn sanitize(&mut self) {
        self.brightness = self.brightness.clamp(10, 100);
        self.placement.sanitize();
        self.rotation = match self.rotation % 360 {
            90 => 90,
            180 => 180,
            270 => 270,
            _ => 0,
        };
    }
}

#[derive(Clone, Serialize, Default)]
pub struct Status {
    pub connected: bool,
    /// Per esempio "320×320 (modello 32)".
    pub model: Option<String>,
    pub error: Option<String>,
    /// L'immagine scelta non si riesce a usare.
    pub media_error: Option<String>,
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub cpu_load: Option<f32>,
    pub gpu_load: Option<f32>,
}

#[derive(Serialize)]
pub struct LcdState {
    pub settings: LcdSettings,
    /// L'immagine caricata dall'utente, se c'è.
    pub media: Option<MediaInfo>,
    #[serde(flatten)]
    pub status: Status,
}

struct Shared {
    settings: Mutex<LcdSettings>,
    status: Mutex<Status>,
    /// Ultima immagine mostrata: 4 byte (larghezza e altezza, u16 little endian) e poi i pixel RGB.
    preview: Mutex<Vec<u8>>,
    media: Mutex<Option<MediaInfo>>,
    /// Cresce a ogni immagine nuova o rimossa: il thread ricarica il file.
    media_version: AtomicU64,
    /// Qualcosa è cambiato: il thread si sveglia subito invece di aspettare il prossimo giro.
    wake: AtomicBool,
    /// Il riavvio dello schermo è in corso: il thread lo lascia libero e non lo riapre finché non finisce.
    hold: AtomicBool,
    ui_seen: Mutex<Option<Instant>>,
    stop: AtomicBool,
}

static SHARED: Mutex<Option<std::sync::Arc<Shared>>> = Mutex::new(None);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn settings_path() -> std::path::PathBuf {
    data_dir().join("lcd.json")
}

fn load_settings() -> LcdSettings {
    let mut s = match fs::read_to_string(settings_path()) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("Impostazioni schermo illeggibili, uso quelle di default: {e}");
            LcdSettings::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => LcdSettings::default(),
        Err(e) => {
            tracing::warn!("Impostazioni schermo non lette: {e}");
            LcdSettings::default()
        }
    };
    s.sanitize();
    s
}

fn save_settings(settings: &LcdSettings) {
    let path = settings_path();
    let tmp = path.with_extension("json.tmp");
    let result = serde_json::to_string_pretty(settings)
        .map_err(|e| e.to_string())
        .and_then(|text| fs::create_dir_all(data_dir()).and_then(|()| fs::write(&tmp, text)).map_err(|e| e.to_string()))
        .and_then(|()| fs::rename(&tmp, &path).map_err(|e| e.to_string()));
    if let Err(e) = result {
        tracing::error!("Impostazioni schermo non salvate: {e}");
    }
}

pub fn start() {
    let mut slot = lock(&SHARED);
    if slot.is_some() {
        return;
    }
    let shared = std::sync::Arc::new(Shared {
        settings: Mutex::new(load_settings()),
        status: Mutex::new(Status::default()),
        preview: Mutex::new(Vec::new()),
        media: Mutex::new(lcd_media::load_info()),
        media_version: AtomicU64::new(0),
        wake: AtomicBool::new(false),
        hold: AtomicBool::new(false),
        ui_seen: Mutex::new(None),
        stop: AtomicBool::new(false),
    });
    let worker = shared.clone();
    match thread::Builder::new().name("lcd".into()).spawn(move || run(&worker)) {
        Ok(handle) => {
            *slot = Some(shared);
            *lock(&THREAD) = Some(handle);
        }
        Err(e) => tracing::error!("Impossibile avviare il controllo dello schermo: {e}"),
    }
}

pub fn shutdown() {
    let shared = lock(&SHARED).take();
    if let Some(shared) = shared {
        shared.stop.store(true, Ordering::Relaxed);
    }
    if let Some(handle) = lock(&THREAD).take()
        && handle.join().is_err() {
            tracing::error!("Il thread dello schermo è terminato con un panic");
        }
}

pub fn state() -> Result<LcdState, String> {
    let shared = lock(&SHARED).clone().ok_or("controllo dello schermo non avviato")?;
    *lock(&shared.ui_seen) = Some(Instant::now());
    let settings = lock(&shared.settings).clone();
    let status = lock(&shared.status).clone();
    let media = lock(&shared.media).clone();
    Ok(LcdState { settings, media, status })
}

pub fn set(mut settings: LcdSettings) -> Result<LcdState, String> {
    settings.sanitize();
    let shared = lock(&SHARED).clone().ok_or("controllo dello schermo non avviato")?;
    save_settings(&settings);
    *lock(&shared.settings) = settings;
    shared.wake.store(true, Ordering::Relaxed);
    state()
}

/// Riavvia lo schermo (come scollegare e ricollegare l'USB): prima lo lascia libero, poi lo fa riavviare a
/// Windows, infine lo riprende. Serve quando non risponde più o resta fermo sul logo.
pub fn restart() -> Result<LcdState, String> {
    let shared = lock(&SHARED).clone().ok_or("controllo dello schermo non avviato")?;
    if shared.hold.swap(true, Ordering::Relaxed) {
        return Err("riavvio già in corso".into());
    }
    shared.wake.store(true, Ordering::Relaxed);
    // Il thread deve aver chiuso lo schermo prima che Windows lo riavvii: lo conferma segnando lo stato di attesa.
    let start = Instant::now();
    while lock(&shared.status).error.as_deref() != Some(HOLD_MESSAGE) && start.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(50));
    }
    tracing::info!("Schermo: riavvio richiesto dall'utente");
    let result = crate::drivers::thermalright_lcd::restart();
    shared.hold.store(false, Ordering::Relaxed);
    shared.wake.store(true, Ordering::Relaxed);
    result.map_err(|e| {
        tracing::error!("Riavvio dello schermo: {e}");
        e
    })?;
    state()
}

/// Nome del file arrivato dalla pagina (codificato con %XX).
pub fn decode_name(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && let Some(v) = raw.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let name = String::from_utf8_lossy(&out).replace(['/', '\\'], "_");
    if name.trim().is_empty() { "immagine".into() } else { name.chars().take(120).collect() }
}

/// Carica l'immagine o la GIF scelta dall'utente e passa al tema Immagine.
pub fn set_media(bytes: &[u8], name: &str) -> Result<LcdState, String> {
    let shared = lock(&SHARED).clone().ok_or("controllo dello schermo non avviato")?;
    let info = lcd_media::save(bytes, name)?;
    tracing::info!("Schermo: immagine «{}» {}×{}{} ({} KB)", info.name, info.width, info.height, if info.animated { ", animata" } else { "" }, info.bytes / 1024);
    *lock(&shared.media) = Some(info);
    shared.media_version.fetch_add(1, Ordering::Relaxed);
    {
        let mut settings = lock(&shared.settings);
        settings.theme = Theme::Image;
        settings.placement = Placement::default();
        save_settings(&settings);
    }
    shared.wake.store(true, Ordering::Relaxed);
    state()
}

/// Toglie l'immagine caricata (e, se era in uso, torna al tema Sistema).
pub fn clear_media() -> Result<LcdState, String> {
    let shared = lock(&SHARED).clone().ok_or("controllo dello schermo non avviato")?;
    lcd_media::clear();
    *lock(&shared.media) = None;
    shared.media_version.fetch_add(1, Ordering::Relaxed);
    {
        let mut settings = lock(&shared.settings);
        if settings.theme == Theme::Image {
            settings.theme = Theme::System;
        }
        settings.placement = Placement::default();
        save_settings(&settings);
    }
    shared.wake.store(true, Ordering::Relaxed);
    state()
}

/// Il file caricato, per mostrarlo nell'editor della pagina.
pub fn media_file() -> Vec<u8> {
    lcd_media::read().unwrap_or_default()
}

/// L'immagine che sta (o starebbe) sullo schermo, per l'anteprima nella finestra.
pub fn preview() -> Vec<u8> {
    match lock(&SHARED).clone() {
        Some(shared) => lock(&shared.preview).clone(),
        None => Vec::new(),
    }
}

/// Dorme fino a `total`, ma si sveglia subito se si ferma l'app o cambia un'impostazione.
fn sleep_unless_stopped(shared: &Shared, total: Duration) {
    let step = Duration::from_millis(10);
    let start = Instant::now();
    while start.elapsed() < total && !shared.stop.load(Ordering::Relaxed) && !shared.wake.load(Ordering::Relaxed) {
        thread::sleep(step.min(total.saturating_sub(start.elapsed())));
    }
}

// ---------------------------------------------------------------------------------------------
// Letture di sistema
// ---------------------------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    fn value(self) -> u64 {
        ((self.high as u64) << 32) | self.low as u64
    }
}

#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    weekday: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

unsafe extern "system" {
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GetLocalTime(out: *mut SystemTime);
}

fn local_clock() -> Clock {
    let mut t = SystemTime::default();
    // SAFETY: puntatore valido a una struttura con il layout di SYSTEMTIME.
    unsafe { GetLocalTime(&mut t) };
    Clock { hour: t.hour, minute: t.minute, day: t.day, month: t.month, weekday: t.weekday }
}

/// Carico della CPU tra due letture successive.
#[derive(Default)]
struct CpuLoad {
    last: Option<(u64, u64)>, // (inattivo, totale)
}

impl CpuLoad {
    fn read(&mut self) -> Option<f32> {
        let (mut idle, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default());
        // SAFETY: tre puntatori validi a FILETIME.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        // "kernel" comprende già il tempo inattivo.
        let now = (idle.value(), kernel.value() + user.value());
        let prev = self.last.replace(now)?;
        let total = now.1.saturating_sub(prev.1);
        if total == 0 {
            return None;
        }
        let busy = total.saturating_sub(now.0.saturating_sub(prev.0));
        Some((busy as f32 / total as f32 * 100.0).clamp(0.0, 100.0))
    }
}

// ---------------------------------------------------------------------------------------------
// Thread
// ---------------------------------------------------------------------------------------------

fn run(shared: &Shared) {
    let fonts = match Fonts::load() {
        Ok(f) => f,
        Err(e) => {
            tracing::error!("Schermo: {e}");
            lock(&shared.status).error = Some(e);
            return;
        }
    };
    let mut display: Option<Display> = None;
    let mut retry_at = Instant::now();
    let mut last_error = String::new();
    let mut gpu: Option<Gpu> = None;
    let mut gpu_retry_at = Instant::now();
    let mut cpu = CpuLoad::default();
    // Immagine scelta dall'utente, pronta da mostrare (e la versione del file da cui viene).
    let mut player: Option<(u64, Player)> = None;
    let mut media_error = String::new();
    // Ultima immagine mostrata (con luminosità e rotazione), quando è stata mandata e quando disegnata.
    let mut shown: Option<Canvas> = None;
    let mut sent_at: Option<Instant> = None;
    let mut rendered_at: Option<Instant> = None;
    let mut preview_at: Option<Instant> = None;
    let mut applied_key = String::new();

    while !shared.stop.load(Ordering::Relaxed) {
        shared.wake.store(false, Ordering::Relaxed);
        let settings = lock(&shared.settings).clone();

        if shared.hold.load(Ordering::Relaxed) {
            display = None;
            retry_at = Instant::now();
            {
                let mut st = lock(&shared.status);
                st.connected = false;
                st.model = None;
                st.error = Some(HOLD_MESSAGE.into());
            }
            thread::sleep(Duration::from_millis(100));
            continue;
        }

        if !settings.enabled {
            display = None;
            gpu = None;
            player = None;
            shown = None;
            sent_at = None;
            rendered_at = None;
            {
                let mut st = lock(&shared.status);
                st.connected = false;
                st.model = None;
                st.error = None;
            }
            sleep_unless_stopped(shared, FRAME_EVERY);
            continue;
        }

        if display.is_none() && Instant::now() >= retry_at {
            let cancel = || shared.stop.load(Ordering::Relaxed) || shared.hold.load(Ordering::Relaxed);
            match Display::open(&cancel) {
                Ok(d) => {
                    tracing::info!("Schermo collegato: {}×{}", d.width, d.height);
                    let mut st = lock(&shared.status);
                    st.connected = true;
                    st.model = Some(format!("{}×{} (modello {})", d.width, d.height, d.pm));
                    st.error = None;
                    last_error.clear();
                    display = Some(d);
                    sent_at = None; // manda subito l'immagine
                }
                Err(_) if cancel() => {} // chiusura o riavvio: il ciclo se ne accorge al giro dopo
                Err(e) => {
                    if e != last_error {
                        tracing::warn!("Schermo non disponibile: {e}");
                        last_error = e.clone();
                    }
                    let mut st = lock(&shared.status);
                    st.connected = false;
                    st.model = None;
                    st.error = Some(e);
                    retry_at = Instant::now() + Duration::from_secs(10);
                }
            }
        }

        let (w, h) = display.as_ref().map_or((DEFAULT_SIZE, DEFAULT_SIZE), |d| (d.width, d.height));
        let now = Instant::now();
        let version = shared.media_version.load(Ordering::Relaxed);
        let key = key_of(&settings);
        let force = key != applied_key; // cambiato tema, luminosità, rotazione o ritaglio

        // --- Quale immagine serve, e quando ne serve una nuova.
        let mut fresh: Option<Canvas> = None;
        let mut next_due = now + FRAME_EVERY;
        let wants_image = settings.theme == Theme::Image && lock(&shared.media).is_some();
        if wants_image {
            gpu = None;
            if player.as_ref().is_none_or(|(v, p)| *v != version || !p.matches(&settings.placement, w, h)) {
                match Player::open(settings.placement, w, h) {
                    Ok(p) => {
                        player = Some((version, p));
                        media_error.clear();
                    }
                    Err(e) => {
                        player = None;
                        if e != media_error {
                            tracing::error!("Schermo: immagine non usabile: {e}");
                            media_error = e;
                        }
                    }
                }
                lock(&shared.status).media_error = (!media_error.is_empty()).then(|| media_error.clone());
            }
            if let Some((_, p)) = player.as_mut() {
                match p.advance(now) {
                    Ok(changed) => {
                        if changed || force || shown.is_none() {
                            fresh = Some(Canvas { width: p.current().width, height: p.current().height, rgb: p.current().rgb.clone() });
                        }
                        if let Some(t) = p.next_due() {
                            next_due = t;
                        }
                    }
                    Err(e) => {
                        tracing::error!("Schermo: animazione interrotta: {e}");
                        media_error = e;
                        lock(&shared.status).media_error = Some(media_error.clone());
                        player = None;
                    }
                }
            }
        } else {
            player = None;
            lock(&shared.status).media_error = None;
        }

        if player.is_none() {
            // Tema con i dati del sistema (anche quando l'immagine non è utilizzabile): una volta al secondo.
            let due = rendered_at.is_none_or(|t| now.duration_since(t) >= FRAME_EVERY);
            if due || force || shown.is_none() {
                if gpu.is_none() && Instant::now() >= gpu_retry_at {
                    match Gpu::open() {
                        Ok(g) => gpu = Some(g),
                        Err(e) => {
                            tracing::info!("Schermo: scheda video non letta ({e})");
                            gpu_retry_at = Instant::now() + Duration::from_secs(120);
                        }
                    }
                }
                let (mut gpu_temp, mut gpu_load) = (None, None);
                if let Some(g) = &gpu {
                    match g.temperature() {
                        Ok(t) if t > 0.0 && t < 125.0 => gpu_temp = Some(t),
                        Ok(_) => {}
                        Err(e) => {
                            tracing::warn!("Schermo: {e}");
                            gpu = None;
                            gpu_retry_at = Instant::now() + Duration::from_secs(30);
                        }
                    }
                    if let Some(g) = &gpu {
                        gpu_load = g.utilization().ok();
                    }
                }
                let cpu_temp = fans::snapshot().filter(|s| s.ready && s.temp > 0.0).map(|s| s.temp);
                let metrics = Metrics { cpu_temp, gpu_temp, cpu_load: cpu.read(), gpu_load, clock: local_clock() };
                {
                    let mut st = lock(&shared.status);
                    st.cpu_temp = metrics.cpu_temp;
                    st.gpu_temp = metrics.gpu_temp;
                    st.cpu_load = metrics.cpu_load;
                    st.gpu_load = metrics.gpu_load;
                }
                let theme = if settings.theme == Theme::Image { Theme::System } else { settings.theme };
                fresh = Some(lcd_render::render(theme, &fonts, &metrics, w, h));
                rendered_at = Some(now);
            }
            next_due = rendered_at.map_or(now, |t| t + FRAME_EVERY);
        } else {
            rendered_at = None;
        }

        // --- Luminosità e rotazione.
        let mut changed = false;
        if let Some(mut img) = fresh {
            img.dim(settings.brightness as f32 / 100.0);
            shown = Some(img.rotated(settings.rotation));
            applied_key = key;
            changed = true;
        }

        // --- Anteprima per la finestra (al massimo 4 volte al secondo).
        if let Some(img) = &shown {
            let ui_open = lock(&shared.ui_seen).is_some_and(|t| t.elapsed() < Duration::from_secs(10));
            if ui_open && (changed || preview_at.is_none()) && preview_at.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(250)) {
                let mut p = Vec::with_capacity(4 + img.rgb.len());
                p.extend_from_slice(&(img.width as u16).to_le_bytes());
                p.extend_from_slice(&(img.height as u16).to_le_bytes());
                p.extend_from_slice(&img.rgb);
                *lock(&shared.preview) = p;
                preview_at = Some(now);
            }
        }

        // --- Invio allo schermo: a ogni immagine nuova, e comunque una volta al secondo (altrimenti torna al logo).
        if let (Some(d), Some(img)) = (display.as_mut(), shown.as_ref()) {
            let keep_alive = sent_at.is_none_or(|t| now.duration_since(t) >= FRAME_EVERY);
            if (changed || keep_alive) && img.width == d.width && img.height == d.height {
                if let Err(e) = d.send_frame(&img.rgb) {
                    tracing::warn!("Schermo: invio fallito: {e}");
                    display = None;
                    let mut st = lock(&shared.status);
                    st.connected = false;
                    st.error = Some(e);
                    retry_at = Instant::now() + Duration::from_secs(3);
                } else {
                    sent_at = Some(Instant::now());
                }
            }
        }

        let keep_alive_at = sent_at.map_or(now + FRAME_EVERY, |t| t + FRAME_EVERY);
        let wake_at = next_due.min(keep_alive_at);
        sleep_unless_stopped(shared, wake_at.saturating_duration_since(Instant::now()).max(Duration::from_millis(5)));
    }
}

fn key_of(s: &LcdSettings) -> String {
    format!("{:?}/{}/{}/{:?}", s.theme, s.brightness, s.rotation, s.placement)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_sanitized() {
        let mut s = LcdSettings { theme: Theme::Clock, brightness: 0, rotation: 45, ..Default::default() };
        s.sanitize();
        assert_eq!(s.brightness, 10);
        assert_eq!(s.rotation, 0);
        let mut s = LcdSettings { rotation: 450, brightness: 200, ..Default::default() };
        s.sanitize();
        assert_eq!((s.rotation, s.brightness), (90, 100));
    }

    #[test]
    fn old_settings_files_still_load() {
        let s: LcdSettings = serde_json::from_str(r#"{"theme":"clock"}"#).unwrap();
        assert_eq!(s.theme, Theme::Clock);
        assert!(s.enabled);
    }

    #[test]
    fn file_names_are_decoded_and_made_safe() {
        assert_eq!(decode_name("gatto%20nero%C3%A8.gif"), "gatto neroè.gif");
        assert_eq!(decode_name("a%2Fb"), "a_b");
        assert_eq!(decode_name(""), "immagine");
        assert_eq!(decode_name("100%"), "100%");
    }

    #[test]
    fn cpu_load_needs_two_readings() {
        let mut c = CpuLoad::default();
        assert!(c.read().is_none());
        std::thread::sleep(Duration::from_millis(100));
        let v = c.read();
        assert!(v.is_some_and(|v| (0.0..=100.0).contains(&v)));
    }
}
