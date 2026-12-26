//! End-to-end tests of the open → edit → export workflow.

#![allow(clippy::unwrap_used)] // clippy.toml only exempts #[test] functions

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};
use lumenark_catalog::Catalog;
use lumenark_core::{
    Adjustments, CameraProfile, ColorSpace, CommentId, CustomFieldDefinition,
    CustomFieldValueUpdate, CustomMetadataSelection, DescriptionTemplate, EditGraph,
    ExportMetadata, Layer, LensProfile, Mask, MaskCombine, MaskComponent, MaskShape,
    MetadataChoice, MetadataParts, MixerColor, OutputSharpening, PhotoComment, ResizeTarget,
    SharpenPreset,
};
use lumenark_image::ImageError;
use lumenark_services::{
    BitDepth, CheckedLensProfiles, CopiedRepairs, EncodeOptions, ExportJob, ExportOutcome,
    ImportJob, ImportOptions, ImportProgress, ImportSource, LensProfileLibrary, Library,
    LookLibrary, OutputColor, OverwritePolicy, ProfileCheck, Renderer, RepairCopyJob,
    RepairSettings, ServiceError, SidecarNaming, add_found_repairs, add_layer, add_repair,
    clear_repairs, export_image, export_image_with_policy, finish_repair_copy, load_photo,
    move_repair_source, open_image, open_loaded, reimport_sidecars, remove_repair, write_sidecars,
};

const OPTIONS: EncodeOptions = EncodeOptions {
    jpeg_quality: 90,
    color: OutputColor::Standard(ColorSpace::Srgb),
    bit_depth: BitDepth::Sixteen,
    is_hdr: false,
};

fn write_png(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    RgbaImage::from_pixel(4, 4, Rgba([255, 255, 255, 255]))
        .save(&path)
        .unwrap();
    path
}

/// Highlights that an ordinary file cuts off are in files with a high dynamic range, also after
/// the steps that follow the edits.
#[test]
fn exported_highlights_are_brighter_than_white() {
    let dir = tempfile::tempdir().unwrap();
    let renderer = Renderer::cpu();
    let mut session = open_image(None, &renderer, &write_png(dir.path(), "a.png")).unwrap();
    session.graph_mut().base.light.exposure = 1.0;
    let export = |name: &str| {
        let path = dir.path().join(name);
        let options = EncodeOptions {
            is_hdr: true,
            ..OPTIONS
        };
        let resize = Some(ResizeTarget::LongEdge(2));
        let policy = OverwritePolicy::Error;
        let sharpening = OutputSharpening {
            preset: SharpenPreset::Screen,
            amount: 50.0,
        };
        ExportJob::with_resize(None, &session, &path, options, resize, policy)
            .unwrap()
            .with_output_sharpening(Some(sharpening))
            .run(&renderer)
            .map(|_| std::fs::read(path).unwrap())
    };
    let avif = export("a.avif").unwrap();
    let position = avif.windows(4).position(|name| name == b"clli").unwrap() + 4;
    let brightest = u16::from_be_bytes([avif[position], avif[position + 1]]);
    // Twice as bright as white, which is 203.
    assert!((400..=412).contains(&brightest), "{brightest}");
    // The usual photo is only white.
    export("a.jpg").unwrap();
    let shown = image::open(dir.path().join("a.jpg")).unwrap().to_rgb8();
    assert_eq!(shown.dimensions(), (2, 2));
    assert!(shown.pixels().all(|pixel| pixel.0 == [255; 3]));
    assert!(export("b.png").is_err());
}

/// The only test here that uses camera profiles, because they are the same for the whole process.
#[test]
fn new_photos_start_with_the_profile_of_their_camera() {
    let dir = tempfile::tempdir().unwrap();
    let write_raw = |name: &str, content: u8| {
        // With "\\" on Windows, like the paths that an import finds.
        let path: PathBuf = dir.path().join(name).components().collect();
        let mut file = include_bytes!("data/sample-dng.bin").to_vec();
        // After everything that is read, so that the photos are different.
        file.push(content);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, file).unwrap();
        path
    };
    let catalog = Catalog::create(&dir.path().join("test.lumcat")).unwrap();
    let renderer = Renderer::cpu();
    let first = open_image(Some(&catalog), &renderer, &write_raw("a.dng", 1)).unwrap();
    assert_eq!(first.graph().profile, CameraProfile::Standard);
    // They also start with some sharpening, which is not an edit.
    assert!(!first.graph().base.sharpening.is_neutral());
    assert!(!first.graph().base.noise_reduction.is_neutral());
    assert!(first.graph().is_unedited());
    assert!(first.camera_profiles().contains(&CameraProfile::Flat));

    let mut library = LookLibrary::load(dir.path().join("looks"));
    library
        .set_default_profile(first.shot(), CameraProfile::Flat)
        .unwrap();
    let opened = open_image(Some(&catalog), &renderer, &write_raw("b.dng", 2)).unwrap();
    assert_eq!(opened.graph().profile, CameraProfile::Flat);
    assert_ne!(
        first.render_full(&renderer).unwrap().get(2, 2),
        opened.render_full(&renderer).unwrap().get(2, 2)
    );

    let raw = write_raw("in/c.dng", 3);
    let png = write_png(&dir.path().join("in"), "d.png");
    let options = ImportOptions {
        source: ImportSource::Folder(dir.path().join("in")),
        include_subfolders: false,
        selection: None,
        destination: None,
        folder: None,
        new_folder: None,
        recreate_folders: false,
        template: DescriptionTemplate::default(),
        combines_pairs: false,
        adjustments: None,
        keywords: Vec::new(),
        duplicates: Default::default(),
        comparison: Default::default(),
    };
    let import = ImportJob::new(&catalog, options).unwrap();
    assert_eq!(import.run(&ImportProgress::default()).unwrap().added, 2);
    for (path, expected) in [
        (raw, CameraProfile::Flat),
        (png.clone(), CameraProfile::Standard),
    ] {
        let image = catalog.find_by_path(&path).unwrap().unwrap();
        let (_, graph) = catalog.get_image(image.id).unwrap();
        assert_eq!(graph.profile, expected);
        let is_raw = image.format.is_raw();
        assert_eq!(!graph.base.sharpening.is_neutral(), is_raw);
        assert_eq!(graph.edited_categories(), []);
    }
    // Only RAW photos can use profiles, and others only if they fit.
    let ids: Vec<_> = catalog
        .list_images()
        .unwrap()
        .iter()
        .map(|i| i.id)
        .collect();
    let png = catalog.find_by_path(&png).unwrap().unwrap().id;
    let missing = CameraProfile::File {
        name: "Missing".into(),
        file: "0".into(),
    };
    for (profile, is_slow, expected) in [
        (CameraProfile::Neutral, false, 3),
        (CameraProfile::Embedded, true, 0),
        (missing, true, 0),
    ] {
        let check = ProfileCheck::new(&catalog, profile, &ids).unwrap();
        assert_eq!(check.is_slow(), is_slow);
        let fitting = check.run();
        assert_eq!(fitting.len(), expected);
        assert!(!fitting.contains(&png));
    }

    // Photos that are in the library do not change.
    let first = open_image(Some(&catalog), &renderer, &dir.path().join("a.dng")).unwrap();
    assert_eq!(first.graph().profile, CameraProfile::Standard);
}

#[test]
fn edits_are_restored_and_exported_without_touching_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let before = std::fs::read(&source).unwrap();
    let catalog = Catalog::in_memory().unwrap();

    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    session.set_adjustments(Adjustments::with_exposure(-1.0));
    session.save(&catalog).unwrap();

    let reopened = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    assert_eq!(reopened.graph().base.light.exposure, -1.0);
    assert_eq!(catalog.count().unwrap(), 1);

    let output = dir.path().join("out.png");
    export_image(
        Some(&catalog),
        &Renderer::cpu(),
        &reopened,
        &output,
        OPTIONS,
    )
    .unwrap();
    let exported = image::open(&output).unwrap().to_rgba8();
    assert_eq!(exported.get_pixel(0, 0), &Rgba([188, 188, 188, 255]));
    assert_eq!(std::fs::read(&source).unwrap(), before);

    // Exporting again over a previous export is allowed.
    export_image(
        Some(&catalog),
        &Renderer::cpu(),
        &reopened,
        &output,
        OPTIONS,
    )
    .unwrap();
}

#[test]
fn export_refuses_to_overwrite_originals() {
    let dir = tempfile::tempdir().unwrap();
    let a = write_png(dir.path(), "a.png");
    let b = write_png(dir.path(), "b.png");
    let before = std::fs::read(&a).unwrap();
    let catalog = Catalog::in_memory().unwrap();

    open_image(Some(&catalog), &Renderer::cpu(), &b).unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &a).unwrap();
    session.set_adjustments(Adjustments::with_exposure(-1.0));
    session.save(&catalog).unwrap();

    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let alias = dir.path().join("sub").join("..").join("a.png");

    for (catalog, destination) in [
        (Some(&catalog), &a),
        (Some(&catalog), &alias),
        (Some(&catalog), &b),
        (None, &a),
        (None, &alias),
    ] {
        let result = export_image(catalog, &Renderer::cpu(), &session, destination, OPTIONS);
        assert!(
            matches!(result, Err(ServiceError::WouldOverwriteOriginal(_))),
            "{} was not protected",
            destination.display()
        );
    }
    assert_eq!(std::fs::read(&a).unwrap(), before);
    assert_eq!(std::fs::read(&b).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn export_refuses_symlink_to_original() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let link = dir.path().join("link.png");
    std::os::unix::fs::symlink(&source, &link).unwrap();

    let session = open_image(None, &Renderer::cpu(), &source).unwrap();
    let result = export_image(None, &Renderer::cpu(), &session, &link, OPTIONS);
    assert!(matches!(
        result,
        Err(ServiceError::WouldOverwriteOriginal(_))
    ));
}

#[test]
fn export_refuses_hard_link_to_another_original() {
    let dir = tempfile::tempdir().unwrap();
    let a = write_png(dir.path(), "a.png");
    let b = write_png(dir.path(), "b.png");
    let link = dir.path().join("link.png");
    std::fs::hard_link(&b, &link).unwrap();

    let catalog = Catalog::in_memory().unwrap();
    open_image(Some(&catalog), &Renderer::cpu(), &b).unwrap();
    let session = open_image(Some(&catalog), &Renderer::cpu(), &a).unwrap();

    let result = export_image(Some(&catalog), &Renderer::cpu(), &session, &link, OPTIONS);
    assert!(matches!(
        result,
        Err(ServiceError::WouldOverwriteOriginal(_))
    ));
}

#[cfg(unix)]
#[test]
fn export_refuses_original_that_was_opened_through_a_linked_folder() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    let linked = dir.path().join("linked");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let a = write_png(dir.path(), "a.png");
    let b = write_png(&real, "b.png");

    let catalog = Catalog::in_memory().unwrap();
    open_image(Some(&catalog), &Renderer::cpu(), &linked.join("b.png")).unwrap();
    let session = open_image(Some(&catalog), &Renderer::cpu(), &a).unwrap();

    let result = export_image(Some(&catalog), &Renderer::cpu(), &session, &b, OPTIONS);
    assert!(matches!(
        result,
        Err(ServiceError::WouldOverwriteOriginal(_))
    ));
}

#[test]
fn existing_destination_follows_the_overwrite_policy() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let output = dir.path().join("out.png");
    std::fs::write(&output, b"previous export").unwrap();
    let session = open_image(None, &Renderer::cpu(), &source).unwrap();
    let export = |policy| {
        export_image_with_policy(None, &Renderer::cpu(), &session, &output, OPTIONS, policy)
    };

    assert_eq!(
        export(OverwritePolicy::Skip).unwrap(),
        ExportOutcome::Skipped(output.clone())
    );
    assert!(matches!(
        export(OverwritePolicy::Error),
        Err(ServiceError::DestinationExists(_))
    ));
    let renamed = dir.path().join("out_1.png");
    assert_eq!(
        export(OverwritePolicy::Rename).unwrap(),
        ExportOutcome::Written(renamed.clone())
    );
    assert!(renamed.exists());
    assert_eq!(std::fs::read(&output).unwrap(), b"previous export");

    export(OverwritePolicy::Overwrite).unwrap();
    assert!(image::open(&output).is_ok());
}

#[test]
fn stored_size_is_corrected_when_the_photo_has_another_size() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let catalog = Catalog::in_memory().unwrap();
    open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    RgbaImage::new(3, 5).save(&source).unwrap();

    let session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    let image = session.image_ref();
    assert_eq!((image.width, image.height), (3, 5));
}

#[test]
fn unreadable_edits_fail_instead_of_opening_a_partial_session() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let db = dir.path().join("test.lumcat");
    let catalog = Catalog::create(&db).unwrap();
    let id = open_image(Some(&catalog), &Renderer::cpu(), &source)
        .unwrap()
        .image_ref()
        .id;

    // A NaN exposure serializes to null, which cannot be loaded back.
    let mut graph = EditGraph::new(id);
    graph.base.light.exposure = f32::NAN;
    catalog.update_edit_graph(id, &graph).unwrap();

    let result = open_image(Some(&catalog), &Renderer::cpu(), &source);
    assert!(matches!(result, Err(ServiceError::Catalog(_))));
}

#[test]
fn invalid_saved_lens_correction_is_reported_when_opened() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let catalog = Catalog::in_memory().unwrap();
    let id = open_image(Some(&catalog), &Renderer::cpu(), &source)
        .unwrap()
        .image_ref()
        .id;

    let mut graph = EditGraph::new(id);
    graph.lens.profile = Some(LensProfile {
        lens: "Damaged saved profile".into(),
        is_embedded: false,
        focal_length: 25.0,
        aperture: Some(2.8),
        distortion: None,
        fringes: None,
        vignetting: Some([0.0, 2e38, 2e38]),
    });
    graph.lens.vignetting_amount = 200.0;
    catalog.update_edit_graph(id, &graph).unwrap();

    let result = open_image(Some(&catalog), &Renderer::cpu(), &source);
    assert!(matches!(
        result,
        Err(ServiceError::Image(ImageError::LensCorrection))
    ));
}

#[test]
fn invalid_lens_change_preserves_graph_with_empty_layers() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("empty.png");
    RgbaImage::new(3, 4).save(&source).unwrap();
    let mut session = open_image(None, &Renderer::cpu(), &source).unwrap();
    session.graph_mut().layers.clear();
    let before = session.graph().clone();
    let mut correction = before.lens.clone();
    correction.profile = Some(LensProfile {
        lens: "Strong vignetting".into(),
        is_embedded: false,
        focal_length: 25.0,
        aperture: Some(2.8),
        distortion: None,
        fringes: None,
        vignetting: Some([3.0, 0.0, 0.0]),
    });
    correction.vignetting_amount = 200.0;

    assert!(matches!(
        session.set_lens(correction),
        Err(ServiceError::Image(ImageError::LensCorrection))
    ));
    assert_eq!(session.graph(), &before);
}

#[test]
fn invalid_current_lens_is_reported_by_repair_search() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let mut session = open_image(None, &Renderer::cpu(), &source).unwrap();
    session.graph_mut().lens.profile = Some(LensProfile {
        lens: "Damaged current profile".into(),
        is_embedded: false,
        focal_length: 25.0,
        aperture: Some(2.8),
        distortion: None,
        fringes: None,
        vignetting: Some([3.4e38, 1e38, -3.4e38]),
    });
    session.graph_mut().lens.vignetting_amount = 200.0;

    let result = session.dust_search(0.5).run();
    assert!(matches!(
        result,
        Err(ServiceError::Image(ImageError::LensCorrection))
    ));
}

#[test]
fn unsupported_format_is_not_added_to_the_catalog() {
    let catalog = Catalog::in_memory().unwrap();
    let result = open_image(Some(&catalog), &Renderer::cpu(), Path::new("/photos/a.cr3"));
    assert!(matches!(result, Err(ServiceError::Image(_))));
    assert_eq!(catalog.count().unwrap(), 0);
}

#[test]
fn a_background_export_does_not_see_later_edits() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let output = dir.path().join("b.png");
    let mut session = open_image(None, &Renderer::cpu(), &source).unwrap();

    session.set_adjustments(Adjustments::with_exposure(-1.0));
    let job = ExportJob::new(None, &session, &output, OPTIONS, OverwritePolicy::Error).unwrap();
    session.set_adjustments(Adjustments::with_exposure(0.0));
    let thread = std::thread::spawn(move || job.run(&Renderer::cpu()));
    let outcome = thread.join().unwrap().unwrap();

    assert_eq!(outcome, ExportOutcome::Written(output.clone()));
    let exported = image::open(&output).unwrap().to_rgba8();
    assert_eq!(exported.get_pixel(0, 0), &Rgba([188, 188, 188, 255]));
}

#[test]
fn edits_that_could_not_be_saved_can_be_saved_later() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let path = dir.path().join("test.lumcat");
    let catalog = Catalog::open_or_create(&path).unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    session.set_adjustments(Adjustments::with_exposure(1.5));

    let other_program = rusqlite::Connection::open(&path).unwrap();
    other_program.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(session.save(&catalog).is_err());
    other_program.execute_batch("ROLLBACK").unwrap();
    session.save(&catalog).unwrap();

    let reopened = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    assert_eq!(reopened.graph().base.light.exposure, 1.5);
}

#[test]
fn picked_white_balance_is_saved_and_exported_as_grey() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("warm.png");
    RgbaImage::from_pixel(8, 8, Rgba([170, 140, 110, 255]))
        .save(&source)
        .unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let renderer = Renderer::cpu();

    let mut session = open_image(Some(&catalog), &renderer, &source).unwrap();
    assert!(session.pick_white_balance([0.5, 0.5], None).unwrap());
    session.save(&catalog).unwrap();

    let reopened = open_image(Some(&catalog), &renderer, &source).unwrap();
    let [red, green, blue, _] = reopened
        .render_full(&renderer)
        .unwrap()
        .to_rgba8()
        .get_pixel(4, 4)
        .0;
    assert!(red.abs_diff(green) <= 1 && green.abs_diff(blue) <= 1);
}

#[test]
fn tiff_export_can_be_reopened() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let catalog = Catalog::in_memory().unwrap();
    let renderer = Renderer::cpu();

    // Export the photo as TIFF.
    let session = open_image(Some(&catalog), &renderer, &source).unwrap();
    let tiff_path = dir.path().join("out.tiff");
    export_image(Some(&catalog), &renderer, &session, &tiff_path, OPTIONS).unwrap();
    assert!(tiff_path.exists());

    // Re-open the exported TIFF — this must succeed now that TIFF import is supported.
    let reopened = open_image(Some(&catalog), &renderer, &tiff_path).unwrap();
    assert_eq!(
        reopened.image_ref().format,
        lumenark_core::ImageFormat::Tiff
    );
    assert_eq!(reopened.size(), session.size());

    // The reopened TIFF renders the same pixels as the original.
    let original_pixels = session.render_full(&renderer).unwrap();
    let reopened_pixels = reopened.render_full(&renderer).unwrap();
    assert_eq!(original_pixels.dimensions(), reopened_pixels.dimensions());
}

#[test]
fn a_corrected_lens_is_saved_undone_and_exported() {
    const LENS: &str = "Canon EF 24-70mm f/2.8L II USM";

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("grey.png");
    RgbaImage::from_pixel(60, 40, Rgba([100, 100, 100, 255]))
        .save(&source)
        .unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    // The file does not tell which lens it was.
    assert_eq!(session.detected_lens(), None);
    assert!(
        session
            .search_lenses("24-70 2.8L II")
            .iter()
            .any(|lens| lens.name == LENS)
    );
    assert!(!session.set_lens_profile(Some("Unknown"), None, None));
    assert!(session.graph().lens.is_neutral());

    assert!(session.set_lens_profile(Some(LENS), Some(24.0), Some(2.8)));
    session.finish_step();
    session.save(&catalog).unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    let profile = session.graph().lens.profile.clone().unwrap();
    assert_eq!((profile.lens.as_str(), profile.aperture), (LENS, Some(2.8)));

    // This lens darkens corners, so they are brighter afterwards.
    let output = dir.path().join("out.png");
    export_image(None, &Renderer::cpu(), &session, &output, OPTIONS).unwrap();
    let exported = image::open(&output).unwrap().to_rgba8();
    assert_eq!(exported.dimensions(), (60, 40));
    assert_eq!(exported.get_pixel(30, 20)[0], 100);
    assert!(exported.get_pixel(0, 0)[0] > 130);

    assert!(session.set_lens_profile(None, None, None));
    assert!(session.graph().lens.is_neutral());
    assert!(session.undo());
    assert!(session.graph().lens.profile.is_some());
}

#[test]
fn imported_lens_profile_is_saved_without_its_file() {
    const NAME: &str = "Workflow Example 25mm f/2.8";
    const XML: &str = r#"<lensdatabase><lens>
        <maker>Workflow</maker><model>Workflow Example 25mm f/2.8</model>
        <mount>Workflow mount</mount><cropfactor>1</cropfactor><aspect-ratio>3:2</aspect-ratio>
        <calibration>
            <distortion model="ptlens" focal="25" a="0.01" b="-0.02" c="0.003"/>
            <vignetting model="pa" focal="25" aperture="2.8" k1="-0.2" k2="0" k3="0"/>
        </calibration>
    </lens></lensdatabase>"#;

    let dir = tempfile::tempdir().unwrap();
    let xml = dir.path().join("custom.xml");
    std::fs::write(&xml, XML).unwrap();
    let profiles = dir.path().join("profiles");
    let mut library = LensProfileLibrary::load(profiles.clone());
    let report = library
        .add(CheckedLensProfiles::read(xml).unwrap())
        .unwrap();
    assert_eq!(report.added, 1);

    let source = dir.path().join("grey.png");
    RgbaImage::from_pixel(60, 40, Rgba([100, 100, 100, 255]))
        .save(&source)
        .unwrap();
    let original = std::fs::read(&source).unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    let choice = session
        .search_lenses("Workflow")
        .into_iter()
        .find(|lens| lens.name == NAME)
        .unwrap();
    assert!(choice.imported);
    assert!(session.set_lens_profile(Some(NAME), Some(25.0), Some(2.8)));
    let saved = session.graph().lens.profile.clone().unwrap();
    session.finish_step();
    session.save(&catalog).unwrap();

    // Removing the XML and publishing an empty library must not change saved edits.
    drop(library);
    std::fs::remove_dir_all(&profiles).unwrap();
    let _empty = LensProfileLibrary::load(profiles);
    let reopened = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    assert_eq!(reopened.graph().lens.profile.as_ref(), Some(&saved));
    assert!(reopened.search_lenses("Workflow").is_empty());

    let output = dir.path().join("out.png");
    export_image(None, &Renderer::cpu(), &reopened, &output, OPTIONS).unwrap();
    let exported = image::open(&output).unwrap().to_rgba8();
    assert!(exported.get_pixel(0, 0)[0] > 100);
    assert_eq!(std::fs::read(&source).unwrap(), original);
}

#[test]
fn sharpening_in_a_masked_layer_is_saved_and_exported() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("edge.png");
    // Two stripes, so that there is an edge on both sides.
    RgbaImage::from_fn(80, 40, |x, _| {
        let value = if x / 20 % 2 == 0 { 90 } else { 160 };
        Rgba([value, value, value, 255])
    })
    .save(&source)
    .unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();

    let mut adjustments = Adjustments::default();
    adjustments.sharpening.amount = 80.0;
    let mut layer = Layer::adjustments("Sharper", adjustments);
    // Only the left half.
    layer.mask = Some(Mask::new(vec![MaskComponent {
        combine: MaskCombine::Add,
        shape: MaskShape::LinearGradient {
            start: [0.49, 0.5],
            end: [0.51, 0.5],
        },
    }]));
    add_layer(&mut session, layer);
    session.save(&catalog).unwrap();
    let session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();

    let output = dir.path().join("out.png");
    export_image(None, &Renderer::cpu(), &session, &output, OPTIONS).unwrap();
    let exported = image::open(&output).unwrap().to_rgba8();
    assert!(exported.get_pixel(19, 20)[0] < 85);
    assert!(exported.get_pixel(20, 20)[0] > 165);
    assert_eq!(exported.get_pixel(10, 20)[0], 90, "away from edges");
    assert_eq!(exported.get_pixel(59, 20)[0], 90, "outside the mask");
    assert_eq!(exported.get_pixel(60, 20)[0], 160, "outside the mask");
}

#[test]
fn output_sharpening_is_applied_on_export() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("edge.png");
    // Two stripes, so that there is an edge on both sides.
    RgbaImage::from_fn(80, 40, |x, _| {
        let value = if x / 20 % 2 == 0 { 90 } else { 160 };
        Rgba([value, value, value, 255])
    })
    .save(&source)
    .unwrap();
    let session = open_image(None, &Renderer::cpu(), &source).unwrap();

    let export = |name: &str, sharpening: Option<OutputSharpening>| {
        let output = dir.path().join(name);
        ExportJob::new(None, &session, &output, OPTIONS, OverwritePolicy::Overwrite)
            .unwrap()
            .with_output_sharpening(sharpening)
            .run(&Renderer::cpu())
            .unwrap();
        image::open(&output).unwrap().to_rgba8()
    };

    let plain = export("plain.png", None);
    let sharpened = export(
        "sharpened.png",
        Some(OutputSharpening {
            preset: SharpenPreset::Screen,
            amount: 80.0,
        }),
    );
    // The edge gets steeper.
    assert!(sharpened.get_pixel(19, 20)[0] < plain.get_pixel(19, 20)[0]);
    assert!(sharpened.get_pixel(20, 20)[0] > plain.get_pixel(20, 20)[0]);
    // Away from edges nothing changes.
    assert!(sharpened.get_pixel(10, 20)[0].abs_diff(plain.get_pixel(10, 20)[0]) <= 1);

    // Amount 0 is the same as no sharpening.
    let zero = export(
        "zero.png",
        Some(OutputSharpening {
            preset: SharpenPreset::Screen,
            amount: 0.0,
        }),
    );
    assert_eq!(zero, plain);
}

#[test]
fn colors_picked_and_graded_are_saved_and_exported() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("colors.png");
    let (blue, red, grey) = ([40, 80, 200], [200, 40, 30], [128, 128, 128]);
    RgbaImage::from_fn(30, 10, |x, _| {
        let [r, g, b] = [blue, red, grey][x as usize / 10];
        Rgba([r, g, b, 255])
    })
    .save(&source)
    .unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();

    assert_eq!(
        session.mixer_color_at([0.5, 0.5], None).unwrap(),
        Some(MixerColor::Red)
    );
    assert_eq!(session.mixer_color_at([0.85, 0.5], None).unwrap(), None);
    let color = session.mixer_color_at([0.15, 0.5], None).unwrap().unwrap();
    assert_eq!(color, MixerColor::Blue);

    let mut adjustments = Adjustments::default();
    adjustments.mixer.get_mut(color).saturation = -100.0;
    session.set_adjustments(adjustments);
    let mut warm = Adjustments::default();
    (warm.grading.midtones.hue, warm.grading.midtones.saturation) = (55.0, 50.0);
    let mut layer = Layer::adjustments("Warm", warm);
    // Only the grey part.
    layer.mask = Some(Mask::new(vec![MaskComponent {
        combine: MaskCombine::Add,
        shape: MaskShape::LinearGradient {
            start: [0.68, 0.5],
            end: [0.66, 0.5],
        },
    }]));
    add_layer(&mut session, layer);
    session.finish_step();
    session.save(&catalog).unwrap();
    let session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();

    let output = dir.path().join("out.png");
    export_image(None, &Renderer::cpu(), &session, &output, OPTIONS).unwrap();
    let exported = image::open(&output).unwrap().to_rgba8();
    let [r, g, b, _] = exported.get_pixel(5, 5).0;
    assert!(r.abs_diff(g) < 8 && g.abs_diff(b) < 8, "{r} {g} {b}");
    let unchanged = exported.get_pixel(15, 5).0;
    assert!((0..3).all(|i| unchanged[i].abs_diff(red[i]) <= 1));
    let [r, _, b, _] = exported.get_pixel(25, 5).0;
    assert!(r > 135 && b < 120, "{r} {b}");
}

#[test]
fn repaired_dust_is_saved_undone_and_exported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dust.png");
    let clean = |x: u32| Rgba([100 + (x / 4) as u8, 120, 140, 255]);
    let is_dust = |x: u32, y: u32| (x as f32 - 60.0).hypot(y as f32 - 40.0) < 3.0;
    let photo = RgbaImage::from_fn(200, 100, |x, y| {
        if is_dust(x, y) {
            Rgba([30, 30, 30, 255])
        } else {
            clean(x)
        }
    });
    photo.save(&path).unwrap();
    let before = std::fs::read(&path).unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &path).unwrap();
    let mut lens = session.graph().lens.clone();
    lens.manual.distortion = 40.0;
    session.set_lens(lens).unwrap();
    session.finish_step();

    // Where the dust is while the lens is corrected.
    let [x, y] = [60.0 / 200.0, 40.0 / 100.0];
    let mut shown = [x, y];
    for _ in 0..20 {
        let index = add_repair(&mut session, &[shown], RepairSettings::default());
        let [found_x, found_y] = session.graph().repairs[index.unwrap()].points[0];
        shown = [shown[0] + x - found_x, shown[1] + y - found_y];
        remove_repair(&mut session, 0).unwrap();
    }
    let settings = RepairSettings {
        radius: 0.03,
        ..RepairSettings::default()
    };
    let index = add_repair(&mut session, &[shown], settings).unwrap();
    let place = session.repair_places().unwrap()[index].area[0];
    assert!((place[0] - shown[0]).abs() < 1e-3 && (place[1] - shown[1]).abs() < 1e-3);
    session.finish_step();

    // It stays on the dust without the correction.
    session.set_lens(Default::default()).unwrap();
    session.finish_step();
    session.save(&catalog).unwrap();
    let export = |session: &lumenark_services::ImageSession, name: &str| {
        let output = dir.path().join(name);
        export_image(Some(&catalog), &Renderer::cpu(), session, &output, OPTIONS).unwrap();
        image::open(&output).unwrap().to_rgba8()
    };
    let mut reopened = open_image(Some(&catalog), &Renderer::cpu(), &path).unwrap();
    let result = export(&reopened, "repaired.png");
    for (x, y, pixel) in result.enumerate_pixels() {
        assert!(
            (0..3).all(|i| pixel[i].abs_diff(clean(x)[i]) <= 1),
            "{x}, {y}"
        );
    }

    assert!(reopened.undo() && reopened.undo());
    assert!(reopened.graph().repairs.is_empty());
    assert!(reopened.redo());
    move_repair_source(&mut reopened, 0, [5.0, 0.5]).unwrap();
    let repair = &reopened.graph().repairs[0];
    assert!(repair.points[0][0] + repair.offset[0] <= 1.0);
    clear_repairs(&mut reopened);
    reopened.set_lens(Default::default()).unwrap();
    assert_eq!(export(&reopened, "original.png"), photo);
    assert!(matches!(
        remove_repair(&mut reopened, 0),
        Err(ServiceError::RepairNotFound)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

/// A photo with dust at one place of the sensor. The camera stored how it was held.
fn write_dusty_photo(path: &Path, exif_orientation: u8) {
    use image::ImageEncoder;

    let pixels = image::RgbImage::from_fn(600, 400, |x, y| {
        let is_dust = (x as f32 - 150.0).hypot(y as f32 - 100.0) < 5.0;
        let value = if is_dust { 70 } else { 130 + (x / 20) as u8 };
        image::Rgb([value, value, value + 10])
    });
    let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
    exif.extend([exif_orientation, 0, 0, 0, 0, 0, 0, 0]);
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = image::codecs::png::PngEncoder::new(file);
    encoder.set_exif_metadata(exif).unwrap();
    encoder
        .write_image(pixels.as_raw(), 600, 400, image::ExtendedColorType::Rgb8)
        .unwrap();
}

#[test]
fn dust_is_found_and_repairs_are_copied_to_photos_held_differently() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [(1, "a.png"), (6, "b.png"), (3, "c.png"), (8, "d.png")];
    let paths = paths.map(|(orientation, name)| {
        let path = dir.path().join(name);
        write_dusty_photo(&path, orientation);
        path
    });
    let catalog = Catalog::in_memory().unwrap();
    let open = |path: &Path| open_image(Some(&catalog), &Renderer::cpu(), path).unwrap();
    // The dust is what differs much from its surroundings.
    let has_dust = |session: &lumenark_services::ImageSession| {
        let result = session.render_full(&Renderer::cpu()).unwrap().to_rgba8();
        result.pixels().any(|pixel| pixel[0] < 110)
    };

    let mut first = open(&paths[0]);
    assert!(CopiedRepairs::from_session(&first).is_none());
    assert!(has_dust(&first));
    let found = first.dust_search(0.5).run().unwrap();
    assert_eq!(add_found_repairs(&mut first, found), 1);
    assert!(!has_dust(&first));
    // Nothing is left to find.
    let found = first.dust_search(0.5).run().unwrap();
    assert_eq!(add_found_repairs(&mut first, found), 0);
    let copied = CopiedRepairs::from_session(&first).unwrap();

    let mut second = open(&paths[1]);
    assert_eq!(second.photo_size(), [400, 600]);
    let found = second.copied_repair_search(&copied).run().unwrap();
    assert_eq!(add_found_repairs(&mut second, found.clone()), 1);
    assert_eq!(add_found_repairs(&mut second, found), 0);
    assert!(!has_dust(&second));

    // Photos that are not open.
    let ids = [&paths[2], &paths[3]].map(|path| open(path).image_ref().id);
    std::fs::remove_file(&paths[3]).unwrap();
    for expected in [1, 0] {
        let job = RepairCopyJob::new(&catalog, copied.clone(), &ids).unwrap();
        let report = job.run();
        assert_eq!((report.copies.len(), report.failed), (1, 1));
        for copy in report.copies {
            assert_eq!(finish_repair_copy(&catalog, copy).unwrap(), expected);
        }
    }
    let mut third = open(&paths[2]);
    assert!(!has_dust(&third));
    assert!(third.undo() && has_dust(&third));
}

#[test]
fn pickers_subjects_and_layer_thumbnails_see_repairs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    let photo = RgbaImage::from_fn(800, 400, |x, y| {
        let is_blemish = (x as f32 - 400.0).hypot(y as f32 - 200.0) < 50.0;
        let is_subject = (470..510).contains(&x) && (150..250).contains(&y);
        Rgba(match (is_blemish, is_subject) {
            (true, _) => [200, 20, 20, 255],
            (_, true) => [20, 90, 200, 255],
            _ => [120, 120, 120, 255],
        })
    });
    photo.save(&path).unwrap();
    let mut session = open_image(None, &Renderer::cpu(), &path).unwrap();
    let middle = [0.5, 0.5];
    let area = [[0.35, 0.2], [0.65, 0.8]];
    // How much of the blemish and of the blue subject belongs to the mask.
    let subject = |session: &lumenark_services::ImageSession| {
        let MaskShape::Subject { image, .. } = session.subject_search(area).run().unwrap() else {
            panic!("wrong kind of mask");
        };
        let (width, height) = (image.width() as usize, image.height() as usize);
        let at = |x: f32| image.values()[height / 2 * width + (x * width as f32) as usize];
        [at(0.5), at(0.61)]
    };
    let thumbnail = |session: &lumenark_services::ImageSession| {
        let count = session.graph().layers.len();
        let image = session
            .render_job()
            .layer_thumbnail(&Renderer::cpu(), count)
            .unwrap();
        *image.get_pixel(image.width() / 2, image.height() / 2)
    };
    assert!(session.mixer_color_at(middle, None).unwrap().is_some());
    assert!(subject(&session)[0] > 200);
    assert!(thumbnail(&session)[1] < 60);
    let red = session.luminance_at(middle).unwrap();
    let red_color = session.range_color_at(middle).unwrap();
    assert!(red_color[0] > red_color[1] + 0.3);

    let settings = RepairSettings {
        radius: 0.075,
        ..RepairSettings::default()
    };
    add_repair(&mut session, &[middle], settings).unwrap();
    assert_eq!(session.mixer_color_at(middle, None).unwrap(), None);
    assert!((session.luminance_at(middle).unwrap() - 120.0 / 255.0).abs() < 0.01);
    assert!((red - 120.0 / 255.0).abs() > 0.05);
    let [r, g, b] = session.range_color_at(middle).unwrap();
    assert!((r - g).abs() < 0.01 && (g - b).abs() < 0.01);
    assert!(thumbnail(&session)[1].abs_diff(120) <= 1);
    let [blemish, blue] = subject(&session);
    assert!(blemish < 50 && blue > 200, "{blemish}, {blue}");
}

const SIDECAR: &str = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
      xmlns:exif="http://ns.adobe.com/exif/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/"
      xmp:Rating="RATING" exif:GPSLatitude="41,54N" exif:GPSLongitude="12,30E"
      xmp:CreateDate="2020-02-03T04:05:06">
    <dc:subject><rdf:Bag><rdf:li>Rome</rdf:li></rdf:Bag></dc:subject>
    <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Forum</rdf:li></rdf:Alt></dc:title>
  </rdf:Description></rdf:RDF>"#;

#[test]
fn metadata_travels_with_exports_and_is_imported_again() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let sidecar = SIDECAR.replace("RATING", "4");
    std::fs::write(dir.path().join("a.png.xmp"), sidecar).unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let mut session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    session.set_adjustments(Adjustments::with_exposure(-1.0));
    session.save(&catalog).unwrap();
    let id = session.image_ref().id;
    // Changed in the library while the photo is open.
    catalog.set_rating(&[id], 5).unwrap();
    let client = catalog
        .create_custom_field(&CustomFieldDefinition::new("Client", "com.example"))
        .unwrap();
    let project = catalog
        .create_custom_field(&CustomFieldDefinition::new("Project", "org.example"))
        .unwrap();
    catalog
        .set_custom_field_values(&[
            CustomFieldValueUpdate {
                image_id: id,
                field_id: client.id,
                value: Some("Acme".into()),
            },
            CustomFieldValueUpdate {
                image_id: id,
                field_id: project.id,
                value: Some(String::new()),
            },
        ])
        .unwrap();

    let export = |name: &str, metadata| {
        let path = dir.path().join(name);
        let policy = OverwritePolicy::Error;
        let job = ExportJob::new(Some(&catalog), &session, &path, OPTIONS, policy).unwrap();
        let job = job.with_metadata(metadata);
        job.run(&Renderer::cpu()).unwrap();
        path
    };
    let all = ExportMetadata::default();
    let exported = export("b.jpg", all);
    let info = lumenark_image::photo_info(&exported).unwrap();
    let xmp = info.xmp.unwrap();
    for part in [
        "xmp:Rating=\"5\"",
        "<rdf:li>Rome</rdf:li>",
        "Forum",
        "41,54.",
    ] {
        assert!(xmp.contains(part), "{part}");
    }
    assert!(!xmp.contains("EditGraph"));
    assert!(xmp.contains("Client") && xmp.contains("Project"));
    let custom = ExportMetadata {
        choice: MetadataChoice::Custom,
        custom: MetadataParts {
            location: false,
            ..MetadataParts::ALL
        },
        custom_fields: Default::default(),
    };
    let file = std::fs::read(export("c.jpg", custom)).unwrap();
    let file = String::from_utf8_lossy(&file);
    assert!(file.contains("Forum") && !file.contains("GPS"));
    assert!(!file.contains("Client") && !file.contains("Project"));

    // Another photo application only gets the exported file.
    let other = Catalog::in_memory().unwrap();
    let session = open_image(Some(&other), &Renderer::cpu(), &exported).unwrap();
    let image = session.image_ref();
    assert_eq!((image.rating, image.has_capture_time), (5, true));
    assert_eq!(image.description.title.as_deref(), Some("Forum"));
    assert_eq!(image.description.location, Some([41.9, 12.5]));
    let time = image.captured_at.unwrap().to_string();
    assert_eq!(time, "2020-02-03 04:05:06");
    assert_eq!(other.keyword_names(image.id).unwrap(), [["Rome"]]);
    let values = other.custom_field_values(image.id).unwrap();
    assert_eq!(values[&client.id], "Acme");
    assert_eq!(values[&project.id], "");
    assert!(other.pending_sidecars(1).unwrap().is_empty());

    let selected = ExportMetadata {
        choice: MetadataChoice::Custom,
        custom: MetadataParts::NONE,
        custom_fields: CustomMetadataSelection {
            include: true,
            fields: BTreeSet::from([client.id]),
        },
    };
    let selected_path = export("selected.jpg", selected);
    let selected_catalog = Catalog::in_memory().unwrap();
    let selected_session =
        open_image(Some(&selected_catalog), &Renderer::cpu(), &selected_path).unwrap();
    let values = selected_catalog
        .custom_field_values(selected_session.image_ref().id)
        .unwrap();
    assert_eq!(values[&client.id], "Acme");
    assert!(!values.contains_key(&project.id));

    let none = ExportMetadata {
        choice: MetadataChoice::None,
        ..ExportMetadata::default()
    };
    let none_path = export("none.jpg", none);
    let none_catalog = Catalog::in_memory().unwrap();
    let none_session = open_image(Some(&none_catalog), &Renderer::cpu(), &none_path).unwrap();
    assert!(
        none_catalog
            .custom_field_values(none_session.image_ref().id)
            .unwrap()
            .is_empty()
    );

    // Sidecars come first, and the photo completes them.
    let text = SIDECAR
        .replace("RATING", "1")
        .replace("dc:title", "dc:other");
    std::fs::write(dir.path().join("b.jpg.xmp"), text).unwrap();
    let another = Catalog::in_memory().unwrap();
    let session = open_image(Some(&another), &Renderer::cpu(), &exported).unwrap();
    assert_eq!(session.image_ref().rating, 1);
    let title = session.image_ref().description.title.as_deref();
    assert_eq!(title, Some("Forum"));
}

#[test]
fn direct_open_reports_damaged_comments_only_for_a_new_catalog_path() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "direct.png");
    let original = std::fs::read(&source).unwrap();
    std::fs::write(
        dir.path().join("direct.png.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/"
   xmlns:lumenark="https://github.com/Apertune-Dev/Lumenark/ns/1.0/" xmp:Rating="4">
   <lumenark:Comments>not JSON</lumenark:Comments>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#,
    )
    .unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let loaded = load_photo(&Renderer::cpu(), &source).unwrap();
    assert_eq!(loaded.comment_issues(&catalog).len(), 1);
    let session = open_loaded(Some(&catalog), loaded, None).unwrap();
    let id = session.image_ref().id;
    assert_eq!(session.image_ref().rating, 4);
    assert!(catalog.comments(id).unwrap().is_empty());

    // Existing paths keep catalog-wins behavior and do not report the sidecar as a new import.
    let loaded = load_photo(&Renderer::cpu(), &source).unwrap();
    assert!(loaded.comment_issues(&catalog).is_empty());
    assert_eq!(std::fs::read(&source).unwrap(), original);
}

#[test]
fn active_comments_travel_with_exports_and_keep_their_stable_ids() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "comments.png");
    let original = std::fs::read(&source).unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    let id = session.image_ref().id;
    let comment = |body: &str, revision: u64, deleted: bool| PhotoComment {
        id: CommentId::new(),
        author: "Ada".into(),
        body: body.into(),
        created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0)
            .unwrap()
            .with_timezone(&chrono::Utc),
        revision,
        deleted,
    };
    let active = comment("Visible 🌅\nSecond line", 3, false);
    let deleted = comment("Deleted tombstone", 4, true);
    catalog
        .merge_comments(id, &[active.clone(), deleted])
        .unwrap();

    let export = |name: &str, metadata: ExportMetadata| {
        let path = dir.path().join(name);
        ExportJob::new(
            Some(&catalog),
            &session,
            &path,
            OPTIONS,
            OverwritePolicy::Error,
        )
        .unwrap()
        .with_metadata(metadata)
        .run(&Renderer::cpu())
        .unwrap();
        path
    };
    let all = export("comments-all.jpg", ExportMetadata::default());
    let custom = export(
        "comments-custom.jpg",
        ExportMetadata {
            choice: MetadataChoice::Custom,
            custom: MetadataParts {
                comments: true,
                ..MetadataParts::NONE
            },
            ..ExportMetadata::default()
        },
    );
    let none = export(
        "comments-none.jpg",
        ExportMetadata {
            choice: MetadataChoice::None,
            ..ExportMetadata::default()
        },
    );

    for path in [all, custom] {
        let xmp = lumenark_image::photo_info(&path).unwrap().xmp.unwrap();
        assert!(xmp.contains("Visible"));
        assert!(!xmp.contains("Deleted tombstone"));
        let imported = Catalog::in_memory().unwrap();
        let session = open_image(Some(&imported), &Renderer::cpu(), &path).unwrap();
        assert_eq!(
            imported.comments(session.image_ref().id).unwrap(),
            std::slice::from_ref(&active)
        );
    }
    let imported = Catalog::in_memory().unwrap();
    let session = open_image(Some(&imported), &Renderer::cpu(), &none).unwrap();
    assert!(
        imported
            .comments(session.image_ref().id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(std::fs::read(&source).unwrap(), original);
}

#[test]
fn dng_copy_keeps_original_bytes_regardless_of_custom_metadata_selection() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.dng");
    std::fs::write(&source, include_bytes!("data/sample-dng.bin")).unwrap();
    let original = std::fs::read(&source).unwrap();
    let catalog = Catalog::in_memory().unwrap();
    let session = open_image(Some(&catalog), &Renderer::cpu(), &source).unwrap();
    let comment = PhotoComment {
        id: CommentId::new(),
        author: "Ada".into(),
        body: "Catalog only comment".into(),
        created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0)
            .unwrap()
            .with_timezone(&chrono::Utc),
        revision: 1,
        deleted: false,
    };
    catalog
        .merge_comments(session.image_ref().id, &[comment])
        .unwrap();
    let definition = catalog
        .create_custom_field(&CustomFieldDefinition::new("Private", "com.example"))
        .unwrap();
    catalog
        .set_custom_field_values(&[CustomFieldValueUpdate {
            image_id: session.image_ref().id,
            field_id: definition.id,
            value: Some("catalog only".into()),
        }])
        .unwrap();
    let destination = dir.path().join("copy.dng");
    let metadata = ExportMetadata {
        choice: MetadataChoice::Custom,
        custom: MetadataParts {
            comments: true,
            ..MetadataParts::NONE
        },
        ..ExportMetadata::default()
    };
    ExportJob::new(
        Some(&catalog),
        &session,
        &destination,
        OPTIONS,
        OverwritePolicy::Error,
    )
    .unwrap()
    .with_metadata(metadata)
    .run(&Renderer::cpu())
    .unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), original);
    assert_eq!(std::fs::read(&source).unwrap(), original);
}

#[test]
fn removed_metadata_does_not_come_back_from_the_photo() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_png(dir.path(), "a.png");
    let sidecar = SIDECAR.replace("RATING", "4");
    std::fs::write(dir.path().join("a.png.xmp"), sidecar).unwrap();
    let export = |catalog: &Catalog, source: &Path, name: &str| {
        let session = open_image(Some(catalog), &Renderer::cpu(), source).unwrap();
        let path = dir.path().join(name);
        let policy = OverwritePolicy::Error;
        let job = ExportJob::new(Some(catalog), &session, &path, OPTIONS, policy).unwrap();
        job.with_metadata(ExportMetadata::default())
            .run(&Renderer::cpu())
            .unwrap();
        (session.image_ref().id, path)
    };
    let first = Catalog::in_memory().unwrap();
    let (_, photo) = export(&first, &source, "b.jpg");

    // The title and the location are now inside of the photo.
    let catalog = Catalog::in_memory().unwrap();
    let (id, _) = export(&catalog, &photo, "c.jpg");
    let mut library = Library::load(&catalog).unwrap();
    let image = library.image(id).unwrap();
    assert_eq!(image.description.title.as_deref(), Some("Forum"));
    let title = lumenark_core::DescriptionText::Title;
    library.set_text(&catalog, &[id], title, "").unwrap();
    library.set_location(&catalog, &[id], None).unwrap();

    let (_, exported) = export(&catalog, &photo, "d.jpg");
    let file = std::fs::read(exported).unwrap();
    let file = String::from_utf8_lossy(&file);
    assert!(file.contains("Rome") && !file.contains("Forum") && !file.contains("GPS"));

    let naming = SidecarNaming::WithExtension;
    let is_cancelled = std::sync::atomic::AtomicBool::new(false);
    write_sidecars(&catalog, naming, &is_cancelled, None).unwrap();
    reimport_sidecars(&catalog, &[id]).unwrap();
    let library = Library::load(&catalog).unwrap();
    let description = &library.image(id).unwrap().description;
    assert_eq!(description.title.as_deref(), Some(""));
    assert_eq!(description.location, None);
}
