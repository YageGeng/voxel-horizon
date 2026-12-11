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


def matvec(m, v):
    """Transforms a 3-vector `v` by 3x3 matrix `m`."""
    return tuple(sum(m[i][k] * v[k] for k in range(3)) for i in range(3))


def transpose(m):
    """Transposes a 3x3 matrix."""
    return [[m[j][i] for j in range(3)] for i in range(3)]


def angles(m):
    """The X, Y and Z degrees of rotation matrix `m`; at Y = 90 degrees the Z turn folds into X."""
    y = math.asin(max(-1.0, min(1.0, m[0][2])))
    if abs(m[0][2]) > 0.99999:
        x, z = math.atan2(m[2][1], m[1][1]), 0.0
    else:
        x, z = math.atan2(-m[1][2], m[2][2]), math.atan2(-m[0][1], m[0][0])
    return [round(math.degrees(a), 1) + 0.0 for a in (x, y, z)]


_S2 = math.sqrt(0.5)
_HAFT_VEC = (_S2, _S2, 0.0)
_TOOL_BASIS_T = [[_S2, _S2, 0.0], [-_S2, _S2, 0.0], [0.0, 0.0, 1.0]]
_MYZ = [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
_MXY = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]
_LOCATOR = turns(-90.0, 0.0, 0.0)
# Matches `Hand::arm_in_view(Hand::Main, None, 0.0) * LOCATOR_ITEM` in `voxel-avatar`.
_FP_GRIP_MAIN = functools.reduce(matmul, [
    turns(0, 45, 0),
    turns(0, 0, 120),
    turns(200, 0, 0),
    turns(0, -135, 0),
    turns(0, 0, 180),
    _LOCATOR,
])


def mirror_tool_rot(rot):
    """Mirrors a right-hand tool rotation to the left hand across the body's YZ plane while
    keeping the flat tool's haft and cutting edge upright (M_yz * R * M_xy, det = +1)."""
    return matmul(matmul(_MYZ, rot), _MXY)


def solve_tool_rot(grip_frame, desired_haft, desired_across):
    """Solves the local display rotation `R` so `grip_frame * R` aligns the tool's HAFT with
    `desired_haft` and its cutting-edge direction ACROSS with `desired_across`."""
    def norm(v):
        length = math.sqrt(sum(c * c for c in v))
        return tuple(c / length for c in v)
    h = norm(desired_haft)
    proj = sum(a * b for a, b in zip(desired_across, h))
    a = norm(tuple(desired_across[i] - proj * h[i] for i in range(3)))
    n = (h[1] * a[2] - h[2] * a[1], h[2] * a[0] - h[0] * a[2], h[0] * a[1] - h[1] * a[0])
    target = [[h[i], a[i], n[i]] for i in range(3)]
    world_rot = matmul(target, _TOOL_BASIS_T)
    return matmul(transpose(grip_frame), world_rot)


def hand_display(tp_scale, fp_scale=None, tp_grip=6.0, fp_grip=2.6):
    """Builds third- and first-person poses for both hands. Third person pins the butt in the
    fist; first person scales tools up to vanilla MC's presence and tucks the lower handle down
    so the head and upper haft dominate the foreground. Tools lie along +X,+Y in their XY plane
    (symmetric across local Z=0), so left-hand poses use M_yz * R * M_xy."""
    if fp_scale is None:
        fp_scale = tp_scale
    # Third person: under LOCATOR_ITEM (rotX(-90°)), haft rises up & forward (0, +0.65, -0.76)
    # and the cutting edge (ACROSS) leads forward & down (0, -0.76, -0.65), matching vanilla MC.
    tp_r = solve_tool_rot(_LOCATOR, (0.0, 0.65, -0.76), (0.0, -0.76, -0.65))
    tp_l = mirror_tool_rot(tp_r)
    # First person: under arm_in_view * LOCATOR_ITEM, haft rises up & forward and the cutting
    # edge aims forward into the scene, mirrored symmetrically between right and left hands.
    fp_r = solve_tool_rot(_FP_GRIP_MAIN, (-0.05, 0.90, -0.43), (-0.25, -0.40, -0.88))
    fp_l = mirror_tool_rot(fp_r)

    def entry(rot, scale, grip_dist):
        # Pin `-grip_dist * HAFT` at the fist origin: t = +scale * grip_dist * (R * HAFT).
        h = matvec(rot, _HAFT_VEC)
        t = [r(scale * grip_dist * v) for v in h]
        return {"rotation": angles(rot), "translation": t, "scale": [scale] * 3}

    return {
        "thirdperson_righthand": entry(tp_r, tp_scale, tp_grip),
        "thirdperson_lefthand": entry(tp_l, tp_scale, tp_grip),
        "firstperson_righthand": entry(fp_r, fp_scale, fp_grip),
        "firstperson_lefthand": entry(fp_l, fp_scale, fp_grip),
    }


DISPLAY = {
    "gui": {"rotation": [-20, 35, 0]},
    **hand_display(.60, .68),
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

# Knives have a shorter butt; hoes use a slightly smaller scale so their broad head fits comfortably.
FLINT_DISPLAYS = {
    "knife_blade": hand_display(.55, .62, tp_grip=4.5, fp_grip=2.0),
    "hoe_head": hand_display(.42, .48),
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


# Flat sprites held like tools (a stick): vanilla-sized grip, shifted for a sprite's shorter butt.
SPRITE_DISPLAY = hand_display(.62, .68, tp_grip=5.0, fp_grip=2.5)


def handheld():
    """The `item/handheld` parent of held sprites, using the same four-hand tool poses."""
    c = functools.partial(json.dumps, separators=(", ", ": "))
    return "\n".join([
        "{", '  "parent": "horizon:item/generated",', '  "display": {',
        f'    "thirdperson_righthand": {c(SPRITE_DISPLAY["thirdperson_righthand"])},',
        f'    "thirdperson_lefthand": {c(SPRITE_DISPLAY["thirdperson_lefthand"])},',
        f'    "firstperson_righthand": {c(SPRITE_DISPLAY["firstperson_righthand"])},',
        f'    "firstperson_lefthand": {c(SPRITE_DISPLAY["firstperson_lefthand"])}',
        "  }", "}"]) + "\n"


def torch():
    """The `item/torch` display wrapper: upright with a slight forward tilt in both views."""
    c = functools.partial(json.dumps, separators=(", ", ": "))
    tp_scale, fp_scale = 0.62, 0.68
    tp_rot = turns(70.0, 0.0, 0.0)
    fp_rot = matmul(transpose(_FP_GRIP_MAIN), turns(-10.0, 0.0, 0.0))

    def entry(rot, scale, grip_y):
        up = matvec(rot, (0.0, 1.0, 0.0))
        return {"rotation": angles(rot), "translation": [r(scale * grip_y * v) for v in up],
                "scale": [scale] * 3}

    return "\n".join([
        "{", '  "parent": "horizon:block/torch",', '  "display": {',
        f'    "thirdperson_righthand": {c(entry(tp_rot, tp_scale, 4.5))},',
        f'    "firstperson_righthand": {c(entry(fp_rot, fp_scale, 2.2))}',
        "  }", "}"]) + "\n"


def write(items, blocks):
    """Writes the held-sprite parent, torch display, tool templates, hafted tools, loose stones
    and fallen branches."""
    with open(os.path.join(items, "handheld.json"), "w") as out:
        out.write(handheld())
    with open(os.path.join(items, "torch.json"), "w") as out:
        out.write(torch())
    for name, build in (("pickaxe", pickaxe), ("axe", axe), ("shovel", shovel)):
        with open(os.path.join(items, f"template_{name}.json"), "w") as out:
            out.write(build().to_json())
    for part in FLINT_MOUNTS:
        tool = part.partition("_")[0]
        display = {**DISPLAY, **FLINT_DISPLAYS.get(part, {})}
        with open(os.path.join(items, f"flint_{tool}.json"), "w") as out:
            out.write(hafted(part).to_json("horizon:block/flint", display))
    models = {name: loose(name) for name in LOOSE}
    models["fallen_branch"] = fallen_branch()
    for name, model in models.items():
        with open(os.path.join(blocks, f"{name}.json"), "w") as out:
            json.dump(model, out, indent=2)
            out.write("\n")
