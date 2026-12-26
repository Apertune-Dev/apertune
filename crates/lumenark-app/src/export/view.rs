//! The Export module: one place for exporting one photo or many.
//!
//! Photos arrive through a queue: an export action in Develop queues the
//! open photo, and one in the Library queues the selection. The module
//! shows the queue, the export settings, and the builtin presets.
//! [`crate::export::run`] runs the export.

use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, Rect, Sense, pos2, vec2};
use lumenark_core::{
    ColorSpace, ExportColor, ImageFormat, ImageId, MetadataChoice, PrinterProfile, RenderingIntent,
    ResizeTarget, SharpenPreset,
};
use lumenark_services::{OutputColor, OverwritePolicy};

use crate::app::{LumenarkApp, Module};
use crate::export::run::{QueuedPhoto, describe};
use crate::library::view::{
    FOOTER, GridLayout, paint_badge, paint_missing_codec, paint_no_preview, paint_texture,
    photo_count,
};
use crate::settings::ui_black_point;
use crate::thumbnail_textures::ThumbnailFailure;

/// File formats offered in the Export module, with their labels.
const FORMATS: [(ImageFormat, &str); 6] = [
    (ImageFormat::Jpeg, "JPEG"),
    (ImageFormat::Png, "PNG"),
    (ImageFormat::Tiff, "TIFF"),
    (ImageFormat::Webp, "WebP"),
    (ImageFormat::Avif, "AVIF"),
    (ImageFormat::Dng, "DNG (copy original)"),
];

/// Resize choices offered in the Export module, with their labels.
const RESIZES: [(Option<ResizeTarget>, &str); 5] = [
    (None, "Full resolution"),
    (Some(ResizeTarget::LongEdge(1024)), "Long edge 1024 px"),
    (Some(ResizeTarget::LongEdge(1080)), "Long edge 1080 px"),
    (Some(ResizeTarget::LongEdge(2048)), "Long edge 2048 px"),
    (Some(ResizeTarget::LongEdge(4096)), "Long edge 4096 px"),
];

/// What to do when the destination file exists, with labels.
const POLICIES: [(OverwritePolicy, &str); 4] = [
    (OverwritePolicy::Error, "Ask"),
    (OverwritePolicy::Rename, "Rename"),
    (OverwritePolicy::Skip, "Skip"),
    (OverwritePolicy::Overwrite, "Overwrite"),
];

/// Width of a queued photo.
const PHOTO_WIDTH: f32 = 150.0;
/// Height of the queue below the preview. Shows one row and the start of the next one.
const QUEUE_HEIGHT: f32 = 210.0;

fn pick_profile() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Color profiles", &["icc", "icm", "ICC", "ICM"])
        .pick_file()
}

impl LumenarkApp {
    /// Queue photos for export and switch to the Export module.
    ///
    /// `preset` names a preset to apply, e.g. the project's default.
    pub(crate) fn queue_export(&mut self, ids: Vec<ImageId>, preset: Option<&str>) {
        let ids = self.library.without_videos(ids);
        if self.export_state.is_running() {
            self.show_status("Wait until the current export is finished, or stop it");
            self.set_module(Module::Export);
            return;
        }
        let session = self.session.as_ref().map(|session| session.image_ref());
        let queued = |id: ImageId| {
            let catalog = self.catalog.as_ref();
            let stored = catalog.and_then(|catalog| catalog.get_image(id).ok());
            match (&stored, session) {
                (Some((image, _)), _) => QueuedPhoto::new(image),
                (None, Some(image)) if image.id == id => QueuedPhoto::new(image),
                _ => QueuedPhoto::unknown(id),
            }
        };
        let queue = ids.into_iter().map(queued).collect();
        let library = &self.library;
        let project = library.library.project_for_place(&library.place);
        let project = project.map(|project| project.id);
        let replaced = self.export_state.left_over();
        self.export_state.set_queue(queue, project);
        if replaced > 0 {
            let count = photo_count(replaced);
            self.show_status(format!(
                "{count} left from the last export: not queued any more"
            ));
        }
        self.set_module(Module::Export);
        if let Some(name) = preset
            && !self.apply_export_preset(name)
        {
            self.show_status(format!(
                "The export preset \"{name}\" of the project does not exist any more"
            ));
        }
    }

    /// Whether there is anything to export: queued photos, or those that would be queued.
    pub(crate) fn can_export(&self) -> bool {
        if !self.export_state.queue().is_empty() {
            return true;
        }
        if self.module == Module::Library {
            let mut selected = self.library.selection.ids.iter();
            return selected.any(|id| !self.library.is_missing(*id) && !self.library.is_video(*id));
        }
        self.session.is_some()
    }

    /// Switch to the Export module. If the queue is empty, it gets the photos that are selected
    /// in the Library, or the one that is open in Develop.
    pub(crate) fn open_export(&mut self) {
        if self.module == Module::Export {
            return;
        }
        if !self.export_state.queue().is_empty() {
            let left_over = self.export_state.left_over();
            if left_over > 0 {
                // The user may expect the selected photos instead.
                self.show_status(format!(
                    "{} left from the last export. Clear the queue to export others",
                    photo_count(left_over)
                ));
            }
            self.set_module(Module::Export);
        } else if self.module == Module::Library {
            let mut ids = self.library.selected();
            ids.retain(|id| !self.library.is_missing(*id) && !self.library.is_video(*id));
            self.export_from_library(ids);
        } else if let Some(session) = &self.session {
            self.queue_export(vec![session.image_ref().id], None);
        }
    }

    /// Queue photos with the export preset of the current project.
    pub(crate) fn export_from_library(&mut self, ids: Vec<ImageId>) {
        let settings = self.current_project_settings();
        let preset = settings.and_then(|settings| settings.export_preset.clone());
        self.queue_export(ids, preset.as_deref());
    }

    /// Render the Export module: presets left, photos center, settings right.
    pub(crate) fn ui_export(&mut self, ui: &mut egui::Ui) {
        self.export_state.show();
        egui::Panel::left("export_presets")
            .default_size(190.0)
            .show(ui, |ui| self.ui_export_presets(ui));
        egui::Panel::right("export_settings")
            .default_size(300.0)
            .size_range(240.0..=500.0)
            .show(ui, |ui| self.ui_export_settings(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            // Another photo would look like it is exported.
            let open = self.session.as_ref().map(|session| session.image_ref().id);
            let is_queued = |id| self.export_state.queue().iter().any(|photo| photo.id == id);
            if open.is_some_and(is_queued) {
                let height = (ui.available_height() - QUEUE_HEIGHT).max(120.0);
                ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                    self.ui_canvas(ui);
                });
                ui.separator();
            }
            self.ui_export_queue(ui);
        });
    }

    fn ui_export_queue(&mut self, ui: &mut egui::Ui) {
        let count = self.export_state.queue().len();
        let header = if count == 1 {
            "1 photo queued".to_string()
        } else {
            format!("{count} photos queued")
        };
        ui.horizontal(|ui| {
            ui.strong(header);
            let button = egui::Button::new("Clear");
            let is_running = self.export_state.is_running();
            if count > 0 && ui.add_enabled(!is_running, button).clicked() {
                self.export_state.clear();
            }
        });
        ui.add_space(4.0);
        // The button above may have removed all photos.
        let count = self.export_state.queue().len();
        if count == 0 {
            ui.weak("No photos queued. Choose Export in Develop or the Library.");
            return;
        }
        let (mut shown, mut removed) = (Vec::new(), None);
        let layout = GridLayout::new(ui.available_width(), PHOTO_WIDTH, count);
        egui::ScrollArea::vertical()
            .id_salt("export_queue")
            .auto_shrink(false)
            .show_viewport(ui, |ui, viewport| {
                ui.set_height(layout.height());
                ui.set_width(ui.available_width());
                let origin = ui.max_rect().min;
                for index in layout.shown(viewport) {
                    let photo = &self.export_state.queue()[index];
                    shown.push(photo.id);
                    if self.ui_queued_photo(ui, photo, layout.rect(origin, index)) {
                        removed = Some(index);
                    }
                }
            });
        self.request_thumbnails(ui.ctx(), &shown);
        if let Some(index) = removed {
            self.export_state.remove_at(index);
        }
    }

    /// Render the thumbnail and the name of a queued photo. Returns whether to remove it.
    fn ui_queued_photo(&self, ui: &mut egui::Ui, queued: &QueuedPhoto, rect: Rect) -> bool {
        let id = queued.id;
        let visuals = ui.visuals();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, visuals.widgets.inactive.weak_bg_fill);
        let photo = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - FOOTER));
        let photo = photo.shrink(4.0);
        let thumbnails = &self.library.thumbnails;
        if let Some(texture) = thumbnails.get(id) {
            paint_texture(&painter, texture, photo, Color32::WHITE);
        } else if let Some(ThumbnailFailure::MissingCodec(missing)) = thumbnails.failure(id) {
            let hover = ui.scope_id().with((id, "missing_codec"));
            let weak = visuals.weak_text_color();
            paint_missing_codec(ui, &painter, photo, weak, hover, missing);
        } else if thumbnails.has_failed(id) || self.catalog.is_none() {
            paint_no_preview(&painter, photo, visuals.weak_text_color());
        }
        let line = Rect::from_min_max(pos2(rect.left(), rect.bottom() - FOOTER), rect.max);
        let label = egui::Label::new(egui::RichText::new(&queued.label).size(12.0));
        // Shows the whole name when hovered if it is too long.
        let mut line = ui.new_child(egui::UiBuilder::new().max_rect(line.shrink2(vec2(8.0, 0.0))));
        line.horizontal_centered(|ui| ui.add(label.truncate()));

        let is_running = self.export_state.is_running();
        if let Some(state) = &queued.state {
            let (text, color, details) = describe(state, is_running);
            let (corner, align) = (photo.left_bottom(), Align2::LEFT_BOTTOM);
            paint_badge(&painter, corner, align, text, color);
            if let Some(details) = details {
                let response = ui.interact(photo, ui.scope_id().with(id), Sense::hover());
                response.on_hover_text(details);
            }
        }
        if is_running {
            return false;
        }

        let size = vec2(20.0, 20.0);
        let corner = Rect::from_min_size(pos2(photo.right() - size.x, photo.top()), size);
        let button = egui::Button::new(egui::RichText::new("✖").size(11.0).color(Color32::WHITE))
            .fill(Color32::from_black_alpha(190));
        ui.push_id(id, |ui| ui.put(corner, button))
            .inner
            .on_hover_text("Remove from the queue. The photo stays in the library")
            .clicked()
    }

    fn ui_export_settings(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(8.0);
            self.ui_export_choices(ui);
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(4.0);
            if self.export_state.is_running() {
                self.ui_running_export(ui);
                return;
            }
            let ready =
                !self.export_state.queue().is_empty() && self.settings.export_folder.is_some();
            let button = ui.add_enabled(ready, egui::Button::new("Export"));
            let button = if ready {
                button.on_hover_text("Export the queued photos to the chosen folder")
            } else {
                button.on_hover_text("Queue photos and choose a destination folder first")
            };
            if button.clicked() {
                self.run_export(ui.ctx(), false);
            }
            self.ui_export_problems(ui, self.settings.export_folder.is_some());
        });
    }

    /// Render how photos are exported. The settings have the same choices.
    pub(crate) fn ui_export_choices(&mut self, ui: &mut egui::Ui) {
        let sections = [
            Self::ui_export_file_section,
            Self::ui_export_size_section,
            Self::ui_export_metadata_section,
            Self::ui_export_watermark_section,
            Self::ui_export_save_section,
        ];
        for (index, ui_section) in sections.into_iter().enumerate() {
            if index > 0 {
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
            }
            // The settings can be open at the same time.
            ui.push_id(index, |ui| ui_section(self, ui));
        }
    }

    fn ui_export_file_section(&mut self, ui: &mut egui::Ui) {
        ui.strong("File");
        ui.horizontal(|ui| {
            ui.label("Format");
            egui::ComboBox::from_id_salt("export format")
                .selected_text(format_label(self.settings.export_format))
                .show_ui(ui, |ui| {
                    ui_export_format_choices(ui, &mut self.settings.export_format);
                });
        });
        if matches!(
            self.settings.export_format,
            ImageFormat::Jpeg | ImageFormat::Webp | ImageFormat::Avif
        ) {
            ui.horizontal(|ui| {
                ui.label("Quality");
                ui.add(egui::Slider::new(
                    &mut self.settings.export_quality,
                    1..=100,
                ));
            });
        }
        if matches!(
            self.settings.export_format,
            ImageFormat::Png | ImageFormat::Tiff
        ) {
            ui.horizontal(|ui| {
                ui.label("Bit depth");
                ui.radio_value(&mut self.settings.export_16_bits, true, "16 bits");
                ui.radio_value(&mut self.settings.export_16_bits, false, "8 bits");
            });
        }
        self.ui_export_hdr(ui);
        // The files with light instead of colors always have the same.
        let has_choice =
            self.settings.export_format != ImageFormat::Avif || !self.settings.export_hdr;
        if has_choice {
            self.ui_export_color(ui);
        } else {
            ui.weak("Color space: Rec. 2020, 10 bits");
        }
    }

    /// Whether highlights are brighter than white in the files.
    fn ui_export_hdr(&mut self, ui: &mut egui::Ui) {
        let hint = match self.settings.export_format {
            ImageFormat::Jpeg => {
                "The file also contains the usual photo, so it looks right everywhere. Apps and \
                 screens with HDR show the brighter highlights (Ultra HDR, ISO 21496-1)."
            }
            ImageFormat::Avif => {
                "The file only contains the brighter photo (HDR10). Apps without HDR can show it \
                 too dark or too bright. JPEG files look right everywhere."
            }
            _ => return,
        };
        let is_possible = self.settings.can_export_hdr();
        ui.add_enabled_ui(is_possible, |ui| {
            let text = "HDR: highlights brighter than white";
            ui.checkbox(&mut self.settings.export_hdr, text)
                .on_hover_text(hint)
                .on_disabled_hover_text("Choose a color space instead of your own profile first");
        });
    }

    /// The color space of the files, or the user's own profile.
    fn ui_export_color(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Color space");
            let color = &mut self.settings.export_color_space;
            egui::ComboBox::from_id_salt("export color space")
                .selected_text(color.name())
                .truncate()
                .show_ui(ui, |ui| {
                    for color_space in ColorSpace::ALL {
                        let choice = ExportColor::Standard(color_space);
                        ui.selectable_value(color, choice, color_space.name());
                    }
                });
            if ui
                .button("Profile…")
                .on_hover_text(
                    "Use an ICC file for RGB or CMYK, for example the one of your print lab.",
                )
                .clicked()
            {
                self.choose_export_profile();
            }
        });
        let ExportColor::Profile(profile) = &mut self.settings.export_color_space else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label("Intent");
            egui::ComboBox::from_id_salt("export intent")
                .selected_text(profile.intent.name())
                .show_ui(ui, |ui| {
                    for intent in RenderingIntent::ALL {
                        ui.selectable_value(&mut profile.intent, intent, intent.name());
                    }
                })
                .response
                .on_hover_text(
                    "What happens to colors that cannot be printed. Perceptual compresses all \
                     colors to make room for them, and relative colorimetric only cuts them \
                     off. Profiles without tables always do the latter.",
                );
        });
        ui_black_point(ui, &mut profile.black_point_compensation);
    }

    fn choose_export_profile(&mut self) {
        let Some(path) = pick_profile() else {
            return;
        };
        // Another paper usually needs the same intent.
        let color = ExportColor::Profile(match &self.settings.export_color_space {
            ExportColor::Profile(profile) => PrinterProfile {
                path,
                ..profile.clone()
            },
            ExportColor::Standard(_) => PrinterProfile {
                path,
                intent: RenderingIntent::default(),
                black_point_compensation: true,
            },
        });
        // Better now than when the export starts.
        match OutputColor::new(&color) {
            Ok(output) => {
                self.settings.export_color_space = color;
                if output.is_cmyk() {
                    self.show_status("This profile is for CMYK. It works with JPEG and TIFF files");
                }
            }
            Err(e) => self.show_error("The profile cannot be used", &e),
        }
    }

    fn ui_export_size_section(&mut self, ui: &mut egui::Ui) {
        ui.strong("Size");
        ui.horizontal(|ui| {
            ui.label("Resize");
            egui::ComboBox::from_id_salt("export resize")
                .selected_text(resize_label(self.settings.export_resize))
                .show_ui(ui, |ui| {
                    for (target, label) in RESIZES {
                        ui.selectable_value(&mut self.settings.export_resize, target, label);
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label("Sharpen for");
            egui::ComboBox::from_id_salt("export sharpening")
                .selected_text(
                    self.settings
                        .export_sharpen_preset
                        .map_or("Off", SharpenPreset::name),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.settings.export_sharpen_preset, None, "Off");
                    for preset in [
                        SharpenPreset::Screen,
                        SharpenPreset::PrintGlossy,
                        SharpenPreset::PrintMatte,
                    ] {
                        ui.selectable_value(
                            &mut self.settings.export_sharpen_preset,
                            Some(preset),
                            preset.name(),
                        );
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label("Amount");
            ui.add_enabled(
                self.settings.export_sharpen_preset.is_some(),
                egui::Slider::new(&mut self.settings.export_sharpen_amount, 0.0..=100.0),
            );
        });
    }

    fn ui_export_metadata_section(&mut self, ui: &mut egui::Ui) {
        ui.strong("Metadata");
        if self.settings.export_format == ImageFormat::Dng {
            ui.weak(
                "A copy of the original keeps all of its metadata, including custom fields and location. Export metadata choices are not applied.",
            );
            return;
        }
        let definitions = match &self.catalog {
            Some(catalog) => match catalog.custom_field_definitions() {
                Ok(definitions) => definitions,
                Err(error) => {
                    self.show_error("Failed to list custom metadata fields", &error);
                    return;
                }
            },
            None => Vec::new(),
        };
        let metadata = &mut self.settings.export_metadata;
        ui.horizontal(|ui| {
            ui.label("Include");
            egui::ComboBox::from_id_salt("export metadata")
                .selected_text(metadata.choice.name())
                .show_ui(ui, |ui| {
                    for choice in MetadataChoice::ALL {
                        ui.selectable_value(&mut metadata.choice, choice, choice.name());
                    }
                });
        });
        if metadata.choice != MetadataChoice::Custom {
            return;
        }
        let parts = &mut metadata.custom;
        ui.checkbox(&mut parts.camera, "Camera, exposure, and date");
        ui.checkbox(&mut parts.location, "Location (GPS)");
        ui.checkbox(&mut parts.description, "Title and caption");
        ui.checkbox(&mut parts.comments, "Comments");
        ui.checkbox(&mut parts.copyright, "Copyright and creator");
        ui.checkbox(&mut parts.keywords, "Keywords");
        ui.checkbox(&mut parts.rating, "Rating and color label");
        ui.checkbox(&mut parts.edits, "Edits of Lumenark")
            .on_hover_text("Others could see how you edited the photo");
        ui.checkbox(
            &mut metadata.custom_fields.include,
            "Custom metadata fields",
        );
        if !metadata.custom_fields.include {
            return;
        }
        if definitions.is_empty() {
            ui.weak("No custom fields are defined in this catalog.");
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("Select all").clicked() {
                metadata.custom_fields.fields =
                    definitions.iter().map(|definition| definition.id).collect();
            }
            if ui.button("Select none").clicked() {
                metadata.custom_fields.fields.clear();
            }
        });
        egui::ScrollArea::vertical()
            .max_height(140.0)
            .show(ui, |ui| {
                for definition in &definitions {
                    let id = definition.id;
                    let mut selected = metadata.custom_fields.fields.contains(&id);
                    let label = format!("{} ({})", definition.name, definition.namespace);
                    if ui.checkbox(&mut selected, label).changed() {
                        if selected {
                            metadata.custom_fields.fields.insert(id);
                        } else {
                            metadata.custom_fields.fields.remove(&id);
                        }
                    }
                }
            });
    }

    fn ui_export_watermark_section(&mut self, ui: &mut egui::Ui) {
        ui.strong("Watermark");
        if self.settings.export_format == ImageFormat::Dng {
            ui.weak("A copy of the original has no watermark.");
        } else if self.export_project_watermark().is_some() {
            ui.weak("The project of these photos has its own watermark, which is used instead.");
        } else {
            self.settings.ui_watermark(ui);
        }
    }

    fn ui_export_save_section(&mut self, ui: &mut egui::Ui) {
        ui.strong("Save to");
        ui.horizontal(|ui| {
            ui.label("Folder");
            if ui.button("Choose…").clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
            {
                self.settings.export_folder = Some(folder);
            }
        });
        match &self.settings.export_folder {
            Some(path) => {
                ui.label(path.display().to_string());
            }
            None => {
                ui.weak("No folder chosen");
            }
        }
        ui.horizontal(|ui| {
            ui.label("If the file exists");
            egui::ComboBox::from_id_salt("export overwrite policy")
                .selected_text(policy_label(self.settings.export_overwrite_policy))
                .show_ui(ui, |ui| {
                    for (policy, label) in POLICIES {
                        ui.selectable_value(
                            &mut self.settings.export_overwrite_policy,
                            policy,
                            label,
                        );
                    }
                });
        });
    }
}

pub(crate) fn format_label(format: ImageFormat) -> &'static str {
    FORMATS
        .iter()
        .find(|(f, _)| *f == format)
        .map_or("Unknown", |(_, label)| *label)
}

/// The offered file formats. A format whose encoder is missing is disabled and shows the
/// guidance from the codec registry on hover. Execution checks the availability again before
/// writing a file.
fn ui_export_format_choices(ui: &mut egui::Ui, chosen: &mut ImageFormat) {
    let registry = lumenark_image::codec_registry();
    for (format, label) in FORMATS {
        match export_encoder_missing(&registry, format) {
            None => {
                ui.selectable_value(chosen, format, label);
            }
            Some(guidance) => {
                ui.add_enabled_ui(false, |ui| {
                    ui.selectable_value(chosen, format, label)
                        .on_disabled_hover_text(guidance);
                });
            }
        }
    }
}

/// The guidance for a format whose encoder is missing. Formats without a row, and formats whose
/// encoder is built in, installed, or a compatibility fallback, stay chooseable.
fn export_encoder_missing(
    registry: &[lumenark_core::CodecInfo],
    format: ImageFormat,
) -> Option<&str> {
    let exporting = &registry.iter().find(|row| row.format == format)?.exporting;
    (!exporting.status.is_usable()).then_some(exporting.detail.as_str())
}

pub(crate) fn resize_label(target: Option<ResizeTarget>) -> &'static str {
    RESIZES
        .iter()
        .find(|(t, _)| *t == target)
        .map_or("Custom", |(_, label)| *label)
}

fn policy_label(policy: OverwritePolicy) -> &'static str {
    POLICIES
        .iter()
        .find(|(p, _)| *p == policy)
        .map_or("Ask", |(_, label)| *label)
}

#[cfg(test)]
mod tests {
    use lumenark_core::{CodecAvailability, CodecCapability, CodecInfo};

    use super::*;

    fn row(format: ImageFormat, status: CodecAvailability) -> CodecInfo {
        CodecInfo {
            format,
            opening: CodecCapability::built_in("test"),
            exporting: CodecCapability::new(status, "test", "Install the encoder and restart"),
        }
    }

    #[test]
    fn missing_encoders_are_disabled_with_guidance() {
        let registry = vec![
            row(ImageFormat::Jpeg, CodecAvailability::BuiltIn),
            row(ImageFormat::Png, CodecAvailability::BuiltIn),
            row(ImageFormat::Tiff, CodecAvailability::BuiltIn),
            row(ImageFormat::Dng, CodecAvailability::BuiltIn),
            row(ImageFormat::Webp, CodecAvailability::Missing),
            // The bundled fallback keeps AVIF chooseable.
            row(ImageFormat::Avif, CodecAvailability::Fallback),
        ];
        for format in [
            ImageFormat::Jpeg,
            ImageFormat::Png,
            ImageFormat::Tiff,
            ImageFormat::Dng,
            ImageFormat::Avif,
        ] {
            assert_eq!(export_encoder_missing(&registry, format), None, "{format}");
        }
        assert_eq!(
            export_encoder_missing(&registry, ImageFormat::Webp),
            Some("Install the encoder and restart")
        );
        // A format without a row stays chooseable; execution checks again.
        let empty = Vec::new();
        assert_eq!(export_encoder_missing(&empty, ImageFormat::Webp), None);
    }
}
