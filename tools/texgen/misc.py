"""Everything else: water, glass, lamp, torch, loose stones, furnace, mining cracks, moon phases, the
sun and item sprites."""
import math
import random

from canvas import EDGE, Field, Image, Ramp, clamp01, hexc, mix, shade, stretch
from terrain import STONE, cobble, stone

N = EDGE
FRAMES = 32
# Grey water like vanilla: the biome tint colours it, and the alpha times the mcmeta opacity lets the bed show.
WATER = Ramp("#9e9e9e", "#a8a8a8", "#b2b2b2", "#bcbcbc", "#c8c8c8", "#d8d8d8", "#f0f0f0")
WATER_ALPHA = 126
FIRE = Ramp("#3a0e04", "#7a2207", "#b8420c", "#e2731a", "#f6a836", "#ffd77a", "#fff3c4")
EMBER = Ramp("#2a1008", "#5c1e0a", "#93330f", "#c95719")
IRON = Ramp("#2f3134", "#44474b", "#5d6166", "#7a7f84", "#9a9fa3", "#c1c5c7", "#e1e3e3")
DARK = (*hexc("#141210"), 255)


def water(frame, w=N):
    """One frame of a grey water surface: two noise layers drifting opposite ways so the loop is seamless."""
    rng = random.Random(60)
    a = Field(rng, [(4, 4, .5), (8, 8, .3), (16, 16, .2)], w, w)
    b = Field(rng, [(4, 4, .5), (8, 8, .5)], w, w)
    shift = frame * w / FRAMES

    def px(x, y):
        t = a.at(x + shift, y) * .6 + b.at(x - shift, y + shift) * .4
        return (*WATER.at(stretch(t, .35, .65) * .85 + .05)[:3], WATER_ALPHA)

    return Image.from_fn(px, w)


def flow(frame):
    """One frame of flowing water: streaks stretched down the slope, scrolling two texels a frame."""
    rng = random.Random(61)
    w = 2 * N
    a = Field(rng, [(4, 2, .4), (8, 4, .35), (16, 4, .25)], w, w)
    shift = frame * w / FRAMES
    return Image.from_fn(lambda x, y: (*WATER.at(stretch(a.at(x, y - shift), .3, .7) * .85 + .05)[:3], WATER_ALPHA), w)


def water_normal(size=128, strength=18.0):
    """Tileable ripple normal map for the water shaders, stored as linear data.

    RG hold the x and z components of an upward unit normal as 0.5 + 0.5 * n, and B the height
    the normals derive from, which modulates the shore foam. The periodic field makes every
    edge meet its opposite one, so the map tiles without seams.
    """
    field = Field(random.Random(62), [(4, 4, .45), (8, 8, .3), (16, 16, .15), (32, 32, .1)], size, size)
    height = [[field.at(x, y) for x in range(size)] for y in range(size)]

    def px(x, y):
        # Central differences wrap around the period; `strength` scales slopes to normals.
        dx = height[y][(x - 1) % size] - height[y][(x + 1) % size]
        dz = height[(y - 1) % size][x] - height[(y + 1) % size][x]
        nx, ny, nz = dx * strength, 2.0, dz * strength
        length = math.sqrt(nx * nx + ny * ny + nz * nz)
        red, green = (round(255 * clamp01(0.5 + 0.5 * v / length)) for v in (nx, nz))
        return red, green, round(255 * height[y][x]), 255

    return Image.from_fn(px, size)


def glass():
    """Clear pane in a thin pale frame with two diagonal glints."""
    img = Image()
    frame = Ramp("#7f9393", "#a3b6b5", "#c7d6d4", "#e6efee")
    for k in range(N):
        for a, b, lit in ((k, 0, 1), (0, k, 1), (k, N - 1, 0), (N - 1, k, 0)):
            img.set(a, b, frame.at(.65 + .3 * lit))
    for k in range(1, N - 1):
        img.set(k, 1, frame.at(.4))
        img.set(1, k, frame.at(.4))
    for x0, length in ((6, 6), (10, 3), (20, 5)):
        for k in range(length):
            img.set(x0 + k, x0 + 6 - k + (x0 > 15) * 8, (*hexc("#e9f2f1"), 150))
    return img


def lamp():
    """An amber glass lantern panel behind a dark iron lattice."""
    rng = random.Random(62)
    glow = Ramp("#9a4a12", "#c4661c", "#e08a2c", "#f2ad48", "#fbcf74", "#ffe9ad")
    f = Field(rng, [(2, 2, .6), (4, 4, .4)])

    def px(x, y):
        edge = min(x, y, N - 1 - x, N - 1 - y)
        if edge < 3:
            return IRON.at(.2 + .3 * (edge == 1) + .15 * (x < 3 or y < 3))
        if x in (15, 16) or y in (15, 16):
            return IRON.at(.25 + .2 * (x == 15 or y == 15))
        # Glass glows brightest at each pane's centre.
        cx, cy = (x - 3) % 12.5 - 6, (y - 3) % 12.5 - 6
        t = 1 - math.hypot(cx, cy) / 9 + (f.at(x, y) - .5) * .4
        return glow.at(clamp01(t) * .85 + .1 - (.1 if edge == 3 else 0))

    return Image.from_fn(px)


def torch():
    """A wooden stick whose top is a burning wrap, in the column the torch model samples (x 14..18, y 8..32)."""
    img = Image()
    stick = Ramp("#3d2a1a", "#57402a", "#73583a", "#8c6f4a")
    for y in range(8, N):
        for x in range(14, 18):
            if y < 12:
                c = FIRE.at(1 - (y - 8) * .12 - (x in (14, 17)) * .2)
            elif y < 15:
                c = EMBER.at(.9 - (y - 12) * .3 - (x == 17) * .2)
            else:
                c = stick.at(.75 - (x - 14) * .2 + (y % 5 == 0) * .1)
            img.set(x, y, c)
    return img


# A weathered field stone, a little warmer and lighter than bedrock.
ROCK = Ramp("#5d5852", "#6b665f", "#78736b", "#857f76", "#928c82", "#a09a8f", "#aea89c")
# Dark flint: near-black body, blue-grey sheen and pale cortex where the edge flaked.
FLINT = Ramp("#1d1d21", "#28282d", "#34353b", "#43454c", "#565961", "#6c7079", "#8a8e95")


def rock():
    """A rounded pebble's face: stone grain on the warmer field-stone ramp, lit from the top-left."""
    img = stone(41, ROCK)
    return Image.from_fn(lambda x, y: shade(img.get(x, y), 1.08 - (x + y) / N * .12))


def flint():
    """Dark flint with the ripples of conchoidal fracture around a few strike points and pale
    edges where flakes broke away."""
    rng = random.Random(43)
    f = Field(rng, [(8, 8, .4), (16, 16, .6)])
    strikes = [(rng.uniform(0, N), rng.uniform(0, N)) for _ in range(3)]

    def px(x, y):
        d = min(math.hypot(x - sx, y - sy) for sx, sy in strikes)
        ripple = .5 + .5 * math.cos(d * 1.3)
        t = .18 + ripple * .22 + (f.at(x, y) - .5) * .3 - (x + y) / N * .08
        return FLINT.at(t + rng.uniform(-.03, .03))

    img = Image.from_fn(px)
    for _ in range(10):
        x, y = rng.randrange(N), rng.randrange(N)
        for k in range(rng.randint(2, 4)):
            img.set(x + k, y, FLINT.at(.85 - k * .1))
    return img


def furnace():
    """Rough stone furnace: a front with a fire mouth (lit or dark), plain sides, and a top with a vent."""
    face = cobble(70, courses=4)
    side = cobble(71, courses=4)
    top = cobble(72, courses=4)
    rim = Ramp("#2b2926", "#3a3733", "#4d4944", "#615c56")

    def mouth(img, frame):
        """An arched opening in the lower half, with coals and flames when `frame` is a lit frame."""
        out = img.copy()
        for y in range(12, 28):
            for x in range(7, 25):
                dx = (x - 15.5) / 9
                arch = 12 + 6 * (1 - math.sqrt(max(0, 1 - dx * dx)))
                if y < arch - 1 or y > 27:
                    continue
                if y < arch + 1 or x in (7, 24) or y == 27:
                    out.set(x, y, rim.at(.6 if y < arch + 1 else .3))
                    continue
                if frame is None:
                    out.set(x, y, mix(DARK, rim.at(0), (27 - y) / 30))
                    continue
                rng = random.Random(x * 97 + y * 13 + frame * 7)
                heat = (y - arch) / (27 - arch)
                flicker = math.sin(x * 1.3 + frame * 2.1 + y * .4) * .15
                if y > 23:
                    out.set(x, y, EMBER.at(.5 + rng.uniform(0, .5)) if rng.random() < .7 else FIRE.at(.6))
                else:
                    out.set(x, y, FIRE.at(clamp01(heat * .9 + flicker + rng.uniform(-.1, .1))))
        for x in range(6, 26):  # stone lintel over the mouth
            out.set(x, 10, STONE.at(.85))
            out.set(x, 11, STONE.at(.35))
        return out

    def vent(img, lit):
        """A grate in the top, glowing from below when lit."""
        out = img.copy()
        for y in range(11, 21):
            for x in range(11, 21):
                bar = (x - 11) % 3 == 0 or y in (11, 20) or x == 20
                if bar:
                    out.set(x, y, IRON.at(.35 + .2 * (y == 11)))
                else:
                    out.set(x, y, FIRE.at(.45 + (y - 11) * .03) if lit else DARK)
        return out

    def warm(img):
        """Side stones glowing faintly near the fire."""
        out = img.copy()
        for y in range(18, N):
            for x in range(N):
                c = img.get(x, y)
                out.set(x, y, mix(c, (*hexc("#d27a3a"), 255), (y - 18) / 14 * .18))
        return out

    return {
        "furnace_front": mouth(face, None),
        "furnace_front_on": Image.stack([mouth(face, 0), mouth(face, 1)]),
        "furnace_side_off": side,
        "furnace_side_on": warm(side),
        "furnace_top_off": vent(top, False),
        "furnace_top_on": vent(top, True),
    }


def cracks():
    """Ten nested crack stages: a branching network grown from the centre, each stage a superset."""
    rng = random.Random(80)
    order = []
    seen = set()
    tips = [(16.0, 16.0, rng.uniform(0, 2 * math.pi)) for _ in range(4)]
    tips = [(x, y, k * math.pi / 2 + rng.uniform(-.4, .4)) for k, (x, y, _) in enumerate(tips)]
    while len(order) < 260 and tips:
        x, y, a = tips.pop(0)
        a += rng.uniform(-.5, .5)
        nx, ny = x + math.cos(a), y + math.sin(a)
        if not (0 <= nx < N and 0 <= ny < N):
            continue
        key = (round(nx), round(ny))
        if key not in seen:
            seen.add(key)
            order.append(key)
        tips.append((nx, ny, a))
        if rng.random() < .09:
            tips.append((nx, ny, a + rng.choice((-1, 1)) * rng.uniform(.6, 1.2)))
    stages = {}
    for k in range(10):
        img = Image()
        for x, y in order[:round(len(order) * (k + 1) / 10)]:
            img.set(x, y, (24, 18, 14, 255))
        stages[f"destroy_stage_{k}"] = img
    return stages


def moon_phases():
    """Eight 64-texel phase cells in vanilla order: full, waning, new at index 4, then waxing."""
    rng = random.Random(90)
    cell, radius = 64, 22
    surface = Ramp("#5d6066", "#7d8087", "#9da0a6", "#bdbfc3", "#dcdde0", "#f2f2f3")
    f = Field(rng, [(4, 4, .5), (8, 8, .5)], 64, 64)
    craters = [(rng.uniform(-14, 14), rng.uniform(-14, 14), rng.uniform(2, 5)) for _ in range(9)]
    img = Image(cell * 4, cell * 2)
    for phase in range(8):
        # Lit fraction of the disc from the right (waning) or left (waxing); the terminator is an ellipse.
        lit = math.cos(phase * math.pi / 4)
        ox, oy = (phase % 4) * cell + cell // 2, (phase // 4) * cell + cell // 2
        for y in range(-radius, radius):
            for x in range(-radius, radius):
                px, py = x + .5, y + .5
                if math.hypot(px, py) > radius:
                    continue
                t = stretch(f.at(px, py), .3, .7) * .4 + .5
                for cx, cy, r in craters:
                    d = math.hypot(px - cx, py - cy)
                    if d < r:
                        t -= .25 if d < r - 1 else -.1
                half = math.sqrt(max(0, radius * radius - py * py))
                edge = lit * half
                shown = px > -edge if phase <= 4 else px < edge
                if phase == 4:
                    shown = False
                colour = surface.at(t) if shown else shade(surface.at(t * .3), .25)
                img.put(ox + x, oy + y, colour)
    return img


def sun():
    """The classic sky's sun: a square of warm white, brightest at its core, whose outer four
    texels darken toward the rim. The sky adds it, so black is clear."""
    glow = Ramp("#3a2a10", "#8a6420", "#d9a845", "#f6d98a", "#fff1c8", "#fffbef")
    rng = random.Random(30)
    img = Image()
    for y in range(N):
        for x in range(N):
            # Distance from the rim, in texels, by the nearer of the two axes.
            rim = min(x, y, N - 1 - x, N - 1 - y)
            core = 1 - math.hypot(x - N / 2 + .5, y - N / 2 + .5) / N
            t = clamp01(rim / 4) * .55 + core * .45 + rng.uniform(-.03, .03)
            img.set(x, y, glow.at(clamp01(t)))
    return img


def item(fn, seed):
    """A sprite drawn by `fn(img, rng)`, then outlined in a dark rim like the tool icons."""
    img = Image()
    fn(img, random.Random(seed))
    img.outline((*hexc("#1c1612"), 255))
    return img


def blob(img, rng, cx, cy, rx, ry, ramp):
    """A lumpy ellipse lit from the upper left."""
    for y in range(N):
        for x in range(N):
            ang = math.atan2(y - cy, x - cx)
            r = 1 + math.sin(ang * 3) * .08 + math.sin(ang * 5 + 1) * .06
            d = math.hypot((x - cx) / rx, (y - cy) / ry)
            if d < r:
                light = .55 - ((x - cx) / rx + (y - cy) / ry) * .3 + (1 - d) * .2
                img.set(x, y, ramp.at(clamp01(light + rng.uniform(-.12, .12))))


def items():
    """Flat item sprites for the materials."""
    coal = Ramp("#0e0d0c", "#1a1816", "#262320", "#36322e", "#4c4741", "#77716a")
    charcoal = Ramp("#120f0c", "#1f1a16", "#2d2620", "#3d332b", "#54483d")
    rust = Ramp("#4b2a1c", "#6a3a26", "#8a4f33", "#a76a48", "#c08867", "#d6aa8c")
    wood = Ramp("#3d2a1a", "#57402a", "#73583a", "#8c6f4a", "#a3865c")

    def coal_fn(img, rng):
        blob(img, rng, 13, 18, 9, 7, coal)
        blob(img, rng, 20, 13, 7, 6, coal)
        for _ in range(8):  # glassy facets
            img.put(rng.randint(9, 23), rng.randint(9, 22), coal.at(1))

    def charcoal_fn(img, rng):
        for k, (y0, x0) in enumerate(((9, 7), (15, 10), (21, 6))):
            for y in range(y0, y0 + 5):
                for x in range(x0, x0 + 17 - k * 2):
                    grain = (x + k * 3) % 4 == 0
                    img.set(x, y, charcoal.at(.75 - (y - y0) * .15 - grain * .3 + rng.uniform(-.05, .05)))
            for y in range(y0, y0 + 5):  # sawn end showing rings
                img.set(x0 + 17 - k * 2, y, charcoal.at(.9 - (y - y0) * .1))

    def iron_ingot_fn(img, rng):
        for y in range(11, 23):
            inset = max(0, 14 - y) * 1
            for x in range(5 + inset + (y - 11) // 4, 27 - inset - (y - 11) // 4):
                top = y < 15
                img.set(x, y, IRON.at((.95 if top else .55) - (x - 5) * .01 - (y - 15) * .03 * (not top)
                                       + rng.uniform(-.03, .03)))
        for x in range(8, 24):
            img.set(x, 15, IRON.at(.35))

    def raw_iron_fn(img, rng):
        blob(img, rng, 15, 17, 9, 8, rust)
        for _ in range(10):  # metallic glints in the ore
            x, y = rng.randint(10, 21), rng.randint(12, 22)
            img.set(x, y, IRON.at(.85))
            img.set(x + 1, y, IRON.at(.6))

    def stick_fn(img, rng):
        for k in range(24):
            x, y = 5 + k, 27 - k
            for j in range(2):
                img.set(x + j, y, wood.at(.8 - j * .35 - (k % 6 == 0) * .15 + rng.uniform(-.05, .05)))
        for x, y in ((18, 13), (19, 12), (20, 12)):  # a twig stub
            img.set(x, y - 1, wood.at(.6))

    return {
        "coal": item(coal_fn, 100),
        "charcoal": item(charcoal_fn, 101),
        "iron_ingot": item(iron_ingot_fn, 102),
        "raw_iron": item(raw_iron_fn, 103),
        "stick": item(stick_fn, 104),
    }

