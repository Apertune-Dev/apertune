# ADR-040: HEIC with the Decoder of the System, AVIF with Our Own

**Status:** Superseded by ADR-048
**Date:** 2026-12

## Context
iPhones save HEIC photos by default, and Canon, Sony, and others offer them. HEIC and AVIF files have the
same structure (HEIF), but different compression: HEVC, which is covered by patents that need a paid
license in many countries, and AV1, which is free. Fedora leaves out HEVC for this reason.

## Decision
1. **The app contains no decoder for HEVC.** It uses the one of the system: ImageIO on macOS, the
   extensions of the Microsoft Store on Windows, and libheif on Linux, which is loaded when it is needed
   like libgphoto2 (ADR-030). Without a decoder, a message says what to install
2. **AVIF pictures are decoded with `rav1d`,** so they open everywhere
3. **Our own code reads the structure of the files:** size, rotation, metadata, colors, and gain maps.
   Decoders get a small file with only one picture, without rotation and colors
4. All of this is in the crate `lumenark-heif`
5. **Photos in HDR10 or HLG open like RAW photos:** light above white is kept, and can be recovered by
   making the photo darker. Gain maps work as in JPEG files (ADR-039)

## Rationale
- Systems differ in whether they turn photos, convert colors, or find gain maps. This way, a photo looks
  the same everywhere, and most code can be tested on any system
- Importing already fails without a decoder. Otherwise, users would find gray photos in the library later

## Alternatives Considered
- **A decoder for HEVC in Rust:** Several exist, but shipping one needs a patent license, no matter which
  license its code has
- **`libheif-rs`:** Links the library, so the app could not start without it
- **libheif for AVIF as well:** Users would have to install it for a format without patents
- **`avif-decode`:** Needs a newer Rust than the build machines have, and does not read gain maps
- **The assembler code of `rav1d`:** Twice as fast, but needs `nasm` for building. A photo with 24
  megapixels takes less than a second without it

## Consequences
- HEIC photos do not open on Fedora without RPM Fusion
- `lumenark-heif` contains `unsafe` code for four interfaces. Every block says why it is correct
- Only the part for Linux can be tested automatically everywhere. The runner for macOS tests ImageIO
