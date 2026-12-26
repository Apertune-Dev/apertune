use std::collections::BTreeMap;
use std::fs::File;
use std::sync::atomic::AtomicBool;

use image::{Rgb, RgbImage};
use lumenark_core::{
    CommentId, CustomFieldDefinition, CustomFieldValueUpdate, CustomMetadataIssueKind, Folder,
    PhotoComment, PhotoFilter, Place,
};

use super::*;
use crate::library::Library;
use crate::metadata::sidecar;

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

    fn path(&self, path: &str) -> PathBuf {
        // With the separators of the system, like the paths in the catalog.
        self.dir.path().join(path.split('/').collect::<PathBuf>())
    }

    /// Create a photo. Photos of the same shade have the same content.
    fn photo(&self, path: &str, shade: u8) -> PathBuf {
        let path = self.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let image = RgbImage::from_pixel(6, 4, Rgb([shade; 3]));
        image.save(&path).unwrap();
        path
    }

    fn raw(&self, path: &str, content: u8) -> PathBuf {
        let path = self.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, crate::library::pairs::sample_raw(content)).unwrap();
        path
    }

    fn options(&self, source: &str) -> ImportOptions {
        ImportOptions {
            source: ImportSource::Folder(self.path(source)),
            include_subfolders: true,
            selection: None,
            destination: None,
            folder: None,
            new_folder: None,
            recreate_folders: false,
            template: DescriptionTemplate::default(),
            combines_pairs: true,
            adjustments: None,
            keywords: Vec::new(),
            duplicates: HashMap::new(),
            comparison: ImportComparison::default(),
        }
    }

    fn options_to(&self, source: &str, remove_source: bool) -> ImportOptions {
        let destination = Destination {
            path: self.path("library"),
            by_date: false,
            remove_source,
        };
        ImportOptions {
            destination: Some(destination),
            ..self.options(source)
        }
    }

    fn import(&self, options: ImportOptions) -> ImportReport {
        if matches!(options.source, ImportSource::Camera(_)) {
            let job = crate::import::jobs::run_new(&self.catalog, &options);
            return job.unwrap().report();
        }
        let job = ImportJob::new(&self.catalog, options).unwrap();
        job.run(&ImportProgress::default()).unwrap()
    }

    fn catalog_paths(&self) -> Vec<PathBuf> {
        let images = self.catalog.list_images().unwrap();
        let mut paths: Vec<_> = images.into_iter().map(|image| image.path).collect();
        paths.sort();
        paths
    }
}

fn comment(id: CommentId, body: &str) -> PhotoComment {
    PhotoComment {
        id,
        author: "Ada".into(),
        body: body.into(),
        created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0)
            .unwrap()
            .with_timezone(&chrono::Utc),
        revision: 1,
        deleted: false,
    }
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
fn test_keywords_and_edits_for_new_photos() {
    let setup = Setup::new();
    let known = setup.photo("in/known.png", 1);
    assert_eq!(setup.import(setup.options("in")).added, 1);
    let new = setup.photo("in/new.png", 2);
    let edited = setup.photo("in/edited.png", 3);
    let mut own = EditGraph::new(lumenark_core::ImageId::new());
    own.base.light.exposure = -1.0;
    let metadata = lumenark_catalog::PhotoMetadata {
        keywords: vec![vec!["own".into()]],
        edits: Some(own),
        ..Default::default()
    };
    let text =
        crate::metadata::xmp::update(None, &metadata, lumenark_core::ImageId::new()).unwrap();
    std::fs::write(setup.path("in/edited.png.xmp"), text).unwrap();

    let mut adjusted = EditGraph::new(lumenark_core::ImageId::new());
    adjusted.base.light.exposure = 1.0;
    let options = ImportOptions {
        adjustments: CopiedAdjustments::from_graph(&adjusted),
        keywords: crate::parse_keywords("Client/X, own"),
        ..setup.options("in")
    };
    let report = setup.import(options);
    assert_eq!((report.added, report.duplicates), (2, 1), "{report:?}");

    let photo = |path: &Path| {
        let id = setup.catalog.find_by_path(path).unwrap().unwrap().id;
        let (image, graph) = setup.catalog.get_image(id).unwrap();
        let metadata = metadata_of(Some(&setup.catalog), (&image, &graph)).unwrap();
        (id, graph, metadata.keywords)
    };
    let expected = [vec!["Client".to_string(), "X".into()], vec!["own".into()]];
    let (id, graph, keywords) = photo(&new);
    assert_eq!(
        (graph.base.light.exposure, &keywords[..]),
        (1.0, &expected[..])
    );
    let mut history = crate::History::load_from(&setup.catalog, id, &graph).unwrap();
    let before = history.undo().unwrap();
    assert_eq!(before, EditGraph::new(id));

    let (id, graph, keywords) = photo(&edited);
    assert_eq!(
        (graph.base.light.exposure, &keywords[..]),
        (-1.0, &expected[..])
    );
    // Its file does not contain the new keyword.
    let pending = setup.catalog.pending_sidecars(9).unwrap();
    assert!(pending.iter().any(|sidecar| sidecar.image == id));

    let (id, graph, keywords) = photo(&known);
    assert_eq!(graph, EditGraph::new(id));
    assert!(keywords.is_empty());
}

#[test]
fn test_comment_import_and_damaged_envelope_report() {
    let setup = Setup::new();
    let first_path = setup.photo("in/first.png", 1);
    let first = comment(CommentId::new(), "First comment");
    let text = crate::metadata::xmp::update(
        None,
        &lumenark_catalog::PhotoMetadata {
            rating: 3,
            comments: vec![first.clone()],
            ..Default::default()
        },
        lumenark_core::ImageId::new(),
    )
    .unwrap();
    std::fs::write(setup.path("in/first.png.xmp"), text).unwrap();

    let report = setup.import(setup.options("in"));
    assert_eq!(report.added, 1);
    assert!(report.comment_issues.is_empty());
    let first_id = setup.catalog.find_by_path(&first_path).unwrap().unwrap().id;
    assert_eq!(
        setup.catalog.comments(first_id).unwrap(),
        std::slice::from_ref(&first)
    );

    // A damaged envelope is nonfatal for standard metadata and never partially imports
    // its entries. The already-known path retains its catalog thread.
    let second_path = setup.photo("in/second.png", 2);
    let second = comment(CommentId::new(), "Must not be partially imported");
    let text = crate::metadata::xmp::update(
        None,
        &lumenark_catalog::PhotoMetadata {
            rating: 4,
            comments: vec![second],
            ..Default::default()
        },
        lumenark_core::ImageId::new(),
    )
    .unwrap();
    let damaged = replace_comment_envelope(&text, "not JSON");
    std::fs::write(setup.path("in/second.png.xmp"), damaged).unwrap();
    let replacement = comment(CommentId::new(), "Existing paths do not adopt this");
    let replacement_text = crate::metadata::xmp::update(
        None,
        &lumenark_catalog::PhotoMetadata {
            comments: vec![replacement],
            ..Default::default()
        },
        lumenark_core::ImageId::new(),
    )
    .unwrap();
    std::fs::write(setup.path("in/first.png.xmp"), replacement_text).unwrap();

    let report = setup.import(setup.options("in"));
    assert_eq!(report.added, 1);
    assert_eq!(report.duplicates, 1);
    assert_eq!(report.comment_issues.len(), 1);
    assert_eq!(
        report.comment_issues[0].path,
        setup.path("in/second.png.xmp")
    );
    let second_id = setup
        .catalog
        .find_by_path(&second_path)
        .unwrap()
        .unwrap()
        .id;
    assert_eq!(setup.catalog.get_image(second_id).unwrap().0.rating, 4);
    assert!(setup.catalog.comments(second_id).unwrap().is_empty());
    assert_eq!(setup.catalog.comments(first_id).unwrap(), [first]);
}

#[test]
fn test_duplicates_are_kept_or_replace_a_photo() {
    let setup = Setup::new();
    let old = setup.photo("old/a.png", 1);
    setup.import(setup.options("old"));
    let id = setup.catalog.find_by_path(&old).unwrap().unwrap().id;
    let copy = setup.catalog.create_variant(id).unwrap().id;
    let mut graph = EditGraph::new(id);
    graph.base.light.exposure = 1.0;
    setup.catalog.update_edit_graph(id, &graph).unwrap();
    setup.catalog.set_rating(&[id], 4).unwrap();

    let same = setup.photo("card/a.png", 1);
    let larger = setup.path("card/b.png");
    RgbImage::from_pixel(12, 8, Rgb([2; 3]))
        .save(&larger)
        .unwrap();
    std::fs::write(
        setup.path("card/b.png.xmp"),
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
         photoshop:DateCreated="2020-01-02T03:04:05+02:00"/>
        </rdf:RDF>"#,
    )
    .unwrap();
    let options = |choices: &[(&PathBuf, DuplicateAction)]| {
        let choices = choices
            .iter()
            .map(|(path, choice)| ((*path).clone(), choice.clone()));
        ImportOptions {
            duplicates: choices.collect(),
            ..setup.options_to("card", true)
        }
    };

    // The same content becomes a photo of its own, without the edits of the other one.
    let replace = DuplicateAction::Replace(old.clone());
    let report = setup.import(options(&[
        (&same, DuplicateAction::KeepBoth),
        (&larger, replace.clone()),
    ]));
    assert_eq!((report.added, report.duplicates), (1, 0), "{report:?}");
    assert_eq!((report.replaced, report.failed.len()), (1, 0), "{report:?}");
    let kept = setup.path("library/a.png");
    let photo = setup.catalog.find_by_path(&kept).unwrap().unwrap();
    assert_eq!((photo.rating, photo.variant), (0, 0));
    assert_eq!(photo.camera, Some(lumenark_core::CameraInfo::default()));

    // The photo and its virtual copy have the new file, and everything else stays.
    let new = setup.path("library/b.png");
    assert_eq!(setup.catalog_paths(), [kept, new.clone(), new.clone()]);
    for id in [id, copy] {
        let (photo, _) = setup.catalog.get_image(id).unwrap();
        assert_eq!((&photo.path, photo.width, photo.height), (&new, 12, 8));
        assert_eq!(photo.file_hash, compute_file_hash(&new).unwrap());
        assert_eq!(photo.filename, "b.png");
        assert_eq!(photo.camera, Some(lumenark_core::CameraInfo::default()));
        let expected = chrono::NaiveDate::from_ymd_opt(2020, 1, 2)
            .unwrap()
            .and_hms_opt(3, 4, 5)
            .unwrap();
        assert_eq!(photo.captured_at, Some(expected));
        assert!(photo.has_capture_time);
        let details = photo.capture_time_details.unwrap();
        assert_eq!(details.offset_seconds, Some(7_200));
        assert_eq!(
            details.provenance,
            lumenark_core::CaptureTimeProvenance::Xmp
        );
    }
    let (photo, stored) = setup.catalog.get_image(id).unwrap();
    assert_eq!((photo.rating, stored), (4, graph));
    // Nothing is deleted, except for the source, because the user wanted that.
    assert!(old.exists());
    assert!(!same.exists() && !larger.exists());

    // The photo does not have this file any more.
    let another = setup.photo("card/c.png", 3);
    let report = setup.import(options(&[(&another, replace)]));
    assert_eq!((report.replaced, report.failed.len()), (0, 1));
    assert!(another.exists());
    assert!(!setup.path("library/c.png").exists());
}

#[test]
fn test_replacement_capture_time_is_decided_per_variant() {
    use lumenark_core::{CaptureTimeDetails, CaptureTimeProvenance};

    let setup = Setup::new();
    let old = setup.photo("old/a.png", 1);
    setup.import(setup.options("old"));
    let first = setup.catalog.find_by_path(&old).unwrap().unwrap();
    let second = setup.catalog.create_variant(first.id).unwrap();
    let third = setup.catalog.create_variant(first.id).unwrap();
    let initial = first.captured_at.unwrap();

    let known = initial + chrono::TimeDelta::days(1);
    let first_details = CaptureTimeDetails::from_source(
        known,
        true,
        Some(7_200),
        None,
        CaptureTimeProvenance::Exif,
        "known".into(),
    );
    setup
        .catalog
        .set_capture_times(&[(
            first.id,
            lumenark_catalog::CaptureTimeUpdate {
                time: known,
                is_known: true,
                details: Some(first_details.clone()),
            },
        )])
        .unwrap();

    let user_estimated = initial + chrono::TimeDelta::days(2);
    let mut user_details = CaptureTimeDetails::from_source(
        user_estimated,
        false,
        None,
        None,
        CaptureTimeProvenance::FileModified,
        "user mtime".into(),
    );
    user_details.mark_user(user_estimated, false);
    user_details.set_offset(Some(3_600));
    setup
        .catalog
        .set_capture_times(&[(
            third.id,
            lumenark_catalog::CaptureTimeUpdate {
                time: user_estimated,
                is_known: false,
                details: Some(user_details.clone()),
            },
        )])
        .unwrap();

    let replacement = setup.photo("card/b.png", 9);
    let replacement_time = initial + chrono::TimeDelta::days(3);
    let replacement_details = CaptureTimeDetails::from_source(
        replacement_time,
        false,
        None,
        None,
        CaptureTimeProvenance::FileModified,
        "replacement mtime".into(),
    );
    let metadata = lumenark_catalog::PhotoMetadata {
        captured_at: Some(replacement_time),
        capture_time_details: Some(replacement_details.clone()),
        capture_time_is_estimated: true,
        ..lumenark_catalog::PhotoMetadata::default()
    };
    let sidecar =
        crate::metadata::xmp::update(None, &metadata, lumenark_core::ImageId::new()).unwrap();
    std::fs::write(setup.path("card/b.png.xmp"), sidecar).unwrap();
    let options = ImportOptions {
        duplicates: [(replacement.clone(), DuplicateAction::Replace(old.clone()))]
            .into_iter()
            .collect(),
        ..setup.options_to("card", true)
    };
    let report = setup.import(options);
    assert_eq!((report.replaced, report.failed.len()), (1, 0), "{report:?}");

    let stored = setup.catalog.image(first.id).unwrap();
    assert_eq!(stored.captured_at, Some(known));
    assert!(stored.has_capture_time);
    assert_eq!(stored.capture_time_details, Some(first_details));

    let stored = setup.catalog.image(second.id).unwrap();
    assert_eq!(stored.captured_at, Some(replacement_time));
    assert!(!stored.has_capture_time);
    assert_eq!(stored.capture_time_details, Some(replacement_details));

    let stored = setup.catalog.image(third.id).unwrap();
    assert_eq!(stored.captured_at, Some(user_estimated));
    assert!(!stored.has_capture_time);
    assert_eq!(stored.capture_time_details, Some(user_details));
}

#[test]
fn test_processed_raw_photos_start_without_sharpening() {
    let setup = Setup::new();
    let raw = setup.raw("card/a.dng", 1);
    // Like Apple ProRAW.
    let processed = setup.path("card/b.dng");
    let content = include_bytes!("../../../../lumenark-image/src/test_files/linear_jpeg_xl.dng");
    std::fs::write(&processed, content).unwrap();
    assert_eq!(setup.import(setup.options("card")).added, 2);
    let sharpening = |path: &Path| {
        let photo = setup.catalog.find_by_path(path).unwrap().unwrap();
        let (_, graph) = setup.catalog.get_image(photo.id).unwrap();
        graph.base.sharpening.amount
    };
    assert!(sharpening(&raw) > 0.0);
    assert_eq!(sharpening(&processed), 0.0);
}

#[test]
fn test_choices_for_raw_photos_include_the_jpeg() {
    let setup = Setup::new();
    let raw = setup.raw("old/a.dng", 1);
    let jpeg = setup.photo("old/a.jpg", 1);
    assert_eq!(setup.import(setup.options("old")).combined, 1);
    let same = setup.raw("card/a.dng", 1);
    std::fs::copy(&jpeg, setup.path("card/a.jpg")).unwrap();
    let import = |choice: DuplicateAction| {
        setup.import(ImportOptions {
            duplicates: HashMap::from([(same.clone(), choice)]),
            ..setup.options_to("card", false)
        })
    };
    let companion = |path: &Path| {
        let photo = setup.catalog.find_by_path(path).unwrap().unwrap();
        photo.companion
    };

    let report = import(DuplicateAction::KeepBoth);
    assert_eq!((report.added, report.combined), (1, 1), "{report:?}");
    let kept = setup.path("library/a.dng");
    assert_eq!(companion(&kept), Some(setup.path("library/a.jpg")));
    assert_eq!(companion(&raw), Some(jpeg));

    let report = import(DuplicateAction::Replace(raw.clone()));
    assert_eq!((report.replaced, report.combined), (1, 1), "{report:?}");
    let new = setup.path("library/a_1.dng");
    assert_eq!(companion(&new), Some(setup.path("library/a_1.jpg")));
    assert_eq!(setup.catalog_paths(), [kept, new.clone()]);

    // The edits of a RAW photo do not fit to a JPEG.
    let png = setup.photo("other/a.png", 5);
    let report = setup.import(ImportOptions {
        duplicates: HashMap::from([(png, DuplicateAction::Replace(new))]),
        ..setup.options("other")
    });
    assert_eq!((report.replaced, report.failed.len()), (0, 1));
}

fn sidecar_with_rating(rating: u8) -> String {
    format!(
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="{rating}"/>
        </rdf:RDF>"#
    )
}

#[test]
fn test_import_leaves_files_in_place() {
    let setup = Setup::new();
    let first = setup.photo("photos/a.png", 1);
    let second = setup.photo("photos/trip/b.png", 2);
    setup.photo("photos/trip/.hidden.png", 3);
    std::fs::write(setup.path("photos/notes.txt"), "").unwrap();
    std::fs::write(setup.path("photos/broken.jpg"), "no image").unwrap();

    let report = setup.import(setup.options("photos"));
    assert_eq!((report.added, report.unsupported), (2, 1));
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].path, setup.path("photos/broken.jpg"));
    assert_eq!(setup.catalog_paths(), [first, second]);
    let images = setup.catalog.list_images().unwrap();
    // It is known that these photos have no autofocus points.
    let focus = setup.catalog.focus(images[0].id).unwrap();
    assert_eq!(focus, Some(lumenark_core::FocusInfo::default()));
    assert!(images.iter().all(|image| image.captured_at.is_some()));
    assert_eq!((images[0].width, images[0].height), (6, 4));

    let again = setup.import(setup.options("photos"));
    assert_eq!((again.added, again.duplicates), (0, 2));

    let mut only_top = setup.options("photos/trip/..");
    only_top.include_subfolders = false;
    assert_eq!(setup.import(only_top).duplicates, 1);
}

#[test]
fn test_photos_are_moved_from_a_camera() {
    let setup = Setup::new();
    let source = setup.photo("card/DCIM/100/a.png", 1);
    let notes = setup.path("card/DCIM/100/notes.txt");
    std::fs::write(&notes, "").unwrap();
    let content = std::fs::read(&source).unwrap();

    let in_place = ImportJob::new(&setup.catalog, setup.options("card"));
    assert!(matches!(in_place, Err(ServiceError::DestinationRequired)));

    let report = setup.import(setup.options_to("card", true));
    assert_eq!((report.added, report.not_removed.len()), (1, 0));
    let stored = setup.path("library/a.png");
    assert_eq!(std::fs::read(&stored).unwrap(), content);
    assert_eq!(setup.catalog_paths(), [stored]);
    assert!(!source.exists());
    assert!(notes.exists());
}

#[test]
fn test_videos_of_a_memory_card() {
    let setup = Setup::new();
    setup.photo("card/DCIM/100/a.png", 1);
    setup.photo("card/PRIVATE/M4ROOT/THMBNL/C1T01.png", 2);
    let videos = [
        "DCIM/100/a.MOV",
        "PRIVATE/M4ROOT/CLIP/C1.MP4",
        "PRIVATE/M4ROOT/SUB/C1S03.MP4",
    ];
    for (index, name) in videos.into_iter().enumerate() {
        let path = setup.path(&format!("card/{name}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, [index as u8; 3]).unwrap();
    }
    let mut options = setup.options_to("card/DCIM", true);
    options.keywords = vec![vec!["Trip".into()]];
    let report = setup.import(options.clone());
    assert_eq!((report.added, report.unsupported), (3, 0), "{report:?}");
    assert_eq!((report.failed.len(), report.not_removed.len()), (0, 0));
    let stored = ["C1.MP4", "a.MOV", "a.png"].map(|name| setup.path("library").join(name));
    assert_eq!(setup.catalog_paths(), stored);
    // Small versions of videos stay on the card, and other videos are moved like photos.
    let is_left = videos.map(|name| setup.path(&format!("card/{name}")).exists());
    assert_eq!(is_left, [false, false, true]);

    let video = setup.catalog.find_by_path(&stored[0]).unwrap().unwrap();
    assert_eq!((video.format.as_str(), video.width), ("video", 0));
    assert!(video.captured_at.is_some());
    let (_, graph) = setup.catalog.get_image(video.id).unwrap();
    assert!(graph.is_unedited());

    std::fs::copy(&stored[0], setup.path("card/DCIM/100/copy.mp4")).unwrap();
    let again = setup.import(options);
    assert_eq!((again.added, again.duplicates), (0, 1), "{again:?}");
}

#[test]
fn test_videos_of_a_usb_camera() {
    let setup = Setup::new();
    setup.photo("camera/DCIM/100/a.png", 1);
    setup.photo("camera/PRIVATE/M4ROOT/THMBNL/C1T01.png", 2);
    setup.photo("camera/PRIVATE/M4ROOT/CLIP/other.png", 3);
    for name in [
        "DCIM/100/a.mp4",
        "PRIVATE/M4ROOT/CLIP/C1.MP4",
        "Movies/b.mp4",
    ] {
        let path = setup.path(&format!("camera/{name}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, name).unwrap();
    }
    let camera = connect_camera(&setup, "camera");
    let mut options = setup.options_to("", false);
    options.source = ImportSource::Camera(camera);
    let report = setup.import(options);
    assert_eq!((report.added, report.unsupported), (3, 0), "{report:?}");
    let stored = ["C1.MP4", "a.mp4", "a.png"].map(|name| setup.path("library").join(name));
    assert_eq!(setup.catalog_paths(), stored);
}

#[test]
fn test_sidecars_are_read_and_moved() {
    let setup = Setup::new();
    let photo = setup.photo("photos/a.png", 1);
    setup.photo("photos/b.png", 2);
    let sidecar = setup.path("photos/a.png.xmp");
    let text = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"
            xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
            crs:Exposure2012="+1.00" crs:Dehaze="+10">
            <dc:subject xmlns:dc="http://purl.org/dc/elements/1.1/">
                <rdf:Bag><rdf:li>Rome</rdf:li></rdf:Bag></dc:subject>
        </rdf:Description></rdf:RDF>"#;
    std::fs::write(&sidecar, text).unwrap();
    std::fs::write(setup.path("photos/b.png.xmp"), "damaged").unwrap();

    let report = setup.import(setup.options_to("photos", true));
    assert_eq!((report.added, report.unsupported), (2, 0));
    assert_eq!((report.with_sidecar, report.failed_sidecars.len()), (1, 1));
    let expected = BTreeMap::from([("Lightroom or Camera Raw".to_string(), 1)]);
    assert_eq!(report.foreign_edits, expected);
    assert!(!photo.exists() && !sidecar.exists());
    let copy = setup.path("library/a.png.xmp");
    assert_eq!(std::fs::read_to_string(copy).unwrap(), text);

    let stored = setup.path("library/a.png");
    let image = setup.catalog.find_by_path(&stored).unwrap().unwrap();
    assert_eq!(image.rating, 4);
    let (_, graph) = setup.catalog.get_image(image.id).unwrap();
    let mut expected_graph = lumenark_core::EditGraph::new(image.id);
    expected_graph.base.light.exposure = 1.0;
    assert_eq!(graph, expected_graph);
    assert_eq!(report.develop.len(), 1);
    assert!(report.develop[0].applied);
    assert_eq!(report.develop[0].mapped, 1);
    assert!(report.develop[0].issues.iter().any(|issue| {
        issue.property == "crs:Dehaze"
            && issue.kind == lumenark_core::DevelopIssueKind::UnsupportedField
    }));
    assert_eq!(setup.catalog.keyword_names(image.id).unwrap(), [["Rome"]]);
    let pending = setup.catalog.pending_sidecars(9).unwrap();
    assert_eq!(
        pending.len(),
        1,
        "the imported graph needs a Lumenark projection"
    );
    assert_eq!(pending[0].image, image.id);
}

#[test]
fn test_lightroom_fixture_import_preserves_sources_and_duplicate_catalog_edits() {
    let setup = Setup::new();
    let photo = setup.photo("in/a.png", 1);
    let sidecar = setup.path("in/a.png.xmp");
    let text = include_str!("../../../tests/fixtures/lightroom-global.xmp");
    std::fs::write(&sidecar, text).unwrap();
    let original_photo = std::fs::read(&photo).unwrap();
    let original_sidecar = std::fs::read(&sidecar).unwrap();

    let report = setup.import(setup.options("in"));
    assert_eq!(report.added, 1);
    assert_eq!(std::fs::read(&photo).unwrap(), original_photo);
    assert_eq!(std::fs::read(&sidecar).unwrap(), original_sidecar);
    let image = setup.catalog.find_by_path(&photo).unwrap().unwrap();
    let (_, graph) = setup.catalog.get_image(image.id).unwrap();
    assert_eq!(graph.base.light.exposure, 0.5);
    assert_eq!(graph.base.light.contrast, -20.0);
    assert_eq!(graph.base.color.vibrance, 25.0);
    assert_eq!(graph.base.sharpening.amount, 40.0);
    assert_eq!(graph.base.noise_reduction.luminance, 35.0);
    assert_eq!(report.develop.len(), 1);
    assert!(report.develop[0].applied);
    assert_eq!(report.develop[0].mapped, 15);
    assert!(report.develop[0].issues.iter().any(|issue| {
        issue.property == "crs:FutureSetting"
            && issue.kind == lumenark_core::DevelopIssueKind::UnsupportedField
    }));

    // A duplicate import never reapplies the foreign mapping or replaces
    // the graph that is already in the catalog.
    let again = setup.import(setup.options("in"));
    assert_eq!(again.duplicates, 1);
    assert!(again.develop.is_empty());
    assert_eq!(setup.catalog.get_image(image.id).unwrap().1, graph);
    assert_eq!(std::fs::read(&photo).unwrap(), original_photo);
    assert_eq!(std::fs::read(&sidecar).unwrap(), original_sidecar);
}

#[test]
fn test_raw_and_jpeg_become_one_photo() {
    let setup = Setup::new();
    let raw = setup.raw("card/DCIM/A.dng", 1);
    setup.photo("card/DCIM/a.JPG", 1);
    std::fs::write(setup.path("card/DCIM/a.JPG.xmp"), sidecar_with_rating(3)).unwrap();
    setup.photo("card/DCIM/b.jpg", 2);
    // Another photo has the name already.
    setup.raw("library/A.dng", 9);

    let mut separate = setup.options("card/DCIM");
    separate.destination = setup.options_to("card", false).destination;
    separate.combines_pairs = false;
    let other = Setup::new();
    let report = {
        let job = ImportJob::new(&other.catalog, separate).unwrap();
        job.run(&ImportProgress::default()).unwrap()
    };
    assert_eq!((report.added, report.combined), (3, 0));
    for name in ["A_1.dng", "a.JPG", "a.JPG.xmp", "b.jpg"] {
        std::fs::remove_file(setup.path("library").join(name)).unwrap();
    }

    let report = setup.import(setup.options_to("card", true));
    assert_eq!((report.added, report.combined), (2, 1), "{report:?}");
    assert!(!raw.exists() && !setup.path("card/DCIM/a.JPG").exists());
    let (stored, jpeg) = (setup.path("library/A_1.dng"), setup.path("library/A_1.JPG"));
    assert_eq!(
        setup.catalog_paths(),
        [stored.clone(), setup.path("library/b.jpg")]
    );
    assert!(jpeg.is_file() && setup.path("library/A_1.JPG.xmp").is_file());
    let photo = setup.catalog.find_by_path(&stored).unwrap().unwrap();
    assert_eq!((photo.companion.as_ref(), photo.rating), (Some(&jpeg), 3));

    // Nothing is added again, wherever the files are.
    setup.raw("again/x.dng", 1);
    setup.photo("again/x.jpg", 1);
    let report = setup.import(setup.options("again"));
    assert_eq!((report.duplicates, report.combined), (2, 0));
    let report = setup.import(setup.options("library"));
    assert_eq!((report.added, report.duplicates), (1, 3));

    // Both files are found again after they were moved.
    std::fs::rename(setup.path("library"), setup.path("moved")).unwrap();
    let report = setup.import(setup.options("moved"));
    assert_eq!((report.added, report.found_again), (0, 4), "{report:?}");
    let photo = setup.catalog.get_image(photo.id).unwrap().0;
    assert_eq!(photo.path, setup.path("moved/A_1.dng"));
    assert_eq!(photo.companion, Some(setup.path("moved/A_1.JPG")));
}

#[test]
fn test_a_jpeg_can_be_added_to_a_known_raw_photo() {
    let setup = Setup::new();
    setup.raw("photos/a.dng", 1);
    assert_eq!(setup.import(setup.options("photos")).added, 1);
    let jpeg = setup.photo("photos/a.jpg", 1);
    let report = setup.import(setup.options("photos"));
    assert_eq!((report.duplicates, report.combined), (1, 1));

    // Another one is a photo of its own, and so is one without its RAW file.
    std::fs::remove_file(&jpeg).unwrap();
    setup.photo("photos/a.jpeg", 2);
    std::fs::write(setup.path("photos/b.dng"), "damaged").unwrap();
    setup.photo("photos/b.jpg", 3);
    let report = setup.import(setup.options("photos"));
    assert_eq!((report.added, report.combined), (2, 0));
    assert_eq!(report.failed.len(), 1);
}

#[test]
fn test_source_is_kept_by_default_and_for_duplicates() {
    let setup = Setup::new();
    let source = setup.photo("card/DCIM/a.png", 1);
    assert_eq!(setup.import(setup.options_to("card", false)).added, 1);
    assert!(source.exists());
    let report = setup.import(setup.options_to("card", true));
    assert_eq!((report.added, report.duplicates), (0, 1));
    assert!(source.exists());
}

#[test]
fn test_unsafe_destinations_are_refused() {
    let setup = Setup::new();
    setup.photo("card/DCIM/a.png", 1);
    let result_for = |path: PathBuf| {
        let mut options = setup.options_to("card", false);
        options.destination.as_mut().unwrap().path = path;
        ImportJob::new(&setup.catalog, options).err()
    };
    let on_camera = result_for(setup.path("card/DCIM/library"));
    assert!(matches!(on_camera, Some(ServiceError::DestinationOnCamera)));
    let relative = result_for("library".into());
    assert!(matches!(relative, Some(ServiceError::RelativeDestination)));
    let empty = result_for(PathBuf::new());
    assert!(matches!(empty, Some(ServiceError::RelativeDestination)));
}

#[test]
fn test_existing_files_are_not_overwritten() {
    let setup = Setup::new();
    setup.photo("card/1/a.png", 1);
    setup.photo("card/2/a.png", 2);
    let other = setup.photo("library/a.png", 3);
    let other_content = std::fs::read(&other).unwrap();

    assert_eq!(setup.import(setup.options_to("card", true)).added, 2);
    assert_eq!(std::fs::read(&other).unwrap(), other_content);
    let expected = ["library/a_1.png", "library/a_2.png"].map(|path| setup.path(path));
    assert_eq!(setup.catalog_paths(), expected);
}

#[test]
fn test_continues_an_interrupted_import() {
    let setup = Setup::new();
    let source = setup.photo("card/a.png", 1);
    let copied = setup.photo("library/a.png", 1);
    assert_eq!(setup.import(setup.options_to("card", true)).added, 1);
    assert_eq!(setup.catalog_paths(), [copied]);
    assert!(!source.exists());
}

#[test]
fn test_never_removes_the_only_file() {
    let setup = Setup::new();
    let photo = setup.photo("library/a.png", 1);
    assert_eq!(setup.import(setup.options_to("library", true)).added, 1);
    assert_eq!(setup.catalog_paths(), std::slice::from_ref(&photo));
    assert!(photo.exists());
}

#[test]
fn test_folders_by_date() {
    let setup = Setup::new();
    let source = setup.photo("card/a.png", 1);
    let time = chrono::NaiveDate::from_ymd_opt(2025, 3, 9)
        .and_then(|day| day.and_hms_opt(12, 0, 0))
        .and_then(|time| time.and_local_timezone(chrono::Local).single())
        .unwrap();
    let file = File::options().write(true).open(&source).unwrap();
    file.set_modified(time.into()).unwrap();

    let mut options = setup.options_to("card", false);
    options.destination.as_mut().unwrap().by_date = true;
    setup.import(options);
    let stored = setup.path("library/2025/03/09/a.png");
    assert_eq!(setup.catalog_paths(), std::slice::from_ref(&stored));
    let modified = std::fs::metadata(stored).unwrap().modified().unwrap();
    assert_eq!(modified, time.into());
}

#[test]
fn test_virtual_folders() {
    let setup = Setup::new();
    setup.photo("Italy/a.png", 1);
    setup.photo("Italy/Rome/b.png", 2);
    let trips = setup.catalog.create_folder(None, "Trips").unwrap();
    let options = ImportOptions {
        folder: Some(trips),
        recreate_folders: true,
        ..setup.options("Italy")
    };
    // The second time, the photos are only added to the folders again.
    for _ in 0..2 {
        setup.import(options.clone());
        let folders = setup.catalog.folders().unwrap();
        let names: Vec<_> = folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Italy", "Rome", "Trips"]);
        let id = |name| {
            folders
                .iter()
                .find(|f: &&Folder| f.name == name)
                .unwrap()
                .id
        };
        assert_eq!(folders[1].parent, Some(id("Italy")));
        let contents = setup.catalog.folder_contents().unwrap();
        assert_eq!(contents[&id("Italy")].len(), 1);
        assert_eq!(contents[&id("Rome")].len(), 1);
    }
}

#[test]
fn test_moved_files_are_found_again() {
    let setup = Setup::new();
    let old = setup.photo("old/a.png", 1);
    setup.import(setup.options("old"));
    let id = setup.catalog.find_by_path(&old).unwrap().unwrap().id;
    setup.catalog.create_variant(id).unwrap();
    std::fs::rename(setup.path("old"), setup.path("new")).unwrap();

    let report = setup.import(setup.options("new"));
    assert_eq!((report.added, report.found_again), (0, 1));
    let new = setup.path("new/a.png");
    assert_eq!(setup.catalog_paths(), [new.clone(), new.clone()]);
    assert_eq!(setup.catalog.find_by_path(&new).unwrap().unwrap().id, id);
}

#[test]
fn test_library_is_used_during_an_import() {
    let setup = Setup::new();
    // These tiny photos keep the catalog busy all the time, unlike real ones. On a slow
    // disk, the short wait of the window would not be enough.
    setup.catalog.set_patient().unwrap();
    for shade in 0..120 {
        setup.photo(&format!("photos/{shade}.png"), shade);
    }
    let folder = setup.catalog.create_folder(None, "Trips").unwrap();
    let options = ImportOptions {
        folder: Some(folder),
        ..setup.options("photos")
    };
    let job = ImportJob::new(&setup.catalog, options).unwrap();
    let import = std::thread::spawn(move || job.run(&ImportProgress::default()).unwrap());
    while !import.is_finished() {
        let mut library = Library::load(&setup.catalog).unwrap();
        // Every photo is added together with its folder.
        assert_eq!(library.count(Place::Unsorted), 0);
        let ids = library.photos(Place::AllPhotos, &PhotoFilter::default());
        library.set_rating(&setup.catalog, &ids, 3).unwrap();
    }
    let report = import.join().unwrap();
    assert_eq!((report.added, report.failed), (120, Vec::new()));
}

#[test]
fn test_cancelled_copy_leaves_nothing_behind() {
    let setup = Setup::new();
    let source = setup.photo("card/a.png", 1);
    let progress = ImportProgress::default();
    progress.cancel();
    let job = ImportJob::new(&setup.catalog, setup.options_to("card", true)).unwrap();
    let origin = Origin {
        folders: Vec::new(),
        raw: None,
        choice: None,
        kept_with: &[],
    };
    assert!(matches!(
        job.import_file(&source, origin, &progress, &mut ImportReport::default()),
        Err(ServiceError::Cancelled)
    ));
    assert!(source.exists());
    assert!(!setup.path("library/a.png").exists());
    assert!(setup.catalog_paths().is_empty());

    assert!(job.run(&progress).unwrap().is_cancelled);
}

#[test]
fn test_damaged_copy_is_deleted() {
    let setup = Setup::new();
    let source = setup.photo("a.png", 1);
    let path = setup.path("copy.png");
    let copy = File::create_new(&path).unwrap();
    let progress = ImportProgress::default();
    let result = copy_verified(&source, copy, &path, "other hash", &progress);
    assert!(matches!(result, Err(ServiceError::DamagedCopy)));
    assert!(source.exists() && !path.exists());
}

#[test]
fn test_camera_folders() {
    let setup = Setup::new();
    setup.photo("card/DCIM/100/a.png", 1);
    for path in ["card", "card/DCIM", "card/DCIM/100"] {
        assert!(is_on_camera(&setup.path(path)), "{path}");
    }
    assert!(!is_on_camera(&setup.path("photos")));
}

/// Connect a simulated camera whose storage is a folder of the setup.
fn connect_camera(setup: &Setup, folder: &str) -> UsbCamera {
    crate::import::usb_camera::simulate_camera(setup.path(folder))
}

#[test]
fn test_import_from_a_usb_camera() {
    let setup = Setup::new();
    let first = setup.photo("camera/DCIM/100/a.png", 1);
    let second = setup.photo("camera/DCIM/101/a.png", 2);
    let copy = setup.photo("camera/DCIM/101/copy.png", 1);
    setup.photo("camera/Music/cover.png", 3);
    let notes = setup.path("camera/DCIM/100/notes.txt");
    std::fs::write(&notes, "").unwrap();
    let broken = setup.path("camera/DCIM/100/broken.jpg");
    std::fs::write(&broken, "no image").unwrap();
    let contents = [&first, &second].map(|path| std::fs::read(path).unwrap());
    let camera = connect_camera(&setup, "camera");

    let mut options = setup.options_to("", false);
    options.source = ImportSource::Camera(camera);
    options.recreate_folders = true;
    let without_destination = ImportOptions {
        destination: None,
        ..options.clone()
    };
    let result = ImportJob::new(&setup.catalog, without_destination);
    assert!(matches!(result, Err(ServiceError::DestinationRequired)));

    let report = setup.import(options.clone());
    assert_eq!((report.added, report.duplicates), (2, 1), "{report:?}");
    assert_eq!((report.unsupported, report.failed.len()), (1, 1));
    assert!(report.failed[0].path.ends_with("DCIM/100/broken.jpg"));
    assert!(first.exists());
    let stored = ["library/a.png", "library/a_1.png"].map(|path| setup.path(path));
    assert_eq!(setup.catalog_paths(), stored);
    for (path, content) in stored.iter().zip(&contents) {
        assert_eq!(&std::fs::read(path).unwrap(), content);
    }
    let folders = setup.catalog.folders().unwrap();
    let names: Vec<_> = folders.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["100", "101", "DCIM"]);

    // Photos that the library has already stay on the camera.
    setup.photo("camera/DCIM/101/new.png", 4);
    options.destination.as_mut().unwrap().remove_source = true;
    let report = setup.import(options);
    assert_eq!((report.added, report.duplicates), (1, 3), "{report:?}");
    assert_eq!(report.not_removed, []);
    assert!(!setup.path("camera/DCIM/101/new.png").exists());
    assert!(first.exists() && second.exists() && copy.exists());
    assert!(notes.exists() && broken.exists());

    // The temporary folder is gone.
    assert_eq!(std::fs::read_dir(setup.path("library")).unwrap().count(), 3);
}

#[test]
fn test_disconnected_camera() {
    let setup = Setup::new();
    setup.photo("camera/a.png", 1);
    let camera = connect_camera(&setup, "camera");
    let mut options = setup.options_to("", false);
    options.source = ImportSource::Camera(camera.clone());
    // Without a DCIM folder, everything is imported.
    assert_eq!(setup.import(options.clone()).added, 1);

    crate::import::usb_camera::disconnect(&camera);
    let result = crate::import::jobs::run_new(&setup.catalog, &options);
    assert!(matches!(result, Err(ServiceError::CameraMissing(name)) if name == camera.name));
}

#[test]
fn test_creator_and_copyright_are_filled_in() {
    let setup = Setup::new();
    for (name, shade) in [("card/a.png", 1), ("card/b.png", 2)] {
        let path = setup.photo(name, shade);
        let file = File::options().write(true).open(path).unwrap();
        // In the middle of 2025.
        let time = std::time::Duration::from_secs(1_750_000_000);
        file.set_modified(std::time::UNIX_EPOCH + time).unwrap();
    }
    let sidecar = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
        <dc:creator><rdf:Seq><rdf:li>Ana</rdf:li></rdf:Seq></dc:creator>
        </rdf:Description></rdf:RDF>"#;
    std::fs::write(setup.path("card/b.png.xmp"), sidecar).unwrap();
    let options = ImportOptions {
        template: DescriptionTemplate {
            creator: "Me".into(),
            copyright: "© {year} Me".into(),
        },
        ..setup.options("card")
    };
    assert_eq!(setup.import(options).added, 2);
    for (name, creator) in [("card/a.png", "Me"), ("card/b.png", "Ana")] {
        let image = setup.catalog.find_by_path(&setup.path(name)).unwrap();
        let description = image.unwrap().description;
        assert_eq!(description.creator.as_deref(), Some(creator));
        assert_eq!(description.copyright.as_deref(), Some("© 2025 Me"));
    }
    assert_eq!(setup.catalog.pending_sidecars(9).unwrap().len(), 2);
}

#[test]
fn test_description_refresh_skips_a_replacement_file() {
    let setup = Setup::new();
    let path = setup.photo("a.png", 1);
    let original_hash = compute_file_hash(&path).unwrap();
    let mut image = ImageRef::new(
        path.clone(),
        6,
        4,
        lumenark_core::ImageFormat::Png,
        original_hash,
    );
    image.captured_at = Some(chrono::DateTime::UNIX_EPOCH.naive_utc());
    image.has_capture_time = true;
    setup.catalog.insert_image(&image).unwrap();
    RgbImage::from_pixel(6, 4, Rgb([2; 3])).save(&path).unwrap();

    let is_cancelled = std::sync::atomic::AtomicBool::new(false);
    assert_eq!(
        crate::read_missing_descriptions(&setup.catalog, &is_cancelled).unwrap(),
        0
    );
    let stored = setup.catalog.image(image.id).unwrap();
    assert_eq!(stored.captured_at, image.captured_at);
    assert_eq!(stored.capture_time_details, None);
    assert_eq!(
        setup
            .catalog
            .photos_without_description(None, 9)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn test_descriptions_of_older_versions_are_read_later() {
    let setup = Setup::new();
    let paths = [setup.photo("a.png", 1), setup.path("missing.png")];
    for path in &paths {
        let hash = if path.exists() {
            compute_file_hash(path).unwrap()
        } else {
            "hash".into()
        };
        let image = ImageRef::new(path.clone(), 6, 4, lumenark_core::ImageFormat::Png, hash);
        setup.catalog.insert_image(&image).unwrap();
    }
    let read = |is_cancelled| {
        let is_cancelled = std::sync::atomic::AtomicBool::new(is_cancelled);
        crate::read_missing_descriptions(&setup.catalog, &is_cancelled).unwrap()
    };
    assert_eq!((read(true), read(false), read(false)), (0, 1, 0));
    let left = setup.catalog.photos_without_description(None, 9).unwrap();
    assert_eq!(left[0].1, paths[1]);
    assert!(setup.catalog.pending_sidecars(1).unwrap().is_empty());
}

#[test]
fn custom_xmp_imports_atomically_and_preserves_source_files() {
    let setup = Setup::new();
    let photo = setup.photo("in/custom.png", 7);
    let sidecar = setup.path("in/custom.png.xmp");
    let original_photo = std::fs::read(&photo).unwrap();
    let existing = setup
        .catalog
        .create_custom_field(&CustomFieldDefinition::new("Client", "com.example"))
        .unwrap();
    let id_of = |id| lumenark_core::CustomFieldId::parse(id).unwrap();
    let valid = id_of("11111111-1111-4111-8111-111111111111");
    let cleared = id_of("22222222-2222-4222-8222-222222222222");
    let conflict = id_of("33333333-3333-4333-8333-333333333333");
    let future = id_of("44444444-4444-4444-8444-444444444444");
    std::fs::write(
        &sidecar,
        include_str!("../../../tests/fixtures/custom-metadata.xmp"),
    )
    .unwrap();
    let original_sidecar = std::fs::read(&sidecar).unwrap();

    let report = setup.import(setup.options("in"));
    assert_eq!(report.added, 1, "{report:?}");
    assert_eq!(report.custom_metadata_issues.len(), 2);
    assert!(report.custom_metadata_issues.iter().any(|issue| {
        issue.kind == CustomMetadataIssueKind::DefinitionConflict
            && issue.field_id == Some(conflict)
    }));
    assert!(report.custom_metadata_issues.iter().any(|issue| {
        issue.kind == CustomMetadataIssueKind::UnsupportedDefinition
            && issue.field_id == Some(future)
    }));
    let id = setup.catalog.find_by_path(&photo).unwrap().unwrap().id;
    let values = setup.catalog.custom_field_values(id).unwrap();
    assert_eq!(values[&valid], "Acme");
    assert_eq!(values[&cleared], "");
    assert!(!values.contains_key(&conflict));
    assert!(!values.contains_key(&future));
    assert!(!values.contains_key(&existing.id));
    assert_eq!(std::fs::read(&photo).unwrap(), original_photo);
    assert_eq!(std::fs::read(&sidecar).unwrap(), original_sidecar);

    setup
        .catalog
        .set_custom_field_values(&[CustomFieldValueUpdate {
            image_id: id,
            field_id: valid,
            value: Some("Changed".into()),
        }])
        .unwrap();
    let written = sidecar::write_sidecars(
        &setup.catalog,
        sidecar::SidecarNaming::WithExtension,
        &AtomicBool::new(false),
        None,
    )
    .unwrap();
    assert_eq!(written.written, 1);
    assert!(written.failed.is_empty() && written.unread.is_empty());
    let updated = std::fs::read_to_string(&sidecar).unwrap();
    assert!(updated.contains("future-type") && updated.contains("future_property"));
    assert!(updated.contains("<foreign:Nested>keep</foreign:Nested>"));
    let parsed = crate::metadata::xmp::read(&updated).unwrap();
    assert!(parsed.custom.issues.iter().any(|issue| {
        issue.kind == CustomMetadataIssueKind::UnsupportedDefinition
            && issue.field_id == Some(future)
    }));
    assert_eq!(std::fs::read(&photo).unwrap(), original_photo);
}
