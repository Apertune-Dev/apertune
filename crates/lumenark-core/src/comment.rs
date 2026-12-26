//! Authored, revisioned comment threads of photos.
//!
//! A comment belongs to one photo variant through the catalog relationship, which supplies the
//! image ID. It is deliberately not duplicated here, so that an imported comment keeps its stable
//! ID when a photo receives a new catalog ID. Author and creation time are immutable; editing the
//! body or deleting increments the revision. Deletion keeps every field as a tombstone, so that
//! the deletion can travel through sidecars.

use std::cmp::Ordering;
use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::CoreError;

/// The largest number of Unicode scalar values in the display name of a comment author.
pub const MAX_COMMENT_AUTHOR_CHARS: usize = 128;
/// The largest number of Unicode scalar values in a comment body.
pub const MAX_COMMENT_BODY_CHARS: usize = 4096;

/// Stable identity of a comment. Names and bodies are deliberately not identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CommentId(pub Uuid);

impl CommentId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub fn parse(text: &str) -> Option<Self> {
        Uuid::parse_str(text).ok().map(Self)
    }
}

impl Default for CommentId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for CommentId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// One comment of a photo's discussion thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhotoComment {
    pub id: CommentId,
    pub author: String,
    /// Multiline text. Newlines, carriage returns, and tabs are allowed.
    pub body: String,
    pub created_at: DateTime<Utc>,
    /// Starts at 1 and increases with every edit or deletion.
    pub revision: u64,
    /// Whether the comment is deleted. Tombstones stay for synchronization and are hidden elsewhere.
    pub deleted: bool,
}

impl PhotoComment {
    /// A new comment at revision 1, with a fresh stable ID and normalized text.
    pub fn new(author: &str, body: &str, created_at: DateTime<Utc>) -> Result<Self, CoreError> {
        Ok(Self {
            id: CommentId::new(),
            author: normalize_comment_author(author)?,
            body: normalize_comment_body(body)?,
            created_at,
            revision: 1,
            deleted: false,
        })
    }

    /// The representation that is valid for storage and exchange, with normalized text.
    pub fn normalized(&self) -> Result<Self, CoreError> {
        if self.id.0.is_nil() {
            return Err(invalid("a comment needs a non-nil stable ID"));
        }
        if self.revision < 1 {
            return Err(invalid("a comment revision must be at least 1"));
        }
        Ok(Self {
            id: self.id,
            author: normalize_comment_author(&self.author)?,
            body: normalize_comment_body(&self.body)?,
            created_at: self.created_at,
            revision: self.revision,
            deleted: self.deleted,
        })
    }

    /// The total, deterministic order of two versions of the same stable ID.
    ///
    /// A higher revision wins; at equal revision, deletion wins; then a later creation time, a
    /// lexicographically greater author, and a lexicographically greater body win. Identical
    /// entries compare equal. The last rules only matter for divergent imports with the same
    /// revision; normal edits always increment the revision.
    pub fn precedence(&self, other: &Self) -> Ordering {
        self.revision
            .cmp(&other.revision)
            .then_with(|| self.deleted.cmp(&other.deleted))
            .then_with(|| self.created_at.cmp(&other.created_at))
            .then_with(|| self.author.cmp(&other.author))
            .then_with(|| self.body.cmp(&other.body))
    }
}

/// Trim and validate the display name of a comment author.
pub fn normalize_comment_author(author: &str) -> Result<String, CoreError> {
    let author = author.trim();
    if author.is_empty() {
        return Err(invalid("a comment author cannot be empty"));
    }
    if author.chars().count() > MAX_COMMENT_AUTHOR_CHARS {
        return Err(invalid(format!(
            "a comment author cannot exceed {MAX_COMMENT_AUTHOR_CHARS} characters"
        )));
    }
    reject_unsupported_controls(author, "a comment author")?;
    Ok(author.to_string())
}

/// Trim and validate the text of a comment.
pub fn normalize_comment_body(body: &str) -> Result<String, CoreError> {
    let body = body.trim();
    if body.is_empty() {
        return Err(invalid("a comment body cannot be empty"));
    }
    if body.chars().count() > MAX_COMMENT_BODY_CHARS {
        return Err(invalid(format!(
            "a comment body cannot exceed {MAX_COMMENT_BODY_CHARS} characters"
        )));
    }
    reject_unsupported_controls(body, "a comment body")?;
    Ok(body.to_string())
}

/// NUL and controls other than newline, carriage return, and tab cannot be stored or exchanged.
fn reject_unsupported_controls(text: &str, what: &str) -> Result<(), CoreError> {
    if text.chars().any(|character| {
        character == '\0' || (character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    }) {
        return Err(invalid(format!(
            "{what} contains an unsupported control character"
        )));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InvalidComment(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(second: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(second, 0).unwrap()
    }

    fn make_comment(revision: u64, deleted: bool) -> PhotoComment {
        PhotoComment {
            id: CommentId::new(),
            author: "Ada".into(),
            body: "Looks good".into(),
            created_at: time(1),
            revision,
            deleted,
        }
    }

    #[test]
    fn new_comments_start_at_revision_one_and_are_normalized() {
        let comment = PhotoComment::new("  Ada  ", "  Nice shot\n ", time(1)).unwrap();
        assert_eq!(comment.author, "Ada");
        assert_eq!(comment.body, "Nice shot");
        assert_eq!(comment.revision, 1);
        assert!(!comment.deleted);
        assert!(!comment.id.0.is_nil());
    }

    #[test]
    fn validation_rejects_blank_and_too_long_text() {
        assert!(normalize_comment_author("  ").is_err());
        assert!(normalize_comment_body("\n\t ").is_err());
        let long_author = "a".repeat(MAX_COMMENT_AUTHOR_CHARS + 1);
        assert!(normalize_comment_author(&long_author).is_err());
        let long_body = "a".repeat(MAX_COMMENT_BODY_CHARS + 1);
        assert!(normalize_comment_body(&long_body).is_err());
        // Limits count Unicode scalar values, not bytes.
        let author = "ü".repeat(MAX_COMMENT_AUTHOR_CHARS);
        assert_eq!(
            normalize_comment_author(&author).unwrap().chars().count(),
            128
        );
        let body = "ü".repeat(MAX_COMMENT_BODY_CHARS);
        assert!(normalize_comment_body(&body).is_ok());
    }

    #[test]
    fn validation_rejects_nil_ids_and_zero_revisions() {
        let mut comment = make_comment(1, false);
        comment.id = CommentId(Uuid::nil());
        assert!(comment.normalized().is_err());
        let comment = make_comment(0, false);
        assert!(comment.normalized().is_err());
        assert!(make_comment(1, false).normalized().is_ok());
    }

    #[test]
    fn validation_rejects_controls_except_newline_carriage_return_and_tab() {
        for text in [
            "bad\0text",
            "bad\u{7}text",
            "bad\u{1b}text",
            "bad\u{85}text",
        ] {
            assert!(normalize_comment_author(text).is_err(), "{text:?}");
            assert!(normalize_comment_body(text).is_err(), "{text:?}");
        }
        assert_eq!(
            normalize_comment_body("line 1\nline 2\r\n\tindented").unwrap(),
            "line 1\nline 2\r\n\tindented"
        );
        assert!(normalize_comment_author("Ada\nLovelace").is_ok());
    }

    #[test]
    fn higher_revision_wins() {
        let older = make_comment(1, false);
        let newer = make_comment(2, false);
        assert_eq!(newer.precedence(&older), Ordering::Greater);
        assert_eq!(older.precedence(&newer), Ordering::Less);
    }

    #[test]
    fn deletion_wins_a_revision_tie() {
        let active = make_comment(2, false);
        let deleted = make_comment(2, true);
        assert_eq!(deleted.precedence(&active), Ordering::Greater);
        assert_eq!(active.precedence(&deleted), Ordering::Less);
    }

    #[test]
    fn later_creation_time_wins_a_revision_and_deletion_tie() {
        let mut earlier = make_comment(2, true);
        let mut later = make_comment(2, true);
        earlier.created_at = time(1);
        later.created_at = time(2);
        assert_eq!(later.precedence(&earlier), Ordering::Greater);
        assert_eq!(earlier.precedence(&later), Ordering::Less);
    }

    #[test]
    fn greater_author_then_body_win_the_final_ties() {
        let mut ada = make_comment(2, false);
        let mut bob = make_comment(2, false);
        ada.author = "Ada".into();
        bob.author = "Bob".into();
        assert_eq!(bob.precedence(&ada), Ordering::Greater);
        assert_eq!(ada.precedence(&bob), Ordering::Less);

        let mut short = make_comment(2, false);
        let mut long = make_comment(2, false);
        short.body = "Nice".into();
        long.body = "Nice!".into();
        assert_eq!(long.precedence(&short), Ordering::Greater);
        assert_eq!(short.precedence(&long), Ordering::Less);
    }

    #[test]
    fn identical_entries_collapse() {
        let one = make_comment(3, true);
        let two = one.clone();
        assert_eq!(one.precedence(&two), Ordering::Equal);
        assert_eq!(one, two);
    }

    #[test]
    fn json_round_trip_keeps_every_field() {
        let comment = PhotoComment {
            id: CommentId::new(),
            author: "Ada".into(),
            body: "Zeile 1\nZeile 2 ü".into(),
            created_at: time(1),
            revision: 7,
            deleted: true,
        };
        let json = serde_json::to_string(&comment).unwrap();
        let parsed: PhotoComment = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, comment);
        // The stable ID travels as text, without a photo ID inside the comment.
        assert!(json.contains(&comment.id.to_string()));
        assert!(!json.contains("image_id"));
    }
}
