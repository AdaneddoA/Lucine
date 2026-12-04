//! Mouse Razer (per ora DeathAdder Essential, 1532:0098): luminosità del LED.
//!
//! Protocollo (lo stesso di OpenRGB/OpenRazer): un pacchetto di 91 byte inviato come HID
//! *feature report* sull'interfaccia 0 del mouse (pagina 0x01, uso 0x02).
//!
//! ```text
//! 0      report id (0)
//! 1      stato (0 = nuovo; nella risposta 2 = ok, 3 = errore, 5 = non supportato)
//! 2      transaction id (dipende dal modello)
//! 3..5   pacchetti rimanenti (0)
//! 5      tipo di protocollo (0)
//! 6      byte di dati
//! 7      classe del comando
//! 8      id del comando
//! 9..89  argomenti (80 byte)
//! 89     CRC: XOR dei byte 3..89
//! 90     riservato
//! ```
//!
//! Di questo mouse si cambia solo la luminosità, e senza salvarla nella memoria del mouse
//! (`NO_SAVE`): lo stato di fabbrica torna quando Lucine si chiude e il mouse si ricollega.

use std::{thread::sleep, time::Duration};

use hidapi::{HidApi, HidDevice};

pub const VENDOR_ID: u16 = 0x1532;

/// Modelli noti: (PID, nome, transaction id, luminosità massima).
const MODELS: &[(u16, &str, u8, u8)] = &[
    // 0x0098 è il "DeathAdder Essential" con il solo LED verde (in OpenRGB: Essential V2, che
    // però dà 100 come massimo: sul mouse vero la luminosità va da 0 a 255, verificato leggendola).
    (0x0098, "Razer DeathAdder Essential", 0x1F, 255),
];

const REPORT_LEN: usize = 91;
const STORAGE_NO_SAVE: u8 = 0x00;
/// L'unico LED del mouse (il logo): è l'unico id che risponde alla lettura.
const LED_LOGO: u8 = 0x04;

const STATUS_BUSY: u8 = 0x01;
const STATUS_OK: u8 = 0x02;

/// Un comando Razer: classe, id e argomenti.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub class: u8,
    pub id: u8,
}

/// Imposta la luminosità (matrice "estesa", usata da questo modello).
pub const SET_BRIGHTNESS: Command = Command { class: 0x0F, id: 0x04 };
/// Legge la luminosità.
pub const GET_BRIGHTNESS: Command = Command { class: 0x0F, id: 0x84 };

/// Costruisce il pacchetto da 91 byte (con CRC).
pub fn build_report(transaction_id: u8, command: Command, args: &[u8]) -> [u8; REPORT_LEN] {
    assert!(args.len() <= 80, "troppi argomenti");
    let mut r = [0u8; REPORT_LEN];
    r[2] = transaction_id;
    r[6] = args.len() as u8;
    r[7] = command.class;
    r[8] = command.id;
    r[9..9 + args.len()].copy_from_slice(args);
    r[89] = crc(&r);
    r
}

/// XOR dei byte 3..89 (come OpenRazer: tutto tra "pacchetti rimanenti" e il CRC).
pub fn crc(report: &[u8; REPORT_LEN]) -> u8 {
    report[3..89].iter().fold(0, |acc, b| acc ^ b)
}

pub struct RazerMouse {
    dev: HidDevice,
    pub name: &'static str,
    pub pid: u16,
    transaction_id: u8,
    max_brightness: u8,
}

impl RazerMouse {
    /// Apre il primo mouse Razer noto collegato.
    pub fn open() -> Result<Self, String> {
        let api = HidApi::new().map_err(|e| format!("hidapi: {e}"))?;
        let mut seen = false;
        for info in api.device_list().filter(|d| d.vendor_id() == VENDOR_ID) {
            let Some(&(pid, name, transaction_id, max_brightness)) = MODELS.iter().find(|m| m.0 == info.product_id()) else {
                continue;
            };
            seen = true;
            // Il canale dei comandi è l'interfaccia 0 (quella del mouse).
            if info.interface_number() != 0 {
                continue;
            }
            let dev = info.open_device(&api).map_err(|e| format!("{name}: non riesco ad aprirlo: {e}"))?;
            return Ok(Self { dev, name, pid, transaction_id, max_brightness });
        }
        Err(if seen {
            "mouse Razer trovato ma senza l'interfaccia dei comandi".into()
        } else {
            "nessun mouse Razer riconosciuto".into()
        })
    }

    pub fn max_brightness(&self) -> u8 {
        self.max_brightness
    }

    /// Invia un comando con un transaction id qualsiasi e restituisce lo stato grezzo della
    /// risposta e i suoi argomenti (serve alla sonda; `transact` lo usa con quello del modello).
    pub fn exchange(&self, transaction_id: u8, command: Command, args: &[u8]) -> Result<(u8, [u8; 80]), String> {
        let report = build_report(transaction_id, command, args);
        self.dev.send_feature_report(&report).map_err(|e| format!("invio al mouse: {e}"))?;

        // Il mouse prepara la risposta in pochi ms; se è occupato (stato "busy") si riprova.
        for _ in 0..20 {
            sleep(Duration::from_millis(2));
            let mut resp = [0u8; REPORT_LEN];
            self.dev.get_feature_report(&mut resp).map_err(|e| format!("risposta dal mouse: {e}"))?;
            if resp[1] == STATUS_BUSY {
                continue;
            }
            let mut out = [0u8; 80];
            out.copy_from_slice(&resp[9..89]);
            return Ok((resp[1], out));
        }
        Err("il mouse è rimasto occupato".into())
    }

    fn transact(&self, command: Command, args: &[u8]) -> Result<[u8; 80], String> {
        match self.exchange(self.transaction_id, command, args)? {
            (STATUS_OK, out) => Ok(out),
            (other, _) => Err(format!("il mouse ha risposto con stato {other:#04x} al comando {:#04x}/{:#04x}", command.class, command.id)),
        }
    }

    /// Luminosità attuale (0..=max).
    pub fn brightness(&self) -> Result<u8, String> {
        let args = self.transact(GET_BRIGHTNESS, &[STORAGE_NO_SAVE, LED_LOGO, 0])?;
        Ok(args[2])
    }

    /// Cambia la luminosità (0..=max), senza salvarla nel mouse.
    pub fn set_brightness(&self, value: u8) -> Result<(), String> {
        let value = value.min(self.max_brightness);
        self.transact(SET_BRIGHTNESS, &[STORAGE_NO_SAVE, LED_LOGO, value]).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_has_the_razer_layout() {
        let r = build_report(0x1F, SET_BRIGHTNESS, &[0x00, 0x00, 0x32]);
        assert_eq!(r.len(), 91);
        assert_eq!(&r[..9], &[0, 0, 0x1F, 0, 0, 0, 3, 0x0F, 0x04]);
        assert_eq!(&r[9..12], &[0x00, 0x00, 0x32]);
        assert!(r[12..89].iter().all(|b| *b == 0));
        assert_eq!(r[90], 0);
    }

    #[test]
    fn crc_is_the_xor_of_bytes_3_to_88() {
        // Per questo pacchetto il XOR vale: data_size (3) ^ class (0x0F) ^ id (0x04) ^ 0x32.
        let r = build_report(0x1F, SET_BRIGHTNESS, &[0x00, 0x00, 0x32]);
        assert_eq!(r[89], 0x03 ^ 0x0F ^ 0x04 ^ 0x32);
        // Il transaction id (byte 2) non fa parte del CRC.
        let other = build_report(0x3F, SET_BRIGHTNESS, &[0x00, 0x00, 0x32]);
        assert_eq!(r[89], other[89]);
    }
}
