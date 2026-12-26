# ADR-049: Stable, Revisioned Photo Comment Threads

**Status:** Accepted
**Date:** 2026-12-26

## Context

Photo captions are single metadata values and cannot represent an authored discussion. Comments
must survive catalog removal, virtual copies, sidecar exchange, and explicit re-import without
silently losing another user's additions, edits, or deletions. ADR-027 keeps the catalog as the
system of record and XMP as a projection at the edges; comment synchronization must preserve that
rule while allowing deterministic merges when the user explicitly reads a sidecar again.

## Decision

1. **Comments are stable, revisioned domain objects.** Each comment has a UUID, author display
   name, body, UTC creation time, revision, and deletion state. The catalog relationship supplies
   the photo variant ID; the XMP representation does not duplicate it.
2. **Threads are variant-scoped.** Virtual copies start with a copy of the current thread and
   afterward change independently. Explicit Library combining merges both threads before removing
   the companion variant; automatic import into an existing RAW keeps catalog-wins. Only the base
   variant writes a sidecar, like other variant-scoped metadata.
3. **Deletion leaves a tombstone.** Editing and deletion increment the revision. Tombstones stay
   in the catalog and sidecar synchronization projection but are hidden in the UI and omitted from
   exported files.
4. **Merges are deterministic.** Higher revision wins; deletion wins a revision tie; creation time,
   author, and body provide deterministic final tie-breaks. Initial import and explicit re-import
   use the same merge in the catalog transaction. Local editors supply the loaded full row as an
   atomic precondition, so a stale edit or deletion conflicts instead of winning a tie.
5. **Automatic writes fail closed.** A sidecar entry absent from the catalog or winning against the
   catalog row blocks replacement and requests explicit re-import. A stale catalog must not erase a
   collaborator's newer work.
6. **XMP remains a projection.** A versioned `lumenark:Comments` envelope stores the complete
   synchronization projection. Unknown XML stays untouched; malformed or newer envelopes are
   reported on import and fail closed on write. Original image files are never modified.
7. **Identity is attribution, not authentication.** The Collaboration settings name labels new
   comments and defaults to the OS account name. Changing it does not rewrite history, and the
   name is excluded from settings profiles and profile files.

## Rationale

- Stable IDs allow comments to survive new catalog IDs and deterministic merges across catalogs.
- Revisions avoid relying only on wall-clock ordering when two computers edit the same thread.
- Tombstones make deletion portable instead of allowing a deleted comment to reappear on re-import.
- Fail-closed automatic writes preserve ADR-027's catalog-wins rule without turning sidecar writing
  into a silent last-writer-wins collaboration system.
- A separate identity setting supplies useful attribution without introducing accounts, networking,
  or a false security boundary.

## Alternatives Considered

- **Reuse the caption or EXIF UserComment:** rejected because one unversioned text value cannot
  represent multiple authors, revisions, deletion, or deterministic merging.
- **Replace the whole thread on every sidecar write or re-import:** rejected because a stale
  catalog could erase comments that it has never seen.
- **Last-writer-wins without a guard:** rejected because it silently loses collaborator data.
- **File-scoped comments shared by every virtual copy:** rejected for this increment because the
  existing variant-scoped metadata and base-variant sidecar rules provide a consistent boundary.
- **Real-time collaboration or accounts:** outside the approved local-first scope.

## Consequences

- The catalog gains an append-only migration and comment rows retain tombstones for synchronization.
- Comment add/edit/delete persists immediately but does not join the session Library undo stack in
  this increment; removal/undo of the photo still restores the complete thread.
- Sidecar writers may ask users to re-import explicitly when another catalog has newer comments.
- Other applications are not claimed to understand the Lumenark comment envelope.
- The OS identity lookup adds the std-only `whoami` dependency and requires NOTICE regeneration.
- macOS and Windows identity lookup and UI behavior require hand testing on those platforms.
