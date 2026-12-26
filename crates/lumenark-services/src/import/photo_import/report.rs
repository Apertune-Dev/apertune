//! The progress and the result of an import.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use lumenark_core::{CustomMetadataIssue, DevelopImportSummary};
use tracing::warn;

/// State of an import, which another thread can read and cancel.
#[derive(Debug, Default)]
pub struct ImportProgress {
    pub(crate) done: AtomicUsize,
    pub(crate) total: AtomicUsize,
    is_cancelled: AtomicBool,
    is_interrupted: AtomicBool,
}

impl ImportProgress {
    /// Number of finished files and of all files. Both are 0 while searching.
    pub fn files(&self) -> (usize, usize) {
        let total = self.total.load(Ordering::Relaxed);
        (self.done.load(Ordering::Relaxed), total)
    }

    /// Stop soon. Photos that are imported already stay in the library.
    pub fn cancel(&self) {
        self.is_cancelled.store(true, Ordering::Relaxed);
    }

    /// Stop soon, but not because the user wants that, for example because the app is closed.
    pub fn interrupt(&self) {
        self.is_interrupted.store(true, Ordering::Relaxed);
        self.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.is_cancelled.load(Ordering::Relaxed)
    }

    pub(crate) fn is_interrupted(&self) -> bool {
        self.is_interrupted.load(Ordering::Relaxed)
    }
}

/// A file that could not be imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedFile {
    pub path: PathBuf,
    pub reason: String,
}

/// A file of an import, and the photo that it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedPhoto {
    pub source: PathBuf,
    /// The file of the photo in the library.
    pub path: PathBuf,
    /// Whether the library did not have the photo before.
    pub is_new: bool,
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    /// JPEG files that are a part of a RAW photo now. They do not count as added.
    pub combined: usize,
    /// Files whose content is in the library already. They were not copied.
    pub duplicates: usize,
    /// Photos whose file was missing. They use the imported file now.
    pub found_again: usize,
    /// Photos that use the imported file instead of the one they had.
    pub replaced: usize,
    /// Files in formats that are not supported.
    pub unsupported: usize,
    /// Every file that is in the library now. Only for folders.
    pub photos: Vec<ImportedPhoto>,
    pub failed: Vec<FailedFile>,
    /// Files that were imported but could not be deleted from the source.
    pub not_removed: Vec<FailedFile>,
    /// Photos with an XMP sidecar that was read.
    pub with_sidecar: usize,
    /// Sidecars that could not be read or copied. Their photos were imported.
    pub failed_sidecars: Vec<FailedFile>,
    /// Applications with edits in sidecars that cannot be used, with the number of photos.
    pub foreign_edits: BTreeMap<String, usize>,
    /// Per-image foreign develop compatibility results.
    pub develop: Vec<DevelopImportSummary>,
    /// Custom fields that were not applied exactly as their XMP entries described.
    pub custom_metadata_issues: Vec<CustomMetadataIssue>,
    /// Comment envelopes that were not imported. Standard metadata was still imported.
    pub comment_issues: Vec<FailedFile>,
    pub is_cancelled: bool,
}

impl ImportReport {
    pub(super) fn add_failed(&mut self, path: PathBuf, error: &dyn std::error::Error) {
        warn!(path = %path.display(), %error, "Failed to import");
        let reason = error.to_string();
        self.failed.push(FailedFile { path, reason });
    }

    pub(super) fn add_not_removed(&mut self, path: PathBuf, error: &dyn std::error::Error) {
        warn!(path = %path.display(), %error, "Failed to remove source");
        let reason = error.to_string();
        self.not_removed.push(FailedFile { path, reason });
    }
}
