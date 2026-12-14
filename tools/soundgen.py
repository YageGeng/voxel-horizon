#!/usr/bin/env python3
"""Synthesize the original weather cues. Only the Vorbis encoder needs ffmpeg."""
from array import array
from math import exp, sin, tau
from pathlib import Path
import random
import subprocess
import sys


RATE = 24000
OUT = Path(__file__).resolve().parents[1] / "assets/content/assets/horizon/sounds/ambient"


def encode(name, samples):
    """Normalize peaks and hold the Ogg stream identifier fixed for reproducible assets."""
    peak = max(map(abs, samples))
    data = array("f", (value * .82 / peak for value in samples))
    if sys.byteorder != "little":
        data.byteswap()
    subprocess.run([
        "ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "f32le", "-ar", str(RATE),
        "-ac", "1", "-i", "pipe:0", "-map_metadata", "-1", "-c:a", "libvorbis",
        "-q:a", "3", "-fflags", "+bitexact", "-flags:a", "+bitexact",
        str(OUT / f"{name}.ogg"),
    ], input=data.tobytes(), check=True)
    print(f"wrote {name}.ogg ({len(data) / RATE:.1f} s)")


def rain(rng):
    """Combine a band-limited rain bed with short pitched impacts at many depths."""
    count = 9 * RATE
    hiss = [rng.uniform(-1., 1.) for _ in range(count)]
    drops = [.135 * (v + .49 * hiss[i-1] - .83 * hiss[i-3] - .66 * hiss[i-6])
             for i, v in enumerate(hiss)]
    for _ in range(3800):
        start = rng.randrange(count)
        gain = .045 + rng.random()**4 * .6
        pitch = rng.uniform(430, 4300)
        duration = rng.randrange(100, 530)
        for i in range(duration):
            t = i / duration
            pulse = gain * (1.-t)**4 * min(i/7., 1.)
            tone = sin(tau * (1. + .28*t) * pitch*i/RATE)
            drops[(start+i) % count] += pulse * (tone + .48*rng.uniform(-1., 1.))
    return drops


def thunder(rng):
    """Layer short pressure fronts over a rolling tail with decreasing high frequencies."""
    size = 6 * RATE
    samples = [0.] * size
    for delay, gain, span in [(0., 1., .46), (.093, .82, .6), (.36, .8, 1.4),
                              (.73, .6, 1.6), (1.1, .56, 2.), (1.87, .47, 2.8),
                              (2.15, .31, 3.7), (3.5, .21, 2.4)]:
        slow = mid = high = 0.
        start = int(delay * RATE)
        for i in range(int(span * RATE)):
            time = i / RATE
            white = rng.uniform(-1., 1.)
            high += (white - high) * .084
            mid += (high - mid) * .024
            slow += (mid - slow) * .008
            attack = min(1., time / (.006 + delay * .18))
            envelope = gain * attack * (1. - time/span)**2
            snap = (.41 * high + .13 * white) * exp(-18.*(time+delay))
            samples[start+i] += envelope * (3.8 * (mid - slow) + snap)
    return samples


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    encode("rain", rain(random.Random(42391)))
    encode("thunder", thunder(random.Random(19504)))
