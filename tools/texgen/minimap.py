"""Deterministic 16x16 minimap icons for Horizon wildlife species."""
from __future__ import annotations

import math
from pathlib import Path

from canvas import CLEAR, Image
from wildlife import (
    HAZELCURL_APRICOT,
    HAZELCURL_BAND_DARK,
    HAZELCURL_BODY_RAMP,
    HAZELCURL_EYE_DARK,
    HAZELCURL_NOSE_DARK,
    HAZELCURL_TAIL_CREAM,
    REEDHERON_BILL_BASE,
    REEDHERON_BILL_TIP,
    REEDHERON_BODY_RAMP,
    REEDHERON_CREST_RAMP,
    REEDHERON_EYE_DARK,
    SAILBUCK_BELLY,
    SAILBUCK_BODY_RAMP,
    SAILBUCK_EYE_DARK,
    SAILBUCK_HORN_RAMP,
)

ICON_SIZE = 16
# Matches the player heading arrow outline in crates/voxel-player/src/hud/minimap/view.rs.
OUTLINE = (32, 38, 41, 255)


def _rgba(rgb: tuple[int, int, int]) -> tuple[int, int, int, int]:
    """Converts an RGB tuple into an opaque RGBA tuple."""
    return (*rgb, 255)


def _render_icon(
    rows: tuple[str, ...],
    palette: dict[str, tuple[int, int, int, int]],
) -> Image:
    """Stamps a 16x16 character sprite using `palette` and adds a 1-px dark outline."""
    if len(rows) != ICON_SIZE or any(len(row) != ICON_SIZE for row in rows):
        raise ValueError(f"minimap icon grid must be {ICON_SIZE}x{ICON_SIZE}")
    img = Image(ICON_SIZE, ICON_SIZE, CLEAR)
    for y, row in enumerate(rows):
        for x, ch in enumerate(row):
            if ch != ".":
                img.put(x, y, palette[ch])
    img.outline(OUTLINE)
    return img


def sailbuck() -> Image:
    """Renders the 16x16 Sailbuck minimap icon: horned antelope head and shoulder profile."""
    palette = {
        "H": _rgba(SAILBUCK_HORN_RAMP.swatches[3]),
        "h": _rgba(SAILBUCK_HORN_RAMP.swatches[2]),
        "L": _rgba(SAILBUCK_BODY_RAMP.swatches[3]),
        "M": _rgba(SAILBUCK_BODY_RAMP.swatches[2]),
        "S": _rgba(SAILBUCK_BODY_RAMP.swatches[1]),
        "C": _rgba(SAILBUCK_BELLY),
        "E": _rgba(SAILBUCK_EYE_DARK),
    }
    rows = (
        "................",
        "....H...H.......",
        ".....h...h......",
        "...LM.h.h.......",
        "....M.LLML......",
        ".....LLLEML.....",
        ".....LMMMMCCC...",
        "....LLMMSMMCC...",
        "...LLMMMS.......",
        "..LLMMMSS.......",
        "..LLMMMSS.......",
        "..LLMMMSS.......",
        "..LMMMSS........",
        "...MMSS.........",
        "................",
        "................",
    )
    return _render_icon(rows, palette)


def hazelcurl() -> Image:
    """Renders the 16x16 Hazelcurl minimap icon: fox head with big ears and curled bushy tail."""
    palette = {
        "L": _rgba(HAZELCURL_BODY_RAMP.swatches[3]),
        "R": _rgba(HAZELCURL_BODY_RAMP.swatches[2]),
        "S": _rgba(HAZELCURL_BODY_RAMP.swatches[1]),
        "D": _rgba(HAZELCURL_BAND_DARK),
        "A": _rgba(HAZELCURL_APRICOT),
        "T": _rgba(HAZELCURL_TAIL_CREAM),
        "E": _rgba(HAZELCURL_EYE_DARK),
        "N": _rgba(HAZELCURL_NOSE_DARK),
    }
    rows = (
        "................",
        "...L..L.........",
        "...AR.AR...TT...",
        "...LRRRR..TTT...",
        "..LRREAR..LRT...",
        ".NRAAARR.LRRR...",
        "..AAARRR.DDDR...",
        "....RRRR.RRR....",
        "...LLRRRRRRS....",
        "...LRRRRRRSS....",
        "...ARRRRRSS.....",
        "....RRRSSS......",
        ".....SSSS.......",
        "................",
        "................",
        "................",
    )
    return _render_icon(rows, palette)


def reedheron() -> Image:
    """Renders the 16x16 Reed Heron minimap icon: S-neck profile, teal crest, and dagger bill."""
    palette = {
        "W": _rgba(REEDHERON_BODY_RAMP.swatches[3]),
        "C": _rgba(REEDHERON_BODY_RAMP.swatches[2]),
        "S": _rgba(REEDHERON_BODY_RAMP.swatches[1]),
        "G": _rgba(REEDHERON_CREST_RAMP.swatches[3]),
        "g": _rgba(REEDHERON_CREST_RAMP.swatches[1]),
        "B": _rgba(REEDHERON_BILL_TIP),
        "b": _rgba(REEDHERON_BILL_BASE),
        "E": _rgba(REEDHERON_EYE_DARK),
    }
    rows = (
        "................",
        "................",
        "..GGgg..........",
        "....gWWC........",
        ".....WWEWbbbBB..",
        ".....WWCCbBB....",
        "....WWC.........",
        "...WWC..........",
        "...WCS..........",
        "....WWCS........",
        "....WWWCS.......",
        "...WWWWCSS......",
        "...WWCCCSS......",
        "....CCSSS.......",
        "................",
        "................",
    )
    return _render_icon(rows, palette)


def textures() -> dict[str, Image]:
    """Returns all wildlife minimap icons keyed by asset stem."""
    return {
        "sailbuck": sailbuck(),
        "hazelcurl": hazelcurl(),
        "reedheron": reedheron(),
    }


def _player_arrow() -> Image:
    """Reproduces the 16x16 player heading arrow from view.rs for visual comparison."""
    img = Image(ICON_SIZE, ICON_SIZE, CLEAR)
    inv_side = 1.0 / math.sqrt(205.0)
    inv_tail = 1.0 / math.sqrt(1.25)
    for y in range(ICON_SIZE):
        for x in range(ICON_SIZE):
            covered = 0
            fill = 0
            for sample in range(16):
                dx = abs(x + (sample % 4) * 0.25 + 0.125 - 8.0)
                sy = y + (sample // 4) * 0.25 + 0.125
                side = ((sy - 1.0) * 6.0 - dx * 13.0) * inv_side
                tail = (11.0 + 0.5 * dx - sy) * inv_tail
                dist = min(side, tail)
                if dist >= -0.75:
                    covered += 1
                if dist >= 0.75 and (dx > 1.5 or abs(sy - 8.0) > 1.5):
                    fill += 1
            denom = max(1, covered)
            r = (32 * (covered - fill) + 255 * fill) // denom
            g = (38 * (covered - fill) + 241 * fill) // denom
            b = (41 * (covered - fill) + 186 * fill) // denom
            a = (covered * 255) // 16
            img.put(x, y, (r, g, b, a))
    return img


def _blit_scaled(
    dst: Image,
    src: Image,
    ox: int,
    oy: int,
    scale: int,
) -> None:
    """Alpha-composites `src` onto `dst` at `(ox, oy)` using nearest-neighbour `scale`."""
    for sy in range(src.h):
        for sx in range(src.w):
            sr, sg, sb, sa = src.px[sy][sx]
            if sa == 0:
                continue
            for dy in range(scale):
                for dx in range(scale):
                    px = ox + sx * scale + dx
                    py = oy + sy * scale + dy
                    if not (0 <= px < dst.w and 0 <= py < dst.h):
                        continue
                    if sa == 255:
                        dst.put(px, py, (sr, sg, sb, 255))
                    else:
                        dr, dg, db, _ = dst.px[py][px]
                        inv = 255 - sa
                        dst.put(
                            px,
                            py,
                            (
                                (sr * sa + dr * inv) // 255,
                                (sg * sa + dg * inv) // 255,
                                (sb * sa + db * inv) // 255,
                                255,
                            ),
                        )


def _fill_rect(
    dst: Image,
    x0: int,
    y0: int,
    w: int,
    h: int,
    colour: tuple[int, int, int, int],
) -> None:
    """Fills an axis-aligned rectangle on `dst` with `colour`."""
    for y in range(y0, y0 + h):
        for x in range(x0, x0 + w):
            dst.put(x, y, colour)


def write_preview(out_path: str | Path) -> None:
    """Writes a comparison sheet with x8 icons and x1/x2 composites over minimap terrain."""
    # Preview exactly the registered assets so a missing species is visible on the sheet.
    arrow = _player_arrow()
    icons = [*textures().values(), arrow]
    # Fixed minimap terrain inks directly from crates/voxel-player/src/hud/minimap/view.rs.
    terrains = [
        ("grass", (0x82, 0x94, 0x55, 255)),
        ("water", (0x48, 0x7F, 0x9B, 255)),
        ("sand", (0xCF, 0xB7, 0x7F, 255)),
        ("forest", (0x49, 0x69, 0x4B, 255)),
        ("snow", (0xDB, 0xE3, 0xDC, 255)),
    ]

    pad = 12
    x8_size = ICON_SIZE * 8
    cols = len(icons)
    top_w = pad + cols * (x8_size + pad)
    patch_w = 136
    patch_h = 48
    grid_w = pad + len(terrains) * (patch_w + pad)
    width = max(top_w, grid_w)
    height = pad + x8_size + pad * 2 + cols * (patch_h + pad) + pad

    canvas = Image(width, height, (23, 31, 36, 255))

    # Top row: x8 nearest-neighbour icons over a subtle checkerboard to inspect alpha & outline.
    for idx, icon in enumerate(icons):
        ox = pad + idx * (x8_size + pad)
        oy = pad
        for ty in range(ICON_SIZE):
            for tx in range(ICON_SIZE):
                tile = (50, 58, 64, 255) if (tx + ty) % 2 == 0 else (42, 49, 54, 255)
                _fill_rect(canvas, ox + tx * 8, oy + ty * 8, 8, 8, tile)
        _blit_scaled(canvas, icon, ox, oy, 8)

    # Bottom matrix: each row is one icon, each column is one terrain patch with 1x and 2x.
    grid_y0 = pad + x8_size + pad * 2
    for row_idx, icon in enumerate(icons):
        py = grid_y0 + row_idx * (patch_h + pad)
        for col_idx, (_, bg) in enumerate(terrains):
            px = pad + col_idx * (patch_w + pad)
            _fill_rect(canvas, px, py, patch_w, patch_h, bg)
            # 1x icon on the left, 2x icon on the right, plus a 1x player arrow reference.
            _blit_scaled(canvas, icon, px + 16, py + (patch_h - ICON_SIZE) // 2, 1)
            _blit_scaled(canvas, icon, px + 52, py + (patch_h - ICON_SIZE * 2) // 2, 2)
            if icon is not arrow:
                _blit_scaled(
                    canvas,
                    arrow,
                    px + 104,
                    py + (patch_h - ICON_SIZE) // 2,
                    1,
                )

    out = Path(out_path)
    out.parent.mkdir(parents=True, exist_ok=True)
    canvas.write(str(out))


if __name__ == "__main__":
    root = Path(__file__).resolve().parents[2]
    write_preview(root / "target" / "minimap-icons" / "preview.png")
    print("wrote target/minimap-icons/preview.png")
