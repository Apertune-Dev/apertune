//! The grid of photos.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Vec2, pos2};
use lumenark_core::{Flag, ImageId};

use crate::app::LumenarkApp;
use crate::library::sidebar::ui_drag_label;
use crate::library::view::{
    DraggedPhotos, FOOTER, GridLayout, LibraryView, PhotoAction, REJECT_COLOR, label_color,
    paint_badge, paint_missing_codec, paint_no_preview, paint_pair_badge, paint_texture,
    paint_video, photo_count,
};
use crate::thumbnail_textures::ThumbnailFailure;

impl LumenarkApp {
    /// Render the photos.
    pub(super) fn ui_grid(&mut self, ui: &mut egui::Ui) {
        if self.library.visible.is_empty() {
            self.ui_empty_grid(ui);
            return;
        }
        let mut action = None;
        let view = &mut self.library;
        let layout = GridLayout::new(ui.available_width(), view.cell_width, view.visible.len());
        view.columns = layout.columns;

        let mut shown = Vec::new();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show_viewport(ui, |ui, viewport| {
                ui.set_height(layout.height());
                ui.set_width(ui.available_width());
                let origin = ui.max_rect().min;
                if std::mem::take(&mut view.scroll_to_current)
                    && let current = view.selection.current
                    && let Some(index) = view.visible.iter().position(|id| Some(*id) == current)
                {
                    ui.scroll_to_rect(layout.rect(origin, index), None);
                }
                for index in layout.shown(viewport) {
                    shown.push(view.visible[index]);
                    view.ui_photo(ui, index, layout.rect(origin, index), &mut action);
                }
            });
        self.request_thumbnails(ui.ctx(), &shown);
        ui_dragged_photos(ui.ctx());
        if let Some(action) = action {
            self.apply_photo_action(ui.ctx(), action);
        }
    }

    fn ui_empty_grid(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            if self.catalog.is_none() {
                ui.label("The library is not available. You can still open single photos.");
                ui.add_space(8.0);
                if ui.button("Open photo…").clicked() {
                    self.open_with_dialog(ui.ctx());
                }
            } else if self.library.filter.is_active() || self.library.shows_only_missing {
                ui.label("No photo matches the filter.");
            } else if self.library.counts.all > 0 {
                ui.label("No photos here. Drag some onto a folder to add them.");
            } else {
                ui.heading("Your library is empty");
                ui.add_space(8.0);
                if ui.button("Import photos…").clicked() {
                    self.open_import_view(ui.ctx(), None);
                }
            }
        });
    }
}

impl LibraryView {
    /// Render one photo of the grid.
    fn ui_photo(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        rect: Rect,
        action: &mut Option<PhotoAction>,
    ) {
        let id = self.visible[index];
        let Some(image) = self.library.image(id) else {
            return;
        };
        let response = ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag());
        let is_selected = self.selection.ids.contains(&id);
        let visuals = ui.visuals();
        let painter = ui.painter_at(rect.expand(1.0));

        let highlight = visuals.selection.bg_fill;
        painter.rect_filled(rect, 4.0, visuals.widgets.inactive.weak_bg_fill);
        let area = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - FOOTER));
        let area = area.shrink(4.0);
        let weak = visuals.weak_text_color();
        self.paint_photo(ui, &painter, id, area, weak);

        // Badges on top of the photo.
        let badge = |position, align, text: &str, color| {
            paint_badge(&painter, position, align, text, color);
        };
        match image.flag {
            Flag::Pick => badge(area.min, Align2::LEFT_TOP, "⚑", Color32::WHITE),
            Flag::Reject => badge(area.min, Align2::LEFT_TOP, "✖", REJECT_COLOR),
            Flag::None => {}
        }
        if image.variant > 0 {
            let text = format!("Copy {}", image.variant);
            badge(area.right_top(), Align2::RIGHT_TOP, &text, Color32::WHITE);
        }
        if image.companion.is_some() {
            paint_pair_badge(&painter, area);
        }
        if self.is_missing(id) {
            badge(
                area.right_bottom(),
                Align2::RIGHT_BOTTOM,
                "Missing",
                REJECT_COLOR,
            );
        }

        // The line below the photo.
        let line = rect.bottom() - FOOTER / 2.0;
        let mut right = rect.right() - 8.0;
        if let Some(label) = image.label {
            let dot = Rect::from_center_size(pos2(right - 5.0, line), Vec2::splat(10.0));
            painter.rect_filled(dot, 2.0, label_color(label));
            right -= 16.0;
        }
        if image.rating > 0 {
            let stars = "★".repeat(image.rating.into());
            let font = FontId::proportional(11.0);
            let end = pos2(right, line);
            let color = visuals.text_color();
            right = painter
                .text(end, Align2::RIGHT_CENTER, stars, font, color)
                .left()
                - 6.0;
        }
        let name = Rect::from_min_max(
            pos2(rect.left() + 8.0, rect.bottom() - FOOTER),
            pos2(right, rect.bottom()),
        );
        let start = name.left_center();
        let font = FontId::proportional(12.0);
        ui.painter_at(name.intersect(ui.clip_rect())).text(
            start,
            Align2::LEFT_CENTER,
            &image.filename,
            font,
            weak,
        );
        if is_selected {
            let stroke = egui::Stroke::new(2.0, highlight);
            painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
        }

        self.handle_photo_input(ui, &response, id, action);
    }

    /// Paint the thumbnail of a photo, as large as it fits.
    pub fn paint_photo(
        &self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        id: ImageId,
        area: Rect,
        weak: Color32,
    ) {
        if let Some(texture) = self.thumbnails.get(id) {
            let tint = match self.library.image(id).map(|image| image.flag) {
                Some(Flag::Reject) => Color32::from_gray(90),
                _ => Color32::WHITE,
            };
            paint_texture(painter, texture, area, tint);
        } else if !self.is_video(id) {
            match self.thumbnails.failure(id) {
                Some(ThumbnailFailure::MissingCodec(missing)) => {
                    let hover = ui.scope_id().with((id, "missing_codec"));
                    paint_missing_codec(ui, painter, area, weak, hover, missing);
                }
                Some(ThumbnailFailure::Failed) => paint_no_preview(painter, area, weak),
                None => {}
            }
        }
        if self.is_video(id) {
            paint_video(painter, area, weak);
        }
    }

    /// What opening does.
    pub(crate) fn open_hint(&self, id: ImageId) -> &'static str {
        if self.is_video(id) {
            "Play this video in the default player of the system"
        } else {
            "Edit this photo"
        }
    }

    fn handle_photo_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        id: ImageId,
        action: &mut Option<PhotoAction>,
    ) {
        if response.double_clicked() {
            self.selection
                .click(&self.visible, id, egui::Modifiers::NONE);
            *action = Some(PhotoAction::Open);
        } else if response.clicked() {
            let modifiers = ui.input(|i| i.modifiers);
            self.selection.click(&self.visible, id, modifiers);
        }
        if response.secondary_clicked() && self.selection.ids.contains(&id) {
            // The menu opens the photo that was clicked, not another selected one.
            self.selection.current = Some(id);
        }
        // Dragging or right-clicking another photo is not about the selected ones.
        if (response.drag_started() || response.secondary_clicked())
            && !self.selection.ids.contains(&id)
        {
            self.selection
                .click(&self.visible, id, egui::Modifiers::NONE);
        }
        if response.drag_started() {
            response.dnd_set_drag_payload(DraggedPhotos(self.selected()));
        }
        response.context_menu(|ui| {
            let ids = self.selected();
            let open = ui.button("Open");
            if open.on_hover_text(self.open_hint(id)).clicked() {
                *action = Some(PhotoAction::Open);
            }
            if ids.iter().any(|id| !self.is_video(*id)) {
                if ui.button("Export…").clicked() {
                    *action = Some(PhotoAction::Export);
                }
                ui.menu_button("Edits", |ui| self.ui_edit_actions(ui, action));
            }
            ui.menu_button("Folders", |ui| self.ui_folder_choice(ui, &ids, action));
            self.ui_remove_from_folder(ui, action);
            if ui.button("Change capture time…").clicked() {
                *action = Some(PhotoAction::AskForTime);
            }
            self.ui_missing_actions(ui, &ids, action);
            crate::library::sidecar_writer::ui_sidecar_actions(ui, action);
            self.ui_pair_actions(ui, &ids, action);
            if ui.button("Remove from the library…").clicked() {
                *action = Some(PhotoAction::AskToRemove);
            }
            ui.separator();
            let warning = egui::RichText::new("⚠ Delete from disk…")
                .color(ui.visuals().warn_fg_color);
            if ui
                .button(warning)
                .on_hover_text("Move originals, XMP sidecars, and RAW+JPEG companions to the OS trash. This is not catalog-only removal")
                .clicked()
            {
                *action = Some(PhotoAction::AskToTrash);
            }
        });
        if let Some(image) = self.library.image(id)
            && !response.context_menu_opened()
        {
            response
                .clone()
                .on_hover_text_at_pointer(image.path.display().to_string());
        }
    }
}

/// Show the number of dragged photos next to the pointer.
fn ui_dragged_photos(ctx: &egui::Context) {
    if let Some(photos) = egui::DragAndDrop::payload::<DraggedPhotos>(ctx) {
        ui_drag_label(ctx, &photo_count(photos.0.len()));
    }
}
