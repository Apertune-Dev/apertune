//! Taking back changes of the library.
//!
//! Removed photos are kept in temporary tables, which SQLite deletes with the connection.

use chrono::NaiveDateTime;
use lumenark_core::{
    CaptureTimeDetails, ColorLabel, CustomFieldId, DescriptionText, Flag, FolderId, ImageId,
    KeywordId,
};
use rusqlite::{OptionalExtension, params};

use crate::error::CatalogError;
use crate::file_change::FileChange;
use crate::kept_photos::KeptDecision;
use crate::store::{CAPTURE_TIME, Catalog};
use crate::tree::{FOLDERS, KEYWORDS, Tree};
use crate::tree_undo::NodesChange;

/// A value of a photo.
#[derive(Debug, Clone, PartialEq)]
pub enum PhotoValue {
    Rating(u8),
    Label(Option<ColorLabel>),
    Flag(Flag),
    /// `None` if it is unknown, and empty if it was removed.
    Text(DescriptionText, Option<String>),
    Location {
        location: Option<[f64; 2]>,
        is_removed: bool,
    },
    /// A custom value. `None` is no row; `Some("")` is an intentional clearing.
    CustomField {
        field_id: CustomFieldId,
        value: Option<String>,
    },
    CaptureTime {
        time: Option<NaiveDateTime>,
        /// Whether it is more than the date of the file.
        is_known: bool,
        details: Option<Box<CaptureTimeDetails>>,
    },
}

/// Something that changed in the library.
#[derive(Debug, Clone, PartialEq)]
pub enum LibraryChange {
    /// `before` and `after` are values of the same kind.
    Value {
        image: ImageId,
        before: PhotoValue,
        after: PhotoValue,
    },
    /// Photos that were added to a folder, or removed from it.
    Folder {
        folder: FolderId,
        images: Vec<ImageId>,
        is_added: bool,
    },
    /// Photos that got a keyword, or lost it.
    Keyword {
        keyword: KeywordId,
        images: Vec<ImageId>,
        is_added: bool,
    },
    /// Photos that were deleted with [`Catalog::remove_images`].
    Removed(Vec<ImageId>),
    /// A photo uses another file. See [`Catalog::resolve_similar`].
    File(Box<FileChange>),
    /// Similar photos that all stay. See [`Catalog::resolve_similar`].
    Kept(KeptDecision),
    /// Folders or keywords themselves.
    Nodes(NodesChange),
}

/// What is different after undoing or redoing changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    pub images: Vec<ImageId>,
    /// Whether folders or keywords themselves are different.
    pub has_nodes: bool,
    /// Whether decisions to keep similar photos are different.
    pub has_kept: bool,
}

/// The tables with rows of photos, except for `images` itself. All have an `image_id`.
const PHOTO_TABLES: [&str; 6] = [
    "history_entries",
    "folder_images",
    "keyword_images",
    "sidecars",
    "custom_field_values",
    "photo_comments",
];

/// Copies of all tables that contain something about photos, without rows.
pub(crate) const REMOVED_TABLES: &str = "
CREATE TEMP TABLE IF NOT EXISTS removed_images AS SELECT * FROM main.images WHERE 0;
CREATE TEMP TABLE IF NOT EXISTS removed_history_entries AS
    SELECT * FROM main.history_entries WHERE 0;
CREATE TEMP TABLE IF NOT EXISTS removed_folder_images AS SELECT * FROM main.folder_images WHERE 0;
CREATE TEMP TABLE IF NOT EXISTS removed_keyword_images AS
    SELECT * FROM main.keyword_images WHERE 0;
CREATE TEMP TABLE IF NOT EXISTS removed_sidecars AS SELECT * FROM main.sidecars WHERE 0;
CREATE TEMP TABLE IF NOT EXISTS removed_custom_field_values AS
    SELECT * FROM main.custom_field_values WHERE 0;
CREATE TEMP TABLE IF NOT EXISTS removed_photo_comments AS
    SELECT * FROM main.photo_comments WHERE 0;
CREATE TEMP TABLE IF NOT EXISTS removed_companions AS SELECT * FROM main.companions WHERE 0;
CREATE INDEX IF NOT EXISTS temp.idx_removed_images ON removed_images(id);
CREATE INDEX IF NOT EXISTS temp.idx_removed_history ON removed_history_entries(image_id);
CREATE INDEX IF NOT EXISTS temp.idx_removed_folders ON removed_folder_images(image_id);
CREATE INDEX IF NOT EXISTS temp.idx_removed_keywords ON removed_keyword_images(image_id);
CREATE INDEX IF NOT EXISTS temp.idx_removed_sidecars ON removed_sidecars(image_id);
CREATE INDEX IF NOT EXISTS temp.idx_removed_custom_values
    ON removed_custom_field_values(image_id);
CREATE INDEX IF NOT EXISTS temp.idx_removed_photo_comments ON removed_photo_comments(image_id);
CREATE INDEX IF NOT EXISTS temp.idx_removed_companions ON removed_companions(photo_path);
";

impl Catalog {
    /// Delete images like [`Self::delete_images`], but keep everything about them until the
    /// catalog is closed, for [`Self::undo`].
    pub fn remove_images(&self, ids: &[ImageId]) -> Result<(), CatalogError> {
        let tx = self.write_transaction()?;
        self.conn.execute_batch(REMOVED_TABLES)?;
        for id in ids {
            if !self.move_to_removed(*id)? {
                return Err(CatalogError::ImageNotFound(id.to_string()));
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Delete what is kept about removed images, which cannot be restored then.
    pub fn forget_removed(&self, ids: &[ImageId]) -> Result<(), CatalogError> {
        let tx = self.write_transaction()?;
        self.conn.execute_batch(REMOVED_TABLES)?;
        for id in ids {
            self.delete_removed(*id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Take changes back, the last one first, all or none of them. Returns what is
    /// different now.
    ///
    /// Values stay if something else changed them in the meantime.
    pub fn undo(&self, changes: &[LibraryChange]) -> Result<Changed, CatalogError> {
        let tx = self.write_transaction()?;
        let mut changed = Changed::default();
        for change in changes.iter().rev() {
            self.apply_change(change, true, &mut changed)?;
        }
        tx.commit()?;
        remove_duplicates(&mut changed.images);
        Ok(changed)
    }

    /// Make changes again that were taken back. See [`Self::undo`].
    pub fn redo(&self, changes: &[LibraryChange]) -> Result<Changed, CatalogError> {
        let tx = self.write_transaction()?;
        let mut changed = Changed::default();
        for change in changes {
            self.apply_change(change, false, &mut changed)?;
        }
        tx.commit()?;
        remove_duplicates(&mut changed.images);
        Ok(changed)
    }

    fn apply_change(
        &self,
        change: &LibraryChange,
        is_undo: bool,
        changed: &mut Changed,
    ) -> Result<(), CatalogError> {
        match change {
            LibraryChange::Value {
                image,
                before,
                after,
            } => {
                let (from, to) = if is_undo {
                    (after, before)
                } else {
                    (before, after)
                };
                if self.replace_value(*image, from, to)? {
                    changed.images.push(*image);
                }
            }
            LibraryChange::Folder {
                folder,
                images,
                is_added,
            } => {
                let adds = *is_added != is_undo;
                changed
                    .images
                    .extend(FOLDERS.change_links(self, folder.0, images, adds)?);
            }
            LibraryChange::Keyword {
                keyword,
                images,
                is_added,
            } => {
                let adds = *is_added != is_undo;
                changed
                    .images
                    .extend(KEYWORDS.change_links(self, keyword.0, images, adds)?);
            }
            LibraryChange::File(file) => {
                if self.apply_file_change(file, is_undo)? {
                    changed.images.push(file.image);
                }
            }
            LibraryChange::Kept(decision) => {
                self.apply_kept(decision, is_undo)?;
                changed.has_kept = true;
            }
            LibraryChange::Nodes(nodes) => changed.has_nodes |= self.apply_nodes(nodes, is_undo)?,
            LibraryChange::Removed(images) => {
                self.conn.execute_batch(REMOVED_TABLES)?;
                for id in images {
                    let is_changed = if is_undo {
                        self.restore_removed(*id)?
                    } else {
                        self.move_to_removed(*id)?
                    };
                    if is_changed {
                        changed.images.push(*id);
                    }
                }
            }
        }
        Ok(())
    }

    /// Set a value if it is still `from`. Returns whether it was.
    fn replace_value(
        &self,
        id: ImageId,
        from: &PhotoValue,
        to: &PhotoValue,
    ) -> Result<bool, CatalogError> {
        let image_id = id;
        let id = id.to_string();
        let set = |column: &str, from: &dyn rusqlite::ToSql, to: &dyn rusqlite::ToSql| {
            let sql = format!("UPDATE images SET {column} = ?1 WHERE id = ?2 AND {column} IS ?3");
            let mut statement = self.conn.prepare_cached(&sql)?;
            statement.execute(params![to, id, from])
        };
        let count = match (from, to) {
            (PhotoValue::Rating(from), PhotoValue::Rating(to)) => set("rating", from, to)?,
            (PhotoValue::Label(from), PhotoValue::Label(to)) => {
                let [from, to] = [from, to].map(|label| label.map(ColorLabel::as_str));
                set("label", &from, &to)?
            }
            (PhotoValue::Flag(from), PhotoValue::Flag(to)) => {
                set("flag", &from.as_number(), &to.as_number())?
            }
            (PhotoValue::Text(text, from), PhotoValue::Text(_, to)) => {
                set(text_column(*text), from, to)?
            }
            (
                PhotoValue::Location {
                    location: from,
                    is_removed: was_removed,
                },
                PhotoValue::Location {
                    location: to,
                    is_removed,
                },
            ) => self.conn.execute(
                "UPDATE images SET latitude = ?1, longitude = ?2, location_is_removed = ?3
                 WHERE id = ?4
                     AND latitude IS ?5 AND longitude IS ?6 AND location_is_removed IS ?7",
                params![
                    to.map(|[latitude, _]| latitude),
                    to.map(|[_, longitude]| longitude),
                    is_removed,
                    id,
                    from.map(|[latitude, _]| latitude),
                    from.map(|[_, longitude]| longitude),
                    was_removed,
                ],
            )?,
            (
                PhotoValue::CustomField {
                    field_id: from_field,
                    value: from,
                },
                PhotoValue::CustomField {
                    field_id: to_field,
                    value: to,
                },
            ) if from_field == to_field => {
                if self.replace_custom_field_value(image_id, *from_field, from, to)? {
                    1
                } else {
                    0
                }
            }
            (
                PhotoValue::CaptureTime {
                    time: from,
                    is_known: was_known,
                    details: from_details,
                },
                PhotoValue::CaptureTime {
                    time: to,
                    is_known,
                    details: to_details,
                },
            ) => {
                let [from, to] =
                    [from, to].map(|time| time.map(|time| time.format(CAPTURE_TIME).to_string()));
                let from_details = from_details
                    .as_deref()
                    .map(CaptureTimeDetails::to_json)
                    .transpose()?;
                let to_details = to_details
                    .as_deref()
                    .map(CaptureTimeDetails::to_json)
                    .transpose()?;
                self.conn.execute(
                    "UPDATE images SET captured_at = ?1, has_capture_time = ?2,
                         capture_time_details = ?3
                     WHERE id = ?4 AND captured_at IS ?5 AND has_capture_time IS ?6
                         AND capture_time_details IS ?7",
                    params![to, is_known, to_details, id, from, was_known, from_details],
                )?
            }
            // Values of different kinds.
            _ => 0,
        };
        Ok(count > 0)
    }

    /// Returns whether the image existed. Needs a transaction and [`REMOVED_TABLES`].
    pub(crate) fn move_to_removed(&self, id: ImageId) -> Result<bool, CatalogError> {
        self.delete_removed(id)?;
        let id = id.to_string();
        let sql = "INSERT INTO temp.removed_images SELECT * FROM main.images WHERE id = ?1";
        if self.execute_cached(sql, &id)? == 0 {
            return Ok(false);
        }
        for table in PHOTO_TABLES {
            let sql = format!(
                "INSERT INTO temp.removed_{table} SELECT * FROM main.{table} WHERE image_id = ?1"
            );
            self.execute_cached(&sql, &id)?;
        }
        // It is deleted with the last photo that uses the file.
        let sql = "INSERT INTO temp.removed_companions SELECT * FROM main.companions
                   WHERE photo_path = (SELECT path FROM main.images WHERE id = ?1)";
        self.execute_cached(sql, &id)?;
        self.execute_cached("DELETE FROM main.images WHERE id = ?1", &id)?;
        Ok(true)
    }

    /// Returns whether anything was kept about the image. Needs a transaction and
    /// [`REMOVED_TABLES`].
    fn restore_removed(&self, id: ImageId) -> Result<bool, CatalogError> {
        let key = id.to_string();
        let sql = "SELECT path, variant FROM temp.removed_images WHERE id = ?1";
        let mut statement = self.conn.prepare_cached(sql)?;
        let photo = statement.query_row([&key], |row| Ok((row.get(0)?, row.get(1)?)));
        let Some((path, variant)): Option<(String, u32)> = photo.optional()? else {
            return Ok(false);
        };

        // The file may have been imported again.
        let sql = "SELECT EXISTS (SELECT 1 FROM main.images WHERE path = ?1 AND variant = ?2),
                       (SELECT MAX(variant) FROM main.images WHERE path = ?1)";
        let mut statement = self.conn.prepare_cached(sql)?;
        let (is_taken, last): (bool, Option<u32>) =
            statement.query_row(params![path, variant], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if is_taken {
            self.conn.execute(
                "UPDATE temp.removed_images SET variant = ?1 WHERE id = ?2",
                params![last.unwrap_or(0) + 1, key],
            )?;
        }

        let sql = "INSERT INTO main.images SELECT * FROM temp.removed_images WHERE id = ?1";
        self.execute_cached(sql, &key)?;
        // Another entry could have got the number of a deleted one.
        let sql = "INSERT INTO main.history_entries
                       (image_id, position, name, edit_graph, created_at)
                   SELECT image_id, position, name, edit_graph, created_at
                   FROM temp.removed_history_entries WHERE image_id = ?1";
        self.execute_cached(sql, &key)?;
        let sql = "INSERT INTO main.custom_field_values
                   SELECT * FROM temp.removed_custom_field_values WHERE image_id = ?1";
        self.execute_cached(sql, &key)?;
        let sql = "INSERT INTO main.photo_comments
                   SELECT * FROM temp.removed_photo_comments WHERE image_id = ?1";
        self.execute_cached(sql, &key)?;
        for tree in [&FOLDERS, &KEYWORDS] {
            let (nodes, links, column) = (tree.nodes, tree.links, tree.node_column);
            let sql = format!(
                "INSERT INTO main.{links} SELECT * FROM temp.removed_{links}
                 WHERE image_id = ?1 AND {column} IN (SELECT id FROM main.{nodes})"
            );
            self.execute_cached(&sql, &key)?;
        }
        self.restore_companion(&path)?;
        self.restore_sidecar(&key, is_taken)?;
        self.delete_removed(id)?;
        Ok(true)
    }

    fn restore_companion(&self, photo_path: &str) -> Result<(), CatalogError> {
        // A photo is not the companion of another one at the same time.
        let sql = "DELETE FROM main.companions WHERE path = ?1";
        self.execute_cached(sql, photo_path)?;
        let sql = "INSERT OR IGNORE INTO main.companions
                   SELECT * FROM temp.removed_companions WHERE photo_path = ?1
                       AND path NOT IN (SELECT path FROM main.images)";
        self.execute_cached(sql, photo_path)?;
        Ok(())
    }

    fn restore_sidecar(&self, id: &str, is_copy: bool) -> Result<(), CatalogError> {
        // Restoring keywords counts as a change.
        self.execute_cached("DELETE FROM main.sidecars WHERE image_id = ?1", id)?;
        // Keywords could have been renamed, and a virtual copy could have written the sidecar.
        // That of a new copy is from another photo, so its content is not known.
        let sql = format!(
            "INSERT INTO main.sidecars (image_id, change, written, failed, is_known)
             SELECT image_id, change + 1, written, 0, {} FROM temp.removed_sidecars
             WHERE image_id = ?1",
            if is_copy { "0" } else { "is_known" }
        );
        self.execute_cached(&sql, id)?;
        Ok(())
    }

    fn delete_removed(&self, id: ImageId) -> Result<(), CatalogError> {
        let id = id.to_string();
        // Virtual copies of a photo share its companion.
        let sql = "DELETE FROM temp.removed_companions
                   WHERE photo_path = (SELECT path FROM temp.removed_images WHERE id = ?1)
                       AND photo_path NOT IN
                           (SELECT path FROM temp.removed_images WHERE id != ?1)";
        self.execute_cached(sql, &id)?;
        for table in PHOTO_TABLES {
            let sql = format!("DELETE FROM temp.removed_{table} WHERE image_id = ?1");
            self.execute_cached(&sql, &id)?;
        }
        self.execute_cached("DELETE FROM temp.removed_images WHERE id = ?1", &id)?;
        Ok(())
    }

    fn execute_cached(&self, sql: &str, value: &str) -> Result<usize, CatalogError> {
        Ok(self.conn.prepare_cached(sql)?.execute([value])?)
    }
}

impl Tree {
    /// Add photos to a node or remove them. Nodes and photos that do not exist any more are left
    /// out. Returns the photos that changed.
    fn change_links(
        &self,
        catalog: &Catalog,
        id: i64,
        images: &[ImageId],
        adds: bool,
    ) -> Result<Vec<ImageId>, CatalogError> {
        let (nodes, links, column) = (self.nodes, self.links, self.node_column);
        let sql = if adds {
            format!(
                "INSERT OR IGNORE INTO {links} ({column}, image_id)
                 SELECT {nodes}.id, images.id FROM {nodes}, images
                 WHERE {nodes}.id = ?1 AND images.id = ?2"
            )
        } else {
            format!("DELETE FROM {links} WHERE {column} = ?1 AND image_id = ?2")
        };
        let mut statement = catalog.conn.prepare_cached(&sql)?;
        let mut changed = Vec::new();
        for image in images {
            if statement.execute(params![id, image.to_string()])? > 0 {
                changed.push(*image);
            }
        }
        Ok(changed)
    }
}

fn text_column(text: DescriptionText) -> &'static str {
    match text {
        DescriptionText::Title => "title",
        DescriptionText::Caption => "caption",
        DescriptionText::Creator => "creator",
        DescriptionText::Copyright => "copyright",
    }
}

fn remove_duplicates(ids: &mut Vec<ImageId>) {
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
}

#[cfg(test)]
mod tests {
    use lumenark_core::{ImageFormat, ImageRef};

    use super::*;

    fn insert(catalog: &Catalog, path: &str) -> ImageId {
        let image = ImageRef::new(path.into(), 60, 40, ImageFormat::Jpeg, "hash".into());
        catalog.insert_image(&image).unwrap();
        image.id
    }

    /// All rows of a table as text.
    fn rows(catalog: &Catalog, table: &str) -> Vec<String> {
        let sql = format!("SELECT * FROM main.{table}");
        let mut statement = catalog.conn.prepare(&sql).unwrap();
        let columns = statement.column_count();
        let rows = statement.query_map([], |row| {
            (0..columns)
                .map(|i| Ok(format!("{:?}", row.get_ref(i)?)))
                .collect::<Result<Vec<_>, _>>()
        });
        let mut rows: Vec<_> = rows.unwrap().map(|row| row.unwrap().join("|")).collect();
        rows.sort();
        rows
    }

    #[test]
    fn test_removed_photos_come_back_with_everything() {
        let catalog = Catalog::in_memory().unwrap();
        let id = insert(&catalog, "/a.nef");
        let other = insert(&catalog, "/b.jpg");
        let copy = catalog.create_variant(id).unwrap().id;
        let folder = catalog.create_folder(None, "Trips").unwrap();
        let keyword = catalog.create_keyword(None, "Italy/Rome").unwrap();
        catalog.add_to_folder(folder, &[id, other]).unwrap();
        catalog.add_keyword(keyword, &[id, copy]).unwrap();
        catalog.set_rating(&[id, copy], 4).unwrap();
        let title = |_: &ImageRef, description: &mut lumenark_core::Description| {
            description.set_text(DescriptionText::Title, "Rome");
        };
        catalog.change_descriptions(&[id], title).unwrap();
        catalog
            .conn
            .execute(
                "INSERT INTO companions VALUES ('/a.nef', '/a.jpg', 'other')",
                [],
            )
            .unwrap();
        catalog
            .conn
            .execute(
                "INSERT INTO history_entries (image_id, position, name, edit_graph, created_at)
                 VALUES (?1, 1, 'Exposure', '{}', '')",
                [id.to_string()],
            )
            .unwrap();

        let tables = [
            "images",
            "folder_images",
            "keyword_images",
            "companions",
            "folders",
            "keywords",
        ];
        let read = || tables.map(|table| rows(&catalog, table));
        let history = || {
            let mut entries = rows(&catalog, "history_entries");
            for entry in &mut entries {
                // Without the number of the row.
                *entry = entry.split_once('|').unwrap().1.to_string();
            }
            entries.sort();
            entries
        };
        let before = (read(), history());

        let removed = [LibraryChange::Removed(vec![id, copy])];
        catalog.remove_images(&[id, copy]).unwrap();
        assert_eq!(catalog.count().unwrap(), 1);
        assert!(rows(&catalog, "companions").is_empty());

        for _ in 0..2 {
            assert_eq!(catalog.undo(&removed).unwrap().images, [id, copy]);
            assert_eq!((read(), history()), before);
            // Nothing is left to restore.
            assert!(catalog.undo(&removed).unwrap().images.is_empty());
            assert_eq!(catalog.redo(&removed).unwrap().images, [id, copy]);
            assert_eq!(catalog.count().unwrap(), 1);
        }
    }

    #[test]
    fn test_all_tables_with_photos_are_kept() {
        let catalog = Catalog::in_memory().unwrap();
        let sql = "SELECT m.name FROM main.sqlite_master m, pragma_table_info(m.name) c
                   WHERE m.type = 'table' AND c.name = 'image_id' ORDER BY m.name";
        let mut statement = catalog.conn.prepare(sql).unwrap();
        let found = statement.query_map([], |row| row.get::<_, String>(0));
        let found: Vec<_> = found.unwrap().map(Result::unwrap).collect();
        let mut expected = PHOTO_TABLES;
        expected.sort_unstable();
        assert_eq!(found, expected);
    }

    #[test]
    fn test_photo_that_was_imported_again() {
        let catalog = Catalog::in_memory().unwrap();
        let id = insert(&catalog, "/a.jpg");
        catalog.set_rating(&[id], 5).unwrap();
        catalog.remove_images(&[id]).unwrap();
        let again = insert(&catalog, "/a.jpg");

        let removed = [LibraryChange::Removed(vec![id])];
        assert_eq!(catalog.undo(&removed).unwrap().images, [id]);
        let (image, _) = catalog.get_image(id).unwrap();
        assert_eq!((image.variant, image.rating), (1, 5));
        let (image, _) = catalog.get_image(again).unwrap();
        assert_eq!((image.variant, image.rating), (0, 0));
        // Its sidecar could be from the other photo.
        let state = catalog.sidecar_states(&[id]).unwrap();
        assert!(!state[0].is_known);
    }

    #[test]
    fn test_companion_that_became_a_photo() {
        let catalog = Catalog::in_memory().unwrap();
        let id = insert(&catalog, "/a.nef");
        let sql = "INSERT INTO companions VALUES ('/a.nef', '/a.jpg', 'other')";
        catalog.conn.execute(sql, []).unwrap();
        catalog.remove_images(&[id]).unwrap();
        insert(&catalog, "/a.jpg");
        catalog.undo(&[LibraryChange::Removed(vec![id])]).unwrap();
        assert!(rows(&catalog, "companions").is_empty());
        assert_eq!(catalog.count().unwrap(), 2);
    }

    #[test]
    fn test_folders_and_keywords_that_were_deleted_while_removed() {
        let catalog = Catalog::in_memory().unwrap();
        let id = insert(&catalog, "/a.jpg");
        let folder = catalog.create_folder(None, "Old").unwrap();
        catalog.add_to_folder(folder, &[id]).unwrap();
        let [rome, sea] = ["Rome", "Sea"].map(|name| catalog.create_keyword(None, name).unwrap());
        catalog.add_keyword(rome, &[id]).unwrap();
        catalog.add_keyword(sea, &[id]).unwrap();
        catalog.remove_images(&[id]).unwrap();

        catalog.delete_folder(folder).unwrap();
        catalog.create_folder(None, "New").unwrap();
        catalog.delete_keyword(rome).unwrap();

        let removed = [LibraryChange::Removed(vec![id])];
        catalog.undo(&removed).unwrap();
        assert!(catalog.folder_contents().unwrap().is_empty());
        assert_eq!(catalog.keyword_names(id).unwrap(), [["Sea"]]);
    }

    #[test]
    fn test_sidecar_is_written_again() {
        let catalog = Catalog::in_memory().unwrap();
        let id = insert(&catalog, "/a.jpg");
        catalog.set_rating(&[id], 2).unwrap();
        let pending = catalog.pending_sidecars(9).unwrap();
        catalog.finish_sidecars(&pending, &[]).unwrap();
        catalog.remove_images(&[id]).unwrap();
        catalog.undo(&[LibraryChange::Removed(vec![id])]).unwrap();
        let pending = catalog.pending_sidecars(9).unwrap();
        assert_eq!(pending.len(), 1);
        assert!(pending[0].is_known);
    }

    #[test]
    fn test_values_that_changed_since_stay() {
        let catalog = Catalog::in_memory().unwrap();
        let ids = [insert(&catalog, "/a.jpg"), insert(&catalog, "/b.jpg")];
        catalog.set_rating(&ids, 3).unwrap();
        let changes = ids.map(|image| LibraryChange::Value {
            image,
            before: PhotoValue::Rating(1),
            after: PhotoValue::Rating(3),
        });
        catalog.set_rating(&ids[1..], 5).unwrap();
        assert_eq!(catalog.undo(&changes).unwrap().images, ids[..1]);
        let rating = |id| catalog.get_image(id).unwrap().0.rating;
        assert_eq!(ids.map(rating), [1, 5]);
        assert_eq!(catalog.redo(&changes).unwrap().images, ids[..1]);
        assert_eq!(ids.map(rating), [3, 5]);
    }

    #[test]
    fn test_forgotten_photos_cannot_be_restored() {
        let catalog = Catalog::in_memory().unwrap();
        let id = insert(&catalog, "/a.jpg");
        catalog.remove_images(&[id]).unwrap();
        catalog.forget_removed(&[id]).unwrap();
        let removed = [LibraryChange::Removed(vec![id])];
        assert!(catalog.undo(&removed).unwrap().images.is_empty());
        assert_eq!(catalog.count().unwrap(), 0);
    }

    #[test]
    fn test_nothing_is_removed_if_a_photo_does_not_exist() {
        let catalog = Catalog::in_memory().unwrap();
        let id = insert(&catalog, "/a.jpg");
        let error = catalog.remove_images(&[id, ImageId::new()]).unwrap_err();
        assert!(matches!(error, CatalogError::ImageNotFound(_)));
        assert_eq!(catalog.count().unwrap(), 1);
    }
}
