//! Work on background threads (ADR-006), so that the window stays responsive.
//!
//! Results come back through a channel that the app reads in every frame.

use std::collections::HashSet;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;
use image::RgbaImage;
use lumenark_ai::ProviderConfig;
use lumenark_core::{CreativeLook, Geometry, ImageId, MaskShape};
use lumenark_services::{
    BackupFile, BatchExportReport, CheckedLensProfiles, CheckedLook, FileSearchReport, FoundPeople,
    FoundRepairs, ImportSource, LoadedImportJobs, LoadedPhoto, PlacedLayers, Plugin,
    RepairCopyReport, RestoreReport, SavedSidecars, ServiceError, SidecarReport, StoredImportJob,
    TemplateReport,
};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use crate::develop::area_tools::SubjectTarget;
use crate::develop::edit_presets::PendingEdits;
use crate::library::similar_photos::SimilarSearch;
use crate::thumbnail_textures::LoadedThumbnail;

/// Why a task has no result: it failed, or it ended because of a bug.
pub type TaskError = Box<dyn Error + Send + Sync>;

/// The result of a background task.
pub enum TaskResult {
    /// A photo is ready to be shown, or could not be opened.
    Loaded(Result<Box<LoadedPhoto>, TaskError>),
    /// A photo that the user could open next.
    ReadAhead {
        path: PathBuf,
        result: Result<Box<LoadedPhoto>, TaskError>,
    },
    /// A video is shown in another program, or could not be opened.
    VideoOpened(Result<(), TaskError>),
    /// A photo for the compare view's right side is ready.
    CompareLoaded {
        id: ImageId,
        result: Result<Box<LoadedPhoto>, TaskError>,
    },
    Exported(Result<BatchExportReport, TaskError>),
    /// An import that is recorded has ended, for any reason.
    ImportStopped(Result<Box<StoredImportJob>, TaskError>),
    /// The recorded imports.
    ImportJobs(Result<LoadedImportJobs, TaskError>),
    /// Photos without a file.
    FilesChecked(Result<HashSet<ImageId>, TaskError>),
    /// Missing files that were found again.
    FilesFound(Result<FileSearchReport, TaskError>),
    /// Similar photos of the library.
    SimilarFound(Result<SimilarSearch, TaskError>),
    /// A new backup of the catalog.
    BackedUp(Result<BackupFile, TaskError>),
    BackupList(Result<Vec<BackupFile>, TaskError>),
    /// The catalog was replaced with a backup.
    Restored(Result<RestoreReport, TaskError>),
    /// How many photos of older versions have a description now.
    DescriptionsRead(Result<usize, TaskError>),
    SidecarsWritten(Result<SidecarReport, TaskError>),
    /// Sidecars that the user asked for.
    SidecarsSaved(Result<SavedSidecars, TaskError>),
    /// Connected cameras and memory cards.
    Devices(Result<Vec<ImportSource>, TaskError>),
    /// The people in a photo.
    People {
        image: ImageId,
        result: Result<Arc<FoundPeople>, TaskError>,
    },
    /// A subject in the open photo, or why there is none.
    Subject {
        target: SubjectTarget,
        result: Result<MaskShape, TaskError>,
    },
    /// The sky in the open photo, or why there is none.
    Sky {
        target: SubjectTarget,
        result: Result<MaskShape, TaskError>,
    },
    /// A new angle and perspective for the open photo.
    Upright {
        id: ImageId,
        result: Result<Geometry, TaskError>,
    },
    /// Repairs for the open photo.
    Repairs {
        id: ImageId,
        result: Result<FoundRepairs, TaskError>,
    },
    /// Repairs for photos of the library.
    RepairsCopied(Result<RepairCopyReport, TaskError>),
    /// Layers of a template for the open photo.
    TemplatePlaced {
        id: ImageId,
        result: Result<PlacedLayers, TaskError>,
    },
    /// Layers of a template for photos of the library.
    TemplatesPlaced(Result<TemplateReport, TaskError>),
    Thumbnail {
        id: ImageId,
        result: Result<LoadedThumbnail, TaskError>,
    },
    /// A plugin that the user wants to install, and that works.
    PluginChecked(Result<Box<Plugin>, TaskError>),
    /// Pictures of the open photo with different looks.
    LooksRendered(Result<Vec<(CreativeLook, RgbaImage)>, TaskError>),
    /// A look or camera profile that the user wants to import, and that works.
    LookChecked(Result<Box<CheckedLook>, TaskError>),
    /// A lens-profile XML file that the user wants to import, and that works.
    LensProfilesChecked(Result<Box<CheckedLensProfiles>, TaskError>),
    /// Photos that can use a camera profile that they are about to get.
    ProfileChecked {
        pending: Box<PendingEdits>,
        fitting: Result<HashSet<ImageId>, TaskError>,
    },
    /// Whether an AI provider with this configuration can be used, and a message about it.
    AiChecked {
        config: ProviderConfig,
        result: Result<(bool, String), TaskError>,
    },
    /// AI auto-tagging result for one photo.
    AiTagged {
        id: ImageId,
        result: Result<Vec<String>, TaskError>,
    },
}

/// Runs tasks and collects their results.
///
/// Dropping it waits for running tasks, so that no export is cut off.
pub struct Tasks {
    runtime: Runtime,
    sender: mpsc::UnboundedSender<TaskResult>,
    receiver: mpsc::UnboundedReceiver<TaskResult>,
    running: usize,
}

impl Tasks {
    pub fn new() -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            // It only waits. The work runs on separate threads for blocking tasks.
            .worker_threads(1)
            // AI providers use the network and time limits.
            .enable_all()
            .build()?;
        let (sender, receiver) = mpsc::unbounded_channel();
        Ok(Self {
            runtime,
            sender,
            receiver,
            running: 0,
        })
    }

    /// Run `work` on another thread. `ctx` shows a new frame when it is done.
    pub fn run<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> Result<T, ServiceError> + Send + 'static,
        to_result: impl FnOnce(Result<T, TaskError>) -> TaskResult + Send + 'static,
    ) {
        self.running += 1;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        let work = self.runtime.spawn_blocking(work);
        self.runtime.spawn(async move {
            // Also reports a panic. Otherwise the app would wait forever.
            let result = match work.await {
                Ok(result) => result.map_err(TaskError::from),
                Err(e) => Err(e.into()),
            };
            // Fails only if the app is closing.
            let _ = sender.send(to_result(result));
            ctx.request_repaint();
        });
    }

    /// Run async `work` on the tokio runtime. For AI providers and other
    /// async operations. `ctx` shows a new frame when it is done.
    pub fn run_async<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        work: impl std::future::Future<Output = Result<T, TaskError>> + Send + 'static,
        to_result: impl FnOnce(Result<T, TaskError>) -> TaskResult + Send + 'static,
    ) {
        self.running += 1;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        let work = self.runtime.spawn(work);
        self.runtime.spawn(async move {
            // Also reports a panic, like `run`.
            let result = work.await.unwrap_or_else(|e| Err(e.into()));
            // Fails only if the app is closing.
            let _ = sender.send(to_result(result));
            ctx.request_repaint();
        });
    }

    /// The next finished task, if there is one.
    pub fn next_result(&mut self) -> Option<TaskResult> {
        let result = self.receiver.try_recv().ok()?;
        self.running -= 1;
        Some(result)
    }

    pub fn is_busy(&self) -> bool {
        self.running > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result_of(
        work: impl FnOnce() -> Result<BatchExportReport, ServiceError> + Send + 'static,
    ) -> Result<BatchExportReport, TaskError> {
        let mut tasks = Tasks::new().unwrap();
        tasks.run(&egui::Context::default(), work, TaskResult::Exported);
        assert!(tasks.is_busy());
        let result = tasks.receiver.blocking_recv().unwrap();
        match result {
            TaskResult::Exported(result) => result,
            _ => panic!("wrong kind of result"),
        }
    }

    #[test]
    fn test_results_and_errors_are_delivered() {
        let report = BatchExportReport {
            remaining: 3,
            ..Default::default()
        };
        assert_eq!(result_of(|| Ok(report)).unwrap().remaining, 3);
        let error = result_of(|| Err(ServiceError::NothingToGroup)).unwrap_err();
        assert_eq!(error.to_string(), "No layers to group");
    }

    #[test]
    fn test_a_panic_is_reported_as_error() {
        assert!(result_of(|| panic!("bug")).is_err());
    }

    #[test]
    fn test_async_work_can_use_the_network() {
        let mut tasks = Tasks::new().unwrap();
        let mut run = |has_bug: bool| {
            let work = async move {
                let time = std::time::Duration::from_secs(5);
                let server = tokio::net::TcpListener::bind("127.0.0.1:0");
                let server = tokio::time::timeout(time, server).await??;
                assert!(!has_bug);
                Ok(vec![server.local_addr()?.ip().to_string()])
            };
            let id = ImageId::new();
            let to_result = move |result| TaskResult::AiTagged { id, result };
            tasks.run_async(&egui::Context::default(), work, to_result);
            match tasks.receiver.blocking_recv().unwrap() {
                TaskResult::AiTagged { result, .. } => result,
                _ => panic!("wrong kind of result"),
            }
        };
        assert_eq!(run(false).unwrap(), ["127.0.0.1"]);
        assert!(run(true).is_err());
    }

    #[test]
    fn test_waits_for_running_tasks() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut tasks = Tasks::new().unwrap();
        let (started, has_started) = std::sync::mpsc::channel();
        let work = move || {
            started.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(100));
            sender.send(()).unwrap();
            Ok(BatchExportReport::default())
        };
        tasks.run(&egui::Context::default(), work, TaskResult::Exported);
        has_started.recv().unwrap();
        drop(tasks);
        assert!(receiver.try_recv().is_ok());
    }
}
