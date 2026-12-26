//! Thumbnails on the graphics card, loaded when they are needed.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui;
use image::RgbaImage;
use lumenark_core::{ImageId, MissingCodec};
use lumenark_image::ImageError;
use lumenark_services::{ServiceError, Thumbnails};

use crate::app::LumenarkApp;
use crate::tasks::{TaskError, TaskResult};

/// How many thumbnails are created at the same time. Each needs memory for a
/// complete photo.
const MAX_RUNNING: usize = 3;
/// How many thumbnails are kept, which is more than fit on a screen.
const MAX_KEPT: usize = 600;

/// Why a photo has no thumbnail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThumbnailFailure {
    /// A codec that the photo needs is not installed, with guidance for the user.
    MissingCodec(MissingCodec),
    /// Any other reason.
    Failed,
}

/// What the background task found out about a photo.
pub struct LoadedThumbnail {
    /// The small picture, or why there is none.
    pub result: Result<RgbaImage, ThumbnailFailure>,
    pub is_missing: bool,
}

#[derive(Default)]
struct Entry {
    texture: Option<egui::TextureHandle>,
    /// Whether the thumbnail was requested since the last change of the photo.
    is_current: bool,
    /// Why there is no thumbnail, if creating it failed.
    failure: Option<ThumbnailFailure>,
    /// When it was last shown.
    last_use: u64,
}

pub struct ThumbnailTextures {
    storage: Thumbnails,
    entries: HashMap<ImageId, Entry>,
    running: usize,
    frame: u64,
}

impl ThumbnailTextures {
    pub fn new(storage: Thumbnails) -> Self {
        Self {
            storage,
            entries: HashMap::new(),
            running: 0,
            frame: 0,
        }
    }

    pub fn get(&self, id: ImageId) -> Option<&egui::TextureHandle> {
        self.entries.get(&id)?.texture.as_ref()
    }

    /// Why there is no thumbnail, if creating it failed.
    pub fn failure(&self, id: ImageId) -> Option<&ThumbnailFailure> {
        self.entries.get(&id)?.failure.as_ref()
    }

    /// Whether there is no thumbnail because creating it failed.
    pub fn has_failed(&self, id: ImageId) -> bool {
        self.failure(id).is_some()
    }

    /// Whether any thumbnail worker is still running.
    pub fn is_running(&self) -> bool {
        self.running > 0
    }

    /// Forget photos that are not in the library any more.
    pub fn remove(&mut self, ids: &[ImageId]) {
        self.storage.remove(ids);
        for id in ids {
            self.entries.remove(id);
        }
    }

    /// Load the thumbnail again. The old one is shown until then.
    pub fn invalidate(&mut self, id: ImageId) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.is_current = false;
        }
    }

    /// Load all thumbnails again, for example because files were found again.
    pub fn invalidate_all(&mut self) {
        for entry in self.entries.values_mut() {
            entry.is_current = false;
        }
    }

    pub fn finish(
        &mut self,
        ctx: &egui::Context,
        id: ImageId,
        result: Result<LoadedThumbnail, TaskError>,
    ) -> Result<(), TaskError> {
        self.running -= 1;
        // A removed or evicted photo must not be reinserted by an old result.
        let Some(entry) = self.entries.get_mut(&id) else {
            return Ok(());
        };
        let loaded = match result {
            Ok(loaded) => loaded,
            Err(e) => {
                entry.failure = Some(ThumbnailFailure::Failed);
                return Err(e);
            }
        };
        match loaded.result {
            Ok(image) => {
                entry.failure = None;
                let size = [image.width() as usize, image.height() as usize];
                let pixels = egui::ColorImage::from_rgba_unmultiplied(size, &image);
                let options = egui::TextureOptions::LINEAR;
                entry.texture = Some(ctx.load_texture("thumbnail", pixels, options));
            }
            Err(failure) => {
                // A stale photo must not stay visible next to the missing-codec sign.
                if matches!(failure, ThumbnailFailure::MissingCodec(_)) {
                    entry.texture = None;
                }
                entry.failure = Some(failure);
            }
        }
        Ok(())
    }

    /// Forget the thumbnails that were not shown for the longest time.
    fn limit(&mut self) {
        if self.entries.len() <= MAX_KEPT {
            return;
        }
        let mut uses: Vec<_> = self.entries.values().map(|entry| entry.last_use).collect();
        uses.sort_unstable();
        let oldest = uses[uses.len() - MAX_KEPT / 2];
        let frame = self.frame;
        self.entries
            .retain(|_, entry| entry.last_use >= oldest || entry.last_use == frame);
    }
}

impl LumenarkApp {
    /// Load missing thumbnails for photos that are visible now.
    pub(crate) fn request_thumbnails(&mut self, ctx: &egui::Context, visible: &[ImageId]) {
        let Some(catalog) = &self.catalog else { return };
        let thumbnails = &mut self.library.thumbnails;
        thumbnails.frame += 1;
        for &id in visible {
            let entry = thumbnails.entries.entry(id).or_default();
            entry.last_use = thumbnails.frame;
            if entry.is_current || thumbnails.running >= MAX_RUNNING {
                continue;
            }
            entry.is_current = true;
            let Ok((image, graph)) = catalog.get_image(id) else {
                entry.failure = Some(ThumbnailFailure::Failed);
                continue;
            };
            thumbnails.running += 1;
            let storage = thumbnails.storage.clone();
            let renderer = Arc::clone(&self.renderer);
            let work = move || {
                if image.format.is_video() {
                    return Ok(LoadedThumbnail {
                        result: Err(ThumbnailFailure::Failed),
                        is_missing: !image.path.exists(),
                    });
                }
                let is_missing = !image.path.exists();
                let result = match storage.load(&renderer, &image, &graph) {
                    Ok(image) => Ok(renderer.display().convert_srgb(image)),
                    Err(e @ ServiceError::Image(ImageError::LensCorrection)) => {
                        return Err(e);
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "No thumbnail");
                        Err(match e.missing_codec() {
                            Some(missing) => ThumbnailFailure::MissingCodec(missing.clone()),
                            None => ThumbnailFailure::Failed,
                        })
                    }
                };
                Ok(LoadedThumbnail { result, is_missing })
            };
            self.tasks
                .run(ctx, work, move |result| TaskResult::Thumbnail {
                    id,
                    result,
                });
        }
        thumbnails.limit();
    }
}

#[cfg(test)]
mod tests {
    use lumenark_core::{CodecOperation, ImageFormat};

    use super::*;

    fn missing_codec() -> MissingCodec {
        MissingCodec::new(
            ImageFormat::Webp,
            CodecOperation::Open,
            "libwebp",
            "Install the WebP library and restart the app",
        )
    }

    fn textures(dir: &tempfile::TempDir) -> ThumbnailTextures {
        ThumbnailTextures::new(Thumbnails::new(dir.path().join("cache")))
    }

    fn textured_entry(textures: &mut ThumbnailTextures, id: ImageId) {
        let pixels = egui::ColorImage::filled([2, 2], egui::Color32::WHITE);
        let texture = egui::Context::default().load_texture(
            "thumbnail",
            pixels,
            egui::TextureOptions::LINEAR,
        );
        textures.entries.insert(
            id,
            Entry {
                texture: Some(texture),
                ..Entry::default()
            },
        );
        textures.running = 1;
    }

    #[test]
    fn removed_thumbnail_result_is_not_reinserted() {
        let dir = tempfile::tempdir().unwrap();
        let mut textures = textures(&dir);
        let id = ImageId::new();
        textures.entries.insert(id, Entry::default());
        textures.running = 1;
        textures.remove(&[id]);
        textures
            .finish(
                &egui::Context::default(),
                id,
                Ok(LoadedThumbnail {
                    result: Err(ThumbnailFailure::Failed),
                    is_missing: false,
                }),
            )
            .unwrap();
        assert!(!textures.entries.contains_key(&id));
        assert_eq!(textures.running, 0);
    }

    #[test]
    fn lens_error_is_returned_and_marks_the_entry_as_failed() {
        let dir = tempfile::tempdir().unwrap();
        let mut textures = textures(&dir);
        let id = ImageId::new();
        textures.entries.insert(id, Entry::default());
        textures.running = 1;
        let error = Box::new(ServiceError::Image(ImageError::LensCorrection)) as TaskError;

        let result = textures.finish(&egui::Context::default(), id, Err(error));
        assert!(result.is_err());
        assert_eq!(
            textures.entries[&id].failure,
            Some(ThumbnailFailure::Failed)
        );
        assert_eq!(textures.running, 0);
    }

    #[test]
    fn missing_codec_clears_a_stale_texture() {
        let dir = tempfile::tempdir().unwrap();
        let mut textures = textures(&dir);
        let id = ImageId::new();
        textured_entry(&mut textures, id);
        let missing = missing_codec();

        textures
            .finish(
                &egui::Context::default(),
                id,
                Ok(LoadedThumbnail {
                    result: Err(ThumbnailFailure::MissingCodec(missing.clone())),
                    is_missing: false,
                }),
            )
            .unwrap();

        assert!(textures.get(id).is_none(), "the stale photo stays visible");
        assert_eq!(
            textures.failure(id),
            Some(&ThumbnailFailure::MissingCodec(missing))
        );
        assert!(textures.has_failed(id));
    }

    #[test]
    fn other_failures_keep_the_existing_treatment() {
        let dir = tempfile::tempdir().unwrap();
        let mut textures = textures(&dir);
        let id = ImageId::new();
        textured_entry(&mut textures, id);

        textures
            .finish(
                &egui::Context::default(),
                id,
                Ok(LoadedThumbnail {
                    result: Err(ThumbnailFailure::Failed),
                    is_missing: false,
                }),
            )
            .unwrap();

        // Like before, only the missing-codec state clears the old texture.
        assert!(textures.get(id).is_some());
        assert_eq!(textures.failure(id), Some(&ThumbnailFailure::Failed));
    }

    #[test]
    fn loaded_thumbnail_clears_the_failure() {
        let dir = tempfile::tempdir().unwrap();
        let mut textures = textures(&dir);
        let id = ImageId::new();
        textures.entries.insert(
            id,
            Entry {
                failure: Some(ThumbnailFailure::MissingCodec(missing_codec())),
                ..Entry::default()
            },
        );
        textures.running = 1;
        let image = RgbaImage::from_pixel(3, 2, image::Rgba([255; 4]));

        textures
            .finish(
                &egui::Context::default(),
                id,
                Ok(LoadedThumbnail {
                    result: Ok(image),
                    is_missing: false,
                }),
            )
            .unwrap();

        assert!(textures.get(id).is_some());
        assert_eq!(textures.failure(id), None);
        assert!(!textures.has_failed(id));
    }
}
