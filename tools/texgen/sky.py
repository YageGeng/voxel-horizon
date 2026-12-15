"""Tileable current, ripples, sky lights and block-breaking feedback for the new surfaces."""
import math
import random

from canvas import EDGE, Field, Image, Ramp, clamp01, line, smoothstep

# The flow strip spans two blocks and wraps after 32 advances of two texels.
FLOW = 2 * EDGE


def water_spray():
    """Paint an asymmetric waterfall droplet core with faint outer mist lobes."""
    noise = Field(random.Random(281), [(3, 3, .55), (6, 6, .30), (11, 11, .15)])
    ramp = Ramp("#b6b6b6", "#cecece", "#e4e4e4", "#f4f4f4", "#ffffff")
    # Three asymmetric peripheral mist lobes (cx, cy, radius, strength) soften larger puffs.
    lobes = (
        (.36, -.20, .44, .42),
        (.26, .36, .48, .38),
        (-.36, .28, .42, .34),
    )
    spray = Image()
    for y in range(EDGE):
        for x in range(EDGE):
            u, v = (x + .5) / EDGE * 2 - 1, (y + .5) / EDGE * 2 - 1
            n = noise.at(x, y) - .5
            # Keep every border texel transparent so particles never show a square quad edge.
            edge = smoothstep(clamp01((.95 - math.hypot(u, v)) / .28))
            # Rotate and offset the main droplet slightly upper-left so drops avoid uniform dots.
            du, dv = u + .10, v + .08
            ru = du * .92 + dv * .39
            rv = -du * .39 + dv * .92
            body_r = math.hypot(ru * 1.24, rv * .96) + n * .32
            body = smoothstep(clamp01((.66 - body_r) / .52))
            # Accumulate faint irregular mist wisps around the perimeter for larger spray blobs.
            mist = 0.0
            for lx, ly, lr, strength in lobes:
                ld = math.hypot(u - lx, v - ly) + n * .24
                wisp = clamp01((lr - ld) / lr)
                mist = max(mist, strength * smoothstep(wisp))
            density = clamp01(body + mist * (1 - body * .72)) * edge
            alpha = round(255 * density)
            # Concentrate the brightest highlight in a slightly off-centre upper-left core.
            core = smoothstep(clamp01((.42 - math.hypot(u + .20, v + .18)) / .42))
            light = .36 + body * .24 + core * .40 - .14 * (u + v) + n * .12
            grey = ramp.at(clamp01(light))
            spray.put(x, y, (*grey[:3], alpha))
    return spray


class _Ribbon:
    """A bent groove or streak whose footprint moves by whole rows each frame."""

    def __init__(self, rng, x, y, *, length, width, strength, bend, phase, trough=False):
        """Sample the profile in a fixed order to preserve the seeded artwork."""
        span = rng.uniform(*length)
        self.half_width = rng.uniform(*width) * 0.5
        self.strength = rng.uniform(*strength)
        self.phase = phase
        self.trough = trough
        # Only the brightness and row shift vary with time, so trace the ribbon once.
        self.rows = tuple(self._rows(x, y, span, rng.uniform(-bend, bend)))

    @staticmethod
    def _rows(x, y, length, bend):
        """Yield each covered row, its progress and signed distances from the curved center."""
        for iy in range(math.ceil(y), math.floor(y + length) + 1):
            t = (iy - y) / length
            center = x + bend * math.sin(t * math.pi)
            # Include the right flank where some streaks have a narrow shaded trough.
            pixels = tuple(
                (ix % FLOW, _wrap_delta(ix, center, FLOW))
                for ix in range(round(center) - 2, round(center) + 4)
            )
            yield iy, t, pixels


def _flow_streaks():
    """Build deterministic clusters of thin +V streaks and subtle parallel troughs."""
    rng = random.Random(719)
    streaks = []

    # Stagger the clusters so each block shows one or two groups without a regular grid.
    anchors = [(7, 6), (26, 22), (14, 46), (39, 14), (56, 36), (44, 54)]
    for idx, (ax, ay) in enumerate(anchors):
        cx = (ax + rng.uniform(-2.2, 2.2)) % FLOW
        cy = (ay + rng.uniform(-2.2, 2.2)) % FLOW
        streaks.append(_Ribbon(
            rng, cx, cy, length=(10.5, 14.0), width=(2.1, 2.8), strength=(62.0, 72.0),
            bend=0.55, phase=idx * math.tau / len(anchors), trough=True,
        ))
        # Pair the lead with one or two shorter companion streaks.
        for comp in range(2 if idx % 2 == 0 else 1):
            side = -1 if comp == 0 else 1
            x = (cx + side * rng.uniform(2.3, 4.0)) % FLOW
            y = (cy + rng.uniform(-4.5, 5.5)) % FLOW
            streaks.append(_Ribbon(
                rng, x, y, length=(7.0, 11.0), width=(1.3, 2.1), strength=(42.0, 56.0),
                bend=0.45, phase=(idx + 0.37 * (comp + 1)) * math.tau / len(anchors),
                trough=comp == 0,
            ))

    # Solo wisps between clusters keep mid-grey continuity without long lines.
    wisp_count = 14
    for idx in range(wisp_count):
        wx = ((idx * 17 + 5) % FLOW + rng.uniform(-2.0, 2.0)) % FLOW
        wy = ((idx * 23 + 9) % FLOW + rng.uniform(-2.5, 2.5)) % FLOW
        streaks.append(_Ribbon(
            rng, wx, wy, length=(6.5, 10.5), width=(1.1, 1.8), strength=(28.0, 42.0),
            bend=0.4, phase=idx * math.tau / wisp_count + 0.5, trough=idx % 2 == 0,
        ))

    # Dark grooves parallel to +V improve readability against pale stone.
    grooves = []
    groove_count = 12
    for idx in range(groove_count):
        gx = ((idx * 19 + 11) % FLOW + rng.uniform(-2.0, 2.0)) % FLOW
        gy = ((idx * 29 + 3) % FLOW + rng.uniform(-2.5, 2.5)) % FLOW
        grooves.append(_Ribbon(
            rng, gx, gy, length=(7.5, 13.5), width=(1.3, 2.0), strength=(22.0, 30.0),
            bend=0.4, phase=idx * math.tau / groove_count,
        ))

    return streaks, grooves


def _wrap_delta(a, b, period):
    """Shortest signed distance from `b` to `a` on a periodic axis of length `period`."""
    d = (a - b) % period
    if d >= period * 0.5:
        d -= period
    return d


def water_flow():
    """Build a 32-frame seamless +V flowing water strip advancing 2 px per frame."""
    # Short soft monochrome ramp: body 150-204, streak shoulders 216-228, rare peaks 236-244.
    ramp = (150, 160, 170, 180, 192, 204, 216, 228, 236, 244)
    # Every midpoint is integral. Ceil places exact ties in the lower swatch's bucket,
    # matching nearest-color selection without searching the ramp for every pixel.
    palette = []
    for value in range(256):
        grey = min(ramp, key=lambda swatch: abs(swatch - value))
        palette.append((grey, grey, grey, 112))
    rng = random.Random(723)
    # Anisotropic noise stretched along V gives soft current lanes without grid artifacts.
    base_field = Field(rng, [(16, 4, 0.55), (32, 8, 0.30), (32, 16, 0.15)], FLOW, FLOW)
    shimmer_field = Field(rng, [(8, 8, 0.60), (16, 16, 0.40)], FLOW, FLOW)
    streaks, grooves = _flow_streaks()

    # Precompute static advected layers on the 64x64 torus so per-frame work stays fast
    # and the primary advection is an exact 2-px/frame shift along +V.
    base_grid = [[0.0] * FLOW for _ in range(FLOW)]
    shimmer_phase = [[0.0] * FLOW for _ in range(FLOW)]
    for y in range(FLOW):
        for x in range(FLOW):
            base_grid[y][x] = 158.0 + 42.0 * base_field.at(x, y)
            # Spread phase uniformly across [0, tau) using periodic spatial wrap plus noise
            # so local undulation stays zero-mean and never causes global brightness flicker.
            shimmer_phase[y][x] = (
                (x + 2 * y) * math.tau / FLOW + 2.4 * shimmer_field.at(x, y)
            )

    frames = []
    for frame in range(32):
        phase = frame * math.tau / 32
        shift = 2 * frame
        buf = [[0.0] * FLOW for _ in range(FLOW)]

        # Advect the base current bed +2 px/frame along +V with gentle zero-mean undulation.
        for y in range(FLOW):
            sy = (y - shift) % FLOW
            base_row = base_grid[sy]
            shimmer_row = shimmer_phase[sy]
            out_row = buf[y]
            for x in range(FLOW):
                out_row[x] = base_row[x] + 3.5 * math.sin(phase + shimmer_row[x])

        # Shade the common footprint before adding the bright crests.
        for groove in grooves:
            radius = groove.half_width + 0.6
            depth = groove.strength * (1.0 + 0.06 * math.sin(phase + groove.phase))
            for y, t, pixels in groove.rows:
                along = math.sin(t * math.pi) ** 0.75
                row = buf[(y + shift) % FLOW]
                for x, signed in pixels:
                    if abs(signed) <= radius:
                        row[x] -= depth * along * clamp01(1.0 - abs(signed) / radius)

        for streak in streaks:
            wave = math.sin(phase + streak.phase)
            peak = streak.strength * (1.0 + 0.08 * wave)
            # Breathe along the crest without reversing the two-texel drift.
            crest_t = 0.68 + 0.04 * wave
            for y, t, pixels in streak.rows:
                if t < crest_t:
                    along = (t / crest_t) ** 0.55
                else:
                    along = ((1.0 - t) / (1.0 - crest_t)) ** 0.85
                local_hw = max(0.5, streak.half_width * (0.55 + 0.45 * along))
                row = buf[(y + shift) % FLOW]
                for x, signed in pixels:
                    dist = abs(signed)
                    if dist <= local_hw + 0.55:
                        across = clamp01(1.0 - dist / (local_hw + 0.55)) ** 0.8
                        # Upper-left light slightly boosts the left edge of wider streaks.
                        bias = 1.05 if signed < 0 else 0.96
                        lift = peak * along * across * bias
                        row[x] = max(row[x], 184.0 + lift) if lift > 24.0 else row[x] + lift
                    elif streak.trough and 0.6 < signed <= local_hw + 1.9:
                        row[x] -= 18.0 * along

        # Saturate overlapping strokes before indexing the precomputed RGBA ramp.
        img = Image(FLOW)
        for y, row in enumerate(buf):
            img.px[y] = [palette[max(0, min(255, math.ceil(value)))] for value in row]
        frames.append(img)

    return Image.stack(frames)


def water(size=EDGE):
    """Build still water independently of the double-width flowing strip."""
    frames = []
    for frame in range(32):
        phase = frame * math.tau / 32

        def pixel(x, y, phase=phase):
            """Cross two periodic waves and quantize only the thin light bands."""
            u, v = x * math.tau / size, y * math.tau / size
            a = math.sin(3 * u + 2 * v - phase + .65 * math.sin(4 * v + phase))
            b = math.cos(2 * u - 4 * v + phase)
            k = 181 + round(17 * a + 12 * b) + (34 if a + b > 1.7 else 0)
            return k, k, k, 112

        frames.append(Image.from_fn(pixel, size))
    return Image.stack(frames)


def normals():
    """Derive a periodic normal field for the refraction and shoreline passes."""
    size = 128
    field = Field(random.Random(728), [(5, 3, .48), (12, 8, .34), (26, 18, .18)], size, size)

    def sample(x, y):
        """Pack the horizontal slope and wave elevation in the texture's RGB channels."""
        a = (field.at((x-1) % size, y) - field.at((x+1) % size, y)) * 6.5
        b = (field.at(x, (y-1) % size) - field.at(x, (y+1) % size)) * 6.5
        length = math.sqrt(a*a + b*b + 1)
        return (round(255 * clamp01(.5 + a / length / 2)), round(255 * clamp01(.5 + b / length / 2)),
                round(255 * field.at(x, y)), 255)

    return Image.from_fn(sample, size)


def lights():
    """Paint eight phases of a pixelated lunar sphere with shared highland craters."""
    moon = Image(256, 128)
    stone = Ramp("#324977", "#76819b", "#9daec4", "#c0d0d6", "#e5eadd", "#fff2c9")
    noise = Field(random.Random(601), [(6, 5, .72), (14, 13, .28)], 64, 64)
    craters = [(-8, -9, 7), (6, -2, 5), (-7, 10, 4), (11, 11, 3), (4, -15, 3)]
    for phase in range(8):
        angle = phase * math.pi / 4
        for y in range(-24, 24):
            for x in range(-24, 24):
                u, v = x + .5, y + .5
                r2 = u*u + v*v
                if r2 > 23*23:
                    continue
                z = math.sqrt(23*23 - r2)
                diffuse = (u * math.sin(angle) + z * math.cos(angle)) / 23
                # Keep the same crater pattern stationary as the terminator sweeps across it.
                albedo = .64 + .41 * noise.at(x+24, y+24)
                for cx, cy, radius in craters:
                    d = math.hypot(u-cx, v-cy) / radius
                    if d < 1.:
                        albedo -= .24 if d < .80 else .08
                    elif d < 1.12 and v > cy:
                        albedo += .075
                if diffuse > 0.:
                    value = albedo * (.59 + .48 * math.sqrt(diffuse))
                    color = stone.at(round(value * 8) / 8)
                else:
                    color = (18, 28, 52, 148)
                moon.put(32 + 64*(phase % 4) + x, 32 + 64*(phase // 4) + y, color)
    gold = Ramp("#000000", "#5b2610", "#d0752b", "#fdb648", "#ffdb87", "#fff7d6")
    sun = Image.from_fn(lambda x, y: gold.at((16 - math.hypot(x-15.5, y-15.5)) / 4))
    return {"moon_phases": moon, "sun": sun, "water_normal": normals()}


def cracks():
    """Grow fine branching marks one segment at a time for the mining overlay."""
    rng = random.Random(731)
    img = Image()
    tips = [(15, 16, i*math.tau/6) for i in range(6)]
    result = {}
    for k in range(10):
        for i, (x, y, a) in enumerate(tips.copy()):
            a += rng.uniform(-.48, .48)
            u, v = x + 1.9 * math.cos(a), y + 1.9 * math.sin(a)
            line(img, x, y, u, v, lambda _: (29, 30, 43, 238), put=True)
            tips[i] = u, v, a
            if rng.random() < .21:
                tips.append((u, v, a + rng.choice((-1, 1)) * 1.12))
        result[f"destroy_stage_{k}"] = img.copy()
    return result
