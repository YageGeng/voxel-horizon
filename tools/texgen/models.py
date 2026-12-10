"""Element models of the tool templates (smooth curves from any-angle segments and cord lashing)
and of hafted flint tools, loose stones and fallen branches.

Tools lie in the XY plane centred on z = 8 with the haft along 45 degrees, so the inherited
`item/handheld` poses still fit. Units are 1/16 block. Blockbench can open the output but
cannot edit the arbitrary angles, so change shapes here and rerun.
"""
import functools
import itertools
import json
import math
import os

import knapping
from canvas import EDGE

# Texels per model unit; a UV unit is EDGE / 16 texels, and UVs beyond 16 tile.
TEXELS_PER_UNIT = 2.5
UV_PER_UNIT = TEXELS_PER_UNIT * 16 / EDGE
SIDES = ("north", "east", "south", "west", "up", "down")
HAFT = 45.0             # haft direction, degrees counter-clockwise from +X
ACROSS = HAFT + 90.0    # across the haft, toward the upper left


def r(v):
    """Rounds a coordinate for tidy JSON, turning -0.0 into 0.0."""
    return round(v, 3) + 0.0


# Slides every tool along the haft so the hand of the inherited poses grips the butt end.
GRIP_SHIFT = 4.0
_SHIFT = GRIP_SHIFT * math.sqrt(.5)  # the shift's X and Y, along the 45 degree haft
GROUND_SCALE = .8


def hand_grip(scale):
    """Keeps the butt, 6.4 units behind the model centre, in the fist at any hand scale."""
    return {"rotation": [-125, -90, 10], "translation": [0, 0, r(-6.4 * scale)], "scale": [scale] * 3}


# Degrees the first-person grip turns about the fist's Y axis, which faces down the view. On screen
# this leans tools about 22 degrees out from upright, as MC's diagonal sword sprite leans in first
# person: out to the right in the main hand and, mirrored, to the left in the off hand.
FIRST_PERSON_TILT = -45.0


def turns(x, y, z):
    """The matrix of a display rotation in degrees, turning about X, then Y, then Z as MC does."""
    (cx, sx), (cy, sy), (cz, sz) = ((math.cos(a), math.sin(a)) for a in map(math.radians, (x, y, z)))
    rx = [[1, 0, 0], [0, cx, -sx], [0, sx, cx]]
    ry = [[cy, 0, sy], [0, 1, 0], [-sy, 0, cy]]
    rz = [[cz, -sz, 0], [sz, cz, 0], [0, 0, 1]]
    return matmul(matmul(rx, ry), rz)


def matmul(a, b):
    """The product of two 3x3 matrices, or of a matrix and a column given as a 3x1 matrix."""
    return [[sum(a[i][k] * b[k][j] for k in range(3)) for j in range(len(b[0]))] for i in range(3)]


def angles(m):
    """The X, Y and Z degrees of rotation matrix `m`; at Y = 90 degrees the Z turn folds into X."""
    y = math.asin(max(-1.0, min(1.0, m[0][2])))
    if abs(m[0][2]) > 0.99999:
        x, z = math.atan2(m[2][1], m[1][1]), 0.0
    else:
        x, z = math.atan2(-m[1][2], m[2][2]), math.atan2(-m[0][1], m[0][0])
    return [round(math.degrees(a), 1) + 0.0 for a in (x, y, z)]


def first_person(grip):
    """The `grip` turned about the fist by FIRST_PERSON_TILT; the offset turns with it, so the butt
    stays in the fist."""
    tilt = turns(0, FIRST_PERSON_TILT, 0)
    offset = matmul(tilt, [[v] for v in grip.get("translation", [0, 0, 0])])
    return {"rotation": angles(matmul(tilt, turns(*grip["rotation"]))),
            "translation": [r(v) for (v,) in offset],
            "scale": grip["scale"]}


DISPLAY = {
    "gui": {"rotation": [-20, 35, 0]},
    # Gripped in the avatar's fist near the butt: the haft leaves the fist on the thumb side
    # (the forearm's -Z) and the head's edge faces the fingers (-Y), so a stroke leads with it.
    "thirdperson_righthand": hand_grip(.42),
    # The first-person arms hold it the same way, leaning out toward the edge of the view.
    "firstperson_righthand": first_person(hand_grip(.42)),
    # Lying flat at its own size, the grip shift undone so the tool spins about its middle;
    # the engine already lifts the box by half the scale change, the rest drops it to the floor.
    "ground": {"rotation": [90, 0, 0], "translation": [r(-_SHIFT * GROUND_SCALE), -5.4, r(-_SHIFT * GROUND_SCALE)],
               "scale": [GROUND_SCALE] * 3},
}


def at(p, theta, d):
    """The point `d` units from `p` toward `theta` degrees."""
    a = math.radians(theta)
    return p[0] + math.cos(a) * d, p[1] + math.sin(a) * d


class Template:
    """Collects one tool's boxes; UV offsets vary per face so tiled grain does not repeat."""

    def __init__(self):
        self.elements = []
        self.seed = 0

    def part(self, c, theta, length, thick, depth, tex, z=8.0):
        """A box centred at `c` whose long axis points `theta` degrees from +X, turned about Z."""
        c = at(c, HAFT, GRIP_SHIFT)
        lo = [c[0] - length / 2, c[1] - thick / 2, z - depth / 2]
        hi = [c[0] + length / 2, c[1] + thick / 2, z + depth / 2]
        dims = {"north": (length, thick), "south": (length, thick), "east": (depth, thick),
                "west": (depth, thick), "up": (length, depth), "down": (length, depth)}
        faces = {}
        for side in SIDES:
            w, h = (v * UV_PER_UNIT for v in dims[side])
            self.seed = (self.seed * 37 + 11) % 97
            u0, v0 = self.seed % 13, (self.seed * 7) % 11
            faces[side] = {"uv": [r(u0), r(v0), r(u0 + w), r(v0 + h)], "texture": "#" + tex}
        el = {"from": [r(v) for v in lo], "to": [r(v) for v in hi], "faces": faces}
        angle = (theta + 180) % 360 - 180
        if abs(angle) > 1e-6:
            el["rotation"] = {"origin": [r(c[0]), r(c[1]), r(z)], "axis": "z", "angle": r(angle)}
        self.elements.append(el)

    def haft(self, length, centre=(7.0, 7.0), thick=1.5):
        """The straight square haft."""
        self.part(centre, HAFT, length, thick, thick, "handle")

    def curve(self, points, width, depth, tex):
        """Boxes joining consecutive points; `width` and `depth` are functions of t in [0, 1]."""
        n = len(points) - 1
        for i, (a, b) in enumerate(itertools.pairwise(points)):
            t = (i + .5) / n
            theta = math.degrees(math.atan2(b[1] - a[1], b[0] - a[0]))
            mid = ((a[0] + b[0]) / 2, (a[1] + b[1]) / 2)
            self.part(mid, theta, math.dist(a, b) + .35, width(t), depth(t), tex)

    def lashing(self, j, size, depth, wraps=(), wrap_size=2.0):
        """Two cords crossing over the eye at `j`, then bands around the haft `wraps` units from it."""
        self.part(j, HAFT + 50, size, .42, depth, "binding")
        self.part(j, HAFT - 50, size, .42, depth, "binding")
        for o in wraps:
            self.part(at(j, HAFT, o), HAFT, .45, wrap_size, wrap_size, "binding")

    def flake(self, part, joint, socket, scale, turn):
        """Fits the original knapped surface at its socket and rotates the whole flake about the joint."""
        x, y = at(joint, HAFT, GRIP_SHIFT)
        for strip in knapping.flake_elements(part, "#head"):
            # The socket is measured on the original ten-cell grid, from its lower left.
            for bound in ("from", "to"):
                u, v, z = strip[bound]
                strip[bound] = [r(x + (u - socket[0] * knapping.CELL) * scale),
                                r(y + (v - socket[1] * knapping.CELL) * scale), r(8 + (z - 8) * scale)]
            if turn:
                strip["rotation"] = {"origin": [r(x), r(y), 8], "axis": "z", "angle": turn}
            self.elements.append(strip)

    def to_json(self, head=None, display=DISPLAY):
        """The model file, one element per block of lines and one face per line."""
        c = functools.partial(json.dumps, separators=(", ", ": "))
        textures = {"handle": "horizon:item/tool_handle", "binding": "horizon:item/tool_binding", "particle": "#head"}
        if head:
            textures["head"] = head
        lines = ["{", '  "parent": "horizon:item/handheld",',
                 f'  "textures": {c(textures)},',
                 f'  "display": {c(display)},', '  "elements": [']
        for k, el in enumerate(self.elements):
            lines += ["    {", f'      "from": {c(el["from"])},', f'      "to": {c(el["to"])},']
            if "rotation" in el:
                lines.append(f'      "rotation": {c(el["rotation"])},')
            lines.append('      "faces": {')
            faces = list(el["faces"].items())
            lines += [f'        "{s}": {c(f)}' + ("," if i < len(faces) - 1 else "") for i, (s, f) in enumerate(faces)]
            lines += ["      }", "    }" + ("," if k < len(self.elements) - 1 else "")]
        return "\n".join(lines + ["  ]", "}"]) + "\n"


def pickaxe():
    """Long haft and a slim crescent head whose tips sweep back toward the hand."""
    t = Template()
    t.haft(23)
    j = at((7, 7), HAFT, 8.4)
    pts = []
    for i in range(13):
        s = -1 + 2 * i / 12
        pts.append(at(at(j, ACROSS, s * 8.6), HAFT, .9 - 3.3 * s * s))
    t.curve(pts, lambda u: 1.5 * (1 - abs(2 * u - 1) ** 1.6) + .4,
            lambda u: 1.2 * (1 - abs(2 * u - 1) ** 2) + .55, "head")
    t.part(j, HAFT, 2.6, 2.1, 2.0, "head")  # eye
    t.lashing(j, 3.4, 2.3, (-1.8, -2.4), 1.9)
    return t


def axe():
    """A small poll behind the haft, then a cheek thinning into a flared blade."""
    t = Template()
    t.haft(22)
    j = at((7, 7), HAFT, 8.0)
    t.part(at(j, ACROSS, -1.0), ACROSS, 2.2, 3.0, 2.2, "head")  # poll
    t.part(at(j, ACROSS, 1.4), ACROSS, 2.6, 3.4, 1.8, "head")   # cheek
    t.part(at(j, ACROSS, 3.6), ACROSS, 2.2, 4.6, 1.0, "head")   # blade
    t.part(at(j, ACROSS, 5.0), ACROSS, .9, 5.6, .6, "head")     # flared edge
    t.lashing(at(j, ACROSS, .2), 4.4, 2.5, (-2.3, -2.9))
    return t


def shovel():
    """A socketed, spined blade and a lashed T grip at the butt."""
    t = Template()
    t.haft(21, centre=(6.0, 6.0))
    j = at((6, 6), HAFT, 7.6)
    t.part(at(j, HAFT, .6), HAFT, 3.0, 2.4, 2.2, "head")   # socket
    t.part(at(j, HAFT, 5.2), HAFT, 7.0, 6.2, .55, "head")  # blade
    t.part(at(j, HAFT, 4.6), HAFT, 6.0, .9, 1.0, "head")   # spine
    t.part(at(j, HAFT, 8.9), HAFT, .8, 4.6, .5, "head")    # rounded tip
    t.lashing(j, 3.6, 2.5, (-1.4, -2.0))
    grip = at((6, 6), HAFT, -10.2)
    t.part(grip, ACROSS, 4.2, 1.3, 1.5, "handle")
    t.lashing(grip, 2.6, 1.9)
    return t


# Each socket sits on a retained cell of its knapping pattern. Length is the
# haft up to the socket; turn orients the cutting edge relative to the grip.
FLINT_MOUNTS = {
    # part             length, socket X/Y, flake scale, turn about the socket
    "axe_head":        (18.0, (3.5, 5.0), .69, ACROSS),
    "pickaxe_head":    (19.5, (5.0, 7.5), .90, HAFT - 90),
    "shovel_head":     (16.0, (5.0, 2.0), .76, HAFT - 90),
    "knife_blade":     (8.2, (2.3, 2.2), .67, 0),
    "hoe_head":        (17.5, (7.4, 3.6), .76, HAFT - 90),
}

# These two tools are carried in a raised fist. Tilt the knife forward about its short
# grip so its tip clears the eyes; the hoe's broad, sideways head fits at a smaller scale.
FLINT_GRIPS = {
    "knife_blade": {"rotation": [-177, -90, 10], "translation": [0, -2.6, -2.0], "scale": [.42] * 3},
    "hoe_head": hand_grip(.26),
}


def hafted(part):
    """Joins a knapped part and a wooden haft, keeping every tool's butt in the same grip."""
    length, socket, scale, turn = FLINT_MOUNTS[part]
    butt = (-1.0, -1.0)
    joint = at(butt, HAFT, length)
    t = Template()
    t.haft(length, at(butt, HAFT, length / 2))
    t.flake(part, joint, socket, scale, turn)
    t.lashing(joint, 3.2, 1.9, (-1.6, -2.3), 1.85)
    return t


# Loose stones, in model units, with a turn about Y in Minecraft's block angles.
LOOSE = {
    # Three rounded pebbles of different sizes, big enough to spot in grass.
    "rock": [([3, 0, 4], [9, 2.5, 9], 22.5), ([9, 0, 7.5], [13, 2, 11.5], 0.0),
             ([5, 0, 10], [8.5, 1.6, 13], -22.5)],
    # Two thin angular flakes.
    "flint": [([3.5, 0, 5], [10, 1.2, 9], 22.5), ([8, 0, 8.5], [12.5, 1, 12.5], -22.5)],
}

# A broken, tapering branch. The three segments meet at the fork near (8.5, 0, 8.5).
BRANCH = [([6.25, 0, 1.9], [8.65, 1.9, 9.95], 22.5),
          ([9.55, 0.15, 8.25], [11.2, 1.6, 13.65], 45.0),
          ([6.8, 0.35, 7.05], [8.05, 1.55, 13.05], -22.5)]


def loose_element(lo, hi, angle, surface):
    """One box lying on the ground with `surface` mapped straight onto every side."""
    (x0, y0, z0), (x1, y1, z1) = lo, hi
    uv = {"up": [x0, z0, x1, z1], "down": [x0, z0, x1, z1],
          "north": [x0, 16 - y1, x1, 16 - y0], "south": [x0, 16 - y1, x1, 16 - y0],
          "east": [z0, 16 - y1, z1, 16 - y0], "west": [z0, 16 - y1, z1, 16 - y0]}
    faces = {side: {"uv": [r(v) for v in uv[side]], "texture": surface} for side in SIDES}
    if y0 == 0:
        faces["down"]["cullface"] = "down"
    el = {"from": [r(v) for v in lo], "to": [r(v) for v in hi], "faces": faces}
    if angle:
        centre = [r((x0 + x1) / 2), r(y0), r((z0 + z1) / 2)]
        el["rotation"] = {"origin": centre, "axis": "y", "angle": angle}
    return el


def loose(name):
    """Bakes a loose stone's pebbles or flakes in its own texture."""
    return {"ambientocclusion": False,
            "textures": {"particle": "#stone", "stone": f"horizon:block/{name}"},
            "elements": [loose_element(lo, hi, angle, "#stone") for lo, hi, angle in LOOSE[name]]}


def fallen_branch():
    """Bakes the fallen branch with its bark aligned to each segment."""
    elements = []
    for lo, hi, angle in BRANCH:
        el = loose_element(lo, hi, angle, "#bark")
        faces = el["faces"]
        (x0, y0, z0), (x1, y1, z1) = lo, hi
        # Wrap the bark around the top edges, keeping its vertical grain along local Z.
        height = y1 - y0
        for side, u, turn in (("east", x1, 90), ("west", x0 - height, 270)):
            faces[side].update(uv=[r(u), r(z0), r(u + height), r(z1)], rotation=turn)
        # Snapped ends expose the pale heartwood.
        for end in ("north", "south"):
            faces[end] = {"uv": [7, 7, r(7 + x1 - x0), r(7 + y1 - y0)], "texture": "#end"}
        elements.append(el)
    return {"ambientocclusion": False,
            "textures": {"particle": "#bark", "bark": "horizon:block/trunk_side",
                         "end": "horizon:block/trunk_top"},
            "elements": elements}


# Flat sprites held like tools (a stick): the tool grip, shifted for a sprite's shorter butt.
SPRITE_GRIP = {"rotation": [-125, -90, 10], "translation": [0, 0, -2.2], "scale": [.42] * 3}


def handheld():
    """The `item/handheld` parent of held sprites, its first-person grip derived like the tools'."""
    c = functools.partial(json.dumps, separators=(", ", ": "))
    return "\n".join([
        "{", '  "parent": "horizon:item/generated",', '  "display": {',
        f'    "thirdperson_righthand": {c(SPRITE_GRIP)},',
        f'    "firstperson_righthand": {c(first_person(SPRITE_GRIP))}',
        "  }", "}"]) + "\n"


def write(items, blocks):
    """Writes the held-sprite parent, tool templates, hafted tools, loose stones and fallen
    branches."""
    with open(os.path.join(items, "handheld.json"), "w") as out:
        out.write(handheld())
    for name, build in (("pickaxe", pickaxe), ("axe", axe), ("shovel", shovel)):
        with open(os.path.join(items, f"template_{name}.json"), "w") as out:
            out.write(build().to_json())
    for part in FLINT_MOUNTS:
        tool = part.partition("_")[0]
        grip = FLINT_GRIPS.get(part, DISPLAY["thirdperson_righthand"])
        display = {**DISPLAY, "thirdperson_righthand": grip, "firstperson_righthand": first_person(grip)}
        with open(os.path.join(items, f"flint_{tool}.json"), "w") as out:
            out.write(hafted(part).to_json("horizon:block/flint", display))
    models = {name: loose(name) for name in LOOSE}
    models["fallen_branch"] = fallen_branch()
    for name, model in models.items():
        with open(os.path.join(blocks, f"{name}.json"), "w") as out:
            json.dump(model, out, indent=2)
            out.write("\n")
