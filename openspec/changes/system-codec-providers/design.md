# Design: System Codec Providers

## Provider matrix

| Format | Opening | Exporting |
|---|---|---|
| JPEG, PNG, TIFF | Built in, as today | Built in, as today |
| Camera RAW, including ProRAW | `flashraw`, unchanged, including its internal JPEG XL decoder | Original-copy behavior unchanged |
| HEIC/HEIF | Existing system provider: libheif on Linux, ImageIO on macOS, WIC/extensions on Windows | Not offered |
| AVIF | Dynamically loaded libheif with an AV1 decoder; Lumenark retains HEIF container, metadata, orientation, color, and gain-map handling | Capable libheif encoder first; existing bundled encoder for compatibility cases |
| WebP | Dynamically loaded libwebp; Lumenark reads RIFF metadata chunks | Dynamically loaded libwebp and libwebpmux; current lossless behavior and metadata retained |
| Standalone JPEG XL (`.jxl`) | Dynamically loaded libjxl for pixels; `jxl-oxide` reads only header/metadata | Not offered in this change |
| Video | External system player, unchanged | Not offered |

The provider library is loaded on demand and is not a build-time or startup
dependency. Candidate library names cover the supported desktop platforms.
Failure to load a library, a required symbol, or the required compression
plugin produces a typed missing-codec error with installation guidance.

## Registry and lifetime

`lumenark-core` gains domain types for codec operation, provider availability,
and missing-codec details. `lumenark-image` owns detection and routing;
frontends do not call `lumenark-heif` or dynamic libraries directly.

The registry returns one row per supported format with independent opening and
exporting status: built in, available system provider, compatibility fallback,
not offered, or missing. Provider name/version and a recovery hint are included
when available. Detection is cached behind an `Arc` snapshot. **Rescan** builds
a new snapshot so newly installed providers can be used without stale results;
old snapshots remain alive until active decodes finish. Thumbnail invalidation
follows a successful rescan.

A small loader/probe trait allows tests to simulate installed, missing, and
incompatible providers without changing the host machine. Real dynamic-library
tests are separate and can be required with an environment variable in CI or
on a development machine.

## HEIF and AVIF

The existing `lumenark-heif` container parser remains authoritative for item
structure, EXIF/XMP/ICC, orientation, crop, color codes, alpha, grids, and gain
maps. `single_picture` is generalized to emit the original `ftyp` and the
appropriate `hvcC` or `av1C` configuration so libheif decodes only pixels.

- HEIC routing remains as it is today.
- AV1 items and tiles route through libheif on all desktop platforms. The
  bundled `rav1d` decoder and its plane-conversion path are removed.
- `photo_info` checks the decoder for the actual compression kind before an
  import is accepted. Missing AVIF and HEIC decoders therefore both produce a
  clear import failure rather than a catalog entry with no pixels.
- Standard AVIF export may use libheif's interleaved RGB/RGBA input, AV1
  encoder selection, quality control, and writer callback. Lumenark then applies
  its existing EXIF/ICC/XMP container writing so metadata behavior stays in one
  place.
- If libheif cannot preserve a requested operation, encoding falls back to the
  existing `image`/ravif path for 8-bit output and the direct rav1e +
  avif-serialize path for 10-bit HDR10. Fallback is explicit in registry status
  and logs; it never silently drops metadata, alpha, color, or HDR information.

## WebP

A small RIFF reader extracts dimensions, ICC, EXIF, XMP, and orientation without
confusing metadata absence with codec absence. Pixel decoding requires
libwebp. Import checks that provider before accepting the file.

Encoding uses libwebp's lossless RGBA entry point, preserving current output
behavior, and libwebpmux to assemble ICCP, EXIF, and XMP chunks. The mux ABI
version is negotiated at runtime rather than hard-coded to one libwebp release.
Encoded buffers are released with the matching library allocator. If either
required library is unavailable, WebP export is disabled with guidance; there
is no bundled WebP fallback in this change.

## Standalone JPEG XL

`jxl-oxide` parses the codestream/container header, orientation, original ICC,
EXIF, and XML boxes. It does not render pixels and is not a fallback decoder.
libjxl decodes pixels with orientation retained so the existing orientation
code applies it exactly once. The ICC profile of the actual libjxl output is
read with the decoder's data-target color API; if that profile cannot be
determined, the file fails rather than being interpreted with the wrong colors.

Only the first still image is opened. Animation, JPEG reconstruction, spot
colors, CMYK, and export are rejected explicitly rather than partially
presented as supported. ProRAW remains entirely inside `flashraw` and does not
use this standalone path.

## Errors and UI

`ImageError::MissingCodec` carries format, operation, provider, path, and a
human-readable recovery hint. `HeifError::MissingDecoder` is translated at the
image boundary. Services preserve the type; UI code never string-matches error
messages.

Library, filmstrip, export-queue, and import-preview state distinguishes
`MissingCodec` from other failures. A shared painter draws a codec/puzzle icon
and format label; hover text contains the recovery hint. Any older texture is
cleared when the new state is missing-codec. Other failures keep the existing
"No preview" treatment, and missing files keep their existing badge.

New imports still fail safely when required pixels cannot be decoded. The
import report contains the same installation guidance. Develop keeps the
previously open photo and shows the error, preserving its responsive-opening
contract. Export format choices query encode availability; saved presets that
select an unavailable encoder fail before writing a destination file.

## Settings Codecs page

The page contains a scrollable table with Format, Opening, Exporting, Provider,
and Status/guidance columns or an equivalent responsive row layout. It includes
built-in rows so users can see the whole supported set, a note that ProRAW uses
`flashraw` independently of standalone JPEG XL, and a **Rescan** button. It does
not persist provider state in settings profiles.

## Tests

- Pure registry tests: every format has independent open/export status;
  built-ins never become missing; fallback and not-offered states are distinct.
- Injected loader tests: installed, absent, old/incompatible, and plugin-missing
  providers; rescan replaces stale status; no `unwrap()` in runtime code.
- HEIF tests: AV1 single-picture construction retains brands, configuration,
  grid references, crop, metadata, and gain-map references. Real AVIF round
  trips cover 8-bit, alpha, ICC/XMP/EXIF, 10-bit HDR10, and fallback selection.
- WebP tests: RIFF metadata round trip, lossless pixels, missing libwebp versus
  missing libwebpmux, and no destination replacement on failure.
- JPEG XL tests: generated still-image fixture, dimensions/orientation/ICC and
  metadata, unsupported animation, and missing libjxl. Fixtures generated for
  this project carry no third-party image licensing requirements.
- UI tests: missing-codec state clears old textures and selects the dedicated
  icon; other errors and missing files are unchanged; export availability is
  enforced again at execution time.
- Required checks: focused codec tests, `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace --all-targets`, strict OpenSpec validation,
  `scripts/check_docs.py`, packaging tests, and NOTICE freshness.
