//! The Collaboration page: the display name that new comments are signed with (ADR-049).
//!
//! The name is attribution, not an authenticated identity. It belongs to this user and
//! computer, so it is excluded from settings profiles and exported profile files.

use eframe::egui;
use lumenark_core::normalize_comment_author;
use serde::{Deserialize, Deserializer, Serialize};
use tracing::warn;

use crate::app::LumenarkApp;
use crate::settings::window::title;

/// The display name for new comments. Changing it does not change existing comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CollaborationSettings {
    /// The author name of new comments.
    #[serde(deserialize_with = "name_or_default")]
    pub user_name: String,
}

impl Default for CollaborationSettings {
    fn default() -> Self {
        Self {
            user_name: os_default_name(),
        }
    }
}

/// The rule for comment author names: trimmed, nonempty, at most 128 Unicode scalar values,
/// and no NUL or other control characters except newline, carriage return, and tab.
pub fn validate_name(name: &str) -> Result<String, String> {
    normalize_comment_author(name).map_err(|error| error.to_string())
}

/// The first valid name, or the nonempty fallback when there is none.
fn or_fallback(names: impl IntoIterator<Item = String>) -> String {
    names
        .into_iter()
        .find_map(|name| validate_name(&name).ok())
        .unwrap_or_else(|| "User".into())
}

/// The name of this computer's user account: the username, then the real name, then a
/// nonempty fallback. Empty or invalid values from the OS are skipped.
pub fn os_default_name() -> String {
    let names = [whoami::username().ok(), whoami::realname().ok()];
    or_fallback(names.into_iter().flatten())
}

/// A damaged stored name must not damage the other settings: the OS default is used instead.
fn name_or_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let name = serde_json::from_value::<String>(value)
        .ok()
        .and_then(|name| validate_name(&name).ok());
    match name {
        Some(name) => Ok(name),
        None => {
            warn!("The stored collaboration name is invalid, using the OS account name");
            Ok(os_default_name())
        }
    }
}

/// The draft of the name field, so that a failed save keeps the invalid input while the
/// previous valid name stays active.
#[derive(Default)]
pub(crate) struct CollaborationEditor {
    /// What the user typed. `None` shows the saved name.
    draft: Option<String>,
    /// Why the last save failed.
    error: Option<String>,
}

impl CollaborationEditor {
    /// Show the saved name again, for example when another page is opened.
    pub fn cancel(&mut self) {
        self.draft = None;
        self.error = None;
    }
}

impl LumenarkApp {
    pub(crate) fn ui_collaboration_page(&mut self, ui: &mut egui::Ui) {
        ui.weak(
            "The display name that new comments are signed with. Changing it does not change \\
             existing comments. The name is local to this user and computer; settings profiles \\
             and exported profile files do not contain it.",
        );
        ui.add_space(8.0);
        title(ui, "Name for new comments");

        let saved = self.settings.collaboration.user_name.clone();
        let mut text = self
            .settings_window
            .collaboration
            .draft
            .clone()
            .unwrap_or(saved);
        let mut save = false;
        let mut reset = false;
        {
            let editor = &mut self.settings_window.collaboration;
            ui.horizontal(|ui| {
                ui.label("Name");
                let field = ui.add(egui::TextEdit::singleline(&mut text).desired_width(240.0));
                if field.changed() {
                    editor.draft = Some(text.clone());
                    editor.error = None;
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                save = enter || ui.button("Save name").clicked();
                reset = ui
                    .button("Reset to OS name")
                    .on_hover_text("Use the name of this computer's user account again")
                    .clicked();
            });
            if let Some(error) = &editor.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        }
        if reset {
            self.settings.collaboration.user_name = os_default_name();
            self.settings_window.collaboration.cancel();
            self.save_settings();
            self.show_status("The name is the OS account name again");
        } else if save {
            match validate_name(&text) {
                Ok(name) => {
                    self.settings.collaboration.user_name = name;
                    self.settings_window.collaboration.cancel();
                    self.save_settings();
                    self.show_status("The collaboration name is saved");
                }
                Err(error) => {
                    // The previous valid name stays active; the draft keeps the input.
                    let editor = &mut self.settings_window.collaboration;
                    editor.draft = Some(text);
                    editor.error = Some(error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use lumenark_core::MAX_COMMENT_AUTHOR_CHARS;

    use super::*;

    #[test]
    fn test_validate_name() {
        // Trims, and the limit counts Unicode scalar values, not bytes.
        assert_eq!(validate_name("  Alice  ").unwrap(), "Alice");
        assert_eq!(validate_name("José").unwrap(), "José");
        let longest = "é".repeat(MAX_COMMENT_AUTHOR_CHARS);
        assert_eq!(validate_name(&longest).unwrap(), longest);
        // Newline, carriage return, and tab are allowed.
        assert_eq!(validate_name("A\nB\rC\tD").unwrap(), "A\nB\rC\tD");

        // Blank, overlong, and control characters are rejected; NUL is a control character.
        assert!(validate_name("").is_err());
        assert!(validate_name("   ").is_err());
        assert!(validate_name(&"a".repeat(MAX_COMMENT_AUTHOR_CHARS + 1)).is_err());
        assert!(validate_name("A\0B").is_err());
        assert!(validate_name("A\u{7f}B").is_err());
        assert!(validate_name("A\u{1}B").is_err());
    }

    #[test]
    fn test_default_name_fallback() {
        // The first valid name wins; empty and invalid ones are skipped.
        assert_eq!(or_fallback(Vec::<String>::new()), "User");
        assert_eq!(or_fallback(vec![String::new(), "  ".to_string()]), "User");
        assert_eq!(or_fallback(vec!["  Alice  ".to_string()]), "Alice");
        assert_eq!(
            or_fallback(vec![
                "a".repeat(MAX_COMMENT_AUTHOR_CHARS + 1),
                "Bob".to_string()
            ]),
            "Bob"
        );
        assert_eq!(
            or_fallback(vec!["A\0B".to_string(), "Bob".to_string()]),
            "Bob"
        );

        // The real OS default is always valid and nonempty.
        let default = os_default_name();
        assert!(!default.is_empty());
        assert_eq!(validate_name(&default).unwrap(), default);
        assert_eq!(CollaborationSettings::default().user_name, default);
    }

    #[test]
    fn test_cancel_clears_the_transient_draft_and_error() {
        let mut editor = CollaborationEditor {
            draft: Some("draft".into()),
            error: Some("error".into()),
        };
        editor.cancel();
        assert!(editor.draft.is_none());
        assert!(editor.error.is_none());
    }

    #[test]
    fn test_stored_names_are_normalized_or_replaced() {
        let default = os_default_name();
        let load = |json: &str| {
            serde_json::from_str::<CollaborationSettings>(json)
                .unwrap()
                .user_name
        };
        // Missing and invalid stored names fall back to the OS default.
        assert_eq!(load(r#"{}"#), default);
        assert_eq!(load(r#"{"user_name": ""}"#), default);
        assert_eq!(load(r#"{"user_name": "   "}"#), default);
        assert_eq!(
            load(&format!(
                r#"{{"user_name": "{}"}}"#,
                "a".repeat(MAX_COMMENT_AUTHOR_CHARS + 1)
            )),
            default
        );
        // \u0000 is a JSON escape for NUL, which is a control character.
        assert_eq!(load(r#"{"user_name": "A\u0000B"}"#), default);
        assert_eq!(load(r#"{"user_name": 42}"#), default);
        // A valid stored name is kept, trimmed.
        assert_eq!(load(r#"{"user_name": "  Alice  "}"#), "Alice");
    }
}
