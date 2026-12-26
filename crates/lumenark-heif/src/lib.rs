//! Reads HEIC and AVIF photos (ADR-040).
//!
//! Both have the same structure, which this crate reads itself. AVIF pictures are decoded with
//! libheif. Those in HEIC files use HEVC, which is patented, so only decoders of the system are
//! used for them: ImageIO on macOS, the HEVC extension of Windows, and libheif on Linux. libheif
//! is not linked but loaded when it is needed.
//!
//! All `unsafe` code is in the modules `libheif`, `macos`, and `windows`.

mod container;
pub mod libheif;
#[cfg(target_os = "macos")]
mod macos;
mod photo;
mod single;
#[cfg(target_os = "windows")]
mod windows;
mod yuv;

pub use container::is_heif;
pub use libheif::{
    AVIF_DECODE_MISSING, Av1Metadata, HEIC_DECODE_MISSING, LibheifStatus, rescan as rescan_libheif,
    status as libheif_status,
};
pub use photo::{Cicp, Decoded, GainMapFormat, HeifPhoto, StoredGainMap};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeifError {
    #[error("the file is damaged or contains no photo")]
    Damaged,
    #[error("pictures of the kind “{0}” are not supported")]
    Unsupported(String),
    /// Contains what the user can do about it.
    #[error("{0}")]
    MissingDecoder(&'static str),
    #[error("{0}")]
    MissingAv1Decoder(&'static str),
    #[error("the photo cannot be decoded: {0}")]
    Decoder(String),
}

/// Whether the system can decode HEIC photos. Fails with what the user can do about it.
///
/// AVIF photos do not need it.
pub fn check_heic_decoder() -> Result<(), HeifError> {
    hevc::check()
}

/// Whether libheif can decode AVIF photos. Fails with what the user can do about it.
pub fn check_avif_decoder() -> Result<(), HeifError> {
    libheif::check_av1()
}

/// The decoder of the system. Both functions exist for all systems.
#[cfg(target_os = "linux")]
use libheif as hevc;
#[cfg(target_os = "macos")]
use macos as hevc;
#[cfg(target_os = "windows")]
use windows as hevc;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod hevc {
    use image::DynamicImage;

    use crate::HeifError;

    const MESSAGE: &str = "HEIC photos cannot be opened on this system";

    pub fn check() -> Result<(), HeifError> {
        Err(HeifError::MissingDecoder(MESSAGE))
    }

    pub fn decode(_file: &[u8]) -> Result<DynamicImage, HeifError> {
        Err(HeifError::MissingDecoder(MESSAGE))
    }
}
