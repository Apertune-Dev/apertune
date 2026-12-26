//! Choosing the area that a layer changes: gradients, subjects, the sky, and the brush.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke, StrokeKind, vec2};
use lumenark_core::{
    Adjustments, ImageId, Layer, LayerId, Mask, MaskCombine, MaskComponent, MaskShape,
};
use lumenark_services::{add_layer, add_mask_component, set_mask_component_shape};

use crate::app::{LumenarkApp, Module};
use crate::develop::layers_panel::{shape_name, slider};
use crate::develop::mask_tools::{CanvasTool, DragLine, MIN_RADIUS};
use crate::develop::tabs::DevelopTab;
use crate::screens::map::ScreenMap;
use crate::tasks::{TaskError, TaskResult};

/// Shortest side of a box around a subject, in points.
const MIN_BOX: f32 = 8.0;

/// Feather of layers that start with a radial gradient.
const RADIAL_FEATHER: f32 = 0.5;

/// Side of the squares that show the colors of a range, in points.
const SWATCH: f32 = 18.0;

/// A subject or the sky that is searched, and where its mask belongs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubjectTarget {
    image: ImageId,
    /// `None` creates a layer.
    layer: Option<LayerId>,
}

impl LumenarkApp {
    /// Change what clicks and drags on the photo do.
    pub(crate) fn choose_tool(&mut self, tool: CanvasTool) {
        if self.session.is_none() {
            return;
        }
        if tool != CanvasTool::None && self.module != Module::Develop {
            self.set_module(Module::Develop);
        }
        self.show_before = false;
        if tool.is_crop() != self.mask_tools.tool.is_crop() {
            self.canvas.reset_view();
            if let Some(session) = &self.session {
                let geometry = session.graph().geometry;
                self.crop_tool.start(&geometry, session.photo_size());
            }
        }
        match tool {
            CanvasTool::Brush => {
                self.mask_tools.erase = false;
                self.choose_component(MaskShape::Brush { strokes: vec![] });
            }
            CanvasTool::PickLuminance => self.choose_component(MaskShape::LuminanceRange {
                min: 0.5,
                max: 1.0,
                smoothness: 0.1,
            }),
            // Nothing is selected before the user picks a color.
            CanvasTool::PickRangeColor => {
                if let Some(index) = self.existing_component(&color_range(Vec::new())) {
                    self.mask_tools.select(index);
                }
            }
            _ => {}
        }
        self.mask_tools.tool = tool;
        if tool == CanvasTool::Brush {
            // It has settings there.
            self.settings.develop_tab = DevelopTab::Mask;
        } else if tool.is_for_masks() && !self.settings.develop_tab.is_for_layers() {
            self.settings.develop_tab = DevelopTab::Light;
        }
    }

    /// The part of the selected layer's mask that has the same kind as `shape`. If there are
    /// several, the edited one is preferred.
    fn existing_component(&self, shape: &MaskShape) -> Option<usize> {
        let kind = std::mem::discriminant(shape);
        let layer = self.session.as_ref().zip(self.selection.primary());
        let layer = layer.and_then(|(session, id)| session.graph().layer(id));
        let mask = layer.and_then(|layer| layer.mask.as_ref());
        let is_same = |component: &MaskComponent| std::mem::discriminant(&component.shape) == kind;
        mask.and_then(|mask| {
            let current = mask.components.get(self.mask_tools.component);
            if current.is_some_and(is_same) {
                return Some(self.mask_tools.component);
            }
            mask.components.iter().rposition(is_same)
        })
    }

    /// Create a mask if the user starts to paint and none is selected, for example after undoing.
    pub(crate) fn prepare_brush(&mut self, ui: &egui::Ui, area: Rect) {
        let shape = MaskShape::Brush { strokes: vec![] };
        if self.existing_component(&shape) == Some(self.mask_tools.component) {
            return;
        }
        // Otherwise, the photo below would be dragged.
        let id = ui.scope_id().with("first stroke");
        let response = ui.interact(area, id, egui::Sense::click_and_drag());
        let is_started = response.contains_pointer() && ui.input(|i| i.pointer.primary_pressed());
        if !is_started {
            return;
        }
        let erase = self.mask_tools.erase;
        self.choose_component(shape);
        self.mask_tools.tool = CanvasTool::Brush;
        self.mask_tools.erase = erase;
        self.mask_tools.start_painting(ui.ctx().viewport_id());
    }

    /// Edit the part of the selected layer's mask that has the same kind as `shape`. Add
    /// `shape` if there is none.
    fn choose_component(&mut self, shape: MaskShape) {
        match self.existing_component(&shape) {
            Some(index) => self.mask_tools.select(index),
            None => {
                self.add_mask(self.selection.primary(), shape);
            }
        }
    }

    /// Select the color at a position in the edited color range, or in a new one. `is_added`
    /// keeps the other colors.
    pub(crate) fn pick_range_color(&mut self, position: [f32; 2], is_added: bool) {
        let Some(session) = &self.session else { return };
        let color = match session.range_color_at(position) {
            Ok(color) => color,
            Err(e) => {
                self.show_error("Failed to pick a range color", &e);
                return;
            }
        };
        let layer = self.selection.primary();
        let edited = layer.and_then(|id| {
            let mask = session.graph().layer(id)?.mask.as_ref()?;
            let component = mask.components.get(self.mask_tools.component)?;
            Some((id, component.shape.clone()))
        });
        if let Some((id, mut shape)) = edited
            && let MaskShape::ColorRange { colors, .. } = &mut shape
        {
            if !is_added {
                colors.clear();
            }
            colors.push(color);
            self.change_component(id, shape);
        } else {
            self.add_mask(layer, color_range(vec![color]));
        }
        // More colors can follow.
        self.mask_tools.tool = if is_added {
            CanvasTool::PickRangeColor
        } else {
            CanvasTool::None
        };
    }

    fn change_component(&mut self, layer: LayerId, shape: MaskShape) {
        let index = self.mask_tools.component;
        self.edit("Failed to change mask", |session| {
            set_mask_component_shape(session, layer, index, shape)
        });
    }

    /// Render the settings of a color range.
    pub(crate) fn ui_color_range(&mut self, ui: &mut egui::Ui, layer: LayerId, shape: &MaskShape) {
        let mut changed = shape.clone();
        let MaskShape::ColorRange {
            colors,
            tolerance,
            smoothness,
        } = &mut changed
        else {
            return;
        };
        let mut removed = None;
        ui.horizontal_wrapped(|ui| {
            let can_remove = colors.len() > 1;
            for (index, color) in colors.iter().enumerate() {
                let [r, g, b] = color.map(|value| (value * 255.0).round() as u8);
                let (rect, response) =
                    ui.allocate_exact_size(egui::Vec2::splat(SWATCH), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 3.0, Color32::from_rgb(r, g, b));
                if can_remove && response.on_hover_text("Click to remove").clicked() {
                    removed = Some(index);
                }
            }
            let is_picking = self.mask_tools.tool == CanvasTool::PickRangeColor;
            if ui
                .selectable_label(is_picking, "Pick from photo")
                .on_hover_text("Click on a color in the photo. Shift+click adds another color")
                .clicked()
            {
                self.mask_tools.tool = if is_picking {
                    CanvasTool::None
                } else {
                    CanvasTool::PickRangeColor
                };
            }
        });
        if let Some(index) = removed {
            colors.remove(index);
        }
        *tolerance = slider(ui, "Tolerance", *tolerance).unwrap_or(*tolerance);
        *smoothness = slider(ui, "Smoothness", *smoothness).unwrap_or(*smoothness);
        if changed != *shape {
            self.change_component(layer, changed);
        }
    }

    /// Add an area to the mask of a layer, or create a layer for it. Returns the layer.
    pub(crate) fn add_mask(&mut self, layer: Option<LayerId>, shape: MaskShape) -> Option<LayerId> {
        if let Some(id) = layer {
            let index = self.edit("Failed to add mask", |session| {
                add_mask_component(session, id, MaskCombine::Add, shape)?;
                let mask = session.graph().layer(id).and_then(|l| l.mask.as_ref());
                Ok(mask.map_or(0, |mask| mask.components.len().saturating_sub(1)))
            })?;
            self.mask_tools.select(index);
            return Some(id);
        }
        let name = shape_name(&shape);
        let mut layer = Layer::adjustments(name, Adjustments::default());
        let is_radial = matches!(shape, MaskShape::RadialGradient { .. });
        let mut mask = Mask::new(vec![MaskComponent {
            shape,
            combine: MaskCombine::Add,
        }]);
        if is_radial {
            // A hard edge is hardly ever wanted.
            mask.feather = RADIAL_FEATHER;
        }
        layer.mask = Some(mask);
        self.add_new_layer(layer)
    }

    /// Put a layer on top of the others and select it.
    pub(crate) fn add_new_layer(&mut self, layer: Layer) -> Option<LayerId> {
        let name = layer.name.clone();
        let id = self.edit("Failed to add layer", |session| {
            Ok(add_layer(session, layer))
        })?;
        self.select_layers(vec![id]);
        self.show_status(format!("Added layer: {name}"));
        Some(id)
    }

    /// Let the user draw a gradient, or a box around a subject.
    pub(crate) fn ui_draw_area(&mut self, ui: &mut egui::Ui, area: Rect, map: &ScreenMap) {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
        ui.set_clip_rect(area);
        let Some(line) = self.mask_tools.drag_line(&ui, area) else {
            return;
        };
        let tool = self.mask_tools.tool;
        if tool == CanvasTool::DrawSubject {
            let marked = Rect::from_two_pos(line.from, line.to);
            let stroke = Stroke::new(1.5_f32, Color32::WHITE);
            let shade = Color32::from_white_alpha(25);
            ui.painter()
                .rect(marked, 0.0, shade, stroke, StrokeKind::Outside);
            if line.is_finished && marked.size().min_elem() >= MIN_BOX {
                self.mask_tools.tool = CanvasTool::None;
                self.search_subject(ui.ctx(), marked, map);
            }
            return;
        }

        let shape = gradient(tool, &line, map);
        if self.mask_tools.is_drawing {
            let index = self.mask_tools.component;
            if let Some(id) = self.selection.primary() {
                self.edit("Failed to change mask", |session| {
                    set_mask_component_shape(session, id, index, shape)
                });
            }
        } else {
            // Selecting the new area also chooses another tool.
            self.add_mask(self.selection.primary(), shape);
            self.mask_tools.continue_drawing(tool, &line);
        }
        if line.is_finished {
            self.mask_tools.select(self.mask_tools.component);
        }
        // The photo was drawn before the change.
        ui.ctx().request_repaint();
    }

    /// Find the subject in a box on the screen in the background.
    fn search_subject(&mut self, ctx: &egui::Context, marked: Rect, map: &ScreenMap) {
        let Some(session) = &self.session else { return };
        // The photo can be rotated below the box.
        let corners = [
            marked.min,
            marked.right_top(),
            marked.max,
            marked.left_bottom(),
        ];
        let corners = corners.map(|corner| map.to_photo(corner));
        let limit = |start: f32, choose: fn(f32, f32) -> f32| {
            [0, 1].map(|axis| {
                let values = corners.iter().map(|corner| corner[axis].clamp(0.0, 1.0));
                values.fold(start, choose)
            })
        };
        let search = session.subject_search([limit(1.0, f32::min), limit(0.0, f32::max)]);
        let target = SubjectTarget {
            image: session.image_ref().id,
            layer: self.selection.primary(),
        };
        self.show_status("Looking for the subject…");
        self.tasks.run(
            ctx,
            move || search.run(),
            move |result| TaskResult::Subject { target, result },
        );
    }

    /// Use the subject that was found, unless the user opened another photo.
    pub(crate) fn finish_subject(
        &mut self,
        target: SubjectTarget,
        result: Result<MaskShape, TaskError>,
    ) {
        let Some(session) = &self.session else { return };
        let is_gone = |id| session.graph().layer(id).is_none();
        if session.image_ref().id != target.image || target.layer.is_some_and(is_gone) {
            return;
        }
        match result {
            Ok(shape) => {
                if let Some(layer) = self.add_mask(target.layer, shape) {
                    if self.selection.primary() != Some(layer) {
                        self.select_layers(vec![layer]);
                    }
                    self.show_status("Subject selected. Improve it with more boxes or the brush");
                }
            }
            Err(e) => self.show_error("Nothing selected", e.as_ref()),
        }
    }

    /// Find the sky in the background, for the mask of the selected layer or a new one.
    pub(crate) fn select_sky(&mut self, ctx: &egui::Context) {
        if self.module != Module::Develop {
            self.set_module(Module::Develop);
        }
        self.show_before = false;
        let Some(session) = &self.session else { return };
        let target = SubjectTarget {
            image: session.image_ref().id,
            layer: self.selection.primary(),
        };
        // One click is enough, even if it takes a moment.
        if self.sky_search == Some(target) {
            return;
        }
        self.sky_search = Some(target);
        let search = session.sky_search();
        self.show_status("Looking for the sky…");
        self.tasks.run(
            ctx,
            move || search.run(),
            move |result| TaskResult::Sky { target, result },
        );
    }

    /// Use the sky that was found, unless the user opened another photo.
    pub(crate) fn finish_sky(
        &mut self,
        target: SubjectTarget,
        result: Result<MaskShape, TaskError>,
    ) {
        if self.sky_search == Some(target) {
            self.sky_search = None;
        }
        let Some(session) = &self.session else { return };
        let layer = target.layer.map(|id| (id, session.graph().layer(id)));
        if session.image_ref().id != target.image || matches!(layer, Some((_, None))) {
            return;
        }
        let shape = match result {
            Ok(shape) => shape,
            Err(e) => {
                self.show_error("Nothing selected", e.as_ref());
                return;
            }
        };
        // Selecting the same sky twice has no use, but it can have changed with the lens.
        let known = layer.and_then(|(id, layer)| {
            let mut components = layer?.mask.as_ref()?.components.iter();
            let index = components.position(|c| matches!(c.shape, MaskShape::Sky { .. }))?;
            Some((id, index))
        });
        let selected = match known {
            Some((id, index)) => {
                self.mask_tools.select(index);
                self.edit("Failed to change mask", |session| {
                    set_mask_component_shape(session, id, index, shape)
                })
                .map(|()| id)
            }
            None => self.add_mask(target.layer, shape),
        };
        if let Some(layer) = selected {
            if self.selection.primary() != Some(layer) {
                self.select_layers(vec![layer]);
            }
            self.show_status("Sky selected. Improve it with the brush");
        }
    }

    /// Tell what the tool does, in a corner of the photo.
    pub(crate) fn ui_canvas_note(&self, ui: &egui::Ui, area: Rect) {
        let note = if self.show_before {
            "Before"
        } else {
            match self.mask_tools.tool {
                CanvasTool::None | CanvasTool::Crop => return,
                CanvasTool::Guides => {
                    "Draw lines along edges that should be vertical or horizontal"
                }
                CanvasTool::Repair => "Click on a spot, or paint over it",
                CanvasTool::Brush => "Paint. Alt erases",
                CanvasTool::DrawLinear => "Drag from the full effect to where it ends",
                CanvasTool::DrawRadial => "Drag from the center to the edge",
                CanvasTool::PickLuminance => "Click on the brightness to select",
                CanvasTool::PickRangeColor => {
                    "Click on the color to select. Shift+click adds another color"
                }
                CanvasTool::DrawSubject => "Drag a box around the whole subject",
                CanvasTool::PickMixerColor => "Click on the color to change",
                CanvasTool::PickGrey => "Click on something that should be gray",
            }
        };
        let painter = ui.painter_at(area);
        let font = FontId::proportional(13.0);
        let text = painter.layout_no_wrap(note.into(), font, Color32::WHITE);
        let corner = area.left_bottom() + vec2(10.0, -10.0);
        let place = Align2::LEFT_BOTTOM.anchor_size(corner, text.size() + vec2(16.0, 10.0));
        painter.rect_filled(place, 4.0, Color32::from_black_alpha(190));
        painter.galley(place.min + vec2(8.0, 5.0), text, Color32::WHITE);
    }
}

/// A range with the settings that it starts with.
fn color_range(colors: Vec<[f32; 3]>) -> MaskShape {
    MaskShape::ColorRange {
        colors,
        tolerance: 0.2,
        smoothness: 0.2,
    }
}

/// The gradient for a line drawn on the photo.
fn gradient(tool: CanvasTool, line: &DragLine, map: &ScreenMap) -> MaskShape {
    let [start, end] = [line.from, line.to].map(|position| map.to_photo(position));
    if tool == CanvasTool::DrawRadial {
        let radius = map.radius_between(start, end);
        MaskShape::RadialGradient {
            center: start,
            radius: radius.map(|side| side.max(MIN_RADIUS)),
            rotation_degrees: 0.0,
        }
    } else {
        MaskShape::LinearGradient { start, end }
    }
}
