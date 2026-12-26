//! Layers that are saved to use them again in other photos.
//!
//! A template has the masks as the user saw them, so a gradient over the sky is at the top of
//! every photo, however it was turned. Subjects are not saved. They are searched for again in
//! each photo, which takes a while, so that part can run on another thread. Only adding the
//! result needs the session or the catalog.

use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lumenark_catalog::{Catalog, HistorySave};
use lumenark_core::{
    EditGraph, Geometry, ImageId, Layer, LayerId, LayerType, MaskImage, MaskShape, PersonPart,
};
use lumenark_image::{Photo, Renderer, decode_image};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::develop::history::History;
use crate::develop::mask_moves::for_each_mask;
use crate::develop::people::{FoundPeople, PeopleSearch};
use crate::develop::session::{ImageSession, SubjectSearch};
use crate::develop::sky::SkySearch;
use crate::develop::validation::validate_template_edit_graph;
use crate::error::ServiceError;
use crate::preset_store::{Preset, PresetStore};

/// Extension of files used to share layer templates.
pub const LAYER_TEMPLATE_EXTENSION: &str = "lumtemplate";
const FORMAT: &str = "lumenark-layer-templates";
const VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EXPANDED_MASK_BYTES: usize = 64 * 1024 * 1024;
const MAX_MASK_SIDE: u64 = 4096;

/// Named layers with their masks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerTemplate {
    /// Unique among templates.
    pub name: String,
    /// Width and height of the turned photo that it was made with.
    size: [f32; 2],
    layer_count: usize,
    /// An edit graph with only the layers, so that templates of older versions are upgraded in
    /// the same way as edits. It is read when it is needed. One that this version cannot
    /// read does not affect the others.
    edits: serde_json::Value,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerTemplateFile {
    format: String,
    version: u32,
    templates: Vec<LayerTemplate>,
}

/// Validated templates and what the frontend should report after importing them.
#[derive(Debug)]
pub struct TemplateImportReport {
    pub templates: Vec<LayerTemplate>,
    /// How many names were changed to avoid replacing another template.
    pub renamed: usize,
    /// Whether painted or subject masks need the existing review markers on application.
    pub needs_mask_check: bool,
}

impl LayerTemplate {
    /// Save the given layers, or all if there are none. `None` if the photo has no layers.
    pub fn from_session(
        name: String,
        session: &ImageSession,
        ids: &[LayerId],
    ) -> Result<Option<Self>, ServiceError> {
        let graph = session.graph();
        let mut layers = if ids.is_empty() {
            graph.layers.clone()
        } else {
            let ids = graph.outermost(ids);
            ids.iter()
                .filter_map(|id| graph.layer(*id).cloned())
                .collect()
        };
        if layers.is_empty() {
            return Ok(None);
        }
        let photo = session.photo_size();
        let size = graph.geometry.turned_size(photo);
        let map = MaskMap::to_shown(&graph.geometry, photo);
        for_each_mask(&mut layers, &mut |mask| {
            for component in &mut mask.components {
                map.apply(&mut component.shape);
                if let MaskShape::Subject { image, .. }
                | MaskShape::People { image, .. }
                | MaskShape::Sky { image } = &mut component.shape
                    && let Some(nothing) = no_subject()
                {
                    *image = nothing;
                }
            }
        });
        let mut graph = EditGraph::new(ImageId::new());
        graph.layers = layers;
        let edits = graph.to_json().map_err(ServiceError::Template)?;
        Ok(Some(Self {
            name,
            size,
            layer_count: count_layers(&graph.layers),
            edits: serde_json::from_str(&edits).map_err(|e| ServiceError::Template(e.into()))?,
        }))
    }

    /// How many layers there are, with those in groups.
    pub fn layer_count(&self) -> usize {
        self.layer_count
    }

    fn layers(&self) -> Result<Vec<Layer>, ServiceError> {
        let graph = EditGraph::from_json(&self.edits.to_string());
        Ok(graph.map_err(ServiceError::Template)?.layers)
    }

    /// Validate a template before a file is written or imported. Returns whether
    /// applying it needs the existing painted/subject review markers.
    fn validate_for_file(
        &self,
        index: usize,
        expanded_mask_bytes: &mut usize,
    ) -> Result<bool, ServiceError> {
        let problem =
            |message: String| file_error(format!("template {index} {:?}: {message}", self.name));
        if self.name.trim().is_empty() || self.name.trim() != self.name.as_str() {
            return Err(problem(
                "the name is empty or has surrounding whitespace".into(),
            ));
        }
        if self
            .size
            .iter()
            .any(|side| !side.is_finite() || *side <= 0.0)
        {
            return Err(problem(
                "the source size must be finite and positive".into(),
            ));
        }
        if let Err(message) = validate_mask_images(&self.edits, expanded_mask_bytes) {
            return Err(problem(message));
        }
        let graph = EditGraph::from_json(&self.edits.to_string())
            .map_err(|error| problem(error.to_string()))?;
        let empty = EditGraph::new(graph.image_id);
        let is_layers_only = graph.version == empty.version
            && graph.repairs == empty.repairs
            && graph.lens == empty.lens
            && graph.geometry == empty.geometry
            && graph.base == empty.base
            && graph.profile == empty.profile
            && graph.look == empty.look
            && graph.start == empty.start
            && graph.start_lens == empty.start_lens;
        if !is_layers_only {
            return Err(problem(
                "the edit graph contains settings outside the layer stack".into(),
            ));
        }
        if graph.layers.is_empty() {
            return Err(problem("the template contains no layers".into()));
        }
        if count_layers(&graph.layers) != self.layer_count {
            return Err(problem(
                "the layer count does not match its edit graph".into(),
            ));
        }
        validate_template_edit_graph(&graph).map_err(|error| problem(error.to_string()))?;
        Ok(needs_mask_check(&graph.layers))
    }

    /// The layers with masks for another photo. Subjects are still missing.
    fn placed(&self, geometry: &Geometry, photo: [u32; 2]) -> Result<Vec<Layer>, ServiceError> {
        let mut layers = self.layers()?;
        let map = MaskMap::to_photo(self.size, geometry, photo);
        for layer in &mut layers {
            layer.renew_ids();
        }
        for_each_mask(&mut layers, &mut |mask| {
            for component in &mut mask.components {
                map.apply(&mut component.shape);
            }
        });
        Ok(layers)
    }
}

impl Preset for LayerTemplate {
    fn name(&self) -> &str {
        &self.name
    }

    fn set_name(&mut self, name: String) {
        self.name = name;
    }
}

/// Write one or many templates to a shared file, replacing the destination only
/// after the complete new file has been written.
pub fn export_templates(path: &Path, templates: &[LayerTemplate]) -> Result<(), ServiceError> {
    export_templates_with_limit(path, templates, MAX_FILE_BYTES)
}

fn export_templates_with_limit(
    path: &Path,
    templates: &[LayerTemplate],
    limit: u64,
) -> Result<(), ServiceError> {
    if templates.is_empty() {
        return Err(file_error("there are no templates to export"));
    }
    let mut expanded_mask_bytes = 0;
    for (index, template) in templates.iter().enumerate() {
        template.validate_for_file(index, &mut expanded_mask_bytes)?;
    }
    let file = LayerTemplateFile {
        format: FORMAT.into(),
        version: VERSION,
        templates: templates.to_vec(),
    };
    let content =
        serde_json::to_vec_pretty(&file).map_err(|error| file_error(error.to_string()))?;
    ensure_size(content.len() as u64, limit)?;
    write_atomic(path, &content)?;
    Ok(())
}

/// Read and validate a complete shared file. Names are planned against `store`,
/// but the store itself is changed only by the caller after this returns successfully.
pub fn import_templates(
    path: &Path,
    store: &PresetStore<LayerTemplate>,
) -> Result<TemplateImportReport, ServiceError> {
    let content = read_bounded(path)?;
    let value: serde_json::Value =
        serde_json::from_slice(&content).map_err(|error| file_error(error.to_string()))?;
    validate_exchange_value(&value)?;
    let file: LayerTemplateFile =
        serde_json::from_value(value).map_err(|error| file_error(error.to_string()))?;

    let mut names: HashSet<String> = store
        .presets()
        .iter()
        .map(|template| template.name.clone())
        .collect();
    let mut next_suffix = HashMap::new();
    let mut report = TemplateImportReport {
        templates: Vec::with_capacity(file.templates.len()),
        renamed: 0,
        needs_mask_check: false,
    };
    let mut expanded_mask_bytes = 0;
    for (index, mut template) in file.templates.into_iter().enumerate() {
        report.needs_mask_check |= template.validate_for_file(index, &mut expanded_mask_bytes)?;
        let original = template.name.clone();
        let (name, renamed) = free_template_name(&mut names, &mut next_suffix, &original);
        template.name = name;
        if renamed {
            report.renamed += 1;
        }
        report.templates.push(template);
    }
    Ok(report)
}

fn free_template_name(
    names: &mut HashSet<String>,
    next_suffix: &mut HashMap<String, u64>,
    original: &str,
) -> (String, bool) {
    if names.insert(original.to_string()) {
        return (original.to_string(), false);
    }
    let suffix = next_suffix.entry(original.to_string()).or_insert(2);
    loop {
        let number = *suffix;
        let candidate = format!("{original} {number}");
        *suffix += 1;
        if names.insert(candidate.clone()) {
            return (candidate, true);
        }
    }
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, ServiceError> {
    read_bounded_with_limit(path, MAX_FILE_BYTES)
}

fn read_bounded_with_limit(path: &Path, limit: u64) -> Result<Vec<u8>, ServiceError> {
    let file = std::fs::File::open(path)?;
    let mut content = Vec::new();
    file.take(limit + 1).read_to_end(&mut content)?;
    ensure_size(content.len() as u64, limit)?;
    Ok(content)
}

fn ensure_size(size: u64, limit: u64) -> Result<(), ServiceError> {
    if size > limit {
        return Err(std::io::Error::from(ErrorKind::FileTooLarge).into());
    }
    Ok(())
}

fn write_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let folder = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(folder)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(content)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn validate_exchange_value(value: &serde_json::Value) -> Result<(), ServiceError> {
    let object = value
        .as_object()
        .ok_or_else(|| file_error("the file is not a JSON object"))?;
    let format = object
        .get("format")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| file_error("the file has no valid format"))?;
    if format != FORMAT {
        return Err(file_error("it is another kind of file"));
    }
    let version = object
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| file_error("the file has no valid version"))?;
    if version != u64::from(VERSION) {
        return Err(file_error(format!(
            "unsupported layer-template file version {version}; expected {VERSION}"
        )));
    }
    let templates = object
        .get("templates")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| file_error("the file has no template array"))?;
    if templates.is_empty() {
        return Err(file_error("the file contains no templates"));
    }
    for (index, template) in templates.iter().enumerate() {
        let object = template
            .as_object()
            .ok_or_else(|| file_error(format!("template {index} is not a JSON object")))?;
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        if keys.as_slice() != ["edits", "layer_count", "name", "size"] {
            return Err(file_error(format!(
                "template {index} has unknown or missing fields"
            )));
        }
    }
    Ok(())
}

fn file_error(message: impl Into<String>) -> ServiceError {
    ServiceError::TemplateFile(message.into())
}

/// Takes the place of a subject until it is searched for.
fn no_subject() -> Option<Arc<MaskImage>> {
    MaskImage::new(1, 1, vec![0]).map(Arc::new)
}

fn count_layers(layers: &[Layer]) -> usize {
    let count = |layer: &Layer| 1 + count_layers(layer.children());
    layers.iter().map(count).sum()
}

/// Check compressed subject masks before `EditGraph::from_json` expands them.
fn validate_mask_images(
    value: &serde_json::Value,
    expanded_mask_bytes: &mut usize,
) -> Result<(), String> {
    match value {
        serde_json::Value::Object(object) => {
            let kind = object.get("type").and_then(serde_json::Value::as_str);
            if matches!(kind, Some("subject" | "people")) {
                let image = object
                    .get("image")
                    .ok_or_else(|| "a subject mask has no image".to_string())?;
                validate_mask_image(image, expanded_mask_bytes)?;
            }
            for nested in object.values() {
                validate_mask_images(nested, expanded_mask_bytes)?;
            }
        }
        serde_json::Value::Array(values) => {
            for nested in values {
                validate_mask_images(nested, expanded_mask_bytes)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_mask_image(
    value: &serde_json::Value,
    expanded_mask_bytes: &mut usize,
) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "a subject mask image is not an object".to_string())?;
    let width = mask_u64(object, "width")?;
    let height = mask_u64(object, "height")?;
    if width == 0 || height == 0 || width > MAX_MASK_SIDE || height > MAX_MASK_SIDE {
        return Err(format!("invalid subject mask dimensions {width}×{height}"));
    }
    let runs = object
        .get("runs")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "a subject mask has no valid runs".to_string())?;
    if runs.len() % 2 != 0 {
        return Err("a subject mask has an incomplete run".into());
    }
    let mut expanded = 0_u64;
    for pair in runs.chunks(2) {
        pair[0]
            .as_u64()
            .filter(|value| *value <= u64::from(u8::MAX))
            .ok_or_else(|| "a subject mask has an invalid value".to_string())?;
        let count = pair[1]
            .as_u64()
            .ok_or_else(|| "a subject mask has an invalid run length".to_string())?;
        expanded = expanded
            .checked_add(count)
            .ok_or_else(|| "a subject mask is too large".to_string())?;
    }
    let expected = width
        .checked_mul(height)
        .ok_or_else(|| "a subject mask is too large".to_string())?;
    if expanded != expected {
        return Err("a subject mask's runs do not match its dimensions".into());
    }
    *expanded_mask_bytes = expanded_mask_bytes
        .checked_add(expanded as usize)
        .ok_or_else(|| "the expanded masks are too large".to_string())?;
    if *expanded_mask_bytes > MAX_EXPANDED_MASK_BYTES {
        return Err("the expanded subject masks exceed 64 MiB".into());
    }
    Ok(())
}

fn mask_u64(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> Result<u64, String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| format!("a subject mask has no valid {key}"))
}

fn is_found(shape: &MaskShape) -> bool {
    matches!(
        shape,
        MaskShape::Subject { .. } | MaskShape::People { .. } | MaskShape::Sky { .. }
    )
}

fn has_subject(layers: &[Layer]) -> bool {
    layers.iter().any(|layer| {
        let mut shapes = layer.mask.iter().flat_map(|mask| &mask.components);
        shapes.any(|component| is_found(&component.shape)) || has_subject(layer.children())
    })
}

fn needs_mask_check(layers: &[Layer]) -> bool {
    layers.iter().any(|layer| {
        let mut shapes = layer.mask.iter().flat_map(|mask| &mask.components);
        shapes.any(|component| {
            matches!(component.shape, MaskShape::Brush { .. }) || is_found(&component.shape)
        }) || needs_mask_check(layer.children())
    })
}

/// Moves masks between a photo and how it is shown after turning and flipping it.
///
/// Positions are fractions, so they stay at the same part of the photo. Sizes keep their
/// proportions, so that a circle is still a circle in a photo of another shape.
struct MaskMap {
    /// Width and height that sizes are fractions of, before and after.
    from: [f32; 2],
    to: [f32; 2],
    /// How much larger things get, in pixels.
    scale: f32,
    is_flipped: bool,
    quarter_turns: u8,
    /// Whether to flip after turning instead of before.
    is_reversed: bool,
}

impl MaskMap {
    fn to_shown(geometry: &Geometry, photo: [u32; 2]) -> Self {
        Self {
            from: photo.map(|side| side as f32),
            to: geometry.turned_size(photo),
            scale: 1.0,
            is_flipped: geometry.flipped,
            quarter_turns: geometry.quarter_turns % 4,
            is_reversed: false,
        }
    }

    fn to_photo(from: [f32; 2], geometry: &Geometry, photo: [u32; 2]) -> Self {
        let to = photo.map(|side| side as f32);
        Self {
            from,
            to,
            scale: ((to[0] * to[1]) / (from[0] * from[1]).max(1.0)).sqrt(),
            is_flipped: geometry.flipped,
            quarter_turns: (4 - geometry.quarter_turns % 4) % 4,
            is_reversed: true,
        }
    }

    fn point(&self, [mut x, mut y]: [f32; 2]) -> [f32; 2] {
        if self.is_flipped && !self.is_reversed {
            x = 1.0 - x;
        }
        for _ in 0..self.quarter_turns {
            [x, y] = [1.0 - y, x];
        }
        if self.is_flipped && self.is_reversed {
            x = 1.0 - x;
        }
        [x, y]
    }

    fn rotation(&self, degrees: f32) -> f32 {
        let turned = 90.0 * f32::from(self.quarter_turns);
        let degrees = match (self.is_flipped, self.is_reversed) {
            (false, _) => degrees + turned,
            (true, false) => turned - degrees,
            (true, true) => -(degrees + turned),
        };
        // An ellipse looks the same after half a turn.
        if (-90.0..=90.0).contains(&degrees) {
            degrees
        } else {
            (degrees + 90.0).rem_euclid(180.0) - 90.0
        }
    }

    fn length(&self, fraction: f32, axis: usize) -> f32 {
        fraction * self.scale * self.from[axis] / self.to[axis]
    }

    fn apply(&self, shape: &mut MaskShape) {
        match shape {
            MaskShape::LinearGradient { start, end } => {
                *start = self.point(*start);
                *end = self.point(*end);
            }
            MaskShape::RadialGradient {
                center,
                radius,
                rotation_degrees,
            } => {
                *center = self.point(*center);
                *radius = [0, 1].map(|axis| self.length(radius[axis], axis));
                *rotation_degrees = self.rotation(*rotation_degrees);
            }
            MaskShape::Brush { strokes } => {
                for stroke in strokes {
                    for point in &mut stroke.points {
                        *point = self.point(*point);
                    }
                    stroke.radius = self.length(stroke.radius, 0);
                }
            }
            MaskShape::Subject { area, .. } => {
                let [a, b] = area.map(|corner| self.point(corner));
                *area = [
                    [a[0].min(b[0]), a[1].min(b[1])],
                    [a[0].max(b[0]), a[1].max(b[1])],
                ];
            }
            MaskShape::People { people, .. } => {
                for face in people {
                    *face = self.point(*face);
                }
            }
            MaskShape::LuminanceRange { .. }
            | MaskShape::ColorRange { .. }
            | MaskShape::Sky { .. }
            | MaskShape::AiSubject { .. }
            | MaskShape::AiSky { .. } => {}
        }
    }
}

/// Why the user should look at a mask that came from a template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskDoubt {
    /// It was painted by hand for another photo.
    Painted,
    /// The subject was searched for at the same place, or people and the sky in the whole photo.
    FoundSubject,
    /// There is no subject at that place, or no such people or sky. The layer is hidden, because it would change
    /// the wrong part of the photo.
    MissingSubject,
}

/// Layers for one photo that are not part of its edits yet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlacedLayers {
    layers: Vec<Layer>,
    pub doubts: Vec<(LayerId, MaskDoubt)>,
}

/// Fits a template to the open photo, which can run on another thread.
pub struct TemplateSearch {
    photo: Arc<Photo>,
    graph: EditGraph,
    layers: Vec<Layer>,
}

impl TemplateSearch {
    /// This is slow if the template has subjects, people, or the sky.
    pub fn run(self) -> Result<PlacedLayers, ServiceError> {
        find_masks(self.layers, Some(&self.photo), &self.graph)
    }
}

impl ImageSession {
    /// Prepare to use a template in this photo.
    pub fn template_search(
        &self,
        template: &LayerTemplate,
    ) -> Result<TemplateSearch, ServiceError> {
        Ok(TemplateSearch {
            layers: template.placed(&self.graph.geometry, self.photo_size())?,
            photo: Arc::clone(&self.photo),
            graph: self.graph.clone(),
        })
    }
}

/// Search for the subjects, and find out what the user should check.
fn find_masks(
    mut layers: Vec<Layer>,
    photo: Option<&Arc<Photo>>,
    graph: &EditGraph,
) -> Result<PlacedLayers, ServiceError> {
    let mut finder = SubjectFinder {
        photo,
        graph,
        found: Vec::new(),
        people: None,
        sky: None,
        doubts: Vec::new(),
    };
    finder.visit(&mut layers)?;
    let doubts = finder.doubts;
    Ok(PlacedLayers { layers, doubts })
}

struct SubjectFinder<'a> {
    photo: Option<&'a Arc<Photo>>,
    graph: &'a EditGraph,
    /// Several layers often have the same subject.
    found: Vec<([[f32; 2]; 2], Option<MaskShape>)>,
    people: Option<FoundPeople>,
    /// The inner one is `None` if the photo has no sky.
    sky: Option<Option<MaskShape>>,
    doubts: Vec<(LayerId, MaskDoubt)>,
}

impl SubjectFinder<'_> {
    fn visit(&mut self, layers: &mut [Layer]) -> Result<(), ServiceError> {
        for layer in layers {
            let mut doubt = None;
            if let Some(mask) = &mut layer.mask {
                let mut failure = None;
                mask.components.retain_mut(|component| {
                    let found = match &component.shape {
                        MaskShape::Brush { .. } => {
                            doubt.get_or_insert(MaskDoubt::Painted);
                            return true;
                        }
                        MaskShape::Subject { area, .. } => self.subject(*area),
                        MaskShape::People { parts, people, .. } => {
                            self.people(parts.clone(), people.clone())
                        }
                        MaskShape::Sky { .. } => self.sky(),
                        _ => return true,
                    };
                    match found {
                        Ok(Some(shape)) => {
                            component.shape = shape;
                            if doubt != Some(MaskDoubt::MissingSubject) {
                                doubt = Some(MaskDoubt::FoundSubject);
                            }
                            true
                        }
                        Ok(None) => {
                            doubt = Some(MaskDoubt::MissingSubject);
                            false
                        }
                        Err(e) => {
                            failure = Some(e);
                            false
                        }
                    }
                });
                if let Some(e) = failure {
                    return Err(e);
                }
            }
            if doubt == Some(MaskDoubt::MissingSubject) {
                layer.enabled = false;
            }
            self.doubts.extend(doubt.map(|doubt| (layer.id, doubt)));
            if let LayerType::Group { layers } = &mut layer.layer_type {
                self.visit(layers)?;
            }
        }
        Ok(())
    }

    fn people(
        &mut self,
        parts: Vec<PersonPart>,
        people: Vec<[f32; 2]>,
    ) -> Result<Option<MaskShape>, ServiceError> {
        let Some(photo) = self.photo else {
            return Ok(None);
        };
        let found = match self.people.take() {
            Some(found) => found,
            None => PeopleSearch::new(Arc::clone(photo), self.graph).run()?,
        };
        let shape = self.people.insert(found).mask(parts, people);
        match shape {
            Ok(shape) => Ok(Some(shape)),
            Err(ServiceError::NoPeople) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn sky(&mut self) -> Result<Option<MaskShape>, ServiceError> {
        if let Some(shape) = &self.sky {
            return Ok(shape.clone());
        }
        let shape = match self.photo {
            Some(photo) => match SkySearch::new(Arc::clone(photo), self.graph).run() {
                Ok(shape) => Some(shape),
                Err(ServiceError::NoSky) => None,
                Err(e) => return Err(e),
            },
            None => None,
        };
        Ok(self.sky.insert(shape).clone())
    }

    fn subject(&mut self, area: [[f32; 2]; 2]) -> Result<Option<MaskShape>, ServiceError> {
        if let Some((_, shape)) = self.found.iter().find(|(known, _)| *known == area) {
            return Ok(shape.clone());
        }
        let shape = match self.photo {
            Some(photo) => {
                let search = SubjectSearch::new(Arc::clone(photo), area, self.graph);
                match search.run() {
                    Ok(shape) => Some(shape),
                    Err(ServiceError::NoSubject) => None,
                    Err(e) => return Err(e),
                }
            }
            None => None,
        };
        self.found.push((area, shape.clone()));
        Ok(shape)
    }
}

/// Add the layers above the others. Returns their IDs, without those inside groups.
pub fn add_placed_layers(session: &mut ImageSession, placed: PlacedLayers) -> Vec<LayerId> {
    let ids = placed.layers.iter().map(|layer| layer.id).collect();
    session.graph.layers.extend(placed.layers);
    ids
}

/// Fits a template to photos that are not open.
pub struct TemplateJob {
    template: LayerTemplate,
    photos: Vec<(ImageId, PathBuf, EditGraph, [u32; 2])>,
}

#[derive(Default)]
pub struct TemplateReport {
    pub photos: Vec<(ImageId, PlacedLayers)>,
    /// How many photos could not be read or changed.
    pub failed: usize,
}

impl TemplateJob {
    /// Read what is known about the photos.
    pub fn new(
        catalog: &Catalog,
        template: LayerTemplate,
        ids: &[ImageId],
    ) -> Result<Self, ServiceError> {
        // Fails now instead of once for every photo.
        template.layers()?;
        let photo = |id: &ImageId| {
            let (image, graph) = catalog.get_image(*id)?;
            Ok((*id, image.path, graph, [image.width, image.height]))
        };
        Ok(Self {
            template,
            photos: ids.iter().map(photo).collect::<Result<_, ServiceError>>()?,
        })
    }

    /// This is slow if the template has subjects, because every photo is read then.
    pub fn run(self) -> TemplateReport {
        let mut report = TemplateReport::default();
        for (id, path, graph, size) in self.photos {
            match fit(&self.template, &path, &graph, size) {
                Ok(placed) => report.photos.push((id, placed)),
                Err(e) => {
                    warn!(error = %e, path = %path.display(), "Cannot use template for photo");
                    report.failed += 1;
                }
            }
        }
        report
    }
}

fn fit(
    template: &LayerTemplate,
    path: &std::path::Path,
    graph: &EditGraph,
    size: [u32; 2],
) -> Result<PlacedLayers, ServiceError> {
    let layers = template.placed(&graph.geometry, size)?;
    if !has_subject(&layers) {
        return find_masks(layers, None, graph);
    }
    let decoded = decode_image(path)?;
    let photo = Arc::new(Renderer::cpu().prepare(decoded.image, decoded.look));
    find_masks(layers, Some(&photo), graph)
}

/// Add layers to a photo that is not open, as a step of its history.
pub fn finish_template(
    catalog: &Catalog,
    id: ImageId,
    placed: PlacedLayers,
) -> Result<(), ServiceError> {
    let (_, mut graph) = catalog.get_image(id)?;
    let mut history = History::load_from(catalog, id, &graph)?;
    graph.layers.extend(placed.layers);
    history.finish_step(&graph);
    let (new_entries, renamed) = history.pending_save();
    catalog.save_history(
        id,
        &HistorySave {
            graph: &graph,
            position: history.current_position(),
            new_entries: &new_entries,
            renamed: &renamed,
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
