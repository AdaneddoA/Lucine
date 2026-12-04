// Sonda di SOLA LETTURA del chip delle ventole: mostra chip, temperature, giri e potenza di ogni
// connettore. Non scrive nessuna impostazione delle ventole. Serve eseguirla come amministratore.
// `cargo run --example fan_probe`
use app_lib::drivers::{
    nct6687::{FAN_NAMES, TEMP_NAMES, read_snapshot},
    pawnio::{PawnIo, SuperIo},
};

fn main() {
    app_lib::logging::init();
    let pawn = match PawnIo::global() {
        Ok(p) => p,
        Err(e) => {
            println!("ERRORE: {e}");
            return;
        }
    };
    let sio = match SuperIo::open_nuvoton(pawn) {
        Ok(s) => s,
        Err(e) => {
            println!("ERRORE: {e}");
            return;
        }
    };
    println!("chip {:#06x} sulla porta {:#x}, registri a {:#06x}", sio.chip_id, sio.config_port, sio.base);
    for round in 0..3 {
        match read_snapshot(&sio) {
            Ok(s) => {
                if round == 0 {
                    println!("firmware {}.{} · stato motore ventole {:#04x} · ventole comandate dal programma (maschera): {:#010b}", s.firmware.0, s.firmware.1, s.engine_status, s.manual_mask);
                }
                println!("--- lettura {}", round + 1);
                for (i, name) in TEMP_NAMES.iter().enumerate() {
                    println!("  temp {name:<12} {:>6.1} °C", s.temps[i]);
                }
                for (i, name) in FAN_NAMES.iter().enumerate() {
                    println!(
                        "  {name:<9} {:>5} giri/min · potenza letta {:>3} ({:>3}%) · richiesta {:>3} · manuale {}",
                        s.rpm[i],
                        s.pwm[i],
                        (u32::from(s.pwm[i]) * 100 + 127) / 255,
                        s.target[i],
                        s.manual_mask >> i & 1
                    );
                }
            }
            Err(e) => println!("lettura fallita: {e}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
}
