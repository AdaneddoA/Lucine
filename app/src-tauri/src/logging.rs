//! Log centralizzato.
//!
//! Tutto passa da qui: backend Rust, panic, errori del frontend.
//! File: %LOCALAPPDATA%\Lucine\logs\lucine.AAAA-MM-GG.log (rotazione giornaliera, ultimi 7 giorni).
//! Orari in UTC. Livello di default: info (debug per il codice nostro).
//! Per cambiarlo: variabile d'ambiente LUCINE_LOG, es. `LUCINE_LOG=debug`.

use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    process::Command,
    sync::OnceLock,
};

use serde::Serialize;
use tracing_appender::{
    non_blocking::{self, WorkerGuard},
    rolling::{Builder, Rotation},
};
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

static GUARD: OnceLock<WorkerGuard> = OnceLock::new();

const FILE_PREFIX: &str = "lucine";
const FILE_SUFFIX: &str = "log";
/// Quanti byte leggere, al massimo, dalla coda del file quando lo mostriamo.
const TAIL_BYTES: u64 = 256 * 1024;
/// Un singolo messaggio dal frontend non può occupare più di così.
const MAX_FRONTEND_MESSAGE: usize = 4000;

/// Cartella dei dati dell'app (impostazioni, backup): %LOCALAPPDATA%\Lucine
pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Lucine")
}

pub fn log_dir() -> PathBuf {
    data_dir().join("logs")
}

/// Da chiamare una sola volta, per primo, all'avvio.
pub fn init() {
    let dir = log_dir();
    let dir_error = fs::create_dir_all(&dir).err();

    let appender = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix(FILE_PREFIX)
        .filename_suffix(FILE_SUFFIX)
        .max_log_files(7)
        .build(&dir);

    let appender_error = appender.as_ref().err().map(|e| e.to_string());

    let file_layer = appender.ok().map(|a| {
        let (writer, guard) = non_blocking::NonBlockingBuilder::default()
            .lossy(false)
            .finish(a);
        let _ = GUARD.set(guard);
        fmt::layer().with_writer(writer).with_ansi(false)
    });

    let filter = EnvFilter::try_from_env("LUCINE_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info,app_lib=debug,frontend=debug"));

    tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(fmt::layer().with_writer(std::io::stderr))
        .init();

    // Un panic è un errore grave: finisce sempre nel log, con il punto esatto e il backtrace.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        tracing::error!(
            target: "panic",
            "PANIC nel thread '{}': {info}\n{}",
            thread.name().unwrap_or("?"),
            std::backtrace::Backtrace::force_capture()
        );
        // Il writer è asincrono: senza questa pausa, con panic = "abort" l'ultima riga si perderebbe.
        std::thread::sleep(std::time::Duration::from_millis(200));
        previous(info);
    }));

    tracing::info!(
        "Lucine {} avviato — log in {}",
        env!("CARGO_PKG_VERSION"),
        dir.display()
    );
    if let Some(e) = dir_error {
        tracing::error!("Impossibile creare la cartella dei log: {e}");
    }
    if let Some(e) = appender_error {
        tracing::error!("Impossibile aprire il file di log, uso solo la console: {e}");
    }
}

/// Il file di log più recente, se esiste.
fn latest_log_file() -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(log_dir())
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(FILE_PREFIX) && n.ends_with(FILE_SUFFIX))
        })
        .collect();
    files.sort();
    files.pop()
}

#[derive(Serialize)]
pub struct LogView {
    pub dir: String,
    pub file: Option<String>,
    pub tail: String,
}

/// Un errore del frontend (JavaScript) finisce nello stesso log del backend.
#[tauri::command]
pub fn log_frontend(level: String, message: String) {
    let message: String = message.chars().take(MAX_FRONTEND_MESSAGE).collect();
    match level.as_str() {
        "error" => tracing::error!(target: "frontend", "{message}"),
        "warn" => tracing::warn!(target: "frontend", "{message}"),
        _ => tracing::info!(target: "frontend", "{message}"),
    }
}

/// Ultime `lines` righe del log più recente.
#[tauri::command(async)]
pub fn read_log(lines: usize) -> LogView {
    let dir = log_dir().display().to_string();
    let Some(path) = latest_log_file() else {
        return LogView { dir, file: None, tail: String::new() };
    };

    let tail = (|| -> std::io::Result<String> {
        let mut f = File::open(&path)?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        let all: Vec<&str> = text.lines().collect();
        let start = all.len().saturating_sub(lines.min(2000));
        Ok(all[start..].join("\n"))
    })()
    .unwrap_or_else(|e| format!("Impossibile leggere il log: {e}"));

    LogView {
        dir,
        file: path.file_name().map(|n| n.to_string_lossy().into_owned()),
        tail,
    }
}

#[tauri::command]
pub fn open_log_dir() -> Result<(), String> {
    let dir = log_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Command::new("explorer")
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .inspect_err(|e| tracing::error!("Impossibile aprire la cartella dei log: {e}"))
        .map_err(|e| e.to_string())
}
