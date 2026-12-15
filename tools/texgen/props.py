"""Low-poly furnishings for the source sprite catalogue: one element model per kind of object,
built from boxes over a small set of material textures drawn here."""

import json
import math
import random
from pathlib import Path

from canvas import CLEAR, EDGE, Image, Ramp, hexc, mix, shade
from materials import ASH, BRONZE, EMBER, grain

N = EDGE
# Texel coordinate of the texture's center and of its last row or column.
MID, LAST = (N - 1) / 2, N - 1
# Offset that keeps a flush face from z-fighting with the face it overlaps.
EPS = 0.01
# Rounded shapes cross a full rectangle with a narrow one and fill the corners with a square.
NARROW, CORNER = 0.62, 0.86
# Existing block textures shared with terrain and stations.
OAK = "wood"
BARK = "trunk_side"
RINGS = "trunk_top"
PALE = "birch_log"
PALE_END = "birch_log_top"
COBBLE = "cobblestone"
GLASS = "glass"
GLOW = "lamp"
WATER = "water"
# Textures drawn by `textures`, prefixed so they never collide with terrain names.
IRON, BLACK, BRASS, GOLD = "decor_iron", "decor_black", "decor_brass", "decor_gold"
CLAY, CERAMIC, SANDSTONE = "decor_clay", "decor_ceramic", "decor_sandstone"
STRAW, WICKER, ROPE, LEATHER = "decor_straw", "decor_wicker", "decor_rope", "decor_leather"
BONE, LEAF, WAX, COAL = "decor_bone", "decor_leaf", "decor_wax", "decor_coal"
CRYSTAL, ICE, FLAME, EMBERS = "decor_crystal", "decor_ice", "decor_flame", "decor_embers"
WEB, BOOKS, MIRROR, CORAL = "decor_web", "decor_books", "decor_mirror", "decor_coral"
MELON, POTION, URCHIN, FUR = "decor_melon", "decor_potion", "decor_urchin", "decor_fur"
CANVAS, TILE_RED, TILE_CYAN = "decor_canvas", "decor_tile_red", "decor_tile_cyan"
SOIL = "decor_soil"
CLOTH = {c: f"decor_cloth_{c}" for c in ("red", "blue", "green", "white", "yellow", "purple")}
# Emissive textures: their bright texels light themselves, like the lamp and torch.
EMISSIVE = {CRYSTAL: (3.0, 0.55), FLAME: (6.0, 0.45), EMBERS: (3.5, 0.6)}
# Straw and the wicker woven from it share one ramp.
STRAW_RAMP = Ramp("#8f6a22", "#b88d33", "#d4ae4a", "#e8c96a", "#f6e39a")


def ramp_of(color, low=0.55, high=1.18):
    """A dark-to-light ramp of five shades around one base color."""
    base = hexc(color)
    return Ramp(*(shade(base, low + (high - low) * i / 4)[:3] for i in range(5)))


def woven(seed, color, cell=4):
    """Cloth: an over-under weave of soft threads with a faint stripe every sixteen rows."""
    ramp = ramp_of(color, 0.72, 1.12)
    rng = random.Random(seed)

    def texel(x, y):
        """Alternate warp and weft per cell and darken the thread edges."""
        over = (x // cell + y // cell) % 2
        edge = (y % cell if over else x % cell) in (0, cell - 1)
        stripe = y % 16 in (6, 7)
        return ramp.at(0.5 + 0.18 * over - 0.22 * edge - 0.12 * stripe + rng.uniform(-0.06, 0.06))

    return Image.from_fn(texel)


def wicker(ramp):
    """Wicker: wide straw strands crossing over and under, with dark gaps between them."""

    def texel(x, y):
        """Light strands over dark ones in a checkerboard, gaps on the cell borders."""
        strand = ramp.at(0.6 if (x // 4 + y // 4) % 2 else 0.35)
        return mix(strand, (60, 40, 20), 0.25 * (x % 4 == 0 or y % 4 == 0))

    return Image.from_fn(texel)


def fibers(seed, ramp, vertical=True, density=26):
    """Straw and rope: long parallel strands with darker gaps between them."""
    rng = random.Random(seed)
    img = grain(seed, ramp, (2, 14) if vertical else (14, 2), 1.1)
    for _ in range(density):
        a, b = rng.randrange(N), rng.randrange(N)
        for j in range(rng.randint(5, 14)):
            x, y = (a, b + j) if vertical else (a + j, b)
            img.set(x, y, ramp.at(0.12))
            img.set(x + (1 if vertical else 0), y + (0 if vertical else 1), ramp.at(0.82))
    return img


def facets(seed, ramp):
    """Crystal and ice: diagonal facets lit brighter toward the upper left."""
    rng = random.Random(seed)
    cuts = [(rng.uniform(-1, 1), rng.uniform(0, N)) for _ in range(5)]

    def texel(x, y):
        """Band by the number of facet lines crossed, brightest near the top left corner."""
        band = sum((y - k * x - c) > 0 for k, c in cuts)
        return ramp.at(0.25 + 0.13 * band - 0.006 * (x + y) + 0.15 * ((x - y) % 11 == 0))

    return Image.from_fn(texel)


def flame():
    """A bright core of fire rising into orange tongues, clear outside the flame."""

    def texel(x, y):
        """Taper the flame upwards and ripple its outline."""
        width = 13 * (y / LAST) ** 0.8 + 1.5 * math.sin(y * 0.7 + x * 0.2)
        d = abs(x - MID)
        if d > width:
            return CLEAR
        return EMBER.at(min(1, 0.25 + 0.85 * (1 - d / max(width, 1)) * (0.35 + 0.65 * y / LAST)))

    return Image.from_fn(texel)


def embers(seed):
    """Glowing coals: dark ash crossed by bright cracks."""
    rng = random.Random(seed)
    img = grain(seed, ASH, (6, 6), 1.0)
    for _ in range(18):
        x, y = rng.randrange(N), rng.randrange(N)
        for j in range(rng.randint(3, 8)):
            img.set(x + j, y + (j * rng.choice((0, 1, -1))) // 2, EMBER.at(rng.uniform(0.6, 1)))
    return img


def web():
    """A cobweb: radial threads and rings on a clear background."""

    def texel(x, y):
        """Thread where a spoke or a ring passes through the texel."""
        dx, dy = x - MID, y - MID
        r, a = math.hypot(dx, dy), math.atan2(dy, dx)
        spoke = abs(math.sin(a * 4)) * r < 0.9
        ring = abs(r % 5 - 2.5) < 0.45 and r < N / 2
        return (236, 236, 230, 220) if spoke or ring else CLEAR

    return Image.from_fn(texel)


def books(seed):
    """Rows of book spines between shelf boards."""
    rng = random.Random(seed)
    colors = [hexc(c) for c in ("#8e2f2a", "#2f4f7f", "#3d6b3a", "#9b7a2d", "#5c3a6e", "#7a4a2a")]
    wood = Ramp("#3b2418", "#5a3a26", "#7a5236")
    img = Image(fill=(*wood.swatches[1], 255))
    for row in range(2):
        top, x = row * 16 + 2, 0
        while x < N:
            w, h = rng.randint(2, 4), rng.randint(10, 13)
            c = rng.choice(colors)
            for i in range(w):
                for j in range(h):
                    k = 1.15 if i == 0 else 0.78 if i == w - 1 else 1.0
                    img.set(x + i, top + 13 - j, shade(c, k - (0.25 if j in (2, 3) else 0)))
            x += w
        for i in range(N):
            img.set(i, row * 16, wood.at(1))
            img.set(i, row * 16 + 15, wood.at(0))
    return img


def tiles(color):
    """Roof shingles: straight courses of tiles, each row offset from the one above."""
    ramp = ramp_of(color, 0.6, 1.15)

    def texel(x, y):
        """Shade down each course and darken the joint between neighboring tiles."""
        joint = (x + 4 * (y // 8)) % 8 == 0
        return ramp.at(0.75 - 0.14 * (y % 8) / 2 - 0.3 * joint)

    return Image.from_fn(texel)


def stripes(seed, base, band):
    """A melon rind: dark green bands over pale green."""
    rng = random.Random(seed)
    light, dark = ramp_of(base, 0.8, 1.1), ramp_of(band, 0.7, 1.0)

    def texel(x, y):
        """A wavy dark band every eight texels, with a little noise."""
        ramp = dark if (x + round(2 * math.sin(y * 0.4))) % 8 < 3 else light
        return ramp.at(0.5 + rng.uniform(-0.25, 0.25))

    return Image.from_fn(texel)


def textures():
    """Every material texture the furnishings use, keyed by texture name."""
    out = {
        IRON: grain(501, Ramp("#24272e", "#343942", "#474e58", "#5d6671", "#788390")),
        BLACK: grain(502, Ramp("#111216", "#1b1d23", "#262932", "#343843", "#4a505c")),
        BRASS: grain(503, BRONZE),
        GOLD: grain(504, Ramp("#8a5a12", "#b9821e", "#dcab35", "#f2cf5e", "#fff09a")),
        CLAY: grain(505, Ramp("#6e3322", "#8e4a2e", "#ac6039", "#c77a48", "#df9a62")),
        CERAMIC: grain(
            506, Ramp("#a59d90", "#c2baa9", "#d8d1c1", "#ebe5d6", "#f8f4eb"), strength=0.4
        ),
        SANDSTONE: grain(507, Ramp("#a8865a", "#c3a171", "#d8b987", "#e8cfa0", "#f4e2bb")),
        STRAW: fibers(508, STRAW_RAMP),
        WICKER: wicker(STRAW_RAMP),
        ROPE: fibers(509, Ramp("#5e4428", "#80603a", "#a07c4c", "#bd9a65", "#d6b885"), False, 30),
        LEATHER: grain(510, Ramp("#3d2416", "#55331f", "#6e4429", "#8a5835", "#a66f45")),
        BONE: grain(511, Ramp("#8f856c", "#b3a98d", "#d0c7aa", "#e6dfc6", "#f6f1e0"), strength=0.5),
        LEAF: grain(512, Ramp("#1f4a24", "#2d6430", "#3f7f3a", "#5a9a47", "#7db55a")),
        WAX: grain(513, Ramp("#c9b98f", "#ddcfa6", "#ece2bf", "#f6efd5", "#fffbea"), strength=0.4),
        COAL: grain(514, ASH),
        CRYSTAL: facets(
            515, Ramp("#1f4f8a", "#2f78b8", "#4aa6dc", "#7fd0f0", "#c4f2ff", "#ffffff")
        ),
        ICE: facets(516, Ramp("#6f9bbd", "#8fb8d3", "#acd0e3", "#c9e4f0", "#e6f5fb")),
        FLAME: flame(),
        EMBERS: embers(536),
        WEB: web(),
        BOOKS: books(537),
        MIRROR: facets(517, Ramp("#6d7a86", "#93a2ae", "#b9c7d1", "#dbe6ec", "#f5fbff")),
        CORAL: grain(518, Ramp("#7a2f3a", "#a8434d", "#cf6a64", "#e99a86", "#f8c8b2")),
        MELON: stripes(519, "#8fbf5a", "#2f6a2a"),
        POTION: grain(520, Ramp("#5a0f1c", "#8c1a2a", "#bf2b3a", "#e04a54", "#ff8a8a")),
        URCHIN: grain(521, Ramp("#1e1029", "#2f1a40", "#45285a", "#5e3a78", "#7a5196")),
        FUR: grain(522, Ramp("#2e1c12", "#45291a", "#5f3b25", "#7a5033", "#966a45"), (14, 4)),
        CANVAS: woven(523, "#cdbb94", 3),
        SOIL: grain(
            524, Ramp("#2a1c14", "#3b281c", "#4f3726", "#634631", "#7a583e"), (10, 10), 1.1
        ),
        TILE_RED: tiles("#b0483a"),
        TILE_CYAN: tiles("#3f9aa6"),
    }
    palette = {
        "red": "#b33a34",
        "blue": "#3d5fa8",
        "green": "#4c8a45",
        "white": "#e8e2d4",
        "yellow": "#d8a93a",
        "purple": "#7a4a9e",
    }
    for i, (color, name) in enumerate(CLOTH.items()):
        out[name] = woven(530 + i, palette[color])
    return out


def rotation(axis, angle, origin):
    """The element rotation record turning by `angle` about `axis` through `origin`."""
    return {"origin": list(origin), "axis": axis, "angle": angle}


def box(
    lo,
    hi,
    tex,
    *,
    top=None,
    bottom=None,
    front=None,
    ends=None,
    turn=False,
    rot=None,
    faces=None,
    whole=(),
):
    """One element from `lo` to `hi` (0..16 cell units). `tex` covers every face unless `top`,
    `bottom`, `front` (the south face) or `ends` (north and south) override it; `turn` rotates
    the side textures a quarter turn, as for upright staves; `rot` is (axis, angle, origin);
    `faces` limits the drawn faces; `whole` names faces that map the full texture, as for a
    log's rings."""
    override = {"up": top, "down": bottom, "north": ends, "south": front or ends}
    out = {}
    for face in faces or ("up", "down", "west", "east", "north", "south"):
        spec = {"texture": "#" + (override.get(face) or tex)}
        if turn and face not in ("up", "down"):
            spec["rotation"] = 90
        if face in whole:
            spec["uv"] = [0, 0, 16, 16]
        out[face] = spec
    element = {"from": [round(v, 3) for v in lo], "to": [round(v, 3) for v in hi], "faces": out}
    if rot:
        element["rotation"] = rotation(*rot)
    return element


def rounded(axis, center, r, lo, hi, tex, **kw):
    """A rounded slab of radius `r` whose faces are normal to `axis`, spanning `lo`..`hi`
    along it; `center` gives the other two coordinates in x, y, z order."""
    other = [i for i in range(3) if "xyz"[i] != axis]
    k = "xyz".index(axis)
    out = []
    for u, v in ((r, r * NARROW), (r * NARROW, r), (r * CORNER, r * CORNER)):
        low, high = [0.0] * 3, [0.0] * 3
        low[k], high[k] = lo, hi
        for i, half in zip(other, (u, v)):
            c = center[other.index(i)]
            low[i], high[i] = c - half, c + half
        out.append(box(low, high, tex, **kw))
    return out


def disc(cx, cz, r, y0, y1, tex, **kw):
    """An upright rounded slice about (`cx`, `cz`) from `y0` to `y1`."""
    return rounded("y", (cx, cz), r, y0, y1, tex, **kw)


def ball(cx, cy, cz, r, tex, **kw):
    """A rough sphere of three stacked slices."""
    return (
        disc(cx, cz, r * 0.6, cy - r, cy - r * 0.55, tex, **kw)
        + disc(cx, cz, r, cy - r * 0.55, cy + r * 0.55, tex, **kw)
        + disc(cx, cz, r * 0.6, cy + r * 0.55, cy + r, tex, **kw)
    )


def rim(lo, hi, y0, y1, t, tex, **kw):
    """Four walls `t` thick around the footprint `lo`..`hi` (x, z), from `y0` to `y1`."""
    (x0, z0), (x1, z1) = lo, hi
    return [
        box((x0, y0, z0), (x1, y1, z0 + t), tex, **kw),
        box((x0, y0, z1 - t), (x1, y1, z1), tex, **kw),
        box((x0, y0, z0), (x0 + t, y1, z1), tex, **kw),
        box((x1 - t, y0, z0), (x1, y1, z1), tex, **kw),
    ]


def frame(x0, y0, x1, y1, z0, z1, t, tex):
    """An upright rectangular frame `t` wide in the x-y plane, between `z0` and `z1`."""
    return [
        box((x0, y0, z0), (x1, y0 + t, z1), tex),
        box((x0, y1 - t, z0), (x1, y1, z1), tex),
        box((x0, y0, z0), (x0 + t, y1, z1), tex),
        box((x1 - t, y0, z0), (x1, y1, z1), tex),
    ]


def legs(lo, hi, top, size=2, tex=OAK, y0=0):
    """Four square posts inside the footprint `lo`..`hi` (x, z), from `y0` up to `top`."""
    (x0, z0), (x1, z1) = lo, hi
    return [
        box((x, y0, z), (x + size, top, z + size), tex)
        for x in (x0, x1 - size)
        for z in (z0, z1 - size)
    ]


def lean(elements, angle=-22.5, axis="x", origin=(8, 0, 8)):
    """Tilts a whole assembly about one axis, e.g. a tool resting against the north wall."""
    for element in elements:
        element["rotation"] = rotation(axis, angle, origin)
    return elements


def anvil():
    """An iron anvil: a foot, a waist, a wide face and a horn reaching west."""
    return [
        box((3, 0, 4), (13, 3, 12), IRON),
        box((5, 3, 6), (11, 8, 10), IRON),
        box((1, 8, 4), (15, 11, 12), IRON),
        box((-1, 9, 6), (1, 11, 10), IRON),
    ]


# --- Containers ---------------------------------------------------------------------------


def barrel(lid):
    """Upright staves, two iron hoops and a lid of `lid`."""
    return (
        disc(8, 8, 6, 0, 14, OAK, turn=True, top=lid)
        + disc(8, 8, 6.4, 2, 3.5, IRON)
        + disc(8, 8, 6.4, 10.5, 12, IRON)
        + disc(8, 8, 5.2, 14, 14.5, lid)
    )


def basket(w, h, y0=0):
    """An open wicker basket `w` wide and `h` tall standing at `y0`, its rim bound darker and
    half full."""
    a, b, top = 8 - w / 2, 8 + w / 2, y0 + h
    return (
        [box((a, y0, a), (b, y0 + 1, b), WICKER)]
        + rim((a, a), (b, b), y0, top, 1, WICKER)
        + [
            box((a + 1, y0, a + 1), (b - 1, top - 2, b - 1), STRAW),
            box((a - 0.3, top - 1, a - 0.3), (b + 0.3, top, a + 0.7), ROPE),
            box((a - 0.3, top - 1, b - 0.7), (b + 0.3, top, b + 0.3), ROPE),
        ]
    )


def hanging_basket():
    """A basket hung from the block above on four cords."""
    return basket(9, 6, 3) + legs((3.7, 3.7), (12.3, 12.3), 16, 0.6, ROPE, 9)


def bomb():
    """A round black bomb with a short fuse and its spark."""
    return (
        ball(8, 5, 8, 5, BLACK)
        + disc(8, 8, 1.6, 9.5, 11, IRON)
        + [box((7.5, 11, 7.5), (8.5, 13.5, 8.5), ROPE), box((7, 13.5, 7), (9, 15, 9), FLAME)]
    )


def bowl():
    """A shallow ceramic bowl holding a stew."""
    return disc(8, 8, 3, 0, 1, CERAMIC) + disc(8, 8, 5.5, 1, 4, CERAMIC, top=LEATHER)


def bucket():
    """A staved bucket of water with an iron band and handle."""
    return (
        disc(8, 8, 4, 0, 9, OAK, turn=True, top=WATER)
        + disc(8, 8, 4.3, 6, 7, IRON)
        + [
            box((3.4, 8, 7.5), (4.2, 12, 8.5), IRON),
            box((11.8, 8, 7.5), (12.6, 12, 8.5), IRON),
            box((3.4, 12, 7.5), (12.6, 12.8, 8.5), IRON),
        ]
    )


def cauldron():
    """A wide iron cauldron on three stubby feet, full of water."""
    return (
        [box((x, 0, z), (x + 2, 3, z + 2), IRON) for x, z in ((3, 3), (11, 3), (7, 12))]
        + disc(8, 8, 5, 2, 4, IRON)
        + disc(8, 8, 7, 4, 11, IRON, top=WATER)
        + disc(8, 8, 7.4, 10, 11.5, IRON, top=WATER)
    )


def cooking_pot():
    """An iron pot with a lid, a knob and side handles."""
    return (
        disc(8, 8, 5, 0, 7, IRON)
        + disc(8, 8, 4.6, 7, 8, BLACK)
        + disc(8, 8, 1.2, 8, 9.5, BRASS)
        + [box((1.5, 5, 7), (3, 6, 9), IRON), box((13, 5, 7), (14.5, 6, 9), IRON)]
    )


def jug(cx=8, cz=8, s=1.0, tex=CLAY):
    """A bellied jug with a narrow neck, a lip and a handle, scaled by `s`."""
    return (
        disc(cx, cz, 2.6 * s, 0, 1.5 * s, tex)
        + disc(cx, cz, 3.6 * s, 1.5 * s, 7 * s, tex)
        + disc(cx, cz, 1.8 * s, 7 * s, 10 * s, tex)
        + disc(cx, cz, 2.4 * s, 10 * s, 11 * s, tex)
        + [box((cx + 1.8 * s, 4 * s, cz - 0.5), (cx + 4.4 * s, 9 * s, cz + 0.5), tex)]
    )


def jug_set():
    """A jug beside a bowl and two cups on a round tray."""
    return (
        disc(8, 8, 7, 0, 0.8, BRASS)
        + jug(5.5, 6.5, 0.8, CERAMIC)
        + disc(11, 10.5, 3, 0.8, 3, CERAMIC, top=WATER)
        + disc(11, 5, 1.3, 0.8, 3.5, CLAY)
        + disc(5, 11.5, 1.3, 0.8, 3.5, CLAY)
    )


def urn():
    """A tall clay urn with a foot, a swelling body and a flared mouth."""
    return (
        disc(8, 8, 3, 0, 2, CLAY)
        + disc(8, 8, 5, 2, 7, CLAY)
        + disc(8, 8, 4.4, 7, 10, CLAY)
        + disc(8, 8, 2.6, 10, 13, CLAY)
        + disc(8, 8, 3.6, 13, 14, CLAY, top=COAL)
    )


def planted(lo, hi, h, pot):
    """A pot of `pot` from `lo` to `hi` (x, z), `h` tall, with soil and leafy shoots."""
    (x0, z0), (x1, z1) = lo, hi
    cx, cz = (x0 + x1) / 2, (z0 + z1) / 2
    shoots = [
        box((cx + dx - 1, h, cz + dz - 1), (cx + dx + 1, h + 3 + (dx + dz) % 3, cz + dz + 1), LEAF)
        for dx, dz in ((-2, -1), (1, 1), (2, -2), (-1, 2), (0, 0))
        if x0 < cx + dx < x1 and z0 < cz + dz < z1
    ]
    return (
        [
            box((x0, 0, z0), (x1, h, z1), pot, top=SOIL),
            box((x0 - 0.4, h - 1.5, z0 - 0.4), (x1 + 0.4, h, z1 + 0.4), pot),
        ]
        + shoots
        + [
            box((cx - 3, h + 2, cz - 1), (cx + 3, h + 3, cz + 1), LEAF),
            box((cx - 1, h + 3, cz - 3), (cx + 1, h + 4, cz + 3), LEAF),
        ]
    )


def totem():
    """A carved post with a stern face, a beak and a crest of feathers."""
    return [
        box((5, 0, 5), (11, 13, 11), BARK, top=RINGS),
        box((6, 9, 11), (7.5, 10.5, 11.6), BLACK),
        box((8.5, 9, 11), (10, 10.5, 11.6), BLACK),
        box((7, 6.5, 11), (9, 8.5, 13), CLAY),
        box((6, 4, 11), (10, 5, 11.5), BLACK),
        box((4.5, 11, 4.5), (11.5, 12, 11.5), CLAY),
    ] + [
        box((x, 13, 7), (x + 1.5, 13 + h, 9), c)
        for x, h, c in (
            (5.5, 3, CLOTH["red"]),
            (7.25, 3, CLOTH["yellow"]),
            (9, 2.5, CLOTH["green"]),
        )
    ]


def melon():
    """A striped melon lying on its side, with a stem."""
    return ball(8, 4.5, 8, 4.8, MELON) + [box((7.5, 9, 7.5), (8.5, 10.5, 8.5), LEAF)]


def orb():
    """A glowing orb on a short iron stand."""
    return disc(8, 8, 3, 0, 1.5, IRON) + disc(8, 8, 1.5, 1.5, 4, IRON) + ball(8, 8, 8, 4, CRYSTAL)


def bottle(full):
    """A small flask with a cork; pale glass, holding a red draught when `full`."""
    body = POTION if full else ICE
    return (
        disc(8, 8, 3, 0, 5, body)
        + disc(8, 8, 3.2, 1, 2, ICE)
        + disc(8, 8, 1.3, 5, 8, ICE)
        + disc(8, 8, 1.6, 7.5, 8.2, ICE)
        + disc(8, 8, 1.1, 8.2, 10, OAK)
    )


def trough():
    """A quenching trough: a plank box of water."""
    return (
        [box((1, 0, 4), (15, 6, 12), OAK, top=WATER)]
        + rim((1, 4), (15, 12), 0, 6.5, 1, OAK)
        + [box((2, 4, 4.5), (14, 5, 5.2), IRON)]
    )


def sack():
    """A plump leather sack tied shut with rope."""
    return (
        disc(8, 8, 5, 0, 6, LEATHER)
        + disc(8, 8, 4, 6, 8.5, LEATHER)
        + disc(8, 8, 1.8, 8.5, 10, ROPE)
        + disc(8, 8, 2.8, 10, 12, LEATHER)
    )


def crate(size, height):
    """A plank crate `size` wide and `height` tall, centered on the floor and framed by dark
    beams along every edge."""
    lo, hi = 8 - size / 2, 8 + size / 2
    out = [box((lo + 0.5, 0, lo + 0.5), (hi - 0.5, height, hi - 0.5), OAK)]
    out += legs((lo, lo), (hi, hi), height, 2, BARK)
    for y in (0, height - 2):
        out += rim((lo, lo), (hi, hi), y, y + 2, 2, BARK)
    return out


# --- Beds ---------------------------------------------------------------------------------


def bed(part, blanket):
    """One block of a three-block bed running north (head) to south (tail), or a whole
    short bed. The blanket is `blanket` cloth over a white mattress on a wooden frame."""
    sheet, cover = CLOTH["white"], CLOTH[blanket]
    head, tail = part in ("head", "single"), part in ("tail", "single")
    z0, z1 = (2 if head else 0), (14.5 if tail else 16)
    out = [
        box((0, 2, 0), (16, 4, 16), OAK),
        box((0.5, 4, z0), (15.5, 6, z1), sheet),
        box((0, 5.5, 7 if head else 0), (16, 7, z1), cover),
    ]
    if head:
        out += [
            box((0, 0, 0), (16, 12, 2), OAK),
            box((0, 12, 0), (16, 13, 2.5), BARK),
            box((2, 6, 2.5), (14, 8.5, 6.5), sheet),
        ]
        out += [box((x, 0, 2), (x + 2, 2, 4), OAK) for x in (0, 14)]
    if tail:
        out += [box((0, 0, 14.5), (16, 7.5, 16), OAK), box((0, 7.5, 14), (16, 8.5, 16), BARK)]
        out += [box((x, 0, 12.5), (x + 2, 2, 14.5), OAK) for x in (0, 14)]
    return out


def bedroll(blanket, pillow=CLOTH["white"]):
    """A padded `blanket` mat on the ground with a rolled `pillow` at its head."""
    return [
        box((3, 0, 1), (13, 1.5, 15), blanket),
        box((3, 0, 1), (13, 3, 4), pillow),
        box((2.6, 0.4, 9), (13.4, 1.8, 10.2), ROPE),
    ]


# --- Debris and curios --------------------------------------------------------------------


def bones():
    """Two crossed bones and a skull with dark sockets."""

    def bone(rot):
        """A long bone with knobbed ends, turned about the vertical."""
        return [
            box((3, 0, 7.2), (13, 1.4, 8.8), BONE, rot=rot),
            box((2, 0, 6.4), (4, 2, 9.6), BONE, rot=rot),
            box((12, 0, 6.4), (14, 2, 9.6), BONE, rot=rot),
        ]

    return (
        bone(("y", 45, (8, 0, 8)))
        + bone(("y", -45, (8, 0, 8)))
        + [
            box((9, 0, 9), (14, 4.5, 14), BONE),
            box((9.8, 2.2, 13.9), (11.2, 3.6, 14.2), BLACK),
            box((11.8, 2.2, 13.9), (13.2, 3.6, 14.2), BLACK),
            box((10, 0, 13.6), (13, 1, 14.6), BONE),
        ]
    )


def ornament():
    """A red bauble with a gold cap and hanging loop."""
    return (
        ball(8, 4, 8, 4, CLOTH["red"])
        + disc(8, 8, 1.4, 8, 9, GOLD)
        + [box((7.6, 9, 7.6), (8.4, 10.5, 8.4), GOLD)]
    )


def wreath():
    """An upright evergreen ring tied with a red bow."""
    ring = []
    for i in range(8):
        a = i * math.pi / 4
        x, y = 8 + 5 * math.cos(a), 8.5 + 5 * math.sin(a)
        ring.append(box((x - 2, y - 2, 7), (x + 2, y + 2, 9), LEAF))
    return ring + [
        box((6, 2, 9), (10, 4.5, 10), CLOTH["red"]),
        box((7.2, 0, 9), (8.8, 2.5, 10), CLOTH["red"]),
    ]


def cobweb():
    """Two crossed panes of cobweb."""
    return [
        box((0, 0, 8), (16, 16, 8), WEB, faces=("north", "south"), rot=("y", a, (8, 8, 8)))
        for a in (45, -45)
    ]


def big_leaf():
    """A broad fallen leaf with a pale midrib."""
    return [
        box((3, 0, 3), (13, 0.6, 13), LEAF, rot=("y", 45, (8, 0, 8))),
        box((7.5, 0.6, 2), (8.5, 1, 14), STRAW),
    ]


def seal():
    """A glowing rune circle inlaid in the floor."""
    out = rim((2, 2), (14, 14), 0, 0.5, 1, CRYSTAL)
    out += [box((4, 0, 7.5), (12, 0.5, 8.5), CRYSTAL, rot=("y", a, (8, 0, 8))) for a in (45, -45)]
    return out + disc(8, 8, 1.6, 0, 0.8, CRYSTAL)


def urchin():
    """A dark sea urchin bristling with spines."""
    spines = [box((7.6, 4, 7.6), (8.4, 11, 8.4), URCHIN)]
    for axis in ("x", "z"):
        for a in (45, -45, 22.5, -22.5):
            spines.append(box((7.6, 0, 7.6), (8.4, 10, 8.4), URCHIN, rot=(axis, a, (8, 4, 8))))
    return ball(8, 4, 8, 4, URCHIN) + spines


# --- Doors, gates and barriers ------------------------------------------------------------


def door(panel, trim, lock=False):
    """A plank door in a frame: two battens and an iron handle, with a lock plate when
    `lock`."""
    out = [
        box((0, 0, 6.5), (2, 16, 9.5), trim),
        box((14, 0, 6.5), (16, 16, 9.5), trim),
        box((2, 0, 7), (14, 16, 9), panel, turn=True),
        box((2, 3, 9), (14, 4.5, 9.6), trim),
        box((2, 11.5, 9), (14, 13, 9.6), trim),
        box((11, 7, 9), (12.5, 8.5, 10.5), IRON),
    ]
    if lock:
        out += [
            box((9.5, 5.5, 9), (13, 10, 9.8), IRON),
            box((10.8, 6.5, 9.8), (11.7, 8.5, 10), BLACK),
        ]
    return out


def bars(spikes=False):
    """An iron gate of upright bars with a top and a middle rail, closed by a bottom rail or,
    when `spikes`, ending in dark spikes at the foot."""
    columns = range(1, 16, 3)
    out = [box((0, 14.5, 7), (16, 16, 9), IRON), box((0, 7, 7.2), (16, 8.5, 8.8), IRON)]
    out += [box((x, 0, 7.4), (x + 1.4, 16, 8.6), IRON) for x in columns]
    if spikes:
        return out + [box((x + 0.3, -EPS, 7.7), (x + 1.1, 1.5, 8.3), BLACK) for x in columns]
    return out + [box((0, 0, 7), (16, 1.5, 9), IRON)]


def double_door():
    """Two wide plank leaves meeting in the middle, each with a ring handle."""
    return [
        box((0, 0, 7), (7.9, 16, 9), OAK, turn=True),
        box((8.1, 0, 7), (16, 16, 9), OAK, turn=True),
        box((0, 0, 6.6), (16, 1.5, 9.4), BARK),
        box((0, 14.5, 6.6), (16, 16, 9.4), BARK),
        box((0, 7, 9), (16, 8.2, 9.5), IRON),
        box((5.5, 5, 9), (7, 9, 10.2), BRASS),
        box((9, 5, 9), (10.5, 9, 10.2), BRASS),
    ]


def fence_gate():
    """A farm gate between two posts with a diagonal brace."""
    return [
        box((0, 0, 6), (2.5, 14, 10), BARK, top=RINGS),
        box((13.5, 0, 6), (16, 14, 10), BARK, top=RINGS),
        box((2.5, 3, 7.2), (13.5, 5, 8.8), OAK),
        box((2.5, 9, 7.2), (13.5, 11, 8.8), OAK),
        box((2, 6.5, 7.4), (14, 8, 8.6), OAK, rot=("z", 22.5, (8, 7, 8))),
    ]


def pane(tex, trim):
    """A full-height pane of `tex` in a thin frame of `trim`."""
    return [box((1, 1, 7.5), (15, 15, 8.5), tex)] + frame(0, 0, 16, 16, 7, 9, 1, trim)


def wall():
    """A thick cobblestone wall slab with a capstone."""
    return [
        box((0, 0, 4), (16, 14, 12), COBBLE),
        box((-EPS, 14, 3.5), (16 + EPS, 16, 12.5), COBBLE),
    ]


def folding_screen():
    """Three cloth panels in zig-zag wooden frames."""
    out = []
    for i, angle in enumerate((22.5, -22.5, 22.5)):
        x = 1 + i * 5
        rot = ("y", angle, (x + 2.5, 0, 8))
        out += [
            box((x, 1, 7.6), (x + 5, 14, 8.4), CLOTH["yellow"], rot=rot),
            box((x, 0, 7.3), (x + 0.8, 15, 8.7), OAK, rot=rot),
            box((x + 4.2, 0, 7.3), (x + 5, 15, 8.7), OAK, rot=rot),
            box((x, 14, 7.3), (x + 5, 15, 8.7), OAK, rot=rot),
        ]
    return out


def tent():
    """An A-frame canvas tent with a ridge pole and pegs, its opening to the south."""
    return [
        box((0, 0, 1), (1, 15, 15), CANVAS, rot=("z", -45, (0, 0, 8))),
        box((15, 0, 1), (16, 15, 15), CANVAS, rot=("z", 45, (16, 0, 8))),
        box((7.4, 0, 0), (8.6, 11, 1.2), BARK),
        box((7.4, 0, 14.8), (8.6, 11, 16), BARK),
        box((7.4, 10.4, 0), (8.6, 11.4, 16), BARK),
    ]


def barricade():
    """Rough planks nailed in an X over two rails."""
    return [box((-1, 7, 7), (17, 9.5, 9), OAK, rot=("z", a, (8, 8, 8))) for a in (45, -45)] + [
        box((0, 2, 6.6), (16, 4.5, 7.4), OAK),
        box((0, 11.5, 6.6), (16, 14, 7.4), OAK),
    ]


# --- Fire and light -----------------------------------------------------------------------


def flames(lo=2, hi=14, top=13, bottom=1):
    """Two crossed panes of flame."""
    return [
        box((lo, bottom, 8), (hi, top, 8), FLAME, faces=("north", "south"), rot=("y", a, (8, 8, 8)))
        for a in (45, -45)
    ]


def bonfire(lit):
    """Logs leaning into a cone inside a ring of stones; burning when `lit`."""
    logs = []
    for axis, angle in (("x", 22.5), ("x", -22.5), ("z", 22.5), ("z", -22.5)):
        logs.append(box((7, 0, 7), (9, 10, 9), BARK, top=RINGS, rot=(axis, angle, (8, 0, 8))))
    stones = [
        box(
            (8 + 6 * math.cos(a) - 1.5, 0, 8 + 6 * math.sin(a) - 1.5),
            (8 + 6 * math.cos(a) + 1.5, 2.5, 8 + 6 * math.sin(a) + 1.5),
            COBBLE,
        )
        for a in (i * math.pi / 4 for i in range(8))
    ]
    centre = disc(8, 8, 3, 0, 1, EMBERS if lit else COAL)
    return stones + centre + logs + (flames(3, 13, 14, 1) if lit else [])


def candle():
    """A wax candle in a brass saucer with a small flame."""
    return (
        disc(8, 8, 3, 0, 0.8, BRASS)
        + disc(8, 8, 1.3, 0.8, 7, WAX)
        + [box((7.8, 7, 7.8), (8.2, 7.8, 8.2), BLACK)]
        + flames(6.5, 9.5, 10, 7)
    )


def gem_light():
    """A faceted glowing crystal on a stone foot."""
    return (
        disc(8, 8, 3.5, 0, 2, COBBLE)
        + disc(8, 8, 2, 2, 4, CRYSTAL)
        + disc(8, 8, 3.5, 4, 9, CRYSTAL)
        + disc(8, 8, 2, 9, 12, CRYSTAL)
        + disc(8, 8, 0.8, 12, 14, CRYSTAL)
    )


def ember_pile():
    """A low heap of glowing coals."""
    return (
        disc(8, 8, 5, 0, 1.5, EMBERS)
        + disc(7, 9, 3, 1.5, 3, EMBERS)
        + disc(10, 6.5, 2, 1.5, 2.5, COAL)
    )


def fire_block():
    """Tall flames over a bed of embers."""
    return disc(8, 8, 6, 0, 1, EMBERS) + flames(0, 16, 16, 0)


def fire_bowl():
    """An iron brazier on three legs, burning."""
    return (
        [box((x, 0, z), (x + 1.4, 5, z + 1.4), IRON) for x, z in ((3, 3), (11.6, 3), (7.3, 12))]
        + disc(8, 8, 4, 4, 5.5, IRON)
        + disc(8, 8, 6, 5.5, 8, IRON, top=EMBERS)
        + flames(3, 13, 16, 8)
    )


def hot_plate():
    """A flat slab glowing with heat."""
    return [box((1, 0, 1), (15, 1, 15), EMBERS), box((0, 0, 0), (16, 0.6, 16), IRON)]


def lantern(trim=IRON, s=1.0, y=0.0, cx=8, cz=8):
    """A small lantern: glowing glass in a `trim` cage with a cap and handle, scaled by `s`
    and lifted by `y`."""
    h = 7 * s
    out = disc(cx, cz, 3 * s, y, y + 1 * s, trim) + disc(cx, cz, 2.6 * s, y + 1 * s, y + h, GLOW)
    out += legs((cx - 3.1 * s, cz - 3.1 * s), (cx + 2.6 * s, cz + 2.6 * s), y + h, s, trim, y + s)
    out += disc(cx, cz, 3 * s, y + h, y + h + 1 * s, trim) + disc(
        cx, cz, 1.6 * s, y + h + 1 * s, y + h + 2 * s, trim
    )
    out += [
        box((cx - 0.4, y + h + 2 * s, cz - 1.5 * s), (cx + 0.4, y + h + 3 * s, cz + 1.5 * s), trim)
    ]
    return out


def lamp_post():
    """A slim iron floor lamp: weighted base, pole and a lantern head."""
    return (
        disc(8, 8, 3.5, 0, 1, IRON)
        + [box((7.3, 1, 7.3), (8.7, 9, 8.7), IRON)]
        + lantern(IRON, 0.8, 9)
    )


def roofed_lamp(roof):
    """A garden lantern of glowing panels under a stepped tiled roof."""
    return (
        [box((5, 0, 5), (11, 1.5, 11), COBBLE), box((5.5, 1.5, 5.5), (10.5, 9, 10.5), GLOW)]
        + legs((5, 5), (11, 11), 9, 1, IRON, 1.5)
        + [
            box((3, 9, 3), (13, 10.5, 13), roof),
            box((4.5, 10.5, 4.5), (11.5, 12, 11.5), roof),
            box((6, 12, 6), (10, 13.5, 10), roof),
            box((7.3, 13.5, 7.3), (8.7, 15, 8.7), IRON),
        ]
    )


def clay_lamp():
    """A clay pillar lamp with glowing windows."""
    return (
        disc(8, 8, 4, 0, 2, CLAY)
        + disc(8, 8, 3, 2, 9, CLAY)
        + [
            box((5.6, 3.5, 4.8), (10.4, 7.5, 11.2), GLOW),
            box((4.8, 3.5, 5.6), (11.2, 7.5, 10.4), GLOW),
        ]
        + disc(8, 8, 4, 9, 10.5, CLAY)
        + disc(8, 8, 2, 10.5, 12, CLAY)
    )


def wall_lantern(trim=IRON, s=1.0):
    """A lantern hung from an iron bracket on the north wall."""
    plate = [
        box((6, 8, 0), (10, 15, 1), trim),
        box((7.4, 13, 1), (8.6, 14, 7), IRON),
        box((7.6, 11, 6.4), (8.4, 13, 7.2), IRON),
    ]
    return plate + lantern(trim, s, 11 - 10 * s, 8, 6.8)


def sconce():
    """A brass wall plate holding a lit candle on a small tray."""
    return [
        box((6, 4, 0), (10, 12, 1), BRASS),
        box((7, 5, 1), (9, 6, 5), BRASS),
        box((6, 6, 2), (10, 7, 6), BRASS),
        box((7.2, 7, 3.2), (8.8, 11, 4.8), WAX),
        box((7.6, 11, 3.6), (8.4, 13, 4.4), FLAME),
    ]


def wizard_lamp():
    """A wall bracket holding a floating crystal."""
    return [box((6, 6, 0), (10, 14, 1), IRON), box((7.4, 9, 1), (8.6, 10.2, 5), IRON)] + ball(
        8, 9.6, 6.5, 2.6, CRYSTAL
    )


def post_base():
    """The foot of a wooden lantern post."""
    return [box((5, 0, 5), (11, 2, 11), COBBLE), box((6, 2, 6), (10, 16, 10), BARK, top=RINGS)]


def post_upper():
    """A plain length of wooden lantern post."""
    return [box((6.5, 0, 6.5), (9.5, 16, 9.5), BARK, top=RINGS)]


def post_lantern():
    """The top of a lantern post: an arm reaching south with a hanging lantern."""
    return [
        box((6.5, 0, 2), (9.5, 12, 5), BARK, top=RINGS),
        box((6.5, 12, 2), (9.5, 13.5, 14), BARK),
        box((7.6, 10.5, 11.6), (8.4, 12, 12.4), IRON),
    ] + lantern(IRON, 0.9, 2, 8, 12)


def shell_lamp():
    """A scallop shell sheltering a glowing pearl."""
    fan = [
        box((2 + i * 2.4, 0, 2), (4 + i * 2.4, 9 - abs(i - 2) * 1.5, 4), CORAL) for i in range(5)
    ]
    return fan + [box((3, 0, 4), (13, 2, 12), CORAL)] + ball(8, 5, 7.5, 2.8, GLOW)


def street_lamp(tall):
    """An iron street lamp: a pole on a stepped foot and a lamp head, taller when `tall`."""
    pole = [box((5.5, 0, 5.5), (10.5, 1.5, 10.5), IRON), box((6.5, 1.5, 6.5), (9.5, 3, 9.5), IRON)]
    if tall:
        pole += [
            box((7.4, 3, 7.4), (8.6, 14, 8.6), IRON),
            box((7.4, 13, 7.4), (8.6, 14.5, 14), IRON),
            box((7.6, 11, 12.6), (8.4, 13, 13.4), IRON),
        ] + lantern(IRON, 0.7, 5.2, 8, 13)
        return pole
    return pole + [box((7.2, 3, 7.2), (8.8, 10, 8.8), IRON)] + lantern(IRON, 0.85, 10)


# --- Stone, crystal and curios ------------------------------------------------------------


def carved_block(face, trim):
    """A carved block: a panel of `face` framed by `trim` pillars at the corners."""
    out = [box((1, 0, 1), (15, 16, 15), face)]
    out += legs((0, 0), (16, 16), 16, 2.5, trim)
    return out + [box((0, 0, 0), (16, 2, 16), trim), box((0, 14, 0), (16, 16, 16), trim)]


def crystal_ball():
    """A clear crystal ball on a brass stand."""
    return disc(8, 8, 3.5, 0, 1, BRASS) + disc(8, 8, 2, 1, 4, BRASS) + ball(8, 8.5, 8, 4.5, CRYSTAL)


def crystals(tex, scale):
    """A cluster of prisms: a tall central one and four leaning ones, scaled by `scale`."""
    h = 14 * scale
    out = [
        box((6.5, 0, 6.5), (9.5, h, 9.5), tex),
        box((7.2, h, 7.2), (8.8, h + 1.5 * scale, 8.8), tex),
    ]
    for axis, angle, dx, dz in (
        ("x", 22.5, 0, -3),
        ("x", -22.5, 0, 3),
        ("z", 22.5, 3, 0),
        ("z", -22.5, -3, 0),
    ):
        x, z = 8 + dx, 8 + dz
        out.append(
            box(
                (x - 1.2, 0, z - 1.2),
                (x + 1.2, h * 0.6, z + 1.2),
                tex,
                rot=(axis, angle, (x, 0, z)),
            )
        )
    return out


def spike(tex):
    """A tapering spike of `tex` in four steps."""
    return [
        box((8 - w, y0, 8 - w), (8 + w, y1, 8 + w), tex)
        for w, y0, y1 in ((4, 0, 4), (3, 4, 8), (2, 8, 12), (1, 12, 15.5))
    ]


def fountain():
    """A sandstone basin of water with a spouting column."""
    return (
        rim((0, 0), (16, 16), 0, 5, 1.5, SANDSTONE)
        + [box((1.5, 0, 1.5), (14.5, 4, 14.5), SANDSTONE, top=WATER)]
        + disc(8, 8, 1.6, 4, 11, SANDSTONE)
        + disc(8, 8, 3.5, 11, 12.5, SANDSTONE, top=WATER)
        + [box((7.5, 12.5, 7.5), (8.5, 15, 8.5), WATER)]
    )


def gravestone():
    """A rounded headstone over a grassy mound."""
    return [
        box((3, 0, 2), (13, 10, 4.5), COBBLE),
        box((4, 10, 2), (12, 12, 4.5), COBBLE),
        box((5.5, 12, 2), (10.5, 13, 4.5), COBBLE),
        box((7.3, 5, 4.5), (8.7, 9.5, 4.8), BLACK),
        box((6, 7.3, 4.5), (10, 8.2, 4.8), BLACK),
        box((3, 0, 4.5), (13, 2, 14), SOIL, top=LEAF),
    ]


def trap(armed):
    """A clay pressure plate with spike holes; spikes thrust up when sprung."""
    out = [box((1, 0, 1), (15, 1, 15), CLAY)]
    holes = [(x, z) for x in (3.5, 7.5, 11.5) for z in (3.5, 7.5, 11.5)]
    out += [box((x, 1, z), (x + 1, 1.1, z + 1), BLACK) for x, z in holes]
    if armed:
        out += [box((x + 0.2, 1, z + 0.2), (x + 0.8, 8, z + 0.8), IRON) for x, z in holes]
    return out


def emblem():
    """A round coral emblem on the north wall with a gold boss."""
    return (
        rounded("z", (8, 8), 6, 0, 1.5, CORAL)
        + rounded("z", (8, 8), 3, 1.5, 2.5, GOLD)
        + rounded("z", (8, 8), 1.2, 2.5, 3, CORAL)
    )


def pillar(tex):
    """A column with a stepped base and capital."""
    return (
        [box((1, 0, 1), (15, 2, 15), tex), box((2, 2, 2), (14, 3, 14), tex)]
        + disc(8, 8, 5, 3, 13, tex)
        + [box((2, 13, 2), (14, 14, 14), tex), box((1, 14, 1), (15, 16, 15), tex)]
    )


def statue():
    """A small clay figure standing on a plinth."""
    return [
        box((3, 0, 3), (13, 3, 13), CLAY),
        box((5.5, 3, 6.5), (7.5, 8, 9.5), CLAY),
        box((8.5, 3, 6.5), (10.5, 8, 9.5), CLAY),
        box((5, 8, 6), (11, 13, 10), CLAY),
        box((3.5, 8.5, 7), (5, 12.5, 9), CLAY),
        box((11, 8.5, 7), (12.5, 12.5, 9), CLAY),
        box((6, 13, 6.5), (10, 16, 9.5), CLAY),
        box((6.6, 14.2, 9.5), (7.6, 15, 9.8), BLACK),
        box((8.4, 14.2, 9.5), (9.4, 15, 9.8), BLACK),
    ]


def vent():
    """A rocky underwater chimney with a glowing throat."""
    return (
        disc(8, 8, 6, 0, 4, COBBLE)
        + disc(8, 8, 4.5, 4, 8, COBBLE)
        + disc(8, 8, 3.2, 8, 11, COBBLE)
        + disc(8, 8, 2, 11, 11.2, EMBERS)
    )


# --- Posts, tools and wall hangings -------------------------------------------------------


def bell():
    """A brass bell hung from a beam between two posts."""
    return (
        [
            box((0, 0, 6.5), (2.5, 16, 9.5), BARK),
            box((13.5, 0, 6.5), (16, 16, 9.5), BARK),
            box((0, 14, 6.5), (16, 16, 9.5), BARK),
            box((7.5, 12, 7.5), (8.5, 14, 8.5), IRON),
        ]
        + disc(8, 8, 2, 10, 12, BRASS)
        + disc(8, 8, 3, 7, 10, BRASS)
        + disc(8, 8, 4, 5, 7, BRASS)
        + disc(8, 8, 1, 4, 5, IRON)
    )


def keyhole(tex):
    """A waist-high pedestal of `tex` with an iron lock plate facing south."""
    return [
        box((4, 0, 4), (12, 2, 12), tex),
        box((5, 2, 5), (11, 12, 11), tex),
        box((4, 12, 4), (12, 14, 12), tex),
        box((6, 5, 11), (10, 10, 11.6), IRON),
        box((7.5, 6, 11.6), (8.5, 8.5, 11.8), BLACK),
        box((7.2, 8, 11.6), (8.8, 9, 11.8), BLACK),
    ]


def broom():
    """A broom leaning against the north wall, bristles down."""
    return lean(
        [
            box((7.5, 3, 7.5), (8.5, 16, 8.5), OAK),
            box((6, 0, 6.5), (10, 4, 9.5), STRAW),
            box((5.8, 3, 6.3), (10.2, 4, 9.7), CLOTH["blue"]),
        ],
        -22.5,
        "x",
        (8, 0, 12),
    )


def against_wall(parts):
    """Leans a tool on the north wall."""
    return lean(parts, -22.5, "x", (8, 0, 12))


def shovel():
    """A shovel leaning on the north wall, blade down and a grip on top."""
    return against_wall(
        [
            box((7.5, 4, 7.5), (8.5, 16, 8.5), OAK),
            box((5.5, 0, 7.3), (10.5, 5, 8.7), IRON),
            box((6.5, 15, 7.2), (9.5, 16, 8.8), OAK),
        ]
    )


def pitchfork():
    """A pitchfork leaning on the north wall with its three tines uppermost."""
    tines = [box((x, 13, 7.6), (x + 0.8, 16, 8.4), IRON) for x in (5.5, 7.6, 9.7)]
    return against_wall(
        [box((7.5, 0, 7.5), (8.5, 15, 8.5), OAK), box((5.5, 12, 7.4), (10.5, 13, 8.6), IRON)]
        + tines
    )


def rake():
    """A rake leaning on the north wall with its toothed head uppermost."""
    teeth = [box((x, 15.2, 7.8), (x + 0.6, 16, 8.2), IRON) for x in (4.3, 6.1, 7.9, 9.7, 11.4)]
    return against_wall(
        [box((7.5, 0, 7.5), (8.5, 15, 8.5), OAK), box((4, 14, 7), (12, 15.2, 9), OAK)] + teeth
    )


def wall_board(tools):
    """A plank board on the north wall with `tools` hung on pegs."""
    return [box((1, 4, 0), (15, 15, 1), OAK)] + tools


def carpenter_tools():
    """A board of carpenter's tools: a saw, a mallet, chisels and an awl."""
    return wall_board(
        [
            box((2.5, 6, 1), (7.5, 11, 1.5), IRON),
            box((6.5, 10, 1), (8, 13, 2), OAK),
            box((9, 7, 1), (10, 13, 2), OAK),
            box((8.3, 12, 1), (10.7, 14, 2.4), IRON),
            box((12, 6, 1), (13, 12, 2), OAK),
            box((12.2, 5, 1.2), (12.8, 6, 1.8), IRON),
        ]
    )


def forge_tools():
    """A board of smith's tools: tongs, a hammer and a dark file."""
    return wall_board(
        [
            box((3, 6, 1), (4, 13, 2), IRON),
            box((4.5, 6, 1), (5.5, 13, 2), IRON),
            box((7.5, 6, 1), (8.5, 12, 2), OAK),
            box((6.5, 11, 1), (9.5, 13.5, 2.8), IRON),
            box((11, 7, 1), (13, 13, 2), BLACK),
        ]
    )


def coat_rack(tex):
    """A standing coat rack with hooks and a hanging cloak."""
    return [
        box((5, 0, 5), (11, 1, 11), tex),
        box((7.3, 1, 7.3), (8.7, 15, 8.7), tex),
        box((4, 13, 7.5), (12, 14, 8.5), tex),
        box((7.5, 13, 4), (8.5, 14, 12), tex),
    ] + [box((9, 6, 8.7), (12, 13.5, 10), CLOTH["green"])]


def shield():
    """A round iron shield with a red field hung on the north wall."""
    return (
        rounded("z", (8, 9), 6, 0, 1.2, IRON)
        + rounded("z", (8, 9), 4.5, 1.2, 1.8, CLOTH["red"])
        + rounded("z", (8, 9), 1.5, 1.8, 2.8, BRASS)
    )


def gear():
    """A large upright cog with a brass hub."""
    teeth = [
        box((1, 7, 6.5), (15, 9, 9.5), IRON, rot=("z", a, (8, 8, 8)))
        for a in (0, 45, -45, 22.5, -22.5)
    ]
    teeth.append(box((7, 1, 6.5), (9, 15, 9.5), IRON))
    return teeth + rounded("z", (8, 8), 5, 6.8, 9.2, IRON) + rounded("z", (8, 8), 1.8, 6, 10, BRASS)


def hanging_sign():
    """A plank sign hung on two chains from the block above."""
    return [
        box((2, 4, 7), (14, 11, 9), OAK),
        box((2, 3.5, 6.8), (14, 4.5, 9.2), BARK),
        box((2, 10.5, 6.8), (14, 11.5, 9.2), BARK),
        box((3.5, 11.5, 7.6), (4.3, 16, 8.4), IRON),
        box((11.7, 11.5, 7.6), (12.5, 16, 8.4), IRON),
    ]


def helm():
    """An iron helmet on a wooden stand."""
    return (
        disc(8, 8, 3, 0, 1, OAK)
        + [box((7.2, 1, 7.2), (8.8, 6, 8.8), OAK)]
        + disc(8, 8, 3.6, 6, 10, IRON)
        + disc(8, 8, 2.6, 10, 12, IRON)
        + [
            box((7.5, 6, 11.4), (8.5, 10, 12.1), IRON),
            box((7.4, 12, 5), (8.6, 14, 11), CLOTH["red"]),
        ]
    )


def chain(tex):
    """A vertical chain of alternating links."""
    out = []
    for i, y in enumerate(range(0, 16, 3)):
        if i % 2:
            out += [
                box((7.6, y, 6.6), (8.4, y + 3.4, 7.4), tex),
                box((7.6, y, 8.6), (8.4, y + 3.4, 9.4), tex),
                box((7.6, y, 6.6), (8.4, y + 0.8, 9.4), tex),
                box((7.6, y + 2.6, 6.6), (8.4, y + 3.4, 9.4), tex),
            ]
        else:
            out += [
                box((6.6, y, 7.6), (7.4, y + 3.4, 8.4), tex),
                box((8.6, y, 7.6), (9.4, y + 3.4, 8.4), tex),
                box((6.6, y, 7.6), (9.4, y + 0.8, 8.4), tex),
                box((6.6, y + 2.6, 7.6), (9.4, y + 3.4, 8.4), tex),
            ]
    return out


def rope():
    """A hanging rope with a knot near its end."""
    return [box((7.3, 0, 7.3), (8.7, 16, 8.7), ROPE), box((6.8, 2, 6.8), (9.2, 4, 9.2), ROPE)]


def rope_coil():
    """A coil of rope lying on the floor."""
    out = []
    for i, r in enumerate((6, 4.8, 3.6)):
        out += rim((8 - r, 8 - r), (8 + r, 8 + r), i * 1.4, (i + 1) * 1.4, 1.4, ROPE)
    return out


def scarecrow():
    """A scarecrow on a post: straw head under a hat, a shirt on a crossbar."""
    return [
        box((7.3, 0, 7.3), (8.7, 12, 8.7), BARK),
        box((1, 10, 7.4), (15, 11.2, 8.6), BARK),
        box((5, 5, 6), (11, 11.5, 10), CLOTH["red"]),
        box((2, 9.6, 6.6), (5, 11.6, 9.4), CLOTH["red"]),
        box((11, 9.6, 6.6), (14, 11.6, 9.4), CLOTH["red"]),
        box((5.5, 11.5, 5.5), (10.5, 15, 10.5), STRAW),
        box((4.5, 15, 4.5), (11.5, 15.6, 11.5), LEATHER),
        box((6, 15.6, 6), (10, 16, 10), LEATHER),
        box((6.5, 13, 10.5), (7.5, 14, 10.7), BLACK),
        box((8.5, 13, 10.5), (9.5, 14, 10.7), BLACK),
    ]


def signpost():
    """A plank sign on a post."""
    return [
        box((7, 0, 7), (9, 12, 9), BARK),
        box((1, 8, 6), (15, 15, 8), OAK),
        box((1, 7.5, 5.8), (15, 8.3, 8.2), BARK),
    ]


def plaque(head):
    """A mounted `head` on an oval plaque on the north wall."""
    return [box((4, 4, 0), (12, 13, 1), OAK), box((3, 5, 0), (13, 12, 1), OAK)] + head


def trophy_bear():
    """A bear's head with round ears, a dark nose and eyes."""
    return plaque(
        [
            box((5, 5.5, 1), (11, 11.5, 6), FUR),
            box((6.5, 6, 6), (9.5, 8.5, 8), FUR),
            box((7.4, 7.6, 8), (8.6, 8.4, 8.3), BLACK),
            box((5, 11, 2), (6.5, 12.5, 3.5), FUR),
            box((9.5, 11, 2), (11, 12.5, 3.5), FUR),
            box((6, 9.5, 6), (7, 10.4, 6.2), BLACK),
            box((9, 9.5, 6), (10, 10.4, 6.2), BLACK),
        ]
    )


def trophy_deer():
    """A deer's head with a long muzzle and branching antlers."""
    head = [
        box((6, 6, 1), (10, 11, 5), LEATHER),
        box((6.8, 5.5, 5), (9.2, 8.5, 8), LEATHER),
        box((7.4, 6, 8), (8.6, 7, 8.2), BLACK),
    ]
    for x, d in ((6, -1), (9, 1)):
        head += [
            box((x, 11, 2.5), (x + 1, 15, 3.5), BONE),
            box((x + d * 1.5, 13, 2.5), (x + 1 + d * 1.5, 14, 3.5), BONE),
            box((x + d * 2.5, 14, 2.5), (x + 1 + d * 2.5, 16, 3.5), BONE),
        ]
    return plaque(head)


# --- Fences, carts and ladders ------------------------------------------------------------


def fence_post():
    """A single fence post with a capped top."""
    return [
        box((6, 0, 6), (10, 15, 10), BARK, top=RINGS),
        box((5.5, 15, 5.5), (10.5, 16, 10.5), OAK),
    ]


def railing():
    """Two posts joined by a pair of rails."""
    return [
        box((0, 0, 6.5), (2.5, 16, 9.5), BARK, top=RINGS),
        box((13.5, 0, 6.5), (16, 16, 9.5), BARK, top=RINGS),
        box((2.5, 5, 7.2), (13.5, 7, 8.8), OAK),
        box((2.5, 12, 7.2), (13.5, 14, 8.8), OAK),
    ]


def cart_head():
    """The north block of a three-block hand cart: two handles joined by a crossbar, on props."""
    return [
        box((2, 6, 0), (3.5, 7.5, 16), OAK),
        box((12.5, 6, 0), (14, 7.5, 16), OAK),
        box((2, 6, 2), (14, 7.5, 3.5), OAK),
        box((2.3, 0, 8), (3.3, 6, 9), OAK),
        box((12.7, 0, 8), (13.7, 6, 9), OAK),
    ]


def cart_box():
    """The floor and side boards shared by the middle and tail blocks of a hand cart."""
    return [
        box((1, 5, 0), (15, 6.5, 16), OAK),
        box((1, 6.5, 0), (2, 11, 16), OAK),
        box((14, 6.5, 0), (15, 11, 16), OAK),
    ]


def cart_middle():
    """The middle block of a hand cart: a load of straw over two spoked wheels."""
    out = cart_box() + [box((2, 6.5, 0), (14, 8, 16), STRAW)]
    for x0, x1 in ((-0.5, 1), (15, 16.5)):
        out += rounded("x", (5.5, 8), 5.5, x0, x1, OAK) + rounded(
            "x", (5.5, 8), 1.5, x0 - 0.2, x1 + 0.2, IRON
        )
    return out


def cart_tail():
    """The south block of a hand cart, closed by a tailboard."""
    return cart_box() + [box((2, 6.5, 14.5), (14, 11, 16), OAK)]


def ladder():
    """Two rails and four rungs against the north wall."""
    return [box((2, 0, 0), (4, 16, 2), OAK), box((12, 0, 0), (14, 16, 2), OAK)] + [
        box((4, y, 0.3), (12, y + 1.2, 1.7), OAK) for y in (2, 6, 10, 14)
    ]


# --- Seats, shelves and tables ------------------------------------------------------------


def bench():
    """A plank bench with board legs and a stretcher."""
    return [
        box((0, 6, 3), (16, 8, 13), OAK),
        box((1.5, 0, 4), (3.5, 6, 12), OAK),
        box((12.5, 0, 4), (14.5, 6, 12), OAK),
        box((3.5, 2, 7), (12.5, 3.5, 9), OAK),
    ]


def chair():
    """A chair with four legs and a slatted back."""
    return legs((2, 2), (14, 14), 7) + [
        box((1, 7, 1), (15, 9, 15), OAK),
        box((1.5, 9, 1), (3.5, 16, 3), OAK),
        box((12.5, 9, 1), (14.5, 16, 3), OAK),
        box((3.5, 11, 1.5), (12.5, 12.5, 2.5), OAK),
        box((3.5, 14, 1.5), (12.5, 15.5, 2.5), OAK),
    ]


def sofa():
    """A low sofa with plump cushions, a back and armrests."""
    return legs((1, 2), (15, 14), 2) + [
        box((0, 2, 1), (16, 6, 15), CLOTH["red"]),
        box((0, 6, 1), (16, 13, 4.5), CLOTH["red"]),
        box((0, 6, 4.5), (2.5, 9.5, 15), CLOTH["red"]),
        box((13.5, 6, 4.5), (16, 9.5, 15), CLOTH["red"]),
        box((2.5, 6, 4.5), (8, 8, 14.5), CLOTH["yellow"]),
        box((8, 6, 4.5), (13.5, 8, 14.5), CLOTH["yellow"]),
    ]


def cushion():
    """A plump floor cushion with gold tassels."""
    return [
        box((2, 0, 2), (14, 4, 14), CLOTH["purple"]),
        box((3, 4, 3), (13, 4.6, 13), CLOTH["purple"]),
    ] + legs((1.4, 1.4), (14.6, 14.6), 3, 1.2, GOLD, 1)


def bookshelf():
    """A tall shelf of books in a wooden case."""
    return [
        box((0, 0, 1), (16, 16, 15), OAK, front=BOOKS),
        box((0, 0, 14), (1.5, 16, 15.5), OAK),
        box((14.5, 0, 14), (16, 16, 15.5), OAK),
        box((0, 15, 14), (16, 16, 15.5), OAK),
        box((0, 0, 14), (16, 1, 15.5), OAK),
        box((0, 7.5, 14), (16, 8.5, 15.5), OAK),
    ]


def cupboard(tex):
    """A closed cupboard of `tex` with two doors and brass knobs."""
    return [
        box((1, 0, 2), (15, 14, 14), tex),
        box((0, 14, 1), (16, 15.5, 15), tex),
        box((1.5, 1, 14), (7.8, 13, 14.6), tex),
        box((8.2, 1, 14), (14.5, 13, 14.6), tex),
        box((6.6, 6.5, 14.6), (7.4, 7.5, 15.2), BRASS),
        box((8.6, 6.5, 14.6), (9.4, 7.5, 15.2), BRASS),
    ]


def drawers():
    """A chest of three drawers with brass pulls."""
    out = [box((1, 0, 2), (15, 13, 14), OAK), box((0, 13, 1), (16, 14.5, 15), OAK)]
    for y in (1, 5, 9):
        out += [
            box((1.6, y, 14), (14.4, y + 3.4, 14.6), OAK),
            box((7, y + 1.3, 14.6), (9, y + 2.1, 15.2), BRASS),
        ]
    return out


def wall_shelf():
    """A plank shelf on the north wall with a jar and a stack of books."""
    return (
        [
            box((0, 9, 0), (16, 10.5, 7), OAK),
            box((2, 6, 0), (3.5, 9, 5), OAK),
            box((12.5, 6, 0), (14, 9, 5), OAK),
        ]
        + disc(4.5, 3.5, 2, 10.5, 14, CERAMIC)
        + [
            box((9, 10.5, 1), (14, 12, 5), CLOTH["red"]),
            box((9.5, 12, 1.2), (13.5, 13.4, 4.6), CLOTH["blue"]),
        ]
    )


def wardrobe(tex):
    """A tall wardrobe of `tex` with two full doors, a cornice and feet."""
    return [
        box((1, 1, 2), (15, 15, 14), tex),
        box((0, 15, 1), (16, 16, 15), tex),
        box((1.6, 1.5, 14), (7.9, 14.5, 14.6), tex),
        box((8.1, 1.5, 14), (14.4, 14.5, 14.6), tex),
        box((6.8, 7, 14.6), (7.6, 9, 15.2), BRASS),
        box((8.4, 7, 14.6), (9.2, 9, 15.2), BRASS),
    ] + legs((1, 2), (15, 14), 1, 2, tex)


def bellows():
    """Blacksmith's bellows: two wedged boards joined by leather, with an iron nozzle."""
    return [
        box((2, 2, 3), (14, 3, 15), OAK),
        box((2, 5, 3), (14, 6, 15), OAK, rot=("x", -22.5, (8, 5, 3))),
        box((3, 3, 4), (13, 5.5, 14), LEATHER),
        box((7, 3, 0), (9, 4.5, 3), IRON),
        box((4, 0, 6), (6, 2, 8), OAK),
        box((10, 0, 6), (12, 2, 8), OAK),
        box((7, 6, 14), (9, 12, 16), OAK),
    ]


def log_cutter():
    """A sawhorse holding a log with a saw blade biting into it."""
    out = []
    for x in (2, 12):
        out += [
            box((x, 0, 7.2), (x + 1.6, 9, 8.8), OAK, rot=("z", a, (x + 0.8, 4.5, 8)))
            for a in (22.5, -22.5)
        ]
    return out + [
        box((0, 9, 5.5), (16, 14, 10.5), BARK),
        box((-EPS, 9, 5.5), (0, 14, 10.5), RINGS, faces=("west",)),
        box((7.5, 10, 3), (8.3, 16, 13), IRON),
    ]


def counter():
    """A solid shop counter with an overhanging top."""
    return [
        box((0, 0, 2), (16, 13, 15), OAK),
        box((0, 13, 1), (16, 15, 16), BARK),
        box((0, 0, 14.6), (16, 1.5, 15.2), BARK),
    ]


def table():
    """A table with four legs."""
    return legs((1, 1), (15, 15), 13) + [box((0, 13, 0), (16, 15, 16), OAK)]


def loom():
    """A floor loom: a frame strung with warp threads, half woven."""
    out = [
        box((0, 0, 6), (2, 15, 10), OAK),
        box((14, 0, 6), (16, 15, 10), OAK),
        box((0, 13, 6.5), (16, 15, 9.5), OAK),
        box((0, 2, 6.5), (16, 4, 9.5), OAK),
    ]
    out += [box((x, 4, 7.8), (x + 0.4, 13, 8.2), CLOTH["white"]) for x in range(3, 13, 2)]
    return out + [
        box((2, 4, 7.6), (14, 8.5, 8.4), CLOTH["red"]),
        box((2, 8.5, 7), (14, 9.5, 9), OAK),
    ]


def spinning_wheel():
    """A spinning wheel standing on a low bench."""
    out = [
        box((2, 0, 3), (4, 5, 13), OAK),
        box((12, 0, 3), (14, 5, 13), OAK),
        box((1, 5, 3), (15, 6.5, 13), OAK),
    ]
    out += rounded("x", (11, 8), 4.5, 7.4, 8.6, OAK) + rounded("x", (11, 8), 1.4, 7, 9, BRASS)
    return out + [box((7.5, 6.5, 7.5), (8.5, 11, 8.5), OAK), box((3, 6.5, 11), (5, 9, 12.5), STRAW)]


def tanning_rack():
    """A hide stretched on a frame with cords."""
    return [
        box((0, 0, 7), (2, 16, 9), BARK),
        box((14, 0, 7), (16, 16, 9), BARK),
        box((0, 14, 7), (16, 15.5, 9), BARK),
        box((0, 1, 7), (16, 2.5, 9), BARK),
        box((3, 3.5, 7.6), (13, 13, 8.4), LEATHER),
        box((2, 7.5, 7.8), (14, 8.5, 8.2), ROPE),
    ]


def wall_table(tex):
    """A narrow table of `tex` fixed to the north wall on two front legs."""
    return [
        box((0, 11, 0), (16, 13, 9), tex),
        box((1, 0, 6), (3, 11, 8), tex),
        box((13, 0, 6), (15, 11, 8), tex),
    ]


# --- Timber and windows -------------------------------------------------------------------


def hay():
    """A hay bale bound with two cords."""
    return [
        box((1, 0, 1), (15, 12, 15), STRAW, turn=True),
        box((4, -EPS, 0.8), (5, 12.2, 15.2), ROPE),
        box((11, -EPS, 0.8), (12, 12.2, 15.2), ROPE),
    ]


def logs(side, end, size, count):
    """A stack of `count` logs lying north-south, `size` thick, with ringed ends."""
    out, rows = [], ((count + 1) // 2, count // 2)
    for row, n in enumerate(rows):
        for i in range(n):
            x = 8 - n * size / 2 + i * size
            y = row * size * 0.85
            out.append(
                box((x, y, 0), (x + size, y + size, 16), side, ends=end, whole=("north", "south"))
            )
    return out


def framed(tex, trim, cross=True):
    """A pane of `tex` in a deep frame of `trim` set in the middle of the block, with a cross
    mullion when `cross`."""
    out = [box((1.5, 1.5, 7.5), (14.5, 14.5, 8.5), tex)] + frame(0, 0, 16, 16, 6.5, 9.5, 1.5, trim)
    if cross:
        out += [box((7.3, 1.5, 7), (8.7, 14.5, 9), trim), box((1.5, 7.3, 7), (14.5, 8.7, 9), trim)]
    return out


def mirror(frame):
    """A mirror in a `frame` hung on the north wall."""
    return [box((3, 2, 0), (13, 15, 1.2), frame), box((4, 3, 1.2), (12, 14, 1.5), MIRROR)]


# Furnishings drawn by existing block models, with the sprites that use them.
EXTERNAL = {
    "chest": "Chest ChestBuried ChestWoodDouble CommonLockedChest CoralChest DungeonChest0 "
    "DungeonChest1 DungeonChest2 DungeonChest3 DungeonChest4 DungeonChest5 PirateChest "
    "SahaginChest TerracottaChest WitchChest",
    "crafting_table": "CarpenterTable CraftingBench DismantlingBench RepairBench SmithingTable",
    "furnace": "Forge Forge0 Hearth OvenArabic",
}
# Models that hang from the block above instead of standing on the floor.
HANGING = ("hanging_basket", "hanging_sign")
# These groups refer to model axes, so every sprite reusing a mesh turns the same way.
# Box fronts and the long-axis families share +Z. External chests and furnaces face -Z.
FRONT = {
    "anvil", "barricade", "bed_single", "bedroll", "bedroll_red", "bedroll_white", "bellows",
    "bench", "bookshelf", "broom", "cart_head", "cart_middle", "cart_tail", "chair", "counter",
    "cupboard", "cupboard_clay", "door", "door_bars", "door_dark", "door_double", "door_key",
    "door_key_bone", "door_key_brass", "door_key_clay", "door_key_coral", "door_key_dark",
    "drawers", "drop_gate_bottom", "fence_gate", "folding_screen", "gear", "glass_pane",
    "gravestone", "hanging_sign", "helm", "keyhole_bone", "keyhole_brass", "keyhole_clay",
    "keyhole_coral", "keyhole_glass", "keyhole_stone", "log_cutter", "logs", "logs_branch",
    "logs_core", "loom", "magic_barrier", "pitchfork", "planter", "post_lantern", "railing",
    "rake", "scarecrow", "shovel", "signpost", "sofa", "spinning_wheel", "statue",
    "tanning_rack", "tent", "totem", "trough", "wall", "wardrobe", "wardrobe_clay", "window",
    "window_arabic", "window_sea", "window_witch", "wreath",
}
# A wall model has its back against the north edge of its unrotated cell.
WALL = {
    "carpenter_tools", "emblem", "forge_tools", "ladder", "mirror", "mirror_clay", "sconce",
    "shield", "trophy_bear", "trophy_deer", "wall_lamp_small", "wall_lantern_bark",
    "wall_lantern_clay", "wall_lantern_iron", "wall_lantern_red", "wall_lantern_wood",
    "wall_shelf", "wall_table", "wall_table_clay", "wall_wizard",
}
# Upstream bed families by blanket color.
BEDS = {
    "blue": "Cliff",
    "white": "Coastal",
    "yellow": "Desert",
    "red": "Savannah",
    "green": "WoodWoodland",
}


def shapes():
    """Every generated furnishing model by name: its elements and the upstream sprite names
    it stands for, space separated."""
    out = {
        "anvil": (anvil(), "Anvil"),
        "barrel": (barrel(OAK), "Barrel"),
        "barrel_water": (barrel(WATER), "BarrelWoodWater"),
        "barrel_coal": (barrel(COAL), "BarrelWoodCoal"),
        "basket_l": (basket(14, 9), "BasketWovenL"),
        "basket_m": (basket(11, 7), "BasketWovenM"),
        "basket_s": (basket(8, 5), "BasketWovenS"),
        "hanging_basket": (hanging_basket(), "HangingBasket"),
        "bomb": (bomb(), "Bomb"),
        "bowl": (bowl(), "Bowl"),
        "bucket": (bucket(), "BucketWoodM"),
        "cauldron": (cauldron(), "Cauldron"),
        "cooking_pot": (cooking_pot(), "CookingPot"),
        "jug": (jug(), "JugArabic JugClayM"),
        "jug_set": (jug_set(), "JugAndBowlArabic JugAndCupsCoastal DecorSetArabic"),
        "urn": (urn(), "HaniwaUrn"),
        "flowerpot": (planted((4, 4), (12, 12), 6, OAK), "FlowerpotWoodWoodlandS"),
        "planter": (planted((1, 4), (15, 12), 5, OAK), "Planter"),
        "totem": (totem(), "GnarlingCarving"),
        "melon": (melon(), "Melon"),
        "orb": (orb(), "Orb"),
        "potion": (bottle(True), "PotionMinor"),
        "vial": (bottle(False), "VialEmpty"),
        "trough": (trough(), "Quench0"),
        "sack": (sack(), "SackLeatherM"),
        "crate": (crate(14, 14), "Crate CarpenterCrateWoodL"),
        "crate_block": (crate(16, 16), "CrateBlock"),
        "crate_small": (crate(10, 10), "CarpenterCrateWoodS"),
        "bed_single": (bed("single", "red"), "BedMesa"),
        "bedroll": (bedroll(LEATHER), "Bedroll"),
        "bedroll_red": (bedroll(CLOTH["red"]), "BedrollPirate"),
        "bedroll_white": (bedroll(CLOTH["white"], LEATHER), "BedrollSnow"),
        "bones": (bones(), "Bones"),
        "ornament": (ornament(), "ChristmasOrnament"),
        "wreath": (wreath(), "ChristmasWreath"),
        "cobweb": (cobweb(), "EnsnaringWeb"),
        "big_leaf": (big_leaf(), "LegoomLeaf"),
        "seal": (seal(), "MagicalSeal"),
        "urchin": (urchin(), "SeaUrchin"),
        "door": (door(OAK, BARK), "Door"),
        "door_dark": (door(BARK, BLACK), "DoorDark"),
        "door_bars": (bars(), "DoorBars DropGate"),
        "door_double": (double_door(), "DoorWide DoorWideAirship"),
        "drop_gate_bottom": (bars(True), "DropGateBottom"),
        "fence_gate": (fence_gate(), "FenceWoodGateWoodland"),
        "glass_pane": (pane(GLASS, IRON), "GlassBarrier"),
        "magic_barrier": (pane(CRYSTAL, CRYSTAL), "MagicalBarrier"),
        "wall": (wall(), "OneWayWall"),
        "folding_screen": (folding_screen(), "SepareArabic"),
        "tent": (tent(), "Tent"),
        "barricade": (barricade(), "WoodBarricades"),
        "door_key": (door(OAK, BARK, True), "KeyDoor"),
        "door_key_bone": (door(BONE, BLACK, True), "BoneKeyDoor"),
        "door_key_clay": (door(CLAY, SANDSTONE, True), "HaniwaKeyDoor TerracottaKeyDoor"),
        "door_key_dark": (door(BARK, BLACK, True), "VampireKeyDoor"),
        "door_key_coral": (door(CORAL, SANDSTONE, True), "SahaginKeyDoor"),
        "door_key_brass": (door(OAK, BRASS, True), "MyrmidonKeyDoor"),
        "bonfire_lit": (bonfire(True), "BonfireMLit"),
        "bonfire_unlit": (bonfire(False), "BonfireMUnlit"),
        "candle": (candle(), "Candle"),
        "gem_light": (gem_light(), "DiamondLight"),
        "ember_pile": (ember_pile(), "Ember"),
        "fire": (fire_block(), "FireBlock"),
        "fire_bowl": (fire_bowl(), "FireBowlGround"),
        "hot_plate": (hot_plate(), "HotSurface"),
        "lamp_post": (lamp_post(), "LampMetalBase"),
        "lamp_roof_cyan": (roofed_lamp(TILE_CYAN), "LampMetalShinglesCyan"),
        "lamp_roof_red": (roofed_lamp(TILE_RED), "LampMetalShinglesRed"),
        "lamp_clay": (clay_lamp(), "LampTerracotta"),
        "lantern_iron": (lantern(IRON), "Lantern LanternAirshipGroundBlackS"),
        "lantern_wood": (lantern(OAK), "LanternAirshipGroundBrownS"),
        "lantern_bark": (lantern(BARK), "LanternAirshipGroundChestnutS"),
        "lantern_red": (lantern(CLOTH["red"]), "LanternAirshipGroundRedS"),
        "lantern_clay": (lantern(CLAY), "MesaLantern"),
        "wall_lantern_iron": (wall_lantern(IRON), "LanternAirshipWallBlackS WallLamp"),
        "wall_lantern_wood": (wall_lantern(OAK), "LanternAirshipWallBrownS"),
        "wall_lantern_bark": (wall_lantern(BARK), "LanternAirshipWallChestnutS"),
        "wall_lantern_red": (wall_lantern(CLOTH["red"]), "LanternAirshipWallRedS"),
        "wall_lantern_clay": (wall_lantern(CLAY), "WallLampMesa"),
        "wall_lamp_small": (wall_lantern(IRON, 0.7), "WallLampSmall"),
        "wall_wizard": (wizard_lamp(), "WallLampWizard"),
        "sconce": (sconce(), "WallSconce"),
        "post_base": (post_base(), "LanternpostWoodBase"),
        "post_upper": (post_upper(), "LanternpostWoodUpper"),
        "post_lantern": (post_lantern(), "LanternpostWoodLantern"),
        "shell_lamp": (shell_lamp(), "SeashellLantern"),
        "street_lamp": (street_lamp(False), "StreetLamp"),
        "street_lamp_tall": (street_lamp(True), "StreetLampTall"),
        "cliff_block": (carved_block(COBBLE, COBBLE), "CliffDecorBlock"),
        "sea_block": (carved_block(CORAL, SANDSTONE), "SeaDecorBlock"),
        "clay_block": (carved_block(CLAY, SANDSTONE), "TerracottaBlock"),
        "crystal_ball": (crystal_ball(), "CrystalBall"),
        "crystals_high": (crystals(CRYSTAL, 1), "CrystalHigh"),
        "crystals_low": (crystals(CRYSTAL, 0.55), "CrystalLow GlowIceCrystal"),
        "ice_crystals": (crystals(ICE, 0.8), "IceCrystal"),
        "ice_spike": (spike(ICE), "IceSpike"),
        "iron_spike": (spike(IRON), "IronSpike"),
        "fountain": (fountain(), "FountainArabic"),
        "gravestone": (gravestone(), "Gravestone"),
        "trap": (trap(False), "HaniwaTrap"),
        "trap_sprung": (trap(True), "HaniwaTrapTriggered"),
        "emblem": (emblem(), "SeaDecorEmblem"),
        "pillar": (pillar(CORAL), "SeaDecorPillar"),
        "statue": (statue(), "TerracottaStatue"),
        "vent": (vent(), "UnderwaterVent"),
        "bell": (bell(), "Bell"),
        "keyhole_stone": (keyhole(COBBLE), "Keyhole KeyholeBars MinotaurKeyhole"),
        "keyhole_clay": (keyhole(CLAY), "HaniwaKeyhole TerracottaKeyhole"),
        "keyhole_bone": (keyhole(BONE), "BoneKeyhole VampireKeyhole"),
        "keyhole_glass": (keyhole(CRYSTAL), "GlassKeyhole"),
        "keyhole_brass": (keyhole(BRASS), "MyrmidonKeyhole"),
        "keyhole_coral": (keyhole(CORAL), "SahaginKeyhole"),
        "broom": (broom(), "BroomWoodWoodlandBlue"),
        "pitchfork": (pitchfork(), "PitchforkWoodWoodlandGreen"),
        "rake": (rake(), "RakeWoodWoodland"),
        "shovel": (shovel(), "ShovelWoodWoodlandGreen"),
        "carpenter_tools": (carpenter_tools(), "CarpenterToolsWall"),
        "forge_tools": (forge_tools(), "ForgeTools"),
        "coat_rack_iron": (coat_rack(IRON), "CoatrackMetalWoodland"),
        "coat_rack_wood": (coat_rack(OAK), "CoatrackWoodWoodland"),
        "shield": (shield(), "DungeonWallDecor"),
        "gear": (gear(), "GearWheel0"),
        "hanging_sign": (hanging_sign(), "HangingSign"),
        "helm": (helm(), "Helm"),
        "chain": (chain(IRON), "MetalChain"),
        "chain_coral": (chain(CORAL), "SeaDecorChain"),
        "rope": (rope(), "Rope"),
        "rope_coil": (rope_coil(), "RopeCoilM"),
        "scarecrow": (scarecrow(), "Scarecrow"),
        "signpost": (signpost(), "Sign"),
        "trophy_bear": (trophy_bear(), "TrophyframeWoodBear"),
        "trophy_deer": (trophy_deer(), "TrophyframeWoodDeer"),
        "fence_post": (fence_post(), "FencePost"),
        "railing": (
            railing(),
            (
                "FenceWoodWoodland HandrailWoodWoodlandBase "
                "HandrailWoodWoodlandMiddle HandrailWoodWoodlandTop"
            ),
        ),
        "cart_head": (cart_head(), "HandCartWoodHead"),
        "cart_middle": (cart_middle(), "HandCartWoodMiddle"),
        "cart_tail": (cart_tail(), "HandCartWoodTail"),
        "ladder": (ladder(), "Ladder"),
        "bench": (
            bench(),
            (
                "BenchCoastal BenchWood2Middle BenchWood2Middle2 BenchWood2Side "
                "BenchWoodEnd BenchWoodMiddle BenchWoodWoodland BenchWoodWoodlandGreen1 "
                "BenchWoodWoodlandGreen2 BenchWoodWoodlandGreen3 SeatWoodBlueMiddle "
                "SeatWoodBlueSide"
            ),
        ),
        "chair": (chair(), "ChairWoodWoodland ChairWoodWoodland2"),
        "sofa": (sofa(), "CanapeArabic"),
        "cushion": (cushion(), "CushionArabic"),
        "bookshelf": (bookshelf(), "BookshelfArabic BookshelfEnd BookshelfMiddle"),
        "cupboard": (cupboard(OAK), "CupboardArabic"),
        "cupboard_clay": (cupboard(CLAY), "CupboardMesa"),
        "drawers": (
            drawers(),
            (
                "DrawerWoodWoodlandL1 DrawerWoodWoodlandL2 DrawerWoodWoodlandM1 "
                "DrawerWoodWoodlandM2 DrawerWoodWoodlandS"
            ),
        ),
        "wall_shelf": (wall_shelf(), "Shelf"),
        "wardrobe": (
            wardrobe(OAK),
            (
                "WardrobedoubleWoodWoodland WardrobedoubleWoodWoodland2 "
                "WardrobesingleWoodWoodland WardrobesingleWoodWoodland2"
            ),
        ),
        "wardrobe_clay": (wardrobe(CLAY), "WardrobeDoubleMesa WardrobeSingleMesa"),
        "bellows": (bellows(), "BlacksmithBellows"),
        "log_cutter": (log_cutter(), "CarpenterLogCutter"),
        "counter": (counter(), "CounterWoodEnd CounterWoodMiddle"),
        "table": (
            table(),
            (
                "DiningtableWoodBody DiningtableWoodCorner DiningtableWoodWoodlandRound "
                "DiningtableWoodWoodlandSquare TableArabicLarge TableArabicSmall "
                "TableCoastalLarge TableWoodFancyWoodlandBody "
                "TableWoodFancyWoodlandCorner"
            ),
        ),
        "loom": (loom(), "Loom"),
        "spinning_wheel": (spinning_wheel(), "SpinningWheel"),
        "tanning_rack": (tanning_rack(), "TanningRack"),
        "wall_table": (wall_table(OAK), "WallTableArabic"),
        "wall_table_clay": (wall_table(CLAY), "WallTableMesa"),
        "hay": (hay(), "Hay"),
        "logs": (logs(BARK, RINGS, 5.5, 3), "LogsWoodBarkEnd LogsWoodBarkMiddle"),
        "logs_branch": (
            logs(BARK, RINGS, 3.5, 5),
            "LogsWoodBranchEnd LogsWoodBranchMiddle LogsWoodBranchS",
        ),
        "logs_core": (logs(PALE, PALE_END, 5.5, 3), "LogsWoodCoreEnd LogsWoodCoreMiddle"),
        "mirror": (mirror(OAK), "MirrorWoodM"),
        "mirror_clay": (mirror(CLAY), "MirrorMesa"),
        "window": (framed(GLASS, OAK), "Window1 Window2 Window3 Window4"),
        "window_sea": (framed(GLASS, CORAL), "SeaDecorWindowHor SeaDecorWindowVer"),
        "window_arabic": (framed(GLASS, SANDSTONE, False), "WindowArabic"),
        "window_witch": (framed(GLASS, BARK), "WitchWindow"),
    }
    for color, family in BEDS.items():
        for part in ("head", "middle", "tail"):
            out[f"bed_{part}_{color}"] = (bed(part, color), f"Bed{family}{part.title()}")
    return out


def model(elements):
    """A model file for `elements`: their textures bound as variables, breaking into particles
    of the texture covering the most faces."""
    counts = {}
    for element in elements:
        for face in element["faces"].values():
            name = face["texture"][1:]
            counts[name] = counts.get(name, 0) + 1
    textures = {name: "horizon:block/" + name for name in counts}
    textures["particle"] = textures[max(counts, key=counts.get)]
    return {"ambientocclusion": True, "textures": textures, "elements": elements}


def emit(path, data, compact=False):
    """Writes `data` as UTF-8 JSON, compact for models and indented for hand-read files."""
    text = json.dumps(data, separators=(",", ":")) if compact else json.dumps(data, indent=2)
    path.write_text(text + "\n", encoding="utf-8")


def write(assets):
    """Writes the material textures, one model per furnishing, and the decor block that maps
    every upstream sprite name to its model, removing outputs of names no longer drawn."""
    root = Path(assets) / "content"
    art = root / "assets/horizon"
    blocks = art / "textures/block"
    drawn = textures()
    for name, image in drawn.items():
        image.write(blocks / f"{name}.png")
        if name in EMISSIVE:
            strength, threshold = EMISSIVE[name]
            emit(
                blocks / f"{name}.png.mcmeta",
                {"horizon:emission": {"strength": strength, "threshold": threshold}},
            )
    models = shapes()
    keep = {f"prop_{name}.json" for name in models}
    keep |= {f"{name}.png" for name in drawn} | {f"{name}.png.mcmeta" for name in EMISSIVE}
    stale = [*(art / "models/block").glob("prop_*.json"), *blocks.glob("decor_*.png*")]
    for old in stale:
        if old.name not in keep:
            old.unlink()
    sprites = {name: names.split() for name, names in EXTERNAL.items()}
    for name, (elements, names) in models.items():
        emit(art / f"models/block/prop_{name}.json", model(elements), compact=True)
        sprites[f"prop_{name}"] = names.split()
    states = sorted(s for names in sprites.values() for s in names)
    assert len(states) == len(set(states)), "a sprite maps to two models"
    variants = {
        f"source_sprite={s}": {"model": f"horizon:block/{name}"}
        for name, names in sprites.items()
        for s in names
    }
    hanging = [s for name in HANGING for s in models[name][1].split()]
    # Record only directional models. The old unrotated state remains readable in saves.
    assert (FRONT | WALL) <= models.keys() and not FRONT & WALL
    placement = {s: "north" for name in ("chest", "furnace") for s in sprites[name]}
    for name, (_, names) in models.items():
        if name in FRONT or name in WALL or name.startswith("bed_"):
            placement.update(dict.fromkeys(names.split(), "wall" if name in WALL else "south"))
    # Furnishings stand on the floor except for those hung from the block above.
    block = {
        "hardness": 0.4,
        "solid": False,
        "render_layer": "cutout",
        "behaviors": {"needs_support": True, "ceiling_sprites": hanging,
                      "sprite_facing": placement},
        "properties": {"source_sprite": states},
    }
    emit(root / "data/horizon/block/veloren_decor.json", block)
    emit(art / "blockstates/veloren_decor.json", {"variants": variants})
