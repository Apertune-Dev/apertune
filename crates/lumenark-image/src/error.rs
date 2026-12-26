//! Error types for lumenark-image.

use std::path::PathBuf;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ImageError {
    #[error("Failed to decode image at {path}: {source}")]
    Decode {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("Failed to read RAW file {path}: {message}")]
    Raw { path: PathBuf, message: String },

    #[error("Failed to open {path}: {source}")]
    Heif {
        path: PathBuf,
        #[source]
        source: lumenark_heif::HeifError,
    },

    #[error("{source}: {path}")]
    MissingCodec {
        path: PathBuf,
        #[source]
        source: lumenark_core::MissingCodec,
    },

    #[error("Failed to {operation} {format} at {path}: {message}")]
    Codec {
        path: PathBuf,
        format: lumenark_core::ImageFormat,
        operation: lumenark_core::CodecOperation,
        message: String,
    },

    #[error("Failed to encode image to {path}: {source}")]
    Encode {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("Failed to encode image in memory: {source}")]
    EncodeMemory {
        #[source]
        source: image::ImageError,
    },

    #[error("{0} is a video. Open it from the Library to play it in another program")]
    Video(PathBuf),

    #[error("Unsupported image format: {0}")]
    UnsupportedFormat(String),

    #[error("CMYK profiles do not work with {0} files. Choose JPEG or TIFF")]
    CmykFormat(lumenark_core::ImageFormat),

    #[error("Files with a high dynamic range must be JPEG or AVIF, and have no own color profile")]
    HdrFormat,

    #[error("Cannot render this edit yet: {0}")]
    UnsupportedEdit(String),

    #[error("Failed to read color profile {path}: {message}")]
    Profile { path: PathBuf, message: String },

    #[error("Failed to read the lens database: {0}")]
    LensDatabase(String),

    #[error("Lens correction is outside the supported numeric range")]
    LensCorrection,

    #[error("Failed to render the watermark: {0}")]
    Watermark(String),

    #[error("The effect “{name}” cannot be used: {message}")]
    Effect { name: String, message: String },

    #[error("The profile or look “{name}” cannot be used: {message}")]
    LookFile { name: String, message: String },

    #[error("Repair at index {index} has no renderable area in the photo")]
    UnrenderableRepair { index: usize },

    #[error("GPU error: {0}")]
    Gpu(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid image dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
}

impl ImageError {
    pub fn missing_codec(&self) -> Option<&lumenark_core::MissingCodec> {
        match self {
            Self::MissingCodec { source, .. } => Some(source),
            _ => None,
        }
    }

    pub(crate) fn missing_codec_at(
        path: &std::path::Path,
        source: lumenark_core::MissingCodec,
    ) -> Self {
        Self::MissingCodec {
            path: path.to_path_buf(),
            source,
        }
    }
}
