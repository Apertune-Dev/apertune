//! XMP sidecars: files next to photos that share ratings, keywords, and edits with other
//! applications.
//!
//! The catalog wins (ADR-027). Sidecars are read only when a photo is added to it or when the user
//! asks for it, and written after changes if the user wants that.

mod reimport;

use std::ffi::OsString;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use lumenark_catalog::{Catalog, PendingSidecar, PhotoMetadata};
use lumenark_core::{
    CustomMetadataField, CustomMetadataIssue, DevelopImportSummary, EditGraph, Flag, ImageFormat,
    ImageId, ImageRef,
};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::error::ServiceError;
use crate::import::photo_import::FailedFile;
use crate::library::comment_projection;
use crate::metadata::custom_metadata::custom_metadata_projection;
use crate::metadata::xmp::comments::has_newer_or_unknown as comments_have_newer_or_unknown;
use crate::metadata::xmp::{Sidecar, contains_description, read, update_with_custom};

pub use reimport::{
    DevelopReimportPreview, DevelopReimportPreviewReport, preview_develop_reimport,
    reimport_sidecars_confirmed,
};

/// How many photos are recorded as written at once.
const BATCH: usize = 50;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidecarSettings {
    /// Whether changes are written. Sidecars are always read when importing.
    pub writes: bool,
    pub naming: SidecarNaming,
}

/// How new sidecars are called. Existing ones keep their names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SidecarNaming {
    /// `photo.cr3.xmp`, so that photos with the same name do not share one.
    #[default]
    WithExtension,
    /// `photo.xmp` for RAW photos. Lightroom finds no others, and stores metadata of other
    /// formats inside of the photo.
    WithoutExtension,
}

impl SidecarNaming {
    pub const ALL: [Self; 2] = [Self::WithExtension, Self::WithoutExtension];

    pub fn name(self) -> &'static str {
        match self {
            Self::WithExtension => "photo.cr3.xmp (darktable, digiKam)",
            Self::WithoutExtension => "photo.xmp (Lightroom, Capture One)",
        }
    }
}

/// What writing sidecars did.
#[derive(Debug, Clone, Default)]
pub struct SidecarReport {
    pub written: usize,
    pub failed: Vec<FailedFile>,
    /// Photos that were not found, so nothing was written.
    pub missing: usize,
    /// Sidecars that nobody read and that contain something the catalog does not. The user must
    /// decide what happens with them.
    pub unread: Vec<(ImageId, PathBuf)>,
}

/// What saving the sidecars of chosen photos did.
#[derive(Debug, Clone, Default)]
pub struct SavedSidecars {
    /// Photos whose sidecars contain everything now.
    pub saved: Vec<ImageId>,
    /// Photos without edits, ratings, or anything else to save.
    pub empty: usize,
    /// Virtual copies, which never have a sidecar.
    pub copies: usize,
    /// Like in [`SidecarReport`].
    pub unread: Vec<(ImageId, PathBuf)>,
    pub failed: Vec<FailedFile>,
}

/// What reading sidecars again did.
#[derive(Debug, Clone, Default)]
pub struct ReimportReport {
    pub replaced: Vec<ImageId>,
    /// Photos without a sidecar, and virtual copies, which never have one.
    pub without_sidecar: usize,
    /// Photos whose sidecar has edits of another virtual copy, which were not used.
    pub edits_of_others: usize,
    /// Foreign develop compatibility results for the re-imported photos.
    pub develop: Vec<DevelopImportSummary>,
    /// Custom entries that were not applied exactly as written.
    pub custom_metadata_issues: Vec<CustomMetadataIssue>,
    /// Comment envelopes that could not be read. Other metadata was still re-imported.
    pub comment_issues: Vec<FailedFile>,
    pub failed: Vec<FailedFile>,
}

/// Whether other applications store the metadata of a format in `photo.xmp`. They write it into
/// all other files.
fn uses_short_name(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let format = ImageFormat::from_extension(extension);
    format.is_some_and(|format| format.is_raw() && format != ImageFormat::Dng)
}

fn name_for(photo: &Path, naming: SidecarNaming) -> PathBuf {
    if naming == SidecarNaming::WithoutExtension && uses_short_name(photo) {
        return photo.with_extension("xmp");
    }
    let mut name = OsString::from(photo);
    name.push(".xmp");
    PathBuf::from(name)
}

/// Existing sidecars of a photo, the latest one first. This keeps the original
/// lower/upper-case choice used by readers and writers.
fn find(photo: &Path) -> Vec<PathBuf> {
    find_impl(photo, false, |name| {
        Ok(vec![name.to_path_buf(), name.with_extension("XMP")])
    })
    .unwrap_or_else(|error| {
        // This candidate provider is infallible. Keep the reader's old behavior
        // if that ever changes; destructive workflows use `find_all` instead.
        warn!(path = %photo.display(), %error, "Failed to inspect sidecars");
        Vec::new()
    })
}

/// All existing sidecar case variants, for workflows that move the files.
/// Distinct links are retained so the caller can reject ambiguous plans.
/// Enumeration and metadata errors are returned so a destructive plan fails closed.
pub(crate) fn find_all(photo: &Path) -> std::io::Result<Vec<PathBuf>> {
    find_impl(photo, true, case_variants)
}

fn find_impl(
    photo: &Path,
    all_case_variants: bool,
    candidates: impl Fn(&Path) -> std::io::Result<Vec<PathBuf>>,
) -> std::io::Result<Vec<PathBuf>> {
    let mut names = vec![name_for(photo, SidecarNaming::WithExtension)];
    // The short name can belong to a RAW photo with the same name.
    if uses_short_name(photo) || !has_raw_sibling(photo) {
        names.push(photo.with_extension("xmp"));
    }
    let mut existing: Vec<(Option<std::time::SystemTime>, PathBuf)> = Vec::new();
    for name in names {
        for path in candidates(&name)? {
            if existing.iter().any(|(_, old)| old == &path) {
                continue;
            }
            if all_case_variants {
                match std::fs::metadata(&path) {
                    Ok(metadata) if metadata.is_file() => {}
                    Ok(_) => continue,
                    Err(error) if error.kind() == ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                }
            } else if !path.is_file() {
                continue;
            }
            let modified = path.metadata().and_then(|metadata| metadata.modified());
            existing.push((modified.ok(), path));
            if !all_case_variants {
                // Windows and macOS find both, but readers keep the first.
                break;
            }
        }
    }
    if all_case_variants {
        // Deletion replans must be deterministic, including equal timestamps.
        existing.sort_by(|(left_time, left_path), (right_time, right_path)| {
            right_time
                .cmp(left_time)
                .then_with(|| left_path.cmp(right_path))
        });
    } else {
        // Keep the reader/writer behavior: the stable sort preserves discovery
        // order when timestamps are equal.
        existing.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    }
    Ok(existing.into_iter().map(|(_, path)| path).collect())
}

/// Find every directory entry whose name differs only by ASCII case.
/// OS strings are compared directly so distinct non-UTF-8 names never collapse
/// through lossy Unicode conversion. All enumeration errors are significant to
/// a destructive workflow and are therefore returned.
fn case_variants(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!("Invalid sidecar path: {}", path.display()),
        ));
    };
    let read_parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let mut variants = Vec::new();
    for entry in std::fs::read_dir(read_parent)? {
        let entry = entry?;
        let candidate_name = entry.file_name();
        if candidate_name.as_os_str().eq_ignore_ascii_case(name) {
            variants.push(parent.join(candidate_name));
        }
    }
    Ok(variants)
}

fn has_raw_sibling(photo: &Path) -> bool {
    ImageFormat::SUPPORTED_EXTENSIONS.iter().any(|extension| {
        let names = [extension.to_string(), extension.to_uppercase()];
        names
            .map(|name| photo.with_extension(name))
            .iter()
            .any(|sibling| uses_short_name(sibling) && sibling != photo && sibling.is_file())
    })
}

pub(crate) fn is_sidecar(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xmp"))
}

/// Read the latest sidecar of a photo. `None` if it has none.
pub(crate) fn read_for(photo: &Path) -> Result<Option<(PathBuf, Sidecar)>, FailedFile> {
    let Some(path) = find(photo).into_iter().next() else {
        return Ok(None);
    };
    match read_file(&path) {
        Ok(sidecar) => {
            debug!(path = %path.display(), "Read sidecar");
            Ok(Some((path, sidecar)))
        }
        Err(e) => {
            warn!(path = %path.display(), error = %e, "Failed to read sidecar");
            let reason = e.to_string();
            Err(FailedFile { path, reason })
        }
    }
}

/// Replace standard metadata with sidecar content and merge comment threads by stable ID/revision.
///
/// This convenience API creates and immediately confirms a preview. It is only for
/// callers that already obtained explicit confirmation. Applications displaying
/// foreign mappings must call [`preview_develop_reimport`], show its report, and
/// then call [`reimport_sidecars_confirmed`], so foreign changes are never hidden.
pub fn reimport_sidecars(
    catalog: &Catalog,
    ids: &[ImageId],
) -> Result<ReimportReport, ServiceError> {
    let preview = preview_develop_reimport(catalog, ids)?;
    reimport_sidecars_confirmed(catalog, &preview)
}

/// Whether an entry is the first one of its file. There is one sidecar for a file, and it does not
/// contain virtual copies.
fn is_first(catalog: &Catalog, image: &ImageRef) -> Result<bool, ServiceError> {
    let first = catalog.find_by_path(&image.path)?;
    Ok(first.is_some_and(|first| first.id == image.id))
}

/// Whether a sidecar was written for the first entry of a photo, which was removed since then.
/// Those of other catalogs have unknown IDs, too, but belong to first entries.
fn is_of_other_copy(image: &ImageRef, sidecar: &Sidecar) -> bool {
    let id = image.id.to_string();
    image.variant > 0 && sidecar.variant.as_ref().is_some_and(|other| *other != id)
}

fn read_file_hashed(path: &Path) -> Result<(Sidecar, String), ServiceError> {
    let text = std::fs::read_to_string(path)?;
    let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
    Ok((read(&text)?, hash))
}

fn read_file(path: &Path) -> Result<Sidecar, ServiceError> {
    read_file_hashed(path).map(|(sidecar, _)| sidecar)
}

/// Copy the sidecars of a photo that was copied. Returns those that the copy has now. Existing
/// files are not replaced.
pub(crate) fn copy_all(photo: &Path, copy: &Path) -> Result<Vec<PathBuf>, FailedFile> {
    let mut copied = Vec::new();
    for path in find(photo) {
        let target = copy_name(&path, photo, copy);
        match copy_new(&path, &target) {
            Ok(true) => copied.push(path),
            Ok(false) => {}
            Err(e) => {
                let reason = format!("The sidecar was not copied: {e}");
                return Err(FailedFile { path, reason });
            }
        }
    }
    Ok(copied)
}

/// The name for a sidecar of `photo` next to its copy.
fn copy_name(sidecar: &Path, photo: &Path, copy: &Path) -> PathBuf {
    if sidecar.file_stem() == photo.file_stem() {
        copy.with_extension("xmp")
    } else {
        name_for(copy, SidecarNaming::WithExtension)
    }
}

/// Whether the copy of a photo has a sidecar with the same content as this one of the original.
pub(crate) fn is_copied(sidecar: &Path, photo: &Path, copy: &Path) -> bool {
    let copied = std::fs::read(copy_name(sidecar, photo, copy));
    matches!((std::fs::read(sidecar), copied), (Ok(a), Ok(b)) if a == b)
}

/// Returns whether the target has the same content now.
fn copy_new(from: &Path, to: &Path) -> std::io::Result<bool> {
    let content = std::fs::read(from)?;
    let file = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(to);
    match file {
        Ok(mut file) => {
            let result = file.write_all(&content).and_then(|()| file.sync_all());
            if result.is_err() {
                let _ = std::fs::remove_file(to);
            }
            result?;
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    Ok(std::fs::read(to)? == content)
}

/// Write the sidecars of all photos that changed since the last time.
///
/// Stops when `is_cancelled` is set or at `deadline`. The rest stays for the next time.
pub fn write_sidecars(
    catalog: &Catalog,
    naming: SidecarNaming,
    is_cancelled: &AtomicBool,
    deadline: Option<Instant>,
) -> Result<SidecarReport, ServiceError> {
    let mut report = SidecarReport::default();
    let is_over = || {
        is_cancelled.load(Ordering::Relaxed) || deadline.is_some_and(|time| Instant::now() > time)
    };
    while !is_over() {
        let pending = catalog.pending_sidecars(BATCH)?;
        if pending.is_empty() {
            break;
        }
        let (mut written, mut failed) = (Vec::new(), Vec::new());
        for photo in pending {
            if is_over() {
                break;
            }
            match write_one(catalog, photo, naming, &mut report) {
                Ok(()) => written.push(photo),
                Err((_, ServiceError::PhotoMissing)) => {
                    report.missing += 1;
                    failed.push(photo);
                }
                Err((_, ServiceError::UnreadSidecar(path))) => {
                    report.unread.push((photo.image, path));
                    failed.push(photo);
                }
                Err((path, e)) => {
                    warn!(path = %path.display(), error = %e, "Failed to write sidecar");
                    let reason = e.to_string();
                    report.failed.push(FailedFile { path, reason });
                    failed.push(photo);
                }
            }
        }
        catalog.finish_sidecars(&written, &failed)?;
    }
    if report.written > 0 {
        info!(count = report.written, "Wrote sidecars");
    }
    Ok(report)
}

/// Write the sidecars of these photos, even if nothing changed since the last time.
pub fn save_sidecars(
    catalog: &Catalog,
    ids: &[ImageId],
    naming: SidecarNaming,
) -> Result<SavedSidecars, ServiceError> {
    let mut report = SavedSidecars::default();
    for state in catalog.sidecar_states(ids)? {
        let (image, graph) = catalog.get_image(state.image)?;
        if !is_first(catalog, &image)? {
            report.copies += 1;
            continue;
        }
        match write_photo(catalog, state, (&image, &graph), naming) {
            Ok(Some(_)) => {
                catalog.finish_sidecars(&[state], &[])?;
                report.saved.push(image.id);
            }
            Ok(None) => report.empty += 1,
            Err(ServiceError::UnreadSidecar(path)) => report.unread.push((image.id, path)),
            Err(e) => {
                warn!(path = %image.path.display(), error = %e, "Failed to save sidecar");
                let (path, reason) = (image.path, e.to_string());
                report.failed.push(FailedFile { path, reason });
            }
        }
    }
    info!(count = report.saved.len(), "Saved sidecars");
    Ok(report)
}

fn write_one(
    catalog: &Catalog,
    pending: PendingSidecar,
    naming: SidecarNaming,
    report: &mut SidecarReport,
) -> Result<(), (PathBuf, ServiceError)> {
    let read_photo = || -> Result<_, ServiceError> {
        let (image, graph) = catalog.get_image(pending.image)?;
        Ok((is_first(catalog, &image)?, image, graph))
    };
    let (is_first, image, graph) = read_photo().map_err(|e| (PathBuf::new(), e))?;
    if !is_first {
        return Ok(());
    }
    let written = write_photo(catalog, pending, (&image, &graph), naming);
    report.written += written.map_err(|e| (image.path, e))?.unwrap_or(0);
    Ok(())
}

/// Returns the number of files that changed, or `None` if the photo needs no sidecar.
fn write_photo(
    catalog: &Catalog,
    pending: PendingSidecar,
    photo: (&ImageRef, &EditGraph),
    naming: SidecarNaming,
) -> Result<Option<usize>, ServiceError> {
    let path = &photo.0.path;
    if !path.is_file() {
        return Err(ServiceError::PhotoMissing);
    }
    let metadata = metadata_of(Some(catalog), photo)?;
    let custom = custom_metadata_projection(catalog, pending.image)?;
    let has_custom = custom.iter().any(|field| field.value.is_some());
    let mut targets = find(path);
    for target in &targets {
        let sidecar = read_file(target)?;
        if comments_have_newer_or_unknown(&sidecar.comments, &metadata.comments) {
            return Err(ServiceError::UnreadSidecar(target.clone()));
        }
        if !pending.is_known
            && (sidecar.has_unreadable_edits()
                || !sidecar.custom.issues.is_empty()
                || has_more(&sidecar.metadata, &metadata)
                || custom_has_more(&sidecar.custom.fields, &custom))
        {
            return Err(ServiceError::UnreadSidecar(target.clone()));
        }
    }
    if targets.is_empty() {
        if metadata.is_empty() && !has_custom && !catalog.has_own_description(pending.image)? {
            return Ok(None);
        }
        targets.push(name_for(path, naming));
    }
    let mut written = 0;
    for target in targets {
        let existing = match std::fs::read_to_string(&target) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let text = update_with_custom(existing.as_deref(), &metadata, pending.image, &custom)?;
        if existing.is_none_or(|existing| existing != text) {
            replace(&target, &text)?;
            written += 1;
        }
    }
    Ok(Some(written))
}

/// Whether replacing the metadata in a file would lose something.
fn has_more(file: &PhotoMetadata, catalog: &PhotoMetadata) -> bool {
    let is_known = |names: &Vec<String>| {
        let names = names.join("/").to_lowercase();
        let mut known = catalog.keywords.iter();
        known.any(|known| known.join("/").to_lowercase() == names)
    };
    let edits = |metadata: &PhotoMetadata| {
        let edits = metadata.edits.clone();
        edits.map(|graph| EditGraph {
            image_id: ImageId(Default::default()),
            ..graph
        })
    };
    let is_unrated = file.rating == 0 || file.rating == catalog.rating;
    let is_unlabeled = file.label.is_none() || file.label == catalog.label;
    let is_unflagged = file.flag == Flag::None || file.flag == catalog.flag;
    let is_unedited = file.edits.is_none() || edits(file) == edits(catalog);
    let has_same = is_unrated && is_unlabeled && is_unflagged && is_unedited;
    !has_same || !file.keywords.iter().all(is_known) || !contains_description(catalog, file)
}

/// Whether a sidecar has custom values or display metadata that the catalog does not contain.
fn custom_has_more(file: &[CustomMetadataField], catalog: &[CustomMetadataField]) -> bool {
    file.iter().any(|incoming| {
        if incoming.value.is_none() {
            return false;
        }
        let current = catalog
            .iter()
            .find(|current| current.definition.id == incoming.definition.id);
        current.is_none_or(|current| {
            incoming.value != current.value || incoming.definition != current.definition
        })
    })
}

/// What the catalog knows about a photo.
pub(crate) fn metadata_of(
    catalog: Option<&Catalog>,
    (image, graph): (&ImageRef, &EditGraph),
) -> Result<PhotoMetadata, ServiceError> {
    let keywords = catalog.map(|catalog| catalog.keyword_names(image.id));
    let mut keywords = keywords.transpose()?.unwrap_or_default();
    keywords.sort();
    let comments = match catalog {
        Some(catalog) => comment_projection(catalog, image.id)?,
        None => Vec::new(),
    };
    Ok(PhotoMetadata {
        rating: image.rating,
        label: image.label,
        flag: image.flag,
        keywords,
        edits: (!graph.is_unedited()).then(|| graph.clone()),
        description: image.description.clone(),
        captured_at: image.captured_at,
        capture_time_details: image.capture_time_details.clone(),
        capture_time_is_estimated: image.captured_at.is_some() && !image.has_capture_time,
        comments,
    })
}

/// Replace a file completely or not at all.
fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let process = std::process::id();
    // Hidden, and not a sidecar for any application.
    let partial = path.with_file_name(format!(".{name}.{process}-{number}.partial"));
    let result = std::fs::File::create_new(&partial).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    let result = result.and_then(|()| std::fs::rename(&partial, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

#[cfg(test)]
mod tests {
    use lumenark_catalog::HistorySave;
    use lumenark_core::{
        ColorLabel, CommentId, CustomFieldDefinition, CustomFieldValueUpdate, PhotoComment,
    };

    use crate::develop::history::History;

    use super::*;
    use crate::metadata::xmp::update;

    struct Setup {
        dir: tempfile::TempDir,
        catalog: Catalog,
    }

    impl Setup {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                catalog: Catalog::in_memory().unwrap(),
            }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn photo(&self, name: &str) -> ImageId {
            let path = self.path(name);
            std::fs::write(&path, name).unwrap();
            let image = ImageRef::new(path, 6, 4, ImageFormat::Cr3, name.into());
            self.catalog.insert_image(&image).unwrap();
            image.id
        }

        fn write(&self, naming: SidecarNaming) -> SidecarReport {
            write_sidecars(&self.catalog, naming, &AtomicBool::new(false), None).unwrap()
        }

        fn read(&self, name: &str) -> PhotoMetadata {
            read_file(&self.path(name)).unwrap().metadata
        }

        fn files(&self) -> Vec<String> {
            let entries = std::fs::read_dir(self.dir.path()).unwrap();
            let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<_> = names.collect();
            names.sort();
            names
        }
    }

    const LONG: SidecarNaming = SidecarNaming::WithExtension;
    const SHORT: SidecarNaming = SidecarNaming::WithoutExtension;

    fn sidecar(rating: u8, keyword: &str) -> String {
        let info = PhotoMetadata {
            rating,
            keywords: vec![vec![keyword.into()]],
            ..PhotoMetadata::default()
        };
        // Like one of another application.
        let text = update(None, &info, ImageId::new()).unwrap();
        text.replace("lumenark:Version=\"1\"", "xmp:CreatorTool=\"Other\"")
    }

    fn comment(id: CommentId, revision: u64, deleted: bool) -> PhotoComment {
        PhotoComment {
            id,
            author: "Ada".into(),
            body: format!("Comment revision {revision}"),
            created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0)
                .unwrap()
                .with_timezone(&chrono::Utc),
            revision,
            deleted,
        }
    }

    fn comment_sidecar(comments: &[PhotoComment]) -> String {
        update(
            None,
            &PhotoMetadata {
                comments: comments.to_vec(),
                ..PhotoMetadata::default()
            },
            ImageId::new(),
        )
        .unwrap()
    }

    fn replace_comment_envelope(text: &str, envelope: &str) -> String {
        let start = text.find("<lumenark:Comments>").unwrap();
        let end = text.find("</lumenark:Comments>").unwrap() + "</lumenark:Comments>".len();
        format!(
            "{}<lumenark:Comments>{envelope}</lumenark:Comments>{}",
            &text[..start],
            &text[end..]
        )
    }

    #[test]
    fn legacy_discovery_preserves_order_when_modification_times_are_equal() {
        let setup = Setup::new();
        let photo = setup.path("a.cr3");
        let long = setup.path("a.cr3.xmp");
        let short = setup.path("a.xmp");
        for path in [&photo, &long, &short] {
            std::fs::write(path, "file").unwrap();
        }
        let modified = std::time::SystemTime::now();
        for path in [&long, &short] {
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        }

        assert_eq!(find(&photo).first(), Some(&long));
    }

    #[test]
    fn destructive_discovery_fails_when_the_directory_cannot_be_read() {
        let setup = Setup::new();
        let parent = setup.path("not-a-directory");
        std::fs::write(&parent, "file").unwrap();
        let error = find_all(&parent.join("a.jpg")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotADirectory);
    }

    #[test]
    fn test_changes_are_written() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        setup.photo("b.cr3");
        assert_eq!(setup.write(LONG).written, 0);
        setup.catalog.set_rating(&[id], 3).unwrap();
        let mut graph = EditGraph::new(id);
        graph.base.light.exposure = 1.0;
        setup.catalog.update_edit_graph(id, &graph).unwrap();
        let copy = setup.catalog.create_variant(id).unwrap();
        setup.catalog.set_rating(&[copy.id], 5).unwrap();
        assert_eq!(setup.write(LONG).written, 1);
        assert_eq!(setup.files(), ["a.cr3", "a.cr3.xmp", "b.cr3"]);
        let info = setup.read("a.cr3.xmp");
        assert_eq!((info.rating, info.edits.unwrap().base), (3, graph.base));

        // Existing sidecars keep their name, and stay when nothing is left.
        setup.catalog.set_rating(&[id], 0).unwrap();
        let graph = EditGraph::new(id);
        setup.catalog.update_edit_graph(id, &graph).unwrap();
        assert_eq!(setup.write(SHORT).written, 1);
        assert_eq!(setup.files(), ["a.cr3", "a.cr3.xmp", "b.cr3"]);
        assert!(setup.read("a.cr3.xmp").is_empty());
        assert_eq!(setup.write(SHORT).written, 0);
    }

    #[test]
    fn test_short_names_belong_to_raw_photos() {
        let setup = Setup::new();
        let raw = setup.photo("a.CR3");
        let jpeg = setup.photo("a.jpg");
        setup.catalog.set_rating(&[raw], 3).unwrap();
        setup.catalog.set_rating(&[jpeg], 1).unwrap();
        setup.write(SHORT);
        assert_eq!(setup.files(), ["a.CR3", "a.jpg", "a.jpg.xmp", "a.xmp"]);
        assert_eq!(setup.read("a.xmp").rating, 3);
        assert_eq!(setup.read("a.jpg.xmp").rating, 1);
        assert_eq!(find(&setup.path("a.jpg")), [setup.path("a.jpg.xmp")]);
    }

    #[test]
    fn test_sidecars_that_nobody_read_are_not_overwritten() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let text = sidecar(4, "Rome");
        std::fs::write(setup.path("a.xmp"), &text).unwrap();
        let read_text = || std::fs::read_to_string(setup.path("a.xmp")).unwrap();
        let red = Some(ColorLabel::Red);
        setup.catalog.set_label(&[id], red).unwrap();
        let report = setup.write(LONG);
        assert_eq!(report.unread, [(id, setup.path("a.xmp"))]);
        assert_eq!((report.written, report.failed.len()), (0, 0));
        assert_eq!(read_text(), text);
        assert_eq!(setup.catalog.get_image(id).unwrap().0.rating, 0);

        // The user reads it.
        let report = reimport_sidecars(&setup.catalog, &[id]).unwrap();
        assert_eq!(report.replaced, [id]);
        let (image, _) = setup.catalog.get_image(id).unwrap();
        assert_eq!((image.rating, image.label), (4, None));
        assert_eq!(setup.write(LONG).written, 1);
        assert!(read_text().contains("CreatorTool=\"Other\""));
        assert_eq!(setup.files(), ["a.cr3", "a.xmp"]);

        // From now on, the catalog wins.
        std::fs::write(setup.path("a.xmp"), sidecar(1, "Oslo")).unwrap();
        setup.catalog.set_label(&[id], red).unwrap();
        assert_eq!(setup.write(LONG).written, 1);
        let info = setup.read("a.xmp");
        assert_eq!((info.rating, info.label), (4, red));
        assert_eq!(info.keywords, [["Rome"]]);
    }

    #[test]
    fn test_unread_sidecars_can_be_overwritten() {
        let setup = Setup::new();
        let ids = [setup.photo("a.cr3"), setup.photo("b.cr3")];
        std::fs::write(setup.path("a.cr3.xmp"), sidecar(4, "Rome")).unwrap();
        // Contains nothing else, so there is nothing to ask.
        std::fs::write(setup.path("b.cr3.xmp"), sidecar(2, "Oslo")).unwrap();
        setup.catalog.set_rating(&ids, 2).unwrap();
        let oslo = setup.catalog.create_keyword(None, "oslo").unwrap();
        setup.catalog.add_keyword(oslo, &ids).unwrap();
        let report = setup.write(LONG);
        assert_eq!((report.written, report.unread.len()), (1, 1));
        setup
            .catalog
            .allow_overwriting_sidecars(&[report.unread[0].0])
            .unwrap();
        assert_eq!(setup.write(LONG).written, 1);
        assert_eq!(setup.read("a.cr3.xmp").rating, 2);
    }

    #[test]
    fn test_chosen_photos_are_saved_with_edits() {
        let setup = Setup::new();
        let save = |ids: &[ImageId]| save_sidecars(&setup.catalog, ids, LONG).unwrap();
        let [edited, other, plain] = ["a.cr3", "b.cr3", "c.cr3"].map(|name| setup.photo(name));
        let mut graph = EditGraph::new(edited);
        graph.geometry.quarter_turns = 1;
        setup.catalog.update_edit_graph(edited, &graph).unwrap();
        setup.catalog.set_rating(&[other], 3).unwrap();
        let copy = setup.catalog.create_variant(edited).unwrap().id;

        let report = save(&[edited, plain, copy]);
        assert_eq!(report.saved, [edited]);
        assert_eq!((report.empty, report.copies), (1, 1));
        // Only the chosen photo has one, and it contains the edits.
        assert!(setup.files().contains(&"a.cr3.xmp".into()));
        assert!(!setup.files().contains(&"b.cr3.xmp".into()));
        assert_eq!(setup.read("a.cr3.xmp").edits, Some(graph));

        // Works again if the file was deleted, although nothing changed.
        std::fs::remove_file(setup.path("a.cr3.xmp")).unwrap();
        assert_eq!(save(&[edited]).saved, [edited]);
        assert!(setup.path("a.cr3.xmp").is_file());

        std::fs::remove_file(setup.path("b.cr3")).unwrap();
        let report = save(&[other, edited]);
        assert_eq!((report.failed.len(), report.saved), (1, vec![edited]));
    }

    #[test]
    fn test_saving_asks_before_overwriting_unread_sidecars() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let text = sidecar(4, "Rome");
        std::fs::write(setup.path("a.xmp"), &text).unwrap();
        // Also without any change in the catalog.
        let save = || save_sidecars(&setup.catalog, &[id], LONG).unwrap();
        assert_eq!(save().unread, [(id, setup.path("a.xmp"))]);
        assert_eq!(std::fs::read_to_string(setup.path("a.xmp")).unwrap(), text);

        setup.catalog.allow_overwriting_sidecars(&[id]).unwrap();
        assert_eq!(save().saved, [id]);
        assert_eq!(setup.read("a.xmp").rating, 0);
        assert_eq!(setup.files(), ["a.cr3", "a.xmp"]);
    }

    #[test]
    fn test_comment_only_sidecar_contains_the_complete_projection() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let original = std::fs::read(setup.path("a.cr3")).unwrap();
        let active = comment(CommentId::new(), 1, false);
        let deleted = comment(CommentId::new(), 2, true);
        setup
            .catalog
            .merge_comments(id, &[active.clone(), deleted.clone()])
            .unwrap();

        let report = setup.write(LONG);
        assert_eq!(report.written, 1);
        assert_eq!(std::fs::read(setup.path("a.cr3")).unwrap(), original);
        let sidecar = read_file(&setup.path("a.cr3.xmp")).unwrap();
        let mut expected = vec![active, deleted];
        expected.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        assert_eq!(sidecar.metadata.comments, expected);
        assert!(sidecar.comments.issue.is_none());
    }

    #[test]
    fn test_comment_write_guard_blocks_unknown_newer_and_damaged_sidecars() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let original = comment(CommentId::new(), 1, false);
        setup
            .catalog
            .merge_comments(id, std::slice::from_ref(&original))
            .unwrap();
        // Establish a known sidecar, then simulate a collaborator editing it.
        assert_eq!(setup.write(LONG).written, 1);
        setup.catalog.allow_overwriting_sidecars(&[id]).unwrap();
        let path = setup.path("a.cr3.xmp");

        let unknown = comment(CommentId::new(), 1, false);
        let text = comment_sidecar(&[original.clone(), unknown]);
        std::fs::write(&path, &text).unwrap();
        let report = save_sidecars(&setup.catalog, &[id], LONG).unwrap();
        assert_eq!(report.unread, [(id, path.clone())]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        let mut newer = original.clone();
        newer.revision = 2;
        newer.body = "Collaborator edit".into();
        let text = comment_sidecar(&[newer]);
        std::fs::write(&path, &text).unwrap();
        let report = save_sidecars(&setup.catalog, &[id], LONG).unwrap();
        assert_eq!(report.unread, [(id, path.clone())]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        let damaged = replace_comment_envelope(&text, "not JSON");
        std::fs::write(&path, &damaged).unwrap();
        let report = save_sidecars(&setup.catalog, &[id], LONG).unwrap();
        assert_eq!(report.unread, [(id, path.clone())]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
    }

    #[test]
    fn test_comment_write_guard_allows_identical_and_losing_entries() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let original = comment(CommentId::new(), 1, false);
        let mut current = original.clone();
        current.revision = 2;
        current.body = "Catalog wins".into();
        setup
            .catalog
            .merge_comments(id, &[current.clone()])
            .unwrap();
        setup.catalog.allow_overwriting_sidecars(&[id]).unwrap();
        let path = setup.path("a.cr3.xmp");

        for entries in [vec![current.clone()], vec![original]] {
            std::fs::write(&path, comment_sidecar(&entries)).unwrap();
            let report = save_sidecars(&setup.catalog, &[id], LONG).unwrap();
            assert_eq!(report.saved, [id]);
            assert!(report.unread.is_empty());
            assert_eq!(setup.read("a.cr3.xmp").comments, [current.clone()]);
        }
    }

    #[test]
    fn test_comment_reimport_merges_in_both_directions() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let shared = CommentId::new();
        let mut catalog_winner = comment(shared, 2, false);
        catalog_winner.body = "Catalog revision".into();
        let catalog_only = comment(CommentId::new(), 1, false);
        setup
            .catalog
            .merge_comments(id, &[catalog_winner.clone(), catalog_only.clone()])
            .unwrap();
        let mut sidecar_loser = comment(shared, 1, false);
        sidecar_loser.body = "Older sidecar revision".into();
        let sidecar_only = comment(CommentId::new(), 1, false);
        let path = setup.path("a.cr3.xmp");
        std::fs::write(
            &path,
            comment_sidecar(&[sidecar_loser, sidecar_only.clone()]),
        )
        .unwrap();

        let report = reimport_sidecars(&setup.catalog, &[id]).unwrap();
        assert_eq!(report.replaced, [id]);
        assert!(report.comment_issues.is_empty());
        let projection = setup.catalog.comment_projection(id).unwrap();
        assert!(projection.contains(&catalog_winner));
        assert!(projection.contains(&catalog_only));
        assert!(projection.contains(&sidecar_only));
        assert_eq!(
            setup.catalog.comment(id, shared).unwrap().unwrap().body,
            "Catalog revision"
        );

        // A newer sidecar revision wins on a later explicit re-import, while comments
        // unique to the catalog remain present.
        let mut sidecar_winner = comment(shared, 3, false);
        sidecar_winner.body = "Newer sidecar revision".into();
        std::fs::write(&path, comment_sidecar(&[sidecar_winner.clone()])).unwrap();
        reimport_sidecars(&setup.catalog, &[id]).unwrap();
        let projection = setup.catalog.comment_projection(id).unwrap();
        assert!(projection.contains(&sidecar_winner));
        assert!(projection.contains(&catalog_only));
        assert!(projection.contains(&sidecar_only));
    }

    #[test]
    fn test_damaged_comment_reimport_reports_issue_and_keeps_standard_metadata() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let existing = comment(CommentId::new(), 1, false);
        setup
            .catalog
            .merge_comments(id, std::slice::from_ref(&existing))
            .unwrap();
        let incoming = comment(CommentId::new(), 1, false);
        let text = update(
            None,
            &PhotoMetadata {
                rating: 4,
                comments: vec![incoming],
                ..PhotoMetadata::default()
            },
            ImageId::new(),
        )
        .unwrap();
        let damaged = replace_comment_envelope(&text, "not JSON");
        let path = setup.path("a.cr3.xmp");
        std::fs::write(&path, damaged).unwrap();

        let report = reimport_sidecars(&setup.catalog, &[id]).unwrap();
        assert_eq!(report.replaced, [id]);
        assert_eq!(report.comment_issues.len(), 1);
        assert_eq!(report.comment_issues[0].path, path);
        assert_eq!(setup.catalog.get_image(id).unwrap().0.rating, 4);
        assert_eq!(setup.catalog.comment_projection(id).unwrap(), [existing]);
    }

    #[test]
    fn test_reimported_edits_can_be_undone() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let mut graph = EditGraph::new(id);
        graph.base.light.exposure = 1.0;
        setup.catalog.update_edit_graph(id, &graph).unwrap();
        setup.write(LONG);
        let edited = graph.clone();
        graph.base.light.exposure = 2.0;
        setup.catalog.update_edit_graph(id, &graph).unwrap();
        let copy = setup.catalog.create_variant(id).unwrap().id;
        let missing = setup.photo("b.cr3");

        let ids = [id, copy, missing];
        let report = reimport_sidecars(&setup.catalog, &ids).unwrap();
        assert_eq!((report.replaced, report.without_sidecar), (vec![id], 2));
        let (_, current) = setup.catalog.get_image(id).unwrap();
        assert_eq!(current, edited);
        let mut history = History::load_from(&setup.catalog, id, &current).unwrap();
        assert!(history.undo().is_some());
        // Without edits of Lumenark in the file, those in the catalog stay.
        std::fs::write(setup.path("a.cr3.xmp"), sidecar(3, "Rome")).unwrap();
        reimport_sidecars(&setup.catalog, &[id]).unwrap();
        assert_eq!(setup.catalog.get_image(id).unwrap().1, edited);
    }

    fn foreign_sidecar(exposure: &str) -> String {
        format!(
            r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   xmlns:foreign="urn:lumenark:test:foreign"
   crs:ProcessVersion="6.7" crs:Version="15.4" crs:Exposure2012="{exposure}"
   crs:Dehaze="+10" crs:FutureSetting="keep" foreign:Owner="foreign">
  <crs:MaskGroupBasedCorrections><rdf:Seq><rdf:li crs:What="Correction"/></rdf:Seq></crs:MaskGroupBasedCorrections>
 </rdf:Description>
</rdf:RDF>"#
        )
    }

    #[test]
    fn foreign_reimport_previews_and_merges_only_mapped_fields() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let mut current = EditGraph::new(id);
        current.base.light.exposure = 0.25;
        current.base.light.contrast = 15.0;
        current.geometry.quarter_turns = 1;
        setup.catalog.update_edit_graph(id, &current).unwrap();
        let save = HistorySave {
            graph: &current,
            position: 1,
            new_entries: &[(1, None, current.clone())],
            renamed: &[],
        };
        setup.catalog.save_history(id, &save).unwrap();
        let sidecar_path = setup.path("a.cr3.xmp");
        let original_sidecar = foreign_sidecar("1.5");
        std::fs::write(&sidecar_path, &original_sidecar).unwrap();
        let original_photo = std::fs::read(setup.path("a.cr3")).unwrap();

        let preview = preview_develop_reimport(&setup.catalog, &[id]).unwrap();
        assert_eq!(preview.photos.len(), 1);
        let item = &preview.photos[0];
        let outcome = item.develop.as_ref().unwrap();
        assert!(item.native_graph.is_none());
        assert_eq!(outcome.report.mapped.len(), 1);
        assert_eq!(outcome.report.mapped[0].before, 0.25);
        assert_eq!(outcome.report.mapped[0].after, 1.5);
        assert!(
            outcome
                .report
                .issues
                .iter()
                .any(|issue| issue.property == "crs:Dehaze")
        );
        assert!(
            outcome
                .report
                .issues
                .iter()
                .any(|issue| issue.property == "crs:FutureSetting")
        );
        // Cancellation is simply not confirming the preview.
        assert_eq!(setup.catalog.get_image(id).unwrap().1, current);
        assert_eq!(
            std::fs::read_to_string(&sidecar_path).unwrap(),
            original_sidecar
        );

        let report = reimport_sidecars_confirmed(&setup.catalog, &preview).unwrap();
        assert_eq!(report.replaced, [id]);
        assert_eq!(report.develop.len(), 1);
        assert!(report.develop[0].applied);
        let (_, graph) = setup.catalog.get_image(id).unwrap();
        assert_eq!(graph.base.light.exposure, 1.5);
        assert_eq!(
            graph.base.light.contrast, 15.0,
            "unmapped catalog edits stay"
        );
        assert_eq!(graph.geometry.quarter_turns, 1, "geometry stays");
        let mut history = History::load_from(&setup.catalog, id, &graph).unwrap();
        assert_eq!(history.undo().unwrap().base.light.exposure, 0.25);
        assert_eq!(std::fs::read(setup.path("a.cr3")).unwrap(), original_photo);
        assert_eq!(
            std::fs::read_to_string(&sidecar_path).unwrap(),
            original_sidecar
        );

        // A later Lumenark projection keeps every foreign value and structure.
        setup.write(LONG);
        let written = std::fs::read_to_string(&sidecar_path).unwrap();
        for part in [
            "crs:Dehaze=\"+10\"",
            "crs:FutureSetting=\"keep\"",
            "foreign:Owner=\"foreign\"",
            "<rdf:li crs:What=\"Correction\"/>",
        ] {
            assert!(written.contains(part), "missing {part}");
        }
    }

    #[test]
    fn stale_foreign_preview_aborts_the_whole_batch_before_writes() {
        let setup = Setup::new();
        let first = setup.photo("a.cr3");
        let second = setup.photo("b.cr3");
        std::fs::write(setup.path("a.cr3.xmp"), foreign_sidecar("1")).unwrap();
        std::fs::write(setup.path("b.cr3.xmp"), foreign_sidecar("2")).unwrap();
        let preview = preview_develop_reimport(&setup.catalog, &[first, second]).unwrap();
        assert_eq!(preview.photos.len(), 2);
        std::fs::write(setup.path("b.cr3.xmp"), foreign_sidecar("3")).unwrap();

        let error = reimport_sidecars_confirmed(&setup.catalog, &preview).unwrap_err();
        assert!(matches!(error, ServiceError::ReimportChanged(_)));
        assert_eq!(
            setup
                .catalog
                .get_image(first)
                .unwrap()
                .1
                .base
                .light
                .exposure,
            0.0
        );
        assert_eq!(
            setup
                .catalog
                .get_image(second)
                .unwrap()
                .1
                .base
                .light
                .exposure,
            0.0
        );
    }

    #[test]
    fn metadata_only_catalog_changes_also_stale_a_preview() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        std::fs::write(setup.path("a.cr3.xmp"), foreign_sidecar("1")).unwrap();
        let preview = preview_develop_reimport(&setup.catalog, &[id]).unwrap();
        setup.catalog.set_rating(&[id], 4).unwrap();

        let error = reimport_sidecars_confirmed(&setup.catalog, &preview).unwrap_err();
        assert!(matches!(error, ServiceError::ReimportChanged(_)));
        assert_eq!(setup.catalog.get_image(id).unwrap().0.rating, 4);
        assert_eq!(
            setup.catalog.get_image(id).unwrap().1.base.light.exposure,
            0.0
        );
    }

    #[test]
    fn custom_metadata_changes_also_stale_a_preview() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let definition = setup
            .catalog
            .create_custom_field(&CustomFieldDefinition::new("Client", "com.example"))
            .unwrap();
        let update = |value: &str| CustomFieldValueUpdate {
            image_id: id,
            field_id: definition.id,
            value: Some(value.into()),
        };
        setup
            .catalog
            .set_custom_field_values(&[update("Sidecar")])
            .unwrap();
        assert_eq!(setup.write(LONG).written, 1);
        let preview = preview_develop_reimport(&setup.catalog, &[id]).unwrap();
        setup
            .catalog
            .set_custom_field_values(&[update("Catalog edit")])
            .unwrap();

        let error = reimport_sidecars_confirmed(&setup.catalog, &preview).unwrap_err();
        assert!(matches!(error, ServiceError::ReimportChanged(_)));
        assert_eq!(
            setup.catalog.custom_field_values(id).unwrap()[&definition.id],
            "Catalog edit"
        );
    }

    #[test]
    fn native_graph_wins_over_foreign_mapping_during_reimport() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let mut native = EditGraph::new(id);
        native.base.light.exposure = 2.0;
        let metadata = PhotoMetadata {
            edits: Some(native.clone()),
            ..PhotoMetadata::default()
        };
        let text = update(None, &metadata, id).unwrap();
        let text = text.replace(
            "xmp:Rating=",
            "xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\" crs:ProcessVersion=\"6.7\" crs:Exposure2012=\"0.5\" xmp:Rating=",
        );
        std::fs::write(setup.path("a.cr3.xmp"), text).unwrap();

        let preview = preview_develop_reimport(&setup.catalog, &[id]).unwrap();
        let item = &preview.photos[0];
        assert_eq!(item.native_graph, Some(native.clone()));
        let outcome = item.develop.as_ref().unwrap();
        assert!(!outcome.report.applicable);
        assert!(
            outcome
                .report
                .issues
                .iter()
                .any(|issue| { issue.kind == lumenark_core::DevelopIssueKind::NativeGraphPresent })
        );
        reimport_sidecars_confirmed(&setup.catalog, &preview).unwrap();
        assert_eq!(setup.catalog.get_image(id).unwrap().1, native);
    }

    #[test]
    fn test_copies_do_not_get_edits_of_the_removed_first_entry() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let mut graph = EditGraph::new(id);
        graph.base.light.exposure = 1.0;
        setup.catalog.update_edit_graph(id, &graph).unwrap();
        setup.catalog.set_rating(&[id], 4).unwrap();
        setup.write(LONG);
        let copy = setup.catalog.create_variant(id).unwrap().id;
        let own = EditGraph::new(copy);
        setup.catalog.update_edit_graph(copy, &own).unwrap();
        setup.catalog.set_rating(&[copy], 1).unwrap();
        setup.catalog.delete_images(&[id]).unwrap();

        let report = reimport_sidecars(&setup.catalog, &[copy]).unwrap();
        assert_eq!((report.replaced, report.edits_of_others), (vec![copy], 1));
        let (image, graph) = setup.catalog.get_image(copy).unwrap();
        assert_eq!((image.rating, graph), (4, own));

        // The first entry in another catalog has another ID, but uses all of it.
        setup.catalog.delete_images(&[copy]).unwrap();
        let id = setup.photo("a.cr3");
        let report = reimport_sidecars(&setup.catalog, &[id]).unwrap();
        assert_eq!(report.edits_of_others, 0);
        let (_, graph) = setup.catalog.get_image(id).unwrap();
        assert_eq!(graph.base.light.exposure, 1.0);
    }

    #[test]
    fn test_failures_do_not_stop_others_or_repeat() {
        let setup = Setup::new();
        let ids = ["a.cr3", "b.cr3", "c.cr3"].map(|name| setup.photo(name));
        std::fs::write(setup.path("a.cr3.xmp"), "damaged").unwrap();
        std::fs::remove_file(setup.path("b.cr3")).unwrap();
        setup.catalog.set_flag(&ids, Flag::Pick).unwrap();
        let report = setup.write(LONG);
        assert_eq!((report.written, report.failed.len()), (1, 1));
        assert_eq!(report.missing, 1);
        let text = std::fs::read_to_string(setup.path("a.cr3.xmp")).unwrap();
        assert_eq!(text, "damaged");
        let again = setup.write(LONG);
        assert_eq!((again.failed.len(), again.missing), (0, 0));
        setup.photo("d.cr3");
        std::fs::remove_file(setup.path("a.cr3.xmp")).unwrap();
        setup.catalog.retry_sidecars().unwrap();
        let report = setup.write(LONG);
        assert_eq!((report.written, report.missing), (1, 1));
    }

    #[test]
    fn test_can_be_stopped() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        setup.catalog.set_rating(&[id], 1).unwrap();
        let stopped = AtomicBool::new(true);
        let report = write_sidecars(&setup.catalog, LONG, &stopped, None).unwrap();
        assert_eq!(report.written, 0);
        assert_eq!(setup.write(LONG).written, 1);
    }

    #[test]
    fn test_sidecars_are_copied_with_photos() {
        let setup = Setup::new();
        setup.photo("a.cr3");
        std::fs::write(setup.path("a.xmp"), "short").unwrap();
        std::fs::write(setup.path("a.cr3.xmp"), "long").unwrap();
        std::fs::write(setup.path("b.xmp"), "other").unwrap();
        let copied = copy_all(&setup.path("a.cr3"), &setup.path("b.cr3")).unwrap();
        assert_eq!(copied, [setup.path("a.cr3.xmp")]);
        let read = |name| std::fs::read_to_string(setup.path(name)).unwrap();
        assert_eq!(
            (read("b.cr3.xmp"), read("b.xmp")),
            ("long".into(), "other".into())
        );
    }

    #[test]
    fn test_metadata_of_keeps_legacy_details_unread() {
        let setup = Setup::new();
        let id = setup.photo("legacy.cr3");
        let time = chrono::DateTime::UNIX_EPOCH.naive_utc();
        setup
            .catalog
            .set_capture_times(&[(
                id,
                lumenark_catalog::CaptureTimeUpdate {
                    time,
                    is_known: true,
                    details: None,
                },
            )])
            .unwrap();
        let (image, graph) = setup.catalog.get_image(id).unwrap();
        let metadata = metadata_of(Some(&setup.catalog), (&image, &graph)).unwrap();
        assert_eq!(metadata.captured_at, Some(time));
        assert_eq!(metadata.capture_time_details, None);
    }

    #[test]
    fn test_descriptions_of_users_need_a_sidecar() {
        let setup = Setup::new();
        let ids = ["a.cr3", "b.cr3"].map(|name| setup.photo(name));
        let found = PhotoMetadata {
            description: lumenark_core::Description {
                creator: Some("Camera".into()),
                ..Default::default()
            },
            ..PhotoMetadata::default()
        };
        for id in ids {
            let hash = setup.catalog.image(id).unwrap().file_hash;
            setup.catalog.fill_description(id, &found, &hash).unwrap();
        }
        let remove = |_: &ImageRef, description: &mut lumenark_core::Description| {
            description.set_text(lumenark_core::DescriptionText::Creator, "");
        };
        setup
            .catalog
            .change_descriptions(&ids[..1], remove)
            .unwrap();
        assert_eq!(setup.write(LONG).written, 1);
        assert_eq!(setup.files(), ["a.cr3", "a.cr3.xmp", "b.cr3"]);
        let description = setup.read("a.cr3.xmp").description;
        assert_eq!(description.creator.as_deref(), Some(""));
        assert_eq!(setup.write(LONG).written, 0);
    }

    #[test]
    fn custom_sidecars_round_trip_without_touching_originals_or_other_variants() {
        let setup = Setup::new();
        let id = setup.photo("a.cr3");
        let photo_path = setup.path("a.cr3");
        let sidecar_path = setup.path("a.cr3.xmp");
        let original = std::fs::read(&photo_path).unwrap();
        let definition = setup
            .catalog
            .create_custom_field(&CustomFieldDefinition::new("Client", "com.example"))
            .unwrap();
        let value = |value: &str| CustomFieldValueUpdate {
            image_id: id,
            field_id: definition.id,
            value: Some(value.into()),
        };
        setup
            .catalog
            .set_custom_field_values(&[value("Acme")])
            .unwrap();
        let report = setup.write(LONG);
        assert_eq!(report.written, 1);
        assert!(report.failed.is_empty() && report.unread.is_empty());
        assert_eq!(std::fs::read(&photo_path).unwrap(), original);

        // A later Lumenark write keeps an unrelated description and namespace byte-for-byte.
        let foreign = std::fs::read_to_string(&sidecar_path)
            .unwrap()
            .replace(
                "</rdf:RDF>",
                "<rdf:Description xmlns:foreign=\"urn:foreign\" foreign:Keep=\"yes\"><foreign:Nested>keep</foreign:Nested></rdf:Description></rdf:RDF>",
            );
        std::fs::write(&sidecar_path, foreign).unwrap();
        setup
            .catalog
            .set_custom_field_values(&[value("Changed")])
            .unwrap();
        assert_eq!(setup.write(LONG).written, 1);
        let written = std::fs::read_to_string(&sidecar_path).unwrap();
        assert!(written.contains("foreign:Keep=\"yes\""));
        assert!(written.contains("<foreign:Nested>keep</foreign:Nested>"));

        // Explicit re-import restores the sidecar value, but a field absent from it is untouched.
        let later = setup
            .catalog
            .create_custom_field(&CustomFieldDefinition::new("Later", "org.example"))
            .unwrap();
        setup
            .catalog
            .set_custom_field_values(&[CustomFieldValueUpdate {
                image_id: id,
                field_id: later.id,
                value: Some("keep".into()),
            }])
            .unwrap();
        let report = reimport_sidecars(&setup.catalog, &[id]).unwrap();
        assert_eq!(report.replaced, [id]);
        assert!(report.custom_metadata_issues.is_empty());
        let values = setup.catalog.custom_field_values(id).unwrap();
        assert_eq!(values[&definition.id], "Changed");
        assert_eq!(values[&later.id], "keep");

        // The sidecar contains Changed after the last write, so edit the catalog once more before
        // checking restoration. Virtual copies never read or write the base variant's sidecar.
        setup
            .catalog
            .set_custom_field_values(&[value("Catalog edit")])
            .unwrap();
        let report = reimport_sidecars(&setup.catalog, &[id]).unwrap();
        assert_eq!(report.replaced, [id]);
        assert_eq!(
            setup.catalog.custom_field_values(id).unwrap()[&definition.id],
            "Changed"
        );
        let copy = setup.catalog.create_variant(id).unwrap().id;
        setup
            .catalog
            .set_custom_field_values(&[CustomFieldValueUpdate {
                image_id: copy,
                field_id: definition.id,
                value: Some("copy".into()),
            }])
            .unwrap();
        let saved = save_sidecars(&setup.catalog, &[copy], LONG).unwrap();
        assert_eq!(saved.copies, 1);
        let reimported = reimport_sidecars(&setup.catalog, &[copy]).unwrap();
        assert_eq!(reimported.without_sidecar, 1);
        assert_eq!(
            setup.catalog.custom_field_values(copy).unwrap()[&definition.id],
            "copy"
        );
        assert_eq!(std::fs::read(&photo_path).unwrap(), original);
    }
}
