use super::*;
use lumenark_core::Layer;

fn make_test_image(name: &str) -> ImageRef {
    ImageRef::new(
        PathBuf::from(format!("/photos/{}", name)),
        6000,
        4000,
        ImageFormat::Jpeg,
        format!("hash_{}", name),
    )
}

#[test]
fn test_create_and_open_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.lumcat");

    // Create
    {
        let catalog = Catalog::create(&path).unwrap();
        assert_eq!(catalog.count().unwrap(), 0);
    }

    // Open existing
    {
        let catalog = Catalog::open(&path).unwrap();
        assert_eq!(catalog.count().unwrap(), 0);
    }
}

#[test]
fn test_create_existing_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.lumcat");

    let _catalog = Catalog::create(&path).unwrap();
    let result = Catalog::create(&path);
    assert!(result.is_err());
}

#[test]
fn test_open_nonexistent_fails() {
    let result = Catalog::open(Path::new("/nonexistent/path.lumcat"));
    assert!(result.is_err());
}

#[test]
fn test_open_or_create_reports_real_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken.lumcat");
    assert!(Catalog::open_or_create(&path).is_ok());

    std::fs::write(&path, "not a database, but long enough to be read as one").unwrap();
    let result = Catalog::open_or_create(&path);
    assert!(matches!(result, Err(CatalogError::Database(_))));
}

#[test]
fn test_corrupt_row_is_an_error() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("test.jpg");
    catalog.insert_image(&image).unwrap();
    catalog
        .conn
        .execute("UPDATE images SET format = 'bogus'", [])
        .unwrap();

    assert!(catalog.get_image(image.id).is_err());
    assert!(catalog.list_images().is_err());
    assert!(catalog.find_by_path(&image.path).is_err());
}

#[test]
fn test_insert_and_get_image() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("test.jpg");
    let image_id = image.id;

    catalog.insert_image(&image).unwrap();
    assert_eq!(catalog.count().unwrap(), 1);

    let (retrieved, graph) = catalog.get_image(image_id).unwrap();
    assert_eq!(retrieved.id, image.id);
    assert_eq!(retrieved.filename, image.filename);
    assert_eq!(retrieved.width, image.width);
    assert_eq!(retrieved.height, image.height);
    assert_eq!(retrieved.format, image.format);
    assert!(graph.layers.is_empty());
}

#[test]
fn test_camera_metadata_round_trip_and_variant_update() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("camera.jpg");
    image.camera = Some(CameraInfo {
        maker: Some("Canon".into()),
        model: Some("EOS R5".into()),
        lens: Some("RF 50mm".into()),
    });
    catalog.insert_image(&image).unwrap();
    let copy = catalog.create_variant(image.id).unwrap();
    assert_eq!(copy.camera, image.camera);

    let empty = CameraInfo::default();
    catalog
        .update_file_info(
            &image.path,
            [6000, 4000],
            FileCaptureTime {
                captured_at: None,
                has_capture_time: false,
                details: None,
                file_hash: &image.file_hash,
            },
            Some(&empty),
        )
        .unwrap();
    for id in [image.id, copy.id] {
        let (stored, _) = catalog.get_image(id).unwrap();
        assert_eq!(stored.camera, Some(empty.clone()));
    }
}

#[test]
fn test_replace_file_refreshes_camera_for_every_variant() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("old.jpg");
    catalog.insert_image(&image).unwrap();
    let copy = catalog.create_variant(image.id).unwrap();
    let camera = CameraInfo {
        maker: Some("Nikon".into()),
        model: Some("Z6".into()),
        lens: None,
    };
    let new = NewFile {
        path: PathBuf::from("/photos/new.jpg"),
        format: ImageFormat::Jpeg,
        file_hash: "new hash".into(),
        size: [12, 8],
        captured_at: None,
        has_capture_time: false,
        capture_time_details: None,
        camera: camera.clone(),
    };
    catalog.replace_file(&image.path, &new).unwrap();

    for id in [image.id, copy.id] {
        let (stored, _) = catalog.get_image(id).unwrap();
        assert_eq!(stored.camera, Some(camera.clone()));
        assert_eq!(stored.path, new.path);
    }
}

#[test]
fn test_capture_time_details_round_trip_and_variant() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("capture-time.jpg");
    let time = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(10, 30, 0)
        .unwrap();
    let details = CaptureTimeDetails::from_source(
        time,
        true,
        Some(7_200),
        Some("Europe/Helsinki".into()),
        CaptureTimeProvenance::Exif,
        "2025:05:01 10:30:00".into(),
    );
    image.captured_at = Some(time);
    image.has_capture_time = true;
    image.capture_time_details = Some(details.clone());
    catalog.insert_image(&image).unwrap();

    let stored = catalog.image(image.id).unwrap();
    assert_eq!(stored.capture_time_details, Some(details.clone()));
    let copy = catalog.create_variant(image.id).unwrap();
    assert_eq!(copy.capture_time_details, Some(details));
    assert_eq!(catalog.schema_snapshot().unwrap().version, 22);
}

#[test]
fn test_legacy_user_time_does_not_inherit_the_file_offset() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("legacy-user.jpg");
    let user_time = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap();
    let file_time = user_time - chrono::TimeDelta::hours(2);
    image.captured_at = Some(user_time);
    image.has_capture_time = true;
    catalog.insert_image(&image).unwrap();
    catalog.mark_description_as_own(image.id).unwrap();
    let file_details = CaptureTimeDetails::from_source(
        file_time,
        true,
        Some(7_200),
        Some("Europe/Helsinki".into()),
        CaptureTimeProvenance::Exif,
        "file raw".into(),
    );

    catalog
        .update_file_info(
            &image.path,
            [6000, 4000],
            FileCaptureTime {
                captured_at: Some(file_time),
                has_capture_time: true,
                details: Some(&file_details),
                file_hash: &image.file_hash,
            },
            None,
        )
        .unwrap();
    let stored = catalog.image(image.id).unwrap();
    assert_eq!(stored.captured_at, Some(user_time));
    let details = stored.capture_time_details.unwrap();
    assert_eq!(details.provenance, CaptureTimeProvenance::User);
    assert_eq!(details.offset_seconds, None);
    assert_eq!(details.zone_name, None);
    let original = details.original.unwrap();
    assert_eq!(original.local, file_time);
    assert_eq!(original.offset_seconds, Some(7_200));
}

#[test]
fn test_matching_legacy_time_adopts_file_details() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("legacy-match.jpg");
    let time = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(10, 0, 0)
        .unwrap();
    image.captured_at = Some(time);
    image.has_capture_time = true;
    catalog.insert_image(&image).unwrap();
    let details = CaptureTimeDetails::from_source(
        time,
        true,
        Some(-14_400),
        None,
        CaptureTimeProvenance::Xmp,
        "xmp raw".into(),
    );
    catalog
        .update_file_info(
            &image.path,
            [6000, 4000],
            FileCaptureTime {
                captured_at: Some(time),
                has_capture_time: true,
                details: Some(&details),
                file_hash: &image.file_hash,
            },
            None,
        )
        .unwrap();
    assert_eq!(
        catalog.image(image.id).unwrap().capture_time_details,
        Some(details)
    );
}

#[test]
fn test_mtime_fallback_does_not_replace_known_legacy_time() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("known-legacy.jpg");
    let known = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(10, 0, 0)
        .unwrap();
    image.captured_at = Some(known);
    image.has_capture_time = true;
    catalog.insert_image(&image).unwrap();
    let modified = known + chrono::TimeDelta::days(1);
    let fallback = CaptureTimeDetails::from_source(
        modified,
        false,
        None,
        None,
        CaptureTimeProvenance::FileModified,
        "mtime".into(),
    );

    catalog
        .update_file_info(
            &image.path,
            [6000, 4000],
            FileCaptureTime {
                captured_at: Some(modified),
                has_capture_time: false,
                details: Some(&fallback),
                file_hash: &image.file_hash,
            },
            None,
        )
        .unwrap();
    let stored = catalog.image(image.id).unwrap();
    assert_eq!(stored.captured_at, Some(known));
    assert!(stored.has_capture_time);
    let details = stored.capture_time_details.unwrap();
    assert_eq!(details.provenance, CaptureTimeProvenance::Legacy);
    assert_eq!(details.offset_seconds, None);
    let original = details.original.unwrap();
    assert_eq!(original.local, known);
    assert!(original.has_capture_time);
}

#[test]
fn test_hash_mismatch_preserves_time_details_and_camera() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("old-identity.jpg");
    let old_time = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(10, 0, 0)
        .unwrap();
    let old_details = CaptureTimeDetails::from_source(
        old_time,
        true,
        Some(7_200),
        Some("Europe/Helsinki".into()),
        CaptureTimeProvenance::Exif,
        "old raw".into(),
    );
    let old_camera = CameraInfo {
        maker: Some("Canon".into()),
        model: Some("EOS R5".into()),
        lens: None,
    };
    image.captured_at = Some(old_time);
    image.has_capture_time = true;
    image.capture_time_details = Some(old_details.clone());
    image.camera = Some(old_camera.clone());
    catalog.insert_image(&image).unwrap();

    let new_time = old_time + chrono::TimeDelta::days(1);
    let new_details = CaptureTimeDetails::from_source(
        new_time,
        true,
        Some(-18_000),
        None,
        CaptureTimeProvenance::Xmp,
        "new raw".into(),
    );
    let new_camera = CameraInfo {
        maker: Some("Nikon".into()),
        model: Some("Z6".into()),
        lens: None,
    };
    catalog
        .update_file_info(
            &image.path,
            [12, 8],
            FileCaptureTime {
                captured_at: Some(new_time),
                has_capture_time: true,
                details: Some(&new_details),
                file_hash: "different hash",
            },
            Some(&new_camera),
        )
        .unwrap();
    let stored = catalog.image(image.id).unwrap();
    assert_eq!((stored.width, stored.height), (12, 8));
    assert_eq!(stored.captured_at, Some(old_time));
    assert_eq!(stored.capture_time_details, Some(old_details));
    assert_eq!(stored.camera, Some(old_camera));
    assert_eq!(stored.file_hash, image.file_hash);
}

#[test]
fn test_user_estimated_time_survives_refresh_and_replacement() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("user-estimated.jpg");
    let estimated = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(10, 0, 0)
        .unwrap();
    let mut details = CaptureTimeDetails::from_source(
        estimated,
        false,
        None,
        None,
        CaptureTimeProvenance::FileModified,
        "mtime".into(),
    );
    details.mark_user(estimated, false);
    details.set_offset(Some(3_600));
    image.captured_at = Some(estimated);
    image.has_capture_time = false;
    image.capture_time_details = Some(details.clone());
    catalog.insert_image(&image).unwrap();
    catalog.mark_description_as_own(image.id).unwrap();

    let replacement_time = estimated + chrono::TimeDelta::days(1);
    let replacement_details = CaptureTimeDetails::from_source(
        replacement_time,
        true,
        Some(7_200),
        None,
        CaptureTimeProvenance::Exif,
        "replacement".into(),
    );
    catalog
        .update_file_info(
            &image.path,
            [6000, 4000],
            FileCaptureTime {
                captured_at: Some(replacement_time),
                has_capture_time: true,
                details: Some(&replacement_details),
                file_hash: &image.file_hash,
            },
            None,
        )
        .unwrap();
    let stored = catalog.image(image.id).unwrap();
    assert_eq!(stored.captured_at, Some(estimated));
    assert!(!stored.has_capture_time);
    assert_eq!(stored.capture_time_details, Some(details.clone()));

    let new_path = PathBuf::from("/photos/replacement.jpg");
    let new_file = NewFile {
        path: new_path,
        format: ImageFormat::Jpeg,
        file_hash: "new hash".into(),
        size: [12, 8],
        captured_at: Some(replacement_time),
        has_capture_time: true,
        capture_time_details: Some(replacement_details),
        camera: CameraInfo::default(),
    };
    catalog.replace_file(&image.path, &new_file).unwrap();
    let stored = catalog.image(image.id).unwrap();
    assert_eq!(stored.file_hash, "new hash");
    assert_eq!(stored.captured_at, Some(estimated));
    assert!(!stored.has_capture_time);
    assert_eq!(stored.capture_time_details, Some(details));
}

#[test]
fn test_user_details_without_original_are_enriched_without_changing_the_value() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("user-original-enrichment.jpg");
    let user_time = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap();
    let file_time = user_time - chrono::TimeDelta::hours(2);
    let mut user_details = CaptureTimeDetails::new(CaptureTimeProvenance::User);
    user_details.offset_seconds = Some(3_600);
    user_details.zone_name = Some("User/Zone".into());
    image.captured_at = Some(user_time);
    image.has_capture_time = false;
    image.capture_time_details = Some(user_details.clone());
    catalog.insert_image(&image).unwrap();
    // User provenance protects the value even when an older import did not set the
    // description-ownership flag.
    assert!(!catalog.has_own_description(image.id).unwrap());
    let file_details = CaptureTimeDetails::from_source(
        file_time,
        false,
        None,
        None,
        CaptureTimeProvenance::FileModified,
        "mtime".into(),
    );

    catalog
        .update_file_info(
            &image.path,
            [6000, 4000],
            FileCaptureTime {
                captured_at: Some(file_time),
                has_capture_time: false,
                details: Some(&file_details),
                file_hash: &image.file_hash,
            },
            None,
        )
        .unwrap();
    let stored = catalog.image(image.id).unwrap();
    assert_eq!(stored.captured_at, Some(user_time));
    assert!(!stored.has_capture_time);
    let details = stored.capture_time_details.unwrap();
    assert_eq!(details.provenance, CaptureTimeProvenance::User);
    assert_eq!(details.offset_seconds, Some(3_600));
    assert_eq!(details.zone_name.as_deref(), Some("User/Zone"));
    let original = details.original.unwrap();
    assert_eq!(original.local, file_time);
    assert!(!original.has_capture_time);
    assert_eq!(original.provenance, CaptureTimeProvenance::FileModified);
    assert_eq!(original.raw, "mtime");
}

#[test]
fn test_user_details_keep_an_incompatible_original_unknown() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("user-original-incompatible.jpg");
    let user_time = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap();
    let file_time = user_time - chrono::TimeDelta::hours(2);
    let mut user_details = CaptureTimeDetails::new(CaptureTimeProvenance::User);
    user_details.offset_seconds = Some(3_600);
    image.captured_at = Some(user_time);
    image.has_capture_time = true;
    image.capture_time_details = Some(user_details.clone());
    catalog.insert_image(&image).unwrap();
    let file_details = CaptureTimeDetails::from_source(
        file_time,
        true,
        Some(7_200),
        None,
        CaptureTimeProvenance::Exif,
        "file raw".into(),
    );

    catalog
        .update_file_info(
            &image.path,
            [6000, 4000],
            FileCaptureTime {
                // The envelope describes file_time, not the value supplied as the file's
                // effective time, so it cannot provide a compatible reset original.
                captured_at: Some(user_time),
                has_capture_time: true,
                details: Some(&file_details),
                file_hash: &image.file_hash,
            },
            None,
        )
        .unwrap();
    let stored = catalog.image(image.id).unwrap();
    assert_eq!(stored.captured_at, Some(user_time));
    assert!(stored.has_capture_time);
    let details = stored.capture_time_details.unwrap();
    assert_eq!(details.offset_seconds, Some(3_600));
    assert_eq!(details.original, None);
}

#[test]
fn test_user_known_legacy_time_keeps_the_estimated_file_original() {
    let catalog = Catalog::in_memory().unwrap();
    let mut image = make_test_image("user-known-estimated-original.jpg");
    let user_time = chrono::NaiveDate::from_ymd_opt(2025, 5, 1)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap();
    let file_time = user_time - chrono::TimeDelta::hours(2);
    image.captured_at = Some(user_time);
    image.has_capture_time = true;
    catalog.insert_image(&image).unwrap();
    catalog.mark_description_as_own(image.id).unwrap();
    let file_details = CaptureTimeDetails::from_source(
        file_time,
        false,
        None,
        None,
        CaptureTimeProvenance::FileModified,
        "mtime".into(),
    );

    catalog
        .update_file_info(
            &image.path,
            [6000, 4000],
            FileCaptureTime {
                captured_at: Some(file_time),
                has_capture_time: false,
                details: Some(&file_details),
                file_hash: &image.file_hash,
            },
            None,
        )
        .unwrap();
    let stored = catalog.image(image.id).unwrap();
    assert_eq!(stored.captured_at, Some(user_time));
    assert!(stored.has_capture_time);
    let details = stored.capture_time_details.unwrap();
    assert_eq!(details.provenance, CaptureTimeProvenance::User);
    let original = details.original.unwrap();
    assert_eq!(original.local, file_time);
    assert!(!original.has_capture_time);
    assert_eq!(original.provenance, CaptureTimeProvenance::FileModified);
}

#[test]
fn test_damaged_capture_time_details_are_an_error() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("damaged-capture-time.jpg");
    catalog.insert_image(&image).unwrap();
    catalog
        .conn
        .execute("UPDATE images SET capture_time_details = '{'", [])
        .unwrap();
    assert!(catalog.get_image(image.id).is_err());
    assert!(catalog.list_images().is_err());
}

#[test]
fn test_damaged_camera_metadata_is_an_error() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("damaged-camera.jpg");
    catalog.insert_image(&image).unwrap();
    catalog
        .conn
        .execute("UPDATE images SET camera = '{'", [])
        .unwrap();
    assert!(catalog.get_image(image.id).is_err());
    assert!(catalog.list_images().is_err());
}

#[test]
fn test_get_nonexistent_image() {
    let catalog = Catalog::in_memory().unwrap();
    let result = catalog.get_image(ImageId::new());
    assert!(result.is_err());
}

#[test]
fn test_list_images() {
    let catalog = Catalog::in_memory().unwrap();

    catalog.insert_image(&make_test_image("a.jpg")).unwrap();
    catalog.insert_image(&make_test_image("b.jpg")).unwrap();
    catalog.insert_image(&make_test_image("c.jpg")).unwrap();

    let images = catalog.list_images().unwrap();
    assert_eq!(images.len(), 3);
}

#[test]
fn test_update_edit_graph() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("test.jpg");
    let image_id = image.id;

    catalog.insert_image(&image).unwrap();

    // Update with an exposure layer
    let mut graph = EditGraph::new(image_id);
    graph.base.light.exposure = 0.5;
    graph.add_layer(Layer::exposure(0.25));
    catalog.update_edit_graph(image_id, &graph).unwrap();

    // Verify
    let (_, retrieved_graph) = catalog.get_image(image_id).unwrap();
    assert_eq!(retrieved_graph, graph);
}

#[test]
fn test_update_nonexistent_image_graph() {
    let catalog = Catalog::in_memory().unwrap();
    let graph = EditGraph::new(ImageId::new());
    let result = catalog.update_edit_graph(ImageId::new(), &graph);
    assert!(result.is_err());
}

#[test]
fn test_delete_image() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("test.jpg");
    let image_id = image.id;

    catalog.insert_image(&image).unwrap();
    assert_eq!(catalog.count().unwrap(), 1);

    catalog.delete_images(&[image_id]).unwrap();
    assert_eq!(catalog.count().unwrap(), 0);
}

#[test]
fn test_delete_images_if_unchanged_checks_complete_variant_set() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("test.jpg");
    catalog.insert_image(&image).unwrap();
    let copy = catalog.create_variant(image.id).unwrap();

    let expected = catalog.list_images().unwrap();
    assert!(
        !catalog
            .delete_images_if_unchanged(&[image.id], &image.path, None, &expected)
            .unwrap()
    );
    assert_eq!(catalog.count().unwrap(), 2);
    assert!(
        catalog
            .delete_images_if_unchanged(&[image.id, copy.id], &image.path, None, &expected,)
            .unwrap()
    );
    assert_eq!(catalog.count().unwrap(), 0);
}

#[test]
fn test_delete_images_if_unchanged_checks_outside_companion_owners() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("test.jpg");
    let other = make_test_image("other.jpg");
    catalog.insert_image(&image).unwrap();
    catalog.insert_image(&other).unwrap();
    let expected = catalog.list_images().unwrap();

    catalog
        .set_companion(
            &other.path,
            &crate::Companion {
                path: image.path.clone(),
                file_hash: "new owner".into(),
            },
        )
        .unwrap();

    assert!(
        !catalog
            .delete_images_if_unchanged(&[image.id], &image.path, None, &expected)
            .unwrap()
    );
    assert!(catalog.image(image.id).is_ok());
    assert_eq!(
        catalog.image(other.id).unwrap().companion,
        Some(image.path.clone())
    );
}

#[test]
fn test_delete_nonexistent_image() {
    let catalog = Catalog::in_memory().unwrap();
    let result = catalog.delete_images(&[ImageId::new()]);
    assert!(result.is_err());
}

#[test]
fn test_find_by_path() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("findme.jpg");
    let path = image.path.clone();

    catalog.insert_image(&image).unwrap();

    let found = catalog.find_by_path(&path).unwrap();
    assert!(found.is_some());
    assert_eq!(found.unwrap().id, image.id);

    let not_found = catalog
        .find_by_path(Path::new("/photos/nonexistent.jpg"))
        .unwrap();
    assert!(not_found.is_none());
}

#[test]
fn test_duplicate_path_fails() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("dup.jpg");

    catalog.insert_image(&image).unwrap();
    let result = catalog.insert_image(&image);
    assert!(result.is_err());
}

#[test]
fn test_variants_have_independent_edits() {
    let catalog = Catalog::in_memory().unwrap();
    let image = make_test_image("a.jpg");
    let mut graph = EditGraph::new(image.id);
    graph.base.light.exposure = 1.0;
    catalog.insert_image_with_graph(&image, &graph).unwrap();

    let copy = catalog.create_variant(image.id).unwrap();
    assert_eq!((copy.variant, &copy.path), (1, &image.path));
    assert_eq!(catalog.create_variant(copy.id).unwrap().variant, 2);

    let (_, mut copy_graph) = catalog.get_image(copy.id).unwrap();
    assert_eq!(copy_graph.image_id, copy.id);
    assert_eq!(copy_graph.base.light.exposure, 1.0);
    copy_graph.base.light.exposure = -1.0;
    catalog.update_edit_graph(copy.id, &copy_graph).unwrap();

    assert_eq!(
        catalog.get_image(image.id).unwrap().1.base.light.exposure,
        1.0
    );
    let found = catalog.find_by_path(&image.path).unwrap().unwrap();
    assert_eq!(found.id, image.id);
}

#[test]
fn test_persistence_across_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("persist.lumcat");
    let image = make_test_image("persist.jpg");
    let image_id = image.id;

    // Insert and close
    {
        let catalog = Catalog::create(&path).unwrap();
        catalog.insert_image(&image).unwrap();

        let mut graph = EditGraph::new(image_id);
        graph.base.light.exposure = 1.0;
        catalog.update_edit_graph(image_id, &graph).unwrap();
    }

    // Reopen and verify
    {
        let catalog = Catalog::open(&path).unwrap();
        assert_eq!(catalog.count().unwrap(), 1);

        let (retrieved, graph) = catalog.get_image(image_id).unwrap();
        assert_eq!(retrieved.filename, "persist.jpg");
        assert_eq!(graph.base.light.exposure, 1.0);
    }
}

#[test]
fn test_previous_catalog_is_copied_once() {
    let dir = tempfile::tempdir().unwrap();
    let previous = dir.path().join("old/default.apcat");
    let path = dir.path().join("new/default.lumcat");
    let first = make_test_image("first.jpg");
    Catalog::create(&previous)
        .unwrap()
        .insert_image(&first)
        .unwrap();

    let catalog = Catalog::open_or_copy(&path, &previous).unwrap();
    assert_eq!(catalog.list_images().unwrap().len(), 1);
    catalog
        .insert_image(&make_test_image("second.jpg"))
        .unwrap();
    drop(catalog);

    // The next start keeps the new catalog, and the old one is unchanged.
    let catalog = Catalog::open_or_copy(&path, &previous).unwrap();
    assert_eq!(catalog.list_images().unwrap().len(), 2);
    assert_eq!(
        Catalog::open(&previous)
            .unwrap()
            .list_images()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn test_unreadable_previous_catalog_is_not_replaced_by_an_empty_one() {
    let dir = tempfile::tempdir().unwrap();
    let previous = dir.path().join("default.apcat");
    let path = dir.path().join("default.lumcat");
    std::fs::write(&previous, "not a database").unwrap();

    assert!(Catalog::open_or_copy(&path, &previous).is_err());
    assert!(!path.exists());
}

#[test]
fn test_no_previous_catalog_creates_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("default.lumcat");
    let catalog = Catalog::open_or_copy(&path, &dir.path().join("none.apcat")).unwrap();
    assert!(catalog.list_images().unwrap().is_empty());
}
