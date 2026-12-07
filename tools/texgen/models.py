"""Element models of the tool templates: smooth curves from any-angle segments and cord lashing.

Tools lie in the XY plane centred on z = 8 with the haft along 45 degrees, so the inherited
`item/handheld` poses still fit. Units are 1/16 block. Blockbench can open the output but
cannot edit the arbitrary angles, so change shapes here and rerun.
"""
import functools
import itertools
import json
import math
import os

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
HAND_SCALE = .42
# The grip sits 6.4 units behind the model centre along the haft; the pose slides it onto the
# fist (the hand's origin).
HAND_GRIP = {"rotation": [-125, -90, 10], "translation": [0, 0, r(-6.4 * HAND_SCALE)], "scale": [HAND_SCALE] * 3}
DISPLAY = {
    "gui": {"rotation": [-20, 35, 0]},
    # Gripped in the avatar's fist near the butt: the haft leaves the fist on the thumb side
    # (the forearm's -Z) and the head's edge faces the fingers (-Y), so a stroke leads with it.
    # First person looks at the same hand from the avatar's eyes, so this is the only grip.
    "thirdperson_righthand": HAND_GRIP,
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

    def to_json(self):
        """The model file, one element per block of lines and one face per line."""
        c = functools.partial(json.dumps, separators=(", ", ": "))
        lines = ["{", '  "parent": "horizon:item/handheld",',
                 ('  "textures": {"handle": "horizon:item/tool_handle", "binding": "horizon:item/tool_binding", '
                 '"particle": "#head"},'),
                 f'  "display": {c(DISPLAY)},', '  "elements": [']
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


def write(folder):
    """Writes `template_<tool>.json` for every tool into `folder`."""
    for name, build in (("pickaxe", pickaxe), ("axe", axe), ("shovel", shovel)):
        with open(os.path.join(folder, f"template_{name}.json"), "w") as out:
            out.write(build().to_json())
