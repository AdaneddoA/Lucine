// Sonda di SOLA LETTURA del mouse Razer: elenca le interfacce HID e legge la luminosità attuale.
// Non cambia nulla sul mouse.
// `cargo run --example razer_probe`
use app_lib::drivers::razer_mouse::{RazerMouse, VENDOR_ID};
use hidapi::HidApi;

fn main() {
    app_lib::logging::init();
    let api = match HidApi::new() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("ERRORE: hidapi: {e}");
            std::process::exit(1);
        }
    };
    for info in api.device_list().filter(|d| d.vendor_id() == VENDOR_ID) {
        println!(
            "{:04x}:{:04x} · interfaccia {} · pagina {:#06x} · uso {:#04x} · {}",
            info.vendor_id(),
            info.product_id(),
            info.interface_number(),
            info.usage_page(),
            info.usage(),
            info.path().to_string_lossy()
        );
    }

    match RazerMouse::open() {
        Ok(mouse) => {
            println!("aperto: {} (PID {:#06x}), luminosità massima {}", mouse.name, mouse.pid, mouse.max_brightness());
            match mouse.brightness() {
                Ok(b) => println!("luminosità attuale: {b}"),
                Err(e) => println!("lettura della luminosità fallita: {e}"),
            }
            if std::env::args().any(|a| a == "--test-set") {
                // Prova di scrittura: cambia la luminosità, la rilegge e rimette il valore di prima.
                let before = mouse.brightness().unwrap_or(127);
                for target in [255u8, 64, before] {
                    match mouse.set_brightness(target) {
                        Ok(()) => println!("impostata {target}: rilettura {:?}", mouse.brightness()),
                        Err(e) => println!("impostazione di {target} fallita: {e}"),
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                }
            }
        }
        Err(e) => println!("ERRORE: {e}"),
    }
}
