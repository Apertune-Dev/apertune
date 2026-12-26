//! Mask strength of a single pixel.

use lumenark_core::{Mask, MaskCombine, MaskShape};

use crate::brush::{Piece, Prepared};
use crate::color::{Rgb, encode, luminance};
use crate::grade::range_position;

/// The pixel a mask is evaluated for.
#[derive(Clone, Copy)]
pub struct MaskInput {
    /// Position in pixels of the full image.
    pub position: [f32; 2],
    /// Size of the full image in pixels.
    pub image_size: [f32; 2],
    /// Linear color in the unedited photo. Counts as white if it is brighter.
    pub original: Rgb,
}

/// How strongly the mask selects a pixel (0.0 to 1.0).
///
/// `prepared` belongs to the components of the mask, see [`crate::brush`].
pub fn strength(mask: &Mask, prepared: &[Prepared], input: MaskInput) -> f32 {
    let mut selected = 0.0_f32;
    for (component, prepared) in mask.components.iter().zip(prepared) {
        let shape = match prepared {
            Prepared::Brush(pieces) => brush_strength(pieces, mask.feather, input),
            Prepared::Picture(picture) => {
                picture.at([0, 1].map(|axis| input.position[axis] / input.image_size[axis]))
            }
            Prepared::Colors(colors) => {
                color_strength(&component.shape, colors, mask.feather, input.original)
            }
            Prepared::Nothing => shape_strength(&component.shape, mask.feather, input),
        };
        selected = match component.combine {
            MaskCombine::Add => selected.max(shape),
            MaskCombine::Subtract => selected * (1.0 - shape),
            MaskCombine::Intersect => selected * shape,
        };
    }
    if mask.inverted {
        selected = 1.0 - selected;
    }
    selected * mask.density
}

/// Ranges of brightness and color end at white.
fn visible(color: Rgb) -> Rgb {
    color.map(|light| light.clamp(0.0, 1.0))
}

fn shape_strength(shape: &MaskShape, feather: f32, input: MaskInput) -> f32 {
    let [width, height] = input.image_size;
    let offset_from = |point: [f32; 2]| {
        [
            input.position[0] - point[0] * width,
            input.position[1] - point[1] * height,
        ]
    };

    match shape {
        MaskShape::LinearGradient { start, end } => {
            let direction = [(end[0] - start[0]) * width, (end[1] - start[1]) * height];
            let length_squared = direction[0].powi(2) + direction[1].powi(2);
            if length_squared == 0.0 {
                return 0.0;
            }
            let [x, y] = offset_from(*start);
            let along = (x * direction[0] + y * direction[1]) / length_squared;
            fade(-feather / 2.0, 1.0 + feather / 2.0, along)
        }
        MaskShape::RadialGradient {
            center,
            radius,
            rotation_degrees,
        } => {
            if radius[0] <= 0.0 || radius[1] <= 0.0 {
                return 0.0;
            }
            let [x, y] = offset_from(*center);
            let (sin, cos) = rotation_degrees.to_radians().sin_cos();
            let across = (x * cos + y * sin) / (radius[0] * width);
            let down = (y * cos - x * sin) / (radius[1] * height);
            fade(1.0 - feather, 1.0 + feather, across.hypot(down))
        }
        MaskShape::LuminanceRange {
            min,
            max,
            smoothness,
        } => {
            let luminance = encode(luminance(visible(input.original)));
            let soft = smoothness + feather;
            fade(-min, soft - min, -luminance) * fade(*max, max + soft, luminance)
        }
        // Brushes, colors, and what the app found are prepared. AI masks have a storage format, but
        // nothing creates them yet.
        MaskShape::ColorRange { .. }
        | MaskShape::Brush { .. }
        | MaskShape::Subject { .. }
        | MaskShape::People { .. }
        | MaskShape::Sky { .. }
        | MaskShape::AiSubject { .. }
        | MaskShape::AiSky { .. } => 0.0,
    }
}

/// How similar a color is to the nearest one of `colors`.
fn color_strength(shape: &MaskShape, colors: &[Rgb], feather: f32, original: Rgb) -> f32 {
    let MaskShape::ColorRange {
        tolerance,
        smoothness,
        ..
    } = shape
    else {
        return 0.0;
    };
    let place = range_position(original);
    let distances = colors.iter().map(|color| {
        let squares = place.iter().zip(color).map(|(a, b)| (a - b).powi(2));
        squares.sum::<f32>().sqrt()
    });
    let nearest = distances.fold(f32::MAX, f32::min);
    fade(*tolerance, tolerance + smoothness + feather, nearest)
}

/// Paint the strokes one after another. Erasing only affects earlier strokes.
fn brush_strength(pieces: &[Piece], feather: f32, input: MaskInput) -> f32 {
    let [width, height] = input.image_size;
    let mut painted = 0.0_f32;
    // Strongest piece of the current stroke, so that it is even along its path.
    let mut stroke = 0.0_f32;
    for piece in pieces {
        let radius = piece.radius * width;
        let outer = radius * (1.0 + feather);
        let inner = radius * piece.hardness * (1.0 - feather).max(0.0);
        let [low, high] = piece.bounds;
        let [x, y] = input.position;
        let is_near = x >= low[0] * width - outer
            && x <= high[0] * width + outer
            && y >= low[1] * height - outer
            && y <= high[1] * height + outer;
        if is_near {
            stroke = stroke.max(if piece.factors.is_empty() {
                fade(inner, outer, distance_to_path(&piece.points, input))
            } else {
                pressed_strength(piece, inner, outer, input)
            });
        }
        if piece.ends_stroke {
            let amount = stroke * piece.strength;
            painted = if piece.erase {
                painted * (1.0 - amount)
            } else {
                painted.max(amount)
            };
            stroke = 0.0;
        }
    }
    painted
}

/// Strength of a piece whose radius and strength change along the path. `inner` and `outer` belong
/// to the full radius.
///
/// The points are checked as well, because a large one can reach further than the closest part of
/// the path.
fn pressed_strength(piece: &Piece, inner: f32, outer: f32, input: MaskInput) -> f32 {
    let last = piece.points.len() - 1;
    let in_pixels = |i: usize| [0, 1].map(|axis| piece.points[i][axis] * input.image_size[axis]);
    let mut strongest = 0.0_f32;
    for i in 0..=last {
        let next = (i + 1).min(last);
        let [start, end] = [i, next].map(in_pixels);
        let [from_factors, to_factors] = [i, next].map(|i| piece.factors[i]);
        let path = [end[0] - start[0], end[1] - start[1]];
        let offset = [input.position[0] - start[0], input.position[1] - start[1]];
        let length_squared = path[0] * path[0] + path[1] * path[1];
        let mut along = 0.0;
        if length_squared > 0.0 {
            along = (offset[0] * path[0] + offset[1] * path[1]) / length_squared;
            along = along.clamp(0.0, 1.0);
        }
        let [size, strength] =
            [0, 1].map(|k| from_factors[k] + (to_factors[k] - from_factors[k]) * along);
        let away = (offset[0] - along * path[0]).hypot(offset[1] - along * path[1]);
        let on_path = fade(inner * size, outer * size, away) * strength;
        let [size, strength] = from_factors;
        let at_start = fade(inner * size, outer * size, offset[0].hypot(offset[1])) * strength;
        strongest = strongest.max(on_path).max(at_start);
    }
    strongest
}

/// Distance in pixels to the closest point of a path.
fn distance_to_path(points: &[[f32; 2]], input: MaskInput) -> f32 {
    let in_pixels = |i: usize| {
        [
            points[i][0] * input.image_size[0],
            points[i][1] * input.image_size[1],
        ]
    };
    let mut closest_squared = f32::MAX;
    for i in 0..(points.len() - 1).max(1) {
        let start = in_pixels(i);
        let end = in_pixels((i + 1).min(points.len() - 1));
        let path = [end[0] - start[0], end[1] - start[1]];
        let offset = [input.position[0] - start[0], input.position[1] - start[1]];
        let length_squared = path[0] * path[0] + path[1] * path[1];
        let mut along = 0.0;
        if length_squared > 0.0 {
            along = (offset[0] * path[0] + offset[1] * path[1]) / length_squared;
            along = along.clamp(0.0, 1.0);
        }
        let away = [offset[0] - along * path[0], offset[1] - along * path[1]];
        closest_squared = closest_squared.min(away[0] * away[0] + away[1] * away[1]);
    }
    closest_squared.sqrt()
}

/// 1.0 up to `from`, 0.0 beyond `to`, with a smooth transition between.
fn fade(from: f32, to: f32, value: f32) -> f32 {
    if value <= from {
        1.0
    } else if value >= to {
        0.0
    } else {
        let t = (value - from) / (to - from);
        1.0 - t * t * (3.0 - 2.0 * t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumenark_core::{BrushStroke, MaskComponent};

    /// Strength at a position given as fractions of a 200×100 image.
    fn at(mask: &Mask, x: f32, y: f32) -> f32 {
        with_color(mask, x, y, [0.0; 3])
    }

    fn with_color(mask: &Mask, x: f32, y: f32, original: Rgb) -> f32 {
        let input = MaskInput {
            position: [x * 200.0, y * 100.0],
            image_size: [200.0, 100.0],
            original,
        };
        strength(mask, &crate::brush::prepare(mask), input)
    }

    fn mask(shapes: Vec<(MaskCombine, MaskShape)>) -> Mask {
        let components = shapes
            .into_iter()
            .map(|(combine, shape)| MaskComponent { combine, shape })
            .collect();
        Mask::new(components)
    }

    fn circle(center: [f32; 2], radius: [f32; 2], rotation_degrees: f32) -> MaskShape {
        MaskShape::RadialGradient {
            center,
            radius,
            rotation_degrees,
        }
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-3, "{actual} != {expected}");
    }

    #[test]
    fn test_linear_gradient() {
        let shape = MaskShape::LinearGradient {
            start: [0.5, 0.2],
            end: [0.5, 0.6],
        };
        let mut mask = mask(vec![(MaskCombine::Add, shape)]);
        assert_close(at(&mask, 0.1, 0.1), 1.0);
        assert_close(at(&mask, 0.9, 0.4), 0.5);
        assert_close(at(&mask, 0.5, 0.7), 0.0);

        mask.feather = 1.0;
        assert_close(at(&mask, 0.5, 0.4), 0.5);
        assert!(at(&mask, 0.5, 0.7) > 0.0);
    }

    #[test]
    fn test_radial_gradient_rotates_in_pixels() {
        // Half-axes of 80 and 10 pixels, turned upright.
        let mask = mask(vec![(
            MaskCombine::Add,
            circle([0.5, 0.5], [0.4, 0.1], 90.0),
        )]);
        assert_close(at(&mask, 0.5, 0.95), 1.0); // 45 px down
        assert_close(at(&mask, 0.54, 0.5), 1.0); // 8 px right
        assert_close(at(&mask, 0.56, 0.5), 0.0); // 12 px right
    }

    #[test]
    fn test_luminance_range() {
        let range = |min, max, smoothness| {
            let shape = MaskShape::LuminanceRange {
                min,
                max,
                smoothness,
            };
            mask(vec![(MaskCombine::Add, shape)])
        };
        let grey =
            |mask: &Mask, encoded| with_color(mask, 0.5, 0.5, [crate::color::decode(encoded); 3]);
        let hard = range(0.4, 0.8, 0.0);
        assert_close(grey(&hard, 0.3), 0.0);
        assert_close(grey(&hard, 0.6), 1.0);
        assert_close(grey(&hard, 0.9), 0.0);

        let soft = range(0.4, 0.8, 0.2);
        assert_close(grey(&soft, 0.3), 0.5);
        assert_close(grey(&soft, 0.9), 0.5);
    }

    #[test]
    fn test_color_range() {
        let shape = MaskShape::ColorRange {
            colors: vec![[1.0, 0.0, 0.0], [0.5, 0.6, 0.9]],
            tolerance: 0.2,
            smoothness: 0.0,
        };
        let mask = mask(vec![(MaskCombine::Add, shape)]);
        let of = |color| with_color(&mask, 0.5, 0.5, color);
        assert_close(of([1.0, 0.0, 0.0]), 1.0);
        // The same surface in the shadow.
        assert_close(of([0.3, 0.0, 0.0]), 1.0);
        assert_close(of([0.5, 0.6, 0.9].map(crate::color::decode)), 1.0);
        for other in [[0.0, 0.0, 1.0], [0.3; 3], [0.9, 0.5, 0.0], [0.0; 3]] {
            assert_close(of(other), 0.0);
        }
    }

    fn stroke(points: Vec<[f32; 2]>, erase: bool) -> BrushStroke {
        BrushStroke {
            points,
            radius: 0.1, // 20 pixels
            hardness: 0.5,
            strength: 1.0,
            erase,
            sizes: Vec::new(),
            strengths: Vec::new(),
        }
    }

    #[test]
    fn test_brush() {
        let line = stroke(vec![[0.2, 0.5], [0.8, 0.5]], false);
        let strokes = vec![line.clone()];
        let painted = mask(vec![(MaskCombine::Add, MaskShape::Brush { strokes })]);
        assert_close(at(&painted, 0.5, 0.5), 1.0);
        assert_close(at(&painted, 0.5, 0.59), 1.0); // 9 px away, full strength
        assert_close(at(&painted, 0.5, 0.65), 0.5); // 15 px away
        assert_close(at(&painted, 0.5, 0.71), 0.0); // 21 px away
        assert_close(at(&painted, 0.09, 0.5), 0.0); // 22 px before the start

        // A click without moving paints a dot, and erasing removes only what
        // was painted before.
        let dot = |erase| stroke(vec![[0.5, 0.5]], erase);
        let strokes = vec![line, dot(true)];
        let mut erased = mask(vec![(MaskCombine::Add, MaskShape::Brush { strokes })]);
        assert_close(at(&erased, 0.5, 0.5), 0.0);
        assert_close(at(&erased, 0.3, 0.5), 1.0);
        if let MaskShape::Brush { strokes } = &mut erased.components[0].shape {
            strokes.push(dot(false));
        }
        assert_close(at(&erased, 0.5, 0.5), 1.0);
    }

    #[test]
    fn test_pressure_changes_a_brush() {
        let painted = |sizes, strengths| {
            let line = stroke(vec![[0.2, 0.5], [0.8, 0.5]], false);
            let strokes = vec![BrushStroke {
                sizes,
                strengths,
                ..line
            }];
            mask(vec![(MaskCombine::Add, MaskShape::Brush { strokes })])
        };
        let full = painted(vec![1.0, 1.0], vec![1.0, 1.0]);
        let usual = painted(vec![], vec![]);
        for (x, y) in [
            (0.5, 0.5),
            (0.5, 0.59),
            (0.5, 0.65),
            (0.12, 0.45),
            (0.9, 0.5),
        ] {
            assert_close(at(&full, x, y), at(&usual, x, y));
        }

        let weaker = painted(vec![], vec![0.0, 1.0]);
        assert_close(at(&weaker, 0.35, 0.5), 0.25);
        assert_close(at(&weaker, 0.5, 0.59), 0.5);

        // Points are close enough where the pressure changes, see `extend_brush_stroke`.
        let part = |i: u8| f32::from(i) / 32.0;
        let strokes = vec![BrushStroke {
            strengths: (0..=32).map(part).collect(),
            ..stroke(
                (0..=32).map(|i| [0.2 + 0.6 * part(i), 0.5]).collect(),
                false,
            )
        }];
        let rising = mask(vec![(MaskCombine::Add, MaskShape::Brush { strokes })]);
        let mut before = at(&rising, 0.2, 0.5);
        for step in 1..=60_u8 {
            let value = at(&rising, 0.2 + f32::from(step) / 100.0, 0.5);
            assert!((0.0..0.04).contains(&(value - before)), "no visible steps");
            before = value;
        }

        // In the middle, the radius is 12 pixels.
        let thinner = painted(vec![0.2, 1.0], vec![]);
        assert_close(at(&thinner, 0.5, 0.55), 1.0);
        assert_close(at(&thinner, 0.5, 0.63), 0.0);
        assert!(at(&thinner, 0.8, 0.63) > 0.5);
        // The round end is complete behind the closest part of the path as well.
        let short = vec![[0.5, 0.5], [0.51, 0.5]];
        let strokes = vec![BrushStroke {
            sizes: vec![0.1, 1.0],
            ..stroke(short, false)
        }];
        let dot = mask(vec![(MaskCombine::Add, MaskShape::Brush { strokes })]);
        assert_close(at(&dot, 0.47, 0.5), 1.0);
    }

    #[test]
    fn test_feather_softens_a_brush() {
        let strokes = vec![stroke(vec![[0.5, 0.5]], false)];
        let mut mask = mask(vec![(MaskCombine::Add, MaskShape::Brush { strokes })]);
        assert_close(at(&mask, 0.5, 0.75), 0.0);
        mask.feather = 0.5;
        assert!(at(&mask, 0.5, 0.75) > 0.0);
        assert!(at(&mask, 0.5, 0.59) < 1.0);
    }

    #[test]
    fn test_combining_shapes() {
        let left = circle([0.4, 0.5], [0.2, 0.4], 0.0);
        let right = circle([0.6, 0.5], [0.2, 0.4], 0.0);
        // Points only in the left circle, in both, and only in the right one.
        let sample = |combine| {
            let mask = mask(vec![
                (MaskCombine::Add, left.clone()),
                (combine, right.clone()),
            ]);
            [0.25, 0.5, 0.75].map(|x| at(&mask, x, 0.5))
        };
        assert_eq!(sample(MaskCombine::Add), [1.0, 1.0, 1.0]);
        assert_eq!(sample(MaskCombine::Subtract), [1.0, 0.0, 0.0]);
        assert_eq!(sample(MaskCombine::Intersect), [0.0, 1.0, 0.0]);
    }

    #[test]
    fn test_inversion_and_density() {
        let mut mask = Mask::new(vec![]);
        assert_eq!(at(&mask, 0.5, 0.5), 0.0);
        mask.inverted = true;
        assert_eq!(at(&mask, 0.5, 0.5), 1.0);
        mask.density = 0.4;
        assert_eq!(at(&mask, 0.5, 0.5), 0.4);
    }
}
