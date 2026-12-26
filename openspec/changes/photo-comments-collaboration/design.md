# Design: Photo Comments and Collaboration Identity

## Domain model

New pure types live in `lumenark-core` and have no file or database I/O:

```rust
CommentId(Uuid)

PhotoComment {
    id: CommentId,
    author: String,
    body: String,
    created_at: DateTime<Utc>,
    revision: u64,
    deleted: bool,
}
```

The catalog relationship supplies the `ImageId`; it is deliberately not duplicated inside the
comment or its XMP representation. This lets an imported comment keep its stable ID when a photo
receives a new catalog ID.

Validation trims the author and body, requires both to be nonempty, limits the author to 128
Unicode scalar values and the body to 4096, and rejects NUL and controls other than newline,
carriage return, and tab. IDs must be non-nil and revisions must be at least 1. New comments start
at revision 1. Editing the body or deleting increments the revision. Author and creation time are
immutable. Deletion sets `deleted` and retains the other fields as a tombstone.

`PhotoComment::precedence` defines a total, deterministic order for the same stable ID:

1. higher `revision` wins;
2. at equal revision, `deleted = true` wins;
3. at equal revision and deletion state, later `created_at` wins;
4. then lexicographically greater `author`, then lexicographically greater `body` wins.

Identical entries collapse. The last two rules are only for divergent imports with the same
revision; normal edits always increment the revision.

## Catalog

Append migration 22; never edit an earlier migration:

```sql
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
```

Insert, update, and delete triggers mark only the affected image's sidecar as changed. Delete
triggers select the still-existing image before marking it, which also prevents recreation if
recursive triggers are enabled. SQLite's default non-recursive cascades do not fire those row
triggers; removal tests cover that default cascade behavior.

Catalog APIs provide:

- `comments(image_id)` for active comments, ordered by `created_at` then ID;
- `comment_projection(image_id)` for every row, including tombstones, for XMP;
- `comment(image_id, comment_id)` for editing;
- `merge_comments(image_id, incoming)` for an atomic deterministic merge, returning inserted,
  updated, and unchanged counts;
- `merge_comment_if_current(image_id, expected, incoming)` for an atomic full-row precondition
  used by revision-aware editors.

The merge compares each incoming row with the current row using `PhotoComment::precedence` and
writes only when the incoming row wins. Services use this same primitive for add, edit, delete,
initial import, and explicit re-import, so all writers share one conflict rule.

`PhotoMetadata` gains `comments: Vec<PhotoComment>`. Its existing import and explicit re-import
paths call the comment merge in the same transaction as standard metadata. Existing photos whose
path is already in the catalog keep the catalog-wins behavior and do not silently import a sidecar.

`create_variant` copies all comment rows to the new image ID with unchanged comment IDs and
revisions. The explicit Library combine workflow, and initial companion import into a new RAW,
carries both projections into the same `set_metadata` transaction before the companion row is
removed, so unique comments survive and shared IDs use the same deterministic winner. Automatic
companion import into an already-cataloged RAW keeps the existing catalog-wins gate for all metadata
rather than silently merging its thread. The removal journal in `undo.rs` gains `photo_comments` in
its temporary tables and restore path, so catalog-only removal followed by undo restores the thread.

Comment add/edit/delete does not join the session-only Library undo stack in this increment. This
is an explicit scope boundary, not a claim that those operations are undoable.

## Services

A `library::comments` workflow owns user operations:

- `list_comments` returns active comments for one variant;
- `add_comment` validates the body and Collaboration author, creates a UUID and revision 1 with
  the current UTC time, and merges it;
- `edit_comment_at_revision` changes only the body if the loaded revision is still current;
- `delete_comment_at_revision` increments that revision and sets the tombstone under the same
  precondition; convenience wrappers operate on the current row for other frontends;
- `comment_projection` supplies sidecar and export projections.

The expected full row is compared and merged in one catalog write transaction. A stale editor
therefore cannot overwrite a newer revision silently, including a same-revision lexicographic
tie. The Library drops the stale edit/delete target and reloads the thread while preserving an
independent Add draft. Errors identify an unknown photo or comment, a conflict, and invalid text.

## XMP representation

The existing Lumenark namespace gains one property:

```text
lumenark:Comments = {"version":1,"comments":[...]}
```

The JSON array contains complete `PhotoComment` values, including tombstones, but no `image_id`.
The envelope and entries reject unknown fields and unsupported versions. Duplicate stable IDs or
XML properties, invalid text, revisions outside SQLite's signed INTEGER range, or malformed JSON
make the comment projection unreadable and report a comment issue rather than aborting standard
metadata import.

`lumenark:Comments` joins the exact owned properties replaced by the XMP writer. Unknown XML and
unknown properties in other namespaces remain untouched. A missing property means an empty
projection. The writer emits the property as an XML text element, not a size-limited attribute.

Readback verification compares the complete comment projection after writing. A malformed or
newer envelope fails the write rather than being dropped.

### Import and explicit re-import

Initial import merges valid entries in the same transaction as the photo and standard metadata.
A bad comment envelope is reported and does not discard otherwise importable standard metadata.

Explicit re-import merges comments by stable ID and precedence; it does not replace the thread
with only the sidecar's entries. Comments unique to either side survive, and the newest revision
of a shared ID wins. Standard metadata keeps its existing confirmed re-import behavior.

### Automatic sidecar writing

Before replacing any existing sidecar, the writer compares its comment projection with the
catalog projection:

- an entry whose stable ID is absent from the catalog is a conflict;
- an entry that would win the deterministic merge against the catalog row is a conflict;
- an identical entry or one that loses to the catalog row is safe to replace.

A conflict returns the existing unread-sidecar error and leaves the file unchanged. The user can
explicitly re-import to merge, then write again. This guard applies to known sidecars too; it is
what prevents a stale catalog from erasing a collaborator's newer comment or edit.

The catalog projection, including tombstones, is then written atomically using the existing
temporary-file replacement. Original image files are never opened for writing.

## Export

`MetadataParts` gains `comments`. All includes it, None excludes it, and Custom exposes a
**Comments** checkbox. Export serializes only active comments; tombstones stay in the catalog and
sidecar synchronization projection. Exporting only comments is sufficient to produce XMP.

DNG/original-copy export remains byte-identical and ignores metadata selection. Importing an
exported file as a new photo adopts the active comments with their stable IDs and revisions.

## Application

### Library comment editor

The Library details panel shows a **Comments** section when exactly one non-video photo is
selected. It lists author, UTC creation time, and multiline body, oldest first. A multiline draft
and **Add** button create a comment as the current Collaboration name. **Edit** opens the body for
editing; **Save** and **Cancel** finish it. **Delete** requires an inline confirmation.

The editor reloads when the selected variant changes and after every local library change. Blank
bodies are disabled and validated again in services. Multiple selection explains that comments
are edited one photo at a time. Videos do not get a comment editor in this increment.

### Collaboration settings

`CollaborationSettings { user_name: String }` is persisted with the other local settings. Its
default calls `whoami::username()`, then `whoami::realname()`, then the nonempty fallback `User`.
The `whoami` dependency uses `default-features = false, features = ["std"]`.

The Settings window gains a **Collaboration** page with a name draft, **Save name**, and **Reset to
OS name** actions. Saving trims and validates the same 128-character author rule used by comments.
Invalid input stays in the draft and shows an error rather than replacing the last valid name.
Resetting immediately restores and saves the OS-derived default. The page reuses the core author
validator, and replacing all settings cancels the transient draft.

Changing the name affects only future comments. The field is added to the app's profile exclusion
list and to the services profile-file private/local exclusion list, so profiles neither switch nor
export this personal identity. A platform delta explicitly excepts this local identity from the
general “all application settings” profile requirement.

## Tests

- Core: Unicode and control-character validation, limits, revision rules, and every precedence tie.
- Catalog: migration from version 21, CRUD and reopen persistence, atomic merge, duplicate IDs,
  unknown photos/comments, virtual-copy copying and independence, sidecar triggers, and
  removal/undo/restoration including tombstones.
- XMP: empty and populated round trips, multiline Unicode, edit/delete projections, unknown XML
  preservation, malformed/newer/duplicate envelopes, and readback verification.
- Services: initial import, explicit re-import merge in both directions, stale-editor protection
  including same-revision ties, automatic-write conflict guards, recorded-import issue persistence,
  and no original-file modification.
- Export: All/None/Custom comment selection, active-only output, comments-only XMP, stable IDs after
  real JPEG re-import, unchanged DNG copies, old custom-selection defaults, and MakerNote preservation.
- App/settings: OS-default fallback and normalization, valid/invalid save behavior, profile
  exclusion, transient-draft cancellation, and editor state transitions where practical without a
  display server.
- Required checks: focused tests, formatting, Clippy with warnings denied, all workspace tests,
  strict OpenSpec, docs, packaging, NOTICE regeneration/check, and `git diff --check`.
