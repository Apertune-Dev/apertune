//! Compares the GPU renderer with the CPU renderer on every adapter found.

use std::sync::LazyLock;

use image::{Rgba, RgbaImage};
use lumenark_core::{
    Adjustments, BlendMode, BrushStroke, ColorChange, ColorGrading, ColorSpace, ColorStrength,
    EditGraph, Fringes, Geometry, Grain, Layer, LensCorrection, LensProfile, Light, ManualLens,
    Mask, MaskCombine, MaskComponent, MaskImage, MaskShape, MixerColor, NoiseReduction,
    Perspective, Repair, RepairKind, Sharpening, ToneTint, Vignette, WhiteBalance,
};

use super::*;
use crate::color_table::{ColorTable, tests::cube};
use crate::display::Display;
use crate::gain_map::GainMap;
use crate::hue_table::HueTable;
use crate::look::Look;
use crate::profile::Profile;
use crate::renderer::{Photo, Preview, Renderer};
use crate::source::Source;
use crate::test_support::{apply_edit_graph, complex_graph, graph, photo, render_view};

/// Shared by all tests and never dropped. Some Vulkan drivers crash when one
/// thread creates or drops an instance while another thread uses one.
static INSTANCE: LazyLock<wgpu::Instance> = LazyLock::new(wgpu::Instance::default);

fn adapters() -> Vec<wgpu::Adapter> {
    pollster::block_on(INSTANCE.enumerate_adapters(wgpu::Backends::PRIMARY))
}

/// One renderer per adapter, with the adapter's name.
///
/// Without an adapter the tests pass without checking anything, unless
/// `LUMENARK_REQUIRE_GPU` is set, as it is in CI.
static RENDERERS: LazyLock<Vec<(String, GpuRenderer)>> = LazyLock::new(|| {
    let renderers: Vec<_> = adapters()
        .iter()
        .map(|adapter| {
            let info = adapter.get_info();
            let name = format!("{} ({})", info.name, info.backend);
            eprintln!("testing on {name}");
            (name, GpuRenderer::from_adapter(adapter).unwrap())
        })
        .collect();
    assert!(
        !renderers.is_empty() || std::env::var_os("LUMENARK_REQUIRE_GPU").is_none(),
        "no graphics adapter found"
    );
    renderers
});

/// Strict view tests use the public Renderer wrapper and are also never dropped.
static VIEW_RENDERERS: LazyLock<Vec<(String, Renderer)>> = LazyLock::new(|| {
    let renderers: Vec<_> = adapters()
        .iter()
        .map(|adapter| {
            let info = adapter.get_info();
            let name = format!("{} ({})", info.name, info.backend);
            let gpu = GpuRenderer::from_adapter(adapter).unwrap();
            (name, Renderer::gpu(gpu))
        })
        .collect();
    assert!(
        !renderers.is_empty() || std::env::var_os("LUMENARK_REQUIRE_GPU").is_none(),
        "no graphics adapter found"
    );
    renderers
});

fn plan(graph: &EditGraph) -> Plan {
    Plan::new(graph, None).unwrap()
}

fn assert_close(name: &str, case: &str, gpu: &LinearImage, cpu: &RgbaImage, tolerance: u8) {
    let gpu = gpu.to_rgba8();
    assert_eq!(gpu.dimensions(), cpu.dimensions());
    for (x, y, actual) in gpu.enumerate_pixels() {
        let expected = cpu.get_pixel(x, y);
        let is_close = (0..4).all(|i| {
            // Textures store less precise numbers than the CPU uses between steps. This is
            // only visible in channels that are nearly black next to a bright one.
            let is_dark = expected[i] < 32 && expected.0[..3].iter().any(|v| *v > 128);
            actual[i].abs_diff(expected[i]) <= if is_dark { 3 } else { tolerance }
        });
        assert!(
            is_close,
            "{case} on {name}: {actual:?} instead of {expected:?} at {x},{y}"
        );
    }
}

/// Check that both renderers agree on `image`.
///
/// Results may differ by 1, because a tie can round either way.
fn compare(case: &str, image: &RgbaImage, graph: &EditGraph, view: View) {
    compare_within(1, case, image, graph, view);
}

fn compare_within(tolerance: u8, case: &str, image: &RgbaImage, graph: &EditGraph, view: View) {
    let expected = render_view(&Source::new(image.clone()), graph, view).unwrap();
    for (name, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&image.clone().into()).unwrap();
        let actual = renderer
            .render_to_image(&source, &plan(graph), view)
            .unwrap();
        assert_close(name, case, &actual, &expected, tolerance);
    }
}

fn compare_whole(case: &str, graph: &EditGraph) {
    compare(case, &photo(61, 47), graph, View::full([61, 47]));
}

#[test]
fn test_strict_render_view_matches_cpu_with_translucency() {
    let image = RgbaImage::from_fn(61, 47, |x, y| {
        Rgba([
            (x * 255 / 61) as u8,
            (y * 255 / 47) as u8,
            ((x * 7 + y * 13) % 256) as u8,
            128,
        ])
    });
    let graph = complex_graph();
    let view = View {
        output: [31, 23],
        ..View::full([61, 47])
    };
    let cpu = Renderer::cpu();
    let photo = cpu.prepare(LinearImage::from(image.clone()), None);
    let expected = cpu.render_view(&photo, &graph, view).unwrap().to_rgba8();

    for (name, renderer) in VIEW_RENDERERS.iter() {
        let photo = renderer.prepare(LinearImage::from(image.clone()), None);
        let actual = renderer.render_view(&photo, &graph, view).unwrap();
        assert_close(name, "strict render_view", &actual, &expected, 2);
        assert!(actual.to_rgba8().pixels().all(|pixel| pixel.0[3] == 128));
    }
}

#[test]
fn test_strict_render_view_applies_duplicate_repairs_in_order() {
    let image = RgbaImage::from_fn(8, 1, |x, _| Rgba([(x as u8 + 1) * 10, 0, 0, 255]));
    let repair = Repair {
        kind: RepairKind::Clone,
        points: vec![[0.25, 0.5]],
        radius: 0.08,
        softness: 0.0,
        offset: [0.125, 0.0],
    };
    let mut graph = graph(vec![]);
    graph.repairs = vec![repair.clone(), repair];
    let view = View::full([8, 1]);
    let cpu = Renderer::cpu();
    let photo = cpu.prepare(LinearImage::from(image.clone()), None);
    let expected = cpu.render_view(&photo, &graph, view).unwrap().to_rgba8();

    for (name, renderer) in VIEW_RENDERERS.iter() {
        let photo = renderer.prepare(LinearImage::from(image.clone()), None);
        let actual = renderer.render_view(&photo, &graph, view).unwrap();
        assert_close(name, "duplicate strict repairs", &actual, &expected, 2);
    }
}

#[test]
fn test_known_exposure_values() {
    let white = RgbaImage::from_pixel(1, 1, Rgba([255, 255, 255, 128]));
    let mut graph = graph(vec![]);
    graph.base.light.exposure = -1.0;
    for (name, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&white.clone().into()).unwrap();
        let view = View::full([1, 1]);
        let result = renderer
            .render_to_image(&source, &plan(&graph), view)
            .unwrap();
        assert_eq!(
            result.to_rgba8().get_pixel(0, 0),
            &Rgba([188, 188, 188, 128]),
            "{name}"
        );
    }
}

#[test]
fn test_display_multiplies_encoded_color_by_alpha() {
    // Encoded 200 at 50% alpha must become encoded 100.
    let image = RgbaImage::from_pixel(1, 1, Rgba([200, 200, 200, 128]));
    let view = View::full([1, 1]);
    for (name, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&image.clone().into()).unwrap();
        let shown = renderer
            .render_for_display(&source, &plan(&graph(vec![])), view, &Display::default())
            .unwrap();
        let (buffer, bytes_per_row) = renderer.copy_to_buffer(&shown);
        let result = renderer.read_back(&buffer, bytes_per_row, [1, 1]).unwrap();
        let shown = result.get(0, 0).map(|value| (value * 255.0).round());
        assert_eq!(shown, [100.0, 100.0, 100.0, 128.0], "{name}");
    }
}

#[test]
fn test_display_with_a_color_profile() {
    let image = scene(64, 40);
    let view = View::full([64, 40]);
    let plan = plan(&graph(vec![]));
    for space in ColorSpace::ALL {
        let display = Display::new(&Profile::of(space));
        let expected = display.convert(&image);
        for (name, renderer) in RENDERERS.iter() {
            let source = renderer.upload(&image).unwrap();
            let shown = renderer.render_for_display(&source, &plan, view, &display);
            let (buffer, bytes_per_row) = renderer.copy_to_buffer(&shown.unwrap());
            let result = renderer.read_back(&buffer, bytes_per_row, view.output);
            // egui shows the values as they are.
            for (value, expected) in result.unwrap().pixels().iter().zip(expected.pixels()) {
                for i in 0..3 {
                    let shown = value[i].to_f32() * 255.0;
                    let difference = (shown - f32::from(expected[i])).abs();
                    assert!(difference < 1.0, "{name}, {space:?}: {shown}, {expected:?}");
                }
            }
        }
    }
}

/// Previews for a window with a high dynamic range are the same on the CPU, also where they are
/// brighter than white and outside of sRGB.
#[test]
fn test_bright_previews() {
    let image = scene(64, 40);
    let view = View::full([64, 40]);
    let look = Look::new(&[[0.0, 0.0], [0.18, 0.39], [0.6, 0.9], [1.0, 1.0]]);
    let mut graph = graph(vec![]);
    graph.base.light.exposure = 1.5;
    let display = Display::bright(4.0);
    let preview = |renderer: &Renderer| {
        let photo = renderer.prepare(image.clone(), look.clone());
        let preview = renderer.preview_on(&display, &photo, &graph, view, None);
        preview.unwrap()
    };
    let Preview::Bright { pixels, size } = preview(&Renderer::cpu()) else {
        panic!("not bright");
    };
    assert_eq!(size, [64, 40]);
    let colors = || pixels.iter().flat_map(|pixel| &pixel[..3]);
    let highest = colors().copied().fold(half::f16::ZERO, half::f16::max);
    // Encoded, 4 is 1.82.
    assert!((1.3..1.83).contains(&highest.to_f32()), "{highest}");
    assert!(colors().any(|value| value.to_f32() < -0.01));
    for ((name, renderer), (_, gpu)) in VIEW_RENDERERS.iter().zip(RENDERERS.iter()) {
        // Both belong to the same adapter, but have a device each.
        assert!(matches!(preview(renderer), Preview::Texture(_)));
        let mut plan = Plan::new(&graph, look.clone().map(Arc::new).as_ref()).unwrap();
        plan.brighten();
        let source = gpu.upload(&image).unwrap();
        let shown = gpu.render_for_display(&source, &plan, view, &display);
        let (buffer, bytes_per_row) = gpu.copy_to_buffer(&shown.unwrap());
        let result = gpu.read_back(&buffer, bytes_per_row, view.output);
        for (actual, expected) in result.unwrap().pixels().iter().zip(&pixels) {
            for i in 0..4 {
                let difference = actual[i].to_f32() - expected[i].to_f32();
                assert!(difference.abs() < 0.006, "{name}: {actual:?}, {expected:?}");
            }
        }
    }
}

#[test]
fn test_extreme_exposure() {
    // 2^20 is more than a half float can hold.
    let layers = vec![Layer::exposure(4.0); 5];
    compare_whole("extreme exposure", &graph(layers));
}

#[test]
fn test_every_blend_mode() {
    for blend_mode in [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Difference,
        BlendMode::LighterColor,
        BlendMode::DarkerColor,
    ] {
        for ev in [-1.0, 1.5] {
            let mut layer = Layer::exposure(ev);
            layer.blend_mode = blend_mode;
            layer.opacity = 0.8;
            compare_whole(&format!("{blend_mode:?} at {ev} EV"), &graph(vec![layer]));
        }
    }
}

#[test]
fn test_every_adjustment() {
    type Setting = fn(&mut Adjustments) -> &mut f32;
    let settings: [(&str, Setting); 10] = [
        ("temperature", |a| &mut a.white_balance.temperature),
        ("tint", |a| &mut a.white_balance.tint),
        ("brightness", |a| &mut a.light.brightness),
        ("contrast", |a| &mut a.light.contrast),
        ("highlights", |a| &mut a.light.highlights),
        ("shadows", |a| &mut a.light.shadows),
        ("whites", |a| &mut a.light.whites),
        ("blacks", |a| &mut a.light.blacks),
        ("vibrance", |a| &mut a.color.vibrance),
        ("saturation", |a| &mut a.color.saturation),
    ];
    for (name, setting) in settings {
        for value in [-100.0, 60.0] {
            let mut graph = graph(vec![]);
            *setting(&mut graph.base) = value;
            compare_whole(&format!("{name} at {value}"), &graph);
        }
    }
}

#[test]
fn test_mixer_and_grading() {
    let mut graph = graph(vec![]);
    for (index, color) in MixerColor::ALL.into_iter().enumerate() {
        let sign = if index % 2 == 0 { 1.0 } else { -1.0 };
        *graph.base.mixer.get_mut(color) = ColorChange {
            hue: 60.0 * sign,
            saturation: -40.0 * sign,
            luminance: 50.0 - 12.0 * index as f32,
        };
    }
    compare_whole("mixer", &graph);

    let mut layer = Layer::adjustments("Teal and orange", Adjustments::default());
    if let lumenark_core::LayerType::Adjustments(adjustments) = &mut layer.layer_type {
        let tint = |hue, saturation, luminance| ToneTint {
            hue,
            saturation,
            luminance,
        };
        adjustments.grading = ColorGrading {
            shadows: tint(195.0, 60.0, 30.0),
            midtones: tint(320.0, 10.0, -20.0),
            highlights: tint(55.0, 45.0, 0.0),
            blending: 70.0,
            balance: -30.0,
        };
    }
    graph.base.mixer = Default::default();
    layer.opacity = 0.7;
    graph.add_layer(layer.clone());
    compare_whole("grading", &graph);
}

#[test]
fn test_black_and_white_and_effects() {
    let mut black_white = graph(vec![]);
    black_white.base.black_white.enabled = true;
    black_white.base.black_white.set_filter(3);
    compare_whole("black and white", &black_white);

    let mut graph = graph(vec![]);
    graph.base.vignette = Vignette {
        amount: -70.0,
        midpoint: 30.0,
        roundness: 40.0,
        feather: 60.0,
    };
    compare_whole("vignette", &graph);
    graph.base.vignette.roundness = -60.0;
    graph.base.vignette.amount = 50.0;
    graph.base.grain = Grain {
        amount: 80.0,
        size: 100.0,
        roughness: 70.0,
    };
    compare_whole("vignette and grain", &graph);
    // Together with other steps, in a part of a turned and cropped photo.
    graph.base.sharpening.amount = 40.0;
    graph.base.light.contrast = 20.0;
    graph.geometry.turn(true);
    graph.geometry.size = [0.8, 0.7];
    let mut layer = Layer::exposure(0.3);
    if let lumenark_core::LayerType::Adjustments(adjustments) = &mut layer.layer_type {
        adjustments.grain.amount = 50.0;
    }
    layer.opacity = 0.6;
    graph.add_layer(layer);
    let image = muted_photo(300, 200);
    for (origin, size, output) in [
        ([0.0, 0.0], [140.0, 240.0], [70, 120]),
        ([20.5, 30.0], [40.0, 50.0], [120, 150]),
        ([20.0, 100.0], [100.0, 80.0], [100, 80]),
    ] {
        let view = View {
            origin,
            size,
            output,
            full_detail: false,
        };
        compare_within(2, "view with effects", &image, &graph, view);
    }
}

#[test]
fn test_adjustments_together_and_through_a_mask() {
    let mut adjustments = Adjustments {
        white_balance: WhiteBalance {
            temperature: 30.0,
            tint: -15.0,
        },
        light: Light {
            exposure: 1.5,
            contrast: 25.0,
            highlights: -80.0,
            shadows: 40.0,
            ..Default::default()
        },
        color: ColorStrength {
            vibrance: 30.0,
            saturation: -20.0,
        },
        ..Default::default()
    };
    adjustments.curves.rgb.add([0.4, 0.3]).unwrap();
    adjustments.curves.blue.add([0.6, 0.7]).unwrap();

    let mut graph = complex_graph();
    graph.base = adjustments.clone();
    let mut layer = Layer::adjustments(
        "Warm shadows",
        Adjustments {
            white_balance: adjustments.white_balance,
            curves: adjustments.curves,
            ..Default::default()
        },
    );
    layer.opacity = 0.6;
    layer.mask = Some(Mask::new(vec![MaskComponent {
        combine: MaskCombine::Add,
        shape: brush(),
    }]));
    graph.add_layer(layer);
    compare_whole("all adjustments", &graph);
}

/// A stroke of a pen with pressure, one of several pieces, an erased dot, and a weaker stroke.
fn brush() -> MaskShape {
    let stroke = |points, strength, erase| BrushStroke {
        points,
        radius: 0.12,
        hardness: 0.4,
        strength,
        erase,
        sizes: Vec::new(),
        strengths: Vec::new(),
    };
    let curve = (0..40).map(|i| {
        let along = i as f32 / 39.0;
        [0.1 + along * 0.8, 0.5 + 0.3 * (along * 7.0).sin()]
    });
    let factors = |phase: u8| {
        let factor = move |i: u8| 0.5 + 0.5 * f32::from(i * 5 + phase).to_radians().sin();
        (0..20).map(factor).collect::<Vec<f32>>()
    };
    let line = (0..20_u8).map(|i| [0.95 - f32::from(i) * 0.04, 0.1 + f32::from(i) * 0.045]);
    let pressed = BrushStroke {
        sizes: factors(0),
        strengths: factors(120),
        ..stroke(line.collect(), 0.9, false)
    };
    MaskShape::Brush {
        strokes: vec![
            pressed,
            stroke(curve.collect(), 1.0, false),
            stroke(vec![[0.5, 0.4]], 0.8, true),
            stroke(vec![[0.2, 0.9], [0.9, 0.2]], 0.5, false),
        ],
    }
}

#[test]
fn test_shown_mask() {
    let image = photo(61, 47);
    let mask = Mask::new(vec![MaskComponent {
        combine: MaskCombine::Add,
        shape: brush(),
    }]);
    let mut graph = complex_graph();
    graph.base.light.exposure = 3.0; // Overexposed areas are tinted as well.
    let mut plan = Plan::new(&graph, None).unwrap();
    plan.show_mask(&mask);
    let view = View::full([61, 47]);
    let expected = crate::cpu::render_plan(&Source::new(image.clone()), &plan, view)
        .unwrap()
        .to_rgba8();
    assert_eq!(
        expected.get_pixel(0, 0),
        &expected_unmasked(&image, &graph, view)
    );
    for (name, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&image.clone().into()).unwrap();
        let linear = renderer.render(&source, &plan, view).unwrap();
        let (buffer, bytes_per_row) = renderer.copy_to_buffer(&linear);
        let actual = renderer
            .read_back(&buffer, bytes_per_row, view.output)
            .unwrap();
        assert_close(name, "shown mask", &actual, &expected, 1);
    }
}

/// The first pixel of the same edits without a shown mask.
fn expected_unmasked(image: &RgbaImage, graph: &EditGraph, view: View) -> Rgba<u8> {
    let image = render_view(&Source::new(image.clone()), graph, view).unwrap();
    *image.get_pixel(0, 0)
}

/// Light from far below to far above white, with colors outside of sRGB.
fn scene(width: u32, height: u32) -> LinearImage {
    let pixels = (0..width * height).map(|i| {
        let (x, y) = ((i % width) as f32, (i / width) as f32);
        let light = (x / width as f32 * 12.0 - 9.0).exp2();
        let color = [light, light * y / height as f32, light * 0.4 - 0.02, 1.0];
        color.map(half::f16::from_f32)
    });
    LinearImage::from_pixels(width, height, pixels.collect()).unwrap()
}

#[test]
fn test_raw_photos() {
    let look = Look::new(&[
        [0.0, 0.0],
        [0.05, 0.02],
        [0.18, 0.39],
        [0.6, 0.9],
        [1.0, 1.0],
    ]);
    let look = Arc::new(look.unwrap());
    let image = scene(64, 40);
    let mut edited = complex_graph();
    edited.base.light.highlights = -70.0;
    edited.base.light.exposure = -1.5;
    let view = View::full([64, 40]);
    for (case, graph) in [("unedited", graph(vec![])), ("edited", edited)] {
        let plan = Plan::new(&graph, Some(&look)).unwrap();
        let expected = crate::cpu::render_full(&Source::new(image.clone()), &plan)
            .unwrap()
            .to_rgba8();
        for (name, renderer) in RENDERERS.iter() {
            let source = renderer.upload(&image).unwrap();
            let actual = renderer.render_to_image(&source, &plan, view).unwrap();
            assert_close(name, case, &actual, &expected, 1);
        }
    }
}

#[test]
fn test_profiles_and_color_tables() {
    let image = scene(64, 40);
    let view = View::full([64, 40]);
    let mut hues = HueTable::new(crate::look::TO_WIDE);
    hues.matrix[0][1] += 0.05;
    let entry = |i: u32| {
        let shift = (i % 7) as f32 * 5.0 - 15.0;
        [
            shift,
            1.2 - (i % 5) as f32 * 0.1,
            0.8 + (i % 3) as f32 * 0.2,
            0.0,
        ]
    };
    let only_matrix = hues.clone();
    hues.steps = [6, 4, 5];
    hues.entries = (0..120).map(entry).collect();
    let mut encoded = hues.clone();
    encoded.is_encoded = true;
    encoded.steps = [120, 1, 1];
    let content = cube(9, |[r, g, b]| [b * b, 1.0 - r, (g + r * b) / 2.0]);
    let content = format!("DOMAIN_MIN -0.1 0 0.05\n{content}");
    let table = Arc::new(ColorTable::parse(&content).unwrap().0);
    for (case, operation) in [
        ("matrix", Operation::HueTable(Arc::new(only_matrix))),
        ("hues", Operation::HueTable(Arc::new(hues))),
        ("encoded", Operation::HueTable(Arc::new(encoded))),
        (
            "bright colors",
            Operation::BrightColorTable(Arc::clone(&table)),
        ),
        ("colors", Operation::ColorTable(table)),
    ] {
        let combine = Combine::new(BlendMode::Normal, 0.8, None);
        let mut plan = plan(&graph(vec![]));
        plan.steps = vec![Step::Apply(operation, combine)];
        let expected = crate::cpu::render_full(&Source::new(image.clone()), &plan)
            .unwrap()
            .to_rgba8();
        for (name, renderer) in RENDERERS.iter() {
            let source = renderer.upload(&image).unwrap();
            let actual = renderer.render_to_image(&source, &plan, view).unwrap();
            assert_close(name, case, &actual, &expected, 1);
        }
    }
}

#[test]
fn test_large_photo_is_uploaded_in_parts() {
    // More than twice as much as is copied at once.
    let mut image = LinearImage::new(4096, 4500);
    image.for_each_row(|y, row, _: &mut ()| {
        row[1002] = [y as f32, 1.0, 2.0, 1.0].map(half::f16::from_f32);
    });
    for (name, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&image).unwrap();
        for y in [0, 2047, 2048, 4499] {
            let view = View {
                origin: [1000.0, y as f32],
                ..View::full([4, 1])
            };
            let rendered = renderer.render_to_image(&source, &plan(&graph(vec![])), view);
            let actual = rendered.unwrap().get(2, 0);
            assert_eq!(actual, image.get(1002, y), "{name} in row {y}");
        }
    }
}

#[test]
fn test_every_mask_shape_and_combination() {
    let shapes = [
        MaskShape::LinearGradient {
            start: [0.2, 0.1],
            end: [0.7, 0.8],
        },
        MaskShape::RadialGradient {
            center: [0.4, 0.6],
            radius: [0.4, 0.2],
            rotation_degrees: 25.0,
        },
        MaskShape::LuminanceRange {
            min: 0.3,
            max: 0.6,
            smoothness: 0.1,
        },
        MaskShape::ColorRange {
            colors: vec![[0.8, 0.3, 0.5], [0.2, 0.3, 0.6]],
            tolerance: 0.2,
            smoothness: 0.2,
        },
        brush(),
    ];
    for (first, second) in shapes.iter().zip(shapes.iter().cycle().skip(1)) {
        for combine in [
            MaskCombine::Add,
            MaskCombine::Subtract,
            MaskCombine::Intersect,
        ] {
            let mut mask = Mask::new(vec![
                MaskComponent {
                    combine: MaskCombine::Add,
                    shape: first.clone(),
                },
                MaskComponent {
                    combine,
                    shape: second.clone(),
                },
            ]);
            mask.feather = 0.2;
            mask.density = 0.9;
            mask.inverted = combine == MaskCombine::Intersect;

            let mut layer = Layer::exposure(-2.0);
            layer.mask = Some(mask);
            compare_whole(
                &format!("{combine:?} of {first:?} and {second:?}"),
                &graph(vec![layer]),
            );
        }
    }
}

#[test]
fn test_masks_without_shapes() {
    for inverted in [false, true] {
        let mut layer = Layer::exposure(-2.0);
        let mut mask = Mask::new(vec![]);
        mask.inverted = inverted;
        layer.mask = Some(mask);
        compare_whole("mask without shapes", &graph(vec![layer]));
    }
}

#[test]
fn test_nested_groups() {
    let mut inner = Layer::group("Inner", vec![Layer::exposure(1.0), Layer::exposure(-0.3)]);
    inner.blend_mode = BlendMode::Overlay;
    let empty = Layer::group("Empty", vec![]);
    let mut outer = Layer::group("Outer", vec![Layer::exposure(-0.5), inner, empty]);
    outer.opacity = 0.6;
    let mut graph = complex_graph();
    graph.add_layer(outer);
    graph.add_layer(Layer::exposure(0.2));
    compare_whole("nested groups", &graph);
}

#[test]
fn test_views() {
    let image = photo(97, 64);
    let graph = complex_graph();
    let unedited = EditGraph::new(graph.image_id);
    let views = [
        ("crop", [20.0, 11.0], [30.0, 25.0], [30, 25]),
        ("enlarged", [20.5, 11.25], [10.0, 8.0], [40, 32]),
        ("reduced", [0.0, 0.0], [97.0, 64.0], [31, 20]),
        ("tiny", [0.0, 0.0], [97.0, 64.0], [2, 1]),
        ("outside", [-20.0, -10.0], [140.0, 90.0], [70, 45]),
    ];
    for (case, origin, size, output) in views {
        let view = View {
            origin,
            size,
            output,
            full_detail: false,
        };
        compare(case, &image, &graph, view);
        compare(&format!("{case}, unedited"), &image, &unedited, view);
    }
}

#[test]
fn test_tiled_photo_matches_whole_photo() {
    let image = photo(97, 64);
    let graph = complex_graph();
    for (name, renderer) in RENDERERS.iter() {
        let whole = renderer.upload(&image.clone().into()).unwrap();
        let tiled = GpuSource::upload_tiles(
            &renderer.device,
            &renderer.queue,
            &renderer.pipelines(),
            &image.clone().into(),
            [16, 16],
        );
        assert_eq!(tiled.texture.depth_or_array_layers(), 7 * 4);
        for output in [[97, 64], [40, 26], [13, 9]] {
            let view = View {
                output,
                ..View::full([97, 64])
            };
            let expected = renderer
                .render_to_image(&whole, &plan(&graph), view)
                .unwrap();
            let actual = renderer
                .render_to_image(&tiled, &plan(&graph), view)
                .unwrap();
            assert_eq!(actual, expected, "{name} at {output:?}");
        }
    }
}

#[test]
fn test_errors_are_returned_and_do_not_break_the_renderer() {
    let image = photo(8, 8);
    let graph = complex_graph();
    for (_, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&image.clone().into()).unwrap();
        let render = |output| {
            let view = View {
                output,
                ..View::full([8, 8])
            };
            renderer.render_to_image(&source, &plan(&graph), view)
        };
        assert!(matches!(
            render([0, 8]),
            Err(ImageError::InvalidDimensions { .. })
        ));
        assert!(matches!(render([1_000_000, 8]), Err(ImageError::Gpu(_))));
        assert!(render([8, 8]).is_ok());
    }
}

#[test]
fn test_export_in_tiles_matches_whole_render() {
    let image = photo(97, 64);
    let graph = complex_graph();
    let mut expected_on_cpu = image.clone();
    apply_edit_graph(&mut expected_on_cpu, &graph).unwrap();
    for (name, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&image.clone().into()).unwrap();
        let view = View::full([97, 64]);
        let whole = renderer
            .render_to_image(&source, &plan(&graph), view)
            .unwrap();
        // Tiles that divide the size evenly, that do not, and one larger tile.
        for tile_size in [32, 50, 2048] {
            let tiled = renderer
                .render_tiles(&source, &plan(&graph), tile_size)
                .unwrap();
            assert_eq!(tiled, whole, "{name} with tiles of {tile_size}");
        }
        assert_close(name, "export", &whole, &expected_on_cpu, 1);
    }
}

/// A device of its own for each adapter, for tests that break it.
fn fresh_renderers() -> Vec<GpuRenderer> {
    adapters()
        .iter()
        .map(|adapter| GpuRenderer::from_adapter(adapter).unwrap())
        .collect()
}

#[test]
fn test_cpu_takes_over_when_a_gpu_render_fails() {
    for gpu in fresh_renderers() {
        let renderer = Renderer::gpu(gpu);
        let photo = renderer.prepare(photo(8, 8), None);
        let graph = complex_graph();
        // Wider than any texture can be.
        let too_wide = View {
            output: [100_000, 2],
            ..View::full([8, 8])
        };
        for expect_notice in [true, false] {
            let preview = renderer.preview(&photo, &graph, too_wide, None).unwrap();
            assert!(matches!(preview, Preview::Image(_)));
            assert_eq!(renderer.take_notice().is_some(), expect_notice);
        }
        // The next render works on the GPU again.
        let preview = renderer.preview(&photo, &graph, View::full([8, 8]), None);
        assert!(matches!(preview, Ok(Preview::Texture(_))));
        assert!(!renderer.is_device_lost());
    }
}

#[test]
fn test_cpu_takes_over_when_the_device_is_lost() {
    let original = photo(40, 30);
    let graph = complex_graph();
    let mut expected = original.clone();
    apply_edit_graph(&mut expected, &graph).unwrap();
    for gpu in fresh_renderers() {
        let device = gpu.device.clone();
        let renderer = Renderer::gpu(gpu);
        let photo = renderer.prepare(original.clone(), None);
        device.destroy();

        let result = renderer.render_full(&photo, &graph).unwrap();
        assert_eq!(result.to_rgba8(), expected);
        assert!(renderer.take_notice().is_some());
        assert!(renderer.is_device_lost());
        let preview = renderer.preview(&photo, &graph, View::full([40, 30]), None);
        assert!(matches!(preview, Ok(Preview::Image(_))));
        // Opening another photo must not fail either.
        renderer.prepare(original.clone(), None);
    }
}

#[test]
fn test_unedited_export_keeps_every_pixel() {
    let original = photo(40, 30);
    for gpu in fresh_renderers() {
        let renderer = Renderer::gpu(gpu);
        let photo = renderer.prepare(original.clone(), None);
        let result = renderer.render_full(&photo, &graph(vec![])).unwrap();
        assert_eq!(result.to_rgba8(), original);
    }
}

#[cfg(debug_assertions)]
#[test]
fn test_shader_reload() {
    let folder = tempfile::tempdir().unwrap();
    let shaders = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gpu/shaders");
    for file in std::fs::read_dir(shaders).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), folder.path().join(file.file_name())).unwrap();
    }
    let combine = folder.path().join("combine.wgsl");
    let code = std::fs::read_to_string(&combine).unwrap();
    let black = code.replace("* params.gain", "* 0.0");
    assert_ne!(black, code);

    let image = photo(4, 4);
    for renderer in fresh_renderers() {
        let source = renderer.upload(&image.clone().into()).unwrap();
        let first_pixel_sum = || {
            let view = View::full([4, 4]);
            let result = renderer.render_to_image(&source, &plan(&graph(vec![])), view);
            let pixels = result.unwrap().to_rgba8();
            pixels.get_pixel(3, 3).0[..3]
                .iter()
                .map(|v| u32::from(*v))
                .sum::<u32>()
        };
        std::fs::write(&combine, &code).unwrap();
        assert!(!renderer.reload_shaders(folder.path()), "nothing changed");
        assert_ne!(first_pixel_sum(), 0);

        std::fs::write(&combine, &black).unwrap();
        assert!(renderer.reload_shaders(folder.path()));
        assert_eq!(first_pixel_sum(), 0);

        std::fs::write(&combine, "not a shader").unwrap();
        assert!(!renderer.reload_shaders(folder.path()));
        assert_eq!(first_pixel_sum(), 0, "the previous shader must stay");
    }
}

/// Wait for a histogram like the app does, by asking repeatedly.
fn histogram(renderer: &Renderer, photo: &Photo, graph: &EditGraph) -> Histogram {
    let mut task = renderer.start_histogram(photo, graph).unwrap();
    for _ in 0..10_000 {
        match renderer.finish_histogram(photo, graph, task).unwrap() {
            Ok(histogram) => return histogram,
            Err(running) => task = running,
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("the histogram was never finished");
}

#[test]
fn test_histogram_matches_cpu() {
    // Larger than the number of samples, so that pixels are skipped.
    // CPU uses 512 samples, GPU uses 1024 — compare proportions, not counts.
    let image = photo(2500, 900);
    let graph = complex_graph();
    let cpu = Renderer::cpu();
    let expected = histogram(&cpu, &cpu.prepare(image.clone(), None), &graph);
    let cpu_total: u32 = expected.red.iter().sum();
    assert!(cpu_total > 0, "CPU histogram must have samples");

    for gpu in fresh_renderers() {
        let name = format!("{:?}", gpu.device);
        let renderer = Renderer::gpu(gpu);
        let actual = histogram(&renderer, &renderer.prepare(image.clone(), None), &graph);
        assert_eq!(renderer.take_notice(), None);
        let gpu_total: u32 = actual.red.iter().sum();
        assert!(gpu_total > 0, "GPU histogram must have samples");

        // Clipping proportions should match within tolerance.
        let part = actual.clipped_highlights() - expected.clipped_highlights();
        assert!(part.abs() < 0.01, "{name}: highlights {part}");
        let part = actual.clipped_shadows() - expected.clipped_shadows();
        assert!(part.abs() < 0.01, "{name}: shadows {part}");

        // Compare normalized distributions (proportions per bucket).
        for (actual, expected) in [
            (&actual.red, &expected.red),
            (&actual.green, &expected.green),
            (&actual.blue, &expected.blue),
            (&actual.luminosity, &expected.luminosity),
        ] {
            let actual_total: u32 = actual.iter().sum();
            let expected_total: u32 = expected.iter().sum();
            // Average absolute difference in proportional terms.
            let mut diff_sum = 0.0f64;
            for (a, e) in actual.iter().zip(expected) {
                let a_prop = *a as f64 / actual_total as f64;
                let e_prop = *e as f64 / expected_total as f64;
                diff_sum += (a_prop - e_prop).abs();
            }
            let avg_diff = diff_sum / 256.0;
            assert!(
                avg_diff < 0.005,
                "{name}: avg proportion diff {avg_diff:.6} exceeds tolerance"
            );
        }
    }
}

/// Three times as bright as the photo in a round spot, and more for red.
fn spot() -> GainMap {
    let mut factors = LinearImage::new(48, 30);
    factors.for_each_row(|y, row, _: &mut ()| {
        for (x, pixel) in (0..).zip(row) {
            let distance = (x as f32 - 30.0).hypot(y as f32 - 12.0);
            let light = 2.0 * (1.0 - distance / 12.0).max(0.0);
            *pixel = [1.0 + 1.2 * light, 1.0 + light, 1.0 + light, 1.0].map(half::f16::from_f32);
        }
    });
    GainMap::new(factors, [0.0, 2.0])
}

#[test]
fn test_gain_map_matches_cpu() {
    let image = photo(192, 120);
    let mut moved = graph(vec![Layer::exposure(0.3)]);
    moved.geometry = Geometry {
        quarter_turns: 1,
        angle: 7.0,
        center: [0.55, 0.45],
        size: [0.6, 0.7],
        ..Geometry::default()
    };
    moved.lens.manual = ManualLens {
        distortion: 60.0,
        corners: 80.0,
        red_cyan: 100.0,
        ..ManualLens::default()
    };
    let mut repaired = graph(vec![]);
    repaired.base.sharpening = Sharpening {
        amount: 50.0,
        ..Sharpening::default()
    };
    repaired.repairs = vec![Repair {
        kind: RepairKind::Clone,
        points: vec![[0.62, 0.4]],
        radius: 0.1,
        softness: 0.2,
        offset: [-0.4, 0.2],
    }];
    let mut gray = graph(vec![]);
    gray.base.black_white.enabled = true;
    for (case, graph) in [
        ("unedited", graph(vec![])),
        ("moved", moved),
        ("repaired", repaired),
        ("gray", gray),
    ] {
        let cpu = Renderer::cpu();
        let make = |renderer: &Renderer| {
            renderer.upload(Photo::new(image.clone(), None).with_gain_map(Some(spot())))
        };
        let shown = make(&cpu);
        let bright = cpu.render_full_bright(&shown, &graph).unwrap();
        // Nothing changes without a high dynamic range.
        let standard = cpu.render_full(&shown, &graph).unwrap();
        let plain = cpu.render_full(&cpu.prepare(image.clone(), None), &graph);
        assert_eq!(standard.pixels(), plain.unwrap().pixels(), "{case}");
        assert_ne!(standard.pixels(), bright.pixels(), "{case}");
        cpu.set_display(Display::bright(4.0));
        let expected = histogram(&cpu, &shown, &graph);
        assert!(expected.is_bright());

        for gpu in fresh_renderers() {
            let name = format!("{:?}", gpu.device);
            let renderer = Renderer::gpu(gpu);
            renderer.set_display(Display::bright(4.0));
            let photo = make(&renderer);
            let actual = renderer.render_full_bright(&photo, &graph).unwrap();
            assert_eq!(actual.dimensions(), bright.dimensions());
            for (actual, expected) in actual.pixels().iter().zip(bright.pixels()) {
                for i in 0..4 {
                    let [actual, expected] = [actual[i], expected[i]].map(half::f16::to_f32);
                    let is_close = (actual - expected).abs() < 0.03 * expected.abs().max(0.3);
                    assert!(is_close, "{name}, {case}: {actual}, {expected}");
                }
            }
            let actual = histogram(&renderer, &photo, &graph);
            assert_eq!(renderer.take_notice(), None);
            if case == "unedited" {
                let above = |histogram: &Histogram| {
                    histogram.red[Histogram::WHITE..].iter().sum::<u32>() as i64
                };
                assert!(above(&expected) > 100);
                assert!((above(&actual) - above(&expected)).abs() < 20, "{name}");
            }
            let part = actual.clipped_highlights() - expected.clipped_highlights();
            assert!(part.abs() < 0.01, "{name}, {case}: {part}");
        }
    }
}

#[test]
fn test_removed_lights_do_not_glow() {
    let image = LinearImage::from(RgbaImage::from_pixel(192, 120, Rgba([188, 188, 188, 255])));
    let cpu = Renderer::cpu();
    let photo = Photo::new(image, None).with_gain_map(Some(spot()));
    assert_eq!(photo.brighter_stops(), Some(2.0));
    let mut graph = graph(vec![]);
    let light = |graph: &EditGraph| {
        let result = cpu.render_full_bright(&photo, graph).unwrap();
        result.get(122, 50)[1]
    };
    assert!(light(&graph) > 1.2, "{}", light(&graph));
    graph.repairs = vec![Repair {
        kind: RepairKind::Heal,
        points: vec![[0.635, 0.41]],
        radius: 0.3,
        softness: 0.1,
        offset: [-0.5, 0.1],
    }];
    assert!((light(&graph) - 0.503).abs() < 0.1, "{}", light(&graph));
    graph.repairs.clear();
    assert!(light(&graph) > 1.2);
    // Black and white stays without colors.
    graph.base.black_white.enabled = true;
    let result = cpu.render_full_bright(&photo, &graph).unwrap();
    let [r, g, b, _] = result.get(122, 50);
    assert!(g > 1.2 && (r - g).abs() < 0.01 && (b - g).abs() < 0.01);
    // A small view of it, for which the map is reduced.
    let view = View {
        output: [12, 8],
        ..View::full([192, 120])
    };
    cpu.set_display(Display::bright(4.0));
    let Preview::Bright { pixels, .. } = cpu.preview(&photo, &graph, view, None).unwrap() else {
        panic!("not bright");
    };
    let highest = pixels
        .iter()
        .map(|pixel| pixel[1].to_f32())
        .fold(0.0, f32::max);
    assert!((1.0..1.8).contains(&highest), "{highest}");
}

#[test]
fn test_histogram_keeps_small_clipped_areas_and_ignores_the_view() {
    // Single white pixels. Averaging would turn them grey.
    let mut image = RgbaImage::from_pixel(4096, 16, Rgba([100, 100, 100, 255]));
    for (x, _, pixel) in image.enumerate_pixels_mut() {
        if x % 8 == 2 {
            *pixel = Rgba([255, 255, 255, 255]);
        }
    }
    for gpu in fresh_renderers() {
        let renderer = Renderer::gpu(gpu);
        let photo = renderer.prepare(image.clone(), None);
        let histogram = histogram(&renderer, &photo, &graph(vec![]));
        assert_eq!(histogram.clipped_highlights(), 0.5);
        assert_eq!(histogram.red[100], histogram.red[255]);
    }
}

#[test]
fn test_histogram_finishes_on_the_cpu_when_the_device_is_lost() {
    let image = photo(40, 30);
    let graph = complex_graph();
    let cpu = Renderer::cpu();
    let expected = histogram(&cpu, &cpu.prepare(image.clone(), None), &graph);
    for gpu in fresh_renderers() {
        let device = gpu.device.clone();
        let renderer = Renderer::gpu(gpu);
        let photo = renderer.prepare(image.clone(), None);
        device.destroy();
        assert_eq!(histogram(&renderer, &photo, &graph), expected);
    }
}

/// Crops, turns, and masks with a picture must look the same everywhere.
#[test]
fn test_geometry_and_pictures() {
    let values = (0..35).map(|i| (i * 37 % 256) as u8).collect();
    let picture = MaskImage::new(7, 5, values).unwrap();
    let sky = MaskImage::new(2, 3, vec![255, 200, 90, 0, 0, 0]).unwrap();
    let mut graph = complex_graph();
    let mut layer = Layer::exposure(1.2);
    let mut mask = Mask::new(vec![
        MaskComponent {
            combine: MaskCombine::Add,
            shape: brush(),
        },
        MaskComponent {
            combine: MaskCombine::Intersect,
            shape: MaskShape::Subject {
                area: [[0.0; 2], [1.0; 2]],
                image: picture.into(),
            },
        },
        MaskComponent {
            combine: MaskCombine::Subtract,
            shape: MaskShape::Sky { image: sky.into() },
        },
        MaskComponent {
            combine: MaskCombine::Add,
            shape: brush(),
        },
    ]);
    mask.density = 0.8;
    layer.mask = Some(mask);
    graph.add_layer(layer);
    compare_whole("picture", &graph);

    let image = photo(97, 64);
    for (angle, turns, flipped, vertical, horizontal) in [
        (0.0, 1, false, 0.0, 0.0),
        (0.0, 2, true, 0.0, 0.0),
        (7.5, 0, false, 0.0, 0.0),
        (-20.0, 3, true, 0.0, 0.0),
        (0.0, 0, false, 80.0, 0.0),
        (3.0, 3, true, -30.0, 60.0),
    ] {
        let geometry = Geometry {
            flipped,
            quarter_turns: turns,
            angle,
            perspective: Perspective {
                vertical,
                horizontal,
            },
            center: [0.45, 0.55],
            size: [0.8, 0.7],
        };
        graph.geometry = geometry.fitted([97, 64]);
        let view = View::full(graph.geometry.output_size([97, 64]));
        compare(&format!("{:?}", graph.geometry), &image, &graph, view);
    }
}

/// A corrected lens must look the same everywhere, also between tiles and mipmaps.
#[test]
fn test_lens_correction() {
    let image = photo(97, 64);
    let mut graph = complex_graph();
    let profile = LensProfile {
        lens: "Test".into(),
        is_embedded: false,
        focal_length: 24.0,
        aperture: Some(2.8),
        distortion: Some([0.02, -0.15, 0.03, 0.01]),
        fringes: Some(Fringes {
            red: [1.01, 0.0, 0.005],
            blue: [0.995, -0.004, 0.0],
        }),
        vignetting: Some([-0.6, 0.3, -0.1]),
    };
    for (distortion, corners, fringes, angle) in [
        (0.0, 0.0, true, 0.0),
        (80.0, -40.0, false, 0.0),
        (-60.0, 30.0, true, 4.0),
    ] {
        graph.lens = LensCorrection {
            profile: Some(profile.clone()),
            corrects_fringes: fringes,
            manual: ManualLens {
                distortion,
                corners,
                ..ManualLens::default()
            },
            ..LensCorrection::default()
        };
        graph.geometry.angle = angle;
        graph.geometry = graph.geometry.fitted([97, 64]);
        let size = graph.geometry.output_size([97, 64]);
        let case = format!("{distortion} {corners} {fringes} {angle}");
        compare(&case, &image, &graph, View::full(size));
        let mut small = View::full(size);
        small.output = [30, 20];
        compare(&format!("{case} small"), &image, &graph, small);
    }
}

#[test]
fn test_gpu_reports_actual_f32_lens_error() {
    // The f64 whole-domain bound accepts this correction, but actual f32 Horner evaluation
    // at pixel [1.5, 0.5] produces light 3.8800001 and gain -0.48453617.
    let image = RgbaImage::from_pixel(3, 4, Rgba([255; 4]));
    let mut graph = graph(vec![]);
    graph.lens.profile = Some(LensProfile {
        lens: "f32-rounding".into(),
        is_embedded: false,
        focal_length: 25.0,
        aperture: Some(2.8),
        distortion: None,
        fringes: None,
        vignetting: Some([-128_447_424.0, 713_614_208.0, -991_155_008.0]),
    });
    graph.lens.vignetting_amount = 200.0;
    let plan = plan(&graph);
    for (name, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&image.clone().into()).unwrap();
        let result = renderer.render_to_image(&source, &plan, View::full([3, 4]));
        assert!(matches!(result, Err(ImageError::LensCorrection)), "{name}");
    }
    for (name, renderer) in VIEW_RENDERERS.iter() {
        let photo = renderer.prepare(image.clone(), None);
        assert!(
            matches!(
                renderer.render_view(&photo, &graph, View::full([3, 4])),
                Err(ImageError::LensCorrection)
            ),
            "{name} preview"
        );
        assert!(
            matches!(
                renderer.render_full(&photo, &graph),
                Err(ImageError::LensCorrection)
            ),
            "{name} export"
        );
    }
}

/// Both filters, for a whole photo and in a layer with a mask.
fn filtered_graph() -> EditGraph {
    let noise_reduction = NoiseReduction {
        luminance: 40.0,
        detail: 60.0,
        color: 50.0,
    };
    let sharpening = Sharpening {
        amount: 70.0,
        radius: 1.4,
        threshold: 30.0,
    };
    let mut layer = Layer::exposure(0.7);
    if let lumenark_core::LayerType::Adjustments(adjustments) = &mut layer.layer_type {
        adjustments.noise_reduction = noise_reduction;
        adjustments.sharpening = sharpening;
        adjustments.light.contrast = 30.0;
    }
    layer.opacity = 0.8;
    layer.mask = Some(Mask::new(vec![MaskComponent {
        combine: MaskCombine::Add,
        shape: MaskShape::LinearGradient {
            start: [0.1, 0.2],
            end: [0.9, 0.7],
        },
    }]));
    let mut graph = graph(vec![Layer::group("Group", vec![layer])]);
    graph.base.noise_reduction = noise_reduction;
    graph.base.sharpening = sharpening;
    graph
}

/// Without channels that are nearly black next to bright ones. Filters use many textures, whose
/// limited precision is visible there.
fn muted_photo(width: u32, height: u32) -> RgbaImage {
    let mut photo = photo(width, height);
    for pixel in photo.pixels_mut() {
        for value in &mut pixel.0[..3] {
            *value = 60 + *value / 2;
        }
    }
    photo
}

#[test]
fn test_filters() {
    let filtered = filtered_graph();
    // Sharpening twice makes the rounding of textures stronger as well.
    let compare = |case, image: &RgbaImage, graph: &EditGraph, view| {
        compare_within(2, case, image, graph, view);
    };
    let small = muted_photo(61, 47);
    let whole = View::full([61, 47]);
    compare("filters", &small, &filtered, whole);
    for change in [
        |a: &mut Adjustments| a.noise_reduction.luminance = 80.0,
        |a: &mut Adjustments| a.noise_reduction.color = 80.0,
        |a: &mut Adjustments| a.sharpening.amount = 100.0,
        |a: &mut Adjustments| {
            a.sharpening = Sharpening {
                amount: 100.0,
                radius: 3.0,
                threshold: 0.0,
            }
        },
    ] {
        let mut graph = graph(vec![]);
        change(&mut graph.base);
        compare("one filter", &small, &graph, whole);
    }

    // Reduced, enlarged, and straightened.
    let image = muted_photo(300, 200);
    for (origin, size, output) in [
        ([0.0, 0.0], [300.0, 200.0], [90, 60]),
        ([31.3, 40.8], [50.0, 30.0], [150, 90]),
        ([31.0, 40.0], [100.0, 80.0], [100, 80]),
        ([-20.0, 150.0], [100.0, 80.0], [100, 80]),
    ] {
        let view = View {
            origin,
            size,
            output,
            full_detail: false,
        };
        compare("view with filters", &image, &filtered, view);
        let mut straightened = filtered.clone();
        straightened.geometry.angle = 3.0;
        compare("straightened with filters", &image, &straightened, view);
    }
}

#[test]
fn test_removing_fringes() {
    // Hard edges, and the hues between them.
    let image = RgbaImage::from_fn(300, 200, |x, y| {
        let is_bright = (x / 23 + y / 31) % 2 == 0;
        let color = crate::hue_color((x * 7 + y * 3) as f32 % 360.0, 1.0);
        let base = if is_bright { 150.0 } else { 30.0 };
        let [r, g, b] = color.map(|value| (base + 0.3 * f32::from(value)) as u8);
        Rgba([r, g, b, 255])
    });
    let mut graph = graph(vec![]);
    graph.lens.defringe = lumenark_core::Defringe {
        purple: 90.0,
        green: 60.0,
    };
    for (size, output) in [
        ([300, 200], [300, 200]),
        ([300, 200], [90, 60]),
        ([50, 30], [150, 90]),
    ] {
        let view = View {
            origin: [0.0; 2],
            size: size.map(|side| side as f32),
            output,
            full_detail: false,
        };
        compare_within(2, "defringe", &image, &graph, view);
    }
}

#[test]
fn test_smoothed_ranges() {
    let ranges = [
        MaskShape::LuminanceRange {
            min: 0.3,
            max: 0.6,
            smoothness: 0.2,
        },
        MaskShape::ColorRange {
            colors: vec![[0.8, 0.5, 0.5]],
            tolerance: 0.2,
            smoothness: 0.4,
        },
    ];
    let layers = ranges.into_iter().zip([0.5, 0.8]).map(|(shape, amount)| {
        let mut layer = Layer::exposure(-1.0);
        let combine = MaskCombine::Add;
        let mut mask = Mask::new(vec![MaskComponent { combine, shape }]);
        mask.edge_smoothness = amount;
        layer.mask = Some(mask);
        layer
    });
    let mut edits = graph(layers.collect());
    let image = muted_photo(64, 48);
    let compare = |case, image: &RgbaImage, graph: &EditGraph, view| {
        compare_within(2, case, image, graph, view);
    };
    compare("smoothed ranges", &image, &edits, View::full([64, 48]));
    // The other smoothing is still used after a filter.
    edits.layers.push(filtered_graph().layers.remove(0));
    edits.layers.push(edits.layers[0].clone());
    compare("ranges and filters", &image, &edits, View::full([64, 48]));
}

#[test]
fn test_filters_have_no_seams_between_tiles() {
    let image: LinearImage = photo(300, 200).into();
    let plan = plan(&filtered_graph());
    for (name, renderer) in RENDERERS.iter() {
        let source = renderer.upload(&image).unwrap();
        let whole = renderer.render_tiles(&source, &plan, 512).unwrap();
        let tiles = renderer.render_tiles(&source, &plan, 64).unwrap();
        assert_close(name, "tiles", &tiles, &whole.to_rgba8(), 1);
    }
}

#[test]
fn test_repairs_reach_the_texture_and_can_be_removed() {
    use crate::repair::{Area, PatchCache, Patched};
    use lumenark_core::{Repair, RepairKind};

    let image = LinearImage::from(photo(300, 200));
    let repair = |kind, points, offset| Repair {
        kind,
        points,
        radius: 0.06,
        softness: 0.4,
        offset,
    };
    let repairs = [
        repair(RepairKind::Heal, vec![[0.43, 0.5]], [0.2, 0.1]),
        repair(
            RepairKind::Clone,
            vec![[0.1, 0.9], [0.9, 0.99]],
            [0.0, -0.4],
        ),
    ];
    let patches = PatchCache::default().patches(&image, &repairs);
    let whole = Area::whole(image.dimensions());
    let repaired = Patched::new(&image, &patches, &whole).copy(&whole);
    let plan = plan(&graph(vec![]));
    let views = [[300, 200], [75, 50], [20, 13]].map(|output| View {
        output,
        ..View::full([300, 200])
    });
    let cases = [
        ("repaired", &patches[..], &repaired),
        ("only the last", &patches[patches.len() - 1..], &image),
        ("removed", &[], &image),
    ];
    for (name, renderer) in RENDERERS.iter() {
        let whole = renderer.upload(&image).unwrap();
        let tiled = GpuSource::upload_tiles(
            &renderer.device,
            &renderer.queue,
            &renderer.pipelines(),
            &image,
            [64, 64],
        );
        for (source, (case, patches, content)) in [&whole, &tiled]
            .into_iter()
            .flat_map(|source| cases.map(|case| (source, case)))
        {
            let shown = renderer.show_patches(source, &image, patches).unwrap();
            if case == "only the last" {
                continue;
            }
            for view in views {
                let expected =
                    crate::cpu::render_plan(&Source::new(content.clone()), &plan, view).unwrap();
                let actual = renderer.render_to_image(source, &plan, view).unwrap();
                assert_close(name, case, &actual, &expected.to_rgba8(), 1);
            }
            drop(shown);
        }
    }
}
