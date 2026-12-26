//! Imports that record what they do, and continue after they were interrupted.
//!
//! The catalog and the files decide what happened, not the record. That only says where to look.

use std::fs::File;
use std::io::{ErrorKind, Read};

use lumenark_core::ImportJobId;

use super::camera::OpenCamera;
use super::files::read_content;
use super::*;
use crate::import::jobs::{
    ImportFileResult, ImportFileState, ImportJobState, ImportJobStore, RemovingStep,
    StoredImportJob, StoredPath, StoredProblem,
};
use crate::metadata::sidecar;

/// A stored import that is ready to run on another thread.
pub struct ImportJobRun {
    import: ImportJob,
}

/// Where the files come from while the import runs.
enum Source<'a> {
    Folder(&'a Path),
    Camera(OpenCamera<'a>),
}

/// A file that the library has now.
pub(super) struct Imported {
    pub result: ImportFileResult,
    /// `None` if the library had it already.
    pub stored: Option<StoredWithSidecars>,
    /// Whether an earlier run of the import did it.
    pub is_earlier: bool,
}

impl ImportJobStore {
    /// Prepare to run a job, or to continue it. Fails if its source, for example the camera, or its
    /// destination is missing.
    pub fn start(&self, catalog: &Catalog, id: ImportJobId) -> Result<ImportJobRun, ServiceError> {
        let (active, source) = self.activate(catalog, id)?;
        let options = active.job().options.to_options(source);
        let mut import = ImportJob::new(catalog, options)?;
        import.active = Some(RefCell::new(active));
        Ok(ImportJobRun { import })
    }
}

impl ImportJobRun {
    /// Import the files that are left. Returns the job with its result.
    ///
    /// Fails only if the job cannot be stored. It is interrupted then.
    pub fn run(mut self, progress: &ImportProgress) -> Result<StoredImportJob, ServiceError> {
        let result = self.import.import_recorded(progress);
        let active = self.import.active.take().ok_or(ServiceError::JobMissing)?;
        let active = active.into_inner();
        let (state, problem) = match &result {
            Ok(()) | Err(ServiceError::Cancelled) if progress.is_interrupted() => {
                (ImportJobState::Interrupted, None)
            }
            Ok(()) | Err(ServiceError::Cancelled) if progress.is_cancelled() => {
                (ImportJobState::Cancelled, None)
            }
            Ok(()) => (ImportJobState::Completed, None),
            Err(
                e @ (ServiceError::SourceMissing(_)
                | ServiceError::DestinationMissing(_)
                | ServiceError::JobStore(_)
                | ServiceError::CameraMissing(_)
                | ServiceError::CameraPhotosMissing(_)
                | ServiceError::CameraDisconnected
                | ServiceError::CameraLocked
                | ServiceError::CameraInUse
                | ServiceError::CameraNotAllowed
                | ServiceError::Camera(_)),
            ) => (ImportJobState::Interrupted, Some(e.to_string())),
            Err(e) => (ImportJobState::Failed, Some(e.to_string())),
        };
        let photos = active.job().report().photos;
        self.import.store_kept_together(&photos);
        let job = active.stop(state, problem)?;
        if let Err(e @ ServiceError::JobStore(_)) = result {
            return Err(e);
        }
        info!(id = %job.id, state = ?job.state, "Import ended");
        Ok(job)
    }
}

impl ImportJob {
    /// Record what is done next, if this import is recorded at all.
    pub(super) fn record(&self, step: ImportStep) -> Result<(), ServiceError> {
        match &self.active {
            Some(active) => active.borrow_mut().next_step(step),
            None => Ok(()),
        }
    }

    pub(super) fn active(&self) -> Result<&RefCell<ActiveJob>, ServiceError> {
        self.active.as_ref().ok_or(ServiceError::JobMissing)
    }

    fn import_recorded(&self, progress: &ImportProgress) -> Result<(), ServiceError> {
        let source = match &self.options.source {
            ImportSource::Folder(folder) => {
                self.find_in_folder(folder, progress)?;
                Source::Folder(folder)
            }
            ImportSource::Camera(camera) => Source::Camera(self.open_camera(camera, progress)?),
        };
        let active = self.active()?;
        let files = active.borrow().job().files.clone().unwrap_or_default();
        let paths: Vec<_> = files.iter().map(|file| file.path.0.clone()).collect();
        let mut pairs = ImportedPairs::new(&paths, self.options.combines_pairs);
        let mut order: Vec<_> = (0..files.len()).collect();
        order.sort_by_cached_key(|index| pairs.position_of(&paths[*index]));
        progress.total.store(files.len(), Ordering::Relaxed);
        let (done, _) = active.borrow().job().progress();
        progress.done.store(done, Ordering::Relaxed);

        for index in order {
            let path = &paths[index];
            match &files[index].state {
                ImportFileState::Done(result) => {
                    pairs.add(path, result.into());
                    continue;
                }
                ImportFileState::Failed { .. } => continue,
                _ => {}
            }
            if progress.is_cancelled() {
                break;
            }
            // Otherwise all files that are left would fail, or end up on another drive.
            active.borrow().job().check_available()?;
            let step = active.borrow_mut().begin(index)?;
            let origin = Origin {
                folders: match &source {
                    Source::Folder(folder) => source_folders(folder, path),
                    Source::Camera(camera) => camera.folders(path),
                },
                raw: pairs.raw_of(path),
                choice: self.options.duplicates.get(path),
                kept_with: self.kept_with(path),
            };
            let result = match &source {
                Source::Folder(_) => self.import_from_folder(path, origin, step, progress),
                Source::Camera(camera) => {
                    self.import_from_camera(camera, path, origin, step, progress)
                }
            };
            let mut active = active.borrow_mut();
            match result {
                Ok(result) => {
                    pairs.add(path, (&result).into());
                    active.finish_file(ImportFileState::Done(result))?;
                }
                Err(e @ ServiceError::JobStore(_)) => return Err(e),
                Err(ServiceError::Cancelled) => break,
                Err(e) => {
                    // The file stays interrupted if a drive or the camera is gone.
                    active.job().check_available()?;
                    if matches!(&source, Source::Camera(camera) if camera.is_lost(&e)) {
                        return Err(ServiceError::CameraDisconnected);
                    }
                    warn!(path = %path.display(), error = %e, "Failed to import");
                    let (reason, step) = (e.to_string(), active.step()?);
                    active.finish_file(ImportFileState::Failed { reason, step })?;
                }
            }
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Make a list of the files to import, unless there is one.
    fn find_in_folder(&self, folder: &Path, progress: &ImportProgress) -> Result<(), ServiceError> {
        let active = self.active()?;
        if active.borrow().job().files.is_some() {
            return Ok(());
        }
        let found = find_at_source(folder, self.options.include_subfolders, progress)?;
        if progress.is_cancelled() {
            // The list is not complete.
            return Err(ServiceError::Cancelled);
        }
        let mut active = active.borrow_mut();
        active.set_files(found.files, found.unsupported, found.failed)
    }

    fn import_from_folder(
        &self,
        source: &Path,
        origin: Origin<'_>,
        step: Option<ImportStep>,
        progress: &ImportProgress,
    ) -> Result<ImportFileResult, ServiceError> {
        let step = match step {
            Some(ImportStep::Removing(step)) => return self.finish_removal(source, step, progress),
            Some(ImportStep::Storing(step)) => Some(step),
            None => None,
        };
        let Imported {
            mut result,
            stored,
            is_earlier,
        } = self.import_local(source, origin, step, progress)?;
        let Some(stored) = stored.filter(|_| self.removes_source()) else {
            return Ok(result);
        };
        let sidecars = stored.sidecars.iter().map(|path| path.as_path().into());
        let step = RemovingStep {
            hash: stored.hash.clone(),
            sidecars: sidecars.collect(),
            result: result.clone(),
        };
        self.record(ImportStep::Removing(step.clone()))?;
        reached(Reached::Removing);
        if is_earlier {
            // The source could be another card with the same file names now.
            return self.finish_removal(source, step, progress);
        }
        let mut report = ImportReport::default();
        remove_with_sidecars(source.to_path_buf(), stored, &mut report);
        result.not_removed = into_problems(&mut report.not_removed);
        Ok(result)
    }

    /// Import a file on this computer, but leave it where it is. `step` is what an earlier run was
    /// going to do.
    pub(super) fn import_local(
        &self,
        source: &Path,
        origin: Origin<'_>,
        step: Option<StoringStep>,
        progress: &ImportProgress,
    ) -> Result<Imported, ServiceError> {
        let mut report = ImportReport::default();
        let earlier = match step {
            Some(step) => self.finish_storing(source, &origin, step, progress, &mut report)?,
            None => None,
        };
        let is_earlier = earlier.is_some();
        let imported = match earlier {
            Some(imported) => imported,
            None => self.import_one(source, origin, progress, &mut report)?,
        };
        let ImportedFile {
            photo,
            stored,
            outcome,
        } = imported;
        let result = ImportFileResult {
            outcome,
            photo: StoredPath(photo.path),
            stored: stored.as_ref().map(|stored| stored.path.as_path().into()),
            is_chosen: photo.is_chosen,
            has_sidecar: report.with_sidecar > 0,
            failed_sidecars: into_problems(&mut report.failed_sidecars),
            foreign_edits: report.foreign_edits.keys().cloned().collect(),
            develop: std::mem::take(&mut report.develop),
            comment_issues: into_problems(&mut report.comment_issues),
            not_removed: Vec::new(),
        };
        Ok(Imported {
            result,
            stored,
            is_earlier,
        })
    }

    /// Find out whether the library got the file before the import was interrupted, and do the rest
    /// then. Returns `None` if the file must be imported from the start.
    fn finish_storing(
        &self,
        source: &Path,
        origin: &Origin<'_>,
        step: StoringStep,
        progress: &ImportProgress,
        report: &mut ImportReport,
    ) -> Result<Option<ImportedFile>, ServiceError> {
        let target = step.target.0;
        // Another photo could have got the name meanwhile.
        if self.library_hash(&target)?.as_ref() != Some(&step.hash) {
            if !self.catalog.has_file(&target)?
                && step.created
                && is_incomplete_copy(source, &target, progress)?
            {
                std::fs::remove_file(&target)?;
            }
            return Ok(None);
        }
        // Importing it again could add it twice.
        let changed = || ServiceError::CopyChanged(target.clone());
        if !self.has_content(&target, &step.hash, progress)? {
            return Err(changed());
        }
        let photo = self.catalog.find_by_path(&step.photo.0)?;
        let photo = photo.ok_or_else(changed)?;
        let id = photo.id;
        self.add_to_library(
            photo,
            origin.folders.clone(),
            FoundMetadata::default(),
            report,
        )?;
        match step.outcome {
            ImportOutcome::Added | ImportOutcome::Replaced => {
                if let Err(e) = photo_info(&target)
                    .map_err(ServiceError::from)
                    .and_then(|info| Ok(self.catalog.set_focus(&target, &info.focus)?))
                {
                    warn!(error = %e, "Failed to store the autofocus points");
                }
            }
            ImportOutcome::Combined if origin.raw.is_some_and(|raw| raw.is_new) => {
                let file = if source.exists() { source } else { &target };
                let found = find_metadata(file, &photo_info(file)?);
                report
                    .comment_issues
                    .extend(found.comment_issues.iter().cloned());
                self.fill_from_companion(id, &found)?;
            }
            _ => {}
        }
        let stored = if step.outcome == ImportOutcome::Replaced {
            StoredWithSidecars {
                path: target,
                sidecars: Vec::new(),
                hash: step.hash,
            }
        } else {
            copy_sidecars(source, (target, step.hash), report)
        };
        Ok(Some(ImportedFile {
            photo: LibraryPhoto {
                path: step.photo.0,
                is_new: step.outcome == ImportOutcome::Added,
                is_chosen: step.is_chosen,
            },
            stored: Some(stored),
            outcome: step.outcome,
        }))
    }

    /// The hash that the library has for a file.
    fn library_hash(&self, path: &Path) -> Result<Option<String>, ServiceError> {
        if let Some(photo) = self.catalog.find_by_path(path)? {
            return Ok(Some(photo.file_hash));
        }
        let Some(photo) = self.catalog.photo_with_companion(path)? else {
            return Ok(None);
        };
        let companion = self.catalog.companion_of(&photo.path)?;
        Ok(companion.map(|companion| companion.file_hash))
    }

    /// Delete what is left at the source, but only if the library certainly has the same content.
    fn finish_removal(
        &self,
        source: &Path,
        step: RemovingStep,
        progress: &ImportProgress,
    ) -> Result<ImportFileResult, ServiceError> {
        let RemovingStep {
            hash,
            sidecars,
            mut result,
        } = step;
        let Some(stored) = result.stored.clone().map(|path| path.0) else {
            return Ok(result);
        };
        let mut left = Vec::new();
        let is_stored = self.is_stored(&stored, &hash, progress)?;
        if source.exists() {
            if !is_stored {
                left.push(StoredProblem {
                    path: source.into(),
                    reason: ServiceError::CopyChanged(stored.clone()).to_string(),
                });
            } else if !self.has_content(source, &hash, progress)? {
                left.push(StoredProblem {
                    path: source.into(),
                    reason: "It has different content now".into(),
                });
            } else if let Err(e) = remove_source(source, &stored) {
                left.push(StoredProblem {
                    path: source.into(),
                    reason: e.to_string(),
                });
            }
        }
        // They belong to the photo, so they stay with it.
        if left.is_empty() && is_stored {
            for sidecar in sidecars.into_iter().filter(|path| path.0.exists()) {
                let removed = if sidecar::is_copied(&sidecar.0, source, &stored) {
                    std::fs::remove_file(&sidecar.0).map_err(|e| e.to_string())
                } else {
                    Err("The copy has different content now".to_string())
                };
                if let Err(reason) = removed {
                    let path = sidecar;
                    left.push(StoredProblem { path, reason });
                }
            }
        }
        result.not_removed = left;
        Ok(result)
    }

    /// Whether the library has a file, and it still has this content.
    pub(super) fn is_stored(
        &self,
        path: &Path,
        hash: &str,
        progress: &ImportProgress,
    ) -> Result<bool, ServiceError> {
        Ok(self.catalog.has_file(path)? && self.has_content(path, hash, progress)?)
    }

    /// Whether a file has this content. A missing file has not.
    fn has_content(
        &self,
        path: &Path,
        hash: &str,
        progress: &ImportProgress,
    ) -> Result<bool, ServiceError> {
        match hash_file(path, progress) {
            Ok(found) => Ok(found == hash),
            Err(ServiceError::Io(e)) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

impl From<&ImportFileResult> for LibraryPhoto {
    fn from(result: &ImportFileResult) -> Self {
        Self {
            path: result.photo.0.clone(),
            is_new: result.outcome == ImportOutcome::Added,
            is_chosen: result.is_chosen,
        }
    }
}

fn into_problems(files: &mut Vec<FailedFile>) -> Vec<StoredProblem> {
    files.drain(..).map(StoredProblem::from).collect()
}

/// Whether a file is the beginning of the source, and nothing else. Only such files are deleted. If
/// in doubt, the file stays, and the photo gets another name.
fn is_incomplete_copy(
    source: &Path,
    copy: &Path,
    progress: &ImportProgress,
) -> Result<bool, ServiceError> {
    let length = |path: &Path| {
        let info = std::fs::metadata(path).ok()?;
        info.is_file().then_some(info.len())
    };
    let (Some(copied), Some(all)) = (length(copy), length(source)) else {
        return Ok(false);
    };
    if copied >= all {
        return Ok(false);
    }
    let mut original = File::open(source)?;
    let mut expected = Vec::new();
    let mut is_same = true;
    read_content(copy, progress, |bytes| {
        if is_same {
            expected.resize(bytes.len(), 0);
            original.read_exact(&mut expected)?;
            is_same = expected == bytes;
        }
        Ok(())
    })?;
    Ok(is_same)
}

#[cfg(test)]
mod tests;
