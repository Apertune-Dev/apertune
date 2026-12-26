//! Collects what a photo and its sidecar say when it is added to the library.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use lumenark_catalog::{Catalog, CatalogError, PhotoMetadata};
use lumenark_core::{
    CameraInfo, CustomMetadataField, CustomMetadataIssue, Description, DevelopMappingOutcome,
    DevelopPropertyBag, EditGraph, LensProfile, StartingDetail, compute_file_hash,
    map_lightroom_global,
};
use lumenark_image::{PhotoInfo, Shot, photo_info};
use tracing::warn;

use crate::error::ServiceError;
use crate::import::photo_import::FailedFile;
use crate::metadata::sidecar;
use crate::metadata::xmp::{Sidecar, read};

#[derive(Debug, Clone, Default)]
pub(crate) struct FoundMetadata {
    pub metadata: PhotoMetadata,
    pub has_sidecar: bool,
    /// Whether a template added something.
    pub has_own_description: bool,
    /// What the user chose for the photos of an import.
    pub added_keywords: Vec<Vec<String>>,
    pub added_edits: Option<EditGraph>,
    pub start: StartingDetail,
    pub start_lens: Option<LensProfile>,
    /// Applications with edits that cannot be used here.
    pub foreign_edits: Vec<&'static str>,
    /// Foreign develop properties from the selected XMP source.
    pub develop: Option<DevelopPropertyBag>,
    /// Supported custom definitions and values from the selected XMP source.
    pub custom_metadata: Vec<CustomMetadataField>,
    /// Custom entries that were not applied exactly as written.
    pub custom_metadata_issues: Vec<CustomMetadataIssue>,
    /// Comment envelopes that could not be read. Standard metadata is still imported.
    pub comment_issues: Vec<FailedFile>,
    /// A sidecar that could not be read.
    pub failed: Option<FailedFile>,
}

/// Keep the file-derived camera subset that the catalog can search.
pub(crate) fn camera_info(shot: &Shot) -> CameraInfo {
    CameraInfo {
        maker: shot.camera_maker.clone(),
        model: shot.camera.clone(),
        lens: shot.lens.clone(),
    }
}

/// Map the selected foreign source onto a starting or current graph.
/// The input graph is never changed by this helper.
pub(crate) fn map_develop(
    found: &FoundMetadata,
    base: &EditGraph,
) -> Option<DevelopMappingOutcome> {
    found
        .develop
        .as_ref()
        .map(|bag| map_lightroom_global(base, bag))
}

/// Read the sidecar of a photo, XMP inside of the photo, and its EXIF data.
///
/// The first one with a rating, a label, keywords, or edits provides all of them, because the
/// others could be older. Each one can add texts, the location, and the capture time.
pub(crate) fn find_metadata(path: &Path, info: &PhotoInfo) -> FoundMetadata {
    let mut found = FoundMetadata::default();
    match sidecar::read_for(path) {
        Ok(Some((sidecar_path, sidecar))) => {
            found.has_sidecar = true;
            if let Some(issue) = comment_issue(&sidecar_path, &sidecar) {
                found.comment_issues.push(issue);
            }
            found.metadata = sidecar.metadata;
            found.foreign_edits = sidecar.foreign_edits;
            found.develop = sidecar.develop;
            found.custom_metadata = sidecar.custom.fields;
            found.custom_metadata_issues = sidecar.custom.issues;
        }
        Ok(None) => {}
        Err(e) => found.failed = Some(e),
    }
    let embedded = read_embedded(path, info);
    if !found.has_sidecar {
        if let Some(issue) = comment_issue(path, &embedded) {
            found.comment_issues.push(issue);
        }
        found.foreign_edits = embedded.foreign_edits;
        found.metadata = embedded.metadata;
        found.develop = embedded.develop;
        found.custom_metadata = embedded.custom.fields;
        found.custom_metadata_issues = embedded.custom.issues;
        if info.xmp.is_none() {
            let rating = info.exif.rating.unwrap_or_default();
            found.metadata.rating = rating.min(lumenark_core::MAX_RATING);
        }
    } else {
        fill(&mut found.metadata, embedded.metadata);
    }
    fill(&mut found.metadata, exif_metadata(info));
    found
}

/// Add what the photo says to the metadata of its sidecar.
pub(crate) fn fill_from_photo(metadata: &mut PhotoMetadata, path: &Path, info: &PhotoInfo) {
    fill(metadata, read_embedded(path, info).metadata);
    fill(metadata, exif_metadata(info));
}

fn comment_issue(path: &Path, sidecar: &Sidecar) -> Option<FailedFile> {
    sidecar.comments.issue.as_ref().map(|reason| FailedFile {
        path: path.to_path_buf(),
        reason: reason.clone(),
    })
}

fn read_embedded(path: &Path, info: &PhotoInfo) -> Sidecar {
    let embedded = info.xmp.as_deref().map(read).transpose();
    let embedded = embedded.unwrap_or_else(|e| {
        warn!(path = %path.display(), error = %e, "Failed to read XMP of the photo");
        None
    });
    embedded.unwrap_or_default()
}

fn exif_metadata(info: &PhotoInfo) -> PhotoMetadata {
    let exif = info.exif.clone();
    PhotoMetadata {
        // Without the description, which many cameras fill with their name.
        description: Description {
            title: exif.title,
            copyright: exif.copyright,
            creator: exif.creator,
            location: exif.location,
            ..Description::default()
        },
        captured_at: exif.captured_at,
        capture_time_details: exif.capture_time_details,
        ..PhotoMetadata::default()
    }
}

fn fill(metadata: &mut PhotoMetadata, other: PhotoMetadata) {
    metadata.description.fill(other.description);
    if metadata.captured_at.is_none() && other.captured_at.is_some() {
        metadata.captured_at = other.captured_at;
        metadata.capture_time_details = other.capture_time_details;
        metadata.capture_time_is_estimated = other.capture_time_is_estimated;
    }
}

/// Read descriptions of photos that were added by versions without them. Returns how many were
/// read. Photos that are missing at the moment are tried again the next time.
///
/// Sidecars are not used, because only the user decides when to read them again (ADR-027).
pub fn read_missing_descriptions(
    catalog: &Catalog,
    is_cancelled: &AtomicBool,
) -> Result<usize, ServiceError> {
    const BATCH: usize = 50;
    let (mut count, mut last) = (0, None);
    loop {
        let photos = catalog.photos_without_description(last, BATCH)?;
        let Some((id, _, _)) = photos.last() else {
            return Ok(count);
        };
        last = Some(*id);
        for (id, path, expected_hash) in photos {
            if is_cancelled.load(Ordering::Relaxed) {
                return Ok(count);
            }
            if !path.is_file() {
                continue;
            }
            let mut metadata = PhotoMetadata::default();
            match photo_info(&path) {
                Ok(info) => fill_from_photo(&mut metadata, &path, &info),
                // Trying again would not help.
                Err(e) => warn!(path = %path.display(), error = %e, "Failed to read photo"),
            }
            match compute_file_hash(&path) {
                Ok(actual_hash) if actual_hash == expected_hash => {}
                Ok(_) => {
                    warn!(path = %path.display(), "Skipped metadata of a replacement file");
                    continue;
                }
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "Failed to hash photo");
                    continue;
                }
            }
            match catalog.fill_description(id, &metadata, &expected_hash) {
                Ok(()) => count += 1,
                // The user removed the photo.
                Err(CatalogError::ImageNotFound(_)) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}
