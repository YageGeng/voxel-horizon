"""The player skin: a settler in an undyed linen shirt laced at the neck, belted with a wide
leather belt and a pouch, brown wool trousers and laced ankle boots; short brown hair.

The style follows Vintage Story's soft painting: short colour ramps, low-contrast grain, cloth
drawn with gentle vertical folds and creases at the joints, every face a little darker toward
its edges and toward the floor. The body is built from layered boxes: hair, nose, sleeves,
the shirt's tail and the boots stand proud of the body and may have cut-out (clear) texels.
Each box is unwrapped like a die net at its atlas origin (u, v): the top and bottom over the
front, and the four sides in a row below them (right, front, left, back, all seen from
outside). The table must match `SkinPart::cuboids` in
`crates/voxel-player/src/avatar/skin.rs`. One texel is 1/64 of the player's height.
"""
import math
import os
import random
import re

from canvas import CLEAR, Field, Image, Ramp, clamp01, hexc, mix

W = H = 128
# Box name -> (u, v, width, height, depth) in texels.
BOXES = {
    "head": (0, 0, 8, 9, 8),
    "hair_cap": (40, 0, 9, 3, 9),
    "chest": (84, 0, 13, 12, 7),
    "hair_back": (0, 21, 9, 6, 2),
    "belly": (26, 21, 11, 5, 6),
    "skirt": (60, 21, 12, 6, 8),
    "nose": (100, 21, 2, 2, 1),
    "thumb": (106, 21, 1, 2, 1),
    "hips": (0, 35, 10, 7, 6),
    "upper_arm": (32, 35, 4, 11, 4),
    "sleeve": (48, 35, 5, 5, 5),
    "forearm": (68, 35, 3, 10, 3),
    "hand": (80, 35, 3, 4, 3),
    "thigh": (92, 35, 5, 15, 5),
    "shin": (0, 54, 4, 14, 4),
    "boot": (16, 54, 5, 8, 5),
    "foot": (36, 54, 5, 3, 8),
}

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


class Skin:
    """Paints the atlas one face at a time; shared noise keeps the grain continuous."""

    def __init__(self):
        rng = random.Random(110)
        self.img = Image(W, H)
        self.grain = Field(rng, [(16, 16, 1.0), (32, 32, 0.5), (128, 128, 0.25)], W, H)
        self.folds = Field(rng, [(24, 2, 1.0), (48, 4, 0.4)], W, H)

    def tone(self, ramp, x, y, base):
        """A ramp colour at atlas texel (x, y): `base` lightness with low-contrast grain."""
        return ramp.at(clamp01(base + (self.grain.at(x, y) - 0.5) * 0.3))

    def box(self, name, paint):
        """Fills every face of box `name`. `paint(face, x, y, w, h, ax, ay)` returns a colour, or
        a (ramp, lightness) pair that is shaded softly toward the face's edges and its bottom."""
        u, v, w, h, d = BOXES[name]
        faces = {
            "top": (u + d, v, w, d), "bottom": (u + d + w, v, w, d),
            "right": (u, v + d, d, h), "front": (u + d, v + d, w, h),
            "left": (u + d + w, v + d, d, h), "back": (u + 2 * d + w, v + d, w, h),
        }
        for face, (fx, fy, fw, fh) in faces.items():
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
        """The face and ears: brows, eyes with green-grey irises, a little stubble on the jaw."""
        def paint(face, x, y, w, h, ax, ay):
            if face in ("top", "back"):
                return self.strand(ax, 0.3)
            if face == "bottom":
                return SKIN, 0.45
            jaw = (y >= 7) * 0.06
            if face in ("right", "left"):
                front = self.from_front(face, x, w)
                if 3 <= y <= 5 and front in (4, 5):
                    return SKIN, 0.5 + (y == 3) * 0.12
                if front > 5 or (y < 4 and front > 3):
                    return self.strand(ax, 0.4)
                return SKIN, 0.6 - jaw
            skin = (SKIN, 0.62 - jaw - abs(x - 3.5) * 0.015)
            if y == 3 and x in (1, 2, 5, 6):
                return self.strand(ax, 0.35)
            if y == 4 and x in (1, 6):
                return EYE_WHITE + (255,)
            if y == 4 and x in (2, 5):
                return IRIS + (255,)
            if y == 5 and x in (1, 2, 5, 6):
                return SKIN, 0.5
            if y == 7 and 2 <= x <= 5:
                return mix(LIP, self.tone(SKIN, ax, ay, 0.55), 0.3 if x in (3, 4) else 0.65)
            return skin
        self.box("head", paint)

    def hair_cap(self):
        """Short hair over the crown, parted off centre, with an uneven fringe and ends."""
        def paint(face, x, y, w, h, ax, ay):
            if face == "top":
                return self.strand(ax, 0.35 if x == 3 else 0.65)
            if face == "bottom":
                return HAIR, 0.25
            if face == "front":
                reach = 3 if x < 3 else 2
                if y >= reach or (y == reach - 1 and x % 3 == 1):
                    return CLEAR
                return self.strand(ax, 0.6 - y * 0.08)
            if y == h - 1 and (ax * 7 + ay) % 3 == 0:
                return CLEAR
            return self.strand(ax, 0.55 - y * 0.05)
        self.box("hair_cap", paint)

    def hair_back(self):
        """Hair down to the nape, uneven at the ends; below it the box is clear."""
        def paint(face, x, y, w, h, ax, ay):
            if face in ("top", "bottom"):
                return HAIR, 0.3
            if y >= 4 or (y == 3 and x % 2):
                return CLEAR
            return self.strand(ax, 0.5 - y * 0.04)
        self.box("hair_back", paint)

    def nose(self):
        """A short nose, lit along its bridge and shaded underneath."""
        def paint(face, x, y, w, h, ax, ay):
            if face == "bottom":
                return SKIN, 0.35
            if face == "front":
                return SKIN, 0.78 - y * 0.08 - x * 0.06
            return SKIN, 0.58
        self.box("nose", paint)

    def chest(self):
        """The shirt: a V opening laced with a thong, seams at the shoulders and down the back."""
        def paint(face, x, y, w, h, ax, ay):
            if face == "front":
                off = abs(x - (w - 1) / 2)
                if off < 1.6 - y * 0.35 and y < 4:
                    return SKIN, 0.5
                if y < 5 and off < 1.6:
                    if (y + (x > 6)) % 2 and 0.5 < off:
                        return LEATHER, 0.55
                    return LINEN, 0.35
            if face == "back" and x == w // 2:
                return LINEN, 0.35
            if face in ("right", "left") and y == 0:
                return LINEN, 0.4
            return self.cloth(LINEN, 0.62, ax, ay)
        self.box("chest", paint)

    def belly(self):
        """The shirt gathered under a wide leather belt with a buckle and a pouch on the left."""
        def paint(face, x, y, w, h, ax, ay):
            if face in ("top", "bottom") or y < 2:
                return self.cloth(LINEN, 0.55, ax, ay, crease=True)
            if face == "front" and x in (5, 6):
                return BRASS.at(0.9 if y == 2 else 0.45 if y == 4 else 0.2)
            if (face == "front" and x >= 8) or (face == "left" and x <= 2):
                return LEATHER, 0.35 if y == 2 else 0.6
            return LEATHER, 0.5 + (y == 2) * 0.15
        self.box("belly", paint)

    def skirt(self):
        """The shirt's tail hanging below the belt, hemmed, with the pouch over the left hip."""
        def paint(face, x, y, w, h, ax, ay):
            if face == "bottom":
                return LINEN, 0.25
            if face == "front" and x >= 8 and y < 4:
                return LEATHER, 0.65 - y * 0.08 - (y == 3) * 0.2
            if y == h - 1:
                return LINEN, 0.35
            return self.cloth(LINEN, 0.58, ax, ay)
        self.box("skirt", paint)

    def hips(self):
        """Trousers, mostly under the shirt's tail."""
        self.box("hips", lambda face, x, y, w, h, ax, ay: self.cloth(WOOL, 0.45, ax, ay))

    def arms(self):
        """Long shirt sleeves, full at the shoulder and rolled up below the elbow; a bare
        forearm and a hand with knuckles and a thumb."""
        self.box("upper_arm", lambda face, x, y, w, h, ax, ay:
                 self.cloth(LINEN, 0.58, ax, ay, crease=y > 7))

        def sleeve(face, x, y, w, h, ax, ay):
            if face == "bottom":
                return LINEN, 0.3
            if face in ("right", "left", "front", "back") and y == 0:
                return LINEN, 0.45
            return self.cloth(LINEN, 0.62, ax, ay)
        self.box("sleeve", sleeve)

        def forearm(face, x, y, w, h, ax, ay):
            if face == "top" or y < 3:
                return LINEN, 0.75 - (y == 2) * 0.3
            if face == "bottom":
                return SKIN, 0.45
            return SKIN, 0.62 - (y - 3) * 0.015
        self.box("forearm", forearm)

        def hand(face, x, y, w, h, ax, ay):
            if face in ("top", "bottom"):
                return SKIN, 0.55
            if y == 1:
                return SKIN, 0.72
            if y >= 2 and face in ("front", "back") and x == 1:
                return SKIN, 0.4
            return SKIN, 0.6
        self.box("hand", hand)
        self.box("thumb", lambda face, x, y, w, h, ax, ay: (SKIN, 0.65 - y * 0.08))

    def legs(self):
        """Wool trousers creased at the knee, tucked into laced leather ankle boots."""
        def thigh(face, x, y, w, h, ax, ay):
            if face in ("right", "left") and x == w // 2:
                return WOOL, 0.3
            return self.cloth(WOOL, 0.5, ax, ay, crease=y > 10)
        self.box("thigh", thigh)
        self.box("shin", lambda face, x, y, w, h, ax, ay: self.cloth(WOOL, 0.48, ax, ay, crease=y < 3))

        def boot(face, x, y, w, h, ax, ay):
            if face == "bottom":
                return SOLE
            if face == "top":
                return LEATHER, 0.15
            if y < 2:
                return LEATHER, 0.78 - y * 0.25
            if face == "front" and x == 2 and 2 <= y < h - 1:
                return LEATHER, 0.3 if y % 2 else 0.75
            return LEATHER, 0.55
        self.box("boot", boot)

        def foot(face, x, y, w, h, ax, ay):
            if face == "bottom" or (face != "top" and y == h - 1):
                return SOLE
            if face == "top":
                return LEATHER, 0.62 - (y >= 6) * 0.12
            return LEATHER, 0.52
        self.box("foot", foot)


def check_layout():
    """Fails unless `BOXES` matches the engine's box table exactly and no two nets overlap, so
    editing only one side cannot paint a part onto another part's texels."""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)),
                        "../../crates/voxel-player/src/avatar/skin.rs")
    with open(path) as src:
        rust = sorted((tuple(map(float, size.split(","))), tuple(map(float, uv.split(","))))
                      for size, uv in re.findall(r"cuboid\(\s*\[([^]]*)\],\s*\[[^]]*\],\s*\[([^]]*)\]",
                                                 src.read()))
    ours = sorted(((float(w), float(h), float(d)), (float(u), float(v))) for u, v, w, h, d in BOXES.values())
    assert rust == ours, f"avatar boxes differ from skin.rs: {set(rust) ^ set(ours)}"
    owner = {}
    for name, (u, v, w, h, d) in BOXES.items():
        assert u + 2 * (w + d) <= W and v + d + h <= H, f"{name} leaves the atlas"
        for texel in ((x, y) for x in range(u, u + 2 * (w + d)) for y in range(v, v + d + h)):
            assert texel not in owner, f"{name} overlaps {owner[texel]} at {texel}"
            owner[texel] = name


def player():
    """The whole player atlas, after checking its layout against the engine's."""
    check_layout()
    skin = Skin()
    for paint in (skin.head, skin.hair_cap, skin.hair_back, skin.nose, skin.chest, skin.belly,
                  skin.skirt, skin.hips, skin.arms, skin.legs):
        paint()
    return skin.img
