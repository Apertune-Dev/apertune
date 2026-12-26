//! The comment thread of one selected photo in the Library details panel (ADR-049).
//!
//! Comments are an authored discussion of one photo variant. The services own the workflow
//! and validate every operation; this module only renders the thread and collects what the
//! user types. All editor state belongs to one photo, keyed by its [`ImageId`], and is
//! invalidated when the selection or the library changes, so a draft, an error, or an edit
//! target is never shown or applied to another photo. Edit and delete targets carry the
//! revision of the comment the user saw, so the services reject a stale editor instead of
//! overwriting work that changed after it was loaded. Comment operations persist immediately
//! and are deliberately not part of the session-only Library undo stack in this increment.

use chrono::{DateTime, Utc};
use eframe::egui;
use lumenark_catalog::Catalog;
use lumenark_core::{CommentId, ImageId, PhotoComment};
use lumenark_services::ServiceError;

use crate::app::LumenarkApp;

/// The state of the comment editor. Everything in it belongs to the photo in `photo`;
/// `None` means that nothing is loaded or that the state was invalidated.
#[derive(Default)]
pub(crate) struct CommentEditor {
    /// The photo that `comments`, `draft`, `editing`, `confirming_delete`, and `error`
    /// belong to.
    photo: Option<ImageId>,
    /// The active comments of the photo, oldest first.
    comments: Vec<PhotoComment>,
    /// The draft of a new comment.
    draft: String,
    /// The comment being edited, and the draft of its new body.
    editing: Option<EditTarget>,
    /// The comment whose deletion asks for an inline confirmation.
    confirming_delete: Option<DeleteTarget>,
    /// Why the last operation failed.
    error: Option<String>,
}

/// A comment whose body is being edited, at the revision the user saw.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EditTarget {
    id: CommentId,
    body: String,
    /// The revision of the loaded comment. Saving with a stale revision is rejected, so an
    /// editor cannot overwrite work that changed after it was loaded.
    revision: u64,
}

/// A comment whose deletion is being confirmed, at the revision the user saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeleteTarget {
    id: CommentId,
    /// The revision of the loaded comment, for the same stale-editor protection as editing.
    revision: u64,
}

/// What the user chose in the editor that changes the catalog.
enum CommentAction {
    /// Add this body as a new comment.
    Add(String),
    /// Save the edited body, at the revision the user saw.
    Save(EditTarget),
    /// Delete the comment, at the revision the user saw; the inline confirmation was given.
    Delete(DeleteTarget),
}

impl CommentEditor {
    /// The selection or the library changed. Drop everything, so that no draft, error, or
    /// edit target of one photo is shown or applied to another one. The thread is read
    /// again before the next frame.
    pub fn invalidate(&mut self) {
        *self = Self::default();
    }

    /// Whether the loaded state belongs to `photo`.
    fn is_for(&self, photo: ImageId) -> bool {
        self.photo == Some(photo)
    }

    /// Leave the editor when the selection is no longer one photo. Returning to the same photo
    /// later therefore starts with a freshly loaded thread and no old draft or edit target.
    fn sync_target(&mut self, target: &Option<CommentTarget>) {
        if !matches!(target, Some(CommentTarget::Photo(_))) {
            self.invalidate();
        }
    }

    /// Load the thread of `photo`. Switching to another photo drops the draft, the error,
    /// and the edit targets of the previous one; reloading the same photo keeps what the
    /// user is typing.
    fn load(&mut self, photo: ImageId, result: Result<Vec<PhotoComment>, ServiceError>) {
        if !self.is_for(photo) {
            *self = Self::default();
            self.photo = Some(photo);
        }
        match result {
            Ok(comments) => {
                self.comments = comments;
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    /// Start editing the body of a comment of the loaded thread.
    fn start_editing(&mut self, id: CommentId) {
        let Some(comment) = self.comments.iter().find(|comment| comment.id == id) else {
            return;
        };
        self.editing = Some(EditTarget {
            id,
            body: comment.body.clone(),
            revision: comment.revision,
        });
        self.confirming_delete = None;
        self.error = None;
    }

    /// Stop editing, without saving.
    fn cancel_editing(&mut self) {
        self.editing = None;
    }

    /// Ask for an inline confirmation before deleting a comment of the loaded thread.
    fn ask_to_delete(&mut self, id: CommentId) {
        let Some(comment) = self.comments.iter().find(|comment| comment.id == id) else {
            return;
        };
        self.confirming_delete = Some(DeleteTarget {
            id,
            revision: comment.revision,
        });
        self.editing = None;
        self.error = None;
    }

    /// Stop asking, without deleting.
    fn cancel_delete(&mut self) {
        self.confirming_delete = None;
    }

    /// Render the thread and the draft of a new comment. Returns what changes the catalog.
    fn ui(&mut self, ui: &mut egui::Ui, author: &str) -> Option<CommentAction> {
        let mut action = None;
        let mut start_editing = None;
        let mut ask_delete = None;
        let mut cancel_editing = false;
        let mut cancel_delete = false;

        for (index, comment) in self.comments.iter().enumerate() {
            let id = comment.id;
            let is_editing = self.editing.as_ref().is_some_and(|edit| edit.id == id);
            let is_confirming = self.confirming_delete.is_some_and(|target| target.id == id);
            if index > 0 {
                ui.separator();
            }
            ui.horizontal(|ui| {
                ui.strong(&comment.author);
                ui.weak(format_comment_time(comment.created_at));
            });
            if is_editing {
                let mut save = false;
                let mut cancel = false;
                if let Some(edit) = &mut self.editing {
                    let field = egui::TextEdit::multiline(&mut edit.body)
                        .id_salt(("edit_comment", id))
                        .desired_rows(3)
                        .desired_width(f32::INFINITY);
                    ui.add(field);
                    ui.horizontal(|ui| {
                        let button = egui::Button::new("Save");
                        save = ui.add_enabled(is_submittable(&edit.body), button).clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                }
                if save && let Some(edit) = &self.editing {
                    action = Some(CommentAction::Save(edit.clone()));
                }
                if cancel {
                    cancel_editing = true;
                }
            } else {
                ui.add(egui::Label::new(&comment.body).wrap());
            }
            if is_confirming {
                ui.horizontal(|ui| {
                    ui.label("Delete this comment?");
                    if ui.small_button("Delete").clicked()
                        && let Some(target) = self.confirming_delete
                    {
                        action = Some(CommentAction::Delete(target));
                    }
                    if ui.small_button("Cancel").clicked() {
                        cancel_delete = true;
                    }
                });
            } else if !is_editing {
                ui.horizontal(|ui| {
                    if ui.small_button("Edit").clicked() {
                        start_editing = Some(id);
                    }
                    if ui.small_button("Delete").clicked() {
                        ask_delete = Some(id);
                    }
                });
            }
        }

        if let Some(id) = start_editing {
            self.start_editing(id);
        }
        if let Some(id) = ask_delete {
            self.ask_to_delete(id);
        }
        if cancel_editing {
            self.cancel_editing();
        }
        if cancel_delete {
            self.cancel_delete();
        }

        if self.comments.is_empty() && self.error.is_none() {
            ui.weak("No comments yet.");
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }

        ui.separator();
        let hint = format!(
            "New comments are signed “{author}”. Change the name in the Collaboration settings."
        );
        ui.weak(hint);
        let field = egui::TextEdit::multiline(&mut self.draft)
            .id_salt("new_comment")
            .hint_text("Write a comment")
            .desired_rows(2)
            .desired_width(f32::INFINITY);
        if ui.add(field).changed() {
            self.error = None;
        }
        let add = ui.add_enabled(is_submittable(&self.draft), egui::Button::new("Add"));
        if add.clicked() {
            action = Some(CommentAction::Add(self.draft.clone()));
        }
        action
    }
}

/// Whether a draft can be submitted. The services validate again and reject blank bodies.
fn is_submittable(text: &str) -> bool {
    !text.trim().is_empty()
}

/// Whether an error means the loaded thread is stale and must be read again before a retry,
/// so that a stale editor cannot overwrite work that changed after it was loaded.
fn is_stale(error: &ServiceError) -> bool {
    matches!(
        error,
        ServiceError::CommentConflict(_) | ServiceError::CommentNotFound(_)
    )
}

/// The UTC creation time of a comment, as shown in the thread.
fn format_comment_time(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// What the Comments section shows for the current selection.
enum CommentTarget {
    /// More than one photo is selected.
    Multiple,
    /// A single video is selected.
    Video,
    /// A single non-video photo is selected: the editor.
    Photo(ImageId),
}

impl LumenarkApp {
    /// Render the Comments section of the details panel.
    pub(crate) fn ui_comments(&mut self, ui: &mut egui::Ui, ids: &[ImageId]) {
        let target = self.comment_target(ids);
        self.library.comments.sync_target(&target);
        let Some(target) = target else {
            return;
        };
        ui.strong("Comments");
        match target {
            CommentTarget::Multiple => {
                ui.weak(
                    "Comments are edited one photo at a time. Select one photo to read and \\
                     write its comments.",
                );
            }
            CommentTarget::Video => {
                ui.weak("Videos do not have comments in this version.");
            }
            CommentTarget::Photo(photo) => self.ui_comment_editor(ui, photo),
        }
    }

    /// What the Comments section shows for the selected photos.
    fn comment_target(&self, ids: &[ImageId]) -> Option<CommentTarget> {
        let library = &self.library.library;
        let mut images = ids.iter().filter_map(|id| library.image(*id));
        let first = images.next()?;
        if images.next().is_some() {
            return Some(CommentTarget::Multiple);
        }
        Some(if first.format.is_video() {
            CommentTarget::Video
        } else {
            CommentTarget::Photo(first.id)
        })
    }

    /// Render the editor of one photo's thread, and run what the user chose.
    fn ui_comment_editor(&mut self, ui: &mut egui::Ui, photo: ImageId) {
        self.load_comments(photo);
        let author = self.settings.collaboration.user_name.clone();
        let mut editor = std::mem::take(&mut self.library.comments);
        let action = editor.ui(ui, &author);
        self.library.comments = editor;
        let (result, message) = match action {
            None => return,
            Some(CommentAction::Add(body)) => (
                self.change_comments(photo, |catalog| {
                    lumenark_services::add_comment(catalog, photo, &author, &body)
                }),
                "Comment added",
            ),
            Some(CommentAction::Save(edit)) => (
                self.change_comments(photo, |catalog| {
                    lumenark_services::edit_comment_at_revision(
                        catalog,
                        photo,
                        edit.id,
                        &edit.body,
                        edit.revision,
                    )
                }),
                "Comment saved",
            ),
            Some(CommentAction::Delete(target)) => (
                self.change_comments(photo, |catalog| {
                    lumenark_services::delete_comment_at_revision(
                        catalog,
                        photo,
                        target.id,
                        target.revision,
                    )
                }),
                "Comment deleted",
            ),
        };
        if result.is_some() {
            self.show_status(message);
        }
    }

    /// Read the thread of `photo` into the editor, unless it is already loaded for it.
    fn load_comments(&mut self, photo: ImageId) {
        if self.library.comments.is_for(photo) {
            return;
        }
        let result = match self.catalog.as_ref() {
            Some(catalog) => lumenark_services::list_comments(catalog, photo),
            None => Err(ServiceError::InvalidParameter(
                "the catalog is not open".into(),
            )),
        };
        self.library.comments.load(photo, result);
    }

    /// Run a comment operation. On success the editor is invalidated, so the thread is read
    /// again before the next frame. On an error the thread is unchanged and the error is
    /// kept in the editor of the photo, with what the user typed. Comment operations are
    /// deliberately not recorded in the Library undo stack.
    fn change_comments(
        &mut self,
        photo: ImageId,
        change: impl FnOnce(&Catalog) -> Result<PhotoComment, ServiceError>,
    ) -> Option<PhotoComment> {
        let result = {
            let catalog = self.catalog.as_ref()?;
            change(catalog)
        };
        match result {
            Ok(comment) => {
                self.library.comments.invalidate();
                Some(comment)
            }
            Err(error) => {
                if is_stale(&error) {
                    // The thread changed after it was loaded. Show the current one and drop
                    // the stale edit or delete target, so a retry cannot overwrite newer
                    // work. The draft of a new comment is not tied to a revision and stays.
                    let draft = std::mem::take(&mut self.library.comments.draft);
                    self.library.comments.invalidate();
                    self.load_comments(photo);
                    self.library.comments.draft = draft;
                } else if !self.library.comments.is_for(photo) {
                    self.load_comments(photo);
                }
                self.library.comments.error = Some(error.to_string());
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(author: &str, body: &str, second: i64) -> PhotoComment {
        let time = DateTime::from_timestamp(second, 0).unwrap();
        PhotoComment::new(author, body, time).unwrap()
    }

    fn editor_with(photo: ImageId, comments: Vec<PhotoComment>) -> CommentEditor {
        let mut editor = CommentEditor::default();
        editor.load(photo, Ok(comments));
        editor
    }

    #[test]
    fn invalidate_drops_everything() {
        let photo = ImageId::new();
        let comment = comment("Ada", "Nice shot", 1);
        let mut editor = editor_with(photo, vec![comment.clone()]);
        editor.draft = "a draft".into();
        editor.start_editing(comment.id);
        editor.ask_to_delete(comment.id);
        editor.error = Some("failed".into());

        editor.invalidate();

        assert!(!editor.is_for(photo));
        assert!(editor.comments.is_empty());
        assert!(editor.draft.is_empty());
        assert!(editor.editing.is_none());
        assert!(editor.confirming_delete.is_none());
        assert!(editor.error.is_none());
    }

    #[test]
    fn state_is_keyed_by_photo() {
        let one = ImageId::new();
        let other = ImageId::new();
        let comment = comment("Ada", "Nice shot", 1);
        let mut editor = editor_with(one, vec![comment.clone()]);
        editor.draft = "draft for one".into();
        editor.start_editing(comment.id);
        editor.error = Some("failed".into());

        // Switching photos drops the draft, the error, and the edit target of the old one.
        editor.load(other, Ok(Vec::new()));
        assert!(editor.is_for(other));
        assert!(!editor.is_for(one));
        assert!(editor.comments.is_empty());
        assert!(editor.draft.is_empty());
        assert!(editor.editing.is_none());
        assert!(editor.error.is_none());

        // Reloading the same photo keeps what the user is typing.
        editor.draft = "kept".into();
        editor.load(other, Ok(vec![comment.clone()]));
        assert_eq!(editor.draft, "kept");
        assert_eq!(editor.comments, vec![comment]);
    }

    #[test]
    fn load_error_is_shown_and_cleared_by_the_next_success() {
        let photo = ImageId::new();
        let mut editor = CommentEditor::default();
        let error = ServiceError::InvalidParameter("catalog is broken".into());
        editor.load(photo, Err(error));
        assert_eq!(
            editor.error.as_deref(),
            Some("Invalid parameter: catalog is broken")
        );
        editor.load(photo, Ok(Vec::new()));
        assert!(editor.error.is_none());
    }

    #[test]
    fn editing_and_deleting_only_target_loaded_comments() {
        let photo = ImageId::new();
        let comment = comment("Ada", "Nice shot", 1);
        let mut editor = editor_with(photo, vec![comment.clone()]);
        let unknown = CommentId::new();

        editor.start_editing(unknown);
        assert!(editor.editing.is_none());
        editor.ask_to_delete(unknown);
        assert!(editor.confirming_delete.is_none());

        editor.start_editing(comment.id);
        let body = editor.editing.as_ref().map(|edit| edit.body.as_str());
        assert_eq!(body, Some("Nice shot"));

        // Editing and delete confirmation are mutually exclusive.
        editor.ask_to_delete(comment.id);
        assert!(editor.editing.is_none());
        assert_eq!(
            editor.confirming_delete.map(|target| target.id),
            Some(comment.id)
        );
        editor.start_editing(comment.id);
        assert!(editor.confirming_delete.is_none());

        editor.cancel_editing();
        assert!(editor.editing.is_none());
        editor.ask_to_delete(comment.id);
        editor.cancel_delete();
        assert!(editor.confirming_delete.is_none());
    }

    #[test]
    fn starting_an_operation_clears_the_previous_error() {
        let photo = ImageId::new();
        let comment = comment("Ada", "Nice shot", 1);
        let mut editor = editor_with(photo, vec![comment.clone()]);
        editor.error = Some("failed".into());
        editor.start_editing(comment.id);
        assert!(editor.error.is_none());
        editor.error = Some("failed".into());
        editor.ask_to_delete(comment.id);
        assert!(editor.error.is_none());
    }

    #[test]
    fn edit_and_delete_targets_capture_the_loaded_revision() {
        let photo = ImageId::new();
        let mut comment = comment("Ada", "Nice shot", 1);
        // A comment loaded at a later revision, as after edits by a collaborator.
        comment.revision = 7;
        let mut editor = editor_with(photo, vec![comment.clone()]);

        editor.start_editing(comment.id);
        assert_eq!(
            editor.editing,
            Some(EditTarget {
                id: comment.id,
                body: "Nice shot".into(),
                revision: 7,
            })
        );

        editor.ask_to_delete(comment.id);
        assert_eq!(
            editor.confirming_delete,
            Some(DeleteTarget {
                id: comment.id,
                revision: 7,
            })
        );

        // A comment that is not loaded cannot be targeted, so no revision is captured.
        editor.start_editing(CommentId::new());
        assert!(editor.editing.is_none());
    }

    #[test]
    fn conflicts_and_missing_comments_mark_the_thread_as_stale() {
        assert!(is_stale(&ServiceError::CommentConflict("id".into())));
        assert!(is_stale(&ServiceError::CommentNotFound("id".into())));
        assert!(!is_stale(&ServiceError::InvalidParameter("blank".into())));
    }

    #[test]
    fn leaving_the_photo_target_drops_the_old_selection_state() {
        let photo = ImageId::new();
        let comment = comment("Ada", "Nice shot", 1);
        let mut editor = editor_with(photo, vec![comment.clone()]);
        editor.draft = "draft".into();
        editor.start_editing(comment.id);

        editor.sync_target(&Some(CommentTarget::Photo(photo)));
        assert_eq!(editor.draft, "draft");
        assert!(editor.editing.is_some());
        for target in [
            Some(CommentTarget::Multiple),
            Some(CommentTarget::Video),
            None,
        ] {
            editor.draft = "draft".into();
            editor.start_editing(comment.id);
            editor.sync_target(&target);
            assert!(!editor.is_for(photo));
            assert!(editor.draft.is_empty());
            assert!(editor.editing.is_none());
            // Recreate the loaded state for the next target case.
            editor.load(photo, Ok(vec![comment.clone()]));
        }
    }

    #[test]
    fn blank_drafts_are_not_submittable() {
        assert!(!is_submittable(""));
        assert!(!is_submittable("  \n\t "));
        assert!(is_submittable("Nice shot"));
        assert!(is_submittable(" x "));
    }

    #[test]
    fn creation_time_is_shown_in_utc() {
        let time = DateTime::from_timestamp(0, 0).unwrap();
        assert_eq!(format_comment_time(time), "1970-01-01 00:00 UTC");
        let time = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        assert_eq!(format_comment_time(time), "2023-11-14 22:13 UTC");
    }
}
