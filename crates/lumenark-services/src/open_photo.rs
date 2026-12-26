//! Opening image files and registering them in the catalog.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Local, NaiveDateTime};
use lumenark_catalog::{Catalog, FileCaptureTime, NewPhoto};
use lumenark_core::{
    CameraProfile, CaptureTimeDetails, CaptureTimeProvenance, EditGraph, ImageFormat, ImageId,
    ImageRef, StartingDetail, compute_file_hash,
};
use lumenark_image::{
    DecodedImage, ImageError, LensDatabase, Metadata, Photo, Renderer, decode_image, photo_info,
    validate_lens_correction,
};
use tracing::{info, warn};

use crate::add_ons::look_library::starting_profile;
use crate::develop::history::History;
use crate::develop::session::ImageSession;
use crate::develop::starting_detail::starting_detail;
use crate::develop::starting_lens::starting_lens;
use crate::error::ServiceError;
use crate::import::photo_import::FailedFile;
use crate::import::photo_metadata::{FoundMetadata, camera_info, find_metadata, map_develop};

/// A decoded photo that is not registered in the catalog yet.
pub struct LoadedPhoto {
    path: PathBuf,
    format: ImageFormat,
    file_hash: String,
    captured_at: Option<NaiveDateTime>,
    has_capture_time: bool,
    photo: Photo,
    metadata: Metadata,
    /// Whether it needs no sharpening and noise reduction to start with, although it is RAW.
    is_processed: bool,
    found: FoundMetadata,
    state: Option<FileState>,
}

/// Size and modification time of a file, which change with its content.
type FileState = (u64, SystemTime);

fn file_state(path: &Path) -> Option<FileState> {
    let file = std::fs::metadata(path).ok()?;
    Some((file.len(), file.modified().ok()?))
}

impl LoadedPhoto {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file is still the same as when it was read.
    pub fn is_current(&self) -> bool {
        self.state.is_some() && self.state == file_state(&self.path)
    }

    /// The same photo, but not on the graphics card. This needs hardly any more memory.
    pub fn in_memory(&self) -> Self {
        Self {
            path: self.path.clone(),
            format: self.format,
            file_hash: self.file_hash.clone(),
            captured_at: self.captured_at,
            has_capture_time: self.has_capture_time,
            photo: self.photo.in_memory(),
            metadata: self.metadata.clone(),
            is_processed: self.is_processed,
            found: self.found.clone(),
            state: self.state,
        }
    }

    /// Put it on the graphics card if there is one. Needed before opening it.
    pub fn prepare(mut self, renderer: &Renderer) -> Self {
        self.photo = renderer.upload(self.photo);
        self
    }

    /// Applications with edits that cannot be used, if the photo is new.
    pub fn foreign_edits(&self, catalog: &Catalog) -> &[&'static str] {
        match catalog.find_by_path(&self.path) {
            Ok(None) => &self.found.foreign_edits,
            _ => &[],
        }
    }

    /// Comment envelopes that could not be imported, if this photo is new to the catalog.
    pub fn comment_issues(&self, catalog: &Catalog) -> &[FailedFile] {
        match catalog.find_by_path(&self.path) {
            Ok(None) => &self.found.comment_issues,
            _ => &[],
        }
    }
}

fn warn_comment_issues(issues: &[FailedFile]) {
    for issue in issues {
        warn!(
            path = %issue.path.display(),
            reason = %issue.reason,
            "Comments were not imported; standard metadata was kept"
        );
    }
}

fn warn_custom_metadata_issues(issues: &[lumenark_core::CustomMetadataIssue]) {
    for issue in issues {
        warn!(%issue.message, "Custom metadata was not applied exactly as written");
    }
}

/// Open an image, adding it to the catalog or restoring its saved edits.
///
/// Without a catalog the image can still be edited, but edits are not saved.
/// Takes a while for large photos. To keep a window responsive, call
/// [`load_photo`] on another thread and pass the result to [`open_loaded`].
pub fn open_image(
    catalog: Option<&Catalog>,
    renderer: &Renderer,
    path: &Path,
) -> Result<ImageSession, ServiceError> {
    open_loaded(catalog, load_photo(renderer, path)?, None)
}

/// The file to open for `path`. Companions open the RAW photo that they belong to.
pub fn photo_path(catalog: &Catalog, path: PathBuf) -> Result<PathBuf, ServiceError> {
    if catalog.find_by_path(&path)?.is_some() {
        return Ok(path);
    }
    let photo = catalog.photo_with_companion(&path)?;
    Ok(photo.map_or(path, |photo| photo.path))
}

/// Read and decode a photo, and prepare it for rendering. This is the slow part of opening it.
pub fn load_photo(renderer: &Renderer, path: &Path) -> Result<LoadedPhoto, ServiceError> {
    Ok(read_photo(path)?.prepare(renderer))
}

/// Read and decode a photo, but do not [prepare](LoadedPhoto::prepare) it yet.
pub fn read_photo(path: &Path) -> Result<LoadedPhoto, ServiceError> {
    info!(path = %path.display(), "Opening image");

    let format = supported_format(path)?;
    // Before reading it, in case it changes meanwhile.
    let state = file_state(path);
    let DecodedImage {
        image,
        look,
        metadata,
        gain_map,
    } = decode_image(path)?;
    // Read the database on the worker thread. Detection itself happens in `open_loaded`,
    // so a cached read cannot retain a stale result after profiles are imported.
    drop(LensDatabase::shared());
    let info = photo_info(path)?;
    // A damaged sidecar is not a reason not to open the photo.
    let mut found = find_metadata(path, &info);
    let (captured_at, has_capture_time, details) = capture_time_with_details(
        path,
        found.metadata.captured_at,
        found.metadata.capture_time_is_estimated,
        found.metadata.capture_time_details.take(),
    );
    found.metadata.capture_time_is_estimated = captured_at.is_some() && !has_capture_time;
    found.metadata.capture_time_details = details;
    Ok(LoadedPhoto {
        is_processed: info.is_processed,
        path: path.to_path_buf(),
        format,
        file_hash: compute_file_hash(path)?,
        captured_at,
        has_capture_time,
        found,
        photo: Photo::new(image, look).with_gain_map(gain_map),
        metadata,
        state,
    })
}

/// Start editing a loaded photo. Adds it to the catalog or restores its saved
/// edits. This is fast.
///
/// `variant` chooses one of its virtual copies. The default is the first entry.
pub fn open_loaded(
    catalog: Option<&Catalog>,
    loaded: LoadedPhoto,
    variant: Option<ImageId>,
) -> Result<ImageSession, ServiceError> {
    let shot = loaded.metadata.shot();
    let camera = camera_info(&shot);
    let LoadedPhoto { path, format, .. } = loaded;
    let [width, height] = loaded.photo.size();

    let variants = match catalog {
        Some(catalog) => catalog.list_variants(&path)?,
        None => Vec::new(),
    };
    let existing = variants.first().cloned();
    // A queued load must not recreate a catalog entry after its selected
    // variant was removed (for example, by the confirmed trash workflow).
    if catalog.is_some() && variant.is_some() && existing.is_none() {
        return Err(ServiceError::FileMissing(path));
    }
    let mut develop_report = None;
    let (image_ref, graph) = match (catalog, existing) {
        (Some(catalog), Some(existing)) => {
            // Refresh every variant that needs it, but let the catalog compare each row's hash
            // with the opened file before associating time, details, or camera metadata.
            let needs_refresh = variants.iter().any(|image| {
                let hash_matches = image.file_hash == loaded.file_hash;
                (image.width, image.height) != (width, height)
                    || image.captured_at.is_none()
                    || (image.camera.is_none() && hash_matches)
                    || (image
                        .capture_time_details
                        .as_ref()
                        .is_none_or(|details| details.original.is_none())
                        && hash_matches)
            });
            if needs_refresh {
                catalog.update_file_info(
                    &path,
                    [width, height],
                    FileCaptureTime {
                        captured_at: loaded.captured_at,
                        has_capture_time: loaded.has_capture_time,
                        details: loaded.found.metadata.capture_time_details.as_ref(),
                        file_hash: &loaded.file_hash,
                    },
                    Some(&camera),
                )?;
            }
            catalog.get_image(variant.unwrap_or(existing.id))?
        }
        (catalog, _) => {
            let (profile, start) = if format.is_raw() {
                let camera = (shot.camera_maker.as_deref(), shot.camera.as_deref());
                (
                    starting_profile(camera.0, camera.1),
                    if loaded.is_processed {
                        StartingDetail::default()
                    } else {
                        starting_detail(shot.iso)
                    },
                )
            } else {
                (CameraProfile::Standard, StartingDetail::default())
            };
            let start_lens = if format.is_raw() {
                starting_lens(
                    &shot,
                    loaded.metadata.lens_profile().cloned(),
                    [width, height],
                )
            } else {
                None
            };
            let mut image_ref = ImageRef::new(path, width, height, format, loaded.file_hash);
            image_ref.captured_at = loaded.captured_at;
            image_ref.has_capture_time = loaded.has_capture_time;
            image_ref.capture_time_details = loaded.found.metadata.capture_time_details.clone();
            image_ref.camera = Some(camera);
            if let Some(catalog) = catalog {
                let id = image_ref.id;
                let mut graph =
                    EditGraph::starting_with(id, start).with_start_lens(start_lens.clone());
                graph.profile = profile;
                let is_changed = graph.profile != CameraProfile::Standard;
                let has_edits = loaded.found.metadata.edits.is_some();
                let mut has_added_edits = is_changed && !has_edits;
                if !has_edits && let Some(outcome) = map_develop(&loaded.found, &graph) {
                    develop_report = Some(outcome.report.clone());
                    let applied = outcome.report.applicable && outcome.report.has_mapped_fields();
                    if applied {
                        graph = outcome.graph;
                        has_added_edits = is_changed || !graph.is_unedited();
                    }
                } else if has_edits && let Some(bag) = &loaded.found.develop {
                    develop_report =
                        Some(lumenark_core::skipped_lightroom_global(&graph, bag).report);
                }
                warn_custom_metadata_issues(&loaded.found.custom_metadata_issues);
                warn_comment_issues(&loaded.found.comment_issues);
                let photo = NewPhoto {
                    image: image_ref,
                    subfolders: Vec::new(),
                    metadata: loaded.found.metadata,
                    has_sidecar: loaded.found.has_sidecar,
                    has_own_description: false,
                    added_keywords: Vec::new(),
                    added_edits: (has_added_edits && !has_edits).then_some(graph),
                    start,
                    start_lens,
                    custom_metadata: loaded.found.custom_metadata,
                };
                let report = catalog.add_photos_with_custom_metadata(&[photo], None)?;
                warn_custom_metadata_issues(&report.issues);
                catalog.get_image(id)?
            } else {
                image_ref.description = loaded.found.metadata.description.clone();
                image_ref.has_capture_time = loaded.has_capture_time;
                let mut graph =
                    EditGraph::starting_with(image_ref.id, start).with_start_lens(start_lens);
                graph.profile = profile;
                if loaded.found.metadata.edits.is_none()
                    && let Some(outcome) = map_develop(&loaded.found, &graph)
                {
                    develop_report = Some(outcome.report.clone());
                    if outcome.report.applicable && outcome.report.has_mapped_fields() {
                        graph = outcome.graph;
                    }
                }
                (image_ref, graph)
            }
        }
    };
    // A damaged or older saved graph must not silently render without its lens correction.
    validate_lens_correction(&graph.lens, [width, height])?;
    if let Some(catalog) = catalog
        && let Err(e) = catalog.set_focus(&image_ref.path, loaded.metadata.focus())
    {
        // Photos of earlier versions were not read for it. It is known for this session.
        warn!(error = %e, "Failed to store the autofocus points");
    }
    let history = match catalog {
        Some(catalog) => History::load_from(catalog, image_ref.id, &graph)?,
        None => History::fresh(&graph),
    };
    // Use the current registry, which may have changed since this photo was read or read ahead.
    let detected_lens = LensDatabase::shared()
        .find(&shot)
        .map(|lens| lens.name.clone());
    let mut session = ImageSession::new(
        image_ref,
        graph,
        loaded.photo,
        loaded.metadata,
        detected_lens,
        history,
    );
    session.set_develop_report(develop_report);
    Ok(session)
}

/// When a photo was taken. Uses the modification time of the file if the camera did
/// not store it.
pub(crate) fn capture_time(path: &Path, stored: Option<NaiveDateTime>) -> Option<NaiveDateTime> {
    let modified = || {
        let time = std::fs::metadata(path).ok()?.modified().ok()?;
        Some(DateTime::<Local>::from(time).naive_local())
    };
    stored.or_else(modified)
}

/// The effective local capture time, whether it is known, and details of that same value.
pub(crate) fn capture_time_with_details(
    path: &Path,
    stored: Option<NaiveDateTime>,
    is_estimated: bool,
    details: Option<CaptureTimeDetails>,
) -> (Option<NaiveDateTime>, bool, Option<CaptureTimeDetails>) {
    let captured_at = capture_time(path, stored);
    let has_capture_time = stored.is_some() && !is_estimated;
    let details = captured_at.map(|local| {
        if stored.is_some() {
            details.unwrap_or_else(|| {
                let provenance = if is_estimated {
                    CaptureTimeProvenance::FileModified
                } else {
                    CaptureTimeProvenance::Legacy
                };
                CaptureTimeDetails::from_source(
                    local,
                    has_capture_time,
                    None,
                    None,
                    provenance,
                    local.format("%Y-%m-%dT%H:%M:%S").to_string(),
                )
            })
        } else {
            CaptureTimeDetails::from_source(
                local,
                false,
                None,
                None,
                CaptureTimeProvenance::FileModified,
                local.format("%Y-%m-%dT%H:%M:%S").to_string(),
            )
        }
    });
    (captured_at, has_capture_time, details)
}

/// The format of a photo or video that the library can contain.
pub(crate) fn library_format(path: &Path) -> Result<ImageFormat, ImageError> {
    let extension = path.extension().and_then(|extension| extension.to_str());
    match extension.and_then(ImageFormat::from_extension) {
        Some(format) if format.is_video() => Ok(format),
        _ => supported_format(path),
    }
}

/// The format of a photo that can be edited.
pub(crate) fn supported_format(path: &Path) -> Result<ImageFormat, ImageError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    ImageFormat::from_extension(ext)
        .filter(ImageFormat::is_supported)
        .ok_or_else(|| ImageError::UnsupportedFormat(ext.to_string()))
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    #[test]
    fn test_capture_time_fallback_and_legacy_provenance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        std::fs::write(&path, "photo").unwrap();
        let (modified, is_known, details) = capture_time_with_details(&path, None, false, None);
        assert!(modified.is_some() && !is_known);
        let details = details.unwrap();
        assert_eq!(details.provenance, CaptureTimeProvenance::FileModified);
        assert_eq!(details.offset_seconds, None);
        assert!(!details.original.unwrap().has_capture_time);

        let stored = DateTime::UNIX_EPOCH.naive_utc();
        let (effective, is_known, details) =
            capture_time_with_details(&path, Some(stored), false, None);
        assert_eq!(effective, Some(stored));
        assert!(is_known);
        let details = details.unwrap();
        assert_eq!(details.provenance, CaptureTimeProvenance::Legacy);
        assert!(details.original.unwrap().has_capture_time);

        let (_, is_known, details) = capture_time_with_details(&path, Some(stored), true, None);
        assert!(!is_known);
        assert_eq!(
            details.unwrap().provenance,
            CaptureTimeProvenance::FileModified
        );
    }

    #[test]
    fn single_open_preserves_foreign_develop_compatibility_report() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lightroom.png");
        RgbImage::from_pixel(6, 4, Rgb([100; 3]))
            .save(&path)
            .unwrap();
        let sidecar = dir.path().join("lightroom.png.xmp");
        std::fs::write(
            &sidecar,
            include_str!("../tests/fixtures/lightroom-global.xmp"),
        )
        .unwrap();
        let original_photo = std::fs::read(&path).unwrap();
        let original_sidecar = std::fs::read(&sidecar).unwrap();

        let session = open_image(None, &Renderer::cpu(), &path).unwrap();

        assert_eq!(session.graph().base.light.exposure, 0.5);
        assert_eq!(session.graph().base.light.contrast, -20.0);
        let report = session.develop_report().unwrap();
        assert!(report.applicable);
        assert!(report.has_mapped_fields());
        assert_eq!(report.mapped.len(), 15);
        assert!(report.issues.iter().any(|issue| {
            issue.property == "crs:FutureSetting"
                && issue.kind == lumenark_core::DevelopIssueKind::UnsupportedField
        }));
        let summary = report.summary(session.image_ref().id, true);
        assert!(summary.applied);
        assert_eq!(summary.mapped, 15);
        assert_eq!(std::fs::read(&path).unwrap(), original_photo);
        assert_eq!(std::fs::read(&sidecar).unwrap(), original_sidecar);
    }

    /// The headline scenario of the history stack: edits are undone after the
    /// photo was closed and reopened, and the undo itself survives a reopen.
    #[test]
    fn test_undo_after_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        RgbImage::from_pixel(6, 4, Rgb([100; 3]))
            .save(&path)
            .unwrap();
        let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
        let renderer = Renderer::cpu();

        // Open, edit, and save.
        let loaded = load_photo(&renderer, &path).unwrap();
        let mut session = open_loaded(Some(&catalog), loaded, None).unwrap();
        session.graph_mut().base.light.exposure = 1.0;
        session.finish_step();
        session.save(&catalog).unwrap();

        // Reopen: the history is restored, and undo returns to the import state.
        let loaded = load_photo(&renderer, &path).unwrap();
        let mut session = open_loaded(Some(&catalog), loaded, None).unwrap();
        assert_eq!(session.graph().base.light.exposure, 1.0);
        assert!(session.can_undo());
        assert!(session.undo());
        assert_eq!(session.graph().base.light.exposure, 0.0);
        session.save(&catalog).unwrap();

        // Reopen again: the undo was persisted, and redo is offered.
        let loaded = load_photo(&renderer, &path).unwrap();
        let session = open_loaded(Some(&catalog), loaded, None).unwrap();
        assert_eq!(session.graph().base.light.exposure, 0.0);
        assert!(session.can_redo());
        assert!(!session.can_undo());
    }

    #[test]
    fn legacy_open_refreshes_camera_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.png");
        RgbImage::from_pixel(6, 4, Rgb([100; 3]))
            .save(&path)
            .unwrap();
        let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
        let mut legacy = ImageRef::new(
            path.clone(),
            6,
            4,
            ImageFormat::Png,
            compute_file_hash(&path).unwrap(),
        );
        legacy.captured_at = Some(chrono::DateTime::UNIX_EPOCH.naive_utc());
        legacy.has_capture_time = true;
        catalog.insert_image(&legacy).unwrap();
        assert_eq!(legacy.camera, None);

        let loaded = load_photo(&Renderer::cpu(), &path).unwrap();
        let session = open_loaded(Some(&catalog), loaded, None).unwrap();

        assert_eq!(
            session.image_ref().camera,
            Some(lumenark_core::CameraInfo::default())
        );
        let (stored, _) = catalog.get_image(legacy.id).unwrap();
        assert_eq!(stored.camera, Some(lumenark_core::CameraInfo::default()));
        assert_eq!(stored.captured_at, legacy.captured_at);
        assert!(stored.has_capture_time);
        assert_eq!(
            stored.capture_time_details.unwrap().provenance,
            CaptureTimeProvenance::Legacy
        );
    }

    #[test]
    fn changed_legacy_open_does_not_mix_camera_with_old_hash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("changed-legacy.png");
        RgbImage::from_pixel(6, 4, Rgb([100; 3]))
            .save(&path)
            .unwrap();
        let original_hash = compute_file_hash(&path).unwrap();
        let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
        let mut legacy = ImageRef::new(path.clone(), 6, 4, ImageFormat::Png, original_hash.clone());
        legacy.captured_at = Some(chrono::DateTime::UNIX_EPOCH.naive_utc());
        legacy.has_capture_time = true;
        legacy.capture_time_details = Some(CaptureTimeDetails::from_source(
            legacy.captured_at.unwrap(),
            true,
            Some(7_200),
            Some("Europe/Helsinki".into()),
            CaptureTimeProvenance::Exif,
            "old raw".into(),
        ));
        catalog.insert_image(&legacy).unwrap();

        // Same dimensions, different bytes and therefore a different identity.
        RgbImage::from_pixel(6, 4, Rgb([200; 3]))
            .save(&path)
            .unwrap();
        let loaded = load_photo(&Renderer::cpu(), &path).unwrap();
        let session = open_loaded(Some(&catalog), loaded, None).unwrap();

        assert_eq!(session.image_ref().camera, None);
        let (stored, _) = catalog.get_image(legacy.id).unwrap();
        assert_eq!(stored.camera, None);
        assert_eq!(stored.file_hash, original_hash);
        assert_ne!(stored.file_hash, compute_file_hash(&path).unwrap());
        assert_eq!(stored.captured_at, legacy.captured_at);
        assert!(stored.has_capture_time);
        assert_eq!(stored.capture_time_details, legacy.capture_time_details);
    }

    #[test]
    fn selected_variant_is_refreshed_when_its_details_are_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("variant.png");
        RgbImage::from_pixel(6, 4, Rgb([100; 3]))
            .save(&path)
            .unwrap();
        let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
        let mut first = ImageRef::new(
            path.clone(),
            6,
            4,
            ImageFormat::Png,
            compute_file_hash(&path).unwrap(),
        );
        first.captured_at = Some(chrono::DateTime::UNIX_EPOCH.naive_utc());
        first.has_capture_time = true;
        first.camera = Some(lumenark_core::CameraInfo::default());
        catalog.insert_image(&first).unwrap();
        let copy = catalog.create_variant(first.id).unwrap();
        let first_details = CaptureTimeDetails::from_source(
            first.captured_at.unwrap(),
            true,
            Some(7_200),
            Some("Europe/Helsinki".into()),
            CaptureTimeProvenance::Exif,
            "first raw".into(),
        );
        catalog
            .set_capture_times(&[(
                first.id,
                lumenark_catalog::CaptureTimeUpdate {
                    time: first.captured_at.unwrap(),
                    is_known: true,
                    details: Some(first_details.clone()),
                },
            )])
            .unwrap();
        assert_eq!(copy.capture_time_details, None);

        let loaded = load_photo(&Renderer::cpu(), &path).unwrap();
        let session = open_loaded(Some(&catalog), loaded, Some(copy.id)).unwrap();
        assert_eq!(session.image_ref().id, copy.id);
        assert!(session.image_ref().capture_time_details.is_some());
        assert_eq!(
            catalog.image(first.id).unwrap().capture_time_details,
            Some(first_details)
        );
        assert!(
            catalog
                .image(copy.id)
                .unwrap()
                .capture_time_details
                .is_some()
        );
    }

    #[test]
    fn stale_variant_is_not_reimported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        RgbImage::from_pixel(6, 4, Rgb([100; 3]))
            .save(&path)
            .unwrap();
        let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
        let renderer = Renderer::cpu();
        let loaded = load_photo(&renderer, &path).unwrap();
        let session = open_loaded(Some(&catalog), loaded, None).unwrap();
        let id = session.image_ref().id;
        catalog.delete_images(&[id]).unwrap();

        let loaded = load_photo(&renderer, &path).unwrap();
        let result = open_loaded(Some(&catalog), loaded, Some(id));
        assert!(matches!(result, Err(ServiceError::FileMissing(_))));
        assert_eq!(catalog.count().unwrap(), 0);
    }

    #[test]
    fn test_brighter_highlights_stay_in_opened_and_exported_photos() {
        use lumenark_image::{BitDepth, EncodeOptions, LinearImage, Metadata, OutputColor};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("phone.jpg");
        let image = |light: f32| {
            let mut pixels =
                image::Rgba32FImage::from_pixel(16, 8, image::Rgba([0.2, 0.2, 0.2, 1.0]));
            for x in 0..8 {
                (0..8)
                    .for_each(|y| pixels.put_pixel(x, y, image::Rgba([light, light, light, 1.0])));
            }
            LinearImage::from_rgba32f(pixels)
        };
        let options = EncodeOptions {
            color: OutputColor::Standard(lumenark_core::ColorSpace::Srgb),
            jpeg_quality: 95,
            bit_depth: BitDepth::Eight,
            is_hdr: true,
        };
        let metadata = Metadata::default();
        let write = |standard: &LinearImage, bright: &LinearImage, path: &Path| {
            lumenark_image::encode_hdr_image(
                Some(standard),
                bright,
                &metadata,
                path,
                options.clone(),
            )
            .unwrap();
        };
        write(&image(1.0), &image(2.0), &path);

        let renderer = Renderer::cpu();
        let photo = load_photo(&renderer, &path).unwrap().photo;
        assert!((photo.brighter_stops().unwrap() - 1.0).abs() < 0.05);
        let graph = lumenark_core::EditGraph::new(ImageId::new());
        let standard = renderer.render_full(&photo, &graph).unwrap();
        let bright = renderer.render_full_bright(&photo, &graph).unwrap();
        assert!(standard.get(2, 4)[1] <= 1.01);
        assert!((bright.get(2, 4)[1] - 2.0).abs() < 0.05);
        assert!((bright.get(13, 4)[1] - 0.2).abs() < 0.02);

        // Exported and opened again.
        let copy = dir.path().join("copy.jpg");
        write(&standard, &bright, &copy);
        let copy = open_image(None, &renderer, &copy).unwrap();
        assert!((copy.brighter_stops().unwrap() - 1.0).abs() < 0.05);
    }
}
