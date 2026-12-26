# Photo comments and Collaboration identity

Lumenark comments are authored discussion threads attached to one photo variant. They are
not the title, caption, EXIF `UserComment`, or an authenticated user account.

## Read and edit a thread

1. Select exactly one non-video photo in the Library.
2. Open **Comments** in the details panel. Comments are oldest first and show the author,
   UTC creation time, and multiline body.
3. Write a multiline draft and choose **Add**. The current Collaboration name signs the new
   comment.
4. Use **Edit**, **Save**, and **Cancel** to change a body. **Delete** asks for inline
   confirmation before creating a deletion tombstone.

Author and creation time do not change. Every edit or deletion increments the comment's
revision. Multiple selection explains that comments are edited one photo at a time; videos
do not have a comment editor in this increment.

A virtual copy starts with the same comment IDs and revisions as its source. Later changes
are independent in each variant. Explicitly combining RAW+JPEG companions in the Library merges
both threads before the companion variant is removed. Automatic companion import into a RAW that
is already cataloged keeps the existing catalog thread under the normal catalog-wins rule. Comment
operations persist immediately and are not added
to the session-only Library undo stack. Catalog-only photo removal and its undo still
preserve the complete thread, including tombstones.

## Collaboration name

**Settings → Collaboration** contains the display name used for new comments. The default
is the OS account username, then the OS real name, then `User`. **Save name** validates and
stores a change; **Reset to OS name** restores the default. Invalid input remains visible
and does not replace the last valid name.

Changing the name affects future comments only. It does not rewrite existing authors. The
name is local attribution, not a login or proof of identity, and is excluded from settings
profiles and exported `.lumprofile` files.

## Catalog and XMP storage

The catalog is the system of record. A versioned `lumenark:Comments` XMP envelope stores
the complete synchronization projection, including deletion tombstones, stable comment IDs,
authors, bodies, UTC creation times, and revisions. Original image files are never opened
for writing. Only the base variant writes a sidecar; virtual copies keep their threads in
the catalog.

Initial import adopts valid comments with their standard metadata. A path already in the
catalog keeps its catalog thread. Explicit **Re-import metadata from sidecar** merges by
stable ID and deterministic revision precedence instead of replacing the thread, so entries
unique to either side survive.

A malformed, duplicate, or unsupported-version envelope is reported without discarding
otherwise valid standard metadata, and none of its comment entries is partially imported.
Automatic sidecar writing fails closed when the file contains an unknown comment, a winning
newer revision, or an unreadable envelope. Explicit re-import merges the file first; a later
write can then preserve the merged result. Unknown XML and foreign namespaces are preserved.

## Export

- **All** includes active comments.
- **None** excludes them.
- **Custom** has a separate **Comments** checkbox. Older saved custom selections leave this
  new opt-in off.

Exports contain active comments only, never deletion tombstones. Comments alone are enough
to produce XMP. Importing an exported photo as a new photo restores those active comments
with their stable IDs and revisions. DNG/original-copy export remains byte-identical and
ignores metadata selection.

Networking, accounts, real-time synchronization, MCP comment tools, and compatibility
claims for other applications' comment formats are outside this increment.

See [ADR-049](decisions/049-stable-revisioned-photo-comment-threads.md) for the storage and
merge decision, and the [roadmap](roadmap.md) for implementation and hand-testing status.
