"""Generates every Voxel Horizon texture and the tool template models (standard library only).

Usage: python3 tools/texgen/texgen.py

All textures are 32 texels per block edge; flowing water is 64 like vanilla's doubled flow
texture, and the moon has eight 64-texel phase cells. Output is deterministic: every
texture draws from its own fixed seed, so rerunning rewrites identical files.
"""
import os

from canvas import Image
import misc
import models
import plants
import terrain
import wood

PACK = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../assets/content/assets/horizon")
ROOT = os.path.join(PACK, "textures")


def main():
    """Draws every texture and tool template and writes them into the content pack."""
    folders = {
        "block": {**terrain.textures(), **wood.textures(), **plants.textures(), **misc.cracks(),
                  **misc.furnace(), "glass": misc.glass(), "lamp": misc.lamp(), "torch": misc.torch(),
                  "water": Image.stack([misc.water(k) for k in range(misc.FRAMES)])},
        "fluid": {"water_flow": Image.stack([misc.flow(k) for k in range(misc.FRAMES)])},
        "item": {**misc.items(), **wood.tool_parts()},
        "environment": {"moon_phases": misc.moon_phases()},
    }
    for folder, images in folders.items():
        os.makedirs(os.path.join(ROOT, folder), exist_ok=True)
        for name, img in images.items():
            img.write(os.path.join(ROOT, folder, name + ".png"))
        print(f"wrote {len(images)} textures to {folder}/")
    models.write(os.path.join(PACK, "models", "item"))
    print("wrote the tool template models to models/item/")


if __name__ == "__main__":
    main()
