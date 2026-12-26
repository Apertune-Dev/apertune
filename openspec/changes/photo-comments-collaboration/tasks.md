## 1. Specification and decision

- [x] Create the proposal, design, tasks, and delta specs for the approved discussion-thread scope
- [x] Add ADR-049 for stable, revisioned comment threads at XMP edges and index it
- [x] Reconcile the local Collaboration identity with the platform settings-profile requirement
- [x] Validate the change with OpenSpec `--strict --no-interactive`

## 2. Core and catalog

- [x] Add comment IDs, validation, timestamps, revisions, tombstones, and deterministic precedence
- [x] Append the photo-comments migration and sidecar triggers without editing older migrations
- [x] Add catalog read, merge, add/edit/delete support, and atomic conflict handling
- [x] Carry comments through standard metadata import and explicit re-import transactions
- [x] Copy comments to virtual copies and preserve them in removal/undo journals
- [x] Test migration, validation, CRUD, merging, variants, triggers, and removal recovery

## 3. XMP and services

- [x] Add the versioned `lumenark:Comments` envelope with fail-closed parsing
- [x] Write and verify complete comment projections while preserving unknown XML
- [x] Merge initial imports and explicit re-imports by stable ID and revision
- [x] Guard automatic sidecar writes against unknown or newer sidecar comments
- [x] Add service workflows for listing, adding, editing, and deleting comments
- [x] Test round trips, malformed envelopes, conflicts, recorded imports, and original-file integrity

## 4. Export

- [x] Add the comments metadata part and active-only embedded XMP export
- [x] Add the Custom metadata Comments checkbox
- [x] Test All/None/Custom, comments-only export, stable-ID re-import, MakerNote preservation, and unchanged DNG copies

## 5. Application

- [x] Add the single-photo Library comment editor with add, edit, and confirmed delete
- [x] Reload comment state on selection and library changes; keep videos and multi-select read-only
- [x] Add Collaboration settings with OS-derived default, validated save, and reset
- [x] Exclude the Collaboration identity from settings profiles and profile files
- [x] Add the `whoami` std-only dependency and update dependency documentation
- [x] Test editor state and settings normalization/persistence where practical

## 6. Documentation and verification

- [x] Update README, architecture, roadmap, and human-readable feature documentation
- [x] Regenerate and check NOTICE and packaging inputs for the new dependency
- [x] Run focused comment, sidecar, export, image, job, and settings tests
- [x] Run `cargo fmt --all -- --check`
- [x] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [x] Run `cargo test --workspace --all-targets`
- [x] Run strict OpenSpec, documentation, packaging, NOTICE, and `git diff --check` checks
- [x] Review the complete diff and record macOS/Windows hand-testing limits
- [x] Ask the user before committing, pushing, or opening a pull request
- [ ] Archive the change and merge its delta specs after the pull request is merged
