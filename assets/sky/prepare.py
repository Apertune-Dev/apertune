#!/usr/bin/env python3
"""Download the freely licensed photos of COCO 2017, and store them small with their sky.

    pip install numpy pillow
    python3 assets/sky/prepare.py train 20000 <folder with the annotations> <folder for the result>
    python3 assets/sky/prepare.py val 600 <folder with the annotations> <folder for the result>

The annotations are the four `panoptic_…2017` files of `panoptic_annotations_trainval2017.zip` from
https://cocodataset.org. The number is how many photos are used at most. Those with sky come first.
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
# What the network learns to tell apart. The number of a group is its place here, plus 1, and 0 is
# not known. Only the first one is used later, but knowing water and snow helps to find the sky.
GROUPS = [
    {"sky-other-merged"},
    {"sea", "river", "water-other"},
    {"snow"},
    {
        "sand",
        "gravel",
        "dirt-merged",
        "road",
        "pavement-merged",
        "platform",
        "railroad",
        "playingfield",
    },
    {"wall-brick", "wall-stone", "wall-tile", "wall-wood", "wall-other-merged"},
    {"ceiling-merged"},
    {"window-other", "window-blind", "curtain", "door-stuff", "mirror-stuff", "light"},
    {"mountain-merged", "rock-merged"},
    {"tree-merged", "grass-merged", "flower"},
    {"building-other-merged", "house", "bridge", "roof", "tent", "fence-merged", "net"},
]
# Everything else that is not an object, and objects, such as people and cars.
OTHER, OBJECT = len(GROUPS) + 1, len(GROUPS) + 2


def group(category):
    for number, names in enumerate(GROUPS):
        if category["name"] in names:
            return number + 1
    return OBJECT if category["isthing"] else OTHER


def choose(data, most):
    """The annotations of all photos with sky, and then of those without it."""
    skies = {category["id"] for category in data["categories"] if group(category) == 1}
    allowed = {image["id"] for image in data["images"] if image["license"] in LICENSES}
    sky, other = [], []
    for annotation in data["annotations"]:
        if annotation["image_id"] in allowed:
            has_sky = any(part["category_id"] in skies for part in annotation["segments_info"])
            (sky if has_sky else other).append(annotation)
    random.seed(1)
    random.shuffle(other)
    return (sky + other)[:most]


def download(url):
    for attempt in range(4):
        try:
            return urllib.request.urlopen(url, timeout=40).read()
        except OSError:
            time.sleep(2**attempt)
    return None


def main():
    split, most, source, target = sys.argv[1], int(sys.argv[2]), *map(Path, sys.argv[3:5])
    data = json.loads((source / f"panoptic_{split}2017.json").read_text())
    images = {image["id"]: image for image in data["images"]}
    groups = {category["id"]: group(category) for category in data["categories"]}
    chosen = choose(data, most)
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
        kinds = np.zeros(parts.shape, np.uint8)
        for part in annotation["segments_info"]:
            kinds[parts == part["id"]] = groups[part["category_id"]]
        scale = SIDE / max(photo.size)
        size = tuple(max(1, round(side * scale)) for side in photo.size)

        # Red, green, blue, and the number of the group.
        result = np.zeros((SIDE, SIDE, 4), np.uint8)
        area = result[: size[1], : size[0]]
        area[..., :3] = photo.resize(size, Image.BOX if scale < 1 else Image.BILINEAR)
        area[..., 3] = Image.fromarray(kinds).resize(size, Image.NEAREST)
        return (number, *size), result

    with ThreadPoolExecutor(24) as pool:
        # One after the other, because all of them would need much memory.
        shape = (len(chosen), SIDE, SIDE, 4)
        stored = np.lib.format.open_memmap(target / f"{split}.npy", "w+", np.uint8, shape)
        found = []
        for start in range(0, len(chosen), 500):
            for entry in pool.map(load, chosen[start : start + 500]):
                if entry:
                    stored[len(found)] = entry[1]
                    found.append(entry[0])
    np.save(target / f"{split}_info.npy", np.array(found))
    print(f"Stored {len(found)} of {len(chosen)} photos")


if __name__ == "__main__":
    main()
