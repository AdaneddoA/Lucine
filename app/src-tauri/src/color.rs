//! Funzioni di colore condivise da driver ed effetti.

use crate::drivers::Rgb;

/// Colore pieno (saturazione e luminosità al massimo) per una tinta `h` in [0, 1), che si avvolge.
pub fn hsv(h: f32) -> Rgb {
    let h = h.rem_euclid(1.0) * 6.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    let (r, g, b) = match h as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    [(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8]
}

/// Interpolazione lineare tra due colori, `u` in [0, 1].
pub fn lerp(a: Rgb, b: Rgb, u: f32) -> Rgb {
    let u = u.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * u).round() as u8;
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

/// Moltiplica la luminosità di un colore per `k` in [0, 1].
pub fn scale(c: Rgb, k: f32) -> Rgb {
    let k = k.clamp(0.0, 1.0);
    [
        (f32::from(c[0]) * k).round() as u8,
        (f32::from(c[1]) * k).round() as u8,
        (f32::from(c[2]) * k).round() as u8,
    ]
}
