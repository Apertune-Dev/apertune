#!/usr/bin/env python3
"""Download the freely licensed photos of COCO 2017, and store them small with their sky.

    pip install numpy pillow
    python3 assets/sky/prepare.py train 4500 <folder with the annotations> <folder for the result>
    python3 assets/sky/prepare.py val 300 <folder with the annotations> <folder for the result>

The annotations are the four `panoptic_…2017` files of `panoptic_annotations_trainval2017.zip` from
https://cocodataset.org. The number is how many photos without sky are used besides all that have it.
"""

import io
import json
import random
import sys
import time
import urllib.request
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image

SIDE = 320
PHOTOS = "https://s3.amazonaws.com/images.cocodataset.org"
# Creative Commons Attribution, no known restrictions, and work of the government of the USA.
# Photos that do not allow commercial use, or changes, are never downloaded.
LICENSES = {4, 7, 8}
SKY = "sky-other-merged"
# Things that can look like sky.
SIMILAR = {
    "sea", "river", "water-other", "snow", "sand", "ceiling-merged", "mountain-merged",
    "wall-other-merged", "window-other", "window-blind",
}  # fmt: skip


def choose(data, without_sky):
    """The annotations of all photos with sky, and of some without it."""
    names = {category["id"]: category["name"] for category in data["categories"]}
    allowed = {image["id"] for image in data["images"] if image["license"] in LICENSES}
    sky, similar, other = [], [], []
    for annotation in data["annotations"]:
        if annotation["image_id"] not in allowed:
            continue
        kinds = {names[part["category_id"]] for part in annotation["segments_info"]}
        group = sky if SKY in kinds else similar if kinds & SIMILAR else other
        group.append(annotation)
    random.seed(1)
    random.shuffle(similar)
    random.shuffle(other)
    return sky + similar[: without_sky * 2 // 3] + other[: without_sky // 3]


def download(url):
    for attempt in range(4):
        try:
            return urllib.request.urlopen(url, timeout=40).read()
        except OSError:
            time.sleep(2**attempt)
    return None


def main():
    split, without_sky, source, target = sys.argv[1], int(sys.argv[2]), *map(Path, sys.argv[3:5])
    data = json.loads((source / f"panoptic_{split}2017.json").read_text())
    images = {image["id"]: image for image in data["images"]}
    sky_ids = {category["id"] for category in data["categories"] if category["name"] == SKY}
    chosen = choose(data, without_sky)
    folder = f"panoptic_{split}2017"
    with zipfile.ZipFile(source / f"{folder}.zip") as archive:
        labels = {a["image_id"]: archive.read(f"{folder}/{a['file_name']}") for a in chosen}

    def load(annotation):
        number = annotation["image_id"]
        body = download(f"{PHOTOS}/{split}2017/{images[number]['file_name']}")
        if body is None:
            return None
        photo = Image.open(io.BytesIO(body)).convert("RGB")
        colors = np.asarray(Image.open(io.BytesIO(labels[number])).convert("RGB")).astype(np.uint32)
        parts = colors[..., 0] + 256 * colors[..., 1] + 65536 * colors[..., 2]
        sky = [p["id"] for p in annotation["segments_info"] if p["category_id"] in sky_ids]
        scale = SIDE / max(photo.size)
        size = tuple(max(1, round(side * scale)) for side in photo.size)

        def small(picture):
            return np.asarray(picture.resize(size, Image.BOX if scale < 1 else Image.BILINEAR))

        def mask(is_in):
            return small(Image.fromarray((is_in * 255).astype(np.uint8)))

        # Red, green, blue, sky, and how much is not known.
        result = np.zeros((SIDE, SIDE, 5), np.uint8)
        result[..., 4] = 255
        area = result[: size[1], : size[0]]
        area[..., :3], area[..., 3], area[..., 4] = small(photo), mask(np.isin(parts, sky)), mask(parts == 0)
        return (number, *size), result

    with ThreadPoolExecutor(24) as pool:
        found = [entry for entry in pool.map(load, chosen) if entry]
    np.save(target / f"{split}_info.npy", np.array([info for info, _ in found]))
    np.save(target / f"{split}.npy", np.stack([result for _, result in found]))
    print(f"Stored {len(found)} of {len(chosen)} photos")


if __name__ == "__main__":
    main()
