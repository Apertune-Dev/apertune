# Delta: UI Framework

## ADDED Requirements

### Requirement: Missing Codec Previews

The application SHALL distinguish a missing codec from a damaged photo, an unsupported
edit, and a missing file. When a photo already in the catalog or a photo being considered
for import cannot be decoded because its provider is unavailable, its preview SHALL show
a dedicated missing-codec icon and format label instead of the photo or generic no-preview
placeholder. Hover or details text SHALL provide recovery guidance.

#### Scenario: Missing codec in the Library
- **WHEN** a catalog photo requires an additional-format codec that is not installed
- **THEN** its Library thumbnail, filmstrip cell, and export-queue preview SHALL show the missing-codec icon
- **THEN** any stale photo texture SHALL NOT remain visible
- **THEN** its missing-file and damaged-file indicators SHALL NOT be substituted for the codec state

#### Scenario: Missing codec during import selection
- **WHEN** an import preview cannot be created because a provider is missing
- **THEN** the preview SHALL show the missing-codec icon and recovery guidance
- **THEN** the actual import SHALL still follow the import report and catalog safety rules

#### Scenario: Provider becomes available
- **WHEN** the user rescans providers after installing a codec
- **THEN** affected previews SHALL be requested again and SHALL show the photo if decoding succeeds

#### Scenario: Open photo fails
- **WHEN** opening a photo fails because its codec is missing
- **THEN** the previously open photo SHALL remain open
- **THEN** the application SHALL show the missing-codec error and recovery guidance

### Requirement: Codecs Settings Page

Settings SHALL include a **Codecs** page listing all supported image formats and whether
opening and exporting are built in, available through an installed provider, available only
through compatibility fallback, not offered, or missing. The page SHALL show provider details
and installation guidance where relevant, explain that ProRAW uses `flashraw` independently
of standalone JPEG XL, and provide a **Rescan** action.

#### Scenario: Inspect codec availability
- **WHEN** a user opens Settings and selects Codecs
- **THEN** every supported image format SHALL be listed
- **THEN** opening and exporting availability SHALL be shown separately with provider details

#### Scenario: Rescan codecs
- **WHEN** the user chooses Rescan on the Codecs page
- **THEN** provider status SHALL be detected again
- **THEN** changed availability SHALL be reflected in export choices and affected previews
