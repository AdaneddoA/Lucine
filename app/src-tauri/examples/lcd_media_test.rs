// Prova della parte "immagine/GIF" senza toccare lo schermo né i tuoi dati:
// va lanciata con LOCALAPPDATA puntato a una cartella finta.
// `cargo run --example lcd_media_test -- file.gif cartella-uscita`
use app_lib::lcd_media::{self, Placement, Player};
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let file = args.next().expect("serve il file");
    let out = args.next().expect("serve la cartella di uscita");
    let bytes = std::fs::read(&file).expect("file non leggibile");
    let info = lcd_media::save(&bytes, "prova.gif").expect("salvataggio");
    println!("salvato: {info:?}");
    let t = Instant::now();
    let mut p = Player::open(Placement { zoom: 1.0, x: 0.5, y: 0.5 }, 320, 320).expect("apertura");
    println!("apertura: {:?}", t.elapsed());
    let mut now = Instant::now();
    let mut frames = 0;
    let mut render_total = Duration::ZERO;
    for i in 0..30 {
        now += Duration::from_millis(120);
        let t = Instant::now();
        let changed = p.advance(now).expect("avanzamento");
        render_total += t.elapsed();
        if changed {
            frames += 1;
            if i < 3 {
                let c = p.current();
                let mut ppm = format!("P6\n{} {}\n255\n", c.width, c.height).into_bytes();
                ppm.extend_from_slice(&c.rgb);
                std::fs::write(format!("{out}/f{i}.ppm"), ppm).unwrap();
            }
        }
    }
    println!("fotogrammi cambiati: {frames}/30, tempo medio per fotogramma: {:?}", render_total / frames.max(1));
    lcd_media::clear();
    println!("rimosso: {}", lcd_media::load_info().is_none());
}
