//! Adding photos to the library, from folders, memory cards, and cameras.
//!
//! [`scan`] looks at the source, so that the user can choose. [`photo_import`] then copies and
//! registers the photos, and [`jobs`] keeps the progress on disk, so that an import can continue
//! later. [`watched_folder`] imports photos as soon as they appear. Opening a single photo for
//! editing is in [`crate::open_photo`], and taking photos with a camera in `crate::tethering`.

pub(crate) mod jobs;
pub(crate) mod photo_import;
pub(crate) mod photo_metadata;
mod preset;
mod scan;
pub(crate) mod usb_camera;
mod watched_folder;

pub use jobs::{
    CameraFileIdentity, ImportFileResult, ImportFileState, ImportJobState, ImportJobStore,
    ImportOutcome, ImportStep, LoadedImportJobs, RemovingStep, StoredCamera, StoredDestination,
    StoredDuplicate, StoredImportFile, StoredImportJob, StoredImportOptions, StoredImportSource,
    StoredPath, StoredProblem, StoringStep,
};
pub use photo_import::{
    Destination, DuplicateAction, FailedFile, ImportComparison, ImportJob, ImportJobRun,
    ImportOptions, ImportProgress, ImportReport, ImportSource, ImportedPhoto, find_devices,
    is_on_camera,
};
pub use photo_metadata::read_missing_descriptions;
pub use preset::{ImportPreset, StartingEdits, parse_keywords};
pub use scan::{
    ImportCandidate, ImportScan, LibraryMatch, MatchKind, PhotoLook, ScanOptions, ScanUpdate,
    ThumbnailResult,
};
pub use usb_camera::UsbCamera;
pub use watched_folder::{NewPhotoOptions, WatchOptions, WatchUpdate, WatchedFolder};
