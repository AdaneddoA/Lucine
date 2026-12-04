//! Moduli RAM Corsair Vengeance / Dominator RGB (DDR4 e DDR5), sul bus SMBus.
//!
//! Protocollo ricavato dal driver di OpenRGB (GPL-2.0-or-later): registri, CRC e formato del
//! pacchetto dei colori. Ogni modulo risponde a un suo indirizzo SMBus.
//!
//! Sicurezza: si scrive solo a indirizzi che hanno risposto con la firma Corsair (due registri
//! con valori noti). Sul bus ci sono anche i chip SPD delle RAM e i sensori: un indirizzo
//! sbagliato non va mai toccato.

use std::{cell::Cell, rc::Rc};

use super::{
    Rgb,
    smbus::{Smbus, SmbusError, Transaction},
};

const REG_RESET_BUFFER: u8 = 0x0B;
const REG_SET_BINARY_DATA: u8 = 0x20;
const REG_BINARY_START: u8 = 0x21;
const REG_COLOR_BLOCK_1: u8 = 0x31;
const REG_COLOR_BLOCK_2: u8 = 0x32;
const REG_GET_BINARY_DATA: u8 = 0x40;
const REG_GET_CHECKSUM: u8 = 0x42;
const REG_SIGNATURE_A: u8 = 0x43;
const REG_SIGNATURE_B: u8 = 0x44;
const REG_GET_DEVICE_INFO: u8 = 0x61;

/// Indirizzi in cui i moduli Corsair possono rispondere (come OpenRGB).
pub const CANDIDATE_ADDRESSES: [u8; 16] = [0x58, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F];

/// CRC-8 (polinomio 0x07, nessun valore iniziale né riflessione): quello usato dai moduli.
pub fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in data {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
        }
    }
    crc
}

struct Model {
    name: &'static str,
    pids: &'static [u16],
    leds: usize,
    /// I LED sono numerati dal fondo verso l'alto.
    reverse: bool,
}

const MODELS: &[Model] = &[
    Model { name: "Vengeance RGB Pro DDR4", pids: &[0x0100, 0x0101], leds: 10, reverse: false },
    Model { name: "Dominator Platinum RGB DDR4", pids: &[0x0200, 0x0201], leds: 12, reverse: true },
    Model { name: "Vengeance RGB Pro SL DDR4", pids: &[0x0300, 0x0301], leds: 10, reverse: false },
    Model { name: "Vengeance RGB RS DDR4", pids: &[0x0400, 0x0401], leds: 6, reverse: false },
    Model { name: "Dominator Platinum RGB DDR5", pids: &[0x0600, 0x0601], leds: 12, reverse: true },
    Model { name: "Dominator Titanium RGB DDR5", pids: &[0x0800, 0x0801, 0x0810, 0x0811], leds: 12, reverse: true },
    Model { name: "Vengeance RGB DDR5", pids: &[0x0700, 0x0701, 0x0900, 0x0901, 0x0910, 0x0911], leds: 10, reverse: false },
    Model { name: "Vengeance Shugo DDR5", pids: &[0x0A00, 0x0A01, 0x0A10, 0x0A11], leds: 10, reverse: false },
    Model { name: "Vengeance RGB RS DDR5", pids: &[0x0B00, 0x0B01], leds: 6, reverse: false },
];

/// Cosa ha detto un modulo quando l'abbiamo interrogato (solo lettura).
#[derive(Debug, Clone)]
pub struct DimmInfo {
    pub address: u8,
    pub vid: u16,
    pub pid: u16,
    pub model: Option<&'static str>,
    pub led_count: usize,
    reverse: bool,
    pub firmware: String,
    pub protocol: u8,
    /// Il CRC dei dati di identità era corretto.
    pub crc_ok: bool,
}

impl DimmInfo {
    pub fn name(&self) -> String {
        match self.model {
            Some(m) => format!("Corsair {m}"),
            None => format!("Modulo Corsair sconosciuto (PID {:#06x})", self.pid),
        }
    }
}

/// Controlla se a `addr` c'è un modulo Corsair. Solo letture.
pub fn is_corsair(bus: &dyn Smbus, addr: u8) -> bool {
    let Ok(a) = bus.read_byte_data(addr, REG_SIGNATURE_A) else { return false };
    if !matches!(a, 0x1A..=0x1C) {
        return false;
    }
    matches!(bus.read_byte_data(addr, REG_SIGNATURE_B), Ok(0x01 | 0x03 | 0x04))
}

/// Legge la scheda d'identità del modulo.
pub fn read_info(bus: &dyn Smbus, addr: u8) -> Result<DimmInfo, SmbusError> {
    // I 32 byte escono da un flusso: se un altro programma scrive nel mezzo, si rovinano.
    let _txn = Transaction::start(bus)?;
    bus.write_byte_data(addr, REG_GET_DEVICE_INFO, 0)?;
    bus.write_byte_data(addr, REG_BINARY_START, 0)?;
    let mut data = [0u8; 32];
    for b in &mut data {
        *b = bus.read_byte_data(addr, REG_GET_BINARY_DATA)?;
    }
    let device_crc = bus.read_byte_data(addr, REG_GET_CHECKSUM)?;
    let crc_ok = crc8(&data) == device_crc;

    let vid = u16::from_le_bytes([data[0], data[1]]);
    let pid = u16::from_le_bytes([data[2], data[3]]);
    let firmware = format!("{}.{}.{}", data[9], data[8], u16::from_le_bytes([data[10], data[11]]));
    let model = MODELS.iter().find(|m| m.pids.contains(&pid));
    Ok(DimmInfo {
        address: addr,
        vid,
        pid,
        model: model.map(|m| m.name),
        led_count: model.map_or(0, |m| m.leds),
        reverse: model.is_some_and(|m| m.reverse),
        firmware,
        protocol: data[28],
        crc_ok,
    })
}

const REG_GET_CONFIGURATION: u8 = 0x63;
const REG_WRITE_CONFIGURATION: u8 = 0x82;
const REG_STATUS: u8 = 0x30;
const ID_EFFECT_CONFIGURATION: u8 = 1;
const EFFECT_CONFIG_LEN: usize = 20;

/// Configurazione effetto del modulo (20 byte: modo, velocità, colori, luminosità…).
pub type EffectConfig = [u8; EFFECT_CONFIG_LEN];

/// Legge l'effetto che il modulo sta eseguendo di suo. `Ok(None)` se i dati non tornano (CRC).
/// Solo letture (più la selezione del buffer da leggere).
pub fn read_effect_config(bus: &dyn Smbus, addr: u8) -> Result<Option<EffectConfig>, SmbusError> {
    let _txn = Transaction::start(bus)?;
    bus.write_byte_data(addr, REG_GET_CONFIGURATION, ID_EFFECT_CONFIGURATION)?;
    bus.write_byte_data(addr, REG_BINARY_START, 0)?;
    let mut data = [0u8; EFFECT_CONFIG_LEN];
    for b in &mut data {
        *b = bus.read_byte_data(addr, REG_GET_BINARY_DATA)?;
    }
    let device_crc = bus.read_byte_data(addr, REG_GET_CHECKSUM)?;
    Ok((crc8(&data) == device_crc).then_some(data))
}

/// Rimette sul modulo un effetto hardware (quello letto prima con `read_effect_config`).
/// Scrive solo se il CRC calcolato dal modulo coincide con il nostro.
pub fn write_effect_config(bus: &dyn Smbus, addr: u8, config: &EffectConfig) -> Result<(), SmbusError> {
    let _txn = Transaction::start(bus)?;
    bus.write_byte_data(addr, REG_RESET_BUFFER, 0)?;
    bus.write_byte_data(addr, REG_BINARY_START, 0)?;
    for &b in config {
        bus.write_byte_data(addr, REG_SET_BINARY_DATA, b)?;
    }
    let device_crc = bus.read_byte_data(addr, REG_GET_CHECKSUM)?;
    if device_crc != crc8(config) {
        return Err(SmbusError::Io(format!("{addr:#04x}: il modulo ha ricevuto dati diversi (CRC {device_crc:#04x}): non applico")));
    }
    bus.write_byte_data(addr, REG_WRITE_CONFIGURATION, ID_EFFECT_CONFIGURATION)?;
    // Il modulo è occupato finché il bit 3 del registro di stato è acceso.
    for _ in 0..5 {
        if bus.read_byte_data(addr, REG_STATUS).is_ok_and(|s| s & 0x08 == 0) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Err(SmbusError::Io(format!("{addr:#04x}: il modulo non risulta pronto dopo il ripristino dell'effetto")))
}

/// Come `read_info`, ma se i dati non tornano (CRC errato: una lettura disturbata sul bus)
/// riprova qualche volta prima di arrendersi.
pub fn read_info_retry(bus: &dyn Smbus, addr: u8) -> Result<DimmInfo, SmbusError> {
    let mut last = read_info(bus, addr)?;
    for attempt in 1..=4 {
        if last.crc_ok {
            break;
        }
        tracing::debug!("RAM: {addr:#04x}: CRC errato, nuovo tentativo {attempt}");
        std::thread::sleep(std::time::Duration::from_millis(60));
        last = read_info(bus, addr)?;
    }
    Ok(last)
}

/// Cerca tutti i moduli Corsair sul bus. Solo letture (più la richiesta della scheda d'identità).
pub fn probe(bus: &dyn Smbus) -> Vec<DimmInfo> {
    let mut found = Vec::new();
    for addr in CANDIDATE_ADDRESSES {
        if !is_corsair(bus, addr) {
            continue;
        }
        match read_info_retry(bus, addr) {
            Ok(info) => {
                tracing::info!(
                    "RAM: modulo a {addr:#04x}: {} · firmware {} · protocollo {} · {} LED · CRC {}",
                    info.name(),
                    info.firmware,
                    info.protocol,
                    info.led_count,
                    if info.crc_ok { "ok" } else { "ERRATO" }
                );
                found.push(info);
            }
            Err(e) => tracing::warn!("RAM: modulo a {addr:#04x} riconosciuto ma illeggibile: {e}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    found
}

/// Un modulo pilotabile LED per LED ("direct", protocollo 4 o successivo).
pub struct Dimm {
    bus: Rc<dyn Smbus>,
    pub info: DimmInfo,
    /// Quante volte la scrittura ha richiesto un nuovo tentativo / il passaggio alla scrittura a parole.
    retries: Cell<u32>,
    fallbacks: Cell<u32>,
}

const BLOCK_WRITE_ATTEMPTS: u32 = 3;

impl Dimm {
    pub fn new(bus: Rc<dyn Smbus>, info: DimmInfo) -> Result<Self, String> {
        if info.model.is_none() || info.led_count == 0 {
            return Err(format!("{}: modello non noto, non scrivo nulla", info.name()));
        }
        if !info.crc_ok {
            return Err(format!("{}: i dati di identità non tornano (CRC errato), non scrivo nulla", info.name()));
        }
        if info.protocol < 4 {
            return Err(format!("{}: protocollo {} troppo vecchio per il controllo LED per LED", info.name(), info.protocol));
        }
        Ok(Self { bus, info, retries: Cell::new(0), fallbacks: Cell::new(0) })
    }

    pub fn led_count(&self) -> usize {
        self.info.led_count
    }

    /// Il bus su cui sta il modulo (per leggere/ripristinare l'effetto hardware).
    pub fn bus(&self) -> &dyn Smbus {
        self.bus.as_ref()
    }

    /// Pacchetto da inviare: [numero LED, R G B…, CRC].
    pub fn build_packet(&self, colors: &[Rgb]) -> Vec<u8> {
        let n = self.info.led_count;
        let mut packet = Vec::with_capacity(n * 3 + 2);
        packet.push(n as u8);
        for i in 0..n {
            let src = if self.info.reverse { n - 1 - i } else { i };
            packet.extend_from_slice(&colors[src]);
        }
        packet.push(crc8(&packet));
        packet
    }

    pub fn set_colors(&self, colors: &[Rgb]) -> Result<(), SmbusError> {
        if colors.len() != self.info.led_count {
            return Err(SmbusError::Io(format!("{} colori per {} LED", colors.len(), self.info.led_count)));
        }
        let packet = self.build_packet(colors);
        let addr = self.info.address;
        let _txn = Transaction::start(self.bus.as_ref())?;

        // Blocchi da 32 byte: il secondo blocco, se serve, va a un altro registro.
        // Un rifiuto momentaneo (bus occupato da un altro programma) si ritenta prima di cambiare
        // strada: una scrittura a metà o in un altro formato può far lampeggiare il modulo.
        let mut last_err = None;
        for attempt in 0..BLOCK_WRITE_ATTEMPTS {
            let mut result = self.bus.write_block_data(addr, REG_COLOR_BLOCK_1, &packet[..packet.len().min(32)]);
            if result.is_ok() && packet.len() > 32 {
                result = self.bus.write_block_data(addr, REG_COLOR_BLOCK_2, &packet[32..]);
            }
            match result {
                Ok(()) => {
                    if attempt > 0 {
                        self.note_retry(addr, attempt);
                    }
                    return Ok(());
                }
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        }
        // Alcuni controller SMBus non fanno i trasferimenti a blocchi: alternativa a parole.
        let n = self.fallbacks.get() + 1;
        self.fallbacks.set(n);
        if n == 1 || n.is_multiple_of(200) {
            tracing::warn!(
                "RAM {addr:#04x}: scrittura a blocchi rifiutata {BLOCK_WRITE_ATTEMPTS} volte ({}): passo alla scrittura a parole (volta n. {n})",
                last_err.map_or_else(String::new, |e| e.to_string())
            );
        }
        self.write_words(&packet)
    }

    /// Registra (senza intasare il log) che una scrittura è riuscita solo al secondo tentativo.
    fn note_retry(&self, addr: u8, attempt: u32) {
        let n = self.retries.get() + 1;
        self.retries.set(n);
        if n == 1 || n.is_multiple_of(200) {
            tracing::warn!("RAM {addr:#04x}: scrittura riuscita solo al tentativo {} (bus disturbato da un altro programma?) — volta n. {n}", attempt + 1);
        }
    }

    /// Variante senza blocchi SMBus: i dati viaggiano in parole, e un byte ogni tre è nascosto
    /// nei 4 bit bassi dell'indirizzo del registro.
    fn write_words(&self, packet: &[u8]) -> Result<(), SmbusError> {
        let addr = self.info.address;
        let mut i = 0usize;
        let next = |i: &mut usize| -> Option<u8> {
            let v = packet.get(*i).copied();
            if v.is_some() {
                *i += 1;
            }
            v
        };
        while i < packet.len() {
            let mut reg0 = if i == 0 { 0x90u8 } else { 0xA0 };
            let mut reg1 = 0x00u8;
            let mut word0 = 0u16;
            let mut word1 = 0u16;

            if let Some(b) = next(&mut i) {
                word0 = u16::from(b);
            }
            if let Some(b) = next(&mut i) {
                word0 |= u16::from(b) << 8;
            }
            if let Some(b) = next(&mut i) {
                reg1 = 0xA0 | (b >> 4);
                reg0 |= b & 0x0F;
            }
            if let Some(b) = next(&mut i) {
                word1 = u16::from(b);
            }
            if let Some(b) = next(&mut i) {
                word1 |= u16::from(b) << 8;
            }
            self.bus.write_word_data(addr, reg0, word0)?;
            if reg1 > 0 {
                self.bus.write_word_data(addr, reg1, word1)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeBus {
        blocks: RefCell<Vec<(u8, Vec<u8>)>>,
    }

    impl Smbus for FakeBus {
        fn read_byte_data(&self, _: u8, _: u8) -> Result<u8, SmbusError> {
            Err(SmbusError::Io("assente".into()))
        }
        fn write_byte_data(&self, _: u8, _: u8, _: u8) -> Result<(), SmbusError> {
            Ok(())
        }
        fn write_word_data(&self, _: u8, _: u8, _: u16) -> Result<(), SmbusError> {
            Ok(())
        }
        fn write_block_data(&self, _: u8, reg: u8, data: &[u8]) -> Result<(), SmbusError> {
            self.blocks.borrow_mut().push((reg, data.to_vec()));
            Ok(())
        }
    }

    fn info(reverse: bool, leds: usize) -> DimmInfo {
        DimmInfo {
            address: 0x58,
            vid: 0x1B1C,
            pid: 0x0700,
            model: Some("test"),
            led_count: leds,
            reverse,
            firmware: "1.0.0".into(),
            protocol: 4,
            crc_ok: true,
        }
    }

    #[test]
    fn crc8_standard_check_value() {
        // Valore di controllo del CRC-8 (poly 0x07) per "123456789".
        assert_eq!(crc8(b"123456789"), 0xF4);
    }

    #[test]
    fn packet_has_count_colors_and_crc() {
        let bus = Rc::new(FakeBus::default());
        let dimm = Dimm::new(bus.clone(), info(false, 10)).unwrap();
        let colors: Vec<Rgb> = (0..10).map(|i| [i as u8, 1, 2]).collect();
        let p = dimm.build_packet(&colors);
        assert_eq!(p.len(), 32);
        assert_eq!(p[0], 10);
        assert_eq!(&p[1..4], &[0, 1, 2]);
        assert_eq!(p[31], crc8(&p[..31]));
    }

    #[test]
    fn reversed_modules_flip_led_order() {
        let bus = Rc::new(FakeBus::default());
        let dimm = Dimm::new(bus.clone(), info(true, 12)).unwrap();
        let colors: Vec<Rgb> = (0..12).map(|i| [i as u8, 0, 0]).collect();
        let p = dimm.build_packet(&colors);
        assert_eq!(p[1], 11);
        assert_eq!(p[3 * 11 + 1], 0);
    }

    #[test]
    fn twelve_led_packet_uses_two_blocks() {
        let bus = Rc::new(FakeBus::default());
        let dimm = Dimm::new(bus.clone(), info(false, 12)).unwrap();
        dimm.set_colors(&[[1, 2, 3]; 12]).unwrap();
        let blocks = bus.blocks.borrow();
        assert_eq!(blocks.len(), 2);
        assert_eq!((blocks[0].0, blocks[0].1.len()), (REG_COLOR_BLOCK_1, 32));
        assert_eq!((blocks[1].0, blocks[1].1.len()), (REG_COLOR_BLOCK_2, 6));
    }

    #[test]
    fn refuses_unknown_or_old_modules() {
        let bus = Rc::new(FakeBus::default());
        let mut unknown = info(false, 10);
        unknown.model = None;
        assert!(Dimm::new(bus.clone(), unknown).is_err());
        let mut old = info(false, 10);
        old.protocol = 3;
        assert!(Dimm::new(bus.clone(), old).is_err());
        let mut bad_crc = info(false, 10);
        bad_crc.crc_ok = false;
        assert!(Dimm::new(bus.clone(), bad_crc).is_err());
    }
}
