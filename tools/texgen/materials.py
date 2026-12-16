"""Pixel surfaces and equipment for the color-per-voxel terrain renderer."""
import math
import random

from canvas import EDGE, Field, Image, Ramp, clamp01, hexc, line, mix, shade, smoothstep

N = EDGE
# Start from the stone, earth, wood, mesa and snow colors of the source columns.
SHALE = Ramp("#364055", "#45536d", "#5a6e96", "#7689a2", "#91a6b9")
FIELDSTONE = Ramp("#4a4845", "#666460", "#827f7a", "#9e9a93", "#b8b3ab")
ASHLAR = Ramp("#4f4e4b", "#6e6c68", "#8c8a85", "#a7a49d", "#bfbcb4")
MOSS = Ramp("#37462f", "#4b5e3e", "#60744e", "#768961")
LICHEN = Ramp("#7d8572", "#939b86", "#aab29c")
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
    # A few contiguous pixels describe one stone chip or cluster of needles.
    # Dense alpha pinholes alias at the silhouette and break shadows over the forest floor.
    # Keep explicit seeds so removing bark from this table preserves all other textures.
    for seed, name, marks, width, height in (
            (130, "veloren", 8, 4, 3), (131, "strata", 11, 7, 2),
            (132, "turf", 9, 4, 2), (134, "canopy", 15, 5, 4)):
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


def masonry(seed, ramp=SHALE):
    """Staggered stone blocks with upper-left lit facets and dark mortar."""
    rng = random.Random(seed)
    img = Image()
    for row in range(4):
        for col in range(3):
            start, stop = (0, 10, 23, 32)[col:col + 2]
            light = rng.uniform(.29, .58)
            for y in range(8):
                for i in range(stop - start):
                    k = (-.35 if not i or y == 7 else .28 if i == 1 or not y else -.10 if y == 6 else 0)
                    img.set(start + i + row * 5, y + row * 8, ramp.at(light + k + rng.uniform(-.09, .09)))
    return img


def mossy_masonry(seed, moss_seed, ramp=FIELDSTONE):
    """Fieldstone masonry with irregular, soft-edged olive moss clumps across stones and joints."""
    img = masonry(seed, ramp)
    rng = random.Random(moss_seed)
    # Tileable multi-octave fields create irregular, non-repeating moss patches that wrap seamlessly.
    warp_x = Field(rng, [(2, 2, .5), (4, 4, .35), (8, 8, .15)])
    warp_y = Field(rng, [(2, 2, .5), (4, 4, .35), (8, 8, .15)])
    macro = Field(rng, [(2, 2, .40), (4, 4, .35), (8, 8, .18), (16, 16, .07)])
    detail = Field(rng, [(8, 8, .45), (16, 16, .55)])

    # Record mortar recesses from the masonry layout so moss creeps naturally along damp joints.
    mortar = [[False] * N for _ in range(N)]
    for row in range(4):
        for col in range(3):
            start, stop = (0, 10, 23, 32)[col:col + 2]
            for y in range(8):
                for i in range(stop - start):
                    if not i or y == 7:
                        mortar[y + row * 8][(start + i + row * 5) % N] = True

    density = [[0.0] * N for _ in range(N)]
    for py in range(N):
        # Periodic vertical bias favors lower courses without creating a hard seam at y = 0 / 31.
        bottom_bias = .06 * math.cos(2.0 * math.pi * (py - 25.0) / N)
        for px in range(N):
            # Domain-warp the macro field so patches stretch into ragged, organic clumps.
            ux = px + (warp_x.at(px, py) - .5) * 9.0
            uy = py + (warp_y.at(px, py) - .5) * 7.5
            base = macro.at(ux, uy) + bottom_bias

            near_mortar = any(
                mortar[(py + oy) % N][(px + ox) % N]
                for ox, oy in ((1, 0), (-1, 0), (0, 1), (0, -1))
            )
            # Joints catch dampness first where a moss patch is nearby, leaving bare stones clean.
            joint_boost = (.13 if mortar[py][px] else .05 if near_mortar else 0.0) * smoothstep(
                clamp01((base - .36) / .24)
            )
            density[py][px] = clamp01(base + joint_boost)

    for py in range(N):
        for px in range(N):
            d = density[py][px]
            # Soft edge feathers moss gradually into bare stone while giving clump cores clear body.
            raw_cov = smoothstep(clamp01((d - .50) / .20))
            if raw_cov <= .03:
                continue
            cov = raw_cov * (.95 if mortar[py][px] else .88)
            # Upper-left lighting from the moss cushion slope itself, darkened in mortar recesses.
            slope = density[(py + 1) % N][(px + 1) % N] - density[(py - 1) % N][(px - 1) % N]
            tone = .48 + slope * 1.8 + (detail.at(px, py) - .5) * .42 + rng.uniform(-.07, .07)
            if mortar[py][px]:
                tone -= .30
            moss_color = MOSS.at(tone)
            img.set(px, py, mix(img.get(px, py), moss_color, cov))
    return img


def weathered_stone_bricks(seed):
    """Worn, rounded, slightly uneven grey cut-stone bricks with chipped edges and faint lichen."""
    rng = random.Random(seed)
    img = Image()
    # Gentle tileable mottling for weathered stone grain and sparse lichen patches.
    grain_field = Field(rng, [(4, 4, .35), (8, 8, .45), (16, 16, .20)])
    lichen_field = Field(rng, [(4, 4, .6), (8, 8, .4)])
    # Slight per-course width unevenness keeps the running bond hand-dressed.
    splits = (15, 17, 16, 15)
    offsets = (0, 8, 1, 9)
    for row in range(4):
        split = splits[row]
        offset = offsets[row]
        spans = ((0, split), (split, N))
        for start, stop in spans:
            width = stop - start
            base_light = rng.uniform(.36, .58)
            # Pick one or two small edge chips per brick, avoiding cracks across the center.
            top_chip = rng.randint(3, width - 4) if rng.random() < .65 else -1
            bot_chip = rng.randint(3, width - 4) if rng.random() < .5 else -1
            for y in range(8):
                for i in range(width):
                    x = (start + i + offset) % N
                    py = y + row * 8
                    noise = (grain_field.at(x, py) - .5) * .26 + rng.uniform(-.05, .05)
                    # Mortar joints along left and bottom edges of each brick cell.
                    is_mortar = i == 0 or y == 7
                    # Round all four brick corners by pulling corner texels toward the mortar recess.
                    is_corner = (i in (1, width - 1) and y in (0, 6))
                    # Small chipped indents on the top or bottom bevel.
                    is_chip = (
                        (y == 0 and top_chip >= 0 and i in (top_chip, top_chip + 1))
                        or (y == 6 and bot_chip >= 0 and i == bot_chip)
                    )
                    if is_mortar:
                        tone = .05 + rng.uniform(-.04, .06)
                    elif is_corner:
                        tone = base_light - .24 + noise * .5
                    elif is_chip:
                        tone = base_light - .18 + noise * .5
                    elif y == 0 or i == 1:
                        # Soft upper-left highlight on dressed brick edges.
                        tone = base_light + .22 + noise
                    elif y == 6 or i == width - 1:
                        # Worn lower-right shadow bevel.
                        tone = base_light - .12 + noise
                    else:
                        tone = base_light + noise
                    color = ASHLAR.at(tone)
                    # Faint pale sage lichen clings sparingly near worn edges and upper faces.
                    if not is_mortar and (y <= 2 or i <= 2 or is_corner):
                        lichen = lichen_field.at(x, py) + rng.uniform(-.04, .04)
                        if lichen > .69:
                            color = LICHEN.at((lichen - .69) * 3.2)
                    img.set(x, py, color)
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
           "birch_log": birch, "birch_log_top": birch_cut, "cobblestone": masonry(207, FIELDSTONE),
           "mossy_cobblestone": mossy_masonry(207, 208, FIELDSTONE),
           "weathered_stone_bricks": weathered_stone_bricks(209),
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
