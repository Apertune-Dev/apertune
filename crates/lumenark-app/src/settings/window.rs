//! The window with all settings, divided into pages.

use eframe::egui;
use lumenark_services::{use_starting_detail, use_starting_lens};

use crate::app::{LumenarkApp, Module};
use crate::settings::collaboration::CollaborationEditor;
use crate::settings::default_dock;
use crate::settings::shortcut_settings::ShortcutEditor;

const PAGE_LIST_WIDTH: f32 = 130.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    #[default]
    General,
    Appearance,
    Import,
    Metadata,
    Collaboration,
    Color,
    Pen,
    Export,
    Codecs,
    Backup,
    Ai,
    Plugins,
    Shortcuts,
}

impl SettingsPage {
    const ALL: [Self; 13] = [
        Self::General,
        Self::Appearance,
        Self::Import,
        Self::Metadata,
        Self::Collaboration,
        Self::Color,
        Self::Pen,
        Self::Export,
        Self::Codecs,
        Self::Backup,
        Self::Ai,
        Self::Plugins,
        Self::Shortcuts,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Import => "Import",
            Self::Metadata => "Metadata",
            Self::Collaboration => "Collaboration",
            Self::Color => "Screen and print",
            Self::Pen => "Pen and tablet",
            Self::Export => "Export",
            Self::Codecs => "Codecs",
            Self::Backup => "Backup",
            Self::Ai => "AI",
            Self::Plugins => "Plugins",
            Self::Shortcuts => "Shortcuts",
        }
    }
}

#[derive(Default)]
pub(crate) struct SettingsWindow {
    is_open: bool,
    page: SettingsPage,
    pub shortcuts: ShortcutEditor,
    pub collaboration: CollaborationEditor,
}

impl SettingsWindow {
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Whether the user looks at this page.
    pub fn shows(&self, page: SettingsPage) -> bool {
        self.is_open && self.page == page
    }

    pub fn close(&mut self) {
        self.is_open = false;
    }

    /// Open a page, or the last one.
    pub fn open(&mut self, page: Option<SettingsPage>) {
        self.is_open = true;
        self.page = page.unwrap_or(self.page);
        self.shortcuts.cancel();
        self.collaboration.cancel();
    }
}

/// Windows open in the middle instead of in a corner.
pub(crate) fn centered<'a>(window: egui::Window<'a>, ctx: &egui::Context) -> egui::Window<'a> {
    window
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
}

/// Render the title of a group of settings.
pub(crate) fn title(ui: &mut egui::Ui, text: &str) {
    ui.strong(text);
    ui.add_space(2.0);
}

/// Render the title of another group on the same page.
pub(crate) fn next_title(ui: &mut egui::Ui, text: &str) {
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    title(ui, text);
}

impl LumenarkApp {
    /// Render the settings if they are open.
    pub(crate) fn ui_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_window.is_open {
            return;
        }
        let mut is_open = true;
        let space = ctx.content_rect().size();
        let size = egui::vec2(700.0, 540.0).min(space - egui::vec2(40.0, 90.0));
        let window = egui::Window::new("Settings")
            .open(&mut is_open)
            .collapsible(false)
            .resizable(true)
            .default_size(size)
            .min_size(egui::vec2(480.0, 260.0).min(size));
        centered(window, ctx).show(ctx, |ui| {
            // Content must not widen the window, or it would grow with every frame.
            let area = ui.available_rect_before_wrap();
            ui.allocate_rect(area, egui::Sense::hover());
            let (list, content) = area.split_left_right_at_x(area.left() + PAGE_LIST_WIDTH);
            let content = content.with_min_x(content.left() + 16.0);
            let layout = egui::Layout::top_down_justified(egui::Align::Min);
            let mut left = ui.new_child(egui::UiBuilder::new().max_rect(list).layout(layout));
            self.ui_page_list(&mut left);
            let line = ui.visuals().widgets.noninteractive.bg_stroke;
            ui.painter()
                .vline(content.left() - 8.0, area.y_range(), line);
            let mut right = ui.new_child(egui::UiBuilder::new().max_rect(content));
            let page = self.settings_window.page;
            egui::ScrollArea::vertical()
                .id_salt(page.name())
                .auto_shrink(false)
                .show(&mut right, |ui| {
                    self.ui_settings_page(ui, page);
                    ui.add_space(8.0);
                });
        });
        self.settings_window.is_open = is_open;
        if !is_open {
            self.settings_window.shortcuts.cancel();
            self.settings_window.collaboration.cancel();
            self.plugin_window.forget();
        }
    }

    fn ui_page_list(&mut self, ui: &mut egui::Ui) {
        let window = &mut self.settings_window;
        for page in SettingsPage::ALL {
            let button = egui::Button::selectable(window.page == page, page.name());
            if ui.add(button.min_size(egui::vec2(0.0, 26.0))).clicked() {
                window.page = page;
                window.shortcuts.cancel();
                window.collaboration.cancel();
            }
        }
    }

    fn ui_settings_page(&mut self, ui: &mut egui::Ui, page: SettingsPage) {
        match page {
            SettingsPage::General => self.ui_general_page(ui),
            SettingsPage::Appearance => self.ui_appearance_page(ui),
            SettingsPage::Import => self.ui_import_page(ui),
            SettingsPage::Metadata => {
                title(ui, "Creator and copyright");
                self.ui_template_settings(ui);
                next_title(ui, "XMP sidecars");
                self.ui_sidecar_settings(ui);
            }
            SettingsPage::Collaboration => self.ui_collaboration_page(ui),
            SettingsPage::Color => {
                title(ui, "Colors of the screen");
                let mut screens = vec![self.main_screen.screen().clone()];
                if self.has_second_window() {
                    screens.push(self.second_window.screen.screen().clone());
                    screens.dedup_by(|a, b| a.id == b.id);
                }
                if self.settings.ui_screens(ui, &screens) {
                    self.apply_screen();
                }
                next_title(ui, "High dynamic range");
                if self.ui_hdr_settings(ui) {
                    self.save_settings();
                }
                next_title(ui, "Soft proof");
                if self.settings.ui_soft_proof(ui) {
                    self.apply_soft_proof();
                    self.save_settings();
                }
            }
            SettingsPage::Pen => self.ui_pen_page(ui),
            SettingsPage::Export => {
                ui.weak(
                    "These are the same choices as in Export. They are used for every photo that \
                     is exported without a preset.",
                );
                ui.add_space(8.0);
                self.ui_export_choices(ui);
            }
            SettingsPage::Backup => self.ui_backup_page(ui),
            SettingsPage::Codecs => self.ui_codecs_page(ui),
            SettingsPage::Ai => self.ui_ai_settings(ui),
            SettingsPage::Plugins => self.ui_plugins(ui),
            SettingsPage::Shortcuts => self.ui_shortcuts(ui),
        }
    }

    fn ui_general_page(&mut self, ui: &mut egui::Ui) {
        title(ui, "Settings profile");
        ui.weak("Different sets of settings, for example for home and for a studio.");
        self.ui_settings_profiles(ui);

        next_title(ui, "Start with");
        ui.horizontal(|ui| {
            let start = &mut self.settings.start_module;
            ui.selectable_value(start, Module::Library, "Library");
            ui.selectable_value(start, Module::Develop, "Develop");
        });

        next_title(ui, "Develop");
        let text = "Show the filmstrip below the photo";
        ui.checkbox(&mut self.settings.show_filmstrip, text);
        let text = "Read the next and previous photo in advance";
        ui.checkbox(&mut self.settings.reads_ahead, text)
            .on_hover_text("They open faster, but need up to 1 GB of memory");
        ui.horizontal(|ui| {
            ui.label("Histogram");
            self.settings.histogram_style.ui(ui);
        });
        let hint = "Put the panels beside the photo back to where they were at first";
        if ui
            .button("Restore panel layout")
            .on_hover_text(hint)
            .clicked()
        {
            self.settings.dock = default_dock();
            self.show_status("The panels are back at their first places");
        }
    }

    fn ui_import_page(&mut self, ui: &mut egui::Ui) {
        ui.weak("What is suggested when you import photos. You can change it every time.");
        ui.add_space(8.0);
        title(ui, "Import photos");
        self.settings.import.ui(ui);
        next_title(ui, "New RAW photos");
        let text = "Start with sharpening and noise reduction";
        let hint = "Cameras do the same to their JPEG photos. The noise reduction depends on the \
                    ISO value. Photos that are in the library already do not change.";
        let choice = ui.checkbox(&mut self.settings.sharpens_new_raw, text);
        if choice.on_hover_text(hint).changed() {
            use_starting_detail(self.settings.sharpens_new_raw);
        }
        let hint = "Uses the lens database, or what the camera stored in the photo. Photos that \
                    are in the library already do not change.";
        let corrects_lens = &mut self.settings.corrects_lens_of_new_raw;
        let choice = ui.checkbox(corrects_lens, "Start with a corrected lens");
        if choice.on_hover_text(hint).changed() {
            use_starting_lens(self.settings.corrects_lens_of_new_raw);
        }
        next_title(ui, "Watched folder");
        self.settings.watch.ui_source(ui);
        ui.add_space(4.0);
        ui.label("Files");
        self.settings.watch.ui_files(ui);
        ui.add_space(4.0);
        // Tethered sessions use this as well.
        self.settings.watch.ui_shows_photos(ui);
        #[cfg(not(windows))]
        {
            next_title(ui, "Tethered sessions");
            self.settings.tether.ui(ui);
        }
    }
}
