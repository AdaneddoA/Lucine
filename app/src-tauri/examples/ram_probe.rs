// Sola lettura: cerca i moduli RAM Corsair sul bus SMBus. Non scrive nessun colore.
// `cargo run --example ram_probe`
use app_lib::drivers::{
    corsair_dram,
    pawnio::{PawnIo, PiixBus},
};

fn main() {
    app_lib::logging::init();
    let arg = std::env::args().nth(1);
    if matches!(arg.as_deref(), Some("--install" | "--uninstall")) {
        let result = if arg.as_deref() == Some("--install") {
            app_lib::drivers::pawnio::install_driver()
        } else {
            app_lib::drivers::pawnio::uninstall_driver()
        };
        match result {
            Ok(()) => println!("Fatto."),
            Err(e) => eprintln!("ERRORE: {e}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        return;
    }
    let pawn = match PawnIo::load() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("ERRORE: {e}");
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::process::exit(1);
        }
    };
    let mut total = 0;
    for port in [0u64, 1] {
        match PiixBus::open(&pawn, port) {
            Ok(bus) => {
                println!("Porta {port}: controller PCI {:04x}:{:04x}", bus.identity.pci_vendor, bus.identity.pci_device);
                let found = corsair_dram::probe(&bus);
                for d in &found {
                    println!("  {:#04x}: {} · firmware {} · protocollo {} · {} LED · CRC {}", d.address, d.name(), d.firmware, d.protocol, d.led_count, if d.crc_ok { "ok" } else { "ERRATO" });
                }
                for d in &found {
                    match corsair_dram::read_effect_config(&bus, d.address) {
                        Ok(Some(c)) => println!("  {:#04x}: effetto attuale (CRC ok): {}", d.address, c.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")),
                        Ok(None) => println!("  {:#04x}: effetto attuale: CRC non valido (non lo uso)", d.address),
                        Err(e) => println!("  {:#04x}: effetto attuale: errore {e}", d.address),
                    }
                }
                total += found.len();
            }
            Err(e) => eprintln!("Porta {port}: {e}"),
        }
    }
    println!("Moduli Corsair trovati: {total}");
    std::thread::sleep(std::time::Duration::from_millis(300));
}
