"""Cross-model plants for meadows, woodland and riverbanks.

Plants follow Vintage Story's dense look: many overlapping curved blades of varied length,
drawn back to front so near blades are brighter, dark at the root and lit toward the tip.
Tinted plants are grey, like the grass block; the biome tint colours them. Reeds are
painted in colour so their brown seed heads survive. A short-cross
model samples only rows 8..32, so short plants stay inside that band.
"""
import math
import random

from canvas import EDGE, Image, Ramp, clamp01, line, shade
from terrain import GRASS_TINT

N = EDGE
# Wider than the grass block's ramp: deep shade between blades, bright sunlit tips.
PLANT_GREEN = Ramp("#1f3117", "#2a401d", "#365124", "#43622b", "#527434", "#62863d", "#759848", "#8aab56",
                   "#a0be68")
GREY = PLANT_GREEN.grey_for(GRASS_TINT)
# Cattail seed heads: velvety brown, lit on the left.
CATTAIL = Ramp("#2e1d12", "#43291a", "#5a3722", "#70462c", "#875737")
STRAW = Ramp("#5e4a2c", "#735b35", "#89703f", "#9f854b", "#b39a5a", "#c6ae6c", "#d6c182")
SEED = Ramp("#4e3a20", "#664c29", "#7e6034", "#977441", "#ad8a52")
STEM = Ramp("#24391b", "#2f4a22", "#3b5a29", "#4a6c31", "#5a7e3a", "#6b8f45")
PETAL = Ramp("#5a0f10", "#7a1615", "#9a1f1a", "#b82c22", "#d0402c", "#e2603e", "#ef8a5c")
CLOVER = Ramp("#263d28", "#354e32", "#466344", "#58794f", "#718b5c", "#8d9f73", "#a4b588")
FLORETS = Ramp("#837960", "#ac997a", "#c8b99a", "#dfd0b0", "#ebe3c9")


class Blade:
    """A curved, tapering blade: a quadratic curve from its root to its tip."""

    def __init__(self, root, height, lean, bend, width):
        self.root, self.height, self.lean, self.bend, self.width = root, height, lean, bend, width

    def point(self, t):
        """Position at fraction `t` from root to tip; `bend` pushes the middle sideways."""
        x = self.root[0] + self.lean * t * t + self.bend * t * (1 - t) * 2
        return x, self.root[1] - self.height * t

    def draw(self, img, ramp, depth, rng):
        """Plots the blade; `depth` 0 (back) to 1 (front) lifts its brightness."""
        steps = max(2, round(self.height * 2.5))
        for k in range(steps + 1):
            t = k / steps
            x, y = self.point(t)
            w = self.width * (1 - t) ** .7
            for j in range(max(1, round(w))):
                light = .02 + .5 * t ** .8 + .4 * depth + (.1 if j == 0 else -.1)
                img.put(round(x) + j, round(y), ramp.at(clamp01(light + rng.uniform(-.04, .04))))


def meadow(seed, top, count, lean, ramp=GREY, bottom=N - 1, spread=(1, N - 2), widths=(1.5, 2, 2, 2.5, 3)):
    """A dense tuft: `count` blades reaching up to row `top`, sorted back to front."""
    rng = random.Random(seed)
    img = Image()
    blades = []
    for _ in range(count):
        height = rng.uniform(.35, 1) * (bottom - top)
        x = rng.uniform(*spread)
        # Taller blades lean further, and every blade bows a little against its lean.
        tilt = rng.uniform(*lean) * height / (bottom - top)
        blades.append((rng.random(), Blade((x, bottom), height, tilt, -tilt * rng.uniform(.1, .4),
                                           rng.choice(widths))))
    for depth, blade in sorted(blades, key=lambda b: b[0]):
        blade.draw(img, ramp, depth, rng)
    return img


def fern(seed=40):
    """Arching fronds from one crown, each a midrib with dense slanted leaflets shrinking to the tip."""
    rng = random.Random(seed)
    img = Image()
    fronds = [(a + rng.uniform(-5, 5), rng.uniform(.75, 1)) for a in (-70, -48, -25, -6, 14, 34, 55, 74)]
    for angle, reach in sorted(fronds, key=lambda f: -abs(f[0])):
        depth = 1 - abs(angle) / 90
        a0 = math.radians(angle)
        x, y = 16.0, N - 1.0
        steps = round(28 * reach)
        for k in range(steps):
            t = k / steps
            # The frond leaves the crown steeply and droops toward its tip.
            heading = a0 * (.45 + 1.1 * t)
            x += math.sin(heading) * .95
            y -= math.cos(heading) * .95
            img.put(round(x), round(y), GREY.at(.1 + .25 * t + .15 * depth))
            if t > .08 and k % 3 != 2:
                leaf = (1 - t) * 4 + .6
                for side in (-1, 1):
                    # Leaflets sweep forward, toward the frond tip.
                    la = heading + side * 1.05
                    for j in range(1, round(leaf) + 1):
                        lx = x + math.sin(la) * j
                        ly = y - math.cos(la) * j + j * .25
                        lit = .3 + .3 * t + .25 * depth + (.12 if side < 0 else -.08) + j * .04
                        img.put(round(lx), round(ly), GREY.at(clamp01(lit + rng.uniform(-.05, .05))))
    return img


def reed(seed=41):
    """Cattail reeds in colour: long flat leaves arching out, with stiff stems carrying brown seed heads."""
    rng = random.Random(seed)
    img = meadow(seed, 3, 18, (-9, 9), PLANT_GREEN, spread=(5, N - 6))
    for x in (9, 17, 24):
        x += rng.randint(-1, 1)
        head = rng.randint(1, 6)
        for y in range(head + 7, N):
            img.put(x, y, PLANT_GREEN.at(.45 + .1 * (y % 4 == 0)))
        img.put(x, head - 1, PLANT_GREEN.at(.5))
        img.put(x, head, PLANT_GREEN.at(.5))
        for y in range(head + 1, head + 7):  # sausage-shaped seed head, darker than the leaves
            for j in (-1, 0, 1):
                img.put(x + j, y, CATTAIL.at(.45 + .4 * (j == -1) - .3 * (j == 1) + .1 * (y == head + 1)))
    return img


def seed_grass(seed=42):
    """Dry straw stalks with drooping oat-like panicles; not tinted."""
    rng = random.Random(seed)
    img = meadow(seed, 14, 10, (-5, 5), STRAW, widths=(1, 1.5))
    for _ in range(6):
        x = rng.uniform(4, N - 5)
        height = rng.uniform(22, 29)
        stalk = Blade((x, N - 1), height, rng.uniform(-4, 4), 0, 1)
        stalk.draw(img, STRAW, .8, rng)
        for k in range(5):  # spikelets hanging alternately off the upper stalk
            t = .74 + k * .06
            sx, sy = stalk.point(t)
            side = 1 if k % 2 else -1
            for j in range(1, 3):
                img.put(round(sx + side * j), round(sy + j), SEED.at(.85 - j * .25 - k * .04))
    return img


def poppy(seed=43):
    """A red poppy with overlapping petals, a dark centre, a bud and serrated leaves, in rows 8..32."""
    rng = random.Random(seed)
    img = meadow(seed, 18, 7, (-4, 4), STEM, spread=(8, 24))
    stem = Blade((16, N - 1), 18, 2, -1.5, 1)
    stem.draw(img, STEM, .9, rng)
    bud = Blade((15, N - 1), 13, -4, 1, 1)
    bud.draw(img, STEM, .7, rng)
    bx, by = bud.point(1)
    for dx, dy, c in ((0, 0, .4), (1, 0, .6), (0, -1, .7), (1, -1, .5), (0, 1, .3)):
        img.put(round(bx) + dx, round(by) + dy, PETAL.at(c) if dy < 1 else STEM.at(.5))
    cx, cy = stem.point(1)
    cx, cy = round(cx), round(cy) - 3
    # Four petals around the centre, each a lit disc; the back pair is darker.
    for px, py, r, lift in ((-3, -1, 3.2, -.2), (3, -1, 3.2, -.25), (-2, 1, 3.4, .1), (2, 1, 3.4, .05)):
        for y in range(-4, 5):
            for x in range(-4, 5):
                d = math.hypot(x, y)
                if d <= r:
                    light = .55 + lift - (x + y) * .06 + (1 - d / r) * .15
                    img.put(cx + px + x, cy + py + y, PETAL.at(clamp01(light + rng.uniform(-.04, .04))))
    for x, y in ((0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)):
        img.put(cx + x, cy + y, shade(PETAL.at(0), .45))  # dark centre with a stamen ring
    for x, y in ((-1, -1), (1, -1), (-1, 1), (1, 1)):
        img.put(cx + x, cy + y, shade(PETAL.at(0), .7))
    return img


def clover(seed, flowering=False):
    """Paints low, overlapping three-leaf fans, with occasional white blooms above the leaves."""
    rng = random.Random(seed)
    img = Image()
    # Each fan has three round leaflets and a pale V along each folded blade.
    leaf = ("   343   ", "   251   ", "243 2 342", "254121452", " 2212122 ", "   111   ")
    for x in (3, 16, 26, 10, 22, 6, 17, 28):
        x += rng.randint(-1, 1)
        y = rng.randint(18, 25)
        root = x + rng.randint(-4, 4)
        line(img, root, N - 1, x, y + 4, lambda t: CLOVER.at(.1 + .25 * t), put=True)
        lift = rng.uniform(-.08, .12)
        for dy, row in enumerate(leaf):
            for dx, value in enumerate(row):
                if value != " ":
                    img.put(x + dx - 4, y + dy, CLOVER.at(int(value) / 7 + lift))
    if flowering:
        x, y = 20, 16
        line(img, x - 3, N - 1, x, y + 3, lambda t: CLOVER.at(.3 + .4 * t), put=True)
        for dy, row in enumerate((" 34 ", "2433", "3242", " 11 ")):
            for dx, value in enumerate(row):
                if value != " ":
                    img.put(x + dx - 2, y + dy, FLORETS.at(int(value) / 4))
    return img


def yarrow(seed=55):
    """Flat-topped ivory flower heads on branching stalks above feathery basal leaves."""
    rng = random.Random(seed)
    img = Image()
    for dx in (-12, -7, 9, -2, 12, 5):
        blade = Blade((16, N - 1), rng.uniform(7, 12), dx, dx * .3, 1)
        blade.draw(img, STEM, .4, rng)
        for k in range(1, 6):
            x, y = blade.point(k / 7)
            # Short, opposed divisions make the leaves read as fern-like at close range.
            for side in (-1, 1):
                img.put(round(x) + side, round(y) - 1, STEM.at(.38 + k * .06))
                if k < 4:
                    img.put(round(x) + 2 * side, round(y) - 2, STEM.at(.51 + k * .06))
    for x, top in ((7, 14), (21, 12), (15, 9)):
        stem = Blade((16, N - 1), N - 5 - top, x - 16, rng.uniform(-3, 3), 1)
        stem.draw(img, STEM, .65, rng)
        for dx in (-3, 0, 3):
            y = top + int(dx != 0) + rng.randint(0, 1)
            line(img, x, top + 4, x + dx, y, lambda t: STEM.at(.47 + .35 * t), put=True)
            for ox, oy, light in ((-1, 0, .85), (0, -1, 1.), (0, 0, .65), (1, 0, .8), (0, 1, .35)):
                img.put(x + dx + ox, y + oy, FLORETS.at(light - rng.uniform(0, .18)))
    return img


def tussock(seed=56):
    """A fan of fine hairgrass blades that arch back down on the outside of the tussock."""
    rng = random.Random(seed)
    img = Image()
    for blade in range(32):
        depth = blade / 31
        root = rng.uniform(10, 21)
        lean = rng.uniform(-15, 15)
        height = rng.uniform(11, 28) - .15 * abs(lean)
        droop = abs(lean) * rng.uniform(.5, .85)
        for step in range(55):
            t = step / 54
            x = round(root + lean * t ** 1.7)
            y = round(N - 1 - height * t * (2 - t) + droop * t ** 3)
            light = .1 + .35 * depth + .38 * t
            img.put(x, y, GREY.at(light))
            if t < .58:
                img.put(x + 1, y, GREY.at(light - .13))
    return img


def textures():
    """Every plant texture by block texture name."""
    return {
        "grass_plant": meadow(44, 1, 34, (-4, 4)),
        "grass_plant_bent": meadow(45, 4, 34, (5, 11)),
        "short_grass": meadow(46, 9, 26, (-3, 3)),
        "short_grass_bent": meadow(47, 11, 26, (4, 8)),
        "meadow_clover": clover(53),
        "meadow_clover_bloom": clover(54, flowering=True),
        "meadow_yarrow": yarrow(),
        "meadow_tussock": tussock(),
        "fern": fern(),
        "reed": reed(),
        "seed_grass": seed_grass(),
        "poppy": poppy(),
    }
