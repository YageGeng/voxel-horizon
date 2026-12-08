"""Knapping patterns: one table drives both the recipe each flint part is knapped by and the
element model of the part, so a finished head has exactly the outline the player left.

Rows run from the top of the flake as the player sees it; `#` keeps a cell, `_` knocks it off.
"""
import functools
import json

# Cells per edge of the flake, and model units per cell (ten cells span the 16-unit model).
SIZE = 10
CELL = 1.6
# Thickness of the flake in model units, centred on z = 8.
THICK = 1.5

PATTERNS = {
    "knife_blade": [
        "_______###",
        "______####",
        "_____####_",
        "____####__",
        "___####___",
        "__####____",
        "_####_____",
        "_###______",
        "_##_______",
        "__________",
    ],
    "axe_head": [
        "__________",
        "___####___",
        "__######__",
        "__#######_",
        "__########",
        "__########",
        "__#######_",
        "__######__",
        "___####___",
        "__________",
    ],
    "shovel_head": [
        "____##____",
        "___####___",
        "__######__",
        "__######__",
        "__######__",
        "__######__",
        "__######__",
        "___####___",
        "____##____",
        "__________",
    ],
    "hoe_head": [
        "__________",
        "__________",
        "#########_",
        "##########",
        "_########_",
        "______##__",
        "______##__",
        "_______#__",
        "__________",
        "__________",
    ],
    "pickaxe_head": [
        "__________",
        "_########_",
        "##########",
        "##______##",
        "#________#",
        "#________#",
        "__________",
        "__________",
        "__________",
        "__________",
    ],
}

# Held pinched like a loose stone, shown face on in the inventory, lying flat on the ground.
DISPLAY = {
    "thirdperson_righthand": {"rotation": [-90, 0, 0], "translation": [0, 0.5, 0], "scale": [0.35, 0.35, 0.35]},
    "gui": {"rotation": [0, 0, 0]},
    "ground": {"rotation": [90, 0, 0], "scale": [0.6, 0.6, 0.6]},
}


def runs(pattern):
    """Each maximal run of kept cells in a row, as (row, first column, length)."""
    out = []
    for row, line in enumerate(pattern):
        col = 0
        while col < SIZE:
            if line[col] != "#":
                col += 1
                continue
            start = col
            while col < SIZE and line[col] == "#":
                col += 1
            out.append((row, start, col - start))
    return out


def recipe(name):
    """The knapping recipe that leaves `name`'s outline from a flint flake."""
    return {"ingredient": "#horizon:knappable", "pattern": PATTERNS[name],
            "result": {"id": f"horizon:flint_{name}", "count": 1}}


def model(name):
    """The part's element model: a thin flint box per run of kept cells, in the XY plane."""
    elements = []
    for row, col, length in runs(PATTERNS[name]):
        x0, x1 = col * CELL, (col + length) * CELL
        y0, y1 = (SIZE - 1 - row) * CELL, (SIZE - row) * CELL
        z0, z1 = 8 - THICK / 2, 8 + THICK / 2
        face = {"north": [x0, 16 - y1, x1, 16 - y0], "south": [x0, 16 - y1, x1, 16 - y0],
                "east": [z0, 16 - y1, z1, 16 - y0], "west": [z0, 16 - y1, z1, 16 - y0],
                "up": [x0, z0, x1, z1], "down": [x0, z0, x1, z1]}
        elements.append({"from": [round(x0, 3), round(y0, 3), z0], "to": [round(x1, 3), round(y1, 3), z1],
                         "faces": {side: {"uv": [round(v, 3) for v in uv], "texture": "#flint"}
                                   for side, uv in face.items()}})
    return {"textures": {"flint": "horizon:block/flint", "particle": "#flint"}, "display": DISPLAY,
            "elements": elements}


def dumps(value):
    """JSON with two-space indentation and a trailing newline."""
    return json.dumps(value, indent=2) + "\n"


@functools.cache
def _check():
    """Every pattern is 10×10 and its boxes cover exactly the kept cells."""
    for name, pattern in PATTERNS.items():
        assert len(pattern) == SIZE and all(len(line) == SIZE for line in pattern), name
        kept = {(r, c) for r, line in enumerate(pattern) for c, cell in enumerate(line) if cell == "#"}
        covered = {(r, c + k) for r, c, n in runs(pattern) for k in range(n)}
        assert covered == kept, name
        assert 25 <= len(kept) <= SIZE * SIZE - 25, f"{name} keeps {len(kept)} cells"
    return True


_check()
