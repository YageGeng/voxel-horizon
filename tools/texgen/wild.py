"""Original foliage silhouettes for Veloren's generated sprite positions."""
import json
import math
from pathlib import Path

import flora
import plant_atlas
from canvas import Image, line

# One species per block state preserves identity through streaming and save/load.
# The swatch applies to flat decorative cutouts. Terrestrial plants have colored volumes.
HABITS = {
    "tuft": {
        "64983e": "ShortGrass MediumGrass LongGrass LargeGrass",
        "467973": "GrassBlue GrassBlueLong GrassBlueMedium GrassBlueShort TaigaGrass",
        "b99945": "SavannaGrass TallSavannaGrass WheatYellow DeadPlant",
        "aa523e": "RedSavannaGrass JungleRedGrass",
        "63863a": "WheatGreen WildFlax Flax",
    },
    "leaf": {
        "3f8833": "Fern LeafyPlant JungleFern JungleLeafyPlant Lettuce",
        "7e9d38": "SavannaBush Welwitch Carrot Corn Tomato",
        "6c943f": "LillyPads Radish Turnip",
        "a97d44": "DeadBush",
        "3c9aac": "CavernLillypadBlue LanternPlant",
    },
    "spike": {
        "6b963e": "ShortCactus MedFlatCactus ShortFlatCactus LargeCactus TallCactus",
        "558b42": "BarrelCactus RoundCactus",
    },
    "bloom": {
        "799ceb": "BlueFlower Blueberry", "e485b5": "PinkFlower", "9953bf": "PurpleFlower",
        "d44f3a": "RedFlower LingonBerry Apple", "fff4cf": "WhiteFlower Cotton",
        "ffc749": "YellowFlower Sunflower LanternFlower", "d57839": "Pyrebloom Pumpkin",
        "83cbdb": "Moonbell LushFlower",
    },
    "stalk": {"93a752": "Reed Bamboo", "6388b0": "SporeReed"},
    "cap": {
        "d78d50": "Mushroom RockyMushroom", "9675c8": "CaveMushroom SewerMushroom",
        "58bbba": "LushMushroom GlowMushroom",
    },
    "vine": {
        "467937": "Liana Root CeilingJungleLeafyPlant EnsnaringVines",
        "347ca0": "MycelBlue CeilingLanternPlant CeilingLanternFlower",
        "c88a59": "CeilingMushroom Mold",
    },
    "frond": {
        "5f9162": "SeaweedTemperate SeaweedTropical GiantKelp BullKelp WavyAlgae SeaGrapes Seagrass",
        "d36766": "StonyCoral SoftCoral MermaidsFan SeaAnemone RedAlgae",
    },
    "crystal": {
        "9261cf": "Amethyst", "aa2634": "Ruby Bloodstone", "5274be": "Sapphire Cobalt",
        "45b768": "Emerald", "eeb739": "Gold Topaz", "80dadc": "Diamond Velorite VeloriteFrag",
        "bc713a": "Copper", "9aabb7": "Tin Silver Lodestone", "694730": "Mud Grave",
    },
    "cluster": {"916543": "Beehive Coconut", "efd6a5": "Seashells"},
}


def silhouette(habit):
    """Draws coarse two-texel steps with a light upper edge, in the full cross UV region."""
    img = Image()

    def stroke(x, y, end_x, end_y, light, width=2):
        """Rasterizes an unwrapped blade or stem so neighboring silhouettes cannot bleed in."""
        for i in range(width):
            color = (min(255, light - i * 11),) * 3 + (255,)
            line(img, x + i, y, end_x + i, end_y, lambda _, color=color: color, put=True)

    if habit in ("tuft", "frond", "leaf"):
        size = {"tuft": 12, "frond": 22, "leaf": 17}[habit]
        for i, lean in enumerate((-7, 8, -1, -4, 4, 0, 6)):
            x = 7 + i * 3
            y = 31 - round(size * (.73 + .25 * math.cos(i * 2.3)))
            stroke(x, 31, x + lean // 2, y + 4, 158 + i * 6)
            stroke(x + lean // 2, y + 4, x + lean, y, 245, 4 if habit == "leaf" else 2)
    elif habit == "spike":
        stroke(12, 31, 12, 6, 251, 8)
        for x, y in [(6, 12), (22, 16)]:
            stroke(x, 22, x, y, 217, 4)
            stroke(x, 22, 14, 22, 179, 3)
    elif habit == "bloom":
        # Only loose fruit uses this icon. Flowers have their own voxel shapes.
        for y, width in enumerate((4, 8, 10, 10, 10, 8, 4)):
            stroke(16 - width // 2, 25 + y, 16 - width // 2, 25 + y, 247 - 12 * y, width)
        stroke(16, 25, 18, 21, 154)
    elif habit == "cap":
        for x, h in ((9, 9), (17, 16), (22, 7)):
            stroke(x, 31, x, 31 - h, 151)
            for j, width in enumerate((4, 8, 10, 6)):
                stroke(x - width // 2, 29 - h + j, x - width // 2, 29 - h + j, 255 - j * 18, width)
    elif habit == "vine":
        for x in (9, 15, 22):
            stroke(x, 0, x - 3, 6 + x, 222, 3)
            for y in range(2, x + 5, 6):
                stroke(x - 1, y, x - 5, y + 3, 179)
    else:
        for x, h in ((10, 5), (15, 10), (21, 6)):
            height = h if habit == "crystal" else h // 2
            stroke(x - 3, 31, x - 3, 34 - height, 185, 7)
            stroke(x - 2, 33 - height, x - 2, 32 - height, 243, 5)
    # A darker lower-right rim gives even a thin blade a distinct voxel edge.
    original = img.copy()
    for y, row in enumerate(original.px):
        for x, pixel in enumerate(row):
            if pixel[3]:
                if not original.get(x-1, y)[3]:
                    light = min(255, pixel[0]+21)
                elif not original.get(x+1, y)[3]:
                    light = round(pixel[0]*.67)
                else:
                    light = round(pixel[0]*.93)
                img.put(x, y, (light, light, light, 255))
    return img


def write(assets):
    """Emit a deterministic sprite manifest and a small set of shared cutout models."""
    root = Path(assets) / "content"
    art = root / "assets/horizon"
    sprites, colors, variants = [], [], {}
    atlas = plant_atlas.Atlas()
    drawn = set()
    for habit, ramps in HABITS.items():
        for color, species in ramps.items():
            for sprite in species.split():
                sprites.append(sprite)
                volume = sprite in flora.KINDS
                icon = "plant_" + sprite.lower() if volume else "wild_" + habit
                if icon not in drawn:
                    # Inventory and held items use a projection of the volume.
                    image = atlas.add(sprite) if volume else silhouette(habit)
                    image.write(art / f"textures/block/{icon}.png")
                    model = {"parent": "horizon:block/cross",
                             "textures": {"cross": f"horizon:block/{icon}"}}
                    (art / f"models/block/{icon}.json").write_text(json.dumps(model) + "\n")
                    drawn.add(icon)
                colors.append([255]*3 if volume else list(bytes.fromhex(color)))
                variants["source_sprite=" + sprite] = {"model": f"horizon:block/{icon}"}
    # Hanging species hang from the block above; flora flips their volumes the same way.
    hanging = [sprite for sprite in sprites if sprite in flora.HANGING]
    # Preserve pack order and only allow ceiling species with matching end faces.
    chains = [sprite for sprite in hanging if sprite in flora.CHAINS]
    # Match the submerged groundcover catalogue without treating every cutout as water-safe.
    aquatic = ["GrassBlue", "Reed", "SeaweedTemperate", "SeaweedTropical", "GiantKelp",
               "BullKelp", "WavyAlgae", "SeaGrapes", "Seagrass", "StonyCoral", "SoftCoral",
               "MermaidsFan", "SeaAnemone"]
    assert set(aquatic) <= set(sprites)
    block = {"hardness": 0, "solid": False, "render_layer": "cutout",
             "behaviors": {"needs_support": True, "ceiling_sprites": hanging,
                           "chain_sprites": chains, "waterloggable_sprites": aquatic},
             "properties": {"source_sprite": sprites}, "tints": colors}
    (root / "data/horizon/block/veloren_flora.json").write_text(json.dumps(block, indent=2) + "\n")
    # Serialize the family before adding the meadow-only standalone species.
    states = {"variants": variants, "plants": atlas.models}
    (art / "blockstates/veloren_flora.json").write_text(json.dumps(states, indent=2) + "\n")
    # Standalone ground-cover blocks keep their own items and selection boxes.
    # A shared species references the same volume rows, including snow variants.
    for name, kind in {
        "short_grass": "ShortGrass", "tall_grass": "LongGrass", "seed_grass": "WheatGreen",
        "fern": "Fern", "reed": "Reed", "poppy": "RedFlower",
        "meadow_clover": "MeadowClover", "meadow_yarrow": "MeadowYarrow",
        "meadow_tussock": "MeadowTussock",
    }.items():
        if kind not in atlas.models:
            atlas.add(kind)
        path = art / f"blockstates/{name}.json"
        spec = json.loads(path.read_text())
        spec["plants"] = {"": atlas.models[kind]}
        path.write_text(json.dumps(spec, indent=2) + "\n")
        # Standalone aliases use the same upright grip as the matching volume family.
        pose = {"parent": "horizon:item/veloren_flora"}
        (art / f"models/item/{name}.json").write_text(json.dumps(pose) + "\n")
    atlas.write(Path(assets).resolve())
