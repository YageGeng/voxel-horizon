"""Original voxel plants. Build all rotations from one volume, never from crossed planes."""

import math
import random
from dataclasses import dataclass

from canvas import Ramp, hexc, mix, shade
from plant_format import HEIGHT, SIDE, UNITS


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
    # Beach litter lies still on the sand.
    "Coconut": Species(Variants(4, 0)),
    "Seashells": Species(Variants(6, 0)),
    "DeadPlant": Species(Variants(3, 3)),
    # Garden crops and other leafy ground plants.
    "Lettuce": Species(Variants(3, 1)),
    "Carrot": Species(Variants(3, 2)),
    "Radish": Species(Variants(3, 2)),
    "Turnip": Species(Variants(3, 2)),
    "Corn": Species(Variants(3, 4)),
    "Tomato": Species(Variants(3, 1)),
    "Welwitch": Species(Variants(2, 1)),
    "DeadBush": Species(Variants(4, 1)),
    "LanternPlant": Species(Variants(3, 1)),
    "LillyPads": Species(Variants(3, 0)),
    "CavernLillypadBlue": Species(Variants(3, 0)),
    # Rigid succulents, fruit and fungi.
    "ShortCactus": Species(Variants(3, 0)),
    "TallCactus": Species(Variants(3, 0)),
    "LargeCactus": Species(Variants(3, 0)),
    "MedFlatCactus": Species(Variants(3, 0)),
    "ShortFlatCactus": Species(Variants(3, 0)),
    "BarrelCactus": Species(Variants(3, 0)),
    "RoundCactus": Species(Variants(3, 0)),
    "Apple": Species(Variants(3, 0)),
    "Pumpkin": Species(Variants(3, 0)),
    "Mushroom": Species(Variants(4, 0)),
    "RockyMushroom": Species(Variants(3, 0)),
    "CaveMushroom": Species(Variants(3, 0)),
    "SewerMushroom": Species(Variants(3, 0)),
    "LushMushroom": Species(Variants(3, 0)),
    "GlowMushroom": Species(Variants(3, 0)),
    "Beehive": Species(Variants(2, 0)),
    # Hanging growth is anchored at the ceiling, so it never bends with the wind.
    "Liana": Species(Variants(4, 0)),
    "Root": Species(Variants(3, 0)),
    "CeilingJungleLeafyPlant": Species(Variants(3, 0)),
    "EnsnaringVines": Species(Variants(3, 0)),
    "MycelBlue": Species(Variants(3, 0)),
    "CeilingLanternPlant": Species(Variants(3, 0)),
    "CeilingMushroom": Species(Variants(3, 0)),
    "Mold": Species(Variants(3, 0)),
    # Reef life.
    "StonyCoral": Species(Variants(4, 0)),
    "SoftCoral": Species(Variants(4, 0)),
    "MermaidsFan": Species(Variants(3, 0)),
    "SeaAnemone": Species(Variants(3, 0)),
    "RedAlgae": Species(Variants(3, 5)),
    # Crystal clusters and ore outcrops.
    "Amethyst": Species(Variants(3, 0)),
    "Ruby": Species(Variants(3, 0)),
    "Bloodstone": Species(Variants(3, 0)),
    "Sapphire": Species(Variants(3, 0)),
    "Cobalt": Species(Variants(3, 0)),
    "Emerald": Species(Variants(3, 0)),
    "Topaz": Species(Variants(3, 0)),
    "Diamond": Species(Variants(3, 0)),
    "Velorite": Species(Variants(3, 0)),
    "VeloriteFrag": Species(Variants(3, 0)),
    "Gold": Species(Variants(3, 0)),
    "Copper": Species(Variants(3, 0)),
    "Tin": Species(Variants(3, 0)),
    "Silver": Species(Variants(3, 0)),
    "Lodestone": Species(Variants(3, 0)),
    "Mud": Species(Variants(3, 0)),
    "Grave": Species(Variants(2, 0)),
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
# Height, tip color and, where it is not a green, the root color of each grass.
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
    "DeadPlant": (6, "#b8996a", "#6e5536"),
}
# Height and tip color of underwater ribbons, from cool blue to warm amber.
FRONDS = {
    "SeaweedTemperate": (9, "#55a793"),
    "SeaweedTropical": (10, "#93bb48"),
    "SeaGrapes": (7, "#94c658"),
    "WavyAlgae": (8, "#46c0a2"),
    "GiantKelp": (14, "#b4bc65"),
    "BullKelp": (12, "#cd9e56"),
    "RedAlgae": (8, "#d2484f"),
}
DIRECTIONS = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]
# The six face neighbors of a voxel.
FACES = ((1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1))
BUSHES = {"Fern", "JungleFern", "LeafyPlant", "JungleLeafyPlant", "Blueberry", "LingonBerry", "SavannaBush"}
# Top color, bottom color and radius of each root crop's shoulder.
ROOT_CROPS = {
    "Carrot": ("#ef8a32", "#d06a1c", 1.1),
    "Radish": ("#e0455f", "#f4e6e6", 1.4),
    "Turnip": ("#9c4f9e", "#f1ead9", 1.8),
}
# Height, width and arm count of each column cactus, and whether odd variants grow taller
# and grow one more arm.
SAGUAROS = {
    "ShortCactus": (6, 2, 1, True, False),
    "TallCactus": (13, 2, 2, False, False),
    "LargeCactus": (10, 3, 2, True, True),
}
# Cap, stalk, speckle color, stalk height range and rocky base of each mushroom.
MUSHROOMS = {
    "Mushroom": ("#c27240", "#efe4cf", None, (3, 5), False),
    "RockyMushroom": ("#b38458", "#e1d5bf", None, (2, 3), True),
    "CaveMushroom": ("#8462c4", "#d8cdea", None, (5, 8), False),
    "SewerMushroom": ("#76658a", "#a9b394", "#a2c46d", (2, 4), False),
    "LushMushroom": ("#36aca7", "#d6efe5", None, (3, 6), False),
    "GlowMushroom": ("#6af0e2", "#e6fff9", "#ffffff", (3, 6), False),
    "CeilingMushroom": ("#c98a52", "#eadfca", None, (2, 4), False),
}
# Body, tip and side-growth color of each hanging strand.
STRANDS = {
    "Root": ("#6d4b2f", "#a3805a", None),
    # Keep briar thorns muted and woody so they read as part of the vine, not pale dots.
    "EnsnaringVines": ("#2f5a33", "#4d7d3b", "#5c5944"),
    "MycelBlue": ("#3f7fd6", "#c4ecff", "#7ec8ff"),
}
# Body colors of the reef species, one per variant.
STONY_CORALS = ("#e58a68", "#d2647a", "#ad6ad0", "#eab45a")
SOFT_CORALS = ("#ee8fb0", "#f4ab64", "#a48bee", "#86d0a5")
SEA_FANS = ("#c4486d", "#8c5ad6", "#e27b3d")
# Body and tentacle tip colors of sea anemones, one pair per variant.
ANEMONES = (("#e8708f", "#ffd4e2"), ("#69b878", "#e3ffd9"), ("#ef9046", "#fff0c4"))
# Dark, body and highlight of each crystal.
GEMS = {
    "Amethyst": ("#4b2878", "#9461d6", "#dcc2ff"),
    "Ruby": ("#6e1022", "#cf2f48", "#ffa4ad"),
    "Bloodstone": ("#14382a", "#2f6a4b", "#d1414a"),
    "Sapphire": ("#182c74", "#3b68d6", "#b2ccff"),
    "Cobalt": ("#12245e", "#2a4fb8", "#7d9cf2"),
    "Emerald": ("#0d5431", "#2ca463", "#a4f2c4"),
    "Topaz": ("#7c430f", "#df8b29", "#ffd894"),
    "Diamond": ("#7d9fae", "#d2f0fb", "#ffffff"),
    "Velorite": ("#0d6560", "#28d2bf", "#c2fff5"),
    "VeloriteFrag": ("#0d6560", "#28d2bf", "#c2fff5"),
}
# Nugget color of each ore and its host rock.
ORES = {
    "Gold": ("#f0c03c", "#7f7a72"),
    "Copper": ("#cc7238", "#7b746c"),
    "Tin": ("#a7b6bd", "#76716b"),
    "Silver": ("#f6f9fb", "#64625f"),
    "Lodestone": ("#8590b4", "#57534f"),
}
# Hanging growth is drawn upright from its anchor, then flipped under the ceiling. wild.py
# reads this set for the block's ceiling sprites, so placement and drawing always agree.
# A hive's attachment stub must touch the underside of its support.
HANGING = {
    "CeilingLanternFlower", "Liana", "Root", "CeilingJungleLeafyPlant", "EnsnaringVines",
    "MycelBlue", "CeilingLanternPlant", "CeilingMushroom", "Mold", "Beehive",
}
# A chain's matching end faces support another copy of the same sprite.
CHAINS = {"Liana"}
# These species keep their own pigments in every habitat; the rest take the biome's grass
# tint on their green tissue. Crops, lianas and jungle leaves are tinted like the flowers.
FIXED = FRONDS.keys() | GEMS.keys() | ORES.keys() | MUSHROOMS.keys() | SAGUAROS.keys() | {
    "GrassBlue", "GrassBlueShort", "GrassBlueMedium", "GrassBlueLong", "Seagrass",
    "SavannaGrass", "RedSavannaGrass", "TallSavannaGrass", "SavannaBush", "JungleRedGrass",
    "WheatGreen", "WheatYellow", "SporeReed", "Reed", "CeilingLanternFlower",
    "Coconut", "Seashells", "DeadPlant", "Welwitch", "DeadBush", "LillyPads",
    "CavernLillypadBlue", "MedFlatCactus", "ShortFlatCactus", "BarrelCactus", "RoundCactus",
    "Apple", "Pumpkin", "Beehive", "Root", "EnsnaringVines", "MycelBlue",
    "CeilingLanternPlant", "Mold", "StonyCoral", "SoftCoral", "MermaidsFan", "SeaAnemone",
    "Mud", "Grave",
}
STONE = hexc("#86837e")
# Husk, fiber and flesh of fallen coconuts.
HUSK = Ramp("#4f2e18", "#7a4a26", "#a06a38", "#c08a4e")
FLESH = hexc("#f6f1e4")
# Shell pigments: a pale body and a warmer banding color for each kind of shell.
SHELLS = (
    ("#efc49b", "#cf6f47"),
    ("#f2aeb2", "#cc5a66"),
    ("#ecdcc0", "#a9774c"),
    ("#ddb07a", "#8a5634"),
)
ROOT = hexc("#345931")
TIP = hexc("#90bd4c")


class Plant:
    """An upright, bottom-anchored volume at 11 voxels per block."""

    def __init__(self, kind, variant, snow):
        """Keep each variant independent of the ordering of the other plants."""
        self.rng = random.Random(f"Horizon {kind} {variant} {snow}")
        self.kind = kind
        self.variant = variant
        self.cells = {}
        self.foliage = set()
        self.tint = kind not in FIXED and not snow
        HABITS[kind](self, variant)
        self.connect()
        if kind in HANGING:
            # A hanging stem starts at the underside of the supporting block.
            self.cells = {(x, UNITS - 1 - y, z): c for (x, y, z), c in self.cells.items()}
            assert min(y for _, y, _ in self.cells) >= 0, (kind, "taller than a block")
        if snow:
            self.frost()
        self.height = max(y for _, y, _ in self.cells) + 1
        assert 1 <= self.height <= HEIGHT, (kind, self.height)

    def flood(self, reached, seeds):
        """Add to `reached` every voxel face-connected to `seeds`."""
        stack = list(seeds)
        while stack:
            c = stack.pop()
            if c in reached or c not in self.cells:
                continue
            reached.add(c)
            stack.extend((c[0] + f[0], c[1] + f[1], c[2] + f[2]) for f in FACES)

    def connect(self):
        """Join every voxel to the anchor plane through face neighbors, as the atlas requires.

        Habits draw face-connected strokes, so this is a safety net: a voxel touching the
        anchored part only at an edge or corner gets a bridge voxel of its own paint, and
        pieces touching nothing are dropped. Both are reported so new gaps show up.
        """
        reached = set()
        self.flood(reached, [c for c in self.cells if c[1] == 0])
        bridges = 0
        while loose := sorted(c for c in self.cells if c not in reached):
            grew = False
            for u in loose:
                if u in reached:
                    continue
                touching = [
                    (sum(a != b for a, b in zip(u, r)), r)
                    for dy in (-1, 0, 1) for dx in (-1, 0, 1) for dz in (-1, 0, 1)
                    if (r := (u[0] + dx, u[1] + dy, u[2] + dz)) in reached
                ]
                if not touching:
                    continue
                r = min(touching)[1]
                # Step from the loose voxel toward its anchored neighbor, vertically first.
                for axis in (1, 0, 2):
                    bridge = tuple(r[i] if i == axis else u[i] for i in range(3))
                    if r[axis] != u[axis] and bridge not in self.cells:
                        self.cells[bridge] = self.cells[u]
                        if u in self.foliage:
                            self.foliage.add(bridge)
                        bridges += 1
                        grew = True
                        # An edge contact is now anchored; a corner contact takes another pass.
                        near = ((bridge[0] + f[0], bridge[1] + f[1], bridge[2] + f[2]) for f in FACES)
                        if any(c in reached for c in near):
                            self.flood(reached, [bridge])
                        break
            if not grew:
                for c in loose:
                    del self.cells[c]
                    self.foliage.discard(c)
                print(f"  {self.kind} {self.variant}: dropped {len(loose)} floating voxels")
                break
        if bridges:
            print(f"  {self.kind} {self.variant}: bridged {bridges} voxels")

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

    def trail(self, points, color, *, anchor=None, fixed=False):
        """Draw `points` in order, stepping one axis at a time so the stroke stays face-joined.

        `color(i)` paints point `i` and the cells leading to it; a plain color paints them all.
        The stroke starts from `anchor`, an existing voxel it joins without repainting.
        """
        prev = anchor
        for i, point in enumerate(points):
            rgb = color(i) if callable(color) else color
            if prev is not None:
                cell = list(prev)
                for axis in (1, 0, 2):
                    while cell[axis] != point[axis]:
                        cell[axis] += 1 if point[axis] > cell[axis] else -1
                        self.put(*cell, rgb, fixed=fixed)
            self.put(*point, rgb, fixed=fixed)
            prev = point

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

    def grass(self, variant):
        """Grow slender continuous blades, splaying outwards from tufted bases."""
        height, hue, *root = BLADES[self.kind]
        height += self.rng.randint(-1, 1)
        tip = hexc(hue)
        root = hexc(root[0]) if root else mix(ROOT, tip, 0.15)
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

    def fronds(self, variant):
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

    def bamboo(self, variant):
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

    def meadow(self, variant):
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

    def bush(self, variant):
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

    # Beach litter.

    def nut(self, cx, cz, axis, split=False):
        """Lay a 5-voxel ovoid coconut husk along `axis`, cracked open when `split`."""
        dx, dz = axis
        for i in range(-2, 3):
            # Each slice along the long axis is a disk, narrower toward both tips.
            radius = 2.0 if abs(i) < 2 else 1.25
            for j in range(-2, 3):
                # A cracked nut keeps only its lower half, a cup holding a square of flesh.
                for y in range(2 if split else 4):
                    r = j * j + (y - 1.5) ** 2
                    if r > radius * radius + 0.3:
                        continue
                    x, z = cx + i * dx + j * dz, cz + i * dz - j * dx
                    # Upper-left light over the dome, with streaks along the fibers.
                    t = 0.25 + 0.2 * y - 0.06 * (i + j) + 0.12 * ((i + 2 * j + y) % 3 == 0)
                    color = HUSK.at(max(0.0, min(1.0, t)))
                    if split and y == 1 and abs(i) < 2 and abs(j) < 2:
                        color = shade(FLESH, 0.96 + 0.02 * j)
                    self.put(x, y, z, color)
        if not split:
            # The germination pores sit in a triangle on the blunt end.
            for j, y in ((-1, 2), (1, 2), (0, 1)):
                self.put(cx + 2 * dx + j * dz, y, cz + 2 * dz - j * dx, hexc("#5a3720"))

    def coconut(self, variant):
        """One or two fallen coconuts, sometimes one cracked open."""
        axis = DIRECTIONS[(variant * 3) % 4 * 2]
        if variant % 2 == 0:
            self.nut(5, 5, axis, split=variant == 2)
        else:
            self.nut(3, 4, axis)
            other = DIRECTIONS[((variant * 3) % 4 * 2 + 2) % 8]
            self.nut(8, 7, other, split=variant == 3)

    def scallop(self, x, z, facing, body, band):
        """A flat fan opening away from its hinge, striped by its ribs, with a low hump."""
        dx, dz = DIRECTIONS[facing]
        for row, half in enumerate((0, 1, 2, 2)):
            for j in range(-half, half + 1):
                u, v = x + row * dx + j * dz, z + row * dz - j * dx
                rib = (j + half) % 2 == 0
                self.put(u, 0, v, shade(mix(body, band, 0.1 + 0.55 * rib), 0.94 + 0.04 * row))
        self.put(x + 2 * dx, 1, z + 2 * dz, shade(body, 1.06))
        # The ears either side of the hinge.
        self.put(x + dz, 0, z - dx, shade(body, 0.9))
        self.put(x - dz, 0, z + dx, shade(body, 0.9))

    def conch(self, x, z, facing, body, band):
        """A spiral shell on its side, banded along its whorls and open at the wide end."""
        dx, dz = DIRECTIONS[facing]
        for i in range(5):
            u, v = x + i * dx, z + i * dz
            striped = mix(body, band, 0.7) if i % 2 else body
            self.put(u, 0, v, shade(striped, 0.9))
            if i < 4:
                self.put(u, 1, v, shade(striped, 1.05))
            if i < 2:
                # The body whorl swells on both sides; its aperture shows the pink lip.
                self.put(u + dz, 0, v - dx, shade(body, 0.97))
                self.put(u - dz, 0, v + dx, hexc("#f3a6a0") if i == 0 else shade(body, 0.85))
        self.put(x + 4 * dx, 1, z + 4 * dz, shade(band, 1.1))

    def clam(self, x, z, facing, body, band):
        """A low domed clam with growth rings."""
        dx, dz = DIRECTIONS[facing]
        for i in range(3):
            for j in (-1, 0, 1):
                u, v = x + i * dx + j * dz, z + i * dz - j * dx
                ring = mix(body, band, 0.45 * (i == 2 or abs(j) == 1))
                self.put(u, 0, v, shade(ring, 0.93))
        self.put(x + dx, 1, z + dz, shade(body, 1.08))

    def seashells(self, variant):
        """Two to four small shells scattered over the sand, each its own kind and color."""
        places = [(1, 1), (6, 2), (2, 7), (7, 7), (4, 4)]
        self.rng.shuffle(places)
        shapes = (self.scallop, self.conch, self.clam)
        for i in range(2 + variant % 3):
            x, z = places[i]
            body, band = map(hexc, SHELLS[(variant + i) % len(SHELLS)])
            facing = self.rng.randrange(4) * 2
            shapes[(variant + i) % 3](x + 1, z + 1, facing, body, band)

    # Shared primitives for the rigid and crop habits below.

    def blob(self, center, radii, color, *, ribs=0, fixed=False):
        """Fill an ellipsoid lit from the upper left, `ribs` darkening alternate segments.

        `color` may be a function of the cell; `fixed` keeps the paint out of the biome tint.
        """
        cx, cy, cz = center
        rx, ry, rz = radii
        for x in range(math.floor(cx - rx), math.ceil(cx + rx) + 1):
            for y in range(max(0, math.floor(cy - ry)), math.ceil(cy + ry) + 1):
                for z in range(math.floor(cz - rz), math.ceil(cz + rz) + 1):
                    u, v, w = (x + 0.5 - cx) / rx, (y + 0.5 - cy) / ry, (z + 0.5 - cz) / rz
                    if u * u + v * v + w * w > 1.0:
                        continue
                    rgb = color(x, y, z) if callable(color) else color
                    k = 1 + 0.12 * v - 0.08 * u - 0.04 * w
                    if ribs and int((math.atan2(w, u) / math.tau + 1) * ribs) % 2:
                        k *= 0.86
                    self.put(x, y, z, shade(rgb, k), fixed=fixed)

    def scatter(self, count, low=2, high=SIDE - 4, gap=3):
        """`count` cells of the footprint at least `gap` apart, in random order."""
        picks = []
        for _ in range(200):
            p = (self.rng.randint(low, high), self.rng.randint(low, high))
            if all(abs(p[0] - q[0]) + abs(p[1] - q[1]) >= gap for q in picks):
                picks.append(p)
                if len(picks) == count:
                    return picks
        raise AssertionError((self.kind, f"cannot place {count} cells {gap} apart"))

    def column(self, x, z, low, high, color, width=1, *, ribs=False, fixed=False):
        """A square shaft `width` cells wide from `low` up to `high`, lit on its left side.

        `ribs` darkens alternate cells around the shaft, like the folds of a cactus.
        """
        for y in range(low, high):
            for dx in range(width):
                for dz in range(width):
                    k = 1.06 - 0.1 * dx - 0.04 * dz
                    if ribs and (dx + dz) % 2:
                        k *= 0.9
                    self.put(x + dx, y, z + dz, shade(color, k), fixed=fixed)

    def rock(self, r, height, color=STONE):
        """A low lump of host rock, mottled in a checker of tones, to set things into."""
        def mottled(x, y, z):
            """Alternate three tones of the rock along the ground."""
            return shade(color, 0.92 + 0.04 * ((x + z) % 3))

        self.blob((5.5, height / 2, 5.5), (r, height, r * 0.85), mottled)

    # Crops and leafy ground plants.

    def lettuce(self, variant):
        """A crinkled head, pale at the heart, ringed by outer leaves lying on the ground."""
        outer, inner = hexc("#5c9a38"), hexc("#d3eb9c")
        cx = cz = 5.5 + (variant - 1) * 0.5

        def heart(x, y, z):
            """Leaves pale toward the top of the head."""
            return mix(outer, inner, min(1, y / 3.2))

        self.blob((cx, 1.6, cz), (2.6, 2.2, 2.6), heart)
        for d, (dx, dz) in enumerate(DIRECTIONS):
            # Each outer leaf grows from the side of the head down onto the ground.
            rgb = shade(outer, 0.88 + 0.08 * (d % 2))
            self.trail([(math.floor(cx + dx * i), y, math.floor(cz + dz * i)) for i, y in ((2, 1), (3, 1), (4, 0))], rgb)

    def root_crop(self, variant):
        """Leafy tops over the colored shoulders of carrots, radishes or turnips."""
        kind = self.kind
        top, bottom, size = ROOT_CROPS[kind]
        top, bottom = hexc(top), hexc(bottom)

        def shoulder(x, y, z):
            """The root reddens toward the soil line."""
            return mix(bottom, top, min(1, y / 1.6))

        base = 1 + round(size)
        for i, (x, z) in enumerate(self.scatter(2 + variant % 2, 3, SIDE - 4, 4)):
            self.blob((x + 0.5, 0.6, z + 0.5), (size, size, size), shoulder, fixed=True)
            for j in range(3 if kind == "Carrot" else 4):
                direction = (j * 3 + i * 2 + variant) % 8
                if kind == "Carrot":
                    self.carrot_stalk(x, base, z, direction)
                else:
                    # A short crown stalk carries the leaves up from the root's shoulder.
                    self.column(x, z, 1, base + 1, mix(ROOT, TIP, 0.3))
                    self.leaf(x, base - 1, z, direction, self.rng.randint(3, 4), broad=True)

    def carrot_stalk(self, x, base, z, direction):
        """A feathery carrot stalk leaning along `direction`, with sprigs on alternate sides."""
        dx, dz = DIRECTIONS[direction]
        h = self.rng.randint(5, 8)
        ys = range(base - 1, base + h)
        points = [(x + round(dx * (y - base) / 4), y, z + round(dz * (y - base) / 4)) for y in ys]
        self.trail(points, lambda i: mix(ROOT, TIP, i / h))
        # Sprigs stick out across the stalk along one axis, so they share a face with it.
        side_x, side_z = (dz, 0) if dz else (0, -dx)
        for i, (u, y, w) in enumerate(points):
            if y > base + 1 and (y - base) % 2 == 0:
                sign = 1 if (y - base) % 4 else -1
                self.put(u + side_x * sign, y, w + side_z * sign, shade(mix(ROOT, TIP, i / h), 1.08))

    def corn(self, variant):
        """A tall stalk with long arching leaves, a husked cob and a tassel."""
        x, z = 5 + variant % 2, 5
        h = 12 + variant % 2
        stalk = hexc("#5d8f37")
        for y in range(h):
            self.put(x, y, z, mix(stalk, hexc("#9fbf55"), y / h))
        for i, y in enumerate(range(1, h - 3, 2)):
            self.leaf(x, y, z, (i * 3 + variant) % 8, 5 if y < 8 else 4)
        # The cob leans from the stalk under a pale husk.
        dx, dz = DIRECTIONS[(variant * 2 + 1) % 8]
        for y in range(6, 9):
            self.put(x + dx, y, z + dz, hexc("#f1c949") if y < 8 else hexc("#c9d38a"), fixed=True)
            self.put(x + dx + dz, y, z + dz - dx, hexc("#a6c063"))
        self.put(x + dx, 9, z + dz, hexc("#b9824a"), fixed=True)
        for dx, dz in DIRECTIONS[::2]:
            self.put(x + dx, h, z + dz, hexc("#d8c27c"), fixed=True)
        self.put(x, h, z, hexc("#e7d595"), fixed=True)

    def tomato(self, variant):
        """A staked vine with leaf sprays and clusters of ripe and green fruit."""
        x, z = 5, 5
        self.column(x + 1, z + 1, 0, 10, hexc("#a88559"), fixed=True)
        for i, y in enumerate(range(0, 8, 2)):
            self.leaf(x, y, z, (i * 3 + variant) % 8, 4, broad=True)
            self.put(x, y, z, mix(ROOT, TIP, 0.4))
            self.put(x, y + 1, z, mix(ROOT, TIP, 0.45))
        for j, (u, y, w) in enumerate(((3, 5, 4), (7, 3, 6), (4, 7, 7), (7, 7, 3))[: 2 + variant]):
            ripe = hexc("#e2412f") if (j + variant) % 3 else hexc("#9cc649")
            self.blob((u + 0.5, y + 0.5, w + 0.5), (1.0, 1.0, 1.0), ripe, fixed=True)

    def welwitch(self, variant):
        """Two broad strap leaves sprawling from a woody crown, splitting at their ends."""
        olive, dry = hexc("#6e7f3b"), hexc("#9a7b48")
        self.blob((5.5, 0.6, 5.5), (1.6, 1.2, 1.6), hexc("#6b4d32"))
        for sign in (-1, 1):
            for i in range(1, 7):
                wave = round(math.sin(i * 0.9 + variant) * 0.8)
                for j in (0, 1):
                    x = 5 + sign * i + (sign < 0)
                    z = 5 + wave + j + (i > 4) * sign * (j * 2 - 1)
                    rgb = mix(olive, dry, max(0, (i - 3) / 3))
                    self.put(x, 0 if i > 2 else 1, z, shade(rgb, 1.05 - 0.1 * j))

    def dead_bush(self, variant):
        """Bare forking twigs splaying from a woody base."""
        bark, tip = hexc("#6f5136"), hexc("#b89a6a")
        for i in range(5 + variant % 2):
            dx, dz = DIRECTIONS[(i * 3 + variant) % 8]
            length = self.rng.randint(5, 8)
            # Every twig rises from the ground cell of the woody base, stepping out every other
            # layer.
            twig = [(5 + dx * ((y + 1) // 2), y, 5 + dz * ((y + 1) // 2)) for y in range(length)]
            self.trail(twig, lambda k, length=length: mix(bark, tip, k / length))
            # A side fork turns off the main twig halfway up.
            fx, fz = DIRECTIONS[(i * 3 + variant + 2) % 8]
            x, y, z = fork = twig[length // 2]
            self.trail([(x + fx * k, y + k, z + fz * k) for k in (1, 2)], tip, anchor=fork)

    def lantern_plant(self, variant):
        """Curving stems ending in glowing paper lanterns, upright or hanging."""
        hanging = self.kind in HANGING
        glow, core = hexc("#ff9b3d"), hexc("#ffe28a")
        for i, (x, z) in enumerate(self.scatter(2 + variant % 2, 3, SIDE - 4, 3)):
            h = self.rng.randint(4, 6) if hanging else self.rng.randint(5, 8)
            dx, dz = DIRECTIONS[(i * 2 + variant) % 8]
            stem = [(x + dx * (y >= h // 2), y, z + dz * (y >= h // 2)) for y in range(h)]
            self.trail(stem, lambda y, h=h: mix(ROOT, TIP, y / h))
            x, z = x + dx, z + dz
            if not hanging:
                self.leaf(x - dx, 0, z - dz, i * 3 + variant, 3, broad=True)
            # A pod of four lit lobes around a bright heart.
            for u, w in ((0, 0), (1, 0), (0, 1), (1, 1)):
                for y in (h, h + 1):
                    self.put(x + u, y, z + w, shade(glow, 0.9 + 0.1 * (y - h) - 0.05 * u), fixed=True)
            self.put(x, h + 2, z, core, fixed=True)
            self.put(x + 1, h + 2, z + 1, shade(glow, 1.1), fixed=True)

    def lily_pads(self, variant):
        """Floating round pads, each with a notch, and sometimes a closed bud."""
        blue = self.kind == "CavernLillypadBlue"
        pad = hexc("#2a8fb8" if blue else "#4c9a3a")
        rim = hexc("#5fd0ec" if blue else "#86c45a")
        for i, (x, z) in enumerate(self.scatter(1 + variant, 2, SIDE - 4, 5)):
            r = 2.6 if i == 0 else 1.8
            notch = self.rng.uniform(0, math.tau)
            for u in range(-3, 4):
                for w in range(-3, 4):
                    d = math.hypot(u, w)
                    if d > r:
                        continue
                    a = (math.atan2(w, u) - notch) % math.tau
                    if a < 0.5 and d > 0.6:
                        continue
                    self.put(x + u, 0, z + w, rim if d > r - 1 else shade(pad, 1 - 0.04 * u))
            if i == 0 and variant:
                bud = hexc("#bff4ff" if blue else "#f6c9dc")
                self.put(x, 1, z, bud)
                self.put(x, 2, z, shade(bud, 1.1))

    # Cacti.

    def spines(self, x, z, low, high, width):
        """Pale spine tufts on the faces of a shaft."""
        for y in range(low + 2, high - 1, 4):
            for u, w in ((-1, 0), (width, width - 1)):
                self.put(x + u, y, z + w, hexc("#b9c98a"))

    def saguaro(self, variant):
        """A ribbed column with upturned arms."""
        green = hexc("#4e8c3a")
        h, width, arms, grows, branches = SAGUAROS[self.kind]
        h += grows * (variant % 2)
        arms += branches * (variant % 2)
        x = z = SIDE // 2 - width // 2
        self.column(x, z, 0, h, green, width, ribs=True)
        self.put(x, h, z, hexc("#e9c45a") if variant == 1 else shade(green, 1.15))
        self.spines(x, z, 0, h, width)
        for a in range(arms):
            # Arms grow sideways to the viewer of the variant, never straight at it.
            dx, dz = DIRECTIONS[(a * 4 + variant * 4) % 8]
            y = 3 + a * 2 + variant % 2
            u, w = (x + (width if dx > 0 else -1)) if dx else x, (z + (width if dz > 0 else -1)) if dz else z
            for k in range(2):
                self.put(u + dx * k, y, w + dz * k, shade(green, 0.95))
            # The upturned part starts at the elbow, level with the arm.
            for k in range(min(5, h - y)):
                self.put(u + dx * 2, y + k, w + dz * 2, shade(green, 1.02 + 0.02 * k))

    def prickly_pear(self, variant):
        """Oval flat pads stacked edge on edge, some tipped with fruit."""
        green, fruit = hexc("#5f9b45"), hexc("#d64f7a")
        tall = self.kind == "MedFlatCactus"
        pads = [(5, 0, 5, variant % 2)]
        if not tall:
            # A second pad on the ground, turned across the first, widens the low clump.
            pads.append((7, 0, 7, 1 - variant % 2))
        for _ in range(4 if tall else 2):
            x, y, z, axis = pads[self.rng.randrange(len(pads))]
            if y > (6 if tall else 2):
                continue
            pads.append((x + self.rng.choice((-1, 1)), y + 4, z + self.rng.choice((-1, 0, 1)), 1 - axis))
        for x, y, z, axis in pads:
            for u in range(-2, 2):
                for v in range(5):
                    # The pad is an ellipse; its outer ring is darker than the face.
                    e = (u + 0.5) ** 2 / 4 + (v - 2) ** 2 / 6.5
                    if e > 1:
                        continue
                    px, pz = (x + u, z) if axis else (x, z + u)
                    k = (1.05 + 0.03 * v - 0.05 * u) * (0.84 if e > 0.55 else 1)
                    self.put(px, y + v, pz, shade(green, k))
            if y > 0 and (x + z + variant) % 2 == 0:
                self.put(x, y + 5, z, fruit)

    def barrel_cactus(self, variant):
        """A squat ribbed barrel crowned with a ring of flowers."""
        green = hexc("#4d8a3c")
        r = 2.6 + 0.3 * variant
        self.blob((5.5, r - 0.2, 5.5), (r, r, r), green, ribs=6)
        top = round(2 * r - 0.4)
        bloom = hexc("#f0a43a" if variant % 2 else "#e85f8f")
        for d in DIRECTIONS[::2]:
            self.put(5 + d[0], top, 5 + d[1], bloom)
        self.put(5, top, 5, hexc("#f7e07a"))

    def round_cactus(self, variant):
        """Small spiny balls clustered together, one in flower."""
        green, spine = hexc("#5b9a46"), hexc("#e8e0bd")

        def spiny(u, y, w):
            """Spines dot the ball in a sparse diagonal lattice."""
            return spine if (u + y + w) % 4 == 0 else green

        for i, (x, z) in enumerate(self.scatter(1 + variant, 3, SIDE - 4, 4)):
            r = 1.8 if i == 0 else 1.3
            self.blob((x + 0.5, r, z + 0.5), (r, r, r), spiny)
            if i == 0:
                self.put(x, round(2 * r), z, hexc("#f06e9a"))

    # Fruit, fungi and hives.

    def apples(self, variant):
        """Fallen apples with stems, one with a leaf."""
        red, blush = hexc("#c9302c"), hexc("#e8b23e")
        for i, (x, z) in enumerate(self.scatter(1 + variant, 3, SIDE - 4, 4)):
            def skin(u, y, w, x=x):
                """The sunlit right cheek blushes yellow."""
                return mix(red, blush, 0.35) if u > x else red

            self.blob((x + 0.5, 1.4, z + 0.5), (1.5, 1.4, 1.5), skin)
            self.put(x, 3, z, hexc("#5a3a22"))
            if i == 0:
                self.put(x + 1, 3, z, hexc("#5b9a3a"))

    def pumpkin(self, variant):
        """A ribbed orange gourd with a curling stem and a vine leaf."""
        r = 3.0 + 0.4 * variant
        self.blob((5.5, 2.3, 5.5), (r, 2.4, r), hexc("#e2782a"), ribs=8)
        self.put(5, 5, 5, hexc("#6f6a2f"))
        self.put(5, 6, 5, hexc("#6f6a2f"))
        self.put(6, 6, 5, hexc("#7f7a36"))
        # The vine leaf grows from a stalk on the ground beside the gourd.
        self.put(9, 0, 9, mix(ROOT, TIP, 0.3))
        self.leaf(9, 0, 9, variant * 2, 3, broad=True)

    def cap(self, x, z, h, r, top, stalk, speckle=None, base=0):
        """A mushroom on `base` with a stalk `h` tall under a domed cap of radius `r`."""
        wide = r >= 2.5
        self.column(x, z, base, base + h, stalk, width=2 if wide else 1)
        rim = base + h
        cx, cz = x + (1 if wide else 0.5), z + (1 if wide else 0.5)
        # The darker gill layer sits under a narrower, sunlit dome.
        for y, radius in ((rim, r), (rim + 1, r - 1)):
            for u in range(math.floor(cx - radius), math.ceil(cx + radius)):
                for w in range(math.floor(cz - radius), math.ceil(cz + radius)):
                    if math.hypot(u + 0.5 - cx, w + 0.5 - cz) > radius:
                        continue
                    rgb = shade(top, 0.78) if y == rim else shade(top, 1.08 - 0.05 * (u - cx))
                    if speckle and y > rim and (u * 3 + w) % 5 == 0:
                        rgb = speckle
                    self.put(u, y, w, rgb)

    def mushrooms(self, variant):
        """A cluster of mushrooms in the species' colors, growing down for ceiling ones."""
        kind = self.kind
        top, stalk, speckle, tall, rocky = MUSHROOMS[kind]
        top, stalk = hexc(top), hexc(stalk)
        speckle = speckle and hexc(speckle)
        base = 0
        if rocky:
            self.rock(3.4, 1.6)
            base = 2
        count = 2 + (variant + (kind == "SewerMushroom")) % 3
        for i, (x, z) in enumerate(self.scatter(count, 2, SIDE - 4, 3)):
            h = self.rng.randint(*tall) + (2 if i == 0 else 0) - (1 if rocky else 0)
            r = (2.6 if i == 0 and kind != "CaveMushroom" else 1.6) + (0.4 if kind == "LushMushroom" else 0)
            self.cap(x, z, h, r, top, stalk, speckle, base)

    def beehive(self, variant):
        """Suspend a banded papery nest from a short woody attachment."""
        paper, band = hexc("#d9a54f"), hexc("#a66f2e")
        h = 3.2 + 0.4 * variant

        def banded(x, y, z):
            """Alternate layers of pale paper and darker bands."""
            return band if y % 2 else paper

        self.blob((5.5, h + 0.6, 5.5), (2.6, h, 2.6), banded)
        # Recess the entrance into the lower bands after flipping the volume.
        # A dark voxel outside the shell would read as a projecting peg.
        for y in (4, 5):
            self.cells.pop((5, y, 3))
            self.put(5, y, 4, hexc("#3a2414"))
        self.column(5, 5, 0, 1, hexc("#6b4d32"))

    # Hanging growth, drawn upright from the ceiling anchor.

    def liana(self, variant):
        """Bend between matching endpoints so repeated segments share a continuous stem."""
        # Vertical neighbors share the same pose. Each stem must span the full
        # cell and return to its own XZ position before the next segment begins.
        # Break vertical repetition with uneven gaps, mixed leaf sizes, and subtle buds.
        patterns = (
            (0, 2, 5, 7),
            (1, 3, 6, 8),
            (0, 4, 5, 8),
            (1, 2, 6, 8),
            (0, 3, 6, 8),
        )
        stem_dark, stem_light = hexc("#305528"), hexc("#4f7d3a")
        for i, (x, z) in enumerate(self.scatter(1 + variant % 2, 3, SIDE - 4, 4)):
            dx, dz = DIRECTIONS[(variant * 2 + 3 * i) % 8]
            # Vary sway start/end heights per stem so stacked blocks avoid a rigid bracket rhythm.
            sx0 = self.rng.randint(1, 3)
            sx1 = self.rng.randint(max(sx0 + 3, 6), 9)
            sz0 = self.rng.randint(2, 5)
            sz1 = self.rng.randint(max(sz0 + 2, 7), 10)
            stem = [
                (x + dx * (sx0 <= y < sx1), y, z + dz * (sz0 <= y < sz1))
                for y in range(UNITS)
            ]
            # Modulate stem tone along its length within the biome-tinted green ramp.
            phase = self.rng.uniform(0.0, math.tau)
            self.trail(
                stem,
                lambda idx, ph=phase: shade(
                    mix(stem_dark, stem_light, 0.5 + 0.45 * math.sin(idx * 0.9 + ph)),
                    self.rng.uniform(0.92, 1.08),
                ),
            )
            nodes = self.rng.choice(patterns)
            for j, y in enumerate(nodes):
                # Turn 135 degrees between consecutive nodes so leaves fan out instead of stacking.
                direction = (variant * 2 + 3 * j + 5 * i) % 8
                sx, sy, sz = stem[y]
                if y >= UNITS - 3 or j == len(nodes) - 1:
                    # Small 1-2 voxel leaflet or bud adds irregular silhouette detail near ends.
                    lx, lz = DIRECTIONS[direction]
                    bud_tone = mix(ROOT, TIP, self.rng.uniform(0.32, 0.78))
                    # Step along one axis first so every leaflet stays face-connected to the stem.
                    if lx:
                        self.put(sx + lx, sy, sz, shade(bud_tone, self.rng.uniform(0.84, 1.08)))
                    if lz:
                        self.put(sx + lx, sy, sz + lz, shade(bud_tone, self.rng.uniform(0.92, 1.15)))
                else:
                    # Arching leaf spray with varied length and occasional broad blade.
                    max_len = 3 if y >= UNITS - 4 else 4
                    length = self.rng.randint(2, max_len)
                    self.leaf(sx, sy, sz, direction, length, broad=(j == 1))

    def strands(self, variant):
        """Draw single-cell roots, thorny tangles and glowing threads."""
        kind = self.kind
        thorny = kind == "EnsnaringVines"
        bends = kind == "Root" or thorny
        body, tip, extra = STRANDS[kind]
        body, tip = hexc(body), hexc(tip)
        extra = extra and hexc(extra)
        for i, (x, z) in enumerate(self.scatter(3 + variant % 2, 2, SIDE - 3, 3)):
            length = self.rng.randint(6, 10)
            dx, dz = DIRECTIONS[(i * 3 + variant) % 8]
            points = []
            for y in range(length):
                if bends and y % 3 == 2:
                    x, z = x + dx, z + dz
                elif kind == "MycelBlue" and y % 4 == 3:
                    x, z = x - dx, z + dz
                points.append((x, y, z))
            self.trail(points, lambda y, length=length: mix(body, tip, y / length))
            # Side growth sticks out across the strand along one axis, sharing a face with it.
            side_x, side_z = (dz, 0) if dz else (0, -dx)
            for x, y, z in points:
                if kind == "Root" and y < 2:
                    self.put(x + 1, y, z, shade(body, 0.9))
                if extra and y % 2 == 1 and y < length - 1:
                    # Thorns on ensnaring vines and side threads on mycelium.
                    thorn = shade(extra, self.rng.uniform(0.88, 1.06)) if thorny else extra
                    self.put(x + side_x, y, z + side_z, thorn)
            if kind == "MycelBlue":
                self.put(x, length, z, hexc("#e8fbff"))

    def hanging_leaves(self, variant):
        """Broad jungle leaves fanning from short stems under the ceiling."""
        for i, (x, z) in enumerate(self.scatter(2 + variant % 2, 3, SIDE - 4, 3)):
            self.column(x, z, 0, 2, hexc("#4b6f2e"))
            for d in range(i % 2, 8, 2):
                self.leaf(x, 1, z, d + variant, self.rng.randint(3, 5), broad=True)

    def mold(self, variant):
        """A thick patchy film whose fuzzy strands hang down far enough to read from the side."""
        film, fuzz = hexc("#6f8a5a"), hexc("#c9d8b0")
        for x in range(1, SIDE - 1):
            for z in range(1, SIDE - 1):
                d = math.hypot(x - 5.5, z - 5.5) + self.rng.uniform(-1.2, 1.2)
                if d < 3.6 + variant * 0.5:
                    self.put(x, 0, z, shade(film, self.rng.uniform(0.8, 1.05)))
                    if d < 2.8 + variant * 0.5:
                        self.put(x, 1, z, shade(film, self.rng.uniform(0.9, 1.15)))
                    if self.rng.random() < 0.3:
                        # Strands thin out toward their pale, beaded tips.
                        length = self.rng.randint(2, 5)
                        for y in range(1, length + 1):
                            self.put(x, y, z, mix(film, fuzz, y / length))

    # Reef life.

    def stony_coral(self, variant):
        """Antler-like branches forking upward from a crusted base."""
        body = hexc(STONY_CORALS[variant % len(STONY_CORALS)])
        self.blob((5.5, 0.5, 5.5), (2.4, 1.0, 2.4), shade(body, 0.75))
        branches = [(5, 1, 5, d) for d in range(0, 8, 2)]
        while branches:
            x, y, z, d = branches.pop()
            start = (x, y, z)
            dx, dz = DIRECTIONS[(d + variant) % 8]
            path = []
            for step in range(self.rng.randint(2, 3)):
                y += 1
                if step % 2 == 0:
                    x, z = x + dx, z + dz
                if y >= UNITS:
                    break
                path.append((x, y, z))
            self.trail(path, lambda i, path=path: shade(body, 0.8 + path[i][1] * 0.03), anchor=start)
            x, y, z = path[-1] if path else start
            if y < 8 and self.rng.random() < 0.8:
                branches.append((x, y, z, d + 1))
                branches.append((x, y, z, d - 1))
            else:
                self.put(x, y + 1, z, shade(body, 1.25))

    def soft_coral(self, variant):
        """Soft lobes stacked into a mound, dotted with polyps."""
        body = hexc(SOFT_CORALS[variant % len(SOFT_CORALS)])

        def polyps(u, y, w):
            """Paler polyps dot the lobes."""
            return shade(body, 1.2) if (u + y * 2 + w) % 5 == 0 else body

        for i, (x, z) in enumerate(self.scatter(4, 2, SIDE - 4, 2)):
            h = (3.2 if i == 0 else 2.2) + self.rng.uniform(0, 1)
            self.blob((x + 0.5, h, z + 0.5), (1.6, h, 1.6), polyps)

    def sea_fan(self, variant):
        """A flat lattice fan spreading from a single stem."""
        body = hexc(SEA_FANS[variant % len(SEA_FANS)])
        for y in range(10):
            half = min(5, y // 2 + 1)
            # The upper fan bends one cell forward on odd variants.
            z = 5 + (variant % 2 if y > 6 else 0)
            for u in range(-half, half + 1):
                # Ribs radiate from the stem and cross-links join every other row.
                if u == 0 or (u * 2 + y) % 3 == 0 or (y % 3 == 0 and abs(u) < half) or abs(u) == half:
                    self.put(5 + u, y, z, shade(body, 0.85 + 0.03 * y - 0.03 * u))
            if z != 5:
                # The stem steps forward with the bend, keeping a face under the bent rows.
                self.put(5, y, 5, shade(body, 0.85 + 0.03 * y))

    def anemone(self, variant):
        """A squat column ringed by soft tentacles with pale tips."""
        body, tips = map(hexc, ANEMONES[variant % len(ANEMONES)])
        self.column(5, 5, 0, 3, shade(body, 0.85), width=2)
        for dx, dz in DIRECTIONS:
            # Each tentacle grows from the top rim of the column, curling outward.
            rim = (5 + (dx > 0), 2, 5 + (dz > 0))
            x, z = rim[0] + dx, rim[2] + dz
            tentacle = [(x + dx * (k // 2), 3 + k, z + dz * (k // 2)) for k in range(3)]
            self.trail(tentacle, lambda k: mix(body, tips, k / 2), anchor=rim)
        self.put(5, 3, 5, shade(body, 0.6))

    # Minerals.

    def crystals(self, variant):
        """Pointed prisms of the gem leaning out of a rock, darker at their roots."""
        dark, body, light = map(hexc, GEMS[self.kind])
        small = self.kind == "VeloriteFrag"
        self.rock(2.6 if small else 3.2, 1.4)
        for i, (x, z) in enumerate(self.scatter(3 + variant + small, 3, SIDE - 4, 2)):
            h = self.rng.randint(2, 4) if small else (9 - i * 2 + self.rng.randint(0, 1))
            dx, dz = (x > 5) - (x < 5), (z > 5) - (z < 5)
            width = 2 if h > 5 else 1

            def tone(y, u=0, v=0, h=h, i=i):
                """Dark at the root, the gem's body above and a bright tip."""
                t = y / h
                rgb = mix(dark, body, min(1, t * 1.6)) if t < 0.9 else light
                if self.kind == "Bloodstone" and (u + y + v * 2 + i) % 4 == 0:
                    rgb = light
                return shade(rgb, 1.08 - 0.1 * u)

            # Prisms root in the ground under the rock and lean outward with height, at most one
            # cell per layer so the tips stay smooth.
            axis, lean = [], 0
            for y in range(h + 1):
                lean = min(lean + 1, round((y / h) ** 2 * 2))
                axis.append((x + dx * lean, y, z + dz * lean))
            self.trail(axis, tone)
            for px, y, pz in axis:
                if y / h < 0.7:
                    for u, v in ((1, 0), (0, 1), (1, 1))[: 3 * (width - 1)]:
                        self.put(px + u, y, pz + v, tone(y, u, v))

    def ore(self, variant):
        """A rock studded with bright nuggets of the metal."""
        metal, host = map(hexc, ORES[self.kind])
        self.rock(2.8 + 0.4 * variant, 2.4, host)
        surface = [p for p in self.cells if (p[0], p[1] + 1, p[2]) not in self.cells or (p[0] - 1, p[1], p[2]) not in self.cells]
        self.rng.shuffle(surface)
        for x, y, z in surface[: 9 + 3 * variant]:
            rgb = metal
            if self.kind == "Copper" and (x + z) % 3 == 0:
                rgb = hexc("#5fae8e")
            self.put(x, y, z, shade(rgb, 1.08 if y > 1 else 0.92))

    def mud(self, variant):
        """A low wet mound with glossy puddles."""
        earth, wet = hexc("#5e4330"), hexc("#7e6a5a")

        def puddled(x, y, z):
            """Wet patches on the top of the mound."""
            return wet if y == 1 and (x * 2 + z) % 5 == 0 else earth

        self.blob((5.5, 0.4, 5.5), (4.2 - 0.4 * variant, 1.6, 3.6), puddled)
        for x, z in self.scatter(2, 3, SIDE - 4, 3):
            self.put(x, 1, z, hexc("#8f8270"))

    def grave(self, variant):
        """An earth mound with a rounded headstone or a wooden cross."""
        self.blob((5.5, 0.2, 6.5), (2.4, 1.6, 3.6), hexc("#6b4e35"))
        if variant == 0:
            for x in range(3, 9):
                for y in range(7):
                    if (y == 6 and x in (3, 4, 7, 8)) or (y == 5 and x in (3, 8)):
                        continue
                    self.put(x, y, 2, shade(STONE, 1.05 - 0.03 * (x - 3) + 0.02 * y))
            for x, y in ((5, 2), (5, 3), (5, 4), (5, 5), (4, 4), (6, 4)):
                self.put(x, y, 2, shade(STONE, 0.62))
        else:
            wood = hexc("#8a6a45")
            self.column(5, 2, 0, 7, wood)
            for x in (3, 4, 6, 7):
                self.put(x, 5, 2, shade(wood, 1.05))

    def frost(self):
        """Cool exposed foliage and dust only some of the upper faces with snow."""
        for (x, y, z), rgb in list(self.cells.items()):
            if rgb[1] > max(rgb[0], rgb[2]):
                color = mix(rgb, (107, 153, 174), 0.54)
                if (x, y + 1, z) not in self.cells and self.rng.random() < 0.62:
                    color = (210, 233, 248)
                self.put(x, y, z, color)

    def bounds(self):
        """Half-open XYZ extents shared with authoritative picking, independent of wind."""
        axes = tuple(zip(*self.cells))
        return [min(axis) for axis in axes] + [max(axis) + 1 for axis in axes]


# The growth habit of every species, called with the plant and its variant.
HABITS = {
    **dict.fromkeys(PETALS, Plant.flower),
    **dict.fromkeys(BLADES, Plant.grass),
    **dict.fromkeys(FRONDS, Plant.fronds),
    **dict.fromkeys(BUSHES, Plant.bush),
    **dict.fromkeys(ROOT_CROPS, Plant.root_crop),
    **dict.fromkeys(SAGUAROS, Plant.saguaro),
    **dict.fromkeys(MUSHROOMS, Plant.mushrooms),
    **dict.fromkeys(STRANDS, Plant.strands),
    **dict.fromkeys(GEMS, Plant.crystals),
    **dict.fromkeys(ORES, Plant.ore),
    "Bamboo": Plant.bamboo,
    "MeadowClover": Plant.meadow,
    "MeadowYarrow": Plant.meadow,
    "Coconut": Plant.coconut,
    "Seashells": Plant.seashells,
    "Lettuce": Plant.lettuce,
    "Corn": Plant.corn,
    "Tomato": Plant.tomato,
    "Welwitch": Plant.welwitch,
    "DeadBush": Plant.dead_bush,
    "LanternPlant": Plant.lantern_plant,
    "CeilingLanternPlant": Plant.lantern_plant,
    "LillyPads": Plant.lily_pads,
    "CavernLillypadBlue": Plant.lily_pads,
    "MedFlatCactus": Plant.prickly_pear,
    "ShortFlatCactus": Plant.prickly_pear,
    "BarrelCactus": Plant.barrel_cactus,
    "RoundCactus": Plant.round_cactus,
    "Apple": Plant.apples,
    "Pumpkin": Plant.pumpkin,
    "Beehive": Plant.beehive,
    "Liana": Plant.liana,
    "CeilingJungleLeafyPlant": Plant.hanging_leaves,
    "Mold": Plant.mold,
    "StonyCoral": Plant.stony_coral,
    "SoftCoral": Plant.soft_coral,
    "MermaidsFan": Plant.sea_fan,
    "SeaAnemone": Plant.anemone,
    "Mud": Plant.mud,
    "Grave": Plant.grave,
}
assert HABITS.keys() == KINDS.keys(), KINDS.keys() ^ HABITS.keys()
