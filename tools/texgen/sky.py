"""Tileable current, ripples, sky lights and block-breaking feedback for the new surfaces."""
import math
import random

from canvas import EDGE, Field, Image, Ramp, clamp01, line

N = EDGE


def water(size):
    """Builds a looping, monochrome strip of broken highlights over the shader's water tint."""
    frames = []
    flow = size > N
    for frame in range(32):
        phase = frame * math.tau / 32

        def pixel(x, y, phase=phase):
            """Cross two periodic waves and quantize only the thin light bands."""
            u, v = x * math.tau / size, y * math.tau / size
            if flow:
                u, v = v - phase, u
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
