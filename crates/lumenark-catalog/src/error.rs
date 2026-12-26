//! Error types for lumenark-catalog.

use thiserror::Error;

#[derive(Error, Debug)]
pub enum CatalogError {
    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("Cannot read or write edits: {0}")]
    Edits(#[from] lumenark_core::CoreError),

    #[error("Catalog not found at path: {0}")]
    NotFound(String),

    #[error("Image not found in catalog: {0}")]
    ImageNotFound(String),

    #[error("Catalog already exists at path: {0}")]
    AlreadyExists(String),

    #[error("Catalog schema version {found} is newer than supported version {supported}")]
    UnsupportedVersion { found: i64, supported: i64 },

    #[error("The name {0} is already used here")]
    NameExists(String),

    #[error("Folder or keyword not found in catalog")]
    EntryNotFound,

    #[error("Nothing can be moved into itself")]
    InsideItself,

    #[error("A smart folder contains the photos that match its rule, nothing else")]
    SmartFolder,

    #[error("A project must stay at the top level, it cannot be moved into a folder")]
    ProjectNesting,

    #[error("Cannot read or write the rule of a smart folder: {0}")]
    Rule(#[from] serde_json::Error),

    #[error("A keyword needs a name without /")]
    InvalidKeyword,

    #[error("The catalog is damaged: {0}")]
    Damaged(String),

    #[error("The catalog is in use")]
    InUse,

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Audit log error: {0}")]
    Audit(String),

    #[error("Custom field not found in catalog: {0}")]
    CustomFieldNotFound(String),

    #[error("Custom field is still used by values or templates: {0}")]
    CustomFieldInUse(String),

    #[error("Custom metadata template not found in catalog: {0}")]
    CustomTemplateNotFound(String),

    #[error("The custom metadata name {0} is already used here")]
    CustomMetadataNameExists(String),

    #[error("Invalid custom metadata: {0}")]
    InvalidCustomMetadata(String),

    #[error("Invalid comment: {0}")]
    InvalidComment(String),
}

impl CatalogError {
    /// Whether the catalog could not be reached, so that nothing is known about its content.
    pub(crate) fn is_no_access(&self) -> bool {
        use rusqlite::ErrorCode::{CannotOpen, DatabaseBusy, DatabaseLocked, PermissionDenied};

        match self {
            Self::InUse | Self::Io(_) | Self::NotFound(_) => true,
            Self::Database(e) => matches!(
                e.sqlite_error_code(),
                Some(CannotOpen | DatabaseBusy | DatabaseLocked | PermissionDenied)
            ),
            _ => false,
        }
    }
}
