//! Shared validation for headless develop commands and preset application.

use std::ops::RangeInclusive;

use lumenark_core::{
    ADJUSTMENT_RANGE, Adjustments, CreativeLook, EditGraph, Layer, LayerType, LookStyle, Mask,
    MaskComponent, MaskShape, MixerColor, STRENGTH_RANGE, Sharpening, ToneCurve, ToneTint,
};

use crate::develop::preset::DevelopPreset;
use crate::error::ServiceError;

/// How far outside of the photo points of stored masks can be, as a multiple of its size.
const STORED_REACH: f32 = 100.0;

pub(crate) fn validate_edit_graph(graph: &EditGraph) -> Result<(), ServiceError> {
    validate_graph(graph, false)
}

/// Template masks can grow during crop and aspect-ratio reprojection. Only their
/// radii are relaxed; all other graph and mask rules stay the same.
pub(crate) fn validate_template_edit_graph(graph: &EditGraph) -> Result<(), ServiceError> {
    validate_graph(graph, true)
}

fn validate_graph(graph: &EditGraph, allow_large_mask_radius: bool) -> Result<(), ServiceError> {
    validate_adjustments(&graph.base)?;
    validate_look(graph.look.as_ref())?;
    for layer in &graph.layers {
        validate_layer(layer, allow_large_mask_radius)?;
    }
    Ok(())
}

fn validate_look(look: Option<&CreativeLook>) -> Result<(), ServiceError> {
    let Some(look) = look else {
        return Ok(());
    };
    if look.name.trim().is_empty() {
        return Err(invalid("a creative look needs a non-empty name"));
    }
    check(look.amount, STRENGTH_RANGE, "look.amount")?;
    match &look.style {
        LookStyle::Adjustments(adjustments) => validate_adjustments(adjustments),
        LookStyle::Table { .. } => Err(invalid(
            "table-based creative looks require the headless look-file follow-up",
        )),
    }
}

/// Validate a preset before it can affect any target graph or history.
pub fn validate_develop_preset(preset: &DevelopPreset) -> Result<(), ServiceError> {
    if preset.name.trim().is_empty() {
        return Err(invalid("a develop preset needs a non-empty name"));
    }
    validate_adjustments(&preset.adjustments)?;
    validate_look(preset.look.as_ref())
}

fn validate_layer(layer: &Layer, allow_large_mask_radius: bool) -> Result<(), ServiceError> {
    if layer.name.trim().is_empty() {
        return Err(invalid(format!("layer {} has an empty name", layer.id.0)));
    }
    validate_unit("layer opacity", layer.opacity)?;
    if let Some(mask) = &layer.mask {
        validate_mask_with_radius(mask, true, allow_large_mask_radius)?;
    }
    match &layer.layer_type {
        LayerType::Adjustments(adjustments) => validate_adjustments(adjustments)?,
        LayerType::Group { layers } => {
            for child in layers {
                validate_layer(child, allow_large_mask_radius)?;
            }
        }
        LayerType::Effect(_) => {}
    }
    Ok(())
}

pub(crate) fn validate_adjustments(adjustments: &Adjustments) -> Result<(), ServiceError> {
    // Also catch a serialization failure from direct service callers. Every
    // numeric field is checked below because JSON cannot represent NaN.
    serde_json::to_value(adjustments)
        .map_err(|error| invalid(format!("invalid adjustments: {error}")))?;
    let noise = adjustments.noise_reduction;
    for (name, value) in [
        ("luminance", noise.luminance),
        ("detail", noise.detail),
        ("color", noise.color),
    ] {
        check(value, STRENGTH_RANGE, &format!("noise_reduction.{name}"))?;
    }
    check(
        adjustments.white_balance.temperature,
        ADJUSTMENT_RANGE,
        "white_balance.temperature",
    )?;
    check(
        adjustments.white_balance.tint,
        ADJUSTMENT_RANGE,
        "white_balance.tint",
    )?;
    if !adjustments.white_balance.kelvin().is_finite() {
        return Err(invalid("white_balance produces non-finite Kelvin"));
    }
    validate_light(adjustments)?;
    validate_curves(adjustments)?;
    validate_mixer(adjustments)?;
    validate_black_white(adjustments)?;
    check(
        adjustments.color.vibrance,
        ADJUSTMENT_RANGE,
        "color.vibrance",
    )?;
    check(
        adjustments.color.saturation,
        ADJUSTMENT_RANGE,
        "color.saturation",
    )?;
    validate_grading(adjustments)?;
    check(
        adjustments.sharpening.amount,
        STRENGTH_RANGE,
        "sharpening.amount",
    )?;
    check(
        adjustments.sharpening.radius,
        Sharpening::RADIUS_RANGE,
        "sharpening.radius",
    )?;
    check(
        adjustments.sharpening.threshold,
        STRENGTH_RANGE,
        "sharpening.threshold",
    )?;
    validate_effects(adjustments)
}

fn validate_light(adjustments: &Adjustments) -> Result<(), ServiceError> {
    let light = adjustments.light;
    check(light.exposure, -4.0..=4.0, "light.exposure")?;
    for (name, value) in [
        ("brightness", light.brightness),
        ("contrast", light.contrast),
        ("shadows", light.shadows),
        ("highlights", light.highlights),
        ("whites", light.whites),
        ("blacks", light.blacks),
    ] {
        check(value, ADJUSTMENT_RANGE, &format!("light.{name}"))?;
    }
    Ok(())
}

fn validate_curves(adjustments: &Adjustments) -> Result<(), ServiceError> {
    for (name, curve) in [
        ("rgb", &adjustments.curves.rgb),
        ("red", &adjustments.curves.red),
        ("green", &adjustments.curves.green),
        ("blue", &adjustments.curves.blue),
    ] {
        validate_curve(curve, name)?;
    }
    Ok(())
}

fn validate_curve(curve: &ToneCurve, name: &str) -> Result<(), ServiceError> {
    let points = curve.points();
    if points.len() < 2 {
        return Err(invalid(format!("curves.{name} needs at least two points")));
    }
    for (index, point) in points.iter().enumerate() {
        validate_unit(&format!("curves.{name}.points[{index}].before"), point[0])?;
        validate_unit(&format!("curves.{name}.points[{index}].after"), point[1])?;
    }
    for (index, pair) in points.windows(2).enumerate() {
        if pair[1][0] - pair[0][0] < ToneCurve::MIN_DISTANCE {
            return Err(invalid(format!(
                "curves.{name} points {index} and {} are too close or out of order",
                index + 1
            )));
        }
    }
    Ok(())
}

fn validate_mixer(adjustments: &Adjustments) -> Result<(), ServiceError> {
    for color in MixerColor::ALL {
        let change = adjustments.mixer.get(color);
        for (name, value) in [
            ("hue", change.hue),
            ("saturation", change.saturation),
            ("luminance", change.luminance),
        ] {
            check(
                value,
                ADJUSTMENT_RANGE,
                &format!("mixer.{}.{name}", color.name()),
            )?;
        }
    }
    Ok(())
}

fn validate_black_white(adjustments: &Adjustments) -> Result<(), ServiceError> {
    for color in MixerColor::ALL {
        check(
            adjustments.black_white.get(color),
            ADJUSTMENT_RANGE,
            &format!("black_white.{}", color.name()),
        )?;
    }
    Ok(())
}

fn validate_grading(adjustments: &Adjustments) -> Result<(), ServiceError> {
    for (name, tint) in [
        ("shadows", adjustments.grading.shadows),
        ("midtones", adjustments.grading.midtones),
        ("highlights", adjustments.grading.highlights),
    ] {
        validate_tint(tint, name)?;
    }
    check(
        adjustments.grading.blending,
        STRENGTH_RANGE,
        "grading.blending",
    )?;
    check(
        adjustments.grading.balance,
        ADJUSTMENT_RANGE,
        "grading.balance",
    )
}

fn validate_tint(tint: ToneTint, name: &str) -> Result<(), ServiceError> {
    check(tint.hue, 0.0..=360.0, &format!("grading.{name}.hue"))?;
    check(
        tint.saturation,
        STRENGTH_RANGE,
        &format!("grading.{name}.saturation"),
    )?;
    check(
        tint.luminance,
        ADJUSTMENT_RANGE,
        &format!("grading.{name}.luminance"),
    )
}

fn validate_effects(adjustments: &Adjustments) -> Result<(), ServiceError> {
    let vignette = adjustments.vignette;
    check(vignette.amount, ADJUSTMENT_RANGE, "vignette.amount")?;
    check(vignette.midpoint, STRENGTH_RANGE, "vignette.midpoint")?;
    check(vignette.roundness, ADJUSTMENT_RANGE, "vignette.roundness")?;
    check(vignette.feather, STRENGTH_RANGE, "vignette.feather")?;
    let grain = adjustments.grain;
    check(grain.amount, STRENGTH_RANGE, "grain.amount")?;
    check(grain.size, STRENGTH_RANGE, "grain.size")?;
    check(grain.roughness, STRENGTH_RANGE, "grain.roughness")
}

/// Masks that are stored already can contain subjects and points outside of the photo.
pub(crate) fn validate_mask(mask: &Mask, is_stored: bool) -> Result<(), ServiceError> {
    validate_mask_with_radius(mask, is_stored, false)
}

fn validate_mask_with_radius(
    mask: &Mask,
    is_stored: bool,
    allow_large_mask_radius: bool,
) -> Result<(), ServiceError> {
    validate_unit("mask feather", mask.feather)?;
    validate_unit("mask edge smoothness", mask.edge_smoothness)?;
    validate_unit("mask density", mask.density)?;
    for (index, component) in mask.components.iter().enumerate() {
        validate_component(component, index, is_stored, allow_large_mask_radius)?;
    }
    Ok(())
}

fn validate_component(
    component: &MaskComponent,
    index: usize,
    is_stored: bool,
    allow_large_mask_radius: bool,
) -> Result<(), ServiceError> {
    // The user can drag gradients out of the photo, and masks follow the lens correction.
    let places = if is_stored {
        -STORED_REACH..=STORED_REACH
    } else {
        0.0..=1.0
    };
    let sizes = if allow_large_mask_radius {
        0.0..=f32::MAX
    } else {
        0.0..=1.0
    };
    let validate_place = |name: &str, point: [f32; 2]| {
        check(point[0], places.clone(), &format!("{name} x"))?;
        check(point[1], places.clone(), &format!("{name} y"))
    };
    match &component.shape {
        MaskShape::LinearGradient { start, end } => {
            validate_place(&format!("component {index} gradient start"), *start)?;
            validate_place(&format!("component {index} gradient end"), *end)?;
        }
        MaskShape::RadialGradient {
            center,
            radius,
            rotation_degrees,
        } => {
            validate_place(&format!("component {index} radial center"), *center)?;
            for (radius, axis) in radius.iter().zip(["x", "y"]) {
                let name = format!("component {index} radial radius {axis}");
                check(*radius, sizes.clone(), &name)?;
            }
            if !rotation_degrees.is_finite() {
                return Err(invalid(format!(
                    "component {index} rotation must be finite"
                )));
            }
        }
        MaskShape::LuminanceRange {
            min,
            max,
            smoothness,
        } => {
            validate_unit(&format!("component {index} luminance minimum"), *min)?;
            validate_unit(&format!("component {index} luminance maximum"), *max)?;
            validate_unit(
                &format!("component {index} luminance smoothness"),
                *smoothness,
            )?;
            if min > max {
                return Err(invalid(format!(
                    "component {index} luminance minimum cannot exceed maximum"
                )));
            }
        }
        MaskShape::ColorRange {
            colors,
            tolerance,
            smoothness,
        } => {
            for color in colors {
                for channel in color {
                    validate_unit(&format!("component {index} color channel"), *channel)?;
                }
            }
            validate_unit(&format!("component {index} color tolerance"), *tolerance)?;
            validate_unit(&format!("component {index} color smoothness"), *smoothness)?;
        }
        MaskShape::Brush { strokes } => {
            for stroke in strokes {
                for point in &stroke.points {
                    validate_place(&format!("component {index} brush point"), *point)?;
                }
                check(
                    stroke.radius,
                    sizes.clone(),
                    &format!("component {index} brush radius"),
                )?;
                validate_unit(
                    &format!("component {index} brush hardness"),
                    stroke.hardness,
                )?;
                validate_unit(
                    &format!("component {index} brush strength"),
                    stroke.strength,
                )?;
                for factors in [&stroke.sizes, &stroke.strengths] {
                    let name = format!("component {index} brush pressure");
                    if !factors.is_empty() && factors.len() != stroke.points.len() {
                        return Err(invalid(format!("{name} must have a value for each point")));
                    }
                    for factor in factors {
                        validate_unit(&name, *factor)?;
                    }
                }
            }
        }
        MaskShape::Subject { area, .. } if is_stored => {
            validate_point(&format!("component {index} subject top left"), area[0])?;
            validate_point(&format!("component {index} subject bottom right"), area[1])?;
            if area[0][0] > area[1][0] || area[0][1] > area[1][1] {
                return Err(invalid(format!(
                    "component {index} subject area is inverted"
                )));
            }
        }
        MaskShape::People { parts, people, .. } if is_stored => {
            if parts.is_empty() {
                return Err(invalid(format!("component {index} has no parts of people")));
            }
            for face in people {
                validate_point(&format!("component {index} face"), *face)?;
            }
        }
        // Nothing besides its picture, which is always valid.
        MaskShape::Sky { .. } if is_stored => {}
        MaskShape::AiSubject {
            model,
            confidence_threshold,
        } if is_stored => {
            validate_model(model, index)?;
            validate_unit(
                &format!("component {index} AI confidence threshold"),
                *confidence_threshold,
            )?;
        }
        MaskShape::AiSky { model } if is_stored => validate_model(model, index)?,
        MaskShape::Subject { .. }
        | MaskShape::People { .. }
        | MaskShape::Sky { .. }
        | MaskShape::AiSubject { .. }
        | MaskShape::AiSky { .. } => {
            return Err(invalid(
                "subject and AI masks require the rendering/AI follow-up",
            ));
        }
    }
    Ok(())
}

fn validate_model(model: &str, index: usize) -> Result<(), ServiceError> {
    if model.trim().is_empty() {
        return Err(invalid(format!(
            "component {index} AI model cannot be empty"
        )));
    }
    Ok(())
}

fn validate_point(name: &str, point: [f32; 2]) -> Result<(), ServiceError> {
    validate_unit(&format!("{name} x"), point[0])?;
    validate_unit(&format!("{name} y"), point[1])
}

pub(crate) fn validate_unit(name: &str, value: f32) -> Result<(), ServiceError> {
    check(value, 0.0..=1.0, name)
}

fn check(value: f32, range: RangeInclusive<f32>, name: &str) -> Result<(), ServiceError> {
    if !value.is_finite() {
        return Err(invalid(format!("{name} must be finite")));
    }
    if !range.contains(&value) {
        return Err(invalid(format!(
            "{name} must be between {} and {}",
            range.start(),
            range.end()
        )));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> ServiceError {
    ServiceError::InvalidParameter(message.into())
}

#[cfg(test)]
mod tests {
    use lumenark_core::{
        BrushStroke, ImageFormat, Layer, MaskCombine, MaskComponent, MaskShape, MixerColor,
    };

    use super::*;

    #[test]
    fn adjustment_ranges_and_curve_invariants_are_enforced() {
        let mut adjustments = Adjustments::default();
        assert!(validate_adjustments(&adjustments).is_ok());
        adjustments.noise_reduction.luminance = -1.0;
        assert!(validate_adjustments(&adjustments).is_err());
        adjustments = Adjustments::default();
        adjustments.mixer.get_mut(MixerColor::Red).hue = 101.0;
        assert!(validate_adjustments(&adjustments).is_err());
        adjustments = Adjustments::default();
        adjustments.grading.shadows.hue = 361.0;
        assert!(validate_adjustments(&adjustments).is_err());
        adjustments = Adjustments::default();
        adjustments.curves.rgb = serde_json::from_value(serde_json::json!({
            "points": [[0.0, 0.0], [0.001, 1.0]]
        }))
        .unwrap();
        assert!(validate_adjustments(&adjustments).is_err());
        adjustments = Adjustments::default();
        adjustments.color.saturation = f32::NAN;
        assert!(validate_adjustments(&adjustments).is_err());
    }

    #[test]
    fn mask_geometry_is_normalized() {
        let mask = Mask::new(vec![MaskComponent {
            combine: MaskCombine::Add,
            shape: MaskShape::LinearGradient {
                start: [0.0, 0.0],
                end: [1.5, 1.0],
            },
        }]);
        assert!(validate_mask(&mask, false).is_err());
        assert!(validate_mask(&mask, true).is_ok());
        let mask = Mask::new(vec![MaskComponent {
            combine: MaskCombine::Add,
            shape: MaskShape::RadialGradient {
                center: [0.5, 0.5],
                radius: [0.2, 0.2],
                rotation_degrees: 45.0,
            },
        }]);
        assert!(validate_mask(&mask, false).is_ok());
    }

    #[test]
    fn template_masks_allow_reprojected_radii() {
        let mut graph = EditGraph::new(lumenark_core::ImageId::new());
        let mut layer = Layer::exposure(1.0);
        layer.mask = Some(Mask::new(vec![
            MaskComponent {
                combine: MaskCombine::Add,
                shape: MaskShape::RadialGradient {
                    center: [0.5, 0.5],
                    radius: [2.0, 1.5],
                    rotation_degrees: 45.0,
                },
            },
            MaskComponent {
                combine: MaskCombine::Add,
                shape: MaskShape::Brush {
                    strokes: vec![BrushStroke {
                        points: vec![[0.25, 0.25]],
                        radius: 2.0,
                        hardness: 0.5,
                        strength: 1.0,
                        erase: false,
                        sizes: Vec::new(),
                        strengths: Vec::new(),
                    }],
                },
            },
        ]));
        graph.add_layer(layer);

        assert!(validate_edit_graph(&graph).is_err());
        assert!(validate_template_edit_graph(&graph).is_ok());
    }

    #[test]
    fn creative_looks_are_validated_recursively() {
        let mut graph = EditGraph::new(lumenark_core::ImageId::new());
        graph.look = Some(CreativeLook {
            name: "Invalid".into(),
            amount: 101.0,
            style: LookStyle::Adjustments(Box::default()),
        });
        assert!(validate_edit_graph(&graph).is_err());
        graph.look = Some(CreativeLook {
            name: "Invalid nested".into(),
            amount: 100.0,
            style: LookStyle::Adjustments(Box::new(Adjustments {
                light: lumenark_core::Light {
                    contrast: 101.0,
                    ..Default::default()
                },
                ..Default::default()
            })),
        });
        assert!(validate_edit_graph(&graph).is_err());
        graph.look = Some(CreativeLook::new(
            "Unverifiable",
            LookStyle::Table {
                file: "look.cube".into(),
            },
        ));
        assert!(validate_edit_graph(&graph).is_err());
    }

    #[test]
    fn nested_layers_are_validated() {
        let image = lumenark_core::ImageRef::new(
            "/photos/a.jpg".into(),
            60,
            40,
            ImageFormat::Jpeg,
            String::new(),
        );
        let mut graph = EditGraph::new(image.id);
        let mut invalid = Layer::exposure(1.0);
        invalid.opacity = 2.0;
        graph.add_layer(Layer::group("group", vec![invalid]));
        assert!(validate_edit_graph(&graph).is_err());
    }
}
