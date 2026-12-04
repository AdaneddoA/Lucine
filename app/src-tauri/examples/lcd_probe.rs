// Sonda di SOLA LETTURA dello schermo del dissipatore (Thermalright, USB 87AD:70DB): elenca
// interfacce ed endpoint. Non invia nulla allo schermo.
// `cargo run --example lcd_probe`
use nusb::MaybeFuture;

fn main() {
    let devices = match nusb::list_devices().wait() {
        Ok(d) => d,
        Err(e) => {
            println!("ERRORE: elenco USB: {e}");
            return;
        }
    };
    let mut found = false;
    for info in devices.filter(|d| d.vendor_id() == 0x87AD && d.product_id() == 0x70DB) {
        found = true;
        println!("trovato {:04x}:{:04x} · {:?} · {:?}", info.vendor_id(), info.product_id(), info.manufacturer_string(), info.product_string());
        for i in info.interfaces() {
            println!("  interfaccia {} · classe {:#04x}/{:#04x}/{:#04x}", i.interface_number(), i.class(), i.subclass(), i.protocol());
        }
        match info.open().wait() {
            Ok(dev) => match dev.active_configuration() {
                Ok(cfg) => {
                    for iface in cfg.interfaces() {
                        for alt in iface.alt_settings() {
                            println!("  config: interfaccia {} alt {}", iface.interface_number(), alt.alternate_setting());
                            for ep in alt.endpoints() {
                                println!("    endpoint {:#04x} · {:?} · pacchetto max {}", ep.address(), ep.transfer_type(), ep.max_packet_size());
                            }
                        }
                    }
                }
                Err(e) => println!("  configurazione non leggibile: {e}"),
            },
            Err(e) => println!("  dispositivo non aperto (probabilmente lo usa un altro programma): {e}"),
        }
    }
    if !found {
        println!("schermo 87AD:70DB non trovato");
    }
}
