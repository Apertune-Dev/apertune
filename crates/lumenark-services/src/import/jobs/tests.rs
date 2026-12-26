use std::collections::HashSet;

use lumenark_catalog::Catalog;

use super::*;

struct Setup {
    dir: tempfile::TempDir,
    catalog: Catalog,
    store: ImportJobStore,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
        let store = ImportJobStore::next_to(catalog.path());
        std::fs::create_dir(dir.path().join("card")).unwrap();
        std::fs::write(dir.path().join("card/a.png"), "a").unwrap();
        Self {
            dir,
            catalog,
            store,
        }
    }

    fn options(&self) -> ImportOptions {
        let path = |name: &str| self.dir.path().join(name);
        ImportOptions {
            source: ImportSource::Folder(path("card")),
            include_subfolders: true,
            selection: Some(HashSet::from([path("card/b.png"), path("card/a.png")])),
            destination: Some(Destination {
                path: path("library"),
                by_date: true,
                remove_source: true,
            }),
            folder: Some(FolderId(7)),
            new_folder: Some("New".into()),
            recreate_folders: true,
            template: DescriptionTemplate {
                creator: "Ana".into(),
                copyright: "© {year}".into(),
            },
            combines_pairs: false,
            adjustments: None,
            keywords: vec![vec!["Client".into(), "X".into()]],
            duplicates: HashMap::from([
                (path("card/a.png"), DuplicateAction::KeepBoth),
                (
                    path("card/b.png"),
                    DuplicateAction::Replace(path("old.png")),
                ),
            ]),
            comparison: ImportComparison {
                perceptual_hashes: HashMap::from([
                    ("a".into(), Some(PerceptualHash::from_waves(|x, _| x == 3))),
                    ("black".into(), None),
                ]),
                kept_with: HashMap::from([(path("card/a.png"), vec![path("old.png")])]),
                kept_together: vec![vec![path("card/a.png"), path("card/b.png")]],
            },
        }
    }

    fn file(&self, id: ImportJobId, extension: &str) -> PathBuf {
        let folder = self.dir.path().join("import-jobs");
        folder.join(format!("{id}.{extension}"))
    }
}

#[test]
fn test_job_contains_all_options() {
    let setup = Setup::new();
    assert!(setup.store.load().unwrap().jobs.is_empty());
    let options = setup.options();
    let created = setup.store.create(&options).unwrap();
    let loaded = setup.store.load().unwrap();
    assert!(loaded.unreadable.is_empty());
    assert_eq!(loaded.jobs, [created]);

    let job = &loaded.jobs[0];
    assert_eq!(
        (job.state, job.progress()),
        (ImportJobState::Pending, (0, 2))
    );
    let files: HashSet<_> = job
        .files
        .iter()
        .flatten()
        .map(|f| f.path.0.clone())
        .collect();
    assert_eq!(Some(files), options.selection);
    let expected = ImportOptions {
        selection: None,
        ..options
    };
    let stored = job.options.to_options(job.options.source.find().unwrap());
    assert_eq!(stored.duplicates, expected.duplicates);
    assert_eq!(stored.comparison, expected.comparison);
    assert_eq!(StoredImportOptions::new(&expected), job.options);
}

/// Jobs of earlier versions have no comparison, and an update can change the hashes.
#[test]
fn test_missing_or_unusable_comparison() {
    let mut stored = StoredImportOptions::new(&Setup::new().options());
    let source = || ImportSource::Folder("/card".into());
    let mut json = serde_json::to_value(&stored).unwrap();
    let options = json.as_object_mut().unwrap();
    options.remove("perceptual_hashes").unwrap();
    options.remove("kept_together").unwrap();
    for duplicate in options["duplicates"].as_array_mut().unwrap() {
        duplicate.as_object_mut().unwrap().remove("kept_with");
    }
    let old: StoredImportOptions = serde_json::from_value(json).unwrap();
    let comparison = old.to_options(source()).comparison;
    assert_eq!(comparison, ImportComparison::default());

    let hash = stored.perceptual_hashes[0].clone();
    for (version, digits) in [
        (hash.version + 1, hash.hash.clone()),
        (hash.version, Some("0g".repeat(32))),
        (hash.version, Some("ä0".into())),
        (hash.version, Some("123".into())),
        (hash.version + 1, None),
    ] {
        (
            stored.perceptual_hashes[0].version,
            stored.perceptual_hashes[0].hash,
        ) = (version, digits);
        let known = stored.to_options(source()).comparison.perceptual_hashes;
        assert_eq!(known.len(), 1, "only the black photo");
    }
}

#[test]
fn test_impossible_options_are_not_stored() {
    let setup = Setup::new();
    let mut options = setup.options();
    options.destination = Some(Destination::default());
    let result = setup.store.create(&options);
    assert!(matches!(result, Err(ServiceError::RelativeDestination)));
    assert!(setup.store.load().unwrap().jobs.is_empty());
}

#[cfg(unix)]
#[test]
fn test_paths_that_are_not_unicode() {
    use std::os::unix::ffi::OsStrExt;
    let path = Path::new(std::ffi::OsStr::from_bytes(b"/card/\xff.png"));
    for path in [path, Path::new("/card/ä.png")] {
        let text = serde_json::to_string(&StoredPath::from(path)).unwrap();
        let read: StoredPath = serde_json::from_str(&text).unwrap();
        assert_eq!(read.0, path);
    }
    assert!(serde_json::from_str::<StoredPath>("[900]").is_err());
}

#[test]
fn test_running_job_is_interrupted_after_a_crash() {
    let setup = Setup::new();
    let id = setup.store.create(&setup.options()).unwrap().id;
    let (mut active, _) = setup.store.activate(&setup.catalog, id).unwrap();
    active.begin(1).unwrap();
    let step = ImportStep::Storing(StoringStep {
        target: Path::new("/library/b.png").into(),
        created: true,
        photo: Path::new("/library/b.png").into(),
        hash: "hash".into(),
        outcome: ImportOutcome::Added,
        is_chosen: false,
    });
    active.next_step(step.clone()).unwrap();

    // It really runs, so nobody else can take it.
    let job = setup.store.load().unwrap().jobs.remove(0);
    assert_eq!(job.state, ImportJobState::Running);
    for result in [
        setup.store.remove(id).err(),
        setup.store.retry_failed(id).err(),
        setup.store.activate(&setup.catalog, id).err(),
    ] {
        assert!(
            matches!(result, Some(ServiceError::JobRunning)),
            "{result:?}"
        );
    }

    drop(active);
    // The last line was not written completely.
    let journal = setup.file(id, "log");
    let mut content = std::fs::read(&journal).unwrap();
    content.extend(b"{\"revision\":2,\"index\":0,\"state\":{\"do");
    std::fs::write(&journal, content).unwrap();
    for _ in 0..2 {
        let job = setup.store.load().unwrap().jobs.remove(0);
        assert_eq!(job.state, ImportJobState::Interrupted);
        assert!(job.ended_at.is_some());
        let files = job.files.unwrap();
        assert_eq!(files[0].state, ImportFileState::Pending);
        let step = Some(step.clone());
        assert_eq!(files[1].state, ImportFileState::Interrupted { step });
        assert_eq!((files[1].attempts, job.attempts), (1, 1));
    }
}

#[test]
fn test_journal_of_an_older_file_is_ignored() {
    let setup = Setup::new();
    let id = setup.store.create(&setup.options()).unwrap().id;
    let (mut active, _) = setup.store.activate(&setup.catalog, id).unwrap();
    active.begin(0).unwrap();
    let state = ImportFileState::Failed {
        reason: "Disk full".into(),
        step: None,
    };
    active.finish_file(state).unwrap();
    let journal = std::fs::read(setup.file(id, "log")).unwrap();
    assert!(!journal.is_empty());
    let job = active.stop(ImportJobState::Completed, None).unwrap();
    assert!(job.has_failed_files());
    let result = setup.store.activate(&setup.catalog, id);
    assert!(matches!(result.err(), Some(ServiceError::JobNotStartable)));

    let job = setup.store.retry_failed(id).unwrap();
    assert_eq!(job.state, ImportJobState::Pending);
    // As if the app had crashed before it could clear the journal.
    std::fs::write(setup.file(id, "log"), journal).unwrap();
    assert_eq!(setup.store.load().unwrap().jobs, [job]);
}

#[test]
fn test_damaged_and_unknown_files_stay() {
    let setup = Setup::new();
    let ids: Vec<_> = (0..4)
        .map(|_| setup.store.create(&setup.options()).unwrap().id)
        .collect();
    let content = std::fs::read_to_string(setup.file(ids[0], "json")).unwrap();
    let contents = [
        content[..content.len() / 2].to_string(),
        "{\"version\":2,\"something\":\"new\"}".to_string(),
        "{\"version\":0}".to_string(),
    ];
    for (id, content) in ids.iter().zip(&contents) {
        std::fs::write(setup.file(*id, "json"), content).unwrap();
    }
    let loaded = setup.store.load().unwrap();
    let left: Vec<_> = loaded.jobs.iter().map(|job| job.id).collect();
    assert_eq!((left, loaded.unreadable.len()), (vec![ids[3]], 3));
    for (id, content) in ids.iter().zip(&contents) {
        assert!(setup.store.activate(&setup.catalog, *id).is_err());
        assert!(setup.store.retry_failed(*id).is_err());
        let now = std::fs::read_to_string(setup.file(*id, "json")).unwrap();
        assert_eq!(&now, content);
        setup.store.remove(*id).unwrap();
    }
    assert!(setup.store.load().unwrap().unreadable.is_empty());
}

#[test]
fn test_only_finished_jobs_are_forgotten() {
    let setup = Setup::new();
    let mut ids = Vec::new();
    for state in [
        ImportJobState::Completed,
        ImportJobState::Interrupted,
        ImportJobState::Cancelled,
        ImportJobState::Completed,
    ] {
        let id = setup.store.create(&setup.options()).unwrap().id;
        let (active, _) = setup.store.activate(&setup.catalog, id).unwrap();
        active.stop(state, None).unwrap();
        ids.push(id);
    }
    setup.store.remove_old(1).unwrap();
    let left: Vec<_> = setup
        .store
        .load()
        .unwrap()
        .jobs
        .iter()
        .map(|job| job.id)
        .collect();
    assert_eq!(left, [ids[3], ids[1]]);
    let files = std::fs::read_dir(setup.dir.path().join("import-jobs")).unwrap();
    // Data, journal, and lock of both.
    assert_eq!(files.count(), 6);
}

#[test]
fn develop_reports_survive_persistent_result_roundtrip() {
    use lumenark_core::{DevelopPropertyBag, EditGraph, ImageId, map_lightroom_global};

    let id = ImageId::new();
    let mut bag = DevelopPropertyBag::default();
    bag.insert("crs:ProcessVersion", "6.7", false);
    bag.insert("crs:Exposure2012", "1", false);
    let outcome = map_lightroom_global(&EditGraph::new(id), &bag);
    let summary = outcome.report.summary(id, true);
    let result = ImportFileResult {
        outcome: ImportOutcome::Added,
        photo: StoredPath::from(Path::new("library/a.png")),
        stored: None,
        is_chosen: false,
        has_sidecar: true,
        failed_sidecars: Vec::new(),
        foreign_edits: vec!["Lightroom or Camera Raw".into()],
        develop: vec![summary.clone()],
        comment_issues: vec![StoredProblem {
            path: StoredPath::from(Path::new("card/a.png.xmp")),
            reason: "damaged comment envelope".into(),
        }],
        not_removed: Vec::new(),
    };
    let json = serde_json::to_string(&result).unwrap();
    let restored: ImportFileResult = serde_json::from_str(&json).unwrap();
    let mut report = ImportReport::default();
    add_result(&mut report, Path::new("card/a.png"), &restored);
    assert_eq!(report.develop, [summary]);
    assert_eq!(report.comment_issues.len(), 1);
    assert_eq!(report.comment_issues[0].reason, "damaged comment envelope");

    // Jobs written before these fields existed still load with an empty report.
    let mut value = serde_json::to_value(&result).unwrap();
    value.as_object_mut().unwrap().remove("develop");
    value.as_object_mut().unwrap().remove("comment_issues");
    let older: ImportFileResult = serde_json::from_value(value).unwrap();
    assert!(older.develop.is_empty());
    assert!(older.comment_issues.is_empty());
}
