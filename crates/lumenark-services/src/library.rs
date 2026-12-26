//! The photo library: which photos are shown, and how they are organized.
//!
//! [`Library`] is here, with ratings, flags, and descriptions. More of what it does is in [`contents`],
//! [`folders`], and [`keywords`], and [`changes`] is about undoing it. Other modules work with many
//! photos at once, such as [`pairs`] of RAW and JPEG files, [`similar_photos`], and
//! [`missing_files`]. Ratings and other metadata in files are in [`crate::metadata`], and adding
//! photos in [`crate::import`].

use std::collections::{HashMap, HashSet};

use chrono::Datelike;
use lumenark_catalog::{Catalog, KeptGroup, LibraryChange, PhotoValue};
use lumenark_core::{
    ColorLabel, Description, DescriptionTemplate, DescriptionText, Flag, Folder, FolderId, ImageId,
    ImageRef, Keyword, KeywordId, MAX_RATING,
};

use crate::error::ServiceError;
use crate::library::steps::{Steps, description_changes};

mod capture_time;
mod changes;
mod comments;
mod contents;
mod folders;
mod keywords;
mod missing_files;
pub(crate) mod pairs;
mod perceptual_hashes;
mod query;
pub(crate) mod similar_photos;
mod steps;
#[cfg(test)]
mod tests;
mod trash;

pub use capture_time::{NewTime, TimeChange};
pub use comments::{
    add_comment, comment_projection, delete_comment, delete_comment_at_revision, edit_comment,
    edit_comment_at_revision, list_comments,
};
pub use keywords::KeywordPathOutcome;
pub use missing_files::{FileSearch, FileSearchReport, find_missing_files, missing_photos};
pub use pairs::{
    Pair, PairChoice, Pairs, SeparateReport, combine_pairs, find_pairs, separate_pairs,
};
pub use perceptual_hashes::{PerceptualHashReport, calculate_perceptual_hashes};
pub use query::parse_library_query;
pub use similar_photos::{
    FoundSimilar, SimilarGroup, SimilarNewPhoto, SimilarPhoto, find_similar_photos,
};
pub use steps::UndoneStep;
pub use trash::{SystemTrash, TrashFailure, TrashMover, TrashReport};

/// Everything in the catalog except for edits, kept in memory to show it quickly.
///
/// Changes are written to the catalog first. If that fails, nothing changes.
#[derive(Default)]
pub struct Library {
    /// The latest photos first.
    images: Vec<ImageRef>,
    positions: HashMap<ImageId, usize>,
    folders: Vec<Folder>,
    contents: HashMap<FolderId, HashSet<ImageId>>,
    keywords: Vec<Keyword>,
    keyword_contents: HashMap<KeywordId, HashSet<ImageId>>,
    steps: Steps,
}

impl Library {
    pub fn load(catalog: &Catalog) -> Result<Self, ServiceError> {
        // An import may add photos at the same time.
        catalog.read_consistently(Self::read)
    }

    fn read(catalog: &Catalog) -> Result<Self, ServiceError> {
        let mut library = Self {
            images: catalog.list_images()?,
            positions: HashMap::new(),
            folders: catalog.folders()?,
            contents: catalog.folder_contents()?,
            keywords: catalog.keywords()?,
            keyword_contents: catalog.keyword_contents()?,
            steps: Steps::default(),
        };
        library.sort();
        Ok(library)
    }

    /// Put the latest photos first.
    pub(crate) fn sort(&mut self) {
        self.images.sort_by(|a, b| {
            let time = |image: &ImageRef| {
                image
                    .captured_at
                    .unwrap_or_else(|| image.imported_at.naive_utc())
            };
            time(b)
                .cmp(&time(a))
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.variant.cmp(&b.variant))
        });
        let positions = self.images.iter().enumerate();
        self.positions = positions.map(|(i, image)| (image.id, i)).collect();
    }

    /// All photos, the latest first.
    pub(crate) fn images(&self) -> &[ImageRef] {
        &self.images
    }

    /// Add a step that can be undone.
    pub(crate) fn record(
        &mut self,
        catalog: &Catalog,
        name: &'static str,
        changes: Vec<LibraryChange>,
    ) {
        self.steps.record(catalog, name, changes, false);
    }

    /// Read everything again. What can be undone stays, so this must be the same catalog.
    pub fn reload(&mut self, catalog: &Catalog) -> Result<(), ServiceError> {
        let library = Self::load(catalog)?;
        let steps = std::mem::take(&mut self.steps);
        *self = Self { steps, ..library };
        Ok(())
    }

    /// What [`Self::undo`] would undo, for example "Rating".
    pub fn name_of_undo(&self) -> Option<&'static str> {
        self.steps.name_of_undo()
    }

    /// What [`Self::redo`] would redo.
    pub fn name_of_redo(&self) -> Option<&'static str> {
        self.steps.name_of_redo()
    }

    /// Clear undo and redo after a filesystem operation that bypasses the catalog's
    /// removal journal.
    pub(crate) fn clear_undo(&mut self, catalog: &Catalog) {
        self.steps.clear(catalog);
    }

    /// Undo the last change of photos. Returns `None` if there is none.
    pub fn undo(&mut self, catalog: &Catalog) -> Result<Option<UndoneStep>, ServiceError> {
        let step = self.steps.undo(catalog)?;
        self.read_changes(catalog, step)
    }

    /// Redo the change that was undone last. Returns `None` if there is none.
    pub fn redo(&mut self, catalog: &Catalog) -> Result<Option<UndoneStep>, ServiceError> {
        let step = self.steps.redo(catalog)?;
        self.read_changes(catalog, step)
    }

    pub fn image(&self, id: ImageId) -> Option<&ImageRef> {
        self.images.get(*self.positions.get(&id)?)
    }

    /// All virtual folders, sorted by name.
    pub fn folders(&self) -> &[Folder] {
        &self.folders
    }

    /// All keywords, sorted by name.
    pub fn keywords(&self) -> &[Keyword] {
        &self.keywords
    }

    /// Remove photos from the library with their edits, ratings, and keywords. Their
    /// files stay on disk. This can be undone.
    pub fn remove_photos(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
    ) -> Result<(), ServiceError> {
        catalog.remove_images(ids)?;
        let changes = vec![LibraryChange::Removed(ids.to_vec())];
        self.steps
            .record(catalog, "Removing from the library", changes, false);
        self.reload(catalog)
    }

    /// Do what the user decided about similar photos, as one step that can be undone. The files stay
    /// on disk.
    ///
    /// Each of `replaced` has the photo that stays, and the one whose file it uses from now on. That
    /// one is removed. `removed` are photos that are removed without replacing another one. Virtual
    /// copies share the file, so they are included. Photos in `kept` all stay, and are not found
    /// together again. Returns all removed entries.
    pub fn resolve_similar(
        &mut self,
        catalog: &Catalog,
        replaced: &[(ImageId, ImageId)],
        removed: &[ImageId],
        kept: &[KeptGroup],
    ) -> Result<Vec<ImageId>, ServiceError> {
        let mut files = Vec::new();
        for (photo, other) in replaced {
            let [photo, other] = [catalog.image(*photo)?, catalog.image(*other)?];
            if !can_use_file_of(&photo, &other) {
                return Err(ServiceError::DifferentKind(photo.path));
            }
            files.push((photo.path, other.path));
        }
        let removed = self.with_copies(removed);
        let changes = catalog.resolve_similar(&files, &removed, kept)?;
        let gone = changes.iter().filter_map(|change| match change {
            LibraryChange::Removed(ids) => Some(ids),
            _ => None,
        });
        let gone = gone.flatten().copied().collect();
        self.steps
            .record(catalog, "Deciding about similar photos", changes, false);
        self.reload(catalog)?;
        Ok(gone)
    }

    /// These photos and all others with the same files.
    pub fn with_copies(&self, ids: &[ImageId]) -> Vec<ImageId> {
        let images = ids.iter().filter_map(|id| self.image(*id));
        let paths: HashSet<_> = images.map(|image| &image.path).collect();
        let images = self.images.iter();
        let copies = images.filter(|image| paths.contains(&image.path));
        copies.map(|image| image.id).collect()
    }

    pub fn set_rating(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        rating: u8,
    ) -> Result<(), ServiceError> {
        self.set_rating_detailed(catalog, ids, rating).map(|_| ())
    }

    /// Set ratings and return whether the catalog actually changed.
    pub fn set_rating_detailed(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        rating: u8,
    ) -> Result<bool, ServiceError> {
        let rating = rating.min(MAX_RATING);
        let value = |image: &ImageRef| PhotoValue::Rating(image.rating);
        let changes = self.value_changes(ids, value, &PhotoValue::Rating(rating));
        if changes.is_empty() {
            return Ok(false);
        }
        catalog.set_rating(ids, rating)?;
        self.update(ids, |image| image.rating = rating);
        self.steps.record(catalog, "Rating", changes, false);
        Ok(true)
    }

    pub fn set_label(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        label: Option<ColorLabel>,
    ) -> Result<(), ServiceError> {
        self.set_label_detailed(catalog, ids, label).map(|_| ())
    }

    /// Set labels and return whether the catalog actually changed.
    pub fn set_label_detailed(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        label: Option<ColorLabel>,
    ) -> Result<bool, ServiceError> {
        let value = |image: &ImageRef| PhotoValue::Label(image.label);
        let changes = self.value_changes(ids, value, &PhotoValue::Label(label));
        if changes.is_empty() {
            return Ok(false);
        }
        catalog.set_label(ids, label)?;
        self.update(ids, |image| image.label = label);
        self.steps.record(catalog, "Label", changes, false);
        Ok(true)
    }

    pub fn set_flag(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        flag: Flag,
    ) -> Result<(), ServiceError> {
        self.set_flag_detailed(catalog, ids, flag).map(|_| ())
    }

    /// Set flags and return whether the catalog actually changed.
    pub fn set_flag_detailed(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        flag: Flag,
    ) -> Result<bool, ServiceError> {
        let value = |image: &ImageRef| PhotoValue::Flag(image.flag);
        let changes = self.value_changes(ids, value, &PhotoValue::Flag(flag));
        if changes.is_empty() {
            return Ok(false);
        }
        catalog.set_flag(ids, flag)?;
        self.update(ids, |image| image.flag = flag);
        self.steps.record(catalog, "Flag", changes, false);
        Ok(true)
    }

    /// Change a text of photos, or remove it if `value` is empty.
    pub fn set_text(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        text: DescriptionText,
        value: &str,
    ) -> Result<(), ServiceError> {
        self.change_descriptions(catalog, text.name(), ids, |_, description| {
            description.set_text(text, value);
        })?;
        Ok(())
    }

    /// Change where photos were taken, or remove it. Exports do not contain it then, even if the
    /// original does.
    pub fn set_location(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        location: Option<[f64; 2]>,
    ) -> Result<(), ServiceError> {
        self.change_descriptions(catalog, "Location", ids, |_, description| {
            description.set_location(location);
        })?;
        Ok(())
    }

    /// Fill in creator and copyright where they are missing. Returns the number of photos that
    /// changed.
    pub fn apply_template(
        &mut self,
        catalog: &Catalog,
        ids: &[ImageId],
        template: &DescriptionTemplate,
    ) -> Result<usize, ServiceError> {
        let name = "Creator and copyright";
        self.change_descriptions(catalog, name, ids, |image, description| {
            let year = image.captured_at.map(|time| time.year());
            template.apply(description, year);
        })
    }

    fn change_descriptions(
        &mut self,
        catalog: &Catalog,
        name: &'static str,
        ids: &[ImageId],
        change: impl Fn(&ImageRef, &mut Description),
    ) -> Result<usize, ServiceError> {
        let changed = catalog.change_descriptions(ids, change)?;
        let count = changed.len();
        let mut changes = Vec::new();
        for (id, description) in changed {
            if let Some(image) = self.image(id) {
                changes.extend(description_changes(id, &image.description, &description));
            }
            self.update(&[id], |image| image.description = description.clone());
        }
        self.steps.record(catalog, name, changes, false);
        Ok(count)
    }

    pub(crate) fn update(&mut self, ids: &[ImageId], change: impl Fn(&mut ImageRef)) {
        for id in ids {
            if let Some(&position) = self.positions.get(id) {
                change(&mut self.images[position]);
            }
        }
    }
}

/// Whether a photo can use the file of a similar one, with the edits that it has.
///
/// The same edits look completely different for RAW files. The JPEG of a RAW photo belongs to its
/// file, so it would not fit any more.
pub fn can_use_file_of(photo: &ImageRef, other: &ImageRef) -> bool {
    photo.format.is_same_kind(other.format)
        && photo.path != other.path
        && photo.companion.is_none()
        && other.companion.is_none()
}
