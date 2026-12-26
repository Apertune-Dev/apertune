# ADR-048: System Providers for Additional Image Codecs

**Status:** Accepted; supersedes ADR-040
**Date:** 2026-12-26

## Context

HEIC already uses system decoders, but AVIF and WebP use bundled codecs and
standalone JPEG XL cannot be opened. Users cannot inspect provider availability,
and a missing codec looks like a damaged photo. The approved scope keeps
JPEG/PNG/TIFF and the complete `flashraw` RAW/ProRAW path built in, while making
additional formats depend on installed providers. AV1 is open-source and
royalty-free. AVIF export must retain its existing metadata, color, alpha, and
10-bit HDR10 behavior.

## Decision

1. **Baseline formats and RAW stay built in.** JPEG, PNG, and TIFF use the
   existing built-in codecs. `flashraw` is unchanged, including its internal
   JPEG XL support for Apple ProRAW.
2. **HEIC keeps its existing system providers.** AVIF pixels use dynamically
   loaded libheif with an AV1 decoder on Linux, macOS, and Windows. Lumenark's
   HEIF parser remains responsible for structure, metadata, orientation, color,
   alpha, grids, and gain maps. The bundled `rav1d` decoder is removed.
3. **WebP uses libwebp**, with libwebpmux for metadata-bearing exports. Both are
   loaded on demand. The bundled `image-webp` path is removed.
4. **Standalone JPEG XL uses libjxl for pixels.** `jxl-oxide` reads only header
   and metadata; it is not a fallback pixel decoder. JPEG XL export is not added.
5. **Availability is explicit.** A registry reports opening and exporting
   separately. Typed missing-codec errors reach a dedicated preview icon and a
   Settings Codecs page with provider details, guidance, and Rescan.
6. **AVIF export prefers a capable libheif encoder.** The existing
   rav1e/ravif/avif-serialize implementation remains only as a compatibility
   fallback for operations the installed provider cannot preserve, including the
   current 10-bit HDR10 path. Fallback must not silently drop required output
   capabilities.
7. **Original files remain unchanged.** New imports that lack a required decoder
   fail with installation guidance rather than entering the catalog as decoded
   photos.

## Rationale

- On-demand loading keeps the application buildable and startable without every
  additional codec, while allowing users to install the providers their work needs.
- Keeping container and metadata handling in Lumenark avoids provider-specific
  changes to orientation, color, HDR, and gain-map behavior.
- Separate opening and exporting status reflects that decoders and encoders are
  often packaged independently.
- A narrow AVIF compatibility fallback prevents a provider change from
  regressing existing export capabilities.

## Alternatives Considered

- **`libheif-rs` or other link-time bindings:** the application would fail to
  build or start without the native library. Dynamic loading preserves the
  existing optional-provider model.
- **Only operating-system framework APIs:** provider behavior and metadata
  support vary too much by OS version. Dynamically loaded libraries provide a
  consistent additional-format path on all three desktop platforms.
- **Bundled fallback for every additional format:** rejected by the approved
  scope; only AVIF export retains a compatibility fallback.
- **Using `jxl-oxide` as the standalone JPEG XL decoder:** rejected for pixels;
  its use is limited to header and metadata parsing.
- **Replacing `flashraw`:** rejected. It is critical to RAW and ProRAW support.

## Consequences

- Users must install libheif with AV1 for AVIF opening, libwebp for WebP,
  libwebpmux for WebP export, and libjxl for standalone JPEG XL. Documentation
  gives platform-specific guidance and the Settings page reports actual status.
- `lumenark-heif` and the image codec wrappers contain documented `unsafe` FFI
  code. Libraries and encoded buffers must be released by the matching provider.
- Provider-present and provider-missing behavior is tested with injected probes;
  real-library tests depend on the host. macOS and Windows require hand testing.
- Locked dependency changes require regenerated NOTICE and dependency review.
- ADR-040 is superseded; its historical text remains unchanged except for its
  status marker.
