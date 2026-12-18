"""Generate Voxel Horizon textures and tool models with the standard library.

Usage: python3 tools/texgen/texgen.py

All textures are 32 texels per block edge; flowing water is 64 like vanilla's doubled flow
texture, and the moon has eight 64-texel phase cells. Output is deterministic: every
texture draws from its own fixed seed, so rerunning rewrites identical files.
"""
import os

import foliage
import geology
import highlands
import materials
import minimap
import models
import plants
import props
import sky
import wild
import wildlife
import woodland

ASSETS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../assets")
PACK = os.path.join(ASSETS, "content/assets/horizon")
ROOT = os.path.join(PACK, "textures")


def main():
    """Draws every texture and tool template and writes them into the content pack."""
    # Sprite shapes follow the upstream terrain categories, independently of player items.
    wild.write(ASSETS)
    wildlife.write(ASSETS)
    props.write(ASSETS)
    woodland.write(ASSETS)
    # Menu art is UI-only and must not consume a world atlas layer.
    os.makedirs(os.path.join(ASSETS, 'ui'), exist_ok=True)
    highlands.panorama().write(os.path.join(ASSETS, 'ui/highlands.png'))
    # Choose the water animation explicitly so its dimensions cannot select a different style.
    folders = {
        "block": {**materials.blocks(), **woodland.textures(), **plants.textures(), **foliage.textures(), **sky.cracks(), "water": sky.water()},
        "fluid": {"water_flow": sky.water_flow()},
        # Hanabi samples the alpha directly instead of packing it into a block atlas.
        "particle": {"water_spray": sky.water_spray()},
        "item": materials.items(),
        "environment": sky.lights(),
        "gui/minimap": minimap.textures(),
    }
    for folder, images in folders.items():
        os.makedirs(os.path.join(ROOT, folder), exist_ok=True)
        for name, img in images.items():
            img.write(os.path.join(ROOT, folder, name + ".png"))
        print(f"wrote {len(images)} textures to {folder}/")
    models.write(os.path.join(PACK, "models", "item"))
    print("wrote tools to models/item/")
    # Geology textures, composite descriptors, and block/item models follow the §2 contract.
    geology.write(PACK)


if __name__ == "__main__":
    main()
