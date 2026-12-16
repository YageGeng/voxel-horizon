"""Deterministic Bedrock 1.12.0 geometry and Vintage Story-inspired skins for wildlife."""
from __future__ import annotations

import json
import math
import random
from dataclasses import dataclass
from pathlib import Path

from canvas import CLEAR, Image, Ramp, clamp01, hexc, mix

TEX_W = 256
TEX_H = 128
TEXELS_PER_UNIT = 2
FACES = ("north", "south", "east", "west", "up", "down")

# Shared species palettes used by both the 3D skins and the 16x16 minimap icons.
SAILBUCK_BODY_RAMP = Ramp("#553929", "#935B38", "#BC8652", "#DEC18C")
SAILBUCK_MANE_RAMP = Ramp("#4A2B24", "#643B31", "#9B6440", "#D9AF77")
SAILBUCK_HOOF_RAMP = Ramp("#38251C", "#4C3224", "#644432", "#7C5840")
SAILBUCK_HORN_RAMP = Ramp("#2B1F1B", "#46332A", "#644B3C", "#846854")
SAILBUCK_BELLY = hexc("#E5CFA0")
SAILBUCK_INNER_EAR = hexc("#7A4336")
SAILBUCK_EYE_DARK = hexc("#2B1E18")
SAILBUCK_EYE_GLINT = hexc("#F2DEC0")

HAZELCURL_BODY_RAMP = Ramp("#462F29", "#74422E", "#A95F3B", "#D69A61")
HAZELCURL_PAW_RAMP = Ramp("#34211D", "#462F29", "#5C3A30", "#74422E")
HAZELCURL_APRICOT = hexc("#E4B67B")
HAZELCURL_TAIL_CREAM = hexc("#F0C991")
HAZELCURL_BAND_DARK = hexc("#462F29")
HAZELCURL_EYE_DARK = hexc("#241917")
HAZELCURL_EYE_GLINT = hexc("#F7E4C4")
HAZELCURL_NOSE_DARK = hexc("#392420")

REEDHERON_BODY_RAMP = Ramp("#344956", "#587785", "#92A8A2", "#DDD9BB")
REEDHERON_CREST_RAMP = Ramp("#24524D", "#37776F", "#4D9489", "#72B4A6")
REEDHERON_LEG_RAMP = Ramp("#352820", "#4D3B2F", "#664F3F", "#7D6451")
REEDHERON_BILL_BASE = hexc("#BC773D")
REEDHERON_BILL_TIP = hexc("#DEB05D")
REEDHERON_CHEST_CREAM = hexc("#DDD9BB")
REEDHERON_EYE_DARK = hexc("#1E2830")
REEDHERON_EYE_GLINT = hexc("#F4F0D8")
REEDHERON_CHEEK_SPOT = hexc("#F0ECD8")


@dataclass(frozen=True)
class CubeSpec:
    """One axis-aligned model box defined by its global center and size in model units."""

    center: tuple[float, float, float]
    size: tuple[float, float, float]
    role: str = "main"


@dataclass(frozen=True)
class BoneSpec:
    """One skeleton bone with its parent name, global pivot, and attached boxes."""

    name: str
    parent: str | None
    pivot: tuple[float, float, float]
    cubes: tuple[CubeSpec, ...] = ()


@dataclass(frozen=True)
class FaceRect:
    """Packed UV placement for a single cube face on the 256x128 skin atlas."""

    bone_idx: int
    cube_idx: int
    face: str
    w: int
    h: int
    u: int
    v: int


@dataclass(frozen=True)
class SpeciesSpec:
    """Complete static definition of one wildlife species."""

    name: str
    seed: int
    bones: tuple[BoneSpec, ...]


def _num(value: float) -> int | float:
    """Formats whole floats as ints so emitted JSON stays compact and clean."""
    rounded = round(value, 6)
    return int(rounded) if rounded == int(rounded) else rounded


def _face_texel_size(size: tuple[float, float, float], face: str) -> tuple[int, int]:
    """Returns integer (width, height) in texels for `face` of a cube with model `size`."""
    w, h, d = (round(v * TEXELS_PER_UNIT) for v in size)
    if face in ("north", "south"):
        return w, h
    if face in ("east", "west"):
        return d, h
    return w, d


def pack_uvs(bones: tuple[BoneSpec, ...]) -> tuple[dict[tuple[int, int, str], FaceRect], int]:
    """Auto-packs all six faces of every cube with 1px bleed padding into 256x128."""
    items: list[tuple[int, int, str, int, int, int]] = []
    order = 0
    for b_idx, bone in enumerate(bones):
        for c_idx, cube in enumerate(bone.cubes):
            for face in FACES:
                w, h = _face_texel_size(cube.size, face)
                items.append((b_idx, c_idx, face, w, h, order))
                order += 1

    # Stable sort by padded height desc, padded width desc, original order asc.
    items.sort(key=lambda item: (-(item[4] + 2), -(item[3] + 2), item[5]))

    packed: dict[tuple[int, int, str], FaceRect] = {}
    x = 0
    y = 0
    row_h = 0
    for b_idx, c_idx, face, w, h, _ in items:
        pw, ph = w + 2, h + 2
        if x + pw > TEX_W:
            x = 0
            y += row_h
            row_h = 0
        if y + ph > TEX_H:
            raise ValueError(f"UV atlas overflow: needed y={y + ph} > {TEX_H}")
        packed[(b_idx, c_idx, face)] = FaceRect(
            bone_idx=b_idx,
            cube_idx=c_idx,
            face=face,
            w=w,
            h=h,
            u=x + 1,
            v=y + 1,
        )
        x += pw
        row_h = max(row_h, ph)
    used_h = y + row_h
    return packed, used_h


def build_geometry(
    spec: SpeciesSpec,
    packed: dict[tuple[int, int, str], FaceRect],
) -> dict:
    """Builds the Bedrock 1.12.0 geometry JSON structure for `spec`."""
    out_bones: list[dict] = []
    for b_idx, bone in enumerate(spec.bones):
        entry: dict = {"name": bone.name}
        if bone.parent is not None:
            entry["parent"] = bone.parent
        entry["pivot"] = [_num(v) for v in bone.pivot]
        if bone.cubes:
            out_cubes: list[dict] = []
            for c_idx, cube in enumerate(bone.cubes):
                origin = [
                    _num(cube.center[i] - cube.size[i] * 0.5)
                    for i in range(3)
                ]
                uv_map: dict[str, dict] = {}
                for face in FACES:
                    rect = packed[(b_idx, c_idx, face)]
                    uv_map[face] = {
                        "uv": [rect.u, rect.v],
                        "uv_size": [rect.w, rect.h],
                    }
                out_cubes.append({
                    "origin": origin,
                    "size": [_num(v) for v in cube.size],
                    "uv": uv_map,
                })
            entry["cubes"] = out_cubes
        out_bones.append(entry)

    return {
        "format_version": "1.12.0",
        "minecraft:geometry": [
            {
                "description": {
                    "identifier": f"geometry.horizon.{spec.name}",
                    "texture_width": TEX_W,
                    "texture_height": TEX_H,
                },
                "bones": out_bones,
            }
        ],
    }


def _jitter(color: tuple[int, int, int, int], rng: random.Random, amp: int = 4) -> tuple[int, int, int, int]:
    """Applies subtle per-texel low-contrast noise within +-amp RGB."""
    delta = rng.randint(-amp, amp)
    return (
        max(0, min(255, color[0] + delta)),
        max(0, min(255, color[1] + delta)),
        max(0, min(255, color[2] + delta)),
        255,
    )


def _ramp_lerp(ramp: Ramp, t: float) -> tuple[int, int, int, int]:
    """Smoothly interpolates along a soft 4-swatch ramp without harsh posterization."""
    t = clamp01(t)
    sw = ramp.swatches
    pos = t * (len(sw) - 1)
    i0 = min(len(sw) - 1, math.floor(pos))
    i1 = min(len(sw) - 1, i0 + 1)
    frac = pos - i0
    return mix(sw[i0], sw[i1], frac)


def _face_light_bias(face: str) -> float:
    """Returns a subtle upper-left lighting offset in ramp-space for a box face."""
    return {
        "up": 0.14,
        "north": 0.04,
        "west": 0.05,
        "east": -0.04,
        "south": -0.06,
        "down": -0.16,
    }[face]


def _fill_bleed(img: Image, rect: FaceRect) -> None:
    """Copies edge texels into the 1px bleed border around a packed UV face."""
    u, v, w, h = rect.u, rect.v, rect.w, rect.h
    for x in range(w):
        img.put(u + x, v - 1, img.px[v][u + x])
        img.put(u + x, v + h, img.px[v + h - 1][u + x])
    for y in range(h):
        img.put(u - 1, v + y, img.px[v + y][u])
        img.put(u + w, v + y, img.px[v + y][u + w - 1])
    img.put(u - 1, v - 1, img.px[v][u])
    img.put(u + w, v - 1, img.px[v][u + w - 1])
    img.put(u - 1, v + h, img.px[v + h - 1][u])
    img.put(u + w, v + h, img.px[v + h - 1][u + w - 1])


def _draw_tuft_base(
    buf: list[list[tuple[int, int, int, int]]],
    ramp: Ramp,
    face: str,
    rng: random.Random,
    base_t: float = 0.52,
    tuft_len: int = 4,
    vertical: bool = False,
) -> None:
    """Fills a face buffer with 3-6 texel fur/feather clusters and gentle upper-left lighting."""
    h = len(buf)
    w = len(buf[0])
    bias = _face_light_bias(face)
    for y in range(h):
        ny = y / max(1, h - 1) if h > 1 else 0.5
        for x in range(w):
            nx = x / max(1, w - 1) if w > 1 else 0.5
            # Upper-left light falloff plus subtle grouped tuft streaks.
            light = (0.5 - ny) * 0.14 + (0.5 - nx) * 0.08
            if vertical:
                cluster = ((x * 5 + (y // max(2, tuft_len)) * 3) % 7) / 6.0 - 0.5
            else:
                cluster = ((y * 5 + (x // max(2, tuft_len)) * 3) % 7) / 6.0 - 0.5
            # Keep ~70% of texels inside the middle two swatches [0.33..0.67].
            t = clamp01(base_t + bias + light + cluster * 0.14)
            if y == 0 and face in ("north", "south", "east", "west"):
                t = clamp01(t + 0.08)
            elif y == h - 1 and face in ("north", "south", "east", "west"):
                t = clamp01(t - 0.10)
            buf[y][x] = _ramp_lerp(ramp, t)

    # Paint a few soft 3-5 texel directional fur tufts before 1px noise.
    num_tufts = max(1, (w * h) // 18)
    for _ in range(num_tufts):
        tx = rng.randrange(w)
        ty = rng.randrange(h)
        length = rng.randint(3, max(3, min(6, (h if vertical else w))))
        shift = rng.choice((-0.11, 0.09))
        for k in range(length):
            px = tx if vertical else tx + k
            py = ty + k if vertical else ty
            if 0 <= px < w and 0 <= py < h:
                cur = buf[py][px]
                target = ramp.swatches[0] if shift < 0 else ramp.swatches[-1]
                buf[py][px] = mix(cur, target, abs(shift) * (1.0 - 0.15 * k))


def _paint_eye(
    buf: list[list[tuple[int, int, int, int]]],
    face: str,
    dark: tuple[int, int, int],
    highlight: tuple[int, int, int],
    y_frac: float = 0.36,
    ring_color: tuple[int, int, int] | None = None,
    under_spot: tuple[int, int, int] | None = None,
) -> None:
    """Places a 2x2 eye at the front 1/3 of a head side face with an upper-left warm glint."""
    h = len(buf)
    w = len(buf[0])
    # In voxel-ysm mesh.rs: west u1 is front (-Z); east u2 is front (-Z).
    if face == "west":
        ex = max(1, min(w - 3, round(w / 3.0) - 1))
    else:
        ex = max(1, min(w - 3, w - round(w / 3.0) - 1))
    ey = max(1, min(h - 2, round(h * y_frac)))
    if ey + 1 >= h:
        ey = max(0, h - 2)

    if ring_color is not None:
        for dy in range(-1, 3):
            for dx in range(-1, 3):
                px, py = ex + dx, ey + dy
                if 0 <= px < w and 0 <= py < h:
                    buf[py][px] = mix(buf[py][px], ring_color, 0.78)

    for dy in range(2):
        for dx in range(2):
            buf[ey + dy][ex + dx] = (*dark, 255)
    # Upper-left 1-texel warm highlight.
    buf[ey][ex] = (*highlight, 255)

    if under_spot is not None and ey + 2 < h:
        buf[ey + 2][ex] = (*under_spot, 255)
        if ex + 1 < w:
            buf[ey + 2][ex + 1] = mix(buf[ey + 2][ex + 1], under_spot, 0.7)


def _commit_face(
    img: Image,
    rect: FaceRect,
    buf: list[list[tuple[int, int, int, int]]],
    rng: random.Random,
    noise_amp: int = 4,
) -> None:
    """Writes a painted face buffer with subtle 1px noise and fills its 1px bleed border."""
    for y in range(rect.h):
        for x in range(rect.w):
            img.put(rect.u + x, rect.v + y, _jitter(buf[y][x], rng, noise_amp))
    _fill_bleed(img, rect)


def _paint_heron_wing(
    buf: list[list[tuple[int, int, int, int]]],
    body_ramp: Ramp,
    face: str,
    is_tip: bool,
    rng: random.Random,
) -> None:
    """Paints layered, organically varied heron wing feather rows instead of a uniform dot grid."""
    h = len(buf)
    w = len(buf[0])
    # Define layered covert and flight-feather tiers from top (shoulder) to bottom (wing edge).
    if is_tip:
        row_bounds = [(0, max(1, h // 2)), (max(1, h // 2), h)]
        row_tones = (0.34, 0.24)
    else:
        r1 = max(2, round(h * 0.34))
        r2 = max(r1 + 2, round(h * 0.68))
        row_bounds = [(0, r1), (r1, r2), (r2, h)]
        row_tones = (0.44, 0.52, 0.34)

    for r_idx, (y0, y1) in enumerate(row_bounds):
        rh = max(1, y1 - y0)
        base_tone = row_tones[r_idx]
        # Partition the row horizontally into irregular feather widths (3-5 texels) with per-feather variation.
        x = 0
        f_idx = 0
        while x < w:
            fw = rng.randint(3, 5)
            f_end = min(w, x + fw)
            f_tone = clamp01(base_tone + rng.uniform(-0.07, 0.08))
            tip_strength = rng.uniform(0.24, 0.44)
            # Slight front-to-back gradient: front is x=0 on west, x=w-1 on east.
            for fx in range(x, f_end):
                u_in_f = (fx - x) / max(1, f_end - x - 1) if (f_end - x) > 1 else 0.5
                front_frac = fx / max(1, w - 1) if face == "west" else (w - 1 - fx) / max(1, w - 1)
                for fy in range(y0, y1):
                    v_in_r = (fy - y0) / max(1, rh - 1) if rh > 1 else 0.5
                    # Soft shade transition along the feather vane + darker rear flight feathers.
                    t = clamp01(f_tone - front_frac * 0.09 + (0.5 - v_in_r) * 0.08)
                    col = _ramp_lerp(body_ramp, t)
                    # Subtle darker barb seam along one side of each feather vane.
                    if (fx == x and f_idx > 0) or (fy == y0 and r_idx > 0):
                        col = mix(col, body_ramp.swatches[0], 0.32 if fy == y0 else 0.18)
                    # Soft, slightly arched pale feather tip along the lower margin of each tier.
                    arch = 1.0 - abs(u_in_f - 0.5) * 1.4
                    if fy == y1 - 1 and arch > 0.25:
                        col = mix(col, body_ramp.swatches[3], tip_strength * arch)
                    elif fy == y1 - 2 and rh >= 3 and arch > 0.55:
                        col = mix(col, body_ramp.swatches[2], tip_strength * 0.45)
                    buf[fy][fx] = col
            x = f_end
            f_idx += 1


def _paint_sailbuck_mantle(
    buf: list[list[tuple[int, int, int, int]]],
    role: str,
    bone_name: str,
    c_idx: int,
    face: str,
    body_ramp: Ramp,
    mane_ramp: Ramp,
    rng: random.Random,
) -> None:
    """Paints Sailbuck dorsal mantle variants ('sail_plate', 'sail_fin', or 'sail_mane')."""
    h = len(buf)
    w = len(buf[0])
    if role == "sail_plate":
        # Variant A: narrow swept-back shoulder plates with light tawny edges and a thin dark stripe.
        _draw_tuft_base(buf, body_ramp, face, rng, base_t=0.56, tuft_len=3, vertical=True)
        if face == "up":
            for y in range(h):
                for x in range(w):
                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.80)
        elif face in ("east", "west"):
            # Bottom 2 texels (1.0 u) sit inside the torso; shade the exposed plate above.
            exposed_h = max(2, h - 2)
            for y in range(exposed_h):
                for x in range(w):
                    front_x = x if face == "west" else (w - 1 - x)
                    # Swept-back diagonal coordinate: rises toward the rear of each plate.
                    sweep = y - round(front_x * 0.35)
                    if y == 0 or (y == 1 and front_x == 0):
                        # Light tawny upper/leading edge.
                        buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.82)
                    elif sweep in (1, 2):
                        # Thin dark auburn stripe just inside the tawny rim.
                        buf[y][x] = mix(buf[y][x], mane_ramp.swatches[0], 0.78)
                    elif front_x == 0 and c_idx > 0:
                        # Subtle overlap seam at the leading edge of each subsequent plate.
                        buf[y][x] = mix(buf[y][x], mane_ramp.swatches[1], 0.45)
        elif face in ("north", "south"):
            for y in range(min(2, h)):
                for x in range(w):
                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.75)
            if h >= 4:
                for x in range(w):
                    buf[2][x] = mix(buf[2][x], mane_ramp.swatches[0], 0.65)
    elif role == "sail_fin":
        # Variant B: thin arched body-coloured furry fin with vertical darker rib stripes and pale rim.
        _draw_tuft_base(buf, body_ramp, face, rng, base_t=0.54, tuft_len=3, vertical=True)
        if face == "up":
            for y in range(h):
                for x in range(w):
                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.85)
        elif face in ("east", "west"):
            exposed_h = max(2, h - 2)
            for y in range(exposed_h):
                for x in range(w):
                    front_x = x if face == "west" else (w - 1 - x)
                    if y == 0:
                        # Crisp pale rim along the arched crest.
                        buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.84)
                    elif y == 1:
                        buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.36)
                    elif (front_x + c_idx) % 3 == 1:
                        # Vertical darker rib stripes below the pale crest rim.
                        buf[y][x] = mix(buf[y][x], mane_ramp.swatches[1], 0.56)
        elif face in ("north", "south"):
            for y in range(min(2, h)):
                for x in range(w):
                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.78)
    else:
        # Variant C ('sail_mane'): low mane tufts along neck and withers, dark auburn tips.
        _draw_tuft_base(buf, body_ramp, face, rng, base_t=0.46, tuft_len=3, vertical=True)
        if bone_name == "neck":
            # Neck tufts protrude backward (+Z); darken the outer rear tips.
            if face == "south":
                for y in range(h):
                    for x in range(w):
                        buf[y][x] = mix(buf[y][x], mane_ramp.swatches[0], 0.82)
            elif face in ("east", "west"):
                for y in range(h):
                    for x in range(w):
                        back_dist = (w - 1 - x) if face == "west" else x
                        if back_dist == 0:
                            buf[y][x] = mix(buf[y][x], mane_ramp.swatches[0], 0.82)
                        elif back_dist == 1:
                            buf[y][x] = mix(buf[y][x], mane_ramp.swatches[1], 0.52)
            elif face == "up":
                for y in range(h):
                    for x in range(w):
                        buf[y][x] = mix(buf[y][x], mane_ramp.swatches[0], 0.65)
        else:
            if face == "up":
                for y in range(h):
                    for x in range(w):
                        buf[y][x] = mix(buf[y][x], mane_ramp.swatches[0], 0.84)
            elif face in ("east", "west", "north", "south"):
                exposed_h = max(2, h - 2)
                for y in range(min(exposed_h, 3)):
                    tip_mix = 0.82 if y == 0 else (0.50 if y == 1 else 0.20)
                    for x in range(w):
                        buf[y][x] = mix(buf[y][x], mane_ramp.swatches[0], tip_mix)


def _paint_sailbuck(
    spec: SpeciesSpec,
    packed: dict[tuple[int, int, str], FaceRect],
) -> Image:
    """Paints the 256x128 skin for Sailbuck (seed 36101)."""
    rng = random.Random(spec.seed)
    img = Image(TEX_W, TEX_H, CLEAR)
    body_ramp = SAILBUCK_BODY_RAMP
    mane_ramp = SAILBUCK_MANE_RAMP
    hoof_ramp = SAILBUCK_HOOF_RAMP
    horn_ramp = SAILBUCK_HORN_RAMP
    belly = SAILBUCK_BELLY
    inner_ear = SAILBUCK_INNER_EAR
    eye_dark = SAILBUCK_EYE_DARK
    eye_glint = SAILBUCK_EYE_GLINT

    for b_idx, bone in enumerate(spec.bones):
        for c_idx, cube in enumerate(bone.cubes):
            for face in FACES:
                rect = packed[(b_idx, c_idx, face)]
                w, h = rect.w, rect.h
                buf = [[(0, 0, 0, 255)] * w for _ in range(h)]

                if cube.role in ("sail_plate", "sail_fin", "sail_mane"):
                    _paint_sailbuck_mantle(
                        buf, cube.role, bone.name, c_idx, face, body_ramp, mane_ramp, rng
                    )
                elif cube.role == "hoof":
                    _draw_tuft_base(buf, hoof_ramp, face, rng, base_t=0.38, tuft_len=2, vertical=True)
                    if face in ("north", "south", "east", "west") and h >= 3:
                        for x in range(w):
                            buf[0][x] = mix(buf[0][x], body_ramp.swatches[1], 0.45)
                elif cube.role == "horn":
                    _draw_tuft_base(buf, horn_ramp, face, rng, base_t=0.45, tuft_len=2, vertical=True)
                    # Subtle horizontal keratin ridges along antelope horns.
                    if face in ("north", "south", "east", "west"):
                        for y in range(0, h, 2):
                            for x in range(w):
                                buf[y][x] = mix(buf[y][x], horn_ramp.swatches[0], 0.35)
                elif cube.role == "tail_tuft":
                    # Dark auburn antelope tail tuft hanging from the tip of the tail.
                    _draw_tuft_base(buf, mane_ramp, face, rng, base_t=0.24, tuft_len=3, vertical=True)
                    if face == "down":
                        for y in range(h):
                            for x in range(w):
                                buf[y][x] = mix(buf[y][x], mane_ramp.swatches[0], 0.65)
                    elif face == "up":
                        for y in range(h):
                            for x in range(w):
                                buf[y][x] = mix(buf[y][x], body_ramp.swatches[1], 0.40)
                    else:
                        for x in range(w):
                            buf[0][x] = mix(buf[0][x], body_ramp.swatches[1], 0.35)
                        for y in range(max(0, h - 2), h):
                            for x in range(w):
                                buf[y][x] = mix(buf[y][x], mane_ramp.swatches[0], 0.55)
                else:
                    is_leg = bone.name.startswith(("fore_", "hind_"))
                    base_t = 0.44 if cube.role == "joint" else (0.48 if is_leg else 0.54)
                    _draw_tuft_base(
                        buf,
                        body_ramp,
                        face,
                        rng,
                        base_t=base_t,
                        tuft_len=3 if is_leg else 4,
                        vertical=is_leg or bone.name == "neck",
                    )

                    # Creamy-white belly, deep chest front, and broken diagonal pale shoulder bands.
                    if bone.name == "body":
                        if face == "down":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], belly, 0.85)
                        elif face in ("west", "east"):
                            # Align pale belly line smoothly across chest (0), mid-rib (1), and haunches (2).
                            belly_start = (0.67, 0.75, 0.78)[c_idx]
                            for y in range(h):
                                if y >= round(h * belly_start):
                                    blend = clamp01((y - h * (belly_start - 0.04)) / max(1.0, h * 0.25))
                                    for x in range(w):
                                        buf[y][x] = mix(buf[y][x], belly, blend * 0.85)
                            # Three broken pale diagonal bands: two across deep chest, one across mid-rib.
                            band_starts = (0.24, 0.66) if c_idx == 0 else ((0.22,) if c_idx == 1 else ())
                            for band_idx, start_frac in enumerate(band_starts):
                                for step in range(round(h * 0.50)):
                                    fy = 1 + step
                                    fx_front = round(w * start_frac) + round(step * 0.50)
                                    if step == round(h * 0.24) + (band_idx % 2):
                                        continue
                                    px = fx_front if face == "west" else (w - 1 - fx_front)
                                    for dx in (0, 1):
                                        qx = px + (dx if face == "west" else -dx)
                                        if 0 <= qx < w and 0 <= fy < round(h * 0.64):
                                            buf[fy][qx] = mix(buf[fy][qx], body_ramp.swatches[-1], 0.82)
                        elif face == "up":
                            mid_x = w // 2
                            for y in range(h):
                                for dx in (-1, 0):
                                    if 0 <= mid_x + dx < w:
                                        buf[y][mid_x + dx] = mix(buf[y][mid_x + dx], body_ramp.swatches[1], 0.45)
                            # On `up`, bottom (y near h-1) is front (-Z); match chest and mid-rib band positions.
                            band_ys = (0.68, 0.26) if c_idx == 0 else ((0.62,) if c_idx == 1 else ())
                            for start_frac in band_ys:
                                by = round(h * start_frac)
                                for x in range(1, w - 1):
                                    if abs(x - mid_x) <= 1:
                                        continue
                                    for dy in (0, 1):
                                        if 0 <= by + dy < h:
                                            buf[by + dy][x] = mix(buf[by + dy][x], body_ramp.swatches[-1], 0.72)
                        elif face == "north" and c_idx == 0:
                            for y in range(round(h * 0.45), h):
                                for x in range(1, max(1, w - 1)):
                                    buf[y][x] = mix(buf[y][x], belly, 0.76)

                    elif bone.name == "neck":
                        if face == "north":
                            for y in range(h):
                                for x in range(1, max(1, w - 1)):
                                    buf[y][x] = mix(buf[y][x], belly, 0.62)
                        elif face == "south":
                            # Mane ridge continuation along the back of the neck.
                            mid_x = w // 2
                            for y in range(h):
                                for dx in (-1, 0):
                                    if 0 <= mid_x + dx < w:
                                        buf[y][mid_x + dx] = mix(buf[y][mid_x + dx], mane_ramp.swatches[1], 0.65)

                    elif bone.name == "head" and c_idx == 0:
                        if face in ("west", "east"):
                            _paint_eye(buf, face, eye_dark, eye_glint, y_frac=0.32)
                        elif face == "north":
                            mid_x = w // 2
                            for y in range(1, max(2, h - 1)):
                                for dx in (-1, 0):
                                    if 0 <= mid_x + dx < w:
                                        buf[y][mid_x + dx] = mix(buf[y][mid_x + dx], body_ramp.swatches[-1], 0.55)

                    elif bone.name == "head" and c_idx == 1:
                        # Tapered antelope nose bridge: pale dorsal blaze and soft cheek transition.
                        if face == "up":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.45)
                        elif face in ("west", "east"):
                            for y in range(max(0, h - 1), h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], belly, 0.35)

                    elif bone.name == "head" and c_idx == 2:
                        # Fine pointed muzzle tip: pale bridge and creamy front tip.
                        if face == "up":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[-1], 0.50)
                        elif face == "north":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], belly, 0.60)
                        elif face in ("west", "east"):
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], belly, 0.35)

                    elif bone.name == "jaw":
                        for y in range(h):
                            for x in range(w):
                                buf[y][x] = mix(buf[y][x], belly, 0.72)

                    elif bone.name in ("ear_l", "ear_r"):
                        if face == "north":
                            x_range = range(1, w - 1) if w >= 3 else range(w)
                            for y in range(1, max(1, h - 1)):
                                for x in x_range:
                                    buf[y][x] = mix(buf[y][x], inner_ear, 0.85)
                        elif face == "up":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[0], 0.35)

                    elif bone.name == "tail":
                        # Body-coloured dorsal surface with a pale underside that flashes when raised.
                        if face == "down":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], belly, 0.85)
                        elif face == "north":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], belly, 0.70)
                        elif face in ("east", "west"):
                            for x in range(w):
                                buf[h - 1][x] = mix(buf[h - 1][x], belly, 0.72)

                _commit_face(img, rect, buf, rng, noise_amp=4)

    return img


def _paint_hazelcurl(
    spec: SpeciesSpec,
    packed: dict[tuple[int, int, str], FaceRect],
) -> Image:
    """Paints the 256x128 skin for Hazelcurl (seed 36102)."""
    rng = random.Random(spec.seed)
    img = Image(TEX_W, TEX_H, CLEAR)
    body_ramp = HAZELCURL_BODY_RAMP
    paw_ramp = HAZELCURL_PAW_RAMP
    apricot = HAZELCURL_APRICOT
    tail_cream = HAZELCURL_TAIL_CREAM
    band_dark = HAZELCURL_BAND_DARK
    eye_dark = HAZELCURL_EYE_DARK
    eye_glint = HAZELCURL_EYE_GLINT
    nose_dark = HAZELCURL_NOSE_DARK

    for b_idx, bone in enumerate(spec.bones):
        for c_idx, cube in enumerate(bone.cubes):
            for face in FACES:
                rect = packed[(b_idx, c_idx, face)]
                w, h = rect.w, rect.h
                buf = [[(0, 0, 0, 255)] * w for _ in range(h)]

                if cube.role == "paw":
                    _draw_tuft_base(buf, paw_ramp, face, rng, base_t=0.38, tuft_len=2, vertical=False)
                else:
                    is_tail = bone.name.startswith("tail_")
                    _draw_tuft_base(
                        buf,
                        body_ramp,
                        face,
                        rng,
                        base_t=0.50 if not is_tail else 0.54,
                        tuft_len=3,
                        vertical=bone.name in ("fore_l", "fore_r", "hind_l", "hind_r"),
                    )

                    if bone.name == "body":
                        if face == "down":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], apricot, 0.80)
                        elif face in ("west", "east"):
                            for y in range(round(h * 0.70), h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], apricot, 0.72)
                        elif face == "north":
                            for y in range(round(h * 0.45), h):
                                for x in range(1, max(1, w - 1)):
                                    buf[y][x] = mix(buf[y][x], apricot, 0.78)

                    elif bone.name == "head" and c_idx == 0:
                        if face in ("west", "east"):
                            # Pale apricot lower cheek extending toward the muzzle.
                            for y in range(round(h * 0.55), h):
                                for x in range(w):
                                    front_dist = x if face == "west" else (w - 1 - x)
                                    if front_dist < round(w * 0.65):
                                        buf[y][x] = mix(buf[y][x], apricot, 0.76)
                            _paint_eye(
                                buf,
                                face,
                                eye_dark,
                                eye_glint,
                                y_frac=0.32,
                                ring_color=apricot,
                            )
                        elif face == "north":
                            # Pale cheeks on left/right lower face so face reads clearly against ears.
                            for y in range(round(h * 0.45), h):
                                for x in range(w):
                                    if x <= 2 or x >= w - 3:
                                        buf[y][x] = mix(buf[y][x], apricot, 0.78)
                            # Subtle chestnut crown bridge.
                            for y in range(min(2, h)):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[1], 0.45)

                    elif bone.name == "head" and c_idx == 1:
                        # Longer fox-like muzzle with pale apricot cheeks and dark nose tip.
                        for y in range(h):
                            for x in range(w):
                                buf[y][x] = mix(buf[y][x], apricot, 0.65)
                        if face == "up":
                            # Warm chestnut bridge along the top of the snout.
                            for y in range(h):
                                for x in range(1, max(1, w - 1)):
                                    buf[y][x] = mix(buf[y][x], body_ramp.swatches[2], 0.55)
                        elif face == "north":
                            mid_x = w // 2
                            nose_xs = (mid_x,) if w % 2 == 1 else (mid_x - 1, mid_x)
                            for nx in nose_xs:
                                if 0 <= nx < w:
                                    buf[0][nx] = (*nose_dark, 255)
                                    if h > 1:
                                        buf[1][nx] = mix(buf[1][nx], nose_dark, 0.7)

                    elif bone.name == "jaw":
                        for y in range(h):
                            for x in range(w):
                                buf[y][x] = mix(buf[y][x], apricot, 0.80)

                    elif bone.name in ("ear_l", "ear_r"):
                        # Distinct dark rim + pale inner ear so ears never merge into the head block.
                        if face == "north":
                            for y in range(h):
                                for x in range(w):
                                    if y == 0 or x == 0 or x == w - 1:
                                        buf[y][x] = mix(buf[y][x], band_dark, 0.75)
                                    else:
                                        buf[y][x] = mix(buf[y][x], apricot, 0.85)
                        elif face in ("up", "east", "west"):
                            for y in range(min(2, h)):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], band_dark, 0.65)

                    elif bone.name == "tail_base":
                        # Unclosed dark band across top and sides in the exposed forward half (open on down).
                        if face in ("west", "east"):
                            bx = round(w * 0.28) if face == "west" else round(w * 0.72) - 1
                            for y in range(round(h * 0.80)):
                                for dx in (0, 1):
                                    if 0 <= bx + dx < w:
                                        buf[y][bx + dx] = mix(buf[y][bx + dx], band_dark, 0.85)
                        elif face == "up":
                            # On `up`, v2 (bottom) is front (-Z); place band in exposed forward zone.
                            by = round(h * 0.68)
                            for dy in (-1, 0):
                                if 0 <= by + dy < h:
                                    for x in range(w):
                                        buf[by + dy][x] = mix(buf[by + dy][x], band_dark, 0.85)

                    elif bone.name == "tail_mid":
                        # Unclosed dark band across top and sides of the full brush (open on down).
                        if face in ("west", "east"):
                            bx = round(w * 0.48) if face == "west" else round(w * 0.52) - 1
                            for y in range(round(h * 0.80)):
                                for dx in (0, 1):
                                    if 0 <= bx + dx < w:
                                        buf[y][bx + dx] = mix(buf[y][bx + dx], band_dark, 0.85)
                        elif face == "up":
                            by = round(h * 0.50)
                            for dy in (-1, 0):
                                if 0 <= by + dy < h:
                                    for x in range(w):
                                        buf[by + dy][x] = mix(buf[by + dy][x], band_dark, 0.85)

                    elif bone.name == "tail_tip":
                        if c_idx == 1:
                            # Tip cube finishes in warm cream #F0C991.
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], tail_cream, 0.88)
                        else:
                            # Tapering brush grades smoothly from chestnut at base (-Z) to #F0C991 toward rear/top (+Z).
                            for y in range(h):
                                for x in range(w):
                                    if face == "west":
                                        t = x / max(1, w - 1)
                                    elif face == "east":
                                        t = 1.0 - x / max(1, w - 1)
                                    elif face == "up":
                                        t = 1.0 - y / max(1, h - 1)
                                    elif face == "down":
                                        t = y / max(1, h - 1)
                                    elif face == "south":
                                        t = 1.0
                                    else:
                                        t = 0.0
                                    if t > 0.35:
                                        blend = clamp01((t - 0.35) / 0.55)
                                        buf[y][x] = mix(buf[y][x], tail_cream, blend * 0.88)

                _commit_face(img, rect, buf, rng, noise_amp=4)

    return img


def _paint_reedheron(
    spec: SpeciesSpec,
    packed: dict[tuple[int, int, str], FaceRect],
) -> Image:
    """Paints the 256x128 skin for Reed Heron (seed 36103)."""
    rng = random.Random(spec.seed)
    img = Image(TEX_W, TEX_H, CLEAR)
    body_ramp = REEDHERON_BODY_RAMP
    crest_ramp = REEDHERON_CREST_RAMP
    leg_ramp = REEDHERON_LEG_RAMP
    bill_base = REEDHERON_BILL_BASE
    bill_tip = REEDHERON_BILL_TIP
    chest_cream = REEDHERON_CHEST_CREAM
    eye_dark = REEDHERON_EYE_DARK
    eye_glint = REEDHERON_EYE_GLINT
    cheek_spot = REEDHERON_CHEEK_SPOT

    for b_idx, bone in enumerate(spec.bones):
        for c_idx, cube in enumerate(bone.cubes):
            for face in FACES:
                rect = packed[(b_idx, c_idx, face)]
                w, h = rect.w, rect.h
                buf = [[(0, 0, 0, 255)] * w for _ in range(h)]

                if bone.name == "crest":
                    _draw_tuft_base(buf, crest_ramp, face, rng, base_t=0.46 if c_idx == 0 else 0.56, tuft_len=3, vertical=False)
                elif bone.name == "bill":
                    # Long thin dagger bill transitioning smoothly from #BC773D to #DEB05D.
                    for y in range(h):
                        for x in range(w):
                            if face == "west":
                                along = 1.0 - x / max(1, w - 1)
                            elif face == "east":
                                along = x / max(1, w - 1)
                            elif face == "up":
                                along = y / max(1, h - 1)
                            elif face == "down":
                                along = 1.0 - y / max(1, h - 1)
                            elif face == "north":
                                along = 1.0
                            else:
                                along = 0.0
                            t = (0.0 + along * 0.55) if c_idx == 0 else (0.55 + along * 0.45)
                            col = mix(bill_base, bill_tip, clamp01(t))
                            if face == "up":
                                col = mix(col, (250, 232, 175), 0.16)
                            elif face == "down":
                                col = mix(col, (120, 74, 36), 0.22)
                            buf[y][x] = col
                elif bone.name.startswith(("leg_", "shin_")):
                    _draw_tuft_base(buf, leg_ramp, face, rng, base_t=0.45, tuft_len=2, vertical=True)
                elif bone.name == "tail":
                    _draw_tuft_base(buf, body_ramp, face, rng, base_t=0.22, tuft_len=3, vertical=False)
                    # Subtle feather shaft lines along the dark slate tail.
                    for y in range(h):
                        for x in range(w):
                            if face == "up" and x % 2 == 1:
                                buf[y][x] = mix(buf[y][x], body_ramp.swatches[1], 0.40)
                elif bone.name in ("wing_l", "wing_r", "tip_l", "tip_r"):
                    _draw_tuft_base(buf, body_ramp, face, rng, base_t=0.42, tuft_len=3, vertical=False)
                    is_outer = (
                        (bone.name in ("wing_l", "tip_l") and face == "west")
                        or (bone.name in ("wing_r", "tip_r") and face == "east")
                    )
                    if is_outer:
                        _paint_heron_wing(buf, body_ramp, face, bone.name.startswith("tip_"), rng)
                else:
                    _draw_tuft_base(
                        buf,
                        body_ramp,
                        face,
                        rng,
                        base_t=0.52,
                        tuft_len=3,
                        vertical=bone.name in ("neck", "neck_tip"),
                    )

                    if bone.name == "body":
                        if face in ("north", "down"):
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], chest_cream, 0.85)
                        elif face in ("west", "east"):
                            for y in range(round(h * 0.65), h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], chest_cream, 0.72)

                    elif bone.name in ("neck", "neck_tip"):
                        if face == "north":
                            for y in range(h):
                                for x in range(w):
                                    buf[y][x] = mix(buf[y][x], chest_cream, 0.80)
                        elif face in ("west", "east"):
                            for y in range(h):
                                for x in range(w):
                                    front_half = (x < max(1, w // 2)) if face == "west" else (x >= w - max(1, w // 2))
                                    if front_half:
                                        buf[y][x] = mix(buf[y][x], chest_cream, 0.58)

                    elif bone.name == "head":
                        if face in ("west", "east"):
                            _paint_eye(
                                buf,
                                face,
                                eye_dark,
                                eye_glint,
                                y_frac=0.25,
                                under_spot=cheek_spot,
                            )
                        elif face == "up":
                            # Subtle teal crown tint leading into the flowing occipital crest plumes.
                            for y in range(h):
                                for x in range(1, max(1, w - 1)):
                                    buf[y][x] = mix(buf[y][x], crest_ramp.swatches[1], 0.42)

                _commit_face(img, rect, buf, rng, noise_amp=3)

    return img


SAIL_VARIANTS = ("a", "b", "c")


def build_sailbuck(sail_variant: str = "a") -> SpeciesSpec:
    """Builds the Sailbuck species spec with the requested dorsal sail variant ('a', 'b', or 'c')."""
    if sail_variant not in SAIL_VARIANTS:
        raise ValueError(f"unknown sail variant {sail_variant!r}; expected one of {SAIL_VARIANTS}")

    # Dorsal mantle cubes (bottom 1.0u buried below top line Y=14.0) and optional neck mane tufts.
    extra_neck_cubes: tuple[CubeSpec, ...] = ()
    if sail_variant == "a":
        # Variant A: 4 thin (0.5u) swept-back overlapping plates over shoulders/withers only.
        mantle_pivot = (0, 13.75, -2.75)
        mantle_cubes = (
            CubeSpec((0, 14.25, -5.25), (0.5, 2.5, 1.5), role="sail_plate"),
            CubeSpec((0, 14.75, -3.5), (0.5, 3.5, 2.0), role="sail_plate"),
            CubeSpec((0, 14.5, -1.75), (0.5, 3.0, 1.5), role="sail_plate"),
            CubeSpec((0, 14.25, -0.25), (0.5, 2.5, 1.5), role="sail_plate"),
        )
    elif sail_variant == "b":
        # Variant B: single thin (0.5u) arched furry fin over the front half of the back.
        mantle_pivot = (0, 13.75, -2.5)
        mantle_cubes = (
            CubeSpec((0, 14.0, -6.25), (0.5, 2.0, 1.0), role="sail_fin"),
            CubeSpec((0, 14.5, -4.75), (0.5, 3.0, 2.0), role="sail_fin"),
            CubeSpec((0, 14.75, -2.75), (0.5, 3.5, 2.0), role="sail_fin"),
            CubeSpec((0, 14.5, -0.75), (0.5, 3.0, 2.0), role="sail_fin"),
            CubeSpec((0, 14.0, 1.0), (0.5, 2.0, 1.5), role="sail_fin"),
        )
    else:
        # Variant C: low dark-tipped mane tufts from back of head down neck to mid-back.
        mantle_pivot = (0, 13.75, -1.75)
        mantle_cubes = (
            CubeSpec((0, 14.25, -4.5), (0.5, 2.5, 2.0), role="sail_mane"),
            CubeSpec((0, 14.0, -2.5), (0.5, 2.0, 2.0), role="sail_mane"),
            CubeSpec((0, 14.0, -0.5), (0.5, 2.0, 2.0), role="sail_mane"),
            CubeSpec((0, 14.0, 1.25), (0.5, 2.0, 1.5), role="sail_mane"),
        )
        extra_neck_cubes = (
            CubeSpec((0, 17.25, -7.75), (0.5, 2.5, 1.5), role="sail_mane"),
            CubeSpec((0, 14.5, -6.5), (0.5, 3.0, 1.5), role="sail_mane"),
        )

    return SpeciesSpec(
        name="sailbuck",
        seed=36101,
        bones=(
            BoneSpec("root", None, (0, 0, 0)),
            BoneSpec(
                "body",
                "root",
                (0, 11.5, 0),
                (
                    # Deep chest, short transitional mid-rib, and narrower tucked haunches with flush Y=14.0 top.
                    CubeSpec((0, 11.0, -4.0), (5.5, 6.0, 7.5)),
                    CubeSpec((0, 11.25, 1.0), (5.0, 5.5, 2.5)),
                    CubeSpec((0, 11.75, 5.5), (4.5, 4.5, 6.5)),
                ),
            ),
            BoneSpec("mantle", "body", mantle_pivot, mantle_cubes),
            BoneSpec(
                "neck",
                "body",
                (0, 12.75, -7.25),
                (
                    CubeSpec((0, 14.25, -8.25), (3.0, 4.0, 3.0)),
                    CubeSpec((0, 17.0, -9.25), (2.5, 3.5, 2.5)),
                    *extra_neck_cubes,
                ),
            ),
            BoneSpec(
                "head",
                "neck",
                (0, 18.25, -9.75),
                (
                    CubeSpec((0, 18.75, -11.25), (2.0, 2.5, 4.0)),
                    CubeSpec((0, 18.25, -14.0), (1.5, 1.5, 1.5)),
                    CubeSpec((0, 18.0, -15.5), (1.0, 1.0, 1.5)),
                    CubeSpec((0.5, 20.75, -10.5), (0.5, 2.0, 0.5), role="horn"),
                    CubeSpec((0.75, 21.75, -9.75), (0.5, 1.5, 1.0), role="horn"),
                    CubeSpec((-0.5, 20.75, -10.5), (0.5, 2.0, 0.5), role="horn"),
                    CubeSpec((-0.75, 21.75, -9.75), (0.5, 1.5, 1.0), role="horn"),
                ),
            ),
            BoneSpec("jaw", "head", (0, 17.5, -12.75), (CubeSpec((0, 17.25, -14.25), (1.0, 0.5, 3.0)),)),
            BoneSpec("ear_l", "head", (1.0, 19.5, -10.25), (CubeSpec((1.5, 20.5, -10.0), (1.0, 2.0, 0.5)),)),
            BoneSpec("ear_r", "head", (-1.0, 19.5, -10.25), (CubeSpec((-1.5, 20.5, -10.0), (1.0, 2.0, 0.5)),)),
            BoneSpec(
                "tail",
                "body",
                (0, 13.5, 8.5),
                (
                    CubeSpec((0, 13.0, 9.25), (1.5, 1.5, 2.0)),
                    CubeSpec((0, 12.25, 10.75), (1.0, 1.5, 2.0)),
                    CubeSpec((0, 10.5, 12.0), (1.0, 2.0, 1.5), role="tail_tuft"),
                ),
            ),
            BoneSpec(
                "fore_l",
                "body",
                (1.75, 10.0, -5.5),
                (
                    CubeSpec((1.75, 7.75, -5.5), (1.5, 5.0, 2.0)),
                    CubeSpec((1.75, 5.0, -5.625), (1.0, 1.0, 1.5), role="joint"),
                ),
            ),
            BoneSpec(
                "fore_l_shin",
                "fore_l",
                (1.75, 5.0, -5.5),
                (
                    CubeSpec((1.75, 3.0, -5.5), (0.5, 4.0, 1.0)),
                    CubeSpec((1.75, 0.5, -5.75), (1.0, 1.0, 1.5), role="hoof"),
                ),
            ),
            BoneSpec(
                "fore_r",
                "body",
                (-1.75, 10.0, -5.5),
                (
                    CubeSpec((-1.75, 7.75, -5.5), (1.5, 5.0, 2.0)),
                    CubeSpec((-1.75, 5.0, -5.625), (1.0, 1.0, 1.5), role="joint"),
                ),
            ),
            BoneSpec(
                "fore_r_shin",
                "fore_r",
                (-1.75, 5.0, -5.5),
                (
                    CubeSpec((-1.75, 3.0, -5.5), (0.5, 4.0, 1.0)),
                    CubeSpec((-1.75, 0.5, -5.75), (1.0, 1.0, 1.5), role="hoof"),
                ),
            ),
            BoneSpec(
                "hind_l",
                "body",
                (1.5, 10.75, 6.0),
                (
                    CubeSpec((1.375, 8.5, 6.0), (1.5, 5.5, 2.5)),
                    CubeSpec((1.5, 5.25, 6.375), (1.0, 1.5, 1.5), role="joint"),
                ),
            ),
            BoneSpec(
                "hind_l_shin",
                "hind_l",
                (1.5, 5.25, 6.25),
                (
                    CubeSpec((1.5, 3.25, 6.0), (0.5, 4.5, 1.0)),
                    CubeSpec((1.5, 0.5, 5.75), (1.0, 1.0, 1.5), role="hoof"),
                ),
            ),
            BoneSpec(
                "hind_r",
                "body",
                (-1.5, 10.75, 6.0),
                (
                    CubeSpec((-1.375, 8.5, 6.0), (1.5, 5.5, 2.5)),
                    CubeSpec((-1.5, 5.25, 6.375), (1.0, 1.5, 1.5), role="joint"),
                ),
            ),
            BoneSpec(
                "hind_r_shin",
                "hind_r",
                (-1.5, 5.25, 6.25),
                (
                    CubeSpec((-1.5, 3.25, 6.0), (0.5, 4.5, 1.0)),
                    CubeSpec((-1.5, 0.5, 5.75), (1.0, 1.0, 1.5), role="hoof"),
                ),
            ),
        ),
    )


SAILBUCK = build_sailbuck("a")

HAZELCURL = SpeciesSpec(
    name="hazelcurl",
    seed=36102,
    bones=(
        BoneSpec("root", None, (0, 0, 0)),
        BoneSpec("body", "root", (0, 4.75, 0), (CubeSpec((0, 4.75, 0.0), (4.0, 3.5, 7.0)),)),
        BoneSpec(
            "head",
            "body",
            (0, 5.5, -3.0),
            (
                CubeSpec((0, 5.75, -4.5), (3.5, 3.0, 3.5)),
                CubeSpec((0, 5.25, -6.75), (1.5, 1.0, 2.0)),
            ),
        ),
        BoneSpec("jaw", "head", (0, 4.75, -5.75), (CubeSpec((0, 4.5, -7.0), (1.5, 0.5, 1.5)),)),
        BoneSpec("ear_l", "head", (1.25, 7.0, -4.25), (CubeSpec((1.25, 7.75, -4.25), (1.5, 2.0, 1.0)),)),
        BoneSpec("ear_r", "head", (-1.25, 7.0, -4.25), (CubeSpec((-1.25, 7.75, -4.25), (1.5, 2.0, 1.0)),)),
        # Big bushy fox tail extending behind the rump with a gentle upward curl at the cream tip.
        BoneSpec("tail_base", "body", (0, 5.25, 3.25), (CubeSpec((0, 5.125, 4.75), (2.5, 2.5, 3.0)),)),
        BoneSpec("tail_mid", "tail_base", (0, 5.25, 5.75), (CubeSpec((0, 5.5, 7.25), (3.0, 3.0, 3.5)),)),
        BoneSpec(
            "tail_tip",
            "tail_mid",
            (0, 6.0, 8.5),
            (
                CubeSpec((0, 6.5, 9.25), (2.5, 2.5, 2.5)),
                CubeSpec((0, 8.0, 9.5), (2.0, 1.5, 1.5)),
            ),
        ),
        BoneSpec(
            "fore_l",
            "body",
            (1.25, 3.75, -2.5),
            (
                CubeSpec((1.25, 2.25, -2.5), (1.0, 3.5, 1.0)),
                CubeSpec((1.25, 0.25, -3.0), (1.0, 0.5, 1.5), role="paw"),
            ),
        ),
        BoneSpec(
            "fore_r",
            "body",
            (-1.25, 3.75, -2.5),
            (
                CubeSpec((-1.25, 2.25, -2.5), (1.0, 3.5, 1.0)),
                CubeSpec((-1.25, 0.25, -3.0), (1.0, 0.5, 1.5), role="paw"),
            ),
        ),
        BoneSpec(
            "hind_l",
            "body",
            (1.25, 3.75, 2.5),
            (
                CubeSpec((1.25, 2.25, 2.5), (1.0, 3.5, 1.5)),
                CubeSpec((1.25, 0.25, 2.0), (1.0, 0.5, 1.5), role="paw"),
            ),
        ),
        BoneSpec(
            "hind_r",
            "body",
            (-1.25, 3.75, 2.5),
            (
                CubeSpec((-1.25, 2.25, 2.5), (1.0, 3.5, 1.5)),
                CubeSpec((-1.25, 0.25, 2.0), (1.0, 0.5, 1.5), role="paw"),
            ),
        ),
    ),
)

REEDHERON = SpeciesSpec(
    name="reedheron",
    seed=36103,
    bones=(
        BoneSpec("root", None, (0, 0, 0)),
        BoneSpec("body", "root", (0, 8.25, 0), (CubeSpec((0, 8.75, 0.25), (3.0, 3.0, 6.0)),)),
        BoneSpec("neck", "body", (0, 9.25, -2.5), (CubeSpec((0, 10.5, -3.5), (1.0, 3.0, 1.5)),)),
        BoneSpec(
            "neck_tip",
            "neck",
            (0, 11.75, -3.5),
            (
                CubeSpec((0, 12.75, -2.75), (0.75, 2.5, 1.0)),
                CubeSpec((0, 13.75, -3.75), (1.0, 1.5, 1.0)),
            ),
        ),
        BoneSpec("head", "neck_tip", (0, 14.25, -3.5), (CubeSpec((0, 14.25, -4.25), (1.5, 2.0, 2.5)),)),
        BoneSpec(
            "bill",
            "head",
            (0, 14.25, -5.5),
            (
                CubeSpec((0, 14.25, -6.75), (0.5, 0.5, 2.5)),
                CubeSpec((0, 14.25, -9.0), (0.5, 0.5, 2.0)),
            ),
        ),
        BoneSpec(
            "crest",
            "head",
            (0, 15.0, -3.25),
            (
                CubeSpec((0, 15.25, -2.5), (1.0, 0.5, 2.0)),
                CubeSpec((0, 15.0, -1.0), (0.5, 0.5, 1.5)),
            ),
        ),
        BoneSpec("tail", "body", (0, 9.0, 3.0), (CubeSpec((0, 8.75, 4.0), (2.0, 1.0, 2.5)),)),
        BoneSpec("wing_l", "body", (1.5, 9.75, -1.5), (CubeSpec((1.75, 8.75, 0.25), (0.5, 2.5, 5.0)),)),
        BoneSpec("tip_l", "wing_l", (1.75, 8.5, 2.25), (CubeSpec((1.625, 8.5, 3.25), (0.5, 1.5, 2.5)),)),
        BoneSpec("leg_l", "body", (0.75, 7.5, 0.25), (CubeSpec((0.75, 6.0, 0.25), (0.5, 4.0, 0.5)),)),
        BoneSpec(
            "shin_l",
            "leg_l",
            (0.75, 4.0, 0.25),
            (
                CubeSpec((0.75, 2.25, 0.25), (0.5, 3.5, 0.5)),
                CubeSpec((0.75, 0.25, -0.5), (1.0, 0.5, 1.5)),
            ),
        ),
        BoneSpec("wing_r", "body", (-1.5, 9.75, -1.5), (CubeSpec((-1.75, 8.75, 0.25), (0.5, 2.5, 5.0)),)),
        BoneSpec("tip_r", "wing_r", (-1.75, 8.5, 2.25), (CubeSpec((-1.625, 8.5, 3.25), (0.5, 1.5, 2.5)),)),
        BoneSpec("leg_r", "body", (-0.75, 7.5, 0.25), (CubeSpec((-0.75, 6.0, 0.25), (0.5, 4.0, 0.5)),)),
        BoneSpec(
            "shin_r",
            "leg_r",
            (-0.75, 4.0, 0.25),
            (
                CubeSpec((-0.75, 2.25, 0.25), (0.5, 3.5, 0.5)),
                CubeSpec((-0.75, 0.25, -0.5), (1.0, 0.5, 1.5)),
            ),
        ),
    ),
)

SPECIES = (
    (SAILBUCK, _paint_sailbuck),
    (HAZELCURL, _paint_hazelcurl),
    (REEDHERON, _paint_reedheron),
)


def write(assets: str | Path, sail_variant: str = "a") -> None:
    """Generates deterministic body.geo.json and skin.png files for all three wildlife species."""
    root = Path(assets) / "wildlife"
    species_list = (
        SPECIES
        if sail_variant == "a"
        else ((build_sailbuck(sail_variant), _paint_sailbuck), *SPECIES[1:])
    )
    for spec, painter in species_list:
        out_dir = root / spec.name
        out_dir.mkdir(parents=True, exist_ok=True)
        packed, used_h = pack_uvs(spec.bones)
        geo = build_geometry(spec, packed)
        geo_path = out_dir / "body.geo.json"
        geo_path.write_text(json.dumps(geo, indent=2) + "\n", encoding="utf-8")
        skin = painter(spec, packed)
        skin.write(str(out_dir / "skin.png"))
        print(f"wrote wildlife/{spec.name}/ (used_h={used_h}px)")
