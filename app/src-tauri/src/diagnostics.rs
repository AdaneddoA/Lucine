//! Diagnostica dei dispositivi RGB.
//!
//! Per ogni dispositivo che conosciamo dice: presente / assente / occupato,
//! e soprattutto *perché*, invece del semplice "non trovato".
//! Sola lettura: non invia nessun comando ai dispositivi, prova solo ad aprirli.

use std::collections::BTreeSet;

use hidapi::{DeviceInfo, HidApi};
use serde::Serialize;
use sysinfo::{ProcessesToUpdate, System};

#[derive(Clone, Copy)]
struct Control {
    /// Numero di interfaccia USB (None = qualsiasi).
    iface: Option<i32>,
    usage_page: u16,
    usage: Option<u16>,
}

enum Bus {
    Hid {
        vid: u16,
        pid: u16,
        /// Le interfacce HID su cui il protocollo RGB è noto.
        control: &'static [Control],
    },
    Smbus,
}

struct Target {
    id: &'static str,
    name: &'static str,
    /// Dove, nel sorgente di OpenRGB, è documentato il protocollo.
    reference: &'static str,
    bus: Bus,
    /// Programmi (parte del nome del processo) che interferiscono con questo dispositivo.
    conflicts: &'static [&'static str],
}

/// Programmi che interferiscono con qualsiasi dispositivo RGB.
const GLOBAL_CONFLICTS: &[&str] = &["signalrgb", "openrgb"];

const TARGETS: &[Target] = &[
    Target {
        id: "msi-board",
        name: "Scheda madre MSI B650 Gaming Plus WiFi (MS-7E26)",
        reference: "Controllers/MSIMotherboardController/MSIMotherboard185Controller",
        bus: Bus::Hid {
            vid: 0x0DB0,
            pid: 0x0076,
            control: &[
                Control { iface: None, usage_page: 0x0001, usage: Some(0x00) },
                Control { iface: None, usage_page: 0xFF00, usage: Some(0x01) },
            ],
        },
        conflicts: &["mystic_light", "msi_central_service", "msi.centralserver", "msi center"],
    },
    Target {
        id: "sinowealth-kbd",
        name: "Tastiera Sinowealth (258A:010C)",
        reference: "Controllers/SinowealthController (DetectSinowealthKeyboard10c)",
        bus: Bus::Hid {
            vid: 0x258A,
            pid: 0x010C,
            control: &[Control { iface: Some(1), usage_page: 0xFF00, usage: Some(0x01) }],
        },
        conflicts: &[],
    },
    Target {
        id: "corsair-ram",
        name: "RAM Corsair Vengeance RGB DDR5",
        reference: "Controllers/CorsairDRAMController",
        bus: Bus::Smbus,
        // Mystic Light e iCUE usano entrambi il bus SMBus della scheda madre.
        conflicts: &["mystic_light", "icue", "corsair"],
    },
];

#[derive(Serialize)]
pub struct InterfaceReport {
    pub interface: i32,
    pub usage_page: u16,
    pub usage: u16,
    pub is_control: bool,
    /// Solo per le interfacce di controllo: l'apertura è riuscita?
    pub openable: Option<bool>,
    pub error: Option<String>,
}

#[derive(Serialize)]
pub struct DeviceReport {
    pub id: &'static str,
    pub name: &'static str,
    pub bus: &'static str,
    pub reference: &'static str,
    /// ready | busy | no_control | missing | unchecked | error
    pub status: &'static str,
    pub summary: String,
    pub interfaces: Vec<InterfaceReport>,
    pub conflicts: Vec<String>,
    pub hints: Vec<String>,
}

#[derive(Serialize)]
pub struct ScanReport {
    pub devices: Vec<DeviceReport>,
    pub hid_total: usize,
}

fn running_processes() -> Vec<String> {
    let mut sys = match System::new() {
        Ok(sys) => sys,
        Err(e) => {
            tracing::warn!("Impossibile elencare i processi, i conflitti non saranno rilevati: {e}");
            return Vec::new();
        }
    };
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let names: BTreeSet<String> = sys
        .processes()
        .values()
        .map(|p| p.name().to_string_lossy().into_owned())
        .collect();
    names.into_iter().collect()
}

fn matching_conflicts(running: &[String], target: &Target) -> Vec<String> {
    running
        .iter()
        .filter(|name| {
            let lower = name.to_lowercase();
            target
                .conflicts
                .iter()
                .chain(GLOBAL_CONFLICTS.iter())
                .any(|c| lower.contains(c))
        })
        .cloned()
        .collect()
}

fn is_control(info: &DeviceInfo, control: &[Control]) -> bool {
    control.iter().any(|c| {
        c.usage_page == info.usage_page()
            && c.usage.is_none_or(|u| u == info.usage())
            && c.iface.is_none_or(|i| i == info.interface_number())
    })
}

fn scan_hid(
    api: &Result<HidApi, String>,
    vid: u16,
    pid: u16,
    control: &[Control],
) -> (&'static str, String, Vec<InterfaceReport>, Vec<String>) {
    let api = match api {
        Ok(api) => api,
        Err(e) => {
            return (
                "error",
                format!("Impossibile interrogare il sottosistema HID di Windows: {e}"),
                vec![],
                vec![],
            );
        }
    };

    let found: Vec<&DeviceInfo> = api
        .device_list()
        .filter(|d| d.vendor_id() == vid && d.product_id() == pid)
        .collect();

    if found.is_empty() {
        return (
            "missing",
            format!("Windows non vede nessun dispositivo USB {vid:04X}:{pid:04X}."),
            vec![],
            vec![
                "Controlla che il dispositivo sia collegato e acceso.".into(),
                "Per i controller sulla scheda madre: verifica nel BIOS che l'RGB non sia disattivato.".into(),
            ],
        );
    }

    let mut interfaces = Vec::new();
    for info in &found {
        let control_if = is_control(info, control);
        let (openable, error) = if control_if {
            match api.open_path(info.path()) {
                Ok(_) => (Some(true), None),
                Err(e) => (Some(false), Some(e.to_string())),
            }
        } else {
            (None, None)
        };
        interfaces.push(InterfaceReport {
            interface: info.interface_number(),
            usage_page: info.usage_page(),
            usage: info.usage(),
            is_control: control_if,
            openable,
            error,
        });
    }

    let controls: Vec<&InterfaceReport> = interfaces.iter().filter(|i| i.is_control).collect();

    if controls.is_empty() {
        let list = interfaces
            .iter()
            .map(|i| format!("if{} page 0x{:04X} usage 0x{:02X}", i.interface, i.usage_page, i.usage))
            .collect::<Vec<_>>()
            .join("; ");
        (
            "no_control",
            "Il dispositivo c'è, ma nessuna interfaccia corrisponde a quella attesa dal driver.".into(),
            interfaces,
            vec![format!("Interfacce viste: {list}."), "Potrebbe essere una revisione hardware diversa: serve confrontare il protocollo.".into()],
        )
    } else if controls.iter().any(|i| i.openable == Some(true)) {
        ("ready", "Rilevato e accessibile.".into(), interfaces, vec![])
    } else {
        (
            "busy",
            "Rilevato, ma Windows nega l'accesso all'interfaccia di controllo.".into(),
            interfaces,
            vec!["Un altro programma la tiene aperta in esclusiva: chiudi il software del produttore.".into()],
        )
    }
}

pub fn scan() -> ScanReport {
    tracing::info!("Scansione dispositivi avviata");
    let running = running_processes();
    let api = HidApi::new().map_err(|e| e.to_string());
    if let Err(e) = &api {
        tracing::error!("Inizializzazione HID fallita: {e}");
    }
    let hid_total = api.as_ref().map(|a| a.device_list().count()).unwrap_or(0);
    tracing::debug!("Interfacce HID viste da Windows: {hid_total}; processi in esecuzione: {}", running.len());

    let devices = TARGETS
        .iter()
        .map(|t| {
            let conflicts = matching_conflicts(&running, t);
            let (bus, status, summary, interfaces, mut hints) = match &t.bus {
                Bus::Hid { vid, pid, control } => {
                    let (s, sum, ifs, h) = scan_hid(&api, *vid, *pid, control);
                    ("USB HID", s, sum, ifs, h)
                }
                Bus::Smbus => (
                    "SMBus",
                    "unchecked",
                    "Non si controlla da qui: la RAM si pilota tramite il driver PawnIO e servono i permessi di amministratore (stato nella pagina della RAM).".to_string(),
                    vec![],
                    vec![],
                ),
            };
            if !conflicts.is_empty() {
                hints.push(format!(
                    "In esecuzione: {}. Può sovrascrivere i colori o bloccare l'accesso: va fermato prima di controllare il dispositivo da qui.",
                    conflicts.join(", ")
                ));
            }
            match status {
                "ready" | "unchecked" => tracing::info!("[{}] {status}: {summary}", t.id),
                _ => tracing::warn!("[{}] {status}: {summary}", t.id),
            }
            for i in interfaces.iter().filter(|i| i.openable == Some(false)) {
                tracing::warn!(
                    "[{}] interfaccia if{} page 0x{:04X} non apribile: {}",
                    t.id, i.interface, i.usage_page, i.error.as_deref().unwrap_or("?")
                );
            }
            if !conflicts.is_empty() {
                tracing::warn!("[{}] programmi in conflitto in esecuzione: {}", t.id, conflicts.join(", "));
            }
            DeviceReport {
                id: t.id,
                name: t.name,
                bus,
                reference: t.reference,
                status,
                summary,
                interfaces,
                conflicts,
                hints,
            }
        })
        .collect();

    ScanReport { devices, hid_total }
}
