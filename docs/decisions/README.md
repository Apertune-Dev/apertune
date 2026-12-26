# Architecture Decisions

These decisions (ADRs) are **binding**. To deviate from one, write a new one that replaces it.

You do not need to read them all. The rules below are enough for most work. Read the whole decision before you
change something that it covers, because it also has the reasons and what was tried before.

## Structure of the project

| ADR | Rule |
|---|---|
| [001](001-cargo-workspace-with-separated-crates.md) | One crate for each subsystem. `lumenark-core` has no I/O, and only `lumenark-app` has UI dependencies (changed by ADR-011) |
| [011](011-application-layer-in-lumenark-services.md) | Workflows live in `lumenark-services`. Frontends only contain presentation |
| [006](006-tokio-for-async-runtime.md) | `tokio` runs background work |
| [007](007-apache-2-0-license.md) | Apache-2.0, and only dependencies that fit to it |
| [003](003-egui-eframe-for-desktop-ui.md) | `egui` and `eframe` for the desktop app |
| [031](031-plugins-are-webassembly-without-access-to-the-computer.md) | Plugins are WebAssembly files without any access to the computer. Only `lumenark-plugin` knows `wasmtime` |

## Edits and rendering

| ADR | Rule |
|---|---|
| [004](004-wgpu-for-gpu-compute-and-rendering.md) | All image operations run on the GPU with `wgpu`, and on the CPU only without one |
| [005](005-non-destructive-edit-graph.md) | Edits are data in an edit graph. Files of photos are never changed (changed by ADR-027) |
| [018](018-16-bit-floating-point-and-the-look-of-raw-photos.md) | Linear light with 16-bit floating point. The look of RAW photos comes after all edits |
| [012](012-tonal-adjustments-in-linear-light.md) | Exposure, opacity, and Normal blending use linear light (changed by ADR-018) |
| [013](013-blend-modes-use-encoded-values.md) | All other blend modes use encoded values (changed by ADR-019) |
| [014](014-order-and-values-of-adjustments.md) | Fixed order of adjustments: white balance and exposure, tone, then color (changed by ADR-019) |
| [020](020-crop-layers-with-all-adjustments-and-subjects-without-ai.md) | The crop applies to the result, and masks keep their position on the photo. Every layer has all adjustments |
| [022](022-sharpening-and-noise-reduction-in-every-layer.md) | In every layer, noise reduction comes first and sharpening last. Lengths are in pixels of the photo |
| [023](023-color-mixer-and-color-grading.md) | Order: tone, color mixer, saturation, grading. Hues are those of Oklab |
| [024](024-repairs-of-the-photo-below-all-layers.md) | Repairs are patches in the photo, below the lens correction and all layers |
| [025](025-perspective-as-a-turn-of-the-camera.md) | Perspective is a turn of the camera, saved with the crop |
| [026](026-black-and-white-vignette-and-grain-as-adjustments.md) | Black and white uses the color mixer. Vignette and grain are adjustments, and come last |
| [021](021-lens-correction-with-the-data-of-lensfun-but-not-its-library.md) | Data of Lensfun, but not its library. The lens is corrected before all other edits, in one step with the crop (changed by ADR-038, ADR-042) |
| [042](042-lens-correction-from-the-photo-itself.md) | Corrections stored in a photo use the same formulas as lens profiles |
| [038](038-move-masks-when-the-lens-correction-changes.md) | Masks move along if the lens correction changes |
| [044](044-strokes-store-what-pressure-did.md) | Strokes store the size and strength that pressure caused, not the pressure |

## Color and dynamic range

| ADR | Rule |
|---|---|
| [019](019-color-management-and-light-above-white.md) | Linear sRGB without limits, and Rec. 2020 for tone and blend modes. Profiles are applied when opening, exporting, and displaying (changed by ADR-034) |
| [032](032-camera-profiles-before-and-looks-after-all-edits.md) | Camera profiles come before the edits with one part and after them with the other. Looks come last |
| [033](033-starting-values-and-hot-pixels-of-raw-photos.md) | RAW photos start with sharpening and noise reduction that can be changed. Hot pixels are removed while decoding |
| [034](034-srgb-while-the-system-converts-colors.md) | The app uses sRGB while the system converts colors for the screen (changed by ADR-035) |
| [035](035-colors-of-each-screen-from-the-system.md) | Every window uses the profile that the system has for its screen (changed by ADR-037) |
| [037](037-high-dynamic-range-with-a-changed-copy-of-egui-wgpu.md) | HDR only changes the last step. `vendor/egui-wgpu` is a copy with small changes |
| [039](039-apply-the-gain-map-of-a-photo-after-all-edits.md) | The gain map of a photo is applied after all edits, only for HDR |

## Files, import, and cameras

| ADR | Rule |
|---|---|
| [016](016-flashraw-as-raw-decoder.md) | `flashraw` decodes RAW files. Only `raw.rs` knows it |
| [008](008-rawloader-as-primary-raw-decoder.md) | ~~`rawloader` for RAW files~~. Replaced by ADR-016 |
| [040](040-heic-with-the-decoder-of-the-system-avif-with-our-own.md) | ~~HEIC is decoded by the system, AVIF by the app. No decoder for HEVC may be added~~. Replaced by ADR-048 |
| [048](048-system-providers-for-additional-image-codecs.md) | Additional formats use installed providers. Baseline formats and `flashraw` stay built in; AVIF export has a compatibility fallback |
| [017](017-mtp-rs-for-import-by-usb.md) | `mtp-rs` imports from USB cameras. Only `usb_camera.rs` knows it |
| [028](028-the-jpeg-of-a-raw-photo-is-a-companion-file.md) | The JPEG of a RAW photo has no entry of its own in the catalog |
| [029](029-look-into-watched-folders-regularly.md) | Watched folders are listed every second, without notifications of the system |
| [030](030-load-libgphoto2-for-tethering-but-not-on-windows.md) | libgphoto2 for tethering is loaded when needed, and missing on Windows. Only `lumenark-tether` knows it |
| [041](041-videos-are-in-the-library-but-other-programs-play-them.md) | Videos are entries of the library. The app does not decode or play them |
| [043](043-pens-are-read-next-to-the-window-library.md) | `lumenark-pen` reads pens on Wayland, next to `winit` |

## Library and metadata

| ADR | Rule |
|---|---|
| [002](002-sqlite-via-rusqlite-for-catalog.md) | The catalog is one SQLite file, used with `rusqlite` |
| [015](015-files-on-disk-and-virtual-folders.md) | Folders in the app are virtual. Only the import puts files on disk (ADR-036 has the exception) |
| [036](036-explicit-os-trash-is-the-only-post-import-file-move.md) | Only the explicit, confirmed action for the trash of the system moves files after the import |
| [027](027-hybrid-metadata-the-catalog-wins-xmp-at-the-edges.md) | The catalog always wins. XMP is only read when importing or when the user asks for it, and written when exporting or if the user wants sidecars (changed by ADR-047) |
| [047](047-versioned-foreign-develop-mappings-are-explicit-and-catalog-safe.md) | Develop settings of other applications are only applied through a versioned, documented mapping |
| [049](049-stable-revisioned-photo-comment-threads.md) | Comment threads use stable IDs, revisions, and tombstones; explicit XMP re-import merges deterministically and automatic writes fail closed |
| [046](046-similar-photos-are-found-by-the-signs-of-waves.md) | Similar photos are found with a hash of waves. It only suggests photos and never decides |

## AI and automation

| ADR | Rule |
|---|---|
| [010](010-ai-provider-trait-abstraction.md) | All AI features go through the `AiProvider` trait |
| [045](045-small-models-find-people-and-are-part-of-the-app.md) | Three small models that find people are part of the app. This needs no provider |
| [009](009-rmcp-for-mcp-server.md) | `rmcp` for the MCP server |

## New decisions

Add one if a choice binds later work: a library that is hard to replace, a file format, the order of calculations,
or a rule for the files of users. Ordinary design belongs to the `design.md` of a change.

1. Create `docs/decisions/<next number>-<short-name>.md` with the sections Context, Decision, Rationale, Alternatives
   Considered, and Consequences, and with a status and date
2. Add its rule to a table above
3. If it changes another decision, add that to the status there. Do not rewrite the old text
4. Update `docs/architecture.md` and the specs that it affects
