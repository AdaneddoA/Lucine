//! Chip Nuvoton NCT6687D della scheda madre MSI: temperature e ventole (per ora solo lettura).
//!
//! I registri e la mappa dei connettori sono quelli del driver Linux `nct6687d`
//! (https://github.com/Fred78290/nct6687d, GPL-2.0) e di LibreHardwareMonitor. Sulle schede MSI
//! con il chip NCT6687D semplice (come la B650) la mappa è quella "default".

use std::{thread::sleep, time::{Duration, Instant}};

use super::pawnio::{EcSession, SuperIo};

pub const FAN_COUNT: usize = 8;
pub const TEMP_COUNT: usize = 7;

/// Nomi dei connettori ventola, nell'ordine dei registri.
pub const FAN_NAMES: [&str; FAN_COUNT] = ["CPU_FAN", "PUMP_FAN", "SYS_FAN1", "SYS_FAN2", "SYS_FAN3", "SYS_FAN4", "SYS_FAN5", "SYS_FAN6"];
/// Nomi dei sensori di temperatura, nell'ordine dei registri.
pub const TEMP_NAMES: [&str; TEMP_COUNT] = ["CPU", "Sistema", "VRM", "Chipset", "Zoccolo CPU", "PCIe x1", "M.2"];

const REG_TEMP: u16 = 0x100; // + 2 per sensore: intero con segno, poi un bit per il mezzo grado
const REG_FAN_RPM: u16 = 0x140; // + 2 per ventola: 16 bit, byte alto per primo
const REG_PWM: u16 = 0x160; // + 1 per ventola: potenza attuale 0..255
const REG_FAN_CTRL_MODE: u16 = 0xA00; // bit per ventola: 1 = comando manuale
const REG_FAN_COMMAND: u16 = 0xA01; // handshake per poter scrivere i registri delle ventole
const REG_PWM_WRITE: u16 = 0xA28; // + 1 per ventola: potenza richiesta (0..255) in modo manuale
const REG_FAN_ENGINE_STATUS: u16 = 0xCF8;
const CMD_REQUEST: u8 = 0x80;
const CMD_DONE: u8 = 0x40;
const ENGINE_PHASE: u8 = 1 << 3; // il chip è in fase di configurazione
const ENGINE_INVALID: u8 = 1 << 4; // il chip ha rifiutato la configurazione
const ENGINE_CHECK_DONE: u8 = 1 << 5; // il chip ha finito di controllare la configurazione
const ENGINE_LOCK: u8 = 1 << 6; // registri bloccati (stato normale)
const REG_VERSION_HI: u16 = 0x608;
const REG_VERSION_LO: u16 = 0x609;

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub temps: [f32; TEMP_COUNT],
    pub rpm: [u16; FAN_COUNT],
    /// Potenza attuale di ogni uscita, 0..=255.
    pub pwm: [u8; FAN_COUNT],
    /// Potenza richiesta (registri di scrittura), 0..=255: conta solo per le ventole in modo manuale.
    pub target: [u8; FAN_COUNT],
    /// Bit per ventola: 1 se il chip la sta comandando il programma, 0 se è in automatico.
    pub manual_mask: u8,
    pub engine_status: u8,
    pub firmware: (u8, u8),
}

/// Legge tutto in una volta (un solo accesso al chip).
pub fn read_snapshot(sio: &SuperIo<'_>) -> Result<Snapshot, String> {
    let mut regs = Vec::new();
    for i in 0..TEMP_COUNT as u16 {
        regs.push(REG_TEMP + 2 * i);
        regs.push(REG_TEMP + 2 * i + 1);
    }
    for i in 0..FAN_COUNT as u16 {
        regs.push(REG_FAN_RPM + 2 * i);
        regs.push(REG_FAN_RPM + 2 * i + 1);
    }
    for i in 0..FAN_COUNT as u16 {
        regs.push(REG_PWM + i);
    }
    for i in 0..FAN_COUNT as u16 {
        regs.push(REG_PWM_WRITE + i);
    }
    regs.extend([REG_FAN_CTRL_MODE, REG_FAN_ENGINE_STATUS, REG_VERSION_HI, REG_VERSION_LO]);
    let v = sio.ec_read(&regs)?;

    let mut temps = [0f32; TEMP_COUNT];
    for (i, t) in temps.iter_mut().enumerate() {
        *t = f32::from(v[2 * i] as i8) + if v[2 * i + 1] & 0x80 != 0 { 0.5 } else { 0.0 };
    }
    let mut at = 2 * TEMP_COUNT;
    let mut rpm = [0u16; FAN_COUNT];
    for (i, r) in rpm.iter_mut().enumerate() {
        *r = (u16::from(v[at + 2 * i]) << 8) | u16::from(v[at + 2 * i + 1]);
    }
    at += 2 * FAN_COUNT;
    let mut pwm = [0u8; FAN_COUNT];
    pwm.copy_from_slice(&v[at..at + FAN_COUNT]);
    at += FAN_COUNT;
    let mut target = [0u8; FAN_COUNT];
    target.copy_from_slice(&v[at..at + FAN_COUNT]);
    at += FAN_COUNT;
    Ok(Snapshot { temps, rpm, pwm, target, manual_mask: v[at], engine_status: v[at + 1], firmware: (v[at + 2], v[at + 3]) })
}

// ---------------------------------------------------------------------------------------------
// Scrittura: potenza delle ventole
// ---------------------------------------------------------------------------------------------

/// Stato delle ventole prima che Lucine le tocchi, per rimetterle come erano.
#[derive(Debug, Clone)]
pub struct Originals {
    mode: u8,
    target: [u8; FAN_COUNT],
}

pub fn read_originals(sio: &SuperIo<'_>) -> Result<Originals, String> {
    let ec = sio.ec_session()?;
    let mode = ec.read(REG_FAN_CTRL_MODE)?;
    let mut target = [0u8; FAN_COUNT];
    for (i, t) in target.iter_mut().enumerate() {
        *t = ec.read(REG_PWM_WRITE + i as u16)?;
    }
    Ok(Originals { mode, target })
}

fn wait_until(what: &str, mut done: impl FnMut() -> Result<bool, String>) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if done()? {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(1) {
            return Err(format!("il chip delle ventole non risponde ({what})"));
        }
        sleep(Duration::from_millis(2));
    }
}

/// Chiede al chip il permesso di cambiare le ventole (procedura del driver Linux nct6687d).
fn begin_config(ec: &EcSession<'_, '_>) -> Result<(), String> {
    let status = ec.read(REG_FAN_ENGINE_STATUS)?;
    if status & ENGINE_LOCK == 0 && status & ENGINE_PHASE != 0 {
        return Ok(()); // già accessibile
    }
    wait_until("configurazione in corso", || Ok(ec.read(REG_FAN_ENGINE_STATUS)? & ENGINE_PHASE == 0 && ec.read(REG_FAN_COMMAND)? & CMD_REQUEST == 0))?;
    ec.write(REG_FAN_COMMAND, CMD_REQUEST)?;
    wait_until("richiesta di modifica", || {
        let s = ec.read(REG_FAN_ENGINE_STATUS)?;
        Ok(s & ENGINE_LOCK == 0 && s & ENGINE_PHASE != 0)
    })
}

/// Conferma le modifiche: il chip le controlla e le adotta.
fn finish_config(ec: &EcSession<'_, '_>) -> Result<(), String> {
    let status = ec.read(REG_FAN_ENGINE_STATUS)?;
    if status & ENGINE_LOCK != 0 || status & ENGINE_PHASE == 0 {
        return Err("registri delle ventole non accessibili al termine".into());
    }
    ec.write(REG_FAN_COMMAND, CMD_DONE)?;
    let mut last = 0u8;
    wait_until("conferma della modifica", || {
        last = ec.read(REG_FAN_ENGINE_STATUS)?;
        Ok(last & ENGINE_CHECK_DONE != 0)
    })?;
    if last & ENGINE_INVALID != 0 {
        return Err("il chip ha rifiutato la configurazione delle ventole".into());
    }
    if last & ENGINE_LOCK == 0 {
        return Err("registri delle ventole ancora aperti dopo la conferma".into());
    }
    Ok(())
}

/// Un comando per una ventola: `Some(potenza 0..=255)` = la comanda Lucine, `None` = automatico (BIOS).
pub type FanCommand = (usize, Option<u8>);

/// Applica i comandi a tutte le ventole indicate in un'unica modifica. Dopo ogni modifica rilegge i
/// registri per controllare che il chip li abbia adottati.
pub fn apply(sio: &SuperIo<'_>, commands: &[FanCommand], originals: &Originals) -> Result<(), String> {
    if commands.is_empty() {
        return Ok(());
    }
    if let Some((i, _)) = commands.iter().find(|(i, _)| *i >= FAN_COUNT) {
        return Err(format!("ventola {i} inesistente"));
    }
    let ec = sio.ec_session()?;
    begin_config(&ec)?;
    let written = (|| {
        let mut mode = ec.read(REG_FAN_CTRL_MODE)?;
        for &(i, command) in commands {
            match command {
                Some(_) => mode |= 1 << i,
                None => mode &= !(1 << i),
            }
        }
        ec.write(REG_FAN_CTRL_MODE, mode)?;
        for &(i, command) in commands {
            let value = command.unwrap_or(originals.target[i]);
            ec.write(REG_PWM_WRITE + i as u16, value)?;
        }
        if ec.read(REG_FAN_CTRL_MODE)? != mode {
            return Err("il chip non ha adottato il modo di controllo delle ventole".to_string());
        }
        for &(i, command) in commands {
            let value = command.unwrap_or(originals.target[i]);
            if ec.read(REG_PWM_WRITE + i as u16)? != value {
                return Err(format!("il chip non ha adottato la potenza richiesta per la ventola {i}"));
            }
        }
        Ok(())
    })();
    // La modifica va sempre chiusa, anche se qualcosa è andato storto a metà.
    let finished = finish_config(&ec);
    written.and(finished)
}

/// Rimette in automatico (BIOS) le ventole indicate dalla maschera di bit (bit N = ventola N).
pub fn restore(sio: &SuperIo<'_>, originals: &Originals, mask: u8) -> Result<(), String> {
    let commands: Vec<FanCommand> = (0..FAN_COUNT).filter(|i| mask & (1 << i) != 0 && originals.mode & (1 << i) == 0).map(|i| (i, None)).collect();
    apply(sio, &commands, originals)
}
