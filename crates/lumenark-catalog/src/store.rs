//! Catalog store — CRUD operations for the SQLite catalog database.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lumenark_core::{
    CameraInfo, CaptureTimeDetails, CaptureTimeOriginal, CaptureTimeProvenance, ColorLabel,
    Description, EditGraph, Flag, ImageFormat, ImageId, ImageRef,
};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use tracing::{debug, info};

use crate::backup::copy_catalog;
use crate::error::CatalogError;
use crate::schema;
use crate::tree::{FOLDERS, KEYWORDS};

#[cfg(test)]
mod tests;

/// The catalog database — a single SQLite file (`.lumcat`).
///
/// Provides CRUD operations for image references and their edit graphs.
/// The catalog is the single source of truth for all non-destructive edits.
pub struct Catalog {
    pub(crate) conn: Connection,
    path: PathBuf,
}

impl Catalog {
    /// Create a new catalog at the given path.
    ///
    /// Returns an error if a catalog already exists at that path.
    pub fn create(path: &Path) -> Result<Self, CatalogError> {
        if path.exists() {
            return Err(CatalogError::AlreadyExists(path.display().to_string()));
        }

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = open_connection(path)?;
        schema::initialize(&conn)?;
        schema::enforce_references(&conn)?;

        info!(path = %path.display(), "Created new catalog");

        Ok(Self {
            conn,
            path: path.to_path_buf(),
        })
    }

    /// Open an existing catalog at the given path.
    ///
    /// Runs any pending schema migrations.
    pub fn open(path: &Path) -> Result<Self, CatalogError> {
        if !path.exists() {
            return Err(CatalogError::NotFound(path.display().to_string()));
        }

        let conn = open_connection(path)?;
        schema::migrate(&conn)?;
        schema::enforce_references(&conn)?;

        info!(path = %path.display(), "Opened catalog");

        Ok(Self {
            conn,
            path: path.to_path_buf(),
        })
    }

    /// Open the catalog at the given path, creating it only if it does not exist.
    ///
    /// Errors from opening an existing catalog are returned, never hidden.
    pub fn open_or_create(path: &Path) -> Result<Self, CatalogError> {
        if path.exists() {
            Self::open(path)
        } else {
            Self::create(path)
        }
    }

    /// Open the catalog at `path`. If it does not exist yet but `previous` does,
    /// start from a copy of `previous`, which stays unchanged.
    ///
    /// If copying fails, the error is returned and no empty catalog is created, so
    /// the next start tries again.
    pub fn open_or_copy(path: &Path, previous: &Path) -> Result<Self, CatalogError> {
        if !path.exists() && previous.exists() {
            copy_catalog(previous, path, &[])?;
            info!(from = %previous.display(), to = %path.display(), "Copied previous catalog");
        }
        Self::open_or_create(path)
    }

    /// Create a new in-memory catalog (for testing).
    pub fn in_memory() -> Result<Self, CatalogError> {
        let conn = Connection::open_in_memory()?;
        schema::initialize(&conn)?;
        schema::enforce_references(&conn)?;

        Ok(Self {
            conn,
            path: PathBuf::from(":memory:"),
        })
    }

    /// Get the path of this catalog file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Wait longer while another connection uses the catalog. Not for threads that
    /// draw a window, which would freeze.
    pub fn set_patient(&self) -> Result<(), CatalogError> {
        self.conn.busy_timeout(Duration::from_secs(30))?;
        Ok(())
    }

    /// Read several things that belong together. Changes by other connections in
    /// the meantime are not visible to `read`.
    pub fn read_consistently<T, E: From<CatalogError>>(
        &self,
        read: impl FnOnce(&Self) -> Result<T, E>,
    ) -> Result<T, E> {
        let tx = self.conn.unchecked_transaction();
        let _tx = tx.map_err(CatalogError::from)?;
        read(self)
    }

    /// Start a change that is made completely or not at all.
    ///
    /// Waits for other connections at the start. Later, SQLite would fail at once if
    /// another connection is changing something.
    pub(crate) fn write_transaction(&self) -> Result<Transaction<'_>, CatalogError> {
        let behavior = TransactionBehavior::Immediate;
        Ok(Transaction::new_unchecked(&self.conn, behavior)?)
    }

    /// Insert a new image into the catalog with an empty edit graph.
    pub fn insert_image(&self, image: &ImageRef) -> Result<(), CatalogError> {
        let edit_graph = EditGraph::new(image.id);
        self.insert_image_with_graph(image, &edit_graph)
    }

    /// Insert a new image with a specific edit graph.
    pub fn insert_image_with_graph(
        &self,
        image: &ImageRef,
        graph: &EditGraph,
    ) -> Result<(), CatalogError> {
        let graph_json = graph.to_json()?;
        let description = &image.description;

        self.conn.execute(
            "INSERT INTO images (id, path, variant, filename, width, height, format, file_hash, imported_at, captured_at, rating, label, flag, edit_graph,
                 title, caption, copyright, creator, latitude, longitude, has_capture_time,
                 location_is_removed, camera, capture_time_details)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                 ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
            params![
                image.id.to_string(),
                image.path.to_string_lossy().to_string(),
                image.variant,
                image.filename,
                image.width,
                image.height,
                image.format.as_str(),
                image.file_hash,
                image.imported_at.to_rfc3339(),
                image.captured_at.map(|time| time.format(CAPTURE_TIME).to_string()),
                image.rating,
                image.label.map(ColorLabel::as_str),
                image.flag.as_number(),
                graph_json,
                description.title,
                description.caption,
                description.copyright,
                description.creator,
                description.location.map(|[latitude, _]| latitude),
                description.location.map(|[_, longitude]| longitude),
                image.has_capture_time,
                description.location_is_removed,
                image.camera.as_ref().map(serde_json::to_string).transpose()?,
                image
                    .capture_time_details
                    .as_ref()
                    .map(CaptureTimeDetails::to_json)
                    .transpose()?,
            ],
        )?;

        // Every image starts its history with the graph it was inserted with.
        self.conn.execute(
            "INSERT INTO history_entries (image_id, position, name, edit_graph, created_at)
             VALUES (?1, 0, NULL, ?2, ?3)",
            params![
                image.id.to_string(),
                graph_json,
                chrono::Utc::now().to_rfc3339()
            ],
        )?;

        debug!(id = %image.id, filename = %image.filename, "Inserted image into catalog");
        Ok(())
    }

    /// Get an image reference and its edit graph by ID.
    pub fn get_image(&self, id: ImageId) -> Result<(ImageRef, EditGraph), CatalogError> {
        let (image, graph_json) = self
            .conn
            .query_row(
                &format!("SELECT {IMAGE_COLUMNS}, edit_graph FROM images WHERE id = ?1"),
                params![id.to_string()],
                |row| Ok((image_from_row(row)?, row.get::<_, String>("edit_graph")?)),
            )
            .optional()?
            .ok_or_else(|| CatalogError::ImageNotFound(id.to_string()))?;

        Ok((image, EditGraph::from_json(&graph_json)?))
    }

    /// List all image references in the catalog.
    pub fn list_images(&self) -> Result<Vec<ImageRef>, CatalogError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {IMAGE_COLUMNS} FROM images ORDER BY imported_at DESC"
        ))?;
        let images = stmt
            .query_map([], image_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(images)
    }

    /// Update the edit graph for an image.
    pub fn update_edit_graph(&self, id: ImageId, graph: &EditGraph) -> Result<(), CatalogError> {
        let graph_json = graph.to_json()?;

        let rows_affected = self.conn.execute(
            "UPDATE images SET edit_graph = ?1 WHERE id = ?2",
            params![graph_json, id.to_string()],
        )?;

        if rows_affected == 0 {
            return Err(CatalogError::ImageNotFound(id.to_string()));
        }

        debug!(id = %id, "Updated edit graph");
        Ok(())
    }

    /// Correct what is stored about a file, including its virtual copies. The capture time comes
    /// with whether it was stored in the file. It stays if the user described the photo.
    /// `None` for the camera leaves the previous value unchanged, so metadata from a changed
    /// file cannot be associated with the old file hash.
    pub fn update_file_info(
        &self,
        path: &Path,
        size: [u32; 2],
        capture_time: FileCaptureTime,
        camera: Option<&CameraInfo>,
    ) -> Result<(), CatalogError> {
        let tx = self.write_transaction()?;
        self.update_file_info_in_transaction(&tx, path, size, capture_time, camera)?;
        tx.commit()?;
        Ok(())
    }

    fn update_file_info_in_transaction(
        &self,
        tx: &Transaction,
        path: &Path,
        [width, height]: [u32; 2],
        capture_time: FileCaptureTime,
        camera: Option<&CameraInfo>,
    ) -> Result<(), CatalogError> {
        let FileCaptureTime {
            captured_at,
            has_capture_time,
            details,
            file_hash,
        } = capture_time;
        let camera = camera.map(serde_json::to_string).transpose()?;
        for image in self.list_variants(path)? {
            let has_own_description = tx.query_row(
                "SELECT has_own_description FROM images WHERE id = ?1",
                [image.id.to_string()],
                |row| row.get::<_, bool>(0),
            )?;
            let hash_matches = image.file_hash == file_hash;
            let has_user_details = image
                .capture_time_details
                .as_ref()
                .is_some_and(|details| details.provenance == CaptureTimeProvenance::User);
            let user_time = hash_matches
                && (has_user_details || (has_own_description && image.captured_at.is_some()));
            // An mtime fallback must not replace a known value or donate its details to it.
            let known_without_replacement =
                hash_matches && image.has_capture_time && !has_capture_time;
            let preserve_time = !hash_matches || user_time || known_without_replacement;
            let effective_time = if preserve_time {
                image.captured_at
            } else {
                captured_at
            };
            let effective_is_known = if preserve_time {
                image.has_capture_time
            } else {
                has_capture_time
            };
            let effective_details = if !hash_matches {
                image.capture_time_details.clone()
            } else if user_time {
                preserve_user_capture_time_details(&image, details, captured_at, has_capture_time)
            } else if known_without_replacement {
                image.capture_time_details.clone().or_else(|| {
                    image
                        .captured_at
                        .map(|local| legacy_capture_time_details(local, image.has_capture_time))
                })
            } else {
                details.cloned()
            };
            let details_json = effective_details
                .as_ref()
                .map(CaptureTimeDetails::to_json)
                .transpose()?;
            tx.execute(
                "UPDATE images SET width = ?1, height = ?2, captured_at = ?3,
                     has_capture_time = ?4, capture_time_details = ?5,
                     camera = IIF(?7 = file_hash, COALESCE(?6, camera), camera)
                 WHERE id = ?8",
                params![
                    width,
                    height,
                    effective_time.map(|time| time.format(CAPTURE_TIME).to_string()),
                    effective_is_known,
                    details_json,
                    camera,
                    file_hash,
                    image.id.to_string()
                ],
            )?;
        }
        Ok(())
    }

    /// Delete images from the catalog with their edits, all or none of them.
    ///
    /// The original files on disk are never touched. Virtual copies of the
    /// images stay.
    pub fn delete_images(&self, ids: &[ImageId]) -> Result<(), CatalogError> {
        let tx = self.write_transaction()?;
        let mut statement = tx.prepare("DELETE FROM images WHERE id = ?1")?;
        for id in ids {
            if statement.execute([id.to_string()])? == 0 {
                return Err(CatalogError::ImageNotFound(id.to_string()));
            }
        }
        drop(statement);
        tx.commit()?;
        debug!(count = ids.len(), "Deleted images from catalog");
        Ok(())
    }

    /// Whether every cataloged original and companion still matches a planning snapshot.
    pub fn file_references_unchanged(
        &self,
        expected_references: &[ImageRef],
    ) -> Result<bool, CatalogError> {
        let current_references = self.list_images()?;
        Ok(file_reference_set(&current_references) == file_reference_set(expected_references))
    }

    /// Delete a shared-original unit only if its catalog file references are unchanged.
    ///
    /// The check and deletion share one immediate write transaction. `ids` must
    /// be the complete set of variants for `path`, and `companion` must be the
    /// expected companion. `expected_references` is the complete snapshot from
    /// planning; comparing all IDs, originals, and companions prevents a new
    /// outside owner of any planned file from being missed. `Ok(false)` means a
    /// concurrent change was found and the transaction was rolled back without
    /// deleting anything.
    pub fn delete_images_if_unchanged(
        &self,
        ids: &[ImageId],
        path: &Path,
        companion: Option<&Path>,
        expected_references: &[ImageRef],
    ) -> Result<bool, CatalogError> {
        if ids.is_empty() {
            return Ok(false);
        }
        let tx = self.write_transaction()?;
        let unchanged = (|| -> Result<bool, CatalogError> {
            if !self.file_references_unchanged(expected_references)? {
                return Ok(false);
            }
            for id in ids {
                let image = match self.image(*id) {
                    Ok(image) => image,
                    Err(CatalogError::ImageNotFound(_)) => return Ok(false),
                    Err(e) => return Err(e),
                };
                if image.path.as_path() != path || image.companion.as_deref() != companion {
                    return Ok(false);
                }
            }
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM images WHERE path = ?1",
                [path.to_string_lossy()],
                |row| row.get(0),
            )?;
            if count != ids.len() as i64 {
                return Ok(false);
            }
            if let Some(companion) = companion {
                let mut statement =
                    tx.prepare("SELECT photo_path FROM companions WHERE path = ?1")?;
                let owners = statement
                    .query_map([companion.to_string_lossy()], |row| row.get::<_, String>(0))?;
                for owner in owners {
                    if owner? != path.to_string_lossy() {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        })()?;
        if !unchanged {
            return Ok(false);
        }
        let mut statement = tx.prepare("DELETE FROM images WHERE id = ?1")?;
        for id in ids {
            if statement.execute([id.to_string()])? == 0 {
                return Ok(false);
            }
        }
        drop(statement);
        tx.commit()?;
        debug!(count = ids.len(), "Deleted unchanged images from catalog");
        Ok(true)
    }

    /// Count the number of images in the catalog.
    pub fn count(&self) -> Result<usize, CatalogError> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM images", [], |row| row.get(0))?;
        Ok(count as usize)
    }

    /// Create a virtual copy: a new entry for the same file with its own edits.
    ///
    /// The copy starts with the edits and the comment thread of `id`, with unchanged comment
    /// IDs and revisions. The file itself is not duplicated.
    pub fn create_variant(&self, id: ImageId) -> Result<ImageRef, CatalogError> {
        let tx = self.write_transaction()?;
        let (mut image, mut graph) = self.get_image(id)?;

        let highest: u32 = self.conn.query_row(
            "SELECT MAX(variant) FROM images WHERE path = ?1",
            params![image.path.to_string_lossy()],
            |row| row.get(0),
        )?;
        image.id = ImageId::new();
        image.variant = highest + 1;
        image.imported_at = chrono::Utc::now();
        graph.image_id = image.id;

        self.insert_image_with_graph(&image, &graph)?;
        tx.execute(
            "UPDATE images SET (is_described, has_own_description) =
                 (SELECT is_described, has_own_description FROM images WHERE id = ?1)
             WHERE id = ?2",
            params![id.to_string(), image.id.to_string()],
        )?;
        tx.execute(
            "INSERT INTO custom_field_values (image_id, field_id, value)
             SELECT ?1, field_id, value FROM custom_field_values WHERE image_id = ?2",
            params![image.id.to_string(), id.to_string()],
        )?;
        // The copy starts with the complete comment thread, including tombstones, with
        // unchanged comment IDs and revisions. Later changes are independent.
        tx.execute(
            "INSERT INTO photo_comments (image_id, id, author, body, created_at, revision, deleted)
             SELECT ?1, id, author, body, created_at, revision, deleted
             FROM photo_comments WHERE image_id = ?2",
            params![image.id.to_string(), id.to_string()],
        )?;
        FOLDERS.copy_links(self, id, image.id)?;
        KEYWORDS.copy_links(self, id, image.id)?;
        tx.commit()?;
        Ok(image)
    }

    /// Find an image by its file path. Virtual copies come after the first entry.
    pub fn find_by_path(&self, path: &Path) -> Result<Option<ImageRef>, CatalogError> {
        let image = self
            .conn
            .query_row(
                &format!(
                    "SELECT {IMAGE_COLUMNS} FROM images WHERE path = ?1 ORDER BY variant LIMIT 1"
                ),
                params![path.to_string_lossy()],
                image_from_row,
            )
            .optional()?;
        Ok(image)
    }

    /// Find photos with the same content, without their virtual copies.
    pub fn find_by_hash(&self, file_hash: &str) -> Result<Vec<ImageRef>, CatalogError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {IMAGE_COLUMNS} FROM images WHERE file_hash = ?1 AND variant =
                 (SELECT MIN(variant) FROM images AS same WHERE same.path = images.path)"
        ))?;
        let images = stmt
            .query_map(params![file_hash], image_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(images)
    }

    /// Record that a file was moved, for the photo and its virtual copies.
    pub fn update_path(&self, old: &Path, new: &Path) -> Result<(), CatalogError> {
        let filename = new.file_name().unwrap_or_default().to_string_lossy();
        self.conn.execute(
            "UPDATE images SET path = ?1, filename = ?2 WHERE path = ?3",
            params![new.to_string_lossy(), filename, old.to_string_lossy()],
        )?;
        Ok(())
    }

    /// Let a photo and its virtual copies use another file from now on. Edits and everything that
    /// the user said about the photo stay.
    pub fn replace_file(&self, old: &Path, new: &NewFile) -> Result<(), CatalogError> {
        let filename = new.path.file_name().unwrap_or_default().to_string_lossy();
        let tx = self.write_transaction()?;
        let count = self.conn.execute(
            "UPDATE images SET path = ?1, filename = ?2, format = ?3, file_hash = ?4, focus = NULL
             WHERE path = ?5",
            params![
                new.path.to_string_lossy(),
                filename,
                new.format.as_str(),
                new.file_hash,
                old.to_string_lossy()
            ],
        )?;
        if count == 0 {
            return Err(CatalogError::ImageNotFound(old.display().to_string()));
        }
        self.update_file_info_in_transaction(
            &tx,
            &new.path,
            new.size,
            FileCaptureTime {
                captured_at: new.captured_at,
                has_capture_time: new.has_capture_time,
                details: new.capture_time_details.as_ref(),
                file_hash: &new.file_hash,
            },
            Some(&new.camera),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// List all variants (virtual copies) of an image, ordered by variant number.
    ///
    /// Returns an empty vector if the image is not in the catalog.
    pub fn list_variants(&self, path: &Path) -> Result<Vec<ImageRef>, CatalogError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {IMAGE_COLUMNS} FROM images WHERE path = ?1 ORDER BY variant"
        ))?;
        let rows = stmt.query_map(params![path.to_string_lossy()], image_from_row)?;
        let variants: Vec<ImageRef> = rows.collect::<Result<Vec<_>, _>>()?;
        Ok(variants)
    }
}

/// Capture-time metadata read from an opened file, with the identity it belongs to.
#[derive(Debug, Clone, Copy)]
pub struct FileCaptureTime<'a> {
    /// Effective local value, including the mtime fallback when there is no stored value.
    pub captured_at: Option<chrono::NaiveDateTime>,
    /// Whether a camera or another application stored the value, rather than estimating it.
    pub has_capture_time: bool,
    pub details: Option<&'a CaptureTimeDetails>,
    /// Hash of the opened file. Rows with another hash keep their time, details, and camera.
    pub file_hash: &'a str,
}

fn legacy_capture_time_details(
    local: chrono::NaiveDateTime,
    has_capture_time: bool,
) -> CaptureTimeDetails {
    CaptureTimeDetails::from_source(
        local,
        has_capture_time,
        None,
        None,
        CaptureTimeProvenance::Legacy,
        local.format(CAPTURE_TIME).to_string(),
    )
}

/// Keep a user-owned effective value while allowing a matching file to supply a missing original.
/// Only an original that describes the opened file's own local value and known state is compatible.
fn preserve_user_capture_time_details(
    image: &ImageRef,
    file_details: Option<&CaptureTimeDetails>,
    file_time: Option<chrono::NaiveDateTime>,
    file_is_known: bool,
) -> Option<CaptureTimeDetails> {
    if let Some(mut existing) = image.capture_time_details.clone() {
        if existing.original.is_none() {
            existing.original = compatible_file_original(file_details, file_time, file_is_known);
        }
        return Some(existing);
    }
    if image.captured_at != file_time {
        return Some(legacy_user_details(file_details, file_time, file_is_known));
    }
    // Equal local readings may adopt richer file details only when they describe the same
    // known/estimated state. Otherwise the user's value must not acquire a mismatched envelope.
    (image.has_capture_time == file_is_known)
        .then(|| file_details.cloned())
        .flatten()
}

/// The original value supplies reset information, not a new effective timestamp. Do not synthesize
/// one from an edited value or from an unrelated file value during this enrichment path.
fn compatible_file_original(
    file_details: Option<&CaptureTimeDetails>,
    file_time: Option<chrono::NaiveDateTime>,
    file_is_known: bool,
) -> Option<CaptureTimeOriginal> {
    let original = file_details?.original.as_ref()?;
    (file_time == Some(original.local) && file_is_known == original.has_capture_time)
        .then(|| original.clone())
}

/// Details for a legacy user-edited value whose original file value differs. The old file offset
/// is deliberately not assigned to the edited local value.
fn legacy_user_details(
    file_details: Option<&CaptureTimeDetails>,
    file_time: Option<chrono::NaiveDateTime>,
    file_is_known: bool,
) -> CaptureTimeDetails {
    let mut details = CaptureTimeDetails::new(CaptureTimeProvenance::User);
    details.original = file_details
        .and_then(|details| details.original.clone())
        .or_else(|| {
            file_time.map(|local| CaptureTimeOriginal {
                local,
                offset_seconds: None,
                zone_name: None,
                provenance: CaptureTimeProvenance::Legacy,
                has_capture_time: file_is_known,
                raw: local.format(CAPTURE_TIME).to_string(),
            })
        });
    details
}

/// A file that [replaces](Catalog::replace_file) the one of a photo.
#[derive(Debug, Clone)]
pub struct NewFile {
    pub path: PathBuf,
    pub format: ImageFormat,
    pub file_hash: String,
    /// Width and height.
    pub size: [u32; 2],
    pub captured_at: Option<chrono::NaiveDateTime>,
    /// Whether the capture time is more than the date of the file.
    pub has_capture_time: bool,
    /// Offset, zone, provenance, and original value read from the replacement file.
    pub capture_time_details: Option<CaptureTimeDetails>,
    /// Camera/lens metadata read from the replacement file.
    pub camera: CameraInfo,
}

/// Columns needed by [`image_from_row`]. Excludes the potentially large edit graph.
pub(crate) const IMAGE_COLUMNS: &str =
    "id, path, variant, filename, width, height, format, file_hash, imported_at, \
     captured_at, rating, label, flag, title, caption, copyright, creator, latitude, longitude,
     has_capture_time, location_is_removed, camera, capture_time_details, \
     (SELECT c.path FROM companions AS c WHERE c.photo_path = images.path) AS companion";

/// Format of effective local capture times. Numeric offsets and named zones are in the separate
/// versioned details column.
pub(crate) const CAPTURE_TIME: &str = "%Y-%m-%dT%H:%M:%S";

/// Convert a database row into an [`ImageRef`].
///
/// This is the only place that reads image columns. When adding a field, update
/// this function, [`IMAGE_COLUMNS`], the insert statement, and the schema.
pub(crate) fn image_from_row(row: &Row<'_>) -> rusqlite::Result<ImageRef> {
    let id: String = row.get("id")?;
    let path: String = row.get("path")?;
    let format: String = row.get("format")?;
    let imported_at: String = row.get("imported_at")?;
    let captured_at: Option<String> = row.get("captured_at")?;
    let label: Option<String> = row.get("label")?;
    let flag: i8 = row.get("flag")?;
    let latitude: Option<f64> = row.get("latitude")?;
    let longitude: Option<f64> = row.get("longitude")?;
    let camera = row
        .get::<_, Option<String>>("camera")?
        .map(|text| serde_json::from_str::<CameraInfo>(&text))
        .transpose()
        .map_err(invalid_text)?;
    let capture_time_details = row
        .get::<_, Option<String>>("capture_time_details")?
        .map(|text| CaptureTimeDetails::from_json(&text))
        .transpose()
        .map_err(invalid_text)?;

    Ok(ImageRef {
        id: image_id(&id)?,
        path: PathBuf::from(path),
        variant: row.get("variant")?,
        filename: row.get("filename")?,
        companion: row
            .get::<_, Option<String>>("companion")?
            .map(PathBuf::from),
        width: row.get("width")?,
        height: row.get("height")?,
        format: ImageFormat::from_extension(&format)
            .ok_or_else(|| invalid_text(format!("Unknown image format: {format}")))?,
        file_hash: row.get("file_hash")?,
        imported_at: chrono::DateTime::parse_from_rfc3339(&imported_at)
            .map_err(invalid_text)?
            .with_timezone(&chrono::Utc),
        captured_at: captured_at
            .map(|time| chrono::NaiveDateTime::parse_from_str(&time, CAPTURE_TIME))
            .transpose()
            .map_err(invalid_text)?,
        rating: row.get("rating")?,
        label: label
            .map(|name| {
                ColorLabel::from_name(&name)
                    .ok_or_else(|| invalid_text(format!("Unknown color label: {name}")))
            })
            .transpose()?,
        flag: Flag::from_number(flag)
            .ok_or_else(|| invalid_text(format!("Unknown flag: {flag}")))?,
        has_capture_time: row.get("has_capture_time")?,
        capture_time_details,
        camera,
        description: Description {
            title: row.get("title")?,
            caption: row.get("caption")?,
            copyright: row.get("copyright")?,
            creator: row.get("creator")?,
            location: latitude.zip(longitude).map(|(a, b)| [a, b]),
            location_is_removed: row.get("location_is_removed")?,
        },
    })
}

/// The file ownership fields that a destructive workflow must keep unchanged.
fn file_reference_set(images: &[ImageRef]) -> HashSet<(ImageId, PathBuf, Option<PathBuf>)> {
    images
        .iter()
        .map(|image| (image.id, image.path.clone(), image.companion.clone()))
        .collect()
}

/// Parse the ID of an image as stored in the catalog.
pub(crate) fn image_id(text: &str) -> rusqlite::Result<ImageId> {
    Ok(ImageId(uuid::Uuid::parse_str(text).map_err(invalid_text)?))
}

/// Report a text column whose content could not be parsed.
pub(crate) fn invalid_text(
    source: impl Into<Box<dyn std::error::Error + Send + Sync + 'static>>,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, source.into())
}

fn open_connection(path: &Path) -> Result<Connection, CatalogError> {
    /// How long to wait while another program uses the catalog. The window does
    /// not react meanwhile, and the app tries again later anyway.
    const TIMEOUT: Duration = Duration::from_millis(500);

    let conn = Connection::open(path)?;
    conn.busy_timeout(TIMEOUT)?;
    Ok(conn)
}
