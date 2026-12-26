# ADR-048: An Own Small Model Finds the Sky

**Status:** Accepted
**Date:** 2026-12

## Context
The project owner asked for a mask of the sky above the horizon. Color alone cannot tell the sky from water, snow, or
a white wall. No ready model was found with a license and training photos that are known to fit an app
whose users sell what they make. ADR-045 already rejected models that were trained with research-only photos.

## Decision
1. **An own small network** (0.8 million values, 1.6 MB) finds the sky. It is part of the app, like the models that find
   people (ADR-045), and needs no provider, download, or network connection
2. **It is trained only with photos of COCO 2017 that allow commercial use and changes:** Creative Commons Attribution, no known
   restrictions, and work of the government of the USA. The annotations have the license CC BY 4.0
3. **The scripts that made it are in the repository** (`assets/sky/`), so that it can be checked, repeated, and improved
4. **`lumenark-people` runs it,** because it needs the same steps before and after the network. The crate keeps its name
5. **The mask is saved as a picture,** as for people. It looks the same with later models

## Alternatives Considered
- **Models for ADE20K,** such as DeepLab and SegFormer: Know the sky well, but the photos only allow
  research, and some models do not allow commercial use either
- **Sky-Segmentation by xiongzhu666 (U²-Net):** Made for the sky, but the repository has no license and does not say which photos were
  used. Copies elsewhere that claim MIT do not change this
- **Without a model,** from the upper edge along similar colors: Small, but fails with clouds, trees, and
  buildings, and takes walls for sky
- **An AI provider:** Needs setup, and often sends the photo to a server

## Consequences
- The edit graph has version 18. Older versions of the app cannot read it
- The project is responsible for the quality of this model. Nobody else fixes its mistakes
- Fine branches and unusual skies are not always exact. Users can improve a mask with the brush
