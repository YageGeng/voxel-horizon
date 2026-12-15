"""Per-species biome-tinted leaf textures and grass-top turf variants."""
import itertools
import math
import random

from canvas import EDGE, Field, Image, Ramp, clamp01
from woodland import SWATCHES

N = EDGE
# Grass block base tint from assets/content/data/horizon/block/grass.json.
TURF_TINT = (55, 129, 58)
# Upper-left light direction (normalized) used for shading every leaf and blade.
LIGHT_X, LIGHT_Y = -0.7071, -0.7071


def species_ramp(tint, stops=(0.76, 0.82, 0.88, 0.93, 0.97, 1.00)):
    """Derive a soft grey ramp from `tint` via `Ramp.grey_for` so biome tinting restores it."""
    # Scale the species' intended colour across shadow-to-highlight stops, then project to grey.
    swatches = [tuple(max(0, min(255, round(c * k))) for c in tint) for k in stops]
    return Ramp(*swatches).grey_for(tint)


def _toroidal_dist2(ax, ay, bx, by):
    """Squared shortest distance between two points on a 32x32 wrapping torus."""
    dx = abs(ax - bx)
    dy = abs(ay - by)
    dx = min(dx, N - dx)
    dy = min(dy, N - dy)
    return dx * dx + dy * dy


def _blue_noise_centers(rng, count, min_dist):
    """Sample `count` wrapping 32x32 centers with toroidal spacing to avoid grid tiling artifacts."""
    pts = []
    # Gradually relax spacing if packing gets tight so placement always terminates deterministically.
    d2 = min_dist * min_dist
    for _ in range(count):
        best = None
        best_score = -1.0
        for _ in range(48):
            cx, cy = rng.uniform(0.0, N), rng.uniform(0.0, N)
            if not pts:
                best = (cx, cy)
                break
            nearest = min(_toroidal_dist2(cx, cy, px, py) for px, py in pts)
            if nearest >= d2:
                best = (cx, cy)
                break
            if nearest > best_score:
                best_score = nearest
                best = (cx, cy)
        pts.append(best)
    return pts


class LeafCanvas:
    """Tileable 32x32 height-and-shade buffer for painting layered botanical foliage."""

    def __init__(self, seed, tint, stops=(0.76, 0.82, 0.88, 0.93, 0.97, 1.00), base_range=(0.18, 0.46)):
        """Initialize the tileable buffer with soft under-canopy depth noise."""
        self.rng = random.Random(f"horizon:foliage:{seed}")
        self.ramp = species_ramp(tint, stops)
        noise = Field(self.rng, [(4, 4, 0.45), (8, 8, 0.35), (16, 16, 0.20)])
        lo, hi = base_range
        self.val = [[lo + noise.at(x, y) * (hi - lo) for x in range(N)] for y in range(N)]
        self.micro = Field(self.rng, [(8, 8, 0.4), (16, 16, 0.6)])

    def paint(self, x, y, value, blend=1.0):
        """Write or blend a normalized brightness value at wrapping coordinate `(x, y)`."""
        ix, iy = round(x) % N, round(y) % N
        v = clamp01(value)
        if blend >= 1.0:
            self.val[iy][ix] = v
        else:
            self.val[iy][ix] = clamp01(self.val[iy][ix] * (1.0 - blend) + v * blend)

    def shadow(self, x, y, amount=0.14):
        """Darken the texel at wrapping `(x, y)` to cast a soft lower-right drop shadow."""
        ix, iy = round(x) % N, round(y) % N
        self.val[iy][ix] = clamp01(self.val[iy][ix] - amount)

    def lit_ellipse(self, cx, cy, rx, ry, angle, base, contrast=0.22, vein=False, glossy=False):
        """Draw a rotated ellipse lit from the upper left with an optional midrib or sheen."""
        ca, sa = math.cos(angle), math.sin(angle)
        rad = math.ceil(max(rx, ry)) + 1
        for dy in range(-rad, rad + 1):
            for dx in range(-rad, rad + 1):
                u = dx * ca + dy * sa
                v = -dx * sa + dy * ca
                d2 = (u / rx) ** 2 + (v / ry) ** 2
                if d2 <= 1.0:
                    # Directional upper-left shading plus gentle dome falloff.
                    light = (dx * LIGHT_X + dy * LIGHT_Y) / max(rx, ry, 1.0)
                    dome = (1.0 - d2) * 0.14
                    val = base + light * contrast + dome
                    if vein and abs(v) < 0.55 and abs(u) < rx * 0.85:
                        val += 0.08
                    if glossy and light > 0.35 and d2 < 0.55:
                        val += 0.12
                    self.paint(cx + dx, cy + dy, val)
                elif d2 <= 1.38 and dx + dy > 0:
                    self.shadow(cx + dx, cy + dy, 0.09)

    def stroke(self, x0, y0, x1, y1, base, tip_lift=0.16, width=1, shadow_drop=0.08):
        """Draw a wrapping botanical stroke (needle, frond strip, or stem) with upper-left lighting."""
        dist = math.hypot(x1 - x0, y1 - y0)
        steps = max(1, round(dist * 2))
        # Perpendicular vector for thickening strokes when width > 1.
        nx, ny = (-(y1 - y0) / dist, (x1 - x0) / dist) if dist > 1e-6 else (0.0, 1.0)
        for k in range(steps + 1):
            t = k / steps
            px = x0 + (x1 - x0) * t
            py = y0 + (y1 - y0) * t
            dir_light = ((px - x0) * LIGHT_X + (py - y0) * LIGHT_Y) / max(dist, 1.0)
            v = base + t * tip_lift + dir_light * 0.08
            if shadow_drop > 0:
                self.shadow(px + 1, py + 1, shadow_drop)
            self.paint(px, py, v)
            if width > 1:
                self.paint(px + nx, py + ny, v - 0.09)

    def render(self, target_mean=232.5):
        """Quantize the tileable buffer through the species grey ramp into an opaque 32x32 Image."""
        # Binary-search a small brightness shift so every species matches canopy.png's overall luminance.
        shift = 0.0
        if target_mean is not None:
            lo, hi = -0.35, 0.35
            for _ in range(12):
                mid = 0.5 * (lo + hi)
                total = 0
                for y in range(N):
                    for x in range(N):
                        t = clamp01(self.val[y][x] + mid + (self.micro.at(x, y) - 0.5) * 0.05)
                        total += self.ramp.at(t)[0]
                if total / (N * N) < target_mean:
                    lo = mid
                else:
                    hi = mid
            shift = 0.5 * (lo + hi)

        def pixel(x, y):
            """Snap one texel to the species grey ramp with subtle micro-variation."""
            t = clamp01(self.val[y][x] + shift + (self.micro.at(x, y) - 0.5) * 0.05)
            return self.ramp.at(t)

        return Image.from_fn(pixel)


def _oak(tint):
    """Oak: overlapping lobed broad leaves with scalloped domes and warm upper-left rims."""
    c = LeafCanvas("oak", tint, base_range=(0.14, 0.38))
    for layer, (count, min_d, base) in enumerate(((11, 7.5, 0.44), (11, 7.5, 0.61), (9, 8.5, 0.77))):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            ang = c.rng.uniform(0, math.tau)
            ca, sa = math.cos(ang), math.sin(ang)
            # Four overlapping rounded lobes form a scalloped oak leaf silhouette.
            lobes = [(-2.2, 0.0, 1.9, 1.5), (-0.1, -1.35, 1.8, 1.55), (0.1, 1.35, 1.8, 1.55), (2.3, 0.0, 2.0, 1.65)]
            for lu, lv, rx, ry in lobes:
                lx = cx + lu * ca - lv * sa
                ly = cy + lu * sa + lv * ca
                c.lit_ellipse(lx, ly, rx, ry, ang, base + c.rng.uniform(-0.04, 0.04), contrast=0.20)
            if layer >= 1:
                c.stroke(cx - 2.1 * ca, cy - 2.1 * sa, cx + 2.1 * ca, cy + 2.1 * sa, base + 0.08,
                         tip_lift=0.06, shadow_drop=0.0)
    return c.render(target_mean=232.5)


def _maple(tint):
    """Maple: five-pointed palmate star leaves layered in overlapping depth tiers."""
    c = LeafCanvas("maple", tint, base_range=(0.12, 0.36))
    # Five radiating pointed lobes for a classic palmate maple star silhouette.
    lobe_spec = ((-1.28, 3.3), (-0.58, 4.2), (0.0, 4.7), (0.58, 4.2), (1.28, 3.3))
    for layer, (count, min_d, base) in enumerate(((10, 8.0, 0.44), (10, 8.0, 0.62), (8, 9.2, 0.79))):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            ang = c.rng.uniform(0, math.tau)
            c.lit_ellipse(cx, cy, 1.9, 1.9, ang, base, contrast=0.16)
            for rel, length in lobe_spec:
                a = ang + rel
                mx, my = cx + math.cos(a) * (length * 0.54), cy + math.sin(a) * (length * 0.54)
                tx, ty = cx + math.cos(a) * length, cy + math.sin(a) * length
                c.lit_ellipse(mx, my, length * 0.46, 1.05, a, base + 0.03, contrast=0.20)
                tip_light = (math.cos(a) * LIGHT_X + math.sin(a) * LIGHT_Y) * 0.14
                c.paint(tx, ty, base + 0.12 + tip_light)
            if layer == 2:
                c.paint(cx - 0.5, cy - 0.5, base + 0.14)
    return c.render(target_mean=232.5)


def _chestnut(tint):
    """Chestnut: fanning whorls of long serrated lance leaves with pale midribs."""
    c = LeafCanvas("chestnut", tint, base_range=(0.14, 0.36))
    # Golden-angle stratification prevents whorl orientations from aligning into periodic bands.
    golden = 2.399963229728653
    for layer, (count, min_d, base) in enumerate(((13, 6.8, 0.42), (12, 7.2, 0.60), (10, 8.0, 0.78))):
        phase = c.rng.uniform(0, math.tau)
        for idx, (cx, cy) in enumerate(_blue_noise_centers(c.rng, count, min_d)):
            base_ang = (phase + (idx + layer * 3) * golden + c.rng.uniform(-0.35, 0.35)) % math.tau
            for k in range(3):
                ang = base_ang + (k - 1) * 0.68 + c.rng.uniform(-0.14, 0.14)
                ca, sa = math.cos(ang), math.sin(ang)
                rx = c.rng.uniform(3.1, 3.7)
                ry = c.rng.uniform(1.25, 1.48)
                offset = rx * 0.76
                lx, ly = cx + ca * offset, cy + sa * offset
                c.lit_ellipse(lx, ly, rx, ry, ang, base + c.rng.uniform(-0.04, 0.04), contrast=0.20, vein=True)
                # Tiny serrated margin notches along the upper and lower edges of the blade.
                for s in (-1.6, 0.0, 1.6):
                    sx, sy = lx + ca * s, ly + sa * s
                    c.paint(sx - sa * (ry + 0.15), sy + ca * (ry + 0.15), base + 0.08)
                    c.shadow(sx + sa * (ry + 0.25), sy - ca * (ry + 0.25), 0.07)
    return c.render(target_mean=232.5)


def _birch(tint):
    """Birch: small round-toothed leaves with airy sunlit gaps over a dappled interior."""
    c = LeafCanvas("birch", tint, stops=(0.74, 0.81, 0.88, 0.93, 0.97, 1.00), base_range=(0.12, 0.34))
    for count, min_d, base, rx, ry in (
        (22, 5.2, 0.44, 1.65, 1.35),
        (22, 5.2, 0.64, 1.75, 1.35),
        (17, 6.0, 0.82, 1.65, 1.30),
    ):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            ang = c.rng.uniform(0, math.tau)
            c.lit_ellipse(cx, cy, rx, ry, ang, base + c.rng.uniform(-0.05, 0.05), contrast=0.22)
            tx, ty = cx + math.cos(ang) * (rx + 0.45), cy + math.sin(ang) * (rx + 0.45)
            c.paint(tx, ty, base + 0.13)
    return c.render(target_mean=232.5)


def _cherry(tint):
    """Cherry: billowy overlapping blossom puffs over soft foliage, avoiding stamped flower dots."""
    c = LeafCanvas("cherry", tint, stops=(0.76, 0.83, 0.89, 0.94, 0.97, 1.00), base_range=(0.18, 0.40))
    # Underlying small leaves provide gentle depth beneath the overlapping blossom clusters.
    for count, min_d, base in ((16, 6.0, 0.40), (14, 6.4, 0.54)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            ang = c.rng.uniform(0, math.tau)
            c.lit_ellipse(cx, cy, 2.2, 1.4, ang, base + c.rng.uniform(-0.04, 0.04), contrast=0.16)
    # Two layered tiers of irregular organic petal clouds (no dark center holes that tile like polka dots).
    for count, min_d, base, scale in ((13, 6.6, 0.68, 1.05), (11, 7.2, 0.84, 0.95)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            rot = c.rng.uniform(0, math.tau)
            petals = c.rng.randint(3, 5)
            for k in range(petals):
                a = rot + k * (math.tau / petals) + c.rng.uniform(-0.28, 0.28)
                rad = c.rng.uniform(1.1, 2.0) * scale
                px, py = cx + math.cos(a) * rad, cy + math.sin(a) * rad
                light = (math.cos(a) * LIGHT_X + math.sin(a) * LIGHT_Y) * 0.11
                rx = c.rng.uniform(1.4, 2.1) * scale
                ry = c.rng.uniform(1.2, 1.8) * scale
                c.lit_ellipse(px, py, rx, ry, a, base + light + c.rng.uniform(-0.04, 0.04), contrast=0.14)
            # Soft central petal dome instead of a dark eyelet keeps clusters painterly across block seams.
            c.lit_ellipse(cx, cy, 1.35 * scale, 1.25 * scale, rot, base + 0.04, contrast=0.12)
    return c.render(target_mean=232.5)


def _pine(tint):
    """Pine: dense starburst bundles of long straight needles radiating from soft woody knots."""
    c = LeafCanvas("pine", tint, stops=(0.76, 0.82, 0.88, 0.93, 0.97, 1.00), base_range=(0.16, 0.38))
    for count, min_d, base, needles in ((15, 6.4, 0.44, 7), (15, 6.4, 0.62, 8), (12, 7.2, 0.78, 8)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            offset = c.rng.uniform(0, math.tau)
            c.shadow(cx, cy, 0.05)
            for k in range(needles):
                ang = offset + k * (math.tau / needles) + c.rng.uniform(-0.18, 0.18)
                length = c.rng.uniform(3.6, 5.4)
                c.stroke(cx, cy, cx + math.cos(ang) * length, cy + math.sin(ang) * length,
                         base + c.rng.uniform(-0.04, 0.04), tip_lift=0.15, shadow_drop=0.04)
    return c.render(target_mean=232.5)


def _fir(tint):
    """Fir: dense shingled chevron boughs packed with short plump needles."""
    c = LeafCanvas("fir", tint, base_range=(0.12, 0.34))
    for count, min_d, base in ((13, 6.8, 0.44), (13, 6.8, 0.62), (11, 7.4, 0.77)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            # Boughs sweep slightly downward-left or downward-right like layered fir branches.
            ang = c.rng.choice((-0.34, 0.34)) + c.rng.uniform(-0.16, 0.16)
            ca, sa = math.cos(ang), math.sin(ang)
            for step in range(-3, 4):
                sx, sy = cx + ca * step * 1.15, cy + sa * step * 1.15
                for side in (-1, 1):
                    na = ang + side * 0.78
                    c.stroke(sx, sy, sx + math.cos(na) * 2.7, sy + math.sin(na) * 2.7,
                             base + c.rng.uniform(-0.04, 0.04), tip_lift=0.15, shadow_drop=0.07)
    return c.render(target_mean=232.5)


def _cedar(tint):
    """Cedar: flat feathery sprays of tiny overlapping scale-like fronds."""
    c = LeafCanvas("cedar", tint, base_range=(0.14, 0.36))
    for count, min_d, base in ((16, 6.2, 0.45), (15, 6.4, 0.63), (12, 7.2, 0.78)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            ang = c.rng.uniform(-0.55, 0.55) + c.rng.choice((0.0, math.pi))
            for fan in (-0.42, 0.0, 0.42):
                a = ang + fan
                ca, sa = math.cos(a), math.sin(a)
                for seg in range(4):
                    px = cx + ca * (seg * 1.55)
                    py = cy + sa * (seg * 1.55)
                    c.lit_ellipse(px, py, 1.15, 0.95, a, base + seg * 0.035, contrast=0.16)
    return c.render(target_mean=232.5)


def _redwood(tint):
    """Redwood: flat two-ranked linear needle sprays layered at varied angles and lengths."""
    c = LeafCanvas("redwood", tint, base_range=(0.14, 0.36))
    golden = 2.399963229728653
    for layer, (count, min_d, base) in enumerate(((13, 6.8, 0.44), (12, 7.0, 0.62), (10, 7.8, 0.78))):
        phase = c.rng.uniform(0, math.tau)
        for idx, (cx, cy) in enumerate(_blue_noise_centers(c.rng, count, min_d)):
            # Spread spray orientations across the full circle with varied lengths so rows never align across tiles.
            ang = (phase + (idx + layer * 5) * golden + c.rng.uniform(-0.28, 0.28)) % math.tau
            ca, sa = math.cos(ang), math.sin(ang)
            half_len = c.rng.randint(2, 4)
            spacing = c.rng.uniform(1.05, 1.25)
            span = (half_len + 0.4) * spacing
            c.stroke(cx - ca * span, cy - sa * span, cx + ca * span, cy + sa * span, base - 0.05,
                     tip_lift=0.05, shadow_drop=0.03)
            for step in range(-half_len, half_len + 1):
                sx, sy = cx + ca * step * spacing, cy + sa * step * spacing
                # Slightly taper needles toward the tips of each two-ranked spray.
                taper = 1.0 - 0.22 * (abs(step) / max(1, half_len))
                nlen = c.rng.uniform(2.0, 2.65) * taper
                for side in (-1, 1):
                    na = ang + side * c.rng.uniform(1.05, 1.22)
                    c.stroke(sx, sy, sx + math.cos(na) * nlen, sy + math.sin(na) * nlen,
                             base + c.rng.uniform(-0.03, 0.04), tip_lift=0.15, shadow_drop=0.04)
    return c.render(target_mean=232.5)


def _larch(tint):
    """Larch: soft feathery rosette tufts of fine needles along slender arching twigs."""
    c = LeafCanvas("larch", tint, stops=(0.75, 0.82, 0.88, 0.93, 0.97, 1.00), base_range=(0.16, 0.38))
    # Subtle slender twigs underneath the soft needle rosettes.
    for y in (5, 13, 21, 28):
        c.stroke(0, y, 31, y + c.rng.uniform(-2.0, 2.0), 0.24, tip_lift=0.04, shadow_drop=0.0)
    for count, min_d, base in ((16, 6.2, 0.48), (15, 6.4, 0.66), (13, 7.0, 0.80)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            for k in range(6):
                ang = k * (math.tau / 6.0) + c.rng.uniform(-0.22, 0.22)
                length = c.rng.uniform(2.2, 3.2)
                c.stroke(cx, cy, cx + math.cos(ang) * length, cy + math.sin(ang) * length,
                         base + c.rng.uniform(-0.04, 0.04), tip_lift=0.14, shadow_drop=0.04)
            c.paint(cx - 0.5, cy - 0.5, base + 0.14)
    return c.render(target_mean=232.5)


def _frostpine(tint):
    """Frostpine: cold, stiff, crisp-edged angular needle fans that stay sharp under frost."""
    c = LeafCanvas("frostpine", tint, stops=(0.76, 0.82, 0.88, 0.93, 0.97, 1.00), base_range=(0.14, 0.36))
    for count, min_d, base in ((15, 6.4, 0.46), (14, 6.6, 0.65), (11, 7.5, 0.82)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            # Upward-bristling stiff 5-needle fans with crisp frost-catching tips.
            base_ang = -math.pi / 2 + c.rng.uniform(-0.65, 0.65)
            for k in (-2, -1, 0, 1, 2):
                ang = base_ang + k * 0.36
                length = 4.7 - abs(k) * 0.45
                c.stroke(cx, cy, cx + math.cos(ang) * length, cy + math.sin(ang) * length,
                         base - 0.02, tip_lift=0.20, shadow_drop=0.05)
    return c.render(target_mean=233.0)


def _acacia(tint):
    """Acacia: lacy bipinnate feathery leaflet sprays in soft layered savanna clusters."""
    c = LeafCanvas("acacia", tint, stops=(0.75, 0.82, 0.88, 0.93, 0.97, 1.00), base_range=(0.14, 0.36))
    for count, min_d, base in ((14, 6.4, 0.44), (13, 6.8, 0.63), (11, 7.4, 0.80)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            # Keep a broadly layered horizontal-to-diagonal feel without rigid horizontal scanlines.
            ang = c.rng.uniform(-0.46, 0.46)
            ca, sa = math.cos(ang), math.sin(ang)
            half_len = c.rng.randint(2, 4)
            spacing = c.rng.uniform(1.10, 1.32)
            arch = c.rng.uniform(-0.55, 0.55)
            for step in range(-half_len, half_len + 1):
                u = step / max(1, half_len)
                # Gentle vertical arch along each feathery spray breaks linear regularity.
                curve_off = (1.0 - u * u) * arch
                px = cx + ca * step * spacing - sa * curve_off
                py = cy + sa * step * spacing + ca * curve_off
                c.paint(px, py, base - 0.05)
                # Paired feathery pinnae fanning slightly forward with organic length/shade jitter.
                for side in (-1, 1):
                    pa = ang + side * c.rng.uniform(0.95, 1.35)
                    plen = c.rng.uniform(1.25, 1.95) * (1.0 - 0.25 * abs(u))
                    lx = px + math.cos(pa) * plen
                    ly = py + math.sin(pa) * plen
                    light = (math.cos(pa) * LIGHT_X + math.sin(pa) * LIGHT_Y) * 0.08
                    c.stroke(px, py, lx, ly, base + light + c.rng.uniform(-0.04, 0.04),
                             tip_lift=0.10, shadow_drop=0.04)
    return c.render(target_mean=232.5)


def _baobab(tint):
    """Baobab: sparse digitate clusters of teardrop leaflets with generous dappled gaps."""
    c = LeafCanvas("baobab", tint, stops=(0.75, 0.82, 0.88, 0.93, 0.97, 1.00), base_range=(0.16, 0.38))
    for count, min_d, base in ((9, 8.2, 0.46), (9, 8.2, 0.64), (8, 9.0, 0.80)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            start = c.rng.uniform(0, math.tau)
            for k in range(5):
                ang = start + k * (math.tau / 5.0) + c.rng.uniform(-0.15, 0.15)
                lx = cx + math.cos(ang) * 2.4
                ly = cy + math.sin(ang) * 2.4
                c.lit_ellipse(lx, ly, 1.85, 1.05, ang, base + c.rng.uniform(-0.04, 0.05), contrast=0.19)
    return c.render(target_mean=232.5)


def _kapok(tint):
    """Kapok: big lush palmate leaflets fanning broadly with rich tropical shading."""
    c = LeafCanvas("kapok", tint, base_range=(0.12, 0.36))
    for count, min_d, base in ((7, 9.5, 0.44), (6, 10.0, 0.62), (5, 11.0, 0.78)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            start = c.rng.uniform(0, math.tau)
            for k in range(5):
                ang = start + k * (math.tau / 5.0) + c.rng.uniform(-0.12, 0.12)
                lx = cx + math.cos(ang) * 3.8
                ly = cy + math.sin(ang) * 3.8
                c.lit_ellipse(lx, ly, 3.6, 1.55, ang, base + c.rng.uniform(-0.04, 0.04),
                              contrast=0.22, vein=True)
    return c.render(target_mean=232.5)


def _mangrove(tint):
    """Mangrove: thick, smooth-edged glossy oval leaves with waxy upper-left specular highlights."""
    c = LeafCanvas("mangrove", tint, base_range=(0.14, 0.36))
    for count, min_d, base in ((15, 6.4, 0.44), (14, 6.6, 0.62), (11, 7.5, 0.76)):
        for cx, cy in _blue_noise_centers(c.rng, count, min_d):
            ang = c.rng.uniform(0, math.tau)
            c.lit_ellipse(cx, cy, 3.0, 1.85, ang, base + c.rng.uniform(-0.04, 0.04),
                          contrast=0.20, glossy=True)
    return c.render(target_mean=232.5)


def _palm(tint):
    """Palm: overlapping arched fronds with central ribs and fanning pleated leaflets."""
    c = LeafCanvas("palm", tint, base_range=(0.14, 0.34))
    golden = 2.399963229728653
    for layer, (count, min_d, base) in enumerate(((8, 9.0, 0.42), (7, 9.5, 0.60), (6, 10.0, 0.76))):
        phase = c.rng.uniform(0, math.tau)
        for idx, (cx, cy) in enumerate(_blue_noise_centers(c.rng, count, min_d)):
            # Distinct fronds sweeping at varied angles so the canopy reads as overlapping fronds, not bands.
            ang = (phase + (idx + layer * 4) * golden + c.rng.uniform(-0.25, 0.25)) % math.tau
            frond_len = c.rng.uniform(9.5, 13.0)
            curve = c.rng.uniform(-0.42, 0.42)
            steps = 8
            spine = []
            for k in range(steps + 1):
                t = k / steps
                u = (t - 0.5) * frond_len
                # Gentle quadratic arch along the frond rachis.
                v = curve * (u * u) * 0.06
                ca, sa = math.cos(ang), math.sin(ang)
                px = cx + u * ca - v * sa
                py = cy + u * sa + v * ca
                # Local tangent angle along the curved rib.
                dv_du = curve * u * 0.12
                ta = ang + math.atan2(dv_du, 1.0)
                spine.append((px, py, ta, t))
            # Fan slender leaflets off both sides of the central rib, tapering at base and tip.
            for px, py, ta, t in spine[1:-1]:
                profile = math.sin(t * math.pi) ** 0.65
                llen = c.rng.uniform(3.4, 4.9) * profile + 1.0
                for side in (-1, 1):
                    la = ta + side * c.rng.uniform(0.68, 0.88)
                    ex = px + math.cos(la) * llen
                    ey = py + math.sin(la) * llen
                    light = (math.cos(la) * LIGHT_X + math.sin(la) * LIGHT_Y) * 0.08
                    c.stroke(px, py, ex, ey, base + light + c.rng.uniform(-0.04, 0.04),
                             tip_lift=0.14, shadow_drop=0.06)
            # Draw the central rib (rachis) last so it clearly anchors the fanning leaflets.
            for (x0, y0, _, _), (x1, y1, _, _) in itertools.pairwise(spine):
                c.stroke(x0, y0, x1, y1, base + 0.08, tip_lift=0.04, shadow_drop=0.05)
    return c.render(target_mean=232.5)


def _willow(tint):
    """Willow: gently waving drooping willow tendrils lined with slender hanging lanceolate leaves."""
    c = LeafCanvas("willow", tint, stops=(0.76, 0.82, 0.88, 0.93, 0.97, 1.00), base_range=(0.16, 0.38))
    # Layered cascading tendrils with small angled weeping leaflets so vertical faces drape and tops stay organic.
    for base, count in ((0.44, 13), (0.62, 12), (0.78, 10)):
        for i in range(count):
            x0 = (i * N / count + c.rng.uniform(-1.3, 1.3)) % N
            y_start = c.rng.randrange(N)
            length = c.rng.randint(10, 18)
            phase = c.rng.uniform(0, math.tau)
            drift = c.rng.uniform(-0.12, 0.12)
            for dy in range(length):
                t = dy / max(1, length - 1)
                x = x0 + math.sin(t * math.pi * 1.4 + phase) * 1.25 + dy * drift
                y = y_start + dy
                c.paint(x, y, base + (1.0 - t) * 0.07)
                c.shadow(x + 1, y, 0.06)
                # Alternate slender downward-angled lanceolate leaflets along each drooping tendril.
                if dy % 3 == 1:
                    side = -1 if (dy // 3 + i) % 2 == 0 else 1
                    ang = math.pi * 0.5 + side * c.rng.uniform(0.32, 0.52)
                    c.lit_ellipse(x + side * 0.9, y + 0.6, 1.65, 0.85, ang,
                                  base + c.rng.uniform(-0.03, 0.05), contrast=0.16)
    return c.render(target_mean=232.5)


SPECIES_BUILDERS = {
    "acacia": _acacia,
    "baobab": _baobab,
    "birch": _birch,
    "cedar": _cedar,
    "cherry": _cherry,
    "chestnut": _chestnut,
    "fir": _fir,
    "frostpine": _frostpine,
    "kapok": _kapok,
    "larch": _larch,
    "mangrove": _mangrove,
    "maple": _maple,
    "oak": _oak,
    "palm": _palm,
    "pine": _pine,
    "redwood": _redwood,
    "willow": _willow,
}


def _turf_base(seed, bright_flecks=8):
    """Build the shared neutral turf ground matching `turf.png` mean while giving blades/tufts deep shadow headroom."""
    # Index 3 (t=0.60) is 0.914 -> grey 233, matching turf.png's exact neutral ground so borders never seam.
    # Deeper stops (0.66, 0.76, 0.84) give blades and tuft base shadows clear yet soft contrast at 1x scale.
    ramp = species_ramp(TURF_TINT, stops=(0.66, 0.76, 0.84, 0.914, 0.965, 1.00))
    rng = random.Random(f"horizon:foliage:{seed}")
    img = Image.from_fn(lambda x, y: ramp.at(0.60))
    # Gentle sunlit ground flecks balance darker blade/tuft shadows so overall tile mean matches turf.png (~233).
    for _ in range(bright_flecks):
        x = rng.randint(2, N - 7)
        y = rng.randint(2, N - 5)
        w = rng.randint(2, 4)
        for dy in range(rng.randint(1, 2)):
            for dx in range(w - (dy % 2)):
                img.put(x + dx, y + dy, ramp.at(0.80))
    return img, ramp, rng


def _turf_top_blades():
    """Grass-block top variant with scattered clearly readable 3-5 texel grass blades over plain turf."""
    img, ramp, _ = _turf_base("turf_top_blades", bright_flecks=16)
    # Fourteen irregularly placed grass blades (3-5 texels tall) kept clear of tile borders for seamless rotation.
    blades = (
        (5, 7, -1, 4),
        (12, 6, 1, 3),
        (19, 8, -1, 4),
        (26, 7, -1, 5),
        (7, 14, 1, 4),
        (15, 13, 0, 3),
        (23, 15, 1, 4),
        (5, 20, 1, 3),
        (12, 21, -1, 5),
        (20, 20, 1, 4),
        (27, 22, -1, 4),
        (8, 27, 1, 4),
        (16, 28, -1, 4),
        (24, 28, 1, 5),
    )
    for bx, by, lean, length in blades:
        # Soft root and lower-right cast shadow so each blade reads cleanly at 1x without looking dotted.
        img.put(bx + 1, by, ramp.at(0.20))
        img.put(bx, by + 1, ramp.at(0.40))
        for k in range(length):
            px = bx + round(lean * (k / max(1, length - 1)) * 1.35)
            py = by - k
            if k == 0:
                t = 0.40
            elif k < length - 2:
                t = 0.80
            else:
                t = 1.00
            img.put(px, py, ramp.at(t))
            # Soft cast shadow behind the lower shaft and subtle sunlit thickness on taller blades.
            if k == 1:
                img.put(px + 1, py, ramp.at(0.40))
            elif k == 2 and length >= 4:
                img.put(px - 1, py, ramp.at(0.80))
    return img


def _turf_top_tufts():
    """Grass-block top variant with four clearly readable 4-7 texel grass tufts and darker base shadows."""
    img, ramp, _ = _turf_base("turf_top_tufts", bright_flecks=20)
    # Four asymmetrically placed tufts (4-7 texels tall) kept clear of borders so tiled/rotated fields never grid.
    tufts = (
        (7, 10, ((-2, 5), (-1, 6), (0, 7), (1, 5), (3, 4))),
        (23, 13, ((-2, 4), (0, 6), (1, 5), (2, 4))),
        (12, 25, ((-2, 5), (-1, 6), (1, 5), (2, 4))),
        (25, 26, ((-1, 4), (0, 5), (2, 4))),
    )
    for cx, cy, blades in tufts:
        # Deep base shadow tucked beneath and slightly lower-right of each tuft crown.
        for dx in range(-2, 4):
            if -1 <= dx <= 2:
                img.put(cx + dx, cy + 1, ramp.at(0.00 if dx in (0, 1) else 0.20))
            else:
                img.put(cx + dx, cy + 1, ramp.at(0.40))
        img.put(cx, cy, ramp.at(0.00))
        img.put(cx + 1, cy, ramp.at(0.20))
        img.put(cx + 1, cy + 2, ramp.at(0.40))
        for lean, height in blades:
            for k in range(height):
                px = cx + round(lean * (k / max(1, height - 1)))
                py = cy - k
                # Upper-left facing blades catch brighter sunlit highlights; right-side blades shade softly.
                if k == 0:
                    t = 0.20 if lean > 0 else 0.40
                elif k >= height - 2:
                    t = 1.00 if lean <= 1 else 0.80
                else:
                    t = 0.80 if lean <= 0 else 0.60
                img.put(px, py, ramp.at(t))
                if k in (1, 2) and lean >= 0:
                    img.put(px + 1, py + 1, ramp.at(0.20))
    # Two small companion blades in the open middle so the tile feels organic rather than clumped.
    for fx, fy, lean in ((16, 17, -1), (26, 7, 1)):
        img.put(fx + 1, fy, ramp.at(0.20))
        img.put(fx, fy + 1, ramp.at(0.40))
        img.put(fx, fy, ramp.at(0.80))
        img.put(fx + lean, fy - 1, ramp.at(1.00))
        img.put(fx + lean, fy - 2, ramp.at(1.00))
    return img


def textures():
    """Generate all 17 per-species leaf textures and both grass-block top turf variants."""
    out = {}
    for name in sorted(SPECIES_BUILDERS):
        _, _, leaf_tint = SWATCHES[name]
        out[f"{name}_leaves"] = SPECIES_BUILDERS[name](leaf_tint)
    out["turf_top_blades"] = _turf_top_blades()
    out["turf_top_tufts"] = _turf_top_tufts()
    return out
