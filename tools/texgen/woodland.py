"""Bake each species into distinct, placeable blocks with matching inventory and crafting IDs."""
import json
import math
import random
from pathlib import Path

from canvas import EDGE, Field, Image, Ramp, clamp01, smoothstep
from materials import grain

# Bark, sawn timber, leaves. Each column is a separate sRGB swatch.
SWATCHES = {
    "oak":      ([107, 76, 53], [200, 154, 94], [99, 157, 57]),
    "chestnut": ([100, 68, 50], [174, 103, 69], [59, 133, 61]),
    "birch":    ([212, 198, 167], [236, 213, 160], [162, 191, 67]),
    "maple":    ([124, 80, 60], [229, 173, 124], [222, 115, 47]),
    "pine":     ([107, 74, 51], [222, 171, 98], [71, 111, 54]),
    "fir":      ([92, 65, 58], [147, 108, 86], [51, 89, 57]),
    "larch":    ([120, 83, 60], [219, 144, 79], [199, 153, 49]),
    "redwood":  ([133, 66, 48], [180, 87, 66], [62, 121, 63]),
    "acacia":   ([110, 84, 66], [210, 104, 57], [130, 150, 54]),
    "baobab":   ([159, 116, 88], [203, 165, 120], [146, 174, 68]),
    "kapok":    ([99, 76, 61], [189, 127, 103], [49, 144, 71]),
    "willow":   ([97, 78, 55], [167, 145, 98], [130, 173, 61]),
    "cedar":    ([98, 59, 43], [178, 108, 74], [66, 107, 81]),
    "cherry":   ([80, 53, 57], [230, 171, 159], [243, 156, 176]),
    "frostpine":([93, 81, 79], [184, 169, 145], [69, 127, 128]),
    "palm":     ([138, 104, 69], [213, 173, 120], [107, 168, 54]),
    "mangrove": ([88, 63, 53], [146, 68, 55], [57, 123, 64]),
}

# Each species samples its own leaf art, drawn by foliage.py.
LEAF_TEXTURES = {name: f"horizon:block/{name}_leaves" for name in SWATCHES}


def bark_texture(seed=613):
    """Neutral grey bark with staggered vertical ridges, soft furrows, and upper-left lighting."""
    rng = random.Random(seed)
    # Soft 6-stop neutral ramp matching endgrain's value floor so furrows never read as heavy cracks.
    ramp = Ramp("#868686", "#a2a2a2", "#bebebe", "#d6d6d6", "#eaeaea", "#fafafa")
    # Vertically stretched fiber grain adds subtle woody texture across ridge crowns.
    fiber = Field(rng, [(16, 4, .55), (8, 4, .30), (16, 8, .15)])
    # Broad height modulation varies ridge prominence so the surface never looks striped.
    macro = Field(rng, [(4, 3, .60), (8, 4, .40)])

    # Six unevenly spaced vertical furrows (~5.3 px apart) that gently wander and taper out.
    furrow_bases = (2.0, 7.6, 13.2, 18.0, 23.6, 28.9)
    furrows = []
    for base_x in furrow_bases:
        p1 = rng.uniform(0.0, math.tau)
        p2 = rng.uniform(0.0, math.tau)
        p3 = rng.uniform(0.0, math.tau)
        p4 = rng.uniform(0.0, math.tau)
        amp1 = rng.uniform(.40, .70)
        amp2 = rng.uniform(.20, .40)
        furrows.append((base_x, p1, p2, p3, p4, amp1, amp2))

    # Assign 2-3 staggered vertical bark plates per ridge column for subtle scale steps.
    plate_steps = []
    for _ in furrow_bases:
        cuts = sorted(rng.sample(range(EDGE), 3))
        levels = [rng.uniform(-.14, .14) for _ in range(3)]
        plate_steps.append((cuts, levels))

    # Build a tileable relief height map with broad rounded ridges and discontinuous furrows.
    height = [[0.0] * EDGE for _ in range(EDGE)]
    for y in range(EDGE):
        ang = math.tau * y / EDGE
        # All texels nearest the same furrow on this row share its plate elevation and bevel.
        row_furrows = []
        for furrow, (cuts, levels) in zip(furrows, plate_steps, strict=True):
            base_x, p1, p2, p3, p4, amp1, amp2 = furrow
            fx = (base_x + amp1 * math.sin(ang + p1) + amp2 * math.sin(2.0 * ang + p2)) % EDGE
            # Pinch furrows down to shallow bridges so grooves start and stop organically.
            pinch = .56 + .34 * math.sin(ang + p3) + .22 * math.sin(2.0 * ang + p4)
            depth = clamp01(pinch)
            # Wrap the staggered plates and their soft bevel across the vertical seam.
            seg = 0 if y < cuts[0] or y >= cuts[2] else 1 if y < cuts[1] else 2
            near_cut = min(abs((y - c + EDGE * .5) % EDGE - EDGE * .5) for c in cuts)
            cut_dip = .18 * (1.0 - smoothstep(clamp01(near_cut / 1.4)))
            row_furrows.append((fx, depth, levels[seg], cut_dip))

        for x in range(EDGE):
            # Distance to the nearest vertical furrow carves a soft rounded bark ridge.
            carve = 0.0
            best_dist = math.inf
            plate_offset = cut_dip = 0.0
            for fx, depth, offset, dip in row_furrows:
                dx = abs((x - fx + EDGE * .5) % EDGE - EDGE * .5)
                if dx < best_dist:
                    best_dist = dx
                    plate_offset, cut_dip = offset, dip
                # Furrow half-width ~1.65 px gives 1-2 px grooves and 3-4 px lit ridges.
                groove = (1.0 - smoothstep(clamp01(dx / 1.65))) * depth
                carve = max(carve, groove)

            # Preserve the addition order so the cached relief produces identical texels.
            ridge = 1.0 - carve
            macro_mod = (macro.at(x, y) - .5) * .24
            height[y][x] = clamp01(ridge + plate_offset + macro_mod - cut_dip)

    # Shade each texel using relief height, upper-left directional slope, and woody fiber grain.
    img = Image()
    for y in range(EDGE):
        for x in range(EDGE):
            h = height[y][x]
            # Upper-left light brightens rising left/top ridge edges and shades right/bottom flanks.
            slope_x = h - height[y][(x - 1) % EDGE]
            slope_y = h - height[(y - 1) % EDGE][x]
            lit = slope_x * .85 + slope_y * .32
            grain_mod = (fiber.at(x, y) - .5) * .18 + rng.uniform(-.025, .025)
            tone = .08 + h * .72 + lit * .75 + grain_mod
            img.set(x, y, ramp.at(tone))
    return img


def textures():
    """Produce neutral bark, boards and cut ends so tinting never needs a new atlas per species."""
    chalk = Ramp("#818181", "#b4b4b4", "#d5d5d5", "#e6e6e6", "#f3f3f3", "#ffffff")
    boards = grain(611, chalk, (3, 12), .9)
    for y in range(32):
        for x in range(32):
            joint = (x + 11 * (y // 8)) % 32
            if y % 8 == 7 or joint == 0:
                boards.set(x, y, chalk.at(.14))
            elif y % 8 == 0 or joint == 1:
                boards.set(x, y, chalk.at(.98))

    def end(x, y):
        """Square off the outermost rings to follow the cut log's voxel outline."""
        radius = (abs(x - 14)**3 + abs(y - 17)**3)**(1/3)
        band = (radius + .47 * math.sin(.51 * (x + y))) % 4.8
        if min(x, y, 31-x, 31-y) < 2:
            return chalk.at(.08)
        return chalk.at(.39 + .12 * band)

    return {"bark": bark_texture(), "sawn": boards, "endgrain": Image.from_fn(end),
            # Narrow beams keep the grain continuous across a post or hinge.
            "beam": grain(612, chalk, (4, 15), .85)}


def write(assets):
    """Generate the resources owned solely by the tree family, keeping shared files hand-edited."""
    root = Path(assets) / "content"
    data, client = root / "data/horizon", root / "assets/horizon"

    def emit(path, body):
        """Write each ordinary pack resource deterministically in the native JSON format."""
        path.write_text(json.dumps(body, indent=2) + "\n", encoding="utf-8")

    cube = json.loads((client / "models/block/cube_all_tinted.json").read_text(encoding="utf-8"))
    faces = cube["elements"][0]["faces"]
    cube["textures"] = {"all": "horizon:block/bark", "cut": "horizon:block/endgrain", "particle": "#all"}
    for side in ("up", "down"):
        faces[side].update(texture="#cut", tintindex=1)
    emit(client / "models/block/cut_log.json", cube)
    # Keep the species' leaf texture and UVs continuous under a thin uncoloured snow cap.
    # Only the exterior sides are present, so neither culling nor the silhouette changes.
    canopy = {"parent": "horizon:block/block", "textures": {"particle": "#all"}, "elements": []}
    for low, high, end, slot in ((0, 12, "down", 0), (12, 16, "up", 1)):
        exterior = {side: {"texture": "#all", "cullface": side, "tintindex": slot,
                           "uv": [0, 16 - high, 16, 16 - low] if side != end else [0, 0, 16, 16]}
                    for side in (end, "north", "south", "west", "east")}
        canopy["elements"].append({"from": [0, low, 0], "to": [16, high, 16], "faces": exterior})
    emit(client / "models/block/snowy_canopy.json", canopy)
    # Birch bark is already coloured, unlike the neutral bark tinted by all other species.
    emit(client / "models/block/birch_bark.json", {
        "parent": "horizon:block/cube_all", "textures": {"all": "horizon:block/birch_log"}})
    emit(client / "models/block/sawn.json", {
        "parent": "horizon:block/cube_all_tinted", "textures": {"all": "horizon:block/sawn"}})

    # All species use the same collision and connection rules. The state files
    # only specify geometry, leaving the wood color to the block registry.
    sides = ("north", "east", "south", "west")
    rails = [{"apply": [{"model": "horizon:block/fence_post", "weight": 3},
                         {"model": "horizon:block/fence_post", "y": 90, "weight": 1}]}]
    gates = {}
    for turn, side in enumerate(sides):
        rotation = {"y": turn * 90} if turn else {}
        rails.append({"when": {side: "true"}, "apply": {
            "model": "horizon:block/fence_rails", "uvlock": True, **rotation}})
        for state, model in (("false", "closed"), ("true", "open")):
            gates[f"facing={side},open={state}"] = {
                "model": f"horizon:block/fence_gate_{model}", **rotation}

    for name, (bark, boards, leaves) in SWATCHES.items():
        # Keep generator bindings intact. Only natural limbs harvest as six-sided bark.
        log, wood = f"horizon:{name}_log", f"horizon:{name}_wood"
        trunk = "horizon:block/birch_bark" if name == "birch" else "horizon:block/bark"
        emit(data / f"block/{name}_log.json", {
            "hardness": 2, "properties": {"axis": ["y", "x", "z", "natural"]},
            "state_drops": [{"when": "axis=natural", "item": wood}],
            "solid": True, "render_layer": "opaque", "tints": [bark, boards]})
        emit(data / f"block/{name}_wood.json", {
            "hardness": 2, "properties": {"axis": ["y", "x", "z"]},
            "solid": True, "render_layer": "opaque", "tints": [bark]})
        cut = "horizon:block/birch_log" if name == "birch" else "horizon:block/cut_log"
        for kind, model in (("log", cut), ("wood", trunk)):
            axes = {"axis=y": {"model": model},
                    "axis=x": {"model": model, "x": 90, "y": 90},
                    "axis=z": {"model": model, "x": 90}}
            if kind == "log":
                axes["axis=natural"] = {"model": trunk}
            emit(client / f"blockstates/{name}_{kind}.json", {"variants": axes})
        # Each species shares one texture binding across its plain and snow-capped forms.
        for prefix, parent in (("", "cube_all_tinted"), ("frosted_", "snowy_canopy")):
            emit(client / f"models/block/{prefix}{name}_leaves.json", {
                "parent": f"horizon:block/{parent}", "textures": {"all": LEAF_TEXTURES[name]}})
        emit(data / f"block/{name}_leaves.json", {
            "hardness": .2, "solid": True, "render_layer": "cutout", "cull_same": True,
            "properties": {"frosted": ["false", "true"]},
            "state_drops": [{"when": "frosted=true", "item": f"horizon:{name}_leaves/frosted",
                             "placeable": True}],
            "biome_tint": "foliage", "biome_blend": True, "tints": [leaves, [220, 232, 236]]})
        emit(client / f"blockstates/{name}_leaves.json", {"variants": {
            "frosted=false": {"model": f"horizon:block/{name}_leaves"},
            "frosted=true": {"model": f"horizon:block/frosted_{name}_leaves"}}})
        emit(data / f"block/{name}_planks.json", {
            "hardness": 2, "solid": True, "render_layer": "opaque", "tints": [boards]})
        emit(client / f"blockstates/{name}_planks.json", {"variants": {
            "": {"model": "horizon:block/sawn"}}})
        # One species per recipe prevents mixed squares and keeps both forms useful at spawn.
        emit(data / f"recipe/{name}_wood.json", {
            "type": "horizon:crafting_shaped", "pattern": ["##", "##"], "key": {"#": log},
            "result": {"id": wood, "count": 3}})
        emit(data / f"recipe/{name}_planks.json", {
            "type": "horizon:crafting_shapeless", "ingredients": [[log, wood]],
            "result": {"id": f"horizon:{name}_planks", "count": 4}})
        emit(data / f"block/{name}_fence.json", {
            "hardness": 2, "properties": {side: ["false", "true"] for side in sides},
            "solid": True, "render_layer": "opaque", "tints": [boards],
            "behaviors": {"connects_to": "horizon:fence_connectable", "collision": "fence"}})
        emit(data / f"block/{name}_fence_gate.json", {
            "hardness": 2, "properties": {"facing": sides, "open": ["false", "true"]},
            "solid": True, "render_layer": "opaque", "tints": [boards],
            "behaviors": {"look_facing": "facing", "toggle": "open", "collision": "gate"}})
        emit(client / f"blockstates/{name}_fence.json", {"multipart": rails})
        emit(client / f"blockstates/{name}_fence_gate.json", {"variants": gates})
        # A single species per pattern keeps the result independent of scan order.
        for kind, row, count in (("fence", "W#W", 3), ("fence_gate", "#W#", 1)):
            emit(data / f"recipe/{name}_{kind}.json", {
                "type": "horizon:crafting_shaped", "pattern": [row, row],
                "key": {"#": "horizon:stick", "W": f"horizon:{name}_planks"},
                "result": {"id": f"horizon:{name}_{kind}", "count": count}})
    for tag, suffix in (("logs", "log"), ("planks", "planks"), ("leaves", "leaves"),
                        ("fences", "fence"), ("fence_gates", "fence_gate")):
        values = [f"horizon:{name}_{suffix}" for name in SWATCHES]
        # Tools, charcoal and fuels all consume the same family tag.
        if tag == "logs":
            values.extend(f"horizon:{name}_wood" for name in SWATCHES)
        for kind in ("block", "item"):
            if tag == "leaves" and kind == "item":
                values = values + [f"{leaf}/frosted" for leaf in values]
            emit(data / f"tags/{kind}/{tag}.json", {"values": values})
