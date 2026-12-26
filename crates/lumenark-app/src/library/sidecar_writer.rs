//! Writing XMP sidecars in the background after changes, and reading them again on request.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eframe::egui;
use lumenark_catalog::Catalog;
use lumenark_core::ImageId;
use lumenark_services::{
    DevelopReimportPreviewReport, FailedFile, ReimportReport, SavedSidecars, ServiceError,
    SidecarNaming, SidecarReport, preview_develop_reimport, reimport_sidecars,
    reimport_sidecars_confirmed, save_sidecars, write_sidecars,
};

use crate::app::LumenarkApp;
use crate::import::ui_files;
use crate::library::sidebar::{ui_confirm, ui_confirm_with};
use crate::library::view::{PhotoAction, photo_count};
use crate::tasks::{TaskError, TaskResult};

/// Several changes in a row are written together.
const INTERVAL_SECONDS: f64 = 3.0;
const RETRY_SECONDS: f64 = 60.0;
/// How long closing the app may take. The rest is written after the next start.
const CLOSING_LIMIT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct SidecarWriter {
    /// Stops the running task when set to `true`.
    running: Option<Arc<AtomicBool>>,
    /// When to look for changes again, in seconds since the start.
    next_check: f64,
    /// What could not be written since the last try.
    failed: Vec<FailedFile>,
    /// Photos that were not found.
    missing: usize,
    /// Sidecars that contain something the library does not.
    unread: Vec<(ImageId, PathBuf)>,
    /// Whether to ask before overwriting them.
    asks_to_overwrite: bool,
    /// Photos whose sidecars the user wants to save, until the running task has ended.
    wanted: Vec<ImageId>,
    /// Those of them with unread sidecars. The user decides whether to overwrite them.
    wanted_unread: Vec<(ImageId, PathBuf)>,
    /// A foreign-develop re-import waiting for the user's informed confirmation.
    reimport_preview: Option<DevelopReimportPreviewReport>,
}

/// Render the buttons for saving and reading sidecars.
pub(crate) fn ui_sidecar_actions(ui: &mut egui::Ui, action: &mut Option<PhotoAction>) {
    let hint = "Creates or updates an XMP file next to each photo. Other applications can read \
                ratings, keywords, titles, and more from it. Edits are included, but only \
                Lumenark understands them";
    if ui
        .button("Save edits and metadata to sidecar")
        .on_hover_text(hint)
        .clicked()
    {
        *action = Some(PhotoAction::SaveSidecars);
    }
    if ui.button("Re-import metadata from sidecar…").clicked() {
        *action = Some(PhotoAction::AskToReimport);
    }
}

impl SidecarWriter {
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn add(&mut self, report: SidecarReport) {
        // Only the latest reason for each photo.
        self.failed
            .retain(|old| report.failed.iter().all(|new| new.path != old.path));
        self.failed.extend(report.failed);
        self.missing += report.missing;
        self.unread
            .retain(|old| report.unread.iter().all(|new| new.0 != old.0));
        self.unread.extend(report.unread);
    }
}

fn ui_develop_preview(ui: &mut egui::Ui, preview: &DevelopReimportPreviewReport) {
    for item in &preview.photos {
        ui.strong(item.path.display().to_string());
        if item.native_graph.is_some() {
            ui.label("The native Lumenark graph takes precedence over foreign settings.");
        }
        for issue in &item.custom_metadata_issues {
            let name = issue.field_name.as_deref().unwrap_or("Custom metadata");
            ui.label(format!("{name}: {}", issue.message));
        }
        for issue in &item.comment_issues {
            ui.weak(format!("Comments not imported: {}", issue.reason));
        }
        if let Some(outcome) = &item.develop {
            let report = &outcome.report;
            let provenance = &report.provenance;
            let process = provenance.process_version.as_deref().unwrap_or(
                if provenance.assumed_process_2012 {
                    "assumed Process 2012"
                } else {
                    "unknown"
                },
            );
            ui.weak(format!(
                "{} — mapping v{}, process {process}. Parameter mappings are not a pixel-identity guarantee.",
                provenance.source.name(),
                provenance.mapping_version
            ));
            for change in &report.mapped {
                ui.label(format!(
                    "{}: {:.3} → {:.3}",
                    change.property, change.before, change.after
                ));
            }
            for issue in &report.issues {
                let value = issue.value.as_deref().unwrap_or_default();
                ui.label(format!(
                    "{}: {}{}",
                    issue.property,
                    issue.kind.message(),
                    if value.is_empty() {
                        String::new()
                    } else {
                        format!(" ({value})")
                    }
                ));
            }
        }
        ui.add_space(4.0);
    }
    ui_files(ui, "Sidecars not read", &preview.failed);
}

impl LumenarkApp {
    /// Write the sidecars that the user asked for, and those of photos that changed.
    pub(crate) fn write_sidecars_automatically(&mut self, ctx: &egui::Context) {
        let Some(catalog) = &self.catalog else { return };
        if self.backup_window.uses_catalog() || self.sidecars.is_running() {
            return;
        }
        if !self.sidecars.wanted.is_empty() {
            let ids = std::mem::take(&mut self.sidecars.wanted);
            // Nothing cancels it, because the user asked for it.
            self.sidecars.running = Some(Arc::default());
            let (path, naming) = (catalog.path().to_path_buf(), self.settings.sidecars.naming);
            let work = move || save_sidecars(&Catalog::open(&path)?, &ids, naming);
            self.tasks.run(ctx, work, TaskResult::SidecarsSaved);
            return;
        }
        if !self.settings.sidecars.writes {
            return;
        }
        let now = ctx.input(|i| i.time);
        if now < self.sidecars.next_check {
            // A change could have caused this frame.
            let wait = Duration::from_secs_f64(self.sidecars.next_check - now);
            ctx.request_repaint_after(wait);
            return;
        }
        self.sidecars.next_check = now + INTERVAL_SECONDS;
        match catalog.pending_sidecars(1) {
            Ok(pending) if pending.is_empty() => return,
            Ok(_) => {}
            Err(e) => {
                self.sidecars.next_check = now + RETRY_SECONDS;
                return self.show_error("Failed to find changes for sidecars", &e);
            }
        }
        let is_cancelled = Arc::new(AtomicBool::new(false));
        self.sidecars.running = Some(Arc::clone(&is_cancelled));
        let (path, naming) = (catalog.path().to_path_buf(), self.settings.sidecars.naming);
        let work = move || {
            let catalog = Catalog::open(&path)?;
            write_sidecars(&catalog, naming, &is_cancelled, None)
        };
        self.tasks.run(ctx, work, TaskResult::SidecarsWritten);
    }

    pub(crate) fn finish_sidecars(
        &mut self,
        ctx: &egui::Context,
        result: Result<SidecarReport, TaskError>,
    ) {
        self.sidecars.running = None;
        let report = match result {
            Ok(report) => report,
            Err(e) => {
                self.sidecars.next_check = ctx.input(|i| i.time) + RETRY_SECONDS;
                return self.show_error("Failed to write sidecars", e.as_ref());
            }
        };
        if let Some(first) = report.failed.first() {
            let count = report.failed.len();
            let plural = if count == 1 { "" } else { "s" };
            let reason = std::io::Error::other(first.reason.clone());
            let context = format!("{count} sidecar{plural} not written, see the settings");
            self.show_error(&context, &reason);
        }
        if !report.unread.is_empty() && report.failed.is_empty() {
            let count = report.unread.len();
            let plural = if count == 1 { "" } else { "s" };
            self.show_status(format!(
                "{count} sidecar{plural} with other metadata not overwritten, see the settings"
            ));
        }
        self.sidecars.add(report);
    }

    /// Save the edits and metadata of photos to sidecars, even if this is off in the settings.
    pub(crate) fn save_sidecars(&mut self, ctx: &egui::Context, ids: Vec<ImageId>) {
        // What the user sees, not only what is in the catalog already.
        self.finish_descriptions(&[]);
        if let Err(e) = self.save_edits() {
            return self.show_error("Sidecars not saved, because saving the edits failed", &e);
        }
        self.show_status("Saving sidecars…");
        self.sidecars.wanted.extend(ids);
        // The next frame starts the task.
        ctx.request_repaint();
    }

    pub(crate) fn finish_saving_sidecars(&mut self, result: Result<SavedSidecars, TaskError>) {
        self.sidecars.running = None;
        let report = match result {
            Ok(report) => report,
            Err(e) => return self.show_error("Failed to save sidecars", e.as_ref()),
        };
        let is_open = |id: &ImageId| !report.saved.contains(id);
        self.sidecars.unread.retain(|(id, _)| is_open(id));
        let text = saved_text(&report);
        match report.failed.first() {
            Some(first) => {
                let name = first.path.file_name().unwrap_or_default().display();
                let reason = std::io::Error::other(format!("{name}: {}", first.reason));
                self.show_error(&text, &reason);
            }
            None => self.show_status(text),
        }
        self.sidecars.wanted_unread = report.unread;
    }

    /// Ask whether to replace sidecars that contain something the library does not.
    fn ui_unread_question(&mut self, ctx: &egui::Context) {
        let count = self.sidecars.wanted_unread.len();
        let title = format!("Overwrite the sidecars of {}?", photo_count(count));
        let text = "These files contain ratings, keywords, titles, or edits that are not in the \
                    library. Those standard values can be lost if you overwrite the files. To keep \
                    them, cancel and re-import the metadata first. Edits of other applications stay \
                    in the files. Unknown or newer comments still block overwriting; re-import them \
                    explicitly so the threads can be merged.";
        let unread = &self.sidecars.wanted_unread;
        let answer = ui_confirm_with(ctx, &title, text, "Overwrite", |ui| {
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(120.0)
                .show(ui, |ui| {
                    for (_, path) in unread {
                        ui.weak(path.display().to_string());
                    }
                });
        });
        let Some(is_confirmed) = answer else { return };
        let unread = std::mem::take(&mut self.sidecars.wanted_unread);
        let (true, Some(catalog)) = (is_confirmed, &self.catalog) else {
            return;
        };
        let ids: Vec<_> = unread.into_iter().map(|(id, _)| id).collect();
        match catalog.allow_overwriting_sidecars(&ids) {
            Ok(()) => self.save_sidecars(ctx, ids),
            Err(e) => self.show_error("Failed to overwrite the sidecars", &e),
        }
    }

    /// Ask before metadata is replaced or files are overwritten.
    pub(crate) fn ui_sidecar_questions(&mut self, ctx: &egui::Context) {
        if self.sidecars.asks_to_overwrite {
            let text = "Ratings, keywords, titles, and other standard values that exist only in \
                        these files can be lost. Edits of other applications stay in the files. \
                        Unknown or newer comments still block overwriting and require an explicit \
                        re-import so the threads can be merged.";
            let title = "Overwrite the sidecars?";
            if let Some(answer) = ui_confirm(ctx, title, text, "Overwrite") {
                self.sidecars.asks_to_overwrite = false;
                if answer {
                    self.overwrite_sidecars();
                }
            }
        } else if !self.sidecars.wanted_unread.is_empty() {
            self.ui_unread_question(ctx);
        } else if self.sidecars.reimport_preview.is_some() {
            self.ui_reimport_preview(ctx);
        } else if !self.library.photos_to_reimport.is_empty() {
            let text = "Standard metadata in the library, such as ratings and keywords, is replaced \
                        with those in the XMP sidecars. This cannot be undone. Edits are replaced \
                        only if Lumenark wrote them, and stay in the history. Comments are merged by \
                        stable ID and revision instead of replaced; unreadable comment envelopes are \
                        reported and are not partially imported.";
            let title = "Re-import metadata from sidecars?";
            if let Some(answer) = ui_confirm(ctx, title, text, "Re-import") {
                let ids = std::mem::take(&mut self.library.photos_to_reimport);
                if answer {
                    self.reimport(ctx, &ids);
                }
            }
        }
    }

    /// Show the exact foreign changes and issues before confirming them.
    fn ui_reimport_preview(&mut self, ctx: &egui::Context) {
        let Some(preview) = self.sidecars.reimport_preview.take() else {
            return;
        };
        let title = format!("Re-import {}?", photo_count(preview.photos.len()));
        let text = "Standard and custom metadata are replaced by this re-import. Comments are merged by stable ID and revision, so entries unique to either side survive; an unreadable envelope is reported without partially importing its entries. Review the foreign develop mappings and all compatibility issues. Confirmed foreign mappings change only their corresponding global controls; unrelated develop edits and foreign XMP are preserved.";
        let answer = ui_confirm_with(ctx, &title, text, "Re-import", |ui| {
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| ui_develop_preview(ui, &preview));
        });
        match answer {
            Some(true) => self.reimport_confirmed(ctx, &preview),
            Some(false) => {}
            None => self.sidecars.reimport_preview = Some(preview),
        }
    }

    fn overwrite_sidecars(&mut self) {
        let Some(catalog) = &self.catalog else { return };
        let unread = std::mem::take(&mut self.sidecars.unread);
        let ids: Vec<_> = unread.iter().map(|(id, _)| *id).collect();
        match catalog.allow_overwriting_sidecars(&ids) {
            Ok(()) => self.sidecars.next_check = 0.0,
            Err(e) => {
                self.sidecars.unread = unread;
                self.show_error("Failed to overwrite the sidecars", &e);
            }
        }
    }

    /// Read a preview before asking to replace catalog state.
    pub(crate) fn ask_to_reimport(&mut self, ids: Vec<ImageId>) {
        // Save the open session first, so the preview contains the graph the
        // user actually sees rather than an older catalog value.
        if !self.may_close_session() {
            return;
        }
        self.sidecars.reimport_preview = None;
        self.library.photos_to_reimport.clear();
        let Some(catalog) = &self.catalog else { return };
        match preview_develop_reimport(catalog, &ids) {
            Ok(preview) => {
                let needs_details = preview.photos.iter().any(|item| {
                    item.develop.is_some()
                        || !item.custom_metadata_issues.is_empty()
                        || !item.comment_issues.is_empty()
                });
                if needs_details {
                    self.sidecars.reimport_preview = Some(preview);
                } else {
                    // No settings that need a detailed review: retain the shorter
                    // native metadata confirmation and its existing behavior.
                    self.library.photos_to_reimport = ids;
                }
            }
            Err(error) => self.show_error("Failed to preview re-import", &error),
        }
    }

    fn reimport(&mut self, ctx: &egui::Context, ids: &[ImageId]) {
        if !self.may_close_session() {
            return;
        }
        let Some(catalog) = &self.catalog else { return };
        let result = reimport_sidecars(catalog, ids);
        self.finish_reimport(ctx, result);
    }

    fn reimport_confirmed(&mut self, ctx: &egui::Context, preview: &DevelopReimportPreviewReport) {
        if !self.may_close_session() {
            return;
        }
        let Some(catalog) = &self.catalog else { return };
        let result = reimport_sidecars_confirmed(catalog, preview);
        self.finish_reimport(ctx, result);
    }

    fn finish_reimport(
        &mut self,
        ctx: &egui::Context,
        result: Result<ReimportReport, ServiceError>,
    ) {
        self.refresh_catalog_info();
        self.show_changed_edits(ctx);
        let report = match result {
            Ok(report) => report,
            Err(e) => return self.show_error("Failed to re-import metadata", &e),
        };
        for id in &report.replaced {
            self.library.thumbnails.invalidate(*id);
        }
        let is_open = |id: &ImageId| !report.replaced.contains(id);
        self.sidecars.unread.retain(|(id, _)| is_open(id));
        let mut parts = vec![format!("{} re-imported", report.replaced.len())];
        if report.without_sidecar > 0 {
            parts.push(format!("{} without a sidecar", report.without_sidecar));
        }
        if report.edits_of_others > 0 {
            let count = report.edits_of_others;
            parts.push(format!(
                "{count} without edits, which belong to a removed copy"
            ));
        }
        let developed = report
            .develop
            .iter()
            .filter(|result| result.applied)
            .count();
        if developed > 0 {
            parts.push(format!("{developed} foreign develop mappings"));
        }
        if !report.comment_issues.is_empty() {
            parts.push(format!(
                "{} with comments not imported",
                report.comment_issues.len()
            ));
        }
        let text = format!("Metadata: {}", parts.join(", "));
        match report.failed.first() {
            Some(first) => {
                let name = first.path.file_name().unwrap_or_default().display();
                let reason = std::io::Error::other(format!("{name}: {}", first.reason));
                let count = report.failed.len();
                self.show_error(&format!("{text}, {count} failed"), &reason);
            }
            None => {
                if let Some(first) = report.comment_issues.first() {
                    let name = first.path.file_name().unwrap_or_default().display();
                    let reason = std::io::Error::other(format!("{name}: {}", first.reason));
                    self.show_error(&text, &reason);
                } else {
                    self.show_status(text);
                }
            }
        }
    }

    /// Open the photo again if its edits changed in the catalog.
    pub(crate) fn show_changed_edits(&mut self, ctx: &egui::Context) {
        let (Some(catalog), Some(session)) = (&self.catalog, &self.session) else {
            return;
        };
        let (id, path) = (session.image_ref().id, session.image_ref().path.clone());
        let stored = catalog.get_image(id);
        if stored.is_ok_and(|(_, graph)| graph == *session.graph()) {
            return;
        }
        self.close_removed_photo(&[id]);
        if self.module == crate::app::Module::Develop {
            self.open(ctx, path, Some(id));
        }
    }

    /// Write the latest changes before the app closes.
    pub(crate) fn write_last_sidecars(&mut self) {
        let Some(catalog) = self
            .catalog
            .as_ref()
            .filter(|_| self.settings.sidecars.writes)
        else {
            return;
        };
        if let Some(running) = &self.sidecars.running {
            running.store(true, Ordering::Relaxed);
        }
        let deadline = Some(Instant::now() + CLOSING_LIMIT);
        let naming = self.settings.sidecars.naming;
        match write_sidecars(catalog, naming, &AtomicBool::new(false), deadline) {
            Ok(report) => self.sidecars.add(report),
            Err(e) => self.show_error("Failed to write sidecars", &e),
        }
    }

    /// Try everything again that could not be written.
    pub(crate) fn retry_sidecars(&mut self) {
        let Some(catalog) = self
            .catalog
            .as_ref()
            .filter(|_| self.settings.sidecars.writes)
        else {
            return;
        };
        self.sidecars.failed.clear();
        self.sidecars.missing = 0;
        self.sidecars.unread.clear();
        self.sidecars.next_check = 0.0;
        if let Err(e) = catalog.retry_sidecars() {
            self.show_error("Failed to find changes for sidecars", &e);
        }
    }

    /// Render the settings of sidecars.
    pub(crate) fn ui_sidecar_settings(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings.sidecars;
        let text = "Write XMP sidecars next to the photos";
        let is_changed = ui.checkbox(&mut settings.writes, text).changed();
        ui.weak(
            "Other applications can read ratings, keywords, titles, and more from them. Edits are \
             included, but only Lumenark understands them. This also creates files for photos \
             that are in the library already.",
        );
        // Also used if the user saves sidecars by hand.
        ui.horizontal(|ui| {
            ui.label("Names of new files");
            egui::ComboBox::from_id_salt("sidecar naming")
                .selected_text(settings.naming.name())
                .width(230.0)
                .show_ui(ui, |ui| {
                    for naming in SidecarNaming::ALL {
                        ui.selectable_value(&mut settings.naming, naming, naming.name());
                    }
                });
        });
        if is_changed {
            if !self.settings.sidecars.writes
                && let Some(running) = &self.sidecars.running
            {
                running.store(true, Ordering::Relaxed);
            }
            self.retry_sidecars();
        }
        if !self.settings.sidecars.writes {
            return;
        }
        if self.sidecars.is_running() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Writing sidecars…");
            });
        }
        let (failed, missing) = (&self.sidecars.failed, self.sidecars.missing);
        let unread = &self.sidecars.unread;
        if failed.is_empty() && missing == 0 && unread.is_empty() {
            return;
        }
        if missing > 0 {
            let plural = if missing == 1 { "" } else { "s" };
            ui.label(format!(
                "{missing} photo{plural} not found. Connect their drive to write the sidecars."
            ));
        }
        egui::ScrollArea::vertical()
            .id_salt("failed sidecars")
            .max_height(160.0)
            .show(ui, |ui| {
                ui_files(ui, "Not written", failed);
                if !unread.is_empty() {
                    ui.add_space(6.0);
                    ui.strong("Contain metadata that is not in the library");
                    ui.weak(
                        "To keep it, select the photos in the library and re-import their \
                         metadata.",
                    );
                    for (_, path) in unread {
                        ui.label(path.display().to_string());
                    }
                }
            });
        let mut asks_to_overwrite = false;
        let mut tries_again = false;
        ui.horizontal(|ui| {
            tries_again = ui.button("Try again").clicked();
            if !unread.is_empty() {
                asks_to_overwrite = ui.button("Overwrite…").clicked();
            }
        });
        self.sidecars.asks_to_overwrite |= asks_to_overwrite;
        if tries_again {
            self.retry_sidecars();
        }
    }
}

fn saved_text(report: &SavedSidecars) -> String {
    let mut parts = vec![format!("{} saved", report.saved.len())];
    for (count, text) in [
        (report.empty, "without anything to save"),
        (
            report.copies,
            "not saved, because virtual copies have no sidecar",
        ),
        (report.unread.len(), "with other metadata not overwritten"),
        (report.failed.len(), "failed"),
    ] {
        if count > 0 {
            parts.push(format!("{count} {text}"));
        }
    }
    format!("Sidecars: {}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_saved_text() {
        let mut report = SavedSidecars {
            saved: vec![ImageId::new(), ImageId::new()],
            ..Default::default()
        };
        assert_eq!(saved_text(&report), "Sidecars: 2 saved");
        report.empty = 1;
        let expected = "Sidecars: 2 saved, 1 without anything to save";
        assert_eq!(saved_text(&report), expected);
    }
}
