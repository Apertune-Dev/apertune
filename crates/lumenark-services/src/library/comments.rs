use chrono::Utc;
use lumenark_catalog::Catalog;
use lumenark_core::{
    CommentId, ImageId, PhotoComment, normalize_comment_author, normalize_comment_body,
};

use crate::error::ServiceError;

/// The active comments of one variant, oldest first.
pub fn list_comments(catalog: &Catalog, image: ImageId) -> Result<Vec<PhotoComment>, ServiceError> {
    Ok(catalog.comments(image)?)
}

/// Add a comment as the current Collaboration identity.
pub fn add_comment(
    catalog: &Catalog,
    image: ImageId,
    author: &str,
    body: &str,
) -> Result<PhotoComment, ServiceError> {
    let author = normalize_comment_author(author).map_err(invalid)?;
    let body = normalize_comment_body(body).map_err(invalid)?;
    let comment = PhotoComment::new(&author, &body, Utc::now()).map_err(invalid)?;
    catalog.merge_comments(image, std::slice::from_ref(&comment))?;
    get_current(catalog, image, comment.id)
}

/// Edit the current body. New frontends should use [`edit_comment_at_revision`] with the
/// revision they loaded, so a stale editor is rejected instead of replacing newer work.
pub fn edit_comment(
    catalog: &Catalog,
    image: ImageId,
    id: CommentId,
    body: &str,
) -> Result<PhotoComment, ServiceError> {
    let revision = get_current(catalog, image, id)?.revision;
    edit_comment_at_revision(catalog, image, id, body, revision)
}

/// Edit only the body if the comment is still at `expected_revision`.
/// Authorship and creation time stay as they were. The expected-row comparison and the merge
/// are atomic in the catalog, so a concurrent edit or delete cannot be overwritten silently.
pub fn edit_comment_at_revision(
    catalog: &Catalog,
    image: ImageId,
    id: CommentId,
    body: &str,
    expected_revision: u64,
) -> Result<PhotoComment, ServiceError> {
    let body = normalize_comment_body(body).map_err(invalid)?;
    let current = get_current(catalog, image, id)?;
    if current.revision != expected_revision {
        return Err(conflict(id));
    }
    if current.deleted {
        return Err(ServiceError::InvalidParameter(
            "a deleted comment cannot be edited".into(),
        ));
    }
    let mut edited = current.clone();
    edited.body = body;
    edited.revision = next_revision(current.revision)?;
    if !catalog.merge_comment_if_current(image, &current, &edited)? {
        return Err(conflict(id));
    }
    get_current(catalog, image, id)
}

/// Delete the current comment. New frontends should use [`delete_comment_at_revision`] with
/// the revision they loaded, so a stale confirmation cannot delete newer work.
pub fn delete_comment(
    catalog: &Catalog,
    image: ImageId,
    id: CommentId,
) -> Result<PhotoComment, ServiceError> {
    let revision = get_current(catalog, image, id)?.revision;
    delete_comment_at_revision(catalog, image, id, revision)
}

/// Hide a comment and retain a newer tombstone if it is still at `expected_revision`.
pub fn delete_comment_at_revision(
    catalog: &Catalog,
    image: ImageId,
    id: CommentId,
    expected_revision: u64,
) -> Result<PhotoComment, ServiceError> {
    let current = get_current(catalog, image, id)?;
    if current.revision != expected_revision {
        return Err(conflict(id));
    }
    if current.deleted {
        return Err(ServiceError::InvalidParameter(
            "the comment is already deleted".into(),
        ));
    }
    let mut deleted = current.clone();
    deleted.deleted = true;
    deleted.revision = next_revision(current.revision)?;
    if !catalog.merge_comment_if_current(image, &current, &deleted)? {
        return Err(conflict(id));
    }
    get_current(catalog, image, id)
}

/// The complete projection, including tombstones, for sidecar and export workflows.
pub fn comment_projection(
    catalog: &Catalog,
    image: ImageId,
) -> Result<Vec<PhotoComment>, ServiceError> {
    Ok(catalog.comment_projection(image)?)
}

fn get_current(
    catalog: &Catalog,
    image: ImageId,
    id: CommentId,
) -> Result<PhotoComment, ServiceError> {
    catalog
        .comment(image, id)?
        .ok_or_else(|| ServiceError::CommentNotFound(id.to_string()))
}

fn next_revision(revision: u64) -> Result<u64, ServiceError> {
    revision
        .checked_add(1)
        .filter(|next| i64::try_from(*next).is_ok())
        .ok_or_else(|| ServiceError::InvalidParameter("the comment revision is too large".into()))
}

fn conflict(id: CommentId) -> ServiceError {
    ServiceError::CommentConflict(id.to_string())
}

fn invalid(error: lumenark_core::CoreError) -> ServiceError {
    ServiceError::InvalidParameter(error.to_string())
}

#[cfg(test)]
mod tests {
    use lumenark_core::{ImageFormat, ImageRef};

    use super::*;

    fn catalog_with_photo() -> (Catalog, ImageId) {
        let catalog = Catalog::in_memory().unwrap();
        let image = ImageRef::new("/a.jpg".into(), 6, 4, ImageFormat::Jpeg, "hash".into());
        catalog.insert_image(&image).unwrap();
        (catalog, image.id)
    }

    #[test]
    fn add_edit_delete_and_projection() {
        let (catalog, image) = catalog_with_photo();
        let added = add_comment(&catalog, image, "  Ada  ", "  First line\nSecond line  ").unwrap();
        assert_eq!(added.author, "Ada");
        assert_eq!(added.body, "First line\nSecond line");
        assert_eq!(added.revision, 1);
        assert_eq!(
            list_comments(&catalog, image).unwrap(),
            std::slice::from_ref(&added)
        );

        let edited = edit_comment_at_revision(&catalog, image, added.id, "Edited", 1).unwrap();
        assert_eq!(edited.body, "Edited");
        assert_eq!(edited.author, added.author);
        assert_eq!(edited.created_at, added.created_at);
        assert_eq!(edited.revision, 2);

        let deleted = delete_comment_at_revision(&catalog, image, added.id, 2).unwrap();
        assert!(deleted.deleted);
        assert_eq!(deleted.revision, 3);
        assert!(list_comments(&catalog, image).unwrap().is_empty());
        assert_eq!(comment_projection(&catalog, image).unwrap(), [deleted]);
    }

    #[test]
    fn stale_edit_and_delete_are_conflicts_and_leave_the_newer_row() {
        let (catalog, image) = catalog_with_photo();
        let added = add_comment(&catalog, image, "Ada", "Original").unwrap();
        let newer = edit_comment_at_revision(&catalog, image, added.id, "Newer", 1).unwrap();

        let stale = edit_comment_at_revision(&catalog, image, added.id, "Stale", 1);
        assert!(matches!(stale, Err(ServiceError::CommentConflict(_))));
        assert_eq!(
            catalog.comment(image, added.id).unwrap(),
            Some(newer.clone())
        );
        let stale_delete = delete_comment_at_revision(&catalog, image, added.id, 1);
        assert!(matches!(
            stale_delete,
            Err(ServiceError::CommentConflict(_))
        ));
        assert_eq!(
            catalog.comment(image, added.id).unwrap(),
            Some(newer.clone())
        );

        // A current delete succeeds once; replaying its old precondition fails.
        let deleted = delete_comment_at_revision(&catalog, image, added.id, 2).unwrap();
        assert!(deleted.deleted);
        assert!(matches!(
            delete_comment_at_revision(&catalog, image, added.id, 2),
            Err(ServiceError::CommentConflict(_) | ServiceError::InvalidParameter(_))
        ));
        assert!(matches!(
            edit_comment_at_revision(&catalog, image, added.id, "Resurrect", 3),
            Err(ServiceError::InvalidParameter(_))
        ));
    }

    #[test]
    fn revision_overflow_is_rejected_without_changing_the_row() {
        let (catalog, image) = catalog_with_photo();
        let added = add_comment(&catalog, image, "Ada", "Body").unwrap();
        let mut largest = added.clone();
        largest.revision = i64::MAX as u64;
        catalog
            .merge_comments(image, std::slice::from_ref(&largest))
            .unwrap();

        assert!(matches!(
            edit_comment_at_revision(&catalog, image, added.id, "Edited", largest.revision),
            Err(ServiceError::InvalidParameter(_))
        ));
        assert!(matches!(
            delete_comment_at_revision(&catalog, image, added.id, largest.revision),
            Err(ServiceError::InvalidParameter(_))
        ));
        assert_eq!(catalog.comment(image, added.id).unwrap(), Some(largest));
    }

    #[test]
    fn invalid_and_unknown_operations_do_not_change_the_thread() {
        let (catalog, image) = catalog_with_photo();
        assert!(add_comment(&catalog, image, "Ada", "  ").is_err());
        assert!(list_comments(&catalog, image).unwrap().is_empty());
        let added = add_comment(&catalog, image, "Ada", "Body").unwrap();
        assert!(edit_comment_at_revision(&catalog, image, added.id, "\n", 1).is_err());
        assert_eq!(
            catalog.comment(image, added.id).unwrap(),
            Some(added.clone())
        );
        assert!(matches!(
            edit_comment_at_revision(&catalog, image, CommentId::new(), "Body", 1),
            Err(ServiceError::CommentNotFound(_))
        ));
        assert!(add_comment(&catalog, ImageId::new(), "Ada", "Body").is_err());
    }
}
