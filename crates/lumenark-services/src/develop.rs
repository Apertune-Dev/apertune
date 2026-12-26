//! Editing photos: everything that changes the edit graph.
//!
//! [`session`] is the photo that is open in a window, with its [`history`]. [`layers`], [`repairs`],
//! and [`upright`] change it, and [`preset`], [`layer_template`], and [`edit_copy`] use edits for
//! other photos. [`commands`] does the same without a window, for the MCP server. New RAW photos
//! begin with [`starting_detail`] and [`starting_lens`]. Pixels are calculated in `lumenark-image`.

mod commands;
mod edit_copy;
pub(crate) mod history;
mod layer_template;
mod layers;
mod mask_moves;
mod pen_pressure;
mod people;
pub(crate) mod preset;
mod repair_search;
mod repairs;
pub(crate) mod session;
mod sky;
pub(crate) mod starting_detail;
pub(crate) mod starting_lens;
mod step_name;
mod upright;
mod validation;

pub use commands::{
    DevelopCommand, DevelopCommandOutcome, LayerParameter, NewLayer, apply_develop_command,
    apply_develop_command_detailed,
};
pub use edit_copy::{
    CopiedEdits, DevelopPresetOutcome, EditChange, apply_develop_preset,
    apply_develop_preset_detailed, change_edit_graph, change_edits, copy_edits,
};
pub use history::History;
pub use layer_template::{
    LAYER_TEMPLATE_EXTENSION, LayerTemplate, MaskDoubt, PlacedLayers, TemplateImportReport,
    TemplateJob, TemplateReport, TemplateSearch, add_placed_layers, export_templates,
    finish_template, import_templates,
};
pub use layers::{
    add_brush_stroke, add_layer, add_mask_component, clear_brush_strokes, duplicate_layer,
    extend_brush_stroke, group_layers, move_layer_to, move_mask, remove_layer,
    remove_mask_component, rename_layer, reorder_layer, set_effect_value, set_layer_adjustments,
    set_layer_blend_mode, set_layer_color_tag, set_layer_enabled, set_layer_opacity,
    set_mask_component_combine, set_mask_component_shape, set_mask_density,
    set_mask_edge_smoothness, set_mask_feather, set_mask_inverted, ungroup_layers,
};
pub use pen_pressure::{PenFactors, PenSettings, PressureUse};
pub use people::{FoundPeople, PeopleSearch};
pub use preset::{CopiedAdjustments, DevelopPreset, rename_develop_preset};
pub use repair_search::{
    CopiedRepairs, FoundRepairs, RepairCopy, RepairCopyJob, RepairCopyReport, RepairSearch,
    add_found_repairs, finish_repair_copy,
};
pub use repairs::{
    RepairPlace, RepairSettings, add_repair, clear_repairs, find_other_source, middle_of,
    move_repair, move_repair_source, remove_repair, set_repair_settings,
};
pub use session::{ImageSession, LensChoice, Shown, SubjectSearch};
pub use sky::SkySearch;
pub use starting_detail::use_starting_detail;
pub use starting_lens::use_starting_lens;
pub use step_name::step_names;
pub use upright::UprightSearch;
pub use validation::validate_develop_preset;
