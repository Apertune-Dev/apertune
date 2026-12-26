//! Opens standalone JPEG XL photos through the libjxl installed on the system (ADR-048).
//!
//! `jxl-oxide` reads the header, orientation, and metadata boxes; libjxl decodes the pixels.
//! It is not a fallback pixel decoder. Apple ProRAW keeps its own JPEG XL path inside
//! `flashraw` and never comes here. Export is not offered.

mod ffi;

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use image::{DynamicImage, RgbaImage};
use jxl_oxide::{AuxBoxData, JpegReconstructionStatus, JxlImage, PixelFormat};
use lumenark_core::{CodecOperation, ImageFormat, MissingCodec};

use crate::decode::{DecodedImage, PhotoInfo, size_and_focus, to_text};
use crate::error::ImageError;
use crate::linear_image::LinearImage;
use crate::metadata::{ExifInfo, Metadata, Orientation};
use crate::profile::FileProfile;

pub(crate) use ffi::{DECODE_MISSING, rescan, status};

/// What the header says, without decoding pixels.
struct Header {
    /// Stored width and height, before orientation.
    size: (u32, u32),
    /// EXIF-style orientation from the codestream, which counts for JPEG XL, not the EXIF box.
    orientation: u8,
    /// Channels per pixel that libjxl must output: 1, 2, 3, or 4.
    channels: u32,
    /// Whether the alpha channel is premultiplied.
    associated_alpha: bool,
    /// TIFF payload of the EXIF box.
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
}

/// The content counts, not the name. Both the raw codestream and the container are recognized.
pub(crate) fn is_jxl(path: &Path) -> std::io::Result<bool> {
    let mut start = Vec::new();
    File::open(path)?.take(12).read_to_end(&mut start)?;
    Ok(is_jxl_bytes(&start))
}

fn is_jxl_bytes(start: &[u8]) -> bool {
    // Raw codestream signature.
    if start.starts_with(&[0xff, 0x0a]) {
        return true;
    }
    // Container signature box: 12 bytes, "JXL ", then 0x0d 0x0a 0x87 0x0a.
    start.len() >= 12
        && start[..4] == [0, 0, 0, 12]
        && &start[4..8] == b"JXL "
        && start[8..12] == [0x0d, 0x0a, 0x87, 0x0a]
}

fn map_error(path: &Path, error: ffi::FfiError) -> ImageError {
    match error {
        ffi::FfiError::Missing(hint) => ImageError::missing_codec_at(
            path,
            MissingCodec::new(ImageFormat::Jxl, CodecOperation::Open, "libjxl", hint),
        ),
        ffi::FfiError::Failure(message) => ImageError::Codec {
            path: path.to_path_buf(),
            format: ImageFormat::Jxl,
            operation: CodecOperation::Open,
            message,
        },
    }
}

fn damaged(path: &Path, message: impl Into<String>) -> ImageError {
    ImageError::Codec {
        path: path.to_path_buf(),
        format: ImageFormat::Jxl,
        operation: CodecOperation::Open,
        message: message.into(),
    }
}

/// Whether this computer can open JPEG XL photos.
pub(crate) fn check_decode(path: &Path) -> Result<(), ImageError> {
    ffi::check_decode().map_err(|error| map_error(path, error))
}

fn header(content: &[u8]) -> Result<Header, String> {
    let image = JxlImage::builder()
        .read(Cursor::new(content))
        .map_err(|error| format!("the JPEG XL header is damaged: {error}"))?;
    let header = image.image_header();
    let metadata = &header.metadata;
    if metadata.animation.is_some() {
        return Err("animated JPEG XL is not supported; only the still image formats are".into());
    }
    if image.jpeg_reconstruction_status() == JpegReconstructionStatus::Available {
        return Err("JPEG XL files that reconstruct an original JPEG are not supported".into());
    }
    // Alpha is the only extra channel that is presented. Spot colors, CMYK, depth, and other
    // channels are rejected rather than partially presented as supported.
    if metadata.ec_info.iter().any(|channel| !channel.is_alpha()) {
        return Err("JPEG XL spot colors, CMYK, and other extra channels are not supported".into());
    }
    let channels = match image.pixel_format() {
        PixelFormat::Gray => 1,
        PixelFormat::Graya => 2,
        PixelFormat::Rgb => 3,
        PixelFormat::Rgba => 4,
        PixelFormat::Cmyk | PixelFormat::Cmyka => {
            return Err("CMYK JPEG XL is not supported".into());
        }
    };
    let associated_alpha = metadata
        .ec_info
        .iter()
        .any(|channel| channel.alpha_associated() == Some(true));
    // Damaged metadata must not prevent opening the photo, like with the other formats.
    let exif = match image.aux_boxes().first_exif() {
        Ok(AuxBoxData::Data(raw)) => {
            let offset = raw.tiff_header_offset() as usize;
            raw.payload().get(offset..).map(<[u8]>::to_vec)
        }
        _ => None,
    };
    let xmp = match image.aux_boxes().first_xml() {
        AuxBoxData::Data(bytes) => Some(bytes.to_vec()),
        _ => None,
    };
    let orientation = u8::try_from(metadata.orientation).unwrap_or(1);
    Ok(Header {
        size: (header.size.width, header.size.height),
        orientation,
        channels,
        associated_alpha,
        exif,
        xmp,
    })
}

/// Turn the channels that libjxl returned into RGBA, removing premultiplied alpha.
fn expand(
    pixels: &[u8],
    (width, height): (u32, u32),
    channels: u32,
    associated_alpha: bool,
) -> Option<RgbaImage> {
    let count = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(channels as usize)?;
    if pixels.len() != count {
        return None;
    }
    let unpremultiply = |color: u8, alpha: u8| -> u8 {
        if !associated_alpha || alpha == 0 || alpha == 255 {
            return color;
        }
        (u16::from(color) * 255 / u16::from(alpha)).min(255) as u8
    };
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for pixel in pixels.chunks_exact(channels as usize) {
        match channels {
            1 => rgba.extend([pixel[0], pixel[0], pixel[0], 255]),
            2 => {
                let gray = unpremultiply(pixel[0], pixel[1]);
                rgba.extend([gray, gray, gray, pixel[1]]);
            }
            3 => rgba.extend([pixel[0], pixel[1], pixel[2], 255]),
            4 => rgba.extend([
                unpremultiply(pixel[0], pixel[3]),
                unpremultiply(pixel[1], pixel[3]),
                unpremultiply(pixel[2], pixel[3]),
                pixel[3],
            ]),
            _ => return None,
        }
    }
    RgbaImage::from_raw(width, height, rgba)
}

pub(crate) fn decode(path: &Path) -> Result<DecodedImage, ImageError> {
    let content = std::fs::read(path)?;
    check_decode(path)?;
    let header = header(&content).map_err(|message| damaged(path, message))?;
    // Orientation is retained by libjxl and applied here, exactly once.
    let decoded = ffi::decode(&content, header.channels).map_err(|error| map_error(path, error))?;
    let rgba = expand(
        &decoded.pixels,
        header.size,
        header.channels,
        header.associated_alpha,
    )
    .ok_or_else(|| damaged(path, "libjxl returned an unexpected image size"))?;
    let turn = image::metadata::Orientation::from_exif(header.orientation)
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let orientation = Orientation::new(header.orientation);
    let mut img = DynamicImage::ImageRgba8(rgba);
    img.apply_orientation(turn);
    // The profile must describe the actual output; guessing colors is worse than failing.
    let profile = FileProfile::parse(&decoded.icc).ok_or_else(|| {
        damaged(
            path,
            "the color profile of the JPEG XL output is not supported",
        )
    })?;
    let image = LinearImage::from_file(img, &profile).ok_or_else(|| {
        damaged(
            path,
            "the color profile of the JPEG XL output is not usable",
        )
    })?;
    let (_, focus) = size_and_focus(header.size, orientation, header.exif.as_deref());
    Ok(DecodedImage {
        image,
        look: None,
        metadata: Metadata::new(header.exif, orientation).with_focus(focus),
        gain_map: None,
    })
}

/// Facts about the photo without decoding its pixels. A missing decoder is reported first, so
/// users find out when they add photos.
pub(crate) fn info(path: &Path) -> Result<PhotoInfo, ImageError> {
    let content = std::fs::read(path)?;
    check_decode(path)?;
    let header = header(&content).map_err(|message| damaged(path, message))?;
    let orientation = Orientation::new(header.orientation);
    let (size, focus) = size_and_focus(header.size, orientation, header.exif.as_deref());
    let shot = Metadata::new(header.exif.clone(), orientation).shot();
    Ok(PhotoInfo {
        size,
        exif: header.exif.map(ExifInfo::read).unwrap_or_default(),
        shot,
        focus,
        xmp: header.xmp.and_then(to_text),
        is_processed: false,
        lens_profile: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{decode_image, photo_info};

    const RGB: &[u8] = include_bytes!("test_files/jxl-rgb.jxl");
    const GRAY: &[u8] = include_bytes!("test_files/jxl-gray.jxl");
    const ALPHA: &[u8] = include_bytes!("test_files/jxl-alpha.jxl");
    const ORIENT: &[u8] = include_bytes!("test_files/jxl-orient.jxl");
    const ANIM: &[u8] = include_bytes!("test_files/jxl-anim.jxl");

    fn photo(name: &str, content: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        (dir, path)
    }

    fn boxed(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let mut result = Vec::new();
        result.extend((content.len() as u32 + 8).to_be_bytes());
        result.extend(kind);
        result.extend(content);
        result
    }

    /// Wrap a raw codestream in a container with EXIF and XMP boxes, like a camera app writes.
    fn container_with_metadata(codestream: &[u8], tiff: &[u8], xmp: &[u8]) -> Vec<u8> {
        let mut file = vec![0, 0, 0, 12, b'J', b'X', b'L', b' ', 0x0d, 0x0a, 0x87, 0x0a];
        let mut ftyp = b"jxl ".to_vec();
        ftyp.extend([0, 0, 0, 0]);
        ftyp.extend(b"jxl ");
        file.extend(boxed(b"ftyp", &ftyp));
        file.extend(boxed(b"jxlc", codestream));
        let mut exif = 0_u32.to_be_bytes().to_vec();
        exif.extend(tiff);
        file.extend(boxed(b"Exif", &exif));
        file.extend(boxed(b"xml ", xmp));
        file
    }

    /// EXIF data that contains only the camera make.
    fn exif_make() -> Vec<u8> {
        let mut exif = b"II*\0\x08\0\0\0".to_vec();
        exif.extend([1, 0]); // One entry
        exif.extend([0x10, 0x01, 2, 0, 6, 0, 0, 0, 0x1a, 0, 0, 0]); // Make, 6 bytes at 0x1a
        exif.extend([0, 0, 0, 0]); // No further directory
        exif.extend(b"Lumen\0");
        exif
    }

    /// Whether this computer cannot decode JPEG XL photos, so there is nothing to test.
    fn is_missing_decoder() -> bool {
        let result = check_decode(Path::new("a.jxl"));
        let is_needed = std::env::var_os("LUMENARK_REQUIRE_JXL").is_some();
        assert!(!is_needed || result.is_ok(), "{result:?}");
        result.is_err()
    }

    #[test]
    fn test_signatures_are_recognized() {
        assert!(is_jxl_bytes(RGB));
        assert!(is_jxl_bytes(&container_with_metadata(
            RGB, b"II*\0", b"<x/>"
        )));
        assert!(!is_jxl_bytes(b"\x89PNG\r\n\x1a\n"));
        assert!(!is_jxl_bytes(b"RIFF"));
    }

    #[test]
    fn test_still_image_opens() {
        let (_dir, path) = photo("rgb.jxl", RGB);
        if is_missing_decoder() {
            let message = photo_info(&path).unwrap_err().to_string();
            assert!(message.contains("libjxl"), "{message}");
            return;
        }
        assert_eq!(photo_info(&path).unwrap().size, (60, 40));
        let decoded = decode_image(&path).unwrap();
        assert_eq!(decoded.image.dimensions(), (60, 40));
        // The gradient goes from red at the top to blue at the bottom.
        let pixels = decoded.image.to_rgba8();
        let (top, bottom) = (pixels.get_pixel(30, 0), pixels.get_pixel(30, 39));
        assert!(top[0] > 150 && top[0] > top[2], "top: {top:?}");
        assert!(
            bottom[2] > 150 && bottom[2] > bottom[0],
            "bottom: {bottom:?}"
        );
    }

    #[test]
    fn test_orientation_is_applied_exactly_once() {
        let (_dir, path) = photo("orient.jxl", ORIENT);
        if is_missing_decoder() {
            return;
        }
        // The stored photo is 60x40 with orientation 6, so the upright photo is 40x60.
        assert_eq!(photo_info(&path).unwrap().size, (40, 60));
        let decoded = decode_image(&path).unwrap();
        assert_eq!(decoded.image.dimensions(), (40, 60));
        // Turning the stored photo clockwise puts the blue bottom on the left.
        let pixels = decoded.image.to_rgba8();
        let (left, right) = (pixels.get_pixel(0, 30), pixels.get_pixel(39, 30));
        assert!(left[2] > 150 && left[2] > left[0], "left: {left:?}");
        assert!(right[0] > 150 && right[0] > right[2], "right: {right:?}");
    }

    #[test]
    fn test_grayscale_and_alpha_open() {
        for (name, content) in [("gray", GRAY), ("alpha", ALPHA)] {
            let (_dir, path) = photo("a.jxl", content);
            if is_missing_decoder() {
                return;
            }
            let decoded = decode_image(&path).unwrap();
            assert_eq!(decoded.image.dimensions(), (60, 40), "{name}");
            let pixels = decoded.image.to_rgba8();
            let pixel = pixels.get_pixel(30, 20);
            if name == "gray" {
                assert_eq!(pixel[0], pixel[1], "{name}: {pixel:?}");
                assert_eq!(pixel[1], pixel[2], "{name}: {pixel:?}");
                assert_eq!(pixel[3], 255, "{name}: {pixel:?}");
            } else {
                // Half transparent, not premultiplied into the colors.
                assert!(pixel[3] > 90 && pixel[3] < 170, "{name}: {pixel:?}");
            }
        }
    }

    #[test]
    fn test_exif_and_xmp_boxes_are_read() {
        let content = container_with_metadata(RGB, &exif_make(), b"<xmp>test</xmp>");
        let (_dir, path) = photo("metadata.jxl", &content);
        if is_missing_decoder() {
            return;
        }
        let info = photo_info(&path).unwrap();
        assert_eq!(info.size, (60, 40));
        assert_eq!(info.exif.camera.as_deref(), Some("Lumen"));
        assert_eq!(info.xmp.as_deref(), Some("<xmp>test</xmp>"));
        let decoded = decode_image(&path).unwrap();
        assert_eq!(decoded.metadata.exif().as_deref(), Some(&exif_make()[..]));
    }

    #[test]
    fn test_unsupported_variants_are_rejected() {
        let (_dir, path) = photo("anim.jxl", ANIM);
        // Animation is rejected even when the decoder is installed.
        let error = photo_info(&path).unwrap_err().to_string();
        assert!(error.contains("animated"), "{error}");
        assert!(decode_image(&path).is_err());
    }

    #[test]
    fn test_damaged_files_are_errors() {
        for length in [2, 20, RGB.len() - 10] {
            let (_dir, path) = photo("damaged.jxl", &RGB[..length]);
            assert!(decode_image(&path).is_err(), "{length}");
        }
    }

    #[test]
    fn test_missing_provider_is_a_typed_error() {
        let error = map_error(
            Path::new("a.jxl"),
            ffi::FfiError::Missing(ffi::DECODE_MISSING),
        );
        let missing = error.missing_codec().unwrap();
        assert_eq!(missing.format, ImageFormat::Jxl);
        assert_eq!(missing.operation, CodecOperation::Open);
        assert!(error.to_string().contains("libjxl"));
    }

    #[test]
    fn test_expand_channels_and_premultiplied_alpha() {
        // One gray pixel and one gray+alpha pixel.
        let gray = expand(&[7, 9], (2, 1), 1, false).unwrap();
        assert_eq!(gray.get_pixel(0, 0), &image::Rgba([7, 7, 7, 255]));
        let gray_alpha = expand(&[200, 128], (1, 1), 2, false).unwrap();
        assert_eq!(
            gray_alpha.get_pixel(0, 0),
            &image::Rgba([200, 200, 200, 128])
        );
        // Premultiplied color is restored: 100 * 255 / 128 is about 199.
        let associated = expand(&[100, 100, 100, 128], (1, 1), 4, true).unwrap();
        let pixel = associated.get_pixel(0, 0);
        assert!((190..=210).contains(&pixel[0]), "{pixel:?}");
        assert_eq!(pixel[3], 128);
        // A buffer of the wrong size is refused.
        assert!(expand(&[1, 2, 3], (2, 2), 3, false).is_none());
    }
}
