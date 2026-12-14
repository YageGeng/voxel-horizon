"""Packs grown plant volumes into the plant atlas, its selection shapes and inventory icons."""

import json
import math
from collections import defaultdict

from canvas import CLEAR, Image, Ramp, shade
from flora import DIRECTIONS, FIXED, KINDS, PETALS, Plant
from plant_format import ALIGN, GRASS, SCALE_ONE, SIDE, SIDES, WIDTH, write_layout

# Bake color conversion once per source channel, not per fragment and shadow view.
LINEAR = tuple(
    c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
    for c in (byte / 255 for byte in range(256))
)


def empty_boxes(row, start, side, height):
    """Encode the empty box containing each transparent texel for fast ray traversal."""
    plane = side * side
    # Grow the free X run first, then extend across Z and Y. Allow overlaps
    # with other boxes so a ray can cross many rows of air at once.
    volume = row[start : start + plane * height]
    lines = [
        bytes(pixel[3] for pixel in volume[i : i + side]) for i in range(0, len(volume), side)
    ]
    layers = [lines[i : i + side] for i in range(0, len(lines), side)]
    for i in range(len(volume)):
        if row[start + i] != CLEAR:
            continue
        x, y, z = i % side, i // plane, i // side % side
        layer = layers[y]
        line = layer[z]
        left, right = x, x + 1
        while left and not line[left - 1]:
            left -= 1
        while right < side and not line[right]:
            right += 1

        width = slice(left, right)
        front, back = z, z + 1
        while front and not any(layer[front - 1][width]):
            front -= 1
        while back < side and not any(layer[back][width]):
            back += 1

        depth = slice(front, back)
        bottom, top = y, y + 1
        while bottom and not any(any(r[width]) for r in layers[bottom - 1][depth]):
            bottom -= 1
        while top < height and not any(any(r[width]) for r in layers[top][depth]):
            top += 1

        # The low/high nibbles give inclusive/exclusive voxel coordinates.
        box = (left + 16 * right, bottom + 16 * top, front + 16 * back, 0)
        for v in range(bottom, top):
            for w in range(front, back):
                base = start + v * plane + w * side
                for j in range(base + left, base + right):
                    if row[j] == CLEAR:
                        row[j] = box


def atlas_row(plant):
    """Pack five grids plus per-grid descriptors; downsample occupied cells only."""
    row = [CLEAR] * WIDTH
    start = ALIGN
    reference = len({(x, z) for x, _, z in plant.cells}) / SIDE**2
    for lod, side in enumerate(SIDES):
        height = max(1, round(plant.height * side / SIDE))
        row[lod] = (side, height, start // ALIGN, plant.height)
        cells = defaultdict(list)
        for point, rgb in plant.cells.items():
            cell = tuple(
                int((i + 0.5) * n / d)
                for i, n, d in zip(point, (side, height, side), (SIDE, plant.height, SIDE))
            )
            cells[cell].append((rgb, point in plant.foliage))
        # Preserve the projected canopy when resampling by scaling both
        # horizontal axes. Keep full vertical extent and the original root.
        projected = len({(u, w) for u, _, w in cells}) / side**2
        scale = round(SCALE_ONE * math.sqrt(reference / projected))
        assert 0 < scale <= 255, (plant.kind, side, scale)
        xs, ys, zs = zip(*cells)
        row[lod + len(SIDES)] = (
            min(xs) | min(zs) << 4,
            (max(xs) + 1) | (max(zs) + 1) << 4,
            scale,
            min(ys),
        )
        for (u, v, w), samples in cells.items():
            # A petal touching green tissue must retain its authored color.
            fixed = [rgb for rgb, tint in samples if not tint]
            colors = fixed or [rgb for rgb, _ in samples]
            color = tuple(round(sum(c) / len(c)) for c in zip(*colors))
            if lod >= 2 and plant.kind in PETALS:
                color = max(colors, key=lambda c: max(c[0], c[2]))
            occlusion = sum((u + dx, v + 1, w + dz) in cells for dx, dz in DIRECTIONS)
            light = 255 - 10 * occlusion
            linear = tuple(round(LINEAR[c] * light) for c in color)
            # Alpha 0 is empty, 255 preserves paint. Intermediate levels
            # carry a grey ramp for the biome, with the same occlusion.
            mask = 255
            if not fixed:
                grey = Ramp(color).grey_for(GRASS).at(0)[0]
                mask = max(1, min(254, round(LINEAR[grey] * light)))
            row[start + u + side * (w + side * v)] = (*linear, mask)
        empty_boxes(row, start, side, height)
        start = (start + side * side * height + ALIGN - 1) // ALIGN * ALIGN
    assert start <= len(row)
    return row


def icon(plant):
    """Project the plant's colored cells obliquely into a 32-texel inventory sprite."""
    img = Image()
    for (x, y, z), color in sorted(plant.cells.items(), key=lambda item: item[0][2] + item[0][1] * 2):
        u, v = (
            round(15 + 1.8 * (x - 5.5) - 0.65 * (z - 5.5)),
            27 - 2 * y + round((z - 5.5) * 0.6),
        )
        for j in range(3):
            for i in range(3):
                img.put(u + i, v + j, shade(color, (1.10, 1.0, 0.81)[j] - 0.04 * i))
    return img


class Atlas:
    """Keep species, frost ranges, and inventory projections in lockstep."""

    def __init__(self):
        """Model IDs correspond to atlas rows and never enter a saved chunk."""
        self.rows = []
        self.shapes = []
        self.models = {}

    def add(self, kind):
        """Append all variant volumes for one plant and return its inventory icon."""
        spec = self.models[kind] = {}
        species = KINDS[kind]
        for season, variants in (("normal", species.normal), ("snow", species.snow)):
            if variants is None:
                continue
            spec[season] = {
                "first": len(self.rows),
                "count": variants.count,
                "wind": variants.wind,
            }
            for variant in range(variants.count):
                plant = Plant(kind, variant, snow=season == "snow")
                if season == "normal" and variant == 0:
                    image = icon(plant)
                self.shapes.append(plant.bounds())
                self.rows.append(atlas_row(plant))
        # Standalone blocks and the flora family share the same leaf pigment mask.
        if kind not in FIXED:
            spec["tint"] = "grass"
        return image

    def write(self, assets):
        """Each row begins with five grid descriptors and five matching footprints."""
        assert self.models.keys() == KINDS.keys()
        write_layout(assets)
        pack = assets / "content"
        # Servers consume only geometry. One line per atlas row keeps diffs local.
        shapes = pack / "data/horizon/plant_shapes.json"
        shapes.write_text("[\n" + ",\n".join("  " + json.dumps(box) for box in self.shapes) + "\n]\n")
        image = Image(WIDTH, len(self.rows))
        image.px = self.rows
        image.write(pack / "assets/horizon/textures/plant_atlas.png")
