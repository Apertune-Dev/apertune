//! RAW and JPEG files of the same photo. The JPEG is a companion of the RAW photo, which has the
//! edits and the metadata of both (ADR-028).

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use lumenark_catalog::{Catalog, HistorySave, PhotoMetadata};
use lumenark_core::{DescriptionText, Flag, ImageFormat, ImageId, ImageRef};
use lumenark_image::photo_info;
use tracing::warn;

use crate::develop::history::History;
use crate::error::ServiceError;
use crate::import::photo_import::FailedFile;
use crate::metadata::sidecar::metadata_of;
use crate::open_photo::{capture_time_with_details, supported_format};

/// Files store times with a precision of up to two seconds.
const TIME_TOLERANCE_SECONDS: i64 = 2;

/// Find JPEG and HEIC files that belong to a RAW file: those with the same name in the same folder. Returns
/// the RAW file for each. Names with several RAW or JPEG files are not clear, so they are left out.
pub(crate) fn pair_files<'a>(
    paths: impl IntoIterator<Item = &'a PathBuf>,
) -> HashMap<PathBuf, PathBuf> {
    let mut names = HashMap::<_, (Vec<_>, Vec<_>)>::new();
    for path in paths {
        let Ok(format) = supported_format(path) else {
            continue;
        };
        let (raw, jpeg) = names.entry((path.parent(), stem(path))).or_default();
        if format.is_raw() {
            raw.push(path);
        } else if is_finished(format) {
            jpeg.push(path);
        }
    }
    let pairs = names.into_values().filter_map(|files| match files {
        (raw, jpeg) if raw.len() == 1 && jpeg.len() == 1 => Some((jpeg[0].clone(), raw[0].clone())),
        _ => None,
    });
    pairs.collect()
}

/// Whether cameras save photos in this format next to the RAW file. Everywhere else, “JPEG” also
/// stands for HEIC.
fn is_finished(format: ImageFormat) -> bool {
    matches!(format, ImageFormat::Jpeg | ImageFormat::Heic)
}

/// The name without its extension. Cameras always use upper case, but computers may not.
pub(crate) fn stem(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or(OsStr::new(""));
    stem.to_string_lossy().to_lowercase()
}

/// Two photos in the library that are the same shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub raw: ImageId,
    pub jpeg: ImageId,
    /// Whether the JPEG has edits that the RAW photo does not have, or both have different ratings, labels, flags, or texts. Then
    /// the user must decide.
    pub has_conflict: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Pairs {
    pub pairs: Vec<Pair>,
    /// JPEG photos that cannot be combined, because the edits of their virtual copies would be
    /// lost.
    pub with_copies: usize,
}

/// Which photo wins if both have different ratings, texts, or edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairChoice {
    Raw,
    Jpeg,
}

/// Find RAW and JPEG files of the same shot among photos of the library. They have the same name
/// and are in the same folder, or were taken at the same time.
pub fn find_pairs(catalog: &Catalog, ids: &[ImageId]) -> Result<Pairs, ServiceError> {
    let mut names = HashMap::<String, (Vec<ImageRef>, Vec<ImageRef>)>::new();
    let mut paths = HashSet::new();
    for id in ids {
        let (selected, _) = catalog.get_image(*id)?;
        if selected.companion.is_some() || !paths.insert(selected.path.clone()) {
            continue;
        }
        // The first entry has the sidecar.
        let image = catalog.find_by_path(&selected.path)?.unwrap_or(selected);
        let (raw, jpeg) = names.entry(stem(&image.path)).or_default();
        if image.format.is_raw() {
            raw.push(image);
        } else if is_finished(image.format) {
            jpeg.push(image);
        }
    }
    let mut found = Pairs::default();
    for (mut raw, mut jpeg) in names.into_values() {
        let same_folder = |a: &ImageRef, b: &ImageRef| a.path.parent() == b.path.parent();
        let mut matches = take_matches(&mut raw, &mut jpeg, same_folder);
        matches.extend(take_matches(&mut raw, &mut jpeg, is_same_time));
        for (raw, jpeg) in matches {
            if catalog.list_variants(&jpeg.path)?.len() > 1 {
                found.with_copies += 1;
                continue;
            }
            let metadata = |id| -> Result<_, ServiceError> {
                let (image, graph) = catalog.get_image(id)?;
                metadata_of(Some(catalog), (&image, &graph))
            };
            found.pairs.push(Pair {
                raw: raw.id,
                jpeg: jpeg.id,
                has_conflict: has_conflict(&metadata(raw.id)?, &metadata(jpeg.id)?),
            });
        }
    }
    Ok(found)
}

fn is_same_time(a: &ImageRef, b: &ImageRef) -> bool {
    let time = |image: &ImageRef| image.captured_at.filter(|_| image.has_capture_time);
    let times = time(a).zip(time(b));
    times.is_some_and(|(a, b)| (a - b).num_seconds().abs() <= TIME_TOLERANCE_SECONDS)
}

/// Take out photos with exactly one match in the other list.
fn take_matches(
    raw: &mut Vec<ImageRef>,
    jpeg: &mut Vec<ImageRef>,
    is_match: impl Fn(&ImageRef, &ImageRef) -> bool,
) -> Vec<(ImageRef, ImageRef)> {
    let mut matches = Vec::new();
    for photo in raw.iter() {
        let mut same = jpeg.iter().filter(|jpeg| is_match(photo, jpeg));
        if let (Some(found), None) = (same.next(), same.next())
            && raw.iter().filter(|raw| is_match(raw, found)).count() == 1
        {
            matches.push((photo.clone(), found.clone()));
        }
    }
    raw.retain(|photo| matches.iter().all(|(raw, _)| raw.id != photo.id));
    jpeg.retain(|photo| matches.iter().all(|(_, jpeg)| jpeg.id != photo.id));
    matches
}

fn has_conflict(raw: &PhotoMetadata, jpeg: &PhotoMetadata) -> bool {
    let differs = |text| {
        let (raw, jpeg) = (raw.description.text(text), jpeg.description.text(text));
        !raw.is_empty() && !jpeg.is_empty() && raw != jpeg
    };
    let texts = [
        DescriptionText::Title,
        DescriptionText::Caption,
        DescriptionText::Creator,
        DescriptionText::Copyright,
    ];
    // Both can have started with the same ones, see `ImportOptions::adjustments`.
    let has_other_edits = jpeg.edits.as_ref().is_some_and(|edits| {
        let raw = raw.edits.as_ref();
        raw.is_none_or(|raw| edits.moved_to(raw) != *raw)
    });
    has_other_edits
        || (raw.rating != 0 && jpeg.rating != 0 && raw.rating != jpeg.rating)
        || (raw.label.is_some() && jpeg.label.is_some() && raw.label != jpeg.label)
        || (raw.flag != Flag::None && jpeg.flag != Flag::None && raw.flag != jpeg.flag)
        || texts.into_iter().any(differs)
}

/// Add missing standard metadata, except for edits, and carry both comment projections.
pub(crate) fn fill_missing(metadata: &mut PhotoMetadata, other: &PhotoMetadata) {
    if metadata.rating == 0 {
        metadata.rating = other.rating;
    }
    metadata.label = metadata.label.or(other.label);
    if metadata.flag == Flag::None {
        metadata.flag = other.flag;
    }
    for names in &other.keywords {
        if !metadata.keywords.contains(names) {
            metadata.keywords.push(names.clone());
        }
    }
    metadata.description.fill(other.description.clone());
    if metadata.captured_at.is_none() && other.captured_at.is_some() {
        metadata.captured_at = other.captured_at;
        metadata.capture_time_details = other.capture_time_details.clone();
        metadata.capture_time_is_estimated = other.capture_time_is_estimated;
    }
    // The catalog merge in change_metadata/combine_photos resolves duplicate IDs atomically.
    // Keeping both projections here prevents the companion's thread from being lost.
    metadata.comments.extend(other.comments.iter().cloned());
}

/// Turn each JPEG into the companion of its RAW photo. No file is changed.
pub fn combine_pairs(
    catalog: &Catalog,
    pairs: &[Pair],
    choice: PairChoice,
) -> Result<(), ServiceError> {
    for pair in pairs {
        let (image, graph) = catalog.get_image(pair.raw)?;
        let raw = metadata_of(Some(catalog), (&image, &graph))?;
        let (other, other_graph) = catalog.get_image(pair.jpeg)?;
        let jpeg = metadata_of(Some(catalog), (&other, &other_graph))?;
        let (mut metadata, other) = match choice {
            PairChoice::Raw => (raw, jpeg),
            PairChoice::Jpeg => (jpeg, raw),
        };
        fill_missing(&mut metadata, &other);

        let edits = metadata.edits.take().filter(|_| choice == PairChoice::Jpeg);
        let Some(edits) = edits else {
            catalog.combine_photos(pair.raw, pair.jpeg, &metadata, None)?;
            continue;
        };
        let edits = edits.moved_to(&graph);
        let mut history = History::load_from(catalog, pair.raw, &graph)?;
        history.finish_step(&edits);
        let (new_entries, renamed) = history.pending_save();
        let save = HistorySave {
            graph: &edits,
            position: history.current_position(),
            new_entries: &new_entries,
            renamed: &renamed,
        };
        catalog.combine_photos(pair.raw, pair.jpeg, &metadata, Some(&save))?;
    }
    Ok(())
}

/// What separating photos did.
#[derive(Debug, Clone, Default)]
pub struct SeparateReport {
    pub separated: usize,
    /// JPEG files that could not be read. They still belong to their RAW photos.
    pub failed: Vec<FailedFile>,
}

/// Turn the companions of photos into photos of their own. They start with the same metadata and
/// folders, but without edits. No file is changed.
pub fn separate_pairs(catalog: &Catalog, ids: &[ImageId]) -> Result<SeparateReport, ServiceError> {
    let mut report = SeparateReport::default();
    for id in ids {
        let (image, graph) = catalog.get_image(*id)?;
        // Virtual copies share one, which may be separate already.
        let Some(companion) = catalog.companion_of(&image.path)? else {
            continue;
        };
        let path = companion.path;
        let info = match photo_info(&path) {
            Ok(info) => info,
            Err(e) => {
                warn!(path = %path.display(), error = %e, "Failed to separate");
                let reason = e.to_string();
                report.failed.push(FailedFile { path, reason });
                continue;
            }
        };
        let (width, height) = info.size;
        let (captured_at, has_capture_time, details) = capture_time_with_details(
            &path,
            info.exif.captured_at,
            info.exif.capture_time_is_estimated,
            info.exif.capture_time_details.clone(),
        );
        let format = supported_format(&path)?;
        let mut other = ImageRef::new(path, width, height, format, companion.file_hash);
        other.captured_at = captured_at;
        other.has_capture_time = has_capture_time;
        other.capture_time_details = details.clone();
        let mut metadata = metadata_of(Some(catalog), (&image, &graph))?;
        metadata.captured_at = captured_at;
        metadata.capture_time_is_estimated = captured_at.is_some() && !has_capture_time;
        metadata.capture_time_details = details;
        catalog.separate_photos(image.id, &other, &metadata)?;
        report.separated += 1;
    }
    Ok(report)
}

/// A small DNG file with this content.
#[cfg(test)]
pub(crate) fn sample_raw(content: u8) -> Vec<u8> {
    let mut file = include_bytes!("../../tests/data/sample-dng.bin").to_vec();
    // After everything that is read.
    file.push(content);
    file
}

#[cfg(test)]
mod tests {
    use lumenark_core::{ColorLabel, CommentId, EditGraph, PhotoComment};

    use super::*;

    struct Setup {
        dir: tempfile::TempDir,
        catalog: Catalog,
    }

    impl Setup {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
            Self { dir, catalog }
        }

        fn photo(&self, name: &str) -> ImageId {
            let path = self.dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let format = supported_format(&path).unwrap();
            if format == ImageFormat::Jpeg {
                image::RgbImage::new(6, 4).save(&path).unwrap();
            }
            let image = ImageRef::new(path, 60, 40, format, name.into());
            self.catalog.insert_image(&image).unwrap();
            image.id
        }

        fn set_time(&self, id: ImageId, second: u32) {
            let day = chrono::NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
            let metadata = PhotoMetadata {
                captured_at: day.and_hms_opt(12, 0, second),
                ..PhotoMetadata::default()
            };
            self.catalog.change_metadata(id, &metadata).unwrap();
        }

        fn image(&self, id: ImageId) -> ImageRef {
            self.catalog.get_image(id).unwrap().0
        }
    }

    #[test]
    fn test_heic_files_are_paired_like_jpeg_files() {
        let files = [
            "/1/a.CR3",
            "/1/a.HIF",
            "/1/b.dng",
            "/1/b.heic",
            "/1/b.jpg",
            "/1/c.nef",
        ];
        let pairs = pair_files(&files.map(PathBuf::from));
        // It is not clear which of two files belongs to the RAW photo.
        assert_eq!(
            pairs,
            HashMap::from([("/1/a.HIF".into(), "/1/a.CR3".into())])
        );
    }

    #[test]
    fn test_files_are_paired_by_name_and_folder() {
        let files = [
            "/1/a.CR3",
            "/1/a.jpg",
            "/2/a.JPG",
            "/2/b.nef",
            "/2/B.JPEG",
            "/3/c.cr3",
            "/3/c.dng",
            "/3/c.jpg",
            "/3/d.png",
            "/3/d.arw",
            "/3/movie.mp4",
        ];
        let files = files.map(PathBuf::from);
        let pairs = pair_files(&files);
        let expected = [("/1/a.jpg", "/1/a.CR3"), ("/2/B.JPEG", "/2/b.nef")];
        let expected = expected.map(|(jpeg, raw)| (jpeg.into(), raw.into()));
        assert_eq!(pairs, HashMap::from(expected));
    }

    #[test]
    fn test_pairs_in_other_folders_need_the_same_time() {
        let setup = Setup::new();
        let raw = setup.photo("raw/a.cr3");
        let jpeg = setup.photo("jpeg/a.jpg");
        let other = setup.photo("other/a.jpg");
        let ids = [raw, jpeg, other];
        assert!(find_pairs(&setup.catalog, &ids).unwrap().pairs.is_empty());
        for (id, second) in [(raw, 1), (jpeg, 1), (other, 9)] {
            setup.set_time(id, second);
        }
        let pair = Pair {
            raw,
            jpeg,
            has_conflict: false,
        };
        assert_eq!(find_pairs(&setup.catalog, &ids).unwrap().pairs, [pair]);
        // Not clear any more.
        setup.set_time(other, 2);
        assert!(find_pairs(&setup.catalog, &ids).unwrap().pairs.is_empty());

        setup.catalog.create_variant(jpeg).unwrap();
        let found = find_pairs(&setup.catalog, &[raw, jpeg]).unwrap();
        assert_eq!((found.pairs.len(), found.with_copies), (0, 1));
    }

    #[test]
    fn test_combine_and_separate() {
        let setup = Setup::new();
        let catalog = &setup.catalog;
        let (raw, jpeg) = (setup.photo("a.dng"), setup.photo("a.jpg"));
        let folder = catalog.create_folder(None, "Best").unwrap();
        catalog.add_to_folder(folder, &[jpeg]).unwrap();
        let metadata = PhotoMetadata {
            rating: 4,
            label: Some(ColorLabel::Red),
            keywords: vec![vec!["Italy".into(), "Rome".into()]],
            ..PhotoMetadata::default()
        };
        catalog.change_metadata(jpeg, &metadata).unwrap();
        let pairs = find_pairs(catalog, &[jpeg, raw]).unwrap().pairs;
        assert!(!pairs[0].has_conflict);
        combine_pairs(catalog, &pairs, PairChoice::Raw).unwrap();
        assert_eq!(catalog.count().unwrap(), 1);
        let photo = setup.image(raw);
        assert_eq!((photo.rating, photo.label), (4, Some(ColorLabel::Red)));
        assert_eq!(photo.companion, Some(setup.dir.path().join("a.jpg")));
        assert_eq!(catalog.keyword_names(raw).unwrap(), [["Italy", "Rome"]]);
        assert!(catalog.folder_contents().unwrap()[&folder].contains(&raw));
        assert!(find_pairs(catalog, &[raw]).unwrap().pairs.is_empty());

        let copy = catalog.create_variant(raw).unwrap().id;
        let report = separate_pairs(catalog, &[raw, copy]).unwrap();
        assert_eq!((report.separated, report.failed.len()), (1, 0));
        assert_eq!(setup.image(raw).companion, None);
        let path = setup.dir.path().join("a.jpg");
        let other = catalog.find_by_path(&path).unwrap().unwrap();
        assert_eq!((other.width, other.rating), (6, 4));
        assert_eq!(catalog.keyword_names(other.id).unwrap().len(), 1);
        assert!(catalog.folder_contents().unwrap()[&folder].contains(&other.id));

        // The file must exist, or it could not be opened.
        let pairs = find_pairs(catalog, &[raw, other.id]).unwrap().pairs;
        combine_pairs(catalog, &pairs, PairChoice::Raw).unwrap();
        std::fs::remove_file(path).unwrap();
        let report = separate_pairs(catalog, &[raw]).unwrap();
        assert_eq!((report.separated, report.failed.len()), (0, 1));
        assert!(setup.image(raw).companion.is_some());
    }

    #[test]
    fn test_combining_preserves_both_comment_threads() {
        let setup = Setup::new();
        let catalog = &setup.catalog;
        let (raw, jpeg) = (setup.photo("a.dng"), setup.photo("a.jpg"));
        let comment = |id: CommentId, body: &str, revision: u64| PhotoComment {
            id,
            author: "Ada".into(),
            body: body.into(),
            created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0)
                .unwrap()
                .with_timezone(&chrono::Utc),
            revision,
            deleted: false,
        };
        let shared = CommentId::new();
        let raw_only = comment(CommentId::new(), "RAW only", 1);
        let jpeg_only = comment(CommentId::new(), "JPEG only", 1);
        let raw_shared = comment(shared, "Older shared", 1);
        let jpeg_shared = comment(shared, "Winning shared", 2);
        catalog
            .merge_comments(raw, &[raw_only.clone(), raw_shared])
            .unwrap();
        catalog
            .merge_comments(jpeg, &[jpeg_only.clone(), jpeg_shared.clone()])
            .unwrap();

        let pairs = find_pairs(catalog, &[jpeg, raw]).unwrap().pairs;
        combine_pairs(catalog, &pairs, PairChoice::Raw).unwrap();

        assert_eq!(catalog.count().unwrap(), 1);
        let projection = catalog.comment_projection(raw).unwrap();
        assert_eq!(projection.len(), 3);
        assert!(projection.contains(&raw_only));
        assert!(projection.contains(&jpeg_only));
        assert!(projection.contains(&jpeg_shared));
        assert_eq!(catalog.comment(raw, shared).unwrap(), Some(jpeg_shared));
    }

    #[test]
    fn test_the_user_decides_about_conflicts() {
        for choice in [PairChoice::Raw, PairChoice::Jpeg] {
            let setup = Setup::new();
            let catalog = &setup.catalog;
            let (raw, jpeg) = (setup.photo("a.dng"), setup.photo("a.jpg"));
            for (id, rating, exposure) in [(raw, 2, 1.0), (jpeg, 5, 2.0)] {
                catalog.set_rating(&[id], rating).unwrap();
                let mut graph = EditGraph::new(id);
                graph.base.light.exposure = exposure;
                catalog.update_edit_graph(id, &graph).unwrap();
            }
            let pairs = find_pairs(catalog, &[raw, jpeg]).unwrap().pairs;
            assert!(pairs[0].has_conflict);
            combine_pairs(catalog, &pairs, choice).unwrap();
            let (photo, graph) = catalog.get_image(raw).unwrap();
            let expected = match choice {
                PairChoice::Raw => (2, 1.0),
                PairChoice::Jpeg => (5, 2.0),
            };
            assert_eq!((photo.rating, graph.base.light.exposure), expected);
            assert_eq!(graph.image_id, raw);
            let has_undo = catalog.list_history(raw).unwrap().len() > 1;
            assert_eq!(has_undo, choice == PairChoice::Jpeg);
        }
    }
}
