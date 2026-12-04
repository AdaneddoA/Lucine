// Saluta lo schermo del dissipatore (Thermalright, USB 87AD:70DB): invia il pacchetto di
// handshake e stampa la risposta (modello PM/SUB). Non disegna nulla.
// Serve che nessun altro programma usi lo schermo. `cargo run --example lcd_handshake`
use nusb::{
    transfer::{Buffer, Bulk, In, Out},
    MaybeFuture,
};
use std::time::Duration;

fn main() {
    let info = match nusb::list_devices().wait() {
        Ok(mut d) => d.find(|d| d.vendor_id() == 0x87AD && d.product_id() == 0x70DB),
        Err(e) => return println!("ERRORE: elenco USB: {e}"),
    };
    let Some(info) = info else { return println!("schermo non trovato") };
    let dev = match info.open().wait() {
        Ok(d) => d,
        Err(e) => return println!("ERRORE apertura: {e}"),
    };
    println!("reset: {:?}", dev.reset().wait());
    std::thread::sleep(Duration::from_secs(3));
    let info = nusb::list_devices().wait().unwrap().find(|d| d.vendor_id() == 0x87AD && d.product_id() == 0x70DB).expect("sparito dopo il reset");
    let dev = info.open().wait().expect("riapertura");
    let iface = match dev.claim_interface(0).wait() {
        Ok(i) => i,
        Err(e) => return println!("ERRORE interfaccia (un altro programma usa lo schermo?): {e}"),
    };
    let mut out = iface.endpoint::<Bulk, Out>(0x01).unwrap();
    let mut inp = iface.endpoint::<Bulk, In>(0x81).unwrap();
    println!("clear_halt out: {:?}, in: {:?}", out.clear_halt().wait(), inp.clear_halt().wait());

    for attempt in 1..=3 {
        println!("--- tentativo {attempt}");
        inp.submit(Buffer::new(512));
        let mut hello = vec![0u8; 64];
        hello[0..4].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        hello[56] = 1;
        out.submit(hello.into());
        match out.wait_next_complete(Duration::from_secs(2)) {
            Some(c) => println!("scrittura: {:?} ({} byte)", c.status, c.actual_len),
            None => return println!("scrittura: timeout"),
        }
        match inp.wait_next_complete(Duration::from_secs(2)) {
            Some(c) => {
                println!("lettura: {:?} ({} byte)", c.status, c.actual_len);
                let r = &c.buffer[..c.actual_len.min(c.buffer.len())];
                if r.len() > 36 {
                    println!("PM = {}  SUB = {}", r[24], r[36]);
                }
                let head: Vec<String> = r.iter().take(64).map(|b| format!("{b:02x}")).collect();
                println!("primi 64 byte: {}", head.join(" "));
                return;
            }
            None => {
                println!("lettura: nessuna risposta, annullo");
                inp.cancel_all();
                while inp.pending() > 0 {
                    let _ = inp.wait_next_complete(Duration::from_secs(1));
                }
            }
        }
    }
}
