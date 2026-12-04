//! Temperatura della scheda video NVIDIA, in sola lettura, tramite NVML.
//!
//! NVML (`nvml.dll`) è la libreria di NVIDIA che arriva insieme al driver: Lucine la carica a runtime,
//! quindi non ha dipendenze da portarsi dietro e, senza scheda NVIDIA, la temperatura manca e basta.

use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};

unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

type Handle = *mut c_void;
const NVML_SUCCESS: i32 = 0;
const NVML_TEMPERATURE_GPU: u32 = 0;

pub struct Gpu {
    handle: Handle,
    get_temperature: unsafe extern "C" fn(Handle, u32, *mut u32) -> i32,
    shutdown: unsafe extern "C" fn() -> i32,
    get_utilization: Option<unsafe extern "C" fn(Handle, *mut Utilization) -> i32>,
}

#[repr(C)]
struct Utilization {
    gpu: u32,
    memory: u32,
}

fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(root) = std::env::var_os("SystemRoot") {
        v.push(Path::new(&root).join("System32").join("nvml.dll"));
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        v.push(Path::new(&pf).join("NVIDIA Corporation").join("NVSMI").join("nvml.dll"));
    }
    v
}

impl Gpu {
    /// Apre la prima scheda NVIDIA.
    pub fn open() -> Result<Self, String> {
        for path in candidates() {
            if !path.exists() {
                continue;
            }
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
            // SAFETY: percorso terminato da NUL.
            let lib = unsafe { LoadLibraryW(wide.as_ptr()) };
            if lib.is_null() {
                continue;
            }
            let sym = |name: &[u8]| -> Result<*mut c_void, String> {
                // SAFETY: `lib` valido e nome terminato da NUL.
                let p = unsafe { GetProcAddress(lib, name.as_ptr()) };
                if p.is_null() { Err(format!("NVML: funzione {} mancante", String::from_utf8_lossy(&name[..name.len() - 1]))) } else { Ok(p) }
            };
            // SAFETY: le firme sono quelle documentate da NVML; i puntatori vengono da GetProcAddress.
            unsafe {
                let init: unsafe extern "C" fn() -> i32 = std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> i32>(sym(b"nvmlInit_v2\0")?);
                let by_index: unsafe extern "C" fn(u32, *mut Handle) -> i32 = std::mem::transmute::<*mut c_void, unsafe extern "C" fn(u32, *mut Handle) -> i32>(sym(b"nvmlDeviceGetHandleByIndex_v2\0")?);
                let get_temperature = std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Handle, u32, *mut u32) -> i32>(sym(b"nvmlDeviceGetTemperature\0")?);
                let shutdown = std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> i32>(sym(b"nvmlShutdown\0")?);
                let get_utilization = {
                    let p = GetProcAddress(lib, c"nvmlDeviceGetUtilizationRates".as_ptr().cast());
                    if p.is_null() { None } else { Some(std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Handle, *mut Utilization) -> i32>(p)) }
                };
                let r = init();
                if r != NVML_SUCCESS {
                    return Err(format!("NVML: inizializzazione fallita (codice {r})"));
                }
                let mut handle: Handle = std::ptr::null_mut();
                let r = by_index(0, &mut handle);
                if r != NVML_SUCCESS || handle.is_null() {
                    shutdown();
                    return Err(format!("NVML: nessuna scheda NVIDIA (codice {r})"));
                }
                return Ok(Self { handle, get_temperature, shutdown, get_utilization });
            }
        }
        Err("NVML non trovata (serve il driver NVIDIA)".into())
    }

    pub fn temperature(&self) -> Result<f32, String> {
        let mut t = 0u32;
        // SAFETY: handle ottenuto da NVML e puntatore valido a un u32.
        let r = unsafe { (self.get_temperature)(self.handle, NVML_TEMPERATURE_GPU, &mut t) };
        if r == NVML_SUCCESS { Ok(t as f32) } else { Err(format!("NVML: lettura della temperatura fallita (codice {r})")) }
    }
}

impl Gpu {
    /// Quanto lavora la scheda video, in % (0-100).
    pub fn utilization(&self) -> Result<f32, String> {
        let f = self.get_utilization.ok_or("NVML: carico non disponibile")?;
        let mut u = Utilization { gpu: 0, memory: 0 };
        // SAFETY: handle ottenuto da NVML e puntatore valido a una struttura con lo stesso layout.
        let r = unsafe { f(self.handle, &mut u) };
        if r == NVML_SUCCESS { Ok(u.gpu.min(100) as f32) } else { Err(format!("NVML: lettura del carico fallita (codice {r})")) }
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: NVML inizializzata in `open` e chiusa una sola volta.
        unsafe { (self.shutdown)() };
    }
}
