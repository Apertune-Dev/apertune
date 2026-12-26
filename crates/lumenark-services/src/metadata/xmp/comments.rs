//! The versioned comment-thread projection in the Lumenark XMP namespace.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use lumenark_core::PhotoComment;
use serde_json::Value;

use super::document::{NewProperties, Properties, Property};
use super::{LUMENARK, XmpError};

pub(super) const PROPERTY: Property = (LUMENARK, "Comments");
const VERSION: u32 = 1;
const ENVELOPE_FIELDS: [&str; 2] = ["version", "comments"];
const COMMENT_FIELDS: [&str; 6] = ["id", "author", "body", "created_at", "revision", "deleted"];

/// The comments in a sidecar. An issue makes the complete projection unreadable, so no partial
/// thread is imported or written over the original envelope.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Comments {
    pub(crate) entries: Vec<PhotoComment>,
    pub(crate) issue: Option<String>,
}

pub(super) fn read(properties: &Properties) -> Comments {
    let values = properties.raw_values(PROPERTY);
    let Some(text) = values.first() else {
        return Comments::default();
    };
    let mut result = Comments::default();
    if values.len() != 1 {
        result.issue = Some("the XMP contains more than one comment envelope".into());
        return result;
    }
    match parse(text) {
        Ok(entries) => result.entries = entries,
        Err(issue) => result.issue = Some(issue),
    }
    result
}

fn parse(text: &str) -> Result<Vec<PhotoComment>, String> {
    let raw: Value = serde_json::from_str(text)
        .map_err(|error| format!("the comment envelope is not valid JSON: {error}"))?;
    let object = raw
        .as_object()
        .ok_or_else(|| "the comment envelope must be a JSON object".to_string())?;
    exact_fields(object, &ENVELOPE_FIELDS, "comment envelope")?;
    if object.get("version").and_then(Value::as_u64) != Some(u64::from(VERSION)) {
        return Err(format!(
            "only comment envelope version {VERSION} is supported"
        ));
    }
    let entries = object
        .get("comments")
        .and_then(Value::as_array)
        .ok_or_else(|| "the comment envelope needs a comments array".to_string())?;
    let mut comments = Vec::with_capacity(entries.len());
    let mut ids = BTreeSet::new();
    for raw in entries {
        let object = raw
            .as_object()
            .ok_or_else(|| "each comment must be a JSON object".to_string())?;
        exact_fields(object, &COMMENT_FIELDS, "comment")?;
        let comment: PhotoComment = serde_json::from_value(raw.clone())
            .map_err(|error| format!("a comment is invalid: {error}"))?;
        let comment = normalized_for_exchange(comment)
            .map_err(|error| format!("a comment is invalid: {error}"))?;
        if !ids.insert(comment.id) {
            return Err(format!(
                "the comment envelope repeats stable ID {}",
                comment.id
            ));
        }
        comments.push(comment);
    }
    Ok(comments)
}

fn normalized_for_exchange(comment: PhotoComment) -> Result<PhotoComment, String> {
    let comment = comment.normalized().map_err(|error| error.to_string())?;
    // SQLite revisions are signed. Reject an unstoreable row as a comment-envelope issue so
    // standard metadata can still be imported instead of failing the whole photo transaction.
    if i64::try_from(comment.revision).is_err() {
        return Err(format!(
            "a comment revision is too large: {}",
            comment.revision
        ));
    }
    Ok(comment)
}

fn exact_fields(
    object: &serde_json::Map<String, Value>,
    expected: &[&str],
    kind: &str,
) -> Result<(), String> {
    if object.len() == expected.len() && expected.iter().all(|field| object.contains_key(*field)) {
        return Ok(());
    }
    Err(format!("the {kind} has missing or unknown fields"))
}

/// Serialize a complete catalog projection. Empty projections remove the owned XMP property.
pub(super) fn serialize(comments: &[PhotoComment]) -> Result<Option<String>, XmpError> {
    if comments.is_empty() {
        return Ok(None);
    }
    let mut ids = BTreeSet::new();
    let mut normalized = Vec::with_capacity(comments.len());
    for comment in comments {
        let comment = normalized_for_exchange(comment.clone()).map_err(comment_error)?;
        if !ids.insert(comment.id) {
            return Err(comment_error(format!(
                "the catalog projection repeats stable ID {}",
                comment.id
            )));
        }
        normalized.push(comment);
    }
    let envelope = serde_json::json!({ "version": VERSION, "comments": normalized });
    serde_json::to_string(&envelope)
        .map(Some)
        .map_err(|error| comment_error(error.to_string()))
}

pub(super) fn add_properties(new: &mut NewProperties, json: Option<String>) {
    if let Some(json) = json {
        new.add_namespace("lumenark", LUMENARK);
        new.texts.push(("lumenark:Comments", json));
    }
}

/// Whether replacing the sidecar could discard a comment that the catalog does not have, or a
/// sidecar revision that would win the deterministic merge.
pub(crate) fn has_newer_or_unknown(file: &Comments, catalog: &[PhotoComment]) -> bool {
    if file.issue.is_some() {
        return true;
    }
    let catalog: BTreeMap<_, _> = catalog
        .iter()
        .map(|comment| (comment.id, comment))
        .collect();
    file.entries.iter().any(|incoming| {
        let Some(current) = catalog.get(&incoming.id) else {
            return true;
        };
        incoming != *current && incoming.precedence(current) == Ordering::Greater
    })
}

fn comment_error(message: impl Into<String>) -> XmpError {
    XmpError::Comments(message.into())
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};
    use lumenark_core::CommentId;
    use serde_json::json;

    use super::*;

    fn comment(id: CommentId, revision: u64, deleted: bool) -> PhotoComment {
        PhotoComment {
            id,
            author: "Ada".into(),
            body: "First line\nSecond <&> 🌅".into(),
            created_at: DateTime::from_timestamp(1_700_000_000, 123_000_000)
                .unwrap()
                .with_timezone(&Utc),
            revision,
            deleted,
        }
    }

    #[test]
    fn envelope_round_trip_preserves_unicode_multiline_and_tombstones() {
        let id = CommentId::new();
        let entries = vec![comment(id, 1, false), comment(CommentId::new(), 2, true)];
        let encoded = serialize(&entries).unwrap().unwrap();
        assert_eq!(parse(&encoded).unwrap(), entries);
        assert_eq!(serialize(&[]).unwrap(), None);

        let mut duplicate = entries.clone();
        duplicate.push(entries[0].clone());
        assert!(serialize(&duplicate).is_err());
        let mut overflow = entries[0].clone();
        overflow.revision = u64::MAX;
        assert!(serialize(&[overflow]).is_err());
        let repeated = json!({
            "version": 1,
            "comments": [entries[0].clone(), entries[0].clone()],
        });
        assert!(parse(&repeated.to_string()).is_err());
    }

    #[test]
    fn malformed_or_newer_envelopes_are_rejected_without_partial_entries() {
        let valid = comment(CommentId::new(), 1, false);
        let valid_json = serde_json::to_value(&valid).unwrap();
        let cases = vec![
            "not JSON".to_string(),
            "[]".to_string(),
            json!({"version": 2, "comments": []}).to_string(),
            json!({"version": 1}).to_string(),
            json!({"version": 1, "comments": [], "unknown": true}).to_string(),
            json!({"version": 1, "comments": [{"id": valid.id}]}).to_string(),
            json!({"version": 1, "comments": [valid_json.clone(), valid_json.clone()]}).to_string(),
        ];
        for text in cases {
            assert!(parse(&text).is_err(), "accepted {text}");
        }

        let mut overflow = valid_json.clone();
        overflow["revision"] = json!(u64::MAX);
        let text = json!({"version": 1, "comments": [overflow]}).to_string();
        assert!(parse(&text).is_err());

        let mut invalid = valid_json;
        invalid["body"] = json!("  ");
        let text = json!({"version": 1, "comments": [invalid]}).to_string();
        assert!(parse(&text).is_err());
    }

    #[test]
    fn write_guard_checks_unknown_winning_losing_and_damaged_entries() {
        let id = CommentId::new();
        let catalog = comment(id, 2, false);
        let identical = Comments {
            entries: vec![catalog.clone()],
            issue: None,
        };
        assert!(!has_newer_or_unknown(
            &identical,
            std::slice::from_ref(&catalog)
        ));

        let losing = Comments {
            entries: vec![comment(id, 1, false)],
            issue: None,
        };
        assert!(!has_newer_or_unknown(
            &losing,
            std::slice::from_ref(&catalog)
        ));

        let winning = Comments {
            entries: vec![comment(id, 3, false)],
            issue: None,
        };
        assert!(has_newer_or_unknown(
            &winning,
            std::slice::from_ref(&catalog)
        ));

        let unknown = Comments {
            entries: vec![comment(CommentId::new(), 1, false)],
            issue: None,
        };
        assert!(has_newer_or_unknown(
            &unknown,
            std::slice::from_ref(&catalog)
        ));

        let damaged = Comments {
            entries: Vec::new(),
            issue: Some("bad envelope".into()),
        };
        assert!(has_newer_or_unknown(&damaged, &[catalog]));
    }
}
