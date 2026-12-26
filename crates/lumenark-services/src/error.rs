//! Error types for lumenark-services.

use std::path::PathBuf;

use crate::metadata::xmp::XmpError;
use lumenark_catalog::CatalogError;
use lumenark_core::{LayerId, MissingCodec};
use lumenark_image::ImageError;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ServiceError {
    #[error(transparent)]
    Image(#[from] ImageError),

    #[error(transparent)]
    Catalog(#[from] CatalogError),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Xmp(#[from] XmpError),

    #[error("The photo is missing, or its drive is not connected")]
    PhotoMissing,

    #[error("The file is missing, or its drive is not connected: {0}")]
    FileMissing(PathBuf),

    #[error("The file was changed by another program after its import: {0}")]
    FileChanged(PathBuf),

    #[error("The sidecar or catalog state changed after the re-import preview: {0}. Preview again")]
    ReimportChanged(PathBuf),

    #[error("No program could open the video {0}. Choose one for this kind of file in the system")]
    NoPlayer(PathBuf),

    #[error("The sidecar contains metadata that is not in the library")]
    UnreadSidecar(PathBuf),

    #[error("The backup disappeared: {0}")]
    BackupMissing(PathBuf),

    #[error("This file is the catalog itself. Choose a backup")]
    RestoreFromItself,

    #[error("Refusing to overwrite an original image: {0}")]
    WouldOverwriteOriginal(PathBuf),

    #[error("Destination file already exists: {0}")]
    DestinationExists(PathBuf),

    #[error("Photos on a camera or memory card must be copied to a folder")]
    DestinationRequired,

    #[error("The destination folder is on a camera or memory card")]
    DestinationOnCamera,

    #[error("This folder does not exist: {0}")]
    FolderMissing(PathBuf),

    #[error("The develop preset \"{0}\" does not exist any more")]
    PresetMissing(String),

    #[error("Only folders can be watched, not cameras")]
    CameraNotWatchable,

    #[error("The destination folder needs a complete path")]
    RelativeDestination,

    #[error("The copy differs from the original file")]
    DamagedCopy,

    #[error("The camera shows no photos. Unlock it, and allow access to files if it asks")]
    CameraLocked,

    #[error(
        "Another program uses the camera. Close programs that show its photos, then \
         connect it again"
    )]
    CameraInUse,

    #[error("The system does not allow access to the camera")]
    CameraNotAllowed,

    #[error("The connection to the camera was lost")]
    CameraDisconnected,

    #[error("The camera reported an error: {0}")]
    Camera(mtp_rs::Error),

    #[error("A smart folder cannot be based on another smart folder")]
    NestedRule,

    #[error("This file belongs to another photo of the library: {0}")]
    FileOfOtherPhoto(PathBuf),

    #[error("This is not the same photo, because its content is different: {0}")]
    DifferentFile(PathBuf),

    #[error("The photo to replace is not in the library any more: {0}")]
    NothingToReplace(PathBuf),

    #[error("A RAW file and another format cannot replace each other: {0}")]
    DifferentKind(PathBuf),

    #[error("There is no other part of the photo that is large enough. Use a smaller size")]
    NoRepairSource,

    #[error("The repair does not exist anymore")]
    RepairNotFound,

    #[error("The source folder is missing, or its drive is not connected: {0}")]
    SourceMissing(PathBuf),

    #[error("The destination folder is missing, or its drive is not connected: {0}")]
    DestinationMissing(PathBuf),

    #[error("The library has this photo, but its file is missing or was changed: {0}")]
    CopyChanged(PathBuf),

    #[error("Imports from cameras must be recorded")]
    CameraNotRecorded,

    #[error("This camera is not connected: {0}. Connect it and turn it on, then continue")]
    CameraMissing(String),

    #[error("Several cameras of this model are connected: {0}. Connect only the right one")]
    CameraAmbiguous(String),

    #[error(
        "The photos are not on the camera: {0}. If it has another memory card now, insert the \
         first one, then continue"
    )]
    CameraPhotosMissing(String),

    #[error("The photo is not on the camera any more")]
    PhotoNotOnCamera,

    #[error("The progress of the import could not be stored: {0}")]
    JobStore(std::io::Error),

    #[error("This import does not exist any more")]
    JobMissing,

    #[error("This import is running already")]
    JobRunning,

    #[error("This import is complete")]
    JobNotStartable,

    #[error("The file of this import is damaged: {0}")]
    JobDamaged(String),

    #[error("This import was stored by another version of the app (format {0})")]
    JobVersion(u32),

    #[error("Cancelled")]
    Cancelled,

    #[error("Layer not found: {0:?}")]
    LayerNotFound(LayerId),

    #[error("Layer {0:?} is not a group")]
    NotAGroup(LayerId),

    #[error("No subject stands out there. Draw the box closer around it, or use the brush")]
    NoSubject,

    #[error("This was not found in the photo. People have to be big enough and visible")]
    NoPeople,

    #[error(transparent)]
    People(#[from] lumenark_people::PeopleError),

    #[error("The template cannot be used: {0}")]
    Template(lumenark_core::CoreError),

    #[error("The template file cannot be used: {0}")]
    TemplateFile(String),

    #[error("The settings profile cannot be used: {0}")]
    Profile(String),

    #[error("The theme cannot be used: {0}")]
    Theme(String),

    #[error("The plugin cannot be used: {0}")]
    Plugin(#[from] lumenark_plugin::PluginError),

    #[error("“{name}” cannot be used: {problem}")]
    LookFile { name: String, problem: String },

    #[error("“{name}” cannot be used as a lens profile: {problem}")]
    LensProfileFile { name: String, problem: String },

    #[error("The lens profile library reached its file or decoded-size limit")]
    LensProfileLibraryFull,

    #[error("There are not enough clear lines. Draw some along walls or edges")]
    NoLines,

    #[error("No layers to group")]
    NothingToGroup,

    #[error("Mask component {0} is not a brush")]
    NotABrush(usize),

    #[error("Mask component index {0} out of bounds")]
    MaskIndexOutOfBounds(usize),

    #[error("DNG export requires a RAW source file: {0}")]
    CannotExportDngFromNonRaw(PathBuf),

    #[error("Encoded preview is {actual} bytes; the limit is {limit} bytes")]
    PreviewTooLarge { actual: usize, limit: usize },

    #[error("Invalid parameter: {0}")]
    InvalidParameter(String),

    #[error("Comment not found in catalog: {0}")]
    CommentNotFound(String),

    #[error("The comment changed after it was loaded: {0}. Reload the thread and try again")]
    CommentConflict(String),
}

impl ServiceError {
    /// The missing codec provider, if that is why the operation failed. Frontends match on
    /// this instead of on the text of the error.
    pub fn missing_codec(&self) -> Option<&MissingCodec> {
        match self {
            Self::Image(error) => error.missing_codec(),
            _ => None,
        }
    }
}

impl From<mtp_rs::Error> for ServiceError {
    fn from(error: mtp_rs::Error) -> Self {
        use mtp_rs::Error;
        match error {
            Error::ExclusiveAccess => Self::CameraInUse,
            Error::PermissionDenied => Self::CameraNotAllowed,
            // A camera that does not answer will not answer for the next photo either.
            Error::Disconnected | Error::DeviceReset | Error::NoDevice | Error::Timeout => {
                Self::CameraDisconnected
            }
            error => Self::Camera(error),
        }
    }
}
