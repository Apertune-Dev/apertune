# Design: Masks of the Sky

See ADR-048 for the choice of the model.

## Finding the sky

1. The photo, with corrected lens and repairs, is reduced to 1536 pixels, and dark RAW photos are made brighter for the
   search only. This is the same as for people
2. The model looks at the whole photo, turned as the user sees it, and says how likely each place is sky
3. It looks again at overlapping parts of half the size that have an edge of the sky. These looks only count near the
   edges, because a part of a photo alone does not always show whether something is the sky or a wall
4. Areas whose middle is below the lowest point of the main sky are removed. These are reflections that the model
   took for sky
5. A guided filter moves the edges to those in the photo. Blue counts most for it, because the sky is
   blue or bright, and what stands in front of it is mostly neither

## In the app

- The button starts a search right away, because there is nothing to choose. More clicks during the search do nothing
- If the mask of the selected layer has the sky already, the new result replaces it. This is useful after the lens was
  corrected in another way
- If there is no sky, the app says so and changes nothing

## Not in this change

- Replacing the sky with another one
- A setting for the horizon. The brush removes what is too much
- Using the graphics card
- Commands for assistants (MCP), which cannot create subjects or people either
