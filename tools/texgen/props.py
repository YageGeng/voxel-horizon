"""A set of low-poly wood, stone and metal furnishings for the source sprite catalogue."""
import json
from pathlib import Path

# Distinct materials per element keep highlights readable at terrain scale.
OAK = "wood"
RIM = "trunk_side"
POST = "trunk_top"
IRON = "stone"
BRASS = "lamp"
GLASS = "glass"
STONE = "cobblestone"


def element(box, texture):
    """Build one textured solid with naturally tiled face coordinates."""
    return {"from": list(box[:3]), "to": list(box[3:]),
            "faces": {face: {"texture": "horizon:block/" + texture}
                      for face in ("up", "down", "west", "east", "north", "south")}}


def furniture():
    """Compose a small shared mesh vocabulary for placable scenery and settlement props."""
    legs = [element((x, 0, z, x+2, 8, z+2), RIM) for x in (2, 12) for z in (2, 12)]
    posts = [element((x, 0, 6, x+2, 16, 10), RIM) for x in (0, 14)]
    bars = [element((2, y, 7, 14, y+2, 9), OAK) for y in (3, 10)]
    rim = [element((2, y, 2, 14, y+2, 14), IRON) for y in (2, 9)]
    return {
        "anvil": [element((2, 0, 4, 14, 3, 12), IRON), element((5, 3, 6, 11, 8, 10), IRON),
                  element((0, 8, 4, 16, 11, 12), IRON)],
        "table": legs + [element((0, 8, 0, 16, 10, 16), OAK)],
        "seat": legs + [element((1, 7, 1, 15, 9, 15), OAK), element((1, 9, 13, 15, 16, 15), OAK)],
        "cot": [element((0, 0, 1, 16, 4, 15), RIM), element((0, 4, 1, 16, 7, 15), "birch_log_top")],
        "railing": posts + bars,
        "door": posts + [element((2, 0, 7, 14, 16, 9), OAK), element((10, 6, 6, 12, 8, 7), BRASS)],
        "window": posts + bars + [element((2, 0, 7, 14, 16, 8), GLASS)],
        "shelves": [element((1, 0, 3, 15, 16, 15), RIM)] +
                   [element((0, y, 1, 16, y+2, 15), OAK) for y in (0, 7, 14)],
        "post": [element((7, 0, 7, 9, 12, 9), RIM), element((1, 9, 6, 15, 15, 10), OAK)],
        "barrel": rim + [element((3, 0, 3, 13, 12, 13), RIM), element((3, 12, 3, 13, 13, 13), POST)],
        "timber": [element((0, 0, z, 16, 6, z+6), RIM) for z in (1, 9)] + [element((0, 6, 5, 16, 12, 11), RIM)],
        "outcrop": [element((x, 0, z, x+4, y, z+4), STONE if y < 6 else IRON)
                    for x, z, y in ((2, 5, 5), (6, 7, 13), (10, 3, 8))],
        "debris": [element((x, 0, z, x+5, 2, z+2), "birch_log_top") for x, z in ((2, 3), (5, 7), (9, 11))],
        "lamp": [element((5, 0, 5, 11, 9, 11), BRASS), element((4, 9, 4, 12, 11, 12), IRON),
                 element((6, 11, 6, 10, 14, 10), RIM)],
    }


def write(assets):
    """Retain individual upstream names while sharing geometry among material families."""
    root = Path(assets) / "content"
    art = root / "assets/horizon"
    groups = json.loads(Path(__file__).with_name("props.json").read_text())
    shapes = furniture()
    variants = {}
    for kind, species in groups.items():
        name = kind
        if kind in shapes:
            name = "prop_" + kind
            model = {"ambientocclusion": True, "textures": {"particle": "horizon:block/wood"},
                     "elements": shapes[kind]}
            (art / f"models/block/{name}.json").write_text(json.dumps(model, separators=(",", ":")) + "\n")
        for sprite in species:
            variants["source_sprite=" + sprite] = {"model": f"horizon:block/{name}"}
    states = sorted(sprite for group in groups.values() for sprite in group)
    # Shared furniture models stand on a floor except for suspended props.
    block = {"hardness": .4, "solid": False, "render_layer": "cutout",
             "behaviors": {"needs_support": True, "ceiling_sprites": ["HangingBasket", "HangingSign"]},
             "properties": {"source_sprite": states}}
    (root / "data/horizon/block/veloren_decor.json").write_text(json.dumps(block, indent=2) + "\n")
    (art / "blockstates/veloren_decor.json").write_text(json.dumps({"variants": variants}, indent=2) + "\n")
