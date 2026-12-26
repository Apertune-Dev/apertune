//! Looking at the photos of a folder or a camera before importing them.
//!
//! The scan runs on threads of its own until it is dropped, because a camera cannot be opened
//! twice, and because thumbnails are only created for photos that are visible.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use chrono::NaiveDateTime;
use image::RgbaImage;
use lumenark_catalog::{Catalog, KeptPhotos};
use lumenark_core::{
    EditGraph, ImageFormat, ImageId, ImageRef, MissingCodec, PerceptualHash, compute_file_hash,
};
use lumenark_image::{LinearImage, Renderer, perceptual_hash, photo_info};
use tracing::warn;

use crate::error::ServiceError;
use crate::import::photo_import::{
    FailedFile, ImportProgress, ImportSource, find_at_source, is_video,
};
use crate::import::usb_camera::{CameraConnection, CameraFile, UsbCamera};
use crate::library::pairs::{pair_files, stem};
use crate::library::similar_photos::{NewPhoto, SimilarNewPhoto, group_new_photos};
use crate::open_photo::{capture_time, library_format};
use crate::thumbnails::{THUMBNAIL_SIZE, create_thumbnail};

/// How many thumbnails are created at the same time. Each needs memory for a complete photo.
const WORKERS: usize = 3;
/// How many similar photos of the library are offered for one new photo.
const MAX_SIMILAR: usize = 12;
/// Files store times with a precision of up to two seconds.
const TIME_TOLERANCE_SECONDS: i64 = 2;

/// A photo that can be imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCandidate {
    /// Identifies the photo in [`crate::ImportOptions::selection`]. Photos on a camera have no
    /// path on disk, so theirs starts with the name of the camera.
    pub path: PathBuf,
    /// The JPEG that belongs to a RAW photo. It is imported if the selection contains it.
    pub companion: Option<PathBuf>,
    pub format: ImageFormat,
    /// Whether the library has the photo and its companion. `None` until its content was compared.
    pub is_imported: Option<bool>,
    /// Photos of the library that seem to be the same, for the user to decide. Empty if the
    /// library uses this very file.
    pub matches: Vec<LibraryMatch>,
}

/// A photo of the library that seems to be the same as one at the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryMatch {
    /// The file of the photo.
    pub photo: PathBuf,
    pub kind: MatchKind,
    /// Whether the new file can be used instead. Not if the library has it as a part of a RAW
    /// photo, or if one is a RAW file and the other is not.
    pub can_replace: bool,
}

/// Why a photo of the library seems to be the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    /// The files are the same.
    SameContent,
    /// Only the name and the capture time are the same.
    SameShot,
    /// It only looks similar, so it can be another photo of the same subject.
    SimilarLook,
}

impl ImportCandidate {
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    /// All files of the photo.
    pub fn files(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.path).chain(&self.companion)
    }
}

/// What to look at before an import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanOptions {
    pub source: ImportSource,
    /// Only for folders. A camera is always searched completely.
    pub include_subfolders: bool,
    /// Show the RAW and JPEG file of a photo as one.
    pub combines_pairs: bool,
    /// Show videos as well. They are not counted otherwise.
    pub includes_videos: bool,
    /// Compare how photos look with those of the library whose perceptual hash is known. This
    /// decodes each new photo. Photos on a camera are not compared, because their previews are too
    /// small.
    pub finds_similar: bool,
}

/// What a new photo looks like, for [`crate::ImportComparison::perceptual_hashes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoLook {
    pub file_hash: String,
    /// `None` if it shows too little.
    pub hash: Option<PerceptualHash>,
}

/// What creating the thumbnail of a photo at the source found out.
#[derive(Debug)]
pub enum ThumbnailResult {
    /// The small picture, ready to show.
    Loaded(RgbaImage),
    /// The photo needs a codec that is not installed, with guidance for the user.
    MissingCodec(MissingCodec),
    /// Anything else went wrong, with the reason.
    Failed(String),
}

/// News from a running scan. The numbers are positions in the list of candidates.
#[derive(Debug)]
pub enum ScanUpdate {
    /// All photos, sorted by path. Comes once, before everything else.
    Found {
        candidates: Vec<ImportCandidate>,
        /// Files in formats that are not supported.
        unsupported: usize,
        /// Folders that could not be read.
        failed: Vec<FailedFile>,
        /// Photos of the library that similar photos cannot be found for, because their perceptual
        /// hash is not known. 0 if they are not wanted.
        without_hash: usize,
    },
    Checked {
        index: usize,
        is_imported: bool,
        matches: Vec<LibraryMatch>,
        /// Whether [`Self::Compared`] follows.
        is_compared_later: bool,
    },
    /// Photos of the library that look similar, the most similar one first. Only comes for photos
    /// without other matches.
    Compared {
        index: usize,
        matches: Vec<LibraryMatch>,
        /// `None` if the photo cannot be decoded.
        look: Option<PhotoLook>,
    },
    /// New photos that look similar to each other, or are identical. Comes once after all photos were
    /// compared, if similar photos are wanted.
    Grouped { groups: Vec<Vec<SimilarNewPhoto>> },
    /// The thumbnail of a photo, or why there is none. A missing codec keeps its type, so that
    /// the user can be told what to install.
    Thumbnail {
        index: usize,
        result: ThumbnailResult,
    },
    /// The source cannot be read. Nothing else follows.
    Failed(ServiceError),
}

/// A list of photos that grows while the user looks at it. Dropping it ends the scan soon.
pub struct ImportScan {
    shared: Arc<Shared>,
    updates: Receiver<ScanUpdate>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    /// Only used to stop reading from the source.
    progress: ImportProgress,
    work: Mutex<Work>,
    /// There is something to do, or the scan ends.
    has_changed: Condvar,
}

#[derive(Default)]
struct Work {
    /// Photos that need a thumbnail, the most important one first.
    wanted: Vec<usize>,
    /// Thumbnails that are being created.
    running: HashSet<usize>,
    /// Photos to compare with similar ones of the library, with the hashes of their files.
    to_compare: VecDeque<(usize, String)>,
    /// What photos look like that have a thumbnail already, so that they are decoded only once.
    hashes: HashMap<usize, Option<PerceptualHash>>,
    /// How many photos are not compared yet. `None` if the new photos are not compared with each other,
    /// or if that was done.
    uncompared: Option<usize>,
    /// Photos that were compared with the library.
    compared: Vec<NewPhoto>,
}

/// What a worker does next.
enum Step {
    Thumbnail(usize),
    /// Compare the content of the next photo with the library.
    Check,
    /// Look for photos in the library that are similar to the one with this file hash.
    Compare(usize, String),
    /// Look for similar photos among the new ones.
    Group,
}

impl ImportScan {
    /// Look at the source on another thread, after the `previous` scan has ended.
    ///
    /// Calls `on_change` from there whenever there is an update.
    pub fn start(
        catalog: &Catalog,
        renderer: Arc<Renderer>,
        options: ScanOptions,
        previous: Option<Self>,
        on_change: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            progress: ImportProgress::default(),
            work: Mutex::default(),
            has_changed: Condvar::new(),
        });
        let (sender, updates) = channel();
        let scanner = Scanner {
            catalog: catalog.path().to_path_buf(),
            renderer,
            shared: Arc::clone(&shared),
            updates: sender,
            on_change: Arc::new(on_change),
            combines_pairs: options.combines_pairs,
            includes_videos: options.includes_videos,
            finds_similar: options.finds_similar,
        };
        let thread = std::thread::spawn(move || {
            if let Some(previous) = previous {
                previous.stop();
            }
            let result = match options.source {
                ImportSource::Folder(folder) => {
                    scanner.scan_folder(&folder, options.include_subfolders)
                }
                ImportSource::Camera(camera) => scanner.scan_camera(&camera),
            };
            if let Err(e) = result
                && !scanner.shared.progress.is_cancelled()
            {
                scanner.send(ScanUpdate::Failed(e));
            }
        });
        Self {
            shared,
            updates,
            thread: Some(thread),
        }
    }

    pub fn next_update(&self) -> Option<ScanUpdate> {
        self.updates.try_recv().ok()
    }

    /// Create thumbnails of these photos next, instead of those that were requested before.
    pub fn request_thumbnails(&self, wanted: Vec<usize>) {
        let mut work = self.shared.lock();
        if work.wanted != wanted {
            work.wanted = wanted;
            self.shared.has_changed.notify_all();
        }
    }

    /// End the scan and wait until the camera can be used again. This can take a moment.
    pub fn stop(mut self) {
        self.shared.cancel();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            warn!("Looking for photos ended because of a bug");
        }
    }
}

impl Drop for ImportScan {
    fn drop(&mut self) {
        self.shared.cancel();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Work> {
        // The list is complete at any time.
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cancel(&self) {
        self.progress.cancel();
        // With the lock, so that no worker misses it between its check and waiting.
        let _work = self.lock();
        self.has_changed.notify_all();
    }

    /// Nothing is left to compare for a photo.
    fn finish_comparing(&self, photo: Option<NewPhoto>) {
        let mut work = self.lock();
        work.compared.extend(photo);
        if let Some(count) = &mut work.uncompared {
            *count = count.saturating_sub(1);
        }
        self.has_changed.notify_all();
    }

    /// Wait for something to do. `None` if the scan ends.
    fn next_step(&self, can_check: bool) -> Option<Step> {
        let mut work = self.lock();
        loop {
            if self.progress.is_cancelled() {
                return None;
            }
            let Work {
                wanted, running, ..
            } = &mut *work;
            if let Some(position) = wanted.iter().position(|index| !running.contains(index)) {
                let index = wanted.remove(position);
                running.insert(index);
                return Some(Step::Thumbnail(index));
            }
            if can_check {
                return Some(Step::Check);
            }
            if let Some((index, hash)) = work.to_compare.pop_front() {
                return Some(Step::Compare(index, hash));
            }
            if work.uncompared.take_if(|count| *count == 0).is_some() {
                return Some(Step::Group);
            }
            let changed = self.has_changed.wait(work);
            work = changed.unwrap_or_else(PoisonError::into_inner);
        }
    }
}

struct Scanner {
    catalog: PathBuf,
    renderer: Arc<Renderer>,
    shared: Arc<Shared>,
    updates: Sender<ScanUpdate>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    combines_pairs: bool,
    includes_videos: bool,
    finds_similar: bool,
}

impl Scanner {
    fn send(&self, update: ScanUpdate) {
        // Fails only if nobody is interested any more.
        if self.updates.send(update).is_ok() {
            (self.on_change)();
        }
    }

    fn scan_folder(&self, folder: &Path, include_subfolders: bool) -> Result<(), ServiceError> {
        let mut found = find_at_source(folder, include_subfolders, &self.shared.progress)?;
        if !self.includes_videos {
            found.files.retain(|path| !is_video(path));
        }
        found.files.sort();
        let catalog = Catalog::open(&self.catalog)?;
        let companions = self.companions(&found.files);
        let hidden: HashSet<_> = companions.values().collect();
        found.files.retain(|path| !hidden.contains(path));
        let mut candidates = Vec::new();
        for path in &found.files {
            let companion = companions.get(path).cloned();
            let is_known = catalog.has_file(path)?
                && (companion.as_ref()).map_or(Ok(true), |path| catalog.has_file(path))?;
            candidates.push(ImportCandidate {
                path: path.clone(),
                companion,
                format: library_format(path)?,
                is_imported: is_known.then_some(true),
                matches: Vec::new(),
            });
        }
        let images = catalog.list_images()?;
        let similar = self
            .finds_similar
            .then(|| SimilarPhotos::new(&catalog, &images))
            .transpose()?;
        let similar = similar.as_ref();
        let known = KnownPhotos::new(images);
        let is_unchecked = |index: &usize| candidates[*index].is_imported.is_none();
        let mut unchecked = (0..candidates.len())
            .filter(is_unchecked)
            .collect::<Vec<_>>();
        // The first one is checked first.
        unchecked.reverse();
        self.send(ScanUpdate::Found {
            candidates: candidates.clone(),
            unsupported: found.unsupported,
            failed: found.failed,
            without_hash: similar.map_or(0, |similar| similar.without_hash),
        });

        let files = &found.files;
        // The RAW and JPEG files that the user does not want to combine.
        let pairs = pair_files(files);
        let is_pair = |a: usize, b: usize| {
            let is_pair = |jpeg: usize, raw: usize| pairs.get(&files[jpeg]) == Some(&files[raw]);
            is_pair(a, b) || is_pair(b, a)
        };
        self.shared.lock().uncompared = similar.map(|_| unchecked.len());
        std::thread::scope(|scope| {
            for _ in 1..WORKERS {
                let worker = self.clone_for_worker();
                scope.spawn(move || {
                    while let Some(step) = worker.shared.next_step(false) {
                        match step {
                            Step::Thumbnail(index) => worker.create_thumbnail(index, &files[index]),
                            Step::Compare(index, hash) => {
                                worker.compare(index, &files[index], hash, similar);
                            }
                            Step::Group => worker.group(similar, is_pair),
                            Step::Check => {}
                        }
                    }
                });
            }
            // One file after the other, because memory cards and disks are slower otherwise.
            while let Some(step) = self.shared.next_step(!unchecked.is_empty()) {
                match step {
                    Step::Thumbnail(index) => self.create_thumbnail(index, &files[index]),
                    Step::Compare(index, hash) => {
                        self.compare(index, &files[index], hash, similar);
                    }
                    Step::Group => self.group(similar, is_pair),
                    Step::Check => {
                        if let Some(index) = unchecked.pop() {
                            let photo = &candidates[index];
                            let same = |path| {
                                if photo.format.is_video() {
                                    (None, known.same_video(path))
                                } else {
                                    find_content(&catalog, path)
                                }
                            };
                            let (file_hash, mut matches) = same(&photo.path);
                            let is_imported = !matches.is_empty()
                                && photo.companion.iter().all(|path| !same(path).1.is_empty());
                            if !is_imported {
                                // Without its JPEG, the photo is not complete yet.
                                let is_new = matches.is_empty();
                                let time = original_time(&photo.path).filter(|_| is_new);
                                matches = time.map_or_else(Vec::new, |time| {
                                    known.same_shots(&photo.path, photo.format, time)
                                });
                            }
                            // Even if the library has nothing to compare with, because what the photo
                            // looks like is stored with the import.
                            let to_compare =
                                file_hash.filter(|_| matches.is_empty() && similar.is_some());
                            self.send(ScanUpdate::Checked {
                                index,
                                is_imported,
                                matches,
                                is_compared_later: to_compare.is_some(),
                            });
                            // Afterwards, so that the updates of a photo have this order.
                            if let Some(hash) = to_compare {
                                self.shared.lock().to_compare.push_back((index, hash));
                                self.shared.has_changed.notify_one();
                            } else {
                                self.shared.finish_comparing(None);
                            }
                        }
                    }
                }
            }
        });
        Ok(())
    }

    fn clone_for_worker(&self) -> Self {
        Self {
            catalog: self.catalog.clone(),
            renderer: Arc::clone(&self.renderer),
            shared: Arc::clone(&self.shared),
            updates: self.updates.clone(),
            on_change: Arc::clone(&self.on_change),
            combines_pairs: self.combines_pairs,
            includes_videos: self.includes_videos,
            finds_similar: self.finds_similar,
        }
    }

    /// The JPEG files that are a part of a RAW photo, by the RAW file.
    fn companions(&self, files: &[PathBuf]) -> HashMap<PathBuf, PathBuf> {
        if !self.combines_pairs {
            return HashMap::new();
        }
        let pairs = pair_files(files).into_iter();
        pairs.map(|(jpeg, raw)| (raw, jpeg)).collect()
    }

    fn create_thumbnail(&self, index: usize, path: &Path) {
        let image = self.decode(path);
        if self.finds_similar
            && let Ok(image) = &image
        {
            let hash = perceptual_hash(image);
            self.shared.lock().hashes.insert(index, hash);
        }
        self.send_thumbnail(index, image.map(|image| image.to_rgba8()));
    }

    /// A small version of the photo without edits.
    fn decode(&self, path: &Path) -> Result<LinearImage, ServiceError> {
        let graph = EditGraph::new(ImageId::new());
        // A damaged file must not end the scan.
        let create = AssertUnwindSafe(|| create_thumbnail(&self.renderer, path, &graph));
        catch_unwind(create).unwrap_or_else(|_| {
            let error = std::io::Error::other("decoding failed because of a bug");
            Err(error.into())
        })
    }

    /// Look for similar photos in the library.
    fn compare(
        &self,
        index: usize,
        path: &Path,
        file_hash: String,
        similar: Option<&SimilarPhotos>,
    ) {
        let known = self.shared.lock().hashes.remove(&index);
        let hash = known.or_else(|| {
            let image = self.decode(path).inspect_err(|e| {
                warn!(path = %path.display(), error = %e, "Failed to compare how a photo looks");
            });
            image.ok().map(|image| perceptual_hash(&image))
        });
        let matches = match (similar, hash.flatten()) {
            (Some(similar), Some(hash)) => similar.find(path, &hash),
            _ => Vec::new(),
        };
        // Identical files are found even if they cannot be decoded.
        let photo = NewPhoto {
            index,
            file_hash: file_hash.clone(),
            hash: hash.flatten(),
            is_raw: library_format(path).is_ok_and(|format| format.is_raw()),
        };
        let look = hash.map(|hash| PhotoLook { file_hash, hash });
        self.send(ScanUpdate::Compared {
            index,
            matches,
            look,
        });
        self.shared.finish_comparing(Some(photo));
    }

    /// Look for similar photos among the new ones.
    fn group(&self, similar: Option<&SimilarPhotos>, is_pair: impl Fn(usize, usize) -> bool) {
        let Some(similar) = similar else { return };
        let mut photos = std::mem::take(&mut self.shared.lock().compared);
        photos.sort_by_key(|photo| photo.index);
        let progress = &self.shared.progress;
        if let Some(groups) = group_new_photos(&photos, &similar.kept, is_pair, progress) {
            self.send(ScanUpdate::Grouped { groups });
        }
    }

    fn send_thumbnail(&self, index: usize, image: Result<RgbaImage, ServiceError>) {
        let result = match image {
            Ok(image) => ThumbnailResult::Loaded(self.renderer.display().convert_srgb(image)),
            Err(e) => {
                warn!(error = %e, "No thumbnail");
                thumbnail_failure(&e)
            }
        };
        self.send(ScanUpdate::Thumbnail { index, result });
        self.shared.lock().running.remove(&index);
    }

    fn scan_camera(&self, camera: &UsbCamera) -> Result<(), ServiceError> {
        let connection = CameraConnection::open(camera)?;
        let (files, unreadable) = connection.find_files(&self.shared.progress)?;
        let mut files = files;
        if !self.includes_videos {
            files.retain(|file| !is_video(Path::new(file.name())));
        }
        let count = files.len();
        let known = KnownPhotos::new(Catalog::open(&self.catalog)?.list_images()?);
        let photos = files.into_iter().filter_map(|file| {
            let format = library_format(Path::new(file.name())).ok()?;
            Some((file.display_path(camera), format, file))
        });
        let mut photos: Vec<_> = photos.collect();
        let unsupported = count - photos.len();
        let paths: Vec<_> = photos.iter().map(|(path, ..)| path.clone()).collect();
        let companions = self.companions(&paths);
        // Whether the library has the JPEG files, which are not photos of their own.
        let mut hidden = HashMap::new();
        let jpegs: HashSet<_> = companions.values().collect();
        photos.retain(|(path, _, file)| {
            let is_photo = !jpegs.contains(path);
            if !is_photo {
                hidden.insert(path.clone(), !known.same_files(file).is_empty());
            }
            is_photo
        });
        let candidates = photos.iter().map(|(path, format, file)| {
            let companion = companions.get(path).cloned();
            let has_companion = companion.as_ref().is_none_or(|path| hidden[path]);
            let mut matches = known.same_files(file);
            let is_imported = !matches.is_empty() && has_companion;
            if !is_imported {
                let time = file.time().filter(|_| matches.is_empty());
                matches = time.map_or_else(Vec::new, |time| {
                    known.same_shots(Path::new(file.name()), *format, time)
                });
            }
            ImportCandidate {
                path: path.clone(),
                companion,
                format: *format,
                is_imported: Some(is_imported),
                matches,
            }
        });
        let candidates = candidates.collect();
        self.send(ScanUpdate::Found {
            unsupported,
            candidates,
            failed: camera.unreadable_files(unreadable).into_iter().collect(),
            without_hash: 0,
        });
        // Only one thread can use the camera.
        while let Some(Step::Thumbnail(index)) = self.shared.next_step(false) {
            let image = connection.thumbnail(&photos[index].2);
            if matches!(image, Err(ServiceError::CameraDisconnected)) {
                return Err(ServiceError::CameraDisconnected);
            }
            let image = image.and_then(|bytes| read_thumbnail(&bytes));
            self.send_thumbnail(index, image);
        }
        Ok(())
    }
}

/// The hash of a file, and photos of the library with the same content, like an import finds them.
fn find_content(catalog: &Catalog, path: &Path) -> (Option<String>, Vec<LibraryMatch>) {
    let find = || -> Result<_, ServiceError> {
        let hash = compute_file_hash(path)?;
        let same = catalog.find_by_hash(&hash)?;
        let mut matches: Vec<_> = same
            .into_iter()
            .filter(|image| image.path.exists())
            .map(|image| LibraryMatch {
                photo: image.path,
                kind: MatchKind::SameContent,
                can_replace: true,
            })
            .collect();
        if let Some(photo) = catalog.photo_with_companion_hash(&hash)?
            && photo.companion.is_some_and(|path| path.exists())
        {
            matches.push(LibraryMatch {
                photo: photo.path,
                kind: MatchKind::SameContent,
                can_replace: false,
            });
        }
        Ok((Some(hash), matches))
    };
    // The import tells the user about files that cannot be read.
    find().unwrap_or_else(|e| {
        warn!(path = %path.display(), error = %e, "Failed to compare photo");
        (None, Vec::new())
    })
}

/// Why a thumbnail could not be created. A missing codec keeps its type, so that the user can
/// be told what to install; anything else is only its message.
fn thumbnail_failure(error: &ServiceError) -> ThumbnailResult {
    match error.missing_codec() {
        Some(missing) => ThumbnailResult::MissingCodec(missing.clone()),
        None => ThumbnailResult::Failed(error.to_string()),
    }
}

/// Read the small picture that a camera has made.
fn read_thumbnail(bytes: &[u8]) -> Result<RgbaImage, ServiceError> {
    let image = image::load_from_memory(bytes);
    let image = image.map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if image.width().max(image.height()) <= THUMBNAIL_SIZE {
        return Ok(image.to_rgba8());
    }
    let thumbnail = image.thumbnail(THUMBNAIL_SIZE, THUMBNAIL_SIZE);
    Ok(thumbnail.to_rgba8())
}

/// The time in the file of a photo.
fn original_time(path: &Path) -> Option<NaiveDateTime> {
    photo_info(path).ok()?.exif.captured_at
}

/// Photos of the library whose looks are known.
struct SimilarPhotos {
    /// The first photo of each content.
    photos: Vec<(ImageRef, PerceptualHash)>,
    without_hash: usize,
    /// What the user decided about similar photos so far.
    kept: KeptPhotos,
}

impl SimilarPhotos {
    fn new(catalog: &Catalog, images: &[ImageRef]) -> Result<Self, ServiceError> {
        let known = catalog.perceptual_hashes()?;
        let mut contents = HashSet::new();
        let (mut photos, mut without_hash) = (Vec::new(), 0);
        for image in images {
            if image.format.is_video() || !contents.insert(&image.file_hash) {
                continue;
            }
            match known.get(&image.file_hash) {
                Some(Some(hash)) => photos.push((image.clone(), *hash)),
                // It shows too little to be similar to anything.
                Some(None) => {}
                None => without_hash += 1,
            }
        }
        Ok(Self {
            photos,
            without_hash,
            kept: catalog.kept_photos()?,
        })
    }

    /// The most similar photos, whose files must exist.
    fn find(&self, path: &Path, hash: &PerceptualHash) -> Vec<LibraryMatch> {
        let orientations = hash.orientations();
        let similar = self.photos.iter().filter_map(|(image, other)| {
            let distance = other.similar_distance(&orientations)?;
            Some((distance, image))
        });
        let mut similar: Vec<_> = similar.collect();
        similar.sort_by(|a, b| (a.0, &a.1.path).cmp(&(b.0, &b.1.path)));
        let format = library_format(path).ok();
        let existing = similar.into_iter().filter(|(_, image)| image.path.exists());
        existing
            .take(MAX_SIMILAR)
            .map(|(_, image)| LibraryMatch {
                photo: image.path.clone(),
                kind: MatchKind::SimilarLook,
                can_replace: format.is_some_and(|format| format.is_same_kind(image.format)),
            })
            .collect()
    }
}

/// Photos of the library by their name, to find those that show the same shot.
struct KnownPhotos(HashMap<String, Vec<KnownFile>>);

struct KnownFile {
    path: PathBuf,
    /// The photo that it belongs to, if it is a companion.
    companion_of: Option<PathBuf>,
    time: NaiveDateTime,
}

impl KnownFile {
    /// Whether the photo was taken then. The user may have changed the time in the library.
    fn was_taken_at(&self, time: NaiveDateTime) -> bool {
        let is_same =
            |other: NaiveDateTime| (time - other).num_seconds().abs() <= TIME_TOLERANCE_SECONDS;
        is_same(self.time) || original_time(&self.path).is_some_and(is_same)
    }
}

impl KnownPhotos {
    fn new(images: Vec<ImageRef>) -> Self {
        let mut photos = HashMap::<_, Vec<_>>::new();
        // Virtual copies have the same file.
        let mut paths = HashSet::new();
        for image in images {
            let Some(time) = image.captured_at else {
                continue;
            };
            if !paths.insert(image.path.clone()) {
                continue;
            }
            let companion = image.companion.map(|path| (path, Some(image.path.clone())));
            for (path, companion_of) in std::iter::once((image.path, None)).chain(companion) {
                let name = stem(&path);
                let same_name: &mut Vec<_> =
                    photos.entry(plain_name(&name).to_string()).or_default();
                same_name.push(KnownFile {
                    path,
                    companion_of,
                    time,
                });
            }
        }
        Self(photos)
    }

    /// Files with this name, even if one of them got a number because the name was taken.
    fn named_like(&self, path: &Path) -> impl Iterator<Item = &KnownFile> {
        let name = stem(path);
        let similar = self.0.get(plain_name(&name));
        similar.into_iter().flatten().filter(move |known| {
            let known = stem(&known.path);
            known == name || plain_name(&known) == name || known == plain_name(&name)
        })
    }

    /// Photos on a camera that seem to be the same: name, size, and time. Comparing the content
    /// would take as long as importing everything.
    ///
    /// Cameras use names again, and all RAW files of some have the same size. If in doubt, the
    /// photo counts as new, because nobody should miss it. The import compares the content.
    fn same_files(&self, file: &CameraFile) -> Vec<LibraryMatch> {
        let name = Path::new(file.name());
        let time = file.time();
        time.map_or_else(Vec::new, |time| self.same_size(name, file.size(), time))
    }

    /// The same for a video on a disk, because reading all of it takes long.
    fn same_video(&self, path: &Path) -> Vec<LibraryMatch> {
        let size = std::fs::metadata(path).map(|data| data.len());
        let time = capture_time(path, original_time(path));
        match (size, time) {
            (Ok(size), Some(time)) => self.same_size(path, size, time),
            _ => Vec::new(),
        }
    }

    fn same_size(&self, name: &Path, size: u64, time: NaiveDateTime) -> Vec<LibraryMatch> {
        let lower_name = |path: &Path| path.file_name().map(OsStr::to_ascii_lowercase);
        let is_same = |known: &&KnownFile| {
            lower_name(&known.path) == lower_name(name)
                && std::fs::metadata(&known.path).is_ok_and(|data| data.len() == size)
                && known.was_taken_at(time)
        };
        let same = self.named_like(name).filter(is_same);
        same.map(|known| LibraryMatch {
            photo: (known.companion_of.as_ref()).unwrap_or(&known.path).clone(),
            kind: MatchKind::SameContent,
            can_replace: known.companion_of.is_none(),
        })
        .collect()
    }

    /// Photos with the same name that were taken at the same time, but from another file.
    fn same_shots(
        &self,
        path: &Path,
        format: ImageFormat,
        time: NaiveDateTime,
    ) -> Vec<LibraryMatch> {
        let is_same_kind =
            |path: &Path| library_format(path).is_ok_and(|other| other.is_same_kind(format));
        let shots = self.named_like(path).filter(|known| {
            // A RAW file and a JPEG are different things, and a companion is not a photo.
            known.companion_of.is_none() && is_same_kind(&known.path) && known.was_taken_at(time)
        });
        shots
            .map(|known| LibraryMatch {
                photo: known.path.clone(),
                kind: MatchKind::SameShot,
                can_replace: true,
            })
            .collect()
    }
}

/// The name without the number that an import adds if the name is taken.
fn plain_name(stem: &str) -> &str {
    match stem.rsplit_once('_') {
        Some((name, number))
            if !name.is_empty()
                && !number.starts_with('0')
                && number.parse::<u16>().is_ok_and(|number| number < 100) =>
        {
            name
        }
        _ => stem,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    use image::{Rgb, RgbImage};

    use super::*;
    use crate::import::photo_import::{Destination, ImportOptions, ImportReport};

    struct Setup {
        dir: tempfile::TempDir,
        catalog: Catalog,
        finds_similar: Cell<bool>,
    }

    impl Setup {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
            let finds_similar = Cell::new(false);
            Self {
                dir,
                catalog,
                finds_similar,
            }
        }

        fn path(&self, path: &str) -> PathBuf {
            self.dir.path().join(path.split('/').collect::<PathBuf>())
        }

        fn photo(&self, path: &str, shade: u8) -> PathBuf {
            let path = self.path(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            RgbImage::from_pixel(60, 40, Rgb([shade; 3]))
                .save(&path)
                .unwrap();
            path
        }

        fn scan(&self, source: ImportSource, previous: Option<ImportScan>) -> ImportScan {
            let renderer = Arc::new(Renderer::cpu());
            let options = ScanOptions {
                source,
                include_subfolders: true,
                combines_pairs: true,
                includes_videos: true,
                finds_similar: self.finds_similar.get(),
            };
            ImportScan::start(&self.catalog, renderer, options, previous, || {})
        }

        fn options(&self, source: ImportSource, selection: &[&Path]) -> ImportOptions {
            ImportOptions {
                source,
                include_subfolders: true,
                selection: Some(selection.iter().map(|path| path.to_path_buf()).collect()),
                destination: Some(Destination {
                    path: self.path("library"),
                    ..Destination::default()
                }),
                folder: None,
                new_folder: Some("Trip".into()),
                recreate_folders: false,
                template: Default::default(),
                combines_pairs: true,
                adjustments: None,
                keywords: Vec::new(),
                duplicates: HashMap::new(),
                comparison: Default::default(),
            }
        }

        fn import(&self, source: ImportSource, selection: &[&Path]) -> ImportReport {
            let options = self.options(source, selection);
            crate::import::jobs::run_new(&self.catalog, &options)
                .unwrap()
                .report()
        }
    }

    fn next(scan: &ImportScan) -> ScanUpdate {
        let start = Instant::now();
        loop {
            if let Some(update) = scan.next_update() {
                return update;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no update");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn candidates(scan: &ImportScan) -> (Vec<ImportCandidate>, usize) {
        match next(scan) {
            ScanUpdate::Found {
                candidates,
                unsupported,
                ..
            } => (candidates, unsupported),
            update => panic!("{update:?}"),
        }
    }

    #[test]
    fn test_photos_of_a_folder() {
        let setup = Setup::new();
        let known = setup.photo("card/a.png", 1);
        let same = setup.photo("card/sub/b.PNG", 1);
        let new = setup.photo("card/sub/c.png", 2);
        let broken = setup.path("card/sub/d.jpg");
        std::fs::write(&broken, "no image").unwrap();
        std::fs::write(setup.path("card/notes.txt"), "").unwrap();
        std::fs::write(setup.path("card/a.png.xmp"), "").unwrap();
        let source = || ImportSource::Folder(setup.path("card"));
        assert_eq!(setup.import(source(), &[&known]).added, 1);
        assert!(!setup.path("library/c.png").exists(), "not selected");
        let folders = setup.catalog.folders().unwrap();
        assert_eq!(folders[0].name, "Trip");
        assert_eq!(
            setup.catalog.folder_contents().unwrap()[&folders[0].id].len(),
            1
        );

        let scan = setup.scan(source(), None);
        let (found, unsupported) = candidates(&scan);
        let paths: Vec<_> = found.iter().map(|found| &found.path).collect();
        assert_eq!(
            (paths, unsupported),
            (vec![&known, &same, &new, &broken], 1)
        );
        assert_eq!(found[1].name(), "b.PNG");
        let formats = [found[1].format, found[3].format];
        assert_eq!(formats, [ImageFormat::Png, ImageFormat::Jpeg]);
        for expected in [true, true, false, false].into_iter().enumerate() {
            let ScanUpdate::Checked {
                index, is_imported, ..
            } = next(&scan)
            else {
                panic!("nothing else was requested");
            };
            assert_eq!((index, is_imported), expected);
        }

        scan.request_thumbnails(vec![2, 3]);
        for _ in 0..2 {
            let ScanUpdate::Thumbnail { index, result } = next(&scan) else {
                panic!("everything is checked");
            };
            let dimensions = match result {
                ThumbnailResult::Loaded(image) => Some(image.dimensions()),
                _ => None,
            };
            assert_eq!(dimensions, (index == 2).then_some((60, 40)));
        }
        let scan = setup.scan(ImportSource::Folder(setup.path("missing")), Some(scan));
        assert!(matches!(next(&scan), ScanUpdate::Failed(_)));
        scan.stop();

        // Files that disappear in the meantime are reported.
        std::fs::remove_file(&new).unwrap();
        let report = setup.import(source(), &[&new]);
        assert_eq!((report.added, report.failed.len()), (0, 1));
    }

    #[test]
    fn test_videos_of_a_folder() {
        let setup = Setup::new();
        // Like a “live photo”: with the same name, at the same time.
        let photo = setup.photo("card/a.png", 1);
        let videos = ["card/a.mov", "card/b.mp4"].map(|name| setup.path(name));
        for video in &videos {
            std::fs::write(video, "video").unwrap();
        }
        let source = || ImportSource::Folder(setup.path("card"));
        assert_eq!(setup.import(source(), &[&photo, &videos[1]]).added, 2);

        let scan = setup.scan(source(), None);
        let (found, _) = candidates(&scan);
        assert!(found[0].format.is_video() && found[2].format.is_video());
        for expected in [false, true, true].into_iter().enumerate() {
            let ScanUpdate::Checked {
                index,
                is_imported,
                matches,
                ..
            } = next(&scan)
            else {
                panic!("nothing else was requested");
            };
            assert_eq!((index, is_imported), expected);
            assert_eq!(matches.is_empty(), !is_imported);
        }
        let options = ScanOptions {
            source: source(),
            include_subfolders: true,
            combines_pairs: true,
            includes_videos: false,
            finds_similar: false,
        };
        let renderer = Arc::new(Renderer::cpu());
        let scan = ImportScan::start(&setup.catalog, renderer, options, Some(scan), || {});
        let (found, unsupported) = candidates(&scan);
        assert_eq!((found.len(), unsupported), (1, 0));
        scan.stop();
    }

    /// A picture with enough content to be compared. Each number gives another one.
    fn picture(number: u32) -> RgbImage {
        RgbImage::from_fn(240, 160, |x, y| {
            let step = 30 + number * 7;
            let value = (x * x / (50 + number) + y * (2 + number) + x * y / step) % 256;
            Rgb([value as u8; 3])
        })
    }

    /// The updates about matches, in their order, until nothing is left to compare.
    fn matches(scan: &ImportScan, count: usize) -> Vec<(usize, Vec<LibraryMatch>)> {
        let mut all = Vec::new();
        let (mut checked, mut open) = (0, HashSet::new());
        while checked < count || !open.is_empty() {
            match next(scan) {
                ScanUpdate::Checked {
                    index,
                    matches,
                    is_compared_later,
                    ..
                } => {
                    checked += 1;
                    if is_compared_later {
                        assert!(matches.is_empty());
                        open.insert(index);
                    } else {
                        all.push((index, matches));
                    }
                }
                ScanUpdate::Compared { index, matches, .. } => {
                    assert!(open.remove(&index), "checked before");
                    all.push((index, matches));
                }
                ScanUpdate::Thumbnail { .. } | ScanUpdate::Grouped { .. } => {}
                update => panic!("{update:?}"),
            }
        }
        all.sort_by_key(|(index, _)| *index);
        all
    }

    #[test]
    fn test_similar_photos_of_the_library() {
        let setup = Setup::new();
        std::fs::create_dir_all(setup.path("old")).unwrap();
        std::fs::create_dir_all(setup.path("card")).unwrap();
        for number in 0..3 {
            let path = setup.path(&format!("old/{number}.png"));
            picture(number * 5).save(path).unwrap();
        }
        let old = ["old/0.png", "old/1.png", "old/2.png"].map(|name| setup.path(name));
        let selection: Vec<_> = old.iter().map(PathBuf::as_path).collect();
        let source = ImportSource::Folder(setup.path("old"));
        assert_eq!(setup.import(source, &selection).added, 3);

        let small = image::imageops::thumbnail(&picture(0), 120, 80);
        let turned = image::imageops::rotate90(&small);
        small.save(setup.path("card/a.jpg")).unwrap();
        turned.save(setup.path("card/b.png")).unwrap();
        picture(20).save(setup.path("card/c.png")).unwrap();
        // Identical files are found without looking at them.
        std::fs::copy(&old[1], setup.path("card/d.png")).unwrap();
        std::fs::write(setup.path("card/e.jpg"), "no image").unwrap();
        std::fs::write(setup.path("card/f.mp4"), "video").unwrap();
        let scan = |previous| {
            let source = ImportSource::Folder(setup.path("card"));
            let scan = setup.scan(source, previous);
            let ScanUpdate::Found { without_hash, .. } = next(&scan) else {
                panic!("comes first");
            };
            (scan, without_hash)
        };

        // Only if the user wants it, and if the library was compared before.
        let (first, without_hash) = scan(None);
        assert_eq!(without_hash, 0);
        let is_empty = |(_, found): &(usize, Vec<_>)| found.is_empty();
        assert_eq!(
            matches(&first, 6)
                .iter()
                .filter(|found| is_empty(found))
                .count(),
            5
        );
        setup.finds_similar.set(true);
        let (second, without_hash) = scan(Some(first));
        assert_eq!(without_hash, 3);
        assert_eq!(
            matches(&second, 6)
                .iter()
                .filter(|found| is_empty(found))
                .count(),
            5
        );

        let images = setup.catalog.list_images().unwrap();
        let progress = ImportProgress::default();
        crate::calculate_perceptual_hashes(&setup.catalog, &images, &progress).unwrap();
        let (third, without_hash) = scan(Some(second));
        third.request_thumbnails(vec![1, 0]);
        assert_eq!(without_hash, 0);
        let found = matches(&third, 6);
        let similar = |can_replace| LibraryMatch {
            photo: setup.path("library/0.png"),
            kind: MatchKind::SimilarLook,
            can_replace,
        };
        assert_eq!(found[0].1, [similar(true)]);
        assert_eq!(found[1].1, [similar(true)]);
        assert_eq!(found[3].1[0].kind, MatchKind::SameContent);
        for index in [2, 4, 5] {
            assert!(found[index].1.is_empty(), "{index}");
        }

        // Both files are the same photo, which does not depend on the library.
        let groups = loop {
            if let ScanUpdate::Grouped { groups } = next(&third) {
                break groups;
            }
        };
        let group = [0, 1].map(|index| SimilarNewPhoto {
            index,
            has_same_content: false,
        });
        assert_eq!(groups, [group]);

        // The import stores what the scan found out, and nothing has to be decoded for it again.
        let (fourth, _) = scan(Some(third));
        let mut looks = HashMap::new();
        while looks.len() < 3 {
            if let ScanUpdate::Compared { look, .. } = next(&fourth) {
                looks.extend(look.map(|look| (look.file_hash, look.hash)));
            }
        }
        fourth.stop();
        let kept = ["b.png", "c.png"].map(|name| setup.path("card").join(name));
        let photo = |name: &str| setup.path("library").join(name);
        let options = ImportOptions {
            duplicates: HashMap::from([(kept[0].clone(), crate::DuplicateAction::KeepBoth)]),
            comparison: crate::ImportComparison {
                perceptual_hashes: looks,
                kept_with: HashMap::from([(kept[0].clone(), vec![photo("0.png")])]),
                kept_together: Vec::new(),
            },
            ..setup.options(
                ImportSource::Folder(setup.path("card")),
                &[&kept[0], &kept[1]],
            )
        };
        let job = crate::import::jobs::run_new(&setup.catalog, &options).unwrap();
        assert_eq!(job.report().added, 2);
        let images = setup.catalog.list_images().unwrap();
        let report = crate::calculate_perceptual_hashes(&setup.catalog, &images, &progress);
        assert_eq!(report.unwrap().calculated, 0);
        let similar = |shows_kept| {
            crate::find_similar_photos(&setup.catalog, &images, shows_kept, &progress)
                .unwrap()
                .unwrap()
        };
        assert_eq!((similar(false).groups.len(), similar(false).kept), (0, 2));
        assert_eq!(similar(true).groups.len(), 1);

        // Missing files are not offered.
        for name in ["0.png", "b.png"] {
            std::fs::remove_file(photo(name)).unwrap();
        }
        let (fifth, _) = scan(None);
        assert!(matches(&fifth, 6)[0].1.is_empty());
        fifth.stop();
    }

    #[test]
    fn test_photos_of_a_camera() {
        let setup = Setup::new();
        setup.photo("camera/DCIM/a.png", 1);
        setup.photo("camera/DCIM/b.png", 2);
        std::fs::write(setup.path("camera/DCIM/notes.txt"), "").unwrap();
        let camera = crate::import::usb_camera::simulate_camera(setup.path("camera"));
        let source = || ImportSource::Camera(camera.clone());
        let scan = setup.scan(source(), None);
        let (found, unsupported) = candidates(&scan);
        assert_eq!((found.len(), unsupported), (2, 1));
        assert!(found.iter().all(|found| found.is_imported == Some(false)));
        // The simulated camera has no thumbnails.
        scan.request_thumbnails(vec![1]);
        let update = next(&scan);
        assert!(matches!(
            update,
            ScanUpdate::Thumbnail {
                index: 1,
                result: ThumbnailResult::Failed(_)
            }
        ));
        // The camera can be used again right after this.
        scan.stop();

        let missing = PathBuf::from("Camera/DCIM/x.png");
        let report = setup.import(source(), &[&found[1].path, &missing]);
        assert_eq!((report.added, report.failed.len()), (1, 1), "{report:?}");
        assert_eq!(report.failed[0].path, missing);
        assert!(setup.path("library/b.png").exists());
        assert!(!setup.path("library/a.png").exists());

        let scan = setup.scan(source(), None);
        let (found, _) = candidates(&scan);
        let is_imported: Vec<_> = found.iter().map(|found| found.is_imported).collect();
        assert_eq!(is_imported, [Some(false), Some(true)]);
        scan.stop();
        // Another photo with the same name and size.
        setup.photo("camera/DCIM/b.png", 3);
        let path = setup.path("camera/DCIM/b.png");
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000))
            .unwrap();
        let (found, _) = candidates(&setup.scan(source(), None));
        assert_eq!(found[1].is_imported, Some(false));
    }

    #[test]
    fn test_photos_that_the_library_may_have() {
        let setup = Setup::new();
        let raw = |path: &str, content| {
            let path = setup.path(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, crate::library::pairs::sample_raw(content)).unwrap();
            path
        };
        let first = raw("old/a.dng", 1);
        let library = |path: &str| setup.path("library").join(path);
        setup.import(ImportSource::Folder(setup.path("old")), &[&first]);
        raw("card/a.dng", 2);
        raw("card/b.dng", 1);
        raw("card/c.dng", 3);
        // The import would give it this name.
        raw("card/a_1.dng", 4);
        setup.photo("card/a.jpg", 1);

        let scan = setup.scan(ImportSource::Folder(setup.path("card")), None);
        let (found, _) = candidates(&scan);
        let names: Vec<_> = found.iter().map(ImportCandidate::name).collect();
        assert_eq!(names, ["a.dng", "a_1.dng", "b.dng", "c.dng"]);
        let same_shot = LibraryMatch {
            photo: library("a.dng"),
            kind: MatchKind::SameShot,
            can_replace: true,
        };
        let same_content = LibraryMatch {
            kind: MatchKind::SameContent,
            ..same_shot.clone()
        };
        for expected in [
            (0, false, vec![same_shot.clone()]),
            (1, false, vec![same_shot]),
            (2, true, vec![same_content]),
            (3, false, Vec::new()),
        ] {
            let ScanUpdate::Checked {
                index,
                is_imported,
                matches,
                ..
            } = next(&scan)
            else {
                panic!("nothing else was requested");
            };
            assert_eq!((index, is_imported, matches), expected);
        }
    }

    #[test]
    fn test_names_of_the_same_shot() {
        let known = |name: &str| {
            let mut image = ImageRef::new(name.into(), 6, 4, ImageFormat::Cr3, "hash".into());
            image.captured_at = Some(NaiveDateTime::default());
            KnownPhotos::new(vec![image])
        };
        for (library, source, is_same) in [
            ("/x/IMG_1234.CR3", "/card/img_1234.cr3", true),
            ("/x/IMG_1234_2.CR3", "/card/IMG_1234.CR3", true),
            ("/x/IMG_1234.CR3", "/card/IMG_1235.CR3", false),
            // Photos of a series, taken in the same second.
            ("/x/DSC_1.CR3", "/card/DSC_2.CR3", false),
        ] {
            let known = known(library);
            let found = known.named_like(Path::new(source)).count();
            assert_eq!(found == 1, is_same, "{library} {source}");
        }
    }

    #[test]
    fn test_raw_and_jpeg_are_shown_as_one() {
        let setup = Setup::new();
        for folder in ["card", "camera/DCIM"] {
            let jpeg = setup.photo(&format!("{folder}/a.jpg"), 1);
            setup.photo(&format!("{folder}/b.jpg"), 2);
            std::fs::write(
                jpeg.with_extension("dng"),
                crate::library::pairs::sample_raw(1),
            )
            .unwrap();
        }
        let camera = crate::import::usb_camera::simulate_camera(setup.path("camera"));
        for source in [
            ImportSource::Folder(setup.path("card")),
            ImportSource::Camera(camera),
        ] {
            let scan = setup.scan(source.clone(), None);
            let (found, _) = candidates(&scan);
            scan.stop();
            let names: Vec<_> = found.iter().map(ImportCandidate::name).collect();
            assert_eq!(names, ["a.dng", "b.jpg"]);
            assert!(found[0].companion.as_ref().unwrap().ends_with("a.jpg"));
            assert_eq!(found[1].companion, None);

            // Only the RAW file at first, so the photo is not complete.
            let is_first = setup.catalog.count().unwrap() == 0;
            let report = setup.import(source.clone(), &[&found[0].path]);
            assert_eq!(report.added, usize::from(is_first), "{report:?}");
            let files: Vec<_> = found[0].files().map(PathBuf::as_path).collect();
            let report = setup.import(source, &files);
            assert_eq!(report.combined, usize::from(is_first), "{report:?}");
            assert!(report.failed.is_empty());
        }
        let photo = setup.catalog.find_by_path(&setup.path("library/a.dng"));
        let companion = photo.unwrap().unwrap().companion;
        assert_eq!(companion, Some(setup.path("library/a.jpg")));
        let scan = setup.scan(ImportSource::Folder(setup.path("card")), None);
        candidates(&scan);
        for expected in [(0, true), (1, false)] {
            let ScanUpdate::Checked {
                index, is_imported, ..
            } = next(&scan)
            else {
                panic!("nothing else was requested");
            };
            assert_eq!((index, is_imported), expected);
        }
    }

    #[test]
    fn test_thumbnails_of_cameras_are_small() {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let image = RgbImage::from_pixel(1000, 500, Rgb([9; 3]));
        image
            .write_to(&mut bytes, image::ImageFormat::Jpeg)
            .unwrap();
        let thumbnail = read_thumbnail(bytes.get_ref()).unwrap();
        assert_eq!(thumbnail.dimensions(), (384, 192));
        assert!(read_thumbnail(b"no image").is_err());
    }

    #[test]
    fn test_missing_codec_keeps_its_type_in_thumbnails() {
        use lumenark_core::CodecOperation;
        use lumenark_image::ImageError;

        let missing = MissingCodec::new(
            ImageFormat::Webp,
            CodecOperation::Open,
            "libwebp",
            "Install the WebP library and restart the app",
        );
        let error = ServiceError::Image(ImageError::MissingCodec {
            path: PathBuf::from("card/a.webp"),
            source: missing.clone(),
        });
        match thumbnail_failure(&error) {
            ThumbnailResult::MissingCodec(found) => assert_eq!(found, missing),
            other => panic!("{other:?}"),
        }
        // Anything else stays a plain failure with its message.
        let damaged = ServiceError::Io(std::io::Error::other("damaged file"));
        match thumbnail_failure(&damaged) {
            ThumbnailResult::Failed(message) => assert!(message.contains("damaged file")),
            other => panic!("{other:?}"),
        }
    }
}
