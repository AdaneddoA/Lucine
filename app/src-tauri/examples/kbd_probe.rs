// Query di sola lettura della tastiera Sinowealth 258A:010C, la stessa che fa OpenRGB per
// riconoscere il modello. Non invia nessun colore.
// `cargo run --example kbd_probe`
use hidapi::HidApi;

const VID: u16 = 0x258A;
const PID: u16 = 0x010C;

fn main() {
    app_lib::logging::init();
    let api = match HidApi::new() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("ERRORE: hidapi: {e}");
            std::process::exit(1);
        }
    };

    let mut command = [0u8; 520];
    command[..7].copy_from_slice(&[0x06, 0x82, 0x01, 0x00, 0x01, 0x00, 0x06]);

    for info in api.device_list().filter(|d| d.vendor_id() == VID && d.product_id() == PID) {
        println!(
            "interfaccia {} · pagina {:#06x} · uso {:#04x} · {}",
            info.interface_number(),
            info.usage_page(),
            info.usage(),
            info.path().to_string_lossy()
        );
        if info.usage_page() != 0xFF00 {
            continue;
        }
        let dev = match info.open_device(&api) {
            Ok(d) => d,
            Err(e) => {
                println!("   non apribile: {e}");
                continue;
            }
        };
        match dev.send_feature_report(&command) {
            Ok(()) => println!("   comando di richiesta accettato"),
            Err(e) => {
                println!("   comando non accettato: {e}");
                continue;
            }
        }
        let mut buf = [0u8; 520];
        buf[0] = 0x06;
        match dev.get_feature_report(&mut buf) {
            Ok(n) => {
                let head: Vec<String> = buf[..32].iter().map(|b| format!("{b:02X}")).collect();
                println!("   risposta ({n} byte): {}", head.join(" "));
                println!("   ID modello (byte 13): {:#04x}", buf[13]);
            }
            Err(e) => println!("   nessuna risposta: {e}"),
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
}
