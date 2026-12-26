# Tasks: System Codec Providers

## 1. Specification and decision

- [x] Create the proposal, design, tasks, and delta specs for the approved scope
- [x] Add ADR-048 superseding ADR-040 without rewriting the old decision text
- [x] Validate the change with OpenSpec `--strict --no-interactive`

## 2. Registry and dynamic-provider foundation

- [x] Add codec operation, availability, and missing-codec domain/error types
- [x] Add the registry with independent opening/exporting status and provider guidance
- [x] Add cached dynamic-library loading and a rescan snapshot mechanism
- [x] Add injected installed/missing/incompatible provider tests

## 3. HEIF and AVIF

- [x] Generalize single-picture writing for AV1 configuration and original brands
- [x] Route AVIF pixels through dynamically loaded libheif and remove `rav1d`
- [x] Preserve HEIC providers, metadata, orientation, color, alpha, grids, and gain maps
- [x] Add libheif AVIF encoding where capable, with explicit existing-encoder fallback
- [x] Verify 8-bit, alpha, metadata, color, 10-bit HDR10, and missing-provider behavior

## 4. WebP

- [x] Add WebP to supported import extensions and route decoding through libwebp
- [x] Read RIFF dimensions and ICC/EXIF/XMP metadata without losing error types
- [x] Encode through libwebp + libwebpmux with current lossless/metadata behavior
- [x] Remove the bundled `image-webp` path and `image` WebP feature
- [x] Test installed, missing decoder, missing mux, metadata, and failed-export preservation

## 5. Standalone JPEG XL

- [x] Add `.jxl` format recognition and import routing
- [x] Parse header/metadata with `jxl-oxide` and pixels with dynamically loaded libjxl
- [x] Preserve orientation and actual output color profile; reject unsupported variants explicitly
- [x] Keep `flashraw` and ProRAW JPEG XL decoding unchanged
- [x] Test a generated still image, metadata, unsupported variants, and missing libjxl

## 6. Missing-codec and export UI

- [x] Preserve typed missing-codec failures through import and thumbnail updates
- [x] Add shared missing-codec painting and clear stale textures
- [x] Cover Library, filmstrip, export queue, and import previews without changing other errors
- [x] Disable unavailable export encoders and enforce availability again at execution
- [x] Keep Develop's previous photo open and show recovery guidance on failure

## 7. Settings Codecs page

- [x] Add the Codecs page and responsive provider inventory rows
- [x] Show opening and exporting separately, including built-in/fallback/not-offered states
- [x] Add Rescan and invalidate affected thumbnails after provider changes
- [ ] Add page and registry presentation tests

## 8. Documentation and distribution

- [x] Update README, architecture, format documentation, roadmap status, and ADR index
- [x] Update `docs/dependencies.md` and system-package guidance for all desktop platforms
- [x] Update CI/package recommendations where appropriate without bundling codec libraries
- [x] Regenerate and check NOTICE and packaging inputs for locked dependency changes

## 9. Verification and review

- [x] Run focused provider-present/provider-missing and codec round-trip tests
- [x] Run `cargo fmt --all -- --check`
- [x] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [x] Run `cargo test --workspace --all-targets`
- [x] Run strict OpenSpec, documentation, packaging, NOTICE, and `git diff --check` checks
- [x] Review the complete diff and record macOS/Windows hand-testing limits
- [ ] Ask the user before committing, pushing, or opening a pull request
