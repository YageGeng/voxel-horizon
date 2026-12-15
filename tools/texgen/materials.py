"""Pixel surfaces and equipment for the color-per-voxel terrain renderer."""
import math
import random

from canvas import EDGE, Field, Image, Ramp, hexc, line, shade

N = EDGE
# Start from the stone, earth, wood, mesa and snow colors of the source columns.
SHALE = Ramp("#364055", "#45536d", "#5a6e96", "#7689a2", "#91a6b9")
CEDAR = Ramp("#392723", "#553526", "#754630", "#9a6341", "#c08a53", "#e3ae6a")
BRONZE = Ramp("#603925", "#945727", "#c58136", "#edb860", "#ffe3a1")
STEEL = Ramp("#273447", "#435568", "#678493", "#99b3ba", "#cbdfde", "#f0faef")
EMBER = Ramp("#401823", "#932d1b", "#d55216", "#ff942b", "#ffd25c", "#fff5c5")
ASH = Ramp("#181828", "#282837", "#353541", "#474953", "#605754")
DARK = (*hexc("#201c29"), 255)


def grain(seed, ramp, cells=(8, 8), strength=.75):
    """Soft tiled color variation with short horizontal or vertical grain."""
    rng = random.Random(seed)
    x, y = cells
    f = Field(rng, [(x // 2, y // 2, .3), (x, y, .5), (16, 16, .2)])
    return Image.from_fn(lambda u, v: ramp.at(.53 + (f.at(u, v) - .5) * strength + rng.uniform(-.055, .055)))


def natural():
    """Use sparse neutral marks inside the larger world-space patches of pigment."""
    chalk = Ramp("#c4c4c4", "#d7d7d7", "#e9e9e9", "#f7f7f7", "#ffffff")
    out = {}
    # A few contiguous pixels describe one stone chip, bark ridge or cluster of needles.
    # Dense alpha pinholes alias at the silhouette and break shadows over the forest floor.
    for seed, (name, marks, width, height) in enumerate((
            ("veloren", 8, 4, 3), ("strata", 11, 7, 2), ("turf", 9, 4, 2),
            ("bark", 13, 2, 9), ("canopy", 15, 5, 4)), 130):
        rng = random.Random(seed)
        image = Image.from_fn(lambda x, y: chalk.at(.58))
        for _ in range(marks):
            x, y = rng.randrange(N), rng.randrange(N)
            shade = rng.choice((.34, .47, .75, .81))
            w = rng.randint(2, width)
            for dy in range(rng.randint(1, height)):
                for dx in range(w - (dy % 2)):
                    image.set((x + dx) % N, (y + dy) % N, chalk.at(shade))
        out[name] = image
    return out


def timber(seed, pale=False):
    """Bark ridges and ringed cut ends for building timbers and gathered branches."""
    ramp = Ramp("#57505b", "#968475", "#b6a789", "#dccfa8", "#eee5c3") if pale else CEDAR
    side = grain(seed, ramp, (15, 3), 1.15)
    rng = random.Random(seed)
    for _ in range(15):
        x, y = rng.randrange(32), rng.randrange(32)
        for j in range(rng.randrange(2, 10)):
            u, v = (x + j if pale else x, y if pale else y + j)
            side.set(u, v, ramp.at(.08))
            side.set(u + 1, v + 1, ramp.at(.38))

    def ring(x, y):
        """Light the upper rim of each growth band around an off-center pith."""
        d = math.hypot(x - 14, y - 16) + math.sin(y * .6) * .45
        if min(x, y, 31 - x, 31 - y) < 2:
            return ramp.at(.18)
        return CEDAR.at(.48 + (d % 5) * .093)

    return side, Image.from_fn(ring)


def board(seed, width=8):
    """Cut planks with pale beveled lips and sparse end joints."""
    img = grain(seed, CEDAR, (4, 16), 1.3)
    for y in range(N):
        for x in range(N):
            joint = (x + 11 * (y // width)) % 32
            if y % width == width - 1 or joint == 0:
                img.set(x, y, CEDAR.at(.04))
            elif y % width == 0 or joint == 1:
                img.set(x, y, shade(img.get(x, y), 1.22))
    return img


def masonry(seed):
    """Staggered slate blocks with cool stone facets and dark mortar."""
    rng = random.Random(seed)
    img = Image()
    for row in range(4):
        for col in range(3):
            start, stop = (0, 10, 23, 32)[col:col + 2]
            light = rng.uniform(.29, .58)
            for y in range(8):
                for i in range(stop - start):
                    k = (-.35 if not i or y == 7 else .28 if i == 1 or not y else -.10 if y == 6 else 0)
                    img.set(start + i + row * 5, y + row * 8, SHALE.at(light + k + rng.uniform(-.09, .09)))
    return img


def fittings():
    """Joinery, metal corners and brass fittings on chests and crafting stations."""
    out = {"wood": board(200), "crafting_table_down": board(202, 16)}
    for name in ("chest_side", "chest_front", "crafting_table_top", "crafting_table_front", "crafting_table_side"):
        img = board(210 + len(out))
        for y in range(N):
            for x in range(N):
                d = min(x, y, 31 - x, 31 - y)
                if d < 4:
                    img.set(x, y, CEDAR.at((.08, .68, .42, .2)[d]))
                if name.startswith("chest") and (x in (4, 5, 6, 25, 26, 27) or y in (10, 11, 12)):
                    img.set(x, y, STEEL.at(.42 if x in (4, 25) or y == 10 else .19))
                if name == "chest_front" and abs(x - 15.5) + abs(y - 12) <= 6:
                    img.set(x, y, BRONZE.at(.85 if y <= 11 else .55))
                    if 15 <= x <= 16 and 11 <= y <= 15:
                        img.set(x, y, DARK)
                if name == "crafting_table_top" and 6 < x < 25 and 6 < y < 25:
                    img.set(x, y, CEDAR.at(.27 if x in (12, 19) or y in (12, 19) else .70))
                if name.startswith("crafting_table") and name != "crafting_table_top" and 9 < y < 27:
                    img.set(x, y, CEDAR.at(.1 if 8 < x < 23 else .32))
        for x in (5, 26):
            for y in (5, 25):
                img.stamp(x, y, ["12", "23"], lambda v: BRONZE.at(1 - v * .2))
        if name == "crafting_table_front":
            for x, r in ((11, BRONZE), (20, STEEL)):
                for y in range(9, 22):
                    img.set(x, y, r.at(.9))
                    img.set(x + 1, y, r.at(.55))
                for i in range(-2, 4):
                    for j in range(4):
                        img.set(x + i, j + 8, r.at(.88 - .16 * j))
        out[name] = img
    return out


def forge():
    """Stone kiln with a stepped arch and two distinct hot-coal frames."""
    out = {}
    lit = []
    for side in ("front", "side", "top"):
        for phase in range(3 if side == "front" else 2):
            img = masonry(303 + len(side))
            for y in range(N):
                for x in range(N):
                    dx = abs(x - 15.5)
                    if side == "front":
                        inside = dx < 10 and 8 + int(dx // 3) * 2 <= y <= 26
                    elif side == "side":
                        inside = 13 <= y <= 20 and dx < 8 and x % 5 < 3
                    else:
                        inside = max(dx, abs(y - 15.5)) < 9 and x % 4 != 0
                    if inside:
                        heat = .59 + .22 * math.cos(x * 1.8 + 3 * phase) + (y - 20) * .06
                        img.set(x, y, EMBER.at(heat) if phase else ASH.at(.3 - (y % 5) * .07))
                    elif y in (4, 5, 27, 28):
                        img.set(x, y, STEEL.at(.42 if y in (4, 27) else .18))
            if side == "front" and phase:
                lit.append(img)
            else:
                suffix = "" if side == "front" else "_on" if phase else "_off"
                out[f"furnace_{side}{suffix}"] = img
    out["furnace_front_on"] = Image.stack(lit)
    return out


def blocks():
    """Complete building and ore surfaces, including the model's four-texel torch strip."""
    trunk, cut = timber(143)
    birch, birch_cut = timber(144, True)
    out = {**natural(), **fittings(), **forge(), "trunk_side": trunk, "trunk_top": cut,
           "birch_log": birch, "birch_log_top": birch_cut, "cobblestone": masonry(207),
           "stone": grain(230, SHALE, (7, 10))}
    for name, ramp in (("stone_coal", ASH), ("stone_iron", BRONZE)):
        img = out["stone"].copy()
        for x, y in ((5, 5), (13, 11), (24, 4), (7, 23), (25, 21), (16, 27)):
            for j in range(-2, 4):
                for i in range(-3, 3):
                    if abs(i) + abs(j) < 4:
                        img.set(x + i, y + j, ramp.at(.52 - (i + j) * .14))
        out[name] = img
    out["glass"] = Image.from_fn(lambda x, y: (172, 222, 228, 180) if min(x, y, 31-x, 31-y) < 1
                                 else (190, 231, 242, 65 if (x+y) % 24 < 3 else 14))
    # Isolate ice opacity from the opaque rock/sand texture it previously reused.
    # Preserve the original swatch and grain under a thin, lighter frozen edge.
    out["lake_ice"] = Image.from_fn(
        lambda x, y: (248, 248, 248, 218) if min(x, y, 31-x, 31-y) < 1
        else (*out["veloren"].get(x, y)[:3], 183 if (x+2*y) % 27 < 4 else 151))
    out["lamp"] = Image.from_fn(lambda x, y: STEEL.at(.31) if min(x, y, 31-x, 31-y) < 3
                                else BRONZE.at(.48) if (x+y) % 16 < 2 or (x-y) % 16 < 2
                                else EMBER.at(1 - math.hypot(x-16, y-16) / 46))
    img = Image()
    for y in range(8, 32):
        for x in range(14, 18):
            material = EMBER if y <= 15 else BRONZE if y in (16, 17, 21, 22) else CEDAR
            img.set(x, y, material.at((1.12 if y < 14 else .84) - .18*(x-14) - .02*(y-8)))
    out["torch"] = img
    return out


def items():
    """Hafts, braided leather bindings, polished tool heads and inventory-only mineral icons."""
    out = {"tool_handle": grain(400, CEDAR, (16, 3), 1.1),
           "wooden_tool_head": grain(402, CEDAR, (6, 13), 1.2),
           "stone_tool_head": grain(403, SHALE, (9, 9), 1.15),
           "iron_tool_head": grain(404, STEEL, (3, 12), 1.55),
           "tool_binding": Image.from_fn(lambda x, y: BRONZE.at(((x + y + 3 * (x // 4)) % 7) / 9))}
    for item, ramp in (("coal", ASH), ("charcoal", CEDAR), ("raw_iron", BRONZE), ("iron_ingot", STEEL)):
        img = Image()
        for y in range(N):
            for x in range(N):
                u, v = x - 16, y - 16
                if item == "iron_ingot":
                    if abs(u) < 13 and abs(v + u*.4) < 9 and abs(u + .3*v) < 12:
                        img.set(x, y, ramp.at(.14 if u > 8 else .83 if v + u*.4 < 0 else .49))
                elif item == "charcoal":
                    if abs(u + v*.35) < 10 and abs(v) < 11 and (x + y//3) % 7 < 6:
                        img.set(x, y, ASH.at(.67 if y < 9 else .20 + .08*((x+y//3) % 7)))
                elif abs(u) + abs(v) < 16 and abs(u) < 12 and abs(v) < 11:
                    img.set(x, y, ramp.at(.45 + .15 * math.sin((x//5)*4+y//5) - (u+v)*.02))
        out[item] = img
    stick = Image()
    for i in range(5):
        line(stick, 3+i, 27, 25+i, 5, lambda t, i=i: CEDAR.at(.85 - .13*i + .12*t))
    out["stick"] = stick
    return out
