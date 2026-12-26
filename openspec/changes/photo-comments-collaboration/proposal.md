# Proposal: Photo Comments and Collaboration Identity

**Status: approved**

## Summary

Add an authored discussion thread to each photo variant. Users can read, add, edit, and delete
comments in the Library. Comments live in the catalog and in a versioned Lumenark XMP projection,
so they can travel with a photo without changing the original image file.

Add a **Collaboration** page to Settings where the user edits the display name used for new
comments. The default is the OS account name, and a reset action restores it.

## Why

The existing title and caption are single metadata values. They cannot represent a conversation,
preserve authorship, or merge comments from two catalogs. A stable, versioned comment model gives
users a useful review and collaboration workflow while retaining Lumenark's non-destructive and
local-first rules.

## Decisions

- **Discussion thread:** every comment has a stable UUID, author display name, body, UTC creation
  time, revision, and deletion state. This increment supports add, read, edit, and delete.
- **Variant scope:** comments belong to one catalog variant, like descriptions and custom values.
  Creating a virtual copy copies the current thread, including IDs and revisions; later changes
  are independent. Explicitly combining companions in the Library merges both threads before
  removing the companion variant; automatic import into an existing RAW keeps catalog-wins. As with
  other variant-scoped metadata, only the base variant writes a sidecar.
- **Identity:** the Collaboration name labels new comments. Changing it does not rewrite existing
  comments. It is attribution, not an authenticated or secure user identity.
- **OS default:** the initial name comes from the OS account through the Apache-2.0/BSL-1.0/MIT
  `whoami` crate, with a nonempty fallback. The name can be edited and reset in Settings.
- **Portable storage:** the catalog is the system of record. A versioned `lumenark:Comments` XMP
  envelope stores active comments and deletion tombstones. Original image bytes are never changed.
- **Safe merging:** explicit sidecar re-import merges by stable ID and revision instead of replacing
  the thread. Higher revisions win; deletion wins a revision tie; deterministic content tie-breaks
  prevent divergent results. Automatic sidecar writing fails closed rather than overwriting newer
  or unknown sidecar comments.
- **Deletion:** delete creates a tombstone with a new revision so deletion can propagate through
  sidecars. Tombstones are hidden in the UI and retained for synchronization.
- **Exports:** active comments can be included as embedded XMP through the existing All/None/Custom
  metadata controls. Tombstones are never exported. DNG copies remain byte-identical.
- **Privacy:** the Collaboration name is local to this user and computer. It is excluded from
  settings profiles and exported profile files.
- **Recovery:** removing a photo from the catalog and undoing that removal preserves its complete
  comment projection, including tombstones.

## Scope Boundary

This change includes the domain model, catalog migration and APIs, service workflows, XMP
sidecar import/write/merge, embedded export metadata, the Library comment editor, the
Collaboration settings page, tests, and documentation.

It does **not** include networking, accounts, real-time synchronization, comment-specific
session undo/redo, MCP tools, or a claim that other applications understand the Lumenark comment
envelope. Comment-specific undo can be a follow-up; undoing removal of a photo is included here.

## Impact

- **Specs:** adds requirements to library, image-import, export, ui-framework, and platform delta specs.
- **Architecture:** adds ADR-049 for stable, revisioned comment threads at XMP edges. ADR-027's
  catalog-as-system-of-record rule remains in force.
- **Catalog:** appends one migration; earlier migrations are not edited.
- **Dependencies:** adds `whoami` with default features disabled except `std`; updates
  `docs/dependencies.md` and regenerates NOTICE.
- **Compatibility:** existing catalogs migrate without losing data. Unknown XMP properties remain
  untouched. A damaged or newer comment envelope is reported on import and fails closed on write.
- **Verification:** migration, validation, CRUD, deterministic merge, tombstones, virtual copies,
  removal/undo, sidecar round trips and conflict guards, export selection, settings persistence,
  strict OpenSpec, full workspace checks, and NOTICE checks are required.
