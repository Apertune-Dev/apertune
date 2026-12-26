# Delta: Image Import

## ADDED Requirements

### Requirement: Comment Import and Re-import

The system SHALL read valid Lumenark comment envelopes during initial import and explicit sidecar
re-import. Initial import SHALL store comments atomically with the photo and standard metadata.
Explicit re-import SHALL merge rather than replace the thread. Invalid comment data SHALL be
reported without discarding valid standard metadata or modifying original images.

#### Scenario: New photo with a thread
- **WHEN** a user imports a photo whose sidecar contains active comments and tombstones
- **THEN** the new catalog entry SHALL contain the complete synchronization projection
- **THEN** the Library SHALL show only the active comments

#### Scenario: Merge two catalogs
- **WHEN** the catalog and sidecar contain different comments and different revisions of a shared ID
- **THEN** explicit re-import SHALL preserve comments unique to either side
- **THEN** stable IDs, revisions, deletion state, and deterministic tie-breaks SHALL select the winner

#### Scenario: Existing path
- **WHEN** an imported path is already in the catalog
- **THEN** the import SHALL NOT silently replace its thread with sidecar content
- **THEN** explicit re-import SHALL remain the way to merge that sidecar
