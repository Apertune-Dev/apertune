//! The Library module: looking at photos, and organizing them.
//!
//! [`view`] has the state of the module and the grid. Next to the grid are the folders and keywords
//! ([`sidebar`]), the [`filter`], and the [`details`] of the selected photos, with the
//! [`description_editor`] and the photo [`comments`]. [`similar_review`] replaces the grid to decide
//! about similar photos. After changes, [`sidecar_writer`] writes sidecars in the background.

pub mod capture_time_dialog;
pub mod comments;
pub mod description_editor;
pub mod details;
pub mod filter;
pub mod missing_files;
pub mod pairs;
pub mod sidebar;
pub mod sidecar_writer;
pub mod similar_photos;
pub mod similar_review;
pub mod undo;
pub mod view;
