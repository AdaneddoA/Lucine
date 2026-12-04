//! Permessi di amministratore: servono per parlare con il driver PawnIO (RAM).

use std::{ffi::c_void, os::windows::ffi::OsStrExt};

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(token: *mut c_void, class: i32, info: *mut c_void, len: u32, returned: *mut u32) -> i32;
}

unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(hwnd: *mut c_void, verb: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
}

unsafe extern "system" {
    fn CreateMutexA(attrs: *mut c_void, initial_owner: i32, name: *const u8) -> *mut c_void;
    fn GetLastError() -> u32;
}

const ERROR_ALREADY_EXISTS: u32 = 183;

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl: *const u16, revision: u32, descriptor: *mut *mut c_void, size: *mut u32) -> i32;
}

unsafe extern "system" {
    fn CreateEventW(attrs: *mut SecurityAttributes, manual_reset: i32, initial: i32, name: *const u16) -> *mut c_void;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
    fn SetEvent(handle: *mut c_void) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, millis: u32) -> u32;
}

const EVENT_MODIFY_STATE: u32 = 0x0002;
const ACTIVATE_EVENT_NAME: &str = "Local\\Lucine.ShowWindow";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Chiede alla copia di Lucine già in esecuzione (anche se ha più permessi) di aprire la finestra.
pub fn signal_existing_instance() -> bool {
    let name = wide(ACTIVATE_EVENT_NAME);
    // SAFETY: nome terminato da NUL; l'handle viene chiuso subito.
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if h.is_null() {
            return false;
        }
        let ok = SetEvent(h) != 0;
        CloseHandle(h);
        ok
    }
}

/// Resta in ascolto: quando un'altra copia di Lucine chiede di aprire la finestra, chiama `on_activate`.
/// L'evento è apribile anche da una copia senza permessi di amministratore.
pub fn listen_for_activation(on_activate: impl Fn() + Send + 'static) {
    let name = wide(ACTIVATE_EVENT_NAME);
    // Tutti gli utenti locali possono segnalarlo (pericolo nullo: al massimo si apre la finestra);
    // "LW" abbassa il livello di integrità così le copie senza permessi elevati possono aprirlo.
    let sddl = wide("D:(A;;GA;;;WD)S:(ML;;NW;;;LW)");
    let mut descriptor: *mut c_void = std::ptr::null_mut();
    // SAFETY: stringhe terminate da NUL, puntatori validi.
    let handle = unsafe {
        let ok = ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, std::ptr::null_mut());
        let mut attrs = SecurityAttributes { length: std::mem::size_of::<SecurityAttributes>() as u32, descriptor, inherit: 0 };
        let attrs_ptr = if ok != 0 { &mut attrs as *mut SecurityAttributes } else { std::ptr::null_mut() };
        CreateEventW(attrs_ptr, 0, 0, name.as_ptr())
    };
    if handle.is_null() {
        tracing::warn!("Evento di attivazione non creato: aprire Lucine una seconda volta non mostrerà la finestra");
        return;
    }
    let handle = handle as usize; // gli handle grezzi non attraversano i thread: lo si passa come numero
    let spawned = std::thread::Builder::new().name("activation".into()).spawn(move || {
        loop {
            // SAFETY: l'handle vive per tutto il processo.
            let r = unsafe { WaitForSingleObject(handle as *mut c_void, 0xFFFF_FFFF) };
            if r != 0 {
                tracing::warn!("Attesa dell'evento di attivazione interrotta ({r:#x})");
                return;
            }
            on_activate();
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("Thread di attivazione non avviato: {e}");
    }
}

/// Una sola copia di Lucine alla volta: due copie si contenderebbero i LED. Con `wait` aspetta
/// fino a 3 s che una copia in chiusura (dopo "Riavvia come amministratore") lasci il posto.
/// Il mutex resta valido fino alla fine del processo.
pub fn acquire_single_instance(wait: bool) -> bool {
    for _ in 0..(if wait { 30 } else { 1 }) {
        // SAFETY: nome terminato da NUL; l'handle viene volutamente tenuto aperto.
        let (handle, err) = unsafe {
            let h = CreateMutexA(std::ptr::null_mut(), 0, c"Local\\Lucine.SingleInstance".as_ptr().cast());
            (h, GetLastError())
        };
        if !handle.is_null() && err != ERROR_ALREADY_EXISTS {
            return true;
        }
        if !handle.is_null() {
            // SAFETY: handle appena ottenuto.
            unsafe { CloseHandle(handle) };
        }
        // Handle nullo = accesso negato: il mutex esiste, creato da una copia con più permessi.
        if wait {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    false
}

const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_ELEVATION: i32 = 20;

/// Il processo gira con i permessi di amministratore?
pub fn is_elevated() -> bool {
    let mut token: *mut c_void = std::ptr::null_mut();
    // SAFETY: puntatori validi; il token aperto viene chiuso prima di uscire.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = 0u32;
        let mut returned = 0u32;
        let ok = GetTokenInformation(token, TOKEN_ELEVATION, (&mut elevation as *mut u32).cast(), 4, &mut returned);
        CloseHandle(token);
        ok != 0 && elevation != 0
    }
}

/// Avvia una seconda copia di Lucine con i permessi di amministratore (Windows mostra la richiesta).
pub fn spawn_elevated_copy() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let to_wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() };
    let verb = to_wide("runas".as_ref());
    let file = to_wide(exe.as_os_str());
    // `--relaunched`: la nuova copia aspetta che questa finisca di chiudersi.
    let params = to_wide("--relaunched".as_ref());
    // SAFETY: stringhe terminate da NUL, vive per tutta la chiamata.
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ptr(), std::ptr::null(), 1) };
    // Per ShellExecute un valore > 32 significa successo.
    if result > 32 { Ok(()) } else { Err(format!("Windows non ha avviato la copia con permessi elevati (codice {result}); forse hai annullato la richiesta")) }
}
