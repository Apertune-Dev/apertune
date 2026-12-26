# Delta: Image Import

## MODIFIED Requirements

### Requirement: Supported Input Formats

The system SHALL import RAW formats (CR2, CR3, NEF, NRW, ARW, SRW, RAF, DNG,
ORF, RW2, PEF) with built-in `flashraw` and the camera's white balance; built-in
JPEG, TIFF (8/16-bit), and PNG; and provider-dependent WebP, HEIF/HEIC, AVIF,
and standalone JPEG XL when their installed decoder is available.

#### Scenario: Import RAW file
- **WHEN** a user imports a .CR3 file
- **THEN** the RAW data SHALL be decoded and a preview generated
- **THEN** EXIF metadata SHALL be extracted and stored in the catalog

#### Scenario: Unknown compression
- **WHEN** the sensor data of a RAW file cannot be decoded, but it contains a preview in
  full size
- **THEN** the preview SHALL be used

#### Scenario: Damaged RAW file
- **WHEN** a RAW file is damaged
- **THEN** it SHALL be listed as failed, and the import SHALL continue

#### Scenario: Import unsupported format
- **WHEN** a user attempts to import an unsupported file type
- **THEN** the file SHALL be skipped with a clear warning in the import report

#### Scenario: Missing additional-format decoder
- **WHEN** a user imports WebP, HEIC, AVIF, or standalone JPEG XL and its required decoder is not installed
- **THEN** the import report SHALL name the format and explain what to install
- **THEN** the file SHALL NOT be added to the catalog as a successfully decoded photo
- **THEN** other importable files SHALL continue

### Requirement: HEIC and AVIF Photos

The system SHALL open and import photos in HEIC files (`.heic`, `.heif`, `.hif`) and AVIF files, with
their metadata, color profile, and all bits per channel. The original file SHALL NOT change.
HEIC SHALL use its existing system provider. AVIF pixels SHALL use dynamically loaded libheif
with an AV1 decoder, while Lumenark SHALL retain container, metadata, orientation, color,
alpha, grid, and gain-map handling.

#### Scenario: Photo of an iPhone
- **WHEN** a user imports a HEIC photo that was taken upright
- **THEN** the photo SHALL be upright, with its capture time, camera, and location
- **THEN** its brighter highlights SHALL be visible while HDR is on

#### Scenario: Missing decoder
- **WHEN** the system cannot decode HEIC or AVIF photos
- **THEN** the import report SHALL say what to install for the affected format
- **THEN** the affected photo SHALL NOT be added to the library
- **THEN** formats with an available provider SHALL still open

#### Scenario: RAW and HEIC
- **WHEN** a RAW and a HEIC file with the same name are imported from the same folder, and pairs are combined
- **THEN** they SHALL become one photo, like RAW and JPEG

#### Scenario: Photo with light above white
- **WHEN** a photo is stored in HDR10 or HLG
- **THEN** light above white SHALL be kept, and SHALL be recoverable by making the photo darker

## ADDED Requirements

### Requirement: WebP and Standalone JPEG XL Photos

The system SHALL open and import still WebP and standalone JPEG XL (`.jxl`) photos when
their installed providers are available, preserving dimensions, orientation, ICC color,
EXIF, and XMP metadata as stored by the format. WebP pixels SHALL use libwebp. JPEG XL
pixels SHALL use libjxl; `jxl-oxide` SHALL be used only for header and metadata parsing.
The original file SHALL NOT change.

#### Scenario: Installed WebP provider
- **WHEN** a user imports a still WebP photo and libwebp is installed
- **THEN** the photo SHALL be decoded with its metadata and orientation
- **THEN** its thumbnail SHALL be generated

#### Scenario: Installed JPEG XL provider
- **WHEN** a user imports a supported still JPEG XL photo and libjxl is installed
- **THEN** libjxl SHALL decode the pixels and the photo SHALL retain its color and metadata
- **THEN** ProRAW decoding SHALL remain independent through `flashraw`

#### Scenario: Missing provider
- **WHEN** the required libwebp or libjxl provider is unavailable
- **THEN** the import SHALL report the missing provider and recovery guidance
- **THEN** the photo SHALL NOT be silently replaced by another decoder or preview

#### Scenario: Unsupported JPEG XL variant
- **WHEN** a JPEG XL file is animated, uses an unsupported color model, or requests JPEG reconstruction
- **THEN** the import SHALL explain the unsupported variant rather than presenting a partial image

### Requirement: Codec Provider Inventory

The system SHALL maintain an inventory of supported image formats and their opening and
exporting providers. Each capability SHALL independently report built-in, available system
provider, compatibility fallback, not offered, or missing, with provider details and recovery
guidance where applicable. Provider detection SHALL be refreshable without confusing a missing
codec with a damaged file or missing photo.

#### Scenario: Independent capabilities
- **WHEN** a format has a decoder but no encoder, or an encoder only through compatibility fallback
- **THEN** opening and exporting SHALL report their different states independently

#### Scenario: Rescan after installation
- **WHEN** the user installs a codec and requests a provider rescan
- **THEN** the inventory SHALL use a fresh provider snapshot
- **THEN** affected previews SHALL be retried
