# Status and Roadmap

**This is the only file that records project status.** Other documents link here
instead of repeating it. Update it when a milestone starts or finishes.

## Current status

Milestones 1 to 3 are done. Milestones 4 to 8 and the first known gaps after them are
implemented, but nobody has
checked them by hand with a graphics card, on Windows, or on macOS. A review found
that parts of milestones 4 to 6 did not work. Those are fixed in
[fix-review-findings](../openspec/changes/archive/2026-12-22-fix-review-findings/).

The desktop app can organize RAW, JPEG, and PNG photos, edit them, and export them as
JPEG, PNG, TIFF, WebP, or AVIF (8-bit, or 10-bit with HDR) with their metadata, with 16 bits per channel from start to end.
DNG export copies the original RAW file. Mass export from the Library supports presets
(Instagram, Web, Print, Email, DNG Archive) with resize and overwrite policies:

- **Import:** see the photos of a folder, memory card, or USB camera before importing them, select
  some, hide those that are in the library, and put them into a new folder. Or watch a folder,
  and see each new photo large as soon as it appears there
- **Library:** thumbnails, virtual
  folders, smart folders, keywords, ratings, color labels, flags, a filter, a loupe
  view (L key) for culling, and a compare view (C key) with synchronized zoom.
  Catalog-only removal stays undoable; a separate warning-confirmed action moves
  originals, XMP sidecars, and RAW+JPEG companions to the OS trash, protects shared
  files, and reports partial failures
- **Adjustments:** white balance, light, curves, color, color mixer, and color grading with
  wheels, for the whole photo or separately in every layer
- **Black and white:** brightness of each color, with presets like colored filters
- **Looks:** 29 styles like film, cinema, and black and white, with previews of the own photo and an amount.
  Color tables (`.cube`) can be imported
- **Camera profiles:** more or less contrast for RAW photos, and imported profiles (`.dcp`), also for all new
  photos of a camera
- **Effects:** vignette that follows the crop, and film grain, for the whole photo or in layers
- **Crop:** aspect ratios, straighten, turn, and flip. Correct perspective by hand, by lines that
  are found, or by lines drawn on the photo
- **Detail:** sharpening and noise reduction, for the whole photo or in layers. New RAW photos start with
  values for their ISO value, and hot pixels are removed automatically
- **Repair:** remove dust, blemishes, and thin lines by healing or cloning. Find dust
  automatically, and copy repairs to other photos
- **Lens:** correct distortion, color fringes, and dark corners with a profile or by hand, and remove purple
  and green fringes at bright edges
- **Layers:** groups, opacity, blend modes, undo and redo, thumbnails. Layer templates can be imported and exported as versioned `.lumtemplate` files, with validation and automatic conflict renaming
- **Masks:** gradients, brush, brightness range, color range, and subject by color, edited on the photo
- **Filmstrip:** go through the photos of the library while editing
- **Catalog:** edits are saved automatically, with virtual copies. Backups when closing or by hand, with settings, presets, looks, camera and lens profiles, ICC files, and plugins, and restoring them
- **Metadata editing:** title, caption, creator, copyright, location, and capture time of one or many photos.
  Creator and copyright can be filled in when importing, and new photos can get a preset and keywords
- **Photo comments:** authored discussion threads of one variant in the Library, with add, edit, and
  confirmed delete, a local Collaboration name, catalog and versioned-XMP merging, fail-closed sidecar
  writes, and active-comment export choices. See the [comment guide](photo-comments.md)
- **XMP metadata:** read ratings, labels, keywords, titles, captions, creators, copyright, and
  locations of other applications from sidecars and photos, include them in exports by choice, and
  write them back for selected photos, or after every change if turned on in the settings
- **Export:** one export module for single photos and batches, with built-in and own presets, WebP, AVIF, and DNG formats, resize on export, output sharpening for screen and print, and project watermarks. Shows the progress of every photo, with cancel and retry
- **Presets:** save develop adjustments as named presets, apply with one click
- **Copy/paste:** Ctrl+C / Ctrl+V copies adjustments, the look, and the camera profile between photos
- **Compare:** before/after slider (Y key) with draggable divider on the canvas

Previews, exports, and a live histogram are rendered on the GPU, with the CPU as
fallback. There is no release yet.

## Milestones

| Milestone | Scope | Status |
|---|---|---|
| M1: Minimal Viable Pipeline | Open → edit → export, end to end | ✅ Done ([change](../openspec/changes/archive/2026-12-22-milestone-1-minimal-pipeline/)) |
| Foundation cleanup | Bug fixes, `lumenark-services`, enforced lints | ✅ Done ([change](../openspec/changes/archive/2026-12-22-stabilize-foundation/)) |
| Alignment with v2 designs | `wgpu` display, linear exposure, layer format, virtual copies in the catalog | ✅ Done ([change](../openspec/changes/archive/2026-12-22-align-with-v2-designs/)) |
| M2: GPU Compute Pipeline | Render layer by layer on the GPU, with masks, blend modes and a histogram | ✅ Done ([change](../openspec/changes/archive/2026-12-22-milestone-2-gpu-pipeline/)) |
| M3: Address Known Gaps | BLAKE3 hashing, export policies, hard link detection, GPU optimization, dockable panels, themes, TaskManager | ✅ Done ([change](../openspec/changes/archive/2026-12-23-milestone-3-address-gaps/)) |
| M4: Layer Stack UI | Layer list, groups, blend modes, opacity, masks, reordering | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-milestone-4-layer-stack-ui/)) |
| M5: Canvas Mask Editing | Gradient handles and brush on the photo, keyboard shortcuts | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-milestone-5-canvas-mask-editing/)) |
| M6: Polish & Mask Overlay | Mask overlay, drag and drop, selecting several layers, brightness picker | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-milestone-6-polish/)) |
| Fix review findings | Data safety, broken layer functions, reliability, releases | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-22-fix-review-findings/)) |
| Visible controls | Buttons for functions that needed a key or gesture | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-visible-controls/)) |
| M7: Adjustments | White balance, light, curves, color, several adjustments per layer | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-milestone-7-adjustments/)) |
| M8: Library | Import, photo grid, virtual folders, ratings, labels, flags, filter | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-milestone-8-library/)) |
| Known gaps | RAW files, USB cameras, keywords, smart folders, moving folders, removing photos | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-known-gaps/)) |
| OS trash deletion | Warning-confirmed filesystem deletion through the OS trash, with sidecars, pairs, shared-file protection, and partial-failure reports | 🔍 Implemented, needs hand testing on Linux, Windows, and macOS and backend review ([change](../openspec/changes/archive/2026-12-25-delete-photos-to-trash/)) |
| High bit depth | 16-bit floating point editing, highlight recovery for RAW files, 16-bit PNG | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-high-bit-depth/)) |
| Color management | Profiles for photos, exports, and screens, TIFF export, light above white in curves and blend modes | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-color-management/)) |
| Develop workspace | Layers in Develop, tool bar, crop and straighten, filmstrip, subject selection, all adjustments per layer | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-develop-workspace/)) |
| Develop tabs and lens correction | Tabs for Light, Color, Mask, Lens, Crop, and Info. Lens profiles from Lensfun | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-develop-tabs-lens/)) |
| Custom lens profiles | Validated Lensfun XML and XML.GZ imports, persistent selection and metadata matching, stable conflict names, and backup/restore | 🔍 Implemented, needs checking by hand with a lens absent from the bundled database ([change](../openspec/changes/archive/2026-12-25-custom-lens-profiles/)) |
| Sharpening and noise reduction | Detail tab with a 100% view. Both for the whole photo or in layers | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-detail-sharpening-noise/)) |
| Color mixer and color grading | 8 colors with hue, saturation, and luminance. Color wheels for shadows, midtones, and highlights | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-color-mixer-grading/)) |
| Spot removal | Heal and clone spots and painted lines, below all layers | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-spot-removal/)) |
| Perspective correction | Vertical and horizontal, automatic or by drawn lines, in the Crop tab | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-perspective/)) |
| Black and white, vignette, and grain | In the Color and Detail tabs, for the whole photo or in layers | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-black-white-effects/)) |
| Color range masks | Select colors with an eyedropper, and ignore noise in brightness and color ranges | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-color-range-mask/)) |
| Catalog backups | Backups when closing and by hand, restoring, and help if the catalog is damaged | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-23-catalog-backup/)) |
| XMP metadata | Sidecars and XMP inside of photos are read when importing. Sidecars are written after changes if turned on, and saved or re-imported for selected photos on request. Exports contain all, none, or chosen metadata | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-xmp-sidecars/)) |
| Photo comments and Collaboration | Variant-scoped discussion threads with stable IDs, revisions, tombstones, deterministic catalog/XMP merges, fail-closed sidecar writes, active-comment exports, and a local OS-default identity excluded from profiles | 🔍 Implemented and covered by automated tests on Linux. Needs interactive hand testing on Linux, Windows, and macOS ([change](../openspec/changes/photo-comments-collaboration/)) |
| Third-party develop import | Versioned Process-2012 global Lightroom/Camera Raw mappings with per-field reports, catalog-wins, confirmed re-import previews, and foreign-XMP preservation | 🔍 Implemented with synthetic fixtures; needs real-application and cross-platform hand testing ([change](../openspec/changes/third-party-develop-import/)) |
| Metadata editing | Titles, captions, creators, copyright, and locations of one or many photos, filled in when importing, and found by the search | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-metadata-editing/)) |
| Custom metadata foundation and interchange | Catalog-scoped text definitions, variant-scoped values, stable-ID templates, validation, service APIs, cross-connection/undo delete protection, versioned XMP sidecars/exports, and MCP values | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/custom-metadata-fields/)) |
| Import view | Choose photos by thumbnail before importing them, with filters, copy or move, and a new virtual folder | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-import-view/)) |
| Resumable imports | Imports continue after the app was closed or crashed, or a drive or camera was gone, without adding photos twice. A history lists the last imports and tries failed files again. The MCP server shows their status | 🔍 Implemented and tried on Linux. Needs checking by hand on Windows and macOS, and with a real camera ([change](../openspec/changes/archive/2026-12-26-resumable-imports/)) |
| RAW and JPEG pairs | Both files of a shot are one photo, combined when importing or later in the library, and separated on request | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-raw-jpeg-pairs/)) |
| Finding missing files | Shows photos without a file, and connects them with moved files by choosing one of them or searching a folder | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-find-missing-files/)) |
| Undo in the Library | Takes back changes of ratings, labels, flags, texts, locations, keywords, and folder contents, and restores removed photos with their edits | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-library-undo/)) |
| Undo for folders and keywords | Takes back creating, renaming, moving, merging, and deleting them, and changes of smart folders and project settings | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-undo-folders-keywords/)) |
| Keep the export queue | Photos that are not exported yet stay queued after closing the app, which asks whether to stop or finish a running export | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-keep-export-queue/)) |
| Edit capture times | Corrects a wrong clock or time zone by moving times, or by the exact time of one photo | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-edit-capture-times/)) |
| Capture-time and time-zone preservation | Preserves EXIF/XMP offsets, named zones, provenance, and original values. Edits numeric offsets and resets after restart, with virtual copies and undo/redo | 🔍 Implemented, needs checking by hand with real cameras and on Windows and macOS ([change](../openspec/changes/archive/2026-12-26-capture-time-timezone-preservation/)) |
| Watched folder | Imports photos as soon as they appear in a folder, for example from the software of a camera, and shows each one large | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-watched-folder/)) |
| Presets and keywords on import | New photos get a develop preset and keywords, also from a watched folder, where they can start with the edits of the previous photo. Choices can be saved as import presets | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-import-presets/)) |
| AI settings | Show only AI features that work. Address, model, and a connection check for Ollama, which suggests keywords. Photos are sent to other computers only if the user allows it | 🔍 Implemented, needs checking with a real model ([change](../openspec/changes/archive/2026-12-24-ai-settings/)) |
| Tethering | Controls USB cameras on Linux and macOS: taking photos, settings, live view, and sessions with a folder | 🔍 Implemented, needs checking with a real camera ([change](../openspec/changes/archive/2026-12-24-tethering/)) |
| Layer templates | Saves layers with their masks, and adds them to the open photo or to selected ones in the Library. Subjects are searched for again | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-layer-templates/)) |
| Layer template sharing | Imports and exports one or all templates as versioned `.lumtemplate` files, with eager validation, atomic exports, and automatic conflict renaming | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-layer-template-sharing/)) |
| Focus points | Shows where the camera focused, with a button or Ctrl+Alt+F, and its focus area and distance in the Info tab | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-focus-points/)) |
| Focus mode | Shows only the photo in the whole window, with F or a button, and the most important tools at the bottom | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-focus-mode/)) |
| Second window | Shows the open photo, or the selected one of the Library, in a window for another screen, with its own zoom | 🔍 Implemented, needs checking with a second screen ([change](../openspec/changes/archive/2026-12-24-second-window/)) |
| Tablet window | The second window has brush, eraser, and repair for a pen. The main window shows the strokes and where the pen is. Fingers move and zoom the photo. The window opens on a chosen screen | 🔍 Implemented, needs checking with a real tablet and touch ([change](../openspec/changes/drawing-tablets/)) |
| Settings profiles | Saves all settings under a name, switches between them, and exchanges them as files | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-settings-profiles/)) |
| Node view | Shows layers and masks as connected nodes, and moves masks between layers | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-node-view/)) |
| Plugins | Effects from other people as layers, in a sandbox, with a window to manage them and a kit for authors ([guide](plugins.md)) | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-plugins/)) |
| Camera profiles and looks | Built-in and imported camera profiles for RAW photos, and styles like film and black and white on top of all edits | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-24-profiles-and-looks/)) |
| UI consistency | One settings window with pages, shortcuts that can be searched and exchanged, copying, presets, and reset for selected photos, and named history steps | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-ui-consistency/)) |
| Quality of RAW photos | Sharpening and noise reduction by ISO value for new RAW photos, automatic removal of hot pixels, and sliders for purple and green fringes | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-raw-quality/)) |
| Smooth previews | Previews, layer thumbnails, and the histogram no longer block the window without a graphics card, and the histogram can show only the brightness | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-smooth-previews/)) |
| Themes | Accent color, spacing, the gray around the photo, and text size can be chosen, saved as themes, and exchanged as files | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-themes/)) |
| Camera profiles of many photos | Copied edits contain the camera profile, and the Library can change it for all selected photos that can use it | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-copy-camera-profile/)) |
| Looks and plugins in backups | Backups contain imported looks, camera profiles, and plugins. After restoring, a window lists what photos use but is missing | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-backup-looks-plugins/)) |
| Opening photos faster | The next and the previous photo are read in advance, other photos show their thumbnail until they are ready, and RAW files are decoded faster | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-faster-opening/)) |
| Choices for duplicates | The import view compares photos that the library may have, side by side. The user skips them, replaces the photo in the library, or keeps both | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-import-duplicates/)) |
| Similar photos | The Library finds photos that look similar, like smaller or turned copies and photos of a burst, and the import view can compare new photos with the library and with each other. The user decides about each one side by side, and photos to keep are not suggested again | 🔍 Implemented, needs checking by hand on Windows and macOS, and with photos of other cameras ([change](../openspec/changes/archive/2026-12-26-similar-photos/)) |
| Color fixes | AVIF files contain their color profile. Soft proofs keep colors outside of sRGB. The app shows sRGB while macOS or Windows converts the colors for the screen | 🔍 Implemented, needs checking by hand on macOS and on Windows with HDR ([change](../openspec/changes/archive/2026-12-25-color-fixes/)) |
| Rec. 2020 and own export profiles | Exports in Rec. 2020 or in an ICC file of the user, for example of a print lab. Soft proofs convert colors in the same way | 🔍 Implemented, needs checking by hand with the profile of a real print lab ([change](../openspec/changes/archive/2026-12-25-export-profiles/)) |
| CMYK, black point, and ICC files in backups | Exports (JPEG and TIFF) and soft proofs with CMYK profiles, black point compensation, and backups with the ICC files that settings and presets use | 🔍 Implemented, needs checking by hand with the profile of a real print lab ([change](../openspec/changes/archive/2026-12-25-cmyk-black-point-backup/)) |
| Screen detection | Uses the profile that is set in the system for each screen, also in the second window. Photos have the colors of Display P3 on Macs | 🔍 Implemented, needs checking by hand on Windows and macOS with two screens ([change](../openspec/changes/archive/2026-12-25-screen-detection/)) |
| High dynamic range | Highlights brighter than white on HDR screens, and HDR exports as JPEG (Ultra HDR) and AVIF (HDR10) | 🔍 Implemented and tried in GNOME 50 without a real screen. Needs checking by hand on HDR screens with Fedora, Ubuntu, Windows, and macOS ([change](../openspec/changes/archive/2026-12-25-high-dynamic-range/)) |
| Masks follow the lens | Masks stay on the same part of the photo when the lens correction changes | 🔍 Implemented, needs checking by hand ([change](../openspec/changes/archive/2026-12-25-masks-follow-lens/)) |
| HDR photos | JPEG photos of phones keep their highlights brighter than white, on HDR screens and in HDR exports. The histogram continues above white | 🔍 Implemented, and compared with other software for two iPhone photos. Needs checking by hand on an HDR screen ([change](../openspec/changes/archive/2026-12-25-open-hdr-photos/)) |
| HEIC, AVIF, and ProRAW | Opens photos of iPhones and newer cameras in HEIC, AVIF photos, and Apple ProRAW with JPEG XL, with their metadata and HDR highlights. RAW photos that a phone has processed start without sharpening and noise reduction | 🔍 Implemented and tried on Linux with files of iPhones, Canon, Sony, and others. Needs checking by hand on macOS and Windows ([change](../openspec/changes/archive/2026-12-25-open-heic-avif-proraw/)) |
| WebP and JPEG XL with system codecs | Opens WebP and standalone JPEG XL photos through the libraries installed on the computer (libwebp, libjxl), exports WebP through libwebp and libwebpmux, and prefers the system AV1 encoder for AVIF with the bundled encoder as fallback. A Settings Codecs page lists every format and its provider, and a missing codec shows an icon with installation guidance | 🔍 Implemented and tried on Linux. Needs checking by hand on macOS and Windows ([change](../openspec/changes/system-codec-providers/)) |
| Videos | Videos of cameras, phones, memory cards, and folders are imported with photos, and can be sorted like them. Opening one starts the default player | 🔍 Implemented and tried on Linux. Needs checking by hand on macOS and Windows, and with a real camera ([change](../openspec/changes/archive/2026-12-25-import-videos/)) |
| Lens data in RAW photos | Lenses that are missing in the database are corrected with what the camera stored in the photo. A setting lets new RAW photos start with a corrected lens | 🔍 Implemented and checked with two photos of a Sony A7 V. Other cameras and photos with straight lines need checking by hand ([change](../openspec/changes/archive/2026-12-25-embedded-lens-correction/)) |
| Keys and dials of drawing tablets | Each key can have any action with a keyboard shortcut. Dials, rings, and strips change the brush, the zoom, or the photo, or undo and redo. Only on Wayland, if the desktop reports them. Shortcuts that a driver sends work everywhere | 🔍 Implemented and tried with a simulated tablet. Needs checking by hand with a real one ([change](../openspec/changes/drawing-tablets/)) |
| Pens of drawing tablets | Pressure changes the size or strength of the brush on Wayland and Windows, with settings and a field to try it. Pens work like a mouse on Wayland, with the eraser and both buttons. The lower button moves the photo, and so does the middle mouse button | 🔍 Implemented and tried on Linux with a simulated tablet. Needs checking by hand with a real one on GNOME, KDE, and Windows ([change](../openspec/changes/drawing-tablets/)) |
| People masks | Finds people on this computer, and selects their hair, head, face and body skin, clothes, eyes, irises, eyebrows, lips, or teeth, for everyone or for chosen people. Layer templates find them again in other photos | 🔍 Implemented and tried on Linux with ten photos. Needs checking by hand with own photos, and on Windows and macOS ([change](../openspec/changes/archive/2026-12-26-people-masks/)) |

Everything else in [`openspec/specs/`](../openspec/specs/) is required for v1.0
but not yet assigned to a milestone. See the v1.0 criteria in
[`vision.md`](vision.md).

The archived task list of M3 was never ticked off. The result is what this file says.

## Known gaps

Fixed gaps are removed from this list. The linked changes describe them.

| Gap | Resolve in |
|---|---|
| The GPU renderer, layers, masks, and window resizing have not been checked by hand on Windows, macOS, and common graphics cards | Before the first release (needs hardware) |
| GitHub builds the package for Macs with Apple Silicon, but cannot start it there | Try it by hand before every release |
| Downloads for Windows and macOS are not signed, so both systems warn before the first start | Before the first release |
| 10 layers at 3840×2560 took about 76 ms on an integrated GPU, above the 50 ms target. Since M3, plain exposure layers are combined into one step. Layers with a mask, a blend mode, or in groups are as slow as before | Unassigned |
| Without a graphics card, the photo is coarse while the user moves a slider, and gets sharp a moment later. A calculation that is running cannot be stopped, so a very slow one delays the next | Unassigned |
| A large RAW photo that was not read in advance takes up to a second to open, more on slow computers. Only the next and the previous photo are read in advance, which slows down editing for a moment without a graphics card | Unassigned |
| RAW files were tested with four photos from Canon and Nikon only. Other cameras, and phones, need checking with real files | Before the first release |
| Table-based profiles of screens are sampled as an approximation. On Wayland, the app assumes that the desktop converts colors from sRGB. After moving a window to another screen, its colors change once the pointer is over it. Thumbnails of the import view keep the colors of the earlier screen | Unassigned |
| CMYK photos are opened without their color profile, so their colors are not exact. Soft proofs do not simulate the color of the paper, are calculated on the CPU, and are missing in the Library. The absolute and saturation intents are missing | Unassigned |
| Color management has not been checked on a wide-gamut screen, on Windows, or on macOS | Before the first release (needs hardware) |
| Photos are limited to the colors of sRGB on Wayland, and on Windows with HDR or automatic color management, unless HDR is turned on in the app | Unassigned |
| HDR was never tried on a real HDR screen. GNOME does not tell the brightness of the screen, so the user has to choose it. On Linux it needs GNOME 48 or KDE Plasma 6.3, and Mesa 25.1, so it does not work on Ubuntu 24.04 | Before the first release (needs hardware) |
| There are no separate edits for HDR, and the strength of the brighter highlights cannot be changed. Soft proofs, thumbnails, and layer thumbnails have no highlights brighter than white | Unassigned |
| HEIC photos need a decoder of the system: on Linux libheif with HEVC, which Fedora only has in RPM Fusion, and on Windows two extensions from the Microsoft Store. The app says so, but cannot install them. Opening them on macOS and Windows was never tried | Trying it before the first release |
| HEIC files with several pictures, such as bursts, open only the main one, and pictures made of overlapping parts do not open | Unassigned |
| No real Apple ProRAW file was tested, only a made one with the same kind of data | Before the first release |
| Videos have no picture in the library, only a sign for playing. Their size and location are only known for MP4 and MOV files | Unassigned |
| Videos are not imported from watched folders and tethered sessions | Unassigned |
| The histogram and its clipping warnings show sRGB, even if exports use a larger color space | Unassigned |
| Masks of the sky and of other AI providers can be stored but not created or rendered. The subject tool goes by color, so it misses parts of subjects that look like their surroundings. Only people are found with a trained model | Unassigned |
| Masks of people have a resolution of 1536 pixels at the longer side, so single hairs and very small faces are not exact. Animals and drawings can be taken for people. If people touch each other, clothes and hands of one can be counted to the other. Eyes and lips of faces from the side are found incompletely | Unassigned |
| Ollama keyword suggestions and masks of people are the only user-facing AI features. The ONNX foundation has linear tiles, executable health checks, bounded prepared-model caching, halo-aware scale-aware tiling, direct PixelShuffle, both DepthToSpace modes, and opset-11/13 Pad constant, reflection, and edge support. Sixteen generated fixtures pass on CPU and wgpu. An authorized ONNX Model Zoo ×3 graph also executed on CPU/wgpu with independent output checks, but its fixed 224×224 one-channel input needs YCbCr and fixed-tiling design, and its decomposed PixelShuffle leaves direct-export real-model validation open. A generic explicit model-download domain/service implementation has 39 focused offline Unix service tests and 9 domain tests for verified streaming, hashing, cancellation, identity-checked atomic no-overwrite storage, and executable health checks. It remains crate-private with no compiled registry, settings UI, public app boundary, or real catalog entry. Unix staging uses descriptor-relative creation and no-replace rename, identity-checked directory cleanup, verified mode 0700, and staging/final-validation panic cleanup; Windows fails closed before staging pending a native owner-only ACL and Windows validation. Residual pathname TOCTOU, platform atomicity validation, and forcible blocked-filesystem/native-call termination hardening remain before enablement. Performance work, app settings and buttons, Develop-layer/export integration, and AI denoise, sharpening, super-resolution, object removal, culling, and text edits remain missing | Unassigned |
| Hosted AI providers, such as Mistral, are missing | Unassigned |
| Suggesting keywords for many photos shows no progress and cannot be canceled | Unassigned |
| Perspective is corrected as for a common wide-angle lens, not the one of the photo, so proportions can be off by about a percent, and more for strong corrections. Finding lines was tested with few photos | Unassigned |
| Older Nikon cameras store only the numbers of a lens. If several lenses have them, the user must choose. Other manufacturers are read only if they use the standard field | Unassigned |
| Dark corners are not corrected with the data in photos of Sony cameras, because its meaning is not confirmed. The data of Canon cameras is used only as far as `flashraw` knows it | Unassigned |
| The starting sharpness and noise reduction depend on the ISO value only, not on the camera. They were chosen with four photos | Unassigned |
| Hot pixels next to each other or in fine structures stay, and so do damaged rows and pixels that are too dark. Removal was never tried with a real photo from an X-Trans sensor | Unassigned |
| Purple or green things at strong edges lose color as well if fringes are removed. The correction cannot be limited to a part of the photo | Unassigned |
| Finding dust also repairs a few small dark details that are not dust, and misses very weak dust in noisy photos | Unassigned |
| Very large repairs take a moment to calculate, so moving them is not smooth | Unassigned |
| Without a graphics card, exports with sharpening and noise reduction take several seconds | Unassigned |
| Masks follow the lens correction with small differences: ellipses stay ellipses, and a brush stroke gets wider or narrower as a whole. Masks that shifted in an older version have to be corrected by hand. An assistant (MCP) cannot change the edits of a photo with an ellipse or brush larger than the photo | Unassigned |
| WebP exports are always lossless, although the [spec](../openspec/specs/export/spec.md) requires a quality as well | Unassigned |
| Exports go to one chosen folder. The [spec](../openspec/specs/export/spec.md) also requires the structure of the catalog, and the folders of the originals | Unassigned |
| Assistants (MCP) cannot start imports or use AI features, although the [spec](../openspec/specs/mcp-server/spec.md) requires both | Unassigned |
| AVIF exports without HDR are 8-bit only | Accepted limitation of the system and bundled encoders; HDR exports are 10-bit |
| Painted masks and subjects must be checked after using a layer template, and the signs for that disappear when the app closes. A subject that is somewhere else than in the original photo is not found | Unassigned |
| The pressure of pens is not read on macOS and X11, and the second window has only brush, eraser, and repair. On GNOME, a pen cannot use the title bars of windows | Next steps of drawing tablets ([change](../openspec/changes/drawing-tablets/)) |
| Focus points were tested with photos from Canon, Sony, Fujifilm, Olympus, Panasonic, Leica, and Apple, but not from Nikon. Nikon cameras with a mirror store only the number of a point, whose position is not known. Pentax and Ricoh are not supported, and points cannot be shown for photos that another application cropped or turned | Unassigned |
| Layers nested in groups have no thumbnails (top-level layers and the background do) | Unassigned |
| While cropping, a vignette is shown for the whole photo and not for the new crop | Unassigned |
| The strength of the adjustment sliders has not been compared with real photos | Before the first release |
| Importing by USB was tested with a simulated camera only | Before the first release (needs hardware) |
| macOS claims USB cameras for itself, which can block the import. The memory card works | Unassigned |
| Photos on a USB camera are recognized by name, size, and time only. Those that are imported again are downloaded to find duplicates. Their previews can be sideways, and some cameras have none | Unassigned |
| The JPEG of a RAW and JPEG pair cannot be shown or exported without separating the photos | Unassigned |
| Tethering is missing on Windows, because there is no official libgphoto2 for it (ADR-030). A watched folder works there, together with the software of the manufacturer | Needs somebody who builds libgphoto2 for Windows, and a solution for its USB driver |
| Tethering was tested with simulated cameras only. Live view, white balance, and the focus mode have never been used with a real camera | Before the first release (needs hardware) |
| macOS claims USB cameras for itself, which can block tethering as well | Unassigned |
| Tethering cannot move the focus, take videos, or use wireless cameras. A camera must be connected again by hand after it was unplugged | Unassigned |
| New photos in a watched folder take on the adjustments of the photo before them, but not its layers, repairs, crop, and lens corrections. If the user keeps editing an older photo, the changes do not reach the next one | Unassigned |
| One folder can be watched at a time, not during a tethered session, and only until the app closes. A transfer that pauses for more than two seconds can be imported incomplete. Copied photos are then added once more when they are complete | Unassigned |
| Similar photos on a USB camera are not found before the import, because the previews of cameras are too small. Strong crops are not found at all. | Unassigned |
| A photo that was replaced by an import cannot be taken back with undo. Replacing one by a similar photo of the Library can | Unassigned |
| Missing files with a new name are found only one by one or by importing their folder, and those with changed content not at all | Unassigned |
| Undo in the Library does not include imports, and ends when the app closes | Unassigned |
| The OS trash backend uses the unmaintained `trash` crate. It is isolated behind `TrashMover`, but needs hand testing on every desktop OS and a maintained replacement or sustained ownership | Before the first release |
| Rules of smart folders contain one place only (AND/OR of conditions is supported) | Unassigned |
| Custom metadata fields still need batch editing UI, import presets, Unicode search and smart folders | Unassigned |
| Third-party develop import currently maps only the documented Process-2012 global subset. Geometry, local masks, curves, additional color mappings, named WB presets, and darktable history are separate increments. Real Adobe fixtures and hand testing on Linux/Windows/macOS are still needed | Unassigned |
| Named capture-time zones are preserved but not used for automatic DST conversion. Estimated capture times and photos with no EXIF time or offset fields use XMP rather than EXIF for the changed value; missing EXIF fields are not added to protect manufacturer notes | Unassigned |
| Exports contain XMP and EXIF data, but not the older IPTC format (IIM) | Unassigned |
| Metadata of a JPEG export is limited to 64 KB, which edits with painted masks can exceed | Unassigned |
| Virtual copies have no sidecar | Unassigned |
| Watermarks are rendered on export (text only, bundled Roboto font, 9-grid position), both globally and per project (project overrides global). Image watermarks, custom offsets, several lines, font selection, and a canvas preview are missing. Project-scoped filter facets and project templates are missing | Unassigned |
| The headless `rmcp` stdio server now has library read/write tools, develop graph/preset/layer tools, schema/edit-graph/preset resources, prompts, persistent audit with commit/status recovery, canonical interprocess headless file locks, strict configuration, and session/operator-separated settings ([guide](mcp-server.md), [Phase 2](../openspec/changes/archive/2026-12-25-mcp-server-phase2/)). [Phase 3](../openspec/changes/archive/2026-12-25-mcp-server-phase3/) adds strict rendered previews and thumbnail resources with bounded native responses and side-effect-free reads. [Phase 4](../openspec/changes/archive/2026-12-25-mcp-server-phase4/) persists camera/lens metadata on import/matching-hash open/replacement and adds camera/lens filters plus bounded inline search thumbnails. Export/import/AI tools, desktop embedding and shared state/ownership, HTTP auth/confirmation, an app-visible audit viewer, and automatic legacy camera/lens backfill are missing | Phase 4 implemented; follow-ups unassigned |
| The design fonts are not bundled | Unassigned |
| On Linux, only the RPM package installs a menu entry | Unassigned |
| Camera profiles were tested with made-up files only. Lumenark comes with none for certain cameras, and profiles for three kinds of light use only the first two | Before the first release (needs photos and profiles of real cameras) |
| Develop presets do not contain the camera profile | Unassigned |
| Only one look can be used at a time, and only for the whole photo. Imported color tables must have three dimensions (3D LUT) and be made for sRGB | Unassigned |
| The color mixer picker and masks for color ranges see the photo without its camera profile | Unassigned |
| Plugins only add effects. Export formats, AI providers, and tools on the photo are missing | Unassigned |
| Photos with effects of plugins are rendered on the CPU, so previews are slower | Unassigned |
| The example plugins are not a part of releases | Unassigned |
| Themes change colors and sizes, but not fonts. Text in graphs and on photos keeps its size when the spacing is compact | Unassigned |
| The next layer cannot be selected with the keyboard | Unassigned |
