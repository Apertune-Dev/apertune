//! Keeps masks at the same part of the photo when the lens correction changes.
//!
//! Positions of masks belong to the corrected photo (ADR-021), so they have to move along with it.

use std::sync::Arc;

use lumenark_core::{BrushStroke, Layer, LayerType, LensCorrection, Mask, MaskShape};
use lumenark_image::{ImageError, LensMove, validate_lens_correction};

/// Longest straight part of a stroke, as a fraction of the photo. Longer ones would not follow
/// the bend of the lens.
const LONGEST_PIECE: f32 = 0.05;

/// The masks before the lens was changed, as long as nothing else happens.
///
/// Every change begins with them. Otherwise, pictures would lose sharpness with every step of a
/// slider, and turning the correction off and on would not restore the masks exactly.
#[derive(Default)]
pub(crate) struct MasksBefore(Option<Change>);

struct Change {
    before: (LensCorrection, Vec<Layer>),
    after: (LensCorrection, Vec<Layer>),
}

impl MasksBefore {
    /// Fit the masks of `layers` to `new`. They belong to `old`.
    /// Neither the masks nor the history change when either correction is invalid.
    pub fn follow(
        &mut self,
        layers: &mut Vec<Layer>,
        old: &LensCorrection,
        new: &LensCorrection,
        photo: [u32; 2],
    ) -> Result<(), ImageError> {
        // Empty layer lists and unchanged corrections must not bypass validation.
        validate_lens_correction(old, photo)?;
        if layers.is_empty() || old == new {
            if old != new {
                validate_lens_correction(new, photo)?;
            }
            return Ok(());
        }
        let is_same = |change: &Change| change.after.0 == *old && change.after.1 == *layers;
        let before = match self.0.as_ref() {
            Some(change) if is_same(change) => change.before.clone(),
            _ => (old.clone(), layers.clone()),
        };
        // Build both warps before changing anything, so an error is transactional.
        let moved = LensMove::new(&before.0, new, photo)?;
        let mut after = before.1.clone();
        if let Some(lens) = moved {
            for_each_mask(&mut after, &mut |mask| {
                for component in &mut mask.components {
                    move_shape(&mut component.shape, &lens, photo);
                }
            });
        }
        layers.clone_from(&after);
        self.0 = Some(Change {
            before,
            after: (new.clone(), after),
        });
        Ok(())
    }
}

/// Also those of layers in groups.
pub(crate) fn for_each_mask(layers: &mut [Layer], change: &mut impl FnMut(&mut Mask)) {
    for layer in layers {
        if let Some(mask) = &mut layer.mask {
            change(mask);
        }
        if let LayerType::Group { layers } = &mut layer.layer_type {
            for_each_mask(layers, change);
        }
    }
}

fn move_shape(shape: &mut MaskShape, lens: &LensMove, photo: [u32; 2]) {
    match shape {
        MaskShape::LinearGradient { start, end } => {
            *start = lens.point(*start);
            *end = lens.point(*end);
        }
        MaskShape::RadialGradient {
            center,
            radius,
            rotation_degrees,
        } => {
            (*center, *radius, *rotation_degrees) =
                moved_ellipse(*center, *radius, *rotation_degrees, lens, photo);
        }
        MaskShape::Brush { strokes } => {
            for stroke in strokes {
                move_stroke(stroke, lens, photo);
            }
        }
        MaskShape::Subject { area, image } => {
            let [a, b] = area.map(|corner| lens.point(corner).map(|value| value.clamp(0.0, 1.0)));
            *area = [
                [a[0].min(b[0]), a[1].min(b[1])],
                [a[0].max(b[0]), a[1].max(b[1])],
            ];
            if let Some(moved) = lens.picture(image) {
                *image = Arc::new(moved);
            }
        }
        MaskShape::People { people, image, .. } => {
            for face in people {
                *face = lens.point(*face).map(|value| value.clamp(0.0, 1.0));
            }
            if let Some(moved) = lens.picture(image) {
                *image = Arc::new(moved);
            }
        }
        MaskShape::Sky { image } => {
            if let Some(moved) = lens.picture(image) {
                *image = Arc::new(moved);
            }
        }
        // These go by color, or have no place yet.
        MaskShape::LuminanceRange { .. }
        | MaskShape::ColorRange { .. }
        | MaskShape::AiSubject { .. }
        | MaskShape::AiSky { .. } => {}
    }
}

/// The ellipse through the four outermost points on its axes, whose shape a lens hardly changes.
fn moved_ellipse(
    center: [f32; 2],
    radius: [f32; 2],
    rotation_degrees: f32,
    lens: &LensMove,
    photo: [u32; 2],
) -> ([f32; 2], [f32; 2], f32) {
    let size = photo.map(|side| side as f32);
    let (sin, cos) = rotation_degrees.to_radians().sin_cos();
    let axes = [[cos, sin], [-sin, cos]];
    let mut middle = [0.0; 2];
    let mut moved_radius = [0.0; 2];
    let mut turn = 0.0;
    for (i, axis) in axes.into_iter().enumerate() {
        let length = radius[i] * size[i];
        let [first, last] = [-length, length].map(|along| {
            let place = lens.point([0, 1].map(|j| center[j] + axis[j] * along / size[j]));
            [0, 1].map(|j| place[j] * size[j])
        });
        let across = [last[0] - first[0], last[1] - first[1]];
        for j in [0, 1] {
            middle[j] += (first[j] + last[j]) / 4.0 / size[j];
        }
        moved_radius[i] = across[0].hypot(across[1]) / 2.0 / size[i];
        let sideways = axis[0] * across[1] - axis[1] * across[0];
        turn += sideways.atan2(axis[0] * across[0] + axis[1] * across[1]) / 2.0;
    }
    (middle, moved_radius, rotation_degrees + turn.to_degrees())
}

fn move_stroke(stroke: &mut BrushStroke, lens: &LensMove, photo: [u32; 2]) {
    let size = photo.map(|side| side as f32);
    let in_pixels = |[x, y]: [f32; 2]| [x * size[0], y * size[1]];
    let distance = |a: [f32; 2], b: [f32; 2]| {
        let (a, b) = (in_pixels(a), in_pixels(b));
        (a[0] - b[0]).hypot(a[1] - b[1])
    };
    let mut points = Vec::with_capacity(stroke.points.len());
    // Between the old points, as in rendering.
    let mut places = Vec::with_capacity(stroke.points.len());
    let mut scales = 0.0;
    for (i, point) in stroke.points.iter().enumerate() {
        if let Some(previous) = i.checked_sub(1).map(|i| stroke.points[i]) {
            let pieces = distance(previous, *point) / (LONGEST_PIECE * size[0].max(size[1]));
            let pieces = pieces.ceil().min(1000.0) as u16;
            points.extend((1..pieces).map(|piece| {
                let part = f32::from(piece) / f32::from(pieces);
                places.push((i - 1, part));
                let between = |axis: usize| previous[axis] + (point[axis] - previous[axis]) * part;
                lens.point([between(0), between(1)])
            }));
        }
        points.push(lens.point(*point));
        places.push((i, 0.0));
        scales += scale_at(*point, lens, distance);
    }
    if !stroke.points.is_empty() {
        stroke.radius *= scales / stroke.points.len() as f32;
    }
    stroke.points = points;
    for factors in [&mut stroke.sizes, &mut stroke.strengths] {
        if !factors.is_empty() {
            let at = |i: usize| factors.get(i).copied().unwrap_or(1.0);
            let between = |(i, part): &(usize, f32)| at(*i) + (at(i + 1) - at(*i)) * part;
            *factors = places.iter().map(between).collect();
        }
    }
}

/// How much larger things get at a point.
fn scale_at(
    [x, y]: [f32; 2],
    lens: &LensMove,
    distance: impl Fn([f32; 2], [f32; 2]) -> f32,
) -> f32 {
    const STEP: f32 = 0.01;

    let pairs = [
        [[x - STEP, y], [x + STEP, y]],
        [[x, y - STEP], [x, y + STEP]],
    ];
    let scales = pairs.map(|[a, b]| distance(lens.point(a), lens.point(b)) / distance(a, b));
    (scales[0] * scales[1]).sqrt()
}

#[cfg(test)]
mod tests {
    use lumenark_core::{LensProfile, ManualLens, MaskCombine, MaskComponent, MaskImage};

    use super::*;

    const PHOTO: [u32; 2] = [3000, 2000];

    fn lens(distortion: f32) -> LensCorrection {
        LensCorrection {
            manual: ManualLens {
                distortion,
                ..ManualLens::default()
            },
            ..LensCorrection::default()
        }
    }

    fn invalid() -> LensCorrection {
        let mut correction = lens(0.0);
        correction.profile = Some(LensProfile {
            lens: "Invalid".into(),
            is_embedded: false,
            focal_length: 25.0,
            aperture: Some(2.8),
            distortion: None,
            fringes: None,
            vignetting: Some([3.0, 0.0, 0.0]),
        });
        correction.vignetting_amount = 200.0;
        correction
    }

    fn layer(shape: MaskShape) -> Layer {
        let mut layer = Layer::exposure(1.0);
        layer.mask = Some(Mask::new(vec![MaskComponent {
            combine: MaskCombine::Add,
            shape,
        }]));
        layer
    }

    fn shape(layer: &Layer) -> &MaskShape {
        &layer.mask.as_ref().unwrap().components[0].shape
    }

    fn line(points: Vec<[f32; 2]>) -> MaskShape {
        MaskShape::Brush {
            strokes: vec![BrushStroke {
                points,
                radius: 0.02,
                hardness: 0.5,
                strength: 1.0,
                erase: false,
                sizes: Vec::new(),
                strengths: Vec::new(),
            }],
        }
    }

    #[test]
    fn test_many_changes_are_like_one() {
        let mut values = vec![0; 60 * 40];
        values[60 * 8 + 50] = 255;
        let subject = MaskShape::Subject {
            area: [[0.7, 0.1], [0.99, 0.3]],
            image: Arc::new(MaskImage::new(60, 40, values).unwrap()),
        };
        let people = MaskShape::People {
            parts: vec![lumenark_core::PersonPart::Hair],
            people: vec![[0.8, 0.2]],
            image: Arc::new(MaskImage::new(2, 1, vec![0, 255]).unwrap()),
        };
        let sky = MaskShape::Sky {
            image: Arc::new(MaskImage::new(3, 2, vec![255, 100, 0, 0, 200, 0]).unwrap()),
        };
        let start = vec![
            layer(people),
            layer(MaskShape::LinearGradient {
                start: [0.1, 0.1],
                end: [0.5, 0.5],
            }),
            Layer::group("Group", vec![layer(subject), Layer::exposure(0.0)]),
            layer(sky),
        ];
        let mut at_once = start.clone();
        MasksBefore::default()
            .follow(&mut at_once, &lens(0.0), &lens(60.0), PHOTO)
            .unwrap();
        assert_ne!(at_once[0], start[0]);
        assert_ne!(at_once[1], start[1]);
        assert_ne!(at_once[2], start[2]);
        assert_ne!(at_once[3], start[3]);

        let mut layers = start.clone();
        let mut before = MasksBefore::default();
        for value in 0..60u8 {
            let value = f32::from(value);
            before
                .follow(&mut layers, &lens(value), &lens(value + 1.0), PHOTO)
                .unwrap();
        }
        assert_eq!(layers, at_once);
        before
            .follow(&mut layers, &lens(60.0), &lens(0.0), PHOTO)
            .unwrap();
        assert_eq!(layers, start);

        // What the user does in between is kept.
        before
            .follow(&mut layers, &lens(0.0), &lens(60.0), PHOTO)
            .unwrap();
        layers.truncate(2);
        layers.push(layer(line(vec![[0.8, 0.8]])));
        before
            .follow(&mut layers, &lens(60.0), &lens(0.0), PHOTO)
            .unwrap();
        assert_eq!(layers.len(), 3);
        let MaskShape::Brush { strokes } = shape(&layers[2]) else {
            panic!("no brush");
        };
        let expected = LensMove::new(&lens(60.0), &lens(0.0), PHOTO)
            .unwrap()
            .unwrap();
        assert_eq!(strokes[0].points, [expected.point([0.8, 0.8])]);
    }

    #[test]
    fn test_empty_layers_still_validate() {
        for (old, new) in [
            (lens(0.0), invalid()),
            (invalid(), invalid()),
            (invalid(), lens(0.0)),
        ] {
            let mut layers = Vec::new();
            assert!(matches!(
                MasksBefore::default().follow(&mut layers, &old, &new, PHOTO),
                Err(ImageError::LensCorrection)
            ));
            assert!(layers.is_empty());
        }
    }

    #[test]
    fn test_invalid_change_preserves_masks_and_history() {
        let start = vec![layer(line(vec![[0.1, 0.1], [0.9, 0.9]]))];
        let mut layers = start.clone();
        let mut before = MasksBefore::default();
        before
            .follow(&mut layers, &lens(0.0), &lens(60.0), PHOTO)
            .unwrap();
        let valid = layers.clone();

        assert!(matches!(
            before.follow(&mut layers, &lens(60.0), &invalid(), PHOTO),
            Err(ImageError::LensCorrection)
        ));
        assert_eq!(layers, valid);

        before
            .follow(&mut layers, &lens(60.0), &lens(0.0), PHOTO)
            .unwrap();
        assert_eq!(layers, start);
    }

    #[test]
    fn test_ellipse() {
        let mut layers = vec![layer(MaskShape::RadialGradient {
            center: [0.5, 0.5],
            radius: [0.1, 0.15],
            rotation_degrees: 20.0,
        })];
        let moved = |layers: &mut Vec<Layer>| {
            MasksBefore::default()
                .follow(layers, &lens(0.0), &lens(100.0), PHOTO)
                .unwrap();
            let MaskShape::RadialGradient {
                center,
                radius,
                rotation_degrees,
            } = *shape(&layers[0])
            else {
                panic!("no ellipse");
            };
            (center, radius, rotation_degrees)
        };
        // In the center, only the size changes. 300 pixels are still a circle.
        let (center, radius, rotation) = moved(&mut layers);
        assert!(center.iter().all(|value| (value - 0.5).abs() < 1e-5));
        assert!((rotation - 20.0).abs() < 1e-3);
        assert!((radius[0] / 0.1 - radius[1] / 0.15).abs() < 1e-3);
        assert!(radius[0] < 0.1);

        // Towards a corner, things are stretched away from the center.
        layers = vec![layer(MaskShape::RadialGradient {
            center: [0.9, 0.5],
            radius: [0.05, 0.075],
            rotation_degrees: 0.0,
        })];
        let (center, radius, _) = moved(&mut layers);
        assert!(center[0] > 0.9);
        assert!(radius[0] / 0.05 > radius[1] / 0.075);
    }

    #[test]
    fn test_long_lines_bend() {
        let mut layers = vec![layer(line(vec![[0.05, 0.05], [0.95, 0.05]]))];
        MasksBefore::default()
            .follow(&mut layers, &lens(0.0), &lens(100.0), PHOTO)
            .unwrap();
        let MaskShape::Brush { strokes } = shape(&layers[0]) else {
            panic!("no brush");
        };
        let points = &strokes[0].points;
        assert!(points.len() > 10);
        let middle = points[points.len() / 2];
        assert!(middle[1] - points[0][1] > 0.02, "{points:?}");
        assert!(strokes[0].radius > 0.02);
    }

    #[test]
    fn test_pressure_follows_new_points() {
        let mut shape = line(vec![[0.05, 0.05], [0.95, 0.05]]);
        if let MaskShape::Brush { strokes } = &mut shape {
            strokes[0].strengths = vec![0.2, 1.0];
        }
        let mut layers = vec![layer(shape)];
        MasksBefore::default()
            .follow(&mut layers, &lens(0.0), &lens(100.0), PHOTO)
            .unwrap();
        let MaskShape::Brush { strokes } = self::shape(&layers[0]) else {
            panic!("no brush");
        };
        let strengths = &strokes[0].strengths;
        assert_eq!(strengths.len(), strokes[0].points.len());
        assert_eq!((strengths[0], strengths.last()), (0.2, Some(&1.0)));
        assert!(strengths.is_sorted());
        assert!((strengths[strengths.len() / 2] - 0.6).abs() < 0.05);
        assert!(strokes[0].sizes.is_empty());
    }

    #[test]
    fn test_nothing_moves_without_distortion() {
        let start = vec![layer(line(vec![[0.1, 0.1], [0.9, 0.9]]))];
        let mut corners = lens(0.0);
        corners.manual.corners = 50.0;
        let mut layers = start.clone();
        MasksBefore::default()
            .follow(&mut layers, &lens(0.0), &corners, PHOTO)
            .unwrap();
        assert_eq!(layers, start);
    }
}
