//! Importing photos. Settings, progress, and the result are here.
//!
//! In [`view`], the user chooses the photos, and in [`presets`] their first edits. [`duplicates`] and
//! [`similar`] replace its grid to compare photos. [`history`] lists earlier imports, and [`watch`]
//! imports from a folder while the user takes photos.

use std::collections::BTreeMap;
use std::sync::Arc;

use eframe::egui;
use lumenark_catalog::Catalog;
use lumenark_core::DevelopImportSummary;
use lumenark_core::ImageRef;
use lumenark_core::ImportJobId;
use lumenark_services::{
    FailedFile, ImportJobState, ImportProgress, ImportReport, ImportScan, StoredImportJob,
};
use serde::{Deserialize, Serialize};

use crate::app::LumenarkApp;
use crate::import::history::ImportHistory;
use crate::import::view::ImportView;
use crate::tasks::{TaskError, TaskResult};

pub mod duplicates;
pub mod history;
pub mod presets;
pub mod similar;
pub mod view;
pub mod watch;

/// Seconds between updates of the grid while photos are imported.
const REFRESH_SECONDS: f64 = 3.0;

/// Choices that are suggested for the next import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportSettings {
    pub include_subfolders: bool,
    /// Copy files to `destination` instead of leaving them where they are.
    pub copies_files: bool,
    pub destination: String,
    pub by_date: bool,
    pub removes_source: bool,
    /// Hide photos that the library has already.
    pub only_new: bool,
    /// Make JPEG files a part of the RAW photo with the same name.
    pub combines_pairs: bool,
    /// Offer videos as well.
    pub includes_videos: bool,
    /// Compare how photos look with those of the library.
    pub finds_similar: bool,
}

impl Default for ImportSettings {
    fn default() -> Self {
        Self {
            include_subfolders: true,
            copies_files: false,
            destination: String::new(),
            by_date: false,
            removes_source: false,
            only_new: false,
            combines_pairs: true,
            includes_videos: true,
            finds_similar: false,
        }
    }
}

/// State of importing photos.
#[derive(Default)]
pub(crate) struct Import {
    /// Open while the user chooses photos.
    pub view: Option<ImportView>,
    running: Option<Running>,
    /// Result of an import with its summary, if it has something the user should know.
    report: Option<(String, ImportReport)>,
    pub history: ImportHistory,
}

struct Running {
    progress: Arc<ImportProgress>,
    /// When the grid was updated, and how many files were done.
    last_refresh: (f64, usize),
}

impl Import {
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Whether the user chooses photos for an import.
    pub fn is_choosing(&self) -> bool {
        self.view.is_some()
    }

    pub fn show_report(&mut self, summary: String, report: ImportReport) {
        self.report = Some((summary, report));
    }

    /// Prepare for the end of the app. Imported photos stay, and the rest can be imported later.
    pub fn interrupt(&mut self) {
        if let Some(view) = self.view.take() {
            view.close();
        }
        if let Some(running) = &self.running {
            running.progress.interrupt();
        }
    }
}

impl LumenarkApp {
    /// Show the progress of an import that starts now.
    fn begin_import(&mut self, ctx: &egui::Context, id: ImportJobId) -> Arc<ImportProgress> {
        let progress = Arc::new(ImportProgress::default());
        self.import.running = Some(Running {
            progress: Arc::clone(&progress),
            last_refresh: (ctx.input(|i| i.time), 0),
        });
        self.import.history.start(id);
        self.show_status("Importing photos…");
        progress
    }

    /// Continue an import that is recorded.
    pub(crate) fn continue_import(&mut self, ctx: &egui::Context, id: ImportJobId) {
        if !self.import.is_running() {
            self.run_import_job(ctx, id, None);
        }
    }

    /// Run an import that is recorded on another thread, once the source is not in use any more.
    pub(crate) fn run_import_job(
        &mut self,
        ctx: &egui::Context,
        id: ImportJobId,
        scan: Option<ImportScan>,
    ) {
        let (Some(catalog), Some(store)) = (&self.catalog, self.import_jobs()) else {
            return;
        };
        let catalog = catalog.path().to_path_buf();
        let progress = self.begin_import(ctx, id);
        let work = move || {
            if let Some(scan) = scan {
                scan.stop();
            }
            let run = store.start(&Catalog::open(&catalog)?, id)?;
            run.run(&progress).map(Box::new)
        };
        self.tasks.run(ctx, work, TaskResult::ImportStopped);
    }

    /// Render the progress in the status bar.
    pub(crate) fn ui_import_progress(&mut self, ui: &mut egui::Ui) {
        let Some(running) = &mut self.import.running else {
            return;
        };
        let (done, total) = running.progress.files();
        if running.progress.is_cancelled() {
            ui.label("Stopping…");
        } else if ui.small_button("Stop import").clicked() {
            running.progress.cancel();
        }
        let bar = egui::ProgressBar::new(done as f32 / total.max(1) as f32)
            .desired_width(160.0)
            .text(format!("{done} of {total}"));
        ui.add(bar);

        let now = ui.input(|i| i.time);
        let (last_time, last_done) = running.last_refresh;
        if done != last_done && now - last_time > REFRESH_SECONDS {
            running.last_refresh = (now, done);
            self.library.is_outdated = true;
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }

    pub(crate) fn finish_import_job(
        &mut self,
        ctx: &egui::Context,
        result: Result<Box<StoredImportJob>, TaskError>,
    ) {
        self.show_imported(ctx);
        match result {
            Ok(job) => {
                self.show_import_result(job_summary(&job), job.report());
                if let Some(problem) = &job.problem {
                    self.show_error(
                        state_text(job.state),
                        &std::io::Error::other(problem.clone()),
                    );
                }
            }
            Err(e) => {
                self.show_error("The import is not finished", e.as_ref());
                self.show_import_problem(e.to_string());
            }
        }
    }

    /// Show the photos that an import has added.
    fn show_imported(&mut self, ctx: &egui::Context) {
        self.import.running = None;
        self.import.history.finish();
        self.reopen_replaced(ctx);
        self.refresh_catalog_info();
        self.library.thumbnails.invalidate_all();
        self.missing_files.check();
    }

    fn show_import_result(&mut self, summary: String, report: ImportReport) {
        let is_complete = report.failed.is_empty()
            && report.not_removed.is_empty()
            && report.failed_sidecars.is_empty()
            && report.comment_issues.is_empty()
            && report.foreign_edits.is_empty()
            && report.develop.iter().all(|result| result.issues.is_empty());
        self.import.report = (!is_complete).then(|| (summary.clone(), report));
        self.show_status(summary);
    }

    /// Open the photo again if it was open before its file was replaced.
    fn reopen_replaced(&mut self, ctx: &egui::Context) {
        let (Some(session), Some(catalog)) = (&self.session, &self.catalog) else {
            return;
        };
        let open = session.image_ref();
        let (id, path) = (open.id, open.path.clone());
        let is_replaced = |(image, _): &(ImageRef, _)| image.path != path;
        if catalog.get_image(id).is_ok_and(|image| is_replaced(&image)) {
            self.reopen_found(ctx, &[id]);
        }
    }

    /// List the files that had problems.
    pub(crate) fn ui_import_report(&mut self, ctx: &egui::Context) {
        let Some((summary, report)) = &self.import.report else {
            return;
        };
        let mut is_open = true;
        egui::Window::new("Import report")
            .open(&mut is_open)
            .collapsible(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                ui.label(summary);
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        ui_files(ui, "Not imported", &report.failed);
                        let title = "Imported, but still on the camera or card";
                        ui_files(ui, title, &report.not_removed);
                        let title = "Imported without their XMP sidecar";
                        ui_files(ui, title, &report.failed_sidecars);
                        let title = "Imported without comments (standard metadata was kept)";
                        ui_files(ui, title, &report.comment_issues);
                        ui_foreign_edits(ui, &report.foreign_edits);
                        ui_develop_reports(ui, &report.develop);
                    });
            });
        if !is_open {
            self.import.report = None;
        }
    }
}

pub(crate) fn ui_files(ui: &mut egui::Ui, title: &str, files: &[FailedFile]) {
    if files.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.strong(title);
    for file in files {
        ui.label(file.path.display().to_string());
        ui.weak(&file.reason);
    }
}

fn ui_foreign_edits(ui: &mut egui::Ui, edits: &BTreeMap<String, usize>) {
    if edits.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.strong("Edits of other applications were found");
    ui.weak("Supported global fields are imported when possible. Foreign XMP stays in the files.");
    for (name, count) in edits {
        let plural = if *count == 1 { "" } else { "s" };
        ui.label(format!("{name}: {count} photo{plural}"));
    }
}

fn ui_develop_reports(ui: &mut egui::Ui, reports: &[DevelopImportSummary]) {
    if reports.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.strong("Foreign develop compatibility");
    for result in reports {
        let provenance = &result.provenance;
        let process =
            provenance
                .process_version
                .as_deref()
                .unwrap_or(if provenance.assumed_process_2012 {
                    "assumed Process 2012"
                } else {
                    "unknown"
                });
        ui.label(format!(
            "{} — {} (mapping v{}, process {process})",
            result.image_id,
            provenance.source.name(),
            provenance.mapping_version
        ));
        ui.weak(format!(
            "{} mapped, {} changed; {}",
            result.mapped,
            result.changed,
            if result.applied {
                "applied"
            } else {
                "not applied"
            }
        ));
        for issue in &result.issues {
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
}

fn state_text(state: ImportJobState) -> &'static str {
    match state {
        ImportJobState::Pending => "Import not started",
        ImportJobState::Running => "Import running",
        ImportJobState::Interrupted => "Import interrupted",
        ImportJobState::Completed => "Import finished",
        ImportJobState::Failed => "Import failed",
        ImportJobState::Cancelled => "Import stopped",
    }
}

/// What a recorded import did, in all attempts together.
pub(crate) fn job_summary(job: &StoredImportJob) -> String {
    let mut text = summary_of(state_text(job.state), &job.report());
    let (done, total) = job.progress();
    if done < total {
        text += &format!(", {} left", total - done);
    }
    text
}

fn summary_of(start: &str, report: &ImportReport) -> String {
    let mut parts = vec![format!("{} added", report.added)];
    for (count, text) in [
        (report.combined, "JPEG combined with RAW"),
        (report.duplicates, "already in the library"),
        (report.found_again, "found again"),
        (report.replaced, "replaced"),
        (report.with_sidecar, "with an XMP sidecar"),
        (report.unsupported, "in other formats skipped"),
        (report.failed.len(), "failed"),
        (report.not_removed.len(), "not removed from the source"),
    ] {
        if count > 0 {
            parts.push(format!("{count} {text}"));
        }
    }
    let developed = report
        .develop
        .iter()
        .filter(|result| result.applied)
        .count();
    if developed > 0 {
        parts.push(format!("{developed} with foreign develop mappings"));
    }
    format!("{start}: {}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_summary() {
        let mut report = ImportReport {
            added: 3,
            ..Default::default()
        };
        let text = summary_of(state_text(ImportJobState::Completed), &report);
        assert_eq!(text, "Import finished: 3 added");
        report.duplicates = 2;
        let text = summary_of(state_text(ImportJobState::Cancelled), &report);
        assert_eq!(text, "Import stopped: 3 added, 2 already in the library");
    }
}
