//! Image reference types — metadata about an image file in the catalog.

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::capture_time::CaptureTimeDetails;
use crate::description::Description;
use crate::library::{ColorLabel, Flag};

/// Compute a BLAKE3 content hash of a file.
///
/// Used for duplicate detection — two files with the same hash have
/// identical contents regardless of filename or location.
pub fn compute_file_hash(path: &Path) -> std::io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    let mut file = std::fs::File::open(path)?;
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

/// Unique identifier for an image in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ImageId(pub Uuid);

impl ImageId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ImageId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for ImageId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Supported file formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    Jpeg,
    Png,
    Tiff,
    Webp,
    Jxl,
    Avif,
    /// Photos of iPhones, and of newer cameras. They can also have the extensions `heif` and `hif`.
    Heic,
    Cr2,
    Cr3,
    Nef,
    Arw,
    Dng,
    Raf,
    Nrw,
    Srw,
    Orf,
    Rw2,
    Pef,
    /// Any video. Lumenark keeps videos next to photos, but other programs play them.
    Video,
}

impl ImageFormat {
    /// Every format, for exhaustive tests.
    #[cfg(test)]
    const ALL: [Self; 19] = [
        Self::Jpeg,
        Self::Png,
        Self::Tiff,
        Self::Webp,
        Self::Jxl,
        Self::Avif,
        Self::Heic,
        Self::Cr2,
        Self::Cr3,
        Self::Nef,
        Self::Arw,
        Self::Dng,
        Self::Raf,
        Self::Nrw,
        Self::Srw,
        Self::Orf,
        Self::Rw2,
        Self::Pef,
        Self::Video,
    ];

    /// Extensions of videos that cameras and phones record, in lower case.
    pub const VIDEO_EXTENSIONS: [&str; 10] = [
        "mp4", "mov", "m4v", "avi", "mts", "m2ts", "mkv", "3gp", "mpg", "wmv",
    ];

    /// Extensions of all photos that can be opened, in lower case.
    pub const SUPPORTED_EXTENSIONS: [&str; 22] = [
        "jpg", "jpeg", "png", "tiff", "tif", "webp", "jxl", "heic", "heif", "hif", "avif", "cr2",
        "cr3", "nef", "nrw", "arw", "srw", "dng", "raf", "orf", "rw2", "pef",
    ];

    /// Detect format from a file extension or a name produced by [`Self::as_str`].
    ///
    /// This is the only place that maps text to formats. Every `as_str` name must
    /// be accepted here because the catalog stores formats by that name.
    pub fn from_extension(ext: &str) -> Option<Self> {
        let ext = ext.to_lowercase();
        match ext.as_str() {
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            "tiff" | "tif" => Some(Self::Tiff),
            "webp" => Some(Self::Webp),
            "jxl" => Some(Self::Jxl),
            "avif" => Some(Self::Avif),
            "heic" | "heif" | "hif" => Some(Self::Heic),
            "cr2" => Some(Self::Cr2),
            "cr3" => Some(Self::Cr3),
            "nef" => Some(Self::Nef),
            "arw" => Some(Self::Arw),
            "dng" => Some(Self::Dng),
            "raf" => Some(Self::Raf),
            "nrw" => Some(Self::Nrw),
            "srw" => Some(Self::Srw),
            "orf" => Some(Self::Orf),
            "rw2" => Some(Self::Rw2),
            "pef" => Some(Self::Pef),
            "video" => Some(Self::Video),
            _ => (Self::VIDEO_EXTENSIONS.contains(&ext.as_str())).then_some(Self::Video),
        }
    }

    /// Canonical name, as stored in the catalog.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::Png => "png",
            Self::Tiff => "tiff",
            Self::Webp => "webp",
            Self::Jxl => "jxl",
            Self::Avif => "avif",
            Self::Heic => "heic",
            Self::Cr2 => "cr2",
            Self::Cr3 => "cr3",
            Self::Nef => "nef",
            Self::Arw => "arw",
            Self::Dng => "dng",
            Self::Raf => "raf",
            Self::Nrw => "nrw",
            Self::Srw => "srw",
            Self::Orf => "orf",
            Self::Rw2 => "rw2",
            Self::Pef => "pef",
            Self::Video => "video",
        }
    }

    /// Whether photos in this format can be opened.
    pub fn is_supported(&self) -> bool {
        matches!(
            self,
            Self::Jpeg | Self::Png | Self::Tiff | Self::Webp | Self::Jxl | Self::Avif | Self::Heic
        ) || self.is_raw()
    }

    /// Whether photos can be exported to this format.
    pub fn is_exportable(&self) -> bool {
        matches!(
            self,
            Self::Jpeg | Self::Png | Self::Tiff | Self::Webp | Self::Avif | Self::Dng
        )
    }

    /// Whether this is unprocessed data from the sensor of a camera.
    pub fn is_raw(&self) -> bool {
        !matches!(
            self,
            Self::Jpeg
                | Self::Png
                | Self::Tiff
                | Self::Webp
                | Self::Jxl
                | Self::Avif
                | Self::Heic
                | Self::Video
        )
    }

    pub fn is_video(&self) -> bool {
        *self == Self::Video
    }

    /// Whether files in both formats can be the same shot: both RAW, both videos, or both
    /// finished photos.
    pub fn is_same_kind(&self, other: Self) -> bool {
        (self.is_raw(), self.is_video()) == (other.is_raw(), other.is_video())
    }
}

impl std::fmt::Display for ImageFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// What a camera stored about itself and its lens.
///
/// This is file-derived metadata, not a user-editable description or a lens
/// correction profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraInfo {
    pub maker: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
}

/// Reference to an image file tracked in the catalog.
///
/// Contains metadata about the file but never the image data itself.
/// The original file is never modified — all edits live in the EditGraph.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageRef {
    /// Unique identifier in the catalog.
    pub id: ImageId,
    /// Absolute path to the original file.
    pub path: PathBuf,
    /// 0 for the first catalog entry of a file, 1 and up for virtual copies.
    pub variant: u32,
    /// Filename without directory.
    pub filename: String,
    /// The JPEG that the camera saved together with this RAW photo.
    #[serde(default)]
    pub companion: Option<PathBuf>,
    /// Image width in pixels. 0 for videos if it is not known.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// File format.
    pub format: ImageFormat,
    /// Hash of the file contents (for duplicate detection).
    pub file_hash: String,
    /// When the image was imported into the catalog.
    pub imported_at: DateTime<Utc>,
    /// Effective local reading of when the photo was taken, without converting it to UTC. The
    /// modification time of the file if the camera did not store it.
    pub captured_at: Option<NaiveDateTime>,
    /// Whether the camera or another application stored the capture time.
    #[serde(default)]
    pub has_capture_time: bool,
    /// Offset, zone, provenance, and original value. `None` for legacy rows not enriched yet.
    #[serde(default)]
    pub capture_time_details: Option<CaptureTimeDetails>,
    /// Camera/lens metadata read from the file. `None` if it has not been read yet.
    #[serde(default)]
    pub camera: Option<CameraInfo>,
    #[serde(default)]
    pub description: Description,
    /// 0 to 5 stars.
    pub rating: u8,
    pub label: Option<ColorLabel>,
    pub flag: Flag,
}

impl ImageRef {
    /// Create a new ImageRef from a file path and image dimensions.
    pub fn new(
        path: PathBuf,
        width: u32,
        height: u32,
        format: ImageFormat,
        file_hash: String,
    ) -> Self {
        debug_assert!(
            width > 0 || format.is_video(),
            "Image width must be positive: {path:?}"
        );
        debug_assert!(
            height > 0 || format.is_video(),
            "Image height must be positive: {path:?}"
        );
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        Self {
            id: ImageId::new(),
            path,
            variant: 0,
            filename,
            companion: None,
            width,
            height,
            format,
            file_hash,
            imported_at: Utc::now(),
            captured_at: None,
            has_capture_time: false,
            capture_time_details: None,
            camera: None,
            description: Description::default(),
            rating: 0,
            label: None,
            flag: Flag::default(),
        }
    }
}

/// How to resize an image on export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResizeTarget {
    /// Scale so the longest side matches this many pixels.
    LongEdge(u32),
    /// Scale so the width matches this many pixels.
    Width(u32),
    /// Scale so the height matches this many pixels.
    Height(u32),
    /// Scale by a percentage, e.g. 50 means half size.
    Percent(u8),
}

impl ResizeTarget {
    /// Compute the target dimensions for a source of `width` × `height`.
    ///
    /// Returns `None` if no resize is needed (target is larger than source).
    pub fn dimensions(&self, width: u32, height: u32) -> Option<(u32, u32)> {
        if width == 0 || height == 0 {
            return None;
        }
        let (new_width, new_height) = match self {
            Self::LongEdge(target) => {
                let longest = width.max(height);
                if *target >= longest {
                    return None;
                }
                let scale = *target as f64 / longest as f64;
                (
                    (width as f64 * scale).round() as u32,
                    (height as f64 * scale).round() as u32,
                )
            }
            Self::Width(target) => {
                if *target >= width {
                    return None;
                }
                let scale = *target as f64 / width as f64;
                (*target, (height as f64 * scale).round() as u32)
            }
            Self::Height(target) => {
                if *target >= height {
                    return None;
                }
                let scale = *target as f64 / height as f64;
                ((width as f64 * scale).round() as u32, *target)
            }
            Self::Percent(percent) => {
                if *percent >= 100 {
                    return None;
                }
                let scale = *percent as f64 / 100.0;
                (
                    (width as f64 * scale).round() as u32,
                    (height as f64 * scale).round() as u32,
                )
            }
        };
        // Guard against zero-sized results from extreme aspect ratios.
        if new_width == 0 || new_height == 0 {
            return None;
        }
        Some((new_width, new_height))
    }
}

/// Output sharpening preset applied after resizing on export.
///
/// Radius is expressed in output pixels and threshold on a 0–100 scale,
/// matching the develop module's sharpening controls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharpenPreset {
    /// For images viewed on screen at roughly 100% zoom.
    #[default]
    Screen,
    /// For prints on glossy paper.
    PrintGlossy,
    /// For prints on matte paper, which absorbs more detail.
    PrintMatte,
}

impl SharpenPreset {
    /// Display name of the preset.
    pub fn name(self) -> &'static str {
        match self {
            Self::Screen => "Screen",
            Self::PrintGlossy => "Print glossy",
            Self::PrintMatte => "Print matte",
        }
    }

    /// Unsharp mask radius in output pixels.
    pub fn radius(self) -> f32 {
        match self {
            Self::Screen => 0.7,
            Self::PrintGlossy => 1.2,
            Self::PrintMatte => 2.0,
        }
    }

    /// Edge mask threshold on a 0–100 scale; higher values sharpen fewer edges.
    pub fn threshold(self) -> f32 {
        match self {
            Self::Screen => 5.0,
            Self::PrintGlossy => 10.0,
            Self::PrintMatte => 25.0,
        }
    }
}

/// Output sharpening applied after resizing, before encoding.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OutputSharpening {
    pub preset: SharpenPreset,
    /// Strength on a 0–100 scale; 0 disables sharpening.
    pub amount: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_image_id_generation() {
        let id1 = ImageId::new();
        let id2 = ImageId::new();
        assert_ne!(id1, id2);
    }

    #[test]
    fn test_image_format_from_extension() {
        assert_eq!(ImageFormat::from_extension("jpg"), Some(ImageFormat::Jpeg));
        assert_eq!(ImageFormat::from_extension("JPEG"), Some(ImageFormat::Jpeg));
        assert_eq!(ImageFormat::from_extension("png"), Some(ImageFormat::Png));
        assert_eq!(ImageFormat::from_extension("cr3"), Some(ImageFormat::Cr3));
        assert_eq!(ImageFormat::from_extension("txt"), None);
    }

    #[test]
    fn test_image_format_names_roundtrip() {
        for format in ImageFormat::ALL {
            assert_eq!(ImageFormat::from_extension(format.as_str()), Some(format));
        }
    }

    #[test]
    fn test_image_format_supported() {
        assert!(ImageFormat::Jpeg.is_supported());
        assert!(ImageFormat::Png.is_supported());
        assert!(ImageFormat::Cr3.is_supported());
        assert!(!ImageFormat::Cr3.is_exportable());
        assert!(ImageFormat::Tiff.is_supported());
        assert!(ImageFormat::Tiff.is_exportable());
        for format in ImageFormat::ALL {
            let is_listed = ImageFormat::SUPPORTED_EXTENSIONS.contains(&format.as_str());
            assert_eq!(is_listed, format.is_supported(), "{format}");
        }
    }

    #[test]
    fn test_image_ref_serialization_roundtrip() {
        let image_ref = ImageRef::new(
            PathBuf::from("/photos/IMG_2847.jpg"),
            6000,
            4000,
            ImageFormat::Jpeg,
            "abc123hash".to_string(),
        );

        let json = serde_json::to_string(&image_ref).unwrap();
        let deserialized: ImageRef = serde_json::from_str(&json).unwrap();

        assert_eq!(image_ref.id, deserialized.id);
        assert_eq!(image_ref.path, deserialized.path);
        assert_eq!(image_ref.filename, deserialized.filename);
        assert_eq!(image_ref.width, deserialized.width);
        assert_eq!(image_ref.height, deserialized.height);
        assert_eq!(image_ref.format, deserialized.format);
        assert_eq!(image_ref.file_hash, deserialized.file_hash);
    }

    #[test]
    fn test_image_ref_filename_extraction() {
        let image_ref = ImageRef::new(
            PathBuf::from("/photos/vacation/IMG_2847.jpg"),
            6000,
            4000,
            ImageFormat::Jpeg,
            "hash".to_string(),
        );
        assert_eq!(image_ref.filename, "IMG_2847.jpg");
    }

    #[test]
    fn test_compute_file_hash_same_content() {
        let dir = tempfile::tempdir().unwrap();
        let path_a = dir.path().join("a.jpg");
        let path_b = dir.path().join("b.jpg");
        std::fs::write(&path_a, b"identical content").unwrap();
        std::fs::write(&path_b, b"identical content").unwrap();

        let hash_a = compute_file_hash(&path_a).unwrap();
        let hash_b = compute_file_hash(&path_b).unwrap();
        assert_eq!(hash_a, hash_b, "Same content must produce same hash");
    }

    #[test]
    fn test_compute_file_hash_different_content() {
        let dir = tempfile::tempdir().unwrap();
        let path_a = dir.path().join("a.jpg");
        let path_b = dir.path().join("b.jpg");
        std::fs::write(&path_a, b"content A").unwrap();
        std::fs::write(&path_b, b"content B").unwrap();

        let hash_a = compute_file_hash(&path_a).unwrap();
        let hash_b = compute_file_hash(&path_b).unwrap();
        assert_ne!(
            hash_a, hash_b,
            "Different content must produce different hashes"
        );
    }

    #[test]
    fn test_compute_file_hash_nonexistent() {
        let result = compute_file_hash(Path::new("/nonexistent/file.jpg"));
        assert!(result.is_err());
    }

    #[test]
    fn test_resize_long_edge() {
        // 4000x3000, target 2048 long edge -> 2048x1536
        let target = ResizeTarget::LongEdge(2048);
        assert_eq!(target.dimensions(4000, 3000), Some((2048, 1536)));
        // Portrait: 3000x4000 -> 1536x2048
        assert_eq!(target.dimensions(3000, 4000), Some((1536, 2048)));
        // Already small enough -> no resize
        assert_eq!(target.dimensions(1000, 800), None);
    }

    #[test]
    fn test_resize_width() {
        let target = ResizeTarget::Width(1920);
        assert_eq!(target.dimensions(4000, 3000), Some((1920, 1440)));
        assert_eq!(target.dimensions(1000, 800), None);
    }

    #[test]
    fn test_resize_height() {
        let target = ResizeTarget::Height(1080);
        assert_eq!(target.dimensions(4000, 3000), Some((1440, 1080)));
        assert_eq!(target.dimensions(1000, 800), None);
    }

    #[test]
    fn test_resize_percent() {
        let target = ResizeTarget::Percent(50);
        assert_eq!(target.dimensions(4000, 3000), Some((2000, 1500)));
        assert_eq!(ResizeTarget::Percent(100).dimensions(4000, 3000), None);
        assert_eq!(ResizeTarget::Percent(0).dimensions(4000, 3000), None);
    }

    #[test]
    fn test_resize_zero_dimensions() {
        let target = ResizeTarget::LongEdge(2048);
        assert_eq!(target.dimensions(0, 100), None);
        assert_eq!(target.dimensions(100, 0), None);
    }

    #[test]
    fn test_camera_metadata_serde_distinguishes_unread_from_empty() {
        let mut image = ImageRef::new(
            PathBuf::from("/a.jpg"),
            6,
            4,
            ImageFormat::Jpeg,
            "hash".into(),
        );
        image.camera = Some(CameraInfo::default());
        let value = serde_json::to_value(&image).unwrap();
        let read: ImageRef = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(read.camera, Some(CameraInfo::default()));

        let mut legacy = value;
        legacy.as_object_mut().unwrap().remove("camera");
        let read: ImageRef = serde_json::from_value(legacy).unwrap();
        assert_eq!(read.camera, None);
    }

    #[test]
    fn test_sharpen_preset_parameters() {
        assert_eq!(SharpenPreset::default(), SharpenPreset::Screen);
        assert_eq!(SharpenPreset::Screen.name(), "Screen");
        assert_eq!(SharpenPreset::PrintGlossy.name(), "Print glossy");
        assert_eq!(SharpenPreset::PrintMatte.name(), "Print matte");
        for (preset, radius, threshold) in [
            (SharpenPreset::Screen, 0.7, 5.0),
            (SharpenPreset::PrintGlossy, 1.2, 10.0),
            (SharpenPreset::PrintMatte, 2.0, 25.0),
        ] {
            assert_eq!(preset.radius(), radius);
            assert_eq!(preset.threshold(), threshold);
            // The develop module's sharpening must accept the radius.
            assert!(crate::Sharpening::RADIUS_RANGE.contains(&radius));
        }
    }
}
