//! Masks that are prepared before rendering: brush strokes, colors, and found subjects.
//!
//! Brush strokes are split into short pieces that a renderer can skip.
//! The strength of a stroke depends on the distance to its path, which must be
//! found for every pixel. Pieces with known bounds keep that fast for long strokes.

use lumenark_core::{BrushStroke, Mask, MaskImage, MaskShape};

use crate::color::{Rgb, decode};
use crate::grade;
use crate::subject::blur;

/// Path segments in one piece.
const SEGMENTS_PER_PIECE: usize = 16;

/// Part of a stroke. Positions are fractions of the image.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// At least one point. The last one is also the first of the next piece.
    pub points: Vec<[f32; 2]>,
    /// Smallest and largest position of the points.
    pub bounds: [[f32; 2]; 2],
    /// Parts of the radius and the strength at each point. Empty if the stroke is the same everywhere.
    pub factors: Vec<[f32; 2]>,
    /// Fraction of the image width.
    pub radius: f32,
    /// Part of the radius with full strength.
    pub hardness: f32,
    pub strength: f32,
    pub erase: bool,
    /// Whether the stroke is complete after this piece.
    pub ends_stroke: bool,
}

/// What a renderer needs for one mask component.
#[derive(Debug, Clone, PartialEq)]
pub enum Prepared {
    /// The settings of the shape are enough.
    Nothing,
    Brush(Vec<Piece>),
    /// Colors to select, see [`grade::range_position`].
    Colors(Vec<Rgb>),
    Picture(Picture),
}

/// Strength of a mask in evenly spaced parts of the photo.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Rows from top to bottom, from 0.0 to 1.0.
    pub values: Vec<f32>,
}

impl Picture {
    /// `feather` makes the edge wider.
    fn new(image: &MaskImage, feather: f32) -> Self {
        /// Distance at full feather, as a fraction of the width.
        const FARTHEST: f32 = 0.05;

        let values = image.values().iter();
        let mut values: Vec<_> = values.map(|value| f32::from(*value) / 255.0).collect();
        let width = image.width() as usize;
        let radius = (feather * FARTHEST * width as f32).round() as usize;
        if radius > 0 {
            // Twice, so that the edge has no corners.
            values = blur(&blur(&values, width, radius), width, radius);
        }
        Self {
            width,
            height: image.height() as usize,
            values,
        }
    }

    /// Strength at a position in fractions of the photo, between the values (bilinear).
    pub fn at(&self, position: [f32; 2]) -> f32 {
        let side = [self.width, self.height];
        let place = |axis: usize| {
            let last = side[axis] - 1;
            let value = (position[axis] * side[axis] as f32 - 0.5).clamp(0.0, last as f32);
            let first = value as usize;
            (first, (first + 1).min(last), value - first as f32)
        };
        let (left, right, x) = place(0);
        let (top, bottom, y) = place(1);
        let row = |line: usize| {
            let value = |column: usize| self.values[line * self.width + column];
            value(left) + (value(right) - value(left)) * x
        };
        row(top) + (row(bottom) - row(top)) * y
    }
}

/// Prepare every component of a mask.
pub fn prepare(mask: &Mask) -> Vec<Prepared> {
    mask.components
        .iter()
        .map(|component| match &component.shape {
            MaskShape::Brush { strokes } => {
                Prepared::Brush(strokes.iter().flat_map(split).collect())
            }
            MaskShape::Subject { image, .. }
            | MaskShape::People { image, .. }
            | MaskShape::Sky { image } => Prepared::Picture(Picture::new(image, mask.feather)),
            MaskShape::ColorRange { colors, .. } => {
                let place = |color: &Rgb| grade::range_position(color.map(decode));
                Prepared::Colors(colors.iter().map(place).collect())
            }
            _ => Prepared::Nothing,
        })
        .collect()
}

fn split(stroke: &BrushStroke) -> Vec<Piece> {
    let last = stroke.points.len().saturating_sub(1);
    let has_factors = !stroke.sizes.is_empty() || !stroke.strengths.is_empty();
    let factors_at = |i: usize| {
        [&stroke.sizes, &stroke.strengths].map(|values| values.get(i).copied().unwrap_or(1.0))
    };
    let starts = (0..last.max(1)).step_by(SEGMENTS_PER_PIECE);
    starts
        .filter_map(|start| {
            let end = (start + SEGMENTS_PER_PIECE).min(last);
            let points = stroke.points.get(start..=end)?.to_vec();
            let bounds = [f32::min as fn(f32, f32) -> f32, f32::max].map(|pick| {
                let pick_both = |a: [f32; 2], b: &[f32; 2]| [pick(a[0], b[0]), pick(a[1], b[1])];
                points.iter().fold(points[0], pick_both)
            });
            let factors = has_factors.then(|| (start..=end).map(factors_at).collect());
            Some(Piece {
                points,
                factors: factors.unwrap_or_default(),
                bounds,
                radius: stroke.radius,
                hardness: stroke.hardness,
                strength: stroke.strength,
                erase: stroke.erase,
                ends_stroke: end == last,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(point_count: usize) -> BrushStroke {
        BrushStroke {
            points: (0..point_count).map(|i| [i as f32, -(i as f32)]).collect(),
            radius: 0.1,
            hardness: 0.5,
            strength: 1.0,
            erase: false,
            sizes: Vec::new(),
            strengths: Vec::new(),
        }
    }

    #[test]
    fn test_pieces_cover_the_whole_stroke() {
        assert!(split(&stroke(0)).is_empty());
        for point_count in [1, 2, 16, 17, 18, 40] {
            let pieces = split(&stroke(point_count));
            let segments: usize = pieces.iter().map(|p| p.points.len() - 1).sum();
            assert_eq!(segments, point_count - 1);
            assert_eq!(pieces.iter().filter(|p| p.ends_stroke).count(), 1);
            for pair in pieces.windows(2) {
                assert_eq!(pair[0].points.last(), pair[1].points.first());
            }
        }
    }

    #[test]
    fn test_bounds() {
        assert_eq!(split(&stroke(5))[0].bounds, [[0.0, -4.0], [4.0, 0.0]]);
    }
}
