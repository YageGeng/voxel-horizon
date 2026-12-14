"""Original voxel plants. Build all rotations from one volume, never from crossed planes."""

import json
import math
import random
from collections import defaultdict
from dataclasses import dataclass

from canvas import CLEAR, Image, Ramp, hexc, mix, shade
from plant_format import (
    ALIGN, GRASS, HEIGHT, SCALE_ONE, SIDE, SIDES, UNITS, WIDTH, write_layout,
)


@dataclass(frozen=True)
class Variants:
    """Number of variants and bending strength in tenths for one season."""

    count: int
    wind: int


@dataclass(frozen=True)
class Species:
    """Each season owns a separate run of rows in the same atlas."""

    normal: Variants
    snow: Variants | None = None


KINDS = {
    "BlueFlower": Species(Variants(10, 1)),
    "PinkFlower": Species(Variants(4, 1)),
    "WhiteFlower": Species(Variants(5, 1)),
    "PurpleFlower": Species(Variants(8, 1), snow=Variants(6, 1)),
    "RedFlower": Species(Variants(7, 1), snow=Variants(12, 1)),
    "YellowFlower": Species(Variants(2, 1), snow=Variants(9, 1)),
    "Sunflower": Species(Variants(2, 1)),
    "Cotton": Species(Variants(1, 4)),
    "Moonbell": Species(Variants(1, 0)),
    "Pyrebloom": Species(Variants(1, 0)),
    "WildFlax": Species(Variants(6, 4)),
    "Flax": Species(Variants(6, 4)),
    "LushFlower": Species(Variants(4, 0)),
    "LanternFlower": Species(Variants(3, 0)),
    "ShortGrass": Species(Variants(5, 1), snow=Variants(12, 2)),
    "MediumGrass": Species(Variants(5, 5)),
    "LongGrass": Species(Variants(7, 8), snow=Variants(11, 2)),
    "LargeGrass": Species(Variants(3, 5)),
    "JungleRedGrass": Species(Variants(6, 1)),
    "SavannaGrass": Species(Variants(7, 5)),
    "TallSavannaGrass": Species(Variants(7, 8)),
    "RedSavannaGrass": Species(Variants(4, 8)),
    "TaigaGrass": Species(Variants(10, 2)),
    "GrassBlue": Species(Variants(2, 10)),
    "GrassBlueShort": Species(Variants(5, 0)),
    "GrassBlueMedium": Species(Variants(4, 0)),
    "GrassBlueLong": Species(Variants(8, 0)),
    "WheatGreen": Species(Variants(10, 4)),
    "WheatYellow": Species(Variants(10, 4)),
    "Fern": Species(Variants(13, 4)),
    "JungleFern": Species(Variants(4, 4)),
    "LeafyPlant": Species(Variants(10, 4)),
    "JungleLeafyPlant": Species(Variants(5, 4)),
    "Blueberry": Species(Variants(9, 0)),
    "LingonBerry": Species(Variants(3, 0)),
    "SavannaBush": Species(Variants(6, 2)),
    "Seagrass": Species(Variants(5, 7)),
    "Reed": Species(Variants(10, 3)),
    "Bamboo": Species(Variants(1, 0)),
    "SeaweedTemperate": Species(Variants(4, 5)),
    "SeaweedTropical": Species(Variants(8, 7)),
    "SeaGrapes": Species(Variants(4, 7)),
    "WavyAlgae": Species(Variants(4, 7)),
    "GiantKelp": Species(Variants(4, 2)),
    "BullKelp": Species(Variants(9, 5)),
    "SporeReed": Species(Variants(4, 0)),
    "CeilingLanternFlower": Species(Variants(3, 0)),
    # Native meadow species have standalone block IDs and inventory art.
    "MeadowClover": Species(Variants(4, 1)),
    "MeadowYarrow": Species(Variants(3, 1)),
    "MeadowTussock": Species(Variants(5, 4)),
}

# A species has its own ramps and growth habit, not a uniform tint over the whole volume.
PETALS = {
    "WhiteFlower": ("#fffcef", "#f1b02c"),
    "PinkFlower": ("#fa88ba", "#ffd14e"),
    "BlueFlower": ("#6a9bff", "#ffe98a"),
    "RedFlower": ("#ed4b36", "#5b273b"),
    "PurpleFlower": ("#b777f2", "#e6adff"),
    "YellowFlower": ("#ffdf48", "#eb7923"),
    "Sunflower": ("#ffcd33", "#8a441a"),
    "Cotton": ("#fff7eb", "#e9ddca"),
    "Moonbell": ("#9ce8ff", "#e4fff6"),
    "Pyrebloom": ("#ff7742", "#ffda39"),
    "WildFlax": ("#86baff", "#ffeea0"),
    "Flax": ("#a19dff", "#ffeacb"),
    "LanternFlower": ("#ffb446", "#ffe86c"),
    "LushFlower": ("#69d3d2", "#eefccb"),
    "CeilingLanternFlower": ("#ff994c", "#fff39c"),
}
BLADES = {
    "ShortGrass": (4, "#86b94d"),
    "MediumGrass": (7, "#81b44c"),
    "LongGrass": (10, "#92bf4e"),
    "LargeGrass": (13, "#80ab42"),
    "TaigaGrass": (5, "#699663"),
    "JungleRedGrass": (8, "#cc6c49"),
    "GrassBlue": (7, "#57b1a5"),
    "GrassBlueShort": (4, "#50a6a1"),
    "GrassBlueMedium": (7, "#479d9e"),
    "GrassBlueLong": (10, "#589faf"),
    "SavannaGrass": (6, "#d5b153"),
    "TallSavannaGrass": (11, "#e9c566"),
    "RedSavannaGrass": (9, "#d47545"),
    "WheatYellow": (11, "#efca62"),
    "WheatGreen": (10, "#b1bd4e"),
    # At 11 voxels per block even the shortest reed clears a shallow river.
    "Seagrass": (8, "#4fa896"),
    "Reed": (13, "#a8ad51"),
    "SporeReed": (8, "#679ccb"),
    "MeadowTussock": (9, "#aca950"),
}
# Height and tip color of underwater ribbons, from cool blue to warm amber.
FRONDS = {
    "SeaweedTemperate": (9, "#55a793"),
    "SeaweedTropical": (10, "#93bb48"),
    "SeaGrapes": (7, "#94c658"),
    "WavyAlgae": (8, "#46c0a2"),
    "GiantKelp": (14, "#b4bc65"),
    "BullKelp": (12, "#cd9e56"),
}
DIRECTIONS = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]
BUSHES = {"Fern", "JungleFern", "LeafyPlant", "JungleLeafyPlant", "Blueberry", "LingonBerry", "SavannaBush"}
# These species keep their marine, dry or cultivated pigments in every habitat.
FIXED = FRONDS.keys() | {
    "GrassBlue", "GrassBlueShort", "GrassBlueMedium", "GrassBlueLong", "Seagrass",
    "SavannaGrass", "RedSavannaGrass", "TallSavannaGrass", "SavannaBush", "JungleRedGrass",
    "WheatGreen", "WheatYellow", "SporeReed", "Reed", "CeilingLanternFlower",
}

# Bake color conversion once per source channel, not per fragment and shadow view.
LINEAR = tuple(
    c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
    for c in (byte / 255 for byte in range(256))
)
ROOT = hexc("#345931")
TIP = hexc("#90bd4c")


class Plant:
    """An upright, bottom-anchored volume at 11 voxels per block."""

    def __init__(self, kind, variant, snow):
        """Keep each variant independent of the ordering of the other plants."""
        self.rng = random.Random(f"Horizon {kind} {variant} {snow}")
        self.kind = kind
        self.cells = {}
        self.foliage = set()
        self.tint = kind not in FIXED and not snow
        if kind in PETALS:
            self.flower(variant)
        elif kind in BLADES:
            self.grass()
        elif kind in FRONDS:
            self.fronds()
        elif kind == "Bamboo":
            self.bamboo()
        elif kind in ("MeadowClover", "MeadowYarrow"):
            self.meadow()
        elif kind in BUSHES:
            self.bush()
        else:
            raise ValueError(f"missing growth habit for {kind}")
        if kind == "CeilingLanternFlower":
            # A hanging stem starts at the underside of the supporting block.
            self.cells = {(x, UNITS - 1 - y, z): c for (x, y, z), c in self.cells.items()}
            assert min(y for _, y, _ in self.cells) >= 0
        if snow:
            self.frost()
        self.height = max(y for _, y, _ in self.cells) + 1
        assert 1 <= self.height <= HEIGHT, (kind, self.height)

    def put(self, x, y, z, color, *, fixed=False):
        """Clip spreading leaves at the edge of the shared 12 by 12 footprint."""
        if 0 <= x < SIDE and 0 <= z < SIDE:
            assert 0 <= y < HEIGHT, (self.kind, x, y, z)
            point = (x, y, z)
            self.cells[point] = color[:3]
            if self.tint and not fixed:
                self.foliage.add(point)
            else:
                self.foliage.discard(point)

    def leaf(self, x, y, z, direction, length, broad=False):
        """Draw a connected, arching blade with a dark edge and a tapered tip."""
        dx, dz = DIRECTIONS[direction % 8]
        tint = self.rng.uniform(0.89, 1.13)
        base = y
        for i in range(1, length + 1):
            # A diagonal alternates its horizontal steps. At each elevation
            # change the old column reaches the new leaf before it branches.
            u = x + (dx if not dz or i % 2 else 0)
            v = z + (dz if not dx or not i % 2 else 0)
            h = base + round(1.65 * math.sin(2.1 * i / length))
            rgb = shade(mix(ROOT, TIP, 0.2 + 0.7 * i / length), tint)
            if h != y:
                self.put(x, h, z, shade(rgb, 0.84))
            self.put(u, h, v, rgb)
            if 1 < i < length and (broad or i == 2):
                self.put(u - (v - z), h, v + (u - x), shade(rgb, 0.77))
                if broad:
                    self.put(u + (v - z), h, v - (u - x), shade(rgb, 0.9))
            x, y, z = u, h, v

    def flower(self, variant):
        """Surround a stem with a rosette, alternating leaves and a species-specific bloom."""
        kind = self.kind
        x, z = self.rng.randint(4, 7), self.rng.randint(4, 7)
        h = self.rng.randint(6, 8)
        if kind == "Sunflower":
            h = 9
            x = self.rng.randint(5, 6)
        elif kind == "CeilingLanternFlower":
            h = self.rng.randint(5, 7)
        elif kind in ("PurpleFlower", "WildFlax", "Flax"):
            h = self.rng.randint(7, 9)
        lean = self.rng.choice((-1, 0, 1))
        for i in range(h):
            self.put(x, i, z, mix(ROOT, TIP, 0.18 + 0.55 * i / h))
            if i == h // 2:
                x += lean
                self.put(x, i, z, mix(ROOT, TIP, 0.45))
        for direction in range(variant % 2, 8, 2):
            self.leaf(x - lean, 0, z, direction, self.rng.randint(3, 5))
        self.leaf(x - lean, h // 2 - 1, z, variant, 4, broad=True)
        self.leaf(x, h // 2, z, variant + 4, 3)
        petals, heart = map(hexc, PETALS[kind])
        if kind == "Sunflower":
            # A scalloped rim wraps around a raised disk of dark seeds.
            for i in range(-4, 5):
                for j in range(-4, 5):
                    r = i * i + j * j
                    if r <= 10 or r == 13 or (r == 16 and (j or variant)):
                        self.put(x + i, h + j, z, shade(petals, 0.98 + j * 0.042), fixed=True)
                    if r <= 8:
                        self.put(x + i, h + j, z + 1, mix(petals, heart, 0.28), fixed=True)
                    if r <= 4:
                        self.put(x + i, h + j, z + 1, shade(heart, 0.87 + (i + j) % 2 * 0.24), fixed=True)
                        self.put(x + i, h + j, z - 1, mix(ROOT, TIP, 0.48))
        elif kind in (
            "PurpleFlower",
            "WildFlax",
            "Flax",
            "LanternFlower",
            "CeilingLanternFlower",
            "Moonbell",
        ):
            # Stagger pairs of open flowers up a spire tipped with a bud.
            for j in range(-2, 4):
                self.put(x, h + j, z, mix(petals, heart, (j + 2) / 5), fixed=True)
                if j < 3:
                    for a in (0, 2):
                        dx, dz = DIRECTIONS[((j + variant + a) % 4) * 2]
                        self.put(x + dx, h + j, z + dz, shade(petals, 0.93 + j * 0.065), fixed=True)
        else:
            self.rosette(x, h, z, petals, heart, variant)
            if variant % 3 != 1:
                # A smaller bud rises at the side, off both axes of the main flower.
                bx, bz = (8 if x < 6 else 3), (8 if z < 6 else 3)
                for i in range(h - 2):
                    self.put(bx, i, bz, mix(ROOT, TIP, (i + 1) / h))
                self.leaf(bx, 0, bz, variant + 2, 3)
                for dx, dz in DIRECTIONS[::2]:
                    self.put(bx + dx, h - 2, bz + dz, shade(petals, 0.91), fixed=True)
                self.put(bx, h - 2, bz, heart, fixed=True)
                self.put(bx, h - 1, bz, shade(petals, 1.08), fixed=True)

    def rosette(self, x, y, z, petals, heart, variant):
        """Alternate open petals and folded tips around a contrasting center."""
        cup = self.kind in ("PinkFlower", "RedFlower", "YellowFlower", "Pyrebloom")
        for j, (dx, dz) in enumerate(DIRECTIONS[::2]):
            tone = 0.86 + 0.04 * ((j + variant) % 4)
            # A narrow green calyx supports the colored outer lobes.
            self.put(x + dx, y - 1, z + dz, mix(ROOT, TIP, 0.57))
            self.put(x + dx, y, z + dz, mix(petals, heart, 0.22), fixed=True)
            self.put(x + dx + dz, y, z + dz - dx, shade(petals, tone), fixed=True)
            u, v = x + 2 * dx, z + 2 * dz
            self.put(u, y, v, shade(petals, tone), fixed=True)
            self.put(u + dz, y, v - dx, shade(petals, tone * 1.04), fixed=True)
            if cup:
                # Upturned lips leave notches instead of forming a closed ring.
                self.put(u, y + 1, v, shade(petals, 1.1), fixed=True)
                self.put(u + dz, y + 1, v - dx, shade(petals, tone + 0.08), fixed=True)
                if (variant + j) % 2 == 0:
                    self.put(u, y + 2, v, mix(petals, (255, 243, 212), 0.26), fixed=True)
                else:
                    self.put(u + dx, y + 1, v + dz, shade(petals, 1.07), fixed=True)
            else:
                # Each diagonal joins the disk along an edge of a longer ray.
                self.put(u + 2 * dz, y, v - 2 * dx, shade(petals, 1.08), fixed=True)
                self.put(u + dx, y, v + dz, shade(petals, 1.05), fixed=True)
                if (variant + j) % 3 == 0:
                    self.put(u + dx, y + 1, v + dz, shade(petals, 1.12), fixed=True)
        self.put(x, y, z, shade(heart, 0.87), fixed=True)
        self.put(x, y + 1, z, heart, fixed=True)

    def grass(self):
        """Grow slender continuous blades, splaying outwards from tufted bases."""
        height, hue = BLADES[self.kind]
        height += self.rng.randint(-1, 1)
        tip = hexc(hue)
        root = mix(ROOT, tip, 0.15)
        for i in range(self.rng.randint(7, 11)):
            x, z = self.rng.randint(2, 9), self.rng.randint(2, 9)
            dx, dz = DIRECTIONS[self.rng.randrange(4) * 2]
            if self.kind == "Reed" and i == 0:
                # Keep the tallest seed head within the footprint as it bends.
                x, z = 5, 5
            h = height if i == 0 else self.rng.randint(max(2, height // 2), height)
            tint = self.rng.uniform(0.82, 1.10)
            bend = 0
            for y in range(h):
                t = y / max(1, h - 1)
                color = shade(mix(root, tip, 0.1 + t * 0.9), tint)
                self.put(x, y, z, color)
                if t < 0.27 and i % 3 == 0:
                    self.put(x + dz, y, z - dx, shade(color, 0.84))
                # A bent blade always overlaps the row below by one voxel.
                if t * t * min(3, h * 0.34) >= bend + 0.75:
                    bend += 1
                    x, z = x + dx, z + dz
                    self.put(x, y, z, shade(color, 1.06))
                if self.kind == "Reed" and i % 3 == 0 and y >= h - 3:
                    self.put(x, y, z, hexc("#a57443"))
                elif self.kind == "SporeReed" and y == h - 1:
                    self.put(x, y, z, hexc("#92f7de"))
                elif self.kind.startswith("Wheat") and y >= h - 2:
                    self.put(x, y, z, shade(tip, 1.19))

    def fronds(self):
        """Grow strips with staggered bends, air bladders and grape-like side buds."""
        height, hue = FRONDS[self.kind]
        tip = hexc(hue)
        root = hexc("#214f50")
        for i in range(5):
            x, z = self.rng.randint(3, 8), self.rng.randint(3, 8)
            dx, dz = DIRECTIONS[2 * (i % 4)]
            h = height if i == 0 else self.rng.randint(height // 2, height)
            phase = self.rng.randrange(5)
            for y in range(h):
                color = mix(root, tip, (y + 1) / h)
                self.put(x, y, z, color)
                # Overlap adjacent rows at each bend. This also keeps the
                # thinnest stem continuous after mip construction.
                if (phase + y) % 3 == 0:
                    x, z = x + dx, z + dz
                    self.put(x, y, z, color)
                    dx, dz = -dx, -dz
                if self.kind == "SeaGrapes" and y % 2:
                    self.put(x + dz, y, z - dx, shade(tip, 1.12))
                    self.put(x - dz, y, z + dx, shade(tip, 0.93))
                elif self.kind == "BullKelp" and y == h - 2:
                    self.put(x + dz, y, z - dx, shade(tip, 1.1))
                elif self.kind != "WavyAlgae" and 1 < y < h - 1:
                    self.put(x + dz, y, z - dx, shade(color, 0.85))

    def bamboo(self):
        """Stagger the nodes of three canes and fan out leaves below their tips."""
        for x, z, height in [(4, 6, 14), (7, 4, 10), (8, 8, 6)]:
            for y in range(height):
                color = mix(ROOT, TIP, y / height)
                if (height - y) % 4 == 0:
                    color = shade(color, 1.2)
                self.put(x, y, z, color)
                self.put(x + 1, y, z, shade(color, 0.84))
            self.leaf(x, height - 4, z, 4, 4)
            self.leaf(x, height - 4, z, 1, 4)

    def meadow(self):
        """Three low leaflets on clover, taller clustered white heads on yarrow."""
        clover = self.kind == "MeadowClover"
        for i in range(6 if clover else 4):
            x, z = self.rng.randint(2, 9), self.rng.randint(2, 9)
            h = self.rng.randint(1, 3) if clover else self.rng.randint(4, 6)
            for y in range(h):
                self.put(x, y, z, mix(ROOT, TIP, y / h))
            bloom = not clover or (i == 0 and self.rng.random() < 0.42)
            if not clover:
                self.leaf(x, 0, z, i * 2, 3)
            color = hexc("#fff5d5" if not clover else "#ffbdbe") if bloom else TIP
            self.put(x, h, z, hexc("#e9b846") if bloom else ROOT, fixed=bloom)
            for j in range(4 if bloom else 3):
                dx, dz = DIRECTIONS[((j + i) % 4) * 2]
                self.put(x + dx, h, z + dz, shade(color, 0.84 + j * 0.06), fixed=bloom)

    def bush(self):
        """Radial fronds and ripe berries share a low woody crown."""
        fruit = {"Blueberry": "#5964be", "LingonBerry": "#d94439"}.get(self.kind)
        for i, (dx, dz) in enumerate(DIRECTIONS):
            x, z = 5 + int(dx > 0), 5 + int(dz > 0)
            length = self.rng.randint(3, 5)
            for h in range(self.rng.randint(1, 3)):
                self.put(x, h, z, ROOT)
            self.leaf(x, h, z, i, length, broad="Fern" not in self.kind)
            if fruit and i % 3:
                u, v = x + dx, z + dz
                self.put(u, h + 2, v, hexc(fruit), fixed=True)
        if self.kind == "SavannaBush":
            for point, rgb in self.cells.items():
                self.cells[point] = mix(rgb, (205, 149, 54), 0.53)[:3]

    def frost(self):
        """Cool exposed foliage and dust only some of the upper faces with snow."""
        for (x, y, z), rgb in list(self.cells.items()):
            if rgb[1] > max(rgb[0], rgb[2]):
                color = mix(rgb, (107, 153, 174), 0.54)
                if (x, y + 1, z) not in self.cells and self.rng.random() < 0.62:
                    color = (210, 233, 248)
                self.put(x, y, z, color)

    @staticmethod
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

    def bounds(self):
        """Half-open XYZ extents shared with authoritative picking, independent of wind."""
        axes = tuple(zip(*self.cells))
        return [min(axis) for axis in axes] + [max(axis) + 1 for axis in axes]

    def atlas_row(self):
        """Pack five grids plus per-grid descriptors; downsample occupied cells only."""
        row = [CLEAR] * WIDTH
        start = ALIGN
        reference = len({(x, z) for x, _, z in self.cells}) / SIDE**2
        for lod, side in enumerate(SIDES):
            height = max(1, round(self.height * side / SIDE))
            row[lod] = (side, height, start // ALIGN, self.height)
            cells = defaultdict(list)
            for point, rgb in self.cells.items():
                cell = tuple(
                    int((i + 0.5) * n / d)
                    for i, n, d in zip(point, (side, height, side), (SIDE, self.height, SIDE))
                )
                cells[cell].append((rgb, point in self.foliage))
            # Preserve the projected canopy when resampling by scaling both
            # horizontal axes. Keep full vertical extent and the original root.
            projected = len({(u, w) for u, _, w in cells}) / side**2
            scale = round(SCALE_ONE * math.sqrt(reference / projected))
            assert 0 < scale <= 255, (self.kind, side, scale)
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
                if lod >= 2 and self.kind in PETALS:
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
            self.empty_boxes(row, start, side, height)
            start = (start + side * side * height + ALIGN - 1) // ALIGN * ALIGN
        assert start <= len(row)
        return row

    def icon(self):
        """Project the same colored cells obliquely into a 32-texel inventory sprite."""
        img = Image()
        for (x, y, z), color in sorted(
            self.cells.items(), key=lambda item: item[0][2] + item[0][1] * 2
        ):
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
                    icon = plant.icon()
                self.shapes.append(plant.bounds())
                self.rows.append(plant.atlas_row())
        # Standalone blocks and the flora family share the same leaf pigment mask.
        if kind not in FIXED:
            spec["tint"] = "grass"
        return icon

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
