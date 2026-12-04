//! Driver dei dispositivi RGB. Un file per famiglia di dispositivi.

pub mod corsair_dram;
pub mod msi_mystic;
pub mod nct6687;
pub mod pawnio;
pub mod razer_mouse;
pub mod sinowealth_kbd;
pub mod smbus;
pub mod thermalright_lcd;

/// Un colore: [rosso, verde, blu].
pub type Rgb = [u8; 3];
