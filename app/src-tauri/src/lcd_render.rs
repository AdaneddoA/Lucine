//! Disegno delle immagini per lo schermo del dissipatore, tutto in software (nessuna libreria grafica).
//!
//! Una `Canvas` è un'immagine RGB; si disegnano sfondi sfumati, anelli (misuratori) e testo con
//! i bordi morbidi. Il testo usa Segoe UI, che c'è in ogni Windows (nessun font da portarsi dietro).

use std::{f32::consts::PI, path::PathBuf};

use fontdue::{Font, FontSettings};
use serde::{Deserialize, Serialize};

pub type Color = [u8; 3];

// ---------------------------------------------------------------------------------------------
// Canvas
// ---------------------------------------------------------------------------------------------

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    /// RGB, 3 byte per pixel.
    pub rgb: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

// Le primitive di disegno prendono coordinate e colori separati: raggrupparli in strutture peggiorerebbe la leggibilità.
#[allow(clippy::too_many_arguments)]
impl Canvas {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, rgb: vec![0; width * height * 3] }
    }

    /// Sfumatura verticale dall'alto verso il basso.
    pub fn gradient(&mut self, top: Color, bottom: Color) {
        for y in 0..self.height {
            let c = mix(top, bottom, y as f32 / (self.height - 1).max(1) as f32);
            for x in 0..self.width {
                let i = (y * self.width + x) * 3;
                self.rgb[i..i + 3].copy_from_slice(&c);
            }
        }
    }

    /// Mescola un colore sopra il pixel, con `alpha` tra 0 e 1.
    fn blend(&mut self, x: i32, y: i32, color: Color, alpha: f32) {
        if alpha <= 0.0 || x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let i = (y as usize * self.width + x as usize) * 3;
        let a = alpha.min(1.0);
        for k in 0..3 {
            self.rgb[i + k] = (self.rgb[i + k] as f32 + (color[k] as f32 - self.rgb[i + k] as f32) * a).round() as u8;
        }
    }

    /// Rettangolo con gli angoli arrotondati.
    pub fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color, alpha: f32) {
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let (hx, hy) = (w / 2.0 - radius, h / 2.0 - radius);
        for py in (y.floor() as i32 - 1)..=((y + h).ceil() as i32 + 1) {
            for px in (x.floor() as i32 - 1)..=((x + w).ceil() as i32 + 1) {
                let dx = ((px as f32 + 0.5 - cx).abs() - hx).max(0.0);
                let dy = ((py as f32 + 0.5 - cy).abs() - hy).max(0.0);
                let dist = (dx * dx + dy * dy).sqrt() - radius;
                self.blend(px, py, color, (0.5 - dist).clamp(0.0, 1.0) * alpha);
            }
        }
    }

    /// Misuratore ad anello da 270° (aperto in basso). `value` tra 0 e 1.
    pub fn gauge(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, value: f32, color: Color, track: Color) {
        const SPAN: f32 = 1.5 * PI;
        let value = value.clamp(0.0, 1.0);
        let inner = radius - thickness;
        let r = radius.ceil() as i32 + 2;
        for py in (cy as i32 - r)..=(cy as i32 + r) {
            for px in (cx as i32 - r)..=(cx as i32 + r) {
                let (dx, dy) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                let radial = (radius - d + 0.5).clamp(0.0, 1.0) * (d - inner + 0.5).clamp(0.0, 1.0);
                if radial <= 0.0 {
                    continue;
                }
                // 0 in basso a sinistra (-135°), 1 in basso a destra (+135°), in senso orario.
                let theta = dx.atan2(-dy);
                let t = (theta + 0.75 * PI) / SPAN;
                if !(0.0..=1.0).contains(&t) {
                    // L'apertura in basso: sfuma i due bordi invece di tagliarli netti.
                    let over = if t < 0.0 { -t } else { t - 1.0 } * SPAN * d;
                    let edge = (0.5 - over).clamp(0.0, 1.0);
                    if edge > 0.0 {
                        let c = if t < 0.0 { if value > 0.0 { color } else { track } } else { if value >= 1.0 { color } else { track } };
                        self.blend(px, py, c, radial * edge);
                    }
                    continue;
                }
                let filled = ((value - t) * SPAN * d + 0.5).clamp(0.0, 1.0);
                let c = mix(track, color, filled);
                self.blend(px, py, c, radial);
            }
        }
    }

    /// Scrive un testo con la linea di base a `baseline`. Restituisce la larghezza occupata.
    pub fn text(&mut self, font: &Font, text: &str, size: f32, x: f32, baseline: f32, color: Color, align: Align) -> f32 {
        let width: f32 = text.chars().map(|c| font.metrics(c, size).advance_width).sum();
        let mut pen = match align {
            Align::Left => x,
            Align::Center => x - width / 2.0,
            Align::Right => x - width,
        };
        for c in text.chars() {
            let (m, bitmap) = font.rasterize(c, size);
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (baseline - m.ymin as f32 - m.height as f32).round() as i32;
            for row in 0..m.height {
                for col in 0..m.width {
                    let a = bitmap[row * m.width + col] as f32 / 255.0;
                    self.blend(gx + col as i32, gy + row as i32, color, a);
                }
            }
            pen += m.advance_width;
        }
        width
    }

    /// Scala la luminosità (0.0 - 1.0).
    pub fn dim(&mut self, factor: f32) {
        if factor >= 0.999 {
            return;
        }
        for v in &mut self.rgb {
            *v = (*v as f32 * factor).round() as u8;
        }
    }

    /// Ruota l'immagine di 0, 90, 180 o 270 gradi in senso orario (le immagini sono quadrate o no: 90/270 le scambia).
    pub fn rotated(&self, degrees: u16) -> Canvas {
        let (w, h) = (self.width, self.height);
        let (nw, nh) = if degrees % 180 == 90 { (h, w) } else { (w, h) };
        let mut out = Canvas::new(nw, nh);
        for y in 0..h {
            for x in 0..w {
                let (nx, ny) = match degrees % 360 {
                    90 => (h - 1 - y, x),
                    180 => (w - 1 - x, h - 1 - y),
                    270 => (y, w - 1 - x),
                    _ => (x, y),
                };
                let (s, d) = ((y * w + x) * 3, (ny * nw + nx) * 3);
                out.rgb[d..d + 3].copy_from_slice(&self.rgb[s..s + 3]);
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Colori
// ---------------------------------------------------------------------------------------------

pub fn hsl(h: f32, s: f32, l: f32) -> Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r, g, b].map(|v| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Dal blu (fresco) al rosso (caldo), come nella pagina Ventole.
pub fn heat_color(celsius: f32) -> Color {
    let t = ((celsius - 30.0) / 60.0).clamp(0.0, 1.0);
    hsl(205.0 - 200.0 * t, 0.85, 0.55)
}

/// Colore per un carico in % (verde-azzurro poco, arancio molto).
pub fn load_color(percent: f32) -> Color {
    let t = (percent / 100.0).clamp(0.0, 1.0);
    hsl(185.0 - 150.0 * t, 0.8, 0.58)
}

// ---------------------------------------------------------------------------------------------
// Font
// ---------------------------------------------------------------------------------------------

pub struct Fonts {
    pub regular: Font,
    pub bold: Font,
}

fn load_font(names: &[&str]) -> Result<Font, String> {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    for name in names {
        let path = root.join("Fonts").join(name);
        if let Ok(bytes) = std::fs::read(&path) {
            return Font::from_bytes(bytes, FontSettings::default()).map_err(|e| format!("font {name}: {e}"));
        }
    }
    Err(format!("font non trovato in {}: {}", root.join("Fonts").display(), names.join(", ")))
}

impl Fonts {
    pub fn load() -> Result<Self, String> {
        Ok(Self { regular: load_font(&["segoeui.ttf", "arial.ttf"])?, bold: load_font(&["segoeuib.ttf", "arialbd.ttf"])? })
    }
}

// ---------------------------------------------------------------------------------------------
// Temi
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Temperatura e carico di processore e scheda video, con l'ora.
    #[default]
    System,
    /// Solo ora e data, grandi.
    Clock,
    /// Solo le due temperature, enormi.
    Temps,
    /// Solo il carico di processore e scheda video, enorme, con la fascia che si riempie.
    Load,
    /// Un solo anello gigante con la temperatura più alta tra CPU e GPU.
    Hottest,
    /// Due anelli di carico concentrici (fuori CPU azzurra, dentro GPU verde) attorno all'ora.
    Rings,
    /// Un'immagine o una GIF scelta dall'utente.
    Image,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Clock {
    pub hour: u16,
    pub minute: u16,
    pub day: u16,
    pub month: u16,
    /// 0 = domenica
    pub weekday: u16,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Metrics {
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub cpu_load: Option<f32>,
    pub gpu_load: Option<f32>,
    pub clock: Clock,
}

const WEEKDAYS: [&str; 7] = ["domenica", "lunedì", "martedì", "mercoledì", "giovedì", "venerdì", "sabato"];
const MONTHS: [&str; 12] = ["gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto", "settembre", "ottobre", "novembre", "dicembre"];

const TEXT: Color = [236, 240, 250];
const MUTED: Color = [128, 138, 165];
const TRACK: Color = [36, 40, 62];
/// Colori fissi dei due componenti in tutti i temi "grandi": CPU azzurra, GPU verde.
const CPU_COLOR: Color = [56, 200, 255];
const GPU_COLOR: Color = [60, 225, 110];

fn background(c: &mut Canvas) {
    c.gradient([16, 18, 38], [5, 6, 14]);
}

fn date_text(clock: &Clock) -> String {
    let wd = WEEKDAYS[(clock.weekday % 7) as usize];
    let mo = MONTHS[(clock.month.clamp(1, 12) - 1) as usize];
    format!("{wd} {} {mo}", clock.day)
}

pub fn render(theme: Theme, fonts: &Fonts, m: &Metrics, width: usize, height: usize) -> Canvas {
    let mut c = Canvas::new(width, height);
    background(&mut c);
    match theme {
        // `Image` si disegna in `lcd_media`; se manca il file si ripiega sul tema Sistema.
        Theme::System | Theme::Image => system_theme(&mut c, fonts, m),
        Theme::Clock => clock_theme(&mut c, fonts, m),
        Theme::Temps => big_rows(&mut c, fonts, [("CPU", CPU_COLOR, m.cpu_temp, temp_row), ("GPU", GPU_COLOR, m.gpu_temp, temp_row)]),
        Theme::Rings => rings_theme(&mut c, fonts, m),
        Theme::Hottest => hottest_theme(&mut c, fonts, m),
        Theme::Load => big_rows(&mut c, fonts, [("CPU", CPU_COLOR, m.cpu_load, load_row), ("GPU", GPU_COLOR, m.gpu_load, load_row)]),
    }
    c
}

fn gauge_block(c: &mut Canvas, fonts: &Fonts, cx: f32, cy: f32, label: &str, temp: Option<f32>, load: Option<f32>) {
    let color = temp.map_or(MUTED, heat_color);
    c.gauge(cx, cy, 66.0, 11.0, temp.map_or(0.0, |t| (t - 30.0) / 60.0), color, TRACK);
    let big = temp.map_or_else(|| "--".to_string(), |t| format!("{:.0}", t));
    let w = c.text(&fonts.bold, &big, 44.0, cx, cy + 14.0, TEXT, Align::Center);
    c.text(&fonts.regular, "°C", 16.0, cx + w / 2.0 + 2.0, cy - 12.0, MUTED, Align::Left);
    c.text(&fonts.bold, label, 17.0, cx, cy + 56.0, color, Align::Center);
    // barra del carico sotto l'anello
    let (bx, by, bw) = (cx - 56.0, cy + 82.0, 112.0);
    c.round_rect(bx, by, bw, 8.0, 4.0, TRACK, 1.0);
    if let Some(l) = load {
        c.round_rect(bx, by, (bw * l / 100.0).max(8.0), 8.0, 4.0, load_color(l), 1.0);
    }
    let text = load.map_or_else(|| "--".to_string(), |l| format!("{:.0}%", l));
    c.text(&fonts.regular, &text, 18.0, cx, by + 31.0, TEXT, Align::Center);
}

fn system_theme(c: &mut Canvas, fonts: &Fonts, m: &Metrics) {
    let time = format!("{:02}:{:02}", m.clock.hour, m.clock.minute);
    c.text(&fonts.bold, &time, 40.0, 160.0, 52.0, TEXT, Align::Center);
    c.text(&fonts.regular, &date_text(&m.clock), 15.0, 160.0, 76.0, MUTED, Align::Center);
    gauge_block(c, fonts, 88.0, 170.0, "CPU", m.cpu_temp, m.cpu_load);
    gauge_block(c, fonts, 232.0, 170.0, "GPU", m.gpu_temp, m.gpu_load);
}

fn clock_theme(c: &mut Canvas, fonts: &Fonts, m: &Metrics) {
    let time = format!("{:02}:{:02}", m.clock.hour, m.clock.minute);
    c.text(&fonts.bold, &time, 100.0, 160.0, 168.0, TEXT, Align::Center);
    c.text(&fonts.regular, &date_text(&m.clock), 22.0, 160.0, 208.0, MUTED, Align::Center);
    let temps = format!(
        "CPU {}   GPU {}",
        m.cpu_temp.map_or("--".into(), |t| format!("{:.0}°", t)),
        m.gpu_temp.map_or("--".into(), |t| format!("{:.0}°", t))
    );
    c.text(&fonts.regular, &temps, 20.0, 160.0, 272.0, MUTED, Align::Center);
}

// Temi "grandi": lo schermo è piccolo e lontano, quindi solo scritte enormi (mai sotto i 36 px).

/// (testo del valore, quanto riempire la fascia 0..1)
type RowLook = (String, f32);

/// Una fascia: sigla, colore, valore e come trasformarlo in testo + riempimento.
type RowSpec<'a> = (&'a str, Color, Option<f32>, fn(Option<f32>) -> RowLook);

fn temp_row(t: Option<f32>) -> RowLook {
    match t {
        Some(t) => (format!("{t:.0}°"), 1.0),
        None => ("--".into(), 0.0),
    }
}

fn load_row(l: Option<f32>) -> RowLook {
    match l {
        Some(l) => (format!("{l:.0}%"), (l / 100.0).clamp(0.0, 1.0)),
        None => ("--".into(), 0.0),
    }
}

fn text_width(font: &Font, text: &str, size: f32) -> f32 {
    text.chars().map(|c| font.metrics(c, size).advance_width).sum()
}

/// L'ora grande al centro di due anelli: quello esterno è il carico della CPU, quello interno della GPU.
fn rings_theme(c: &mut Canvas, fonts: &Fonts, m: &Metrics) {
    for (radius, load, color) in [(148.0, m.cpu_load, CPU_COLOR), (116.0, m.gpu_load, GPU_COLOR)] {
        c.gauge(160.0, 160.0, radius, 22.0, load.map_or(0.0, |l| l / 100.0), color, TRACK);
    }
    let time = format!("{:02}:{:02}", m.clock.hour, m.clock.minute);
    let size = (72.0f32).min(72.0 * 168.0 / text_width(&fonts.bold, &time, 72.0).max(1.0));
    c.text(&fonts.bold, &time, size, 160.0, 160.0 + size * 0.36, TEXT, Align::Center);
}

/// Un anello che riempie lo schermo: dentro, la sigla di chi è più caldo e la sua temperatura.
fn hottest_theme(c: &mut Canvas, fonts: &Fonts, m: &Metrics) {
    let hottest = match (m.cpu_temp, m.gpu_temp) {
        (Some(a), Some(b)) if b > a => Some(("GPU", b)),
        (Some(a), _) => Some(("CPU", a)),
        (None, Some(b)) => Some(("GPU", b)),
        (None, None) => None,
    };
    let (label, temp) = hottest.map_or(("", None), |(l, t)| (l, Some(t)));
    let color = temp.map_or(MUTED, heat_color);
    c.gauge(160.0, 160.0, 146.0, 20.0, temp.map_or(0.0, |t| (t - 30.0) / 60.0), color, TRACK);
    c.text(&fonts.bold, label, 44.0, 160.0, 104.0, color, Align::Center);
    let text = temp.map_or_else(|| "--".to_string(), |t| format!("{t:.0}°"));
    // Il numero deve stare tutto dentro l'anello (raggio interno ~136): gli angoli in basso sono il punto critico.
    let size = (124.0f32).min(124.0 * 200.0 / text_width(&fonts.bold, &text, 124.0).max(1.0));
    c.text(&fonts.bold, &text, size, 160.0, 124.0 + size * 0.72, TEXT, Align::Center);
}

/// Due fasce una sopra l'altra: sigla a sinistra, valore enorme a destra.
/// Con `fill` < 1 la fascia si riempie da sinistra in proporzione al valore (tema Carico);
/// con `fill` = 1 resta tutta tinta (tema Temperature).
fn big_rows(c: &mut Canvas, fonts: &Fonts, rows: [RowSpec; 2]) {
    let (w, h, gap, margin) = (288.0, 146.0, 8.0, 12.0);
    for (i, (label, color, value, look)) in rows.into_iter().enumerate() {
        let (text, fill) = look(value);
        let (x, y) = (margin + 4.0, margin + i as f32 * (h + gap));
        c.round_rect(x, y, w, h, 22.0, TRACK, 1.0);
        if fill > 0.0 {
            c.round_rect(x, y, (w * fill).max(44.0), h, 22.0, color, 0.30);
        }
        c.text(&fonts.bold, label, 40.0, x + 20.0, y + 52.0, color, Align::Left);
        // il valore occupa lo spazio a destra della sigla, rimpicciolito solo se non ci sta
        let room = w - 20.0 - 100.0 - 16.0;
        let size = (104.0f32).min(104.0 * room / text_width(&fonts.bold, &text, 104.0).max(1.0));
        c.text(&fonts.bold, &text, size, x + w - 16.0, y + h * 0.5 + size * 0.36, TEXT, Align::Right);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heat_goes_from_blue_to_red() {
        let cold = heat_color(25.0);
        let hot = heat_color(95.0);
        assert!(cold[2] > cold[0], "il freddo deve essere bluastro: {cold:?}");
        assert!(hot[0] > hot[2], "il caldo deve essere rossastro: {hot:?}");
    }

    #[test]
    fn gauge_fills_in_proportion_to_value() {
        let lit = |value: f32| {
            let mut c = Canvas::new(160, 160);
            c.gauge(80.0, 80.0, 60.0, 10.0, value, [255, 0, 0], [0, 0, 0]);
            c.rgb.as_chunks::<3>().0.iter().filter(|p| p[0] > 128).count()
        };
        let (empty, half, full) = (lit(0.0), lit(0.5), lit(1.0));
        assert_eq!(empty, 0);
        assert!(full > 1000, "anello pieno: {full}");
        let ratio = half as f32 / full as f32;
        assert!((0.45..0.55).contains(&ratio), "metà anello: {ratio}");
    }

    #[test]
    fn rotation_moves_corners() {
        let mut c = Canvas::new(4, 4);
        c.rgb[0..3].copy_from_slice(&[255, 0, 0]); // pixel in alto a sinistra
        let at = |cv: &Canvas, x: usize, y: usize| cv.rgb[(y * cv.width + x) * 3];
        assert_eq!(at(&c.rotated(90), 3, 0), 255);
        assert_eq!(at(&c.rotated(180), 3, 3), 255);
        assert_eq!(at(&c.rotated(270), 0, 3), 255);
        assert_eq!(at(&c.rotated(0), 0, 0), 255);
    }

    #[test]
    fn both_themes_draw_something_and_stay_in_bounds() {
        let Ok(fonts) = Fonts::load() else { return };
        let m = Metrics { cpu_temp: Some(55.0), gpu_temp: Some(48.0), cpu_load: Some(12.0), gpu_load: Some(3.0), clock: Clock { hour: 21, minute: 5, day: 4, month: 12, weekday: 5 } };
        for theme in [Theme::System, Theme::Clock, Theme::Temps, Theme::Load, Theme::Hottest, Theme::Rings] {
            let img = render(theme, &fonts, &m, 320, 320);
            assert_eq!(img.rgb.len(), 320 * 320 * 3);
            let bright = img.rgb.as_chunks::<3>().0.iter().filter(|p| p[0] > 150 || p[1] > 150 || p[2] > 150).count();
            assert!(bright > 300, "{theme:?}: troppo vuoto ({bright} pixel chiari)");
        }
        // senza sensori disponibili non deve andare in panico
        for theme in [Theme::System, Theme::Temps, Theme::Load, Theme::Hottest, Theme::Rings] {
            let _ = render(theme, &fonts, &Metrics::default(), 320, 320);
        }
        // anche con tre cifre (100°) e al massimo del carico
        let hot = Metrics { cpu_temp: Some(100.0), gpu_load: Some(100.0), ..m };
        for theme in [Theme::Temps, Theme::Load, Theme::Hottest, Theme::Rings] {
            let _ = render(theme, &fonts, &hot, 320, 320);
        }
    }
}
