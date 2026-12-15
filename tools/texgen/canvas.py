"""Shared drawing primitives for the texture generator: PNG output, colour ramps, tileable noise."""
import struct
import zlib

# Texels per block edge for every block, item and part texture.
EDGE = 32
CLEAR = (0, 0, 0, 0)


def hexc(s):
    """Parses `#rrggbb` into an RGB tuple."""
    return tuple(int(s[i:i + 2], 16) for i in (1, 3, 5))


def shade(c, k):
    """Scales an RGB(A) colour's RGB by `k`, keeping alpha opaque."""
    return (*(max(0, min(255, round(v * k))) for v in c[:3]), 255)


def mix(a, b, t):
    """Blends two colours' RGB by `t` into an opaque colour."""
    return (*(round(x + (y - x) * t) for x, y in zip(a[:3], b[:3])), 255)


def clamp01(t):
    """Clamps `t` into [0, 1]."""
    return max(0.0, min(1.0, t))


def smoothstep(t):
    """Ease a normalized distance with zero slope at both ends."""
    return t * t * (3 - 2 * t)


def stretch(t, lo=0.3, hi=0.7):
    """Widens the noise's mid range to the full [0, 1]."""
    return clamp01((t - lo) / (hi - lo))


class Ramp:
    """Dark-to-light swatches; a value in [0, 1] snaps to the nearest one."""

    def __init__(self, *swatches):
        self.swatches = [hexc(s) if isinstance(s, str) else tuple(s) for s in swatches]

    def at(self, t):
        """The swatch nearest to `t`, as an opaque RGBA colour."""
        last = len(self.swatches) - 1
        return (*self.swatches[max(0, min(last, round(t * last)))], 255)

    def grey_for(self, tint):
        """A grey ramp that the engine's biome `tint` multiplies back into roughly this ramp."""
        # Least-squares grey g minimising |g * tint / 255 - swatch| over the three channels.
        norm = sum(t * t for t in tint)
        return Ramp(*((round(min(255, 255 * sum(c * t for c, t in zip(sw, tint)) / norm)),) * 3
                      for sw in self.swatches))


class Field:
    """Tileable fractal value noise over a `w`×`h` period; octaves are (cells x, cells y, weight)."""

    def __init__(self, rng, octaves, w=EDGE, h=EDGE):
        self.w, self.h = w, h
        self.octaves = [(cx, cy, wt, [[rng.random() for _ in range(cx)] for _ in range(cy)])
                        for cx, cy, wt in octaves]
        self.total = sum(wt for _, _, wt, _ in self.octaves)

    def at(self, x, y):
        """Noise in [0, 1] at a texel position; wraps at the period."""
        value = 0.0
        for cx, cy, wt, grid in self.octaves:
            fx, fy = (x % self.w) * cx / self.w, (y % self.h) * cy / self.h
            x0, y0 = int(fx), int(fy)
            tx, ty = fx - x0, fy - y0
            tx, ty = smoothstep(tx), smoothstep(ty)
            row0, row1 = grid[y0 % cy], grid[(y0 + 1) % cy]
            top = row0[x0 % cx] + (row0[(x0 + 1) % cx] - row0[x0 % cx]) * tx
            bottom = row1[x0 % cx] + (row1[(x0 + 1) % cx] - row1[x0 % cx]) * tx
            value += (top + (bottom - top) * ty) * wt
        return value / self.total


class Image:
    """A mutable RGBA image; texel access wraps so tileable features cross the edges."""

    def __init__(self, w=EDGE, h=None, fill=CLEAR):
        self.w, self.h = w, h or w
        self.px = [[fill] * self.w for _ in range(self.h)]

    @classmethod
    def from_fn(cls, fn, w=EDGE, h=None):
        """An image whose texel (x, y) is `fn(x, y)`."""
        img = cls(w, h)
        img.px = [[fn(x, y) for x in range(img.w)] for y in range(img.h)]
        return img

    def get(self, x, y):
        """The texel at (x, y), wrapping."""
        return self.px[int(y) % self.h][int(x) % self.w]

    def set(self, x, y, c):
        """Sets the texel at (x, y), wrapping."""
        self.px[int(y) % self.h][int(x) % self.w] = c

    def put(self, x, y, c):
        """Sets the texel at (x, y) only inside the image, for features that must not wrap."""
        if 0 <= x < self.w and 0 <= y < self.h:
            self.px[int(y)][int(x)] = c

    def stamp(self, x, y, rows, colour_at):
        """Puts a character sprite with its top left at (x, y): each digit is passed to
        `colour_at` for its colour, and spaces stay clear."""
        for dy, row in enumerate(rows):
            for dx, value in enumerate(row):
                if value != " ":
                    self.put(x + dx, y + dy, colour_at(int(value)))

    def copy(self):
        """A deep copy."""
        out = Image(self.w, self.h)
        out.px = [row[:] for row in self.px]
        return out

    def outline(self, colour):
        """Draws `colour` on clear texels that touch an opaque one."""
        src = self.copy()
        for y in range(self.h):
            for x in range(self.w):
                if src.px[y][x][3] == 0 and any(
                        0 <= x + dx < self.w and 0 <= y + dy < self.h and src.px[y + dy][x + dx][3]
                        for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1))):
                    self.px[y][x] = colour

    @staticmethod
    def stack(frames):
        """A vertical animation strip of equally sized `frames`."""
        out = Image(frames[0].w, frames[0].h * len(frames))
        out.px = [row for frame in frames for row in frame.px]
        return out

    def write(self, path):
        """Writes the image as an 8-bit RGBA PNG."""
        raw = b"".join(b"\0" + bytes(c for px in row for c in px) for row in self.px)

        def chunk(tag, data):
            return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

        header = struct.pack(">IIBBBBB", self.w, self.h, 8, 6, 0, 0, 0)
        with open(path, "wb") as out:
            out.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                      + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def line(img, x0, y0, x1, y1, colour_at, put=False):
    """Plots a one-texel line; `colour_at(t)` gives the colour at fraction `t` along it."""
    steps = max(1, round(max(abs(x1 - x0), abs(y1 - y0)) * 2))
    plot = img.put if put else img.set
    for k in range(steps + 1):
        t = k / steps
        plot(round(x0 + (x1 - x0) * t), round(y0 + (y1 - y0) * t), colour_at(t))


def lumps(img, rng, count, palette, size=(1, 2)):
    """Small 1-3 texel flecks, each brighter on its first texel."""
    for _ in range(count):
        x, y = rng.randrange(img.w), rng.randrange(img.h)
        c = hexc(rng.choice(palette))
        for k in range(rng.randint(*size)):
            img.set(x + (k == 1), y + (k == 2), shade(c, 1.1 if k == 0 else 0.92))

