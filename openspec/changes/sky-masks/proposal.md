# Proposal: Masks of the Sky

## Why

- The sky is what landscape photos need changed most often: darker, with more contrast, or another color
- A gradient also changes mountains, trees, and buildings that reach into the sky. A color range also selects water
  and other blue things

## What Changes

- A **Sky** button in the tool bar and in the "+ Area" menu. One click selects the sky above the horizon, without its
  reflections in water
- It adds to the mask of the selected layer, or creates a layer. The brush and other areas can improve it
- Layer templates find the sky again in other photos
- Everything runs on this computer, without setup or a download

## Impact

- The edit graph gets version 18
- An own small model in `assets/sky/`, trained with freely licensed photos, with the scripts that made it
- No new library. `lumenark-people` runs the model
- Replaces the requirement "AI Sky Masking", which expected an AI provider
