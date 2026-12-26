# Architecture

## High-Level Overview

Lumenark follows a **layered, modular architecture** with a strict separation
between the image processing engine, the data layer, the application logic, and
the presentation layer. This separation enables multiple frontends (desktop UI,
MCP server, CLI, future web frontend) to share the same core.

```
┌─────────────────────────────────────────────────────────────┐
│                      Frontends                              │
│  ┌──────────┐  ┌──────────────┐  ┌─────────────────────┐   │
│  │ Desktop  │  │  MCP Server  │  │  CLI (headless)     │   │
│  │ UI       │  │  (rmcp)      │  │  (lumenark-cli)     │   │
│  │ (egui)   │  │              │  │                     │   │
│  └────┬─────┘  └──────┬───────┘  └──────────┬──────────┘   │
└───────┼───────────────┼─────────────────────┼──────────────┘
        │               │                     │
┌───────▼───────────────▼─────────────────────▼──────────────┐
│              Application Layer (lumenark-services)          │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────────┐  │
│  │ LibrarySvc   │  │ DevelopSvc   │  │ ExportSvc        │  │
│  │ (catalog ops)│  │ (edit ops)   │  │ (render+write)   │  │
│  └──────────────┘  └──────────────┘  └──────────────────┘  │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────────┐  │
│  │ ImportSvc    │  │ AISvc        │  │ TetherSvc        │  │
│  │ (ingest)     │  │ (provider    │  │ (camera ctl)     │  │
│  │              │  │  routing)    │  │                  │  │
│  └──────────────┘  └──────────────┘  └──────────────────┘  │
└───────┼───────────────┼─────────────────────┼──────────────┘
        │               │                     │
┌───────▼───────────────▼─────────────────────▼──────────────┐
│                     Domain Layer                            │
│  ┌────────────────┐  ┌──────────────┐  ┌─────────────────┐ │
│  │ Catalog DB     │  │ Edit Graph   │  │ AI Provider     │ │
│  │ (SQLite)       │  │ (layers,     │  │ Trait + Registry│ │
│  │                │  │ masks, ops)  │  │                 │ │
│  └────────────────┘  └──────────────┘  └─────────────────┘ │
│  ┌────────────────┐  ┌──────────────┐  ┌─────────────────┐ │
│  │ Metadata       │  │ Job Queue    │  │ Plugin Host     │ │
│  │ (EXIF/IPTC/    │  │ (background  │  │ (WASM plugins)  │ │
│  │  XMP)          │  │  tasks)      │  │                 │ │
│  └────────────────┘  └──────────────┘  └─────────────────┘ │
└───────┼───────────────┼─────────────────────┼──────────────┘
        │               │                     │
┌───────▼───────────────▼─────────────────────▼──────────────┐
│                  Infrastructure Layer                       │
│  ┌────────────────┐  ┌──────────────┐  ┌─────────────────┐ │
│  │ RAW decoders   │  │ Image ops    │  │ Camera I/O      │ │
│  │ flashraw       │  │ (GPU via     │  │ libgphoto2      │ │
│  │                │  │  wgpu)       │  │ mtp-rs          │ │
│  └────────────────┘  └──────────────┘  └─────────────────┘ │
│  ┌────────────────┐  ┌──────────────┐  ┌─────────────────┐ │
│  │ Codecs         │  │ AI runtimes  │  │ File system     │ │
│  │ (JPEG/TIFF/    │  │ (tract,      │  │ watched folders │ │
│  │  PNG built in; │  │  HTTP        │  │                 │ │
│  │  HEIC/AVIF/    │  │  clients)    │  │                 │ │
│  │  WebP/JXL:     │  │              │  │                 │ │
│  │  system libs)  │  │              │  │                 │ │
│  └────────────────┘  └──────────────┘  └─────────────────┘ │
└─────────────────────────────────────────────────────────────┘
```

## Crate Structure

This is the authoritative crate list. Update it in the change that adds a crate.

| Crate | Responsibility | Status |
|---|---|---|
| `lumenark-core` | Domain types and edit graph, including validated revisioned photo comments. No I/O | Exists |
| `lumenark-image` | Decode photos and RAW files with built-in and system codecs (ADR-048), render on the GPU (`wgpu`) or CPU, encode | Exists |
| `lumenark-catalog` | SQLite schema, migrations, queries | Exists |
| `lumenark-services` | Workflows shared by all frontends (ADR-011), including imports from folders, watched folders, memory cards, and USB cameras, tethered sessions, and XMP sidecars | Exists |
| `lumenark-app` | Desktop frontend (egui). The only crate with UI dependencies | Exists |
| `lumenark-metadata` | EXIF/IPTC read and write. In `lumenark-image` and `lumenark-services` until then | Planned |
| `lumenark-plugin` | Reads plugins and runs them in a WebAssembly sandbox (ADR-031) | Exists |
| `lumenark-tether` | Controls cameras with libgphoto2, which it loads when needed (ADR-030). Empty on Windows | Exists |
| `lumenark-screen` | Asks the system for the color profiles of screens, and whether it converts colors itself (ADR-034, ADR-035) | Exists |
| `lumenark-people` | Finds people in photos, and their hair, skin, eyes, and other parts, with small neural networks that are built in (ADR-045) | Exists |
| `lumenark-pen` | Reads the pens and keys of drawing tablets on Wayland, where pens do not work like a mouse by themselves (ADR-043) | Exists |
| `lumenark-heif` | Reads HEIC and AVIF files. AVIF pixels, and HEIC on Linux, come from the system libheif (ADR-048) | Exists |
| `lumenark-ai` | AI provider trait, registry, Ollama, and the list of models that can be downloaded. Local ONNX models run in `lumenark-services` | Exists |
| `lumenark-export` | Resizing, sharpening, watermarks, export presets. In `lumenark-image` and `lumenark-services` until then | Planned |
| `lumenark-mcp` | Reusable MCP server frontend (rmcp), currently headless stdio | Exists |
| `lumenark-cli` | Headless CLI frontend | Planned |

**Dependency rule:** frontends → services → capability crates → core. A crate
never depends on one to its left. The services in the diagram above are modules
in `lumenark-services`. Their names there are only a sketch, and the real ones are below.

## Structure of `lumenark-services`

Each area has a file with an overview and a folder of the same name. Put new code into the area that it belongs to, and
directly into `src/` only what several areas use.

| Area | Contents |
|---|---|
| `import` | Finding, copying, and registering new photos, import jobs, USB cameras, watched folders |
| `library` | Organizing photos: search, undo, pairs, similar photos, missing files, trash, and comment workflows |
| `metadata` | Sidecars, XMP, custom fields, and the versioned comment envelope with merge/write guards |
| `develop` | Editing: session, history, layers, repairs, presets, templates |
| `add_ons` | Looks, profiles, and plugins that users install |
| `export` | Exporting one photo or many, presets, and the queue |
| `ai` | Local models and their downloads |
| `tethering` | Taking photos with a connected camera |

## Structure of `lumenark-app`

The app has areas with a file and a folder as well. `app.rs` has the state of
the app and the window around the modules. Each module is shown by the view of its area.

| Area | Contents |
|---|---|
| `import` | Choosing and comparing new photos, the history of imports, watching a folder |
| `library` | Grid, sidebar, filter, details and comment editor, similar and missing photos |
| `develop` | Canvas, tools, and panels for editing the open photo |
| `export` | The Export module |
| `settings` | Settings, the window for them, profiles, and the local Collaboration identity |
| `screens` | Colors and dynamic range of screens, and the second window |
| `pen` | Pens and keys of drawing tablets |

What all areas use is directly in `src/`, such as `tasks.rs` and `background.rs` for work on other threads,
`shortcuts.rs`, and `theme.rs`.

## Key Architectural Decisions

### 1. Non-destructive editing model

- **Originals are immutable during editing.** The catalog stores file paths + content hashes.
  Only the explicit, confirmed OS-trash workflow may move them after import (ADR-036);
  virtual-folder and catalog-only operations never do.
- **Edits are data, not pixels.** Every adjustment is a node in an edit graph
  (layer stack). The graph is serialized to the catalog (SQLite) and can be
  exported to XMP sidecars.
- **Rendering is on-demand.** The preview pipeline evaluates the edit graph
  through a GPU compute pipeline (wgpu). Export re-renders at full resolution.

How `lumenark-image` renders:

1. `plan.rs` turns the edit graph into a flat list of steps and rejects edits that
   cannot be rendered yet. Both renderers run this plan.
2. `gpu/` runs it with one compute shader pass per step. The photo is uploaded once.
   Previews cover only the visible part at screen resolution. Exports are rendered in
   tiles. The desktop app passes in the device that draws its window, so previews are
   shown without copying them.
3. `cpu/` gives the same result without a GPU, and is the reference in tests.
4. `renderer.rs` chooses between them and falls back to the CPU on errors.

A new adjustment needs a step in `plan.rs`, an implementation in both renderers, and a
test that compares them.

### 2. Edit graph: layers as first-class citizens

Capture One's layer model is the primary editing paradigm:

```
EditGraph
├── Layer: Background (RAW decode + base development)
├── LayerGroup: "Portrait retouching"
│   ├── Layer: Exposure (+0.3 EV)     mask: subject_brush
│   ├── Layer: Skin smoothing          mask: ai_subject_skin
│   └── Layer: Eye sharpening          mask: radial_gradient × 2
├── Layer: Color grade (teal/orange)   mask: luminance_range
└── Layer: Vignette                    mask: radial_gradient (inverted)
```

Each layer has: an **operation** (exposure, color, blur, etc.), an optional
**mask** (brush, gradient, range, AI-generated), **opacity**, and a **blend mode**.
Layers can be grouped, reordered, toggled, and saved as presets.

A **node-based graph view** is an alternative to the stack view for power
users. Both show the same data.

### 3. Catalog storage

- **SQLite** (via `rusqlite`) as the catalog database. Single-file,
  portable, battle-tested, and handles millions of rows.
- Schema versioned with migrations. Catalog file is self-contained and
  backed up as a unit.
- **XMP sidecars** written alongside originals for portability (opt-in
  in the settings). The catalog wins (ADR-027). Metadata of
  Lightroom/darktable is read from sidecars and photos when importing, but not
  their edits. Exports contain the metadata of the catalog, or a part of it.
- **Comment threads** are variant-scoped rows in `photo_comments`, with stable IDs,
  authors, multiline bodies, UTC creation times, revisions, and deletion tombstones
  (ADR-049). `lumenark-services` owns add/edit/delete and deterministic merges. The
  versioned `lumenark:Comments` XMP envelope carries the complete projection; automatic
  writes fail closed rather than erase unknown or newer work. Export filters out
  tombstones. The app contains only the Library editor and Collaboration settings UI.

### 4. AI provider abstraction

All AI features route through a provider-agnostic trait. See
`docs/ai-integration.md` for the full design. Summary:

```rust
#[async_trait]
pub trait AiProvider: Send + Sync {
    fn id(&self) -> &str;
    fn capabilities(&self) -> &[AiCapability];
    async fn run(&self, request: AiRequest) -> Result<AiResponse, AiError>;
}
```

Providers are a simple built-in denoise, local ONNX models (`tract`), and Ollama (local LLM
server). Hosted providers (Mistral, Anthropic, OpenAI-compatible) are planned. Users configure routing per capability in settings.

### 5. MCP server

The `lumenark-mcp` crate is a reusable `rmcp` frontend. Headless Phases 2 and 3
serve one catalog over stdio with one synchronized owner for the catalog,
library, and preset stores. They expose:

- **Tools:** library search/list/write operations, develop graph, preset and
  layer operations, strict rendered JPEG/PNG previews, audit listing, and
  allowlisted headless settings.
- **Resources:** actual catalog schema, edit graphs, rendered JPEG thumbnails,
  and develop/export presets.
- **Prompts:** pre-built templates for culling, web-gallery, and batch-retouch
  workflows, with unavailable follow-up tools identified explicitly.

Decoded write calls that reach a handler are recorded in a persistent audit log
before handler validation or mutation. Canonical sidecar locks coordinate
headless processes, and state/settings locks have one acquisition order.
Operations track clean/committed/unknown status, reconcile uncertain library
writes or fail closed, and recover interrupted audit rows as `unknown` on
restart. Smart rules and headless presets load strictly. Library writes go
through `Library`; closed-graph develop writes validate the complete graph,
including looks, before history initialization and use the service history path.
Phase 3 rendering belongs to `lumenark-services`: it owns an image/graph
snapshot, verifies source identity, strictly decodes RAW without preview
substitution, strictly renders a bounded view through a complete-ordered-stack
repair cache in `lumenark-image`, and encodes in memory. The MCP frontend releases the
catalog state lock before blocking work, serializes active renders, validates
raw tool arguments against an explicit schema, and returns native image/blob
payloads without catalog, history, original, export, cache, or audit writes. A
JSON-span line codec validates exact render numbers before rmcp creates `Value`.
Its transport wrapper tracks outstanding IDs through response flushes, classifies
typed and raw custom render requests, measures exact JSON-RPC response frames,
and closes ambiguous or unechoable sessions instead of emitting an oversized or
invalid frame.

Desktop embedding must share the desktop's state owner rather than opening an
independent catalog/library, and non-cooperating writers must stay closed until
ownership or optimistic concurrency is shared. Export/import/AI tools, HTTP
authentication, remote confirmation, and the app-visible audit viewer are
follow-up phases. See `docs/mcp-server.md`, `docs/roadmap.md`, and
`openspec/specs/mcp-server/spec.md`.

### 6. Concurrency model

- **UI thread:** egui event loop — never blocks on I/O or compute.
- **Worker pool:** `tokio` runtime for async I/O (import, export, AI calls).
- **GPU pipeline:** `wgpu` compute shaders for ALL image operations — see
  `openspec/specs/gpu-compute/spec.md` for the full GPU compute specification.
  Supports NVIDIA (Vulkan/DX12/Metal), AMD (Vulkan/DX12/Metal), Intel
  (Vulkan/DX12/Metal/OpenGL ES), and Apple Silicon (Metal). The UI thread submits
  work without waiting for it, except for exports. A CPU fallback on multiple
  threads is used when no GPU is available.
- **Job queue:** persistent queue (SQLite-backed) for export batches, imports,
  and AI operations. Survives app restarts.

### 7. Plugin system

Plugins are WebAssembly files, which `lumenark-plugin` runs with `wasmtime` in a sandbox
(ADR-031). They add effects, which are layers. `lumenark-services` installs them and gives
their effects to `lumenark-image`. See [`plugins.md`](plugins.md) for the interface.

Export formats and AI providers as plugins are planned. They need permissions.
Not required for v1.0 but the architecture keeps the door open.
