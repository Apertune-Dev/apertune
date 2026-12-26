//! Image encoding to file.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Cursor, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use image::codecs::avif::AvifEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::error::EncodingError;
use image::{ImageEncoder, RgbImage, RgbaImage};
use lumenark_core::{ExportColor, ImageFormat};
use tracing::debug;

use crate::embed_xmp;
use crate::error::ImageError;
use crate::hdr_file;
use crate::linear_image::LinearImage;
use crate::metadata::Metadata;
use crate::output_color::{FileEncoder, OutputColor};
use crate::tiff_file;

/// Bits per channel of PNG and TIFF files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BitDepth {
    /// Small files, enough for finished photos.
    Eight,
    /// For editing in another app.
    #[default]
    Sixteen,
}

/// How to write an image file.
#[derive(Debug, Clone)]
pub struct EncodeOptions {
    /// Colors that the file does not contain are clipped.
    pub color: OutputColor,
    /// Quality of JPEG and AVIF files, from 1 to 100.
    pub jpeg_quality: u8,
    /// Bits per channel of PNG and TIFF files. JPEG files always have 8.
    pub bit_depth: BitDepth,
    /// Whether the file should have highlights that are brighter than white. See
    /// [`encode_hdr_image`].
    pub is_hdr: bool,
}

/// Encode an image to a file.
///
/// The format is determined from the file extension. JPEG, PNG, TIFF, WebP
/// (lossless), and AVIF are supported. AVIF has 8 bits here,
/// and 10 with a high dynamic range (see [`encode_hdr_image`]). DNG export is handled separately in
/// `lumenark-services` as a file copy, not an encode. The image is written
/// to a temporary file in the same folder, which replaces `path` only once
/// it is complete. If anything fails, a file that was already at `path`
/// stays as it was.
///
/// # Arguments
/// * `image` - The image to encode
/// * `metadata` - Metadata to store in the file
/// * `path` - Destination file path (extension determines format)
/// * `options` - Colors, quality, and precision
pub fn encode_image(
    image: &LinearImage,
    metadata: &Metadata,
    path: &Path,
    options: EncodeOptions,
) -> Result<(), ImageError> {
    debug!(path = %path.display(), ?options, "Encoding image");

    let format = detect_format(path)?;
    validate_export_format(format, path)?;
    options.color.check_format(format)?;
    write_file(path, |writer| {
        write_image(image, metadata, format, options, writer)
    })?;

    debug!(path = %path.display(), "Image encoded successfully");
    Ok(())
}

/// Whether [`encode_hdr_image`] can write files of this format with these colors.
pub fn supports_hdr(format: ImageFormat, color: &ExportColor) -> bool {
    match format {
        // The light itself, whose color space is always the same.
        ImageFormat::Avif => true,
        // Together with the usual photo.
        ImageFormat::Jpeg => matches!(color, ExportColor::Standard(_)),
        _ => false,
    }
}

/// Encode a photo with a high dynamic range to a file, like [`encode_image`].
///
/// `bright` can contain light that is brighter than white. JPEG files also contain `standard`, the
/// same photo without that, for apps and screens that cannot show more. AVIF files do not need it.
/// The files have no transparency.
pub fn encode_hdr_image(
    standard: Option<&LinearImage>,
    bright: &LinearImage,
    metadata: &Metadata,
    path: &Path,
    options: EncodeOptions,
) -> Result<(), ImageError> {
    let format = detect_format(path)?;
    let quality = options.jpeg_quality;
    match (format, standard, &options.color) {
        (ImageFormat::Avif, ..) => {
            let metadata = metadata.with_color_space(false);
            let file = hdr_file::avif(bright, quality, metadata.exif())
                .map_err(|e| encoding_error(image::ImageFormat::Avif, e));
            write_file(path, |writer| {
                write_with_xmp(file?, &metadata, format, writer)
            })
        }
        (ImageFormat::Jpeg, Some(standard), OutputColor::Standard(color_space)) => {
            let metadata = metadata.with_color_space(options.color.is_srgb());
            let xmp = metadata.xmp();
            let file = standard_jpeg(standard, &metadata, &options).and_then(|file| {
                let images = [standard, bright];
                hdr_file::jpeg(&file, xmp.as_deref(), images, *color_space, quality)
                    .map_err(|e| encoding_error(image::ImageFormat::Jpeg, e))
            });
            write_file(path, |writer| Ok(writer.write_all(&file?)?))
        }
        _ => Err(ImageError::HdrFormat),
    }
}

/// Write a file completely before it replaces the one at `path`.
fn write_file(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<&mut File>) -> image::ImageResult<()>,
) -> Result<(), ImageError> {
    let mut temporary = TemporaryFile::next_to(path)?;
    let mut writer = BufWriter::new(&mut temporary.file);
    write(&mut writer).map_err(|source| ImageError::Encode {
        path: path.to_path_buf(),
        source,
    })?;
    writer.flush()?;
    drop(writer);
    temporary.replace(path)?;
    Ok(())
}

fn validate_export_format(format: ImageFormat, path: &Path) -> Result<(), ImageError> {
    if !format.is_exportable() {
        return Err(ImageError::UnsupportedFormat(format.to_string()));
    }
    // DNG is a RAW container; exporting to DNG means copying the original
    // file, not encoding pixels. This is handled in lumenark-services.
    if format == ImageFormat::Dng {
        return Err(ImageError::UnsupportedFormat(
            "DNG export copies the original file; use export_image_with_policy".to_string(),
        ));
    }
    // A missing system encoder is reported before a temporary file is created.
    if format == ImageFormat::Webp {
        crate::webp::check_encode(path)?;
    }
    Ok(())
}

/// Encode an image into memory without creating a temporary or destination file.
///
/// The explicit format uses the same color conversion, metadata, and codec
/// dispatcher as [`encode_image`]. DNG and non-exportable formats are rejected.
pub fn encode_image_to_memory(
    image: &LinearImage,
    metadata: &Metadata,
    format: ImageFormat,
    options: EncodeOptions,
) -> Result<Vec<u8>, ImageError> {
    validate_export_format(format, Path::new("<memory>"))?;
    options.color.check_format(format)?;
    let mut writer = Cursor::new(Vec::new());
    write_image(image, metadata, format, options, &mut writer)
        .map_err(|source| ImageError::EncodeMemory { source })?;
    Ok(writer.into_inner())
}

fn write_image(
    image: &LinearImage,
    metadata: &Metadata,
    format: ImageFormat,
    options: EncodeOptions,
    writer: &mut (impl Write + Seek),
) -> image::ImageResult<()> {
    let metadata = metadata.with_color_space(options.color.is_srgb());
    let profile = options.color.icc_data();
    let encoder = options.color.encoder();
    match format {
        ImageFormat::Jpeg if options.color.is_cmyk() => {
            let file = cmyk_jpeg(
                &image.encode_file_8(&encoder),
                options.jpeg_quality,
                metadata.jpeg_exif(),
                profile,
            )
            .map_err(|e| encoding_error(image::ImageFormat::Jpeg, e))?;
            write_with_xmp(file, &metadata, format, writer)
        }
        ImageFormat::Jpeg => {
            let file = standard_jpeg(image, &metadata, &options)?;
            write_with_xmp(file, &metadata, format, writer)
        }
        ImageFormat::Webp => {
            // Lossless WebP through the system libraries, like the previous bundled encoder.
            // Availability was checked before writing started.
            let rgba = image.encode_file_8(&encoder);
            let file = crate::webp::encode(
                &rgba,
                profile.as_deref(),
                metadata.exif().as_deref(),
                metadata.xmp().as_deref(),
            )
            .map_err(|e| encoding_error(image::ImageFormat::WebP, e))?;
            Ok(writer.write_all(&file)?)
        }
        ImageFormat::Avif => write_avif(
            image,
            &metadata,
            format,
            options.jpeg_quality,
            &encoder,
            profile,
            writer,
        ),
        ImageFormat::Tiff => tiff_file::write(
            image,
            &encoder,
            options.bit_depth,
            &metadata,
            profile,
            writer,
        )
        .map_err(|e| encoding_error(image::ImageFormat::Tiff, e)),
        _ => {
            let mut file = Vec::new();
            let mut png = PngEncoder::new(&mut file);
            add_metadata(&mut png, metadata.exif(), profile)?;
            match options.bit_depth {
                BitDepth::Eight => image.encode_file_8(&encoder).write_with_encoder(png),
                BitDepth::Sixteen => image.encode_file_16(&encoder).write_with_encoder(png),
            }?;
            write_with_xmp(file, &metadata, format, writer)
        }
    }
}

/// Write AVIF with the system encoder when it can preserve the requested output, and with the
/// existing bundled encoder otherwise. HDR uses `encode_hdr_image` and keeps its direct rav1e path.
fn write_avif(
    image: &LinearImage,
    metadata: &Metadata,
    format: ImageFormat,
    quality: u8,
    encoder: &FileEncoder,
    profile: Option<Vec<u8>>,
    writer: &mut (impl Write + Seek),
) -> image::ImageResult<()> {
    let rgba = image.encode_file_8(encoder);
    let exif = metadata.exif();
    let xmp = metadata.xmp();
    let system = lumenark_heif::libheif::encode_av1_with_metadata(
        &rgba,
        quality,
        lumenark_heif::Av1Metadata {
            exif: exif.as_deref(),
            xmp: xmp.as_deref(),
            icc: profile.as_deref(),
        },
    );
    match system {
        Ok(file) => Ok(writer.write_all(&file)?),
        Err(error) => {
            tracing::info!(%error, "libheif AVIF encoding failed; using the bundled fallback");
            // Speed 4 matches the `cavif` default: a reasonable size/time tradeoff.
            let mut file = Vec::new();
            let mut avif = AvifEncoder::new_with_speed_quality(&mut file, 4, quality);
            if let Some(exif) = exif {
                avif.set_exif_metadata(exif)
                    .map_err(image::ImageError::Unsupported)?;
            }
            rgba.write_with_encoder(avif)?;
            if let Some(profile) = profile {
                file = embed_xmp::profile_into_avif(&file, &profile).ok_or_else(|| {
                    encoding_error(
                        image::ImageFormat::Avif,
                        "the color profile cannot be added",
                    )
                })?;
            }
            write_with_xmp(file, metadata, format, writer)
        }
    }
}

/// A JPEG file with red, green, and blue, without XMP.
fn standard_jpeg(
    image: &LinearImage,
    metadata: &Metadata,
    options: &EncodeOptions,
) -> image::ImageResult<Vec<u8>> {
    let encoder = options.color.encoder();
    // JPEG has no alpha channel.
    let rgb: RgbImage = image::DynamicImage::ImageRgba8(image.encode_file_8(&encoder)).into_rgb8();
    let mut file = Vec::new();
    let mut jpeg = JpegEncoder::new_with_quality(&mut file, options.jpeg_quality);
    add_metadata(&mut jpeg, metadata.jpeg_exif(), options.color.icc_data())?;
    rgb.write_with_encoder(jpeg)?;
    Ok(file)
}

/// A JPEG file with four inks, which the encoder of `image` cannot write.
fn cmyk_jpeg(
    inks: &RgbaImage,
    quality: u8,
    exif: Option<Vec<u8>>,
    profile: Option<Vec<u8>>,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let mut file = Vec::new();
    let mut jpeg = jpeg_encoder::Encoder::new(&mut file, quality);
    if let Some(exif) = exif {
        jpeg.add_exif_metadata(&exif)?;
    }
    if let Some(profile) = profile {
        jpeg.add_icc_profile(&profile)?;
    }
    let (width, height) = (inks.width().try_into()?, inks.height().try_into()?);
    jpeg.encode(inks, width, height, jpeg_encoder::ColorType::Cmyk)?;
    Ok(file)
}

/// Write a finished file and add XMP to it.
fn write_with_xmp(
    file: Vec<u8>,
    metadata: &Metadata,
    format: ImageFormat,
    writer: &mut impl Write,
) -> image::ImageResult<()> {
    let Some(xmp) = metadata.xmp() else {
        return Ok(writer.write_all(&file)?);
    };
    let (result, kind) = match format {
        ImageFormat::Jpeg => (embed_xmp::into_jpeg(&file, &xmp), image::ImageFormat::Jpeg),
        ImageFormat::Avif => (embed_xmp::into_avif(&file, &xmp), image::ImageFormat::Avif),
        _ => (embed_xmp::into_png(&file, &xmp), image::ImageFormat::Png),
    };
    let result = result.ok_or_else(|| {
        let reason = "the metadata is too large for this format, try without edits or keywords";
        encoding_error(kind, reason)
    })?;
    Ok(writer.write_all(&result)?)
}

fn encoding_error(
    format: image::ImageFormat,
    error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
) -> image::ImageError {
    image::ImageError::Encoding(EncodingError::new(format.into(), error))
}

fn add_metadata(
    encoder: &mut impl ImageEncoder,
    exif: Option<Vec<u8>>,
    icc_profile: Option<Vec<u8>>,
) -> image::ImageResult<()> {
    if let Some(exif) = exif {
        encoder
            .set_exif_metadata(exif)
            .map_err(image::ImageError::Unsupported)?;
    }
    if let Some(icc_profile) = icc_profile {
        encoder
            .set_icc_profile(icc_profile)
            .map_err(image::ImageError::Unsupported)?;
    }
    Ok(())
}

/// Copy a file. The destination is replaced once the copy is complete.
pub fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut source = File::open(from)?;
    let mut temporary = TemporaryFile::next_to(to)?;
    std::io::copy(&mut source, &mut temporary.file)?;
    temporary.replace(to)
}

/// A file that is deleted again unless it replaces its destination.
struct TemporaryFile {
    file: File,
    path: PathBuf,
}

impl TemporaryFile {
    /// Create a hidden file in the folder of `destination`, so that it can be
    /// renamed without copying.
    fn next_to(destination: &Path) -> std::io::Result<Self> {
        static COUNTER: AtomicU32 = AtomicU32::new(0);

        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = destination.with_file_name(format!(
            ".lumenark-export-{}-{number}.tmp",
            std::process::id()
        ));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self { file, path })
    }

    /// Finish writing and move the file to `destination`.
    fn replace(self, destination: &Path) -> std::io::Result<()> {
        self.file.sync_all()?;
        std::fs::rename(&self.path, destination)
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        // Fails when the file was already renamed, which is fine.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Detect the image format from a file path extension.
fn detect_format(path: &Path) -> Result<ImageFormat, ImageError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    ImageFormat::from_extension(ext).ok_or_else(|| ImageError::UnsupportedFormat(ext.to_string()))
}

#[cfg(test)]
mod tests {
    use lumenark_core::{ColorSpace, MetadataParts};

    use super::*;
    use crate::output_color::FileEncoder;
    use crate::profile::{Encoder, icc_data};

    #[test]
    fn test_copy_file() {
        let dir = tempfile::tempdir().unwrap();
        let [from, to] = ["a", "b"].map(|name| dir.path().join(name));
        assert!(copy_file(&from, &to).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        std::fs::write(&from, "new").unwrap();
        std::fs::write(&to, "previous").unwrap();
        copy_file(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
    use crate::metadata::ExifInfo;

    fn with_quality(jpeg_quality: u8) -> EncodeOptions {
        EncodeOptions {
            jpeg_quality,
            color: OutputColor::Standard(ColorSpace::Srgb),
            bit_depth: BitDepth::Eight,
            is_hdr: false,
        }
    }
    use crate::linear_image::Rgba16Image;
    use image::Rgba;

    #[test]
    fn test_encode_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.jpg");
        let img = RgbaImage::from_pixel(100, 100, Rgba([255, 0, 0, 255]));
        encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path,
            with_quality(90),
        )
        .unwrap();

        assert!(path.exists());
        // Verify it can be decoded back
        let decoded = image::open(&path).unwrap();
        assert_eq!(decoded.width(), 100);
        assert_eq!(decoded.height(), 100);
    }

    #[test]
    fn test_encode_png() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.png");

        let img = RgbaImage::from_pixel(50, 50, Rgba([0, 255, 0, 128]));
        encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path,
            with_quality(90),
        )
        .unwrap();

        assert!(path.exists());
        let decoded = image::open(&path).unwrap();
        assert_eq!(decoded.width(), 50);
    }

    #[test]
    fn test_encode_to_memory_round_trip_and_format_validation() {
        let image = LinearImage::from(RgbaImage::from_pixel(50, 40, Rgba([0, 255, 0, 128])));
        for (format, expected) in [
            (ImageFormat::Jpeg, image::ImageFormat::Jpeg),
            (ImageFormat::Png, image::ImageFormat::Png),
        ] {
            let bytes =
                encode_image_to_memory(&image, &Metadata::default(), format, with_quality(90))
                    .unwrap();
            assert_eq!(image::guess_format(&bytes).unwrap(), expected);
            let decoded = image::load_from_memory(&bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (50, 40));
            let alpha = decoded.to_rgba8().get_pixel(0, 0).0[3];
            if format == ImageFormat::Png {
                assert_eq!(alpha, 128);
            } else {
                assert_eq!(alpha, 255);
            }
        }
        assert!(matches!(
            encode_image_to_memory(
                &image,
                &Metadata::default(),
                ImageFormat::Dng,
                with_quality(90),
            ),
            Err(ImageError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn test_encode_webp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.webp");

        let img = RgbaImage::from_pixel(50, 50, Rgba([0, 0, 255, 255]));
        encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path,
            with_quality(90),
        )
        .unwrap();

        assert!(path.exists());
        if !crate::webp::status().decode {
            // The message says what to install.
            let error = crate::decode::decode_image(&path).unwrap_err().to_string();
            assert!(error.contains("libwebp"), "{error}");
            return;
        }
        let decoded = crate::decode::decode_image(&path).unwrap().image;
        assert_eq!(decoded.width(), 50);
        assert_eq!(decoded.height(), 50);
        // WebP is lossless, so the pixel color should be preserved.
        let rgba = decoded.to_rgba8();
        let pixel = rgba.get_pixel(0, 0);
        assert_eq!(pixel[2], 255, "blue channel should be preserved");
    }

    #[test]
    fn test_encode_avif() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.avif");

        let img = RgbaImage::from_pixel(50, 50, Rgba([0, 0, 255, 255]));
        encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path,
            with_quality(80),
        )
        .unwrap();

        assert!(path.exists());
        // AVIF is lossy; just verify the file is non-trivial and has the AVIF signature.
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() > 100, "AVIF file should not be empty");
        // ISOBMFF box: bytes 4..8 are "ftyp", bytes 8..12 are the brand.
        assert_eq!(&bytes[4..8], b"ftyp", "missing ftyp box");
        assert_eq!(&bytes[8..12], b"avif", "missing avif brand");
    }

    #[test]
    fn test_avif_contains_the_profile_of_its_color_space() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.avif");
        // With and without transparency, which is a second image in the file.
        for alpha in [255, 100] {
            let image = RgbaImage::from_pixel(20, 10, Rgba([0, 0, 255, alpha])).into();
            for color_space in ColorSpace::ALL {
                let options = EncodeOptions {
                    color: OutputColor::Standard(color_space),
                    ..with_quality(80)
                };
                encode_image(&image, &Metadata::default(), &path, options).unwrap();
                let bytes = std::fs::read(&path).unwrap();
                let profile = icc_data(color_space).unwrap();
                let count = bytes
                    .windows(profile.len())
                    .filter(|part| *part == profile)
                    .count();
                assert_eq!(count, 1, "{color_space:?}");
            }
        }
    }

    #[test]
    fn test_files_with_an_own_table_profile_look_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("own.icc");
        std::fs::write(&profile, crate::output_color::tests::table_profile()).unwrap();
        let color = lumenark_core::ExportColor::Profile(lumenark_core::PrinterProfile {
            path: profile,
            intent: lumenark_core::RenderingIntent::Perceptual,
            black_point_compensation: true,
        });
        let color = OutputColor::new(&color).unwrap();
        let expected = [200, 60, 40, 255];
        let image = RgbaImage::from_pixel(20, 10, Rgba(expected)).into();
        for name in ["a.jpg", "a.png", "a.tif", "a.webp"] {
            let path = dir.path().join(name);
            let options = EncodeOptions {
                color: color.clone(),
                ..with_quality(95)
            };
            encode_image(&image, &Metadata::default(), &path, options).unwrap();
            let actual = crate::decode_image(&path).unwrap().image.to_rgba8();
            let actual = actual.get_pixel(5, 5).0;
            let is_same = actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 4);
            assert!(is_same, "{name}: {actual:?}");
        }
    }

    #[test]
    fn test_cmyk_files() {
        use lumenark_core::RenderingIntent::Perceptual;

        let data = crate::output_color::tests::cmyk_profile();
        let color = crate::output_color::tests::own(&data, Perceptual, true).unwrap();
        assert!(color.is_cmyk());
        let options = EncodeOptions {
            color,
            ..with_quality(95)
        };
        // Black, and white that is half transparent, which must not become black ink.
        let image = RgbaImage::from_fn(32, 8, |x, _| {
            Rgba(if x < 16 {
                [0, 0, 0, 255]
            } else {
                [255, 255, 255, 128]
            })
        });
        let image = image.into();
        let encode = |format, options: &EncodeOptions| {
            encode_image_to_memory(&image, &Metadata::default(), format, options.clone())
        };

        let jpeg = encode(ImageFormat::Jpeg, &options).unwrap();
        let mut decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(&jpeg)).unwrap();
        use image::ImageDecoder;
        assert_eq!(decoder.icc_profile().unwrap().unwrap(), data);
        // Four channels in the header of the image.
        let start = jpeg.windows(2).position(|bytes| bytes == [0xff, 0xc0]);
        assert_eq!(jpeg[start.unwrap() + 9], 4);
        let shown = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert!(shown.get_pixel(4, 4).0.iter().all(|value| *value < 8));
        assert!(shown.get_pixel(28, 4).0.iter().all(|value| *value > 247));

        for (bit_depth, highest) in [(BitDepth::Eight, 255), (BitDepth::Sixteen, 65535)] {
            let options = EncodeOptions {
                bit_depth,
                ..options.clone()
            };
            let file = encode(ImageFormat::Tiff, &options).unwrap();
            let mut decoder = tiff::decoder::Decoder::new(Cursor::new(file)).unwrap();
            let bits = bit_depth_of(bit_depth);
            assert_eq!(decoder.colortype().unwrap(), tiff::ColorType::CMYK(bits));
            let profile = decoder.get_tag_u8_vec(tiff::tags::Tag::IccProfile).unwrap();
            assert_eq!(profile, data);
            let pixels: Vec<u32> = match decoder.read_image().unwrap() {
                tiff::decoder::DecodingResult::U8(pixels) => {
                    pixels.into_iter().map(u32::from).collect()
                }
                tiff::decoder::DecodingResult::U16(pixels) => {
                    pixels.into_iter().map(u32::from).collect()
                }
                other => panic!("{other:?}"),
            };
            assert_eq!(pixels.len(), 32 * 8 * 4);
            assert_eq!(pixels[..3], [0; 3]);
            assert!(pixels[3] >= highest - highest / 500);
            assert!(
                pixels[16 * 4..17 * 4]
                    .iter()
                    .all(|ink| *ink <= highest / 500)
            );
        }

        for format in [ImageFormat::Png, ImageFormat::Webp, ImageFormat::Avif] {
            let result = encode(format, &options);
            assert!(matches!(result, Err(ImageError::CmykFormat(_))));
        }
    }

    fn bit_depth_of(bit_depth: BitDepth) -> u8 {
        match bit_depth {
            BitDepth::Eight => 8,
            BitDepth::Sixteen => 16,
        }
    }

    /// Grey steps up to 8 times as bright as white, and a red one.
    fn bright_image() -> LinearImage {
        let steps = [0.0, 0.18, 1.0, 1.5, 4.0, 8.0];
        let pixels = (0..64 * 192).map(|i| {
            let light = match steps.get(i % 192 / 24) {
                Some(light) => [*light; 3],
                None => [2.0, 0.1, 0.1],
            };
            let [r, g, b] = light.map(half::f16::from_f32);
            [r, g, b, half::f16::ONE]
        });
        LinearImage::from_pixels(192, 64, pixels.collect()).unwrap()
    }

    #[test]
    fn test_hdr_files() {
        let dir = tempfile::tempdir().unwrap();
        let bright = bright_image();
        let standard = LinearImage::from(bright.to_rgba8());
        let options = EncodeOptions {
            color: OutputColor::Standard(ColorSpace::DisplayP3),
            ..with_quality(95)
        };
        let encode = |name: &str| {
            let path = dir.path().join(name);
            let metadata = Metadata::default();
            encode_hdr_image(Some(&standard), &bright, &metadata, &path, options.clone())
                .map(|()| std::fs::read(path).unwrap())
        };
        let contains = |file: &[u8], part: &[u8]| file.windows(part.len()).any(|p| p == part);

        let avif = encode("a.avif").unwrap();
        // Primaries, curve, and matrix as numbers.
        assert!(contains(&avif, b"nclx\0\x09\0\x10\0\x09\x80"));
        assert!(contains(&avif, b"clli"));

        let jpeg = encode("a.jpg").unwrap();
        assert!(contains(&jpeg, b"hdrgm:Version=\"1.0\""));
        assert!(contains(&jpeg, b"MPF\0"));
        // Other apps show the usual photo.
        let shown = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(shown.dimensions(), (192, 64));
        assert!(shown.get_pixel(110, 30).0.iter().all(|value| *value > 250));
        // The second image is where the list says, and has half the size.
        let list = jpeg.windows(4).position(|part| part == b"MPF\0").unwrap() + 4;
        let number = |position: usize| {
            u32::from_be_bytes(jpeg[position..position + 4].try_into().unwrap()) as usize
        };
        let second = list + 50 + 16;
        let (length, start) = (number(second + 4), list + number(second + 8));
        assert_eq!(number(list + 50 + 4), start);
        assert_eq!(start + length, jpeg.len());
        let map = image::load_from_memory(&jpeg[start..]).unwrap().to_rgb8();
        assert_eq!(map.dimensions(), (96, 32));
        let gain = |x: u32| map.get_pixel(x, 15)[0];
        assert!(gain(6) < 10 && gain(42) > 60 && gain(54) > gain(42) + 50);

        assert!(matches!(encode("a.png"), Err(ImageError::HdrFormat)));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn test_encode_dng_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.dng");

        let img = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 255]));
        let result = encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path,
            with_quality(90),
        );
        assert!(result.is_err(), "DNG encode should be rejected");
    }

    #[test]
    fn test_png_with_16_bits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fine.png");
        // Less than one step of an 8-bit image apart.
        let image =
            Rgba16Image::from_fn(4, 1, |x, _| Rgba([30000 + x as u16 * 40, 0, 65535, 65535]));
        let options = EncodeOptions {
            jpeg_quality: 90,
            color: OutputColor::Standard(ColorSpace::Srgb),
            bit_depth: BitDepth::Sixteen,
            is_hdr: false,
        };
        encode_image(&image.into(), &Metadata::default(), &path, options).unwrap();

        let file = image::open(&path).unwrap();
        assert_eq!(file.color(), image::ColorType::Rgba16);
        let decoded = crate::decode_image(&path).unwrap().image;
        let red: Vec<f32> = (0..4).map(|x| decoded.get(x, 0)[0]).collect();
        assert!(red.is_sorted_by(|a, b| a < b), "{red:?}");
    }

    #[test]
    fn test_failed_encode_keeps_the_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.jpg");
        std::fs::write(&path, b"previous export").unwrap();

        // JPEG is limited to 65,535 pixels per side.
        let too_wide = RgbaImage::new(70_000, 1);
        assert!(
            encode_image(
                &too_wide.clone().into(),
                &Metadata::default(),
                &path,
                with_quality(90)
            )
            .is_err()
        );

        assert_eq!(std::fs::read(&path).unwrap(), b"previous export");
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, 1, "temporary file was left behind");
    }

    #[test]
    fn test_encode_unsupported_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.bmp");

        let img = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 255]));
        let result = encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path,
            with_quality(90),
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_encode_no_extension() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output");

        let img = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 255]));
        let result = encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path,
            with_quality(90),
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_jpeg_quality_affects_size() {
        let dir = tempfile::tempdir().unwrap();

        // Create a gradient image (compresses differently at different qualities)
        let mut img = RgbaImage::new(200, 200);
        for y in 0..200 {
            for x in 0..200 {
                img.put_pixel(x, y, Rgba([x as u8, y as u8, 128, 255]));
            }
        }

        let path_low = dir.path().join("low.jpg");
        let path_high = dir.path().join("high.jpg");

        encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path_low,
            with_quality(10),
        )
        .unwrap();
        encode_image(
            &img.clone().into(),
            &Metadata::default(),
            &path_high,
            with_quality(95),
        )
        .unwrap();

        let size_low = std::fs::metadata(&path_low).unwrap().len();
        let size_high = std::fs::metadata(&path_high).unwrap().len();

        // Higher quality should produce a larger file
        assert!(size_high > size_low);
    }

    #[test]
    fn test_roundtrip_preserves_dimensions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("roundtrip.jpg");

        let original = RgbaImage::from_pixel(320, 240, Rgba([128, 64, 32, 255]));
        encode_image(
            &original.clone().into(),
            &Metadata::default(),
            &path,
            with_quality(95),
        )
        .unwrap();

        let decoded = crate::decode_image(&path).unwrap().image;
        assert_eq!(decoded.width(), 320);
        assert_eq!(decoded.height(), 240);
    }

    /// Little-endian EXIF data with maker, orientation, and color space.
    fn exif(orientation: u8, color_space: u16) -> Vec<u8> {
        let [low, high] = color_space.to_le_bytes();
        let mut exif = b"II*\0\x08\0\0\0".to_vec();
        exif.extend([3, 0]); // Three entries
        exif.extend([0x0f, 0x01, 2, 0, 4, 0, 0, 0, b'C', b'a', b'm', 0]); // Maker
        exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0]);
        exif.extend([0x69, 0x87, 4, 0, 1, 0, 0, 0, 50, 0, 0, 0]); // EXIF directory
        exif.extend([0, 0, 0, 0]);
        exif.extend([2, 0]);
        exif.extend([0x27, 0x88, 3, 0, 1, 0, 0, 0, 200, 0, 0, 0]); // Sensitivity
        exif.extend([0x01, 0xa0, 3, 0, 1, 0, 0, 0, low, high, 0, 0]);
        exif.extend([0, 0, 0, 0]);
        exif
    }

    fn write_sample(path: &Path, color: [u8; 4], profile: Vec<u8>) {
        let mut encoder = PngEncoder::new(File::create(path).unwrap());
        encoder.set_exif_metadata(exif(6, 1)).unwrap();
        encoder.set_icc_profile(profile).unwrap();
        let image = RgbaImage::from_pixel(20, 10, Rgba(color));
        image.write_with_encoder(encoder).unwrap();
    }

    #[test]
    fn test_metadata_is_kept_except_orientation() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        write_sample(&original, [90, 90, 90, 255], b"damaged".to_vec());
        let decoded = crate::decode_image(&original).unwrap();
        assert_eq!(decoded.image.to_rgba8().get_pixel(0, 0)[0], 90);

        for (color_space, value) in [(ColorSpace::Srgb, 1), (ColorSpace::AdobeRgb, 0xffff)] {
            for name in ["export.jpg", "export.png"] {
                let path = dir.path().join(name);
                let options = EncodeOptions {
                    color: OutputColor::Standard(color_space),
                    ..with_quality(90)
                };
                encode_image(&decoded.image, &decoded.metadata, &path, options).unwrap();
                let export = crate::decode_image(&path).unwrap();
                assert_eq!(export.image.dimensions(), (10, 20), "{name}");
                assert_eq!(export.metadata.exif(), Some(exif(1, value)), "{name}");
            }
        }
    }

    #[test]
    fn test_colors_survive_every_color_space_that_contains_them() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        // Very saturated, outside of sRGB.
        let profile = icc_data(ColorSpace::AdobeRgb).unwrap();
        write_sample(&original, [40, 230, 60, 255], profile);
        let image = crate::decode_image(&original).unwrap().image;
        let expected = image.get(0, 0);

        for (color_space, is_kept) in [
            (ColorSpace::Srgb, false),
            (ColorSpace::AdobeRgb, true),
            (ColorSpace::ProPhotoRgb, true),
        ] {
            let path = dir.path().join("export.png");
            let options = EncodeOptions {
                color: OutputColor::Standard(color_space),
                jpeg_quality: 90,
                bit_depth: BitDepth::Sixteen,
                is_hdr: false,
            };
            encode_image(&image, &Metadata::default(), &path, options).unwrap();
            let actual = crate::decode_image(&path).unwrap().image.get(0, 0);
            let is_same = (0..3).all(|i| (actual[i] - expected[i]).abs() < 2e-3);
            assert_eq!(
                is_same, is_kept,
                "{color_space:?}: {actual:?}, {expected:?}"
            );
        }
    }

    #[test]
    fn test_tiff() {
        use tiff::decoder::{Decoder, DecodingResult};
        use tiff::tags::Tag;

        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        write_sample(&original, [200, 100, 50, 255], b"damaged".to_vec());
        let decoded = crate::decode_image(&original).unwrap();
        let path = dir.path().join("export.tif");
        let options = EncodeOptions {
            color: OutputColor::Standard(ColorSpace::ProPhotoRgb),
            jpeg_quality: 90,
            bit_depth: BitDepth::Sixteen,
            is_hdr: false,
        };
        encode_image(&decoded.image, &decoded.metadata, &path, options).unwrap();

        let mut file = Decoder::new(File::open(&path).unwrap()).unwrap();
        assert_eq!(file.dimensions().unwrap(), (10, 20));
        assert_eq!(file.colortype().unwrap(), tiff::ColorType::RGB(16));
        let profile = file.get_tag_u8_vec(Tag::IccProfile).unwrap();
        assert_eq!(profile, icc_data(ColorSpace::ProPhotoRgb).unwrap());
        let expected = decoded
            .image
            .encode_file_16(&FileEncoder::Curves(Encoder::of(ColorSpace::ProPhotoRgb)));
        let DecodingResult::U16(pixels) = file.read_image().unwrap() else {
            panic!("not 16 bits");
        };
        assert_eq!(pixels.len(), 10 * 20 * 3);
        assert_eq!(pixels[..3], expected.get_pixel(0, 0).0[..3]);

        let mut reader = std::io::BufReader::new(File::open(&path).unwrap());
        let exif = exif::Reader::new()
            .read_from_container(&mut reader)
            .unwrap();
        let value = |tag| {
            let field = exif.get_field(tag, exif::In::PRIMARY).unwrap();
            field.value.display_as(tag).to_string()
        };
        assert_eq!(value(exif::Tag::Make), "\"Cam\"");
        assert_eq!(value(exif::Tag::PhotographicSensitivity), "200");
        assert_eq!(value(exif::Tag::ColorSpace), "uncalibrated");

        // Everything is still there after opening the TIFF file.
        let reopened = crate::decode_image(&path).unwrap().metadata;
        assert_eq!(reopened.shot(), decoded.metadata.shot());
        assert_eq!(reopened.shot().camera_maker.as_deref(), Some("Cam"));
        let has = |tag| reopened.fields().iter().any(|field| field.tag == tag);
        assert!(has(exif::Tag::PhotographicSensitivity));
        assert!(!has(exif::Tag::StripOffsets) && !has(exif::Tag::ImageWidth));

        // Transparent photos keep their alpha channel.
        let transparent = RgbaImage::from_pixel(2, 2, Rgba([10, 20, 30, 128]));
        let options = with_quality(90);
        encode_image(&transparent.into(), &Metadata::default(), &path, options).unwrap();
        let mut file = Decoder::new(File::open(&path).unwrap()).unwrap();
        assert_eq!(file.colortype().unwrap(), tiff::ColorType::RGBA(8));
        let DecodingResult::U8(pixels) = file.read_image().unwrap() else {
            panic!("not 8 bits");
        };
        assert_eq!(pixels[..4], [10, 20, 30, 128]);
    }

    /// EXIF data with maker, copyright, and position.
    fn exif_with_location() -> Vec<u8> {
        use exif::{Field, In, Rational, Tag, Value};
        let text = |text: &str| Value::Ascii(vec![text.into()]);
        let degrees = |values: [u32; 3]| {
            let values = values.map(|num| Rational { num, denom: 1 });
            Value::Rational(values.to_vec())
        };
        let fields = [
            (Tag::Make, text("Cam")),
            (Tag::Model, text("Camera Model")),
            (Tag::LensModel, text("Test Lens 50mm")),
            (Tag::Copyright, text("Someone")),
            (
                Tag(exif::Context::Tiff, 0x9c9b),
                Value::Byte(b"M\0e\0\0\0".into()),
            ),
            (Tag::GPSLatitudeRef, text("S")),
            (Tag::GPSLatitude, degrees([48, 30, 0])),
            (Tag::GPSLongitudeRef, text("E")),
            (Tag::GPSLongitude, degrees([2, 15, 36])),
        ];
        let fields = fields.map(|(tag, value)| Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        });
        let mut writer = exif::experimental::Writer::new();
        fields.iter().for_each(|field| writer.push_field(field));
        let mut content = std::io::Cursor::new(Vec::new());
        writer.write(&mut content, true).unwrap();
        content.into_inner()
    }

    #[test]
    fn test_metadata_of_exports() {
        let dir = tempfile::tempdir().unwrap();
        let image = LinearImage::from(RgbaImage::from_pixel(9, 7, Rgba([200, 90, 30, 255])));
        let orientation = crate::Orientation::default();
        let metadata = Metadata::new(Some(exif_with_location()), orientation);
        let xmp = format!("<x>{}</x>", "ä".repeat(1000));
        let current = ExifInfo::default();
        let without_location = MetadataParts {
            location: false,
            ..MetadataParts::ALL
        };
        for name in ["a.jpg", "a.png", "a.tiff", "a.webp", "a.avif"] {
            let path = dir.path().join(name);
            let encode = |metadata: &Metadata| {
                encode_image(&image, metadata, &path, with_quality(90)).unwrap();
                std::fs::read(&path).unwrap()
            };
            let all = metadata.for_export(MetadataParts::ALL, &current, Some(xmp.clone()));
            let file = encode(&all);
            let contains = |file: &[u8], text: &[u8]| file.windows(text.len()).any(|w| w == text);
            assert!(contains(&file, xmp.as_bytes()), "{name}");
            // There is no decoder for AVIF files here.
            if name != "a.avif" {
                let info = crate::photo_info(&path).unwrap();
                assert_eq!(info.xmp.as_ref(), Some(&xmp), "{name}");
                assert_eq!(info.exif.location, Some([-48.5, 2.26]), "{name}");
                assert_eq!(info.exif.copyright.as_deref(), Some("Someone"));
                assert_eq!(info.shot.camera_maker.as_deref(), Some("Cam"), "{name}");
                assert_eq!(info.shot.camera.as_deref(), Some("Camera Model"), "{name}");
                assert_eq!(info.shot.lens.as_deref(), Some("Test Lens 50mm"), "{name}");
                let image = crate::decode_image(&path).unwrap().image;
                assert_eq!(image.dimensions(), (9, 7), "{name}");

                encode(&metadata.for_export(without_location, &current, None));
                let info = crate::photo_info(&path).unwrap();
                assert_eq!((info.exif.location, info.xmp), (None, None), "{name}");
                assert_eq!(info.exif.copyright.as_deref(), Some("Someone"));
            }
            let file = encode(&metadata.for_export(MetadataParts::NONE, &current, None));
            assert!(!contains(&file, b"Someone") && !contains(&file, b"Cam\0"));
        }
    }

    #[test]
    fn test_other_metadata_in_exif_is_not_exported() {
        use exif::{Field, In, Tag, Value};
        let (secret, notes) = (b"XMP with a location", b"Notes of the camera");
        let field = |tag, value| Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        };
        let fields = [
            field(Tag::Make, Value::Ascii(vec![b"Cam".into()])),
            field(Tag(exif::Context::Tiff, 700), Value::Byte(secret.to_vec())),
            field(Tag::Copyright, Value::Ascii(vec![b"Someone".into()])),
            field(Tag::MakerNote, Value::Undefined(notes.to_vec(), 0)),
        ];
        for is_little in [false, true] {
            let mut writer = exif::experimental::Writer::new();
            fields.iter().for_each(|field| writer.push_field(field));
            let mut content = std::io::Cursor::new(Vec::new());
            writer.write(&mut content, is_little).unwrap();
            let content = content.into_inner();
            let find = |data: &[u8], text: &[u8]| data.windows(text.len()).position(|w| w == text);
            assert!(find(&content, secret).is_some());
            let metadata = Metadata::new(Some(content.clone()), crate::Orientation::default());
            let current = ExifInfo::default();
            let export = metadata.for_export(MetadataParts::ALL, &current, None);
            let export = export.exif().unwrap();
            assert_eq!(find(&export, secret), None);
            // At the same position.
            assert_eq!(find(&export, notes), find(&content, notes));
            let info = ExifInfo::read(export);
            assert_eq!(info.copyright.as_deref(), Some("Someone"));
        }
        for damaged in [
            &b"II"[..],
            b"II*\0\xff\xff\xff\xff",
            b"II*\0\x08\0\0\0\xff\xff",
        ] {
            let metadata = Metadata::new(Some(damaged.into()), crate::Orientation::default());
            let export = metadata.for_export(MetadataParts::ALL, &ExifInfo::default(), None);
            assert_eq!(export, Metadata::default());
        }
    }

    #[test]
    fn test_outdated_exif_is_not_exported() {
        let orientation = crate::Orientation::default();
        let metadata = Metadata::new(Some(exif_with_location()), orientation);
        let stored = ExifInfo::read(metadata.exif().unwrap());
        let same = metadata.for_export(MetadataParts::ALL, &stored, None);
        assert_eq!(same, metadata);
        assert_eq!(stored.title.as_deref(), Some("Me"));
        let current = ExifInfo {
            title: Some(String::new()),
            copyright: Some("Another".into()),
            location: Some([1.0, 2.0]),
            ..ExifInfo::default()
        };
        let export = metadata.for_export(MetadataParts::ALL, &current, None);
        let info = ExifInfo::read(export.exif().unwrap());
        assert_eq!((info.copyright, info.location), (None, None));
        assert_eq!(info.title, None);
        assert_eq!(export.shot().camera_maker.as_deref(), Some("Cam"));
    }
}
