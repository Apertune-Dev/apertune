//! The view for choosing which photos to import, and where to. It replaces the Library while it
//! is open.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, pos2, vec2};
use lumenark_core::{FolderId, ImageFormat, PerceptualHash};
use lumenark_services::{
    Destination, DuplicateAction, FailedFile, ImportCandidate, ImportComparison, ImportJobStore,
    ImportOptions, ImportScan, ImportSource, ScanOptions, ScanUpdate, ThumbnailResult, UsbCamera,
    find_devices, is_on_camera,
};

use crate::app::LumenarkApp;
use crate::import::duplicates::{Choice, Review};
use crate::import::presets::NewPhotoChoice;
use crate::import::similar::{NewGroup, NewReview};
use crate::import::{ImportSettings, ui_files};
use crate::library::sidebar::{Node, NodeTree};
use crate::library::view::{
    FOOTER, GridLayout, file_count, paint_badge, paint_missing_codec, paint_no_preview,
    paint_pair_badge, paint_texture, paint_video, photo_count,
};
use crate::tasks::{TaskError, TaskResult};
use crate::thumbnail_textures::ThumbnailFailure;

/// How many thumbnails are kept, which is more than fit on a screen.
const MAX_KEPT: usize = 600;
/// Photos that are not imported are darker.
const UNSELECTED: Color32 = Color32::from_gray(90);

/// A photo at the source.
pub(crate) struct Item {
    pub candidate: ImportCandidate,
    pub is_selected: bool,
    /// What the user chose if the library may have the photo already.
    pub resolution: Option<DuplicateAction>,
    pub texture: Option<egui::TextureHandle>,
    /// Why there is no preview, if creating it failed.
    failure: Option<ThumbnailFailure>,
    /// Whether the scan still looks for similar photos.
    is_comparing: bool,
    /// Number of the group with similar new photos.
    pub group: Option<usize>,
    /// When it was last shown.
    last_use: u64,
}

/// The photos at the source, and which of them the user wants.
#[derive(Default)]
pub(crate) struct PhotoList {
    pub items: Vec<Item>,
    /// Photos that look similar to each other.
    pub groups: Vec<NewGroup>,
    /// Positions of photos that match the filter.
    visible: Vec<usize>,
    only_new: bool,
    format: Option<ImageFormat>,
    /// Formats of all photos. Empty if there is only one.
    formats: Vec<ImageFormat>,
    /// Where a range of photos starts.
    last_click: Option<usize>,
    frame: u64,
}

impl PhotoList {
    pub fn new(candidates: Vec<ImportCandidate>, only_new: bool) -> Self {
        let mut formats: Vec<_> = candidates.iter().map(|photo| photo.format).collect();
        formats.sort_by_key(|format| format.as_str());
        formats.dedup();
        if formats.len() == 1 {
            formats.clear();
        }
        let items = candidates.into_iter().map(|candidate| Item {
            candidate,
            is_selected: true,
            resolution: None,
            texture: None,
            failure: None,
            is_comparing: false,
            group: None,
            last_use: 0,
        });
        let mut list = Self {
            items: items.collect(),
            only_new,
            formats,
            ..Self::default()
        };
        list.apply_filter();
        list
    }

    pub fn has_format(&self, item: &Item) -> bool {
        self.format.is_none_or(|f| f == item.candidate.format)
    }

    /// Whether the photo matches the filter.
    pub fn is_visible(&self, item: &Item) -> bool {
        // The user wants to import a duplicate after choosing what to do with it.
        let is_new = item.candidate.is_imported != Some(true) || item.resolution.is_some();
        (is_new || !self.only_new) && self.has_format(item)
    }

    pub fn apply_filter(&mut self) {
        let items = self.items.iter().enumerate();
        let visible = items.filter(|(_, item)| self.is_visible(item));
        self.visible = visible.map(|(index, _)| index).collect();
    }

    #[cfg(test)]
    pub fn show_format(&mut self, format: Option<ImageFormat>) {
        self.format = format;
        self.apply_filter();
    }

    /// Select or deselect everything that the user sees.
    pub fn select_visible(&mut self, is_selected: bool) {
        for &index in &self.visible {
            self.items[index].is_selected = is_selected;
        }
    }

    /// Change one photo, or with `is_range` all from the last one that was clicked.
    fn click(&mut self, index: usize, is_range: bool) {
        let position = |index| self.visible.iter().position(|other| *other == index);
        if is_range
            && let Some(last) = self.last_click
            && let (Some(from), Some(to)) = (position(last), position(index))
        {
            let is_selected = self.items[last].is_selected;
            for &index in &self.visible[from.min(to)..=from.max(to)] {
                self.items[index].is_selected = is_selected;
            }
            return;
        }
        let item = &mut self.items[index];
        item.is_selected = !item.is_selected;
        self.last_click = Some(index);
    }

    /// Photos to import. Hidden ones are not, so that the user knows what happens.
    pub fn selected(&self) -> impl Iterator<Item = &ImportCandidate> {
        let visible = self.visible.iter().map(|index| &self.items[*index]);
        visible
            .filter(|item| item.is_selected)
            .map(|item| &item.candidate)
    }

    /// What the button to start the import says.
    fn import_text(&self) -> String {
        let visible = self.visible.iter().map(|index| &self.items[*index]);
        let (mut imported, mut skipped, mut videos) = (0, 0, 0);
        for item in visible.filter(|item| item.is_selected) {
            if item.is_skipped() {
                skipped += 1;
            } else {
                imported += 1;
                videos += usize::from(item.candidate.format.is_video());
            }
        }
        let text = format!("Import {}", file_count(imported, videos));
        if skipped > 0 {
            format!("{text}, skip {skipped}")
        } else {
            text
        }
    }

    fn unchecked(&self) -> usize {
        let is_unchecked = |item: &&Item| item.candidate.is_imported.is_none();
        self.items.iter().filter(is_unchecked).count()
    }

    /// Remember that photos are visible. Returns those without a thumbnail.
    fn use_thumbnails(&mut self, shown: &[usize]) -> Vec<usize> {
        self.frame += 1;
        for &index in shown {
            self.items[index].last_use = self.frame;
        }
        let loaded = |item: &&mut Item| item.texture.is_some();
        let mut kept: Vec<_> = self.items.iter_mut().filter(loaded).collect();
        if kept.len() > MAX_KEPT {
            kept.sort_by_key(|item| item.last_use);
            let count = kept.len() - MAX_KEPT / 2;
            for item in kept.into_iter().take(count) {
                if item.last_use < self.frame {
                    item.texture = None;
                }
            }
        }
        let is_missing = |index: &usize| {
            let item = &self.items[*index];
            item.texture.is_none() && item.failure.is_none()
        };
        shown.iter().copied().filter(is_missing).collect()
    }
}

/// The virtual folder for new photos.
#[derive(Default)]
pub(crate) struct FolderChoice {
    pub folder: Option<FolderId>,
    /// Name of a new folder inside of `folder`.
    new_folder: Option<String>,
}

impl FolderChoice {
    pub fn new(folder: Option<FolderId>) -> Self {
        Self {
            folder,
            new_folder: None,
        }
    }

    /// Whether the user wants a new folder, but did not enter its name.
    pub fn has_missing_name(&self) -> bool {
        let name = self.new_folder.as_ref();
        name.is_some_and(|name| name.trim().is_empty())
    }

    pub fn new_name(&self) -> Option<String> {
        let name = self.new_folder.as_ref();
        name.map(|name| name.trim().to_string())
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, folders: &NodeTree) {
        ui.strong("Folder in the library");
        let selected = self.folder.map(|id| folders.path(Node::Folder(id)));
        egui::ComboBox::from_id_salt("import_folder")
            .selected_text(selected.unwrap_or_else(|| "None".to_string()))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.folder, None, "None");
                for entry in folders.all() {
                    if let Node::Folder(id) = entry.node
                        && !entry.is_smart
                    {
                        let name = folders.path(entry.node);
                        ui.selectable_value(&mut self.folder, Some(id), name);
                    }
                }
            });
        let mut creates_folder = self.new_folder.is_some();
        let text = if self.folder.is_some() {
            "Create a new folder in it"
        } else {
            "Create a new folder"
        };
        if ui.checkbox(&mut creates_folder, text).changed() {
            self.new_folder = creates_folder.then(String::new);
        }
        if let Some(name) = &mut self.new_folder {
            ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text("Name of the folder")
                    .desired_width(f32::INFINITY),
            );
        }
    }
}

/// What the user chose so far.
#[derive(Default)]
pub(crate) struct ImportView {
    /// The folder to import, unless `camera` is set.
    source: String,
    pub camera: Option<UsbCamera>,
    /// The source that `is_camera` is about.
    checked_source: String,
    is_camera: bool,
    /// Connected cameras and memory cards. `None` while searching.
    devices: Option<Vec<ImportSource>>,
    /// Whether the user wants to search again.
    searches: bool,
    library_folder: FolderChoice,
    new_photos: NewPhotoChoice,
    recreates_folders: bool,
    error: Option<String>,
    /// What the list shows.
    scanned: Option<ScanOptions>,
    scan: Option<ImportScan>,
    /// Whether the list is not complete.
    is_searching: bool,
    pub photos: PhotoList,
    /// Open while the user compares photos with those of the library.
    pub review: Option<Review>,
    /// Open while the user compares new photos with each other.
    pub new_review: Option<NewReview>,
    unsupported: usize,
    failed: Vec<FailedFile>,
    /// Photos of the library that similar ones cannot be found for yet.
    without_hash: usize,
    /// What the new photos look like, by the hash of their file.
    looks: HashMap<String, Option<PerceptualHash>>,
}

impl ImportView {
    /// End the scan. Waits for a camera, which other programs could not use otherwise.
    pub fn close(self) {
        if let Some(scan) = self.scan
            && self.camera.is_some()
        {
            scan.stop();
        }
    }

    fn read_updates(&mut self, ctx: &egui::Context, only_new: bool) {
        let mut is_checked = false;
        while let Some(update) = self.scan.as_ref().and_then(ImportScan::next_update) {
            match update {
                ScanUpdate::Found {
                    candidates,
                    unsupported,
                    failed,
                    without_hash,
                } => {
                    self.photos = PhotoList::new(candidates, only_new);
                    self.unsupported = unsupported;
                    self.failed = failed;
                    self.without_hash = without_hash;
                    self.is_searching = false;
                }
                ScanUpdate::Checked {
                    index,
                    is_imported,
                    matches,
                    is_compared_later,
                } => {
                    let item = &mut self.photos.items[index];
                    item.candidate.is_imported = Some(is_imported);
                    item.candidate.matches = matches;
                    item.is_comparing = is_compared_later;
                    is_checked = true;
                }
                ScanUpdate::Compared {
                    index,
                    matches,
                    look,
                } => {
                    self.looks
                        .extend(look.map(|look| (look.file_hash, look.hash)));
                    let item = &mut self.photos.items[index];
                    item.candidate.matches = matches;
                    item.is_comparing = false;
                }
                ScanUpdate::Grouped { groups } => self.photos.set_groups(groups),
                ScanUpdate::Thumbnail { index, result } => {
                    let item = &mut self.photos.items[index];
                    match result {
                        ThumbnailResult::Loaded(image) => {
                            item.failure = None;
                            let size = [image.width() as usize, image.height() as usize];
                            let pixels = egui::ColorImage::from_rgba_unmultiplied(size, &image);
                            let options = egui::TextureOptions::LINEAR;
                            item.texture =
                                Some(ctx.load_texture("import_thumbnail", pixels, options));
                        }
                        ThumbnailResult::MissingCodec(missing) => {
                            // A stale photo must not stay visible next to the missing-codec sign.
                            item.failure = Some(ThumbnailFailure::MissingCodec(missing));
                            item.texture = None;
                        }
                        ThumbnailResult::Failed(_) => {
                            item.failure = Some(ThumbnailFailure::Failed);
                            item.texture = None;
                        }
                    }
                }
                ScanUpdate::Failed(e) => {
                    self.error = Some(e.to_string());
                    self.is_searching = false;
                }
            }
        }
        if is_checked && only_new {
            self.photos.apply_filter();
        }
    }

    /// What the user chose as source. `None` if there is nothing yet.
    fn chosen_source(&self, settings: &ImportSettings) -> Option<ScanOptions> {
        let folder = self.source.trim();
        let (source, include_subfolders) = match &self.camera {
            Some(camera) => (ImportSource::Camera(camera.clone()), true),
            None if folder.is_empty() => return None,
            None => {
                let source = ImportSource::Folder(folder.into());
                (source, settings.include_subfolders)
            }
        };
        Some(ScanOptions {
            source,
            include_subfolders,
            combines_pairs: settings.combines_pairs,
            includes_videos: settings.includes_videos,
            finds_similar: settings.finds_similar && self.camera.is_none(),
        })
    }

    /// Why the import cannot start, if so.
    fn missing_choice(&self, settings: &ImportSettings) -> Option<&'static str> {
        let copies_files = settings.copies_files || self.is_on_camera();
        if self.photos.selected().next().is_none() {
            Some("Select the photos to import first")
        } else if copies_files && settings.destination.trim().is_empty() {
            Some("Choose the folder for the photos first")
        } else if self.library_folder.has_missing_name() {
            Some("Enter a name for the new folder first")
        } else {
            None
        }
    }

    fn is_on_camera(&self) -> bool {
        self.is_camera || self.camera.is_some()
    }

    /// Returns whether the user is typing, so that the source is not complete.
    fn ui_source(&mut self, ui: &mut egui::Ui, settings: &mut ImportSettings) -> bool {
        ui.strong("From");
        let mut is_typing = false;
        ui.add_enabled_ui(self.camera.is_none(), |ui| {
            is_typing = ui_folder_field(ui, &mut self.source, "Folder with photos");
        });
        for device in self.devices.iter().flatten() {
            match device {
                ImportSource::Folder(card) => {
                    let name = card.parent().unwrap_or(card).display();
                    let is_chosen = self.camera.is_none() && Path::new(&self.source) == card;
                    let button = egui::Button::new(format!("Memory card: {name}"));
                    if ui.add(button.selected(is_chosen)).clicked() {
                        self.camera = None;
                        self.source = card.display().to_string();
                    }
                }
                ImportSource::Camera(camera) => {
                    let is_chosen = self.camera.as_ref() == Some(camera);
                    let button = egui::Button::new(format!("Camera: {}", camera.name));
                    if ui.add(button.selected(is_chosen)).clicked() {
                        // A second click goes back to the folder.
                        self.camera = (!is_chosen).then(|| camera.clone());
                    }
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            let Some(devices) = &self.devices else {
                ui.weak("Looking for cameras and memory cards…");
                return;
            };
            if devices.is_empty() {
                ui.weak("No camera or memory card is connected.");
            }
            self.searches = ui.small_button("Search again").clicked();
        });
        ui.add_enabled_ui(self.camera.is_none(), |ui| {
            ui.checkbox(&mut settings.include_subfolders, "Include subfolders");
        });
        settings.ui_pairs(ui);
        settings.ui_videos(ui);
        ui.add_enabled_ui(self.camera.is_none(), |ui| settings.ui_similar(ui));
        // Looking at a memory card can be slow, so not in every frame.
        if self.source != self.checked_source {
            self.checked_source.clone_from(&self.source);
            self.is_camera = is_on_camera(Path::new(self.source.trim()));
        }
        is_typing
    }

    fn ui_library_folder(&mut self, ui: &mut egui::Ui, folders: &NodeTree) {
        self.library_folder.ui(ui, folders);
        ui.checkbox(
            &mut self.recreates_folders,
            "Create the folders of the source",
        );
    }

    /// Create the thumbnails of these photos next, if they have none.
    pub fn request_thumbnails(&mut self, shown: &[usize]) {
        let missing = self.photos.use_thumbnails(shown);
        if let Some(scan) = &self.scan {
            scan.request_thumbnails(missing);
        }
    }

    /// Render what the grid shows. Returns the photo to compare if the user wants that.
    fn ui_filter(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut ImportSettings,
        width: &mut f32,
    ) -> Option<Comparison> {
        let mut compared = None;
        let photos = &mut self.photos;
        ui.horizontal_wrapped(|ui| {
            let mut has_changed = ui
                .checkbox(&mut settings.only_new, "Only new photos")
                .changed();
            if !photos.formats.is_empty() {
                let name = |format: Option<ImageFormat>| {
                    format.map_or("All formats".into(), |f| f.as_str().to_uppercase())
                };
                egui::ComboBox::from_id_salt("import_format")
                    .selected_text(name(photos.format))
                    .show_ui(ui, |ui| {
                        let formats = photos.formats.iter().copied().map(Some);
                        for format in std::iter::once(None).chain(formats) {
                            let choice =
                                ui.selectable_value(&mut photos.format, format, name(format));
                            has_changed |= choice.changed();
                        }
                    });
            }
            if has_changed {
                photos.only_new = settings.only_new;
                photos.apply_filter();
            }
            ui.separator();
            let has_photos = !photos.visible.is_empty();
            for (name, is_selected) in [("Select all", true), ("Select none", false)] {
                if ui
                    .add_enabled(has_photos, egui::Button::new(name))
                    .clicked()
                {
                    photos.select_visible(is_selected);
                }
            }
            let slider = egui::Slider::new(width, 120.0..=360.0).show_value(false);
            ui.add(slider).on_hover_text("Size of the photos");
        });
        ui.horizontal_wrapped(|ui| {
            let duplicates = photos.duplicates();
            if let Some(first) = duplicates.first() {
                let count = photo_count(duplicates.len());
                let text = egui::RichText::new(format!("Compare {count} with the library…"));
                let button = ui.button(text.strong()).on_hover_text(
                    "The library may have these photos already. Choose whether to skip them, to \
                     replace the photo in the library, or to keep both",
                );
                if button.clicked() {
                    compared = Some(Comparison::Library(*first));
                }
            }
            if let Some((count, first)) = photos.similar_new() {
                let count = photo_count(count);
                let text = egui::RichText::new(format!("Compare {count} with each other…"));
                let button = ui.button(text.strong()).on_hover_text(
                    "These new photos look similar, like copies or photos of a burst. Choose which \
                     ones to import",
                );
                if button.clicked() {
                    compared = Some(Comparison::New(first));
                }
            }
            let (shown, all) = (photos.visible.len(), photos.items.len());
            let selected = photos.selected().count();
            if all > 0 {
                ui.weak(format!("{shown} of {all} shown, {selected} selected"));
            }
            let unchecked = photos.unchecked();
            if unchecked > 0 {
                let checked = all - unchecked;
                ui.weak(format!("Comparing with the library: {checked} of {all}"));
            }
            let comparing = photos.items.iter().filter(|item| item.is_comparing).count();
            if unchecked == 0 && comparing > 0 {
                ui.weak(format!("Looking for similar photos: {comparing} left"));
            }
            if self.without_hash > 0 {
                let hint = "Similar photos are only found if the library was compared before. Use \
                            “Find similar photos…” in the Library for that";
                let count = photo_count(self.without_hash);
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("{count} of the library not compared yet"),
                )
                .on_hover_text(hint);
            }
            if self.unsupported > 0 {
                ui.weak(format!("In other formats: {}", self.unsupported));
            }
            if !self.failed.is_empty() {
                let color = ui.visuals().error_fg_color;
                let text = format!("Folders that could not be read: {}", self.failed.len());
                ui.colored_label(color, text)
                    .on_hover_ui(|ui| ui_files(ui, "Not read", &self.failed));
            }
        });
        compared
    }

    /// Render the photos. Returns the one to compare if the user wants that.
    fn ui_grid(&mut self, ui: &mut egui::Ui, cell_width: f32) -> Option<Comparison> {
        if self.photos.visible.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.35);
                if self.is_searching {
                    ui.spinner();
                    ui.label("Looking for photos…");
                } else if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                } else if self.scanned.is_none() {
                    ui.label("Choose a camera or a folder with photos.");
                } else if self.photos.items.is_empty() {
                    ui.label("There are no photos here.");
                } else {
                    ui.label("No photo matches the filter.");
                }
            });
            return None;
        }
        let photos = &mut self.photos;
        let layout = GridLayout::new(ui.available_width(), cell_width, photos.visible.len());
        let (mut shown, mut clicked) = (Vec::new(), None);
        let (mut compared, mut chosen) = (None, None);
        egui::ScrollArea::vertical()
            .id_salt("import_photos")
            .auto_shrink(false)
            .show_viewport(ui, |ui, viewport| {
                ui.set_height(layout.height());
                ui.set_width(ui.available_width());
                let origin = ui.max_rect().min;
                for position in layout.shown(viewport) {
                    let index = photos.visible[position];
                    shown.push(index);
                    let rect = layout.rect(origin, position);
                    let item = &photos.items[index];
                    let new_badge = photos.new_badge(index);
                    let (response, badge) = ui_photo(ui, item, index, rect, new_badge);
                    if response.clicked() {
                        clicked = Some(index);
                    }
                    if !item.is_duplicate() && new_badge.is_none() {
                        continue;
                    }
                    let (comparison, hint) = if item.is_duplicate() {
                        (Comparison::Library(index), "Compare with the library")
                    } else {
                        (Comparison::New(index), "Compare with similar new photos")
                    };
                    if badge.is_some_and(|badge| ui_badge_button(ui, badge, index, hint)) {
                        compared = Some(comparison);
                    }
                    response.context_menu(|ui| {
                        let button = egui::Button::new("Compare with similar new photos…");
                        if new_badge.is_some() && ui.add(button).clicked() {
                            compared = Some(Comparison::New(index));
                        }
                        if !item.is_duplicate() {
                            return;
                        }
                        if ui.button("Compare with the library…").clicked() {
                            compared = Some(Comparison::Library(index));
                        }
                        ui.separator();
                        for choice in Choice::ALL {
                            let is_chosen = item.choice() == choice;
                            let can_replace =
                                item.candidate.matches.iter().any(|found| found.can_replace);
                            let is_enabled = choice != Choice::Replace || can_replace;
                            let button = egui::Button::selectable(is_chosen, choice.name());
                            if ui.add_enabled(is_enabled, button).clicked() {
                                chosen = Some((index, choice));
                            }
                        }
                    });
                }
            });
        if let Some(index) = clicked {
            photos.click(index, ui.input(|i| i.modifiers.shift));
        }
        if let Some((index, choice)) = chosen {
            photos.choose(index, choice, None);
        }
        self.request_thumbnails(&shown);
        compared
    }
}

/// What the user wants to compare a photo with.
#[derive(Clone, Copy)]
enum Comparison {
    Library(usize),
    /// Similar new photos.
    New(usize),
}

/// Let the user click the badge of a photo to compare, which is on top of the photo.
fn ui_badge_button(ui: &egui::Ui, badge: Rect, index: usize, hint: &str) -> bool {
    let id = ui.scope_id().with((index, "badge"));
    let response = ui.interact(badge, id, Sense::click());
    if response.hovered() {
        let stroke = egui::Stroke::new(1.0, Color32::WHITE);
        let painter = ui.painter_at(badge.expand(1.0));
        painter.rect_stroke(badge, 3.0, stroke, egui::StrokeKind::Outside);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.on_hover_text(hint).clicked()
}

/// Render one photo of the grid. Also returns where it says that the library may have it, or
/// `new_badge`.
fn ui_photo(
    ui: &egui::Ui,
    item: &Item,
    index: usize,
    rect: Rect,
    new_badge: Option<(&'static str, Color32)>,
) -> (egui::Response, Option<Rect>) {
    let name = item.candidate.name();
    let response = ui.interact(rect, ui.scope_id().with(index), Sense::click());
    let is_selected = item.is_selected;
    response.widget_info(|| {
        let kind = egui::Role::CheckBox;
        egui::WidgetInfo::selected(kind, true, is_selected, &name)
    });
    let visuals = ui.visuals();
    let painter = ui.painter_at(rect.expand(1.0));
    let highlight = visuals.selection.bg_fill;
    painter.rect_filled(rect, 4.0, visuals.widgets.inactive.weak_bg_fill);
    let area = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - FOOTER));
    let area = area.shrink(4.0);
    let weak = visuals.weak_text_color();
    if let Some(texture) = &item.texture {
        let tint = if is_selected {
            Color32::WHITE
        } else {
            UNSELECTED
        };
        paint_texture(&painter, texture, area, tint);
    }
    if item.candidate.format.is_video() {
        paint_video(&painter, area, weak);
    } else if item.texture.is_none() {
        match &item.failure {
            Some(ThumbnailFailure::MissingCodec(missing)) => {
                let hover = ui.scope_id().with((index, "missing_codec"));
                paint_missing_codec(ui, &painter, area, weak, hover, missing);
            }
            Some(ThumbnailFailure::Failed) => paint_no_preview(&painter, area, weak),
            None => {}
        }
    }

    let mark = Rect::from_min_size(area.min + vec2(4.0, 4.0), vec2(18.0, 18.0));
    let (fill, border) = if is_selected {
        (highlight, highlight)
    } else {
        (Color32::from_black_alpha(150), Color32::from_gray(200))
    };
    let stroke = egui::Stroke::new(1.5, border);
    painter.rect(mark, 3.0, fill, stroke, egui::StrokeKind::Inside);
    if is_selected {
        let color = visuals.selection.stroke.color;
        let line = |points| painter.line_segment(points, egui::Stroke::new(2.0, color));
        let [start, corner, end] =
            [(4.0, 9.5), (7.5, 13.0), (14.0, 5.5)].map(|(x, y)| mark.min + vec2(x, y));
        line([start, corner]);
        line([corner, end]);
        let stroke = egui::Stroke::new(2.0, highlight);
        painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
    }
    let badge = if item.is_duplicate() {
        Some(item.duplicate_badge())
    } else {
        let is_imported = item.candidate.is_imported == Some(true);
        let in_library = is_imported.then_some(("In library", Color32::WHITE));
        in_library.or(new_badge)
    };
    let badge = badge.map(|(text, color)| {
        let (corner, align) = (area.right_top(), Align2::RIGHT_TOP);
        paint_badge(&painter, corner, align, text, color)
    });
    if item.candidate.companion.is_some() {
        paint_pair_badge(&painter, area);
    }
    let line = Rect::from_min_max(pos2(rect.left(), rect.bottom() - FOOTER), rect.max);
    let line = line.shrink2(vec2(8.0, 0.0));
    let font = FontId::proportional(12.0);
    ui.painter_at(line.intersect(ui.clip_rect())).text(
        line.left_center(),
        Align2::LEFT_CENTER,
        &name,
        font,
        weak,
    );
    let response = response.on_hover_ui_at_pointer(|ui| {
        for path in item.candidate.files() {
            ui.label(path.display().to_string());
        }
    });
    (response, badge)
}

/// Render a field for the path of a folder, with a button to choose it. Returns whether the user
/// is typing.
pub(crate) fn ui_folder_field(ui: &mut egui::Ui, path: &mut String, hint: &str) -> bool {
    ui.horizontal(|ui| {
        let field = ui.add(
            egui::TextEdit::singleline(path)
                .hint_text(hint)
                .desired_width(ui.available_width() - 80.0),
        );
        if ui.button("Choose…").clicked() {
            let mut dialog = rfd::FileDialog::new();
            if Path::new(path).is_dir() {
                dialog = dialog.set_directory(&*path);
            }
            if let Some(folder) = dialog.pick_folder() {
                *path = folder.display().to_string();
            }
        }
        field.has_focus()
    })
    .inner
}

impl ImportSettings {
    /// Render all choices, for the settings.
    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.include_subfolders, "Include subfolders");
        ui.checkbox(&mut self.only_new, "Only show new photos");
        self.ui_pairs(ui);
        self.ui_videos(ui);
        self.ui_similar(ui);
        ui.add_space(4.0);
        ui.label("Files");
        self.ui_files(ui, false);
    }

    fn ui_pairs(&mut self, ui: &mut egui::Ui) {
        let hint = "A RAW and a JPEG or HEIC file with the same name in the same folder become one photo. \
                    Lumenark edits the RAW file and keeps the other one with it";
        ui.checkbox(&mut self.combines_pairs, "Combine RAW and JPEG")
            .on_hover_text(hint);
    }

    fn ui_videos(&mut self, ui: &mut egui::Ui) {
        let hint = "Videos get ratings, keywords, and folders like photos. They open in the default \
                    player of the system";
        ui.checkbox(&mut self.includes_videos, "Include videos")
            .on_hover_text(hint);
    }

    fn ui_similar(&mut self, ui: &mut egui::Ui) {
        let hint = "Compares how new photos look with those of the library, for example to find \
                    smaller copies. This reads each photo completely, so it takes longer. Similar \
                    photos are imported unless you decide otherwise";
        ui.checkbox(&mut self.finds_similar, "Look for similar photos")
            .on_hover_text(hint)
            .on_disabled_hover_text("Not for cameras, because their previews are too small");
    }

    fn ui_files(&mut self, ui: &mut egui::Ui, is_camera: bool) {
        let settings = self;
        let copies_files = settings.copies_files || is_camera;
        ui.add_enabled_ui(!is_camera, |ui| {
            let button = ui.radio(!copies_files, "Leave them where they are");
            let button = button.on_disabled_hover_text(
                "Photos on a camera or memory card must be copied, \
                 because it will not always be connected",
            );
            if button.clicked() {
                settings.copies_files = false;
            }
        });
        for (removes_source, name, hint) in [
            (false, "Copy them to a folder", "The source stays as it is"),
            (
                true,
                "Move them to a folder",
                "Each photo is deleted from the source after checking its copy",
            ),
        ] {
            let is_chosen = copies_files && settings.removes_source == removes_source;
            if ui.radio(is_chosen, name).on_hover_text(hint).clicked() {
                settings.removes_source = removes_source;
                // Cameras do not change the choice for folders.
                settings.copies_files |= !is_camera;
            }
        }
        ui.add_enabled_ui(copies_files, |ui| {
            ui_folder_field(ui, &mut settings.destination, "Folder for the photos");
            ui.checkbox(
                &mut settings.by_date,
                "Use subfolders for year, month, and day",
            );
        });
    }
}

impl LumenarkApp {
    /// Let the user choose what to import. `folder` is the suggested virtual folder.
    pub(crate) fn open_import_view(&mut self, ctx: &egui::Context, folder: Option<FolderId>) {
        if self.import.is_running() {
            self.show_status("Wait until the current import is finished");
            return;
        }
        if self.settings.import.destination.is_empty()
            && let Some(folders) = directories::UserDirs::new()
            && let Some(pictures) = folders.picture_dir()
        {
            let suggestion = pictures.join("Lumenark");
            self.settings.import.destination = suggestion.display().to_string();
        }
        self.finish_descriptions(&[]);
        self.import.view = Some(ImportView {
            library_folder: FolderChoice::new(folder),
            ..Default::default()
        });
        self.search_devices(ctx);
    }

    fn search_devices(&mut self, ctx: &egui::Context) {
        self.tasks
            .run(ctx, || Ok(find_devices()), TaskResult::Devices);
    }

    pub(crate) fn show_devices(&mut self, result: Result<Vec<ImportSource>, TaskError>) {
        if let Some(view) = &mut self.import.view {
            view.devices = Some(result.unwrap_or_default());
        }
    }

    /// Render the view instead of the Library.
    pub(crate) fn ui_import_view(&mut self, ui: &mut egui::Ui) {
        let Some(view) = &mut self.import.view else {
            return;
        };
        let ctx = ui.ctx().clone();
        let settings = &mut self.settings.import;
        let folders = Rc::clone(&self.library.folders);
        view.read_updates(&ctx, settings.only_new);

        let (mut is_typing, mut starts, mut closes) = (false, false, false);
        egui::Panel::right("import_choices")
            .default_size(320.0)
            .size_range(260.0..=520.0)
            .show(ui, |ui| {
                egui::Panel::bottom("import_buttons").show(ui, |ui| {
                    ui.add_space(6.0);
                    let missing = view.missing_choice(settings);
                    let button = egui::Button::new(view.photos.import_text());
                    let size = [ui.available_width(), 28.0];
                    let button = ui
                        .add_enabled_ui(missing.is_none(), |ui| ui.add_sized(size, button))
                        .inner;
                    starts = button
                        .on_disabled_hover_text(missing.unwrap_or_default())
                        .clicked();
                    let size = [ui.available_width(), 24.0];
                    closes = ui
                        .add_sized(size, egui::Button::new("Cancel"))
                        .on_hover_text("Back to the library (Esc)")
                        .clicked();
                    ui.add_space(4.0);
                });
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        ui.heading("Import photos");
                        ui.add_space(6.0);
                        is_typing = view.ui_source(ui, settings);
                        ui.separator();
                        ui.strong("Files");
                        settings.ui_files(ui, view.is_on_camera());
                        ui.separator();
                        view.ui_library_folder(ui, &folders);
                        ui.separator();
                        let presets = (&self.preset_store, &mut self.import_presets);
                        view.new_photos.ui(ui, presets.0, presets.1, false);
                        if !view.photos.items.is_empty()
                            && let Some(error) = &view.error
                        {
                            ui.add_space(4.0);
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                    });
            });
        if view.review.is_some() {
            self.ui_import_review(ui);
        } else if view.new_review.is_some() {
            self.ui_new_review(ui);
        } else {
            let cell_width = &mut self.library.cell_width;
            let mut compared = None;
            egui::Panel::top("import_filter").show(ui, |ui| {
                ui.add_space(4.0);
                compared = view.ui_filter(ui, settings, cell_width);
                ui.add_space(4.0);
            });
            let central = egui::CentralPanel::default();
            let clicked = central.show(ui, |ui| view.ui_grid(ui, *cell_width));
            match compared.or(clicked.inner) {
                Some(Comparison::Library(index)) => {
                    let catalog = self.catalog.as_ref();
                    view.review = catalog.map(|catalog| Review::new(catalog, &view.photos, index));
                }
                Some(Comparison::New(index)) => {
                    view.new_review = NewReview::new(&mut view.photos, index);
                }
                None => {}
            }
        }
        let Some(view) = &mut self.import.view else {
            return;
        };

        if std::mem::take(&mut view.searches) {
            view.devices = None;
            // Photos may have been added as well.
            view.scanned = None;
            self.search_devices(&ctx);
        }
        if !is_typing {
            self.scan_source(&ctx);
        }
        if starts {
            self.start_import(&ctx);
        } else if closes {
            self.import.view = None;
        }
    }

    /// List the photos of the source if the user chose another one.
    fn scan_source(&mut self, ctx: &egui::Context) {
        let (Some(catalog), Some(view)) = (&self.catalog, &mut self.import.view) else {
            return;
        };
        let source = view.chosen_source(&self.settings.import);
        if source == view.scanned {
            return;
        }
        view.scanned.clone_from(&source);
        view.photos = PhotoList::default();
        (view.review, view.new_review) = (None, None);
        (view.error, view.is_searching) = (None, false);
        (view.unsupported, view.failed) = (0, Vec::new());
        (view.without_hash, view.looks) = (0, HashMap::new());
        let previous = view.scan.take();
        let Some(options) = source else {
            return;
        };
        if let ImportSource::Folder(folder) = &options.source
            && !folder.is_dir()
        {
            view.error = Some(format!("This folder does not exist: {}", folder.display()));
            return;
        }
        view.is_searching = true;
        let renderer = Arc::clone(&self.renderer);
        let on_change = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        view.scan = Some(ImportScan::start(
            catalog, renderer, options, previous, on_change,
        ));
    }

    fn start_import(&mut self, ctx: &egui::Context) {
        let (Some(catalog), Some(view)) = (&self.catalog, &mut self.import.view) else {
            return;
        };
        let settings = &self.settings.import;
        // What the list shows, even if the user is typing another folder.
        let Some(scanned) = view.scanned.clone() else {
            return;
        };
        let selection: HashSet<PathBuf> = view
            .photos
            .selected()
            .flat_map(ImportCandidate::files)
            .cloned()
            .collect();
        let adjustments = match view.new_photos.adjustments(&self.preset_store) {
            Ok(adjustments) => adjustments,
            Err(e) => {
                view.error = Some(e.to_string());
                return;
            }
        };
        let visible = view.photos.visible.iter();
        let duplicates = visible.filter_map(|index| {
            let item = &view.photos.items[*index];
            let action = item.resolution.clone().filter(|_| item.is_selected)?;
            Some((item.candidate.path.clone(), action))
        });
        let mut duplicates: HashMap<_, _> = duplicates.collect();
        let comparison = ImportComparison {
            perceptual_hashes: view.looks.clone(),
            kept_with: view.photos.kept_with(&duplicates),
            kept_together: view.photos.kept_together(),
        };
        for path in view.photos.kept_identical() {
            duplicates.entry(path).or_insert(DuplicateAction::KeepBoth);
        }
        let copies_files = settings.copies_files || view.is_on_camera();
        let destination = Destination {
            path: settings.destination.trim().into(),
            by_date: settings.by_date,
            remove_source: settings.removes_source,
        };
        let options = ImportOptions {
            source: scanned.source,
            include_subfolders: scanned.include_subfolders,
            selection: Some(selection),
            destination: copies_files.then_some(destination),
            folder: view.library_folder.folder,
            new_folder: view.library_folder.new_name(),
            recreate_folders: view.recreates_folders,
            template: self.settings.description_template.clone(),
            combines_pairs: scanned.combines_pairs,
            adjustments,
            keywords: view.new_photos.keywords(),
            duplicates,
            comparison,
        };
        match ImportJobStore::next_to(catalog.path()).create(&options) {
            Ok(job) => {
                let scan = view.scan.take();
                self.import.view = None;
                self.run_import_job(ctx, job.id, scan);
            }
            Err(e) => view.error = Some(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(photos: &[(&str, ImageFormat, Option<bool>)]) -> PhotoList {
        let candidates = photos
            .iter()
            .map(|&(name, format, is_imported)| ImportCandidate {
                path: Path::new("/card").join(name),
                companion: None,
                format,
                is_imported,
                matches: Vec::new(),
            });
        PhotoList::new(candidates.collect(), false)
    }

    fn selected(list: &PhotoList) -> Vec<String> {
        list.selected().map(ImportCandidate::name).collect()
    }

    #[test]
    fn test_only_visible_photos_are_selected_and_imported() {
        let (jpeg, raw) = (ImageFormat::Jpeg, ImageFormat::Cr3);
        let mut list = list(&[
            ("1.cr3", raw, Some(false)),
            ("1.jpg", jpeg, Some(true)),
            ("2.cr3", raw, None),
            ("2.jpg", jpeg, Some(false)),
        ]);
        assert_eq!(selected(&list).len(), 4);
        assert_eq!((list.formats.len(), list.unchecked()), (2, 1));
        assert_eq!(list.import_text(), "Import 3 photos, skip 1");

        // Photos count as new until they were compared.
        list.only_new = true;
        list.apply_filter();
        assert_eq!(selected(&list), ["1.cr3", "2.cr3", "2.jpg"]);
        list.format = Some(raw);
        list.apply_filter();
        list.select_visible(false);
        assert!(selected(&list).is_empty());
        list.click(2, false);
        assert_eq!(selected(&list), ["2.cr3"]);

        // What was hidden did not change.
        (list.only_new, list.format) = (false, None);
        list.apply_filter();
        assert_eq!(selected(&list), ["1.jpg", "2.cr3", "2.jpg"]);
    }

    #[test]
    fn test_ranges_get_the_state_of_the_first_photo() {
        let names = ["a", "b", "c", "d"].map(|name| (name, ImageFormat::Png, None));
        let mut list = list(&names);
        assert!(list.formats.is_empty());
        list.click(1, false);
        list.click(3, true);
        assert_eq!(selected(&list), ["a"]);
        list.click(1, false);
        list.click(2, true);
        assert_eq!(selected(&list), ["a", "b", "c"]);
    }
}
