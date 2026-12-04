//! Accesso al bus SMBus della scheda madre tramite PawnIO.
//!
//! Le RAM RGB e alcuni chip si controllano dal bus SMBus, che Windows non lascia toccare ai
//! programmi normali. Lucine non scrive un proprio driver kernel: usa PawnIO (https://pawnio.eu),
//! un driver firmato e verificato che esegue piccoli moduli "a prova di errore". Qui carichiamo la
//! sua libreria a runtime, così Lucine parte anche se PawnIO non è installato e dice cosa manca.
//!
//! Il protocollo dei moduli (nomi delle funzioni, formato dei dati) è quello documentato dal
//! progetto PawnIO e usato da OpenRGB (GPL-2.0-or-later).

use std::{
    ffi::{CString, c_void},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
// I moduli e l'installer di PawnIO sono incorporati nell'eseguibile: vedi resources/pawnio/README.md.

use super::smbus::{Smbus, SmbusError};

type Handle = *mut c_void;
type Hresult = i32;

unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn CreateMutexA(attrs: *mut c_void, initial_owner: i32, name: *const u8) -> Handle;
    fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
    fn ReleaseMutex(handle: Handle) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
}

/// Stesso mutex usato da OpenRGB e dagli altri programmi RGB: evita che due programmi parlino
/// sul bus nello stesso istante.
const SMBUS_MUTEX_NAME: &[u8] = b"Global\\Access_SMBUS.HTP.Method\0";
const WAIT_OBJECT_0: u32 = 0;
const WAIT_ABANDONED: u32 = 0x80;
const MUTEX_TIMEOUT_MS: u32 = 2000;

const E_ACCESSDENIED: Hresult = 0x8007_0005_u32 as i32;

#[derive(Debug)]
pub enum PawnIoError {
    /// La libreria di PawnIO non c'è: il driver non è installato.
    NotInstalled(String),
    /// PawnIO c'è ma Windows ha negato l'accesso (serve eseguire Lucine come amministratore).
    AccessDenied,
    Other(String),
}

impl std::fmt::Display for PawnIoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled(why) => write!(f, "PawnIO non è installato ({why})"),
            Self::AccessDenied => write!(f, "accesso a PawnIO negato: serve eseguire Lucine come amministratore"),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PawnIoError {}

struct Api {
    version: unsafe extern "system" fn(*mut u32) -> Hresult,
    open: unsafe extern "system" fn(*mut Handle) -> Hresult,
    load: unsafe extern "system" fn(Handle, *const u8, usize) -> Hresult,
    execute: unsafe extern "system" fn(Handle, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> Hresult,
    close: unsafe extern "system" fn(Handle) -> Hresult,
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Cartelle in cui può stare la libreria di PawnIO.
fn dll_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for var in ["ProgramFiles", "ProgramW6432"] {
        if let Some(pf) = std::env::var_os(var) {
            v.push(Path::new(&pf).join("PawnIO").join("PawnIOLib.dll"));
        }
    }
    v.push(PathBuf::from("PawnIOLib.dll")); // percorso di ricerca standard di Windows
    v
}

/// Moduli incorporati nell'eseguibile (nessun file esterno da portarsi dietro).
fn embedded_module(name: &str) -> Option<&'static [u8]> {
    match name {
        "SmbusPIIX4.bin" => Some(include_bytes!("../../resources/pawnio/SmbusPIIX4.bin")),
        "SmbusI801.bin" => Some(include_bytes!("../../resources/pawnio/SmbusI801.bin")),
        "LpcIO.bin" => Some(include_bytes!("../../resources/pawnio/LpcIO.bin")),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Installazione del driver (incorporato in Lucine)
// ---------------------------------------------------------------------------------------------

const SETUP_EXE: &[u8] = include_bytes!("../../resources/pawnio/PawnIO_setup.exe");
/// SHA-256 dell'installer ufficiale PawnIO 2.2.0 (firmato "namazso.eu").
const SETUP_SHA256: &str = "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032";

#[repr(C)]
struct ShellExecuteInfoW {
    size: u32,
    mask: u32,
    hwnd: *mut c_void,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    instance: *mut c_void,
    id_list: *mut c_void,
    class: *const u16,
    key_class: *mut c_void,
    hot_key: u32,
    icon: *mut c_void,
    process: Handle,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteExW(info: *mut ShellExecuteInfoW) -> i32;
}

unsafe extern "system" {
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
}

const SEE_MASK_NOCLOSEPROCESS: u32 = 0x40;
const INFINITE: u32 = 0xFFFF_FFFF;

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Esegue l'installer incorporato (con richiesta di permessi di amministratore) e ne aspetta la fine.
fn run_setup(args: &str) -> Result<(), String> {
    let actual = sha256_hex(SETUP_EXE);
    if actual != SETUP_SHA256 {
        return Err(format!("l'installer incorporato non corrisponde all'hash atteso ({actual}): non lo avvio"));
    }
    let dir = std::env::temp_dir().join(format!("lucine-pawnio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let exe = dir.join("PawnIO_setup.exe");
    std::fs::write(&exe, SETUP_EXE).map_err(|e| format!("{}: {e}", exe.display()))?;

    let verb = wide("runas".as_ref());
    let file = wide(exe.as_os_str());
    let params = wide(args.as_ref());
    let mut info = ShellExecuteInfoW {
        size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        mask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: std::ptr::null_mut(),
        verb: verb.as_ptr(),
        file: file.as_ptr(),
        parameters: params.as_ptr(),
        directory: std::ptr::null(),
        show: 0,
        instance: std::ptr::null_mut(),
        id_list: std::ptr::null_mut(),
        class: std::ptr::null(),
        key_class: std::ptr::null_mut(),
        hot_key: 0,
        icon: std::ptr::null_mut(),
        process: std::ptr::null_mut(),
    };
    tracing::info!("PawnIO: avvio dell'installer incorporato ({args}), Windows chiederà il permesso di amministratore");
    // SAFETY: struttura completa; le stringhe vivono fino alla fine della chiamata.
    let ok = unsafe { ShellExecuteExW(&mut info) };
    let result = if ok == 0 || info.process.is_null() {
        Err("installer non avviato (permesso di amministratore negato?)".to_string())
    } else {
        // SAFETY: handle di processo valido restituito da ShellExecuteExW.
        let code = unsafe {
            WaitForSingleObject(info.process, INFINITE);
            let mut code = 1u32;
            GetExitCodeProcess(info.process, &mut code);
            CloseHandle(info.process);
            code
        };
        if code == 0 { Ok(()) } else { Err(format!("l'installer è terminato con codice {code}")) }
    };
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        tracing::debug!("PawnIO: cartella temporanea non rimossa: {e}");
    }
    result
}

/// Installa il driver PawnIO. Mostra la richiesta di amministratore di Windows.
pub fn install_driver() -> Result<(), String> {
    run_setup("-install -silent")
}

/// Rimuove il driver PawnIO.
pub fn uninstall_driver() -> Result<(), String> {
    run_setup("-uninstall -silent")
}

fn load_api() -> Result<Api, PawnIoError> {
    let mut last = String::from("PawnIOLib.dll non trovata");
    for path in dll_candidates() {
        let w = wide(path.as_os_str());
        // SAFETY: stringa terminata da NUL; il risultato è controllato.
        let lib = unsafe { LoadLibraryW(w.as_ptr()) };
        if lib.is_null() {
            last = format!("{} non caricabile", path.display());
            continue;
        }
        let sym = |name: &str| -> Result<*mut c_void, PawnIoError> {
            let c = CString::new(name).map_err(|e| PawnIoError::Other(e.to_string()))?;
            // SAFETY: `lib` è valido e `c` è terminata da NUL.
            let p = unsafe { GetProcAddress(lib, c.as_ptr().cast()) };
            if p.is_null() { Err(PawnIoError::Other(format!("funzione {name} assente in {}", path.display()))) } else { Ok(p) }
        };
        // SAFETY: le firme corrispondono a PawnIOLib.h (i tipi dei campi di `Api` fissano le firme).
        #[allow(clippy::missing_transmute_annotations)]
        return unsafe {
            Ok(Api {
                version: std::mem::transmute(sym("pawnio_version")?),
                open: std::mem::transmute(sym("pawnio_open")?),
                load: std::mem::transmute(sym("pawnio_load")?),
                execute: std::mem::transmute(sym("pawnio_execute")?),
                close: std::mem::transmute(sym("pawnio_close")?),
            })
        };
    }
    Err(PawnIoError::NotInstalled(last))
}

/// Libreria PawnIO caricata.
pub struct PawnIo {
    api: Api,
}

static GLOBAL: std::sync::OnceLock<PawnIo> = std::sync::OnceLock::new();

impl PawnIo {
    /// La libreria, caricata una volta sola per tutto il processo.
    pub fn global() -> Result<&'static PawnIo, PawnIoError> {
        if let Some(p) = GLOBAL.get() {
            return Ok(p);
        }
        let loaded = Self::load()?;
        Ok(GLOBAL.get_or_init(|| loaded))
    }

    pub fn load() -> Result<Self, PawnIoError> {
        let api = load_api()?;
        let mut v = 0u32;
        // SAFETY: puntatore valido a un u32.
        let hr = unsafe { (api.version)(&mut v) };
        if hr != 0 {
            return Err(PawnIoError::NotInstalled(format!("il driver non risponde (codice {hr:#x})")));
        }
        tracing::info!("PawnIO: libreria versione {v:#x}");
        Ok(Self { api })
    }

    /// Apre un esecutore e carica il modulo `name` (es. "SmbusPIIX4.bin").
    pub fn open_module(&self, name: &str) -> Result<Module<'_>, PawnIoError> {
        let blob = embedded_module(name).ok_or_else(|| PawnIoError::Other(format!("modulo PawnIO sconosciuto: {name}")))?;

        let mut handle: Handle = std::ptr::null_mut();
        // SAFETY: puntatore valido a un handle.
        let hr = unsafe { (self.api.open)(&mut handle) };
        if hr == E_ACCESSDENIED {
            return Err(PawnIoError::AccessDenied);
        }
        if hr != 0 {
            return Err(PawnIoError::Other(format!("pawnio_open ha fallito (codice {hr:#x})")));
        }
        // SAFETY: `handle` valido, `blob` vive per tutta la chiamata.
        let hr = unsafe { (self.api.load)(handle, blob.as_ptr(), blob.len()) };
        if hr != 0 {
            // SAFETY: handle ottenuto da pawnio_open.
            unsafe { (self.api.close)(handle) };
            // 0x80070032 = ERROR_NOT_SUPPORTED: il modulo non riguarda questo computer.
            let why = if hr == 0x8007_0032_u32 as i32 { "non supportato da questo computer".into() } else { format!("codice {hr:#x}") };
            return Err(PawnIoError::Other(format!("modulo {name} rifiutato da PawnIO ({why})")));
        }
        tracing::info!("PawnIO: modulo {name} caricato ({} byte, incorporato)", blob.len());
        Ok(Module { api: &self.api, handle })
    }
}

/// Un modulo caricato: si chiamano le sue funzioni per nome.
pub struct Module<'a> {
    api: &'a Api,
    handle: Handle,
}

impl Module<'_> {
    pub fn call(&self, function: &str, input: &[u64], output: &mut [u64]) -> Result<usize, String> {
        let name = CString::new(function).map_err(|e| e.to_string())?;
        let mut returned = 0usize;
        // SAFETY: puntatori e lunghezze coerenti con i buffer; il nome termina con NUL.
        let hr = unsafe {
            (self.api.execute)(self.handle, name.as_ptr().cast(), input.as_ptr(), input.len(), output.as_mut_ptr(), output.len(), &mut returned)
        };
        if hr == 0 { Ok(returned) } else { Err(format!("{function}: errore PawnIO {hr:#x}")) }
    }
}

impl Drop for Module<'_> {
    fn drop(&mut self) {
        // SAFETY: handle ottenuto da pawnio_open e chiuso una sola volta.
        let hr = unsafe { (self.api.close)(self.handle) };
        if hr != 0 {
            tracing::warn!("PawnIO: chiusura del modulo fallita ({hr:#x})");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Bus SMBus AMD (chipset FCH, driver "piix4")
// ---------------------------------------------------------------------------------------------

/// Mutex globale di Windows condiviso con gli altri programmi che usano l'SMBus.
struct BusLock(Handle);

impl BusLock {
    fn acquire() -> Result<Self, SmbusError> {
        // SAFETY: nome terminato da NUL.
        let h = unsafe { CreateMutexA(std::ptr::null_mut(), 0, SMBUS_MUTEX_NAME.as_ptr()) };
        if h.is_null() {
            return Err(SmbusError::Io("mutex SMBus non creabile".into()));
        }
        // SAFETY: `h` valido.
        let w = unsafe { WaitForSingleObject(h, MUTEX_TIMEOUT_MS) };
        if w != WAIT_OBJECT_0 && w != WAIT_ABANDONED {
            // SAFETY: `h` valido.
            unsafe { CloseHandle(h) };
            return Err(SmbusError::Busy);
        }
        Ok(Self(h))
    }
}

impl Drop for BusLock {
    fn drop(&mut self) {
        // SAFETY: mutex posseduto da questo thread.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

const SMBUS_READ: u64 = 1;
const SMBUS_WRITE: u64 = 0;
const SIZE_BYTE_DATA: u64 = 2;
const SIZE_WORD_DATA: u64 = 3;
const SIZE_BLOCK_DATA: u64 = 5;

/// Identità del controller SMBus, letta dal modulo.
#[derive(Debug, Clone, Copy)]
pub struct BusIdentity {
    pub pci_vendor: u16,
    pub pci_device: u16,
}

/// Una porta del controller SMBus AMD (la scheda ne ha due: 0 e 1).
pub struct PiixBus<'a> {
    module: Module<'a>,
    pub port: u64,
    pub identity: BusIdentity,
    /// Mutex globale tenuto durante una sequenza (`begin`…`end`); il contatore permette l'annidamento.
    held: std::cell::RefCell<Option<BusLock>>,
    depth: std::cell::Cell<u32>,
}

impl<'a> PiixBus<'a> {
    pub fn open(pawn: &'a PawnIo, port: u64) -> Result<Self, PawnIoError> {
        let module = pawn.open_module("SmbusPIIX4.bin")?;
        let mut out = [0u64; 3];
        module.call("ioctl_identity", &[0], &mut out).map_err(PawnIoError::Other)?;
        let identity = BusIdentity { pci_vendor: (out[2] & 0xFFFF) as u16, pci_device: ((out[2] >> 16) & 0xFFFF) as u16 };

        let bus = Self { module, port, identity, held: Default::default(), depth: Default::default() };
        {
            let _lock = BusLock::acquire().map_err(|e| PawnIoError::Other(e.to_string()))?;
            bus.module.call("ioctl_piix4_port_sel", &[port], &mut [0u64; 1]).map_err(PawnIoError::Other)?;
        }
        // Come OpenRGB: nessun'attesa a vuoto, il processore resta libero tra un trasferimento e l'altro.
        if let Err(e) = bus.module.call("ioctl_set_sleep_mode", &[2], &mut []) {
            tracing::debug!("PawnIO: modalità di attesa non impostata: {e}");
        }
        Ok(bus)
    }

    /// Un trasferimento. `data` ha il formato dell'unione `i2c_smbus_data` di Linux:
    /// 1 byte / 1 word (little-endian) / blocco = [lunghezza, dati…] (fino a 34 byte).
    fn xfer(&self, addr: u8, rw: u64, command: u8, size: u64, data: &[u8; 40]) -> Result<[u8; 40], SmbusError> {
        let mut input = [0u64; 9];
        input[0] = u64::from(addr);
        input[1] = rw;
        input[2] = u64::from(command);
        input[3] = size;
        for (i, chunk) in data.chunks(8).enumerate() {
            let mut b = [0u8; 8];
            b[..chunk.len()].copy_from_slice(chunk);
            input[4 + i] = u64::from_le_bytes(b);
        }
        let mut output = [0u64; 5];
        // Dentro una sequenza il blocco c'è già; altrimenti lo si prende per questo solo trasferimento.
        let _lock = if self.depth.get() > 0 { None } else { Some(BusLock::acquire()?) };
        self.module.call("ioctl_smbus_xfer", &input, &mut output).map_err(SmbusError::Io)?;
        let mut result = [0u8; 40];
        for (i, v) in output.iter().enumerate() {
            result[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        Ok(result)
    }
}

impl Smbus for PiixBus<'_> {
    fn begin(&self) -> Result<(), SmbusError> {
        if self.depth.get() == 0 {
            *self.held.borrow_mut() = Some(BusLock::acquire()?);
        }
        self.depth.set(self.depth.get() + 1);
        Ok(())
    }

    fn end(&self) {
        let d = self.depth.get().saturating_sub(1);
        self.depth.set(d);
        if d == 0 {
            *self.held.borrow_mut() = None;
        }
    }

    fn read_byte_data(&self, addr: u8, command: u8) -> Result<u8, SmbusError> {
        Ok(self.xfer(addr, SMBUS_READ, command, SIZE_BYTE_DATA, &[0; 40])?[0])
    }

    fn write_byte_data(&self, addr: u8, command: u8, value: u8) -> Result<(), SmbusError> {
        let mut d = [0u8; 40];
        d[0] = value;
        self.xfer(addr, SMBUS_WRITE, command, SIZE_BYTE_DATA, &d).map(|_| ())
    }

    fn write_word_data(&self, addr: u8, command: u8, value: u16) -> Result<(), SmbusError> {
        let mut d = [0u8; 40];
        d[..2].copy_from_slice(&value.to_le_bytes());
        self.xfer(addr, SMBUS_WRITE, command, SIZE_WORD_DATA, &d).map(|_| ())
    }

    fn write_block_data(&self, addr: u8, command: u8, data: &[u8]) -> Result<(), SmbusError> {
        if data.len() > 32 {
            return Err(SmbusError::Io(format!("blocco SMBus di {} byte (massimo 32)", data.len())));
        }
        let mut d = [0u8; 40];
        d[0] = data.len() as u8;
        d[1..1 + data.len()].copy_from_slice(data);
        self.xfer(addr, SMBUS_WRITE, command, SIZE_BLOCK_DATA, &d).map(|_| ())
    }
}

// ---------------------------------------------------------------------------------------------
// Chip Super I/O della scheda madre (sensori e ventole), modulo "LpcIO"
// ---------------------------------------------------------------------------------------------

/// Mutex globale che i programmi usano per non toccare insieme le porte del chip Super I/O.
const ISA_MUTEX_NAME: &[u8] = b"Global\\Access_ISABUS.HTP.Method\0";

struct IsaLock(Handle);

impl IsaLock {
    fn acquire() -> Result<Self, String> {
        // SAFETY: nome terminato da NUL.
        let h = unsafe { CreateMutexA(std::ptr::null_mut(), 0, ISA_MUTEX_NAME.as_ptr()) };
        if h.is_null() {
            return Err("mutex del chip Super I/O non creabile".into());
        }
        // SAFETY: `h` valido.
        let w = unsafe { WaitForSingleObject(h, MUTEX_TIMEOUT_MS) };
        if w != WAIT_OBJECT_0 && w != WAIT_ABANDONED {
            // SAFETY: `h` valido.
            unsafe { CloseHandle(h) };
            return Err("il chip Super I/O è occupato da un altro programma".into());
        }
        Ok(Self(h))
    }
}

impl Drop for IsaLock {
    fn drop(&mut self) {
        // SAFETY: mutex posseduto da questo thread.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// Il chip Super I/O con il suo blocco di registri hardware monitor ("EC") già trovato.
pub struct SuperIo<'a> {
    module: Module<'a>,
    /// Porta di indice del chip (0x2E o 0x4E).
    pub config_port: u16,
    /// Identificativo del chip (registri 0x20/0x21).
    pub chip_id: u16,
    /// Indirizzo base dei registri hardware monitor.
    pub base: u16,
}

const SIO_ENTER_KEY: u64 = 0x87;
const SIO_EXIT_KEY: u64 = 0xAA;
const SIO_REG_LDSEL: u64 = 0x07;
const SIO_REG_DEVID: u64 = 0x20;
const SIO_REG_ADDR: u64 = 0x60;

impl<'a> SuperIo<'a> {
    /// Cerca un chip Nuvoton della famiglia NCT668x (ID 0xD59x, 0xD44x, 0xC73x) sulle porte standard.
    pub fn open_nuvoton(pawn: &'a PawnIo) -> Result<Self, PawnIoError> {
        let mut last = String::from("nessun chip Super I/O trovato");
        for slot in [1u64, 0] {
            let module = pawn.open_module("LpcIO.bin")?;
            let port: u16 = if slot == 0 { 0x2E } else { 0x4E };
            match Self::probe(module, slot, port) {
                Ok(sio) => return Ok(sio),
                Err(e) => last = format!("porta {port:#x}: {e}"),
            }
        }
        Err(PawnIoError::Other(last))
    }

    fn probe(module: Module<'a>, slot: u64, port: u16) -> Result<Self, String> {
        let _lock = IsaLock::acquire()?;
        module.call("ioctl_select_slot", &[slot], &mut [])?;
        let p = u64::from(port);
        let mut out = [0u64; 1];
        // Entra nella modalità di configurazione (chiave 0x87 due volte) e ne esce comunque alla fine.
        module.call("ioctl_pio_outb", &[p, SIO_ENTER_KEY], &mut [])?;
        module.call("ioctl_pio_outb", &[p, SIO_ENTER_KEY], &mut [])?;
        let result = (|| {
            module.call("ioctl_superio_inw", &[SIO_REG_DEVID], &mut out)?;
            let chip_id = out[0] as u16;
            let family = chip_id & 0xFFF0;
            if !matches!(family, 0xC730 | 0xD440 | 0xD590) {
                return Err(format!("chip {chip_id:#06x}, non è un Nuvoton NCT668x"));
            }
            module.call("ioctl_superio_outb", &[SIO_REG_LDSEL, 0x0B], &mut [])?;
            module.call("ioctl_superio_inw", &[SIO_REG_ADDR], &mut out)?;
            let first = out[0] as u16;
            std::thread::sleep(std::time::Duration::from_millis(1));
            module.call("ioctl_superio_inw", &[SIO_REG_ADDR], &mut out)?;
            if first == 0 || first != out[0] as u16 {
                return Err("indirizzo dei registri non configurato".into());
            }
            let mut base = first;
            if base & 7 == 5 {
                base &= 0xFFF8;
            }
            if base < 0x100 || base & 0xF007 != 0 {
                return Err(format!("indirizzo dei registri non valido ({base:#06x})"));
            }
            // Autorizza le porte del blocco trovato (il modulo non lascia toccare altre porte).
            module.call("ioctl_find_bars", &[], &mut [])?;
            Ok((chip_id, base))
        })();
        let _ = module.call("ioctl_pio_outb", &[p, SIO_EXIT_KEY], &mut []);
        let (chip_id, base) = result?;
        Ok(Self { module, config_port: port, chip_id, base })
    }

    /// Apre una sessione sul blocco hardware monitor: tiene il mutex del chip finché dura, così una
    /// sequenza di letture e scritture non viene interrotta da altri programmi.
    pub fn ec_session(&self) -> Result<EcSession<'_, 'a>, String> {
        Ok(EcSession { sio: self, _lock: IsaLock::acquire()? })
    }

    /// Legge una serie di registri del blocco hardware monitor tenendo il mutex una sola volta.
    /// Indirizzo = pagina (byte alto) e indice (byte basso).
    pub fn ec_read(&self, regs: &[u16]) -> Result<Vec<u8>, String> {
        let ec = self.ec_session()?;
        regs.iter().map(|&r| ec.read(r)).collect()
    }
}

/// Sessione di accesso ai registri hardware monitor (vedi `SuperIo::ec_session`).
pub struct EcSession<'s, 'a> {
    sio: &'s SuperIo<'a>,
    _lock: IsaLock,
}

impl EcSession<'_, '_> {
    fn port(&self) -> u64 {
        u64::from(self.sio.base) + 4
    }

    pub fn read(&self, reg: u16) -> Result<u8, String> {
        let base = self.port();
        let m = &self.sio.module;
        let mut out = [0u64; 1];
        m.call("ioctl_pio_outb", &[base, 0xFF], &mut [])?;
        m.call("ioctl_pio_outb", &[base, u64::from(reg >> 8)], &mut [])?;
        m.call("ioctl_pio_outb", &[base + 1, u64::from(reg & 0xFF)], &mut [])?;
        m.call("ioctl_pio_inb", &[base + 2], &mut out)?;
        Ok(out[0] as u8)
    }

    pub fn write(&self, reg: u16, value: u8) -> Result<(), String> {
        let base = self.port();
        let m = &self.sio.module;
        m.call("ioctl_pio_outb", &[base, 0xFF], &mut [])?;
        m.call("ioctl_pio_outb", &[base, u64::from(reg >> 8)], &mut [])?;
        m.call("ioctl_pio_outb", &[base + 1, u64::from(reg & 0xFF)], &mut [])?;
        m.call("ioctl_pio_outb", &[base + 2, u64::from(value)], &mut []).map(|_| ())
    }
}
