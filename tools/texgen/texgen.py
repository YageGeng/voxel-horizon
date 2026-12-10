"""Generates Voxel Horizon's textures, player skin and shape, tools, knapping parts, loose
stones and fallen branches (standard library only).

Usage: python3 tools/texgen/texgen.py

All textures are 32 texels per block edge; flowing water is 64 like vanilla's doubled flow
texture, and the moon has eight 64-texel phase cells. Output is deterministic: every
texture draws from its own fixed seed, so rerunning rewrites identical files.
"""
import json
import os

import avatar
import knapping
import misc
import models
import plants
import poses
import terrain
import wood
from canvas import Image

ASSETS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../assets")
PACK = os.path.join(ASSETS, "content/assets/horizon")
ROOT = os.path.join(PACK, "textures")


def main():
    """Draws every texture and tool template and writes them into the content pack."""
    folders = {
        "block": {**terrain.textures(), **wood.textures(), **plants.textures(), **misc.cracks(),
                  **misc.furnace(), "glass": misc.glass(), "lamp": misc.lamp(), "torch": misc.torch(),
                  "rock": misc.rock(), "flint": misc.flint(),
                  "water": Image.stack([misc.water(k) for k in range(misc.FRAMES)])},
        "fluid": {"water_flow": Image.stack([misc.flow(k) for k in range(misc.FRAMES)])},
        "item": {**misc.items(), **wood.tool_parts()},
        "environment": {"moon_phases": misc.moon_phases(), "sun": misc.sun(),
                        "water_normal": misc.water_normal()},
    }
    for folder, images in folders.items():
        os.makedirs(os.path.join(ROOT, folder), exist_ok=True)
        for name, img in images.items():
            img.write(os.path.join(ROOT, folder, name + ".png"))
        print(f"wrote {len(images)} textures to {folder}/")
    avatar.player().write(os.path.join(ASSETS, "textures", "player.png"))
    print("wrote the player skin to textures/player.png")
    os.makedirs(os.path.join(ASSETS, "shapes"), exist_ok=True)
    with open(os.path.join(ASSETS, "shapes", "player.shape.json"), "w") as out:
        json.dump(avatar.shape(poses.animations()), out, indent=1)
        out.write("\n")
    print("wrote the player shape to shapes/player.shape.json")
    models.write(os.path.join(PACK, "models", "item"), os.path.join(PACK, "models", "block"))
    data = os.path.join(ASSETS, "content/data/horizon")
    os.makedirs(os.path.join(data, "knapping"), exist_ok=True)
    for name in knapping.PATTERNS:
        with open(os.path.join(data, "knapping", f"flint_{name}.json"), "w") as out:
            out.write(knapping.dumps(knapping.recipe(name)))
        with open(os.path.join(PACK, "models", "item", f"flint_{name}.json"), "w") as out:
            out.write(knapping.dumps(knapping.model(name)))
    print(f"wrote {len(knapping.PATTERNS)} knapping recipes and their part models")
    print("wrote tools to models/item/ and loose stones and branches to models/block/")


if __name__ == "__main__":
    main()
