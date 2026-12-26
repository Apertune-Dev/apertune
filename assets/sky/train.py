#!/usr/bin/env python3
"""Train the network that finds the sky, with the files of `prepare.py`, and write it as ONNX.

    pip install numpy torch onnx
    python3 assets/sky/train.py <folder of prepare.py> 14 assets/sky/sky.onnx

This takes about two hours on a computer with four processor cores, without a graphics card.
"""

import copy
import math
import sys
import time
from pathlib import Path

import numpy as np
import onnx
import torch
import torch.nn.functional as F
from onnx import TensorProto, helper, numpy_helper
from torch import nn

SIDE = 256
STORED = 320
BATCH = 24
# The groups of `prepare.py`, with those that are not known.
GROUPS = 13


def conv(before, after, size=3, stride=1, groups=1, dilation=1):
    padding = dilation * (size // 2)
    layer = nn.Conv2d(before, after, size, stride, padding, dilation, groups, bias=False)
    return nn.Sequential(layer, nn.BatchNorm2d(after), nn.ReLU(True))


class Block(nn.Module):
    """More channels, then each one by itself, then fewer (inverted residual of MobileNetV2)."""

    def __init__(self, before, after, stride=1, dilation=1, wide=4):
        super().__init__()
        inner = before * wide
        self.body = nn.Sequential(
            conv(before, inner, 1),
            conv(inner, inner, 3, stride, inner, dilation),
            nn.Conv2d(inner, after, 1, bias=False),
            nn.BatchNorm2d(after),
        )
        self.is_same = stride == 1 and before == after

    def forward(self, x):
        return x + self.body(x) if self.is_same else self.body(x)


class Sky(nn.Module):
    """Reduces the photo to 8 × 8 places, adds what the whole photo shows, and enlarges it again."""

    def __init__(self):
        super().__init__()
        self.s0 = nn.Sequential(conv(3, 16, 3, 2), Block(16, 16, wide=2))
        self.s1 = nn.Sequential(Block(16, 24, 2), Block(24, 24))
        self.s2 = nn.Sequential(Block(24, 40, 2), Block(40, 40), Block(40, 40))
        self.s3 = nn.Sequential(Block(40, 80, 2), Block(80, 80), Block(80, 80), Block(80, 80))
        self.s4 = nn.Sequential(
            Block(80, 128, 2),
            Block(128, 128),
            Block(128, 128, dilation=2),
            Block(128, 128, dilation=2),
        )
        self.view = nn.Sequential(nn.Conv2d(128, 96, 1), nn.ReLU(True))
        self.mix = conv(128 + 96, 96, 1)
        self.up = nn.ModuleList([conv(96, 48, 1)])
        self.side = nn.ModuleList(
            [conv(80, 48, 1), conv(40, 48, 1), conv(24, 32, 1), conv(16, 16, 1)]
        )
        self.join = nn.ModuleList(
            [
                Block(48, 48, wide=2),
                Block(48, 32, wide=2),
                Block(32, 16, wide=2),
                Block(16, 16, wide=2),
            ]
        )
        self.last = nn.Conv2d(16, 1, 3, padding=1)
        # Only for the training: what each of 32 × 32 places is.
        self.kinds = nn.Conv2d(32, GROUPS, 1)

    def forward(self, x, with_kinds=False):
        """Logarithms of the odds, with half as many pixels in both directions."""
        x = (x - 0.45) / 0.25
        a = self.s0(x)
        b = self.s1(a)
        c = self.s2(b)
        d = self.s3(c)
        e = self.s4(d)
        view = self.view(e.mean((2, 3), keepdim=True)).expand(-1, -1, e.shape[2], e.shape[3])
        y = self.up[0](self.mix(torch.cat([e, view], 1)))
        kinds = None
        for skip, side, join in zip((d, c, b, a), self.side, self.join):
            if skip is b and with_kinds:
                kinds = self.kinds(y)
            y = join(F.interpolate(y, scale_factor=2, mode="nearest") + side(skip))
        return (self.last(y), kinds) if with_kinds else self.last(y)


def large(odds):
    return F.interpolate(odds, scale_factor=2, mode="bilinear", align_corners=False)


def cut(data, numbers, places):
    """Photos, their sky, how much is known, and the number of the group."""
    stored = torch.from_numpy(data[numbers]).permute(0, 3, 1, 2).float()
    kinds = stored[:, 3:4]
    parts = torch.cat([stored[:, :3] / 255, (kinds == 1).float(), (kinds > 0).float()], 1)
    grid = F.affine_grid(
        torch.from_numpy(places), (len(numbers), 5, SIDE, SIDE), align_corners=False
    )
    parts = F.grid_sample(parts, grid, "bilinear", "zeros", False)
    kinds = F.grid_sample(kinds, grid, "nearest", "zeros", False)
    return parts[:, :3], parts[:, 3:4], parts[:, 4:5], kinds[:, 0].long()


def changed(data, info, numbers, rng):
    """Parts of photos, turned a little, mirrored, and with other light and colors."""
    count = len(numbers)
    places = np.zeros((count, 2, 3), np.float32)
    for place, number in zip(places, numbers):
        width, height = info[number, 1:]
        zoom = 1.0 if rng.random() < 0.35 else rng.uniform(0.45, 1.0)
        side = max(width, height) * zoom
        x = width / 2 if side >= width else rng.uniform(side / 2, width - side / 2)
        y = height / 2 if side >= height else rng.uniform(side / 2, height - side / 2)
        angle = rng.normal(0, 0.06)
        mirror = -1 if rng.random() < 0.5 else 1
        cos, sin = math.cos(angle) * side / STORED, math.sin(angle) * side / STORED
        half = STORED / 2
        place[:] = [[mirror * cos, -sin, x / half - 1], [mirror * sin, cos, y / half - 1]]
    photo, sky, known, kinds = cut(data, numbers, places)

    def some(least, most, shape=(count, 1, 1, 1)):
        return torch.empty(shape).uniform_(least, most)

    is_photo = (known + (photo.amax(1, True) > 0)).clamp(0, 1)
    light = torch.exp(some(-0.35, 0.3)) * torch.exp(some(-0.14, 0.14, (count, 3, 1, 1)))
    photo = photo.clamp(1e-4, 1) ** torch.exp(some(-0.5, 0.5)) * light
    grey = photo.mean(1, keepdim=True)
    photo = grey + (photo - grey) * torch.where(some(0, 1) < 0.06, torch.zeros(1), some(0.5, 1.5))
    photo = (photo + torch.randn_like(photo) * some(0, 0.04)).clamp(0, 1) * is_photo
    return photo, sky, (known > 0.9).float(), kinds


def whole(data, info, numbers):
    """The whole photos in the middle of a square, as the app gives them."""
    places = np.zeros((len(numbers), 2, 3), np.float32)
    for place, number in zip(places, numbers):
        width, height = info[number, 1:]
        side = max(width, height) / STORED
        place[:] = [[side, 0, width / STORED - 1], [0, side, height / STORED - 1]]
    photo, sky, known, _ = cut(data, numbers, places)
    return photo, sky, (known > 0.9).float()


def report(net, data, info):
    """How well the sky of other photos is found (intersection over union)."""
    net.eval()
    matches, mistakes = [], []
    with torch.no_grad():
        for start in range(0, len(data), 32):
            photo, sky, known = whole(data, info, np.arange(start, min(start + 32, len(data))))
            found = ((large(net(photo)) > 0) & (known > 0)).float()
            sky = ((sky > 0.5) & (known > 0)).float()
            both, any_ = (found * sky).sum((1, 2, 3)), ((found + sky) > 0).float().sum((1, 2, 3))
            size = known.sum((1, 2, 3)).clamp(1)
            share = sky.sum((1, 2, 3)) / size
            matches += (both / any_.clamp(1))[share > 0.05].tolist()
            mistakes += (found.sum((1, 2, 3)) / size)[share == 0].tolist()
    net.train()
    matches, mistakes = np.array(matches), np.array(mistakes)
    return (
        f"mean {matches.mean():.4f}, median {np.median(matches):.4f}, below 0.7: {(matches < 0.7).mean():.1%}, "
        f"sky in photos without it: {(mistakes > 0.02).mean():.1%}"
    )


def train(folder, epochs):
    rng = np.random.default_rng(1)
    torch.manual_seed(1)
    data, info = np.load(folder / "train.npy", mmap_mode="r"), np.load(folder / "train_info.npy")
    other, other_info = np.load(folder / "val.npy"), np.load(folder / "val_info.npy")
    net = Sky().to(memory_format=torch.channels_last)
    # The average of the last steps is better than each of them.
    average = copy.deepcopy(net)
    optimizer = torch.optim.AdamW(net.parameters(), 3e-3, weight_decay=2e-2)
    steps = epochs * (len(data) // BATCH)
    plan = torch.optim.lr_scheduler.OneCycleLR(optimizer, 4e-3, steps, pct_start=0.15)
    step, started = 0, time.time()
    for epoch in range(epochs):
        order = rng.permutation(len(data))
        for start in range(0, len(order) - BATCH + 1, BATCH):
            photo, sky, known, kinds = changed(
                data, info, np.sort(order[start : start + BATCH]), rng
            )
            with torch.autocast("cpu", torch.bfloat16):
                odds, guess = net(photo.contiguous(memory_format=torch.channels_last), True)
            odds = large(odds.float())
            each = F.binary_cross_entropy_with_logits(odds, sky, reduction="none")
            loss = (each * known).sum() / known.sum().clamp(1)
            found, sky = torch.sigmoid(odds) * known, sky * known
            both, sizes = (found * sky).sum((1, 2, 3)), found.sum((1, 2, 3)) + sky.sum((1, 2, 3))
            loss = loss + 0.5 * (1 - (2 * both + 50) / (sizes + 50)).mean()
            kinds = kinds[:, 4::8, 4::8]
            loss = loss + 0.4 * F.cross_entropy(guess.float(), kinds, ignore_index=0)
            optimizer.zero_grad()
            loss.backward()
            nn.utils.clip_grad_norm_(net.parameters(), 2.0)
            optimizer.step()
            plan.step()
            step += 1
            keep = min(0.998, (1 + step) / (10 + step))
            with torch.no_grad():
                for old, new in zip(average.state_dict().values(), net.state_dict().values()):
                    if old.is_floating_point():
                        old.mul_(keep).add_(new, alpha=1 - keep)
                    else:
                        old.copy_(new)
        torch.save(average.state_dict(), folder / "sky.pt")
        print(
            f"{epoch + 1}: {time.time() - started:.0f} s, {report(average, other, other_info)}",
            flush=True,
        )
    return average


class ForApp(nn.Module):
    """Takes rows of red, green, and blue, and returns how likely each place is sky."""

    def __init__(self, net):
        super().__init__()
        self.net = net

    def forward(self, photo):
        return torch.sigmoid(self.net(photo.permute(0, 3, 1, 2)))[:, 0]


def write(net, path):
    """Write the network with half precision, which `tract` turns back when it reads it."""
    example = torch.rand(1, SIDE, SIDE, 3)
    names = {"input_names": ["photo"], "output_names": ["sky"]}
    torch.onnx.export(ForApp(net).eval(), (example,), path, opset_version=17, dynamo=False, **names)
    model = onnx.load(path)
    casts = []
    for weights in model.graph.initializer:
        values = numpy_helper.to_array(weights)
        if values.dtype != np.float32 or values.size < 16:
            continue
        name = weights.name
        weights.CopyFrom(numpy_helper.from_array(values.astype(np.float16), f"{name}_half"))
        casts.append(helper.make_node("Cast", [f"{name}_half"], [name], to=TensorProto.FLOAT))
    nodes = casts + list(model.graph.node)
    del model.graph.node[:]
    model.graph.node.extend(nodes)
    onnx.checker.check_model(model)
    onnx.save(model, path)


if __name__ == "__main__":
    write(train(Path(sys.argv[1]), int(sys.argv[2])), sys.argv[3])
