"""Ground textures: stone, ores, cobblestone, gravel, sand, dirt, grass and snow."""
import math
import random

from canvas import EDGE, Field, Image, Ramp, hexc, lumps, shade, stretch

N = EDGE
STONE = Ramp("#55524d", "#625e58", "#6e6a63", "#79756d", "#848077", "#8f8a80", "#9b968b")
SOIL = Ramp("#3e2e22", "#4a372a", "#553f30", "#5f4736", "#6a503d", "#765a45")
# Approved grass colours; the shipped textures are grey and the biome tint restores them.
GRASS = Ramp("#3d5a26", "#47672b", "#527431", "#5d8037", "#6a8c3f", "#7a9a4b", "#8ca85a")
GRASS_TINT = (145, 189, 89)
GREY_GRASS = GRASS.grey_for(GRASS_TINT)
SAND = Ramp("#a8926c", "#b39d76", "#bda880", "#c6b28a", "#cfbc95", "#d8c7a2")
SNOW = Ramp("#b9c4cf", "#c8d2db", "#d6dee5", "#e2e8ed", "#eef2f5", "#f8fafb")
COAL = Ramp("#0b0a09", "#141210", "#1d1b18", "#26231f", "#3a3733", "#8d8a82")
IRON = Ramp("#4a2618", "#5f3220", "#77422a", "#8f5634", "#a66c43", "#c08b5f")


def wrap(d):
    """Shortest signed offset along one tiling axis."""
    return (d + N / 2) % N - N / 2


def nearest(x, y, pts, scales=None):
    """Seeds sorted by distance from texel (x, y)'s centre across the tiling edges, as
    `(distance, index, dx, dy)`; offsets are divided by each seed's `(sx, sy)` scale."""
    out = []
    for i, (px, py) in enumerate(pts):
        sx, sy = scales[i] if scales else (1, 1)
        dx, dy = wrap(x + .5 - px) / sx, wrap(y + .5 - py) / sy
        out.append((math.hypot(dx, dy), i, dx, dy))
    return sorted(out)


def voronoi(rng, count):
    """Tileable cells: per texel (cell id, distance to the cell border, offset from the cell centre)."""
    pts = [(rng.uniform(0, N), rng.uniform(0, N)) for _ in range(count)]
    out = []
    for y in range(N):
        row = []
        for x in range(N):
            best = nearest(x, y, pts)
            _, i, dx, dy = best[0]
            _, _, ex, ey = best[1]
            # Distance to the bisector between the two nearest centres.
            ln = math.hypot(ex - dx, ey - dy) or 1
            border = ((ex * ex + ey * ey) - (dx * dx + dy * dy)) / (2 * ln)
            row.append((i, border, dx, dy))
        out.append(row)
    return out


def stone(seed=1, ramp=STONE):
    """Even fine grain in 1-2 texel clumps, no cracks or broad blotches; sparse warm and cool flecks."""
    rng = random.Random(seed)
    f = Field(rng, [(8, 8, .15), (16, 16, .45), (32, 32, .4)])
    img = Image.from_fn(lambda x, y: ramp.at(stretch(f.at(x, y), .28, .72) * .75 + .12 + rng.uniform(-.1, .1)))
    lumps(img, rng, 40, ["#86685a", "#6f7068", "#a19d93", "#4f4d4a", "#7a6a5c"])
    return img


def ore(seed, ramp):
    """Stone with many small scattered grains (1-4 texels), each with one bright glint and a shadow."""
    rng = random.Random(seed)
    img = stone(seed)
    shapes = ([(0, 0), (1, 0)], [(0, 0), (0, 1)], [(0, 0), (1, 0), (1, 1)], [(0, 0), (1, 0), (0, 1), (1, 1)])
    for _ in range(34):
        x, y = rng.randrange(N), rng.randrange(N)
        shape = rng.choice(shapes)
        for k, (dx, dy) in enumerate(shape):
            img.set(x + dx, y + dy, ramp.at(.9 if k == 0 else rng.uniform(.35, .6)))
        bx, by = x + max(dx for dx, _ in shape), y + max(dy for _, dy in shape) + 1
        img.set(bx, by, shade(img.get(bx, by), .7))
    return img


def dirt(seed=2):
    """Crumbly soil: noise cells with dark seams, lit crumb tops and a few pebbles."""
    rng = random.Random(seed)
    f = Field(rng, [(4, 4, .35), (8, 8, .35), (16, 16, .2), (32, 32, .1)])
    cells = voronoi(rng, 14)
    lift = [rng.uniform(-.12, .12) for _ in range(14)]

    def px(x, y):
        i, border, _, dy = cells[y][x]
        t = stretch(f.at(x, y)) * .75 + lift[i] + .12
        if border < .9:
            t -= .28  # crumb seams
        elif border < 2 and dy < 0:
            t += .12  # lit crumb tops
        return SOIL.at(t + rng.uniform(-.06, .06))

    img = Image.from_fn(px)
    for _ in range(3):
        x, y = rng.randrange(N), rng.randrange(N)
        for dx, dy, c in ((0, 0, "#736c63"), (1, 0, "#655f57"), (0, 1, "#59534c"), (1, 1, "#4a4540")):
            img.set(x + dx, y + dy, (*hexc(c), 255))
    return img


def turf(seed, ramp):
    """Grass seen from above: a mottled base under many short blades, lighter at the tip."""
    rng = random.Random(seed)
    f = Field(rng, [(4, 4, .5), (8, 8, .3), (16, 16, .2)])
    img = Image.from_fn(lambda x, y: ramp.at(stretch(f.at(x, y), .25, .75) * .45 + .05))
    for _ in range(170):
        x, y = rng.randrange(N), rng.randrange(N)
        dx, dy = rng.choice(((0, -1), (1, -1), (-1, -1), (1, 0), (0, -1)))
        base = .35 + stretch(f.at(x, y), .25, .75) * .35
        for k in range(rng.randint(2, 3)):
            img.set(x + dx * k, y + dy * k, ramp.at(base + k * .18))
    return img


def fringe_depths(seed):
    """Per column, how far a hanging top layer reaches down a block side."""
    rng = random.Random(seed)
    f = Field(rng, [(4, 1, .6), (16, 1, .4)])
    depths = []
    for x in range(N):
        depth = 4 + round(f.at(x, 0) * 4)
        if rng.random() < .3:
            depth += rng.randint(2, 5)  # a longer hanging blade
        depths.append(depth)
    return depths


def grass_overlay(seed=4):
    """The grey turf fringe over a grass block's side; the rest stays clear for the dirt below."""
    top = turf(seed + 11, GREY_GRASS)
    img = Image()
    for x, depth in enumerate(fringe_depths(seed)):
        for y in range(depth):
            img.set(x, y, top.get(x, y) if y < depth - 1 else GREY_GRASS.at(.2))
    return img


def shadowed_dirt(seed, depths):
    """Dirt darkened just under a hanging top layer, so the layer reads as a lip."""
    img = dirt(seed)
    for x, depth in enumerate(depths):
        img.set(x, depth, shade(img.get(x, depth), .7))
        img.set(x, depth + 1, shade(img.get(x, depth + 1), .86))
    return img


def sand(seed=5):
    """Fine sand with faint diagonal wind ripples."""
    rng = random.Random(seed)
    f = Field(rng, [(8, 8, .3), (16, 16, .4), (32, 32, .3)])
    img = Image.from_fn(lambda x, y: SAND.at(stretch(f.at(x, y)) * .55 + .2
                                             + .1 * math.sin((x * .5 + y) * math.pi / 8) + rng.uniform(-.08, .08)))
    lumps(img, rng, 14, ["#968a76", "#d3c39f", "#8a7f70", "#a48466"], (1, 1))
    return img


def snow(seed=14):
    """Soft powder: broad gentle drifts with sparse cold sparkles."""
    rng = random.Random(seed)
    f = Field(rng, [(4, 4, .4), (8, 8, .35), (16, 16, .25)])
    img = Image.from_fn(lambda x, y: SNOW.at(stretch(f.at(x, y)) * .6 + .35 + rng.uniform(-.06, .06)))
    for _ in range(10):
        img.set(rng.randrange(N), rng.randrange(N), (255, 255, 255, 255))
    return img


def dirt_snow(seed=15):
    """A dirt side under a hanging layer of snow."""
    depths = [d + 1 for d in fringe_depths(seed)]
    img = shadowed_dirt(seed + 1, depths)
    top = snow(seed + 2)
    for x, depth in enumerate(depths):
        for y in range(depth):
            img.set(x, y, top.get(x, y) if y < depth - 1 else SNOW.at(.1))
    return img


PEBBLE = [Ramp("#4f4b46", "#625d56", "#76706a", "#8a847b", "#9d978d"),
          Ramp("#55493f", "#685a4d", "#7b6b5c", "#8f7e6d", "#a1917f"),
          Ramp("#4a4c4c", "#5b5e5e", "#6e7170", "#838583", "#979995")]


def gravel(seed=6):
    """Fine soil-grey grit with many small round pebbles, each lit from the top-left."""
    rng = random.Random(seed)
    grit = Ramp("#4d463e", "#5a5249", "#665e54", "#72695e")
    img = Image.from_fn(lambda x, y: grit.at(rng.random()))
    for _ in range(90):
        cx, cy, r = rng.uniform(0, N), rng.uniform(0, N), rng.uniform(.9, 2.0)
        ramp, lift = rng.choice(PEBBLE), rng.uniform(-.1, .1)
        for dy in range(-2, 3):
            for dx in range(-2, 3):
                if math.hypot(dx, dy) <= r:
                    img.set(cx + dx, cy + dy, ramp.at(.45 + lift - (dx + dy) * .12 + rng.uniform(-.05, .05)))
    return img


def cobble(seed=7, ramp=STONE, courses=5):
    """Rounded, slightly flattened stones laid in staggered courses with thin soft seams."""
    rng = random.Random(seed)
    pts = []
    for row in range(courses):
        y = row * N / courses + rng.uniform(1.6, 4.6)
        off, count = rng.uniform(0, 8), rng.choice((3, 4, 4, 5))
        pts += [((off + k * N / count + rng.uniform(-1.5, 1.5)) % N, (y + rng.uniform(-.8, .8)) % N)
                for k in range(count)]
    f = Field(rng, [(16, 16, .5), (32, 32, .5)])
    lift = [rng.uniform(-.1, .1) for _ in pts]
    # Stones are wider than tall.
    scales = [(1.35 * s, s) for s in (rng.uniform(.8, 1.25) for _ in pts)]

    def px(x, y):
        ds = nearest(x, y, pts, scales)
        gap = ds[1][0] - ds[0][0]
        _, i, dx, dy = ds[0]
        if gap < .55:
            return shade(ramp.at(0), .82)  # soft seam
        t = .2 + min(gap, 3) / 3 * .45 - (dx + dy) * .04 + lift[i] + (f.at(x, y) - .5) * .45
        return ramp.at(t + rng.uniform(-.05, .05))

    img = Image.from_fn(px)
    lumps(img, rng, 12, ["#86685a", "#a19d93"], (1, 1))
    return img


def textures():
    """Every ground texture by block texture name."""
    depths = fringe_depths(4)
    return {
        "stone": stone(),
        "stone_coal": ore(12, COAL),
        "stone_iron": ore(13, IRON),
        "cobblestone": cobble(),
        "gravel": gravel(),
        "sand": sand(),
        "dirt": dirt(),
        "grass_top": turf(3, GREY_GRASS),
        "grass_block_side": shadowed_dirt(2, depths),
        "grass_block_side_overlay": grass_overlay(4),
        "snow": snow(),
        "dirt_snow": dirt_snow(),
    }

