//! The Library module: its state, and what it does with photos.
//!
//! Photos are shown in the [`grid`], or large in the [`loupe`]. [`painting`] draws what is on them,
//! [`keyboard`] handles shortcuts, and [`removing`] removes photos and moves files to the trash.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use eframe::egui;
use lumenark_catalog::Catalog;
use lumenark_core::{CameraProfile, FolderId, ImageId, PhotoFilter, Place};
use lumenark_services::{Library, ServiceError, TrashFailure};

use crate::app::LumenarkApp;
use crate::develop::focus_mode::show_panel;
use crate::library::capture_time_dialog::TimeDialog;
use crate::library::comments::CommentEditor;
use crate::library::description_editor::DescriptionEditor;
use crate::library::details::KeywordEditor;
use crate::library::pairs::PairQuestion;
use crate::library::sidebar::{Node, NodeTree};
use crate::library::view::loupe::NOT_FOR_VIDEOS;
use crate::library::view::removing::retain_pending_removals;
use crate::tasks::TaskResult;
use crate::thumbnail_textures::ThumbnailTextures;

mod grid;
mod keyboard;
mod loupe;
mod painting;
mod removing;
#[cfg(test)]
mod tests;

pub(crate) use painting::{
    FOOTER, GridLayout, REJECT_COLOR, label_color, paint_badge, paint_missing_codec,
    paint_no_preview, paint_pair_badge, paint_texture, paint_video,
};

/// State of the Library module.
pub(crate) struct LibraryView {
    pub library: Library,
    /// Whether the catalog has changed since `library` was read.
    pub is_outdated: bool,
    pub place: Place,
    pub filter: PhotoFilter,
    /// What the user typed as first and last day.
    pub dates: [String; 2],
    /// Photos in the grid.
    pub visible: Vec<ImageId>,
    /// The same without videos, for everything that shows one photo after another.
    pub photos: Vec<ImageId>,
    pub counts: Counts,
    pub folders: Rc<NodeTree>,
    pub keywords: Rc<NodeTree>,
    pub selection: PhotoSelection,
    /// Whether repairs were copied in Develop.
    pub(crate) can_paste_repairs: bool,
    pub(crate) can_paste_edits: bool,
    /// Names of the presets for edits.
    pub(crate) develop_presets: Vec<String>,
    /// Imported camera profiles, and the cameras that they are for.
    pub(crate) camera_profiles: Vec<(CameraProfile, Option<String>)>,
    /// Photos whose edits the user is asked about.
    pub(crate) photos_to_reset: Vec<ImageId>,
    /// Names of the layer templates.
    pub(crate) layer_templates: Vec<String>,
    /// Width of a photo in the grid.
    pub cell_width: f32,
    /// Photos next to each other, for moving with the arrow keys.
    columns: usize,
    /// Scroll to the last clicked photo.
    scroll_to_current: bool,
    pub thumbnails: ThumbnailTextures,
    /// Folders and keywords whose content is hidden.
    pub closed_nodes: HashSet<Node>,
    /// The folder or keyword being renamed, and its new name.
    pub renamed_node: Option<(Node, String)>,
    /// The folder or keyword that the user is asked about.
    pub node_to_delete: Option<Node>,
    /// The photos that the user is asked about.
    photos_to_remove: Vec<ImageId>,
    /// Photos whose files the user is asked to move to the OS trash.
    photos_to_trash: Vec<ImageId>,
    /// Detailed failures from the last confirmed trash action.
    pub(crate) trash_failures: Vec<TrashFailure>,
    /// A library refresh failure after files were moved.
    trash_refresh_error: Option<String>,
    /// Removed IDs to keep hidden while a failed reload is retried.
    removed_pending_reload: HashSet<ImageId>,
    /// Photos to read sidecars for if the user agrees.
    pub(crate) photos_to_reimport: Vec<ImageId>,
    pub(crate) pair_question: Option<PairQuestion>,
    pub(crate) time_dialog: Option<TimeDialog>,
    /// Photos without a file, as far as it is known.
    pub(crate) missing: HashSet<ImageId>,
    pub(crate) shows_only_missing: bool,
    /// Number of missing photos in the current place that match the filter.
    pub(crate) missing_count: usize,
    pub(crate) descriptions: DescriptionEditor,
    /// The comment thread of one selected photo.
    pub(crate) comments: CommentEditor,
    /// The smart folder whose rule is shown in the filter bar.
    pub edited_rule: Option<FolderId>,
    /// The project whose settings dialog is open.
    pub project_settings_dialog: Option<ProjectSettingsDialog>,
    pub keyword_editor: KeywordEditor,
}

/// Numbers of photos, which are slow to calculate for every frame.
#[derive(Default)]
pub(crate) struct Counts {
    pub all: usize,
    pub unsorted: usize,
    pub nodes: HashMap<Node, usize>,
}

/// How the Library shows photos.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LibraryMode {
    Grid,
    Loupe,
    Compare,
}

/// Photos that are dragged from the grid.
pub(crate) struct DraggedPhotos(pub Vec<ImageId>);

/// Editable state of the project settings dialog. Empty strings mean "not set".
/// Kept in the view so that edits survive between frames.
pub(crate) struct ProjectSettingsDialog {
    pub folder_id: FolderId,
    pub develop_preset: String,
    pub export_preset: String,
    /// Whether a watermark is configured (false = none).
    pub watermark_enabled: bool,
    pub watermark: lumenark_core::WatermarkConfig,
}

/// Selected photos in the grid.
#[derive(Default)]
pub(crate) struct PhotoSelection {
    pub ids: HashSet<ImageId>,
    /// The photo that was clicked last.
    pub current: Option<ImageId>,
}

impl PhotoSelection {
    fn click(&mut self, visible: &[ImageId], id: ImageId, modifiers: egui::Modifiers) {
        let position = |id| visible.iter().position(|other| *other == id);
        if modifiers.shift
            && let (Some(from), Some(to)) = (self.current.and_then(position), position(id))
        {
            // The first photo stays, to change the range with another click.
            self.ids = visible[from.min(to)..=from.max(to)]
                .iter()
                .copied()
                .collect();
            return;
        }
        if modifiers.command {
            if !self.ids.remove(&id) {
                self.ids.insert(id);
            }
        } else {
            self.ids = HashSet::from([id]);
        }
        self.current = Some(id);
    }

    fn retain(&mut self, visible: &[ImageId]) {
        let visible: HashSet<_> = visible.iter().collect();
        self.ids.retain(|id| visible.contains(id));
        self.current = self.current.filter(|id| visible.contains(id));
    }
}

/// Only a successful reload clears the dirty flag and pending-removal filter.
fn finish_reload(
    is_outdated: &mut bool,
    removed_pending_reload: &mut HashSet<ImageId>,
    result: Result<(), ServiceError>,
) -> Result<(), ServiceError> {
    *is_outdated = result.is_err();
    if result.is_ok() {
        removed_pending_reload.clear();
    }
    result
}

/// Something to do with the selected photos, chosen in a menu.
pub(crate) enum PhotoAction {
    Open,
    AddTo(Node),
    RemoveFrom(Node),
    AddToNewFolder,
    /// Add a keyword that may not exist yet.
    AddKeyword(String),
    AskToRemove,
    /// Move the original files and their companions to the OS trash.
    AskToTrash,
    /// Correct when the photos were taken.
    AskForTime,
    /// Write the edits and metadata to sidecars.
    SaveSidecars,
    /// Replace the metadata with that of the sidecar.
    AskToReimport,
    /// Make JPEG photos a part of their RAW photos.
    CombinePairs,
    SeparatePairs,
    /// Choose the new file of a missing photo.
    FindFile,
    /// Look for all missing files in a folder.
    SearchFolder,
    /// Export the selected photos to a folder.
    Export,
    /// Copy the adjustments of the current photo.
    CopyEdits,
    PasteEdits,
    /// Use the repairs that were copied in Develop.
    PasteRepairs,
    ApplyPreset(String),
    UseProfile(CameraProfile),
    AskToReset,
    /// Add the layers of a template.
    ApplyTemplate(String),
    /// Auto-tag the selected photos using the assigned AI provider.
    AutoTag,
}

impl PhotoAction {
    /// Whether it is not about how a photo looks.
    fn works_with_videos(&self) -> bool {
        !matches!(
            self,
            Self::Export
                | Self::CopyEdits
                | Self::PasteEdits
                | Self::PasteRepairs
                | Self::ApplyPreset(_)
                | Self::UseProfile(_)
                | Self::AskToReset
                | Self::ApplyTemplate(_)
                | Self::AutoTag
        )
    }
}

impl LibraryView {
    pub fn new(thumbnails: ThumbnailTextures) -> Self {
        Self {
            library: Library::default(),
            is_outdated: true,
            place: Place::default(),
            filter: PhotoFilter::default(),
            dates: Default::default(),
            visible: Vec::new(),
            photos: Vec::new(),
            counts: Counts::default(),
            folders: Rc::default(),
            keywords: Rc::default(),
            selection: PhotoSelection::default(),
            can_paste_repairs: false,
            can_paste_edits: false,
            develop_presets: Vec::new(),
            camera_profiles: Vec::new(),
            photos_to_reset: Vec::new(),
            layer_templates: Vec::new(),
            cell_width: 180.0,
            columns: 1,
            scroll_to_current: false,
            thumbnails,
            closed_nodes: HashSet::new(),
            renamed_node: None,
            node_to_delete: None,
            photos_to_remove: Vec::new(),
            photos_to_trash: Vec::new(),
            trash_failures: Vec::new(),
            trash_refresh_error: None,
            removed_pending_reload: HashSet::new(),
            photos_to_reimport: Vec::new(),
            pair_question: None,
            time_dialog: None,
            missing: HashSet::new(),
            shows_only_missing: false,
            missing_count: 0,
            descriptions: DescriptionEditor::default(),
            comments: CommentEditor::default(),
            edited_rule: None,
            project_settings_dialog: None,
            keyword_editor: KeywordEditor::default(),
        }
    }

    /// Read everything again. A failed read stays outdated so a later frame can
    /// retry instead of treating the stale model as current.
    fn reload(&mut self, catalog: &Catalog) -> Result<(), ServiceError> {
        let result = self.library.reload(catalog).map(|()| self.refresh());
        finish_reload(
            &mut self.is_outdated,
            &mut self.removed_pending_reload,
            result,
        )
    }

    /// Update what depends on the library, the place, or the filter.
    pub fn refresh(&mut self) {
        if !self.library.has_place(self.place) {
            self.place = Place::AllPhotos;
        }
        let folders = self.library.folder_counts().into_iter();
        let folders = folders.map(|(id, count)| (Node::Folder(id), count));
        let keywords = self.library.keyword_counts().into_iter();
        let keywords = keywords.map(|(id, count)| (Node::Keyword(id), count));
        self.counts = Counts {
            all: self.library.count(Place::AllPhotos),
            unsorted: self.library.count(Place::Unsorted),
            nodes: folders.chain(keywords).collect(),
        };
        self.folders = Rc::new(NodeTree::of_folders(&self.library));
        self.keywords = Rc::new(NodeTree::of_keywords(&self.library));
        self.keyword_editor.invalidate();
        self.descriptions.invalidate();
        self.comments.invalidate();
        let edited = self.edited_rule.map(Place::Folder);
        if edited.is_some_and(|place| self.library.rule_of(place).is_none()) {
            self.edited_rule = None;
        }
        self.visible = self.library.photos(self.place, &self.filter);
        retain_pending_removals(&mut self.visible, &self.removed_pending_reload);
        let missing = self.visible.iter().filter(|id| self.is_missing(**id));
        self.missing_count = missing.count();
        self.shows_only_missing &= !self.missing.is_empty();
        if self.shows_only_missing {
            self.visible.retain(|id| self.missing.contains(id));
        }
        self.selection.retain(&self.visible);
        self.photos = self.without_videos(self.visible.clone());
    }

    pub fn is_video(&self, id: ImageId) -> bool {
        (self.library.image(id)).is_some_and(|image| image.format.is_video())
    }

    /// Only the photos, for what does not work with videos.
    pub fn without_videos(&self, mut ids: Vec<ImageId>) -> Vec<ImageId> {
        ids.retain(|id| !self.is_video(*id));
        ids
    }

    /// The photo at some distance to `current`, or the first or last one. Leaves out videos.
    fn neighbor(&self, current: Option<ImageId>, distance: isize) -> Option<ImageId> {
        let position = |id| self.photos.iter().position(|other| *other == id);
        let position = current.and_then(position).unwrap_or(0);
        let last = self.photos.len().checked_sub(1)?;
        let next = position.saturating_add_signed(distance).min(last);
        self.photos.get(next).copied()
    }

    /// Selected photos in the order of the grid.
    pub fn selected(&self) -> Vec<ImageId> {
        let is_selected = |id: &&ImageId| self.selection.ids.contains(id);
        self.visible.iter().filter(is_selected).copied().collect()
    }

    /// Select only this photo and scroll to it.
    pub fn select_photo(&mut self, id: ImageId) {
        self.selection
            .click(&self.visible, id, egui::Modifiers::NONE);
        self.scroll_to_current = true;
    }

    /// Move the selection by a number of photos.
    fn move_selection(&mut self, distance: isize) {
        let current = self.selection.current;
        let position = self.visible.iter().position(|id| Some(*id) == current);
        let position = position.map_or(0, |position| {
            let last = self.visible.len().saturating_sub(1);
            position.saturating_add_signed(distance).min(last)
        });
        if let Some(&id) = self.visible.get(position) {
            self.select_photo(id);
        }
    }
}

impl LumenarkApp {
    /// Read the library if it is outdated.
    pub(crate) fn reload_library(&mut self) {
        if self.library.is_outdated
            && let Some(catalog) = &self.catalog
            && let Err(e) = self.library.reload(catalog)
        {
            self.show_error("Failed to read the library", &e);
        }
    }

    /// Render the whole Library module, except for the toolbar and the status bar.
    pub(crate) fn ui_library(&mut self, ui: &mut egui::Ui) {
        self.reload_library();
        if self.import.is_choosing() {
            return self.ui_import_view(ui);
        }

        if self.similar.review.is_some() {
            self.ui_similar_review(ui);
            self.ui_trash_report(ui.ctx());
            return;
        }

        let is_shown = !self.is_focused();
        let panel = egui::Panel::left("library_folders")
            .default_size(220.0)
            .size_range(160.0..=400.0);
        show_panel(ui, panel, is_shown, |ui| self.ui_sidebar(ui));
        let panel = egui::Panel::right("library_details")
            .default_size(240.0)
            .size_range(200.0..=400.0);
        show_panel(ui, panel, is_shown, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.ui_details(ui));
        });
        show_panel(ui, egui::Panel::top("library_filter"), is_shown, |ui| {
            ui.add_space(4.0);
            self.ui_filter(ui);
            ui.add_space(4.0);
        });
        self.ui_tether_panel(ui);
        if self.is_focused() {
            self.ui_focus_mode(ui);
        } else if self.tether.is_live() {
            egui::CentralPanel::default().show(ui, |ui| self.ui_live_view(ui));
        } else if self.compare_active {
            egui::CentralPanel::default().show(ui, |ui| self.ui_library_compare(ui));
        } else if self.loupe_active {
            egui::CentralPanel::default().show(ui, |ui| self.ui_library_loupe(ui));
        } else {
            egui::CentralPanel::default().show(ui, |ui| self.ui_grid(ui));
        }
        self.ui_delete_node(ui.ctx());
        self.ui_remove_photos(ui.ctx());
        self.ui_trash_photos(ui.ctx());
        self.ui_trash_report(ui.ctx());
    }

    /// Change the library and the catalog, and update what is shown.
    pub(crate) fn change_library<T>(
        &mut self,
        change: impl FnOnce(&mut Library, &Catalog) -> Result<T, ServiceError>,
    ) -> Option<T> {
        let catalog = self.catalog.as_ref()?;
        let result = change(&mut self.library.library, catalog);
        self.library.refresh();
        match result {
            Ok(value) => Some(value),
            Err(e) => {
                self.show_error("Failed to change the library", &e);
                None
            }
        }
    }

    /// Open a photo to edit it, or play a video in another program.
    pub(crate) fn open_or_play(&mut self, ctx: &egui::Context, id: ImageId) {
        let image = self.library.library.image(id);
        let Some(image) = image.filter(|image| image.format.is_video()) else {
            return self.open_from_library(ctx, id);
        };
        let path = image.path.clone();
        self.show_status(format!("Opening {} in the video player…", image.filename));
        self.tasks.run(
            ctx,
            move || lumenark_services::play_video(&path),
            TaskResult::VideoOpened,
        );
    }

    /// Open a photo of the library. Does nothing for videos.
    pub(crate) fn open_from_library(&mut self, ctx: &egui::Context, id: ImageId) {
        let image = self.library.library.image(id);
        let Some(image) = image.filter(|image| !image.format.is_video()) else {
            return;
        };
        let path = image.path.clone();
        self.open(ctx, path, Some(id));
    }

    /// Forget what is shown of photos that use another file now.
    pub(crate) fn reload_changed_files(&mut self, ids: &[ImageId]) {
        if ids.is_empty() {
            return;
        }
        self.invalidate_pending_loads();
        self.close_removed_photo(ids);
        for id in ids {
            self.library.thumbnails.invalidate(*id);
        }
        self.missing_files.check();
    }

    pub(crate) fn apply_photo_action(&mut self, ctx: &egui::Context, action: PhotoAction) {
        let mut ids = self.library.selected();
        if !action.works_with_videos() {
            ids = self.library.without_videos(ids);
            if ids.is_empty() {
                return self.show_status(NOT_FOR_VIDEOS);
            }
        }
        match action {
            PhotoAction::Open => {
                let current = self.library.selection.current;
                let current = current.filter(|id| ids.contains(id));
                if let Some(id) = current.or(ids.first().copied()) {
                    self.open_or_play(ctx, id);
                }
            }
            PhotoAction::AddTo(node) => self.add_to_node(node, &ids),
            PhotoAction::RemoveFrom(node) => {
                let result = self.change_library(|library, catalog| match node {
                    Node::Folder(id) => library.remove_from_folder(catalog, id, &ids),
                    Node::Keyword(id) => library.remove_keyword(catalog, id, &ids),
                });
                if result.is_some() {
                    let what = match node {
                        Node::Folder(_) => "Removed from the folder",
                        Node::Keyword(_) => "Keyword removed",
                    };
                    self.show_status(format!("{what}: {}", photo_count(ids.len())));
                }
            }
            PhotoAction::AddKeyword(path) => {
                self.change_library(|library, catalog| {
                    library.add_keyword_path(catalog, &path, &ids)
                });
            }
            PhotoAction::AskToRemove => self.library.photos_to_remove = ids,
            PhotoAction::AskToTrash => {
                self.library.trash_failures.clear();
                self.library.trash_refresh_error = None;
                self.library.photos_to_trash = ids;
            }
            PhotoAction::AskForTime => self.ask_for_time(ids),
            PhotoAction::SaveSidecars => self.save_sidecars(ctx, ids),
            PhotoAction::AskToReimport => self.ask_to_reimport(ids),
            PhotoAction::CombinePairs => self.combine_pairs(ctx, &ids),
            PhotoAction::SeparatePairs => self.separate_pairs(&ids),
            PhotoAction::FindFile => {
                if let Some(id) = ids.first() {
                    self.find_file(ctx, *id);
                }
            }
            PhotoAction::SearchFolder => self.search_folder(ctx),
            PhotoAction::AddToNewFolder => {
                let id = self.change_library(|library, catalog| {
                    library.add_to_new_folder(catalog, "New folder", &ids)
                });
                if let Some(id) = id {
                    self.library.start_renaming(Node::Folder(id));
                }
            }
            PhotoAction::CopyEdits => self.copy_adjustments(ctx),
            PhotoAction::PasteEdits => self.paste_adjustments_to(ctx, &ids),
            PhotoAction::ApplyPreset(name) => self.apply_preset_to(ctx, &name, &ids),
            PhotoAction::UseProfile(profile) => self.use_profile_for(ctx, profile, &ids),
            PhotoAction::AskToReset => self.library.photos_to_reset = ids,
            PhotoAction::PasteRepairs => self.paste_repairs_to(ctx, &ids),
            PhotoAction::ApplyTemplate(name) => self.apply_template_to(ctx, &name, &ids),
            PhotoAction::Export => self.export_from_library(ids),
            PhotoAction::AutoTag => {
                self.start_auto_tag(ctx, &ids);
            }
        }
    }
}

pub(crate) fn photo_count(count: usize) -> String {
    format!("{count} photo{}", if count == 1 { "" } else { "s" })
}

/// Like [`photo_count`], if `videos` of the files are not photos.
pub(crate) fn file_count(count: usize, videos: usize) -> String {
    let video_count = |count| format!("{count} {}", if count == 1 { "video" } else { "videos" });
    match (count - videos, videos) {
        (photos, 0) => photo_count(photos),
        (0, videos) => video_count(videos),
        (photos, videos) => format!("{} and {}", photo_count(photos), video_count(videos)),
    }
}
