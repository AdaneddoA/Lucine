//! Controllo delle ventole della scheda madre (chip Nuvoton NCT6687D).
//!
//! L'utente non sceglie i giri: sceglie un profilo (Silenzioso, Bilanciato, Prestazioni) e Lucine
//! porta la potenza di ogni connettore lungo una curva della temperatura della CPU. La
//! temperatura viene filtrata (i picchi brevi dei Ryzen non fanno "pompare" le ventole), la salita
//! è rapida e la discesa lenta.
//!
//! Sicurezze:
//! - le uscite della pompa/CPU non scendono mai sotto il 50% e le ventole mai sotto il 20%;
//! - da 90 °C in su tutto va al massimo, qualunque profilo;
//! - un connettore senza ventola non viene toccato, e uno che si ferma torna all'automatico;
//! - chiudendo Lucine (o se il controllo si interrompe) le ventole tornano in automatico (BIOS);
//! - scelto "Automatico" non viene scritto nulla sul chip.

use std::{
    cell::Cell,
    fs,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    gpu::Gpu,
    drivers::{
        nct6687::{self, FAN_NAMES, Originals, TEMP_NAMES},
        pawnio::{PawnIo, PawnIoError, SuperIo},
    },
    logging::data_dir,
};

/// Connettori reali della scheda (CPU_FAN, PUMP_FAN, SYS_FAN1..4): gli altri registri del chip
/// non hanno un connettore sulla B650 Gaming Plus.
pub const CHANNELS: usize = 6;

/// Cosa c'è collegato a ogni connettore (verificato con «Identifica» sul PC dell'utente).
const CHANNEL_LABELS: [&str; CHANNELS] = ["pompa dell'AIO", "", "radiatore (3) + dietro", "", "davanti (3)", ""];

/// Sensore "PCIe x1" del chip: sulla MS-7E26 legge un valore fisso (~80 °C) che non corrisponde a
/// nessun punto reale della scheda (misurato con termocamera da altri utenti): non lo mostriamo.
const BOGUS_SENSOR: usize = 5;

const EMERGENCY_C: f32 = 90.0;
/// Quanto pesa l'ultima lettura nella temperatura filtrata (a una lettura al secondo).
const TEMP_SMOOTHING: f32 = 0.3;
/// Variazione massima della potenza per secondo, in punti percentuali.
const STEP_UP: f32 = 6.0;
const STEP_DOWN: f32 = 1.5;
/// Sotto questa differenza non si riscrive il chip (evita continui micro-aggiustamenti).
const MIN_CHANGE: f32 = 2.0;
/// Letture consecutive a 0 giri dopo cui una ventola comandata torna all'automatico.
const STALL_TICKS: u32 = 8;
const RECOVER_TICKS: u32 = 10;
/// Per quanto tempo «Identifica» tiene un connettore al massimo.
const IDENTIFY_SECONDS: u64 = 6;

// ---------------------------------------------------------------------------------------------
// Profili e curve
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    /// Lucine non tocca nulla: comanda il BIOS.
    #[default]
    Auto,
    Silent,
    Balanced,
    Performance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// CPU_FAN e PUMP_FAN: di solito la pompa dell'AIO, che non va rallentata troppo.
    Pump,
    Fan,
}

impl Kind {
    pub fn of(channel: usize) -> Self {
        if channel < 2 { Kind::Pump } else { Kind::Fan }
    }

    pub fn floor(self) -> f32 {
        match self {
            Kind::Pump => 50.0,
            Kind::Fan => 20.0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Pump => "pump",
            Kind::Fan => "fan",
        }
    }
}

type Curve = &'static [(f32, f32)];

/// (temperatura CPU in °C, potenza in %) per le ventole del case.
fn fan_curve(profile: Profile) -> Curve {
    match profile {
        Profile::Silent | Profile::Auto => &[(40.0, 25.0), (55.0, 25.0), (65.0, 35.0), (75.0, 55.0), (85.0, 80.0), (90.0, 100.0)],
        Profile::Balanced => &[(40.0, 30.0), (50.0, 30.0), (60.0, 40.0), (70.0, 60.0), (80.0, 85.0), (85.0, 100.0)],
        Profile::Performance => &[(40.0, 40.0), (50.0, 50.0), (60.0, 65.0), (70.0, 85.0), (75.0, 100.0)],
    }
}

/// Curve per CPU_FAN / PUMP_FAN: partono dal 50% e arrivano al 100%.
fn pump_curve(profile: Profile) -> Curve {
    match profile {
        Profile::Silent | Profile::Auto => &[(40.0, 50.0), (60.0, 50.0), (70.0, 60.0), (80.0, 80.0), (88.0, 100.0)],
        Profile::Balanced => &[(40.0, 55.0), (55.0, 55.0), (65.0, 65.0), (75.0, 85.0), (82.0, 100.0)],
        Profile::Performance => &[(40.0, 70.0), (45.0, 70.0), (60.0, 85.0), (70.0, 100.0)],
    }
}

/// Curve della temperatura della scheda video per le ventole del case (la pompa non la guarda).
fn gpu_curve(profile: Profile) -> Curve {
    match profile {
        Profile::Silent | Profile::Auto => &[(50.0, 25.0), (60.0, 30.0), (68.0, 45.0), (75.0, 65.0), (82.0, 90.0), (88.0, 100.0)],
        Profile::Balanced => &[(50.0, 30.0), (58.0, 35.0), (66.0, 50.0), (73.0, 70.0), (80.0, 90.0), (85.0, 100.0)],
        Profile::Performance => &[(45.0, 40.0), (55.0, 50.0), (65.0, 70.0), (72.0, 90.0), (78.0, 100.0)],
    }
}

fn interpolate(curve: Curve, temp: f32) -> f32 {
    let (first, last) = (curve[0], curve[curve.len() - 1]);
    if temp <= first.0 {
        return first.1;
    }
    if temp >= last.0 {
        return last.1;
    }
    for w in curve.windows(2) {
        let ((t0, p0), (t1, p1)) = (w[0], w[1]);
        if temp <= t1 {
            return p0 + (p1 - p0) * (temp - t0) / (t1 - t0);
        }
    }
    last.1
}

/// Potenza (%) che la curva del profilo chiede a questa temperatura.
pub fn curve_percent(profile: Profile, kind: Kind, temp: f32) -> f32 {
    let curve = match kind {
        Kind::Pump => pump_curve(profile),
        Kind::Fan => fan_curve(profile),
    };
    interpolate(curve, temp).max(kind.floor())
}

/// Potenza (%) di un connettore: la pompa segue solo la CPU, le ventole del case anche la scheda
/// video (quella più calda decide).
pub fn target_percent(profile: Profile, kind: Kind, cpu: f32, gpu: Option<f32>) -> f32 {
    let from_cpu = curve_percent(profile, kind, cpu);
    match (kind, gpu) {
        (Kind::Fan, Some(g)) => from_cpu.max(interpolate(gpu_curve(profile), g).max(kind.floor())),
        _ => from_cpu,
    }
}

/// Passo verso il bersaglio: sale in fretta, scende piano.
fn slew(current: f32, target: f32) -> f32 {
    if target > current { (current + STEP_UP).min(target) } else { (current - STEP_DOWN).max(target) }
}

fn pwm_of(percent: f32) -> u8 {
    (percent.clamp(0.0, 100.0) * 2.55).round() as u8
}

fn percent_of(pwm: u8) -> f32 {
    f32::from(pwm) / 2.55
}

// ---------------------------------------------------------------------------------------------
// Impostazioni
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ChannelMode {
    /// Segue il profilo scelto.
    #[default]
    Profile,
    /// Comanda il BIOS, qualunque sia il profilo.
    Auto,
    /// Potenza fissa.
    Fixed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelSetting {
    pub mode: ChannelMode,
    /// Potenza in % usata nel modo fisso.
    pub fixed: u8,
}

impl Default for ChannelSetting {
    fn default() -> Self {
        Self { mode: ChannelMode::Profile, fixed: 60 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FanSettings {
    pub profile: Profile,
    pub channels: Vec<ChannelSetting>,
}

impl Default for FanSettings {
    fn default() -> Self {
        Self { profile: Profile::Auto, channels: vec![ChannelSetting::default(); CHANNELS] }
    }
}

impl FanSettings {
    fn sanitize(&mut self) {
        self.channels.resize(CHANNELS, ChannelSetting::default());
        for (i, c) in self.channels.iter_mut().enumerate() {
            let floor = Kind::of(i).floor() as u8;
            c.fixed = c.fixed.clamp(floor, 100);
        }
    }
}

fn settings_path() -> std::path::PathBuf {
    data_dir().join("fans.json")
}

fn load_settings() -> FanSettings {
    let mut settings = match fs::read_to_string(settings_path()) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("Impostazioni ventole illeggibili, uso quelle di default: {e}");
            FanSettings::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => FanSettings::default(),
        Err(e) => {
            tracing::warn!("Impostazioni ventole non lette: {e}");
            FanSettings::default()
        }
    };
    settings.sanitize();
    settings
}

fn save_settings(settings: &FanSettings) {
    let path = settings_path();
    let tmp = path.with_extension("json.tmp");
    let result = serde_json::to_string_pretty(settings)
        .map_err(|e| e.to_string())
        .and_then(|text| fs::create_dir_all(data_dir()).and_then(|()| fs::write(&tmp, text)).map_err(|e| e.to_string()))
        .and_then(|()| fs::rename(&tmp, &path).map_err(|e| e.to_string()));
    if let Err(e) = result {
        tracing::error!("Impostazioni ventole non salvate: {e}");
    }
}

// ---------------------------------------------------------------------------------------------
// Stato mostrato nell'interfaccia
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Serialize, Default)]
pub struct SensorState {
    pub name: &'static str,
    pub celsius: f32,
}

#[derive(Clone, Serialize)]
pub struct ChannelState {
    pub id: usize,
    pub name: &'static str,
    /// "pump" (CPU_FAN, PUMP_FAN) oppure "fan".
    pub kind: &'static str,
    /// Cosa c'è collegato (vuoto se non lo sappiamo).
    pub label: &'static str,
    pub rpm: u16,
    /// Potenza attuale dell'uscita, in %.
    pub percent: u8,
    /// C'è una ventola collegata (gira, oppure la sta comandando Lucine).
    pub connected: bool,
    /// Sta comandando Lucine (altrimenti il BIOS).
    pub controlled: bool,
    /// Potenza a cui la sta portando Lucine (la discesa è lenta di proposito), in %.
    pub target: Option<u8>,
    /// Si è fermata mentre Lucine la comandava: è tornata all'automatico.
    pub stalled: bool,
    pub floor: u8,
}

#[derive(Clone, Serialize, Default)]
pub struct Status {
    /// Il chip è stato trovato e lo leggiamo.
    pub ready: bool,
    pub error: Option<String>,
    pub needs_admin: bool,
    pub needs_driver: bool,
    /// Temperatura della CPU, filtrata (quella usata dalle curve).
    pub temp: f32,
    /// Sopra il limite di sicurezza: tutto al massimo.
    pub emergency: bool,
    pub sensors: Vec<SensorState>,
    pub channels: Vec<ChannelState>,
}

#[derive(Serialize)]
pub struct FanState {
    pub settings: FanSettings,
    #[serde(flatten)]
    pub status: Status,
}

// ---------------------------------------------------------------------------------------------
// Thread di controllo
// ---------------------------------------------------------------------------------------------

struct Shared {
    /// Ultima volta che l'interfaccia ha chiesto lo stato (con la finestra chiusa non si legge la GPU).
    ui_seen: Mutex<Option<Instant>>,
    /// Connettore da tenere al massimo per riconoscerlo, e fino a quando.
    identify: Mutex<Option<(usize, Instant)>>,
    settings: Mutex<FanSettings>,
    status: Mutex<Status>,
    stop: AtomicBool,
}

static SHARED: Mutex<Option<std::sync::Arc<Shared>>> = Mutex::new(None);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn start() {
    let mut slot = lock(&SHARED);
    if slot.is_some() {
        return;
    }
    let shared = std::sync::Arc::new(Shared { ui_seen: Mutex::new(None), identify: Mutex::new(None), settings: Mutex::new(load_settings()), status: Mutex::new(Status::default()), stop: AtomicBool::new(false) });
    let worker = shared.clone();
    match thread::Builder::new().name("fans".into()).spawn(move || run(&worker)) {
        Ok(handle) => {
            *slot = Some(shared);
            *lock(&THREAD) = Some(handle);
        }
        Err(e) => tracing::error!("Impossibile avviare il controllo delle ventole: {e}"),
    }
}

/// Ferma il controllo e aspetta che le ventole siano tornate in automatico.
pub fn shutdown() {
    let shared = lock(&SHARED).take();
    if let Some(shared) = shared {
        shared.stop.store(true, Ordering::Relaxed);
    }
    if let Some(handle) = lock(&THREAD).take()
        && handle.join().is_err() {
            tracing::error!("Il thread delle ventole è terminato con un panic");
        }
}

pub fn state() -> Result<FanState, String> {
    let shared = lock(&SHARED).clone().ok_or("controllo ventole non avviato")?;
    *lock(&shared.ui_seen) = Some(Instant::now());
    let settings = lock(&shared.settings).clone();
    let status = lock(&shared.status).clone();
    Ok(FanState { settings, status })
}

/// Ultimo stato letto, senza far credere al controllo che la finestra sia aperta.
pub fn snapshot() -> Option<Status> {
    let shared = lock(&SHARED).clone()?;
    Some(lock(&shared.status).clone())
}

pub fn set(mut settings: FanSettings) -> Result<FanState, String> {
    settings.sanitize();
    let shared = lock(&SHARED).clone().ok_or("controllo ventole non avviato")?;
    save_settings(&settings);
    *lock(&shared.settings) = settings;
    state()
}

/// Porta un connettore al massimo per qualche secondo, per riconoscere quali ventole sono (si sente).
pub fn identify(channel: usize) -> Result<(), String> {
    if channel >= CHANNELS {
        return Err(format!("connettore {channel} inesistente"));
    }
    let shared = lock(&SHARED).clone().ok_or("controllo ventole non avviato")?;
    if !lock(&shared.status).ready {
        return Err("il chip delle ventole non è disponibile".into());
    }
    tracing::info!("Ventole: identifico {} (massimo per {IDENTIFY_SECONDS} s)", FAN_NAMES[channel]);
    *lock(&shared.identify) = Some((channel, Instant::now() + Duration::from_secs(IDENTIFY_SECONDS)));
    Ok(())
}

fn sleep_unless_stopped(shared: &Shared, total: Duration) {
    let step = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    while waited < total && !shared.stop.load(Ordering::Relaxed) {
        thread::sleep(step);
        waited += step;
    }
}

fn run(shared: &Shared) {
    while !shared.stop.load(Ordering::Relaxed) {
        match connect() {
            Ok((sio, originals)) => {
                tracing::info!("Ventole: chip {:#06x} trovato, controllo pronto", sio.chip_id);
                if let Err(e) = control_loop(shared, &sio, &originals) {
                    tracing::error!("Ventole: controllo interrotto: {e}");
                    let mut st = lock(&shared.status);
                    st.ready = false;
                    st.error = Some(e);
                }
            }
            Err(e) => {
                let mut st = lock(&shared.status);
                let first = st.error.as_deref() != Some(&e.to_string());
                st.ready = false;
                st.needs_admin = matches!(e, PawnIoError::AccessDenied);
                st.needs_driver = matches!(e, PawnIoError::NotInstalled(_));
                st.error = Some(e.to_string());
                drop(st);
                if first {
                    tracing::warn!("Ventole non disponibili: {e}");
                }
                if matches!(e, PawnIoError::AccessDenied) {
                    return; // serve riavviare Lucine come amministratore
                }
            }
        }
        sleep_unless_stopped(shared, Duration::from_secs(10));
    }
}

fn connect() -> Result<(SuperIo<'static>, Originals), PawnIoError> {
    let pawn = PawnIo::global()?;
    let sio = SuperIo::open_nuvoton(pawn)?;
    let originals = nct6687::read_originals(&sio).map_err(PawnIoError::Other)?;
    Ok((sio, originals))
}

/// Alla chiusura (anche per un panic) rimette in automatico le ventole che Lucine ha toccato.
/// Se non ne ha toccata nessuna, non scrive nulla sul chip.
struct RestoreOnDrop<'a> {
    sio: &'a SuperIo<'a>,
    originals: &'a Originals,
    /// Bit N = Lucine ha comandato (o provato a comandare) la ventola N.
    touched: Cell<u8>,
}

impl Drop for RestoreOnDrop<'_> {
    fn drop(&mut self) {
        let mask = self.touched.get();
        if mask == 0 {
            return;
        }
        match nct6687::restore(self.sio, self.originals, mask) {
            Ok(()) => tracing::info!("Ventole: rimesse in automatico"),
            Err(e) => tracing::error!("Ventole: NON rimesse in automatico: {e}"),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct ChannelRuntime {
    /// Ultima potenza scritta, in % (None: comanda il BIOS).
    applied: Option<f32>,
    /// Potenza "ideale" che sta salendo o scendendo verso il bersaglio.
    percent: f32,
    zero_ticks: u32,
    ok_ticks: u32,
    stalled: bool,
    /// Nel giro precedente era tenuta al massimo da «Identifica».
    identifying: bool,
}

fn control_loop(shared: &Shared, sio: &SuperIo<'_>, originals: &Originals) -> Result<(), String> {
    let restore = RestoreOnDrop { sio, originals, touched: Cell::new(0) };
    let mut smooth: Option<f32> = None;
    let mut runtime = [ChannelRuntime::default(); CHANNELS];
    let mut read_failures = 0u32;
    let mut write_failures = 0u32;
    let mut last_error = String::new();
    let mut gpu: Option<Gpu> = None;
    let mut gpu_smooth: Option<f32> = None;
    let mut gpu_retry_at = Instant::now();

    while !shared.stop.load(Ordering::Relaxed) {
        let snap = match nct6687::read_snapshot(sio) {
            Ok(s) => {
                read_failures = 0;
                s
            }
            Err(e) => {
                read_failures += 1;
                tracing::warn!("Ventole: lettura fallita ({read_failures}): {e}");
                if read_failures >= 5 {
                    return Err(format!("lettura del chip ripetutamente fallita: {e}"));
                }
                sleep_unless_stopped(shared, Duration::from_secs(1));
                continue;
            }
        };

        let settings = lock(&shared.settings).clone();
        let raw = snap.temps[0];
        let valid = raw > 0.0 && raw < 125.0;
        let temp = if valid {
            let t = smooth.map_or(raw, |s| s + (raw - s) * TEMP_SMOOTHING);
            smooth = Some(t);
            t
        } else {
            smooth.unwrap_or(0.0)
        };
        let emergency = valid && raw >= EMERGENCY_C;
        let identified = lock(&shared.identify).filter(|(_, until)| Instant::now() < *until).map(|(i, _)| i);

        // Temperatura della scheda video: serve per comandare le ventole, e per mostrarla finché
        // la finestra è aperta. Altrimenti NVML non viene nemmeno caricata (Lucine resta leggera).
        let ui_open = lock(&shared.ui_seen).is_some_and(|t| t.elapsed() < Duration::from_secs(10));
        let mut gpu_temp: Option<f32> = None;
        if settings.profile == Profile::Auto && !ui_open {
            gpu = None;
            gpu_smooth = None;
        } else {
            if gpu.is_none() && Instant::now() >= gpu_retry_at {
                match Gpu::open() {
                    Ok(g) => {
                        tracing::info!("Ventole: temperatura della scheda video disponibile");
                        gpu = Some(g);
                    }
                    Err(e) => {
                        tracing::info!("Ventole: scheda video non letta ({e}): le ventole seguono solo la CPU");
                        gpu_retry_at = Instant::now() + Duration::from_secs(120);
                    }
                }
            }
            if let Some(g) = &gpu {
                match g.temperature() {
                    Ok(t) if t > 0.0 && t < 125.0 => {
                        let v = gpu_smooth.map_or(t, |s| s + (t - s) * TEMP_SMOOTHING);
                        gpu_smooth = Some(v);
                        gpu_temp = Some(v);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        tracing::warn!("Ventole: {e}");
                        gpu = None;
                        gpu_retry_at = Instant::now() + Duration::from_secs(30);
                    }
                }
            }
        }
        // Le ventole usano la GPU solo se Lucine le sta comandando.
        let gpu_for_fans = if settings.profile == Profile::Auto { None } else { gpu_temp };

        let mut commands: Vec<nct6687::FanCommand> = Vec::new();
        let mut planned: [Option<(f32, f32)>; CHANNELS] = [None; CHANNELS]; // (potenza prossima, bersaglio)
        for i in 0..CHANNELS {
            let rt = &mut runtime[i];
            let rpm = snap.rpm[i];
            let controlled = rt.applied.is_some();

            // Ventola ferma mentre la comandiamo: si rimette in automatico e si aspetta che riparta.
            if rpm == 0 && controlled {
                rt.zero_ticks += 1;
            } else if rpm == 0 {
                rt.zero_ticks = 0;
                rt.ok_ticks = 0;
            } else {
                rt.zero_ticks = 0;
                rt.ok_ticks += 1;
            }
            if controlled && rt.zero_ticks >= STALL_TICKS && !rt.stalled {
                rt.stalled = true;
                tracing::warn!("Ventole: {} è ferma (0 giri): la rimetto in automatico", FAN_NAMES[i]);
            }
            if rt.stalled && rt.ok_ticks >= RECOVER_TICKS && !controlled {
                rt.stalled = false;
            }

            let kind = Kind::of(i);
            let cs = &settings.channels[i];
            let identify_now = identified == Some(i) && rpm > 0;
            let was_identifying = std::mem::replace(&mut rt.identifying, identify_now);
            let wanted: Option<f32> = if identify_now {
                Some(100.0)
            } else if !valid || settings.profile == Profile::Auto || rt.stalled || (rpm == 0 && !controlled) {
                None
            } else {
                match cs.mode {
                    ChannelMode::Auto => None,
                    ChannelMode::Profile => Some(target_percent(settings.profile, kind, temp, gpu_for_fans)),
                    ChannelMode::Fixed => Some(f32::from(cs.fixed).max(kind.floor())),
                }
            };

            match wanted {
                None => {
                    if controlled {
                        commands.push((i, None));
                    }
                }
                Some(target) => {
                    let current = if controlled { rt.percent } else { percent_of(snap.pwm[i]) };
                    // Finita l'identificazione il connettore torna subito al valore normale.
                    let next = if emergency || identify_now {
                        100.0
                    } else if was_identifying {
                        target
                    } else {
                        slew(current, target)
                    };
                    let differs = match rt.applied {
                        None => true,
                        Some(a) => (next - a).abs() >= MIN_CHANGE || ((next - target).abs() < 0.5 && (next - a).abs() >= 1.0),
                    };
                    planned[i] = Some((next, target));
                    if differs {
                        commands.push((i, Some(pwm_of(next))));
                    }
                }
            }
        }

        for &(i, cmd) in &commands {
            if cmd.is_some() {
                restore.touched.set(restore.touched.get() | (1 << i));
            }
        }
        if !commands.is_empty() {
            let text: Vec<String> = commands
                .iter()
                .map(|&(i, c)| format!("{} {}", FAN_NAMES[i], c.map_or("auto".to_string(), |v| format!("{}% (letta {}%, {} giri)", (f32::from(v) / 2.55).round(), percent_of(snap.pwm[i]).round(), snap.rpm[i]))))
                .collect();
            tracing::debug!("Ventole: CPU {temp:.0} °C{} → {}", gpu_temp.map_or(String::new(), |g| format!(", GPU {g:.0} °C")), text.join(" · "));
        }
        match nct6687::apply(sio, &commands, originals) {
            Ok(()) => {
                write_failures = 0;
                for &(i, cmd) in &commands {
                    runtime[i].applied = cmd.map(|_| planned[i].map_or(0.0, |p| p.0));
                    if cmd.is_none() {
                        runtime[i].zero_ticks = 0;
                    }
                }
                for i in 0..CHANNELS {
                    if let Some((next, _)) = planned[i] {
                        runtime[i].percent = next;
                    }
                }
            }
            Err(e) => {
                write_failures += 1;
                if e != last_error {
                    tracing::error!("Ventole: scrittura fallita: {e}");
                    last_error.clone_from(&e);
                }
                if write_failures >= 3 {
                    return Err(format!("scrittura sul chip ripetutamente fallita: {e}"));
                }
            }
        }

        // Stato per l'interfaccia.
        {
            let mut st = lock(&shared.status);
            st.ready = true;
            st.error = None;
            st.needs_admin = false;
            st.needs_driver = false;
            st.temp = temp;
            st.emergency = emergency;
            st.sensors = (0..TEMP_NAMES.len())
                .filter(|&i| i != BOGUS_SENSOR && snap.temps[i] > 0.0 && snap.temps[i] < 125.0)
                .map(|i| SensorState { name: TEMP_NAMES[i], celsius: snap.temps[i] })
                .collect();
            if let Some(g) = gpu_temp {
                st.sensors.push(SensorState { name: "GPU", celsius: g });
            }
            st.channels = (0..CHANNELS)
                .map(|i| ChannelState {
                    id: i,
                    name: FAN_NAMES[i],
                    kind: Kind::of(i).label(),
                    label: CHANNEL_LABELS[i],
                    rpm: snap.rpm[i],
                    percent: percent_of(snap.pwm[i]).round() as u8,
                    connected: snap.rpm[i] > 0 || runtime[i].applied.is_some(),
                    controlled: runtime[i].applied.is_some(),
                    target: planned[i].map(|(_, target)| target.round() as u8),
                    stalled: runtime[i].stalled,
                    floor: Kind::of(i).floor() as u8,
                })
                .collect();
        }

        sleep_unless_stopped(shared, Duration::from_secs(1));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILES: [Profile; 3] = [Profile::Silent, Profile::Balanced, Profile::Performance];

    #[test]
    fn curves_never_go_below_the_floor_and_never_decrease_with_temperature() {
        for profile in PROFILES {
            for kind in [Kind::Pump, Kind::Fan] {
                let mut previous = 0.0;
                for t in 0..=120 {
                    let p = curve_percent(profile, kind, t as f32);
                    assert!(p >= kind.floor() - 0.01, "{profile:?} {kind:?} a {t} °C: {p}%");
                    assert!(p <= 100.0 + 0.01, "{profile:?} {kind:?} a {t} °C: {p}%");
                    assert!(p + 0.01 >= previous, "{profile:?} {kind:?}: scende salendo la temperatura a {t} °C");
                    previous = p;
                }
            }
        }
    }

    #[test]
    fn every_profile_reaches_full_power_before_the_emergency_limit() {
        for profile in PROFILES {
            for kind in [Kind::Pump, Kind::Fan] {
                assert!(curve_percent(profile, kind, EMERGENCY_C) >= 99.9, "{profile:?} {kind:?}");
            }
        }
    }

    #[test]
    fn profiles_are_ordered_from_quiet_to_fast() {
        for t in (30..90).step_by(5) {
            for kind in [Kind::Pump, Kind::Fan] {
                let (s, b, p) = (
                    curve_percent(Profile::Silent, kind, t as f32),
                    curve_percent(Profile::Balanced, kind, t as f32),
                    curve_percent(Profile::Performance, kind, t as f32),
                );
                assert!(s <= b + 0.01 && b <= p + 0.01, "{kind:?} a {t} °C: {s} {b} {p}");
            }
        }
    }

    #[test]
    fn case_fans_follow_the_hotter_of_cpu_and_gpu_but_the_pump_only_the_cpu() {
        for profile in PROFILES {
            // GPU rovente, CPU fredda: le ventole del case salgono, la pompa no.
            let fan_hot_gpu = target_percent(profile, Kind::Fan, 40.0, Some(85.0));
            let fan_no_gpu = target_percent(profile, Kind::Fan, 40.0, None);
            assert!(fan_hot_gpu > fan_no_gpu + 30.0, "{profile:?}: {fan_hot_gpu} vs {fan_no_gpu}");
            assert_eq!(target_percent(profile, Kind::Pump, 40.0, Some(85.0)), target_percent(profile, Kind::Pump, 40.0, None));
            // GPU fredda: non abbassa mai quello che chiede la CPU.
            for t in (30..100).step_by(5) {
                let with = target_percent(profile, Kind::Fan, t as f32, Some(35.0));
                assert!(with + 0.01 >= curve_percent(profile, Kind::Fan, t as f32), "{profile:?} a {t} °C");
            }
        }
    }

    #[test]
    fn gpu_curves_stay_above_the_floor_and_reach_full_power() {
        for profile in PROFILES {
            let mut previous = 0.0;
            for t in 0..=110 {
                let p = target_percent(profile, Kind::Fan, 20.0, Some(t as f32));
                assert!((Kind::Fan.floor() - 0.01..=100.01).contains(&p), "{profile:?} GPU {t}: {p}");
                assert!(p + 0.01 >= previous, "{profile:?}: scende con la GPU a {t} °C");
                previous = p;
            }
            assert!(target_percent(profile, Kind::Fan, 20.0, Some(90.0)) >= 99.9, "{profile:?}");
        }
    }

    #[test]
    fn power_rises_fast_and_falls_slowly_without_overshooting() {
        assert_eq!(slew(30.0, 100.0), 30.0 + STEP_UP);
        assert_eq!(slew(98.0, 100.0), 100.0);
        assert_eq!(slew(60.0, 25.0), 60.0 - STEP_DOWN);
        assert_eq!(slew(26.0, 25.0), 25.0);
        assert_eq!(slew(40.0, 40.0), 40.0);
    }

    #[test]
    fn percent_and_pwm_round_trip() {
        for pwm in 0..=255u8 {
            assert_eq!(pwm_of(percent_of(pwm)), pwm);
        }
        assert_eq!(pwm_of(150.0), 255);
        assert_eq!(pwm_of(-5.0), 0);
    }

    #[test]
    fn settings_are_sanitized_to_the_real_connectors_and_floors() {
        let mut s = FanSettings { profile: Profile::Silent, channels: vec![ChannelSetting { mode: ChannelMode::Fixed, fixed: 0 }; 2] };
        s.sanitize();
        assert_eq!(s.channels.len(), CHANNELS);
        assert_eq!(s.channels[0].fixed, 50); // pompa/CPU: minimo 50%
        assert_eq!(s.channels[1].fixed, 50);
        assert_eq!(s.channels[2].fixed, 60); // il valore di default dei canali aggiunti
        let mut s = FanSettings::default();
        s.channels[3] = ChannelSetting { mode: ChannelMode::Fixed, fixed: 7 };
        s.channels[4] = ChannelSetting { mode: ChannelMode::Fixed, fixed: 250 };
        s.sanitize();
        assert_eq!(s.channels[3].fixed, 20);
        assert_eq!(s.channels[4].fixed, 100);
    }

    #[test]
    fn default_settings_leave_everything_to_the_bios() {
        assert_eq!(FanSettings::default().profile, Profile::Auto);
        let json = serde_json::to_string(&FanSettings::default()).unwrap();
        let back: FanSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, FanSettings::default());
        // Un file vecchio o vuoto non rompe nulla.
        let empty: FanSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, FanSettings::default());
    }
}
