"""Procedural geology textures, composite descriptors, block/item models, and preview sheet.

Generates the §2 geology & ore-veins art contract:
- 36 rock textures (9 rocks x raw, cobble, bricks, gravel)
- 22 transparent mineral overlays
- 51 legal ore composite descriptors (no duplicate ore PNGs)
- 108 block models (36 stone, 51 ore, 2 ground templates, 10 ground nuggets, 9 loose rocks)
- 41 item icons and 41 item models (22 raw ores, 10 metal nuggets, 9 rock pebbles)

All seeds derive deterministically from stable asset names via SHA-256 so repeated runs
produce byte-identical outputs regardless of PYTHONHASHSEED.
"""

import hashlib
import json
import math
import os
import random

from canvas import (
    EDGE,
    Field,
    Image,
    Ramp,
    clamp01,
    hexc,
    mix,
    shade,
    smoothstep,
)

N = EDGE

# Exact §2.1 rock order and neutral-light sRGB target swatches.
ROCKS = (
    ("limestone", "#BDB69C"),
    ("shale", "#706C65"),
    ("sandstone", "#C69C69"),
    ("slate", "#596572"),
    ("marble", "#DAD6CD"),
    ("gneiss", "#918780"),
    ("granite", "#AC8D85"),
    ("basalt", "#46484D"),
    ("andesite", "#818787"),
)

ROCK_VARIANTS = ("raw", "cobble", "bricks", "gravel")

# Exact §2.1 mineral order and ordered legal host rock lists.
MINERALS = (
    ("native_copper", ("basalt", "andesite")),
    ("malachite", ("limestone", "marble")),
    ("cassiterite", ("granite",)),
    ("bismuthinite", ("limestone", "shale", "sandstone", "granite")),
    ("sphalerite", ("basalt", "andesite", "granite")),
    ("native_gold", ("granite", "basalt", "andesite")),
    ("native_silver", ("granite", "gneiss")),
    ("hematite", ("basalt", "andesite")),
    ("magnetite", ("limestone", "shale", "sandstone")),
    ("limonite", ("limestone", "shale", "sandstone")),
    ("lignite", ("limestone", "shale", "sandstone")),
    ("bituminous_coal", ("limestone", "shale", "sandstone")),
    ("graphite", ("slate", "marble", "gneiss")),
    ("sulfur", ("basalt", "andesite")),
    ("cinnabar", ("gneiss", "slate")),
    ("saltpeter", ("limestone", "shale", "sandstone")),
    ("sylvite", ("shale",)),
    ("borax", ("limestone", "shale")),
    ("halite", ("limestone", "shale", "sandstone")),
    ("lapis_lazuli", ("limestone", "marble")),
    ("diamond", ("granite",)),
    ("emerald", ("granite",)),
)

# First 10 minerals are metallic ores that spawn surface nuggets.
METALS = tuple(name for name, _ in MINERALS[:10])

# Soft 5-step ramps centered on each rock's §2.1 target swatch.
ROCK_RAMPS = {
    "limestone": Ramp("#8E8770", "#A69F86", "#BDB69C", "#D0C9B1", "#E1DBCA"),
    "shale": Ramp("#4A4742", "#5D5953", "#706C65", "#837F77", "#969188"),
    "sandstone": Ramp("#956F44", "#AE8556", "#C69C69", "#D7B282", "#E5C79C"),
    "slate": Ramp("#3A434D", "#495460", "#596572", "#6C7987", "#818F9D"),
    "marble": Ramp("#ACA79D", "#C3BFB5", "#DAD6CD", "#E7E4DC", "#F3F1EB"),
    "gneiss": Ramp("#5D554F", "#776E67", "#918780", "#ABA29A", "#C4BCB4"),
    "granite": Ramp("#7A5E57", "#93756E", "#AC8D85", "#C2A69E", "#D7BEB6"),
    "basalt": Ramp("#2A2C30", "#383A3F", "#46484D", "#575A60", "#696C73"),
    "andesite": Ramp("#5A5F60", "#6E7374", "#818787", "#959B9B", "#AAB0B0"),
}

# Mineral palettes: (ramp, motif, accent_rgb_or_none, dark_rim_alpha).
MINERAL_SPECS = {
    "native_copper": (
        Ramp("#6F3319", "#A8522A", "#D67A45", "#F0AA72", "#FAD0A5"),
        "dendritic",
        "#568A70",
        95,
    ),
    "malachite": (
        Ramp("#16422F", "#256E4D", "#3E9E6B", "#6EC993", "#A4E6BD"),
        "arcs",
        None,
        90,
    ),
    "cassiterite": (
        Ramp("#241914", "#402C23", "#614436", "#876350", "#B5927B"),
        "grains",
        "#D4B9A3",
        70,
    ),
    "bismuthinite": (
        Ramp("#333A42", "#516163", "#778F8A", "#A3BAB0", "#CFE0D6"),
        "needles",
        "#7E6F9E",
        105,
    ),
    "sphalerite": (
        Ramp("#3B2412", "#6E431E", "#A66A2B", "#D69A44", "#F2C672"),
        "angular",
        None,
        90,
    ),
    "native_gold": (
        Ramp("#85570F", "#C48A18", "#EFC02E", "#FFE46B", "#FFF7B8"),
        "flecks",
        None,
        105,
    ),
    "native_silver": (
        Ramp("#4F5E6E", "#7F93A6", "#B5C8D8", "#DCEAF5", "#F5FAFF"),
        "threads",
        None,
        130,
    ),
    "hematite": (
        Ramp("#4A1B19", "#782A25", "#A84136", "#CF6858", "#E89889"),
        "plates",
        None,
        85,
    ),
    "magnetite": (
        Ramp("#181C24", "#2A3140", "#424C61", "#697791", "#9BA9C2"),
        "octahedra",
        None,
        65,
    ),
    "limonite": (
        Ramp("#663C14", "#965C1E", "#C7842C", "#E3AD4F", "#F5CF82"),
        "nodules",
        None,
        95,
    ),
    "lignite": (
        Ramp("#2B2018", "#423125", "#5B4535", "#735946", "#8C705B"),
        "lenses",
        None,
        75,
    ),
    "bituminous_coal": (
        Ramp("#121316", "#202227", "#32363E", "#4D535E", "#6E7685"),
        "seams",
        None,
        65,
    ),
    "graphite": (
        Ramp("#212429", "#383D44", "#565E68", "#7E8894", "#ACB6C2"),
        "flakes",
        None,
        80,
    ),
    "sulfur": (
        Ramp("#7E7012", "#B8A61D", "#E3D332", "#F7EE68", "#FFF9AD"),
        "crusts",
        None,
        100,
    ),
    "cinnabar": (
        Ramp("#631115", "#A11C20", "#DB3230", "#F7635B", "#FF9E96"),
        "prisms",
        None,
        95,
    ),
    "saltpeter": (
        Ramp("#999484", "#BEB9A8", "#DFDBD0", "#F2EFE6", "#FCFAF5"),
        "tufts",
        None,
        135,
    ),
    "sylvite": (
        Ramp("#824136", "#B56454", "#DB8E7C", "#F2B8A8", "#FADAD0"),
        "evaporite",
        None,
        95,
    ),
    "borax": (
        Ramp("#6E888C", "#98B6BA", "#C3DFE2", "#E3F4F5", "#F5FCFC"),
        "borax_prisms",
        None,
        135,
    ),
    "halite": (
        Ramp("#947E81", "#BDA6A9", "#E0CDD0", "#F5E8EA", "#FDF7F8"),
        "cubes",
        None,
        135,
    ),
    "lapis_lazuli": (
        Ramp("#17255E", "#243E96", "#3960CC", "#688EE8", "#A3BFF7"),
        "lapis",
        "#EBC854",
        95,
    ),
    "diamond": (
        Ramp("#3F788A", "#6EB8CC", "#ADE8F5", "#E0FAFF", "#FFFFFF"),
        "gem_octa",
        None,
        135,
    ),
    "emerald": (
        Ramp("#114F2B", "#1E8046", "#38BA6A", "#7CE3A0", "#C4FAD6"),
        "gem_prism",
        None,
        120,
    ),
}


def seed_for(name):
    """Returns a stable 64-bit integer seed derived from an asset's canonical name."""
    digest = hashlib.sha256(f"voxel-horizon:geology:{name}".encode()).digest()
    return int.from_bytes(digest[:8], "big")


def blend_over(dst, src):
    """Alpha-composites `src` RGBA over opaque `dst` RGBA."""
    sa = src[3]
    if sa == 0:
        return dst
    if sa == 255:
        return src
    t = sa / 255.0
    return (
        round(dst[0] * (1.0 - t) + src[0] * t),
        round(dst[1] * (1.0 - t) + src[1] * t),
        round(dst[2] * (1.0 - t) + src[2] * t),
        255,
    )


def composite_images(base, overlay):
    """Composites an RGBA overlay over an opaque base image of the same dimensions."""
    return Image.from_fn(
        lambda x, y: blend_over(base.px[y][x], overlay.px[y][x]),
        base.w,
        base.h,
    )


def ramp_smooth(ramp, t):
    """Smoothly interpolates along a Ramp for subtle Vintage-Story tonal transitions."""
    swatches = ramp.swatches
    last = len(swatches) - 1
    u = clamp01(t) * last
    i = min(last - 1, int(u))
    f = u - i
    return mix(swatches[i], swatches[i + 1], f)


def raw_rock_image(rock):
    """Draws the 32x32 raw stone texture for `rock` with its characteristic geological fabric."""
    rng = random.Random(seed_for(f"rock:{rock}:raw"))
    ramp = ROCK_RAMPS[rock]
    img = Image()

    if rock == "limestone":
        # Soft horizontal sedimentary bedding with gentle porous mottling.
        warp = Field(rng, [(2, 4, 0.6), (4, 8, 0.4)])
        mottle = Field(rng, [(4, 4, 0.4), (8, 8, 0.4), (16, 16, 0.2)])
        band = Field(rng, [(2, 8, 0.55), (4, 16, 0.45)])
        for y in range(N):
            for x in range(N):
                wy = y + (warp.at(x, y) - 0.5) * 3.0
                strata = math.sin(wy * math.pi * 2.0 / 8.0) * 0.14
                tone = 0.50 + strata + (band.at(x, wy) - 0.5) * 0.34 + (mottle.at(x, y) - 0.5) * 0.28
                tone += rng.uniform(-0.04, 0.04)
                img.set(x, y, ramp_smooth(ramp, tone))
    elif rock == "shale":
        # Fine, tight horizontal fissile laminae with delicate step highlights.
        warp = Field(rng, [(2, 4, 0.7), (4, 8, 0.3)])
        lamina = Field(rng, [(2, 16, 0.6), (4, 32, 0.4)])
        fine = Field(rng, [(8, 8, 0.5), (16, 16, 0.5)])
        for y in range(N):
            for x in range(N):
                wy = y + (warp.at(x, y) - 0.5) * 1.6
                sheet = math.sin(wy * math.pi * 2.0 / 3.2) * 0.15
                # Slight upper-lit edge on thin shale sheets.
                bevel = 0.06 if int(wy) % 3 == 0 else -0.05 if int(wy) % 3 == 2 else 0.0
                tone = 0.50 + sheet + bevel + (lamina.at(x, wy) - 0.5) * 0.36 + (fine.at(x, y) - 0.5) * 0.18
                tone += rng.uniform(-0.04, 0.04)
                img.set(x, y, ramp_smooth(ramp, tone))
    elif rock == "sandstone":
        # Warm cross-bedded sand layers with fine granular grit.
        warp = Field(rng, [(2, 2, 0.55), (4, 4, 0.45)])
        beds = Field(rng, [(2, 8, 0.5), (4, 16, 0.5)])
        grit = Field(rng, [(16, 16, 0.6), (32, 32, 0.4)])
        for y in range(N):
            for x in range(N):
                wy = y + (warp.at(x, y) - 0.5) * 4.2 + math.sin(x * math.pi * 2.0 / 32.0) * 1.4
                ripple = math.sin(wy * math.pi * 2.0 / 6.4) * 0.16
                tone = 0.50 + ripple + (beds.at(x, wy) - 0.5) * 0.32 + (grit.at(x, y) - 0.5) * 0.28
                tone += rng.uniform(-0.05, 0.05)
                img.set(x, y, ramp_smooth(ramp, tone))
    elif rock == "slate":
        # Smooth, crisp foliated cleavage planes tilted gently for metamorphic sheen.
        foliation = Field(rng, [(4, 8, 0.5), (8, 16, 0.5)])
        sheen = Field(rng, [(4, 4, 0.6), (8, 8, 0.4)])
        for y in range(N):
            for x in range(N):
                coord = y + x * 0.25
                plane = math.sin(coord * math.pi * 2.0 / 4.0) * 0.14
                tone = 0.50 + plane + (foliation.at(x, y) - 0.5) * 0.30 + (sheen.at(x, y) - 0.5) * 0.22
                tone += rng.uniform(-0.03, 0.03)
                img.set(x, y, ramp_smooth(ramp, tone))
    elif rock == "marble":
        # Bright smooth limestone-derived body with delicate meandering pale-grey veins.
        wx = Field(rng, [(2, 2, 0.6), (4, 4, 0.4)])
        wy = Field(rng, [(2, 2, 0.6), (4, 4, 0.4)])
        cloud = Field(rng, [(4, 4, 0.55), (8, 8, 0.45)])
        for y in range(N):
            for x in range(N):
                ux = x + (wx.at(x, y) - 0.5) * 9.0
                uy = y + (wy.at(x, y) - 0.5) * 9.0
                # Diagonal ridge creates soft continuous veins that tile cleanly.
                phase = (ux + uy) * math.pi * 2.0 / 32.0
                vein = 1.0 - abs(math.sin(phase))
                vein_strength = smoothstep(clamp01((vein - 0.72) / 0.28))
                fine_vein = 1.0 - abs(math.sin((ux - uy * 0.5) * math.pi * 2.0 / 16.0))
                fine_strength = smoothstep(clamp01((fine_vein - 0.84) / 0.16)) * 0.45
                tone = 0.58 + (cloud.at(x, y) - 0.5) * 0.26 - vein_strength * 0.42 - fine_strength * 0.25
                tone += rng.uniform(-0.025, 0.025)
                img.set(x, y, ramp_smooth(ramp, tone))
    elif rock == "gneiss":
        # Wavy alternating light felsic and dark mafic metamorphic bands.
        warp = Field(rng, [(2, 2, 0.65), (4, 4, 0.35)])
        grain = Field(rng, [(8, 8, 0.5), (16, 16, 0.5)])
        for y in range(N):
            for x in range(N):
                wy = y + (warp.at(x, y) - 0.5) * 7.5 + math.sin(x * math.pi * 2.0 / 16.0) * 1.5
                band = math.sin(wy * math.pi * 2.0 / 8.0)
                # Broad contrasting light/dark bands characteristic of gneiss.
                tone = 0.50 + band * 0.30 + (grain.at(x, y) - 0.5) * 0.26 + rng.uniform(-0.04, 0.04)
                img.set(x, y, ramp_smooth(ramp, tone))
    elif rock == "granite":
        # Coarse crystalline igneous matrix with feldspar, pale quartz, and dark biotite flecks.
        base = Field(rng, [(4, 4, 0.4), (8, 8, 0.4), (16, 16, 0.2)])
        crystals = Field(rng, [(16, 16, 0.55), (32, 32, 0.45)])
        quartz = (*hexc("#DFD7CE"), 255)
        biotite = (*hexc("#524542"), 255)
        for y in range(N):
            for x in range(N):
                tone = 0.50 + (base.at(x, y) - 0.5) * 0.32 + (crystals.at(x, y) - 0.5) * 0.42
                img.set(x, y, ramp_smooth(ramp, tone + rng.uniform(-0.05, 0.05)))
        # Sprinkle coarse interlocking quartz and biotite crystals.
        for _ in range(44):
            cx, cy = rng.randrange(N), rng.randrange(N)
            is_quartz = rng.random() < 0.55
            c = quartz if is_quartz else biotite
            w = rng.randint(1, 2)
            h = rng.randint(1, 2)
            for dy in range(h):
                for dx in range(w):
                    # Upper-left crystal texel catches slightly more light.
                    k = 1.07 if (dx == 0 and dy == 0) else 0.94
                    img.set(cx + dx, cy + dy, mix(img.get(cx + dx, cy + dy), shade(c, k), 0.68))
    elif rock == "basalt":
        # Dense, fine-grained dark extrusive volcanic rock with subtle tight texture.
        macro = Field(rng, [(4, 4, 0.4), (8, 8, 0.4), (16, 16, 0.2)])
        micro = Field(rng, [(16, 16, 0.5), (32, 32, 0.5)])
        for y in range(N):
            for x in range(N):
                tone = 0.50 + (macro.at(x, y) - 0.5) * 0.28 + (micro.at(x, y) - 0.5) * 0.32
                tone += rng.uniform(-0.04, 0.04)
                img.set(x, y, ramp_smooth(ramp, tone))
        # A few tiny, shallow dark vesicles to suggest volcanic cooling without cracking.
        for _ in range(10):
            vx, vy = rng.randrange(N), rng.randrange(N)
            img.set(vx, vy, ramp.at(0.10))
            img.set(vx + 1, vy + 1, ramp.at(0.65))
    elif rock == "andesite":
        # Fine-grained cool-grey igneous matrix with sparse small phenocrysts.
        macro = Field(rng, [(4, 4, 0.45), (8, 8, 0.35), (16, 16, 0.20)])
        micro = Field(rng, [(16, 16, 0.6), (32, 32, 0.4)])
        for y in range(N):
            for x in range(N):
                tone = 0.50 + (macro.at(x, y) - 0.5) * 0.26 + (micro.at(x, y) - 0.5) * 0.28
                tone += rng.uniform(-0.035, 0.035)
                img.set(x, y, ramp_smooth(ramp, tone))
        for _ in range(26):
            px, py = rng.randrange(N), rng.randrange(N)
            light = rng.random() < 0.58
            img.set(px, py, ramp.at(0.86 if light else 0.18))
            if rng.random() < 0.45:
                img.set(px + 1, py, ramp.at(0.72 if light else 0.28))
    return img


def cobble_rock_image(rock, raw_img):
    """Draws 32x32 cobblestone for `rock` using wrapped Voronoi stones lit from the upper left."""
    rng = random.Random(seed_for(f"rock:{rock}:cobble"))
    ramp = ROCK_RAMPS[rock]
    # 4x3 jittered stone centers on a 32x32 torus yield 12 distinct rounded cobbles.
    cells = []
    for gy in range(3):
        for gx in range(4):
            cx = (gx + 0.5 + rng.uniform(-0.28, 0.28)) * (N / 4.0)
            cy = (gy + 0.5 + rng.uniform(-0.28, 0.28)) * (N / 3.0)
            bias = rng.uniform(-0.14, 0.14)
            cells.append((cx % N, cy % N, bias))

    mortar_color = shade(ramp.at(0.0), 0.68)
    img = Image()
    for y in range(N):
        for x in range(N):
            best_d = 1e9
            second_d = 1e9
            best_cell = None
            best_dx = 0.0
            best_dy = 0.0
            for cx, cy, bias in cells:
                dx = (x - cx + N * 0.5) % N - N * 0.5
                dy = (y - cy + N * 0.5) % N - N * 0.5
                d = math.hypot(dx, dy * 1.08)
                if d < best_d:
                    second_d = best_d
                    best_d = d
                    best_cell = (cx, cy, bias)
                    best_dx = dx
                    best_dy = dy
                elif d < second_d:
                    second_d = d

            edge = second_d - best_d
            if edge < 0.95:
                # Deep recessed joint between cobbles.
                img.set(x, y, mortar_color)
            else:
                # Upper-left directional dome lighting plus subtle raw rock grain.
                bevel = clamp01((edge - 0.95) / 2.2)
                ul = -(best_dx + best_dy) * 0.048
                rim = 0.12 * (1.0 - bevel) if (best_dx + best_dy) < 0 else -0.18 * (1.0 - bevel)
                tone = 0.52 + best_cell[2] + ul + rim + rng.uniform(-0.03, 0.03)
                base = ramp_smooth(ramp, tone)
                img.set(x, y, mix(base, raw_img.px[y][x], 0.28))
    return img


def bricks_rock_image(rock, raw_img):
    """Draws 32x32 regular running-bond stone bricks for `rock` with upper-left lit bevels."""
    rng = random.Random(seed_for(f"rock:{rock}:bricks"))
    ramp = ROCK_RAMPS[rock]
    mortar_color = shade(ramp.at(0.0), 0.72)
    img = Image()
    # 4 regular courses x 2 bricks per course (16x8 each) in clean running bond.
    for row in range(4):
        offset = 0 if row % 2 == 0 else 8
        for col in range(2):
            brick_bias = rng.uniform(-0.11, 0.11)
            for ly in range(8):
                py = row * 8 + ly
                for lx in range(16):
                    px = (col * 16 + lx + offset) % N
                    if lx == 0 or ly == 7:
                        # Clean, regular mortar joint.
                        img.set(px, py, mix(mortar_color, ramp.at(0.05), rng.uniform(0.0, 0.35)))
                    else:
                        if ly == 0 or lx == 1:
                            bevel = 0.20
                        elif ly == 6 or lx == 15:
                            bevel = -0.14
                        else:
                            bevel = 0.0
                        tone = 0.52 + brick_bias + bevel + rng.uniform(-0.03, 0.03)
                        img.set(px, py, mix(ramp_smooth(ramp, tone), raw_img.px[py][px], 0.34))
    return img


def gravel_rock_image(rock, raw_img):
    """Draws 32x32 fine-grained gravel for `rock` with smaller pebbles than cobblestone."""
    rng = random.Random(seed_for(f"rock:{rock}:gravel"))
    ramp = ROCK_RAMPS[rock]
    # 7x7 jittered pebble centers -> 49 small clasts (~4.5 px average diameter).
    cells = []
    step = N / 7.0
    for gy in range(7):
        for gx in range(7):
            cx = (gx + 0.5 + rng.uniform(-0.34, 0.34)) * step
            cy = (gy + 0.5 + rng.uniform(-0.34, 0.34)) * step
            bias = rng.uniform(-0.22, 0.22)
            cells.append((cx % N, cy % N, bias))

    crevice = shade(ramp.at(0.0), 0.70)
    img = Image()
    for y in range(N):
        for x in range(N):
            best_d = 1e9
            second_d = 1e9
            best_bias = 0.0
            best_dx = 0.0
            best_dy = 0.0
            for cx, cy, bias in cells:
                dx = (x - cx + N * 0.5) % N - N * 0.5
                dy = (y - cy + N * 0.5) % N - N * 0.5
                d = math.hypot(dx, dy)
                if d < best_d:
                    second_d = best_d
                    best_d = d
                    best_bias = bias
                    best_dx = dx
                    best_dy = dy
                elif d < second_d:
                    second_d = d
            edge = second_d - best_d
            if edge < 0.55:
                img.set(x, y, crevice)
            else:
                ul = -(best_dx + best_dy) * 0.11
                tone = 0.52 + best_bias + ul + rng.uniform(-0.05, 0.05)
                img.set(x, y, mix(ramp_smooth(ramp, tone), raw_img.px[y][x], 0.22))
    return img


def _stamp_blob(img, cx, cy, rx, ry, ramp, rng, tilt=0.0, accent=None, accent_prob=0.0, faceted=False):
    """Draws a single upper-left-lit mineral grain/cluster onto `img` without wrapping."""
    cos_t = math.cos(tilt)
    sin_t = math.sin(tilt)
    # Round the center once before applying integer offsets so half-integer centers
    # never skip odd rows/columns under round-half-to-even.
    icx = round(cx)
    icy = round(cy)
    bound = math.ceil(max(rx, ry)) + 1
    for dy in range(-bound, bound + 1):
        for dx in range(-bound, bound + 1):
            ux = dx * cos_t - dy * sin_t
            uy = dx * sin_t + dy * cos_t
            if faceted:
                # Diamond/octahedral L1 metric for crisp crystal facets.
                dist = abs(ux) / max(0.5, rx) + abs(uy) / max(0.5, ry)
            else:
                dist = math.hypot(ux / max(0.5, rx), uy / max(0.5, ry))
            if dist <= 1.0:
                if faceted:
                    # Distinct flat crystal facets lit from upper left.
                    if dx <= 0 and dy <= 0:
                        tone = 0.92
                    elif dx > 0 and dy <= 0:
                        tone = 0.64
                    elif dx <= 0 and dy > 0:
                        tone = 0.45
                    else:
                        tone = 0.18
                else:
                    ul = -(dx / max(1.0, rx) + dy / max(1.0, ry)) * 0.26
                    tone = 0.54 + ul + rng.uniform(-0.08, 0.08)
                color = ramp_smooth(ramp, tone)
                if accent is not None and rng.random() < accent_prob:
                    color = (*hexc(accent), 255)
                img.put(icx + dx, icy + dy, color)


def _stamp_blob_wrapped(
    img,
    cx,
    cy,
    rx,
    ry,
    ramp,
    rng,
    tilt=0.0,
    accent=None,
    accent_prob=0.0,
    faceted=False,
    jitter=None,
):
    """Draws an irregular, tile-wrapping mineral inclusion onto `img` lit from the upper left."""
    cos_t = math.cos(tilt)
    sin_t = math.sin(tilt)
    icx = round(cx)
    icy = round(cy)
    bound = math.ceil(max(rx, ry) * 1.45) + 1
    for dy in range(-bound, bound + 1):
        for dx in range(-bound, bound + 1):
            ux = dx * cos_t - dy * sin_t
            uy = dx * sin_t + dy * cos_t
            if faceted:
                dist = abs(ux) / max(0.5, rx) + abs(uy) / max(0.5, ry)
            else:
                dist = math.hypot(ux / max(0.5, rx), uy / max(0.5, ry))
            if jitter is not None:
                # Organic edge wobble prevents identical geometric stamp silhouettes.
                wobble = (jitter.at((icx + dx) % N, (icy + dy) % N) - 0.5) * 0.58
                dist += wobble
            if dist <= 1.0:
                if faceted:
                    if ux <= 0 and uy <= 0:
                        tone = 0.92
                    elif ux > 0 and uy <= 0:
                        tone = 0.64
                    elif ux <= 0 and uy > 0:
                        tone = 0.44
                    else:
                        tone = 0.16
                    tone += rng.uniform(-0.05, 0.05)
                else:
                    ul = -(dx / max(1.0, rx) + dy / max(1.0, ry)) * 0.28
                    edge_fade = -0.14 * smoothstep(clamp01((dist - 0.65) / 0.35))
                    tone = 0.54 + ul + edge_fade + rng.uniform(-0.08, 0.08)
                color = ramp_smooth(ramp, tone)
                if accent is not None and rng.random() < accent_prob:
                    color = (*hexc(accent), 255)
                img.set(icx + dx, icy + dy, color)


def _draw_vein_wrapped(
    img,
    x0,
    y0,
    angle,
    length,
    width,
    ramp,
    rng,
    field,
    accent=None,
    accent_prob=0.0,
    bend=0.35,
    banded=False,
):
    """Traces a sinuous, pinching-and-swelling mineral veinlet that wraps seamlessly across edges."""
    x, y = float(x0), float(y0)
    ang = float(angle)
    steps = max(2, int(length * 2.2))
    for k in range(steps + 1):
        t = k / steps
        # Pinch near the ends while letting mid-sections swell into small pockets.
        taper = math.sin(t * math.pi)
        n_w = field.at(x * 1.3 + 5.0, y * 1.3 + 11.0)
        cur_w = max(0.55, width * (0.45 + 0.75 * taper) * (0.7 + 0.6 * n_w))
        ix, iy = round(x), round(y)
        r_int = math.ceil(cur_w) + 1
        for dy in range(-r_int, r_int + 1):
            for dx in range(-r_int, r_int + 1):
                d = math.hypot(dx, dy)
                if d <= cur_w:
                    if banded:
                        # Concentric botryoidal tone bands along the vein's cross-section.
                        band = math.sin((d / max(0.6, cur_w)) * math.pi * 1.5 + t * 2.4)
                        tone = 0.54 + band * 0.30 - (dx + dy) * 0.09
                    else:
                        ul = -(dx + dy) * (0.20 / max(1.0, cur_w))
                        tone = 0.56 + ul + (field.at(ix + dx, iy + dy) - 0.5) * 0.34
                    tone += rng.uniform(-0.06, 0.06)
                    col = ramp_smooth(ramp, tone)
                    if accent is not None and rng.random() < accent_prob:
                        col = (*hexc(accent), 255)
                    img.set(ix + dx, iy + dy, col)
        # Smoothly steer heading using tileable noise so veins meander organically.
        ang += (field.at(x, y) - 0.5) * bend
        x += math.cos(ang) * 0.5
        y += math.sin(ang) * 0.5


def _draw_band_inclusions(
    img,
    ramp,
    rng,
    warp,
    detail,
    freq_x,
    freq_y,
    threshold,
    accent=None,
    accent_prob=0.0,
    banded=False,
    blocky=False,
):
    """Fills tile-wrapping organic mineral seams/pockets from warped periodic noise fields."""
    mask = [[0.0] * N for _ in range(N)]
    for y in range(N):
        for x in range(N):
            wx = x + (warp.at(x, y) - 0.5) * 7.5
            wy = y + (warp.at(x + 13, y + 7) - 0.5) * 7.5
            wave = 0.5 + 0.5 * math.sin((wx * freq_x + wy * freq_y) * math.tau / N)
            val = wave * 0.58 + detail.at(wx, wy) * 0.42
            if val >= threshold:
                mask[y][x] = (val - threshold) / max(0.05, 1.0 - threshold)

    for y in range(N):
        for x in range(N):
            m = mask[y][x]
            if m <= 0.0:
                continue
            # Finite-difference upper-left relief shading across the inclusion surface.
            grad = (mask[(y - 1) % N][(x - 1) % N] - mask[(y + 1) % N][(x + 1) % N]) * 0.55
            if banded:
                tone = 0.30 + 0.62 * (0.5 + 0.5 * math.sin(m * math.pi * 2.2)) + grad * 0.45
            elif blocky:
                is_top = mask[(y - 1) % N][x] <= 0.0
                is_bot = mask[(y + 1) % N][x] <= 0.0
                tone = 0.84 if is_top else 0.16 if is_bot else 0.48 + grad * 0.4
            else:
                tone = 0.38 + m * 0.44 + grad + rng.uniform(-0.06, 0.06)
            col = ramp_smooth(ramp, tone)
            if accent is not None and rng.random() < accent_prob:
                col = (*hexc(accent), 255)
            img.set(x, y, col)


def _apply_contact_rim(img, rim_alpha):
    """Adds a tile-wrapping translucent dark contact shadow around opaque mineral pixels."""
    if rim_alpha <= 0:
        return
    src = img.copy()
    rim = (18, 16, 15, rim_alpha)
    soft_rim = (18, 16, 15, round(rim_alpha * 0.55))
    for y in range(N):
        for x in range(N):
            if src.px[y][x][3] != 0:
                continue
            # Wrap neighbor lookups modulo N so shadows continue seamlessly across tile borders.
            has_ul = (
                src.px[y][(x - 1) % N][3] == 255
                or src.px[(y - 1) % N][x][3] == 255
            )
            has_lr = (
                src.px[y][(x + 1) % N][3] == 255
                or src.px[(y + 1) % N][x][3] == 255
            )
            if has_ul:
                img.px[y][x] = rim
            elif has_lr:
                img.px[y][x] = soft_rim


def ore_overlay_image(mineral):
    """Draws the 32x32 tile-wrapping transparent mineral overlay shared across all legal hosts."""
    rng = random.Random(seed_for(f"mineral:{mineral}:overlay:v2"))
    ramp, motif, accent, rim_alpha = MINERAL_SPECS[mineral]
    img = Image()
    warp = Field(rng, [(2, 2, 0.55), (4, 4, 0.45)])
    detail = Field(rng, [(4, 4, 0.45), (8, 8, 0.35), (16, 16, 0.20)])

    if motif == "dendritic":
        # Native copper: irregular edge-crossing branching veinlets with verdigris accents.
        veins = ((1, 6, 0.35, 14, 1.5), (17, 2, 1.25, 13, 1.4), (26, 20, -0.55, 13, 1.5))
        for x0, y0, ang, length, width in veins:
            _draw_vein_wrapped(
                img, x0, y0, ang, length, width, ramp, rng, detail,
                accent=accent, accent_prob=0.10, bend=0.55,
            )
            # Offshoot dendritic tendril from the main branch.
            _draw_vein_wrapped(
                img, x0 + math.cos(ang) * 4, y0 + math.sin(ang) * 4,
                ang + rng.choice((-0.9, 0.9)), length * 0.5, 0.95,
                ramp, rng, detail, accent=accent, accent_prob=0.16, bend=0.65,
            )
        for _ in range(5):
            _stamp_blob_wrapped(
                img, rng.uniform(0, N), rng.uniform(0, N),
                rng.uniform(1.1, 2.0), rng.uniform(0.9, 1.7),
                ramp, rng, tilt=rng.uniform(0, math.pi),
                accent=accent, accent_prob=0.14, jitter=detail,
            )
    elif motif == "arcs":
        # Malachite: organic undulating banded green pockets & curved veinlets crossing edges.
        _draw_band_inclusions(img, ramp, rng, warp, detail, 1.0, 2.0, 0.81, banded=True)
        curves = ((1, 9, -0.35, 11, 1.45), (16, 20, 0.72, 10, 1.35), (27, 4, 1.15, 9, 1.2))
        for x0, y0, ang, length, width in curves:
            _draw_vein_wrapped(
                img, x0, y0, ang, length, width, ramp, rng, detail, bend=0.85, banded=True,
            )
        for px, py in ((6, 26), (24, 15), (12, 3)):
            _stamp_blob_wrapped(
                img, px, py, rng.uniform(1.5, 2.5), rng.uniform(1.1, 1.9),
                ramp, rng, tilt=rng.uniform(0, math.pi), jitter=detail,
            )
    elif motif == "grains":
        # Cassiterite: irregular dark-brown granular clusters & disseminated pockets crossing edges.
        clusters = ((2, 7, 3), (15, 3, 4), (27, 13, 3), (10, 21, 4), (23, 28, 3))
        for cx, cy, count in clusters:
            for _ in range(count):
                gx = cx + rng.uniform(-3.8, 3.8)
                gy = cy + rng.uniform(-3.8, 3.8)
                _stamp_blob_wrapped(
                    img, gx, gy, rng.uniform(1.2, 2.4), rng.uniform(1.0, 2.1),
                    ramp, rng, tilt=rng.uniform(0, math.pi), jitter=detail,
                )
                if rng.random() < 0.55:
                    img.set(round(gx) - 1, round(gy) - 1, (*hexc(accent), 255))
    elif motif == "needles":
        # Bismuthinite: irregular radiating lead-silver acicular splinters crossing tile edges.
        hubs = ((3, 9), (19, 4), (29, 17), (12, 24), (24, 30))
        for hx, hy in hubs:
            for _ in range(rng.randint(2, 4)):
                ang = rng.uniform(0, math.tau)
                length = rng.uniform(3.5, 7.0)
                _draw_vein_wrapped(
                    img, hx, hy, ang, length, 0.85, ramp, rng, detail,
                    accent=accent, accent_prob=0.18, bend=0.18,
                )
    elif motif == "angular":
        # Sphalerite: jagged amber-brown resinous breccia pockets & cleavage chunks crossing edges.
        pockets = ((1, 8, 3.2, 2.1), (14, 4, 2.8, 2.5), (27, 14, 3.1, 2.2),
                   (9, 20, 3.4, 2.4), (22, 27, 2.9, 2.3), (30, 30, 2.2, 1.8))
        for px, py, rx, ry in pockets:
            _stamp_blob_wrapped(
                img, px, py, rx, ry, ramp, rng,
                tilt=rng.uniform(-0.8, 0.8), faceted=True, jitter=detail,
            )
            # Small adjacent splinter for natural brecciated feel.
            _stamp_blob_wrapped(
                img, px + rng.uniform(-3.2, 3.2), py + rng.uniform(-2.8, 2.8),
                rng.uniform(1.2, 1.9), rng.uniform(1.0, 1.6),
                ramp, rng, tilt=rng.uniform(-0.8, 0.8), faceted=True,
            )
    elif motif == "flecks":
        # Native gold: delicate jagged gold micro-veinlets & varied bright metallic flecks.
        _draw_vein_wrapped(img, 1, 9, 0.35, 9, 0.72, ramp, rng, detail, bend=0.95)
        _draw_vein_wrapped(img, 22, 23, -0.55, 8, 0.70, ramp, rng, detail, bend=0.95)
        pts = ((6, 4), (16, 7), (29, 5), (11, 15), (25, 14), (3, 23), (15, 28), (28, 29), (20, 18))
        for px, py in pts:
            rx = rng.uniform(1.0, 2.1)
            ry = rng.uniform(0.9, 1.8)
            _stamp_blob_wrapped(
                img, px, py, rx, ry, ramp, rng, tilt=rng.uniform(0, math.pi), jitter=detail,
            )
            img.set(round(px) - 1, round(py) - 1, ramp.at(1.0))
    elif motif == "threads":
        # Native silver: fine branching cool moon-silver dendritic wires crossing tile edges.
        starts = ((0, 7, 0.25, 14), (14, 1, 1.10, 13), (24, 17, -0.35, 14), (8, 26, -0.15, 11))
        for x0, y0, ang, length in starts:
            _draw_vein_wrapped(img, x0, y0, ang, length, 0.85, ramp, rng, detail, bend=0.58)
            _draw_vein_wrapped(
                img, x0 + math.cos(ang) * 5, y0 + math.sin(ang) * 5,
                ang + rng.choice((-1.0, 1.0)), length * 0.45, 0.70, ramp, rng, detail, bend=0.65,
            )
    elif motif == "plates":
        # Hematite: rust-crimson kidney-shaped specular iron bands & irregular pockets crossing edges.
        _draw_band_inclusions(img, ramp, rng, warp, detail, 0.0, 2.0, 0.77)
        _draw_vein_wrapped(img, 3, 14, 0.18, 14, 1.7, ramp, rng, detail, bend=0.45)
        for px, py in ((22, 6), (10, 26), (29, 23)):
            _stamp_blob_wrapped(
                img, px, py, rng.uniform(2.0, 3.2), rng.uniform(1.4, 2.3),
                ramp, rng, tilt=rng.uniform(-0.5, 0.5), jitter=detail,
            )
            img.set(px - 1, py - 1, ramp.at(0.95))
    elif motif == "octahedra":
        # Magnetite: gunmetal-blue crystalline clusters & sharp metallic glints crossing edges.
        clusters = ((2, 6), (15, 9), (28, 5), (8, 18), (21, 19), (30, 28), (13, 30))
        for cx, cy in clusters:
            _stamp_blob_wrapped(
                img, cx, cy, rng.uniform(1.9, 2.9), rng.uniform(1.8, 2.7),
                ramp, rng, tilt=rng.uniform(-0.4, 0.4), faceted=True, jitter=detail,
            )
            img.set(cx - 1, cy - 1, ramp.at(1.0))
            _stamp_blob_wrapped(
                img, cx + rng.uniform(-2.6, 2.6), cy + rng.uniform(-2.6, 2.6),
                1.4, 1.3, ramp, rng, faceted=True,
            )
    elif motif == "nodules":
        # Limonite: earthy ochre-yellow irregular bog-iron concretions & streaky pockets.
        _draw_band_inclusions(img, ramp, rng, warp, detail, 1.0, 1.0, 0.78)
        for px, py in ((5, 6), (19, 11), (29, 19), (11, 24), (24, 30)):
            _stamp_blob_wrapped(
                img, px, py, rng.uniform(2.0, 3.4), rng.uniform(1.6, 2.7),
                ramp, rng, tilt=rng.uniform(-0.5, 0.5), jitter=detail,
            )
    elif motif == "lenses":
        # Lignite: undulating horizontal matte dark-brown woody coal stringers crossing left-right edges.
        _draw_band_inclusions(img, ramp, rng, warp, detail, 0.0, 2.0, 0.74)
        _draw_vein_wrapped(img, 0, 8, 0.06, 18, 1.5, ramp, rng, detail, bend=0.22)
        _draw_vein_wrapped(img, 14, 24, -0.08, 16, 1.4, ramp, rng, detail, bend=0.22)
    elif motif == "seams":
        # Bituminous coal: thick irregular fractured jet-black coal seams crossing left-right edges.
        _draw_band_inclusions(img, ramp, rng, warp, detail, 0.0, 2.0, 0.71, blocky=True)
        for px, py in ((6, 14), (22, 16), (30, 5)):
            _stamp_blob_wrapped(
                img, px, py, rng.uniform(2.6, 4.0), rng.uniform(1.3, 2.0),
                ramp, rng, tilt=rng.uniform(-0.15, 0.15), jitter=detail,
            )
    elif motif == "flakes":
        # Graphite: diagonal foliated silvery-charcoal sheared streaks crossing all edges.
        _draw_band_inclusions(img, ramp, rng, warp, detail, 1.0, 2.0, 0.77)
        for x0, y0 in ((1, 6), (15, 3), (26, 14), (9, 21), (22, 27)):
            _draw_vein_wrapped(img, x0, y0, 0.45, rng.uniform(7, 12), 1.05, ramp, rng, detail, bend=0.20)
    elif motif == "crusts":
        # Sulfur: irregular vivid lemon-yellow fumarole crystal crusts & fissure clusters.
        clusters = ((2, 8), (15, 5), (28, 12), (9, 20), (22, 23), (30, 30))
        for cx, cy in clusters:
            for _ in range(rng.randint(2, 3)):
                ox = cx + rng.uniform(-3.0, 3.0)
                oy = cy + rng.uniform(-2.6, 2.6)
                _stamp_blob_wrapped(
                    img, ox, oy, rng.uniform(1.3, 2.5), rng.uniform(1.1, 2.1),
                    ramp, rng, tilt=rng.uniform(0, math.pi), faceted=rng.random() < 0.45,
                    jitter=detail,
                )
            img.set(cx - 1, cy - 1, ramp.at(1.0))
    elif motif == "prisms":
        # Cinnabar: vivid vermilion fractured veinlets & angular crystal pockets crossing edges.
        _draw_vein_wrapped(img, 1, 12, -0.35, 14, 1.25, ramp, rng, detail, bend=0.42)
        _draw_vein_wrapped(img, 18, 25, 0.48, 13, 1.30, ramp, rng, detail, bend=0.42)
        for px, py in ((10, 5), (25, 8), (6, 23), (29, 19), (16, 15)):
            _stamp_blob_wrapped(
                img, px, py, rng.uniform(1.9, 3.0), rng.uniform(1.2, 2.0),
                ramp, rng, tilt=rng.uniform(-0.8, 0.8), faceted=True, jitter=detail,
            )
    elif motif == "tufts":
        # Saltpeter: feathery powdery cream-white efflorescent crusts & blooms crossing edges.
        for cx, cy in ((2, 7), (16, 4), (29, 13), (10, 18), (23, 22), (5, 29), (28, 29)):
            _stamp_blob_wrapped(
                img, cx, cy, rng.uniform(1.8, 3.0), rng.uniform(1.3, 2.2),
                ramp, rng, tilt=rng.uniform(-0.4, 0.4), jitter=detail,
            )
            for _ in range(5):
                ox = rng.uniform(-3.2, 3.2)
                oy = rng.uniform(-2.4, 2.4)
                tone = 0.78 - (ox + oy) * 0.05 + rng.uniform(-0.10, 0.10)
                img.set(round(cx + ox), round(cy + oy), ramp_smooth(ramp, tone))
    elif motif == "evaporite":
        # Sylvite: warm salmon-pink evaporite bands and crystalline lenses crossing edges.
        _draw_band_inclusions(img, ramp, rng, warp, detail, 0.0, 2.0, 0.76)
        for px, py in ((7, 6), (22, 11), (13, 20), (28, 26)):
            _stamp_blob_wrapped(
                img, px, py, rng.uniform(2.0, 3.2), rng.uniform(1.5, 2.4),
                ramp, rng, tilt=rng.uniform(-0.4, 0.4), faceted=True, jitter=detail,
            )
    elif motif == "borax_prisms":
        # Borax: cool ice-aqua-white interlocking prismatic crusts crossing tile edges.
        clusters = ((2, 6), (16, 4), (27, 13), (10, 19), (23, 27), (31, 29))
        for cx, cy in clusters:
            for _ in range(rng.randint(2, 3)):
                w = rng.randint(3, 5)
                h = rng.randint(2, 3)
                ox = round(cx + rng.uniform(-2.2, 2.2))
                oy = round(cy + rng.uniform(-2.0, 2.0))
                for dy in range(h):
                    for dx in range(w):
                        tone = 0.94 if dy == 0 else 0.58 if dx < w - 1 else 0.24
                        img.set(ox + dx, oy + dy, ramp_smooth(ramp, tone + rng.uniform(-0.04, 0.04)))
    elif motif == "cubes":
        # Halite: interlocking pale rose-white cubic salt pockets crossing tile edges.
        clusters = ((1, 5), (15, 8), (28, 12), (8, 19), (21, 25), (30, 29))
        for cx, cy in clusters:
            for _ in range(rng.randint(2, 3)):
                side = rng.randint(3, 5)
                ox = round(cx + rng.uniform(-2.5, 2.5))
                oy = round(cy + rng.uniform(-2.5, 2.5))
                for dy in range(side):
                    for dx in range(side):
                        if dx == 0 or dy == 0:
                            tone = 0.95
                        elif dx == side - 1 or dy == side - 1:
                            tone = 0.22
                        else:
                            tone = 0.64 + rng.uniform(-0.05, 0.05)
                        img.set(ox + dx, oy + dy, ramp_smooth(ramp, tone))
    elif motif == "lapis":
        # Lapis lazuli: deep ultramarine irregular metamorphic pockets & veins with gold pyrite flecks.
        _draw_band_inclusions(
            img, ramp, rng, warp, detail, 1.0, 2.0, 0.80, accent=accent, accent_prob=0.11,
        )
        _draw_vein_wrapped(
            img, 1, 14, -0.25, 12, 1.45, ramp, rng, detail,
            accent=accent, accent_prob=0.12, bend=0.65,
        )
        for px, py in ((19, 5), (28, 21), (8, 27), (14, 15)):
            _stamp_blob_wrapped(
                img, px, py, rng.uniform(1.8, 2.9), rng.uniform(1.4, 2.3),
                ramp, rng, tilt=rng.uniform(-0.6, 0.6),
                accent=accent, accent_prob=0.16, jitter=detail,
            )
    elif motif == "gem_octa":
        # Diamond: sparse, varied sharp-faceted ice-cyan/white octahedral crystals crossing edges.
        gems = ((2, 8, 2.8, 0.2), (14, 5, 2.1, -0.3), (26, 13, 3.3, 0.1),
                (9, 21, 2.5, 0.4), (22, 26, 2.9, -0.2), (31, 30, 1.9, 0.0))
        for gx, gy, rad, tilt in gems:
            _stamp_blob_wrapped(img, gx, gy, rad, rad, ramp, rng, tilt=tilt, faceted=True)
            img.set(round(gx) - 1, round(gy) - 1, (255, 255, 255, 255))
    elif motif == "gem_prism":
        # Emerald: sparse, varied sharp-faceted vivid-green hexagonal prisms crossing edges.
        gems = ((3, 7, 2.1, 3.3, -0.2), (16, 4, 1.8, 2.6, 0.3), (28, 14, 2.5, 3.6, -0.1),
                (10, 20, 2.2, 3.1, 0.25), (23, 27, 2.0, 2.9, -0.3), (31, 29, 1.7, 2.3, 0.15))
        for gx, gy, rx, ry, tilt in gems:
            _stamp_blob_wrapped(img, gx, gy, rx, ry, ramp, rng, tilt=tilt, faceted=True)
            img.set(round(gx) - 1, round(gy) - 1, ramp.at(1.0))

    _apply_contact_rim(img, rim_alpha)
    return img


def raw_ore_icon(mineral):
    """Draws the 32x32 inventory icon for `raw_{mineral}` with a chunky ore-lump silhouette."""
    rng = random.Random(seed_for(f"item:raw_{mineral}"))
    ramp, motif, accent, _ = MINERAL_SPECS[mineral]
    img = Image()

    # Use a distinct silhouette family for gems vs crystals vs rocky raw ore chunks.
    is_gem = motif in ("gem_octa", "gem_prism")
    is_cubic = motif in ("cubes", "borax_prisms")
    outline_col = shade(ramp.at(0.0), 0.52)

    if is_gem:
        # Faceted crystal cluster rising from a compact stone base.
        crystals = ((16, 14, 6.2, 9.2, 0.0), (10, 17, 4.0, 6.5, -0.35), (22, 18, 3.8, 6.0, 0.35))
        for cx, cy, rx, ry, tilt in crystals:
            _stamp_blob(img, cx, cy, rx, ry, ramp, rng, tilt=tilt, faceted=True)
        # Bright specular highlight on central gem facet.
        for dx, dy in ((-2, -4), (-1, -4), (-2, -3), (-1, -3)):
            img.put(16 + dx, 14 + dy, ramp.at(1.0))
    elif is_cubic:
        # Interlocking cubic/prismatic evaporite salt cluster.
        boxes = ((7, 11, 10, 10), (14, 8, 10, 10), (11, 15, 11, 9))
        for x0, y0, w, h in boxes:
            for dy in range(h):
                for dx in range(w):
                    if dx == 0 or dy == 0:
                        tone = 0.94
                    elif dx == w - 1 or dy == h - 1:
                        tone = 0.20
                    else:
                        tone = 0.62 - (dx + dy) * 0.015 + rng.uniform(-0.04, 0.04)
                    img.put(x0 + dx, y0 + dy, ramp_smooth(ramp, tone))
    else:
        # Chunky irregular raw mineral ore mass (~20x19 centered at 16,16) with per-mineral
        # angular variation so adjacent raw ores do not share an identical silhouette.
        f = Field(rng, [(4, 4, 0.55), (8, 8, 0.45)])
        ang0 = rng.uniform(0.0, math.tau)
        lobes = [
            (15.5 + rng.uniform(-0.8, 0.8), 15.5 + rng.uniform(-0.8, 0.8), 7.8, 7.2),
        ]
        for k in range(4):
            a = ang0 + k * (math.tau / 4.0) + rng.uniform(-0.35, 0.35)
            dist = rng.uniform(3.2, 5.2)
            lobes.append((
                15.5 + math.cos(a) * dist,
                15.5 + math.sin(a) * dist,
                rng.uniform(3.8, 5.4),
                rng.uniform(3.4, 5.0),
            ))
        for y in range(4, 28):
            for x in range(4, 28):
                inside = False
                min_d = 9.0
                for lx, ly, rx, ry in lobes:
                    # Slight L1/L2 blend yields crisp faceted mineral chunks rather than soft ovals.
                    nx = abs(x - lx) / rx
                    ny = abs(y - ly) / ry
                    d = 0.72 * math.hypot(nx, ny) + 0.28 * (nx + ny)
                    min_d = min(min_d, d)
                    if d <= 1.0:
                        inside = True
                if not inside:
                    continue
                # Upper-left directional lighting + faceted rock bump noise.
                u, v = (x - 16.0) / 10.0, (y - 16.0) / 10.0
                ul = -(u + v) * 0.36
                edge_shade = -0.24 * smoothstep(clamp01((min_d - 0.70) / 0.30))
                n = (f.at(x, y) - 0.5) * 0.52
                if motif == "arcs":
                    # Concentric malachite banding across the chunk.
                    band = math.sin(math.hypot(x - 12, y - 13) * 1.15) * 0.22
                    n += band
                tone = 0.54 + ul + edge_shade + n + rng.uniform(-0.04, 0.04)
                color = ramp_smooth(ramp, tone)
                if accent is not None and f.at(x + 7, y + 3) > 0.75:
                    color = (*hexc(accent), 255)
                img.put(x, y, color)

    img.outline(outline_col)
    return img


def nugget_icon(metal):
    """Draws the 32x32 inventory icon for `{metal}_nugget`.

    Guarantees that the center sampling region `[12, 20) x [12, 20)` is 100% opaque and
    richly textured so `template_nugget.json` can sample UV `[6, 10] x [6, 10]` safely.
    """
    rng = random.Random(seed_for(f"item:{metal}_nugget"))
    ramp, motif, accent, _ = MINERAL_SPECS[metal]
    f = Field(rng, [(8, 8, 0.55), (16, 16, 0.45)])
    img = Image()

    # Main compact nugget comfortably covers [12, 20)^2 with an angular, rocky silhouette,
    # accompanied by one clearly detached small fragment to distinguish nuggets from raw ores.
    for y in range(9, 24):
        for x in range(9, 24):
            in_core = 12 <= x < 20 and 12 <= y < 20
            dx = (x - 15.5) / 5.7
            dy = (y - 15.5) / 5.2
            wobble = (f.at(x, y) - 0.5) * 0.36
            d = 0.75 * math.hypot(dx, dy) + 0.25 * (abs(dx) + abs(dy)) + wobble
            if in_core or d <= 1.0:
                # Stronger vertical top-to-bottom lighting across [12, 20)^2 so ground nugget
                # models sample lighter mineral texels on top faces and darker ones on sides.
                ul = -(dx * 0.24 + dy * 0.52)
                n = (f.at(x * 1.4, y * 1.4) - 0.5) * 0.36
                if motif == "arcs":
                    n += math.sin(math.hypot(x - 13, y - 13) * 1.3) * 0.20
                tone = 0.56 + ul + n + rng.uniform(-0.04, 0.04)
                color = ramp_smooth(ramp, tone)
                if accent is not None and f.at(x + 5, y + 9) > 0.78:
                    color = (*hexc(accent), 255)
                img.put(x, y, color)

    # One detached small metallic crumb in the lower-right corner for clear nugget identity.
    _stamp_blob(img, 24, 23, 2.0, 1.7, ramp, rng)

    img.outline(shade(ramp.at(0.0), 0.52))

    # Defensive verification of the §2.3 `[12, 20)^2` opaque sampling contract.
    for y in range(12, 20):
        for x in range(12, 20):
            assert img.px[y][x][3] == 255, f"{metal}_nugget has transparent texel at ({x}, {y})"
    return img


def pebble_icon(rock, raw_img):
    """Draws the 32x32 inventory icon for `{rock}_pebble` as a smooth, flat oval stone."""
    rng = random.Random(seed_for(f"item:{rock}_pebble"))
    ramp = ROCK_RAMPS[rock]
    img = Image()

    # Smooth horizontal flat pebble silhouette (~20x13 px) distinct from ore chunks and nuggets.
    for y in range(8, 25):
        for x in range(5, 27):
            dx = (x - 15.5) / 9.4
            dy = (y - 16.5) / 5.8
            # Slight organic asymmetry so it feels like a natural water-worn stone.
            asym = 0.08 * math.sin(dx * 2.2 + 0.6)
            d = math.hypot(dx, dy + asym)
            if d <= 1.0:
                ul = -(dx * 0.45 + dy * 0.75) * 0.36
                rim = -0.24 * smoothstep(clamp01((d - 0.72) / 0.28))
                tone = 0.54 + ul + rim + rng.uniform(-0.03, 0.03)
                base = ramp_smooth(ramp, tone)
                # Blend in the rock's own raw fabric so limestone/marble/granite read instantly.
                img.put(x, y, mix(base, raw_img.px[y][x], 0.40))

    img.outline(shade(ramp.at(0.0), 0.55))
    return img


def _write_json(path, payload):
    """Writes deterministic pretty-printed JSON with trailing newline."""
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as out:
        json.dump(payload, out, indent=2)
        out.write("\n")


def _template_nugget_model():
    """Returns the block model JSON for `template_nugget` (3 axis-aligned lumps, UV in [6,10]^2)."""
    def box_faces(uv_top, uv_lit_side, uv_dark_side, top_rot=None):
        """Maps lighter top UVs and darker side/bottom UVs onto the six `#sample` lump faces."""
        up_face = {"uv": uv_top, "texture": "#sample"}
        if top_rot is not None:
            up_face["rotation"] = top_rot
        return {
            "down": {"uv": uv_dark_side, "texture": "#sample", "cullface": "down"},
            "up": up_face,
            "north": {"uv": uv_lit_side, "texture": "#sample"},
            "west": {"uv": uv_lit_side, "texture": "#sample"},
            "south": {"uv": uv_dark_side, "texture": "#sample"},
            "east": {"uv": uv_dark_side, "texture": "#sample"},
        }

    # Three varied, staggered, axis-aligned rock lumps within X/Z [3, 13], Y [0, 3]:
    # 3x2x2 main lump (X-elongated), 2x1.5x2.5 medium lump (Z-elongated), 2x1x1.5 small lump.
    # Axis-aligned elements keep ray-picks and selection outlines flush with every lump.
    # Top faces sample the brighter upper band of [12, 20)^2 (UV v in [6, 8]);
    # side faces sample the mid/darker lower bands (UV v in [7.2, 10]).
    return {
        "parent": "horizon:block/block",
        "ambientocclusion": False,
        "elements": [
            {
                "from": [4.0, 0, 4.5],
                "to": [7.0, 2.0, 6.5],
                "faces": box_faces(
                    [6.0, 6.0, 9.0, 8.0],
                    [6.5, 7.2, 9.5, 9.2],
                    [7.0, 8.0, 10.0, 10.0],
                ),
            },
            {
                "from": [9.0, 0, 7.5],
                "to": [11.0, 1.5, 10.0],
                "faces": box_faces(
                    [6.5, 6.0, 9.0, 8.0],
                    [6.5, 7.5, 9.0, 9.0],
                    [7.5, 8.5, 10.0, 10.0],
                    top_rot=90,
                ),
            },
            {
                "from": [4.5, 0, 9.5],
                "to": [6.5, 1.0, 11.0],
                "faces": box_faces(
                    [6.5, 6.2, 8.5, 7.7],
                    [7.0, 8.0, 9.0, 9.0],
                    [7.5, 9.0, 9.5, 10.0],
                    top_rot=180,
                ),
            },
        ],
    }


def _template_loose_rock_model():
    """Returns the block model JSON for `template_loose_rock` (1 small off-centre flat pebble)."""
    # Compact 5x1.4x4 axis-aligned footprint off-centre inside X/Z [3, 13], Y [0, 2],
    # with a 90-degree rotated top UV so its rock grain crosses the ground bedrock below.
    return {
        "parent": "horizon:block/block",
        "ambientocclusion": False,
        "elements": [
            {
                "from": [6.0, 0, 5.5],
                "to": [11.0, 1.4, 9.5],
                "faces": {
                    "down": {"uv": [5, 6, 10, 10], "texture": "#sample", "cullface": "down"},
                    "up": {"uv": [5, 6, 10, 10], "rotation": 90, "texture": "#sample"},
                    "north": {"uv": [5, 13, 10, 14.5], "texture": "#sample"},
                    "south": {"uv": [5, 14, 10, 15.5], "texture": "#sample"},
                    "west": {"uv": [6, 13.5, 10, 15], "texture": "#sample"},
                    "east": {"uv": [6, 14.5, 10, 16], "texture": "#sample"},
                },
            }
        ],
    }


def build_all():
    """Builds all geology textures in memory and returns `(stones, overlays, items)` dicts."""
    stones = {}
    items = {}
    for rock, _ in ROCKS:
        raw = raw_rock_image(rock)
        stones[f"{rock}_raw"] = raw
        stones[f"{rock}_cobble"] = cobble_rock_image(rock, raw)
        stones[f"{rock}_bricks"] = bricks_rock_image(rock, raw)
        stones[f"{rock}_gravel"] = gravel_rock_image(rock, raw)
        items[f"{rock}_pebble"] = pebble_icon(rock, raw)

    overlays = {}
    for mineral, _ in MINERALS:
        overlays[mineral] = ore_overlay_image(mineral)
        items[f"raw_{mineral}"] = raw_ore_icon(mineral)
    for metal in METALS:
        items[f"{metal}_nugget"] = nugget_icon(metal)

    return stones, overlays, items


def write(pack):
    """Writes all §2 geology textures, composite descriptors, and block/item models into `pack`."""
    tex_block = os.path.join(pack, "textures", "block")
    tex_overlay = os.path.join(pack, "textures", "ore_overlay")
    tex_item = os.path.join(pack, "textures", "item")
    mod_block = os.path.join(pack, "models", "block")
    mod_item = os.path.join(pack, "models", "item")

    for directory in (tex_block, tex_overlay, tex_item, mod_block, mod_item):
        os.makedirs(directory, exist_ok=True)

    stones, overlays, items = build_all()

    # 36 stone PNGs + 36 stone block models.
    for name, img in stones.items():
        img.write(os.path.join(tex_block, f"{name}.png"))
        _write_json(
            os.path.join(mod_block, f"{name}.json"),
            {
                "parent": "horizon:block/cube_all",
                "textures": {"all": f"horizon:block/{name}"},
            },
        )

    # 22 mineral overlay PNGs.
    for mineral, img in overlays.items():
        img.write(os.path.join(tex_overlay, f"{mineral}.png"))

    # 51 legal ore composite descriptors + 51 ore block models (no ore PNGs).
    composites = 0
    for mineral, hosts in MINERALS:
        for rock in hosts:
            combo = f"ore_{mineral}_{rock}"
            _write_json(
                os.path.join(tex_block, f"{combo}.json"),
                {
                    "layers": [
                        {"texture": f"horizon:block/{rock}_raw"},
                        {"texture": f"horizon:ore_overlay/{mineral}"},
                    ]
                },
            )
            _write_json(
                os.path.join(mod_block, f"{combo}.json"),
                {
                    "parent": "horizon:block/cube_all",
                    "textures": {"all": f"horizon:block/{combo}"},
                },
            )
            composites += 1

    # 2 ground templates + 10 ground nugget child models + 9 loose rock child models.
    _write_json(os.path.join(mod_block, "template_nugget.json"), _template_nugget_model())
    _write_json(os.path.join(mod_block, "template_loose_rock.json"), _template_loose_rock_model())
    for metal in METALS:
        _write_json(
            os.path.join(mod_block, f"ground_{metal}_nugget.json"),
            {
                "parent": "horizon:block/template_nugget",
                "textures": {
                    "sample": f"horizon:item/{metal}_nugget",
                    "particle": f"horizon:item/{metal}_nugget",
                },
            },
        )
    for rock, _ in ROCKS:
        _write_json(
            os.path.join(mod_block, f"loose_{rock}.json"),
            {
                "parent": "horizon:block/template_loose_rock",
                "textures": {
                    "sample": f"horizon:block/{rock}_raw",
                    "particle": f"horizon:block/{rock}_raw",
                },
            },
        )

    # 41 item PNGs + 41 item models.
    for name, img in items.items():
        img.write(os.path.join(tex_item, f"{name}.png"))
        _write_json(
            os.path.join(mod_item, f"{name}.json"),
            {
                "parent": "horizon:item/generated",
                "textures": {"layer0": f"horizon:item/{name}"},
            },
        )

    print(
        f"wrote geology art: {len(stones)} stones, {len(overlays)} overlays, "
        f"{composites} composites, {len(items)} items"
    )


def _blit_scaled(dst, src, x0, y0, scale=2, bg=None):
    """Blits `src` onto `dst` at `(x0, y0)` scaled by `scale`, compositing over `bg` if given."""
    for y in range(src.h):
        for x in range(src.w):
            px = src.px[y][x]
            if bg is not None:
                px = blend_over(bg, px)
            for sy in range(scale):
                for sx in range(scale):
                    dst.put(x0 + x * scale + sx, y0 + y * scale + sy, px)


def _fill_rect(dst, x0, y0, w, h, color):
    """Fills an axis-aligned rectangle on `dst` with `color`."""
    for y in range(y0, y0 + h):
        for x in range(x0, x0 + w):
            dst.put(x, y, color)


def _draw_top_projection(dst, model, tex, x0, y0, scale=4, bg=(42, 46, 54, 255)):
    """Draws a top-down 16x16 model-unit preview respecting element Y-rotation and `up` face UVs."""
    _fill_rect(dst, x0, y0, 16 * scale, 16 * scale, bg)
    tex_scale_x = tex.w / 16.0
    tex_scale_y = tex.h / 16.0
    size = 16 * scale
    for elem in model["elements"]:
        fx, _fy, fz = elem["from"]
        tx, _ty, tz = elem["to"]
        up_face = elem["faces"]["up"]
        u0, v0, u1, v1 = up_face["uv"]
        uv_rot = up_face.get("rotation", 0)
        rot = elem.get("rotation")
        if rot is not None and rot.get("axis") == "y":
            ox, _oy, oz = rot["origin"]
            rad = math.radians(rot["angle"])
            cos_a = math.cos(rad)
            sin_a = math.sin(rad)
        else:
            ox = oz = 0.0
            cos_a, sin_a = 1.0, 0.0
        ew = max(1e-6, tx - fx)
        eh = max(1e-6, tz - fz)
        for pz in range(size):
            wz = (pz + 0.5) / scale
            for px in range(size):
                wx = (px + 0.5) / scale
                if rot is not None and rot.get("axis") == "y":
                    dx, dz = wx - ox, wz - oz
                    # Inverse Y-rotation maps world preview point back into element-local XZ.
                    lx = ox + dx * cos_a - dz * sin_a
                    lz = oz + dx * sin_a + dz * cos_a
                else:
                    lx, lz = wx, wz
                if not (fx <= lx <= tx and fz <= lz <= tz):
                    continue
                fu = (lx - fx) / ew
                fv = (lz - fz) / eh
                if uv_rot == 90:
                    fu, fv = 1.0 - fv, fu
                elif uv_rot == 180:
                    fu, fv = 1.0 - fu, 1.0 - fv
                elif uv_rot == 270:
                    fu, fv = fv, 1.0 - fu
                sx = min(tex.w - 1, max(0, int((u0 + fu * (u1 - u0)) * tex_scale_x)))
                sy = min(tex.h - 1, max(0, int((v0 + fv * (v1 - v0)) * tex_scale_y)))
                dst.put(x0 + px, y0 + pz, blend_over(bg, tex.px[sy][sx]))


def preview(path):
    """Writes a contact sheet showing all 36 stones, 51 ore combos, ground objects, and 41 icons."""
    stones, overlays, items = build_all()

    scale = 2
    tile = N * scale  # 64 px
    pad = 8
    margin = 16
    cell = tile + pad
    light_bg = (232, 229, 222, 255)
    dark_bg = (34, 37, 43, 255)
    canvas_bg = (24, 26, 30, 255)

    # Layout columns: 14 tiles wide (comfortable for 9 stones, 11-wide ore rows, 11-wide icon rows).
    cols = 14
    width = margin * 2 + cols * cell

    # Compute section heights:
    # 1. 36 stones: 9 rows x (swatch + 4 variants) arranged in 2 blocks side by side (5 rows tall).
    stone_rows = 5
    # 2. 51 ore combos: packed 13 per row -> 4 rows, plus 2 rows for 22 overlays on light/dark.
    ore_combos = [(m, r) for m, hosts in MINERALS for r in hosts]
    ore_rows = math.ceil(len(ore_combos) / cols)
    overlay_rows = math.ceil(len(MINERALS) / cols) * 2
    # 3. Ground objects: 1 row of 10 nuggets + 1 row of 9 loose rocks.
    ground_rows = 2
    # 4. 41 icons on light background + 41 icons on dark background.
    icon_names = (
        [f"raw_{m}" for m, _ in MINERALS]
        + [f"{m}_nugget" for m in METALS]
        + [f"{r}_pebble" for r, _ in ROCKS]
    )
    icon_rows = math.ceil(len(icon_names) / cols) * 2

    section_gap = 20
    total_rows = stone_rows + ore_rows + overlay_rows + ground_rows + icon_rows
    height = margin * 2 + total_rows * cell + section_gap * 4

    sheet = Image(width, height, fill=canvas_bg)
    y_cursor = margin

    # Section 1: 36 stones + §2.1 target swatch strip on the left of each rock's 4 variants.
    for idx, (rock, swatch_hex) in enumerate(ROCKS):
        block_col = idx // 5
        block_row = idx % 5
        base_x = margin + block_col * (6 * cell)
        base_y = y_cursor + block_row * cell
        # Narrow swatch bar showing the exact §2.1 target colour beside raw stone.
        _fill_rect(sheet, base_x, base_y, 16, tile, (*hexc(swatch_hex), 255))
        for v_idx, variant in enumerate(ROCK_VARIANTS):
            _blit_scaled(sheet, stones[f"{rock}_{variant}"], base_x + 22 + v_idx * cell, base_y, scale)
    y_cursor += stone_rows * cell + section_gap

    # Section 2a: All 51 legal ore composites.
    for idx, (mineral, rock) in enumerate(ore_combos):
        col = idx % cols
        row = idx // cols
        comp = composite_images(stones[f"{rock}_raw"], overlays[mineral])
        _blit_scaled(sheet, comp, margin + col * cell, y_cursor + row * cell, scale)
    y_cursor += ore_rows * cell + section_gap // 2

    # Section 2b: All 22 mineral overlays on light and dark backgrounds for alpha-edge inspection.
    for bg in (light_bg, dark_bg):
        for idx, (mineral, _) in enumerate(MINERALS):
            col = idx % cols
            row = idx // cols
            _blit_scaled(sheet, overlays[mineral], margin + col * cell, y_cursor + row * cell, scale, bg=bg)
        y_cursor += math.ceil(len(MINERALS) / cols) * cell
    y_cursor += section_gap

    # Section 3: Ground objects (10 metal nuggets top-down + 9 loose rocks top-down).
    nugget_model = _template_nugget_model()
    loose_rock_model = _template_loose_rock_model()
    for idx, metal in enumerate(METALS):
        _draw_top_projection(
            sheet, nugget_model, items[f"{metal}_nugget"], margin + idx * cell, y_cursor, scale=4
        )
    y_cursor += cell
    for idx, (rock, _) in enumerate(ROCKS):
        _draw_top_projection(
            sheet, loose_rock_model, stones[f"{rock}_raw"], margin + idx * cell, y_cursor, scale=4
        )
    y_cursor += cell + section_gap

    # Section 4: All 41 item icons on light background, then on dark background.
    for bg in (light_bg, dark_bg):
        for idx, name in enumerate(icon_names):
            col = idx % cols
            row = idx // cols
            _blit_scaled(sheet, items[name], margin + col * cell, y_cursor + row * cell, scale, bg=bg)
        y_cursor += math.ceil(len(icon_names) / cols) * cell

    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    sheet.write(path)
    print(f"wrote geology preview ({width}x{height}) to {path}")
