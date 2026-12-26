# Dependencies — Open Source Libraries

All dependencies must be open-source and license-compatible with the project's
license (**Apache-2.0**). Their licenses must also allow photographs and other
works created, edited, or exported with Lumenark to be used and sold
**commercially**. This output-use requirement is separate from the rights to
sell or redistribute the software itself. C/C++ libraries are acceptable behind
safe Rust wrappers but are flagged below.

> **Note:** The "License" column shows each crate's own license, not the
> project license. All listed crates are compatible with Apache-2.0 distribution.

## UI & Windowing

| Need | Crate | License | Notes |
|---|---|---|---|
| UI framework | `egui` / `eframe` | MIT OR Apache-2.0 | **CONFIRMED** — see `ui-framework-decision.md` |
| Dockable panels | `egui_dock` (`serde`) | MIT | Panel layout system. The feature stores the layout |
| Windows with a high dynamic range | `egui-wgpu` with changes, in `vendor/egui-wgpu/` | MIT OR Apache-2.0 | A copy, because `egui` only has windows with 8 bits (ADR-037). Update it together with `egui` |
| Dynamic range of screens on Wayland | `wayland-client`, `wayland-protocols` | MIT | Already used by `winit`. Pure Rust |
| Native file dialogs | `rfd` | MIT | Async, cross-platform |

## Image Processing & Rendering

| Need | Crate | License | Notes |
|---|---|---|---|
| GPU compute / rendering | `wgpu` | MIT OR Apache-2.0 | Core of the image pipeline. Backends: Vulkan (NVIDIA/AMD/Intel/Linux), Metal (Apple Silicon/macOS), DirectX 12 (Windows), OpenGL ES (fallback). See `openspec/specs/gpu-compute/spec.md` |
| Shader parameters | `bytemuck` | Zlib OR Apache-2.0 OR MIT | Typed data to GPU buffers |
| Waiting for GPU setup | `pollster` | Apache-2.0 OR MIT | Runs `wgpu` async calls without a runtime |
| Image types & basic ops | `image` | MIT OR Apache-2.0 | Decode/encode JPEG, PNG, TIFF, AVIF, etc. WebP is not included; it uses the system libraries below (ADR-048) |
| AVIF encoding (via `image`) | `ravif` + `rav1e` + `avif-serialize` | BSD-3-Clause / BSD-2-Clause / BSD-3-Clause | Pure-Rust AVIF encoder. Pulled in by the `avif` feature of `image`. 8-bit encode only. Lumenark adds the ICC profile, and uses `rav1e` with `avif-serialize` (BSD-3-Clause) directly for 10 bits and HDR (ADR-037) |
| 16-bit floating point | `half` | MIT OR Apache-2.0 | Pixels of photos (ADR-018). Also used by `wgpu` |
| RAW decoding | `flashraw` (`jpegxl`, `rayon`, `simd`) | MIT OR Apache-2.0 | Decodes and develops RAW files. Pure Rust (ADR-016). `jpegxl` adds `jxl-oxide` (MIT OR Apache-2.0) for newer Apple ProRAW files |
| AVIF decoding | libheif, loaded with `libloading` | LGPLv3 (libheif) ⚠️, ISC (`libloading`) | Not linked and not shipped. Users install it, with an AV1 decoder (ADR-048). Replaces the previous bundled `rav1d` decoder |
| HEIC decoding on Linux | libheif 1.13 or newer, loaded with `libloading` | LGPLv3 (libheif) ⚠️, ISC (`libloading`) | Not linked and not shipped. Users install it, with a decoder for HEVC (ADR-048) |
| HEIC decoding on macOS and Windows | `objc2-image-io`, `objc2-core-foundation`; `windows` | Zlib OR Apache-2.0 OR MIT; MIT OR Apache-2.0 | Decoders of the system: ImageIO, and the Windows Imaging Component. Same versions as in `wgpu` |
| ICC profiles | `moxcms` | BSD-3-Clause OR Apache-2.0 | Color management in pure Rust (ADR-019). Also used by `image` |
| TIFF export | `tiff` (no features) | MIT | `image` cannot write EXIF data to TIFF files |
| CMYK JPEG export | `jpeg-encoder` | (MIT OR Apache-2.0) AND IJG | `image` cannot write CMYK. Pure Rust. This software is based in part on the work of the Independent JPEG Group, see `NOTICE` |
| WebP opening and export | libwebp + libwebpmux, loaded with `libloading` | BSD-3-Clause, ISC (`libloading`) | Not linked and not shipped. Users install them (ADR-048). Export stays lossless, with ICC, EXIF, and XMP metadata |
| JPEG XL opening | libjxl, loaded with `libloading`; headers and metadata with `jxl-oxide` | BSD-3-Clause (libjxl), MIT OR Apache-2.0 (`jxl-oxide`), ISC (`libloading`) | Not linked and not shipped. Users install libjxl (ADR-048). `jxl-oxide` reads headers and metadata only, never pixels. Apple ProRAW keeps its own JPEG XL path inside `flashraw` |
| Lens database | Data of Lensfun in `assets/lensfun/` | CC BY-SA 3.0 | Distortion, color fringes, vignetting. The library (LGPL) is not used (ADR-021) |
| Reading the lens database, and compressing files in backups (`flate2`) | `roxmltree`, `flate2` | MIT OR Apache-2.0 | XML and gzip, pure Rust. Already used by other dependencies |
| Font rasterization (watermarks) | `ab_glyph` | Apache-2.0 | Pure-Rust glyph rasterization for text watermarks on export |
| Watermark font | Roboto Regular in `assets/fonts/` | Apache-2.0 | Bundled via `include_bytes!` so rendering is identical on every platform. (c) Google; see `assets/fonts/LICENSE-Roboto.txt` |

## Data & Storage

| Need | Crate | License | Notes |
|---|---|---|---|
| Catalog database | `rusqlite` (bundled) | MIT | SQLite — self-contained catalog file |
| Serialization | `serde` + `serde_json` | MIT OR Apache-2.0 | Edit graphs, settings, presets |
| XMP sidecars | `roxmltree` + custom | MIT OR Apache-2.0 | Finds properties. Only their text is replaced, so content of other applications stays |
| EXIF | `kamadak-exif` | BSD-2-Clause | Reads the capture time. Pure Rust |
| Content hashing | `blake3` | MIT OR Apache-2.0 | Fast file fingerprinting for duplicate detection and exact model-download verification |
| Temporary model path types | `tempfile` | MIT OR Apache-2.0 | Cleanup-disabled `NamedTempFile`/`TempPath` for health-check paths and diagnostics; staging chmod, creation, and persistence use descriptor-relative operations |
| Descriptor-relative staging (Unix) | `rustix` 1.1.7 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | Safe `openat`/`fchmod`/`fstat`/`statat`, `renameat_with(NOREPLACE)`, and `unlinkat` wrappers for staging creation, persistence, temporary removal, and identity-checked directory cleanup; remaining pathname races are documented in the active change; no new unsafe code |
| OS trash/recycle bin | `trash` 5.4.2 | MIT | Moves files to the Linux/macOS/Windows trash behind the replaceable service `TrashMover` trait; never a permanent-delete fallback. Source: https://github.com/Byron/trash-rs and https://crates.io/crates/trash/5.4.2. Upstream is marked **unmaintained**; isolate and review/replace before release. MIT permits commercial use of user works and software redistribution, with no copyleft or output restriction |

## Plugins

| Need | Crate | License | Notes |
|---|---|---|---|
| Running plugins | `wasmtime` 51 | Apache-2.0 WITH LLVM-exception | Sandbox for WebAssembly (ADR-031). Only the features for compiling and running, without WASI. Version 52 needs Rust 1.98 |
| WebAssembly as text (tests only) | `wat` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | Dev-dependency |

## Camera & Import

| Need | Crate | License | Notes |
|---|---|---|---|
| Import from USB cameras and phones | `mtp-rs` | MIT OR Apache-2.0 | MTP and PTP in pure Rust (ADR-017). The feature `virtual-device` simulates a camera in tests |
| Waiting for camera requests | `pollster` | Apache-2.0 OR MIT | See above. Imports run on a thread of their own |
| Playing videos | `open` | MIT | Starts the default program of the system for a video (ADR-041) |
| Tethered capture | libgphoto2 2.5, loaded with `libloading` | LGPLv2.1 (libgphoto2) ⚠️, ISC (`libloading`) | Not linked and not shipped. Users install it. Not on Windows (ADR-030) |
| Freeing memory of libgphoto2 | `libc` | MIT OR Apache-2.0 | Not on Windows. Already used by other dependencies |
| Colors of screens on Windows | `windows-sys` | MIT OR Apache-2.0 | ADR-034, ADR-035. Already used by other dependencies |
| Colors of screens on X11 | `x11rb` | MIT OR Apache-2.0 | ADR-035. Already used by `winit` |
| Pens of drawing tablets on Wayland | `wayland-client`, `wayland-protocols`, `smithay-client-toolkit`, `raw-window-handle`, `rustix`; `wayland-server` (tests only) | MIT, Apache-2.0, Zlib | ADR-043. All already used by `winit`. `wayland-server` (MIT) is used in tests only |
| Display P3 on macOS | `objc2`, `objc2-app-kit`, `objc2-core-graphics`, `objc2-foundation`, `objc2-quartz-core` | MIT, or Zlib OR Apache-2.0 OR MIT | ADR-035. Already used by `wgpu` and others |
| Async runtime | `tokio` | MIT | All async I/O |

## AI Integration

| Need | Crate | License | Notes |
|---|---|---|---|
| Local ONNX inference | `tract-onnx` 0.23.12 | MIT OR Apache-2.0 | Pure-Rust ONNX runtime. Source: https://github.com/sonos/tract. License does not restrict commercial use of user output |
| GPU backend for tract | `tract-wgpu` 0.23.12 | MIT OR Apache-2.0 | Alpha wgpu 31 backend for Vulkan/Metal/DX12, independent of the app's wgpu 30 renderer. Source: https://github.com/sonos/tract. License does not restrict commercial use of user output |
| Models that find people | MediaPipe BlazeFace (Full Range), Face Mesh V2, and Multiclass Segmentation in `assets/people/` | Apache-2.0 | 11.7 MB, built into the app (ADR-045). By Google, converted to ONNX. Sources, model cards, and hashes: `assets/people/README.md`. The license does not restrict commercial use of user output |
| ONNX test fixtures (dev only) | `prost` 0.14 | Apache-2.0 | Generates tiny identity and ×2 ONNX models in tests; no model weights. Source: https://github.com/tokio-rs/prost. License does not restrict commercial use of user output |
| HTTP client (hosted APIs and explicit model downloads) | `reqwest` | MIT OR Apache-2.0 | Mistral, Anthropic, OpenAI-compatible, Ollama (localhost), and curated user-initiated model downloads. rustls-tls, no OpenSSL; chunked `Response::chunk` without the optional `stream` feature |
| Base64 encoding | `base64` | MIT OR Apache-2.0 | Image encoding for vision model requests; MCP image/resource usage is listed below |
| Async trait macros | `async-trait` | MIT OR Apache-2.0 | Provider trait objects |
| Cancellation tokens | `tokio-util` | MIT | CancellationToken for AI operation cancellation |

## MCP Server

| Need | Crate | License | Notes |
|---|---|---|---|
| MCP SDK | `rmcp` | MIT OR Apache-2.0 | Official Rust MCP SDK (modelcontextprotocol/rust-sdk) |
| Transport | built into `rmcp` | — | SDK supports stdio + Streamable HTTP; Phases 2–3 use stdio only, with Lumenark input normalization and exact render-response frame budgets |
| Exact render-number input | `tokio-util` `codec`/`io` + project-owned JSON span lexer | MIT (tokio-util); Apache-2.0 (lexer) | Preserves original numeric lexemes with nested metadata support; neither `raw_value` nor `arbitrary_precision` is enabled |
| Schema generation | `schemars` | MIT | JSON Schema for tool definitions |
| Native image and blob resources | `base64` | MIT OR Apache-2.0 | Standard base64 for rendered MCP image blocks and thumbnail blobs; encoded length is checked before allocation |
| Interprocess writer ownership | `fs2` | MIT OR Apache-2.0 | Cross-platform advisory identity/path locks held for the headless server lifetime; coordinates catalog, settings, and preset files between MCP processes |
| Atomic settings replacement | `tempfile` | MIT OR Apache-2.0 | Temporary sibling, file sync, and atomic persistence of headless settings |

## Release Tooling

| Need | Tool | License | Notes |
|---|---|---|---|
| Third-party license inventory | `cargo-about` 0.9.3 | MIT OR Apache-2.0 | Pinned build/CI tool; not bundled in the application. Install with `cargo install cargo-about --version 0.9.3 --locked --features cli` |
| NOTICE generation and package checks | Python 3.11+ | PSF-2.0 | Build/release tooling only; uses the standard library, including `tomllib` |

## Logging, Errors & Utilities

| Need | Crate | License | Notes |
|---|---|---|---|
| Logging | `tracing` + `tracing-subscriber` | MIT | Structured, async-aware logging |
| Error handling (lib) | `thiserror` | MIT OR Apache-2.0 | Typed errors in libraries |
| Directories | `directories` | MIT OR Apache-2.0 | Platform-correct config/cache paths |
| OS account display name | `whoami` 2.1.3 | Apache-2.0 OR BSL-1.0 OR MIT | std-only default for the local Collaboration name, trying username then real name. Source: https://github.com/ardaku/whoami. Permissive software redistribution terms; no restriction on commercial use of user output |
| UUID | `uuid` | MIT OR Apache-2.0 | Image IDs, job IDs |
| Date/time | `chrono` | MIT OR Apache-2.0 | EXIF dates, catalog timestamps |
| Same file under another path | `same-file` | Unlicense OR MIT | Export protection, model-download identity checks, and MCP lock identities: detects links, hard-link aliases, and replacements on all platforms without unsafe code |
| Windows executable icon (build only) | `winresource` | MIT | Build dependency. Embeds `assets/icons/windows/lumenark.ico`; does nothing on other targets |
| Cancellation | `tokio-util` | MIT | CancellationToken for async ops |

## Reviewed for planned features

The code does not use these. Their licenses fit, so a change that needs one can choose it. Move its row to a table above
when it is added.

| Need | Crate | License | Notes |
|---|---|---|---|
| Extra widgets | `egui_extras` | MIT OR Apache-2.0 | Tables, spinners, date picker |
| Local inference (pure Rust) | `candle` | MIT OR Apache-2.0 | Hugging Face's Rust ML framework. `tract` runs local models today |
| ONNX Runtime | `ort` | MIT (bindings) | Broader model zoo, C++ runtime ⚠️. `tract` runs local models today |
| OS keychain | `keyring` | MIT OR Apache-2.0 | API keys of hosted AI providers |
| CLI parsing | `clap` | MIT OR Apache-2.0 | For `lumenark-cli` |

## Licensing Notes

How licenses and attributions get into every download is described in [`licensing.md`](licensing.md).

Items marked **⚠️** require license review before inclusion:

- **RAW decoders:** LibRaw, `rawloader`, `rawler`, and `quickraw` are under the LGPL.
  An earlier version of this file listed `rawloader` as MIT/Apache-2.0, which was wrong.
  They are not used (ADR-016).
- **libgphoto2**: LGPLv2.1. Loaded while the app runs if the user has installed it, and
  not part of any download (ADR-030). Used only for tethered capture. Importing uses
  `mtp-rs`.
- **libheif**: LGPLv3. Loaded while the app runs if the user has installed it, and not part of
  any download (ADR-048). Used for HEIC photos on Linux and for AVIF photos.
- **libwebp / libwebpmux / libjxl**: BSD-3-Clause. Loaded while the app runs if the user has
  installed them, and not part of any download (ADR-048). Used for WebP and standalone JPEG XL
  photos. If they are missing, the app shows installation guidance instead of the photo.
- **HEVC**: The format inside HEIC files is covered by patents, whatever the license of a decoder.
  The app contains no decoder for it, and none may be added (ADR-040).
- **lcms2**: MIT licensed — fully compatible with Apache-2.0.
- **lensfun**: The library is under the LGPLv3 and not used. The database is under
  CC BY-SA 3.0. It is a separate work in `assets/lensfun/` with its license and a notice,
  so the license does not extend to the code (ADR-021). User-imported XML profiles are
  separate user data, not bundled or automatically downloaded components; their terms
  remain with their providers, and users must ensure that their intended use is allowed.
- **Slint**: GPLv3/commercial dual license — **incompatible** with Apache-2.0.
  Was evaluated and rejected during UI framework selection.

## Dependency Policy

1. Every third-party library and other component bundled or automatically
   downloaded by Lumenark (including AI model weights, fonts, and data assets)
   MUST allow works created, edited, or exported with it to be used and sold
   commercially. Licenses that prohibit or restrict commercial use of the
   resulting works are prohibited. This requirement concerns user output, not
   commercial redistribution of the software or component itself.
2. Prefer pure-Rust crates with Apache-2.0-compatible licenses
   (MIT, Apache-2.0, BSD-*, CC0, Zlib).
3. C/C++ dependencies must be behind a safe wrapper crate, dynamically linked,
   and documented here.
4. All direct dependencies and bundled components must be listed in this file with
   their license. The generated root `NOTICE` is the complete locked runtime
   inventory. License reviews for new components must also record the authoritative
   source, commercial-output permission, software distribution terms, and other
   distribution obligations.
5. New dependencies require a PR that updates this file and regenerates `NOTICE`.
6. Copyleft licenses (GPL, AGPL) are not accepted. LGPL is accepted only for
   dynamically-linked C libraries with no pure-Rust alternative. Other source or
   share-alike obligations, including MPL-2.0, require explicit review rather than
   being treated as permissive-only terms.
