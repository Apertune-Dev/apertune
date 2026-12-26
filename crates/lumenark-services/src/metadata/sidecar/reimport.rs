//! Previewed and confirmed sidecar re-import, including foreign develop mappings.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::PathBuf;

use lumenark_catalog::{Catalog, HistorySave, PhotoMetadata};
use lumenark_core::{
    CustomMetadataField, CustomMetadataIssue, DevelopMappingOutcome, EditGraph, ImageId,
    map_lightroom_global, skipped_lightroom_global,
};
use lumenark_image::photo_info;

use crate::develop::history::History;
use crate::error::ServiceError;
use crate::import::photo_import::FailedFile;
use crate::import::photo_metadata::fill_from_photo;
use crate::metadata::custom_metadata::custom_metadata_projection;

use super::{ReimportReport, find, is_first, is_of_other_copy, metadata_of, read_file_hashed};

/// Everything needed to show and later confirm one photo's re-import.
#[derive(Debug, Clone)]
pub struct DevelopReimportPreview {
    pub image_id: ImageId,
    pub path: PathBuf,
    /// The native graph to apply, if the sidecar contains one.
    pub native_graph: Option<EditGraph>,
    /// The foreign mapping and its compatibility report, if foreign properties exist.
    pub develop: Option<DevelopMappingOutcome>,
    /// Custom entries that were not applied exactly as their XMP entries described.
    pub custom_metadata_issues: Vec<CustomMetadataIssue>,
    /// A comment envelope that could not be read; its entries were not partially imported.
    pub comment_issues: Vec<FailedFile>,
    sidecar_path: PathBuf,
    sidecar_hash: String,
    current_graph: EditGraph,
    current_metadata: PhotoMetadata,
    current_custom: Vec<CustomMetadataField>,
    metadata: PhotoMetadata,
    custom: Vec<CustomMetadataField>,
}

/// The result of reading sidecars before asking the user for confirmation.
#[derive(Debug, Clone, Default)]
pub struct DevelopReimportPreviewReport {
    pub photos: Vec<DevelopReimportPreview>,
    pub without_sidecar: usize,
    pub edits_of_others: usize,
    pub failed: Vec<FailedFile>,
}

/// Read and calculate a re-import without changing the catalog or any files.
pub fn preview_develop_reimport(
    catalog: &Catalog,
    ids: &[ImageId],
) -> Result<DevelopReimportPreviewReport, ServiceError> {
    let mut report = DevelopReimportPreviewReport::default();
    for id in ids {
        let (image, graph) = catalog.get_image(*id)?;
        if !is_first(catalog, &image)? {
            report.without_sidecar += 1;
            continue;
        }
        let Some(sidecar_path) = find(&image.path).into_iter().next() else {
            report.without_sidecar += 1;
            continue;
        };
        let (mut sidecar, sidecar_hash) = match read_file_hashed(&sidecar_path) {
            Ok(read) => read,
            Err(error) => {
                report.failed.push(FailedFile {
                    path: sidecar_path,
                    reason: error.to_string(),
                });
                continue;
            }
        };
        if is_of_other_copy(&image, &sidecar) && sidecar.metadata.edits.take().is_some() {
            report.edits_of_others += 1;
        }
        let custom = sidecar.custom.fields.clone();
        let custom_metadata_issues = sidecar.custom.issues.clone();
        let comment_issues = sidecar
            .comments
            .issue
            .as_ref()
            .map(|reason| FailedFile {
                path: sidecar_path.clone(),
                reason: reason.clone(),
            })
            .into_iter()
            .collect();
        let mut metadata = sidecar.metadata.clone();
        // Like when importing it. Failure to decode the photo does not erase
        // the description already in the catalog.
        match photo_info(&image.path) {
            Ok(info) => fill_from_photo(&mut metadata, &image.path, &info),
            Err(_) => metadata.description.fill(image.description.clone()),
        }
        let native_graph = metadata.edits.clone();
        let develop = sidecar.develop.as_ref().map(|bag| {
            if native_graph.is_some() {
                skipped_lightroom_global(&graph, bag)
            } else {
                map_lightroom_global(&graph, bag)
            }
        });
        let current_metadata = metadata_of(Some(catalog), (&image, &graph))?;
        let current_custom = custom_metadata_projection(catalog, *id)?;
        report.photos.push(DevelopReimportPreview {
            image_id: *id,
            path: image.path.clone(),
            native_graph,
            develop,
            custom_metadata_issues,
            comment_issues,
            sidecar_path,
            sidecar_hash,
            current_graph: graph,
            current_metadata,
            current_custom,
            metadata,
            custom,
        });
    }
    Ok(report)
}

/// Apply a preview after proving that every sidecar and catalog state is still current.
///
/// The complete batch is preflighted before the first write. A stale preview
/// therefore cannot partially overwrite a newer sidecar or newer catalog work.
pub fn reimport_sidecars_confirmed(
    catalog: &Catalog,
    preview: &DevelopReimportPreviewReport,
) -> Result<ReimportReport, ServiceError> {
    let mut seen = HashSet::new();
    for item in &preview.photos {
        if !seen.insert(item.image_id) {
            return Err(ServiceError::InvalidParameter(format!(
                "The re-import preview contains {} more than once",
                item.image_id
            )));
        }
        let (image, graph) = catalog.get_image(item.image_id)?;
        let current_metadata = metadata_of(Some(catalog), (&image, &graph))?;
        let current_custom = custom_metadata_projection(catalog, item.image_id)?;
        if image.path != item.path
            || graph != item.current_graph
            || current_metadata != item.current_metadata
            || current_custom != item.current_custom
            || !sidecar_is_current(item)?
        {
            return Err(ServiceError::ReimportChanged(item.path.clone()));
        }
    }

    let mut report = ReimportReport {
        without_sidecar: preview.without_sidecar,
        edits_of_others: preview.edits_of_others,
        failed: preview.failed.clone(),
        ..ReimportReport::default()
    };
    for item in &preview.photos {
        let (_, current_graph) = catalog.get_image(item.image_id)?;
        if let Some(native) = &item.native_graph {
            save_graph(catalog, item.image_id, &current_graph, native.clone())?;
        } else if let Some(outcome) = &item.develop {
            let applied = outcome.report.applicable && outcome.report.has_mapped_fields();
            if applied {
                save_graph(
                    catalog,
                    item.image_id,
                    &current_graph,
                    outcome.graph.clone(),
                )?;
            }
        }
        report
            .custom_metadata_issues
            .extend(item.custom_metadata_issues.iter().cloned());
        report
            .comment_issues
            .extend(item.comment_issues.iter().cloned());
        let imported =
            catalog.replace_metadata_with_custom(item.image_id, &item.metadata, &item.custom)?;
        report.custom_metadata_issues.extend(imported.issues);
        if let Some(outcome) = &item.develop {
            let applied = outcome.report.applicable && outcome.report.has_mapped_fields();
            report
                .develop
                .push(outcome.report.summary(item.image_id, applied));
        }
        report.replaced.push(item.image_id);
    }
    Ok(report)
}

fn sidecar_is_current(item: &DevelopReimportPreview) -> Result<bool, ServiceError> {
    if find(&item.path).into_iter().next().as_ref() != Some(&item.sidecar_path) {
        return Ok(false);
    }
    let bytes = match std::fs::read(&item.sidecar_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    Ok(blake3::hash(&bytes).to_hex().to_string() == item.sidecar_hash)
}

/// Save a changed graph as one ordinary history transition.
fn save_graph(
    catalog: &Catalog,
    id: ImageId,
    current: &EditGraph,
    mut graph: EditGraph,
) -> Result<bool, ServiceError> {
    graph.image_id = id;
    if graph == *current {
        return Ok(false);
    }
    let mut history = History::load_from(catalog, id, current)?;
    if !history.finish_step(&graph) {
        return Ok(false);
    }
    let (new_entries, renamed) = history.pending_save();
    let save = HistorySave {
        graph: &graph,
        position: history.current_position(),
        new_entries: &new_entries,
        renamed: &renamed,
    };
    catalog.save_history(id, &save)?;
    Ok(true)
}
