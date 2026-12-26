//! The Codecs page: which provider opens and exports each format (ADR-048).
//!
//! Provider state belongs to this computer, not to a settings profile, so nothing here is
//! persisted.

use eframe::egui;
use lumenark_core::{CodecAvailability, CodecCapability, ImageFormat};

use crate::app::LumenarkApp;

/// Names as photographers know them, not as file extensions.
fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Png => "PNG",
        ImageFormat::Tiff => "TIFF",
        ImageFormat::Webp => "WebP",
        ImageFormat::Jxl => "JPEG XL",
        ImageFormat::Avif => "AVIF",
        ImageFormat::Heic => "HEIC",
        ImageFormat::Cr2 => "Canon CR2",
        ImageFormat::Cr3 => "Canon CR3",
        ImageFormat::Nef => "Nikon NEF",
        ImageFormat::Arw => "Sony ARW",
        ImageFormat::Dng => "DNG",
        ImageFormat::Raf => "Fujifilm RAF",
        ImageFormat::Nrw => "Nikon NRW",
        ImageFormat::Srw => "Samsung SRW",
        ImageFormat::Orf => "Olympus ORF",
        ImageFormat::Rw2 => "Panasonic RW2",
        ImageFormat::Pef => "Pentax PEF",
        ImageFormat::Video => "Video",
    }
}

fn status_color(ui: &egui::Ui, status: CodecAvailability) -> egui::Color32 {
    match status {
        CodecAvailability::Missing => ui.visuals().error_fg_color,
        CodecAvailability::Fallback => ui.visuals().warn_fg_color,
        CodecAvailability::NotOffered => ui.visuals().weak_text_color(),
        CodecAvailability::BuiltIn | CodecAvailability::Available => ui.visuals().text_color(),
    }
}

impl LumenarkApp {
    pub(crate) fn ui_codecs_page(&mut self, ui: &mut egui::Ui) {
        ui.weak(
            "JPEG, PNG, TIFF, and RAW photos are built in. HEIC, AVIF, WebP, and JPEG XL use \\n\
             the codec libraries installed on this computer, so what opens depends on what is \\n\
             installed. Apple ProRAW has its own JPEG XL decoder inside Lumenark and does not \\n\
             need libjxl. After installing a codec, press Rescan.",
        );
        ui.add_space(8.0);
        let hint = "Load the codec libraries again, for example after installing one";
        if ui.button("Rescan").on_hover_text(hint).clicked() {
            lumenark_image::rescan_codecs();
            self.library.thumbnails.invalidate_all();
            self.show_status("The codec libraries were scanned again");
        }
        ui.add_space(8.0);

        egui::Grid::new("codec_providers")
            .num_columns(4)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.strong("Format");
                ui.strong("Operation");
                ui.strong("Status");
                ui.strong("Provider and guidance");
                ui.end_row();
                for row in lumenark_image::codec_registry() {
                    for (index, (operation, capability)) in
                        [("Opening", &row.opening), ("Exporting", &row.exporting)]
                            .into_iter()
                            .enumerate()
                    {
                        // The format name only appears on the first of its two rows.
                        if index == 0 {
                            ui.label(format_name(row.format));
                        } else {
                            ui.label("");
                        }
                        ui.label(operation);
                        ui.colored_label(
                            status_color(ui, capability.status),
                            capability.status.name(),
                        );
                        Self::ui_provider(ui, capability);
                        ui.end_row();
                    }
                }
            });
    }

    fn ui_provider(ui: &mut egui::Ui, capability: &CodecCapability) {
        ui.vertical(|ui| {
            ui.label(&capability.provider);
            if !capability.detail.is_empty() {
                ui.weak(&capability.detail);
            }
        });
    }
}
