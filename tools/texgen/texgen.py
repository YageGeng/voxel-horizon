"""Generates Voxel Horizon's textures, tools, knapping parts, loose stones and fallen
branches (standard library only).

Usage: python3 tools/texgen/texgen.py

All textures are 32 texels per block edge; flowing water is 64 like vanilla's doubled flow
texture, and the moon has eight 64-texel phase cells. Output is deterministic: every
texture draws from its own fixed seed, so rerunning rewrites identical files.
"""
import os

import highlands
import knapping
import materials
import models
import plants
import props
import sky
import wild

ASSETS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../assets")
PACK = os.path.join(ASSETS, "content/assets/horizon")
ROOT = os.path.join(PACK, "textures")


def main():
    """Draws every texture and tool template and writes them into the content pack."""
    # Sprite shapes follow the upstream terrain categories, independently of player items.
    wild.write(ASSETS)
    props.write(ASSETS)
    # Menu art is UI-only and must not consume a world atlas layer.
    os.makedirs(os.path.join(ASSETS, 'ui'), exist_ok=True)
    highlands.panorama().write(os.path.join(ASSETS, 'ui/highlands.png'))
    # Keep the model and UV contracts while replacing every old material family.
    folders = {
        "block": {**materials.blocks(), **plants.textures(), **sky.cracks(), "water": sky.water(32)},
        "fluid": {"water_flow": sky.water(64)},
        "item": materials.items(),
        "environment": sky.lights(),
    }
    for folder, images in folders.items():
        os.makedirs(os.path.join(ROOT, folder), exist_ok=True)
        for name, img in images.items():
            img.write(os.path.join(ROOT, folder, name + ".png"))
        print(f"wrote {len(images)} textures to {folder}/")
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
