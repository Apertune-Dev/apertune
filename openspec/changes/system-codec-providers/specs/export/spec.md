# Delta: Export

## MODIFIED Requirements

### Requirement: Export Formats

The system SHALL support exporting to: JPEG, TIFF (8/16-bit), PNG, WebP, AVIF,
DNG, and the original RAW format (copy). JPEG, PNG, and TIFF SHALL remain built in.
WebP SHALL preserve its current lossless and metadata behavior. DNG export SHALL
copy the original RAW file when the source is RAW. Provider rules are stated in
the scenarios below; standalone JPEG XL export is not added.

#### Scenario: Export WebP
- **WHEN** a user exports an image as WebP and the required providers are installed
- **THEN** the edit graph SHALL be rendered at full resolution
- **THEN** the output SHALL be encoded with the current lossless WebP behavior and selected metadata

#### Scenario: WebP encoder missing
- **WHEN** libwebp or libwebpmux is unavailable and the user selects WebP directly or through a preset
- **THEN** the export SHALL NOT start and SHALL explain what to install
- **THEN** an existing destination file SHALL remain unchanged

#### Scenario: AVIF system encoder and compatibility fallback
- **WHEN** a user exports AVIF
- **THEN** a capable libheif encoder SHALL be preferred
- **THEN** operations it cannot preserve SHALL use the existing bundled fallback without dropping alpha, metadata, color, or HDR information

#### Scenario: Export DNG from RAW source
- **WHEN** a user exports a RAW photo as DNG
- **THEN** the original RAW file SHALL be copied to the destination with a .dng extension
- **THEN** the file content SHALL be identical to the original

#### Scenario: Export DNG from non-RAW source
- **WHEN** a user exports a JPEG photo as DNG
- **THEN** the export SHALL fail with an error explaining that DNG requires a RAW source

#### Scenario: Export JPEG
- **WHEN** a user exports an image as JPEG at quality 90
- **THEN** the edit graph SHALL be rendered at full resolution
- **THEN** the output SHALL be encoded as a baseline or progressive JPEG

#### Scenario: Export 16-bit TIFF
- **WHEN** a user exports as 16-bit TIFF
- **THEN** the full dynamic range of the edit SHALL be preserved
