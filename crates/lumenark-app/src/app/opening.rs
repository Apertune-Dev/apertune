//! Opening photos, and closing them.

use std::path::PathBuf;

use eframe::egui;
use lumenark_core::{ImageFormat, ImageId};
use lumenark_services::{ImageSession, ImportReport, LoadedPhoto, open_loaded, photo_path};
use tracing::error;

use crate::app::{LumenarkApp, Module};
use crate::tasks::{TaskError, TaskResult};

/// A photo that the user wants to open.
pub(crate) struct OpenRequest {
    pub path: PathBuf,
    pub variant: Option<ImageId>,
}

impl LumenarkApp {
    /// Ask for an image file and open it, for when there is no library.
    pub(crate) fn open_with_dialog(&mut self, ctx: &egui::Context) {
        // Some systems tell upper and lower case apart. Cameras use upper case.
        let lower = ImageFormat::SUPPORTED_EXTENSIONS.map(String::from);
        let upper = lower.clone().map(|extension| extension.to_uppercase());
        let extensions = [lower, upper].concat();
        let file = rfd::FileDialog::new()
            .add_filter("Photos", &extensions)
            .pick_file();

        if let Some(path) = file {
            self.open(ctx, path, None);
        }
    }

    /// Load an image in the background and show it when it is ready. Until then,
    /// and if it fails, the current image stays open. `variant` chooses one of its
    /// virtual copies.
    pub(crate) fn open(&mut self, ctx: &egui::Context, path: PathBuf, variant: Option<ImageId>) {
        self.second_window.stop_following();
        self.load(ctx, path, variant);
    }

    /// Like [`open`](Self::open). If only the second window shows the photo, the Library stays
    /// open.
    pub(crate) fn load(&mut self, ctx: &egui::Context, path: PathBuf, variant: Option<ImageId>) {
        self.waiting = None;
        let path = match &self.catalog {
            Some(catalog) if variant.is_none() => match photo_path(catalog, path) {
                Ok(path) => path,
                Err(e) => return self.show_error("Failed to open the photo", &e),
            },
            _ => path,
        };
        if let Some(open) = self.session.as_ref().map(ImageSession::image_ref)
            && open.path == path
            && variant == Some(open.id)
        {
            // Forget another photo that is still loading.
            self.opening = None;
            self.is_outdated_load = self.is_loading;
            if !self.loupe_active && !self.compare_active {
                self.set_module(Module::Develop);
            }
            return;
        }
        self.opening = variant;
        if self.is_loading {
            if variant.is_some() && variant == self.requested_variant {
                self.is_outdated_load = false;
                return;
            }
            self.waiting = Some(OpenRequest { path, variant });
            return;
        }
        self.is_loading = true;
        self.is_outdated_load = false;
        self.requested_variant = variant;
        self.next_photos.start_waiting(ctx);
        self.show_status(format!("Opening {}…", path.display()));

        self.start_loading(ctx, path);
    }

    /// Forget a photo that is still loading.
    pub(crate) fn cancel_opening(&mut self) {
        self.waiting = None;
        self.opening = None;
        self.requested_variant = None;
        self.is_outdated_load = self.is_loading;
        self.second_window.stop_following();
    }

    /// Invalidate queued load results after their catalog entries were removed.
    pub(crate) fn invalidate_pending_loads(&mut self) {
        self.cancel_opening();
        self.is_outdated_load = true;
        self.next_photos.cancel();
    }

    /// Load a photo into the compare view's right side (the candidate).
    ///
    /// Unlike [`open`](Self::open), this does not touch the main session
    /// and never switches modules.
    pub(crate) fn compare_open(&mut self, ctx: &egui::Context, id: ImageId) {
        let Some(image) = self.library.library.image(id) else {
            return;
        };
        let path = image.path.clone();
        self.compare_photo_id = Some(id);
        self.compare_session = None;
        self.compare_loading = true;
        self.compare_preview.invalidate();

        let work = self.loading_work(path);
        let to_result = move |result| TaskResult::CompareLoaded { id, result };
        self.tasks.run(ctx, work, to_result);
    }

    /// Show a photo that was loaded, or load the one that the user chose meanwhile.
    pub(super) fn finish_loading(
        &mut self,
        ctx: &egui::Context,
        result: Result<Box<LoadedPhoto>, TaskError>,
    ) {
        self.is_loading = false;
        if let Some(OpenRequest { path, variant }) = self.waiting.take() {
            self.load(ctx, path, variant);
            return;
        }
        if std::mem::take(&mut self.is_outdated_load) {
            self.show_status("Ready");
            return;
        }
        self.opening = None;
        let photo = match result {
            Ok(photo) => photo,
            Err(e) => return self.show_error("Failed to open image", e.as_ref()),
        };
        self.keep_for_later(&photo);
        // Saves edits first, in case it is the same photo.
        if !self.may_close_session() {
            self.show_status("Ready");
            return;
        }
        let foreign = self.catalog.as_ref().map(|c| photo.foreign_edits(c));
        let comment_issues = self
            .catalog
            .as_ref()
            .map(|catalog| photo.comment_issues(catalog).to_vec())
            .unwrap_or_default();
        let note = match foreign {
            Some(names) if !names.is_empty() => {
                format!(
                    ". Foreign edits found: {}. Supported global fields are imported when compatible",
                    names.join(", ")
                )
            }
            _ => String::new(),
        };
        match open_loaded(self.catalog.as_ref(), *photo, self.requested_variant) {
            Ok(session) => {
                let info = session.image_ref();
                let mut import_report = ImportReport {
                    comment_issues,
                    ..Default::default()
                };
                let mut summary = None;
                if let Some(report) = session.develop_report() {
                    let applied = report.applicable && report.has_mapped_fields();
                    import_report.develop.push(report.summary(info.id, applied));
                    summary = Some(format!("Develop compatibility for {}", info.filename));
                }
                if !import_report.comment_issues.is_empty() {
                    summary = Some(if summary.is_some() {
                        format!("Import reports for {}", info.filename)
                    } else {
                        format!("Comment import problems for {}", info.filename)
                    });
                }
                if let Some(summary) = summary {
                    self.import.show_report(summary, import_report);
                }
                self.show_status(format!(
                    "Loaded: {} ({}x{}){note}",
                    info.filename, info.width, info.height
                ));
                self.show_session(session);
                self.apply_project_develop_preset();
                if self.shows_in_develop(self.requested_variant) {
                    self.set_module(Module::Develop);
                }
            }
            Err(e) => self.show_error("Failed to open image", &e),
        }
    }

    /// Apply the current project's default develop preset to a photo that has
    /// no edits yet. Does nothing outside a project, without a configured
    /// preset, when the preset name is unknown, or when the photo already
    /// has edits — existing edits always win.
    fn apply_project_develop_preset(&mut self) {
        let Some(preset_name) = self
            .current_project_settings()
            .and_then(|s| s.default_develop_preset)
        else {
            return;
        };
        let Some(preset) = self.preset_store.find(&preset_name).cloned() else {
            return;
        };
        let Some(session) = &mut self.session else {
            return;
        };
        let graph = session.graph();
        if !graph.edited_categories().is_empty() || graph.look.is_some() {
            return;
        }
        preset.apply_to_graph(session.graph_mut());
        session.finish_step();
        self.mark_edits_dirty();
        self.show_status(format!("Applied project preset \"{preset_name}\""));
    }

    /// Show a photo loaded for the compare view's right side.
    pub(super) fn finish_compare_loading(
        &mut self,
        _ctx: &egui::Context,
        id: ImageId,
        result: Result<Box<LoadedPhoto>, TaskError>,
    ) {
        // Ignore results for a photo that is no longer the candidate.
        if self.compare_photo_id != Some(id) {
            return;
        }
        self.compare_loading = false;
        let photo = match result {
            Ok(photo) => photo,
            Err(e) => return self.show_error("Failed to open compare photo", e.as_ref()),
        };
        match open_loaded(self.catalog.as_ref(), *photo, Some(id)) {
            Ok(session) => {
                self.compare_canvas.reset_view();
                self.compare_session = Some(session);
            }
            Err(e) => self.show_error("Failed to open compare photo", &e),
        }
    }

    /// Replace the open image.
    fn show_session(&mut self, session: ImageSession) {
        self.canvas.reset_view();
        self.second_window.canvas.reset_view();
        self.histogram.reset();
        self.layer_thumbnails.clear();
        self.session = Some(session);
        self.show_other_edits();
    }

    /// Close the open photo if it was removed from the library. Its edits are gone.
    pub(crate) fn close_removed_photo(&mut self, removed: &[ImageId]) {
        self.export_state.remove(removed);
        let is_removed = |s: &ImageSession| removed.contains(&s.image_ref().id);
        if self.session.as_ref().is_some_and(is_removed) {
            self.session = None;
            self.unsaved_edits = false;
            self.histogram.reset();
            self.show_other_edits();
        }
    }

    /// Close all photos without saving, before the catalog is replaced.
    pub(crate) fn close_everything(&mut self) {
        self.export_state.clear();
        self.session = None;
        self.unsaved_edits = false;
        self.cancel_opening();
        self.next_photos.clear();
        self.compare_session = None;
        self.compare_photo_id = None;
        self.compare_loading = false;
        self.compare_active = false;
        self.loupe_active = false;
        self.variants.clear();
        self.similar.close();
        self.histogram.reset();
        self.show_other_edits();
        self.set_module(Module::Library);
    }

    /// Save edits before other ones are shown. If that fails, ask the user whether
    /// to lose them. Returns `false` if they must stay open.
    pub(crate) fn may_close_session(&mut self) -> bool {
        let Err(e) = self.save_edits() else {
            return true;
        };
        error!(error = %e, "Failed to save edits");
        let answer = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Warning)
            .set_title("Lumenark")
            .set_description(format!(
                "Your latest edits could not be saved: {e}\n\nContinue and lose them?"
            ))
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        let may_close = answer == rfd::MessageDialogResult::Yes;
        self.unsaved_edits = !may_close;
        may_close
    }
}
