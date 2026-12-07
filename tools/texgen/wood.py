"""Wooden textures: planks, logs, leaves, the crafting table, the chest and tool parts."""
import itertools
import math
import random

from canvas import EDGE, Field, Image, Ramp, hexc, line, shade, stretch

N = EDGE
WOOD = Ramp("#4e3825", "#5b422c", "#664b32", "#715439", "#7d5e41", "#8a6949")
BARK = Ramp("#2f2419", "#3b2d20", "#473627", "#53402e", "#604b36", "#6d563e")
RINGS = Ramp("#7d6042", "#8b6c4b", "#987955", "#a6865f", "#b2936a")
BIRCH = Ramp("#a9a397", "#bdb7aa", "#cdc8bb", "#dbd6ca", "#e7e3d8", "#f1eee6")
BIRCH_MARK = Ramp("#26221e", "#3a342e", "#544c44")
BIRCH_RINGS = Ramp("#a68d68", "#b49b74", "#c2aa82", "#cfb88f", "#dac59d")
LEAF = Ramp("#2b4220", "#355026", "#3f5d2b", "#4a6b31", "#577a37", "#658a40")
BIRCH_LEAF = Ramp("#3a4a25", "#46592c", "#536833", "#61783b", "#708944", "#80984f")
IRON_BAND = Ramp("#2a2b2d", "#3b3d40", "#505357", "#686c70", "#868a8d")
DARK_SEAM = (*hexc("#3a2a1e"), 255)


def planks(seed=8, ramp=WOOD, bounds=(0, 11, 22, 32)):
    """Three horizontal boards with long grain, an occasional knot and staggered butt joints."""
    rng = random.Random(seed)
    img = Image()
    for b in range(len(bounds) - 1):
        f = Field(rng, [(2, 16, .55), (4, 32, .3), (8, 32, .15)])
        lift = rng.uniform(-.16, .14)
        joint = rng.randrange(N)
        top, bottom = bounds[b], bounds[b + 1]
        knot = (rng.randrange(N), rng.randint(top + 3, bottom - 4)) if rng.random() < .6 else None
        for y in range(top, bottom):
            for x in range(N):
                t = stretch(f.at(x, y)) * .7 + .15 + lift
                if knot:
                    d = math.hypot((x - knot[0] + N / 2) % N - N / 2, (y - knot[1]) * 1.8)
                    if d < 4.5:
                        t = .3 + .35 * (math.sin(d * 2.2) * .5 + .5) - (d < 1.2) * .25
                c = ramp.at(t)
                if y == bottom - 1:
                    c = DARK_SEAM
                elif y == top:
                    c = shade(c, 1.1)
                elif y == bottom - 2:
                    c = shade(c, .9)
                if x == joint:
                    c = (*hexc("#3f2e21"), 255)
                elif x == (joint + 1) % N:
                    c = shade(c, 1.08)
                img.set(x, y, c)
    return img


def bark(seed=9):
    """Oak bark: deep vertical ridges, each lit on its left flank."""
    rng = random.Random(seed)
    f = Field(rng, [(8, 2, .5), (16, 4, .3), (32, 8, .2)])
    g = Field(rng, [(4, 4, 1)])

    def ridge(x, y):
        return stretch(f.at(x + g.at(x, y) * 3, y), .32, .68)

    return Image.from_fn(lambda x, y: BARK.at(ridge(x, y) * .75 + .1 + max(0, ridge(x + 1, y) - ridge(x, y)) * .3
                                              + rng.uniform(-.05, .05)))


def birch_bark(seed=20):
    """Birch bark: pale papery bands with dark horizontal lenticels and a few black scars."""
    rng = random.Random(seed)
    f = Field(rng, [(2, 8, .5), (4, 16, .3), (8, 32, .2)])
    img = Image.from_fn(lambda x, y: BIRCH.at(stretch(f.at(x, y)) * .6 + .35 + rng.uniform(-.06, .06)))
    for _ in range(16):  # lenticels: short horizontal dashes
        x, y, length = rng.randrange(N), rng.randrange(N), rng.randint(2, 6)
        for k in range(length):
            img.set(x + k, y, BIRCH_MARK.at(.5 + .5 * (k in (0, length - 1))))
        for k in range(length):
            img.set(x + k, y + 1, shade(img.get(x + k, y + 1), .85))
    for _ in range(3):  # wide scars where branches fell
        x, y, w = rng.randrange(N), rng.randrange(N), rng.randint(4, 7)
        for k in range(w):
            for j in range(2 + (0 < k < w - 1)):
                img.set(x + k, y + j, BIRCH_MARK.at(rng.uniform(0, .5)))
    return img


def log_top(seed, rim, rings, cambium=.35):
    """A sawn log end: wobbly growth rings inside a band of `rim` bark."""
    rng = random.Random(seed)
    f = Field(rng, [(4, 4, .6), (8, 8, .4)])

    def px(x, y):
        cx, cy = x - 15.5, y - 15.5
        edge = max(abs(cx), abs(cy))
        if edge > 13.5:
            return rim.get(x, y)
        d = math.hypot(cx, cy) + (f.at(x, y) - .5) * 3
        t = .3 + (math.sin(d * 1.45) * .5 + .5) * .45 + rng.uniform(-.06, .06) - (d < 1.5) * .2
        if edge > 12.5:
            t -= cambium  # cambium line under the bark
        return rings.at(t)

    return Image.from_fn(px)


def foliage(seed, ramp, count=110):
    """A canopy: shadowed inner leaves with see-through gaps, then many lit pointed leaves."""
    rng = random.Random(seed)
    img = Image()
    f = Field(rng, [(4, 4, 1)])
    for y in range(N):
        for x in range(N):
            if f.at(x, y) > .22 or rng.random() < .6:
                img.set(x, y, ramp.at(rng.uniform(0, .18)))
    for _ in range(count):
        cx, cy = rng.uniform(0, N), rng.uniform(0, N)
        ang = rng.uniform(0, math.pi)
        base = rng.uniform(.35, .7)
        for t in range(-2, 3):
            for s in (-1, 0, 1):
                if abs(s) == 1 and abs(t) == 2:
                    continue
                x = round(cx + math.cos(ang) * t - math.sin(ang) * s * .8)
                y = round(cy + math.sin(ang) * t + math.cos(ang) * s * .8)
                img.set(x, y, ramp.at(base + (.2 if s < 0 else -.15 if s > 0 else 0)))
    return img


def framed(img, ramp, width=2):
    """Darkened bevelled border, lit along the top and left edges, as on joinery."""
    out = img.copy()
    for y in range(N):
        for x in range(N):
            d = min(x, y, N - 1 - x, N - 1 - y)
            if d < width:
                lit = x < width or y < width
                out.set(x, y, ramp.at(.55 + .25 * lit - .25 * (d == 0)))
            elif d == width:
                out.set(x, y, shade(img.get(x, y), .72))
    return out


def tool_silhouette(img, pts, ramp, width=1):
    """Draws a small hanging tool as a lit polyline over the board."""
    for (x0, y0), (x1, y1) in itertools.pairwise(pts):
        for w in range(width):
            line(img, x0 + w, y0, x1 + w, y1, lambda t, w=w: ramp.at(.85 - .5 * w / max(1, width - 1) - .2 * t),
                 put=True)


def crafting_table():
    """Top with a 3×3 work grid, two sides with hanging tools, and a plain bottom."""
    frame = Ramp("#3a2a1d", "#4a3524", "#5a422c", "#6a4f35", "#7a5c3e")
    top = framed(planks(30, bounds=(0, 8, 16, 24, 32)), frame, 3)
    for k in range(4):  # inlaid grid lines, two texels wide
        p = 7 + k * 6
        for q in range(7, 26):
            for a, b in ((p, q), (q, p)):
                top.set(a, b, frame.at(.1))
                top.set(a + (a == p), b + (b == p), frame.at(.35))
    side = framed(planks(31), frame, 2)
    front = side.copy()
    metal, haft = IRON_BAND, Ramp("#4a3220", "#6e4f33", "#93724c")
    for img, tools in ((side, "saw"), (front, "hammer")):
        for x in (6, 16, 25):  # pegs
            img.set(x, 5, frame.at(.0))
            img.set(x, 6, frame.at(.3))
        if tools == "saw":
            tool_silhouette(img, [(6, 7), (6, 20)], haft, 2)
            for y in range(8, 24):  # blade with teeth
                for x in range(9, 13 - (y > 20)):
                    img.set(x, y, metal.at(.85 - (x - 9) * .12 - ((y + x) % 2) * .1 * (x == 12)))
            tool_silhouette(img, [(25, 7), (22, 22)], haft, 2)
            tool_silhouette(img, [(20, 20), (25, 24)], metal, 2)
        else:
            tool_silhouette(img, [(7, 7), (7, 24)], haft, 2)
            for y in range(7, 11):
                for x in range(4, 12):
                    img.set(x, y, metal.at(.8 - (y - 7) * .18))
            tool_silhouette(img, [(17, 7), (17, 18)], haft, 2)
            tool_silhouette(img, [(15, 18), (20, 23)], metal, 3)
            tool_silhouette(img, [(25, 7), (25, 13), (27, 17), (25, 21)], metal, 1)
    return {"crafting_table_top": top, "crafting_table_side": side, "crafting_table_front": front,
            "crafting_table_down": planks(32)}


def chest():
    """Front and side of the chest box, drawn in the region its model samples (x 2..30, y 4..32)."""
    boards = Ramp("#3d2a1b", "#4a3322", "#573c28", "#64462f", "#715036", "#7e5a3d")

    def face(seed, latch):
        src = planks(seed, boards, bounds=(4, 14, 23, 32))
        img = Image()
        for y in range(4, N):
            for x in range(2, 30):
                img.set(x, y, src.get(x, y))
        for y in range(4, N):  # iron corner straps
            for x in (2, 3, 28, 29):
                img.set(x, y, IRON_BAND.at(.6 if x in (2, 28) else .3))
        for x in range(2, 30):  # lid rim and the band under it
            img.set(x, 4, IRON_BAND.at(.7))
            img.set(x, 13, IRON_BAND.at(.2))
            img.set(x, 14, IRON_BAND.at(.5))
        for y in (20, 26):  # rivets
            for x in (2, 28):
                img.set(x + 1, y, IRON_BAND.at(1))
        if latch:
            for y in range(10, 18):
                for x in range(14, 18):
                    edge = x in (14, 17) or y in (10, 17)
                    img.set(x, y, IRON_BAND.at(.35 if edge else .8 - (y - 10) * .06))
            img.set(15, 14, IRON_BAND.at(0))
            img.set(16, 14, IRON_BAND.at(0))
        return img

    return {"chest_front": face(33, True), "chest_side": face(34, False)}


def material(seed, ramp, octaves, base=0.15, span=0.7, jitter=0.08):
    """One opaque tool part: noise mapped into `ramp` between `base` and `base + span`."""
    rng = random.Random(seed)
    field = Field(rng, octaves)
    return Image.from_fn(lambda x, y: ramp.at(base + stretch(field.at(x, y)) * span + rng.uniform(-jitter, jitter)))


def binding(seed):
    """Twine: diagonal twisted strands, each a smooth ramp from lit to shadowed."""
    rng = random.Random(seed)
    ramp = Ramp("#4f4834", "#6b6248", "#8a805f", "#a89d79", "#c2b893")
    period = N // 4
    return Image.from_fn(lambda x, y: ramp.at(.2 + .7 * (((x + y) % period) / (period - 1)) + rng.uniform(-.03, .03)))


def tool_parts():
    """Textures of the element tool models: shared haft and lashing, one head per material."""
    grain = [(2, N // 2, .6), (4, N, .4)]  # grain runs along v, the long axis of every haft face
    return {
        "tool_handle": material(1, Ramp("#4a3220", "#5c4029", "#6e4f33", "#80603f", "#93724c"), grain),
        "tool_binding": binding(2),
        "wooden_tool_head": material(3, Ramp("#6e5132", "#80613e", "#93724a", "#a58457", "#b69665"), grain),
        "stone_tool_head": material(4, Ramp("#5c554b", "#6d655a", "#7f766a", "#91887a", "#a39a8b", "#b5ad9e"),
                                    [(2, 2, .4), (4, 4, .35), (8, 8, .25)], base=.1, span=.8),
        "iron_tool_head": material(5, Ramp("#55585c", "#6b6f73", "#82868a", "#9a9ea1", "#b6b9bb", "#d2d4d4"),
                                   [(1, 4, .5), (2, 8, .5)], base=.15, span=.75, jitter=.05),
    }


def textures():
    """Every wooden block texture by block texture name."""
    oak = bark()
    birch = birch_bark()
    return {
        "wood": planks(),
        "trunk_side": oak,
        "trunk_top": log_top(10, oak, RINGS),
        "birch_log": birch,
        "birch_log_top": log_top(21, birch, BIRCH_RINGS, cambium=.25),
        "leaves": foliage(11, LEAF.grey_for((119, 171, 47))),
        "birch_leaves": foliage(22, BIRCH_LEAF.grey_for((128, 167, 85)), count=130),
        **crafting_table(),
        **chest(),
    }

