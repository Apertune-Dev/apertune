//! Masks — where on the image a layer applies.
//!
//! Positions and sizes are fractions of the image (0.0 to 1.0, origin top left),
//! so a mask looks the same at preview and export resolution. Masks of AI providers have
//! a storage format, but nothing creates or renders them yet.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::mask_image::MaskImage;

/// A mask built from shapes, evaluated in order. It starts with nothing selected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mask {
    pub components: Vec<MaskComponent>,
    /// Swap the masked and unmasked areas.
    pub inverted: bool,
    /// Edge softness (0.0 to 1.0). Widens the transition of every shape.
    pub feather: f32,
    /// How much noise and fine texture brightness and color ranges ignore (0.0 to 1.0).
    /// Has no effect on other shapes, whose edges are always smooth.
    pub edge_smoothness: f32,
    /// Overall strength (0.0 to 1.0).
    pub density: f32,
}

impl Mask {
    /// Whether the mask depends on the colors of the photo itself.
    pub fn has_ranges(&self) -> bool {
        self.components.iter().any(|component| {
            matches!(
                component.shape,
                MaskShape::LuminanceRange { .. } | MaskShape::ColorRange { .. }
            )
        })
    }

    /// Create a full-strength mask without refinements.
    pub fn new(components: Vec<MaskComponent>) -> Self {
        Self {
            components,
            inverted: false,
            feather: 0.0,
            edge_smoothness: 0.0,
            density: 1.0,
        }
    }
}

/// One shape and how it combines with the shapes before it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskComponent {
    pub combine: MaskCombine,
    pub shape: MaskShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskCombine {
    Add,
    Subtract,
    Intersect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaskShape {
    /// Full effect at `start`, fading to none at `end`.
    LinearGradient { start: [f32; 2], end: [f32; 2] },
    /// Full effect inside an ellipse. The radius is a fraction of the width and
    /// the height, and rotation is clockwise.
    RadialGradient {
        center: [f32; 2],
        radius: [f32; 2],
        rotation_degrees: f32,
    },
    /// Pixels within a brightness range, as sRGB-encoded luminance.
    LuminanceRange { min: f32, max: f32, smoothness: f32 },
    /// Pixels similar to any of the sampled colors.
    ColorRange {
        /// sRGB-encoded.
        colors: Vec<[f32; 3]>,
        /// How different a selected color can be (0.0 to 1.0).
        tolerance: f32,
        /// How gradually the selection ends (0.0 to 1.0).
        smoothness: f32,
    },
    /// Freehand brush strokes, painted in order.
    Brush { strokes: Vec<BrushStroke> },
    /// A subject that the app found inside an area that the user marked.
    Subject {
        /// The corners at the top left and bottom right of the marked area.
        area: [[f32; 2]; 2],
        /// How strongly each part of the photo is selected.
        image: Arc<MaskImage>,
    },
    /// Parts of people that the app found.
    People {
        parts: Vec<PersonPart>,
        /// Where the faces of the chosen people are. Empty for everyone in the photo.
        people: Vec<[f32; 2]>,
        /// How strongly each part of the photo is selected.
        image: Arc<MaskImage>,
    },
    /// The sky that the app found, without its reflections.
    Sky {
        /// How strongly each part of the photo is selected.
        image: Arc<MaskImage>,
    },
    /// AI-generated subject mask. The mask data is stored as a brush-shaped
    /// alpha buffer alongside the edit graph; this variant records the model
    /// and parameters used to generate it.
    AiSubject {
        model: String,
        confidence_threshold: f32,
    },
    /// Sky mask of an AI provider. Same storage approach as [`Self::AiSubject`].
    AiSky { model: String },
}

/// What can be selected in photos of people.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonPart {
    /// Everything, with clothes and what the person holds.
    Person,
    /// Hair, face, and what is worn there.
    Head,
    Hair,
    /// Without eyes, eyebrows, and the mouth.
    FaceSkin,
    /// Neck, arms, hands, and other skin.
    BodySkin,
    Clothes,
    Eyes,
    /// The colored part of the eyes, with the pupil.
    Irises,
    Eyebrows,
    Lips,
    /// The inside of an open mouth.
    Teeth,
}

/// A single freehand brush stroke, stored as normalized points.
///
/// Coordinates are fractions of the image (0.0 to 1.0, origin top left),
/// matching the convention used by gradient masks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrushStroke {
    /// Points along the stroke path, in normalized coordinates.
    pub points: Vec<[f32; 2]>,
    /// Brush radius as a fraction of the image width.
    pub radius: f32,
    /// Edge hardness: 0.0 = fully soft, 1.0 = hard edge.
    pub hardness: f32,
    /// Stroke strength: 0.0 to 1.0.
    pub strength: f32,
    /// Whether this stroke erases (subtracts) rather than adds.
    pub erase: bool,
    /// Part of the radius at each point, from 0.0 to 1.0, painted with the pressure of a pen.
    /// Empty if the whole stroke has the full radius.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sizes: Vec<f32>,
    /// Part of the strength at each point, like `sizes`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strengths: Vec<f32>,
}
