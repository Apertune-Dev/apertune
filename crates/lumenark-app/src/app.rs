//! Main application state and UI layout.
//!
//! This module only handles widgets, dialogs, and status messages. Workflows
//! live in `lumenark-services` so other frontends can share them.
//!
//! [`LumenarkApp`] and what the window shows around the modules is here. [`opening`] opens and closes
//! photos, [`keyboard`] handles shortcuts, and [`paths`] says where files are. The modules are in
//! [`crate::library::view`], [`crate::develop::editor`], and [`crate::export`].

use std::sync::Arc;

use eframe::{egui, egui_wgpu};
use lumenark_catalog::Catalog;
use lumenark_core::{ImageId, ImageRef};
use lumenark_services::{
    ImageSession, Place, Renderer, ServiceError, Thumbnails, use_starting_detail, use_starting_lens,
};
use serde::{Deserialize, Serialize};
use tracing::{error, warn};

use crate::app::paths::{
    export_presets_path, import_presets_path, lens_profiles_path, looks_path, plugins_path,
    presets_path, settings_path, settings_profiles_path, themes_path, thumbnail_path,
};
use crate::backup_window::BackupWindow;
use crate::develop::adjustments_panel::AdjustmentTools;
use crate::develop::area_tools::SubjectTarget;
use crate::develop::canvas::ImageCanvas;
use crate::develop::crop_tool::CropTool;
use crate::develop::focus_mode::{FocusMode, show_panel};
use crate::develop::focus_points::FocusPoints;
use crate::develop::histogram::HistogramView;
use crate::develop::layer_templates::LayerTemplates;
use crate::develop::layers_panel::LayerSelection;
use crate::develop::lens_panel::LensPanel;
use crate::develop::look_panel::LookPanel;
use crate::develop::loupe::Loupe;
use crate::develop::mask_tools::{CanvasTool, MaskTools};
use crate::develop::people_tool::PeopleTool;
use crate::develop::preview::PreviewTexture;
use crate::develop::repair_search::RepairSharing;
use crate::develop::repair_tool::RepairTool;
use crate::import::Import;
use crate::import::watch::Watch;
use crate::library::description_editor::DescriptionReader;
use crate::library::missing_files::MissingFiles;
use crate::library::sidecar_writer::SidecarWriter;
use crate::library::similar_photos::SimilarPhotos;
use crate::library::view::LibraryView;
use crate::pen::tablet_keys::TabletInput;
use crate::plugin_window::PluginWindow;
use crate::screens::colors::WindowScreen;
use crate::screens::hdr::WindowHdr;
use crate::screens::second_screen::SecondScreens;
use crate::screens::second_window::SecondWindow;
use crate::settings::ai_settings::AiCheck;
use crate::settings::profiles::SettingsProfiles;
use crate::settings::theme_settings::ThemeSettings;
use crate::settings::window::{SettingsPage, centered};
use crate::settings::{Settings, SettingsFile};
use crate::shortcuts::ShortcutAction;
use crate::tasks::{TaskResult, Tasks};
use crate::tether::Tether;
use crate::theme;
use crate::thumbnail_textures::ThumbnailTextures;

mod keyboard;
mod opening;
mod paths;

pub(crate) use opening::OpenRequest;
pub(crate) use paths::{
    backup_files, default_catalog, export_queue_path, layer_templates_path, previous_catalog,
};

/// Seconds until edits that could not be saved are saved again.
const SAVE_RETRY_SECONDS: f64 = 5.0;

/// A main view, chosen with the module switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Module {
    Library,
    Develop,
    Export,
}

/// Main application state.
pub struct LumenarkApp {
    /// The catalog database. `None` if it could not be opened.
    pub(crate) catalog: Option<Catalog>,
    /// The Library module.
    pub(crate) library: LibraryView,
    pub(crate) import: Import,
    pub(crate) watch: Watch,
    pub(crate) tether: Tether,
    pub(crate) backup_window: BackupWindow,
    pub(crate) sidecars: SidecarWriter,
    pub(crate) missing_files: MissingFiles,
    pub(crate) similar: SimilarPhotos,
    pub(crate) description_reader: DescriptionReader,
    /// The image being edited.
    pub(crate) session: Option<ImageSession>,
    /// Whether the session has edits that are not in the catalog yet.
    unsaved_edits: bool,
    /// When to try again after saving failed, in seconds since the start.
    save_retry_at: Option<f64>,
    /// The open photo and its virtual copies. Empty without a catalog.
    pub(crate) variants: Vec<ImageRef>,
    /// Number of images in the catalog.
    image_count: usize,
    /// The active module.
    pub(crate) module: Module,
    /// Renders previews and exports.
    pub(crate) renderer: Arc<Renderer>,
    /// Registry of AI providers for routing capabilities.
    pub(crate) ai_registry: lumenark_ai::ProviderRegistry,
    /// The rendered preview of the session.
    pub(crate) preview: PreviewTexture,
    /// The unedited preview, for before/after comparison.
    pub(crate) preview_before: PreviewTexture,
    /// A part of the photo at 100%.
    pub(crate) loupe: Loupe,
    /// Histogram of the session.
    pub(crate) histogram: HistogramView,
    /// Zoom and pan of the canvas.
    pub(crate) canvas: ImageCanvas,
    /// Status message shown in the status bar.
    pub(crate) status_message: String,
    /// Whether a status message is an error.
    pub(crate) status_is_error: bool,
    pub(crate) settings: Settings,
    settings_file: SettingsFile,
    pub(crate) step_names: crate::develop::tabs::StepNames,
    pub(crate) settings_window: crate::settings::window::SettingsWindow,
    pub(crate) ai_check: AiCheck,
    /// AI providers get one photo at a time.
    pub(crate) ai_queue: std::sync::Arc<tokio::sync::Semaphore>,
    /// Whether the About dialog is open.
    about_open: bool,
    /// The hamburger icon of the app menu, loaded on first use.
    menu_icon: Option<egui::TextureHandle>,
    /// Loads and exports photos in the background (ADR-006).
    pub(crate) tasks: Tasks,
    /// Whether a photo is being loaded.
    pub(crate) is_loading: bool,
    /// Photos that are ready before the user opens them.
    pub(crate) next_photos: crate::develop::ready_photos::NextPhotos,
    /// Whether the user went back to the open photo while another one was loading.
    is_outdated_load: bool,
    /// The photo to load after that. Only the latest one counts, so that stepping
    /// through photos quickly does not load all of them.
    pub(crate) waiting: Option<OpenRequest>,
    /// The virtual copy to open when loading has finished.
    requested_variant: Option<ImageId>,
    /// The photo of the library that the user chose, until it is shown.
    pub(crate) opening: Option<ImageId>,
    /// The photo that the filmstrip has scrolled to.
    pub(crate) shown_in_filmstrip: Option<ImageId>,
    /// Selected layers in the layer stack.
    pub(crate) selection: LayerSelection,
    /// Cached thumbnails for the layer stack panel.
    pub(crate) layer_thumbnails: crate::develop::layer_thumbnails::LayerThumbnailCache,
    /// Camera profiles and creative looks.
    pub(crate) look_panel: LookPanel,
    /// Controls for adjustments.
    pub(crate) adjustment_tools: AdjustmentTools,
    /// Tools for editing masks on the canvas.
    pub(crate) mask_tools: MaskTools,
    pub(crate) people: PeopleTool,
    /// Where the sky is searched at the moment.
    pub(crate) sky_search: Option<SubjectTarget>,
    pub(crate) pen_trial: crate::pen::settings::PenTrial,
    /// Crop and rotation of the photo.
    pub(crate) crop_tool: CropTool,
    pub(crate) repair_tool: RepairTool,
    pub(crate) repair_sharing: RepairSharing,
    /// Choosing the lens.
    pub(crate) lens_panel: LensPanel,
    /// State of the Export module: the queue and the destination.
    pub(crate) export_state: crate::export::run::ExportState,
    /// Adjustments copied from a photo, ready to paste.
    pub(crate) copied_adjustments: Option<lumenark_services::CopiedEdits>,
    /// Saved develop presets.
    pub(crate) preset_store: lumenark_services::PresetStore<lumenark_services::DevelopPreset>,
    pub(crate) export_presets: lumenark_services::PresetStore<lumenark_services::ExportPreset>,
    pub(crate) import_presets: lumenark_services::PresetStore<lumenark_services::ImportPreset>,
    pub(crate) layer_templates: LayerTemplates,
    /// The dialog for develop presets.
    pub(crate) preset_window: Option<crate::develop::edit_presets::PresetWindow>,
    /// Whether to show the photo without edits.
    pub(crate) show_before: bool,
    /// Whether the Library module shows a large loupe view instead of the grid.
    pub(crate) loupe_active: bool,
    /// Whether the Library module shows two photos side by side for comparison.
    pub(crate) compare_active: bool,
    /// The photo shown on the right side of the compare view (the candidate).
    pub(crate) compare_photo_id: Option<ImageId>,
    /// The session for the right side of the compare view.
    pub(crate) compare_session: Option<ImageSession>,
    /// Whether the right-side compare photo is still loading.
    pub(crate) compare_loading: bool,
    /// The canvas for the right side of the compare view.
    pub(crate) compare_canvas: ImageCanvas,
    /// The preview texture for the right side of the compare view.
    pub(crate) compare_preview: PreviewTexture,
    /// Last known zoom of the left canvas, for change detection.
    pub(crate) compare_last_left_view: (f32, egui::Vec2),
    /// Last known zoom of the right canvas, for change detection.
    pub(crate) compare_last_right_view: (f32, egui::Vec2),
    /// The name typed for a new snapshot in the history panel.
    pub(crate) snapshot_name: String,
    pub(crate) focus_points: FocusPoints,
    /// Exists while only the photo is shown.
    pub(crate) focus_mode: Option<FocusMode>,
    pub(crate) second_window: SecondWindow,
    pub(crate) second_screens: SecondScreens,
    pub(crate) tablet_input: TabletInput,
    pub(crate) main_screen: WindowScreen,
    pub(crate) main_hdr: WindowHdr,
    /// Whether the layers are also shown as nodes.
    pub(crate) node_view_open: bool,
    pub(crate) settings_profiles: SettingsProfiles,
    pub(crate) theme_settings: ThemeSettings,
    pub(crate) plugin_window: PluginWindow,
}

impl LumenarkApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> std::io::Result<Self> {
        let (settings_file, settings) = SettingsFile::load(settings_path());
        let settings_profiles = SettingsProfiles::load(settings_profiles_path());
        let settings = settings_profiles.at_start(settings);
        theme::apply(&cc.egui_ctx, &settings.theme);

        crate::pen::install(cc);
        let main_screen = WindowScreen::new(cc);
        let main_hdr = WindowHdr::new(cc);
        let mut app = Self {
            catalog: None,
            library: LibraryView::new(ThumbnailTextures::new(Thumbnails::new(thumbnail_path()))),
            import: Import::default(),
            watch: Watch::default(),
            tether: Tether::default(),
            backup_window: BackupWindow::default(),
            sidecars: SidecarWriter::default(),
            missing_files: MissingFiles::default(),
            similar: SimilarPhotos::default(),
            description_reader: DescriptionReader::default(),
            session: None,
            unsaved_edits: false,
            save_retry_at: None,
            variants: Vec::new(),
            image_count: 0,
            module: match settings.start_module {
                // There is nothing to export yet.
                Module::Export => Module::Library,
                module => module,
            },
            renderer: Arc::new(create_renderer(&cc.egui_ctx, cc.wgpu_render_state.as_ref())),
            ai_registry: settings.ai.registry(),
            preview: PreviewTexture::new(cc.wgpu_render_state.clone()),
            preview_before: PreviewTexture::new(cc.wgpu_render_state.clone()),
            loupe: Loupe::new(cc.wgpu_render_state.clone()),
            histogram: HistogramView::default(),
            canvas: ImageCanvas::default(),
            status_message: "Ready".to_string(),
            status_is_error: false,
            settings,
            settings_file,
            step_names: Default::default(),
            settings_window: Default::default(),
            ai_check: AiCheck::default(),
            ai_queue: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
            about_open: false,
            menu_icon: None,
            tasks: Tasks::new()?,
            is_loading: false,
            next_photos: Default::default(),
            is_outdated_load: false,
            waiting: None,
            requested_variant: None,
            opening: None,
            shown_in_filmstrip: None,
            selection: LayerSelection::default(),
            layer_thumbnails: crate::develop::layer_thumbnails::LayerThumbnailCache::new(),
            adjustment_tools: AdjustmentTools::default(),
            mask_tools: MaskTools::default(),
            people: PeopleTool::default(),
            sky_search: None,
            pen_trial: Default::default(),
            crop_tool: CropTool::default(),
            repair_tool: RepairTool::default(),
            repair_sharing: RepairSharing::default(),
            lens_panel: LensPanel::load(lens_profiles_path()),
            export_state: crate::export::run::ExportState::default(),
            copied_adjustments: None,
            preset_store: lumenark_services::PresetStore::load(presets_path()),
            export_presets: lumenark_services::PresetStore::load(export_presets_path()),
            import_presets: lumenark_services::PresetStore::load(import_presets_path()),
            layer_templates: LayerTemplates::load(),
            preset_window: None,
            show_before: false,
            loupe_active: false,
            compare_active: false,
            compare_photo_id: None,
            compare_session: None,
            compare_loading: false,
            compare_canvas: ImageCanvas::default(),
            compare_preview: PreviewTexture::new(cc.wgpu_render_state.clone()),
            compare_last_left_view: ImageCanvas::default().view(),
            compare_last_right_view: ImageCanvas::default().view(),
            snapshot_name: String::new(),
            focus_points: FocusPoints::default(),
            focus_mode: None,
            settings_profiles,
            theme_settings: ThemeSettings::load(themes_path()),
            plugin_window: PluginWindow::load(plugins_path()),
            look_panel: LookPanel::load(looks_path()),
            node_view_open: false,
            second_screens: SecondScreens::default(),
            tablet_input: TabletInput::default(),
            second_window: SecondWindow::new(
                cc.wgpu_render_state.clone(),
                main_screen.another(),
                main_hdr.another(),
            ),
            main_screen,
            main_hdr,
        };

        app.library.layer_templates = app.layer_templates.names();
        app.open_catalog();
        app.apply_screen();
        app.apply_soft_proof();
        use_starting_detail(app.settings.sharpens_new_raw);
        use_starting_lens(app.settings.corrects_lens_of_new_raw);
        Ok(app)
    }

    /// Apply or clear the soft proof transform on the renderer.
    pub(crate) fn apply_soft_proof(&mut self) {
        let settings = &self.settings.soft_proof;
        if !settings.enabled {
            self.renderer.set_proof(None, false);
            self.invalidate_previews();
            return;
        }
        let Some(printer) = settings.printer() else {
            self.renderer.set_proof(None, false);
            return;
        };
        match lumenark_image::ProofTransform::new(&printer) {
            Ok(proof) => {
                self.renderer.set_proof(Some(proof), settings.gamut_warning);
            }
            Err(e) => {
                self.show_error("Soft proof is off", &e);
                self.settings.soft_proof.enabled = false;
                self.renderer.set_proof(None, false);
            }
        }
        self.invalidate_previews();
    }

    pub(crate) fn show_status(&mut self, message: impl Into<String>) {
        self.status_message = message.into();
        self.status_is_error = false;
    }

    /// Log an error and show it in the status bar.
    pub(crate) fn show_error(&mut self, context: &str, e: &dyn std::error::Error) {
        error!(error = %e, "{context}");
        self.status_message = format!("{context}: {e}");
        self.status_is_error = true;
    }

    /// The message in the status bar, if it is an error.
    pub(crate) fn shown_error(&self) -> Option<&str> {
        self.status_is_error.then_some(&self.status_message)
    }

    /// Show results of background tasks.
    fn handle_finished_tasks(&mut self, ctx: &egui::Context) {
        while let Some(result) = self.tasks.next_result() {
            match result {
                TaskResult::Loaded(result) => self.finish_loading(ctx, result),
                TaskResult::ReadAhead { path, result } => {
                    self.finish_reading_ahead(ctx, path, result);
                }
                TaskResult::VideoOpened(Ok(())) => {
                    self.show_status("The video is open in the default player");
                }
                TaskResult::VideoOpened(Err(e)) => {
                    self.show_error("Failed to play the video", e.as_ref());
                }
                TaskResult::CompareLoaded { id, result } => {
                    self.finish_compare_loading(ctx, id, result);
                }
                TaskResult::Exported(result) => self.finish_export(result),
                TaskResult::ImportStopped(result) => self.finish_import_job(ctx, result),
                TaskResult::ImportJobs(result) => self.show_import_jobs(result),
                TaskResult::FilesChecked(result) => self.finish_checking_files(result),
                TaskResult::SimilarFound(result) => self.finish_finding_similar(result),
                TaskResult::FilesFound(result) => self.finish_finding_files(ctx, result),
                TaskResult::BackedUp(result) => self.finish_backup(ctx, result),
                TaskResult::BackupList(result) => self.show_backup_list(result),
                TaskResult::Restored(result) => self.finish_restore(ctx, result),
                TaskResult::DescriptionsRead(result) => self.finish_reading_descriptions(result),
                TaskResult::SidecarsWritten(result) => self.finish_sidecars(ctx, result),
                TaskResult::SidecarsSaved(result) => self.finish_saving_sidecars(result),
                TaskResult::Devices(result) => self.show_devices(result),
                TaskResult::Subject { target, result } => self.finish_subject(target, result),
                TaskResult::Sky { target, result } => self.finish_sky(target, result),
                TaskResult::People { image, result } => self.finish_people(ctx, image, result),
                TaskResult::Upright { id, result } => self.finish_upright(id, result),
                TaskResult::Repairs { id, result } => self.finish_repair_search(id, result),
                TaskResult::RepairsCopied(result) => self.finish_repair_copies(result),
                TaskResult::TemplatePlaced { id, result } => {
                    self.finish_placing_template(id, result);
                }
                TaskResult::TemplatesPlaced(result) => self.finish_placing_templates(result),
                TaskResult::Thumbnail { id, result } => {
                    if let Ok(loaded) = &result {
                        self.library.set_missing(id, loaded.is_missing);
                    }
                    if let Err(e) = self.library.thumbnails.finish(ctx, id, result) {
                        self.show_error("Failed to create thumbnail", &*e);
                    }
                }
                TaskResult::AiTagged { id, result } => {
                    self.finish_auto_tag(id, result);
                }
                TaskResult::PluginChecked(result) => self.finish_plugin_check(result),
                TaskResult::LooksRendered(result) => self.finish_look_previews(ctx, result),
                TaskResult::LookChecked(result) => self.finish_look_check(result),
                TaskResult::LensProfilesChecked(result) => self.finish_lens_profile_check(result),
                TaskResult::ProfileChecked { pending, fitting } => {
                    self.finish_profile_check(&pending, fitting);
                }
                TaskResult::AiChecked { config, result } => {
                    self.finish_ai_check(&config, result);
                }
            }
        }
    }

    /// The settings of the project that contains the currently selected
    /// library place, if any.
    pub(crate) fn current_project_settings(&self) -> Option<lumenark_core::ProjectSettings> {
        let catalog = self.catalog.as_ref()?;
        let place = self.library.place;
        self.library
            .library
            .project_settings_for_place(catalog, &place)
            .ok()
            .flatten()
    }

    /// The watermark of the project whose photos are exported. `None` without a project or a
    /// watermark, when the text is empty, or when it is damaged (a warning is logged).
    pub(crate) fn export_project_watermark(&self) -> Option<lumenark_core::WatermarkConfig> {
        let project = self.export_state.project?;
        let settings = self.catalog.as_ref()?.project_settings(project).ok()??;
        match serde_json::from_str::<lumenark_core::WatermarkConfig>(&settings.watermark?) {
            Ok(config) if !config.is_empty() => Some(config),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "Damaged project watermark JSON, ignoring");
                None
            }
        }
    }

    /// The watermark to apply on export: that of the project when it has one, otherwise the
    /// global watermark from the settings.
    pub(crate) fn export_watermark(&self) -> Option<lumenark_core::WatermarkConfig> {
        let project = self.export_project_watermark();
        crate::settings::resolve_watermark(project, &self.settings.watermark)
    }

    /// Render everything that shows the photo again.
    pub(crate) fn invalidate_previews(&mut self) {
        self.preview.invalidate();
        self.preview_before.invalidate();
        self.second_window.preview.invalidate();
        self.loupe.texture.invalidate();
    }

    /// Render the open photos again, because the available effects changed.
    pub(crate) fn show_other_effects(&mut self) {
        self.invalidate_previews();
        self.compare_preview.invalidate();
        self.layer_thumbnails.clear();
        self.histogram.invalidate();
    }

    /// Update everything that depends on the edits of the previous image or variant.
    pub(crate) fn show_other_edits(&mut self) {
        self.invalidate_previews();
        self.histogram.invalidate();
        self.show_before = false;
        self.lens_panel.reset();
        self.repair_tool.select(None);
        self.crop_tool.guides.clear();
        self.select_layers(Vec::new());
        // Reading the whole library again takes long if it is large.
        let is_known = |id| self.library.library.image(id).is_some();
        let is_new = self
            .session
            .as_ref()
            .is_some_and(|s| !is_known(s.image_ref().id));
        let was_outdated = self.library.is_outdated;
        self.refresh_catalog_info();
        self.library.is_outdated = was_outdated || is_new;
    }

    /// Read what the UI shows about the catalog. Not needed in every frame.
    pub(crate) fn refresh_catalog_info(&mut self) {
        self.library.is_outdated = true;
        let Some(catalog) = &self.catalog else { return };
        let path = self.session.as_ref().map(|s| s.image_ref().path.clone());
        let variants = path.map_or(Ok(Vec::new()), |path| catalog.list_variants(&path));
        let result = variants.and_then(|variants| {
            self.variants = variants;
            self.image_count = catalog.count()?;
            Ok(())
        });
        if let Err(e) = result {
            self.show_error("Failed to read the catalog", &e);
        }
    }

    /// Switch to another module.
    pub(crate) fn set_module(&mut self, module: Module) {
        self.finish_descriptions(&[]);
        self.module = module;
        if module != Module::Develop {
            self.choose_tool(CanvasTool::None);
        }
        self.show_before = false;
    }

    /// Write pending edits to the catalog. On failure they stay pending.
    pub(crate) fn save_edits(&mut self) -> Result<(), ServiceError> {
        if self.unsaved_edits
            && let (Some(catalog), Some(session)) = (&self.catalog, &mut self.session)
        {
            session.save(catalog)?;
            self.library.thumbnails.invalidate(session.image_ref().id);
            self.unsaved_edits = false;
        }
        Ok(())
    }

    /// Save after an edit. If that fails, tell the user and try again later.
    fn save_automatically(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if self.save_retry_at.is_some_and(|time| now < time) {
            return;
        }
        let failed_before = self.save_retry_at.take().is_some();
        match self.save_edits() {
            Ok(()) if failed_before => self.show_status("Edits are saved again"),
            Ok(()) => {}
            Err(e) => {
                self.save_retry_at = Some(now + SAVE_RETRY_SECONDS);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(SAVE_RETRY_SECONDS));
                if !failed_before {
                    self.show_error("Failed to save edits, trying again", &e);
                }
            }
        }
    }

    /// Save edits, tell the user, and exit, because the window cannot be drawn.
    fn exit_after_device_loss(&mut self) -> ! {
        self.save_last_export_queue();
        let saved = match self.save_edits() {
            Ok(()) if !self.unsaved_edits => "Your edits are saved.",
            _ => "Your latest edits could not be saved.",
        };
        // Drawn by the system, so it works without the graphics device.
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Lumenark")
            .set_description(format!(
                "The graphics card stopped responding, and Lumenark must close. \
                 {saved} Please start Lumenark again."
            ))
            .show();
        // A normal exit would draw another frame first, which can crash.
        std::process::exit(1)
    }

    /// Render the toolbar with the module switcher on the right.
    fn ui_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Lumenark")
                .on_hover_text(concat!("Version ", env!("CARGO_PKG_VERSION")));

            // Right to left, so the last module comes first.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let icon = self.menu_icon.get_or_insert_with(|| {
                    ui.ctx().load_texture(
                        "menu-icon",
                        crate::develop::tool_bar::menu_icon_image(),
                        egui::TextureOptions::LINEAR,
                    )
                });
                let image = egui::Image::from_texture(egui::load::SizedTexture::new(
                    icon.id(),
                    egui::vec2(18.0, 18.0),
                ))
                .tint(ui.visuals().text_color());
                let shortcuts = &self.settings.shortcuts;
                let settings_hint = shortcuts.hint("Settings", ShortcutAction::Settings);
                ui.menu_image_button(image, |ui| {
                    if ui
                        .button("Settings…")
                        .on_hover_text(settings_hint)
                        .clicked()
                    {
                        self.settings_window.open(None);
                    }
                    self.ui_profile_menu(ui);
                    if ui.button("Plugins…").clicked() {
                        self.settings_window.open(Some(SettingsPage::Plugins));
                    }
                    if ui.button("Import history…").clicked() {
                        self.import.history.open();
                    }
                    if ui.button("Catalog backup…").clicked() {
                        self.open_backups();
                    }
                    if ui.button("About…").clicked() {
                        self.about_open = true;
                    }
                    ui.separator();
                    if ui.button("Exit").clicked() {
                        // The normal window close, so on_exit saves settings
                        // and edits like the close button does.
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                })
                .response
                .on_hover_text("Menu");
                for (module, name) in [
                    (Module::Export, "Export"),
                    (Module::Develop, "Develop"),
                    (Module::Library, "Library"),
                ] {
                    let is_shown = self.module == module;
                    if module != Module::Export {
                        if ui.selectable_label(is_shown, name).clicked() {
                            self.set_module(module);
                        }
                        continue;
                    }
                    let button = egui::Button::selectable(is_shown, name);
                    let hint = if self.module == Module::Library {
                        "Select the photos to export first"
                    } else {
                        "Open a photo first"
                    };
                    let is_enabled = is_shown || self.can_export();
                    let button = ui.add_enabled(is_enabled, button);
                    if button.on_disabled_hover_text(hint).clicked() {
                        self.open_export();
                    }
                }
            });
        });
    }

    /// Use the looks, camera and lens profiles, and plugins that were restored from a backup.
    pub(crate) fn reload_add_ons(&mut self) {
        self.look_panel.reload(looks_path());
        self.lens_panel.reload(lens_profiles_path());
        self.plugin_window = PluginWindow::load(plugins_path());
        self.show_other_effects();
    }

    /// Use the settings and presets that were restored from a backup. Returns what does not work
    /// with them, for example if this computer does not have the color profile of the screen.
    pub(crate) fn reload_settings(&mut self, ctx: &egui::Context) -> Option<String> {
        let (file, settings) = SettingsFile::load(settings_path());
        let backup = std::mem::take(&mut self.settings.backup);
        self.settings_file = file;
        // The folder can be on another computer, and the user would not find the backups that
        // were created since.
        let settings = Settings { backup, ..settings };
        self.settings_profiles = SettingsProfiles::load(settings_profiles_path());
        self.theme_settings = ThemeSettings::load(themes_path());
        self.preset_store = lumenark_services::PresetStore::load(presets_path());
        self.export_presets = lumenark_services::PresetStore::load(export_presets_path());
        self.import_presets = lumenark_services::PresetStore::load(import_presets_path());
        self.layer_templates = LayerTemplates::load();
        self.library.layer_templates = self.layer_templates.names();
        self.use_settings(ctx, settings).1
    }

    /// Replace all settings. Returns the previous ones, and what does not work.
    pub(crate) fn use_settings(
        &mut self,
        ctx: &egui::Context,
        settings: Settings,
    ) -> (Settings, Option<String>) {
        let previous = std::mem::replace(&mut self.settings, settings);
        self.settings_window.shortcuts.cancel();
        self.ai_registry = self.settings.ai.registry();
        self.ai_check = AiCheck::default();
        theme::apply(ctx, &self.settings.theme);
        let before = std::mem::take(&mut self.status_message);
        let was_error = std::mem::replace(&mut self.status_is_error, false);
        self.apply_screen();
        self.apply_soft_proof();
        use_starting_detail(self.settings.sharpens_new_raw);
        use_starting_lens(self.settings.corrects_lens_of_new_raw);
        self.save_settings();
        let message = std::mem::replace(&mut self.status_message, before);
        let has_failed = std::mem::replace(&mut self.status_is_error, was_error);
        (previous, has_failed.then_some(message))
    }

    pub(crate) fn save_settings(&mut self) {
        if self.backup_window.is_restoring() {
            // It would replace the restored ones.
            return;
        }
        if let Err(e) = self.settings_file.save(&self.settings) {
            // Not worth a message on every click.
            warn!(error = %e, "Failed to save settings");
        }
    }

    /// Render the About dialog as an overlay window.
    fn ui_about(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }

        let mut open = self.about_open;
        let window = egui::Window::new("About Lumenark")
            .open(&mut open)
            .collapsible(false)
            .resizable(false);
        centered(window, ctx).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.strong("Credits");
                for credit in crate::credits::credits() {
                    ui.horizontal(|ui| {
                        ui.strong(credit.name);
                        if !credit.version.is_empty() {
                            ui.weak(credit.version.as_str());
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.weak("License:");
                        ui.hyperlink_to(credit.license, credit.license_url);
                        if let Some(url) = credit.url {
                            ui.hyperlink_to("Home page", url);
                        }
                    });
                    ui.add_space(6.0);
                }
            });
        });
        self.about_open = open;
    }

    /// Undo or redo. `step` returns whether it changed anything.
    pub(crate) fn travel(&mut self, step: impl FnOnce(&mut ImageSession) -> bool) {
        if let Some(session) = &mut self.session
            && step(session)
        {
            self.selection.retain_existing(session);
            self.repair_tool.select(None);
            if self.mask_tools.tool == CanvasTool::Brush {
                // Painting goes on. Without a mask, the next stroke creates one.
                self.mask_tools.stop_painting();
            } else if !self.mask_tools.tool.is_crop() && self.mask_tools.tool != CanvasTool::Repair
            {
                // The mask it edits may be gone.
                self.mask_tools.select(0);
            }
            self.mark_edits_dirty();
        }
    }

    pub(crate) fn mark_edits_dirty(&mut self) {
        self.unsaved_edits = true;
        self.show_before = false;
        self.invalidate_previews();
        self.histogram.invalidate();
    }

    /// Render the status bar.
    fn ui_status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let color = if self.status_is_error {
                ui.visuals().error_fg_color
            } else {
                ui.visuals().weak_text_color()
            };
            ui.colored_label(color, &self.status_message);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.tasks.is_busy() {
                    ui.spinner();
                }
                self.ui_import_progress(ui);
                self.ui_interrupted_import(ui);
                self.ui_watch_status(ui);
                self.ui_search_progress(ui);
                self.ui_similar_status(ui);
                self.ui_export_status(ui);
                if self.catalog.is_some() {
                    let count = self
                        .image_count
                        .max(self.library.library.count(Place::AllPhotos));
                    ui.label(format!(
                        "{} photo{}",
                        count,
                        if count == 1 { "" } else { "s" }
                    ));
                }
            });
        });
    }
}

/// Render on the GPU that draws the window.
fn create_renderer(ctx: &egui::Context, state: Option<&egui_wgpu::RenderState>) -> Renderer {
    let Some(state) = state else {
        return Renderer::cpu();
    };
    // The default is to panic. After a device loss, that would happen before the
    // app can save edits and inform the user.
    state
        .device
        .on_uncaptured_error(Arc::new(|e| error!(error = %e, "Graphics error")));

    let ctx = ctx.clone();
    Renderer::for_window(
        &state.adapter.get_info(),
        state.device.clone(),
        state.queue.clone(),
        // Run `ui` soon, which handles the loss.
        move || ctx.request_repaint(),
    )
}

impl eframe::App for LumenarkApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();

        self.follow_second_screen(ctx, frame);

        self.follow_screen(ctx);

        self.follow_keyboard_zoom(ctx);
        self.handle_finished_tasks(ctx);
        self.handle_tethering(ctx);
        self.handle_watched_photos(ctx);

        // Keyboard shortcuts.
        self.handle_tablet_keys(ctx, false);
        self.handle_keyboard_shortcuts(ctx);

        #[cfg(debug_assertions)]
        {
            if self.renderer.reload_changed_shaders() {
                self.invalidate_previews();
                self.histogram.invalidate();
            }
            // Check again even without user input.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }

        // Toolbar at top
        self.check_focus_mode(ctx);
        let is_shown = !self.is_focused();
        show_panel(ui, egui::Panel::top("toolbar"), is_shown, |ui| {
            ui.add_space(4.0);
            self.ui_toolbar(ui);
            ui.add_space(4.0);
        });

        // Status bar at bottom
        show_panel(ui, egui::Panel::bottom("status"), is_shown, |ui| {
            ui.add_space(2.0);
            self.ui_status_bar(ui);
            ui.add_space(2.0);
        });

        match self.module {
            // The photo is shown there when it is ready.
            Module::Library if self.is_opening_in_develop() => self.ui_editor(ui),
            Module::Library => self.ui_library(ui),
            Module::Develop => self.ui_editor(ui),
            Module::Export => self.ui_export(ui),
        }
        self.update_import_history(ctx);
        self.ui_import_history(ctx);
        self.ui_import_report(ctx);
        self.ui_backups(ctx);
        self.ui_sidecar_questions(ctx);
        self.ui_pair_question(ctx);
        self.ui_description_question(ctx);
        self.ui_time_dialog(ctx);
        self.ui_template_dialog(ctx);
        self.ui_preset_window(ctx);
        self.ui_reset_photos(ctx);
        self.update_preset_names();
        self.ui_node_view(ctx);
        self.ui_watch_dialog(ctx);
        self.ui_tether_dialogs(ctx);
        self.ui_project_settings_dialog(ctx);

        // Settings overlay window
        self.ui_settings(ctx);
        self.ui_about(ctx);
        self.ui_second_window(ctx);

        if self.renderer.is_device_lost() {
            self.exit_after_device_loss();
        }
        if let Some(notice) = self.renderer.take_notice() {
            self.status_message = format!("{} — {notice}", self.status_message);
        }

        // Save when the user lets go, not on every step of a drag. That is also
        // what one undo step contains.
        if !self.is_any_pointer_down(ctx) {
            if let Some(session) = &mut self.session {
                session.finish_step();
            }
            self.save_automatically(ctx);
            self.write_sidecars_automatically(ctx);
            self.check_files(ctx);
            self.read_descriptions_automatically(ctx);
        }
        self.save_export_queue(ctx);
        self.read_ahead(ctx);
        // Every setting is changed with the mouse.
        if ctx.input(|i| i.pointer.any_released()) || self.second_window.is_released {
            self.save_settings();
        }
    }

    fn on_exit(&mut self) {
        // The app ends once all tasks have.
        self.import.interrupt();
        if !self.tether.is_running() {
            self.watch.stop();
        }
        self.missing_files.cancel();
        self.similar.cancel();
        self.description_reader.cancel();
        self.finish_descriptions(&[]);
        self.save_settings();
        if let Err(e) = self.save_edits() {
            error!(error = %e, "Failed to save edits");
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Lumenark")
                .set_description(format!("Your latest edits could not be saved: {e}"))
                .show();
        }
        self.end_export();
        self.tether.end();
        self.watch.end();
    }
}

impl Drop for LumenarkApp {
    /// Save edits even if the app ends because of a panic.
    fn drop(&mut self) {
        if let Err(e) = self.save_edits() {
            error!(error = %e, "Failed to save edits");
        }
    }
}
