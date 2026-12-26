# Checking a Build by Hand

What automatic checks cannot see: real screens, graphics cards, cameras, and system windows. It takes
about half an hour per computer. Work on copies of photos, and note the system and graphics card.

## Get the files

GitHub starts every package except the one for Apple Silicon, so always try that one before a release.

Without a release: on GitHub, open **Actions → Release → Run workflow**, wait until it is done, and
download from **Artifacts** at the bottom of the run. Pushing a version tag publishes a release.

| System | File | First start |
|---|---|---|
| Windows | `lumenark-app-x86_64-pc-windows-msvc.zip` | If Windows warns: **More info → Run anyway** |
| macOS, Apple Silicon | `Lumenark-aarch64-apple-darwin.app.zip` | If macOS blocks it: **System Settings → Privacy & Security → Open Anyway** |
| macOS, Intel | `Lumenark-x86_64-apple-darwin.app.zip` | Same |
| Fedora | `lumenark-….x86_64.rpm` | `sudo dnf install ./lumenark-….rpm` |
| Other Linux | `lumenark-app-x86_64-unknown-linux-gnu.tar.xz` | Start `lumenark` in it |

## Licenses and installers

- [ ] Every downloaded application, source, and npm archive contains the expected `LICENSE` and `NOTICE` bytes at its documented root
- [ ] The macOS app has both files in `Contents/Resources`, and the Fedora RPM has them in `/usr/share/licenses/lumenark`
- [ ] The Fedora SRPM's embedded source tarball has both files at its single source root
- [ ] Shell and PowerShell installations have both files in `share/doc/lumenark` under the installation prefix
- [ ] Homebrew installations have `NOTICE` in pkgshare and retain the expected license file

## Start and window

- [ ] The app starts, with the right icon in the task bar or Dock, and without a console window
- [ ] The status bar does not say "Using the slower CPU renderer"
- [ ] Text is sharp, also on a screen with 150% or 200% scaling, and after moving the window to another screen
- [ ] Making the window larger, smaller, and full screen does not flicker or crash
- [ ] The app still works after the computer was asleep

## Library

- [ ] **Import photos…** shows thumbnails of a folder, a memory card, and a camera connected by USB
- [ ] RAW files of your camera open with natural colors, the right way up
- [ ] Photos can be dragged onto folders and keywords, and selected with Shift and Ctrl (Cmd on macOS)
- [ ] Undo brings back a deleted folder and a removed photo
- [ ] **Find similar photos…** in the Library shows a smaller copy next to its original. Replacing it keeps the edits, undo brings both back, and files only reach the trash if that was chosen. A burst that was kept is not found again, but **Show … kept before…** does
- [ ] With **Look for similar photos** on, the import view finds a burst and a renamed copy on the same memory card with **Compare … with each other…**. Skipped photos are not imported, and the Library does not find those again that were kept together

## Develop

- [ ] Sliders react without delay, also with three layers with masks
- [ ] Brush and gradients follow the pointer exactly, also after zooming in
- [ ] Crop, perspective, repair, and lens correction look right and stay after a restart
- [ ] Looks change the photo as their previews show, and stay after a restart
- [ ] A camera profile (`.dcp`) from another app gives the same colors as there
- [ ] Colors look like in another color-managed app. On a wide-gamut screen, saturated colors are visible without choosing anything
- [ ] With two screens, colors are right on both, in the main and in the second window
- [ ] On Macs, colors do not flicker while the size of the window changes
- [ ] On Windows, colors stay the same when HDR is turned on, and Settings > Screen and print explains why there is no choice
- [ ] On an HDR screen (Fedora with GNOME and with KDE, Ubuntu, Windows, macOS), **HDR** in Develop makes highlights brighter than white. Buttons, panels, and ordinary parts of photos stay as they are
- [ ] HDR stays right after moving the window to another screen, changing its size, opening the second window, and turning HDR off in the system
- [ ] A HEIC photo of an iPhone and one of a Canon or Sony camera open on macOS and on Windows, upright and with the same colors as in other apps. The same for an AVIF photo
- [ ] Without the extensions of the Microsoft Store (Windows), or without a decoder for HEVC (Fedora without RPM Fusion), importing a HEIC photo says what to install
- [ ] A WebP photo and a standalone JPEG XL photo open on macOS and on Windows when libwebp and libjxl are installed, upright and with the same colors as in other apps. Without those libraries, they show the missing-codec icon with installation guidance, and importing says what to install
- [ ] WebP and AVIF exports work on macOS and on Windows, with their metadata. The Settings Codecs page lists every format with its provider, and Rescan finds a codec installed while the app was open
- [ ] Apple ProRAW photos of an iPhone 12 to 15, and of a newer one with JPEG XL, open with similar brightness as on the phone
- [ ] Importing from a camera or phone and from a memory card (with videos of a Sony or Panasonic camera, if possible) also imports the videos. A double-click opens them in the default player on Windows, macOS, and Linux
- [ ] Lens profile stored in a RAW photo (Sony, Fujifilm, Nikon Z, Panasonic, or Olympus): straight lines are straight, and color fringes at the corners disappear
- [ ] Drawing tablet on Wayland (GNOME and KDE): the pen clicks, drags, and paints, its other end erases, the lower button moves the photo, and the upper one opens menus in the Library. The same in the second window
- [ ] Tablet with a screen: the second window opens on the chosen screen, also after a restart, closes when the tablet is unplugged, and comes back with it. Strokes and the pen appear in the main window
- [ ] Keys and dial of a tablet on Wayland (GNOME and KDE): they are listed in **Settings > Pen and tablet**, pressing one shows its line, and the chosen actions work in both windows
- [ ] Touch: one finger moves the photo, two zoom it, and the palm does nothing while the pen is used
- [ ] Drawing tablet on Wayland and Windows: pressing harder changes the brush as chosen in **Settings > Pen and tablet**, without visible steps, and the field there shows the pressure. A finger on a touch screen paints with full strength
- [ ] **People** in Develop finds everyone in a group photo and in a RAW portrait. Hair, face skin, and eyes fit, and choosing one face selects only that person
- [ ] The middle mouse button moves a zoomed photo in Develop
- [ ] HDR photos (JPEG and HEIC) of an Android phone and an iPhone are about as bright as on the phone while **HDR** is on, and the histogram continues above white
- [ ] Without an HDR screen, the **HDR** button is gray and explains why

## Export

- [ ] The folder window opens, and exported files open in other apps with the same colors
- [ ] An HDR JPEG is bright in Chrome on an HDR screen, and looks like the ordinary photo elsewhere
- [ ] A folder with letters like "ä" or "日本" in its name works
- [ ] Closing during an export asks what to do, and the rest can be continued after the next start

## Never tried by hand

These features only passed automatic tests, or were tried on Linux without a graphics card. Unless a line
says more, check them on Windows and macOS, with a graphics card. Remove a line once somebody did.

**Library and import**

- [ ] Import from a real camera and memory card, also with RAW and JPEG pairs, presets, duplicates, and videos
- [ ] An import that was interrupted (app closed, card or camera removed) continues without copying or deleting anything twice
- [ ] A watched folder with the software of a camera manufacturer. Tethering with real cameras on Linux and macOS
- [ ] Finding missing files after a disk was disconnected
- [ ] Undo for photos, folders, and keywords
- [ ] Changing capture times and time zones, with photos of two cameras and with sidecars
- [ ] Metadata and sidecars exchanged with Lightroom and darktable
- [ ] Focus points of Nikon and other cameras
- [ ] Similar photos with photos of other cameras and of people: the limits fit, and different photos are rarely suggested
- [ ] Suggesting keywords with a real Ollama server

**Develop**

- [ ] The strength of the sliders, sharpening, noise reduction, color mixer, grading, black and white, vignette, and grain, with own photos
- [ ] RAW photos of other cameras, also with X-Trans sensors and more than 40 megapixels
- [ ] Profiles of real cameras, also copied to many photos on a slow drive
- [ ] Masks for color ranges and people, and masks on photos with a corrected lens
- [ ] Lens correction with photos of straight lines, repairs, and perspective
- [ ] Layer templates with real photos, and the node view with many layers
- [ ] Previews while moving a slider, with a soft proof and with plugins

**Window and settings**

- [ ] Focus mode, especially the title bar, and the second window with screens of different scale
- [ ] Themes, settings profiles, and backups with looks and plugins, exchanged between two systems
- [ ] Collaboration name: OS-default fallback, valid and invalid saves, reset, and persistence after restart on Linux, macOS, and Windows
- [ ] Switching and exporting settings profiles neither changes nor contains the local Collaboration name
- [ ] The About dialog: version, licenses, and links
- [ ] A backup of a large catalog

**Library and photo comments**

- [ ] Add, edit, cancel, and confirmed-delete a multiline Unicode comment; author and UTC time stay correct, and the thread survives restart
- [ ] Selection changes never leak drafts or edit targets; multi-select and video explanations are shown; comment operations are not presented as Library undo
- [ ] A virtual copy starts with the same IDs and revisions, then changes independently; removal and undo restore active comments and tombstones
- [ ] With two catalogs sharing a sidecar, unknown and newer comments block automatic writing without changing the file; explicit re-import merges both sides and a deletion tombstone travels
- [ ] A malformed or newer comment envelope is reported while standard metadata still imports; no partial comment thread appears

**Export**

- [ ] Every built-in preset, for one photo and for several
- [ ] Comments follow All, None, and Custom; tombstones stay out, comments-only XMP re-imports stable IDs, and DNG copies stay byte-identical
- [ ] ICC profiles of a real print lab, for RGB and CMYK, compared with the soft proof
- [ ] The export queue after closing and starting the app again

## Closing

- [ ] **Catalog backup…** creates a backup, and restoring it brings back the library
- [ ] Shortcuts work as shown in **Settings…**, with Cmd in place of Ctrl on macOS

Report what fails with the system, the graphics card, and the steps.
