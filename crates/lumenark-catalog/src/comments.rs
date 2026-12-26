//! Authored, revisioned comment threads of photo variants.
//!
//! Comments belong to one variant through the `photo_comments` table, which supplies the image
//! ID. Deletion keeps a tombstone with a newer revision, so that it can travel through sidecars.
//! Every writer — add, edit, delete, initial import, and explicit re-import — uses the same
//! atomic merge, so all of them share one deterministic conflict rule.

use std::cmp::Ordering;

use chrono::{DateTime, Utc};
use lumenark_core::{CommentId, ImageId, PhotoComment};
use rusqlite::{Connection, OptionalExtension, Row, params};
use uuid::Uuid;

use crate::error::CatalogError;
use crate::store::{Catalog, invalid_text};

/// What an atomic merge of comments changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommentMergeReport {
    /// Comments whose stable ID was not in the catalog.
    pub inserted: usize,
    /// Comments whose incoming row won the deterministic precedence against the stored row.
    pub updated: usize,
    /// Comments that were identical to or lost against the stored row.
    pub unchanged: usize,
}

impl Catalog {
    /// The active comments of a photo variant, ordered by creation time and then stable ID.
    ///
    /// Tombstones are hidden. The result is empty if the photo is not in the catalog.
    pub fn comments(&self, id: ImageId) -> Result<Vec<PhotoComment>, CatalogError> {
        self.select_comments(id, "AND deleted = 0")
    }

    /// Every comment row of a photo variant, including tombstones, for sidecar synchronization
    /// and export projections. Ordered like [`Self::comments`].
    pub fn comment_projection(&self, id: ImageId) -> Result<Vec<PhotoComment>, CatalogError> {
        self.select_comments(id, "")
    }

    fn select_comments(
        &self,
        id: ImageId,
        filter: &str,
    ) -> Result<Vec<PhotoComment>, CatalogError> {
        let sql = format!(
            "SELECT id, author, body, created_at, revision, deleted FROM photo_comments
             WHERE image_id = ?1 {filter} ORDER BY created_at, id"
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let rows = statement.query_map([id.to_string()], comment_from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// One comment of a photo variant, including a tombstone, for editing.
    ///
    /// `None` if the photo or the comment is not in the catalog.
    pub fn comment(
        &self,
        id: ImageId,
        comment_id: CommentId,
    ) -> Result<Option<PhotoComment>, CatalogError> {
        comment_in_connection(&self.conn, id, comment_id)
    }

    /// Merge incoming comments into the thread of a photo variant, all or none of them.
    ///
    /// Each incoming row is normalized and compared with the stored row of the same stable ID
    /// using [`PhotoComment::precedence`]. It is written only when it wins; identical rows and
    /// rows that lose change nothing. Rows whose stable ID is new are inserted. The whole merge
    /// runs in one transaction, so a stale writer cannot overwrite a newer revision silently.
    pub fn merge_comments(
        &self,
        id: ImageId,
        incoming: &[PhotoComment],
    ) -> Result<CommentMergeReport, CatalogError> {
        let tx = self.write_transaction()?;
        let report = self.merge_comments_in_transaction(id, incoming)?;
        tx.commit()?;
        Ok(report)
    }

    /// Merge one edit only if the stored row is still exactly `expected`.
    ///
    /// The comparison and the merge share one write transaction. This is the optimistic
    /// concurrency precondition for an editor that loaded `expected` earlier: a newer edit,
    /// deletion, or imported row makes the operation return `Ok(false)` without writing.
    pub fn merge_comment_if_current(
        &self,
        id: ImageId,
        expected: &PhotoComment,
        incoming: &PhotoComment,
    ) -> Result<bool, CatalogError> {
        if expected.id != incoming.id {
            return Err(CatalogError::InvalidComment(
                "the expected and incoming comment IDs differ".into(),
            ));
        }
        let tx = self.write_transaction()?;
        ensure_image(&self.conn, id)?;
        if comment_in_connection(&self.conn, id, expected.id)?.as_ref() != Some(expected) {
            return Ok(false);
        }
        self.merge_comments_in_transaction(id, std::slice::from_ref(incoming))?;
        tx.commit()?;
        Ok(true)
    }

    /// Merge comments as a part of another change, such as standard metadata import. The caller
    /// starts the transaction. See [`Self::merge_comments`].
    pub(crate) fn merge_comments_in_transaction(
        &self,
        id: ImageId,
        incoming: &[PhotoComment],
    ) -> Result<CommentMergeReport, CatalogError> {
        let normalized = incoming
            .iter()
            .map(PhotoComment::normalized)
            .collect::<Result<Vec<_>, _>>()
            .map_err(invalid_comment)?;
        ensure_image(&self.conn, id)?;
        let mut report = CommentMergeReport::default();
        for comment in &normalized {
            match comment_in_connection(&self.conn, id, comment.id)? {
                None => {
                    insert_comment(&self.conn, id, comment)?;
                    report.inserted += 1;
                }
                Some(current) => {
                    if comment.precedence(&current) == Ordering::Greater {
                        update_comment(&self.conn, id, comment)?;
                        report.updated += 1;
                    } else {
                        report.unchanged += 1;
                    }
                }
            }
        }
        Ok(report)
    }
}

fn comment_in_connection(
    connection: &Connection,
    id: ImageId,
    comment_id: CommentId,
) -> Result<Option<PhotoComment>, CatalogError> {
    let sql = "SELECT id, author, body, created_at, revision, deleted FROM photo_comments
               WHERE image_id = ?1 AND id = ?2";
    Ok(connection
        .query_row(
            sql,
            params![id.to_string(), comment_id.to_string()],
            comment_from_row,
        )
        .optional()?)
}

fn ensure_image(connection: &Connection, id: ImageId) -> Result<(), CatalogError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM images WHERE id = ?1)",
        [id.to_string()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(CatalogError::ImageNotFound(id.to_string()))
    }
}

fn insert_comment(
    connection: &Connection,
    id: ImageId,
    comment: &PhotoComment,
) -> Result<(), CatalogError> {
    connection.execute(
        "INSERT INTO photo_comments (image_id, id, author, body, created_at, revision, deleted)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id.to_string(),
            comment.id.to_string(),
            comment.author,
            comment.body,
            comment.created_at.to_rfc3339(),
            stored_revision(comment.revision)?,
            comment.deleted,
        ],
    )?;
    Ok(())
}

fn update_comment(
    connection: &Connection,
    id: ImageId,
    comment: &PhotoComment,
) -> Result<(), CatalogError> {
    connection.execute(
        "UPDATE photo_comments SET author = ?3, body = ?4, created_at = ?5, revision = ?6,
             deleted = ?7
         WHERE image_id = ?1 AND id = ?2",
        params![
            id.to_string(),
            comment.id.to_string(),
            comment.author,
            comment.body,
            comment.created_at.to_rfc3339(),
            stored_revision(comment.revision)?,
            comment.deleted,
        ],
    )?;
    Ok(())
}

/// SQLite integers are signed, so a revision that does not fit is rejected rather than wrapped.
fn stored_revision(revision: u64) -> Result<i64, CatalogError> {
    i64::try_from(revision).map_err(|_| {
        CatalogError::InvalidComment(format!("a comment revision is too large: {revision}"))
    })
}

fn comment_from_row(row: &Row<'_>) -> rusqlite::Result<PhotoComment> {
    let id: String = row.get("id")?;
    let created_at: String = row.get("created_at")?;
    let revision: i64 = row.get("revision")?;
    Ok(PhotoComment {
        id: CommentId(Uuid::parse_str(&id).map_err(invalid_text)?),
        author: row.get("author")?,
        body: row.get("body")?,
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(invalid_text)?
            .with_timezone(&Utc),
        revision: u64::try_from(revision).map_err(invalid_text)?,
        deleted: row.get("deleted")?,
    })
}

fn invalid_comment(error: lumenark_core::CoreError) -> CatalogError {
    match error {
        lumenark_core::CoreError::InvalidComment(message) => CatalogError::InvalidComment(message),
        other => CatalogError::InvalidComment(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use lumenark_core::{ImageFormat, ImageRef};

    use super::*;
    use crate::sidecars::PhotoMetadata;
    use crate::undo::LibraryChange;

    fn catalog_with_photo() -> (Catalog, ImageId) {
        let catalog = Catalog::in_memory().unwrap();
        let image = ImageRef::new("/a.jpg".into(), 6, 4, ImageFormat::Jpeg, "hash".into());
        catalog.insert_image(&image).unwrap();
        (catalog, image.id)
    }

    fn comment(second: i64, revision: u64) -> PhotoComment {
        PhotoComment {
            id: CommentId::new(),
            author: "Ada".into(),
            body: "Looks good".into(),
            created_at: DateTime::from_timestamp(second, 0).unwrap(),
            revision,
            deleted: false,
        }
    }

    /// A copy of a comment with another revision, deletion state, or text.
    fn version(of: &PhotoComment, revision: u64, deleted: bool) -> PhotoComment {
        PhotoComment {
            revision,
            deleted,
            ..of.clone()
        }
    }

    /// A one-element slice of a comment, without cloning it.
    fn one(comment: &PhotoComment) -> &[PhotoComment] {
        std::slice::from_ref(comment)
    }

    #[test]
    fn test_merge_inserts_and_reads_back() {
        let (catalog, id) = catalog_with_photo();
        let first = comment(1, 1);
        let report = catalog.merge_comments(id, one(&first)).unwrap();
        assert_eq!(
            report,
            CommentMergeReport {
                inserted: 1,
                updated: 0,
                unchanged: 0
            }
        );
        assert_eq!(catalog.comments(id).unwrap(), one(&first));
        assert_eq!(catalog.comment_projection(id).unwrap(), one(&first));
        assert_eq!(catalog.comment(id, first.id).unwrap(), Some(first.clone()));

        // The same row again changes nothing.
        let report = catalog.merge_comments(id, one(&first)).unwrap();
        assert_eq!(report.unchanged, 1);
        assert_eq!(report.inserted, 0);
        assert_eq!(catalog.comment_projection(id).unwrap(), one(&first));
    }

    #[test]
    fn test_merge_conflicts_and_ties_are_deterministic() {
        let (catalog, id) = catalog_with_photo();
        let original = comment(1, 1);
        catalog.merge_comments(id, one(&original)).unwrap();

        // A higher revision wins, a stale one loses.
        let edited = version(&original, 2, false);
        let report = catalog.merge_comments(id, one(&edited)).unwrap();
        assert_eq!(report.updated, 1);
        let report = catalog.merge_comments(id, one(&original)).unwrap();
        assert_eq!(report.unchanged, 1);
        assert_eq!(
            catalog.comment(id, original.id).unwrap(),
            Some(edited.clone())
        );

        // Deletion wins a revision tie, and a stale resurrection loses against the tombstone.
        let deleted = version(&original, 2, true);
        let report = catalog.merge_comments(id, one(&deleted)).unwrap();
        assert_eq!(report.updated, 1);
        assert!(catalog.comments(id).unwrap().is_empty());
        assert_eq!(catalog.comment_projection(id).unwrap(), one(&deleted));
        let report = catalog.merge_comments(id, one(&edited)).unwrap();
        assert_eq!(report.unchanged, 1);
        assert_eq!(catalog.comment_projection(id).unwrap(), one(&deleted));

        // A higher revision beats the tombstone.
        let revived = version(&original, 3, false);
        let report = catalog.merge_comments(id, one(&revived)).unwrap();
        assert_eq!(report.updated, 1);
        assert_eq!(catalog.comments(id).unwrap(), one(&revived));
    }

    #[test]
    fn test_merge_tie_breaks_of_divergent_imports() {
        let (catalog, id) = catalog_with_photo();
        let original = comment(1, 2);
        catalog.merge_comments(id, one(&original)).unwrap();

        // Same revision and deletion state: the later creation time wins.
        let mut later = original.clone();
        later.created_at = DateTime::from_timestamp(2, 0).unwrap();
        assert_eq!(catalog.merge_comments(id, one(&later)).unwrap().updated, 1);
        // An earlier one loses.
        assert_eq!(
            catalog
                .merge_comments(id, one(&original))
                .unwrap()
                .unchanged,
            1
        );

        // Then the lexicographically greater author, then body, wins.
        let mut other_author = later.clone();
        other_author.author = "Bob".into();
        assert_eq!(
            catalog
                .merge_comments(id, one(&other_author))
                .unwrap()
                .updated,
            1
        );
        let mut smaller_author = other_author.clone();
        smaller_author.author = "Ada".into();
        assert_eq!(
            catalog
                .merge_comments(id, one(&smaller_author))
                .unwrap()
                .unchanged,
            1
        );
        let mut other_body = other_author.clone();
        other_body.body = "Looks great".into();
        assert_eq!(
            catalog
                .merge_comments(id, one(&other_body))
                .unwrap()
                .updated,
            1
        );
    }

    #[test]
    fn test_merge_is_atomic_and_rejects_invalid_comments() {
        let (catalog, id) = catalog_with_photo();
        let valid = comment(1, 1);
        let mut invalid = comment(2, 1);
        invalid.body = "  ".into();
        let result = catalog.merge_comments(id, &[valid, invalid]);
        assert!(matches!(result, Err(CatalogError::InvalidComment(_))));
        assert!(
            catalog.comment_projection(id).unwrap().is_empty(),
            "nothing is written when one comment is invalid"
        );

        let mut nil_id = comment(1, 1);
        nil_id.id = CommentId(Uuid::nil());
        assert!(catalog.merge_comments(id, one(&nil_id)).is_err());
        let zero_revision = comment(1, 0);
        assert!(catalog.merge_comments(id, one(&zero_revision)).is_err());
    }

    #[test]
    fn test_unknown_photos_and_comments() {
        let (catalog, id) = catalog_with_photo();
        let unknown = ImageId::new();
        assert!(catalog.comments(unknown).unwrap().is_empty());
        assert!(catalog.comment_projection(unknown).unwrap().is_empty());
        assert_eq!(catalog.comment(unknown, CommentId::new()).unwrap(), None);
        assert_eq!(catalog.comment(id, CommentId::new()).unwrap(), None);
        let incoming = comment(1, 1);
        let error = catalog.merge_comments(unknown, one(&incoming)).unwrap_err();
        assert!(matches!(error, CatalogError::ImageNotFound(_)));
        assert!(
            catalog.comment_projection(unknown).unwrap().is_empty(),
            "a failed merge writes nothing"
        );
    }

    #[test]
    fn test_comments_are_ordered_by_creation_time_then_id() {
        let (catalog, id) = catalog_with_photo();
        let mut comments = Vec::new();
        for (second, nanos) in [(3, 0), (1, 500_000_000), (1, 0), (2, 0), (1, 500_000_001)] {
            let mut entry = comment(second, 1);
            entry.created_at = DateTime::from_timestamp(second, nanos).unwrap();
            comments.push(entry);
        }
        catalog.merge_comments(id, &comments).unwrap();

        let mut expected = comments.clone();
        expected.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        assert_eq!(catalog.comments(id).unwrap(), expected);
        assert_eq!(catalog.comment_projection(id).unwrap(), expected);
    }

    #[test]
    fn test_merge_if_current_rejects_a_stale_editor_without_writing() {
        let (catalog, id) = catalog_with_photo();
        let original = comment(1, 1);
        catalog.merge_comments(id, one(&original)).unwrap();
        let mut stale_edit = original.clone();
        stale_edit.body = "stale edit".into();
        stale_edit.revision = 2;
        let mut newer_edit = original.clone();
        newer_edit.body = "newer edit".into();
        newer_edit.revision = 2;
        catalog.merge_comments(id, one(&newer_edit)).unwrap();

        assert!(
            !catalog
                .merge_comment_if_current(id, &original, &stale_edit)
                .unwrap()
        );
        assert_eq!(
            catalog.comment(id, original.id).unwrap(),
            Some(newer_edit.clone())
        );

        // The current row can be edited once, but the same precondition cannot be replayed.
        let mut current_edit = newer_edit.clone();
        current_edit.body = "current edit".into();
        current_edit.revision = 3;
        assert!(
            catalog
                .merge_comment_if_current(id, &newer_edit, &current_edit)
                .unwrap()
        );
        assert!(
            !catalog
                .merge_comment_if_current(id, &newer_edit, &current_edit)
                .unwrap()
        );
        assert_eq!(
            catalog.comment(id, original.id).unwrap(),
            Some(current_edit)
        );
    }

    #[test]
    fn test_comments_survive_reopening_the_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.lumcat");
        let image = ImageRef::new("/a.jpg".into(), 6, 4, ImageFormat::Jpeg, "hash".into());
        let active = comment(1, 1);
        let deleted = version(&comment(2, 1), 2, true);
        {
            let catalog = Catalog::create(&path).unwrap();
            catalog.insert_image(&image).unwrap();
            catalog
                .merge_comments(image.id, &[active.clone(), deleted.clone()])
                .unwrap();
        }
        let catalog = Catalog::open(&path).unwrap();
        assert_eq!(catalog.comments(image.id).unwrap(), one(&active));
        assert_eq!(
            catalog.comment_projection(image.id).unwrap(),
            [active, deleted]
        );
    }

    #[test]
    fn test_comment_changes_mark_the_sidecar() {
        let (catalog, id) = catalog_with_photo();
        let pending = || catalog.pending_sidecars(10).unwrap();
        assert!(pending().is_empty(), "a new photo has nothing to write");

        let original = comment(1, 1);
        catalog.merge_comments(id, one(&original)).unwrap();
        assert_eq!(pending().len(), 1, "an inserted comment marks the sidecar");
        let written = pending();
        catalog.finish_sidecars(&written, &[]).unwrap();
        assert!(pending().is_empty());

        catalog
            .merge_comments(id, &[version(&original, 2, false)])
            .unwrap();
        assert_eq!(pending().len(), 1, "an updated comment marks the sidecar");
        let written = pending();
        catalog.finish_sidecars(&written, &[]).unwrap();

        // A hard delete marks the sidecar of the still-existing photo.
        catalog
            .conn
            .execute(
                "DELETE FROM photo_comments WHERE image_id = ?1 AND id = ?2",
                params![id.to_string(), original.id.to_string()],
            )
            .unwrap();
        assert_eq!(pending().len(), 1, "a deleted row marks the sidecar");
        let written = pending();
        catalog.finish_sidecars(&written, &[]).unwrap();

        // Cascading photo removal cannot recreate a sidecar row.
        catalog.merge_comments(id, &[comment(5, 1)]).unwrap();
        let written = pending();
        catalog.finish_sidecars(&written, &[]).unwrap();
        catalog.delete_images(&[id]).unwrap();
        let rows: i64 = catalog
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sidecars WHERE image_id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
        let comments: i64 = catalog
            .conn
            .query_row(
                "SELECT COUNT(*) FROM photo_comments WHERE image_id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(comments, 0, "the comments are deleted with the photo");
    }

    #[test]
    fn test_metadata_import_merges_comments() {
        let (catalog, id) = catalog_with_photo();
        let first = comment(1, 1);
        let metadata = |comments: Vec<PhotoComment>| PhotoMetadata {
            comments,
            ..PhotoMetadata::default()
        };

        // Initial import stores the comments with the standard metadata.
        catalog
            .replace_metadata(id, &metadata(vec![first.clone()]))
            .unwrap();
        assert_eq!(catalog.comments(id).unwrap(), one(&first));

        // An explicit re-import merges by stable ID and revision instead of replacing.
        let edited = version(&first, 2, false);
        let second = comment(2, 1);
        catalog
            .replace_metadata(id, &metadata(vec![edited.clone(), second.clone()]))
            .unwrap();
        assert_eq!(catalog.comments(id).unwrap(), [edited, second]);

        // A sidecar without comments does not clear the thread, and a stale row does not win.
        catalog
            .replace_metadata(id, &metadata(vec![first.clone()]))
            .unwrap();
        assert_eq!(catalog.comments(id).unwrap().len(), 2);
        catalog.replace_metadata(id, &metadata(Vec::new())).unwrap();
        assert_eq!(catalog.comments(id).unwrap().len(), 2);
    }

    #[test]
    fn test_initial_import_carries_comments_but_an_existing_path_keeps_its_thread() {
        let catalog = Catalog::in_memory().unwrap();
        let image = |name: &str| {
            ImageRef::new(
                format!("/photos/{name}").into(),
                6,
                4,
                ImageFormat::Jpeg,
                format!("hash of {name}"),
            )
        };
        let new_photo = |image: ImageRef, comments: Vec<PhotoComment>| crate::library::NewPhoto {
            image,
            subfolders: Vec::new(),
            metadata: PhotoMetadata {
                comments,
                ..PhotoMetadata::default()
            },
            has_sidecar: true,
            has_own_description: false,
            added_keywords: Vec::new(),
            added_edits: None,
            start: lumenark_core::StartingDetail::default(),
            start_lens: None,
            custom_metadata: Vec::new(),
        };

        // A new photo starts with the comments of its sidecar.
        let first = comment(1, 1);
        let photo = image("a.jpg");
        catalog
            .add_photos(&[new_photo(photo.clone(), vec![first.clone()])], None)
            .unwrap();
        assert_eq!(catalog.comments(photo.id).unwrap(), one(&first));

        // A path that is already in the catalog keeps its thread; only an explicit
        // re-import merges another sidecar.
        let other = comment(2, 1);
        catalog
            .add_photos(&[new_photo(photo.clone(), vec![other])], None)
            .unwrap();
        assert_eq!(catalog.comments(photo.id).unwrap(), [first]);
        assert_eq!(catalog.count().unwrap(), 1);
    }

    #[test]
    fn test_variant_copies_the_thread_and_then_changes_independently() {
        let (catalog, id) = catalog_with_photo();
        let active = comment(1, 1);
        let deleted = version(&comment(2, 1), 3, true);
        catalog
            .merge_comments(id, &[active.clone(), deleted.clone()])
            .unwrap();

        let copy = catalog.create_variant(id).unwrap();
        assert_eq!(
            catalog.comment_projection(copy.id).unwrap(),
            catalog.comment_projection(id).unwrap(),
            "the copy starts with the same IDs, revisions, and tombstones"
        );

        // Later changes in either variant do not change the other.
        let edited = version(&active, 2, false);
        catalog.merge_comments(id, one(&edited)).unwrap();
        assert_eq!(
            catalog.comment(copy.id, active.id).unwrap(),
            Some(active.clone())
        );
        assert_eq!(catalog.comment(id, active.id).unwrap(), Some(edited));

        let copy_edit = version(&active, 5, false);
        catalog.merge_comments(copy.id, one(&copy_edit)).unwrap();
        assert_eq!(
            catalog.comment(copy.id, active.id).unwrap(),
            Some(copy_edit)
        );
        assert_eq!(catalog.comment(id, active.id).unwrap().unwrap().revision, 2);
        // The tombstone was copied too, and stays independent.
        assert_eq!(
            catalog.comment(copy.id, deleted.id).unwrap(),
            Some(deleted.clone())
        );
        catalog
            .merge_comments(id, &[version(&deleted, 4, true)])
            .unwrap();
        assert_eq!(catalog.comment(copy.id, deleted.id).unwrap(), Some(deleted));
    }

    #[test]
    fn test_removal_and_undo_restore_the_complete_thread() {
        let (catalog, id) = catalog_with_photo();
        let active = comment(1, 1);
        let deleted = version(&comment(2, 1), 2, true);
        catalog
            .merge_comments(id, &[active.clone(), deleted.clone()])
            .unwrap();
        let before = catalog.comment_projection(id).unwrap();

        let removed = [LibraryChange::Removed(vec![id])];
        catalog.remove_images(&[id]).unwrap();
        assert!(catalog.comment_projection(id).unwrap().is_empty());

        catalog.undo(&removed).unwrap();
        assert_eq!(catalog.comment_projection(id).unwrap(), before);
        assert_eq!(catalog.comments(id).unwrap(), [active]);

        // Redoing the removal and undoing it again restores the same rows.
        catalog.redo(&removed).unwrap();
        assert!(catalog.comment_projection(id).unwrap().is_empty());
        catalog.undo(&removed).unwrap();
        assert_eq!(catalog.comment_projection(id).unwrap(), before);

        // Forgotten photos cannot be restored.
        catalog.remove_images(&[id]).unwrap();
        catalog.forget_removed(&[id]).unwrap();
        assert!(catalog.undo(&removed).unwrap().images.is_empty());
        assert!(catalog.comment_projection(id).unwrap().is_empty());
    }
}
