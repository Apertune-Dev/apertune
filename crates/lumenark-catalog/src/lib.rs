//! SQLite catalog storage for Lumenark.
//!
//! Manages the catalog database file (`.lumcat`) containing image references,
//! edit graphs, and metadata. Uses SQLite via `rusqlite` with bundled feature.

mod audit;
mod backup;
mod comments;
mod companions;
mod custom_metadata;
mod descriptions;
mod error;
mod file_change;
mod focus;
mod history;
mod kept_photos;
mod library;
mod perceptual_hashes;
mod schema;
mod sidecars;
mod store;
mod tree;
mod tree_undo;
mod undo;

pub use audit::{
    AuditEntry, AuditOutcome, AuditRecord, MAX_AUDIT_DETAIL_CHARS, bounded_audit_detail,
    bounded_audit_text,
};
pub use backup::{
    ExtraFile, check_catalog, copy_catalog, extra_files, image_count, is_intact, replace_catalog,
};
pub use comments::CommentMergeReport;
pub use companions::Companion;
pub use descriptions::CaptureTimeUpdate;
pub use error::CatalogError;
pub use file_change::FileChange;
pub use history::{HistoryEntry, HistorySave};
pub use kept_photos::{KeptContent, KeptDecision, KeptGroup, KeptPhotos};
pub use library::NewPhoto;
pub use schema::{CatalogSchema, SchemaObject};
pub use sidecars::{PendingSidecar, PhotoMetadata};
pub use store::{Catalog, FileCaptureTime, NewFile};
pub use tree_undo::{NodesChange, TreeKind, TreeNode};
pub use undo::{Changed, LibraryChange, PhotoValue};
