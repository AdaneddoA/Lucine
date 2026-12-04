//! Driver MSI Mystic Light, protocollo "185 byte" (USB HID 0DB0:0076).
//!
//! Protocollo ricavato leggendo OpenRGB
//! (Controllers/MSIMotherboardController/MSIMotherboard185Controller, GPL-2.0-or-later),
//! a sua volta basato sul progetto mystic-why di Aleksandr Garashchenko.
//!
//! Sicurezza:
//! - all'apertura si *legge soltanto*: configurazione, firmware, stato delle zone;
//! - la configurazione originale viene salvata e rimessa a posto alla fine (anche in `Drop`);
//! - non si scrive mai nella memoria flash della scheda (`save_data` resta 0);
//! - una scheda il cui modello non è nella tabella `BOARDS` viene rifiutata, non indovinata.

use std::{fs, path::PathBuf, thread, time::Duration};

use hidapi::{HidApi, HidDevice};

use super::Rgb;
use crate::logging::data_dir;

const VID: u16 = 0x0DB0;
const PID_COMMON: u16 = 0x0076;

const REPORT_CONFIG: u8 = 0x52;
const REPORT_PER_LED: u8 = 0x53;
const CONFIG_LEN: usize = 185;
const MAX_LEDS: usize = 240;
const PER_LED_LEN: usize = 5 + MAX_LEDS * 3;

/// Numero di LED per header ARGB nella modalità "sincronizzata" (un solo pacchetto per tutto).
const SYNC_RAINBOW_LEDS: usize = 40;
const RAINBOW1_MAX: usize = 200;
const RAINBOW2_MAX: usize = 240;

const MODE_STATIC: u8 = 0x01;
const MODE_DIRECT: u8 = 0x25;

// Offset delle zone dentro il pacchetto di configurazione da 185 byte.
const OFF_J_RGB_1: usize = 1;
const OFF_J_PIPE_1: usize = 11;
const OFF_J_PIPE_2: usize = 21;
const OFF_J_RAINBOW_1: usize = 31; // 11 byte: zona + numero LED
const OFF_J_RAINBOW_2: usize = 42; // 11 byte
const OFF_J_CORSAIR: usize = 53; // 11 byte
const OFF_J_CORSAIR_OUTER: usize = 64;
const OFF_ON_BOARD: usize = 74;
const OFF_J_RGB_2: usize = 174;
const OFF_SAVE: usize = 184;

/// Flag colore (OpenRGB: MSI_COLOR_FLAG_*).
const CF_CUSTOM_COLOR: u8 = 0x80;
const CF_SYNC_ONBOARD: u8 = 0x01;
const CF_SYNC_JRAINBOW1: u8 = 0x02;
const CF_SYNC_JRAINBOW2: u8 = 0x04;
const CF_SYNC_JCORSAIR: u8 = 0x08;
const CF_SYNC_JPIPE1: u8 = 0x10;
const CF_SYNC_JPIPE2: u8 = 0x20;
const PER_LED_BASIC_SYNC: u8 = CF_CUSTOM_COLOR | CF_SYNC_ONBOARD | CF_SYNC_JPIPE1 | CF_SYNC_JPIPE2;
const PER_LED_FULL_SYNC: u8 =
    PER_LED_BASIC_SYNC | CF_SYNC_JRAINBOW1 | CF_SYNC_JRAINBOW2 | CF_SYNC_JCORSAIR;
const SB_SYNC_JRGB: u8 = 0x80;

/// Schede che conosciamo. Il modello si ricava dal numero di serie (i primi 4 caratteri).
struct BoardConfig {
    virtual_pid: u16,
    name: &'static str,
    /// Header JRGB a 12 V (un solo colore ciascuno).
    jrgb: usize,
}

const BOARDS: &[BoardConfig] = &[BoardConfig {
    virtual_pid: 0x7E26,
    name: "MSI B650 GAMING PLUS WIFI (MS-7E26)",
    jrgb: 2,
}];

#[derive(Debug)]
pub struct BoardInfo {
    pub board: String,
    pub serial: String,
    pub firmware_aprom: Option<String>,
    /// LED che pilotiamo per ogni header JRAINBOW in modalità diretta.
    pub rainbow_leds: [usize; 2],
    pub sync_mode: bool,
    pub direct_mode_at_start: bool,
}

pub struct MsiMystic {
    dev: HidDevice,
    pub info: BoardInfo,
    jrgb: usize,
    original: [u8; CONFIG_LEN],
    direct: bool,
}

type Res<T> = Result<T, String>;

/// Copia su disco della configurazione originale, scritta *prima* di entrare in modalità diretta.
/// Se l'app viene chiusa a forza, al prossimo avvio la scheda viene rimessa a posto da qui.
fn backup_path() -> PathBuf {
    data_dir().join("msi-original-config.bin")
}

fn save_backup(config: &[u8; CONFIG_LEN]) {
    let path = backup_path();
    let result = fs::create_dir_all(data_dir()).and_then(|()| fs::write(&path, config));
    match result {
        Ok(()) => tracing::info!("Backup della configurazione MSI salvato in {}", path.display()),
        Err(e) => tracing::error!("Backup della configurazione MSI NON salvato ({}): {e}", path.display()),
    }
}

fn load_backup() -> Option<[u8; CONFIG_LEN]> {
    let bytes = fs::read(backup_path()).ok()?;
    let config: [u8; CONFIG_LEN] = bytes.try_into().ok()?;
    // Un backup valido è un report 0x52 che NON è in modalità diretta.
    (config[0] == REPORT_CONFIG && config[OFF_ON_BOARD] != MODE_DIRECT).then_some(config)
}

fn remove_backup() {
    if let Err(e) = fs::remove_file(backup_path())
        && e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("Backup della configurazione MSI non eliminato: {e}");
        }
}

fn read_config(dev: &HidDevice) -> Res<[u8; CONFIG_LEN]> {
    let mut buf = [0u8; CONFIG_LEN];
    buf[0] = REPORT_CONFIG;
    let n = dev
        .get_feature_report(&mut buf)
        .map_err(|e| format!("lettura configurazione (report 0x52) fallita: {e}"))?;
    if n != CONFIG_LEN {
        return Err(format!("la scheda ha risposto con {n} byte invece di {CONFIG_LEN}"));
    }
    Ok(buf)
}

/// Chiede alla scheda la versione del firmware. Non è fondamentale: se fallisce si continua.
fn read_firmware(dev: &HidDevice) -> Option<String> {
    let mut req = [0xCCu8; 64];
    req[0] = 0x01;
    req[1] = 0xB0;
    dev.write(&req).ok()?;
    let mut resp = [0u8; 64];
    let n = dev.read_timeout(&mut resp, 500).ok()?;
    if n < 3 {
        return None;
    }
    Some(format!("{}.{}", resp[2] >> 4, resp[2] & 0x0F))
}

/// Costruisce il pacchetto che attiva la modalità diretta (per-LED).
/// I valori sono quelli di `enable_per_led_msg` in OpenRGB.
fn build_enable(sync: bool) -> [u8; CONFIG_LEN] {
    let mut b = [0u8; CONFIG_LEN];
    b[0] = REPORT_CONFIG;

    // Ogni zona parte dall'effetto "statico" (default delle strutture di OpenRGB).
    let mut zone_offsets = vec![
        OFF_J_RGB_1,
        OFF_J_PIPE_1,
        OFF_J_PIPE_2,
        OFF_J_RAINBOW_1,
        OFF_J_RAINBOW_2,
        OFF_J_CORSAIR,
        OFF_J_CORSAIR_OUTER,
        OFF_ON_BOARD,
        OFF_J_RGB_2,
    ];
    // on_board_led_1 .. on_board_led_9
    zone_offsets.extend((0..9).map(|i| 84 + i * 10));
    for off in &zone_offsets {
        b[*off] = MODE_STATIC;
    }

    let set = |b: &mut [u8], off: usize, sb: u8, cf: u8| {
        b[off + 4] = sb;
        b[off + 8] = cf;
    };

    set(&mut b, OFF_J_RGB_1, 0x08, 0x80);
    set(&mut b, OFF_J_PIPE_1, 0x2A, 0x80);
    set(&mut b, OFF_J_PIPE_2, 0x2A, 0x80);
    set(&mut b, OFF_J_RAINBOW_1, 0x29, 0x80);
    set(&mut b, OFF_J_RAINBOW_2, 0x29, 0x80);
    set(&mut b, OFF_J_CORSAIR_OUTER, 0x28, 0x80);
    set(&mut b, OFF_J_RGB_2, 0x2A, 0x80);
    for off in zone_offsets.iter().skip(9) {
        set(&mut b, *off, 0x28, 0x80);
    }

    // Zona "corsair": effect, color[3], fan_flags, quantity, padding[4], is_individual
    b[OFF_J_CORSAIR + 4] = 0x29;
    b[OFF_J_CORSAIR + 5] = 0x00;
    b[OFF_J_CORSAIR + 8] = 0x82; // padding[2]
    b[OFF_J_CORSAIR + 10] = 0x78; // 120 LED

    // La zona "on board" comanda la modalità diretta.
    b[OFF_ON_BOARD] = MODE_DIRECT;
    b[OFF_ON_BOARD + 4] = 0x29 | SB_SYNC_JRGB;

    if sync {
        for off in [OFF_J_RAINBOW_1, OFF_J_RAINBOW_2] {
            b[off] = MODE_STATIC;
            b[off + 10] = SYNC_RAINBOW_LEDS as u8;
        }
        b[OFF_ON_BOARD + 8] = PER_LED_FULL_SYNC;
    } else {
        b[OFF_J_RAINBOW_1] = MODE_DIRECT;
        b[OFF_J_RAINBOW_1 + 10] = RAINBOW1_MAX as u8;
        b[OFF_J_RAINBOW_2] = MODE_DIRECT;
        b[OFF_J_RAINBOW_2 + 10] = RAINBOW2_MAX as u8;
        b[OFF_ON_BOARD + 8] = PER_LED_BASIC_SYNC;
    }
    b[OFF_SAVE] = 0; // mai salvare nella flash
    b
}

fn new_packet(hdr1: u8, hdr2: u8) -> Vec<u8> {
    let mut p = vec![0u8; PER_LED_LEN];
    p[0] = REPORT_PER_LED;
    p[1] = 0x25;
    p[2] = hdr1;
    p[3] = hdr2;
    p
}

fn put_leds(packet: &mut [u8], first_led: usize, colors: &[Rgb]) {
    for (i, c) in colors.iter().enumerate() {
        let led = first_led + i;
        if led >= MAX_LEDS {
            break;
        }
        let o = 5 + led * 3;
        packet[o..o + 3].copy_from_slice(c);
    }
}

impl MsiMystic {
    /// Apre la scheda e legge lo stato. Non modifica nulla.
    pub fn open() -> Res<Self> {
        let api = HidApi::new().map_err(|e| format!("sottosistema HID non disponibile: {e}"))?;
        let path = api
            .device_list()
            .find(|d| d.vendor_id() == VID && d.product_id() == PID_COMMON)
            .map(|d| d.path().to_owned())
            .ok_or_else(|| format!("scheda MSI {VID:04X}:{PID_COMMON:04X} non trovata"))?;
        let dev = api
            .open_path(&path)
            .map_err(|e| format!("apertura della scheda fallita (la tiene occupata un altro programma?): {e}"))?;

        let serial = dev
            .get_serial_number_string()
            .map_err(|e| format!("numero di serie illeggibile: {e}"))?
            .unwrap_or_default();
        let virtual_pid = serial
            .get(0..4)
            .and_then(|s| u16::from_str_radix(s, 16).ok())
            .ok_or_else(|| format!("numero di serie '{serial}' non riconosciuto"))?;
        let board = BOARDS.iter().find(|b| b.virtual_pid == virtual_pid).ok_or_else(|| {
            format!(
                "scheda MSI 0x{virtual_pid:04X} non ancora nella tabella: la aggiungo solo dopo aver verificato zone e LED, per non scrivere dati sbagliati"
            )
        })?;

        let mut original = read_config(&dev)?;

        // Se la scheda è rimasta in modalità diretta (app chiusa a forza, crash), la configurazione
        // letta ora è quella "diretta", non quella vera: recuperiamo l'originale dal backup.
        let found_direct = original[OFF_ON_BOARD] == MODE_DIRECT;
        let mut recovered = false;
        if found_direct {
            match load_backup() {
                Some(backup) => {
                    tracing::warn!("La scheda MSI era rimasta in modalità diretta: uso il backup per ripristinarla");
                    original = backup;
                    recovered = true;
                }
                None => tracing::warn!(
                    "La scheda MSI è in modalità diretta e non ho un backup: un altro programma la sta pilotando?"
                ),
            }
        }
        let firmware = read_firmware(&dev);
        if firmware.is_none() {
            tracing::warn!("Firmware della scheda MSI non letto (non è bloccante)");
        }

        let rainbow_configured = [original[OFF_J_RAINBOW_1 + 10], original[OFF_J_RAINBOW_2 + 10]];
        let sync = usize::from(rainbow_configured[0]) <= SYNC_RAINBOW_LEDS
            && usize::from(rainbow_configured[1]) <= SYNC_RAINBOW_LEDS;
        let rainbow_leds = if sync {
            [SYNC_RAINBOW_LEDS; 2]
        } else {
            [
                usize::from(rainbow_configured[0]).min(RAINBOW1_MAX),
                usize::from(rainbow_configured[1]).min(RAINBOW2_MAX),
            ]
        };

        let info = BoardInfo {
            board: board.name.to_string(),
            serial,
            firmware_aprom: firmware,
            rainbow_leds,
            sync_mode: sync,
            direct_mode_at_start: found_direct,
        };
        tracing::info!(
            "MSI Mystic Light aperta: {} serie {} firmware {:?}, JRAINBOW configurati {:?}, sync={}",
            info.board, info.serial, info.firmware_aprom, rainbow_configured, sync
        );
        tracing::debug!("Configurazione iniziale (185 byte): {:02X?}", original);

        // Se abbiamo recuperato il backup, la scheda è ancora "nostra" da ripristinare.
        Ok(Self { dev, info, jrgb: board.jrgb, original, direct: recovered })
    }

    /// Imposta quanti LED ha ciascun header JRAINBOW. Fino a 40 per entrambi basta un solo
    /// pacchetto per fotogramma (modalità sincronizzata, molto più veloce). Da chiamare prima di `enable_direct`.
    pub fn set_rainbow_leds(&mut self, counts: [usize; 2]) {
        let c = [counts[0].clamp(1, RAINBOW1_MAX), counts[1].clamp(1, RAINBOW2_MAX)];
        self.info.rainbow_leds = c;
        self.info.sync_mode = c[0] <= SYNC_RAINBOW_LEDS && c[1] <= SYNC_RAINBOW_LEDS;
    }

    /// Passa in modalità diretta. Ritorna `true` se la scheda ha confermato (rilettura).
    pub fn enable_direct(&mut self) -> Res<bool> {
        if !self.info.direct_mode_at_start {
            save_backup(&self.original);
        }
        let msg = build_enable(self.info.sync_mode);
        self.dev
            .send_feature_report(&msg)
            .map_err(|e| format!("attivazione modalità diretta fallita: {e}"))?;
        self.direct = true;
        thread::sleep(Duration::from_millis(50));
        let confirmed = read_config(&self.dev).map(|c| c[OFF_ON_BOARD] == MODE_DIRECT)?;
        if confirmed {
            tracing::info!("Modalità diretta confermata dalla scheda");
        } else {
            tracing::warn!("La scheda non ha confermato la modalità diretta: qualcosa la sta riportando indietro (Mystic Light?)");
        }
        Ok(confirmed)
    }

    /// Invia un fotogramma. `jrgb` ha un colore per header JRGB, `r1`/`r2` uno per LED.
    pub fn set_frame(&mut self, jrgb: &[Rgb], r1: &[Rgb], r2: &[Rgb]) -> Res<()> {
        if !self.direct {
            return Err("modalità diretta non attiva".into());
        }
        let jrgb = &jrgb[..jrgb.len().min(self.jrgb)];
        let send = |dev: &HidDevice, p: &[u8]| {
            dev.send_feature_report(p).map_err(|e| format!("invio fotogramma fallito: {e}"))
        };

        if self.info.sync_mode {
            let mut p = new_packet(0x06, 0x00);
            put_leds(&mut p, 0, jrgb);
            put_leds(&mut p, self.jrgb, &r1[..r1.len().min(SYNC_RAINBOW_LEDS)]);
            put_leds(&mut p, self.jrgb + SYNC_RAINBOW_LEDS, &r2[..r2.len().min(SYNC_RAINBOW_LEDS)]);
            send(&self.dev, &p)
        } else {
            let mut p1 = new_packet(0x04, 0x00);
            put_leds(&mut p1, 0, r1);
            send(&self.dev, &p1)?;
            thread::sleep(Duration::from_millis(13));
            let mut p2 = new_packet(0x04, 0x01);
            put_leds(&mut p2, 0, r2);
            send(&self.dev, &p2)?;
            thread::sleep(Duration::from_millis(13));
            let mut p = new_packet(0x06, 0x00);
            put_leds(&mut p, 0, jrgb);
            send(&self.dev, &p)
        }
    }

    /// Rimette la configurazione che la scheda aveva all'apertura.
    pub fn restore(&mut self) -> Res<()> {
        if !self.direct {
            return Ok(());
        }
        let mut orig = self.original;
        orig[OFF_SAVE] = 0;
        // Mystic Light ufficiale invia due report consecutivi: facciamo lo stesso.
        for _ in 0..2 {
            self.dev
                .send_feature_report(&orig)
                .map_err(|e| format!("ripristino configurazione fallito: {e}"))?;
            thread::sleep(Duration::from_millis(60));
        }
        self.direct = false;
        let now = read_config(&self.dev)?;
        let diff = now.iter().zip(orig.iter()).filter(|(a, b)| a != b).count();
        if diff == 0 {
            tracing::info!("Configurazione originale ripristinata e verificata");
            remove_backup();
            Ok(())
        } else {
            Err(format!("ripristino inviato, ma {diff} byte della configurazione differiscono dall'originale"))
        }
    }
}

impl Drop for MsiMystic {
    fn drop(&mut self) {
        if self.direct
            && let Err(e) = self.restore() {
                tracing::error!("Ripristino della scheda MSI in chiusura fallito: {e}");
            }
    }
}
