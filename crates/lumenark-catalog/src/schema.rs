//! Database schema definitions and migrations.

use rusqlite::Connection;

use crate::error::CatalogError;
use crate::store::Catalog;

/// Ordered migration steps: the step at index N upgrades version N to N + 1.
///
/// To change the schema, append a step. Never edit an existing one, because
/// catalogs in the wild have already run it.
const MIGRATIONS: &[&str] = &[
    SCHEMA_V1,
    VIRTUAL_COPIES,
    LIBRARY,
    KEYWORDS_AND_RULES,
    HISTORY,
    PROJECTS,
    PROJECT_SETTINGS,
    SIDECARS,
    DESCRIPTIONS,
    DESCRIPTION_CHANGES,
    COMPANIONS,
    UNIQUE_NODE_IDS,
    FOCUS,
    AUDIT_LOG,
    CAMERA_INFO,
    CAPTURE_TIME_DETAILS,
    CUSTOM_METADATA,
    CUSTOM_METADATA_REFERENCE_GUARDS,
    PERCEPTUAL_HASHES,
    CUSTOM_METADATA_SIDECARS,
    KEPT_PHOTOS,
    PHOTO_COMMENTS,
];

/// SQL statements to create the initial schema.
const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS schema_version (
    version INTEGER PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS images (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    filename TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    format TEXT NOT NULL,
    file_hash TEXT NOT NULL,
    imported_at TEXT NOT NULL,
    edit_graph TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_images_path ON images(path);
CREATE INDEX IF NOT EXISTS idx_images_filename ON images(filename);
";

/// Version 2: allow several entries per file, numbered by `variant`.
///
/// SQLite cannot drop the UNIQUE constraint on `path`, so the table is rebuilt.
const VIRTUAL_COPIES: &str = "
CREATE TABLE images_new (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    variant INTEGER NOT NULL DEFAULT 0,
    filename TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    format TEXT NOT NULL,
    file_hash TEXT NOT NULL,
    imported_at TEXT NOT NULL,
    edit_graph TEXT NOT NULL,
    UNIQUE (path, variant)
);

INSERT INTO images_new
    (id, path, filename, width, height, format, file_hash, imported_at, edit_graph)
SELECT id, path, filename, width, height, format, file_hash, imported_at, edit_graph
FROM images;

DROP TABLE images;
ALTER TABLE images_new RENAME TO images;
CREATE INDEX idx_images_filename ON images(filename);
";

/// Version 3: ratings, labels, flags, capture time, and virtual folders.
///
/// `captured_at` is NULL for photos that were added before.
const LIBRARY: &str = "
ALTER TABLE images ADD COLUMN captured_at TEXT;
ALTER TABLE images ADD COLUMN rating INTEGER NOT NULL DEFAULT 0;
ALTER TABLE images ADD COLUMN label TEXT;
ALTER TABLE images ADD COLUMN flag INTEGER NOT NULL DEFAULT 0;
CREATE INDEX idx_images_hash ON images(file_hash);

CREATE TABLE folders (
    id INTEGER PRIMARY KEY,
    parent_id INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    name TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_folders_name ON folders(IFNULL(parent_id, 0), name);
CREATE INDEX idx_folders_parent ON folders(parent_id);

CREATE TABLE folder_images (
    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    image_id TEXT NOT NULL REFERENCES images(id) ON DELETE CASCADE,
    PRIMARY KEY (folder_id, image_id)
) WITHOUT ROWID;
CREATE INDEX idx_folder_images_image ON folder_images(image_id);
";

/// Version 4: keywords, and rules that turn folders into smart folders.
const KEYWORDS_AND_RULES: &str = "
ALTER TABLE folders ADD COLUMN rule TEXT;

CREATE TABLE keywords (
    id INTEGER PRIMARY KEY,
    parent_id INTEGER REFERENCES keywords(id) ON DELETE CASCADE,
    name TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_keywords_name ON keywords(IFNULL(parent_id, 0), name COLLATE NOCASE);
CREATE INDEX idx_keywords_parent ON keywords(parent_id);

CREATE TABLE keyword_images (
    keyword_id INTEGER NOT NULL REFERENCES keywords(id) ON DELETE CASCADE,
    image_id TEXT NOT NULL REFERENCES images(id) ON DELETE CASCADE,
    PRIMARY KEY (keyword_id, image_id)
) WITHOUT ROWID;
CREATE INDEX idx_keyword_images_image ON keyword_images(image_id);
";

/// Version 5: the edit history of every image.
///
/// Every image starts with entry 0, which holds the edit graph it had when the
/// history was introduced. `history_position` marks the entry that matches the
/// current edit graph.
const HISTORY: &str = "
CREATE TABLE history_entries (
    id INTEGER PRIMARY KEY,
    image_id TEXT NOT NULL REFERENCES images(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    name TEXT,
    edit_graph TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (image_id, position)
);
CREATE INDEX idx_history_entries_image ON history_entries(image_id, position);

ALTER TABLE images ADD COLUMN history_position INTEGER NOT NULL DEFAULT 0;

INSERT INTO history_entries (image_id, position, name, edit_graph, created_at)
SELECT id, 0, NULL, edit_graph, imported_at FROM images;
";

/// Version 6: projects, which are top-level folders with their own settings.
const PROJECTS: &str = "
ALTER TABLE folders ADD COLUMN is_project INTEGER NOT NULL DEFAULT 0;
";

/// Version 7: per-project settings (default develop preset, export preset, watermark).
const PROJECT_SETTINGS: &str = "
CREATE TABLE IF NOT EXISTS project_settings (
    folder_id TEXT PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE,
    default_develop_preset TEXT,
    export_preset TEXT,
    watermark TEXT
);
";

/// Version 8: which photos changed since their XMP sidecar was written.
///
/// `change` counts the changes, and `written` and `failed` are the latest one that was handled.
/// `is_known` is 0 until the content of a sidecar that may exist is in the catalog. All photos
/// start as changed, so that turning on sidecars writes one for everything that has content.
const SIDECARS: &str = "
CREATE TABLE sidecars (
    image_id TEXT PRIMARY KEY,
    change INTEGER NOT NULL DEFAULT 1,
    written INTEGER NOT NULL DEFAULT 0,
    failed INTEGER NOT NULL DEFAULT 0,
    is_known INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_sidecars_pending ON sidecars(image_id)
    WHERE change > written AND change > failed;

INSERT INTO sidecars (image_id) SELECT id FROM images;

CREATE TRIGGER sidecar_image AFTER UPDATE OF path, rating, label, flag, edit_graph ON images
WHEN (OLD.path, OLD.rating, OLD.label, OLD.flag, OLD.edit_graph)
    IS NOT (NEW.path, NEW.rating, NEW.label, NEW.flag, NEW.edit_graph)
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER sidecar_keyword_added AFTER INSERT ON keyword_images
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.image_id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER sidecar_keyword_removed AFTER DELETE ON keyword_images
BEGIN
    INSERT INTO sidecars (image_id) SELECT id FROM images WHERE id = OLD.image_id
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER sidecar_keyword_changed AFTER UPDATE OF name, parent_id ON keywords
BEGIN
    INSERT INTO sidecars (image_id) SELECT DISTINCT image_id FROM keyword_images WHERE TRUE
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER sidecar_image_deleted AFTER DELETE ON images
BEGIN
    DELETE FROM sidecars WHERE image_id = OLD.id;
END;
";

/// Version 9: texts and the place that describe photos, and whether the capture time is known.
const DESCRIPTIONS: &str = "
ALTER TABLE images ADD COLUMN title TEXT;
ALTER TABLE images ADD COLUMN caption TEXT;
ALTER TABLE images ADD COLUMN copyright TEXT;
ALTER TABLE images ADD COLUMN creator TEXT;
ALTER TABLE images ADD COLUMN latitude REAL;
ALTER TABLE images ADD COLUMN longitude REAL;
ALTER TABLE images ADD COLUMN has_capture_time INTEGER NOT NULL DEFAULT 0;

CREATE TRIGGER sidecar_description
AFTER UPDATE OF title, caption, copyright, creator, latitude, longitude, captured_at ON images
WHEN (OLD.title, OLD.caption, OLD.copyright, OLD.creator, OLD.latitude, OLD.longitude,
      OLD.captured_at)
    IS NOT (NEW.title, NEW.caption, NEW.copyright, NEW.creator, NEW.latitude, NEW.longitude,
      NEW.captured_at)
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;
";

/// Version 10: which descriptions the user changed, and which ones were never read from the file.
const DESCRIPTION_CHANGES: &str = "
ALTER TABLE images ADD COLUMN location_is_removed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE images ADD COLUMN is_described INTEGER NOT NULL DEFAULT 0;
ALTER TABLE images ADD COLUMN has_own_description INTEGER NOT NULL DEFAULT 0;

CREATE TRIGGER sidecar_location_removed AFTER UPDATE OF location_is_removed ON images
WHEN OLD.location_is_removed IS NOT NEW.location_is_removed
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;
";

/// Version 11: JPEG files that belong to a RAW photo.
///
/// They belong to the file, so all virtual copies of a photo share one.
const COMPANIONS: &str = "
CREATE TABLE companions (
    photo_path TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    file_hash TEXT NOT NULL
);
CREATE INDEX idx_companions_hash ON companions(file_hash);

CREATE TRIGGER companion_photo_moved AFTER UPDATE OF path ON images
WHEN OLD.path IS NOT NEW.path
BEGIN
    UPDATE OR REPLACE companions SET photo_path = NEW.path WHERE photo_path = OLD.path;
END;

CREATE TRIGGER companion_photo_deleted AFTER DELETE ON images
WHEN NOT EXISTS (SELECT 1 FROM images WHERE path = OLD.path)
BEGIN
    DELETE FROM companions WHERE photo_path = OLD.path;
END;
";

/// Version 12: folders and keywords never get the ID of a deleted one, which may be restored.
///
/// SQLite cannot add AUTOINCREMENT, so the tables are rebuilt. The indexes and the trigger are
/// deleted with them.
const UNIQUE_NODE_IDS: &str = "
CREATE TABLE folders_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    parent_id INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    rule TEXT,
    is_project INTEGER NOT NULL DEFAULT 0
);
INSERT INTO folders_new (id, parent_id, name, rule, is_project)
SELECT id, parent_id, name, rule, is_project FROM folders;
DROP TABLE folders;
ALTER TABLE folders_new RENAME TO folders;
CREATE UNIQUE INDEX idx_folders_name ON folders(IFNULL(parent_id, 0), name);
CREATE INDEX idx_folders_parent ON folders(parent_id);

CREATE TABLE keywords_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    parent_id INTEGER REFERENCES keywords(id) ON DELETE CASCADE,
    name TEXT NOT NULL
);
INSERT INTO keywords_new (id, parent_id, name) SELECT id, parent_id, name FROM keywords;
DROP TABLE keywords;
ALTER TABLE keywords_new RENAME TO keywords;
CREATE UNIQUE INDEX idx_keywords_name ON keywords(IFNULL(parent_id, 0), name COLLATE NOCASE);
CREATE INDEX idx_keywords_parent ON keywords(parent_id);
CREATE TRIGGER sidecar_keyword_changed AFTER UPDATE OF name, parent_id ON keywords
BEGIN
    INSERT INTO sidecars (image_id) SELECT DISTINCT image_id FROM keyword_images WHERE TRUE
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;
";

/// Version 13: where the camera focused, as JSON.
///
/// NULL if the file was not read for it yet, and without areas if the camera stored nothing.
const FOCUS: &str = "ALTER TABLE images ADD COLUMN focus TEXT;";

/// Version 14: persistent security audit records for automation frontends.
const AUDIT_LOG: &str = "
CREATE TABLE audit_log (
    id INTEGER PRIMARY KEY,
    created_at TEXT NOT NULL,
    finished_at TEXT,
    transport TEXT NOT NULL,
    actor TEXT NOT NULL,
    tool TEXT NOT NULL,
    target_ids TEXT NOT NULL,
    outcome TEXT NOT NULL,
    detail TEXT
);
CREATE INDEX idx_audit_log_id ON audit_log(id DESC);
";

/// Version 15: camera maker, model, and lens, as JSON.
///
/// NULL if the file was not read for them yet. An object means extraction was
/// attempted, even when every field is null.
const CAMERA_INFO: &str = "ALTER TABLE images ADD COLUMN camera TEXT;";

/// Version 16: numeric offset, zone, provenance, and original capture time, as versioned JSON.
///
/// NULL means that a legacy row has not been enriched. User-owned detail changes mark sidecars as
/// dirty; the explicit capture-time edit path also marks them, including the first such edit.
const CAPTURE_TIME_DETAILS: &str = "
ALTER TABLE images ADD COLUMN capture_time_details TEXT;

CREATE TRIGGER sidecar_capture_time_details
AFTER UPDATE OF capture_time_details ON images
WHEN OLD.capture_time_details IS NOT NEW.capture_time_details AND NEW.has_own_description
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;
";

/// Version 17: stable custom-field definitions, normalized variant values, and metadata templates.
///
/// Project scope and non-text types are represented for a later increment, but the phase-1
/// catalog API only writes catalog-scoped text rows. Normalized keys enforce Unicode-aware
/// Unicode-lowercase uniqueness in the catalog rather than relying on SQLite's ASCII NOCASE.
const CUSTOM_METADATA: &str = "
CREATE TABLE custom_field_definitions (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    namespace TEXT NOT NULL,
    field_type TEXT NOT NULL,
    scope TEXT NOT NULL,
    project_id TEXT,
    project_key TEXT NOT NULL DEFAULT '',
    namespace_key TEXT NOT NULL,
    name_key TEXT NOT NULL,
    UNIQUE (scope, project_key, namespace_key, name_key)
);

CREATE TABLE custom_field_values (
    image_id TEXT NOT NULL REFERENCES images(id) ON DELETE CASCADE,
    field_id TEXT NOT NULL REFERENCES custom_field_definitions(id) ON DELETE RESTRICT,
    value TEXT NOT NULL,
    PRIMARY KEY (image_id, field_id)
);

CREATE INDEX custom_field_values_field ON custom_field_values(field_id);

CREATE TABLE custom_metadata_templates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL UNIQUE
);

CREATE TABLE custom_metadata_template_values (
    template_id TEXT NOT NULL REFERENCES custom_metadata_templates(id) ON DELETE CASCADE,
    field_id TEXT NOT NULL REFERENCES custom_field_definitions(id) ON DELETE RESTRICT,
    value TEXT NOT NULL,
    PRIMARY KEY (template_id, field_id)
);
";

/// Version 18: protect definitions with current or historical references from physical deletion.
///
/// Removal journals and Library undo history are connection-local, so another connection cannot
/// enumerate them. Guard every definition that existed before this migration conservatively. New
/// definitions start unguarded; the catalog sets the guard permanently on their first reference.
const CUSTOM_METADATA_REFERENCE_GUARDS: &str = "
ALTER TABLE custom_field_definitions
    ADD COLUMN reference_guard INTEGER NOT NULL DEFAULT 0;

UPDATE custom_field_definitions SET reference_guard = 1;
";

/// Version 19: what photos look like, to find similar ones.
///
/// They belong to the content of a file, so that virtual copies and identical files share them, and
/// changed files get new ones. The hash is NULL if the photo shows too little. They can be calculated
/// again anytime, so they are deleted with the last photo that has the content.
const PERCEPTUAL_HASHES: &str = "
CREATE TABLE perceptual_hashes (
    file_hash TEXT PRIMARY KEY,
    version INTEGER NOT NULL,
    hash BLOB
) WITHOUT ROWID;

CREATE TRIGGER perceptual_hash_photo_deleted AFTER DELETE ON images
WHEN NOT EXISTS (SELECT 1 FROM images WHERE file_hash = OLD.file_hash)
BEGIN
    DELETE FROM perceptual_hashes WHERE file_hash = OLD.file_hash;
END;

CREATE TRIGGER perceptual_hash_photo_changed AFTER UPDATE OF file_hash ON images
WHEN NOT EXISTS (SELECT 1 FROM images WHERE file_hash = OLD.file_hash)
BEGIN
    DELETE FROM perceptual_hashes WHERE file_hash = OLD.file_hash;
END;
";

/// Version 20: custom definitions and variant values participate in sidecar change tracking.
const CUSTOM_METADATA_SIDECARS: &str = "
CREATE TRIGGER custom_field_values_insert_sidecar
AFTER INSERT ON custom_field_values
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.image_id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER custom_field_values_update_sidecar
AFTER UPDATE ON custom_field_values
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.image_id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER custom_field_values_delete_sidecar
AFTER DELETE ON custom_field_values
BEGIN
    INSERT INTO sidecars (image_id) VALUES (OLD.image_id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER custom_field_definitions_insert_sidecar
AFTER INSERT ON custom_field_definitions
BEGIN
    INSERT INTO sidecars (image_id) SELECT id FROM images WHERE TRUE
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER custom_field_definitions_update_sidecar
AFTER UPDATE ON custom_field_definitions
BEGIN
    INSERT INTO sidecars (image_id) SELECT id FROM images WHERE TRUE
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER custom_field_definitions_delete_sidecar
AFTER DELETE ON custom_field_definitions
BEGIN
    INSERT INTO sidecars (image_id) SELECT id FROM images WHERE TRUE
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;
";

/// Version 21: similar photos that the user wants to keep.
///
/// All contents of a decision stay next to each other. This is one row for each photo of a burst, not
/// one for each pair. `files` is the number of identical files that the decision was about. Numbers of
/// decisions are not used again, so that undoing and redoing one cannot change another. Nothing
/// deletes a decision with its photos, because they can come back.
const KEPT_PHOTOS: &str = "
CREATE TABLE kept_decisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT
);

CREATE TABLE kept_files (
    decision_id INTEGER NOT NULL REFERENCES kept_decisions(id) ON DELETE CASCADE,
    file_hash TEXT NOT NULL,
    files INTEGER NOT NULL,
    PRIMARY KEY (decision_id, file_hash)
) WITHOUT ROWID;
";

/// Version 22: authored, revisioned comment threads of photo variants.
///
/// Comments belong to one variant, like descriptions and custom values. The image ID comes from
/// the relationship, not from the comment, so a comment keeps its stable ID when a photo gets a
/// new catalog ID. Deletion keeps a tombstone with a newer revision, so that it can travel through
/// sidecars. The delete trigger selects the still-existing image before marking its sidecar,
/// which also prevents recreation if recursive triggers are enabled. SQLite's default
/// non-recursive cascades do not fire the row trigger; tests cover that default behavior.
const PHOTO_COMMENTS: &str = "
CREATE TABLE photo_comments (
    image_id TEXT NOT NULL REFERENCES images(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    author TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at TEXT NOT NULL,
    revision INTEGER NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (image_id, id)
);

CREATE INDEX photo_comments_thread
    ON photo_comments(image_id, created_at, id);

CREATE TRIGGER photo_comments_insert_sidecar
AFTER INSERT ON photo_comments
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.image_id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER photo_comments_update_sidecar
AFTER UPDATE ON photo_comments
BEGIN
    INSERT INTO sidecars (image_id) VALUES (NEW.image_id)
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;

CREATE TRIGGER photo_comments_delete_sidecar
AFTER DELETE ON photo_comments
BEGIN
    INSERT INTO sidecars (image_id) SELECT id FROM images WHERE id = OLD.image_id
    ON CONFLICT (image_id) DO UPDATE SET change = change + 1;
END;
";

/// One user-defined object in the actual SQLite schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaObject {
    pub kind: String,
    pub name: String,
    pub sql: String,
}

/// The migrated schema version and its user-defined SQLite objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSchema {
    pub version: i64,
    pub objects: Vec<SchemaObject>,
}

impl Catalog {
    /// Read the current schema from SQLite, rather than concatenating old migrations.
    pub fn schema_snapshot(&self) -> Result<CatalogSchema, CatalogError> {
        let version = check_version(&self.conn)?;
        let mut statement = self.conn.prepare(
            "SELECT type, name, sql FROM sqlite_master
             WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'
             ORDER BY type, name",
        )?;
        let objects = statement
            .query_map([], |row| {
                Ok(SchemaObject {
                    kind: row.get(0)?,
                    name: row.get(1)?,
                    sql: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(CatalogSchema { version, objects })
    }
}

/// Initialize a new catalog database with the current schema.
pub fn initialize(conn: &Connection) -> Result<(), CatalogError> {
    apply(conn, MIGRATIONS, 0)
}

/// Run any pending migrations to bring the database to the current version.
pub fn migrate(conn: &Connection) -> Result<(), CatalogError> {
    apply(conn, MIGRATIONS, check_version(conn)?)
}

/// Fail if an existing database is from a newer version of the app.
pub fn check_supported(conn: &Connection) -> Result<(), CatalogError> {
    let found = check_version(conn)?;
    let supported = MIGRATIONS.len() as i64;
    if found > supported {
        return Err(CatalogError::UnsupportedVersion { found, supported });
    }
    Ok(())
}

/// Read the schema version of an existing database.
fn check_version(conn: &Connection) -> Result<i64, CatalogError> {
    let version = conn.query_row("SELECT version FROM schema_version", [], |row| row.get(0))?;
    Ok(version)
}

/// Run the steps after version `current` and record the new version atomically.
fn apply(conn: &Connection, migrations: &[&str], current: i64) -> Result<(), CatalogError> {
    let supported = migrations.len() as i64;
    if current > supported {
        return Err(CatalogError::UnsupportedVersion {
            found: current,
            supported,
        });
    }
    if current == supported {
        return Ok(());
    }

    // Replacing a table would delete the rows that refer to it. This has no effect inside of a
    // transaction. See `enforce_references`.
    conn.pragma_update(None, "foreign_keys", false)?;
    let tx = conn.unchecked_transaction()?;
    for step in migrations.iter().skip(current as usize) {
        tx.execute_batch(step)?;
    }
    // Keep exactly one row, so reading the version is unambiguous.
    tx.execute("DELETE FROM schema_version", [])?;
    tx.execute(
        "INSERT INTO schema_version (version) VALUES (?1)",
        [supported],
    )?;
    tx.commit()?;
    Ok(())
}

/// Delete rows that refer to a deleted one. Set per connection, not per catalog.
pub fn enforce_references(conn: &Connection) -> Result<(), CatalogError> {
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADD_RATING: &str = "ALTER TABLE images ADD COLUMN rating INTEGER NOT NULL DEFAULT 0;";

    fn v1_catalog() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &[SCHEMA_V1], 0).unwrap();
        conn
    }

    #[test]
    fn test_upgrade_runs_once_and_records_version() {
        let conn = v1_catalog();
        let migrations = [SCHEMA_V1, ADD_RATING];

        apply(&conn, &migrations, check_version(&conn).unwrap()).unwrap();
        assert_eq!(check_version(&conn).unwrap(), 2);
        conn.prepare("SELECT rating FROM images").unwrap();

        // Reopening must not run the ALTER TABLE again (it would fail).
        apply(&conn, &migrations, check_version(&conn).unwrap()).unwrap();
    }

    #[test]
    fn test_camera_migration_preserves_legacy_rows_as_unread() {
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &MIGRATIONS[..14], 0).unwrap();
        conn.execute(
            "INSERT INTO images (id, path, filename, width, height, format, file_hash,
                 imported_at, edit_graph)
             VALUES ('id', '/a.jpg', 'a.jpg', 3, 2, 'jpeg', 'h', 't', 'e')",
            [],
        )
        .unwrap();

        apply(&conn, &MIGRATIONS[..15], check_version(&conn).unwrap()).unwrap();

        assert_eq!(check_version(&conn).unwrap(), 15);
        let unread: bool = conn
            .query_row(
                "SELECT camera IS NULL FROM images WHERE id = 'id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(unread);
    }

    #[test]
    fn test_capture_time_migration_preserves_legacy_values() {
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &MIGRATIONS[..15], 0).unwrap();
        conn.execute(
            "INSERT INTO images (id, path, filename, width, height, format, file_hash,
                 imported_at, edit_graph, captured_at, has_capture_time)
             VALUES ('id', '/a.jpg', 'a.jpg', 3, 2, 'jpeg', 'h', 't', 'e',
                 '2025-05-01T10:30:00', 1)",
            [],
        )
        .unwrap();

        apply(&conn, &MIGRATIONS[..16], check_version(&conn).unwrap()).unwrap();

        assert_eq!(check_version(&conn).unwrap(), 16);
        let row: (String, bool, Option<String>) = conn
            .query_row(
                "SELECT captured_at, has_capture_time, capture_time_details
                 FROM images WHERE id = 'id'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row.0, "2025-05-01T10:30:00");
        assert!(row.1);
        assert_eq!(row.2, None);
    }

    #[test]
    fn test_custom_metadata_migration_preserves_legacy_rows() {
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &MIGRATIONS[..16], 0).unwrap();
        conn.execute(
            "INSERT INTO images (id, path, filename, width, height, format, file_hash,
                 imported_at, edit_graph, captured_at, has_capture_time)
             VALUES ('id', '/a.jpg', 'a.jpg', 3, 2, 'jpeg', 'h', 't', 'e',
                 '2025-05-01T10:30:00', 1)",
            [],
        )
        .unwrap();

        apply(&conn, &MIGRATIONS[..17], check_version(&conn).unwrap()).unwrap();
        assert_eq!(check_version(&conn).unwrap(), 17);
        let captured: String = conn
            .query_row(
                "SELECT captured_at FROM images WHERE id = 'id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(captured, "2025-05-01T10:30:00");
        for table in [
            "custom_field_definitions",
            "custom_field_values",
            "custom_metadata_templates",
            "custom_metadata_template_values",
        ] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        // A second migration is a no-op, rather than trying to create the tables again.
        apply(&conn, &MIGRATIONS[..17], check_version(&conn).unwrap()).unwrap();
        assert_eq!(check_version(&conn).unwrap(), 17);
    }

    #[test]
    fn test_custom_metadata_reference_guard_upgrade_is_conservative() {
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &MIGRATIONS[..17], 0).unwrap();
        conn.execute_batch(
            "INSERT INTO custom_field_definitions
                 (id, name, namespace, field_type, scope, project_key, namespace_key, name_key)
             VALUES
                 ('old', 'Old', 'com.example', 'text', 'catalog', '', 'com.example', 'old'),
                 ('unused', 'Unused', 'com.example', 'text', 'catalog', '', 'com.example', 'unused');",
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(check_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        let guarded: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM custom_field_definitions WHERE reference_guard = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(guarded, 2);
        conn.execute(
            "INSERT INTO custom_field_definitions
                 (id, name, namespace, field_type, scope, project_key, namespace_key, name_key)
             VALUES ('new', 'New', 'com.example', 'text', 'catalog', '', 'com.example', 'new')",
            [],
        )
        .unwrap();
        let new_guard: bool = conn
            .query_row(
                "SELECT reference_guard FROM custom_field_definitions WHERE id = 'new'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!new_guard);
        migrate(&conn).unwrap();
        assert_eq!(check_version(&conn).unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn test_custom_metadata_sidecar_migration_is_rerun_safe() {
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &MIGRATIONS[..19], 0).unwrap();
        migrate(&conn).unwrap();
        assert_eq!(check_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        let triggers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'trigger' AND name LIKE 'custom_field_%_sidecar'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 6);
        migrate(&conn).unwrap();
        assert_eq!(check_version(&conn).unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn test_photo_comments_migration_from_version_21() {
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &MIGRATIONS[..21], 0).unwrap();
        conn.execute(
            "INSERT INTO images (id, path, filename, width, height, format, file_hash,
                 imported_at, edit_graph)
             VALUES ('id', '/a.jpg', 'a.jpg', 3, 2, 'jpeg', 'h', 't', 'e')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(check_version(&conn).unwrap(), 22);
        // The photo survives, and the new table starts empty.
        let path: String = conn
            .query_row("SELECT path FROM images WHERE id = 'id'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(path, "/a.jpg");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM photo_comments", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        for object in [
            "photo_comments_thread",
            "photo_comments_insert_sidecar",
            "photo_comments_update_sidecar",
            "photo_comments_delete_sidecar",
        ] {
            let found: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                    [object],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(found, 1, "{object}");
        }
        // A second migration is a no-op, rather than trying to create the table again.
        migrate(&conn).unwrap();
        assert_eq!(check_version(&conn).unwrap(), 22);
    }

    #[test]
    fn test_failed_upgrade_rolls_back() {
        let conn = v1_catalog();
        let result = apply(&conn, &[SCHEMA_V1, ADD_RATING, "NOT SQL;"], 1);

        assert!(result.is_err());
        assert_eq!(check_version(&conn).unwrap(), 1);
        assert!(conn.prepare("SELECT rating FROM images").is_err());
    }

    #[test]
    fn test_virtual_copies_upgrade_keeps_images() {
        let conn = v1_catalog();
        conn.execute(
            "INSERT INTO images VALUES ('id', '/a.jpg', 'a.jpg', 3, 2, 'jpeg', 'h', 't', 'edits')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let row: (String, u32, String, String) = conn
            .query_row(
                "SELECT path, variant, imported_at, edit_graph FROM images WHERE id = 'id'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, ("/a.jpg".into(), 0, "t".into(), "edits".into()));
        let query = "SELECT rating, flag, label IS NULL AND captured_at IS NULL FROM images";
        let row: (u8, i8, bool) = conn
            .query_row(query, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap();
        assert_eq!(row, (0, 0, true));
    }

    #[test]
    fn test_photos_of_older_catalogs_have_no_sidecar_yet() {
        let conn = v1_catalog();
        conn.execute(
            "INSERT INTO images VALUES ('id', '/a.jpg', 'a.jpg', 3, 2, 'jpeg', 'h', 't', 'edits')",
            [],
        )
        .unwrap();
        migrate(&conn).unwrap();
        let sql = "SELECT COUNT(*) FROM sidecars WHERE change > written AND NOT is_known";
        let count: i64 = conn.query_row(sql, [], |row| row.get(0)).unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn test_content_of_folders_and_keywords_survives_the_new_tables() {
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &MIGRATIONS[..11], 0).unwrap();
        enforce_references(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO images (id, path, filename, width, height, format, file_hash,
                 imported_at, edit_graph) VALUES ('id', '/a', 'a', 3, 2, 'jpeg', 'h', 't', 'e');
             INSERT INTO folders VALUES (4, NULL, 'Trips', NULL, 1), (7, 4, 'Rome', 'rule', 0);
             INSERT INTO folder_images VALUES (7, 'id');
             INSERT INTO project_settings (folder_id, watermark) VALUES (4, 'mark');
             INSERT INTO keywords VALUES (2, NULL, 'Italy'), (3, 2, 'Rome');
             INSERT INTO keyword_images VALUES (3, 'id');",
        )
        .unwrap();
        migrate(&conn).unwrap();
        enforce_references(&conn).unwrap();

        let text = |sql: &str| -> String { conn.query_row(sql, [], |row| row.get(0)).unwrap() };
        let folders =
            "SELECT GROUP_CONCAT(CONCAT_WS(',', id, parent_id, name, rule, is_project), ' ')
                       FROM folders";
        assert_eq!(text(folders), "4,Trips,1 7,4,Rome,rule,0");
        let keywords =
            "SELECT GROUP_CONCAT(CONCAT_WS(',', id, parent_id, name), ' ') FROM keywords";
        assert_eq!(text(keywords), "2,Italy 3,2,Rome");
        let links = "SELECT CONCAT_WS(',', f.folder_id, k.keyword_id, s.folder_id, s.watermark)
                     FROM folder_images f, keyword_images k, project_settings s";
        assert_eq!(text(links), "7,3,4,mark");

        let problems = conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap();
        assert!(!problems);
        // The new tables still delete what is inside, and do not use IDs again.
        conn.execute_batch(
            "DELETE FROM folders WHERE id = 4; INSERT INTO folders (name) VALUES ('New');
             DELETE FROM keywords WHERE id = 2; INSERT INTO keywords (name) VALUES ('New');",
        )
        .unwrap();
        assert_eq!(text(folders), "8,New,0");
        assert_eq!(text(keywords), "4,New");
        let rest = "SELECT CAST((SELECT COUNT(*) FROM folder_images) + (SELECT COUNT(*) FROM
                    keyword_images) + (SELECT COUNT(*) FROM project_settings) AS TEXT)";
        assert_eq!(text(rest), "0");
    }

    #[test]
    fn test_newer_version_is_rejected() {
        let conn = v1_catalog();
        conn.execute("UPDATE schema_version SET version = 99", [])
            .unwrap();
        assert!(matches!(
            migrate(&conn),
            Err(CatalogError::UnsupportedVersion { found: 99, .. })
        ));
    }

    #[test]
    fn test_history_upgrade_starts_entry_zero() {
        let conn = v1_catalog();
        conn.execute(
            "INSERT INTO images VALUES ('id', '/a.jpg', 'a.jpg', 3, 2, 'jpeg', 'h', 't', 'edits')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let row: (i64, Option<String>, String) = conn
            .query_row(
                "SELECT position, name, edit_graph FROM history_entries WHERE image_id = 'id'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, (0, None, "edits".into()));
        let position: i64 = conn
            .query_row(
                "SELECT history_position FROM images WHERE id = 'id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(position, 0);
    }
}
