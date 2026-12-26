//! Error types for lumenark-core.

use thiserror::Error;

#[derive(Error, Debug)]
pub enum CoreError {
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("Edits use format version {found}, but this app supports up to {supported}")]
    UnsupportedEditVersion { found: u32, supported: u32 },

    #[error("Capture-time details use version {found}, but this app supports {supported}")]
    UnsupportedCaptureTimeVersion { found: u32, supported: u32 },

    #[error("Invalid capture-time details: {0}")]
    InvalidCaptureTimeDetails(String),

    #[error("Invalid custom metadata: {0}")]
    InvalidCustomMetadata(String),

    #[error("Invalid comment: {0}")]
    InvalidComment(String),
}
