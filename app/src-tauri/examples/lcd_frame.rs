// Prova dello schermo del dissipatore (PM=32: 320x320, RGB565 big-endian): handshake e poi
// un'immagine di prova per ~20 secondi. `cargo run --example lcd_frame`
use nusb::{
    transfer::{Buffer, Bulk, In, Out},
    MaybeFuture,
};
use std::time::Duration;

const W: usize = 320;

fn rgb565(r: u8, g: u8, b: u8) -> [u8; 2] {
    let v = ((r as u16 & 0xF8) << 8) | ((g as u16 & 0xFC) << 3) | (b as u16 >> 3);
    v.to_be_bytes()
}

fn main() {
    let info = nusb::list_devices().wait().unwrap()
        .find(|d| d.vendor_id() == 0x87AD && d.product_id() == 0x70DB).expect("schermo non trovato");
    let dev = info.open().wait().expect("apertura");
    let iface = dev.claim_interface(0).wait().expect("interfaccia");
    let mut out = iface.endpoint::<Bulk, Out>(0x01).unwrap();
    let mut inp = iface.endpoint::<Bulk, In>(0x81).unwrap();

    // handshake
    inp.submit(Buffer::new(512));
    let mut hello = vec![0u8; 64];
    hello[0..4].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
    hello[56] = 1;
    out.submit(hello.into());
    out.wait_next_complete(Duration::from_secs(2)).expect("timeout").status.expect("errore");
    match inp.wait_next_complete(Duration::from_secs(2)) {
        Some(c) => println!("handshake: PM={} SUB={}", c.buffer[24], c.buffer[36]),
        None => {
            println!("handshake: nessuna risposta");
            inp.cancel_all();
            while inp.pending() > 0 {
                let _ = inp.wait_next_complete(Duration::from_secs(1));
            }
        }
    }

    // immagine di prova
    let mut px = vec![0u8; W * W * 2];
    for y in 0..W {
        for x in 0..W {
            let (mut r, mut g, mut b) = (200u8, 0u8, 0u8);
            let edge = x < 6 || y < 6 || x >= W - 6 || y >= W - 6;
            if edge { (r, g, b) = (255, 255, 255); }
            if (20..110).contains(&x) && (20..110).contains(&y) { (r, g, b) = (0, 160, 255); }
            if (210..300).contains(&x) && (20..110).contains(&y) { (r, g, b) = (0, 220, 0); }
            let (dx, dy) = (x as i32 - 160, y as i32 - 220);
            if dx * dx + dy * dy < 70 * 70 { (r, g, b) = (255, 220, 0); }
            let i = (y * W + x) * 2;
            px[i..i + 2].copy_from_slice(&rgb565(r, g, b));
        }
    }
    let mut frame = vec![0u8; 64];
    frame[0..4].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
    frame[4..8].copy_from_slice(&3u32.to_le_bytes());
    frame[8..12].copy_from_slice(&(W as u32).to_le_bytes());
    frame[12..16].copy_from_slice(&(W as u32).to_le_bytes());
    frame[56..60].copy_from_slice(&2u32.to_le_bytes());
    frame[60..64].copy_from_slice(&(px.len() as u32).to_le_bytes());
    frame.extend_from_slice(&px);

    for round in 0..20 {
        for chunk in frame.chunks(16 * 1024) {
            out.submit(chunk.to_vec().into());
            out.wait_next_complete(Duration::from_secs(5)).expect("timeout scrittura").status.expect("errore scrittura");
        }
        if frame.len().is_multiple_of(512) {
            out.submit(Vec::<u8>::new().into());
            out.wait_next_complete(Duration::from_secs(5)).expect("timeout ZLP").status.expect("errore ZLP");
        }
        println!("frame {round} inviato ({} byte)", frame.len());
        std::thread::sleep(Duration::from_millis(1000));
    }
}
