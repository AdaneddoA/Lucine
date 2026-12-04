//! Tastiere Sinowealth con PID 010C (famiglia AULA / Redragon / Kreo, USB HID).
//!
//! Protocollo ricavato dal driver di OpenRGB (GPL-2.0-or-later), controller "SinowealthKeyboard10c":
//! un unico report di tipo "feature" da 520 byte con i colori di tutti i LED. La tastiera esce
//! dalla modalità diretta da sola se smettono di arrivare frame: per questo basta smettere di
//! inviare per tornare alle impostazioni della tastiera (nessuna scrittura permanente).
//!
//! Sicurezza: si invia solo il frame dei colori. Il modello viene letto con la stessa richiesta
//! di OpenRGB; un modello sconosciuto non viene toccato, salvo quelli esplicitamente elencati
//! in `UNVERIFIED_MODELS`.

use hidapi::{HidApi, HidDevice};

use super::Rgb;

const VID: u16 = 0x258A;
const PID: u16 = 0x010C;
const REPORT_LEN: usize = 520;
const REPORT_ID: u8 = 0x06;

/// Modelli del driver di OpenRGB (testati da altri).
const KNOWN_MODELS: &[(u8, &str)] = &[
    (0xBE, "Kreo Swarm"),
    (0xCD, "AULA F75"),
    (0xA4, "AULA F99"),
    (0x0B, "AULA F87 Pro"),
    (0xA3, "LEOBOG Hi75C Pro"),
    (0x20, "Redragon K686 Eisa Pro"),
    (0x05, "Redragon K686 Eisa Pro"),
];

/// Modelli che rispondono come la famiglia ma che nessuno ha ancora verificato: ammessi solo se
/// elencati qui, uno per uno.
const UNVERIFIED_MODELS: &[(u8, &str)] = &[(0xCC, "AL71 (modello 0xCC, non verificato)")];

/// I LED sono numerati per colonna: indice = colonna × 6 + riga (6 righe).
pub const ROWS: usize = 6;
/// Colonne coperte da Lucine (96 LED): bastano per le tastiere al 75%.
pub const COLUMNS: usize = 16;
pub const LED_COUNT: usize = ROWS * COLUMNS;

pub struct SinowealthKbd {
    dev: HidDevice,
    pub model_id: u8,
    pub model_name: &'static str,
    pub verified: bool,
}

impl SinowealthKbd {
    /// Trova la tastiera, legge il modello (richiesta di sola lettura) e la prepara.
    pub fn open() -> Result<Self, String> {
        let api = HidApi::new().map_err(|e| format!("hidapi: {e}"))?;

        let mut command = [0u8; REPORT_LEN];
        command[..7].copy_from_slice(&[REPORT_ID, 0x82, 0x01, 0x00, 0x01, 0x00, 0x06]);

        let mut found_any = false;
        for info in api.device_list().filter(|d| d.vendor_id() == VID && d.product_id() == PID && d.usage_page() == 0xFF00) {
            found_any = true;
            let Ok(dev) = info.open_device(&api) else { continue };
            // Delle collezioni 0xFF00 una sola accetta la richiesta: le altre danno errore, ed è normale.
            if dev.send_feature_report(&command).is_err() {
                continue;
            }
            let mut buf = [0u8; REPORT_LEN];
            buf[0] = REPORT_ID;
            if dev.get_feature_report(&mut buf).is_err() {
                continue;
            }
            let model_id = buf[13];
            if let Some((_, name)) = KNOWN_MODELS.iter().find(|(id, _)| *id == model_id) {
                tracing::info!("[tastiera] modello {model_id:#04x}: {name}");
                return Ok(Self { dev, model_id, model_name: name, verified: true });
            }
            if let Some((_, name)) = UNVERIFIED_MODELS.iter().find(|(id, _)| *id == model_id) {
                tracing::warn!("[tastiera] modello {model_id:#04x} ({name}): protocollo della famiglia 010C, mai verificato su questo modello");
                return Ok(Self { dev, model_id, model_name: name, verified: false });
            }
            return Err(format!("modello di tastiera {model_id:#04x} sconosciuto: per sicurezza non scrivo nulla"));
        }
        if found_any {
            Err("la tastiera non risponde alla richiesta di identificazione (un'altra app la sta usando?)".into())
        } else {
            Err("tastiera Sinowealth 258A:010C non trovata".into())
        }
    }

    /// Invia i colori di tutti i LED (indice LED = colonna × 6 + riga).
    pub fn set_frame(&self, colors: &[Rgb]) -> Result<(), String> {
        if colors.len() != LED_COUNT {
            return Err(format!("{} colori per {LED_COUNT} LED", colors.len()));
        }
        let mut buf = [0u8; REPORT_LEN];
        buf[0x00] = REPORT_ID;
        buf[0x01] = 0x08;
        buf[0x04] = 0x01;
        buf[0x06] = 0x7A;
        buf[0x07] = 0x01;
        for (i, c) in colors.iter().enumerate() {
            buf[0x08 + i * 3..0x08 + i * 3 + 3].copy_from_slice(c);
        }
        self.dev.send_feature_report(&buf).map_err(|e| format!("invio alla tastiera: {e}"))?;
        std::thread::sleep(std::time::Duration::from_millis(1));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_fits_the_report() {
        // 8 byte di intestazione + 3 byte per LED devono stare nei 520 byte del report.
        const { assert!(0x08 + LED_COUNT * 3 <= REPORT_LEN) };
    }

    #[test]
    fn unverified_models_are_not_also_known() {
        for (id, _) in UNVERIFIED_MODELS {
            assert!(KNOWN_MODELS.iter().all(|(k, _)| k != id));
        }
    }
}
