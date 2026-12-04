//! Programmi che partono con Windows: elenco e interruttore acceso/spento.
//!
//! Non si cancella mai niente. Si usa lo stesso meccanismo di «Gestione attività → Avvio»:
//! per le voci del registro (`Run`) e per le cartelle Esecuzione automatica, Windows guarda la chiave
//! `Explorer\StartupApproved` (primo byte pari = acceso, dispari = spento); per le attività
//! pianificate "al login/all'avvio" si usa `schtasks /Change /ENABLE|/DISABLE`.
//! Così Gestione attività e Lucine vedono sempre le stesse cose e si può sempre tornare indietro.
//!
//! Non si toccano le voci di Lucine stessa e le attività interne di Windows (`\Microsoft\Windows\…`).

use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use winreg::{
    RegKey, RegValue,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, RegType},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_WOW: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Voce del registro dell'utente.
    RunUser,
    /// Voce del registro valida per tutti gli utenti.
    RunSystem,
    /// File nella cartella Esecuzione automatica dell'utente.
    FolderUser,
    /// File nella cartella Esecuzione automatica di tutti gli utenti.
    FolderSystem,
    /// Attività pianificata al login o all'avvio.
    Task,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub id: String,
    /// Nome da mostrare (la descrizione del programma, se il file la contiene).
    pub name: String,
    /// Nome tecnico (della voce di registro, del file o dell'attività), per riconoscerla.
    pub original: String,
    pub command: String,
    pub kind: Kind,
    pub enabled: bool,
    /// Perché non si può cambiare da qui (nome illeggibile, ecc.).
    pub locked: Option<String>,
}

/// Dove si trova una voce: si ricava dall'id, e l'id si accetta solo se è nell'elenco vero.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Loc {
    Run { system: bool, wow: bool, value: String },
    Folder { system: bool, file: String },
    Task { name: String },
}

impl Loc {
    fn id(&self) -> String {
        match self {
            Loc::Run { system, wow, value } => format!("run:{}:{}:{value}", hive_name(*system), u8::from(*wow)),
            Loc::Folder { system, file } => format!("folder:{}:{file}", hive_name(*system)),
            Loc::Task { name } => format!("task:{name}"),
        }
    }

    fn parse(id: &str) -> Option<Loc> {
        let (kind, rest) = id.split_once(':')?;
        let hive = |s: &str| match s {
            "hkcu" => Some(false),
            "hklm" => Some(true),
            _ => None,
        };
        match kind {
            "run" => {
                let mut p = rest.splitn(3, ':');
                let system = hive(p.next()?)?;
                let wow = p.next()? == "1";
                Some(Loc::Run { system, wow, value: p.next()?.to_string() })
            }
            "folder" => {
                let (h, file) = rest.split_once(':')?;
                Some(Loc::Folder { system: hive(h)?, file: file.to_string() })
            }
            "task" => Some(Loc::Task { name: rest.to_string() }),
            _ => None,
        }
    }
}

fn hive_name(system: bool) -> &'static str {
    if system { "hklm" } else { "hkcu" }
}

fn hive(system: bool) -> RegKey {
    RegKey::predef(if system { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER })
}

// ---------------------------------------------------------------------------------------------
// Pezzi puri (provati nei test)
// ---------------------------------------------------------------------------------------------

/// Windows: primo byte pari = acceso (02, 06), dispari = spento (03, 07). Se non c'è niente, è acceso.
fn approval_enabled(bytes: Option<&[u8]>) -> bool {
    bytes.and_then(|b| b.first()).is_none_or(|b| b & 1 == 0)
}

/// Come la scrive Gestione attività: 4 byte di stato + l'ora in cui è stato spento (FILETIME).
fn approval_bytes(enabled: bool, now: SystemTime) -> Vec<u8> {
    let mut out = vec![if enabled { 0x02 } else { 0x03 }, 0, 0, 0];
    let filetime: u64 = if enabled {
        0
    } else {
        let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        (secs + 11_644_473_600) * 10_000_000
    };
    out.extend_from_slice(&filetime.to_le_bytes());
    out
}

fn expand_env(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                match std::env::var(&after[..end]) {
                    Ok(v) if !after[..end].is_empty() => out.push_str(&v),
                    _ => {
                        out.push('%');
                        out.push_str(&after[..end]);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Il file eseguibile di una riga di comando: `"C:\a b\x.exe" -silent`, `C:\x.exe /y`, `%windir%\x.exe`.
fn exe_of(command: &str) -> Option<PathBuf> {
    let command = expand_env(command.trim());
    let path = if let Some(rest) = command.strip_prefix('"') {
        rest.split('"').next()?.to_string()
    } else {
        let lower = command.to_ascii_lowercase();
        match lower.find(".exe") {
            Some(i) => command[..i + 4].to_string(),
            None => command.split_whitespace().next()?.to_string(),
        }
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn is_lucine(command: &str) -> bool {
    let me = std::env::current_exe().ok();
    match (exe_of(command), me) {
        (Some(a), Some(b)) => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
        _ => false,
    }
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let end = text[start..].find(close)? + start;
    Some(&text[start..end])
}

#[derive(Debug, PartialEq)]
struct TaskInfo {
    name: String,
    command: String,
    enabled: bool,
}

/// Dall'output di `schtasks /Query /XML ONE`: le attività utente che partono al login o all'avvio.
fn parse_tasks(output: &str) -> Vec<TaskInfo> {
    output.split("<!-- ").skip(1).filter_map(parse_task_block).collect()
}

fn parse_task_block(block: &str) -> Option<TaskInfo> {
    let name = block.split(" -->").next()?.trim().to_string();
    if name.is_empty() || name.to_ascii_lowercase().starts_with("\\microsoft\\") {
        return None;
    }
    let triggers = between(block, "<Triggers>", "</Triggers>")?;
    if !triggers.contains("<LogonTrigger") && !triggers.contains("<BootTrigger") {
        return None;
    }
    let command = xml_unescape(between(block, "<Command>", "</Command>")?.trim());
    let enabled = between(block, "<Settings>", "</Settings>").is_none_or(|s| !s.contains("<Enabled>false</Enabled>"));
    Some(TaskInfo { name, command, enabled })
}

// ---------------------------------------------------------------------------------------------
// Descrizione del programma (dal file stesso)
// ---------------------------------------------------------------------------------------------

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(path: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(path: *const u16, handle: u32, len: u32, data: *mut u8) -> i32;
    fn VerQueryValueW(block: *const u8, sub: *const u16, out: *mut *const u8, len: *mut u32) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// «Descrizione file» (o nome prodotto) scritta dentro l'eseguibile, per mostrare nomi leggibili.
fn file_description(exe: &Path) -> Option<String> {
    let path = wide(&exe.to_string_lossy());
    let mut handle = 0u32;
    // SAFETY: puntatori validi per tutta la durata delle chiamate; i buffer hanno la dimensione dichiarata.
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr()) == 0 {
            return None;
        }
        let query = |sub: &str| -> Option<String> {
            let sub = wide(sub);
            let (mut ptr, mut len) = (std::ptr::null::<u8>(), 0u32);
            if VerQueryValueW(data.as_ptr(), sub.as_ptr(), &mut ptr, &mut len) == 0 || ptr.is_null() || len == 0 {
                return None;
            }
            let units = std::slice::from_raw_parts(ptr.cast::<u16>(), len as usize);
            let text = String::from_utf16_lossy(units).split('\0').next().unwrap_or_default().trim().to_string();
            (!text.is_empty()).then_some(text)
        };
        let mut langs: Vec<String> = Vec::new();
        let tr = wide("\\VarFileInfo\\Translation");
        let (mut ptr, mut len) = (std::ptr::null::<u8>(), 0u32);
        if VerQueryValueW(data.as_ptr(), tr.as_ptr(), &mut ptr, &mut len) != 0 && !ptr.is_null() {
            let pairs = std::slice::from_raw_parts(ptr.cast::<u16>(), (len / 2) as usize);
            for p in pairs.as_chunks::<2>().0 {
                langs.push(format!("{:04x}{:04x}", p[0], p[1]));
            }
        }
        langs.push("040904b0".into());
        langs.push("040904e4".into());
        for lang in &langs {
            for field in ["FileDescription", "ProductName"] {
                if let Some(t) = query(&format!("\\StringFileInfo\\{lang}\\{field}")) {
                    return Some(t);
                }
            }
        }
    }
    None
}

fn friendly_name(command: &str, fallback: &str) -> String {
    exe_of(command)
        .and_then(|exe| file_description(&exe))
        // descrizioni inutili tipo "Setup" o il solo nome del file non servono
        .filter(|d| d.chars().count() >= 3 && d.chars().count() <= 60)
        .unwrap_or_else(|| fallback.to_string())
}

// ---------------------------------------------------------------------------------------------
// Elenco
// ---------------------------------------------------------------------------------------------

fn read_approval(system: bool, subkey: &str, value: &str) -> bool {
    let bytes = hive(system).open_subkey_with_flags(format!(r"{APPROVED}\{subkey}"), KEY_READ).ok().and_then(|k| k.get_raw_value(value).ok()).map(|v| v.bytes.into_owned());
    approval_enabled(bytes.as_deref())
}

fn write_approval(system: bool, subkey: &str, value: &str, enabled: bool) -> Result<(), String> {
    let (key, _) = hive(system)
        .create_subkey_with_flags(format!(r"{APPROVED}\{subkey}"), KEY_SET_VALUE)
        .map_err(|e| format!("registro non scrivibile ({}): {e}", if system { "serve l'amministratore" } else { "utente" }))?;
    let raw = RegValue { bytes: approval_bytes(enabled, SystemTime::now()).into(), vtype: RegType::REG_BINARY };
    key.set_raw_value(value, &raw).map_err(|e| format!("valore non scritto: {e}"))
}

fn run_entries(system: bool, wow: bool) -> Vec<Entry> {
    let path = if wow { RUN_WOW } else { RUN };
    let Ok(key) = hive(system).open_subkey_with_flags(path, KEY_READ) else { return Vec::new() };
    let subkey = if wow { "Run32" } else { "Run" };
    key.enum_values()
        .filter_map(Result::ok)
        .filter_map(|(name, value)| {
            let command: String = winreg::types::FromRegValue::from_reg_value(&value).ok()?;
            if is_lucine(&command) {
                return None;
            }
            let loc = Loc::Run { system, wow, value: name.clone() };
            Some(Entry {
                id: loc.id(),
                name: friendly_name(&command, &name),
                original: name.clone(),
                command,
                kind: if system { Kind::RunSystem } else { Kind::RunUser },
                enabled: read_approval(system, subkey, &name),
                locked: None,
            })
        })
        .collect()
}

fn folder_path(system: bool) -> Option<PathBuf> {
    let base = std::env::var_os(if system { "ProgramData" } else { "APPDATA" })?;
    Some(PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
}

fn folder_entries(system: bool) -> Vec<Entry> {
    let Some(dir) = folder_path(system) else { return Vec::new() };
    let Ok(read) = fs::read_dir(&dir) else { return Vec::new() };
    read.filter_map(Result::ok)
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            if file.eq_ignore_ascii_case("desktop.ini") || !e.path().is_file() {
                return None;
            }
            let stem = Path::new(&file).file_stem().map_or_else(|| file.clone(), |s| s.to_string_lossy().into_owned());
            let loc = Loc::Folder { system, file: file.clone() };
            Some(Entry {
                id: loc.id(),
                name: stem.clone(),
                original: file.clone(),
                command: e.path().to_string_lossy().into_owned(),
                kind: if system { Kind::FolderSystem } else { Kind::FolderUser },
                enabled: read_approval(system, "StartupFolder", &file),
                locked: None,
            })
        })
        .collect()
}

fn schtasks(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("schtasks").args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| format!("schtasks non eseguibile: {e}"))
}

fn task_entry(t: TaskInfo) -> Option<Entry> {
    if is_lucine(&t.command) || t.name.trim_start_matches('\\').eq_ignore_ascii_case("lucine") {
        return None;
    }
    // Il nome torna dalla console con la sua codifica: con lettere speciali non si riesce a rimandarlo uguale.
    let locked = (!t.name.is_ascii() || t.name.contains('\u{FFFD}')).then(|| "il nome contiene caratteri speciali: usa Utilità di pianificazione".to_string());
    let fallback = t.name.trim_start_matches('\\').to_string();
    Some(Entry { id: Loc::Task { name: t.name.clone() }.id(), name: friendly_name(&t.command, &fallback), original: t.name, command: t.command, kind: Kind::Task, enabled: t.enabled, locked })
}

fn task_entries() -> Vec<Entry> {
    match schtasks(&["/Query", "/XML", "ONE"]) {
        Ok(out) if out.status.success() => parse_tasks(&String::from_utf8_lossy(&out.stdout)).into_iter().filter_map(task_entry).collect(),
        Ok(out) => {
            tracing::warn!("Avvio: elenco attività non letto: {}", String::from_utf8_lossy(&out.stderr).trim());
            Vec::new()
        }
        Err(e) => {
            tracing::warn!("Avvio: {e}");
            Vec::new()
        }
    }
}

/// Tutte le voci di avvio, in ordine: prima quelle accese, poi per nome.
pub fn list() -> Vec<Entry> {
    let mut all = Vec::new();
    all.extend(run_entries(false, false));
    all.extend(run_entries(true, false));
    all.extend(run_entries(true, true));
    all.extend(folder_entries(false));
    all.extend(folder_entries(true));
    all.extend(task_entries());
    all.sort_by(|a, b| b.enabled.cmp(&a.enabled).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    all
}

/// Accende o spegne una voce. L'id deve essere uno di quelli dell'elenco.
pub fn set_enabled(id: &str, enabled: bool) -> Result<Entry, String> {
    let loc = Loc::parse(id).ok_or("voce sconosciuta")?;
    let current = list().into_iter().find(|e| e.id == id).ok_or("questa voce non c'è più: aggiorna l'elenco")?;
    if let Some(reason) = &current.locked {
        return Err(reason.clone());
    }
    match &loc {
        Loc::Run { system, wow, value } => write_approval(*system, if *wow { "Run32" } else { "Run" }, value, enabled)?,
        Loc::Folder { system, file } => write_approval(*system, "StartupFolder", file, enabled)?,
        Loc::Task { name } => {
            let out = schtasks(&["/Change", "/TN", name, if enabled { "/ENABLE" } else { "/DISABLE" }])?;
            if !out.status.success() {
                let text = format!("{} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                return Err(format!("attività non modificata: {}", text.trim()));
            }
        }
    }
    tracing::info!("Avvio: «{}» {}", current.name, if enabled { "acceso" } else { "spento" });
    let mut after = Entry { enabled, ..current };
    // Si rilegge lo stato vero (per il registro è immediato; per le attività si fida di schtasks).
    match &loc {
        Loc::Run { system, wow, value } => after.enabled = read_approval(*system, if *wow { "Run32" } else { "Run" }, value),
        Loc::Folder { system, file } => after.enabled = read_approval(*system, "StartupFolder", file),
        Loc::Task { .. } => {}
    }
    if after.enabled != enabled {
        return Err("Windows non ha accettato la modifica".into());
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_bytes_follow_what_task_manager_writes() {
        assert!(approval_enabled(Some(&[0x02, 0, 0, 0])));
        assert!(approval_enabled(Some(&[0x06, 0, 0, 0])));
        assert!(!approval_enabled(Some(&[0x03, 0, 0, 0])));
        assert!(!approval_enabled(Some(&[0x07, 0, 0, 0])));
        assert!(approval_enabled(None), "senza voce Windows la considera accesa");
        assert!(approval_enabled(Some(&[])));
        let off = approval_bytes(false, UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000));
        assert_eq!(off.len(), 12);
        assert!(!approval_enabled(Some(&off)));
        assert_ne!(off[4..], [0u8; 8], "lo spegnimento ha l'ora");
        let on = approval_bytes(true, SystemTime::now());
        assert!(approval_enabled(Some(&on)));
        assert_eq!(on[4..], [0u8; 8]);
    }

    #[test]
    fn ids_round_trip() {
        for loc in [
            Loc::Run { system: false, wow: false, value: "Steam".into() },
            Loc::Run { system: true, wow: true, value: "Voce:con:due punti".into() },
            Loc::Folder { system: true, file: "SSL USB Control Panel Autostart.lnk".into() },
            Loc::Task { name: "\\Purple".into() },
        ] {
            assert_eq!(Loc::parse(&loc.id()), Some(loc));
        }
        assert_eq!(Loc::parse("run:hkxx:0:a"), None);
        assert_eq!(Loc::parse("boh"), None);
        assert_eq!(Loc::parse("folder:hkcu"), None);
    }

    #[test]
    fn the_executable_is_found_in_a_command_line() {
        assert_eq!(exe_of(r#""C:\Program Files (x86)\Steam\steam.exe" -silent"#), Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")));
        assert_eq!(exe_of(r"C:\Users\x\AppData\Roaming\Spotify\Spotify.exe --autostart --minimized"), Some(PathBuf::from(r"C:\Users\x\AppData\Roaming\Spotify\Spotify.exe")));
        assert_eq!(exe_of(r"C:\Program Files\A B\app.EXE /FORCE"), Some(PathBuf::from(r"C:\Program Files\A B\app.EXE")));
        assert_eq!(exe_of(""), None);
        let root = std::env::var("SystemRoot").unwrap();
        assert_eq!(expand_env(r"%SystemRoot%\x.exe"), format!(r"{root}\x.exe"));
        assert_eq!(expand_env("%NON_ESISTE_MAI%\\x"), "%NON_ESISTE_MAI%\\x");
        assert_eq!(expand_env("100% sicuro"), "100% sicuro");
    }

    #[test]
    fn only_user_logon_and_boot_tasks_are_listed() {
        let xml = r#"<Tasks>
<!-- \Purple -->
<Task version="1.2"><Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
<Settings><Enabled>false</Enabled></Settings>
<Actions><Exec><Command>C:\Giochi\Purple &amp; Co\PurpleLauncher.exe</Command></Exec></Actions></Task>
<!-- \Microsoft\Windows\Defrag\ScheduledDefrag -->
<Task><Triggers><LogonTrigger/></Triggers><Actions><Exec><Command>defrag.exe</Command></Exec></Actions></Task>
<!-- \Aggiornamenti -->
<Task><Triggers><CalendarTrigger/></Triggers><Actions><Exec><Command>up.exe</Command></Exec></Actions></Task>
<!-- \Avvio\Servizio -->
<Task><Triggers><BootTrigger/></Triggers><Settings><Enabled>true</Enabled></Settings><Actions><Exec><Command>svc.exe</Command></Exec></Actions></Task>
</Tasks>"#;
        let tasks = parse_tasks(xml);
        assert_eq!(
            tasks,
            vec![
                TaskInfo { name: "\\Purple".into(), command: r"C:\Giochi\Purple & Co\PurpleLauncher.exe".into(), enabled: false },
                TaskInfo { name: "\\Avvio\\Servizio".into(), command: "svc.exe".into(), enabled: true },
            ]
        );
    }

    #[test]
    fn lucine_itself_is_never_listed() {
        let me = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        assert!(is_lucine(&format!("\"{me}\" --minimized")));
        assert!(task_entry(TaskInfo { name: "\\Lucine".into(), command: "x.exe".into(), enabled: true }).is_none());
        assert!(task_entry(TaskInfo { name: "\\Altro".into(), command: "x.exe".into(), enabled: true }).is_some());
    }

    #[test]
    fn tasks_with_special_characters_cannot_be_toggled() {
        let e = task_entry(TaskInfo { name: "\\Più".into(), command: "x.exe".into(), enabled: true }).unwrap();
        assert!(e.locked.is_some());
    }

    #[test]
    fn the_real_list_can_be_read_without_panicking() {
        // Sul PC di sviluppo ci sono voci vere; altrove l'elenco può essere vuoto: basta che non vada in panico.
        let all = list();
        assert!(all.iter().all(|e| !e.id.is_empty() && !e.name.is_empty()));
    }
}
