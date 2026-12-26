//! Which photos changed since their sidecar was written.
//!
//! Triggers in the schema count the changes, so every change is noticed, no matter what makes it.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use lumenark_core::{
    CaptureTimeDetails, CustomMetadataField, CustomMetadataImportReport, Description, EditGraph,
    Flag, ImageId, Keyword, KeywordId, PhotoComment,
};
use rusqlite::{OptionalExtension, params};

use crate::error::CatalogError;
use crate::store::{CAPTURE_TIME, Catalog, image_id};

/// What the catalog knows about a photo and an XMP file can contain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhotoMetadata {
    pub rating: u8,
    pub label: Option<lumenark_core::ColorLabel>,
    pub flag: Flag,
    /// Each with the names of the keywords that contain it, starting at the top level.
    pub keywords: Vec<Vec<String>>,
    /// `None` if there are none.
    pub edits: Option<EditGraph>,
    pub description: Description,
    /// `None` if neither the camera nor another application stored it.
    pub captured_at: Option<NaiveDateTime>,
    /// Offset, zone, provenance, and original value for `captured_at`.
    pub capture_time_details: Option<CaptureTimeDetails>,
    /// Whether the value is an mtime/estimated value rather than a stored capture time.
    /// Defaults to false so older metadata constructors keep their known-time meaning.
    pub capture_time_is_estimated: bool,
    /// The complete comment thread, including tombstones. It is merged by stable ID and
    /// revision, so initial import and explicit re-import share one conflict rule.
    pub comments: Vec<PhotoComment>,
}

impl PhotoMetadata {
    /// Whether there is nothing that people decide while they edit and sort photos. Cameras
    /// describe most photos, which is not a reason for a sidecar. See also
    /// [`Catalog::has_own_description`].
    pub fn is_empty(&self) -> bool {
        let Self {
            rating,
            label,
            flag,
            keywords,
            edits,
            comments,
            ..
        } = self;
        let is_unsorted = *rating == 0 && label.is_none() && *flag == Flag::None;
        is_unsorted && keywords.is_empty() && edits.is_none() && comments.is_empty()
    }
}

/// A photo whose sidecar is outdated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingSidecar {
    pub image: ImageId,
    /// Number of the latest change.
    change: i64,
    /// Whether the sidecar was read or written before. Another one could contain something that
    /// is not in the catalog.
    pub is_known: bool,
}

impl Catalog {
    /// Photos whose sidecars must be written, without those that failed.
    pub fn pending_sidecars(&self, limit: usize) -> Result<Vec<PendingSidecar>, CatalogError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT image_id, change, is_known FROM sidecars
             WHERE change > written AND change > failed ORDER BY image_id LIMIT ?1",
        )?;
        let pending = statement.query_map([limit as i64], |row| {
            Ok(PendingSidecar {
                image: image_id(&row.get::<_, String>(0)?)?,
                change: row.get(1)?,
                is_known: row.get(2)?,
            })
        })?;
        Ok(pending.collect::<Result<_, _>>()?)
    }

    /// The state of the sidecars of these photos, whether they are outdated or not.
    pub fn sidecar_states(&self, ids: &[ImageId]) -> Result<Vec<PendingSidecar>, CatalogError> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT change, is_known FROM sidecars WHERE image_id = ?1")?;
        let state = |id: &ImageId| {
            let state = statement.query_row([id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)));
            // Photos without any change have no entry.
            let (change, is_known) = state.optional()?.unwrap_or((0, false));
            Ok(PendingSidecar {
                image: *id,
                change,
                is_known,
            })
        };
        ids.iter().map(state).collect()
    }

    /// Record which sidecars are written, and which ones could not be. Changes that were made
    /// in the meantime stay pending.
    pub fn finish_sidecars(
        &self,
        written: &[PendingSidecar],
        failed: &[PendingSidecar],
    ) -> Result<(), CatalogError> {
        let tx = self.write_transaction()?;
        for pending in written {
            tx.execute(
                // The photo could have been removed in the meantime.
                "INSERT INTO sidecars (image_id, change, written, is_known)
                 SELECT id, ?1, ?1, 1 FROM images WHERE id = ?2
                 ON CONFLICT (image_id) DO UPDATE SET written = ?1, is_known = 1",
                params![pending.change, pending.image.to_string()],
            )?;
        }
        for pending in failed {
            tx.execute(
                "UPDATE sidecars SET failed = ?1 WHERE image_id = ?2",
                params![pending.change, pending.image.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Try sidecars again that could not be written.
    pub fn retry_sidecars(&self) -> Result<(), CatalogError> {
        let sql = "UPDATE sidecars SET failed = 0 WHERE failed > written";
        self.conn.execute(sql, [])?;
        Ok(())
    }

    /// The names of all keywords of a photo, each with those around it, from the top level.
    pub fn keyword_names(&self, id: ImageId) -> Result<Vec<Vec<String>>, CatalogError> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT keyword_id FROM keyword_images WHERE image_id = ?1")?;
        let ids = statement.query_map([id.to_string()], |row| row.get(0).map(KeywordId))?;
        let ids = ids.collect::<Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let keywords = self.keywords()?;
        let keywords: HashMap<_, _> = keywords.iter().map(|k| (k.id, k)).collect();
        Ok(ids.iter().map(|id| names_of(&keywords, *id)).collect())
    }

    /// Replace the standard metadata of a photo with that of its sidecar. Comments are merged by
    /// stable ID and revision instead of replaced. Edits need an entry in the history, so
    /// [`Self::save_history`] replaces them.
    pub fn replace_metadata(
        &self,
        id: ImageId,
        metadata: &PhotoMetadata,
    ) -> Result<(), CatalogError> {
        self.replace_metadata_with_custom(id, metadata, &[])
            .map(|_| ())
    }

    /// Replace standard and custom metadata in one explicit re-import transaction, while merging
    /// the complete comment projection by stable ID and revision.
    pub fn replace_metadata_with_custom(
        &self,
        id: ImageId,
        metadata: &PhotoMetadata,
        custom: &[CustomMetadataField],
    ) -> Result<CustomMetadataImportReport, CatalogError> {
        let tx = self.write_transaction()?;
        tx.execute(
            "DELETE FROM keyword_images WHERE image_id = ?1",
            [id.to_string()],
        )?;
        self.set_metadata(id, metadata)?;
        self.set_known(&[id])?;
        let mut report = CustomMetadataImportReport::default();
        self.import_custom_metadata(id, custom, &mut report)?;
        tx.commit()?;
        Ok(report)
    }

    /// Set everything except for edits, as a part of another change.
    pub(crate) fn set_metadata(
        &self,
        id: ImageId,
        metadata: &PhotoMetadata,
    ) -> Result<(), CatalogError> {
        let label = metadata.label.map(lumenark_core::ColorLabel::as_str);
        let (description, captured_at) = (&metadata.description, metadata.captured_at);
        let details = metadata
            .capture_time_details
            .as_ref()
            .map(CaptureTimeDetails::to_json)
            .transpose()?;
        let rating = metadata.rating.min(lumenark_core::MAX_RATING);
        let changed = self.conn.execute(
            "UPDATE images SET rating = ?1, label = ?2, flag = ?3, title = ?4, caption = ?5,
                 copyright = ?6, creator = ?7, latitude = ?8, longitude = ?9,
                 captured_at = COALESCE(?10, captured_at),
                 capture_time_details = CASE
                     WHEN ?10 IS NOT NULL AND ?11 IS NULL THEN NULL
                     ELSE COALESCE(?11, capture_time_details)
                 END,
                 has_capture_time = CASE
                     WHEN ?10 IS NULL THEN has_capture_time
                     ELSE ?14 = 0
                 END,
                 location_is_removed = ?12, is_described = 1
             WHERE id = ?13",
            params![
                rating,
                label,
                metadata.flag.as_number(),
                description.title,
                description.caption,
                description.copyright,
                description.creator,
                description.location.map(|[latitude, _]| latitude),
                description.location.map(|[_, longitude]| longitude),
                captured_at.map(|time| time.format(CAPTURE_TIME).to_string()),
                details,
                description.location_is_removed,
                id.to_string(),
                metadata.capture_time_is_estimated,
            ],
        )?;
        if changed == 0 {
            return Err(CatalogError::ImageNotFound(id.to_string()));
        }
        for names in &metadata.keywords {
            let names = names.iter().map(String::as_str);
            if let Some(keyword) = self.keyword_with_names(None, names)? {
                self.link_keyword(keyword, id)?;
            }
        }
        // Comments merge by stable ID and revision in the same transaction, so initial import
        // and explicit re-import share one conflict rule and never replace the thread.
        self.merge_comments_in_transaction(id, &metadata.comments)?;
        Ok(())
    }

    /// Allow replacing sidecars that contain something the catalog does not.
    pub fn allow_overwriting_sidecars(&self, ids: &[ImageId]) -> Result<(), CatalogError> {
        let tx = self.write_transaction()?;
        self.set_known(ids)?;
        tx.commit()?;
        Ok(())
    }

    fn set_known(&self, ids: &[ImageId]) -> Result<(), CatalogError> {
        for id in ids {
            self.conn.execute(
                "INSERT INTO sidecars (image_id, is_known) VALUES (?1, 1)
                 ON CONFLICT (image_id) DO UPDATE SET is_known = 1, failed = 0",
                [id.to_string()],
            )?;
        }
        Ok(())
    }

    /// The catalog contains everything of the files now, so there is nothing to write.
    pub(crate) fn mark_sidecar_as_current(
        &self,
        id: ImageId,
        has_sidecar: bool,
    ) -> Result<(), CatalogError> {
        if !has_sidecar {
            // One that appears later is not known.
            let sql = "DELETE FROM sidecars WHERE image_id = ?1";
            self.conn.execute(sql, [id.to_string()])?;
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO sidecars (image_id, change, written, is_known) VALUES (?1, 0, 0, 1)
             ON CONFLICT (image_id) DO UPDATE SET written = change, is_known = 1",
            [id.to_string()],
        )?;
        Ok(())
    }
}

fn names_of(keywords: &HashMap<KeywordId, &Keyword>, id: KeywordId) -> Vec<String> {
    let mut names = Vec::new();
    let mut next = Some(id);
    while let Some(keyword) = next.and_then(|id| keywords.get(&id)) {
        names.push(keyword.name.clone());
        next = keyword.parent;
    }
    names.reverse();
    names
}

#[cfg(test)]
mod tests {
    use lumenark_core::{ColorLabel, ImageFormat, ImageRef};

    use super::*;

    fn catalog_with_photo() -> (Catalog, ImageId) {
        let catalog = Catalog::in_memory().unwrap();
        let image = ImageRef::new("/a.jpg".into(), 6, 4, ImageFormat::Jpeg, "hash".into());
        catalog.insert_image(&image).unwrap();
        (catalog, image.id)
    }

    /// Whether a sidecar is pending. Afterwards, it is not.
    fn is_changed(catalog: &Catalog) -> bool {
        let pending = catalog.pending_sidecars(10).unwrap();
        catalog.finish_sidecars(&pending, &[]).unwrap();
        !pending.is_empty()
    }

    #[test]
    fn test_all_changes_are_noticed() {
        let (catalog, id) = catalog_with_photo();
        assert!(!is_changed(&catalog), "new photos have nothing to write");
        catalog.set_rating(&[id], 3).unwrap();
        assert!(is_changed(&catalog));
        catalog.set_rating(&[id], 3).unwrap();
        assert!(!is_changed(&catalog), "the same value");
        catalog.set_label(&[id], Some(ColorLabel::Red)).unwrap();
        assert!(is_changed(&catalog));
        catalog.set_flag(&[id], Flag::Pick).unwrap();
        assert!(is_changed(&catalog));

        let rome = catalog.create_keyword(None, "Italy/Rome").unwrap();
        assert!(!is_changed(&catalog));
        catalog.add_keyword(rome, &[id]).unwrap();
        assert!(is_changed(&catalog));
        catalog.add_keyword(rome, &[id]).unwrap();
        let italy = catalog.create_keyword(None, "Italy").unwrap();
        catalog.rename_keyword(italy, "Italia").unwrap();
        assert!(is_changed(&catalog));
        assert_eq!(catalog.keyword_names(id).unwrap(), [["Italia", "Rome"]]);
        catalog.delete_keyword(italy).unwrap();
        assert!(is_changed(&catalog));
        assert!(catalog.keyword_names(id).unwrap().is_empty());

        let mut graph = EditGraph::new(id);
        graph.base.light.exposure = 1.0;
        catalog.update_edit_graph(id, &graph).unwrap();
        assert!(is_changed(&catalog));
        catalog
            .update_path("/a.jpg".as_ref(), "/b.jpg".as_ref())
            .unwrap();
        assert!(is_changed(&catalog));

        let keyword = catalog.create_keyword(None, "x").unwrap();
        catalog.add_keyword(keyword, &[id]).unwrap();
        catalog.delete_images(&[id]).unwrap();
        assert!(!is_changed(&catalog));
    }

    #[test]
    fn test_changes_while_writing_and_failures() {
        let (catalog, id) = catalog_with_photo();
        catalog.set_rating(&[id], 3).unwrap();
        let pending = catalog.pending_sidecars(10).unwrap();
        catalog.set_rating(&[id], 4).unwrap();
        catalog.finish_sidecars(&pending, &[]).unwrap();
        let pending = catalog.pending_sidecars(10).unwrap();
        assert_eq!(pending.len(), 1);
        catalog.finish_sidecars(&[], &pending).unwrap();
        assert!(catalog.pending_sidecars(10).unwrap().is_empty());
        catalog.retry_sidecars().unwrap();
        assert_eq!(catalog.pending_sidecars(10).unwrap(), pending);
        catalog.finish_sidecars(&[], &pending).unwrap();
        catalog.set_rating(&[id], 5).unwrap();
        assert!(is_changed(&catalog));
    }

    #[test]
    fn test_metadata_is_replaced() {
        let (catalog, id) = catalog_with_photo();
        catalog.set_rating(&[id], 2).unwrap();
        let old = catalog.create_keyword(None, "old").unwrap();
        catalog.add_keyword(old, &[id]).unwrap();
        let metadata = PhotoMetadata {
            rating: 5,
            label: Some(ColorLabel::Blue),
            flag: Flag::Pick,
            keywords: vec![vec!["Italy".into(), "a/b".into()], vec![]],
            edits: None,
            description: Description {
                title: Some("Title".into()),
                location: Some([-48.5, 2.25]),
                ..Description::default()
            },
            captured_at: chrono::DateTime::UNIX_EPOCH.naive_utc().into(),
            capture_time_details: None,
            capture_time_is_estimated: false,
            comments: Vec::new(),
        };
        catalog.replace_metadata(id, &metadata).unwrap();
        let (image, _) = catalog.get_image(id).unwrap();
        assert_eq!((image.rating, image.flag), (5, Flag::Pick));
        assert_eq!(image.label, Some(ColorLabel::Blue));
        assert_eq!(catalog.keyword_names(id).unwrap(), [["Italy", "a-b"]]);
        assert!(catalog.pending_sidecars(1).unwrap()[0].is_known);
        assert!(catalog.replace_metadata(ImageId::new(), &metadata).is_err());
    }
}
