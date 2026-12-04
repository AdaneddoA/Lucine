//! Schermo LCD dei dissipatori Thermalright (USB 87AD:70DB, "USBDISPLAY"), protocollo "bulk".
//!
//! Si parla con due endpoint bulk (0x01 scrittura, 0x81 lettura) tramite WinUSB. Prima un saluto
//! (64 byte) a cui lo schermo risponde con modello (PM) e sotto-modello (SUB); poi si mandano
//! immagini intere: 64 byte di intestazione e i pixel. Senza immagini nuove lo schermo torna al
//! logo dopo 2-3 secondi, quindi bisogna rimandarne una ogni secondo circa.
//!
//! Verificato sul PC dell'utente: PM 32 = pannello 320×320, pixel RGB565 big-endian.
//! Gli altri modelli della stessa famiglia hanno risoluzioni e formati diversi: finché non
//! li abbiamo visti con i nostri occhi li rifiutiamo con un errore chiaro.

use std::time::Duration;

use nusb::{
    Device, MaybeFuture,
    transfer::{Buffer, Bulk, In, Out},
};

const VENDOR: u16 = 0x87AD;
const PRODUCT: u16 = 0x70DB;
const EP_OUT: u8 = 0x01;
const EP_IN: u8 = 0x81;
const MAGIC: [u8; 4] = [0x12, 0x34, 0x56, 0x78];
const CHUNK: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Display {
    _device: Device,
    out: nusb::Endpoint<Bulk, Out>,
    pub width: usize,
    pub height: usize,
    pub pm: u8,
    pub sub: u8,
}

/// Risoluzione dei modelli che conosciamo (PM → larghezza, altezza).
fn resolution(pm: u8) -> Option<(usize, usize)> {
    match pm {
        32 => Some((320, 320)),
        _ => None,
    }
}

/// Dopo un riavvio automatico, per un po' non se ne fa un altro: se lo schermo è davvero morto, riavviarlo di continuo non serve.
const RESTART_COOLDOWN: Duration = Duration::from_secs(300);
static LAST_RESTART: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Riavvia lo schermo da Windows, come scollegare e ricollegare l'USB (serve essere amministratori).
/// Chi chiama deve aver già lasciato libero lo schermo. Torna quando Windows lo ha riavviato.
pub fn restart() -> Result<(), String> {
    restart_unless(&|| false)
}

/// Come `restart`, ma l'attesa finale si interrompe appena `cancel` risponde sì (chiusura dell'app).
fn restart_unless(cancel: &dyn Fn() -> bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let id = nusb::list_devices()
        .wait()
        .map_err(|e| format!("elenco USB: {e}"))?
        .find(|d| d.vendor_id() == VENDOR && d.product_id() == PRODUCT)
        .map(|d| d.instance_id().to_string_lossy().into_owned())
        .ok_or("schermo non trovato")?;
    tracing::warn!("Schermo: lo riavvio da Windows");
    let out = std::process::Command::new("pnputil")
        .args(["/restart-device", &id])
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| format!("pnputil non eseguibile: {e}"))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        return Err(format!("riavvio non riuscito (servono i permessi di amministratore?): {}", text.trim()));
    }
    // Il dispositivo sparisce e ricompare: gli si dà il tempo di rimettersi in piedi.
    for _ in 0..40 {
        if cancel() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Riavvio automatico quando lo schermo non risponde al saluto (al massimo uno ogni 5 minuti).
fn restart_if_allowed(cancel: &dyn Fn() -> bool) {
    {
        let mut last = LAST_RESTART.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| t.elapsed() < RESTART_COOLDOWN) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    if let Err(e) = restart_unless(cancel) {
        tracing::warn!("Schermo: {e}");
    }
}

impl Display {
    /// Cerca lo schermo, lo apre e gli dice ciao. Può servire qualche tentativo: subito dopo che un
    /// altro programma lo ha lasciato (o Lucine è stata chiusa a metà di un'immagine), i primi saluti restano senza risposta.
    /// `cancel` dice se smettere di insistere (app in chiusura o riavvio richiesto): così nessuno resta
    /// bloccato fino a 20 secondi ad aspettare uno schermo che non risponde.
    pub fn open(cancel: &dyn Fn() -> bool) -> Result<Self, String> {
        let mut last = String::from("schermo non trovato");
        let mut restarted = false;
        for attempt in 1..=6 {
            if cancel() {
                return Err("apertura annullata".into());
            }
            match Self::try_open() {
                Ok(d) => return Ok(d),
                Err(e) if e.starts_with("modello") || e.starts_with("schermo non trovato") => return Err(e),
                Err(e) => {
                    tracing::debug!("Schermo: tentativo {attempt} fallito: {e}");
                    last = e;
                    // Se l'app è stata chiusa a metà di un'immagine, lo schermo aspetta il resto e non
                    // risponde più: riavviarlo da Windows (come scollegare e ricollegare l'USB) lo sblocca.
                    if attempt == 2 && !restarted && last.starts_with("nessuna risposta") {
                        restarted = true;
                        restart_if_allowed(cancel);
                    } else {
                        std::thread::sleep(Duration::from_millis(700));
                    }
                }
            }
        }
        Err(last)
    }

    fn try_open() -> Result<Self, String> {
        let info = nusb::list_devices()
            .wait()
            .map_err(|e| format!("elenco USB: {e}"))?
            .find(|d| d.vendor_id() == VENDOR && d.product_id() == PRODUCT)
            .ok_or("schermo non trovato")?;
        let device = info.open().wait().map_err(|e| format!("apertura: {e}"))?;
        let iface = device
            .claim_interface(0)
            .wait()
            .map_err(|e| format!("interfaccia occupata (un altro programma usa lo schermo?): {e}"))?;
        let mut out = iface.endpoint::<Bulk, Out>(EP_OUT).map_err(|e| format!("endpoint di scrittura: {e}"))?;
        let mut inp = iface.endpoint::<Bulk, In>(EP_IN).map_err(|e| format!("endpoint di lettura: {e}"))?;
        // Se un programma precedente ha lasciato un trasferimento a metà.
        let _ = out.clear_halt().wait();
        let _ = inp.clear_halt().wait();

        let mut hello = vec![0u8; 64];
        hello[0..4].copy_from_slice(&MAGIC);
        hello[56] = 1;
        inp.submit(Buffer::new(512));
        out.submit(hello.into());
        out.wait_next_complete(IO_TIMEOUT)
            .ok_or("saluto: scrittura scaduta")?
            .status
            .map_err(|e| format!("saluto: {e}"))?;
        let reply = match inp.wait_next_complete(Duration::from_secs(2)) {
            Some(c) => {
                c.status.map_err(|e| format!("risposta al saluto: {e}"))?;
                c.buffer[..c.actual_len.min(c.buffer.len())].to_vec()
            }
            None => {
                inp.cancel_all();
                while inp.pending() > 0 {
                    let _ = inp.wait_next_complete(Duration::from_secs(1));
                }
                return Err("nessuna risposta al saluto".into());
            }
        };
        if reply.len() < 37 || reply[24] == 0 {
            return Err(format!("risposta al saluto non valida ({} byte)", reply.len()));
        }
        let (pm, sub) = (reply[24], reply[36]);
        let (width, height) = resolution(pm).ok_or_else(|| format!("modello di schermo non ancora supportato (PM {pm}, SUB {sub})"))?;
        tracing::info!("Schermo: PM {pm}, SUB {sub}, {width}×{height}");
        Ok(Self { _device: device, out, width, height, pm, sub })
    }

    /// Manda un'immagine intera (RGB, 3 byte per pixel, riga per riga dall'alto a sinistra).
    pub fn send_frame(&mut self, rgb: &[u8]) -> Result<(), String> {
        let pixels = self.width * self.height;
        if rgb.len() != pixels * 3 {
            return Err(format!("immagine di {} byte, ne servono {}", rgb.len(), pixels * 3));
        }
        let mut frame = Vec::with_capacity(64 + pixels * 2);
        frame.extend_from_slice(&MAGIC);
        frame.extend_from_slice(&3u32.to_le_bytes()); // comando 3 = pixel RGB565
        frame.extend_from_slice(&(self.width as u32).to_le_bytes());
        frame.extend_from_slice(&(self.height as u32).to_le_bytes());
        frame.resize(56, 0);
        frame.extend_from_slice(&2u32.to_le_bytes());
        frame.extend_from_slice(&((pixels * 2) as u32).to_le_bytes());
        for px in rgb.as_chunks::<3>().0 {
            let v = ((px[0] as u16 & 0xF8) << 8) | ((px[1] as u16 & 0xFC) << 3) | (px[2] as u16 >> 3);
            frame.extend_from_slice(&v.to_be_bytes());
        }
        for chunk in frame.chunks(CHUNK) {
            self.write(chunk.to_vec())?;
        }
        if frame.len() % 512 == 0 {
            self.write(Vec::new())?; // pacchetto vuoto: chiude il trasferimento
        }
        Ok(())
    }

    fn write(&mut self, data: Vec<u8>) -> Result<(), String> {
        self.out.submit(data.into());
        match self.out.wait_next_complete(IO_TIMEOUT) {
            Some(c) => c.status.map_err(|e| format!("scrittura: {e}")),
            None => {
                self.out.cancel_all();
                while self.out.pending() > 0 {
                    let _ = self.out.wait_next_complete(Duration::from_secs(1));
                }
                Err("scrittura scaduta".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_model_resolution() {
        assert_eq!(resolution(32), Some((320, 320)));
        assert_eq!(resolution(1), None);
    }
}
