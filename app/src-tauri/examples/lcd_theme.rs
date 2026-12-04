// Disegna i temi dello schermo su file (PPM) senza toccare lo schermo vero.
// `cargo run --example lcd_theme -- cartella`
use app_lib::lcd_render::{Clock, Fonts, Metrics, Theme, render};

fn main() {
    let dir = std::env::args().nth(1).expect("serve la cartella di destinazione");
    let fonts = Fonts::load().expect("font");
    let m = Metrics { cpu_temp: Some(57.0), gpu_temp: Some(44.0), cpu_load: Some(23.0), gpu_load: Some(78.0), clock: Clock { hour: 21, minute: 47, day: 4, month: 12, weekday: 5 } };
    for (name, theme) in [("system", Theme::System), ("clock", Theme::Clock), ("temps", Theme::Temps), ("load", Theme::Load), ("hottest", Theme::Hottest), ("rings", Theme::Rings)] {
        let img = render(theme, &fonts, &m, 320, 320);
        let mut out = format!("P6\n{} {}\n255\n", img.width, img.height).into_bytes();
        out.extend_from_slice(&img.rgb);
        std::fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
    }
}
