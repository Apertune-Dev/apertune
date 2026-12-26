//! Image decoding from file.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};
use lumenark_core::{CameraProfile, FocusInfo, ImageFormat, LensProfile};
use tracing::debug;

use crate::error::ImageError;
use crate::focus::read_focus;
use crate::gain_map::GainMap;
use crate::heif;
use crate::jxl;
use crate::lens::Shot;
use crate::linear_image::LinearImage;
use crate::look::Look;
use crate::metadata::{ExifInfo, Metadata, read_exif, tiff_profile, tiff_xmp};
use crate::profile::{FileProfile, Profile};
use crate::raw::{decode_raw, decode_raw_strict, raw_info};
use crate::webp;

/// A decoded image file.
#[derive(Debug)]
pub struct DecodedImage {
    pub image: LinearImage,
    /// Brightness and contrast for display. Only RAW photos have it.
    pub look: Option<Look>,
    pub metadata: Metadata,
    /// Brighter highlights for a high dynamic range. Only some JPEG, HEIC, and AVIF files have
    /// them.
    pub gain_map: Option<GainMap>,
}

/// Decode an image file to linear light.
///
/// JPEG, PNG, TIFF, HEIC, AVIF, and RAW files are supported. The image is turned upright if the camera stored
/// it sideways.
pub fn decode_image(path: &Path) -> Result<DecodedImage, ImageError> {
    if is_raw(path) {
        return decode_raw(path, false);
    }
    decode_file(path, true)
}

/// `with_gain_map` can be left out for what never gets brighter than white.
fn decode_file(path: &Path, with_gain_map: bool) -> Result<DecodedImage, ImageError> {
    if is_video(path) {
        return Err(ImageError::Video(path.to_path_buf()));
    }
    debug!(path = %path.display(), "Decoding image");
    if heif::is_heif(path)? {
        return heif::decode(path, with_gain_map);
    }
    if webp::is_webp(path)? {
        return webp::decode(path);
    }
    if jxl::is_jxl(path)? {
        return jxl::decode(path);
    }
    let decode_error = |source| ImageError::Decode {
        path: path.to_path_buf(),
        source,
    };

    let mut decoder = open_decoder(path)?;
    let orientation = read_orientation(&mut decoder);
    let exif = read_exif(&mut decoder, path);
    let camera_orientation = crate::metadata::Orientation::new(orientation.to_exif());
    let (_, focus) = size_and_focus(decoder.dimensions(), camera_orientation, exif.as_deref());
    let file = if with_gain_map && is_jpeg(path)? {
        std::fs::read(path)?
    } else {
        Vec::new()
    };
    let map_exif = exif.clone().filter(|_| !file.is_empty());
    let metadata = Metadata::new(exif, camera_orientation).with_focus(focus);
    let profile = read_profile(&mut decoder, path);
    let mut img = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    img.apply_orientation(orientation);

    let image = match &profile {
        Some(profile) => LinearImage::from_file(img, profile),
        None => LinearImage::from_file(img, &FileProfile::Simple(Profile::srgb())),
    }
    .ok_or_else(|| ImageError::UnsupportedFormat("color profile".to_string()))?;
    debug!(
        width = image.width(),
        height = image.height(),
        "Image decoded"
    );
    let turn = |map: &mut DynamicImage| map.apply_orientation(orientation);
    let gain_map = GainMap::read(&file, map_exif.as_deref(), &image, profile.as_ref(), turn);

    Ok(DecodedImage {
        image,
        look: None,
        metadata,
        gain_map,
    })
}

/// Decode without silently substituting a RAW preview or omitting profile development.
/// Non-RAW files have no preview fallback and use [`decode_image`]. Only the Linear RAW
/// profile can use the default development when the decoder supplies no look; every other
/// profile needs that look and fails here instead of rendering an incomplete image.
pub fn decode_image_strict(
    path: &Path,
    profile: &CameraProfile,
) -> Result<DecodedImage, ImageError> {
    if !is_raw(path) {
        return decode_image(path);
    }
    let decoded = decode_raw_strict(path)?;
    require_raw_development(profile, decoded.look.as_ref())?;
    Ok(decoded)
}

fn require_raw_development(profile: &CameraProfile, look: Option<&Look>) -> Result<(), ImageError> {
    if look.is_none() && *profile != CameraProfile::Linear {
        return Err(ImageError::LookFile {
            name: profile.name().to_string(),
            message:
                "the RAW decoder did not provide the development look required by this profile"
                    .to_string(),
        });
    }
    Ok(())
}

/// Decode an image file for a small view of it. This is faster than [`decode_image`],
/// but the result can have half the size, and has no gain map.
pub fn decode_reduced(path: &Path) -> Result<DecodedImage, ImageError> {
    if is_raw(path) {
        decode_raw(path, true)
    } else {
        decode_file(path, false)
    }
}

/// The content counts, like for the decoder.
fn is_jpeg(path: &Path) -> std::io::Result<bool> {
    let mut start = Vec::new();
    File::open(path)?.take(3).read_to_end(&mut start)?;
    Ok(start == [0xff, 0xd8, 0xff])
}

/// Many RAW files look like TIFF files, so their content does not tell the format.
fn is_raw(path: &Path) -> bool {
    format_of(path).is_some_and(|format| format.is_raw())
}

fn is_video(path: &Path) -> bool {
    format_of(path).is_some_and(|format| format.is_video())
}

fn format_of(path: &Path) -> Option<ImageFormat> {
    ImageFormat::from_extension(path.extension()?.to_str()?)
}

/// Facts about an image file that can be read without decoding the pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct PhotoInfo {
    /// Width and height of the upright image. 0 for a video if it is not known.
    pub size: (u32, u32),
    /// Capture time and other metadata stored by the camera, in its time zone.
    pub exif: ExifInfo,
    /// Camera, lens, and exposure metadata stored by the camera.
    pub shot: Shot,
    /// Where the camera focused.
    pub focus: FocusInfo,
    /// XMP inside of the file.
    pub xmp: Option<String>,
    /// Whether this is a RAW photo whose noise the camera or another app already reduced, like
    /// Apple ProRAW. It contains finished colors for each pixel.
    pub is_processed: bool,
    /// How to correct the lens, if a RAW photo contains it.
    pub lens_profile: Option<LensProfile>,
}

/// Read size and metadata of a photo or video. This is much faster than decoding the image.
pub fn photo_info(path: &Path) -> Result<PhotoInfo, ImageError> {
    if is_raw(path) {
        return raw_info(path);
    }
    if is_video(path) {
        return crate::video::info(path);
    }
    if heif::is_heif(path)? {
        return heif::info(path);
    }
    if webp::is_webp(path)? {
        return webp::info(path);
    }
    if jxl::is_jxl(path)? {
        return jxl::info(path);
    }
    let mut decoder = open_decoder(path)?;
    let exif = read_exif(&mut decoder, path);
    let orientation = crate::metadata::Orientation::new(read_orientation(&mut decoder).to_exif());
    let (size, focus) = size_and_focus(decoder.dimensions(), orientation, exif.as_deref());
    let shot = Metadata::new(exif.clone(), orientation).shot();
    Ok(PhotoInfo {
        size,
        exif: exif.map(ExifInfo::read).unwrap_or_default(),
        shot,
        focus,
        xmp: decoder
            .xmp_metadata()
            .ok()
            .flatten()
            .or_else(|| tiff_xmp(path))
            .and_then(to_text),
        is_processed: false,
        lens_profile: None,
    })
}

/// The size of the upright photo, and where the camera focused.
pub(crate) fn size_and_focus(
    (width, height): (u32, u32),
    orientation: crate::metadata::Orientation,
    exif: Option<&[u8]>,
) -> ((u32, u32), FocusInfo) {
    let focus = read_focus(exif.unwrap_or_default(), orientation, [width, height]);
    let size = if orientation.keeps_sides() {
        (width, height)
    } else {
        (height, width)
    };
    (size, focus)
}

/// Files can fill unused space with zeros.
pub(crate) fn to_text(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(bytes).ok()?;
    Some(text.trim_end_matches('\0').to_string())
}

/// `None` for sRGB, which is also assumed if the profile is damaged.
fn read_profile(decoder: &mut impl ImageDecoder, path: &Path) -> Option<FileProfile> {
    let profile = decoder.icc_profile().ok().flatten();
    FileProfile::parse(&profile.or_else(|| tiff_profile(path))?)
}

fn open_decoder(path: &Path) -> Result<impl ImageDecoder + use<>, ImageError> {
    let reader: ImageReader<BufReader<File>> = ImageReader::open(path)?.with_guessed_format()?;
    reader.into_decoder().map_err(|source| ImageError::Decode {
        path: path.to_path_buf(),
        source,
    })
}

/// Damaged metadata must not prevent opening the photo, so it counts as upright.
fn read_orientation(decoder: &mut impl ImageDecoder) -> Orientation {
    decoder.orientation().unwrap_or(Orientation::NoTransforms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;
    use std::io::Write;

    /// Create a minimal valid JPEG file for testing.
    fn create_test_jpeg(path: &Path, width: u32, height: u32) {
        // JPEG doesn't support alpha — convert to RGB first
        let rgba = RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255]));
        let rgb = image::DynamicImage::ImageRgba8(rgba).to_rgb8();
        rgb.save(path).unwrap();
    }

    #[test]
    fn test_decode_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.jpg");
        create_test_jpeg(&path, 100, 80);

        let img = decode_image(&path).unwrap().image;
        assert_eq!(img.width(), 100);
        assert_eq!(img.height(), 80);
    }

    #[test]
    fn test_decode_png() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.png");
        let img = RgbaImage::from_pixel(50, 50, image::Rgba([0, 255, 0, 255]));
        img.save(&path).unwrap();

        let decoded = decode_image(&path).unwrap().image;
        assert_eq!(decoded.width(), 50);
        assert_eq!(decoded.height(), 50);
        let strict = decode_image_strict(&path, &CameraProfile::Standard)
            .unwrap()
            .image;
        assert_eq!(strict.dimensions(), (50, 50));
    }

    #[test]
    fn test_strict_raw_development_requires_a_look_except_for_linear() {
        for profile in [
            CameraProfile::Standard,
            CameraProfile::Neutral,
            CameraProfile::Flat,
            CameraProfile::Embedded,
            CameraProfile::File {
                name: "Custom".to_string(),
                file: "missing".to_string(),
            },
        ] {
            assert!(matches!(
                require_raw_development(&profile, None),
                Err(ImageError::LookFile { .. })
            ));
        }
        assert!(require_raw_development(&CameraProfile::Linear, None).is_ok());
    }

    #[test]
    fn test_decode_nonexistent() {
        let result = decode_image(Path::new("/nonexistent/image.jpg"));
        assert!(result.is_err());
    }

    #[test]
    fn test_decode_invalid_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invalid.jpg");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(b"this is not a valid image").unwrap();

        let result = decode_image(&path);
        assert!(result.is_err());
    }

    /// EXIF data that contains only the orientation.
    fn exif_orientation(value: u8) -> Vec<u8> {
        let mut exif = b"II*\0\x08\0\0\0".to_vec();
        exif.extend([1, 0]); // One entry
        exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, value, 0, 0, 0]);
        exif.extend([0, 0, 0, 0]); // No further directory
        exif
    }

    #[test]
    fn test_sideways_photo_is_turned_upright() {
        use image::ImageEncoder;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("portrait.png");
        // Left half red, right half blue.
        let stored = RgbaImage::from_fn(60, 40, |x, _| {
            image::Rgba(if x < 30 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            })
        });
        let mut encoder =
            image::codecs::png::PngEncoder::new(std::fs::File::create(&path).unwrap());
        // 6: turn clockwise by 90 degrees to display.
        encoder.set_exif_metadata(exif_orientation(6)).unwrap();
        stored.write_with_encoder(encoder).unwrap();

        let upright = decode_image(&path).unwrap().image.to_rgba8();
        assert_eq!(upright.dimensions(), (40, 60));
        assert_eq!(photo_info(&path).unwrap().size, (40, 60));
        assert_eq!(upright.get_pixel(20, 5), &image::Rgba([255, 0, 0, 255]));
        assert_eq!(upright.get_pixel(20, 55), &image::Rgba([0, 0, 255, 255]));
    }

    #[test]
    fn test_photo_info() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dimensions.jpg");
        create_test_jpeg(&path, 200, 150);

        let info = photo_info(&path).unwrap();
        assert_eq!(info.size, (200, 150));
        assert_eq!(info.exif.captured_at, None);
    }
}
