# Delta: Export

## ADDED Requirements

### Requirement: Comment Metadata in Exports

The system SHALL offer active photo comments as an independent embedded-XMP metadata choice.
All SHALL include them, None SHALL exclude them, and Custom SHALL provide a Comments checkbox.
Deletion tombstones SHALL NOT be exported. Exporting comments SHALL NOT change the catalog or the
original file, and DNG/original-copy export SHALL remain byte-identical.

#### Scenario: Comments travel
- **WHEN** a user exports a commented photo with metadata All or Custom Comments enabled
- **THEN** the exported XMP SHALL contain every active comment with its author, body, ID, and revision
- **THEN** importing that export as a new photo SHALL restore the active thread

#### Scenario: Comments excluded
- **WHEN** a user exports with metadata None or Custom Comments disabled
- **THEN** the exported file SHALL NOT contain the Lumenark comment envelope
- **THEN** the catalog thread SHALL remain unchanged

#### Scenario: Deleted comments stay private
- **WHEN** a thread contains deletion tombstones
- **THEN** exported XMP SHALL contain only active comments
- **THEN** sidecar synchronization SHALL retain the tombstones separately
