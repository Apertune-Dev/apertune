//! Core domain types for Lumenark.
//!
//! This crate contains the fundamental data structures used throughout
//! the application: image references, edit graphs, and layer definitions.
//! It has zero I/O dependencies — pure types only.

mod adjustments;
mod capture_time;
mod codec;
mod color_grade;
mod color_space;
mod comment;
mod custom_metadata;
mod description;
mod develop_import;
mod edit_graph;
mod edit_graph_v1;
mod edit_graph_v10;
mod edit_graph_v2;
mod edit_graph_v3;
mod edit_graph_v4;
mod edit_graph_v5;
mod edit_graph_v6;
mod edit_graph_v7;
mod edit_graph_v8;
mod edit_graph_v9;
mod effects;
mod error;
mod export_metadata;
mod focus;
mod geometry;
mod image_ref;
mod import_job_id;
mod lens;
mod library;
mod look;
mod look_list;
mod mask;
mod mask_image;
mod perceptual_hash;
mod perspective;
mod plugin_effect;
mod repair;
mod watermark;

pub use adjustments::{
    ADJUSTMENT_RANGE, AdjustmentKind, Adjustments, ColorStrength, Light, NoiseReduction,
    STRENGTH_RANGE, Sharpening, ToneCurve, ToneCurves, WhiteBalance,
};
pub use capture_time::{
    CAPTURE_TIME_DETAILS_VERSION, CaptureTimeDetails, CaptureTimeOriginal, CaptureTimeProvenance,
    format_utc_offset, parse_utc_offset,
};
pub use codec::{CodecAvailability, CodecCapability, CodecInfo, CodecOperation, MissingCodec};
pub use color_grade::{BlackWhite, ColorChange, ColorGrading, ColorMixer, MixerColor, ToneTint};
pub use color_space::{ColorSpace, ExportColor, PrinterProfile, RenderingIntent};
pub use comment::{
    CommentId, MAX_COMMENT_AUTHOR_CHARS, MAX_COMMENT_BODY_CHARS, PhotoComment,
    normalize_comment_author, normalize_comment_body,
};
pub use custom_metadata::{
    CustomFieldDefinition, CustomFieldId, CustomFieldScope, CustomFieldType,
    CustomFieldValueChange, CustomFieldValueUpdate, CustomFieldValues, CustomMetadataField,
    CustomMetadataImportReport, CustomMetadataIssue, CustomMetadataIssueKind,
    CustomMetadataTemplate, CustomTemplateId, CustomTemplateValue, MAX_CUSTOM_FIELD_NAME_CHARS,
    MAX_CUSTOM_FIELD_NAMESPACE_CHARS, MAX_CUSTOM_FIELD_VALUE_CHARS, normalize_custom_field_value,
    render_custom_template_value,
};
pub use description::{
    Description, DescriptionTemplate, DescriptionText, format_location, is_same_location,
    parse_location,
};
pub use develop_import::{
    DevelopCompatibilityReport, DevelopFieldChange, DevelopFieldIssue, DevelopImportProvenance,
    DevelopImportSummary, DevelopIssueKind, DevelopMappingOutcome, DevelopPropertyBag,
    DevelopSource, LIGHTROOM_GLOBAL_MAPPING_VERSION, map_lightroom_global,
    skipped_lightroom_global,
};
pub use edit_graph::{BlendMode, ColorTag, EditGraph, Layer, LayerId, LayerType, StartingDetail};
pub use effects::{Grain, Vignette};
pub use error::CoreError;
pub use export_metadata::{CustomMetadataSelection, ExportMetadata, MetadataChoice, MetadataParts};
pub use focus::{FocusArea, FocusInfo};
pub use geometry::{Frame, Geometry};
pub use image_ref::{
    CameraInfo, ImageFormat, ImageId, ImageRef, OutputSharpening, ResizeTarget, SharpenPreset,
    compute_file_hash,
};
pub use import_job_id::ImportJobId;
pub use lens::{Defringe, Fringes, LensCorrection, LensProfile, ManualLens};
pub use library::{
    ColorLabel, Flag, Folder, FolderId, Keyword, KeywordId, MAX_RATING, PhotoFilter, Place,
    ProjectSettings, SmartRule,
};
pub use look::{CameraProfile, CreativeLook, LookStyle};
pub use look_list::LookGroup;
pub use mask::{BrushStroke, Mask, MaskCombine, MaskComponent, MaskShape, PersonPart};
pub use mask_image::MaskImage;
pub use perceptual_hash::PerceptualHash;
pub use perspective::{Guide, Perspective, Upright};
pub use plugin_effect::PluginEffect;
pub use repair::{Repair, RepairKind};
pub use watermark::{WatermarkColor, WatermarkConfig, WatermarkPosition, WatermarkSettings};
