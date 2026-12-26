//! Settings passed to shaders. Layouts must match the structs in `shaders/`.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};
use lumenark_core::{BlendMode, Mask, MaskCombine, MaskComponent, MaskShape};

use crate::brush::Prepared;
use crate::effects::PlacedEffects;
use crate::lens::Warp;
use crate::plan::{Combine, Operation};
use crate::view::Sampling;

/// `Params` in `sample.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct SampleParams {
    pub origin: [f32; 2],
    pub across: [f32; 2],
    pub down: [f32; 2],
    pub level_scale: [f32; 2],
    pub level_size: [u32; 2],
    pub tile_size: [u32; 2],
    pub level: u32,
    pub columns: u32,
    pub is_sharp: u32,
    pub lens: LensParams,
    pub weight: [f32; 3],
    pub padding: u32,
}

/// The lens correction in `Params` in `sample.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub struct LensParams {
    is_used: u32,
    distortion: [f32; 4],
    red: [f32; 3],
    has_fringes: u32,
    blue: [f32; 3],
    radius: f32,
    vignetting: [f32; 3],
    vignetting_amount: f32,
    center: [f32; 2],
    scale: f32,
    corners: f32,
}

impl LensParams {
    pub fn is_used(&self) -> bool {
        self.is_used != 0
    }

    pub fn new(warp: Option<&Warp>) -> Self {
        let Some(warp) = warp else {
            return Self::default();
        };
        Self {
            is_used: 1,
            distortion: warp.distortion,
            red: warp.red,
            has_fringes: warp.has_fringes().into(),
            blue: warp.blue,
            radius: warp.radius,
            vignetting: warp.vignetting,
            vignetting_amount: warp.vignetting_amount,
            center: warp.center,
            scale: warp.scale,
            corners: warp.corners,
        }
    }
}

/// `Params` in `brighten.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct BrightenParams {
    pub weight: f32,
    pub is_gray: u32,
    pub padding: [u32; 2],
}

/// `Params` in `combine.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct CombineParams {
    origin: [f32; 2],
    across: [f32; 2],
    down: [f32; 2],
    image_size: [f32; 2],
    opacity: f32,
    blend_mode: u32,
    has_mask: u32,
    inverted: u32,
    component_count: u32,
    feather: f32,
    density: f32,
    /// See `combine.wgsl`.
    kind: u32,
    vibrance: f32,
    saturation: f32,
    table_size: u32,
    is_encoded: u32,
    gain: [f32; 3],
    /// Brighter light is reduced to this before multiplying.
    limit: f32,
    /// Added after multiplying with `gain`.
    tint: [f32; 3],
    /// Whether the table has values.
    has_table: u32,
    has_mixer: u32,
    has_grading: u32,
    transition: f32,
    exponent: f32,
    /// See `Mixer::colors`. For a color table, the first two are its range.
    mixer: [[f32; 4]; 8],
    /// See `Grading::tones`. For a hue table, the rows of its matrix, each with a number of steps.
    tones: [[f32; 4]; 3],
    weight: [f32; 3],
    /// This and the following: see `PlacedEffects`.
    grain: f32,
    place_origin: [f32; 2],
    place_step: [f32; 2],
    vignette: [f32; 4],
    vignette_axes: [f32; 2],
    crop_center: [f32; 2],
    grain_cell: f32,
    grain_roughness: f32,
    padding_after: [u32; 2],
}

impl CombineParams {
    pub fn new(
        sampling: Sampling,
        image_size: [f32; 2],
        operation: &Operation,
        combine: &Combine,
    ) -> Self {
        let mask = combine.mask.as_ref();
        let (gain, tint, limit) = match operation {
            Operation::Gain(gain) => ([*gain; 3], [0.0; 3], f32::MAX),
            Operation::Look(_)
            | Operation::Effects(_)
            | Operation::HueTable(_)
            | Operation::ColorTable(_)
            | Operation::BrightColorTable(_) => ([1.0; 3], [0.0; 3], f32::MAX),
            Operation::Adjust(adjust) => (adjust.gain, [0.0; 3], f32::MAX),
            Operation::Tint(tint) => ([0.5; 3], tint.map(|c| c * 0.5), 1.0),
        };
        let (has_table, vibrance, saturation) = match operation {
            Operation::Adjust(adjust) => {
                (!adjust.table.is_empty(), adjust.vibrance, adjust.saturation)
            }
            _ => (false, 0.0, 0.0),
        };
        let kind = match operation {
            Operation::Look(_) => 2,
            Operation::Effects(_) => 4,
            Operation::Adjust(adjust) if adjust.is_gain() => 1,
            Operation::Adjust(_) => 3,
            Operation::ColorTable(_) | Operation::BrightColorTable(_) => 5,
            Operation::HueTable(_) => 6,
            Operation::Gain(_) | Operation::Tint(_) => 0,
        };
        let (mixer, grading) = match operation {
            Operation::Adjust(adjust) => (adjust.mixer.as_ref(), adjust.grading.as_ref()),
            _ => (None, None),
        };
        let mut colors = mixer.map_or([[0.0; 4]; 8], |mixer| mixer.colors);
        let mut tones = grading.map_or([[0.0; 4]; 3], |grading| grading.tones);
        let (mut table_size, mut is_encoded, mut keeps_light) = (0, false, false);
        match operation {
            Operation::ColorTable(table) | Operation::BrightColorTable(table) => {
                keeps_light = matches!(operation, Operation::BrightColorTable(_));
                table_size = table.size;
                colors[0] = with_fourth(table.range[0], 0.0);
                colors[1] = with_fourth(table.range[1], 0.0);
            }
            Operation::HueTable(table) => {
                table_size = table.entries.len() as u32;
                is_encoded = table.is_encoded;
                tones =
                    std::array::from_fn(|i| with_fourth(table.matrix[i], table.steps[i] as f32));
            }
            _ => {}
        }
        let place = &sampling.place;
        let effects = match operation {
            Operation::Effects(effects) => effects.at(place),
            _ => PlacedEffects::default(),
        };
        Self {
            origin: sampling.frame.origin,
            across: sampling.frame.across,
            down: sampling.frame.down,
            image_size,
            opacity: combine.opacity,
            blend_mode: blend_mode_code(combine.blend_mode),
            has_mask: mask.is_some().into(),
            inverted: mask.is_some_and(|m| m.inverted).into(),
            component_count: mask.map_or(0, |m| m.components.len() as u32),
            feather: mask.map_or(0.0, |m| m.feather),
            density: mask.map_or(1.0, |m| m.density),
            kind,
            vibrance,
            saturation,
            table_size,
            is_encoded: (is_encoded || keeps_light).into(),
            gain,
            limit,
            tint,
            has_table: has_table.into(),
            has_mixer: mixer.is_some().into(),
            has_grading: grading.is_some().into(),
            transition: grading.map_or(0.0, |grading| grading.transition),
            exponent: grading.map_or(0.0, |grading| grading.exponent),
            mixer: colors,
            tones,
            weight: sampling.frame.weight,
            grain: effects.grain,
            place_origin: place.origin,
            place_step: place.step,
            vignette: [effects.stops, effects.start, effects.end, effects.exponent],
            vignette_axes: effects.axes,
            crop_center: effects.center,
            grain_cell: effects.cell,
            grain_roughness: effects.roughness,
            padding_after: [0; 2],
        }
    }
}

fn with_fourth([a, b, c]: [f32; 3], d: f32) -> [f32; 4] {
    [a, b, c, d]
}

/// `table` in `combine.wgsl`. Never empty, like the shapes.
pub fn table_params(operation: &Operation) -> Cow<'_, [[f32; 4]]> {
    let table = match operation {
        Operation::ColorTable(table) | Operation::BrightColorTable(table) => {
            return Cow::Borrowed(&table.entries);
        }
        Operation::HueTable(table) if !table.entries.is_empty() => {
            return Cow::Borrowed(&table.entries);
        }
        Operation::Adjust(adjust) if !adjust.table.is_empty() => adjust
            .table
            .iter()
            .map(|[red, green, blue]| [*red, *green, *blue, 0.0])
            .collect(),
        Operation::Look(look) => look.table.iter().map(|v| [*v, 0.0, 0.0, 0.0]).collect(),
        _ => vec![[0.0; 4]],
    };
    Cow::Owned(table)
}

/// `Component` in `combine.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ShapeParams {
    combine: u32,
    shape: u32,
    first_piece: u32,
    piece_count: u32,
    a: [f32; 4],
    b: [f32; 4],
}

impl ShapeParams {
    /// Parameters for all shapes of a mask. Never empty, because GPU buffers
    /// cannot be. The shader uses `component_count` instead of the length.
    ///
    /// What was prepared follows each other in [`PieceParams::prepared`].
    pub fn for_mask(mask: Option<&Mask>, prepared: &[Prepared]) -> Vec<Self> {
        let mut first_piece = 0;
        let mut first_point = 0;
        let mut shapes: Vec<Self> = mask
            .iter()
            .flat_map(|mask| &mask.components)
            .zip(prepared)
            .map(|(component, prepared)| {
                let mut shape = Self::new(component);
                match prepared {
                    Prepared::Nothing => {}
                    Prepared::Brush(pieces) => {
                        shape.first_piece = first_piece;
                        shape.piece_count = pieces.len() as u32;
                        first_piece += shape.piece_count;
                        first_point += pieces
                            .iter()
                            .map(|p| p.points.len() + p.factors.len())
                            .sum::<usize>();
                    }
                    Prepared::Colors(colors) => {
                        shape.first_piece = first_point as u32;
                        shape.piece_count = colors.len() as u32;
                        first_point += 2 * colors.len();
                    }
                    Prepared::Picture(picture) => {
                        shape.a = [picture.width as f32, picture.height as f32, 0.0, 0.0];
                        shape.first_piece = first_point as u32;
                        first_point += picture.values.len().div_ceil(2);
                    }
                }
                shape
            })
            .collect();
        if shapes.is_empty() {
            shapes.push(Self::zeroed());
        }
        shapes
    }

    fn new(component: &MaskComponent) -> Self {
        let (shape, a, b) = match component.shape {
            MaskShape::LinearGradient { start, end } => {
                (0, [start[0], start[1], end[0], end[1]], [0.0; 4])
            }
            MaskShape::RadialGradient {
                center,
                radius,
                rotation_degrees,
            } => {
                let (sin, cos) = rotation_degrees.to_radians().sin_cos();
                let a = [center[0], center[1], radius[0], radius[1]];
                (1, a, [sin, cos, 0.0, 0.0])
            }
            MaskShape::LuminanceRange {
                min,
                max,
                smoothness,
            } => (2, [min, max, smoothness, 0.0], [0.0; 4]),
            MaskShape::ColorRange {
                tolerance,
                smoothness,
                ..
            } => (3, [tolerance, smoothness, 0.0, 0.0], [0.0; 4]),
            MaskShape::Brush { .. } => (4, [0.0; 4], [0.0; 4]),
            MaskShape::Subject { .. } | MaskShape::People { .. } | MaskShape::Sky { .. } => {
                (5, [0.0; 4], [0.0; 4])
            }
            // AI masks have a storage format, but nothing creates them yet.
            MaskShape::AiSubject { .. } | MaskShape::AiSky { .. } => (255, [0.0; 4], [0.0; 4]),
        };
        Self {
            combine: match component.combine {
                MaskCombine::Add => 0,
                MaskCombine::Subtract => 1,
                MaskCombine::Intersect => 2,
            },
            shape,
            first_piece: 0,
            piece_count: 0,
            a,
            b,
        }
    }
}

/// `Piece` in `combine.wgsl`: part of a brush stroke. Lengths are in pixels.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct PieceParams {
    low: [f32; 2],
    high: [f32; 2],
    first_point: u32,
    point_count: u32,
    radius: f32,
    hardness: f32,
    strength: f32,
    erase: u32,
    ends_stroke: u32,
    /// Whether a pair of factors for each point follows after the points.
    has_factors: u32,
}

impl PieceParams {
    /// Parameters and points of all brushes, and the values of pictures and colors
    /// as pairs between the points. Never empty, like the shapes.
    pub fn prepared(
        prepared: &[Prepared],
        [width, height]: [f32; 2],
    ) -> (Vec<Self>, Vec<[f32; 2]>) {
        let in_pixels = |[x, y]: [f32; 2]| [x * width, y * height];
        let mut points = Vec::new();
        let mut pieces = Vec::new();
        for prepared in prepared {
            let brush = match prepared {
                Prepared::Nothing => continue,
                Prepared::Colors(colors) => {
                    points.extend(colors.iter().flat_map(|[x, y, z]| [[*x, *y], [*z, 0.0]]));
                    continue;
                }
                Prepared::Picture(picture) => {
                    let pairs = picture.values.chunks(2);
                    points.extend(pairs.map(|pair| [pair[0], pair.last().copied().unwrap_or(0.0)]));
                    continue;
                }
                Prepared::Brush(pieces) => pieces,
            };
            for piece in brush {
                pieces.push(Self {
                    low: in_pixels(piece.bounds[0]),
                    high: in_pixels(piece.bounds[1]),
                    first_point: points.len() as u32,
                    point_count: piece.points.len() as u32,
                    radius: piece.radius * width,
                    hardness: piece.hardness,
                    strength: piece.strength,
                    erase: piece.erase.into(),
                    ends_stroke: piece.ends_stroke.into(),
                    has_factors: u32::from(!piece.factors.is_empty()),
                });
                points.extend(piece.points.iter().copied().map(in_pixels));
                points.extend(&piece.factors);
            }
        }
        if pieces.is_empty() {
            pieces.push(Self::zeroed());
        }
        if points.is_empty() {
            points.push([0.0; 2]);
        }
        (pieces, points)
    }
}

/// Number used for a blend mode in `combine.wgsl`.
fn blend_mode_code(mode: BlendMode) -> u32 {
    match mode {
        BlendMode::Normal => 0,
        BlendMode::Multiply => 1,
        BlendMode::Screen => 2,
        BlendMode::Overlay => 3,
        BlendMode::SoftLight => 4,
        BlendMode::HardLight => 5,
        BlendMode::Color => 6,
        BlendMode::Luminosity => 7,
        BlendMode::Hue => 8,
        BlendMode::Saturation => 9,
        BlendMode::Difference => 10,
        BlendMode::LighterColor => 11,
        BlendMode::DarkerColor => 12,
    }
}
