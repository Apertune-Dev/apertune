//! Opens and writes WebP photos through the libraries installed on the system (ADR-048).
//!
//! Pixels come from libwebp, and metadata chunks from libwebpmux. Encoding stays lossless, like
//! it was with the previous bundled encoder.

mod container;
mod ffi;

use std::fs::File;
use std::io::Read;
use std::path::Path;

use image::{DynamicImage, RgbaImage};
use lumenark_core::{CodecOperation, ImageFormat, MissingCodec};

use crate::decode::{DecodedImage, PhotoInfo, size_and_focus, to_text};
use crate::error::ImageError;
use crate::linear_image::LinearImage;
use crate::metadata::{ExifInfo, Metadata, Orientation, orientation_from_exif};
use crate::profile::{FileProfile, Profile};

pub(crate) use ffi::{DECODE_MISSING, EXPORT_MISSING, rescan, status};

/// The content counts, not the name.
pub(crate) fn is_webp(path: &Path) -> std::io::Result<bool> {
    let mut start = Vec::new();
    File::open(path)?.take(12).read_to_end(&mut start)?;
    Ok(container::is_webp(&start))
}

fn provider(operation: CodecOperation) -> &'static str {
    match operation {
        CodecOperation::Open => "libwebp",
        CodecOperation::Export => "libwebp and libwebpmux",
    }
}

fn map_error(path: &Path, operation: CodecOperation, error: ffi::FfiError) -> ImageError {
    match error {
        ffi::FfiError::Missing(hint) => ImageError::missing_codec_at(
            path,
            MissingCodec::new(ImageFormat::Webp, operation, provider(operation), hint),
        ),
        ffi::FfiError::Failure(message) => ImageError::Codec {
            path: path.to_path_buf(),
            format: ImageFormat::Webp,
            operation,
            message,
        },
    }
}

fn damaged(path: &Path, message: &str) -> ImageError {
    ImageError::Codec {
        path: path.to_path_buf(),
        format: ImageFormat::Webp,
        operation: CodecOperation::Open,
        message: message.to_string(),
    }
}

/// Fails before an export starts when the encoder is missing.
pub(crate) fn check_encode(path: &Path) -> Result<(), ImageError> {
    ffi::check_encode().map_err(|error| map_error(path, CodecOperation::Export, error))
}

/// Whether this computer can open WebP photos.
pub(crate) fn check_decode(path: &Path) -> Result<(), ImageError> {
    ffi::check_decode().map_err(|error| map_error(path, CodecOperation::Open, error))
}

pub(crate) fn decode(path: &Path) -> Result<DecodedImage, ImageError> {
    let content = std::fs::read(path)?;
    check_decode(path)?;
    let parsed = container::parse(&content).map_err(|message| damaged(path, message))?;
    // libwebp does not turn the photo upright; EXIF orientation is applied here, once.
    let pixels =
        ffi::decode(&content).map_err(|error| map_error(path, CodecOperation::Open, error))?;
    let exif = parsed.exif;
    let turn = orientation_from_exif(exif.as_deref());
    let orientation = Orientation::new(turn.to_exif());
    let mut img = DynamicImage::ImageRgba8(pixels);
    img.apply_orientation(turn);
    let profile = parsed.icc.as_deref().and_then(FileProfile::parse);
    let image = match &profile {
        Some(profile) => LinearImage::from_file(img, profile),
        None => LinearImage::from_file(img, &FileProfile::Simple(Profile::srgb())),
    }
    .ok_or_else(|| ImageError::UnsupportedFormat("color profile".to_string()))?;
    let (_, focus) = size_and_focus(parsed.size, orientation, exif.as_deref());
    Ok(DecodedImage {
        image,
        look: None,
        metadata: Metadata::new(exif, orientation).with_focus(focus),
        gain_map: None,
    })
}

/// Facts about the photo without decoding its pixels. A missing decoder is reported first, so
/// users find out when they add photos.
pub(crate) fn info(path: &Path) -> Result<PhotoInfo, ImageError> {
    let content = std::fs::read(path)?;
    check_decode(path)?;
    let parsed = container::parse(&content).map_err(|message| damaged(path, message))?;
    let exif = parsed.exif;
    let orientation = Orientation::new(orientation_from_exif(exif.as_deref()).to_exif());
    let (size, focus) = size_and_focus(parsed.size, orientation, exif.as_deref());
    let shot = Metadata::new(exif.clone(), orientation).shot();
    Ok(PhotoInfo {
        size,
        exif: exif.map(ExifInfo::read).unwrap_or_default(),
        shot,
        focus,
        xmp: parsed.xmp.and_then(to_text),
        is_processed: false,
        lens_profile: None,
    })
}

/// Lossless WebP with metadata, for `encode`. The availability check happens before writing.
pub(crate) fn encode(
    image: &RgbaImage,
    icc: Option<&[u8]>,
    exif: Option<&[u8]>,
    xmp: Option<&[u8]>,
) -> Result<Vec<u8>, ffi::FfiError> {
    ffi::encode_lossless(image, icc, exif, xmp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{decode_image, photo_info};

    /// EXIF data that contains only the orientation.
    fn exif_orientation(value: u8) -> Vec<u8> {
        let mut exif = b"II*\0\x08\0\0\0".to_vec();
        exif.extend([1, 0]); // One entry
        exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, value, 0, 0, 0]);
        exif.extend([0, 0, 0, 0]); // No further directory
        exif
    }

    fn photo(name: &str, content: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        (dir, path)
    }

    /// Whether this computer cannot decode WebP photos, so there is nothing to test.
    fn is_missing_decoder() -> bool {
        let result = check_decode(Path::new("a.webp"));
        let is_needed = std::env::var_os("LUMENARK_REQUIRE_WEBP").is_some();
        assert!(!is_needed || result.is_ok(), "{result:?}");
        result.is_err()
    }

    /// Left half red, right half blue, stored sideways with orientation 6.
    #[test]
    fn test_sideways_photo_is_turned_upright() {
        if is_missing_decoder() {
            // The message says what to install.
            let error = check_decode(Path::new("a.webp")).unwrap_err().to_string();
            assert!(error.contains("libwebp"), "{error}");
            return;
        }
        if !status().encode {
            let error = check_encode(Path::new("a.webp")).unwrap_err().to_string();
            assert!(error.contains("libwebpmux"), "{error}");
            return;
        }
        let stored = RgbaImage::from_fn(60, 40, |x, _| {
            image::Rgba(if x < 30 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            })
        });
        let file = encode(&stored, None, Some(&exif_orientation(6)), Some(b"<x/>")).unwrap();
        let (_dir, path) = photo("sideways.webp", &file);

        let info = photo_info(&path).unwrap();
        assert_eq!(info.size, (40, 60));
        assert_eq!(info.xmp.as_deref(), Some("<x/>"));

        let upright = decode_image(&path).unwrap().image.to_rgba8();
        assert_eq!(upright.dimensions(), (40, 60));
        assert_eq!(upright.get_pixel(20, 5), &image::Rgba([255, 0, 0, 255]));
        assert_eq!(upright.get_pixel(20, 55), &image::Rgba([0, 0, 255, 255]));
    }

    /// A lossy file from another application, not one written here.
    #[test]
    fn test_foreign_lossy_file_opens() {
        let content = include_bytes!("test_files/webp-gradient.webp");
        let (_dir, path) = photo("gradient.webp", content);
        if is_missing_decoder() {
            let error = photo_info(&path).unwrap_err().to_string();
            assert!(error.contains("libwebp"), "{error}");
            return;
        }
        assert_eq!(photo_info(&path).unwrap().size, (16, 12));
        let decoded = decode_image(&path).unwrap();
        assert_eq!(decoded.image.dimensions(), (16, 12));
        // The gradient goes from red at the top to blue at the bottom.
        let pixel = decoded.image.to_rgba8();
        assert!(
            pixel.get_pixel(8, 0)[0] > 180,
            "{:?}",
            pixel.get_pixel(8, 0)
        );
        assert!(
            pixel.get_pixel(8, 11)[2] > 180,
            "{:?}",
            pixel.get_pixel(8, 11)
        );
    }

    #[test]
    fn test_missing_provider_is_a_typed_error() {
        let error = map_error(
            Path::new("a.webp"),
            CodecOperation::Open,
            ffi::FfiError::Missing(ffi::DECODE_MISSING),
        );
        let missing = error.missing_codec().unwrap();
        assert_eq!(missing.format, ImageFormat::Webp);
        assert_eq!(missing.operation, CodecOperation::Open);
        assert!(error.to_string().contains("libwebp"));
    }

    #[test]
    fn test_damaged_files_are_errors() {
        let content = include_bytes!("test_files/webp-gradient.webp");
        for length in [8, 20, content.len() - 10] {
            let (_dir, path) = photo("damaged.webp", &content[..length]);
            if !is_missing_decoder() {
                assert!(decode_image(&path).is_err(), "{length}");
            }
        }
    }
}
