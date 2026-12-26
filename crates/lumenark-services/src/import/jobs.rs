//! Imports that are kept on disk, so that they can continue after the app was closed or crashed.
//!
//! The types here are what the files contain. They are separate from [`ImportOptions`], so that
//! changes to the import do not silently change the files. [`ImportJobStore`] reads and writes
//! them, and `photo_import::recorded` runs them.

mod store;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use lumenark_core::{
    DescriptionTemplate, DevelopImportSummary, FolderId, ImportJobId, PerceptualHash,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::develop::preset::CopiedAdjustments;
use crate::error::ServiceError;
use crate::import::photo_import::{
    Destination, DuplicateAction, FailedFile, ImportComparison, ImportOptions, ImportReport,
    ImportSource, ImportedPhoto,
};
use crate::import::usb_camera::{CameraFile, UsbCamera};

pub(crate) use store::ActiveJob;
#[cfg(test)]
pub(crate) use store::run_new;
pub use store::{ImportJobStore, LoadedImportJobs};

/// Version of the files. Increase it for changes that older versions would misunderstand, and
/// upgrade the previous version in `store::parse`.
const CURRENT_VERSION: u32 = 1;

/// An import with everything that is needed to continue it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredImportJob {
    version: u32,
    pub id: ImportJobId,
    /// Increases each time the whole job is written. Lines of the journal with another number were
    /// written before that.
    revision: u64,
    pub options: StoredImportOptions,
    pub state: ImportJobState,
    /// Why the import as a whole stopped.
    #[serde(default)]
    pub problem: Option<String>,
    /// The files to import, in this order. `None` until the source was searched.
    #[serde(default)]
    pub files: Option<Vec<StoredImportFile>>,
    /// Files at the source in formats that are not supported.
    #[serde(default)]
    pub unsupported: usize,
    /// Folders at the source that could not be read.
    #[serde(default)]
    pub unreadable: Vec<StoredProblem>,
    pub created_at: DateTime<Utc>,
    /// When it was started the last time.
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    /// When it stopped the last time, for any reason.
    #[serde(default)]
    pub ended_at: Option<DateTime<Utc>>,
    /// How often it was started.
    #[serde(default)]
    pub attempts: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportJobState {
    /// Waits for its start.
    Pending,
    Running,
    /// Stopped without a decision of the user, for example because the app or a drive was gone.
    Interrupted,
    /// All files were handled, although some may have failed.
    Completed,
    /// It could not start, for example because the source cannot be read.
    Failed,
    /// The user stopped it.
    Cancelled,
}

impl ImportJobState {
    /// Whether the import has nothing left to do, unless the user asks for it.
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    fn can_start(self) -> bool {
        !matches!(self, Self::Running | Self::Completed)
    }
}

/// [`ImportOptions`] in a file. The selection is the list of files of the job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredImportOptions {
    pub source: StoredImportSource,
    pub include_subfolders: bool,
    pub destination: Option<StoredDestination>,
    pub folder: Option<FolderId>,
    pub new_folder: Option<String>,
    pub recreate_folders: bool,
    pub template: DescriptionTemplate,
    pub combines_pairs: bool,
    pub adjustments: Option<CopiedAdjustments>,
    pub keywords: Vec<Vec<String>>,
    pub duplicates: Vec<StoredDuplicate>,
    /// What new photos look like. Only a shortcut, so that nobody misses unusable ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub perceptual_hashes: Vec<StoredPerceptualHash>,
    /// New photos that the user keeps next to each other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_together: Vec<Vec<StoredPath>>,
}

/// What the content of a file looks like.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPerceptualHash {
    pub file_hash: String,
    pub version: u8,
    /// As hexadecimal digits. `None` if the photo shows too little.
    pub hash: Option<String>,
}

impl StoredPerceptualHash {
    fn new(file_hash: &str, hash: Option<PerceptualHash>) -> Self {
        let digits = |hash: PerceptualHash| {
            let bytes = hash.to_bytes();
            bytes.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        Self {
            file_hash: file_hash.to_owned(),
            version: PerceptualHash::VERSION,
            hash: hash.map(digits),
        }
    }

    /// `None` if it is from another version, or damaged.
    fn read(&self) -> Option<Option<PerceptualHash>> {
        if self.version != PerceptualHash::VERSION {
            return None;
        }
        let Some(digits) = &self.hash else {
            return Some(None);
        };
        let (pairs, []) = digits.as_bytes().as_chunks::<2>() else {
            return None;
        };
        let bytes = pairs.iter().map(|pair| {
            let digits = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(digits, 16).ok()
        });
        let bytes: Vec<_> = bytes.collect::<Option<_>>()?;
        PerceptualHash::from_bytes(self.version, &bytes).map(Some)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredImportSource {
    Folder(StoredPath),
    Camera(StoredCamera),
}

/// What is known about a camera, to find it when it is connected again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCamera {
    /// The first part of the paths of its files.
    pub name: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: Option<String>,
}

impl From<&UsbCamera> for StoredCamera {
    fn from(camera: &UsbCamera) -> Self {
        Self {
            name: camera.name.clone(),
            vendor_id: camera.vendor_id,
            product_id: camera.product_id,
            serial: camera.serial.clone(),
        }
    }
}

impl StoredImportSource {
    /// Find the source. Whether a folder exists is a question for
    /// [`StoredImportJob::check_available`].
    fn find(&self) -> Result<ImportSource, ServiceError> {
        Ok(match self {
            Self::Folder(path) => ImportSource::Folder(path.0.clone()),
            Self::Camera(camera) => ImportSource::Camera(UsbCamera::find(camera)?),
        })
    }
}

impl std::fmt::Display for StoredImportSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Folder(path) => path.0.display().fmt(f),
            Self::Camera(camera) => camera.name.fmt(f),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDestination {
    pub path: StoredPath,
    pub by_date: bool,
    pub remove_source: bool,
}

/// What the user chose for a file that the library may have already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDuplicate {
    pub path: StoredPath,
    /// The photo that uses the file from now on. `None` keeps both.
    pub replaces: Option<StoredPath>,
    /// Photos of the library that the user keeps next to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_with: Vec<StoredPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredImportFile {
    /// Where the file is at the source.
    pub path: StoredPath,
    pub state: ImportFileState,
    /// Only for files on a camera, once the camera has listed them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<CameraFileIdentity>,
    /// How often its import was started.
    #[serde(default)]
    pub attempts: u32,
}

impl StoredImportFile {
    /// Whether a file on the camera is the one that the user wanted to import.
    pub(crate) fn is_same(&self, found: Option<&CameraFile>) -> bool {
        found.is_some_and(|found| self.identity.as_ref() == Some(&found.identity()))
    }
}

/// Another memory card can have a file with the same path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraFileIdentity {
    pub size: u64,
    /// When it was changed, as the clock of the camera says.
    pub time: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportFileState {
    Pending,
    Running {
        step: Option<ImportStep>,
    },
    /// It is not known how far the import came. `step` says what to check.
    Interrupted {
        step: Option<ImportStep>,
    },
    Done(ImportFileResult),
    Failed {
        reason: String,
        step: Option<ImportStep>,
    },
}

impl ImportFileState {
    /// What the import was going to do when it was recorded the last time.
    pub(crate) fn step(&self) -> Option<&ImportStep> {
        match self {
            Self::Running { step } | Self::Interrupted { step } | Self::Failed { step, .. } => {
                step.as_ref()
            }
            Self::Pending | Self::Done(_) => None,
        }
    }

    /// Whether the import still has to handle the file.
    fn is_open(&self) -> bool {
        !matches!(self, Self::Done(_) | Self::Failed { .. })
    }

    /// Whether the import cannot continue without the file at the source.
    fn needs_source(&self) -> bool {
        self.is_open() && !matches!(self.step(), Some(ImportStep::Removing(_)))
    }
}

/// Something that must not happen twice. Recorded right before it is done, so after a crash it is
/// only known that it was going to happen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportStep {
    Storing(StoringStep),
    Removing(RemovingStep),
}

/// The file is copied to `target`, and the library uses it from then on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoringStep {
    pub target: StoredPath,
    /// Whether the import created the file at `target`, which can be incomplete.
    pub created: bool,
    /// The file of the photo that `target` belongs to. Another one if `target` is its JPEG.
    pub photo: StoredPath,
    pub hash: String,
    pub outcome: ImportOutcome,
    pub is_chosen: bool,
}

/// The library has the file, and the source is deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovingStep {
    pub hash: String,
    /// Sidecars at the source that were copied.
    pub sidecars: Vec<StoredPath>,
    pub result: ImportFileResult,
}

/// What happened to an imported file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportOutcome {
    Added,
    /// It is the JPEG of a RAW photo now.
    Combined,
    /// The library had it already.
    Duplicate,
    /// The file of the photo was missing.
    FoundAgain,
    Replaced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportFileResult {
    pub outcome: ImportOutcome,
    /// The file of the photo in the library.
    pub photo: StoredPath,
    /// The imported file in the library. `None` if the library had it already.
    pub stored: Option<StoredPath>,
    /// Whether the user wanted this file although the library had the photo already.
    pub is_chosen: bool,
    #[serde(default)]
    pub has_sidecar: bool,
    #[serde(default)]
    pub failed_sidecars: Vec<StoredProblem>,
    /// Applications with edits that cannot be used.
    #[serde(default)]
    pub foreign_edits: Vec<String>,
    /// Foreign develop compatibility results for this file.
    #[serde(default)]
    pub develop: Vec<DevelopImportSummary>,
    /// Comment envelopes that could not be imported; standard metadata was still imported.
    #[serde(default)]
    pub comment_issues: Vec<StoredProblem>,
    /// Files that are still at the source, although they should have been deleted.
    #[serde(default)]
    pub not_removed: Vec<StoredProblem>,
}

/// [`FailedFile`] in a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProblem {
    pub path: StoredPath,
    pub reason: String,
}

impl From<FailedFile> for StoredProblem {
    fn from(FailedFile { path, reason }: FailedFile) -> Self {
        let path = StoredPath(path);
        Self { path, reason }
    }
}

impl From<&StoredProblem> for FailedFile {
    fn from(problem: &StoredProblem) -> Self {
        Self {
            path: problem.path.0.clone(),
            reason: problem.reason.clone(),
        }
    }
}

/// A path that can be stored even if it is not valid Unicode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPath(pub PathBuf);

impl From<&Path> for StoredPath {
    fn from(path: &Path) -> Self {
        Self(path.to_path_buf())
    }
}

/// Text if possible, otherwise the bytes (Unix) or UTF-16 units (Windows) of the system.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum PathContent {
    Text(String),
    Units(Vec<u16>),
}

impl Serialize for StoredPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let content = match self.0.to_str() {
            Some(text) => PathContent::Text(text.to_string()),
            None => PathContent::Units(path_units(&self.0)),
        };
        content.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StoredPath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match PathContent::deserialize(deserializer)? {
            PathContent::Text(text) => Ok(Self(text.into())),
            PathContent::Units(units) => path_from_units(units)
                .map(Self)
                .ok_or_else(|| serde::de::Error::custom("the path is from another system")),
        }
    }
}

#[cfg(windows)]
fn path_units(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().collect()
}

#[cfg(windows)]
fn path_from_units(units: Vec<u16>) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    Some(std::ffi::OsString::from_wide(&units).into())
}

#[cfg(unix)]
fn path_units(path: &Path) -> Vec<u16> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str()
        .as_bytes()
        .iter()
        .copied()
        .map(u16::from)
        .collect()
}

#[cfg(unix)]
fn path_from_units(units: Vec<u16>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let bytes: Result<Vec<u8>, _> = units.into_iter().map(u8::try_from).collect();
    Some(std::ffi::OsString::from_vec(bytes.ok()?).into())
}

impl StoredImportOptions {
    fn new(options: &ImportOptions) -> Self {
        let source = match &options.source {
            ImportSource::Folder(path) => StoredImportSource::Folder(path.as_path().into()),
            ImportSource::Camera(camera) => StoredImportSource::Camera(camera.into()),
        };
        let comparison = &options.comparison;
        let mut duplicates: Vec<_> = options
            .duplicates
            .iter()
            .map(|(path, action)| StoredDuplicate {
                path: path.as_path().into(),
                replaces: match action {
                    DuplicateAction::KeepBoth => None,
                    DuplicateAction::Replace(photo) => Some(photo.as_path().into()),
                },
                kept_with: comparison
                    .kept_with
                    .get(path)
                    .filter(|_| *action == DuplicateAction::KeepBoth)
                    .into_iter()
                    .flatten()
                    .map(|photo| photo.as_path().into())
                    .collect(),
            })
            .collect();
        duplicates.sort_by(|a, b| a.path.0.cmp(&b.path.0));
        let hashes = comparison.perceptual_hashes.iter();
        let mut perceptual_hashes: Vec<_> = hashes
            .map(|(file_hash, hash)| StoredPerceptualHash::new(file_hash, *hash))
            .collect();
        perceptual_hashes.sort_by(|a, b| a.file_hash.cmp(&b.file_hash));
        Self {
            source,
            include_subfolders: options.include_subfolders,
            destination: options.destination.as_ref().map(|to| StoredDestination {
                path: to.path.as_path().into(),
                by_date: to.by_date,
                remove_source: to.remove_source,
            }),
            folder: options.folder,
            new_folder: options.new_folder.clone(),
            recreate_folders: options.recreate_folders,
            template: options.template.clone(),
            combines_pairs: options.combines_pairs,
            adjustments: options.adjustments.clone(),
            keywords: options.keywords.clone(),
            duplicates,
            perceptual_hashes,
            kept_together: comparison
                .kept_together
                .iter()
                .map(|group| group.iter().map(|path| path.as_path().into()).collect())
                .collect(),
        }
    }

    /// The options for the import. The files to import are only in the job.
    pub(crate) fn to_options(&self, source: ImportSource) -> ImportOptions {
        let duplicates: HashMap<_, _> = self
            .duplicates
            .iter()
            .map(|duplicate| {
                let action = match &duplicate.replaces {
                    None => DuplicateAction::KeepBoth,
                    Some(photo) => DuplicateAction::Replace(photo.0.clone()),
                };
                (duplicate.path.0.clone(), action)
            })
            .collect();
        let kept_with = self
            .duplicates
            .iter()
            .filter(|duplicate| !duplicate.kept_with.is_empty())
            .map(|duplicate| {
                let photos = duplicate.kept_with.iter().map(|photo| photo.0.clone());
                (duplicate.path.0.clone(), photos.collect())
            });
        let hashes = self.perceptual_hashes.iter();
        let comparison = ImportComparison {
            perceptual_hashes: hashes
                .filter_map(|stored| Some((stored.file_hash.clone(), stored.read()?)))
                .collect(),
            kept_with: kept_with.collect(),
            kept_together: (self.kept_together.iter())
                .map(|group| group.iter().map(|path| path.0.clone()).collect())
                .collect(),
        };
        ImportOptions {
            source,
            include_subfolders: self.include_subfolders,
            selection: None,
            destination: self.destination.as_ref().map(|to| Destination {
                path: to.path.0.clone(),
                by_date: to.by_date,
                remove_source: to.remove_source,
            }),
            folder: self.folder,
            new_folder: self.new_folder.clone(),
            recreate_folders: self.recreate_folders,
            template: self.template.clone(),
            combines_pairs: self.combines_pairs,
            adjustments: self.adjustments.clone(),
            keywords: self.keywords.clone(),
            duplicates,
            comparison,
        }
    }
}

impl StoredImportJob {
    fn new(options: &ImportOptions) -> Self {
        let mut job = Self {
            version: CURRENT_VERSION,
            id: ImportJobId::new(),
            revision: 0,
            options: StoredImportOptions::new(options),
            state: ImportJobState::Pending,
            problem: None,
            files: None,
            unsupported: 0,
            unreadable: Vec::new(),
            created_at: Utc::now(),
            started_at: None,
            ended_at: None,
            attempts: 0,
        };
        if let Some(selection) = &options.selection {
            job.set_files(selection.iter().cloned().collect());
        }
        job
    }

    pub(crate) fn set_files(&mut self, mut files: Vec<PathBuf>) {
        files.sort();
        let files = files.into_iter().map(|path| StoredImportFile {
            path: StoredPath(path),
            state: ImportFileState::Pending,
            identity: None,
            attempts: 0,
        });
        self.files = Some(files.collect());
    }

    /// Number of handled files, including failed ones, and of all files.
    pub fn progress(&self) -> (usize, usize) {
        let files = self.files.as_deref().unwrap_or_default();
        let open = files.iter().filter(|file| file.state.is_open()).count();
        (files.len() - open, files.len())
    }

    /// Files that the import did not start with yet.
    pub(crate) fn pending_files(&self) -> impl Iterator<Item = &StoredImportFile> {
        let files = self.files.iter().flatten();
        files.filter(|file| file.state.is_open() && file.state.step().is_none())
    }

    /// Whether the user has a reason to try the failed files again.
    pub fn has_failed_files(&self) -> bool {
        let mut files = self.files.iter().flatten();
        files.any(|file| matches!(file.state, ImportFileState::Failed { .. }))
    }

    /// Whether the folders of the source and the destination are there. Fails with the one that is
    /// missing, which is on a drive that is not connected in most cases. Does not look for cameras.
    pub fn check_available(&self) -> Result<(), ServiceError> {
        let files = self.files.as_deref();
        // The folder where a drive appears can stay when the drive is gone. It is empty then.
        let has_content =
            |folder: &Path| std::fs::read_dir(folder).is_ok_and(|mut list| list.next().is_some());
        if let StoredImportSource::Folder(StoredPath(source)) = &self.options.source {
            let needs_source =
                files.is_none_or(|files| files.iter().any(|file| file.state.needs_source()));
            let was_found = files.is_some_and(|files| !files.is_empty());
            if needs_source && (!source.is_dir() || (was_found && !has_content(source))) {
                return Err(ServiceError::SourceMissing(source.clone()));
            }
        }
        let Some(StoredDestination { path, .. }) = &self.options.destination else {
            return Ok(());
        };
        let is_stored = |file: &StoredImportFile| matches!(&file.state, ImportFileState::Done(result) if result.stored.is_some());
        let has_stored = files.is_some_and(|files| files.iter().any(is_stored));
        // It is created with the first start.
        let is_missing = self.attempts > 0 && !path.0.is_dir();
        if is_missing || (has_stored && !has_content(&path.0)) {
            return Err(ServiceError::DestinationMissing(path.0.clone()));
        }
        Ok(())
    }

    /// What was done so far, in all attempts together.
    pub fn report(&self) -> ImportReport {
        let mut report = ImportReport {
            unsupported: self.unsupported,
            failed: self.unreadable.iter().map(FailedFile::from).collect(),
            is_cancelled: self.state == ImportJobState::Cancelled,
            ..Default::default()
        };
        for file in self.files.iter().flatten() {
            match &file.state {
                ImportFileState::Done(result) => add_result(&mut report, &file.path.0, result),
                ImportFileState::Failed { reason, .. } => report.failed.push(FailedFile {
                    path: file.path.0.clone(),
                    reason: reason.clone(),
                }),
                _ => {}
            }
        }
        report
    }

    fn start(&mut self) -> Result<(), ServiceError> {
        if !self.state.can_start() {
            return Err(ServiceError::JobNotStartable);
        }
        self.state = ImportJobState::Running;
        self.problem = None;
        self.started_at = Some(Utc::now());
        self.ended_at = None;
        self.attempts += 1;
        Ok(())
    }

    /// Record why the import stopped. Without a call, it counts as interrupted later.
    fn stop(&mut self, state: ImportJobState, problem: Option<String>) {
        self.interrupt_files();
        self.state = state;
        self.problem = problem;
        self.ended_at = Some(Utc::now());
    }

    /// The app ended during the import.
    fn recover(&mut self) {
        if self.state == ImportJobState::Running {
            self.stop(ImportJobState::Interrupted, None);
        }
    }

    fn interrupt_files(&mut self) {
        for file in self.files.iter_mut().flatten() {
            if let ImportFileState::Running { step } = &mut file.state {
                file.state = ImportFileState::Interrupted { step: step.take() };
            }
        }
    }

    /// Let the next start try failed files again. What was recorded about them stays, because the
    /// problem may have appeared after the library had the photo.
    fn retry_failed(&mut self) -> Result<(), ServiceError> {
        if self.state == ImportJobState::Running {
            return Err(ServiceError::JobRunning);
        }
        for file in self.files.iter_mut().flatten() {
            if let ImportFileState::Failed { step, .. } = &mut file.state {
                file.state = ImportFileState::Interrupted { step: step.take() };
            }
        }
        self.state = ImportJobState::Pending;
        Ok(())
    }
}

fn add_result(report: &mut ImportReport, source: &Path, result: &ImportFileResult) {
    let count = match result.outcome {
        ImportOutcome::Added => &mut report.added,
        ImportOutcome::Combined => &mut report.combined,
        ImportOutcome::Duplicate => &mut report.duplicates,
        ImportOutcome::FoundAgain => &mut report.found_again,
        ImportOutcome::Replaced => &mut report.replaced,
    };
    *count += 1;
    report.photos.push(ImportedPhoto {
        source: source.to_path_buf(),
        path: result.photo.0.clone(),
        is_new: result.outcome == ImportOutcome::Added,
    });
    report.with_sidecar += usize::from(result.has_sidecar);
    let problems = |list: &[StoredProblem]| list.iter().map(FailedFile::from).collect::<Vec<_>>();
    report
        .failed_sidecars
        .extend(problems(&result.failed_sidecars));
    report.not_removed.extend(problems(&result.not_removed));
    for name in &result.foreign_edits {
        *report.foreign_edits.entry(name.clone()).or_default() += 1;
    }
    report.develop.extend(result.develop.iter().cloned());
    report
        .comment_issues
        .extend(problems(&result.comment_issues));
}

#[cfg(test)]
mod tests;
