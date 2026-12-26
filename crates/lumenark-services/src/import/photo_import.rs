//! Adding many photos to the library, from folders, cameras, and memory cards.
//!
//! This is the only place that puts photos into folders on disk (ADR-015).
//!
//! [`ImportJob`] is here. [`sources`] finds memory cards and the files on them, [`files`] copies and
//! removes files, and [`report`] says what happened. [`recorded`] runs imports that can continue after
//! they were interrupted, which imports from a [`camera`] always are.

mod camera;
mod crash;
mod files;
mod recorded;
mod report;
mod sources;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use chrono::{Datelike, NaiveDateTime};
use lumenark_catalog::{Catalog, Companion, KeptGroup, NewFile, NewPhoto};
use lumenark_core::{
    DescriptionTemplate, DevelopImportSummary, EditGraph, FolderId, ImageId, ImageRef,
    PerceptualHash, compute_file_hash,
};
use lumenark_image::photo_info;
use tracing::{info, warn};

use crate::add_ons::look_library::starting_profile;
use crate::develop::preset::CopiedAdjustments;
use crate::develop::starting_detail::starting_detail;
use crate::develop::starting_lens::starting_lens;
use crate::error::ServiceError;
use crate::import::jobs::{ActiveJob, ImportOutcome, ImportStep, StoringStep};
use crate::import::photo_metadata::{FoundMetadata, camera_info, find_metadata, map_develop};
use crate::import::usb_camera::UsbCamera;
use crate::library::pairs::{fill_missing, pair_files};
use crate::metadata::sidecar::metadata_of;
use crate::open_photo::{capture_time_with_details, library_format};

pub(crate) use crash::{Reached, reached};
use files::{
    StoredFile, StoredWithSidecars, copy_sidecars, copy_verified, hash_file, remove_source,
    remove_with_sidecars,
};
pub use recorded::ImportJobRun;
pub use report::{FailedFile, ImportProgress, ImportReport, ImportedPhoto};
use sources::source_folders;
pub(crate) use sources::{
    CAMERA_FOLDER, VIDEO_FOLDER, find_at_source, find_photos, is_camera_data, is_video,
};
pub use sources::{find_devices, is_on_camera};

/// Where photos come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportSource {
    /// A folder on disk or on a memory card.
    Folder(PathBuf),
    Camera(UsbCamera),
}

/// What to import, and where to.
#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub source: ImportSource,
    /// Only for folders. A camera is always searched completely.
    pub include_subfolders: bool,
    /// Import only these, which are the paths of [`crate::ImportCandidate`]s. `None` imports
    /// everything.
    pub selection: Option<HashSet<PathBuf>>,
    /// Where to copy the files to. `None` leaves them where they are, which is not
    /// possible for photos on a camera.
    pub destination: Option<Destination>,
    /// Virtual folder to add the photos to.
    pub folder: Option<FolderId>,
    /// Name of a virtual folder inside of `folder`. It is created with the first photo, unless
    /// it exists.
    pub new_folder: Option<String>,
    /// Create virtual folders like the folders of the source.
    pub recreate_folders: bool,
    /// Creator and copyright for photos that have none.
    pub template: DescriptionTemplate,
    /// Make JPEG files a part of the RAW photo with the same name.
    pub combines_pairs: bool,
    /// Edits for new photos that have none.
    pub adjustments: Option<CopiedAdjustments>,
    /// Keywords for new photos, each with the names of those that contain it.
    pub keywords: Vec<Vec<String>>,
    /// What the user chose for photos that the library may have already. The keys are paths of
    /// [`crate::ImportCandidate`]s. Without a choice, only files with new content are imported.
    pub duplicates: HashMap<PathBuf, DuplicateAction>,
    pub comparison: ImportComparison,
}

/// What comparing new photos with the library before the import has shown, so that nobody has to do it
/// again. Without it, the import is the same.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportComparison {
    /// What photos look like, by the hash of their file. `None` if they show too little.
    pub perceptual_hashes: HashMap<String, Option<PerceptualHash>>,
    /// Files of the library that the user wants to keep next to a new photo, by the path of its
    /// [`crate::ImportCandidate`]. Only used for photos with [`DuplicateAction::KeepBoth`].
    pub kept_with: HashMap<PathBuf, Vec<PathBuf>>,
    /// New photos that the user wants to keep next to each other, by the paths of their
    /// [`crate::ImportCandidate`]s.
    pub kept_together: Vec<Vec<PathBuf>>,
}

/// What to do with a photo that the library may have already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DuplicateAction {
    /// Import it as another photo, even if the content is the same.
    KeepBoth,
    /// The photo with this file uses the imported file from now on. Its edits and metadata stay,
    /// and so does the file that it used before.
    Replace(PathBuf),
}

/// A folder on disk that photos are copied to.
#[derive(Debug, Clone, Default)]
pub struct Destination {
    pub path: PathBuf,
    /// Use subfolders for year, month, and day.
    pub by_date: bool,
    /// Delete each source file once its copy is verified and in the catalog.
    pub remove_source: bool,
}

/// An import that can run on another thread.
pub struct ImportJob {
    options: ImportOptions,
    /// A connection of its own, so that the app can use the catalog meanwhile.
    catalog: Catalog,
    /// Where to record what is done, if the import can continue after a restart.
    active: Option<RefCell<ActiveJob>>,
}

/// Whether an import with these options is possible. This is fast.
pub(crate) fn check_options(options: &ImportOptions) -> Result<(), ServiceError> {
    match &options.destination {
        None => match &options.source {
            ImportSource::Folder(path) if !is_on_camera(path) => Ok(()),
            _ => Err(ServiceError::DestinationRequired),
        },
        Some(destination) if !destination.path.is_absolute() => {
            Err(ServiceError::RelativeDestination)
        }
        Some(destination) if is_on_camera(&destination.path) => {
            Err(ServiceError::DestinationOnCamera)
        }
        _ => Ok(()),
    }
}

impl ImportJob {
    /// Check the options. This is fast.
    pub fn new(catalog: &Catalog, options: ImportOptions) -> Result<Self, ServiceError> {
        check_options(&options)?;
        let catalog = Catalog::open(catalog.path())?;
        catalog.set_patient()?;
        Ok(Self {
            options,
            catalog,
            active: None,
        })
    }

    /// Import the photos of a folder one after the other. A file that fails does not stop it.
    ///
    /// Fails only if the folder cannot be read. Photos of cameras need a [`crate::ImportJobStore`].
    pub fn run(self, progress: &ImportProgress) -> Result<ImportReport, ServiceError> {
        let mut report = ImportReport::default();
        let result = match &self.options.source {
            ImportSource::Folder(folder) => self.import_folder(folder, progress, &mut report),
            ImportSource::Camera(_) => Err(ServiceError::CameraNotRecorded),
        };
        match result {
            Err(e) if !progress.is_cancelled() => return Err(e),
            _ => {}
        }
        self.store_kept_together(&report.photos);
        report.is_cancelled = progress.is_cancelled();
        info!(
            added = report.added,
            duplicates = report.duplicates,
            failed = report.failed.len(),
            "Import finished"
        );
        Ok(report)
    }

    fn import_folder(
        &self,
        folder: &Path,
        progress: &ImportProgress,
        report: &mut ImportReport,
    ) -> Result<(), ServiceError> {
        let mut files = match &self.options.selection {
            Some(selection) => selection.iter().cloned().collect(),
            None => {
                let include_subfolders = self.options.include_subfolders;
                let found = find_at_source(folder, include_subfolders, progress)?;
                report.unsupported = found.unsupported;
                report.failed.extend(found.failed);
                found.files
            }
        };
        files.sort();
        progress.total.store(files.len(), Ordering::Relaxed);
        let mut pairs = ImportedPairs::new(&files, self.options.combines_pairs);
        files.sort_by_cached_key(|path| pairs.position_of(path));

        for path in files {
            if progress.is_cancelled() {
                break;
            }
            let origin = Origin {
                folders: source_folders(folder, &path),
                raw: pairs.raw_of(&path),
                choice: self.options.duplicates.get(&path),
                kept_with: self.kept_with(&path),
            };
            let imported = self.import_one(&path, origin, progress, report);
            match imported {
                Ok(ImportedFile { photo, stored, .. }) => {
                    report.photos.push(ImportedPhoto {
                        source: path.clone(),
                        path: photo.path.clone(),
                        is_new: photo.is_new,
                    });
                    pairs.add(&path, photo);
                    if let Some(stored) = stored
                        && self.removes_source()
                    {
                        remove_with_sidecars(path, stored, report);
                    }
                }
                Err(ServiceError::Cancelled) => break,
                Err(e) => report.add_failed(path, &e),
            }
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Photos that the user wants to keep next to the one from this path.
    fn kept_with(&self, path: &Path) -> &[PathBuf] {
        let kept_with = self.options.comparison.kept_with.get(path);
        kept_with.map_or(&[], Vec::as_slice)
    }

    /// Store what is known from comparing the photo with the library before the import. Nobody misses
    /// the photo only because this fails. The next search for similar photos finds out again then.
    fn store_comparison(&self, stored: &Path, file_hash: &str, kept_with: &[PathBuf]) {
        let hashes = &self.options.comparison.perceptual_hashes;
        if let Some(hash) = hashes.get(file_hash)
            && let Err(e) = self.catalog.set_perceptual_hash(file_hash, *hash)
        {
            warn!(error = %e, "Failed to store how a photo looks");
        }
        if !kept_with.is_empty()
            && let Err(e) = self.catalog.keep_with(stored, kept_with)
        {
            warn!(error = %e, "Failed to store which similar photos to keep");
        }
    }

    /// Remember which of the imported photos all stay next to each other. This is only possible once
    /// all of them are in the library. An import that continues later does it again with the others.
    fn store_kept_together(&self, photos: &[ImportedPhoto]) {
        let groups = &self.options.comparison.kept_together;
        if groups.is_empty() {
            return;
        }
        let imported: HashMap<_, _> = photos
            .iter()
            .map(|photo| (&photo.source, &photo.path))
            .collect();
        let find = |source: &PathBuf| {
            let photo = self.catalog.find_by_path(imported.get(source)?);
            photo.transpose()
        };
        let store = || {
            let mut kept = Vec::new();
            for group in groups {
                let photos = group.iter().filter_map(find);
                let photos = photos.map(|photo| photo.map(|photo| photo.id));
                kept.push(KeptGroup {
                    photos: photos.collect::<Result<_, _>>()?,
                    earlier: Vec::new(),
                });
            }
            self.catalog.resolve_similar(&[], &[], &kept)
        };
        if let Err(e) = store() {
            warn!(error = %e, "Failed to store which new photos to keep");
        }
    }

    fn removes_source(&self) -> bool {
        let destination = self.options.destination.as_ref();
        destination.is_some_and(|destination| destination.remove_source)
    }

    fn import_one(
        &self,
        source: &Path,
        origin: Origin<'_>,
        progress: &ImportProgress,
        report: &mut ImportReport,
    ) -> Result<ImportedFile, ServiceError> {
        if let Some(raw) = origin.raw
            && let Some(imported) = self.import_companion(source, raw, progress, report)?
        {
            return Ok(imported);
        }
        self.import_file(source, origin, progress, report)
    }

    /// Import a JPEG as a part of a RAW photo. Returns `None` if it must be a photo of its own.
    fn import_companion(
        &self,
        source: &Path,
        raw: &LibraryPhoto,
        progress: &ImportProgress,
        report: &mut ImportReport,
    ) -> Result<Option<ImportedFile>, ServiceError> {
        if self.catalog.has_file(source)?
            || (!raw.is_chosen && self.catalog.companion_of(&raw.path)?.is_some())
        {
            return Ok(None);
        }
        let file_hash = compute_file_hash(source)?;
        // The choice for the RAW file is about both files.
        if !raw.is_chosen
            && (!self.catalog.find_by_hash(&file_hash)?.is_empty()
                || self
                    .catalog
                    .photo_with_companion_hash(&file_hash)?
                    .is_some())
        {
            return Ok(None);
        }
        let mut found = find_metadata(source, &photo_info(source)?);
        if found.metadata.edits.is_some() {
            // They would be lost.
            return Ok(None);
        }
        let Some(photo) = self.catalog.find_by_path(&raw.path)? else {
            return Ok(None);
        };

        // Next to the RAW file, with the same name, even if that got a number.
        let name = raw.path.file_stem().unwrap_or_default();
        let time = photo.captured_at;
        let plan = Plan {
            hash: &file_hash,
            photo: Some(&raw.path),
            outcome: ImportOutcome::Combined,
            is_chosen: raw.is_chosen,
        };
        let stored = self.store_file(source, name, time, plan, progress)?;
        let companion = Companion {
            path: stored.path.clone(),
            file_hash: file_hash.clone(),
        };
        if let Err(e) = self.catalog.set_companion(&raw.path, &companion) {
            stored.discard();
            return Err(e.into());
        }
        reached(Reached::Committed);
        report.combined += 1;
        report
            .comment_issues
            .extend(found.comment_issues.iter().cloned());
        report.failed_sidecars.extend(found.failed.take());
        for name in &found.foreign_edits {
            *report.foreign_edits.entry(name.to_string()).or_default() += 1;
        }
        // Catalog-wins covers comments too when the RAW existed. The explicit Library combine
        // workflow is the path that merges both threads into an existing variant.
        if raw.is_new {
            self.fill_from_companion(photo.id, &found)?;
        }
        Ok(Some(ImportedFile {
            photo: LibraryPhoto {
                path: raw.path.clone(),
                is_new: false,
                is_chosen: raw.is_chosen,
            },
            stored: Some(copy_sidecars(source, (stored.path, file_hash), report)),
            outcome: ImportOutcome::Combined,
        }))
    }

    /// Add the metadata of a JPEG to its RAW photo, where that has none.
    fn fill_from_companion(&self, id: ImageId, found: &FoundMetadata) -> Result<(), ServiceError> {
        let (photo, graph) = self.catalog.get_image(id)?;
        let known = metadata_of(Some(&self.catalog), (&photo, &graph))?;
        let mut metadata = known.clone();
        fill_missing(&mut metadata, &found.metadata);
        if metadata != known {
            self.catalog.change_metadata(id, &metadata)?;
        }
        Ok(())
    }

    /// Prepare the starting graph and any import/foreign edits for a new photo.
    fn prepare_new_graph(
        &self,
        found: &mut FoundMetadata,
        image_id: ImageId,
        format: lumenark_core::ImageFormat,
        info: &lumenark_image::PhotoInfo,
        size: [u32; 2],
        report: &mut ImportReport,
    ) {
        if found.metadata.edits.is_some() {
            if let Some(bag) = &found.develop {
                report
                    .develop
                    .push(DevelopImportSummary::native_graph_skipped(image_id, bag));
            }
            return;
        }
        if format.is_raw() && !info.is_processed {
            found.start = starting_detail(info.exif.iso);
        }
        if format.is_raw() {
            found.start_lens = starting_lens(&info.shot, info.lens_profile.clone(), size);
        }
        let mut graph = EditGraph::starting_with(image_id, found.start)
            .with_start_lens(found.start_lens.clone());
        if format.is_raw() {
            let camera = (&info.exif.camera_maker, &info.exif.camera);
            graph.profile = starting_profile(camera.0.as_deref(), camera.1.as_deref());
        }
        let develop = map_develop(found, &graph);
        let has_mapped_develop = develop
            .as_ref()
            .is_some_and(|outcome| outcome.report.applicable && outcome.report.has_mapped_fields());
        if let Some(outcome) = develop {
            let applied = outcome.report.applicable && outcome.report.has_mapped_fields();
            if applied {
                graph = outcome.graph;
            }
            report
                .develop
                .push(outcome.report.summary(image_id, applied));
        }
        // As with a native sidecar graph, an import preset is not combined
        // with a nonempty foreign mapping. If no supported field mapped, the
        // preset remains eligible.
        if !has_mapped_develop && let Some(adjustments) = &self.options.adjustments {
            adjustments.paste_to_graph(&mut graph);
        }
        found.added_edits = Some(graph).filter(|graph| !graph.is_unedited());
    }

    /// Import one file as a photo of its own.
    fn import_file(
        &self,
        source: &Path,
        origin: Origin<'_>,
        progress: &ImportProgress,
        report: &mut ImportReport,
    ) -> Result<ImportedFile, ServiceError> {
        let known = match self.catalog.find_by_path(source)? {
            Some(existing) => Some(existing),
            None => self.catalog.photo_with_companion(source)?,
        };
        let folders = origin.folders;
        if let Some(existing) = known {
            return self.import_duplicate(existing, folders, report);
        }
        let keeps_both = match origin.choice {
            Some(DuplicateAction::Replace(photo)) => {
                return self.replace_photo(source, photo, folders, progress, report);
            }
            choice => choice.is_some(),
        };

        let format = library_format(source)?;
        let info = photo_info(source)?;
        let mut found = find_metadata(source, &info);
        let (captured_at, has_capture_time, details) = capture_time_with_details(
            source,
            found.metadata.captured_at,
            found.metadata.capture_time_is_estimated,
            found.metadata.capture_time_details.take(),
        );
        found.metadata.capture_time_is_estimated = captured_at.is_some() && !has_capture_time;
        found.metadata.capture_time_details = details;
        let file_hash = hash_file(source, progress)?;

        let (same, with_companion) = if keeps_both {
            (Vec::new(), None)
        } else {
            let with_companion = self.catalog.photo_with_companion_hash(&file_hash)?;
            (self.catalog.find_by_hash(&file_hash)?, with_companion)
        };
        if let Some(existing) = same.iter().find(|image| image.path.exists()) {
            return self.import_duplicate(existing.clone(), folders, report);
        }
        if let Some(existing) = &with_companion
            && (existing.companion.as_ref()).is_some_and(|path| path.exists())
        {
            return self.import_duplicate(existing.clone(), folders, report);
        }

        let name = source.file_stem().unwrap_or_default();
        let outcome = if same.is_empty() && with_companion.is_none() {
            ImportOutcome::Added
        } else {
            ImportOutcome::FoundAgain
        };
        let plan = Plan {
            hash: &file_hash,
            // Only the JPEG of this photo is missing.
            photo: with_companion
                .as_ref()
                .filter(|_| same.is_empty())
                .map(|photo| photo.path.as_path()),
            outcome,
            is_chosen: keeps_both,
        };
        let stored = self.store_file(source, name, captured_at, plan, progress)?;
        let mut photo = LibraryPhoto {
            path: stored.path.clone(),
            is_new: false,
            is_chosen: keeps_both,
        };
        let result = if let Some(missing) = same.first() {
            let mut found_again = missing.clone();
            found_again.path.clone_from(&stored.path);
            let updated = self.catalog.update_path(&missing.path, &stored.path);
            updated.map_err(ServiceError::from).and_then(|()| {
                self.add_to_library(found_again, folders, FoundMetadata::default(), report)
            })
        } else if let Some(existing) = with_companion {
            // Only the JPEG was missing.
            photo.path.clone_from(&existing.path);
            let companion = Companion {
                path: stored.path.clone(),
                file_hash: file_hash.clone(),
            };
            let updated = self.catalog.set_companion(&existing.path, &companion);
            updated.map_err(ServiceError::from).and_then(|()| {
                self.add_to_library(existing, folders, FoundMetadata::default(), report)
            })
        } else {
            photo.is_new = true;
            let (width, height) = info.size;
            let path = stored.path.clone();
            let mut image = ImageRef::new(path, width, height, format, file_hash.clone());
            image.captured_at = captured_at;
            image.has_capture_time = has_capture_time;
            image.capture_time_details = found.metadata.capture_time_details.clone();
            image.camera = Some(camera_info(&info.shot));
            report.with_sidecar += usize::from(found.has_sidecar);
            report.failed_sidecars.extend(found.failed.take());
            for name in &found.foreign_edits {
                *report.foreign_edits.entry(name.to_string()).or_default() += 1;
            }
            let year = captured_at.map(|time| time.year());
            let description = &mut found.metadata.description;
            found.has_own_description = self.options.template.apply(description, year);
            found.added_keywords.clone_from(&self.options.keywords);
            self.prepare_new_graph(&mut found, image.id, format, &info, [width, height], report);
            let added = self.add_to_library(image, folders, found, report);
            // Nobody misses a photo only because this is not known.
            if added.is_ok()
                && let Err(e) = self.catalog.set_focus(&stored.path, &info.focus)
            {
                warn!(error = %e, "Failed to store the autofocus points");
            }
            added
        };
        if let Err(e) = result {
            // Nothing refers to the copy.
            stored.discard();
            return Err(e);
        }
        reached(Reached::Committed);
        if photo.is_new {
            let kept_with = if keeps_both { origin.kept_with } else { &[] };
            self.store_comparison(&photo.path, &file_hash, kept_with);
            report.added += 1;
        } else {
            report.found_again += 1;
        }
        Ok(ImportedFile {
            photo,
            stored: Some(copy_sidecars(source, (stored.path, file_hash), report)),
            outcome,
        })
    }

    /// Let the photo with the file `photo` use another file. Nothing happens to the previous one.
    fn replace_photo(
        &self,
        source: &Path,
        photo: &Path,
        folders: Vec<String>,
        progress: &ImportProgress,
        report: &mut ImportReport,
    ) -> Result<ImportedFile, ServiceError> {
        let existing = self.catalog.find_by_path(photo)?;
        let existing =
            existing.ok_or_else(|| ServiceError::NothingToReplace(photo.to_path_buf()))?;
        let format = library_format(source)?;
        if !format.is_same_kind(existing.format) {
            // The same edits look completely different then.
            return Err(ServiceError::DifferentKind(photo.to_path_buf()));
        }
        let info = photo_info(source)?;
        let mut found = find_metadata(source, &info);
        report
            .comment_issues
            .extend(found.comment_issues.iter().cloned());
        let (file_time, file_is_known, file_details) = capture_time_with_details(
            source,
            found.metadata.captured_at,
            found.metadata.capture_time_is_estimated,
            found.metadata.capture_time_details.take(),
        );
        let organize_time = if file_is_known || !existing.has_capture_time {
            file_time
        } else {
            existing.captured_at
        };
        let file_hash = hash_file(source, progress)?;
        let name = source.file_stem().unwrap_or_default();
        let plan = Plan {
            hash: &file_hash,
            photo: None,
            outcome: ImportOutcome::Replaced,
            is_chosen: true,
        };
        let stored = self.store_file(source, name, organize_time, plan, progress)?;
        let (width, height) = info.size;
        let file = NewFile {
            path: stored.path.clone(),
            format,
            file_hash: file_hash.clone(),
            size: [width, height],
            captured_at: file_time,
            has_capture_time: file_is_known,
            capture_time_details: file_details,
            camera: camera_info(&info.shot),
        };
        if let Err(e) = self.catalog.replace_file(photo, &file) {
            stored.discard();
            return Err(e.into());
        }
        // From here on, the library needs the file.
        reached(Reached::Committed);
        report.replaced += 1;
        self.store_comparison(&stored.path, &file_hash, &[]);
        if let Err(e) = self.catalog.set_focus(&stored.path, &info.focus) {
            warn!(error = %e, "Failed to store the autofocus points");
        }
        let mut replaced = existing;
        replaced.path.clone_from(&stored.path);
        self.add_to_library(replaced, folders, FoundMetadata::default(), report)?;
        Ok(ImportedFile {
            photo: LibraryPhoto {
                path: stored.path.clone(),
                is_new: false,
                is_chosen: true,
            },
            // The library has other metadata than its sidecars, which stay where they are.
            stored: Some(StoredWithSidecars {
                path: stored.path,
                sidecars: Vec::new(),
                hash: file_hash,
            }),
            outcome: ImportOutcome::Replaced,
        })
    }

    /// Only add a photo to the chosen folders, because the library has it already.
    fn import_duplicate(
        &self,
        existing: ImageRef,
        folders: Vec<String>,
        report: &mut ImportReport,
    ) -> Result<ImportedFile, ServiceError> {
        let photo = LibraryPhoto {
            path: existing.path.clone(),
            is_new: false,
            is_chosen: false,
        };
        self.add_to_library(existing, folders, FoundMetadata::default(), report)?;
        report.duplicates += 1;
        Ok(ImportedFile {
            photo,
            stored: None,
            outcome: ImportOutcome::Duplicate,
        })
    }

    /// Show a photo in the virtual folders chosen for the import. Adds it to the
    /// catalog if necessary.
    fn add_to_library(
        &self,
        image: ImageRef,
        folders: Vec<String>,
        found: FoundMetadata,
        report: &mut ImportReport,
    ) -> Result<(), ServiceError> {
        report
            .custom_metadata_issues
            .extend(found.custom_metadata_issues.iter().cloned());
        report
            .comment_issues
            .extend(found.comment_issues.iter().cloned());
        let mut subfolders: Vec<_> = self.options.new_folder.iter().cloned().collect();
        if self.options.recreate_folders {
            subfolders.extend(folders);
        }
        let photo = NewPhoto {
            image,
            subfolders,
            metadata: found.metadata,
            has_sidecar: found.has_sidecar,
            has_own_description: found.has_own_description,
            added_keywords: found.added_keywords,
            added_edits: found.added_edits,
            start: found.start,
            start_lens: found.start_lens,
            custom_metadata: found.custom_metadata,
        };
        let imported = self
            .catalog
            .add_photos_with_custom_metadata(&[photo], self.options.folder)?;
        report.custom_metadata_issues.extend(imported.issues);
        Ok(())
    }

    /// Bring a file to where it will stay. `stem` is its name there, without the extension.
    fn store_file(
        &self,
        source: &Path,
        stem: &OsStr,
        captured_at: Option<NaiveDateTime>,
        plan: Plan<'_>,
        progress: &ImportProgress,
    ) -> Result<StoredFile, ServiceError> {
        // From then on, an interrupted import knows where to look.
        let record = |target: &Path, created: bool| {
            self.record(ImportStep::Storing(StoringStep {
                target: target.into(),
                created,
                photo: plan.photo.unwrap_or(target).into(),
                hash: plan.hash.to_string(),
                outcome: plan.outcome,
                is_chosen: plan.is_chosen,
            }))
        };
        let store_in_place = || {
            record(source, false)?;
            Ok(StoredFile {
                path: source.to_path_buf(),
                is_new: false,
            })
        };
        let Some(destination) = &self.options.destination else {
            return store_in_place();
        };
        let mut folder = destination.path.clone();
        if destination.by_date
            && let Some(time) = captured_at
        {
            for part in ["%Y", "%m", "%d"] {
                folder.push(time.format(part).to_string());
            }
        }
        std::fs::create_dir_all(&folder)?;
        if let Some(parent) = source.parent()
            && same_file::is_same_file(parent, &folder)?
        {
            return store_in_place();
        }

        let stem = stem.to_string_lossy();
        let extension = source.extension().unwrap_or_default().to_string_lossy();
        let mut path = folder.join(format!("{stem}.{extension}"));
        let mut number = 1;
        loop {
            // Fails if the file exists, so nothing can be overwritten.
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    if let Err(e) = record(&path, true) {
                        let _ = std::fs::remove_file(&path);
                        return Err(e);
                    }
                    reached(Reached::Reserved);
                    copy_verified(source, file, &path, plan.hash, progress)?;
                    reached(Reached::Copied);
                    return Ok(StoredFile { path, is_new: true });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    // Left over from an import that was interrupted.
                    if path.is_file()
                        && !self.catalog.has_file(&path)?
                        && compute_file_hash(&path)? == plan.hash
                    {
                        record(&path, false)?;
                        return Ok(StoredFile {
                            path,
                            is_new: false,
                        });
                    }
                }
                Err(e) => return Err(e.into()),
            }
            path = folder.join(format!("{stem}_{number}.{extension}"));
            number += 1;
        }
    }
}

/// What is known about a file before it is imported.
struct Origin<'a> {
    /// Names of the folders that contained it at the source.
    folders: Vec<String>,
    /// The photo that it belongs to, if it is a JPEG.
    raw: Option<&'a LibraryPhoto>,
    /// What the user chose if the library may have it already.
    choice: Option<&'a DuplicateAction>,
    /// See [`ImportComparison::kept_with`].
    kept_with: &'a [PathBuf],
}

/// What a file will be once it is stored.
struct Plan<'a> {
    hash: &'a str,
    /// The file of the photo that it belongs to. `None` if it is the photo.
    photo: Option<&'a Path>,
    outcome: ImportOutcome,
    is_chosen: bool,
}

/// A photo that is in the library now.
#[derive(Debug, Clone)]
struct LibraryPhoto {
    path: PathBuf,
    /// Whether this import added it.
    is_new: bool,
    /// Whether the user wants this file although the library had the photo already.
    is_chosen: bool,
}

struct ImportedFile {
    /// The photo that the file belongs to.
    photo: LibraryPhoto,
    /// `None` if the library had the file already.
    stored: Option<StoredWithSidecars>,
    outcome: ImportOutcome,
}

/// JPEG files that belong to a RAW file of the same import.
struct ImportedPairs {
    /// The RAW file of each JPEG, both at the source.
    raw_files: HashMap<PathBuf, PathBuf>,
    /// The RAW files that are in the library.
    imported: HashMap<PathBuf, LibraryPhoto>,
}

impl ImportedPairs {
    fn new(files: &[PathBuf], combines_pairs: bool) -> Self {
        let raw_files = if combines_pairs {
            pair_files(files)
        } else {
            HashMap::new()
        };
        Self {
            raw_files,
            imported: HashMap::new(),
        }
    }

    /// Sorts files by their path, but each JPEG right after its RAW file.
    fn position_of(&self, path: &Path) -> (PathBuf, bool) {
        match self.raw_files.get(path) {
            Some(raw) => (raw.clone(), true),
            None => (path.to_path_buf(), false),
        }
    }

    fn add(&mut self, source: &Path, photo: LibraryPhoto) {
        if !self.raw_files.is_empty() {
            self.imported.insert(source.to_path_buf(), photo);
        }
    }

    /// The RAW photo of a JPEG. `None` if there is none, or if it could not be imported.
    fn raw_of(&self, jpeg: &Path) -> Option<&LibraryPhoto> {
        self.imported.get(self.raw_files.get(jpeg)?)
    }
}
