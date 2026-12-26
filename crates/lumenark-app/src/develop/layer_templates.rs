//! Saving layers as templates, and using them in other photos.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui;
use lumenark_core::{ImageId, LayerId};
use lumenark_services::{
    LAYER_TEMPLATE_EXTENSION, LayerTemplate, MaskDoubt, PlacedLayers, PresetStore, TemplateJob,
    TemplateReport, add_placed_layers, export_templates, finish_template, import_templates,
};

use crate::app::{LumenarkApp, layer_templates_path};
use crate::develop::preset_dialog::{PresetChange, ui_manage_presets};
use crate::library::view::{LibraryView, PhotoAction, photo_count};
use crate::tasks::{TaskError, TaskResult};

pub(crate) struct LayerTemplates {
    store: PresetStore<LayerTemplate>,
    dialog: Option<Dialog>,
    /// Masks from templates that the user has not checked yet, also in photos that are not
    /// open.
    doubts: HashMap<LayerId, MaskDoubt>,
}

enum Dialog {
    Save {
        name: String,
        only_selected: bool,
        has_focus: bool,
    },
    Manage {
        /// The old and the new name of the template that is renamed.
        renamed: Option<(String, String)>,
    },
}

/// What the user chose in a dialog.
enum Choice {
    Save { name: String, only_selected: bool },
    Change(PresetChange),
    File(FileChoice),
}

enum FileChoice {
    Import,
    Export(Vec<String>),
}

impl LayerTemplates {
    pub(crate) fn load() -> Self {
        Self {
            store: PresetStore::load(layer_templates_path()),
            dialog: None,
            doubts: HashMap::new(),
        }
    }

    /// The masks of two layers were exchanged.
    pub(crate) fn exchange_doubts(&mut self, a: LayerId, b: LayerId) {
        let doubts = [a, b].map(|layer| self.doubts.remove(&layer));
        let moved = [b, a].into_iter().zip(doubts);
        self.doubts
            .extend(moved.filter_map(|(layer, doubt)| Some((layer, doubt?))));
    }

    pub(crate) fn names(&self) -> Vec<String> {
        let templates = self.store.presets().iter();
        templates.map(|template| template.name.clone()).collect()
    }
}

fn layer_count(count: usize) -> String {
    format!("{count} layer{}", if count == 1 { "" } else { "s" })
}

fn doubt_text(doubt: MaskDoubt) -> &'static str {
    match doubt {
        MaskDoubt::Painted => "This mask was painted for another photo. Check whether it fits",
        MaskDoubt::FoundSubject => {
            "This was searched for again in this photo. Check whether it is the right area"
        }
        MaskDoubt::MissingSubject => {
            "Nothing suitable was found in this photo, so the layer is hidden. Choose its area, \
             then show the layer"
        }
    }
}

/// How many masks need a look. Empty if there are none.
fn doubt_note(doubts: &[(LayerId, MaskDoubt)]) -> String {
    let is_missing = |(_, doubt): &&(LayerId, MaskDoubt)| *doubt == MaskDoubt::MissingSubject;
    let missing = doubts.iter().filter(is_missing).count();
    let mut note = String::new();
    if missing > 0 {
        note += &format!(
            ". {} without a matching area {} hidden",
            layer_count(missing),
            if missing == 1 { "is" } else { "are" }
        );
    }
    if doubts.len() > missing {
        note += ". Check the masks marked with ⚠";
    }
    note
}

impl LibraryView {
    /// Menu to add a template to the selected photos.
    pub(crate) fn ui_template_choice(&self, ui: &mut egui::Ui, action: &mut Option<PhotoAction>) {
        if self.layer_templates.is_empty() {
            return;
        }
        ui.menu_button("Add layer template", |ui| {
            for name in &self.layer_templates {
                if ui.button(name).clicked() {
                    *action = Some(PhotoAction::ApplyTemplate(name.clone()));
                }
            }
        });
    }
}

impl LumenarkApp {
    /// Render the menu in the toolbar of the Layers panel.
    pub(crate) fn ui_template_menu(&mut self, ui: &mut egui::Ui) {
        let has_layers = self
            .session
            .as_ref()
            .is_some_and(|session| !session.graph().layers.is_empty());
        let mut file_choice = None;
        let menu = ui.menu_button("Templates", |ui| {
            let mut chosen = None;
            for template in self.layer_templates.store.presets() {
                let button = ui
                    .button(&template.name)
                    .on_hover_text(format!("Add {}", layer_count(template.layer_count())));
                if button.clicked() {
                    chosen = Some(template.name.clone());
                }
            }
            let is_empty = self.layer_templates.store.presets().is_empty();
            if is_empty {
                ui.weak("No templates yet");
            }
            ui.separator();
            let save = ui
                .add_enabled(has_layers, egui::Button::new("Save as template…"))
                .on_hover_text("Save the layers with their masks to use them in other photos")
                .on_disabled_hover_text("This photo has no layers");
            if save.clicked() {
                // The last layer is nearly always selected, which says nothing.
                let has_several = self.outermost_selected().len() > 1;
                self.ask_to_save_template(has_several);
            }
            if ui.button("Import…").clicked() {
                file_choice = Some(FileChoice::Import);
            }
            let export_all = ui.add_enabled(!is_empty, egui::Button::new("Export all…"));
            if export_all.clicked() {
                let names = self
                    .layer_templates
                    .store
                    .presets()
                    .iter()
                    .map(|template| template.name.clone())
                    .collect();
                file_choice = Some(FileChoice::Export(names));
            }
            let manage = egui::Button::new("Manage templates…");
            if ui.add_enabled(!is_empty, manage).clicked() {
                self.layer_templates.dialog = Some(Dialog::Manage { renamed: None });
            }
            if let Some(name) = chosen {
                self.apply_template(ui.ctx(), &name);
            }
        });
        menu.response
            .on_hover_text("Use the same layers in several photos");
        match file_choice {
            Some(FileChoice::Import) => self.import_template_files(),
            Some(FileChoice::Export(names)) => self.export_template_files(&names),
            None => {}
        }
    }

    pub(crate) fn ask_to_save_template(&mut self, only_selected: bool) {
        self.layer_templates.dialog = Some(Dialog::Save {
            name: String::new(),
            only_selected,
            has_focus: false,
        });
    }

    /// Sign that the mask of a layer needs a look.
    pub(crate) fn ui_mask_doubt(&mut self, ui: &mut egui::Ui, layer: LayerId) {
        let Some(doubt) = self.layer_templates.doubts.get(&layer) else {
            return;
        };
        let sign = egui::RichText::new("⚠").color(ui.visuals().warn_fg_color);
        let button = ui
            .add(egui::Button::new(sign).frame(false))
            .on_hover_text(format!(
                "{}.\nClick to remove this sign.",
                doubt_text(*doubt)
            ));
        if button.clicked() {
            self.layer_templates.doubts.remove(&layer);
            self.select_layers(vec![layer]);
        }
    }

    pub(crate) fn ui_template_dialog(&mut self, ctx: &egui::Context) {
        let selected = self.outermost_selected().len();
        let all = self
            .session
            .as_ref()
            .map_or(0, |session| session.graph().layers.len());
        let Some(dialog) = &mut self.layer_templates.dialog else {
            return;
        };
        let store = &self.layer_templates.store;
        let mut choice = None;
        let mut is_done = false;
        let modal = egui::Modal::new(egui::Id::unique("layer templates")).show(ctx, |ui| {
            ui.set_width(380.0);
            match dialog {
                Dialog::Save {
                    name,
                    only_selected,
                    has_focus,
                } => {
                    let is_first = !std::mem::replace(has_focus, true);
                    (choice, is_done) =
                        ui_save(ui, store, (name, only_selected), (selected, all), is_first);
                }
                Dialog::Manage { renamed } => {
                    ui.heading("Layer templates");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.menu_button("Export…", |ui| {
                            for template in store.presets() {
                                if ui.button(&template.name).clicked() {
                                    choice = Some(Choice::File(FileChoice::Export(vec![
                                        template.name.clone(),
                                    ])));
                                    is_done = true;
                                }
                            }
                        });
                        if ui.button("Export all…").clicked() {
                            let names = store
                                .presets()
                                .iter()
                                .map(|template| template.name.clone())
                                .collect();
                            choice = Some(Choice::File(FileChoice::Export(names)));
                            is_done = true;
                        }
                        if ui.button("Import…").clicked() {
                            choice = Some(Choice::File(FileChoice::Import));
                            is_done = true;
                        }
                    });
                    ui.add_space(8.0);
                    let change = ui_manage_presets(ui, store, renamed, |template| {
                        layer_count(template.layer_count())
                    });
                    if change.is_some() {
                        choice = change.map(Choice::Change);
                    }
                    ui.add_space(8.0);
                    is_done |= ui.button("Close").clicked();
                }
            }
        });
        if is_done || modal.should_close() {
            self.layer_templates.dialog = None;
        }
        match choice {
            Some(Choice::Save {
                name,
                only_selected,
            }) => self.save_template(name, only_selected),
            Some(Choice::Change(PresetChange::Rename { from, to })) => {
                if self.layer_templates.store.rename(&from, &to) {
                    self.save_templates(format!("Renamed the template to “{to}”"));
                }
            }
            Some(Choice::Change(PresetChange::Delete(name))) => {
                self.layer_templates.store.remove(&name);
                self.save_templates(format!("Deleted the template “{name}”"));
            }
            Some(Choice::File(FileChoice::Import)) => self.import_template_files(),
            Some(Choice::File(FileChoice::Export(names))) => {
                self.export_template_files(&names);
            }
            None => {}
        }
    }

    fn save_template(&mut self, name: String, only_selected: bool) {
        let ids = if only_selected {
            self.outermost_selected()
        } else {
            Vec::new()
        };
        let Some(session) = &self.session else { return };
        match LayerTemplate::from_session(name, session, &ids) {
            Ok(Some(template)) => {
                let message = format!("Saved the template “{}”", template.name);
                self.layer_templates.store.upsert(template);
                self.save_templates(message);
            }
            Ok(None) => self.show_status("There are no layers to save"),
            Err(e) => self.show_error("Failed to save the template", &e),
        }
    }

    fn save_templates(&mut self, message: String) {
        self.library.layer_templates = self.layer_templates.names();
        match self.layer_templates.store.save() {
            Ok(()) => self.show_status(message),
            Err(e) => self.show_error("Failed to save the templates", &e),
        }
    }

    fn import_template_files(&mut self) {
        let Some(path) = choose_template_file() else {
            return;
        };
        let report = match import_templates(&path, &self.layer_templates.store) {
            Ok(report) => report,
            Err(e) => return self.show_error("Failed to import layer templates", &e),
        };
        let names: Vec<String> = report
            .templates
            .iter()
            .map(|template| template.name.clone())
            .collect();
        let renamed = report.renamed;
        let needs_mask_check = report.needs_mask_check;
        for template in report.templates {
            self.layer_templates.store.upsert(template);
        }
        let message = import_message(&names, renamed, needs_mask_check, &path);
        self.save_templates(message);
    }

    fn export_template_files(&mut self, names: &[String]) {
        let templates: Vec<LayerTemplate> = names
            .iter()
            .filter_map(|name| self.layer_templates.store.find(name).cloned())
            .collect();
        if templates.len() != names.len() {
            return self.show_status("A template is not saved any more");
        }
        let default_name = if names.len() == 1 {
            names[0].as_str()
        } else {
            "layer-templates"
        };
        let Some(path) = choose_new_template_file(default_name) else {
            return;
        };
        match export_templates(&path, &templates) {
            Ok(()) => self.show_status(format!(
                "Exported {} to {}",
                template_count(templates.len()),
                path.display()
            )),
            Err(e) => self.show_error("Failed to export layer templates", &e),
        }
    }

    /// Add the layers of a template to the open photo.
    fn apply_template(&mut self, ctx: &egui::Context, name: &str) {
        let template = self.layer_templates.store.find(name);
        let Some((session, template)) = self.session.as_ref().zip(template) else {
            return;
        };
        let id = session.image_ref().id;
        match session.template_search(template) {
            Ok(search) => {
                self.show_status(format!("Adding “{name}”…"));
                self.tasks.run(
                    ctx,
                    move || search.run(),
                    move |result| TaskResult::TemplatePlaced { id, result },
                );
            }
            Err(e) => self.show_error("Failed to add the layers", &e),
        }
    }

    /// Use the layers, unless the user opened another photo.
    pub(crate) fn finish_placing_template(
        &mut self,
        id: ImageId,
        result: Result<PlacedLayers, TaskError>,
    ) {
        if self.session.as_ref().map(|s| s.image_ref().id) != Some(id) {
            return;
        }
        match result {
            Ok(placed) => {
                let note = doubt_note(&placed.doubts);
                if let Some(added) = self.add_template_layers(placed) {
                    self.show_status(format!("Added {}{note}", layer_count(added.len())));
                    self.select_layers(added);
                }
            }
            Err(e) => self.show_error("Failed to add the layers", e.as_ref()),
        }
    }

    /// Add layers to the open photo as a step of its history.
    fn add_template_layers(&mut self, placed: PlacedLayers) -> Option<Vec<LayerId>> {
        let session = self.session.as_mut()?;
        self.layer_templates
            .doubts
            .extend(placed.doubts.iter().copied());
        // Changes until now are a step of their own.
        session.finish_step();
        let added = add_placed_layers(session, placed);
        self.mark_edits_dirty();
        Some(added)
    }

    /// Add the layers of a template to photos of the library, on another thread.
    pub(crate) fn apply_template_to(&mut self, ctx: &egui::Context, name: &str, ids: &[ImageId]) {
        let template = self.layer_templates.store.find(name).cloned();
        let Some((catalog, template)) = self.catalog.as_ref().zip(template) else {
            return;
        };
        match TemplateJob::new(catalog, template, ids) {
            Ok(job) => {
                self.show_status(format!("Adding “{name}” to {}…", photo_count(ids.len())));
                self.tasks
                    .run(ctx, move || Ok(job.run()), TaskResult::TemplatesPlaced);
            }
            Err(e) => self.show_error("Failed to add the layers", &e),
        }
    }

    /// Save the layers for all photos.
    pub(crate) fn finish_placing_templates(&mut self, result: Result<TemplateReport, TaskError>) {
        let report = match result {
            Ok(report) => report,
            Err(e) => return self.show_error("Failed to add the layers", e.as_ref()),
        };
        let mut failed = report.failed;
        let mut changed = 0;
        let mut to_check = 0;
        for (id, placed) in report.photos {
            to_check += usize::from(!placed.doubts.is_empty());
            if self.session.as_ref().map(|s| s.image_ref().id) == Some(id) {
                self.add_template_layers(placed);
            } else {
                let Some(catalog) = &self.catalog else { return };
                let doubts = placed.doubts.clone();
                if let Err(e) = finish_template(catalog, id, placed) {
                    // For example because the photo was removed meanwhile.
                    tracing::warn!(error = %e, "Cannot save the layers of a template");
                    failed += 1;
                    continue;
                }
                self.library.thumbnails.invalidate(id);
                self.layer_templates.doubts.extend(doubts);
            }
            changed += 1;
        }
        let mut message = format!("Added layers to {}", photo_count(changed));
        if to_check > 0 {
            message += &format!(
                ". Check the masks of {} in Develop, marked with ⚠",
                photo_count(to_check)
            );
        }
        if failed > 0 {
            message += &format!(". {} failed", photo_count(failed));
        }
        self.show_status(message);
    }
}

fn template_count(count: usize) -> String {
    format!("{count} template{}", if count == 1 { "" } else { "s" })
}

fn import_message(names: &[String], renamed: usize, needs_mask_check: bool, path: &Path) -> String {
    let mut message = format!(
        "Imported {} from {}",
        template_count(names.len()),
        path.display()
    );
    if renamed > 0 {
        message += &format!(". Conflicts renamed; final names: {}", names.join(", "));
    }
    if needs_mask_check {
        message += ". Check masks marked ⚠ after applying them";
    }
    message
}

fn safe_template_filename(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_".contains(*c))
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "layer-template".into()
    } else {
        name.into()
    }
}

fn choose_template_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Layer templates", &[LAYER_TEMPLATE_EXTENSION])
        .pick_file()
}

fn choose_new_template_file(name: &str) -> Option<PathBuf> {
    let name = safe_template_filename(name);
    rfd::FileDialog::new()
        .add_filter("Layer templates", &[LAYER_TEMPLATE_EXTENSION])
        .set_file_name(format!("{name}.{LAYER_TEMPLATE_EXTENSION}"))
        .save_file()
}

/// Returns what to save, and whether the dialog is done.
fn ui_save(
    ui: &mut egui::Ui,
    store: &PresetStore<LayerTemplate>,
    (name, only_selected): (&mut String, &mut bool),
    (selected, all): (usize, usize),
    is_first: bool,
) -> (Option<Choice>, bool) {
    ui.heading("Save layers as a template");
    ui.add_space(8.0);
    let field = egui::TextEdit::singleline(name).hint_text("Name, like Portrait");
    let field = ui.add(field.desired_width(f32::INFINITY));
    if is_first {
        field.request_focus();
    }
    let is_entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    ui.add_space(4.0);
    if selected > 0 {
        let label = format!("Only the selected ones ({selected})");
        ui.radio_value(only_selected, true, label);
        ui.radio_value(only_selected, false, format!("The whole stack ({all})"));
        ui.add_space(4.0);
    }
    ui.weak("Masks are saved as well. Subjects, people, and the sky are searched for again in every photo.");
    let trimmed = name.trim();
    let is_known = store.find(trimmed).is_some();
    if is_known {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "This replaces the template with the same name",
        );
    }
    ui.add_space(8.0);
    let label = if is_known { "Replace" } else { "Save" };
    let can_save = !trimmed.is_empty();
    let (is_saved, is_cancelled) = ui
        .horizontal(|ui| {
            let save = ui.add_enabled(can_save, egui::Button::new(label));
            (save.clicked(), ui.button("Cancel").clicked())
        })
        .inner;
    let choice = (can_save && (is_saved || is_entered)).then(|| Choice::Save {
        name: trimmed.to_string(),
        only_selected: *only_selected && selected > 0,
    });
    let is_done = choice.is_some() || is_cancelled;
    (choice, is_done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_filenames_are_safe_and_nonempty() {
        assert_eq!(safe_template_filename("Portrait: Sky"), "Portrait Sky");
        assert_eq!(safe_template_filename("a/b\\c"), "abc");
        assert_eq!(safe_template_filename("!!!"), "layer-template");
        assert_eq!(safe_template_filename("  "), "layer-template");
    }

    #[test]
    fn import_status_reports_renames_and_mask_review() {
        let names = vec!["Test 2".to_string(), "Second".to_string()];
        let message = import_message(&names, 1, true, Path::new("/tmp/templates.lumtemplate"));
        assert!(message.contains("Imported 2 templates"), "{message}");
        assert!(message.contains("final names: Test 2, Second"), "{message}");
        assert!(message.contains("Check masks marked ⚠"), "{message}");

        let plain = import_message(&["One".to_string()], 0, false, Path::new("one.lumtemplate"));
        assert!(plain.contains("Imported 1 template"), "{plain}");
        assert!(!plain.contains("Conflicts renamed"), "{plain}");
        assert!(!plain.contains("Check masks"), "{plain}");
    }
}
