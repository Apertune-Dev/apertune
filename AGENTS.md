# AGENTS.md — Lumenark

Rules for AI coding agents. This file is always loaded, so it only contains what every task needs.
Everything else is in the document for the task (see [What to read](#what-to-read)).

**Lumenark** is an open-source RAW photo editor and photo library for Linux, macOS, and Windows, written in Rust.
It has layers like Capture One, a catalog like Lightroom Classic, an MCP server, and AI that can run locally.
[`docs/roadmap.md`](docs/roadmap.md) says what works, what is next, and what is missing.

## Commands

Run all four before calling a change done. CI runs the same checks
on Linux and Windows. macOS is only checked after merging, because GitHub has few runners.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
python3 scripts/check_docs.py
```

The last one takes less than a second. It finds broken links, finished changes that are not in the archive, wrong specs,
and crates, decisions, or dependencies that are missing in their lists. If it is wrong about something, fix it with a
test in `scripts/test_check_docs.py`.

While working, test one crate with `cargo test -p <crate>`. Run the app with `cargo run -p lumenark-app`, and with
`RUST_LOG=debug` for more logs.

## Never

- **Never change the contents of original photos.** Edits are stored in the catalog and in XMP sidecars.
- **Never move or delete originals**, except through the explicit, confirmed action for the trash of the system
  (ADR-036). It never erases files permanently and is not available through MCP.
- **Never send photos anywhere** unless the user configured a hosted AI provider. AI features must also work with local
  models.
- **Never commit** API keys, tokens, or other secrets. Users enter them at runtime.
- **Never commit to `main`.** Every change is a pull request from its own branch.
- **Never add a crate to the workspace** outside of an approved change.
- **Never add a dependency, model, font, or other asset** without an entry in
  [`docs/dependencies.md`](docs/dependencies.md) and a new `NOTICE` ([`docs/licensing.md`](docs/licensing.md)). Users
  must be able to sell what they make with it. Prefer pure Rust with a license that fits to Apache-2.0.
- **Never deviate from a decision** in [`docs/decisions/`](docs/decisions/README.md) without a new one that replaces it.
- **Never record project status** outside of `docs/roadmap.md`.

If a spec or decision seems wrong, say so. Do not change the approach silently.

## Where code goes

| Code | Place |
|---|---|
| Domain types without I/O | `lumenark-core` |
| SQL and schema | `lumenark-catalog`. Append a step to `MIGRATIONS`, never edit one |
| Saved edit format | `edit_graph.rs` in `lumenark-core`. Increase `CURRENT_VERSION` for any change, and upgrade the previous version |
| Pixels and codecs | `lumenark-image` |
| Workflows that combine these | `lumenark-services`, in the folder of their [area](docs/architecture.md#structure-of-lumenark-services) |
| Widgets, dialogs, and status messages only | `lumenark-app`, in the folder of their [area](docs/architecture.md#structure-of-lumenark-app). Other frontends cannot use what is here |

Dependencies go one way: frontends → services → capability crates → core. The complete list of crates is in
[`docs/architecture.md`](docs/architecture.md#crate-structure).

## What to read

Read the rows for your task, not everything. Most modules start with a comment about what they do. Search for
requirements by their headings (`### Requirement:`), because some specs are long.

| Task | Spec in `openspec/specs/` | Also read | Start in the code |
|---|---|---|---|
| Import, cameras, watched folders | `image-import`, `tethering` | ADR-015, 017, 028, 029, 030 | services: `import.rs`, `import/photo_import.rs`, `import/scan.rs`, `import/jobs.rs`, `tethering.rs`; app: `import.rs`, `import/view.rs` |
| Library, search, metadata | `library` | ADR-002, 015, 027, 036, 047 | services: `library.rs`, `metadata.rs`, `metadata/sidecar.rs`, `metadata/xmp.rs`; `lumenark-catalog`; app: `library.rs`, `library/view.rs` |
| Similar photos | `library`, `image-import` | ADR-046 | services: `library/similar_photos.rs`, `import/scan.rs`; app: `library/similar_review.rs`, `import/similar.rs` |
| Adjustments and rendering | `develop`, `gpu-compute` | ADR-004, 005, 012, 014, 018, 019, 022, 023, 026; "Non-destructive editing model" in `docs/architecture.md` | image: `plan.rs`, `adjust.rs`, `gpu/`, `cpu/`; services: `develop.rs`; app: `develop.rs`, `develop/editor.rs`, `develop/adjustments_panel.rs` |
| Color, screens, HDR | `develop`, `export` | ADR-019, 032, 033, 034, 035, 037, 039 | image: `output_color.rs`, `profile.rs`, `hdr.rs`; app: `screens.rs`; `lumenark-screen` |
| Crop, lens, repairs | `develop` | ADR-020, 021, 024, 025, 038, 042 | core: `geometry.rs`, `lens.rs`, `repair.rs`; services: `develop/repairs.rs`, `develop/mask_moves.rs`, `add_ons/lens_profiles.rs` |
| Layers and masks | `layers`, `masking` | ADR-013, 020, 044, 045, 048 | services: `develop/layers.rs`; app: `develop/layers_panel.rs`, `develop/mask_tools.rs` |
| File formats | `image-import`, `export` | ADR-016, 040, 041 | image: `raw.rs`, `decode.rs`, `encode.rs`; `lumenark-heif` |
| Export | `export` | ADR-019, 037 | services: `export.rs`, `export/batch.rs`; app: `export.rs`, `export/view.rs` |
| Presets and looks | `presets` | ADR-032 | services: `develop/preset.rs`, `develop/layer_template.rs`, `add_ons/look_library.rs` |
| AI features | `ai-integration` | ADR-010, 045; `docs/ai-integration.md` | `lumenark-ai`; services: `ai.rs`, `ai/onnx/provider.rs`, `ai/model_download.rs`; app: `ai_tasks.rs` |
| MCP server | `mcp-server` | ADR-009; `docs/mcp-server.md` | mcp: `tools.rs`, `server.rs`; services: `develop/commands.rs`, `library/query.rs`, `preview.rs` |
| Plugins | `plugins` | ADR-031; `docs/plugins.md` | `lumenark-plugin`; services: `add_ons/plugins.rs` |
| Windows, shortcuts, settings, pens | `ui-framework` | ADR-003, 006, 043; `mockups/v2/README.md` | app: `app.rs`, `tasks.rs`, `settings.rs`, `settings/window.rs`, `shortcuts.rs`, `theme.rs`, `pen.rs` |
| Dependencies, packaging, release | `platform` | ADR-007; `docs/licensing.md`, `docs/release-checklist.md` | `packaging/`, `.github/workflows/` |

New to the project? `crates/lumenark-services/tests/workflow.rs` opens, edits, and exports a photo with all layers of the
architecture. [`docs/vision.md`](docs/vision.md) has the goals. `docs/feature-comparison.md` says how other applications behave, and
`mockups/v2/` how screens were designed.

## Changes and specs (OpenSpec)

`openspec/specs/` has the requirements, and `openspec/changes/` has unfinished changes. Do not write
implementation code without a requirement in one of them. If a requirement is unclear, note how you understood it in
`tasks.md` instead of guessing silently.

1. **Propose:** Create `openspec/changes/<name>/` with `proposal.md`, `design.md`, `tasks.md`, and delta specs in `specs/`.
2. **Apply:** Implement `tasks.md` with tests, and check tasks off as you go. Note decisions there.
3. **Archive** in the pull request that finishes the implementation, without waiting for checks by hand:
   - Merge the delta specs into `openspec/specs/`
   - Move the folder to `openspec/changes/archive/<date>-<name>/`
   - Move checks by hand to `docs/release-checklist.md`, and what is missing on purpose to the known gaps in
     `docs/roadmap.md`

Specs describe the application without phases or words like "this change". They also contain requirements that are not
implemented yet, so check the known gaps and the code before you rely on one. The archive is history: do not edit it, and
do not use it as the current state.

Format: `### Requirement: <name>` with SHALL or MUST, then `#### Scenario: <name>` (exactly four hashtags) with
**WHEN** and **THEN**. Delta specs group requirements under `## ADDED`, `## MODIFIED`, `## REMOVED`, or
`## RENAMED Requirements`.

## Branches

`<type>/<short-kebab-case-description>` from an up-to-date `main`, one for each pull request. Types: `feat`, `fix`,
`docs`, `refactor` (same behavior), `perf`, `test` (only tests), `chore` (dependencies, tooling, CI), and `spec`
(proposals). If the work implements an OpenSpec change, use the name of the change.

## Code

- Rust edition 2024, latest stable. All code must compile and run on Linux, macOS, and Windows. Use
  `#[cfg(target_os = ...)]` for code that only fits to one.
- No `unwrap()` outside of tests. Use `thiserror` for the errors of a crate.
- Image operations run on the GPU, and on the CPU only without one. Both need the same result and a test that compares
  them.
- Slow work never runs on the UI thread (`tasks.rs` and `background.rs` in `lumenark-app`).
- `unsafe` only in small, documented wrappers for foreign functions.
- `tracing` for logs.
- Lints are set in `Cargo.toml` under `[workspace.lints]`. New crates need `[lints] workspace = true`.
- Unit tests are next to the code, and integration tests in `tests/`.
