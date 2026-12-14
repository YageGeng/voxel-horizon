"""Bake each species into distinct, placeable blocks with matching inventory and crafting IDs."""
import json
import math
from pathlib import Path

from canvas import Image, Ramp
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


def textures():
    """Produce neutral boards and cut ends so tinting never needs a new atlas per species."""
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

    return {"sawn": boards, "endgrain": Image.from_fn(end),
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
    cube["textures"] = {"all": "horizon:block/canopy", "particle": "#all"}
    for face in faces.values():
        face.update(texture="#all", tintindex=1)
    emit(client / "models/block/snowy_canopy.json", cube)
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
        # Natural limbs keep bark at junctions. Harvested logs expose cut ends along the placement axis.
        emit(data / f"block/{name}_log.json", {
            "hardness": 2, "properties": {"axis": ["y", "x", "z", "natural"]},
            "solid": True, "render_layer": "opaque", "tints": [bark, boards]})
        model = "horizon:block/birch_log" if name == "birch" else "horizon:block/cut_log"
        emit(client / f"blockstates/{name}_log.json", {"variants": {
            "axis=y": {"model": model},
            "axis=x": {"model": model, "x": 90, "y": 90},
            "axis=z": {"model": model, "x": 90},
            "axis=natural": {"model": "horizon:block/bark"}}})
        emit(data / f"block/{name}_leaves.json", {
            "hardness": .2, "solid": True, "render_layer": "cutout", "cull_same": True,
            "properties": {"frosted": ["false", "true"]},
            "biome_tint": "foliage", "tints": [leaves, [220, 232, 236]]})
        emit(client / f"blockstates/{name}_leaves.json", {"variants": {
            "frosted=false": {"model": "horizon:block/canopy"},
            "frosted=true": {"model": "horizon:block/snowy_canopy"}}})
        emit(data / f"block/{name}_planks.json", {
            "hardness": 2, "solid": True, "render_layer": "opaque", "tints": [boards]})
        emit(client / f"blockstates/{name}_planks.json", {"variants": {
            "": {"model": "horizon:block/sawn"}}})
        emit(data / f"recipe/{name}_planks.json", {
            "type": "horizon:crafting_shapeless", "ingredients": [f"horizon:{name}_log"],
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
        for kind in ("block", "item"):
            emit(data / f"tags/{kind}/{tag}.json", {"values": values})
