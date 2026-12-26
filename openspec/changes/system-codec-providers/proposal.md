# Proposal: System Codec Providers

**Status: approved**

## Summary

Make additional image formats use codec providers installed on the user's
computer, report those providers in Settings, and show a dedicated icon when a
required codec is unavailable. Keep the built-in baseline formats and the
complete `flashraw` RAW/ProRAW path unchanged.

## Why

HEIC already uses a system decoder, but AVIF and WebP currently use bundled
codecs and standalone JPEG XL cannot be opened. Users cannot see which codecs
are available, and a missing provider is indistinguishable from a damaged file
or a missing photo. This change makes provider availability explicit and gives
users a useful recovery path.

AV1 is open-source and royalty-free. AVIF will nevertheless prefer libheif as
requested, while retaining the existing encoder only where needed to preserve
current export capabilities.

## What Changes

1. **Provider routing** — HEIC keeps its existing system providers. AVIF pixels
   use dynamically loaded libheif. WebP pixels use libwebp, with libwebpmux for
   metadata-bearing exports. Standalone JPEG XL pixels use libjxl.
2. **Unchanged foundation** — JPEG, PNG, and TIFF remain built in. `flashraw`
   and its internal JPEG XL support for Apple ProRAW remain unchanged.
   `jxl-oxide` is used only to read standalone JPEG XL headers and metadata,
   never as a fallback pixel decoder.
3. **AVIF compatibility** — a capable libheif encoder is preferred for AVIF
   export. The existing rav1e/ravif/avif-serialize path remains as a fallback
   for operations it cannot preserve, including the current 10-bit HDR10 path.
4. **Typed availability** — a codec registry reports opening and exporting
   separately, with provider name, installed state, and recovery guidance.
   Missing-codec errors remain typed through services to the UI.
5. **Clear UI** — affected thumbnails and import previews show a missing-codec
   icon instead of a photo or generic failure placeholder. Develop keeps the
   previous photo open and shows the error. Unavailable export encoders are
   disabled and explained.
6. **Settings and documentation** — a Codecs page lists every supported image
   format and its opening/exporting providers. README and format documentation
   explain that additional-format support depends on installed codecs.

## Impact

- **Specs:** modifies image-import and export requirements; adds codec
  inventory and missing-codec UI requirements.
- **Architecture:** supersedes ADR-040 with ADR-048. No new crate and no catalog
  migration. Dynamic library calls stay inside documented FFI wrappers.
- **Dependencies:** removes the bundled `rav1d` and `image-webp` paths and the
  `webp` feature of `image`. Retains rav1e/ravif/avif-serialize for the approved
  AVIF encode fallback. Adds direct use of the already-locked `jxl-oxide` for
  metadata and `libloading` in `lumenark-image`. System libheif, libwebp,
  libwebpmux, and libjxl are loaded on demand, not linked or shipped.
- **Compatibility:** existing AVIF export capabilities, metadata, orientation,
  color, HDR, and gain-map reading must not regress. Original files are never
  modified. New imports that lack a required decoder still fail with a clear
  report rather than silently entering the catalog.
- **Verification:** provider-present and provider-missing tests use injected
  probes; real-library tests are explicit on each development machine. Full
  workspace checks, strict OpenSpec validation, documentation checks, and
  NOTICE regeneration/checks are required.
- **Platform testing:** Linux can be exercised here. macOS and Windows builds
  and real-provider behavior still require hand testing on those systems.

## Out of Scope

- Replacing or changing `flashraw`, RAW decoding, or ProRAW decoding.
- Making JPEG, PNG, or TIFF depend on system codecs.
- JPEG XL export, animated images, video decoding, or a new WebP quality/mode
  settings model.
- Silently importing photos whose pixels cannot be decoded.
