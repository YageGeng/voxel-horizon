"""An original stepped mountain vista for the world picker, using the terrain palette."""
import math
import random

from canvas import Image, hexc, mix, shade


def panorama():
    """Layer mountain ridges, cloud banks, a lake and a stand of foreground pines."""
    w, h = 640, 360
    img = Image(w, h)
    rng = random.Random(445)
    for y in range(h):
        for x in range(w):
            distance = math.hypot(x - 482, y - 109)
            sky = mix(hexc("#273758"), hexc("#ffc37c"), min(1, (y / 166)**1.2))
            sky = mix(sky, hexc("#ffdf9a"), .6 * max(0, 1 - distance/113)**1.5)
            if max(abs(x-482), abs(y-109)) < 19 and abs(x-482)+abs(y-109) < 28:
                sky = (*hexc("#fff1bc"), 255)
            img.put(x, y, sky)
    for _ in range(52):
        x, y = rng.randrange(w), rng.randrange(16, 153)
        width = rng.randint(12, 95)
        for i in range(4):
            length = width * (i+1) // 4
            for xx in range(x-length//2, x+length//2):
                for yy in range(y+i*2, y+i*2+2):
                    img.put(xx, yy, mix(img.get(xx, yy), hexc("#ffdbba"), .10 + i*.035))
    for layer, color in enumerate(("#9b8291", "#706780", "#435672", "#29465b")):
        heights = []
        for x in range(w):
            k = .67*math.sin(x*.024+layer*2) + .21*math.cos(x*.043-.3*layer)
            ridge = abs(math.sin(x*.035+1.9*layer))**.8
            a = 112+layer*34 - k*43 - ridge*28 + 32*math.exp(-((x-463)/74)**2)
            heights.append(int(a + 3*math.sin(x*.16) + rng.uniform(-1, 1)))
        for x, y0 in enumerate(heights):
            slope = heights[min(w-1, x+4)] - heights[max(0, x-4)]
            for y in range(y0, h):
                depth = y-y0
                light = slope > 0 if x<482 else slope<0
                band = ((x + (depth//3)*2)//9) % 4
                c = shade(hexc(color), (1.12 if light else .88) + .028*band)
                if layer < 3 and y < 115 + layer*12 + 5*math.cos(x*.34) and depth < 14 + 10*math.sin(x*.24):
                    c = shade(hexc("#e8d8cf" if light else "#a39eb1"), 1-.015*band)
                img.put(x, y, mix(c, hexc("#ac9cae"), min(.29, depth*.003)))
    for y in range(220, h):
        for x in range(w):
            c = mix(hexc("#8fb9bd"), hexc("#1a4359"), (y-220)/148)
            shimmer = max(0, 1 - abs(x - 482 + 4*math.sin(y)) / (18 + (y-220)*.35))
            img.put(x, y, mix(c, hexc("#f5bd7b"), shimmer*rng.uniform(.35,.95)))
    for i in range(65):
        x, y = rng.randrange(w), rng.randrange(222, 305)
        for xx in range(x, x+rng.randint(3, 28)):
            img.put(xx, y, shade(img.get(xx, y), 1.16))
    for layer, base in enumerate(("#244150", "#142e3a", "#0c202c")):
        for x in range(w):
            y = int(222 + 39*layer + 46*math.sin(x*.009-1.5+layer*.5) + 14*math.sin(x*.023))
            for j in range(y, h):
                img.put(x, j, shade(hexc(base), 1.04 if j-y < 4 else .9))
            if x % (4+3*layer):
                continue
            size = int(rng.uniform(8, 24)*(layer+1)*(1.4 if x < 100 or x > 560 else .55))
            for j in range(size):
                edge = int((j*.19) * (.54 + .46*((j*5/size) % 1)))
                for dx in range(-edge, edge+1):
                    img.put(x+dx, y-size+j, shade(hexc(base), 1.18 if dx > 0 else .94))
    return img
