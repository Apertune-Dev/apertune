//! Application layer for Lumenark: import, edit, and export workflows.
//!
//! Every frontend (desktop, and later CLI and MCP) goes through this crate, so
//! behavior and safety checks are the same everywhere. It has no UI
//! dependencies. See ADR-011.

mod add_ons;
mod ai;
mod backup;
mod develop;
mod error;
mod export;
mod import;
mod library;
mod metadata;
mod open_photo;
mod preset_store;
mod preview;
mod ready_photos;
mod render_job;
mod settings_profile;
#[cfg(unix)]
mod tethering;
pub mod theme;
mod thumbnails;
mod video_player;

pub use add_ons::{
    AddOnKind, AddOns, CheckedLensProfiles, CheckedLook, ImportedLook, InstalledPlugin,
    LensProfileImportReport, LensProfileLibrary, LookFileKind, LookLibrary, LookPreviews,
    MAX_INPUT_BYTES, MAX_LIBRARY_FILES, MAX_LIBRARY_XML_BYTES, MAX_XML_BYTES, MissingAddOn,
    Plugins, ProfileCheck, RestoredAddOns, UnusableFile, new_effect,
};
pub use ai::{BuiltinDenoiseProvider, OnnxProvider};
pub use backup::{
    AppFiles, BackupFile, BackupInterval, BackupKind, BackupSettings, Backups, RestoreReport,
    RestoredSettings,
};
pub use develop::{
    CopiedAdjustments, CopiedEdits, CopiedRepairs, DevelopCommand, DevelopCommandOutcome,
    DevelopPreset, DevelopPresetOutcome, EditChange, FoundPeople, FoundRepairs, History,
    ImageSession, LAYER_TEMPLATE_EXTENSION, LayerParameter, LayerTemplate, LensChoice, MaskDoubt,
    NewLayer, PenFactors, PenSettings, PeopleSearch, PlacedLayers, PressureUse, RepairCopy,
    RepairCopyJob, RepairCopyReport, RepairPlace, RepairSearch, RepairSettings, Shown,
    SubjectSearch, TemplateImportReport, TemplateJob, TemplateReport, TemplateSearch,
    UprightSearch, add_brush_stroke, add_found_repairs, add_layer, add_mask_component,
    add_placed_layers, add_repair, apply_develop_command, apply_develop_command_detailed,
    apply_develop_preset, apply_develop_preset_detailed, change_edit_graph, change_edits,
    clear_brush_strokes, clear_repairs, copy_edits, duplicate_layer, export_templates,
    extend_brush_stroke, find_other_source, finish_repair_copy, finish_template, group_layers,
    import_templates, middle_of, move_layer_to, move_mask, move_repair, move_repair_source,
    remove_layer, remove_mask_component, remove_repair, rename_develop_preset, rename_layer,
    reorder_layer, set_effect_value, set_layer_adjustments, set_layer_blend_mode,
    set_layer_color_tag, set_layer_enabled, set_layer_opacity, set_mask_component_combine,
    set_mask_component_shape, set_mask_density, set_mask_edge_smoothness, set_mask_feather,
    set_mask_inverted, set_repair_settings, step_names, ungroup_layers, use_starting_detail,
    use_starting_lens, validate_develop_preset,
};
pub use error::ServiceError;
pub use export::{
    BatchExportReport, ExportBatch, ExportItem, ExportJob, ExportOutcome, ExportPreset,
    ExportProgress, ExportQueueFile, ExportRun, OverwritePolicy, PhotoExport, StoredPhoto,
    StoredQueue, builtin_presets, export_image, export_image_with_policy, export_names,
    find_export_preset, rename_export_preset,
};
pub use import::{
    CameraFileIdentity, Destination, DuplicateAction, FailedFile, ImportCandidate,
    ImportComparison, ImportFileResult, ImportFileState, ImportJob, ImportJobRun, ImportJobState,
    ImportJobStore, ImportOptions, ImportOutcome, ImportPreset, ImportProgress, ImportReport,
    ImportScan, ImportSource, ImportStep, ImportedPhoto, LibraryMatch, LoadedImportJobs, MatchKind,
    NewPhotoOptions, PhotoLook, RemovingStep, ScanOptions, ScanUpdate, StartingEdits, StoredCamera,
    StoredDestination, StoredDuplicate, StoredImportFile, StoredImportJob, StoredImportOptions,
    StoredImportSource, StoredPath, StoredProblem, StoringStep, ThumbnailResult, UsbCamera,
    WatchOptions, WatchUpdate, WatchedFolder, find_devices, is_on_camera, parse_keywords,
    read_missing_descriptions,
};
pub use library::{
    FileSearch, FileSearchReport, FoundSimilar, KeywordPathOutcome, Library, NewTime, Pair,
    PairChoice, Pairs, PerceptualHashReport, SeparateReport, SimilarGroup, SimilarNewPhoto,
    SimilarPhoto, SystemTrash, TimeChange, TrashFailure, TrashMover, TrashReport, UndoneStep,
    add_comment, calculate_perceptual_hashes, can_use_file_of, combine_pairs, comment_projection,
    delete_comment, delete_comment_at_revision, edit_comment, edit_comment_at_revision,
    find_missing_files, find_pairs, find_similar_photos, list_comments, missing_photos,
    parse_library_query, separate_pairs,
};
pub use lumenark_catalog::HistoryEntry;
pub use lumenark_core::{PhotoFilter, Place, SmartRule};
pub use lumenark_image::{
    BitDepth, EncodeOptions, OutputColor, Renderer, effect_problem, look_file_problem,
};
pub use lumenark_plugin::{Manifest, Parameter, ParameterKind, Plugin, PluginError};
#[cfg(unix)]
pub use lumenark_tether::{
    CameraInfo, FoundCamera, Setting, SettingKind, TetherError, check_library,
};
pub use metadata::{
    CustomMetadataBatchReport, CustomMetadataFailure, CustomMetadataFailureKind,
    DevelopReimportPreview, DevelopReimportPreviewReport, ReimportReport, SavedSidecars,
    SidecarNaming, SidecarReport, SidecarSettings, apply_custom_metadata_template,
    create_custom_field, create_custom_template, custom_field_definitions, custom_field_values,
    custom_metadata_projection, custom_metadata_templates, delete_custom_field,
    delete_custom_template, fill_custom_field_values, preview_develop_reimport, reimport_sidecars,
    reimport_sidecars_confirmed, rename_custom_field, rename_custom_template, save_sidecars,
    set_custom_field_values, write_sidecars,
};
pub use open_photo::{LoadedPhoto, load_photo, open_image, open_loaded, photo_path, read_photo};
pub use preset_store::{Preset, PresetStore, PresetStoreError};
pub use preview::{
    DEFAULT_JPEG_QUALITY, DEFAULT_PREVIEW_EDGE, EncodedPreview, MAX_PREVIEW_BYTES,
    MAX_PREVIEW_EDGE, MAX_THUMBNAIL_BYTES, PreviewFormat, PreviewJob, PreviewOptions,
    validate_encoded_preview,
};
pub use ready_photos::{Candidate, ReadyPhotos};
pub use render_job::{PhotoKey, RenderJob};
pub use settings_profile::{
    PROFILE_EXTENSION, SettingsProfile, free_profile_name, set_default_profile,
};
#[cfg(unix)]
pub use tethering::{
    ConnectedCamera, LiveFrame, SessionFolder, SessionSubfolders, Tethering, setting_text,
};
pub use thumbnails::{LAYER_THUMBNAIL_SIZE, THUMBNAIL_SIZE, Thumbnails};
pub use video_player::play_video;
