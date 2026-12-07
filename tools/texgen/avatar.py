"""The player shape and skin: a slim settler in an undyed linen shirt laced at the neck, belted
with a wide leather belt and a pouch, brown wool trousers and laced ankle boots; short brown hair.

The body follows Vintage Story's proportions and hierarchy (a neck, a two-part trunk, two-part
limbs with the fist drawn on the forearm and the foot on the shin) but every size, pixel and
keyframe here is original. One table, `ELEMENTS`, defines the boxes; `shape()` writes it as
`assets/shapes/player.shape.json` and `player()` paints `assets/textures/player.png` from the
same table, so the two cannot drift apart.

Units are 1/16 m (the player is 28.8 tall) and each unit is 2 texels. The model faces -Z and
its right side is +X. Every box is unwrapped like a die net: top and bottom over the front, then
the right (+X), front (-Z), left (-X) and back (+Z) sides in one row, each seen from outside.
The style follows Vintage Story's soft painting: short ramps, low-contrast grain, cloth with
gentle folds and creases at the joints, faces a little darker toward their edges and bottoms.
"""
import math
import random

from canvas import CLEAR, Field, Image, Ramp, clamp01, hexc, mix

W = H = 128
# Texels per model unit.
PX = 2
# Joints every animation may name; overlays (clothes and hair) hang from them.
JOINTS = ("root", "LowerTorso", "UpperTorso", "Neck", "Head", "UpperArmR", "LowerArmR",
          "ItemAnchor", "UpperArmL", "LowerArmL", "ItemAnchorL", "UpperLegR", "LowerLegR",
          "UpperLegL", "LowerLegL")
# Eye height in units: `Player::EYE_HEIGHT` (1.62 m) times 16.
EYE = 25.92

SKIN = Ramp("#8c5a43", "#a46c52", "#b88063", "#c79173", "#d3a284", "#dcb196")
HAIR = Ramp("#2e1d12", "#3d2718", "#4e321f", "#603e27", "#734b30", "#86593a")
EYE_WHITE = hexc("#d8d0c4")
IRIS = hexc("#4d6656")
LIP = hexc("#9a5c4a")
LINEN = Ramp("#7d6b4f", "#907d5d", "#a28e6b", "#b29f7a", "#c0ae89", "#ccbb97")
WOOL = Ramp("#3a2c20", "#463628", "#534030", "#614b38", "#6f5741")
LEATHER = Ramp("#2f1e13", "#3e2819", "#4f3420", "#614028", "#744d31", "#87603d")
BRASS = Ramp("#6b5530", "#8c7240", "#ab8f55")
SOLE = hexc("#21170f") + (255,)


def _mirror(lo, hi):
    """The X span of a box mirrored to the other side of the body."""
    return -hi, -lo


def _element(name, parent, lo, hi, origin, rest=(0, 0, 0), drawn=True):
    """One table row in absolute rest coordinates (feet centre at the origin); a bare joint or
    attachment point is not `drawn`."""
    return {"name": name, "parent": parent, "from": lo, "to": hi, "origin": origin,
            "rest": rest, "drawn": drawn}


def _limbs():
    """Arms and legs for both sides; the left side mirrors the right across X."""
    rows = []
    for side, s in (("R", 1), ("L", -1)):
        def box(name, parent, x_span, y, z, origin_x, origin_y, s=s):
            """One limb box on this side; `s` is bound per side, mirroring X on the left."""
            x0, x1 = x_span if s > 0 else _mirror(*x_span)
            rows.append(_element(name, parent, (x0, y[0], z[0]), (x1, y[1], z[1]),
                                 (origin_x * s, origin_y, 0.0)))
        anchor = "ItemAnchor" if s > 0 else "ItemAnchorL"
        # The arms sit half inside the chest's edge, narrower side to side than front to back.
        box("UpperArm" + side, "UpperTorso", (2.75, 4.75), (16.5, 23), (-1.5, 1.5), 3.75, 22.25)
        box("Sleeve" + side, "UpperArm" + side, (2.5, 5), (19.25, 23.25), (-1.75, 1.75), 3.75, 22.25)
        box("LowerArm" + side, "UpperArm" + side, (2.75, 4.75), (9.5, 16.5), (-1.25, 1.25), 3.75, 16.5)
        box("Cuff" + side, "LowerArm" + side, (2.5, 5), (14.5, 16), (-1.5, 1.5), 3.75, 16.5)
        rows.append(_element(anchor, "LowerArm" + side, (3.75 * s, 10.5, 0), (3.75 * s, 10.5, 0),
                             (3.75 * s, 10.5, 0), drawn=False))
        # Legs are deeper front to back than they are wide.
        box("UpperLeg" + side, "LowerTorso", (0, 3), (7, 14.5), (-1.75, 1.75), 1.5, 14)
        box("LowerLeg" + side, "UpperLeg" + side, (0.25, 2.75), (0, 7.5), (-1.5, 1.5), 1.5, 7.25)
        box("Boot" + side, "LowerLeg" + side, (0, 3), (0, 3.5), (-2.25, 1.75), 1.5, 7.25)
    return rows


# Every box of the shape, parents before children. Coordinates are absolute rest positions in
# units with the feet centre at (0, 0, 0); `shape()` converts them to Vintage Story's nesting.
ELEMENTS = [
    _element("root", None, (0, 0, 0), (0, 0, 0), (0, 0, 0), drawn=False),
    # The chest leans a little forward and the neck back, an easy S through the trunk; the
    # pelvis stays level so the legs stand straight.
    _element("LowerTorso", "root", (-3, 12.5, -2), (3, 17, 2), (0, 14, 0)),
    _element("ShirtTail", "LowerTorso", (-3.25, 14.5, -2.25), (3.25, 17.5, 2.25), (0, 14, 0)),
    _element("UpperTorso", "LowerTorso", (-3.25, 17, -2.25), (3.25, 23, 2.25), (0, 17, 0), rest=(-3, 0, 0)),
    _element("Neck", "UpperTorso", (-1.25, 22.75, -1.25), (1.25, 24.25, 1.25), (0, 23, 0), rest=(3, 0, 0)),
    _element("Head", "Neck", (-2.5, 23.55, -2.75), (2.5, 28.55, 2.75), (0, 23.75, 0)),
    _element("HairTop", "Head", (-2.75, 26.3, -3), (2.75, 28.8, 3), (0, 23.75, 0)),
    _element("HairBack", "Head", (-2.75, 24.3, 2.75), (2.75, 26.3, 3.25), (0, 23.75, 0)),
    _element("Nose", "Head", (-0.5, 24.8, -3.25), (0.5, 25.8, -2.75), (0, 23.75, 0)),
] + _limbs()

# Every element by name.
BY_NAME = {e["name"]: e for e in ELEMENTS}

# What the engine does with particular joints, written onto them in the shape file so the engine
# never matches joint names: the root of each independently animated body group (children join
# their parent's group), each joint's share of the view's pitch, and the part first person hides
# (with everything below it) so the camera, at the eyes, is never inside the head.
ROLES = {
    "LowerTorso": {"group": "legs"},
    "UpperTorso": {"group": "torso", "viewPitch": 0.25},
    "Neck": {"viewPitch": 0.35, "hiddenInFirstPerson": True},
    "Head": {"viewPitch": 0.40},
    "UpperArmR": {"group": "armR"},
    "UpperArmL": {"group": "armL"},
}

# The eyes: centred, at eye height, on the front of the face. The engine puts them on the camera.
EYE_POINT = (0.0, EYE, BY_NAME["Head"]["from"][2])

# Face names in the net, and the JSON face each one becomes.
FACE_NAMES = {"top": "up", "bottom": "down", "right": "east", "front": "north",
              "left": "west", "back": "south"}


def _size_px(e):
    """The box's width, height and depth in texels."""
    size = [(b - a) * PX for a, b in zip(e["from"], e["to"])]
    assert all(abs(v - round(v)) < 1e-6 for v in size), f"{e['name']} is not whole texels: {size}"
    return tuple(round(v) for v in size)


def _faces(u, v, w, h, d):
    """Texel rectangles (x, y, w, h) of a box's net at atlas origin (u, v)."""
    return {
        "top": (u + d, v, w, d), "bottom": (u + d + w, v, w, d),
        "right": (u, v + d, d, h), "front": (u + d, v + d, w, h),
        "left": (u + d + w, v + d, d, h), "back": (u + 2 * d + w, v + d, w, h),
    }


def layout():
    """Packs every drawn box's net into the atlas in table order, shelf by shelf, and returns
    {name: (u, v)}. Deterministic, so the JSON and the PNG always agree."""
    origins, x, y, shelf = {}, 0, 0, 0
    for e in ELEMENTS:
        if not e["drawn"]:
            continue
        w, h, d = _size_px(e)
        nw, nh = 2 * (w + d), d + h
        if x + nw > W:
            x, y, shelf = 0, y + shelf, 0
        origins[e["name"]] = (x, y)
        x, shelf = x + nw, max(shelf, nh)
    return origins


def check_layout(painted=None):
    """Fails unless the joint tree is complete, names are unique, nets stay inside the atlas
    without overlapping, the painted eye row is at eye height, and (given the painted texel
    set) every face samples only painted texels. The engine's tests check the standing body's
    height."""
    names = [e["name"] for e in ELEMENTS]
    assert len(names) == len(set(names)), "duplicate element names"
    for joint in (*JOINTS, *ROLES):
        assert joint in BY_NAME, f"missing joint {joint}"
    for e in ELEMENTS:
        assert e["parent"] is None or names.index(e["parent"]) < names.index(e["name"]), \
            f"{e['name']} precedes its parent"
    owner = {}
    for name, (u, v) in layout().items():
        w, h, d = _size_px(BY_NAME[name])
        assert u + 2 * (w + d) <= W and v + d + h <= H, f"{name} leaves the atlas"
        for fx, fy, fw, fh in _faces(u, v, w, h, d).values():
            for texel in ((x, y) for x in range(fx, fx + fw) for y in range(fy, fy + fh)):
                assert texel not in owner, f"{name} overlaps {owner[texel]} at {texel}"
                owner[texel] = name
    if painted is not None:
        missing = set(owner) - painted
        assert not missing, f"faces sample unpainted texels, e.g. {sorted(missing)[:3]}"
    head = BY_NAME["Head"]
    eye = head["to"][1] - (Skin.EYE_ROW + 0.5) / PX
    assert abs(eye - EYE) <= 0.3, f"the eye row is at {eye}, not {EYE}"


def shape(animations):
    """The shape file: the element tree in Vintage Story's nesting (children relative to their
    parent's `from`, the top level offset so (8, 0, 8) is the feet centre) with each joint's
    `ROLES`, the eye point (feet-centred units) and `animations`."""
    check_layout()
    origins = layout()
    nodes = {}

    def rel(name, point):
        parent = BY_NAME[name]["parent"]
        base = BY_NAME[parent]["from"] if parent else (-8, 0, -8)
        return [round(a - b, 4) + 0.0 for a, b in zip(point, base)]
    for e in ELEMENTS:
        node = {"name": e["name"], "from": rel(e["name"], e["from"]), "to": rel(e["name"], e["to"]),
                "rotationOrigin": rel(e["name"], e["origin"])}
        for axis, angle in zip("XYZ", e["rest"]):
            if angle:
                node["rotation" + axis] = angle
        node.update(ROLES.get(e["name"], {}))
        if e["drawn"]:
            w, h, d = _size_px(e)
            u, v = origins[e["name"]]
            node["faces"] = {FACE_NAMES[f]: {"texture": "#skin", "uv": [x, y, x + fw, y + fh]}
                             for f, (x, y, fw, fh) in _faces(u, v, w, h, d).items()}
        node["children"] = []
        nodes[e["name"]] = node
        if e["parent"]:
            nodes[e["parent"]]["children"].append(node)
    return {"textureWidth": W, "textureHeight": H, "textures": {"skin": "textures/player.png"},
            "eye": list(EYE_POINT), "elements": [nodes["root"]], "animations": animations}


class Skin:
    """Paints the atlas one face at a time; shared noise keeps the grain continuous."""
    # The head's front row (from its top) holding the eyes.
    EYE_ROW = 5

    def __init__(self):
        rng = random.Random(110)
        self.img = Image(W, H)
        self.painted = set()
        self.origins = layout()
        self.grain = Field(rng, [(16, 16, 1.0), (32, 32, 0.5), (128, 128, 0.25)], W, H)
        self.folds = Field(rng, [(24, 2, 1.0), (48, 4, 0.4)], W, H)

    def tone(self, ramp, x, y, base):
        """A ramp colour at atlas texel (x, y): `base` lightness with low-contrast grain."""
        return ramp.at(clamp01(base + (self.grain.at(x, y) - 0.5) * 0.3))

    def box(self, name, paint):
        """Fills every face of element `name`. `paint(face, x, y, w, h, ax, ay)` returns a colour,
        or a (ramp, lightness) pair that is shaded softly toward the face's edges and bottom."""
        w, h, d = _size_px(BY_NAME[name])
        for face, (fx, fy, fw, fh) in _faces(*self.origins[name], w, h, d).items():
            for y in range(fh):
                for x in range(fw):
                    ax, ay = fx + x, fy + y
                    c = paint(face, x, y, fw, fh, ax, ay)
                    if isinstance(c[0], Ramp):
                        ramp, base = c
                        edge = min(x, fw - 1 - x, y, fh - 1 - y)
                        side = face not in ("top", "bottom")
                        base += (0.06 if face == "top" else -0.2 if face == "bottom" else 0)
                        base -= (0.08 if edge == 0 else 0) + (y / fh * 0.1 if side else 0)
                        c = self.tone(ramp, ax, ay, base)
                    self.img.set(ax, ay, c)
                    self.painted.add((ax, ay))

    def cloth(self, ramp, base, ax, ay, crease=False):
        """Cloth with soft vertical folds; `crease` adds horizontal wrinkles at a joint."""
        fold = (self.folds.at(ax, ay) - 0.5) * 0.35
        wrinkle = 0.08 * math.sin(ay * 1.9 + ax * 0.6) if crease else 0
        return ramp, base + fold + wrinkle

    def strand(self, ax, base):
        """Hair as fine vertical strands."""
        return HAIR, base + (ax % 3 == 0) * 0.12 - (ax % 4 == 2) * 0.1

    @staticmethod
    def from_front(face, x, w):
        """How far a side texel is from the front edge: right sides meet the front with their
        right column, left sides with their left one."""
        return w - 1 - x if face == "right" else x

    def head(self):
        """The face and ears: brows, eyes with green-grey irises, a mouth over a soft chin."""
        def paint(face, x, y, w, h, ax, ay):
            if face in ("top", "back"):
                return self.strand(ax, 0.3)
            if face == "bottom":
                return SKIN, 0.45
            jaw = (y >= 8) * 0.06
            if face in ("right", "left"):
                front = self.from_front(face, x, w)
                if 4 <= y <= 6 and front in (4, 5):
                    return SKIN, 0.5 + (y == 4) * 0.12
                if front > 6 or y < 4:
                    return self.strand(ax, 0.4)
                return SKIN, 0.6 - jaw
            e = self.EYE_ROW
            if y < e - 1:
                return self.strand(ax, 0.35)
            if y == e - 1 and x in (1, 2, 3, 6, 7, 8):
                return self.strand(ax, 0.3)
            if y == e and x in (2, 7):
                return EYE_WHITE + (255,)
            if y == e and x in (3, 6):
                return IRIS + (255,)
            if y == e + 1 and x in (2, 3, 6, 7):
                return SKIN, 0.5
            if y == 8 and 3 <= x <= 6:
                return mix(LIP, self.tone(SKIN, ax, ay, 0.55), 0.3 if x in (4, 5) else 0.65)
            return SKIN, 0.62 - jaw - abs(x - 4.5) * 0.015
        self.box("Head", paint)

    def hair(self):
        """Short hair parted off centre with an uneven fringe, and the back down to the nape."""
        def top(face, x, y, w, h, ax, ay):
            if face == "top":
                return self.strand(ax, 0.35 if x == 4 else 0.65)
            if face == "bottom":
                return HAIR, 0.25
            if face == "front":
                reach = 2 if x < 4 else 1
                if y > reach or (y == reach and x % 3 == 1):
                    return CLEAR
                return self.strand(ax, 0.6 - y * 0.08)
            if y == h - 1 and (ax * 7 + ay) % 3 == 0:
                return CLEAR
            return self.strand(ax, 0.55 - y * 0.05)
        self.box("HairTop", top)

        def back(face, x, y, w, h, ax, ay):
            if face in ("top", "bottom"):
                return HAIR, 0.3
            if y == h - 1 and x % 2:
                return CLEAR
            return self.strand(ax, 0.5 - y * 0.04)
        self.box("HairBack", back)

    def nose(self):
        """A short nose, lit along its bridge and shaded underneath."""
        def paint(face, x, y, w, h, ax, ay):
            if face == "bottom":
                return SKIN, 0.35
            if face == "front":
                return SKIN, 0.78 - y * 0.1 - x * 0.06
            return SKIN, 0.58
        self.box("Nose", paint)

    def neck(self):
        """Bare skin between the collar and the jaw, mostly in shadow."""
        self.box("Neck", lambda face, x, y, w, h, ax, ay: (SKIN, 0.48))

    def chest(self):
        """The shirt: a V opening laced with a thong, seams at the shoulders and down the back."""
        def paint(face, x, y, w, h, ax, ay):
            if face == "front":
                off = abs(x - (w - 1) / 2)
                if off < 2 - y * 0.4 and y < 5:
                    return SKIN, 0.5
                if y < 6 and off < 2:
                    if (y + (x > w // 2)) % 2 and 0.5 < off:
                        return LEATHER, 0.55
                    return LINEN, 0.35
            if face == "back" and x == w // 2:
                return LINEN, 0.35
            if face in ("right", "left") and y == 0:
                return LINEN, 0.4
            return self.cloth(LINEN, 0.62, ax, ay, crease=y > h - 3)
        self.box("UpperTorso", paint)

    def waist(self):
        """A wide belt with a brass buckle over the shirt's hemmed tail, a pouch on the left hip,
        and wool trousers under it all."""
        def tail(face, x, y, w, h, ax, ay):
            if face == "top":
                return LINEN, 0.5
            if face == "bottom":
                return LINEN, 0.25
            if y < 3:
                if face == "front" and abs(x - w // 2) <= 1:
                    return BRASS.at(0.9 if y == 0 else 0.45 if y == 1 else 0.2)
                return LEATHER, 0.5 + (y == 0) * 0.15
            pouch = (face == "front" and x >= w - 4) or (face == "left" and x <= 2)
            if pouch:
                return LEATHER, 0.65 - (y - 3) * 0.08
            if y == h - 1:
                return LINEN, 0.35
            return self.cloth(LINEN, 0.58, ax, ay)
        self.box("ShirtTail", tail)
        self.box("LowerTorso", lambda face, x, y, w, h, ax, ay: self.cloth(WOOL, 0.45, ax, ay))

    def arms(self):
        """Linen sleeves, full at the shoulder and rolled up below the elbow; a bare forearm
        ending in a fist with knuckles and a thumb."""
        def upper(face, x, y, w, h, ax, ay):
            return self.cloth(LINEN, 0.58, ax, ay, crease=y > h - 4)

        def sleeve(face, x, y, w, h, ax, ay):
            if face == "bottom":
                return LINEN, 0.3
            if face != "top" and y == h - 1:
                return LINEN, 0.45
            return self.cloth(LINEN, 0.64, ax, ay)

        def cuff(face, x, y, w, h, ax, ay):
            if face in ("top", "bottom"):
                return LINEN, 0.4
            return LINEN, 0.75 - (y == h - 1) * 0.3 - (y == 0) * 0.1

        def forearm(face, x, y, w, h, ax, ay):
            if face in ("top", "bottom"):
                return SKIN, 0.5
            fist = y >= h - 4
            if fist and y == h - 4:
                return SKIN, 0.72
            if fist and face == "front" and x == 1:
                return SKIN, 0.4
            if fist and face == "right" and y < h - 1 and x <= 1:
                return SKIN, 0.68
            return SKIN, 0.62 - y * 0.008
        for side in "RL":
            self.box("UpperArm" + side, upper)
            self.box("Sleeve" + side, sleeve)
            self.box("LowerArm" + side, forearm)
            self.box("Cuff" + side, cuff)

    def legs(self):
        """Wool trousers creased at the knee, tucked into laced leather ankle boots."""
        def thigh(face, x, y, w, h, ax, ay):
            if face in ("right", "left") and x == w // 2:
                return WOOL, 0.3
            return self.cloth(WOOL, 0.5, ax, ay, crease=y > h - 4)

        def shin(face, x, y, w, h, ax, ay):
            return self.cloth(WOOL, 0.48, ax, ay, crease=y < 3)

        def boot(face, x, y, w, h, ax, ay):
            if face == "bottom":
                return SOLE
            if face == "top":
                return LEATHER, 0.15
            if y == h - 1:
                return SOLE
            if y < 2:
                return LEATHER, 0.78 - y * 0.25
            if face == "front" and x == w // 2 and y < h - 2:
                return LEATHER, 0.3 if y % 2 else 0.75
            return LEATHER, 0.55
        for side in "RL":
            self.box("UpperLeg" + side, thigh)
            self.box("LowerLeg" + side, shin)
            self.box("Boot" + side, boot)


def player():
    """The whole player atlas, after checking the layout and that every face is painted."""
    skin = Skin()
    for paint in (skin.head, skin.hair, skin.nose, skin.neck, skin.chest, skin.waist, skin.arms,
                  skin.legs):
        paint()
    check_layout(skin.painted)
    return skin.img
