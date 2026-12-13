"""Alternate groundcover icons using the same stepped shapes as the simulated plants."""
import random

from canvas import Image, Ramp, hexc, line, shade
from wild import silhouette

# Greys are authored against the new grassland tint so game lighting stays consistent.
GRASS = Ramp("#263c25", "#395336", "#56793d", "#739a46", "#98b958").grey_for((139, 177, 79))


def tuft(seed, height, bend=0):
    """A cluster of tapered blades with side-light and negative space between clumps."""
    rng = random.Random(seed)
    out = Image()
    for i in range(16):
        x = rng.randrange(4, 27)
        tip = x + rng.randrange(-4, 5) + bend
        h = rng.randrange(height // 2, height)
        for w in range(3):
            line(out, x + w, 31, tip + w // 2, 31 - h + w,
                 lambda t, i=i, w=w: GRASS.at(.04 + .6*t + i*.015 - w*.07), put=True)
    return out


def flowers(seed, color, tall):
    """Fit small leafy rosettes and blooms inside the low and short cross UV windows."""
    out = Image()
    rng = random.Random(seed)
    for x in (5, 11, 16, 20, 24, 27):
        y = rng.randrange(12 if tall else 19, 24)
        line(out, x, 31, x-1, y, lambda t: shade((63, 102, 40), .68 + t*.46), put=True)
        for j in range(6):
            for i in range(7):
                if abs(i-3) + abs(j-3) <= 4:
                    out.put(x+i-4, 24+j, shade((72, 118, 42), 1.25 - .08*j - .02*i))
        if color and rng.random() > .12:
            for j in range(-2, 3):
                for i in range(-2, 3):
                    if abs(i)+abs(j) <= 3:
                        out.put(x-1+i, y+j, shade(hexc(color), 1-.09*j-.04*i))
    return out


def textures():
    """Bind the inventory names without reusing the previous painted plant sheets."""
    reed = silhouette("stalk")
    for row in reed.px:
        for x, pixel in enumerate(row):
            if pixel[3]:
                row[x] = shade((173, 153, 67), pixel[0]/220)
    return {
        "grass_plant": tuft(601, 27), "grass_plant_bent": tuft(602, 25, 4),
        "short_grass": tuft(609, 17), "short_grass_bent": tuft(613, 16, -3),
        "meadow_clover": flowers(633, None, False),
        "meadow_clover_bloom": flowers(638, "#ffdba1", False),
        "meadow_yarrow": flowers(630, "#fff9d5", True),
        "meadow_tussock": tuft(631, 22, 2),
        "fern": silhouette("leaf"), "reed": reed,
        "seed_grass": tuft(632, 26, -2), "poppy": flowers(878, "#d74036", True),
    }
