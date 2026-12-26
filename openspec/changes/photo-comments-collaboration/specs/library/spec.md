# Delta: Library

## ADDED Requirements

### Requirement: Photo Comment Threads

The system SHALL maintain an authored discussion thread for each photo variant. Every comment
SHALL have a stable UUID, author display name, multiline body, UTC creation time, monotonic
revision, and deletion state. Users SHALL be able to add, read, edit, and delete comments. Author
and creation time SHALL remain immutable; edits and deletion SHALL increment the revision.

#### Scenario: Add a comment
- **WHEN** a user adds a nonempty comment to one photo
- **THEN** the comment SHALL be stored with the current Collaboration name and UTC creation time
- **THEN** it SHALL appear in the photo's thread after the catalog is reopened

#### Scenario: Edit and delete
- **WHEN** a user edits a comment body or confirms its deletion
- **THEN** the operation SHALL increment that comment's revision
- **THEN** deletion SHALL hide the comment without discarding its synchronization tombstone

#### Scenario: Invalid comment
- **WHEN** an author or body is blank, too long, or contains unsupported control characters
- **THEN** the operation SHALL be rejected with a clear validation error
- **THEN** the existing thread SHALL remain unchanged

### Requirement: Comment Variant Scope

Comments SHALL be variant-scoped. Creating a virtual copy SHALL copy the current thread with
unchanged comment IDs and revisions before later changes become independent. Explicitly combining
companion photos in the Library SHALL merge both threads before the companion variant is removed.

#### Scenario: Virtual copy
- **WHEN** a user creates a virtual copy of a photo with comments
- **THEN** the copy SHALL start with the same thread and comment IDs
- **THEN** later edits in either variant SHALL NOT change the other variant

#### Scenario: Combine companion photos
- **WHEN** a user explicitly combines a RAW photo and JPEG companion that have different threads
- **THEN** the Library combine SHALL preserve comments unique to either thread
- **THEN** shared stable IDs SHALL keep the deterministic winning revision

### Requirement: Comment Sidecar Synchronization

The system SHALL project complete comment threads, including deletion tombstones, into a
versioned `lumenark:Comments` XMP envelope. The catalog SHALL remain the system of record.
Automatic sidecar writing SHALL NOT overwrite an unknown comment or a sidecar entry that would
win the deterministic revision merge. Explicit re-import SHALL merge comments by stable ID and
revision so entries unique to either side survive. Original image files SHALL NOT be modified.

#### Scenario: Collaborator added a comment
- **WHEN** a sidecar contains a comment ID absent from the catalog
- **THEN** automatic writing SHALL leave that sidecar unchanged and request explicit re-import
- **THEN** explicit re-import SHALL merge the missing comment into the catalog

#### Scenario: Newer sidecar revision
- **WHEN** a sidecar and catalog contain the same comment ID with different revisions
- **THEN** automatic writing SHALL NOT replace the sidecar entry that would win the merge
- **THEN** explicit re-import SHALL keep the winning revision deterministically

#### Scenario: Delete travels
- **WHEN** a user deletes a comment and sidecar writing succeeds
- **THEN** the sidecar SHALL retain a tombstone with a newer revision
- **THEN** another catalog SHALL hide that comment after merging the sidecar

#### Scenario: Damaged envelope
- **WHEN** the comment envelope is malformed, duplicated, or from an unsupported version
- **THEN** import SHALL report the comment problem without discarding valid standard metadata
- **THEN** automatic writing SHALL fail closed rather than erase the envelope

### Requirement: Comments Survive Library Removal

Catalog-only photo removal and its undo SHALL preserve the complete comment projection, including
tombstones, author names, IDs, and revisions. Comment add/edit/delete operations SHALL NOT be
added to the session-only Library undo stack in this increment.

#### Scenario: Undo removal
- **WHEN** a user removes a commented photo from the catalog and undoes the removal
- **THEN** the restored photo SHALL have the same active comments and synchronization tombstones

#### Scenario: Comment edit undo boundary
- **WHEN** a user adds, edits, or deletes a comment
- **THEN** the operation SHALL persist immediately
- **THEN** the Library undo shortcut SHALL NOT be presented as undoing that comment operation
