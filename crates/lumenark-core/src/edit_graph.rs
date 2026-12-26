//! Edit graph — the non-destructive edit state for an image.
//!
//! A graph is a permanent base (the "Background" in the UI) plus an ordered
//! stack of layers above it. Rendering starts at the base and applies layers
//! from index 0 upwards. The original image file is never modified.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::adjustments::{AdjustmentKind, Adjustments, NoiseReduction, Sharpening};
use crate::error::CoreError;
use crate::geometry::Geometry;
use crate::image_ref::ImageId;
use crate::lens::{Defringe, LensCorrection, LensProfile};
use crate::look::{CameraProfile, CreativeLook};
use crate::mask::Mask;
use crate::plugin_effect::PluginEffect;
use crate::repair::Repair;
use crate::{
    edit_graph_v1, edit_graph_v2, edit_graph_v3, edit_graph_v4, edit_graph_v5, edit_graph_v6,
    edit_graph_v7, edit_graph_v8, edit_graph_v9, edit_graph_v10,
};

/// Unique identifier for a layer within an edit graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LayerId(pub Uuid);

impl LayerId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// A sentinel ID for the background (which has no layer).
    /// Never assigned to a real layer.
    pub const fn nil() -> Self {
        Self(Uuid::nil())
    }
}

impl Default for LayerId {
    fn default() -> Self {
        Self::new()
    }
}

/// A layer or group above the background.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    /// Unique identifier for this layer.
    pub id: LayerId,
    /// Human-readable name for this layer.
    pub name: String,
    /// What this layer does.
    pub layer_type: LayerType,
    /// Whether this layer is currently enabled.
    pub enabled: bool,
    /// Layer opacity (0.0 = invisible, 1.0 = full strength).
    pub opacity: f32,
    /// How the result is combined with the layers below.
    pub blend_mode: BlendMode,
    /// Where the layer applies. `None` means everywhere.
    pub mask: Option<Mask>,
    /// Color used to organize the stack in the UI.
    pub color_tag: Option<ColorTag>,
}

impl Layer {
    fn new(name: &str, layer_type: LayerType) -> Self {
        Self {
            id: LayerId::new(),
            name: name.to_string(),
            layer_type,
            enabled: true,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            mask: None,
            color_tag: None,
        }
    }

    /// Create a layer that adjusts what is below it. It can use all adjustments.
    pub fn adjustments(name: &str, adjustments: Adjustments) -> Self {
        Self::new(name, LayerType::Adjustments(adjustments))
    }

    /// Create a layer that changes only the exposure.
    pub fn exposure(ev: f32) -> Self {
        Self::adjustments("Exposure", Adjustments::with_exposure(ev))
    }

    /// Create a group containing `layers`, bottom layer first.
    pub fn group(name: &str, layers: Vec<Layer>) -> Self {
        Self::new(name, LayerType::Group { layers })
    }

    /// Create a layer with an effect of a plugin.
    pub fn effect(effect: PluginEffect) -> Self {
        Self::new(&effect.name.clone(), LayerType::Effect(effect))
    }

    /// The layers inside a group, bottom layer first. Empty for other layers.
    pub fn children(&self) -> &[Layer] {
        match &self.layer_type {
            LayerType::Group { layers } => layers,
            LayerType::Adjustments(_) | LayerType::Effect(_) => &[],
        }
    }

    /// Give this layer and everything inside it new IDs, for use as a copy.
    pub fn renew_ids(&mut self) {
        self.id = LayerId::new();
        if let LayerType::Group { layers } = &mut self.layer_type {
            layers.iter_mut().for_each(Self::renew_ids);
        }
    }
}

/// What a layer does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "photos have few layers, and groups are rare"
)]
pub enum LayerType {
    /// Adjusts what is below, with adjustments of its own.
    Adjustments(Adjustments),
    /// A folder of layers, blended as one. Index 0 is the bottom layer.
    Group { layers: Vec<Layer> },
    /// Applies the effect of a plugin to what is below.
    Effect(PluginEffect),
}

/// How a layer is combined with the layers below it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    SoftLight,
    HardLight,
    Color,
    Luminosity,
    Hue,
    Saturation,
    Difference,
    LighterColor,
    DarkerColor,
}

/// Color for organizing layers in the stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorTag {
    Gray,
    Red,
    Orange,
    Green,
    Blue,
    Purple,
}

/// The complete non-destructive edit state for one image.
///
/// Serialized to JSON for storage in the catalog database. This graph is the
/// single source of truth for all edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditGraph {
    /// The image this edit graph belongs to.
    pub image_id: ImageId,
    /// Format version, always [`CURRENT_VERSION`](Self::CURRENT_VERSION) in memory.
    pub version: u32,
    /// Repairs of the original photo, before all other edits. Later ones can use earlier ones.
    pub repairs: Vec<Repair>,
    /// Correction of the lens, before the edits below. Masks belong to the corrected photo.
    pub lens: LensCorrection,
    /// Crop, rotation, and perspective of the result. Masks stay where they are on the photo.
    pub geometry: Geometry,
    /// The permanent background below all layers.
    pub base: Adjustments,
    /// Ordered list of layers. Index 0 is the bottom layer.
    pub layers: Vec<Layer>,
    /// How a RAW photo is read, before all edits.
    pub profile: CameraProfile,
    /// A style on top of everything.
    pub look: Option<CreativeLook>,
    /// What `base` started with. It never changes, so that everything can be reset to it.
    pub start: StartingDetail,
    /// The lens profile that the photo started with. It never changes either.
    pub start_lens: Option<LensProfile>,
}

/// Noise reduction and sharpening that a new RAW photo starts with. Cameras do the same to
/// their JPEG files. The default is none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct StartingDetail {
    pub noise_reduction: NoiseReduction,
    pub sharpening: Sharpening,
}

impl StartingDetail {
    /// Adjustments with nothing else.
    pub fn adjustments(&self) -> Adjustments {
        Adjustments {
            noise_reduction: self.noise_reduction,
            sharpening: self.sharpening,
            ..Adjustments::default()
        }
    }
}

impl EditGraph {
    /// Current edit graph format version.
    ///
    /// Increase this for every format change, even an added field, so that an
    /// older app reports an error instead of silently dropping edits. Then teach
    /// [`from_json`](Self::from_json) to upgrade the previous version.
    pub const CURRENT_VERSION: u32 = 18;

    /// Create a new edit graph without edits.
    pub fn new(image_id: ImageId) -> Self {
        Self {
            image_id,
            version: Self::CURRENT_VERSION,
            repairs: Vec::new(),
            lens: LensCorrection::default(),
            geometry: Geometry::default(),
            base: Adjustments::default(),
            layers: Vec::new(),
            profile: CameraProfile::default(),
            look: None,
            start: StartingDetail::default(),
            start_lens: None,
        }
    }

    /// Create the edit graph of a new photo that starts with some sharpening.
    pub fn starting_with(image_id: ImageId, start: StartingDetail) -> Self {
        Self {
            base: start.adjustments(),
            start,
            ..Self::new(image_id)
        }
    }

    /// Let a new photo start with a corrected lens.
    pub fn with_start_lens(mut self, profile: Option<LensProfile>) -> Self {
        self.lens.profile.clone_from(&profile);
        self.start_lens = profile;
        self
    }

    /// A new photo that starts like this one.
    fn at_start(&self) -> Self {
        Self::starting_with(self.image_id, self.start).with_start_lens(self.start_lens.clone())
    }

    /// The same photo without edits. The camera profile stays, because it is how the photo is
    /// read.
    pub fn reset(&self) -> Self {
        Self {
            profile: self.profile.clone(),
            ..self.at_start()
        }
    }

    /// Whether the user changed nothing yet.
    pub fn is_unedited(&self) -> bool {
        *self == self.at_start()
    }

    /// The same edits for another version of the photo. Its camera profile stays, and also its
    /// sharpening, noise reduction, and lens profile if they are not edited here.
    pub fn moved_to(&self, other: &Self) -> Self {
        let mut moved = self.clone();
        let edited = self.edited_categories();
        for kind in [AdjustmentKind::NoiseReduction, AdjustmentKind::Sharpening] {
            if !edited.contains(&kind) {
                let start = other.start.adjustments();
                moved.base.apply_selective(&start, &[kind]);
            }
        }
        if self.lens == self.at_start().lens {
            moved.lens = other.at_start().lens;
        }
        moved.image_id = other.image_id;
        moved.start = other.start;
        moved.start_lens.clone_from(&other.start_lens);
        moved.profile = other.profile.clone();
        moved
    }

    /// The categories of the background that do something else than at the start.
    pub fn edited_categories(&self) -> Vec<AdjustmentKind> {
        let start = self.start.adjustments();
        let has_effect = |kind: &AdjustmentKind| {
            !self.base.category_is_neutral(*kind) || !start.category_is_neutral(*kind)
        };
        let is_changed = |kind: &AdjustmentKind| {
            self.base.selective_copy(&[*kind]) != start.selective_copy(&[*kind])
        };
        AdjustmentKind::ALL
            .into_iter()
            .filter(|kind| has_effect(kind) && is_changed(kind))
            .collect()
    }

    /// Add a layer to the top of the stack.
    pub fn add_layer(&mut self, layer: Layer) {
        self.layers.push(layer);
    }

    /// Find a layer or group, also inside groups.
    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        fn find(layers: &[Layer], id: LayerId) -> Option<&Layer> {
            layers.iter().find_map(|layer| {
                if layer.id == id {
                    Some(layer)
                } else {
                    find(layer.children(), id)
                }
            })
        }
        find(&self.layers, id)
    }

    /// The list that contains a layer, and the layer's index in it. That is
    /// either the stack itself or the content of a group.
    pub fn list_with(&mut self, id: LayerId) -> Option<(&mut Vec<Layer>, usize)> {
        fn find(layers: &mut Vec<Layer>, id: LayerId) -> Option<(&mut Vec<Layer>, usize)> {
            if let Some(index) = layers.iter().position(|layer| layer.id == id) {
                return Some((layers, index));
            }
            layers
                .iter_mut()
                .find_map(|layer| match &mut layer.layer_type {
                    LayerType::Group { layers } => find(layers, id),
                    LayerType::Adjustments(_) | LayerType::Effect(_) => None,
                })
        }
        find(&mut self.layers, id)
    }

    /// Find a layer or group to change it, also inside groups.
    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        let (layers, index) = self.list_with(id)?;
        layers.get_mut(index)
    }

    /// The given layers from bottom to top, without unknown ones and without
    /// those that are inside another given group.
    pub fn outermost(&self, ids: &[LayerId]) -> Vec<LayerId> {
        fn collect(layers: &[Layer], ids: &[LayerId], found: &mut Vec<LayerId>) {
            for layer in layers {
                if ids.contains(&layer.id) {
                    found.push(layer.id);
                } else {
                    collect(layer.children(), ids, found);
                }
            }
        }
        let mut found = Vec::new();
        collect(&self.layers, ids, &mut found);
        found
    }

    /// Serialize to JSON string.
    pub fn to_json(&self) -> Result<String, CoreError> {
        Ok(serde_json::to_string(self)?)
    }

    /// Deserialize from JSON, upgrading older format versions.
    pub fn from_json(json: &str) -> Result<Self, CoreError> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }

        let Header { version } = serde_json::from_str(json)?;
        match version {
            1 => Ok(serde_json::from_str::<edit_graph_v1::EditGraph>(json)?.upgrade()),
            2..Self::CURRENT_VERSION => {
                let mut graph: serde_json::Value = serde_json::from_str(json)?;
                if version <= 2 {
                    graph = edit_graph_v2::upgrade(graph)?;
                }
                if version <= 3 {
                    graph = edit_graph_v3::upgrade(graph)?;
                }
                if version <= 4 {
                    graph = edit_graph_v4::upgrade(graph)?;
                }
                if version <= 5 {
                    graph = edit_graph_v5::upgrade(graph)?;
                }
                if version <= 6 {
                    graph = edit_graph_v6::upgrade(graph)?;
                }
                if version <= 7 {
                    graph = edit_graph_v7::upgrade(graph);
                }
                if version <= 8 {
                    graph = edit_graph_v8::upgrade(graph)?;
                }
                if version < 10 {
                    graph = edit_graph_v9::upgrade(graph)?;
                }
                if version <= 10 {
                    graph = edit_graph_v10::upgrade(graph);
                }
                // Version 11 had no effects of plugins, and version 12 no profiles and looks.
                if version <= 12 {
                    graph["profile"] = serde_json::to_value(CameraProfile::Standard)?;
                }
                // Version 13 had no purple and green fringes, and all photos started without
                // sharpening.
                if version <= 13 {
                    graph["lens"]["defringe"] = serde_json::to_value(Defringe::default())?;
                    graph["start"] = serde_json::to_value(StartingDetail::default())?;
                }
                // Version 14 knew only the lens database.
                if version <= 14 {
                    if let Some(profile) = graph["lens"]["profile"].as_object_mut() {
                        profile.insert("is_embedded".to_string(), false.into());
                    }
                    graph["start_lens"] = serde_json::Value::Null;
                }
                // Version 15 had no pressure in brush strokes, which is optional, version 16 no
                // masks of people, and version 17 none of the sky.
                graph["version"] = Self::CURRENT_VERSION.into();
                Ok(serde_json::from_value(graph)?)
            }
            Self::CURRENT_VERSION => Ok(serde_json::from_str(json)?),
            found => Err(CoreError::UnsupportedEditVersion {
                found,
                supported: Self::CURRENT_VERSION,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask::{MaskCombine, MaskComponent, MaskShape};

    #[test]
    fn test_graphs_without_looks_are_upgraded() {
        let mut expected = EditGraph::new(ImageId::new());
        expected.base.light.contrast = 12.0;
        let mut saved = serde_json::to_value(&expected).unwrap();
        for name in ["profile", "look"] {
            saved.as_object_mut().unwrap().remove(name).unwrap();
        }
        saved["version"] = 12.into();
        assert_eq!(EditGraph::from_json(&saved.to_string()).unwrap(), expected);

        expected.look = crate::LookGroup::Film.looks().pop();
        expected.profile = CameraProfile::File {
            name: "Studio".into(),
            file: "1234".into(),
        };
        let restored = EditGraph::from_json(&expected.to_json().unwrap()).unwrap();
        assert_eq!(restored, expected);
    }

    #[test]
    fn test_graphs_without_a_start_are_upgraded() {
        let mut expected = EditGraph::new(ImageId::new());
        expected.base.sharpening.amount = 12.0;
        expected.profile = CameraProfile::File {
            name: "Studio".into(),
            file: "1234".into(),
        };
        let mut saved = serde_json::to_value(&expected).unwrap();
        for field in ["start", "start_lens"] {
            saved.as_object_mut().unwrap().remove(field).unwrap();
        }
        let lens = saved["lens"].as_object_mut().unwrap();
        lens.remove("defringe").unwrap();
        saved["version"] = 13.into();
        assert_eq!(EditGraph::from_json(&saved.to_string()).unwrap(), expected);
    }

    #[test]
    fn test_reset_returns_to_the_start() {
        let start = StartingDetail {
            sharpening: Sharpening {
                amount: 40.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let new = EditGraph::starting_with(ImageId::new(), start);
        assert!(new.is_unedited());
        assert_eq!(new.edited_categories(), []);
        assert_eq!(EditGraph::from_json(&new.to_json().unwrap()).unwrap(), new);

        let mut graph = new.clone();
        graph.base.light.exposure = 1.0;
        graph.base.sharpening.amount = 0.0;
        // Has no effect without an amount.
        graph.base.noise_reduction.detail = 10.0;
        assert!(!graph.is_unedited());
        assert_eq!(
            graph.edited_categories(),
            [AdjustmentKind::Light, AdjustmentKind::Sharpening]
        );
        assert_eq!(graph.reset(), new);

        // From a JPEG to a RAW file and back.
        let mut jpeg = EditGraph::new(ImageId::new());
        jpeg.base.light.exposure = 1.0;
        let moved = jpeg.moved_to(&new);
        assert_eq!(moved.edited_categories(), [AdjustmentKind::Light]);
        assert_eq!((moved.image_id, moved.start), (new.image_id, start));
        assert_eq!(moved.moved_to(&jpeg), jpeg);
    }

    #[test]
    fn test_starting_with_a_lens_profile() {
        let profile = LensProfile {
            lens: "Test 24mm".into(),
            is_embedded: true,
            focal_length: 24.0,
            aperture: None,
            distortion: Some([0.0, 0.1, 0.0, 0.0]),
            fringes: None,
            vignetting: None,
        };
        let raw = EditGraph::new(ImageId::new()).with_start_lens(Some(profile.clone()));
        assert!(raw.is_unedited() && !raw.lens.is_neutral());
        let mut graph = raw.clone();
        graph.lens.profile = None;
        assert!(!graph.is_unedited());
        assert_eq!(graph.reset(), raw);

        // The JPEG of the camera is corrected already.
        let jpeg = EditGraph::new(ImageId::new());
        assert_eq!(raw.moved_to(&jpeg), jpeg);
        assert_eq!(jpeg.moved_to(&raw), raw);
        // What the user chose stays.
        assert!(graph.moved_to(&raw).lens.profile.is_none());

        // Versions 15 to 17 differ only in brush strokes and kinds of masks.
        for version in 15..=17 {
            let mut saved = serde_json::to_value(&raw).unwrap();
            saved["version"] = version.into();
            assert_eq!(EditGraph::from_json(&saved.to_string()).unwrap(), raw);
        }

        // Earlier versions only had profiles of the database.
        let mut expected = jpeg;
        expected.lens.profile = Some(LensProfile {
            is_embedded: false,
            ..profile
        });
        let mut saved = serde_json::to_value(&expected).unwrap();
        saved["version"] = 14.into();
        saved.as_object_mut().unwrap().remove("start_lens").unwrap();
        let profile = saved["lens"]["profile"].as_object_mut().unwrap();
        profile.remove("is_embedded").unwrap();
        assert_eq!(EditGraph::from_json(&saved.to_string()).unwrap(), expected);
    }

    #[test]
    fn test_new_graph_has_no_edits() {
        let graph = EditGraph::new(ImageId::new());
        assert_eq!(graph.base, Adjustments::default());
        assert!(graph.layers.is_empty());
    }

    #[test]
    fn test_json_roundtrip() {
        let mut graph = EditGraph::new(ImageId::new());
        graph.geometry.turn(true);
        graph.geometry.angle = 1.5;
        graph.base.light.exposure = 0.35;
        graph.base.light.shadows = 20.0;
        graph.base.noise_reduction.color = 30.0;
        graph.base.sharpening.radius = 1.5;
        graph.base.curves.red.add([0.5, 0.6]).unwrap();

        let mut sky = Layer::exposure(-0.7);
        sky.blend_mode = BlendMode::SoftLight;
        sky.color_tag = Some(ColorTag::Blue);
        sky.mask = Some(Mask::new(vec![
            MaskComponent {
                combine: MaskCombine::Add,
                shape: MaskShape::LinearGradient {
                    start: [0.5, 0.0],
                    end: [0.5, 0.42],
                },
            },
            MaskComponent {
                combine: MaskCombine::Intersect,
                shape: MaskShape::LuminanceRange {
                    min: 0.38,
                    max: 1.0,
                    smoothness: 0.1,
                },
            },
        ]));
        graph.add_layer(Layer::group("Sky", vec![sky, Layer::exposure(0.1)]));

        let restored = EditGraph::from_json(&graph.to_json().unwrap()).unwrap();
        assert_eq!(restored, graph);
    }

    #[test]
    fn test_effects_of_plugins() {
        let mut graph = EditGraph::new(ImageId::new());
        let version_11 = graph.to_json().unwrap().replace(
            &format!("\"version\":{}", EditGraph::CURRENT_VERSION),
            "\"version\":11",
        );
        assert_eq!(EditGraph::from_json(&version_11).unwrap(), graph);

        let effect = Layer::effect(PluginEffect {
            plugin: "org.example.glow".into(),
            name: "Glow".into(),
            values: [("amount".to_string(), 0.25)].into(),
        });
        assert_eq!(effect.name, "Glow");
        graph.add_layer(Layer::group("Group", vec![effect]));
        assert_eq!(
            EditGraph::from_json(&graph.to_json().unwrap()).unwrap(),
            graph
        );
    }

    #[test]
    fn test_newer_version_is_rejected() {
        let mut graph = EditGraph::new(ImageId::new());
        graph.version = 99;
        assert!(matches!(
            EditGraph::from_json(&graph.to_json().unwrap()),
            Err(CoreError::UnsupportedEditVersion { found: 99, .. })
        ));
    }
}
