//! Settings and panel layout that are kept until the next start.
//!
//! [`window`] shows them on pages, such as [`shortcut_settings`], [`theme_settings`],
//! [`ai_settings`], and [`collaboration`]. Pens and screens have their pages in [`crate::pen`]
//! and [`crate::screens`]. [`profiles`] switches between named sets of settings.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;

use eframe::egui;
use egui_dock::{DockState, NodeIndex};
use lumenark_core::{
    ExportColor, ImageFormat, OutputSharpening, PrinterProfile, RenderingIntent, ResizeTarget,
    SharpenPreset, WatermarkColor, WatermarkConfig, WatermarkPosition, WatermarkSettings,
};
use lumenark_image::{ImageError, supports_hdr};
use lumenark_services::theme::Theme;
use lumenark_services::{
    BackupSettings, BitDepth, EncodeOptions, ExportPreset, OutputColor, SidecarSettings,
};
use serde::{Deserialize, Deserializer, Serialize};
use tracing::warn;

use crate::app::Module;
use crate::develop::histogram::HistogramStyle;
use crate::develop::tabs::DevelopTab;
use crate::import::ImportSettings;
use crate::import::watch::WatchSettings;
use crate::pen::tablet_bar::SecondWindowSettings;
use crate::pen::tablet_keys::TabletKeys;
use crate::screens::hdr::HdrSettings;
use crate::screens::second_screen::SecondScreen;
use crate::screens::settings::ScreenColors;
use crate::settings::ai_settings::AiSettings;
use crate::settings::collaboration::CollaborationSettings;
use crate::tether::TetherSettings;

pub mod ai_settings;
pub mod codecs;
pub mod collaboration;
pub mod profiles;
pub mod shortcut_settings;
pub mod theme_settings;
pub mod window;

/// Dockable panel tabs. Canvas is NOT a dock tab — it is a fixed central panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    Tools,
    Layers,
}

/// Everything the user can set up in the app, except for edits.
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The settings profile that was used last.
    pub active_profile: Option<String>,
    /// What the app shows first.
    pub start_module: Module,
    pub theme: Theme,
    /// File format of exports.
    pub export_format: ImageFormat,
    /// JPEG quality of exports, from 1 to 100.
    #[serde(deserialize_with = "quality")]
    pub export_quality: u8,
    /// Whether PNG and TIFF exports have 16 bits per channel instead of 8.
    pub export_16_bits: bool,
    /// Whether JPEG and AVIF exports have highlights that are brighter than white.
    pub export_hdr: bool,
    pub export_color_space: ExportColor,
    /// Optional resize applied on export, before encoding.
    pub export_resize: Option<ResizeTarget>,
    /// Output sharpening preset for exports; None turns it off.
    pub export_sharpen_preset: Option<SharpenPreset>,
    /// Strength of output sharpening, from 0 to 100.
    pub export_sharpen_amount: f32,
    /// What to do when the export destination already exists.
    pub export_overwrite_policy: lumenark_services::OverwritePolicy,
    pub export_metadata: lumenark_core::ExportMetadata,
    /// Where exports are saved. It may not exist any more, for example on a removed drive.
    pub export_folder: Option<PathBuf>,
    /// The choice for all screens in earlier versions. sRGB was the default then, so it now means
    /// that nothing was chosen.
    pub screen: ScreenColors,
    /// What the user chose for single screens, by their ID. Others are automatic.
    pub screens: BTreeMap<String, ScreenColors>,
    /// Whether photos are brighter than white on screens with a high dynamic range.
    pub hdr: HdrSettings,
    pub soft_proof: SoftProofSettings,
    pub watermark: WatermarkSettings,
    pub ai: AiSettings,
    pub import: ImportSettings,
    pub pen: lumenark_services::PenSettings,
    pub second_window: SecondWindowSettings,
    /// Belongs to the computer, so it is not a part of settings profiles.
    pub second_screen: SecondScreen,
    /// The same.
    pub tablet_keys: TabletKeys,
    /// The display name for new comments. It belongs to this user, so it is not a part of
    /// settings profiles.
    #[serde(deserialize_with = "collaboration_or_default")]
    pub collaboration: CollaborationSettings,
    pub watch: WatchSettings,
    pub tether: TetherSettings,
    pub backup: BackupSettings,
    pub sidecars: SidecarSettings,
    /// For imported photos.
    pub description_template: lumenark_core::DescriptionTemplate,
    /// Whether the Develop module shows the photos of the library.
    pub show_filmstrip: bool,
    /// Whether the photos next to the open one are read before the user opens them.
    pub reads_ahead: bool,
    pub histogram_style: HistogramStyle,
    /// Whether new RAW photos start with sharpening and noise reduction.
    pub sharpens_new_raw: bool,
    /// Whether new RAW photos start with a corrected lens, if its profile is known.
    pub corrects_lens_of_new_raw: bool,
    /// Which tools the Develop module shows.
    #[serde(deserialize_with = "tab_or_default")]
    pub develop_tab: DevelopTab,
    /// Layout of the side panels.
    #[serde(deserialize_with = "dock_or_default")]
    pub dock: DockState<Tab>,
    /// Customizable keyboard shortcuts.
    pub shortcuts: crate::shortcuts::Shortcuts,
}

/// Soft proofing settings: simulating a printer profile in the preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoftProofSettings {
    /// Whether soft proofing is active.
    pub enabled: bool,
    /// Path of the printer ICC profile.
    pub profile: Option<PathBuf>,
    /// Rendering intent for the proof transform.
    pub intent: RenderingIntent,
    pub black_point_compensation: bool,
    /// Whether to highlight colors the printer cannot reproduce.
    pub gamut_warning: bool,
}

impl Default for SoftProofSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            profile: None,
            intent: RenderingIntent::default(),
            black_point_compensation: true,
            gamut_warning: false,
        }
    }
}

impl SoftProofSettings {
    /// `None` if no profile is chosen.
    pub fn printer(&self) -> Option<PrinterProfile> {
        Some(PrinterProfile {
            path: self.profile.clone()?,
            intent: self.intent,
            black_point_compensation: self.black_point_compensation,
        })
    }
}

/// The switch for black point compensation, which exports and soft proofs have.
pub(crate) fn ui_black_point(ui: &mut egui::Ui, is_on: &mut bool) {
    ui.checkbox(is_on, "Black point compensation")
        .on_hover_text(
            "Makes shadows a little lighter, because no print is as dark as a screen. Without it, \
         details in very dark shadows are lost. Perceptual tables of newer profiles (version 4) \
         always do this.",
        );
}

/// Resolve which watermark applies on export: the project's when it has one,
/// otherwise the global one when enabled with text.
pub(crate) fn resolve_watermark(
    project: Option<WatermarkConfig>,
    global: &WatermarkSettings,
) -> Option<WatermarkConfig> {
    if let Some(project) = project {
        return Some(project);
    }
    global.active().cloned()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            export_format: ImageFormat::Jpeg,
            export_quality: 90,
            export_16_bits: true,
            export_hdr: false,
            export_color_space: ExportColor::default(),
            export_resize: None,
            export_sharpen_preset: None,
            export_sharpen_amount: 30.0,
            export_overwrite_policy: lumenark_services::OverwritePolicy::Overwrite,
            export_metadata: lumenark_core::ExportMetadata::default(),
            export_folder: None,
            screen: ScreenColors::default(),
            screens: BTreeMap::new(),
            hdr: HdrSettings::default(),
            soft_proof: SoftProofSettings::default(),
            watermark: WatermarkSettings::default(),
            ai: AiSettings::default(),
            import: ImportSettings::default(),
            pen: Default::default(),
            second_window: SecondWindowSettings::default(),
            second_screen: SecondScreen::default(),
            tablet_keys: TabletKeys::default(),
            collaboration: CollaborationSettings::default(),
            watch: WatchSettings::default(),
            tether: TetherSettings::default(),
            backup: BackupSettings::default(),
            sidecars: SidecarSettings::default(),
            description_template: Default::default(),
            show_filmstrip: true,
            reads_ahead: true,
            histogram_style: HistogramStyle::default(),
            sharpens_new_raw: true,
            corrects_lens_of_new_raw: false,
            active_profile: None,
            start_module: Module::Library,
            develop_tab: DevelopTab::default(),
            dock: default_dock(),
            shortcuts: crate::shortcuts::Shortcuts::default(),
        }
    }
}

impl Settings {
    /// Whether the chosen format and colors can have highlights that are brighter than white.
    pub fn can_export_hdr(&self) -> bool {
        supports_hdr(self.export_format, &self.export_color_space)
    }

    /// The current export settings as a preset.
    pub fn export_preset(&self, name: String) -> ExportPreset {
        ExportPreset {
            name,
            description: String::new(),
            format: self.export_format,
            jpeg_quality: self.export_quality,
            is_16_bits: self.export_16_bits,
            is_hdr: self.export_hdr,
            color_space: self.export_color_space.clone(),
            resize: self.export_resize,
            output_sharpening: self.output_sharpening(),
            overwrite_policy: self.export_overwrite_policy,
            metadata: Some(self.export_metadata.clone()),
            watermark: Some(self.watermark.clone()),
            folder: self.export_folder.clone(),
        }
    }

    /// Use the values of a preset. What it does not contain stays.
    pub fn apply_export_preset(&mut self, preset: &ExportPreset) {
        self.export_format = preset.format;
        self.export_quality = preset.jpeg_quality;
        self.export_16_bits = preset.is_16_bits;
        self.export_hdr = preset.is_hdr;
        self.export_color_space = preset.color_space.clone();
        self.export_resize = preset.resize;
        self.export_sharpen_preset = preset.output_sharpening.map(|s| s.preset);
        if let Some(sharpening) = preset.output_sharpening {
            self.export_sharpen_amount = sharpening.amount;
        }
        self.export_overwrite_policy = preset.overwrite_policy;
        if let Some(metadata) = &preset.metadata {
            self.export_metadata = metadata.clone();
        }
        if let Some(watermark) = &preset.watermark {
            if watermark.active().is_some() {
                self.watermark = watermark.clone();
            } else {
                // Keeps the text for the next time.
                self.watermark.enabled = false;
            }
        }
        if let Some(folder) = &preset.folder {
            self.export_folder = Some(folder.clone());
        }
    }

    /// Controls for soft proofing. Returns whether the user changed them.
    pub fn ui_soft_proof(&mut self, ui: &mut egui::Ui) -> bool {
        let before = self.soft_proof.clone();

        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.soft_proof.enabled,
                "Show the photo as it would look printed",
            );
            if self.soft_proof.enabled {
                let name = self
                    .soft_proof
                    .profile
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "No profile".to_string());
                if ui
                    .button(format!("Profile: {name}"))
                    .on_hover_text("The ICC profile of the printer and paper, for RGB or CMYK")
                    .clicked()
                {
                    let file = rfd::FileDialog::new()
                        .add_filter("Color profiles", &["icc", "icm", "ICC", "ICM"])
                        .pick_file();
                    if let Some(path) = file {
                        self.soft_proof.profile = Some(path);
                    }
                }
            }
        });

        if self.soft_proof.enabled {
            ui.horizontal(|ui| {
                ui.label("Intent");
                egui::ComboBox::from_id_salt("proof intent")
                    .selected_text(self.soft_proof.intent.name())
                    .show_ui(ui, |ui| {
                        for intent in RenderingIntent::ALL {
                            ui.selectable_value(&mut self.soft_proof.intent, intent, intent.name());
                        }
                    });
                ui.checkbox(&mut self.soft_proof.gamut_warning, "Gamut warning")
                    .on_hover_text("Highlight colors the printer cannot reproduce.");
            });
            ui_black_point(ui, &mut self.soft_proof.black_point_compensation);
        }

        self.soft_proof != before
    }

    /// Controls for the global watermark. Returns whether the user changed them.
    pub fn ui_watermark(&mut self, ui: &mut egui::Ui) -> bool {
        let before = self.watermark.clone();
        ui.checkbox(&mut self.watermark.enabled, "Watermark on export")
            .on_hover_text("Applied to every export. A project watermark overrides this.");
        if self.watermark.enabled {
            ui_watermark_fields(ui, "global_watermark", &mut self.watermark.config);
        }
        self.watermark != before
    }

    /// Fails if the color profile cannot be used.
    pub fn encode_options(&self) -> Result<EncodeOptions, ImageError> {
        // Copies of the original keep their colors.
        let color = if self.export_format == ImageFormat::Dng {
            &ExportColor::default()
        } else {
            &self.export_color_space
        };
        let color = OutputColor::new(color)?;
        color.check_format(self.export_format)?;
        Ok(EncodeOptions {
            jpeg_quality: self.export_quality,
            color,
            bit_depth: if self.export_16_bits {
                BitDepth::Sixteen
            } else {
                BitDepth::Eight
            },
            is_hdr: self.export_hdr && self.can_export_hdr(),
        })
    }

    /// Output sharpening for an export, or None when it is off.
    pub fn output_sharpening(&self) -> Option<OutputSharpening> {
        self.export_sharpen_preset.map(|preset| OutputSharpening {
            preset,
            amount: self.export_sharpen_amount,
        })
    }
}

/// The editable fields of a text watermark, shared by the Settings window and
/// the project settings dialog. `id` keeps the widget ids unique per location.
pub(crate) fn ui_watermark_fields(ui: &mut egui::Ui, id: &str, config: &mut WatermarkConfig) {
    ui.horizontal(|ui| {
        ui.label("Text");
        ui.text_edit_singleline(&mut config.text);
    });
    ui.horizontal(|ui| {
        ui.label("Position");
        egui::ComboBox::from_id_salt((id, "position"))
            .selected_text(config.position.name())
            .show_ui(ui, |ui| {
                for position in WatermarkPosition::ALL {
                    ui.selectable_value(&mut config.position, position, position.name());
                }
            });
    });
    ui.horizontal(|ui| {
        ui.label("Size");
        ui.add(egui::Slider::new(&mut config.scale, 0.01..=0.15).suffix(" of width"));
    });
    ui.horizontal(|ui| {
        ui.label("Opacity");
        ui.add(egui::Slider::new(&mut config.opacity, 0.0..=1.0));
    });
    ui.horizontal(|ui| {
        ui.label("Color");
        for color in [WatermarkColor::White, WatermarkColor::Black] {
            ui.selectable_value(&mut config.color, color, color.name());
        }
    });
}

/// Layers above the settings of the selected one.
pub fn default_dock() -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Layers]);
    dock.main_surface_mut()
        .split_below(NodeIndex::root(), 0.3, vec![Tab::Tools]);
    dock
}

fn quality<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    Ok(u8::deserialize(deserializer)?.clamp(1, 100))
}

/// A damaged collaboration section must not damage the other settings.
fn collaboration_or_default<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<CollaborationSettings, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Versions of the app can have different tabs.
fn tab_or_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<DevelopTab, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Only the layout is lost if it comes from an incompatible version, or if it
/// lacks a panel, which could not be opened again.
fn dock_or_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<DockState<Tab>, D::Error> {
    let mut value = serde_json::Value::deserialize(deserializer)?;
    replace_missing_coordinates(&mut value);
    let is_complete = |dock: &DockState<Tab>| {
        let count = |tab| dock.iter_all_tabs().filter(|(_, t)| **t == tab).count();
        count(Tab::Tools) == 1 && count(Tab::Layers) == 1
    };
    let dock = serde_json::from_value(value).ok().filter(is_complete);
    Ok(dock.unwrap_or_else(|| {
        warn!("Panel layout is not usable, using the default");
        default_dock()
    }))
}

/// Panels that were never drawn have infinite coordinates, which JSON stores as
/// `null`. The actual ones are calculated when drawing.
fn replace_missing_coordinates(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => {
            for (name, field) in fields {
                if field.is_null() && (name == "x" || name == "y") {
                    *field = 0.into();
                }
                replace_missing_coordinates(field);
            }
        }
        serde_json::Value::Array(values) => {
            values.iter_mut().for_each(replace_missing_coordinates);
        }
        _ => {}
    }
}

/// The file that contains the settings.
pub struct SettingsFile {
    path: PathBuf,
    /// What the file contains, to write only changes.
    content: String,
}

impl SettingsFile {
    /// Read the settings. Uses defaults if there are none or they are damaged.
    pub fn load(path: PathBuf) -> (Self, Settings) {
        let content = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            if e.kind() != ErrorKind::NotFound {
                warn!(error = %e, "Failed to read settings");
            }
            String::new()
        });
        let mut settings = if content.is_empty() {
            Settings::default()
        } else {
            serde_json::from_str(&content).unwrap_or_else(|e| {
                warn!(error = %e, "Settings are damaged, using defaults");
                Settings::default()
            })
        };
        settings.ai.update_names();
        (Self { path, content }, settings)
    }

    /// Write the settings if they changed.
    pub fn save(&mut self, settings: &Settings) -> std::io::Result<()> {
        let content = serde_json::to_string_pretty(settings)?;
        if content != self.content {
            if let Some(folder) = self.path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(&self.path, &content)?;
            self.content = content;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use lumenark_services::theme::Palette;

    use lumenark_core::ColorSpace;

    use crate::settings::collaboration::os_default_name;

    use super::*;

    #[test]
    fn test_export_presets() {
        let mut settings = Settings {
            export_format: ImageFormat::Tiff,
            export_sharpen_preset: Some(SharpenPreset::PrintMatte),
            export_folder: Some("/prints".into()),
            ..Settings::default()
        };
        settings.watermark.enabled = true;
        settings.watermark.config.text = "Me".into();
        let mut saved = settings.export_preset("Prints".into());
        assert!(saved.is_used_in(&saved));

        let mut other = Settings::default();
        assert!(!saved.is_used_in(&other.export_preset(String::new())));
        other.apply_export_preset(&saved);
        assert!(saved.is_used_in(&other.export_preset(String::new())));
        assert_eq!(other.export_folder, settings.export_folder);

        // Built-in presets do not contain a watermark or folder.
        other.apply_export_preset(&lumenark_services::builtin_presets()[1]);
        assert_eq!(other.export_folder, settings.export_folder);
        assert_eq!(other.watermark, settings.watermark);

        // Turning the watermark off does not forget its text.
        saved.watermark = Some(WatermarkSettings::default());
        other.apply_export_preset(&saved);
        assert!(!other.watermark.enabled);
        assert_eq!(other.watermark.config.text, "Me");
        assert!(saved.is_used_in(&other.export_preset(String::new())));
    }

    #[test]
    fn test_settings_are_restored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new folder/settings.json");
        let (mut file, mut settings) = SettingsFile::load(path.clone());
        settings.theme = Theme::built_in(Palette::Light);
        settings.export_quality = 75;
        settings.show_filmstrip = false;
        settings.reads_ahead = false;
        settings.develop_tab = DevelopTab::Lens;
        settings.export_color_space = ExportColor::Standard(ColorSpace::AdobeRgb);
        settings.export_sharpen_preset = Some(SharpenPreset::PrintMatte);
        settings.export_sharpen_amount = 45.0;
        settings.screens = [("1", ScreenColors::Profile("screen.icc".into()))]
            .map(|(id, colors)| (id.to_string(), colors))
            .into();
        settings.dock = DockState::new(vec![Tab::Layers, Tab::Tools]);
        settings.collaboration.user_name = "Alice".into();
        settings.watermark = WatermarkSettings {
            enabled: true,
            config: WatermarkConfig {
                text: "© 2025 Name".into(),
                position: WatermarkPosition::BottomRight,
                scale: 0.05,
                opacity: 0.6,
                color: WatermarkColor::Black,
            },
        };
        file.save(&settings).unwrap();

        let (_, restored) = SettingsFile::load(path);
        assert_eq!(restored.theme, Theme::built_in(Palette::Light));
        assert_eq!(restored.export_quality, 75);
        assert!(!restored.show_filmstrip);
        assert!(!restored.reads_ahead);
        assert_eq!(restored.develop_tab, DevelopTab::Lens);
        assert_eq!(restored.export_color_space, settings.export_color_space);
        assert_eq!(
            restored.export_sharpen_preset,
            Some(SharpenPreset::PrintMatte)
        );
        assert_eq!(restored.export_sharpen_amount, 45.0);
        assert_eq!(restored.screens, settings.screens);
        assert_eq!(restored.collaboration.user_name, "Alice");
        assert_eq!(restored.watermark, settings.watermark);
        let tabs: Vec<_> = restored.dock.iter_all_tabs().map(|(_, tab)| *tab).collect();
        assert_eq!(tabs, [Tab::Layers, Tab::Tools]);
    }

    #[test]
    fn test_resolve_watermark_project_overrides_global() {
        let project = WatermarkConfig {
            text: "Project".into(),
            ..WatermarkConfig::default()
        };
        let global = WatermarkSettings {
            enabled: true,
            config: WatermarkConfig {
                text: "Global".into(),
                ..WatermarkConfig::default()
            },
        };
        // The project watermark wins.
        assert_eq!(
            resolve_watermark(Some(project.clone()), &global),
            Some(project)
        );
    }

    #[test]
    fn test_resolve_watermark_global_fallback() {
        let global = WatermarkSettings {
            enabled: true,
            config: WatermarkConfig {
                text: "Global".into(),
                ..WatermarkConfig::default()
            },
        };
        // No project watermark: the global one applies.
        assert_eq!(
            resolve_watermark(None, &global).map(|c| c.text),
            Some("Global".to_string())
        );
    }

    #[test]
    fn test_resolve_watermark_none() {
        // Global disabled.
        let disabled = WatermarkSettings {
            enabled: false,
            config: WatermarkConfig {
                text: "Global".into(),
                ..WatermarkConfig::default()
            },
        };
        assert_eq!(resolve_watermark(None, &disabled), None);
        // Global enabled but empty text.
        let empty = WatermarkSettings {
            enabled: true,
            config: WatermarkConfig::default(),
        };
        assert_eq!(resolve_watermark(None, &empty), None);
        // Neither project nor global.
        assert_eq!(resolve_watermark(None, &WatermarkSettings::default()), None);
    }

    #[test]
    fn test_output_sharpening_settings() {
        let mut settings = Settings::default();
        assert_eq!(settings.output_sharpening(), None);
        settings.export_sharpen_preset = Some(SharpenPreset::Screen);
        assert_eq!(
            settings.output_sharpening(),
            Some(OutputSharpening {
                preset: SharpenPreset::Screen,
                amount: 30.0,
            })
        );
    }

    #[test]
    fn test_collaboration_name() {
        let load = |content: &str| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            std::fs::write(&path, content).unwrap();
            SettingsFile::load(path).1
        };
        // A missing collaboration name is the OS default and does not affect other settings.
        let settings = load(r#"{"export_quality": 40}"#);
        assert_eq!(settings.export_quality, 40);
        assert_eq!(settings.collaboration.user_name, os_default_name());
        // An invalid stored name falls back safely and does not damage other settings.
        let settings = load(r#"{"export_quality": 40, "collaboration": {"user_name": ""}}"#);
        assert_eq!(settings.export_quality, 40);
        assert_eq!(settings.collaboration.user_name, os_default_name());
        let overlong = format!(
            r#"{{"collaboration": {{"user_name": "{}"}}}}"#,
            "a".repeat(129)
        );
        assert_eq!(load(&overlong).collaboration.user_name, os_default_name());
        // Control characters in a stored name are rejected (\u0007 is a JSON escape).
        let control = r#"{"collaboration": {"user_name": "A\u0007B"}}"#;
        assert_eq!(load(control).collaboration.user_name, os_default_name());
        // A collaboration section of the wrong kind does not damage other settings either.
        let settings = load(r#"{"export_quality": 40, "collaboration": 42}"#);
        assert_eq!(settings.export_quality, 40);
        assert_eq!(settings.collaboration.user_name, os_default_name());
        // A valid stored name is kept, trimmed.
        let settings = load(r#"{"collaboration": {"user_name": "  Alice  "}}"#);
        assert_eq!(settings.collaboration.user_name, "Alice");
    }

    #[test]
    fn test_damaged_settings() {
        let load = |content: &str| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            std::fs::write(&path, content).unwrap();
            SettingsFile::load(path).1
        };
        assert_eq!(load("{").export_quality, 90);
        assert_eq!(load(r#"{"export_quality": 0}"#).export_quality, 1);
        let other_tab = load(r#"{"export_quality": 40, "develop_tab": "Unknown"}"#);
        assert_eq!(other_tab.export_quality, 40);
        assert_eq!(other_tab.develop_tab, DevelopTab::Light);

        // An unusable layout does not affect other settings.
        let only_tools = serde_json::to_string(&DockState::new(vec![Tab::Tools])).unwrap();
        for dock in ["3", only_tools.as_str()] {
            let settings = load(&format!(r#"{{"export_quality": 50, "dock": {dock}}}"#));
            assert_eq!(settings.export_quality, 50);
            assert_eq!(settings.dock.iter_all_tabs().count(), 2);
        }
    }
}
