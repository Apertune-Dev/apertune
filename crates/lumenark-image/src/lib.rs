//! Image decoding, rendering, and encoding.
//!
//! An edit graph is first turned into a plan (`plan`), which a renderer then
//! runs. `gpu` is the main renderer. `cpu` is the fallback and the reference that
//! the GPU results are tested against.

mod adjust;
mod black_point;
mod brightness;
mod brush;
mod camera_profile;
mod codecs;
mod color;
mod color_table;
mod cpu;
mod decode;
mod detail;
mod display;
mod dust;
mod effects;
mod embed_xmp;
mod encode;
mod error;
mod focus;
mod gain_map;
mod glow;
mod gpu;
mod grade;
mod hdr;
mod hdr_file;
mod heif;
mod highlights;
mod histogram;
mod hot_pixels;
mod hue_table;
mod jxl;
mod lens;
mod linear_image;
mod lines;
mod look;
mod look_files;
mod max_flow;
mod metadata;
mod output_color;
mod parallel;
mod perceptual_hash;
mod plan;
mod plugin;
mod printer_table;
mod profile;
mod raw;
mod renderer;
mod repair;
mod resize;
mod source;
mod subject;
#[cfg(test)]
mod test_support;
mod tiff_file;
mod upright;
mod video;
mod view;
mod watermark;
mod webp;

pub use codecs::{codec_registry, rescan_codecs};
pub use color::{
    Matrix as ColorMatrix, Rgb as ColorRgb, SRGB_FROM_WIDE, WIDE_FROM_SRGB, decode as decode_srgb,
    encode as encode_srgb, multiply as multiply_color,
};
pub use decode::{
    DecodedImage, PhotoInfo, decode_image, decode_image_strict, decode_reduced, photo_info,
};
pub use detail::{apply_denoise, sharpen_for_export};
pub use display::Display;
pub use encode::{
    BitDepth, EncodeOptions, copy_file, encode_hdr_image, encode_image, encode_image_to_memory,
    supports_hdr,
};
pub use error::ImageError;
pub use gain_map::GainMap;
pub use gpu::GpuRenderer;
pub use grade::hue_color;
pub use histogram::Histogram;
pub use lens::{
    Lens, LensDatabase, LensImportReport, LensMove, MAX_IMPORT_NODES, Shot,
    validate_lens_correction,
};
pub use linear_image::{LinearImage, Rgba16Image};
pub use look::Look;
pub use look_files::{LookFile, look_file_problem, set_look_files};
pub use metadata::{ExifInfo, Metadata, Orientation};
pub use output_color::OutputColor;
pub use perceptual_hash::perceptual_hash;
pub use plugin::{Effect, EffectPart, effect_problem, effect_version, set_effects};
pub use profile::{Profile, ProofTransform};
pub use raw::{ProfileSupport, raw_profile_support};
pub use renderer::{HistogramTask, Photo, Preview, Renderer};
pub use resize::resize_image;
pub use subject::follow_edges;
pub use view::View;
pub use watermark::apply_watermark;
