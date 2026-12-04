//! Immagine o GIF scelta dall'utente come sfondo dello schermo del dissipatore.
//!
//! Il file caricato viene copiato così com'è in `%LOCALAPPDATA%\Lucine\lcd-media\`. Il ritaglio
//! (zoom e punto esatto) si salva a parte e si applica ogni volta che si disegna: l'originale non
//! viene mai rovinato, e si può rimettere a posto quando si vuole.
//!
//! Le GIF non vengono caricate tutte in memoria: si decodifica un fotogramma alla volta e, a fine
//! animazione, si ricomincia.

use std::{
    io::Cursor,
    path::PathBuf,
    time::{Duration, Instant},
};

use image::{
    AnimationDecoder, Frames, ImageFormat, ImageReader, RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};
use serde::{Deserialize, Serialize};

use crate::{lcd_render::Canvas, logging::data_dir};

/// Dimensione massima del file caricato.
pub const MAX_BYTES: usize = 40 * 1024 * 1024;
/// Oltre questi pixel (25 milioni, circa 5000×5000) la decodifica occuperebbe troppa memoria: per uno
/// schermo da 320×320 non serve di più.
const MAX_PIXELS: u64 = 25_000_000;
/// Fotogrammi al massimo 20 al secondo: oltre, lo schermo non farebbe in tempo.
const MIN_FRAME: Duration = Duration::from_millis(50);

/// Quale parte dell'immagine si vede: `zoom` 1 = il lato corto riempie lo schermo; `x` e `y` sono
/// il punto al centro dello schermo, da 0 a 1 sull'immagine (0.5, 0.5 = il centro).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Self { zoom: 1.0, x: 0.5, y: 0.5 }
    }
}

impl Placement {
    pub fn sanitize(&mut self) {
        let fix = |v: f32, lo: f32, hi: f32, default: f32| if v.is_finite() { v.clamp(lo, hi) } else { default };
        self.zoom = fix(self.zoom, 0.02, 32.0, 1.0);
        self.x = fix(self.x, 0.0, 1.0, 0.5);
        self.y = fix(self.y, 0.0, 1.0, 0.5);
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub animated: bool,
    pub mime: &'static str,
    pub bytes: usize,
}

fn dir() -> PathBuf {
    data_dir().join("lcd-media")
}

fn file_path() -> PathBuf {
    dir().join("background")
}

fn name_path() -> PathBuf {
    dir().join("background.name")
}

fn mime_of(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Gif => "image/gif",
        ImageFormat::WebP => "image/webp",
        _ => "image/bmp",
    }
}

fn frames_of(bytes: Vec<u8>, format: ImageFormat) -> Result<Frames<'static>, String> {
    match format {
        ImageFormat::Gif => Ok(GifDecoder::new(Cursor::new(bytes)).map_err(|e| format!("GIF illeggibile: {e}"))?.into_frames()),
        ImageFormat::WebP => Ok(WebPDecoder::new(Cursor::new(bytes)).map_err(|e| format!("WebP illeggibile: {e}"))?.into_frames()),
        _ => Err("questo formato non è animato".into()),
    }
}

/// Riconosce il file senza decodificarlo tutto: formato, dimensioni, se è animato.
pub fn probe(bytes: &[u8], name: &str) -> Result<MediaInfo, String> {
    if bytes.len() > MAX_BYTES {
        return Err(format!("file troppo grande ({} MB, il massimo è {} MB)", bytes.len() / 1_048_576, MAX_BYTES / 1_048_576));
    }
    let format = image::guess_format(bytes).map_err(|_| "formato non riconosciuto (vanno bene PNG, JPG, GIF, WebP, BMP)".to_string())?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Bmp) {
        return Err("formato non supportato (vanno bene PNG, JPG, GIF, WebP, BMP)".into());
    }
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|e| format!("immagine illeggibile: {e}"))?;
    if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS {
        return Err(format!("immagine troppo grande ({width}×{height} pixel)"));
    }
    let animated = match format {
        ImageFormat::Gif | ImageFormat::WebP => frames_of(bytes.to_vec(), format)?.take(2).count() > 1,
        _ => false,
    };
    Ok(MediaInfo { name: name.to_string(), width, height, animated, mime: mime_of(format), bytes: bytes.len() })
}

/// Salva il file scelto (sostituisce il precedente).
pub fn save(bytes: &[u8], name: &str) -> Result<MediaInfo, String> {
    let info = probe(bytes, name)?;
    std::fs::create_dir_all(dir()).map_err(|e| format!("cartella non creata: {e}"))?;
    let tmp = dir().join("background.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("file non salvato: {e}"))?;
    std::fs::rename(&tmp, file_path()).map_err(|e| format!("file non salvato: {e}"))?;
    if let Err(e) = std::fs::write(name_path(), name) {
        tracing::warn!("Nome dell'immagine non salvato: {e}");
    }
    Ok(info)
}

pub fn clear() {
    for p in [file_path(), name_path()] {
        if let Err(e) = std::fs::remove_file(&p)
            && e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("{} non rimosso: {e}", p.display());
            }
    }
}

pub fn read() -> Option<Vec<u8>> {
    std::fs::read(file_path()).ok()
}

/// Informazioni sul file salvato, se c'è e si legge ancora.
pub fn load_info() -> Option<MediaInfo> {
    let bytes = read()?;
    let name = std::fs::read_to_string(name_path()).unwrap_or_else(|_| "immagine".into());
    match probe(&bytes, name.trim()) {
        Ok(i) => Some(i),
        Err(e) => {
            tracing::warn!("Immagine salvata non utilizzabile: {e}");
            None
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Ritaglio
// ---------------------------------------------------------------------------------------------

/// Colore di un punto dell'immagine (interpolato), con la trasparenza mescolata al nero; fuori
/// dall'immagine è nero.
fn sample(src: &RgbaImage, x: f32, y: f32) -> [f32; 3] {
    let (w, h) = (src.width() as i32, src.height() as i32);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let raw = src.as_raw();
    let px = |ix: i32, iy: i32| -> [f32; 3] {
        if ix < 0 || iy < 0 || ix >= w || iy >= h {
            return [0.0; 3];
        }
        let i = (iy as usize * w as usize + ix as usize) * 4;
        let a = raw[i + 3] as f32 / 255.0;
        [raw[i] as f32 * a, raw[i + 1] as f32 * a, raw[i + 2] as f32 * a]
    };
    let (ix, iy) = (x0 as i32, y0 as i32);
    let (p00, p10, p01, p11) = (px(ix, iy), px(ix + 1, iy), px(ix, iy + 1), px(ix + 1, iy + 1));
    [0, 1, 2].map(|k| (p00[k] * (1.0 - fx) + p10[k] * fx) * (1.0 - fy) + (p01[k] * (1.0 - fx) + p11[k] * fx) * fy)
}

/// Disegna sul `Canvas` la parte di immagine indicata da `placement`.
/// Stessa formula della pagina nell'app (che mostra l'anteprima con lo stesso ritaglio).
pub fn crop_to_canvas(src: &RgbaImage, placement: &Placement, width: usize, height: usize) -> Canvas {
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let window_w = sw.min(sh) / placement.zoom;
    let window_h = window_w * height as f32 / width as f32;
    let (x0, y0) = (placement.x * sw - window_w / 2.0, placement.y * sh - window_h / 2.0);
    // Riducendo molto, si media più di un punto per pixel (altrimenti l'immagine "frigge").
    let n = ((window_w / width as f32).ceil() as usize).clamp(1, 4);
    let weight = 1.0 / (n * n) as f32;
    let mut out = Canvas::new(width, height);
    for oy in 0..height {
        for ox in 0..width {
            let mut acc = [0.0f32; 3];
            for j in 0..n {
                for i in 0..n {
                    let sx = x0 + (ox as f32 + (i as f32 + 0.5) / n as f32) * window_w / width as f32 - 0.5;
                    let sy = y0 + (oy as f32 + (j as f32 + 0.5) / n as f32) * window_h / height as f32 - 0.5;
                    let c = sample(src, sx, sy);
                    for k in 0..3 {
                        acc[k] += c[k] * weight;
                    }
                }
            }
            let d = (oy * width + ox) * 3;
            for k in 0..3 {
                out.rgb[d + k] = acc[k].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Riproduzione
// ---------------------------------------------------------------------------------------------

enum Kind {
    Still,
    Animated { format: ImageFormat, frames: Frames<'static>, next_at: Instant },
}

/// Immagine ferma o GIF pronta da mostrare, già ritagliata alla misura dello schermo.
pub struct Player {
    placement: Placement,
    size: (usize, usize),
    current: Canvas,
    kind: Kind,
}

impl Player {
    pub fn open(placement: Placement, width: usize, height: usize) -> Result<Self, String> {
        let bytes = read().ok_or("immagine non trovata")?;
        let format = image::guess_format(&bytes).map_err(|e| e.to_string())?;
        let animated = matches!(format, ImageFormat::Gif | ImageFormat::WebP) && frames_of(bytes.clone(), format)?.take(2).count() > 1;
        if animated {
            let mut frames = frames_of(bytes, format)?;
            let first = frames.next().ok_or("animazione vuota")?.map_err(|e| format!("fotogramma illeggibile: {e}"))?;
            let current = crop_to_canvas(first.buffer(), &placement, width, height);
            let next_at = Instant::now() + delay_of(&first);
            Ok(Self { placement, size: (width, height), current, kind: Kind::Animated { format, frames, next_at } })
        } else {
            let img = image::load_from_memory_with_format(&bytes, format).map_err(|e| format!("immagine illeggibile: {e}"))?.to_rgba8();
            Ok(Self { placement, size: (width, height), current: crop_to_canvas(&img, &placement, width, height), kind: Kind::Still })
        }
    }

    pub fn matches(&self, placement: &Placement, width: usize, height: usize) -> bool {
        self.placement == *placement && self.size == (width, height)
    }

    pub fn current(&self) -> &Canvas {
        &self.current
    }

    /// Quando serve il prossimo fotogramma (None: immagine ferma).
    pub fn next_due(&self) -> Option<Instant> {
        match &self.kind {
            Kind::Still => None,
            Kind::Animated { next_at, .. } => Some(*next_at),
        }
    }

    /// Passa al fotogramma successivo se è ora. Restituisce true se l'immagine è cambiata.
    pub fn advance(&mut self, now: Instant) -> Result<bool, String> {
        let Kind::Animated { format, frames, next_at } = &mut self.kind else { return Ok(false) };
        if now < *next_at {
            return Ok(false);
        }
        let frame = match frames.next() {
            Some(f) => f.map_err(|e| format!("fotogramma illeggibile: {e}"))?,
            None => {
                // fine dell'animazione: si ricomincia
                *frames = frames_of(read().ok_or("immagine non trovata")?, *format)?;
                frames.next().ok_or("animazione vuota")?.map_err(|e| format!("fotogramma illeggibile: {e}"))?
            }
        };
        self.current = crop_to_canvas(frame.buffer(), &self.placement, self.size.0, self.size.1);
        // Si parte dall'istante previsto (non da adesso) per non rallentare l'animazione.
        *next_at = (*next_at + delay_of(&frame)).max(now);
        Ok(true)
    }
}

fn delay_of(frame: &image::Frame) -> Duration {
    let (num, den) = frame.delay().numer_denom_ms();
    let ms = if den == 0 { 100.0 } else { num as f32 / den as f32 };
    // Come i browser: un ritardo quasi nullo significa "lento" (100 ms).
    let ms = if ms <= 10.0 { 100.0 } else { ms };
    Duration::from_secs_f32(ms / 1000.0).max(MIN_FRAME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Immagine 200×100: metà sinistra rossa, metà destra blu.
    fn two_halves() -> RgbaImage {
        RgbaImage::from_fn(200, 100, |x, _| if x < 100 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) })
    }

    fn at(c: &Canvas, x: usize, y: usize) -> [u8; 3] {
        let i = (y * c.width + x) * 3;
        [c.rgb[i], c.rgb[i + 1], c.rgb[i + 2]]
    }

    #[test]
    fn position_chooses_which_part_is_visible() {
        let img = two_halves();
        let left = crop_to_canvas(&img, &Placement { zoom: 1.0, x: 0.25, y: 0.5 }, 64, 64);
        assert_eq!(at(&left, 32, 32), [255, 0, 0]);
        assert_eq!(at(&left, 60, 60), [255, 0, 0]);
        let right = crop_to_canvas(&img, &Placement { zoom: 1.0, x: 0.75, y: 0.5 }, 64, 64);
        assert_eq!(at(&right, 4, 32), [0, 0, 255]);
        assert_eq!(at(&right, 60, 60), [0, 0, 255]);
        let middle = crop_to_canvas(&img, &Placement::default(), 64, 64);
        assert_eq!(at(&middle, 5, 32), [255, 0, 0]);
        assert_eq!(at(&middle, 58, 32), [0, 0, 255]);
    }

    #[test]
    fn zooming_out_shows_the_whole_image_with_black_bars() {
        let img = two_halves();
        let whole = crop_to_canvas(&img, &Placement { zoom: 0.5, x: 0.5, y: 0.5 }, 64, 64);
        assert_eq!(at(&whole, 5, 32), [255, 0, 0]);
        assert_eq!(at(&whole, 58, 32), [0, 0, 255]);
        assert_eq!(at(&whole, 32, 2), [0, 0, 0], "barra nera sopra");
        assert_eq!(at(&whole, 32, 61), [0, 0, 0], "barra nera sotto");
    }

    #[test]
    fn zooming_in_enlarges_the_center() {
        let img = RgbaImage::from_fn(100, 100, |x, y| if (40..60).contains(&x) && (40..60).contains(&y) { Rgba([0, 255, 0, 255]) } else { Rgba([0, 0, 0, 255]) });
        let z = crop_to_canvas(&img, &Placement { zoom: 5.0, x: 0.5, y: 0.5 }, 50, 50);
        assert_eq!(at(&z, 3, 3), [0, 255, 0]);
        assert_eq!(at(&z, 46, 46), [0, 255, 0]);
    }

    #[test]
    fn transparency_is_blended_with_black() {
        let img = RgbaImage::from_pixel(10, 10, Rgba([200, 200, 200, 0]));
        let c = crop_to_canvas(&img, &Placement::default(), 8, 8);
        assert_eq!(at(&c, 4, 4), [0, 0, 0]);
    }

    #[test]
    fn placement_is_sanitized() {
        let mut p = Placement { zoom: f32::NAN, x: 5.0, y: -2.0 };
        p.sanitize();
        assert_eq!((p.zoom, p.x, p.y), (1.0, 1.0, 0.0));
    }

    #[test]
    fn png_is_recognized_and_garbage_is_refused() {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(two_halves()).write_to(&mut Cursor::new(&mut png), ImageFormat::Png).unwrap();
        let info = probe(&png, "prova.png").unwrap();
        assert_eq!((info.width, info.height, info.animated, info.mime), (200, 100, false, "image/png"));
        assert!(probe(b"non sono un'immagine", "x").is_err());
    }
}
