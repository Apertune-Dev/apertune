//! The Layers panel, and the settings of the selected layer and its mask.

use std::collections::HashSet;

use eframe::egui::{self, Color32};
use lumenark_core::{
    Adjustments, BlendMode, ColorTag, Layer, LayerId, LayerType, Mask, MaskCombine, MaskShape,
};
use lumenark_services::{
    ImageSession, ServiceError, clear_brush_strokes, duplicate_layer, group_layers, move_layer_to,
    remove_layer, remove_mask_component, rename_layer, reorder_layer, set_layer_adjustments,
    set_layer_blend_mode, set_layer_color_tag, set_layer_enabled, set_layer_opacity,
    set_mask_component_combine, set_mask_component_shape, set_mask_density,
    set_mask_edge_smoothness, set_mask_feather, set_mask_inverted, ungroup_layers,
};

use crate::app::LumenarkApp;
use crate::develop::mask_tools::{BrushSettings, CanvasTool};
use crate::develop::people_tool::parts_name;
use crate::develop::tabs::DevelopTab;
use crate::shortcuts::ShortcutAction;

const BLEND_MODES: [BlendMode; 13] = [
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
];

/// Tools that choose the area of a layer.
const AREA_TOOLS: [(CanvasTool, &str); 6] = [
    (CanvasTool::Brush, "Brush"),
    (CanvasTool::DrawLinear, "Linear gradient"),
    (CanvasTool::DrawRadial, "Radial gradient"),
    (CanvasTool::PickLuminance, "Brightness range"),
    (CanvasTool::PickRangeColor, "Color range"),
    (CanvasTool::DrawSubject, "Subject"),
];

/// Space for the name of a layer, and for each value behind it.
const MIN_NAME_WIDTH: f32 = 80.0;
const VALUE_WIDTH: f32 = 60.0;

const COLOR_TAGS: [Option<ColorTag>; 7] = [
    None,
    Some(ColorTag::Red),
    Some(ColorTag::Orange),
    Some(ColorTag::Green),
    Some(ColorTag::Blue),
    Some(ColorTag::Purple),
    Some(ColorTag::Gray),
];

/// Selection and name editing in the layer stack.
#[derive(Default)]
pub struct LayerSelection {
    /// Selected layers in the order they were clicked. The settings of the last
    /// one are shown.
    layers: Vec<LayerId>,
    /// Groups whose content is hidden in the panel.
    collapsed: HashSet<LayerId>,
    renaming: Option<Renaming>,
}

struct Renaming {
    layer: LayerId,
    name: String,
    /// Whether the text field got the keyboard focus already.
    has_focus: bool,
}

impl LayerSelection {
    /// The layer whose settings are shown.
    pub fn primary(&self) -> Option<LayerId> {
        self.layers.last().copied()
    }

    /// Forget layers that do not exist any more, for example after an undo.
    pub fn retain_existing(&mut self, session: &ImageSession) {
        let exists = |id: LayerId| session.graph().layer(id).is_some();
        self.layers.retain(|id| exists(*id));
        self.collapsed.retain(|id| exists(*id));
        self.renaming.take_if(|renaming| !exists(renaming.layer));
    }

    pub(crate) fn contains(&self, id: LayerId) -> bool {
        self.layers.contains(&id)
    }

    /// The visible layers from top to bottom, as shown in the panel.
    pub(crate) fn shown_order(&self, layers: &[Layer]) -> Vec<LayerId> {
        shown_order(layers, &self.collapsed)
    }

    /// Select by click. Ctrl adds or removes one layer, Shift selects all layers
    /// up to the clicked one. `visible` lists all layers in their shown order.
    pub(crate) fn click(&mut self, id: LayerId, ctrl: bool, shift: bool, visible: &[LayerId]) {
        let index_of = |id| visible.iter().position(|other| *other == id);
        if ctrl {
            let count = self.layers.len();
            self.layers.retain(|other| *other != id);
            if self.layers.len() == count {
                self.layers.push(id);
            }
        } else if shift
            && let Some(from) = self.primary().and_then(index_of)
            && let Some(to) = index_of(id)
        {
            self.layers = visible[from.min(to)..=from.max(to)].to_vec();
            // Keep the clicked layer last.
            self.layers.retain(|other| *other != id);
            self.layers.push(id);
        } else {
            self.layers = vec![id];
        }
    }
}

/// The visible layers from top to bottom, as shown in the panel.
fn shown_order(layers: &[Layer], collapsed: &HashSet<LayerId>) -> Vec<LayerId> {
    let rows = layers.iter().rev();
    rows.flat_map(|layer| {
        let mut ids = vec![layer.id];
        if !collapsed.contains(&layer.id) {
            ids.extend(shown_order(layer.children(), collapsed));
        }
        ids
    })
    .collect()
}

/// Exposure for the layer list. Empty if there is none.
pub(crate) fn exposure_label(ev: f32) -> String {
    if ev == 0.0 {
        String::new()
    } else {
        format!("{ev:+.2} EV")
    }
}

pub(crate) fn tag_color(tag: Option<ColorTag>) -> Option<Color32> {
    tag.map(|tag| match tag {
        ColorTag::Gray => Color32::GRAY,
        ColorTag::Red => Color32::RED,
        ColorTag::Orange => Color32::from_rgb(255, 165, 0),
        ColorTag::Green => Color32::GREEN,
        ColorTag::Blue => Color32::BLUE,
        ColorTag::Purple => Color32::from_rgb(128, 0, 128),
    })
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

impl LumenarkApp {
    // ─── Operations ────────────────────────────────────────────────────

    /// Change the session. Shows an error with `context` if that fails.
    pub(crate) fn edit<T>(
        &mut self,
        context: &str,
        edit: impl FnOnce(&mut ImageSession) -> Result<T, ServiceError>,
    ) -> Option<T> {
        let result = edit(self.session.as_mut()?);
        // An edit of several layers can fail after changing some of them.
        self.mark_edits_dirty();
        result.inspect_err(|e| self.show_error(context, e)).ok()
    }

    pub(crate) fn select_layers(&mut self, layers: Vec<LayerId>) {
        self.stop_tool();
        self.selection.layers = layers;
        self.mask_tools.select(0);
    }

    /// Selected layers from bottom to top, without layers inside selected groups.
    pub(crate) fn outermost_selected(&self) -> Vec<LayerId> {
        self.session
            .as_ref()
            .map(|session| session.graph().outermost(&self.selection.layers))
            .unwrap_or_default()
    }

    /// Finish what the user does on the photo.
    fn stop_tool(&mut self) {
        if self.mask_tools.tool != CanvasTool::None {
            self.choose_tool(CanvasTool::None);
        }
    }

    /// Add a layer that changes the whole photo until it gets a mask.
    pub(crate) fn add_whole_layer(&mut self) {
        let Some(session) = &self.session else { return };
        let name = format!("Layer {}", session.graph().layers.len() + 1);
        self.add_new_layer(Layer::adjustments(&name, Adjustments::default()));
    }

    pub(crate) fn delete_selected_layers(&mut self) {
        let ids = self.outermost_selected();
        if ids.is_empty() {
            return;
        }
        let deleted = self.edit("Failed to delete layers", |session| {
            ids.iter()
                .try_for_each(|id| remove_layer(session, *id).map(drop))
        });
        self.select_layers(Vec::new());
        if deleted.is_some() {
            let count = ids.len();
            self.show_status(format!("Deleted {count} layer{}", plural(count)));
        }
    }

    pub(crate) fn duplicate_selected_layers(&mut self) {
        let ids = self.outermost_selected();
        if ids.is_empty() {
            return;
        }
        let copies = self.edit("Failed to duplicate layers", |session| {
            ids.iter()
                .map(|id| duplicate_layer(session, *id))
                .collect::<Result<Vec<_>, _>>()
        });
        if let Some(copies) = copies {
            let count = copies.len();
            self.select_layers(copies);
            self.show_status(format!("Duplicated {count} layer{}", plural(count)));
        }
    }

    /// Hide all selected layers, or show them if they are hidden.
    pub(crate) fn toggle_selected_layers(&mut self) {
        let ids = self.outermost_selected();
        let Some(session) = &self.session else { return };
        let is_shown = |id: &LayerId| session.graph().layer(*id).is_some_and(|l| l.enabled);
        let is_enabled = !ids.iter().any(is_shown);
        if ids.is_empty() {
            return;
        }
        self.edit("Failed to toggle layers", |session| {
            for id in &ids {
                set_layer_enabled(session, *id, is_enabled)?;
            }
            Ok(())
        });
    }

    pub(crate) fn group_selected_layers(&mut self) {
        let ids = self.outermost_selected();
        if ids.is_empty() {
            return;
        }
        let group = self.edit("Failed to group layers", |session| {
            group_layers(session, &ids, "Group")
        });
        if let Some(group) = group {
            self.select_layers(vec![group]);
            self.show_status(format!("Grouped {} layer{}", ids.len(), plural(ids.len())));
        }
    }

    /// Dissolve all selected groups. Other selected layers stay as they are.
    pub(crate) fn ungroup_selected_layers(&mut self) {
        let Some(session) = &self.session else { return };
        let is_group = |id: &LayerId| {
            let layer = session.graph().layer(*id);
            layer.is_some_and(|layer| matches!(layer.layer_type, LayerType::Group { .. }))
        };
        let groups: Vec<_> = self
            .outermost_selected()
            .into_iter()
            .filter(is_group)
            .collect();
        if groups.is_empty() {
            return;
        }
        let released = self.edit("Failed to ungroup", |session| {
            let mut released = Vec::new();
            for group in groups {
                released.extend(ungroup_layers(session, group)?);
            }
            Ok(released)
        });
        if let Some(released) = released {
            self.select_layers(released);
            self.show_status("Group dissolved");
        }
    }

    // ─── Layer stack ───────────────────────────────────────────────────

    /// Render the Layers panel — the layer stack for the current image.
    pub(crate) fn ui_layers_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.add_enabled_ui(self.session.is_some(), |ui| self.ui_layer_toolbar(ui));
        ui.separator();

        let Some(session) = &self.session else {
            ui.label("No photo is open");
            return;
        };

        // Clone layer data to avoid borrow conflicts during rendering.
        let layers = session.graph().layers.clone();
        let base_exposure = session.graph().base.light.exposure;

        // Drop thumbnails of layers that no longer exist.
        self.layer_thumbnails.retain(session.graph());

        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let order = self.selection.shown_order(&layers);
                self.ui_layer_rows(ui, &layers, &order, 0.0);
                ui.separator();

                // Everything that is not in a layer. It cannot be moved or deleted.
                ui.horizontal(|ui| {
                    ui.add_space(20.0); // indent to align with layer rows
                    ui.label("🔒");
                    // Thumbnail of the base adjustments without any layers.
                    // Uses a sentinel LayerId since the background has no ID.
                    self.ui_layer_thumbnail(ui, LayerId::nil(), 0);
                    let is_selected = self.selection.layers.is_empty();
                    if ui
                        .selectable_label(is_selected, "Background")
                        .on_hover_text("Adjust the whole photo")
                        .clicked()
                    {
                        self.select_layers(Vec::new());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(exposure_label(base_exposure));
                    });
                });
            });
    }

    fn ui_layer_toolbar(&mut self, ui: &mut egui::Ui) {
        let shortcuts = self.settings.shortcuts.clone();
        let whole_photo = shortcuts.hint("Whole photo", ShortcutAction::NewLayer);
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("+ Layer", |ui| {
                ui.weak("Which area should it change?");
                if ui
                    .button("Whole photo")
                    .on_hover_text(whole_photo)
                    .clicked()
                {
                    self.add_whole_layer();
                }
                for (tool, name) in AREA_TOOLS {
                    if ui.button(name).clicked() {
                        // Not to the mask of the selected layer.
                        self.select_layers(Vec::new());
                        self.choose_tool(tool);
                    }
                }
                self.ui_effect_menu(ui);
            })
            .response
            .on_hover_text("Add a layer with all adjustments, for the whole photo or a part of it");

            let has_selection = !self.selection.layers.is_empty();
            let button = |ui: &mut egui::Ui, name: &str, action| {
                let help = format!("{name} the selected layers");
                ui.add_enabled(has_selection, egui::Button::new(name).small())
                    .on_hover_text(shortcuts.hint(&help, action))
                    .on_disabled_hover_text("Select a layer first")
                    .clicked()
            };
            if button(ui, "Group", ShortcutAction::GroupLayers) {
                self.group_selected_layers();
            }
            if button(ui, "Duplicate", ShortcutAction::DuplicateLayer) {
                self.duplicate_selected_layers();
            }
            if button(ui, "Delete", ShortcutAction::Delete) {
                self.delete_selected_layers();
            }
            self.ui_template_menu(ui);
            ui.toggle_value(&mut self.node_view_open, "Nodes")
                .on_hover_text(
                    "Show the layers and masks as connected nodes, to move masks between layers",
                );
        });
    }

    /// Render layers from top to bottom, and the content of groups below them.
    fn ui_layer_rows(
        &mut self,
        ui: &mut egui::Ui,
        layers: &[Layer],
        order: &[LayerId],
        indent: f32,
    ) {
        for (index, layer) in layers.iter().enumerate().rev() {
            self.ui_layer_row(ui, layer, index, order, indent);
            if !self.selection.collapsed.contains(&layer.id) {
                self.ui_layer_rows(ui, layer.children(), order, indent + 20.0);
            }
        }
    }

    /// Render a single layer row. `index` is the position in its group or the stack.
    fn ui_layer_row(
        &mut self,
        ui: &mut egui::Ui,
        layer: &Layer,
        index: usize,
        order: &[LayerId],
        indent: f32,
    ) {
        let row = ui.horizontal(|ui| {
            ui.add_space(indent);

            // Drag handle for reordering.
            let (handle, response) =
                ui.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::drag());
            for line in [-3.0, 0.0, 3.0] {
                ui.painter().hline(
                    handle.shrink(2.0).x_range(),
                    handle.center().y + line,
                    egui::Stroke::new(1.0_f32, ui.visuals().weak_text_color()),
                );
            }
            response
                .on_hover_and_drag_cursor(egui::CursorIcon::Grab)
                .dnd_set_drag_payload(layer.id);

            let shortcuts = &self.settings.shortcuts;
            let eye_hint = shortcuts.hint("Show or hide", ShortcutAction::ToggleLayer);
            let eye =
                egui::Button::selectable(layer.enabled, if layer.enabled { "👁" } else { "–" });
            if ui
                .add_sized([20.0, 18.0], eye)
                .on_hover_text(eye_hint)
                .clicked()
            {
                self.edit("Failed to toggle layer", |session| {
                    set_layer_enabled(session, layer.id, !layer.enabled)
                });
            }

            // Thumbnail for top-level layers, showing the cumulative effect.
            if indent == 0.0 {
                self.ui_layer_thumbnail(ui, layer.id, index + 1);
            }

            self.ui_color_tag(ui, layer);
            if let LayerType::Group { .. } = layer.layer_type {
                self.ui_collapse_button(ui, layer.id);
            }
            self.ui_mask_doubt(ui, layer.id);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.ui_layer_row_end(ui, layer, index);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    self.ui_layer_name(ui, layer, order);
                });
            });
        });

        // The whole row is a drop target.
        let rect = row.response.rect;
        let dragged = egui::DragAndDrop::payload::<LayerId>(ui.ctx());
        if dragged.is_some_and(|dragged| *dragged != layer.id) && ui.rect_contains_pointer(rect) {
            let color = ui.visuals().selection.bg_fill;
            ui.painter().hline(
                rect.x_range(),
                rect.top(),
                egui::Stroke::new(2.0_f32, color),
            );
            if ui.input(|i| i.pointer.any_released())
                && let Some(dragged) = egui::DragAndDrop::take_payload::<LayerId>(ui.ctx())
            {
                self.edit("Failed to move layer", |session| {
                    move_layer_to(session, *dragged, layer.id)
                });
            }
        }
    }

    /// Arrow that hides or shows the content of a group.
    fn ui_collapse_button(&mut self, ui: &mut egui::Ui, group: LayerId) {
        let collapsed = &mut self.selection.collapsed;
        let is_collapsed = collapsed.contains(&group);
        let (arrow, help) = if is_collapsed {
            ("⏵", "Show the layers in this group")
        } else {
            ("⏷", "Hide the layers in this group")
        };
        let button = egui::Button::new(arrow).frame(false);
        if ui.add(button).on_hover_text(help).clicked() {
            if is_collapsed {
                collapsed.remove(&group);
            } else {
                collapsed.insert(group);
                // Hidden layers must not be deleted by accident.
                self.select_layers(vec![group]);
            }
        }
    }

    /// Dot with the layer's color. A click chooses the next one.
    fn ui_color_tag(&mut self, ui: &mut egui::Ui, layer: &Layer) {
        let line = ui.visuals().widgets.noninteractive.bg_stroke.color;
        let color = tag_color(layer.color_tag).unwrap_or(line);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::click());
        ui.painter()
            .circle(rect.center(), 5.0, color, egui::Stroke::new(1.0_f32, line));
        if response.on_hover_text("Change color").clicked() {
            let current = COLOR_TAGS.iter().position(|tag| *tag == layer.color_tag);
            let next = COLOR_TAGS[(current.unwrap_or(0) + 1) % COLOR_TAGS.len()];
            self.edit("Failed to set color tag", |session| {
                set_layer_color_tag(session, layer.id, next)
            });
        }
    }

    /// Render the thumbnail of a layer's cumulative effect.
    ///
    /// `layer_count` is how many layers from the bottom to include
    /// (0 for the background, `index + 1` for the layer at `index`).
    fn ui_layer_thumbnail(&mut self, ui: &mut egui::Ui, layer_id: LayerId, layer_count: usize) {
        use crate::develop::layer_thumbnails::LAYER_THUMB_SIZE;

        let size = egui::vec2(LAYER_THUMB_SIZE, LAYER_THUMB_SIZE);
        let Some(session) = &self.session else {
            ui.allocate_exact_size(size, egui::Sense::hover());
            return;
        };
        let texture = match self.layer_thumbnails.get(
            ui.ctx(),
            &self.renderer,
            session,
            layer_id,
            layer_count,
        ) {
            Ok(texture) => texture,
            Err(e) => {
                self.show_error("Failed to render layer thumbnail", &*e);
                None
            }
        };
        if let Some(texture) = texture {
            let sized = egui::load::SizedTexture::new(texture.id(), size);
            ui.add(egui::Image::from_texture(sized).corner_radius(3.0));
        } else {
            // Placeholder while the thumbnail is unavailable.
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 3.0, ui.visuals().faint_bg_color);
        }
    }

    /// Setting of the layer and the buttons to move it, from right to left.
    fn ui_layer_row_end(&mut self, ui: &mut egui::Ui, layer: &Layer, index: usize) {
        let mut target = None;
        if ui.small_button("▼").on_hover_text("Move down").clicked() {
            target = index.checked_sub(1);
        }
        if ui.small_button("▲").on_hover_text("Move up").clicked() {
            target = Some(index + 1);
        }
        if let Some(target) = target {
            self.edit("Failed to move layer", |session| {
                reorder_layer(session, layer.id, target)
            });
        }

        // The name is more important than these.
        if ui.available_width() < MIN_NAME_WIDTH + VALUE_WIDTH {
            return;
        }
        ui.label(match &layer.layer_type {
            LayerType::Adjustments(adjustments) => exposure_label(adjustments.light.exposure),
            LayerType::Group { layers } => format!("({})", layers.len()),
            // There is nothing short to say about it.
            LayerType::Effect(_) => String::new(),
        });
        if layer.opacity < 1.0 && ui.available_width() >= MIN_NAME_WIDTH + VALUE_WIDTH {
            ui.label(format!("{:.0}%", layer.opacity * 100.0));
        }
    }

    fn ui_layer_name(&mut self, ui: &mut egui::Ui, layer: &Layer, order: &[LayerId]) {
        if let Some(renaming) = &mut self.selection.renaming
            && renaming.layer == layer.id
        {
            let response = ui.text_edit_singleline(&mut renaming.name);
            if !std::mem::replace(&mut renaming.has_focus, true) {
                response.request_focus();
            } else if response.lost_focus() {
                // Enter and clicks elsewhere keep the new name.
                let is_cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
                let name = renaming.name.trim().to_string();
                self.selection.renaming = None;
                if !is_cancelled && !name.is_empty() {
                    self.edit("Failed to rename layer", |session| {
                        rename_layer(session, layer.id, &name)
                    });
                }
            }
            return;
        }

        let is_group = matches!(layer.layer_type, LayerType::Group { .. });
        let label = format!("{}{}", if is_group { "📁 " } else { "" }, layer.name);
        let is_selected = self.selection.layers.contains(&layer.id);
        let response = ui
            .add(egui::Button::selectable(is_selected, label).truncate())
            .on_hover_text(format!(
                "Double-click to rename, right-click for more.\n\
                 {}+click and Shift+click select several layers.",
                ui.ctx().format_modifiers(egui::Modifiers::COMMAND)
            ));
        if response.secondary_clicked() && !is_selected {
            // The menu acts on the selection.
            self.select_layers(vec![layer.id]);
        }
        response.context_menu(|ui| self.ui_layer_menu(ui, layer));
        if response.double_clicked() {
            self.start_renaming(layer);
        } else if response.clicked() {
            let modifiers = ui.input(|i| i.modifiers);
            self.selection
                .click(layer.id, modifiers.command, modifiers.shift, order);
            self.stop_tool();
            self.mask_tools.select(0);
        }
    }

    fn start_renaming(&mut self, layer: &Layer) {
        self.selection.renaming = Some(Renaming {
            layer: layer.id,
            name: layer.name.clone(),
            has_focus: false,
        });
    }

    /// Right-click menu of a layer. Except for renaming, it acts on all selected
    /// layers.
    pub(crate) fn ui_layer_menu(&mut self, ui: &mut egui::Ui, layer: &Layer) {
        let shortcuts = self.settings.shortcuts.clone();
        let shortcut = |action| {
            let binding = shortcuts.get(action);
            binding.map(|binding| binding.format()).unwrap_or_default()
        };
        let duplicate = shortcut(ShortcutAction::DuplicateLayer);
        let group = shortcut(ShortcutAction::GroupLayers);
        let ungroup = shortcut(ShortcutAction::UngroupLayers);
        let delete = shortcut(ShortcutAction::Delete);
        let item = |ui: &mut egui::Ui, name: &str, shortcut: String| {
            ui.add(egui::Button::new(name).shortcut_text(shortcut))
                .clicked()
        };

        if item(ui, "Rename", String::new()) {
            self.start_renaming(layer);
        }
        if item(ui, "Duplicate", duplicate) {
            self.duplicate_selected_layers();
        }
        if item(ui, "Group", group) {
            self.group_selected_layers();
        }
        if matches!(layer.layer_type, LayerType::Group { .. }) && item(ui, "Ungroup", ungroup) {
            self.ungroup_selected_layers();
        }
        if item(ui, "Save as template…", String::new()) {
            self.ask_to_save_template(true);
        }
        ui.separator();
        if item(ui, "Delete", delete) {
            self.delete_selected_layers();
        }
    }

    // ─── Layer settings ────────────────────────────────────────────────

    /// Render the settings of the selected layer. Returns `false` if none is selected.
    pub(crate) fn ui_layer_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let layer = self
            .session
            .as_ref()
            .zip(self.selection.primary())
            .and_then(|(session, id)| session.graph().layer(id))
            .cloned();
        let Some(layer) = layer else {
            return false;
        };
        let id = layer.id;

        ui.strong(&layer.name);
        ui.add_space(4.0);
        let tab = self.develop_tab();
        if tab == DevelopTab::Mask {
            if let Some(opacity) = slider(ui, "Opacity", layer.opacity) {
                self.edit("Failed to set opacity", |session| {
                    set_layer_opacity(session, id, opacity)
                });
            }
            ui.horizontal(|ui| {
                ui.label("Blend mode");
                if let Some(mode) = choice(ui, "blend_mode", layer.blend_mode, &BLEND_MODES) {
                    self.edit("Failed to set blend mode", |session| {
                        set_layer_blend_mode(session, id, mode)
                    });
                }
            });

            ui.separator();
            self.ui_mask_section(ui, id, layer.mask.as_ref());
            return true;
        }

        match &layer.layer_type {
            LayerType::Adjustments(adjustments) => {
                let mut adjustments = adjustments.clone();
                let values = (&mut adjustments, &Adjustments::default());
                let tool = &mut self.mask_tools.tool;
                if self
                    .adjustment_tools
                    .ui(ui, Some(id), tab.adjustments(), values, tool)
                {
                    self.edit("Failed to change adjustments", |session| {
                        set_layer_adjustments(session, id, adjustments)
                    });
                }
            }
            LayerType::Effect(effect) => self.ui_effect_settings(ui, id, effect),
            LayerType::Group { layers } => {
                let count = layers.len();
                ui.label(format!("Group with {count} layer{}", plural(count)));
                if ui.small_button("Ungroup").clicked() {
                    self.select_layers(vec![id]);
                    self.ungroup_selected_layers();
                }
            }
        }
        true
    }

    /// The background has no mask, so offer layers that have one.
    pub(crate) fn ui_background_mask(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.label("Add a layer for");
        ui.horizontal_wrapped(|ui| {
            for (tool, name) in AREA_TOOLS {
                if ui.button(name).clicked() {
                    self.choose_tool(tool);
                }
            }
            if ui.button("Sky").clicked() {
                self.select_sky(ui.ctx());
            }
            ui.menu_button("People", |ui| self.ui_people_menu(ui));
        });
    }

    /// Render the mask of a layer, or just the button to add one.
    fn ui_mask_section(&mut self, ui: &mut egui::Ui, layer: LayerId, mask: Option<&Mask>) {
        ui.horizontal(|ui| {
            ui.menu_button("+ Area", |ui| {
                for (tool, name) in AREA_TOOLS {
                    if ui.button(name).clicked() {
                        self.choose_tool(tool);
                    }
                }
                if ui.button("Sky").clicked() {
                    self.select_sky(ui.ctx());
                }
                ui.menu_button("People", |ui| self.ui_people_menu(ui));
            })
            .response
            .on_hover_text("Add an area to the mask of this layer");
            if mask.is_some() {
                let hint = "Color the masked area red. Layers without any changes always show it";
                let shortcuts = &self.settings.shortcuts;
                let hint = shortcuts.hint(hint, ShortcutAction::ToggleMaskOverlay);
                ui.toggle_value(&mut self.mask_tools.show_mask, "Show mask")
                    .on_hover_text(hint);
            }
        });

        let Some(mask) = mask else {
            ui.weak("The layer changes the whole photo.");
            return;
        };

        ui.add_space(4.0);
        for (index, component) in mask.components.iter().enumerate() {
            ui.horizontal(|ui| {
                let is_edited = self.mask_tools.component == index;
                if ui
                    .selectable_label(is_edited, shape_name(&component.shape))
                    .on_hover_text("Edit this mask")
                    .clicked()
                {
                    self.mask_tools.select(index);
                }
                let combine = component.combine;
                let modes = [
                    MaskCombine::Add,
                    MaskCombine::Subtract,
                    MaskCombine::Intersect,
                ];
                if let Some(mode) = choice(ui, ("combine", index), combine, &modes) {
                    self.edit("Failed to set combine mode", |session| {
                        set_mask_component_combine(session, layer, index, mode)
                    });
                }
                if ui.small_button("✕").on_hover_text("Remove").clicked() {
                    self.edit("Failed to remove mask", |session| {
                        remove_mask_component(session, layer, index)
                    });
                    self.mask_tools.select(0);
                }
            });
        }
        if let Some(component) = mask.components.get(self.mask_tools.component) {
            ui.indent("shape", |ui| {
                self.ui_mask_shape(ui, layer, &component.shape);
            });
        }

        ui.add_space(4.0);
        if let Some(feather) = slider(ui, "Feather", mask.feather) {
            self.edit("Failed to set feather", |session| {
                set_mask_feather(session, layer, feather)
            });
        }
        if mask.has_ranges() {
            let smoothness = ui.scope(|ui| slider(ui, "Edge smoothness", mask.edge_smoothness));
            smoothness
                .response
                .on_hover_text("Ignore noise and fine texture in brightness and color ranges");
            if let Some(smoothness) = smoothness.inner {
                self.edit("Failed to set edge smoothness", |session| {
                    set_mask_edge_smoothness(session, layer, smoothness)
                });
            }
        }
        if let Some(density) = slider(ui, "Density", mask.density) {
            self.edit("Failed to set density", |session| {
                set_mask_density(session, layer, density)
            });
        }
        let mut inverted = mask.inverted;
        if ui.checkbox(&mut inverted, "Invert").changed() {
            self.edit("Failed to invert mask", |session| {
                set_mask_inverted(session, layer, inverted)
            });
        }
    }

    /// Render the settings of the edited mask component.
    fn ui_mask_shape(&mut self, ui: &mut egui::Ui, layer: LayerId, shape: &MaskShape) {
        match shape {
            MaskShape::LinearGradient { .. } => {
                ui.weak("Drag the handles on the photo. Full effect starts at green.");
            }
            MaskShape::RadialGradient { .. } => {
                ui.weak("Drag the handles on the photo: green moves, red resizes, blue rotates.");
            }
            MaskShape::Brush { .. } => self.ui_brush(ui, layer),
            MaskShape::LuminanceRange {
                min,
                max,
                smoothness,
            } => {
                let changed = [
                    slider(ui, "Darkest", *min),
                    slider(ui, "Brightest", *max),
                    slider(ui, "Smoothness", *smoothness),
                ];
                let is_picking = self.mask_tools.tool == CanvasTool::PickLuminance;
                if ui
                    .selectable_label(is_picking, "Pick from photo")
                    .on_hover_text("Click on the photo to select its brightness there")
                    .clicked()
                {
                    self.mask_tools.tool = if is_picking {
                        CanvasTool::None
                    } else {
                        CanvasTool::PickLuminance
                    };
                }
                if changed.iter().any(Option::is_some) {
                    // The slider that moved pushes the other one along.
                    let min = changed[0].unwrap_or(changed[1].map_or(*min, |max| min.min(max)));
                    let shape = MaskShape::LuminanceRange {
                        min,
                        max: changed[1].unwrap_or(*max).max(min),
                        smoothness: changed[2].unwrap_or(*smoothness),
                    };
                    let index = self.mask_tools.component;
                    self.edit("Failed to change mask", |session| {
                        set_mask_component_shape(session, layer, index, shape)
                    });
                }
            }
            MaskShape::Subject { .. } => {
                ui.weak(
                    "Selected by color. If something is missing, draw another box with the \
                     Subject tool, or paint with the brush.",
                );
            }
            MaskShape::People { parts, people, .. } => {
                self.ui_people_mask(ui, layer, (parts, people));
            }
            MaskShape::Sky { .. } => {
                ui.weak("If something is missing or too much, add a brush.");
            }
            MaskShape::ColorRange { .. } => self.ui_color_range(ui, layer, shape),
            MaskShape::AiSubject { .. } | MaskShape::AiSky { .. } => {}
        }
    }

    fn ui_brush(&mut self, ui: &mut egui::Ui, layer: LayerId) {
        let is_painting = self.mask_tools.tool == CanvasTool::Brush;
        ui.horizontal(|ui| {
            for (name, help, erase) in [
                ("Paint", "Add to the mask", false),
                (
                    "Erase",
                    "Remove from the mask (or hold Alt while painting)",
                    true,
                ),
            ] {
                let is_active = is_painting && self.mask_tools.erase == erase;
                if ui
                    .selectable_label(is_active, name)
                    .on_hover_text(help)
                    .clicked()
                {
                    self.mask_tools.erase = erase;
                    self.mask_tools.tool = if is_active {
                        CanvasTool::None
                    } else {
                        CanvasTool::Brush
                    };
                }
            }
            if ui.small_button("Clear").clicked() {
                let index = self.mask_tools.component;
                self.edit("Failed to clear strokes", |session| {
                    clear_brush_strokes(session, layer, index)
                });
            }
        });
        if is_painting {
            let brush = &mut self.mask_tools.brush;
            ui.horizontal(|ui| {
                ui.label("Size");
                let range = BrushSettings::SIZE_RANGE;
                ui.add(egui::Slider::new(&mut brush.size, range).step_by(0.01));
            });
            if let Some(hardness) = slider(ui, "Hardness", brush.hardness) {
                brush.hardness = hardness;
            }
            if let Some(strength) = slider(ui, "Strength", brush.strength) {
                brush.strength = strength;
            }
            if crate::pen::was_pressure_seen(ui.ctx()) {
                ui.horizontal(|ui| {
                    ui.label("Pen pressure");
                    crate::pen::settings::ui_pressure_use(ui, &mut self.settings.pen.pressure);
                });
            }
            ui.weak("Drag on the photo to paint. [ and ] change the size.");
        }
    }
}

/// A slider from 0 to 1. Returns the new value if the user changed it.
pub(crate) fn slider(ui: &mut egui::Ui, name: &str, mut value: f32) -> Option<f32> {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.add(egui::Slider::new(&mut value, 0.0..=1.0).step_by(0.01))
            .changed()
            .then_some(value)
    })
    .inner
}

/// A dropdown list. Returns the new value if the user chose another one.
fn choice<T: Copy + PartialEq + std::fmt::Debug>(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    current: T,
    values: &[T],
) -> Option<T> {
    let mut chosen = current;
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{current:?}"))
        .show_ui(ui, |ui| {
            for value in values {
                ui.selectable_value(&mut chosen, *value, format!("{value:?}"));
            }
        });
    (chosen != current).then_some(chosen)
}

pub fn shape_name(shape: &MaskShape) -> &'static str {
    match shape {
        MaskShape::LinearGradient { .. } => "Linear gradient",
        MaskShape::RadialGradient { .. } => "Radial gradient",
        MaskShape::LuminanceRange { .. } => "Brightness range",
        MaskShape::ColorRange { .. } => "Color range",
        MaskShape::Brush { .. } => "Brush",
        MaskShape::Subject { .. } => "Subject",
        MaskShape::People { parts, .. } => parts_name(parts),
        MaskShape::Sky { .. } => "Sky",
        MaskShape::AiSubject { .. } => "AI Subject",
        MaskShape::AiSky { .. } => "AI Sky",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_selecting_layers() {
        let group = Layer::group("Group", vec![Layer::exposure(0.0), Layer::exposure(0.0)]);
        let layers = [Layer::exposure(0.0), group, Layer::exposure(0.0)];
        let [bottom, group, top] = [0, 1, 2].map(|i| layers[i].id);
        let [lower, upper] = [0, 1].map(|i| layers[1].children()[i].id);
        let collapsed = HashSet::from([group]);
        assert_eq!(shown_order(&layers, &collapsed), [top, group, bottom]);
        let order = shown_order(&layers, &HashSet::new());
        assert_eq!(order, [top, group, upper, lower, bottom]);

        let mut selection = LayerSelection::default();
        selection.click(lower, false, true, &order); // nothing to extend yet
        assert_eq!(selection.layers, [lower]);
        selection.click(group, false, true, &order);
        assert_eq!(selection.layers, [upper, lower, group]);
        selection.click(top, true, false, &order);
        assert_eq!(selection.primary(), Some(top));
        // Removing the last one shows the settings of the one before.
        selection.click(top, true, false, &order);
        assert_eq!(selection.primary(), Some(group));
        selection.click(bottom, false, false, &order);
        assert_eq!(selection.layers, [bottom]);
    }
}
