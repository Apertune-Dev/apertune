//! Switching between named sets of settings.

use std::path::PathBuf;

use eframe::egui;
use lumenark_services::{
    PROFILE_EXTENSION, PresetStore, SettingsProfile, free_profile_name, set_default_profile,
};
use tracing::warn;

use crate::app::LumenarkApp;
use crate::settings::Settings;
use crate::settings::window::SettingsPage;

/// Not a part of profiles.
const WITHOUT: [&str; 4] = [
    "active_profile",
    "second_screen",
    "tablet_keys",
    "collaboration",
];
/// Changes all the time while working, which is no reason to update a profile.
const IGNORED: [&str; 3] = ["dock", "develop_tab", "show_filmstrip"];

pub(crate) struct SettingsProfiles {
    store: PresetStore<SettingsProfile>,
    /// Asks for a name.
    naming: Option<Naming>,
    /// The settings before the last switch, to get them back.
    previous: Option<Box<Settings>>,
    /// What does not work on this computer.
    problems: Vec<String>,
}

struct Naming {
    name: String,
    /// The profile to rename. `None` saves the current settings.
    renamed: Option<String>,
    has_focus: bool,
}

enum ProfileAction {
    Switch(String),
    Undo,
    AskToSave,
    Save(String),
    AskToRename(String),
    Rename(String, String),
    Delete(String),
    StartWith(Option<String>),
    Export(String),
    Import,
}

impl SettingsProfiles {
    pub fn load(path: PathBuf) -> Self {
        Self {
            store: PresetStore::load(path),
            naming: None,
            previous: None,
            problems: Vec::new(),
        }
    }

    /// The settings to start with.
    pub fn at_start(&self, settings: Settings) -> Settings {
        let Some(profile) = self.store.presets().iter().find(|p| p.is_default) else {
            return settings;
        };
        match profile.apply(&settings) {
            Ok((applied, rejected)) => {
                if !rejected.is_empty() {
                    warn!(?rejected, "Settings of the profile cannot be used");
                }
                Settings {
                    active_profile: Some(profile.name.clone()),
                    ..applied
                }
            }
            Err(e) => {
                warn!(error = %e, "Failed to start with the profile");
                settings
            }
        }
    }
}

impl LumenarkApp {
    /// Render the profiles in the app menu.
    pub(crate) fn ui_profile_menu(&mut self, ui: &mut egui::Ui) {
        let mut action = None;
        ui.menu_button("Settings profile", |ui| {
            let active = self.settings.active_profile.as_deref();
            for profile in self.settings_profiles.store.presets() {
                let is_active = active == Some(&profile.name);
                if ui.selectable_label(is_active, &profile.name).clicked() {
                    action = Some(ProfileAction::Switch(profile.name.clone()));
                }
            }
            if !self.settings_profiles.store.presets().is_empty() {
                ui.separator();
            }
            if ui.button("Save as profile…").clicked() {
                self.settings_window.open(Some(SettingsPage::General));
                action = Some(ProfileAction::AskToSave);
            }
        });
        self.run_profile_action(ui.ctx(), action);
    }

    /// Render the section in the settings.
    pub(crate) fn ui_settings_profiles(&mut self, ui: &mut egui::Ui) {
        let active = self.settings.active_profile.clone();
        let profile = active.and_then(|name| self.settings_profiles.store.find(&name));
        let is_changed = profile.is_some_and(|p| !p.is_used_in(&self.settings, &IGNORED));
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let mut text = profile.map_or("None", |profile| &profile.name).to_string();
            if is_changed {
                text += " (changed)";
            }
            egui::ComboBox::from_id_salt("settings profile")
                .selected_text(text)
                .show_ui(ui, |ui| {
                    let all = self.settings_profiles.store.presets();
                    if all.is_empty() {
                        ui.weak("No profiles yet");
                    }
                    for other in all {
                        let is_active = profile.is_some_and(|profile| profile.name == other.name);
                        if ui.selectable_label(is_active, &other.name).clicked() {
                            action = Some(ProfileAction::Switch(other.name.clone()));
                        }
                    }
                });
            if ui
                .button("Save as…")
                .on_hover_text("Save all settings and the layout of the panels under a name")
                .clicked()
            {
                action = Some(ProfileAction::AskToSave);
            }
            if let Some(profile) = profile {
                action = ui_profile_buttons(ui, profile, is_changed).or(action.take());
            }
            if ui
                .button("Import…")
                .on_hover_text("Add a profile from a file, and use it")
                .clicked()
            {
                action = Some(ProfileAction::Import);
            }
            if self.settings_profiles.previous.is_some()
                && ui
                    .button("Undo switch")
                    .on_hover_text("Get the settings back that you had before")
                    .clicked()
            {
                action = Some(ProfileAction::Undo);
            }
        });
        if let Some(profile) = profile {
            let mut is_default = profile.is_default;
            let text = "Always start with this profile";
            let hint = "Changes of the settings are then only kept if you update the profile";
            if ui
                .checkbox(&mut is_default, text)
                .on_hover_text(hint)
                .changed()
            {
                let name = is_default.then(|| profile.name.clone());
                action = Some(ProfileAction::StartWith(name));
            }
        }
        action = self.ui_profile_name(ui).or(action);
        for problem in &self.settings_profiles.problems {
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        }
        self.run_profile_action(ui.ctx(), action);
    }

    /// Render the field for a name, if one is needed.
    fn ui_profile_name(&mut self, ui: &mut egui::Ui) -> Option<ProfileAction> {
        let SettingsProfiles { store, naming, .. } = &mut self.settings_profiles;
        let dialog = naming.as_mut()?;
        let mut action = None;
        let mut is_done = false;
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut dialog.name).hint_text("Name");
            let field = ui.add(field.desired_width(160.0));
            if !std::mem::replace(&mut dialog.has_focus, true) {
                field.request_focus();
            }
            let name = dialog.name.trim();
            let exists = store.find(name).is_some();
            let is_enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let (label, is_allowed) = match &dialog.renamed {
                Some(old) => ("Rename", !exists || old == name),
                None if exists => ("Replace", true),
                None => ("Save", true),
            };
            let is_allowed = is_allowed && !name.is_empty();
            let button = ui.add_enabled(is_allowed, egui::Button::new(label));
            if button.clicked() || (is_enter && is_allowed) {
                action = Some(match dialog.renamed.take() {
                    Some(old) => ProfileAction::Rename(old, name.to_string()),
                    None => ProfileAction::Save(name.to_string()),
                });
            }
            is_done = ui.button("Cancel").clicked();
        });
        if action.is_some() || is_done {
            *naming = None;
        }
        action
    }

    fn run_profile_action(&mut self, ctx: &egui::Context, action: Option<ProfileAction>) {
        let Some(action) = action else { return };
        self.settings_profiles.problems.clear();
        self.settings_profiles.naming = None;
        let ask = |name: &str, renamed| Naming {
            name: name.to_string(),
            renamed,
            has_focus: false,
        };
        let profiles = &mut self.settings_profiles;
        match action {
            ProfileAction::Switch(name) => {
                if let Some(profile) = profiles.store.find(&name).cloned() {
                    self.switch_profile(ctx, &profile);
                }
            }
            ProfileAction::Undo => {
                if let Some(previous) = profiles.previous.take() {
                    self.use_settings(ctx, *previous);
                    self.show_status("The previous settings are back");
                }
            }
            ProfileAction::AskToSave => profiles.naming = Some(ask("", None)),
            ProfileAction::AskToRename(name) => {
                profiles.naming = Some(ask(&name, Some(name.clone())));
            }
            ProfileAction::Save(name) => self.save_profile(name),
            ProfileAction::Rename(old, new) => {
                if profiles.store.rename(&old, &new) {
                    if self.settings.active_profile.as_ref() == Some(&old) {
                        self.settings.active_profile = Some(new.clone());
                    }
                    self.save_profiles(format!("Renamed the profile to “{new}”"));
                }
            }
            ProfileAction::Delete(name) => {
                profiles.store.remove(&name);
                // The settings stay as they are.
                self.settings.active_profile = None;
                self.save_profiles(format!("Deleted the profile “{name}”"));
            }
            ProfileAction::StartWith(name) => {
                set_default_profile(&mut profiles.store, name.as_deref());
                self.save_profiles(match name {
                    Some(name) => format!("Lumenark starts with the profile “{name}”"),
                    None => "Lumenark starts with the last settings".into(),
                });
            }
            ProfileAction::Export(name) => self.export_profile(&name),
            ProfileAction::Import => self.import_profile(ctx),
        }
    }

    fn switch_profile(&mut self, ctx: &egui::Context, profile: &SettingsProfile) {
        let (settings, rejected) = match profile.apply(&self.settings) {
            Ok(applied) => applied,
            Err(e) => return self.show_error("Failed to use the profile", &e),
        };
        let settings = Settings {
            active_profile: Some(profile.name.clone()),
            ..settings
        };
        let (previous, problem) = self.use_settings(ctx, settings);
        self.settings_profiles.previous = Some(Box::new(previous));
        self.settings_profiles.problems.extend(problem);
        if !rejected.is_empty() {
            let names = rejected.join(", ").replace('_', " ");
            let problem = format!("This version of Lumenark cannot use: {names}");
            self.settings_profiles.problems.push(problem);
        }
        self.show_status(format!("Settings of “{}” are used", profile.name));
    }

    /// Save the current settings, and replace a profile with the same name.
    fn save_profile(&mut self, name: String) {
        let mut profile = match SettingsProfile::new(name, &self.settings, &WITHOUT) {
            Ok(profile) => profile,
            Err(e) => return self.show_error("Failed to save the profile", &e),
        };
        let store = &mut self.settings_profiles.store;
        profile.is_default = store.find(&profile.name).is_some_and(|old| old.is_default);
        self.settings.active_profile = Some(profile.name.clone());
        let message = format!("Saved the profile “{}”", profile.name);
        store.upsert(profile);
        self.save_profiles(message);
    }

    fn save_profiles(&mut self, message: String) {
        self.save_settings();
        match self.settings_profiles.store.save() {
            Ok(()) => self.show_status(message),
            Err(e) => self.show_error("Failed to save the profiles", &e),
        }
    }

    fn export_profile(&mut self, name: &str) {
        let Some(profile) = self.settings_profiles.store.find(name) else {
            return;
        };
        let Some(path) = choose_new_file(name) else {
            return;
        };
        match profile.export(&path) {
            Ok(()) => self.show_status(format!("Exported to {}", path.display())),
            Err(e) => self.show_error("Failed to export the profile", &e),
        }
    }

    /// Add a profile from a file, and use it.
    fn import_profile(&mut self, ctx: &egui::Context) {
        let Some(path) = choose_file() else { return };
        let (mut profile, missing) = match SettingsProfile::import(&path, &self.settings) {
            Ok(imported) => imported,
            Err(e) => return self.show_error("Failed to import the profile", &e),
        };
        let store = &mut self.settings_profiles.store;
        profile.name = free_profile_name(store, &profile.name);
        store.upsert(profile.clone());
        let message = format!("Imported the profile “{}”", profile.name);
        self.switch_profile(ctx, &profile);
        if !missing.is_empty() {
            let problems = &mut self.settings_profiles.problems;
            problems.push("Not on this computer, so your own setting stays:".into());
            problems.extend(missing);
        }
        self.save_profiles(message);
    }
}

/// Render what can be done with the active profile.
fn ui_profile_buttons(
    ui: &mut egui::Ui,
    profile: &SettingsProfile,
    is_changed: bool,
) -> Option<ProfileAction> {
    let name = &profile.name;
    let mut action = None;
    if ui
        .add_enabled(is_changed, egui::Button::new("Update"))
        .on_hover_text(format!("Save the current settings in “{name}”"))
        .on_disabled_hover_text("The settings are the same as in the profile")
        .clicked()
    {
        action = Some(ProfileAction::Save(name.clone()));
    }
    ui.menu_button("More", |ui| {
        if ui.button("Rename…").clicked() {
            action = Some(ProfileAction::AskToRename(name.clone()));
        }
        let hint = "Save it as a file for another computer. It contains your creator and \
                    copyright texts, and the names of folders, but not the settings for backups";
        if ui.button("Export…").on_hover_text(hint).clicked() {
            action = Some(ProfileAction::Export(name.clone()));
        }
        if ui
            .button("Delete")
            .on_hover_text("The current settings stay as they are")
            .clicked()
        {
            action = Some(ProfileAction::Delete(name.clone()));
        }
    });
    action
}

fn choose_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Settings profiles", &[PROFILE_EXTENSION])
        .pick_file()
}

fn choose_new_file(name: &str) -> Option<PathBuf> {
    // Names can have characters that are not allowed in files.
    let is_safe = |c: char| c.is_alphanumeric() || " -_".contains(c);
    let name: String = name
        .chars()
        .map(|c| if is_safe(c) { c } else { '_' })
        .collect();
    rfd::FileDialog::new()
        .add_filter("Settings profiles", &[PROFILE_EXTENSION])
        .set_file_name(format!("{name}.{PROFILE_EXTENSION}"))
        .save_file()
}

#[cfg(test)]
mod tests {
    use lumenark_services::theme::{Palette, Theme};

    use super::*;

    #[test]
    fn test_start_with_the_default_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut profiles = SettingsProfiles::load(dir.path().join("profiles.json"));
        let saved = Settings {
            theme: Theme::built_in(Palette::Light),
            export_quality: 61,
            active_profile: Some("Other".into()),
            ..Settings::default()
        };
        let profile = SettingsProfile::new("Light".into(), &saved, &WITHOUT).unwrap();
        assert!(profile.is_used_in(&saved, &IGNORED));
        profiles.store.upsert(profile);
        let started = profiles.at_start(Settings::default());
        assert_eq!(started.export_quality, Settings::default().export_quality);

        set_default_profile(&mut profiles.store, Some("Light"));
        profiles.store.save().unwrap();
        let profiles = SettingsProfiles::load(dir.path().join("profiles.json"));
        let started = profiles.at_start(Settings::default());
        assert_eq!(started.export_quality, 61);
        assert!(started.theme == Theme::built_in(Palette::Light));
        assert_eq!(started.active_profile.as_deref(), Some("Light"));
        // Also after reading it from the file.
        assert!(profiles.store.presets()[0].is_used_in(&started, &IGNORED));
    }

    /// The collaboration name is personal: profiles neither contain nor switch it.
    #[test]
    fn test_collaboration_is_not_a_profile_setting() {
        let mut settings = Settings::default();
        settings.collaboration.user_name = "Alice".into();
        let profile = SettingsProfile::new("A".into(), &settings, &WITHOUT).unwrap();
        assert!(!profile.settings.contains_key("collaboration"));

        let mut other = Settings::default();
        other.collaboration.user_name = "Bob".into();
        // A different name does not mark the profile as changed.
        assert!(profile.is_used_in(&other, &IGNORED));
        // Applying the profile keeps the current name.
        let (applied, rejected) = profile.apply(&other).unwrap();
        assert!(rejected.is_empty());
        assert_eq!(applied.collaboration.user_name, "Bob");
    }

    /// Exporting relies on the names of settings.
    #[test]
    fn test_paths_exist_in_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.lumprofile");
        let missing = "/does/not/exist".to_string();
        let mut settings = Settings {
            screen: crate::screens::settings::ScreenColors::Profile(missing.clone().into()),
            export_folder: Some(missing.clone().into()),
            ..Settings::default()
        };
        settings.soft_proof.enabled = true;
        settings.soft_proof.profile = Some(missing.clone().into());
        settings.import.destination = missing.clone();
        settings.watch.folder = missing.clone();
        settings.watch.destination.clone_from(&missing);
        // Windows has no tethering.
        #[cfg(unix)]
        settings.tether.folder.clone_from(&missing);
        let expected = if cfg!(unix) { 7 } else { 6 };
        settings.ai.cloud_warning_acknowledged = true;
        let profile = SettingsProfile::new("A".into(), &settings, &WITHOUT).unwrap();
        profile.export(&file).unwrap();

        let current = Settings::default();
        let (profile, missing) = SettingsProfile::import(&file, &current).unwrap();
        assert_eq!(missing.len(), expected);
        assert!(!profile.settings.contains_key("backup"));
        let (applied, rejected) = profile.apply(&current).unwrap();
        assert!(rejected.is_empty());
        assert!(!applied.soft_proof.enabled && !applied.ai.cloud_warning_acknowledged);
        assert!(profile.is_used_in(&current, &["ai", "dock"]));
    }
}
