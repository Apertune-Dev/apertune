//! Opens HEIC and AVIF photos (ADR-040).

use std::fs::File;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use lumenark_core::{CodecOperation, ImageFormat, MissingCodec};
use lumenark_heif::{Cicp, HeifError, HeifPhoto, check_avif_decoder, check_heic_decoder};

use crate::decode::{DecodedImage, PhotoInfo, size_and_focus, to_text};
use crate::error::ImageError;
use crate::gain_map::GainMap;
use crate::hdr::HighRange;
use crate::linear_image::LinearImage;
use crate::metadata::{ExifInfo, Metadata, Orientation};
use crate::profile::{FileProfile, Profile};

/// The content counts, not the name.
pub(crate) fn is_heif(path: &Path) -> std::io::Result<bool> {
    let mut start = Vec::new();
    File::open(path)?.take(256).read_to_end(&mut start)?;
    Ok(lumenark_heif::is_heif(&start))
}

/// Colors of the photo: its profile, and its curve if light can be brighter than white.
struct Colors {
    profile: Option<FileProfile>,
    range: Option<HighRange>,
}

impl Colors {
    fn new(icc: Option<&[u8]>, cicp: Option<Cicp>) -> Self {
        // Profiles can contain the codes, which are exact.
        let codes = icc.and_then(FileProfile::cicp).or(cicp);
        let own = icc.and_then(FileProfile::parse);
        // A profile has priority over other codes.
        let is_exact = own.is_none() || icc.and_then(FileProfile::cicp).is_some();
        let range = codes.filter(|_| is_exact).and_then(HighRange::of);
        let profile = match range {
            Some(_) => codes.and_then(FileProfile::from_cicp),
            None => own.or_else(|| FileProfile::from_cicp(codes?)),
        };
        Self { profile, range }
    }
}

pub(crate) fn decode(path: &Path, with_gain_map: bool) -> Result<DecodedImage, ImageError> {
    with_file(path, |file| {
        let decoded = file.decode()?;
        let mut image = decoded.image;
        let size = (image.width(), image.height());
        let orientation = file.orientation();
        if let Some(turn) = image::metadata::Orientation::from_exif(orientation) {
            image.apply_orientation(turn);
        }
        let icc = file.icc();
        let Colors { profile, range } = Colors::new(icc.as_deref(), decoded.cicp);
        let image = match (&profile, range) {
            (Some(FileProfile::Simple(profile)), Some(range)) => {
                Some(range.decode(image, &profile.to_linear))
            }
            (Some(profile), _) => LinearImage::from_file(image, profile),
            (None, _) => LinearImage::from_file(image, &FileProfile::Simple(Profile::srgb())),
        };
        let image = image.ok_or_else(|| HeifError::Unsupported("color profile".to_string()))?;

        let exif = file.exif();
        // Light that is already bright needs no map.
        let gain_map = if with_gain_map && range.is_none() {
            GainMap::read_heif(file, exif.as_deref(), &image, profile.as_ref())
        } else {
            None
        };
        let orientation = Orientation::new(orientation);
        let (_, focus) = size_and_focus(size, orientation, exif.as_deref());
        Ok(DecodedImage {
            image,
            look: None,
            metadata: Metadata::new(exif, orientation).with_focus(focus),
            gain_map,
        })
    })
}

/// Fails if the photo could not be decoded because the decoder is missing. That way, users find
/// out when they add photos, and not later.
pub(crate) fn info(path: &Path) -> Result<PhotoInfo, ImageError> {
    with_file(path, |file| {
        if file.is_heic() {
            check_heic_decoder()?;
        } else if file.is_avif() {
            check_avif_decoder()?;
        }
        let exif = file.exif();
        let orientation = Orientation::new(file.orientation());
        let size = file.size().ok_or(HeifError::Damaged)?;
        let (size, focus) = size_and_focus(size, orientation, exif.as_deref());
        let shot = Metadata::new(exif.clone(), orientation).shot();
        Ok(PhotoInfo {
            size,
            exif: exif.map(ExifInfo::read).unwrap_or_default(),
            shot,
            focus,
            xmp: file.xmp().and_then(to_text),
            is_processed: false,
            lens_profile: None,
        })
    })
}

/// Errors in a decoder must not affect other photos, so a panic counts as a damaged file.
fn with_file<T>(
    path: &Path,
    read: impl FnOnce(&HeifPhoto) -> Result<T, HeifError>,
) -> Result<T, ImageError> {
    let content = std::fs::read(path)?;
    let result = catch_unwind(AssertUnwindSafe(|| read(&HeifPhoto::open(&content)?)));
    result
        .unwrap_or_else(|_| Err(HeifError::Decoder("the decoder failed".to_string())))
        .map_err(|source| match source {
            HeifError::MissingDecoder(hint) => ImageError::missing_codec_at(
                path,
                MissingCodec::new(
                    ImageFormat::Heic,
                    CodecOperation::Open,
                    "the system HEIC decoder",
                    hint,
                ),
            ),
            HeifError::MissingAv1Decoder(hint) => ImageError::missing_codec_at(
                path,
                MissingCodec::new(
                    ImageFormat::Avif,
                    CodecOperation::Open,
                    "libheif with an AV1 decoder",
                    hint,
                ),
            ),
            source => ImageError::Heif {
                path: path.to_path_buf(),
                source,
            },
        })
}

#[cfg(test)]
mod tests {
    use half::f16;
    use lumenark_core::ColorSpace;

    use super::*;
    use crate::color::multiply;
    use crate::decode::{decode_image, photo_info};
    use crate::encode::{BitDepth, EncodeOptions, encode_hdr_image, encode_image};
    use crate::output_color::OutputColor;

    /// Like a photo of an iPhone: made of two tiles, red and blue, of which the second one is
    /// partly hidden. Turned to the right, with colors in Display P3. The gain map makes the
    /// second half four times brighter.
    const PHONE: &[u8] = include_bytes!("test_files/phone.heic");

    fn photo(name: &str, content: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        (dir, path)
    }

    /// Whether this computer cannot decode HEIC photos, so there is nothing to test.
    fn is_missing_decoder() -> bool {
        let result = check_heic_decoder();
        let is_needed = std::env::var_os("LUMENARK_REQUIRE_HEIC").is_some();
        assert!(!is_needed || result.is_ok(), "{result:?}");
        result.is_err()
    }

    #[test]
    fn test_heic_photos_of_phones() {
        let (_dir, path) = photo("a.HEIC", PHONE);
        if is_missing_decoder() {
            // The message says what to install.
            let message = photo_info(&path).unwrap_err().to_string();
            assert!(message.contains("HEIC photos"), "{message}");
            return;
        }
        let info = photo_info(&path).unwrap();
        // The orientation is in the file twice, but must only be applied once.
        assert_eq!(info.size, (64, 120));
        assert_eq!(info.exif.camera.as_deref(), Some("iPhone"));
        assert!(info.xmp.unwrap().contains("Rating=\"4\""));

        let decoded = decode_image(&path).unwrap();
        assert_eq!(decoded.image.dimensions(), (64, 120));
        let FileProfile::Simple(p3) = FileProfile::from_cicp(Cicp {
            primaries: 12,
            transfer: 13,
        })
        .unwrap() else {
            panic!("not a simple profile");
        };
        for (y, numbers) in [(20, [200, 60, 40]), (100, [40, 90, 200])] {
            let light = numbers.map(|n: u8| crate::color::decode(f32::from(n) / 255.0));
            let expected = multiply(&p3.to_linear, light);
            let actual = decoded.image.get(30, y);
            for i in 0..3 {
                let difference = (actual[i] - expected[i]).abs();
                assert!(difference < 0.02, "{y}: {actual:?}, {expected:?}");
            }
        }

        let map = decoded.gain_map.unwrap();
        assert_eq!(map.stops(), 2.0);
        assert_eq!(map.factors.dimensions(), (32, 64));
        assert!((map.factors.get(16, 10)[0] - 1.0).abs() < 0.05);
        assert!((map.factors.get(16, 54)[0] - 4.0).abs() < 0.05);
    }

    /// Smooth colors that get brighter than white on the right.
    fn bright() -> LinearImage {
        let mut image = LinearImage::new(96, 64);
        image.for_each_row(|y, row, _: &mut ()| {
            for (x, pixel) in (0..).zip(row) {
                let light = 3.0 * (x as f32 / 96.0).powi(2);
                let color = [light, light * 0.6, light * (y as f32 / 64.0), 1.0];
                *pixel = color.map(f16::from_f32);
            }
        });
        image
    }

    fn options(color_space: ColorSpace, is_hdr: bool) -> EncodeOptions {
        EncodeOptions {
            color: OutputColor::Standard(color_space),
            jpeg_quality: 98,
            bit_depth: BitDepth::Eight,
            is_hdr,
        }
    }

    /// Compare colors up to `highest`, which the file can contain.
    fn assert_same(actual: &LinearImage, expected: &LinearImage, highest: f32) {
        assert_eq!(actual.dimensions(), expected.dimensions());
        for (x, y) in [(10, 5), (40, 20), (50, 50), (90, 60)] {
            let (actual, expected) = (actual.get(x, y), expected.get(x, y));
            if expected.iter().any(|value| *value > highest) {
                assert!(actual[0] > highest * 0.95);
                continue;
            }
            for i in 0..4 {
                let is_close = (actual[i] - expected[i]).abs() < 0.05 * expected[i].max(0.3);
                assert!(is_close, "{x} {y} {i}: {}, {}", actual[i], expected[i]);
            }
        }
    }

    #[test]
    fn test_own_avif_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.avif");
        let metadata = Metadata::default();
        for color_space in [ColorSpace::Srgb, ColorSpace::DisplayP3] {
            encode_image(&bright(), &metadata, &path, options(color_space, false)).unwrap();
            assert_eq!(photo_info(&path).unwrap().size, (96, 64));
            let decoded = decode_image(&path).unwrap();
            assert_same(&decoded.image, &bright(), 1.0);
            assert!(decoded.gain_map.is_none());
        }
        // Light above white is in the photo itself.
        let options = options(ColorSpace::Srgb, true);
        encode_hdr_image(None, &bright(), &metadata, &path, options).unwrap();
        let decoded = decode_image(&path).unwrap();
        assert_same(&decoded.image, &bright(), 100.0);
    }

    #[test]
    fn test_codes_for_colors() {
        let profile = |primaries, transfer| {
            FileProfile::from_cicp(Cicp {
                primaries,
                transfer,
            })
        };
        let light = |primaries, transfer, numbers| match profile(primaries, transfer) {
            Some(FileProfile::Simple(profile)) => profile.light(numbers),
            _ => panic!("no profile"),
        };
        let numbers = [0.8, 0.5, 0.2, 1.0];
        for (primaries, space) in [
            (1, ColorSpace::Srgb),
            // Unknown.
            (2, ColorSpace::Srgb),
            (12, ColorSpace::DisplayP3),
        ] {
            let expected = Profile::of(space).light(numbers);
            // Those of videos count as sRGB.
            for transfer in [1, 2, 13] {
                let actual = light(primaries, transfer, numbers);
                for i in 0..3 {
                    assert!((actual[i] - expected[i]).abs() < 0.002, "{primaries}");
                }
            }
        }
        assert!(profile(1, 99).is_none() && profile(99, 13).is_none());
    }

    #[test]
    fn test_damaged_files_are_errors() {
        for length in [40, 300, PHONE.len() - 900] {
            let (_dir, path) = photo("a.heic", &PHONE[..length]);
            assert!(decode_image(&path).is_err(), "{length}");
        }
    }
}
