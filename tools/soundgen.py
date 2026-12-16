#!/usr/bin/env python3
"""Synthesize original weather, water and material cues with the same Vorbis encoder."""
import random
import subprocess
import sys
from array import array
from math import cos, exp, sin, sqrt, tau
from pathlib import Path

RATE = 24000
OUT = Path(__file__).resolve().parents[1] / "assets/content/assets/horizon/sounds/ambient"


def encode(name, samples, directory=OUT):
    """Normalize peaks and hold the Ogg stream identifier fixed for reproducible assets."""
    peak = max(map(abs, samples))
    data = array("f", (value * .82 / peak for value in samples))
    if sys.byteorder != "little":
        data.byteswap()
    # One packet per page gives Lewton an exact preceding granule for trimming
    # each short effect's last packet. Keep the long ambience streams unchanged.
    paging = ["-page_duration", "1"] if len(samples) < RATE else []
    subprocess.run([
        "ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "f32le", "-ar", str(RATE),
        "-ac", "1", "-i", "pipe:0", "-map_metadata", "-1", "-c:a", "libvorbis",
        "-q:a", "3", "-fflags", "+bitexact", "-flags:a", "+bitexact",
        *paging, str(directory / f"{name}.ogg"),
    ], input=data.tobytes(), check=True)
    print(f"wrote {directory.name}/{name}.ogg ({len(data) / RATE:.3f} s)")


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


def turbulence(rng, samples, low, high, gain, surges):
    """Add one band of aerated water with independent, smoothly varying pressure."""
    count = len(samples)
    noise = [rng.uniform(-1., 1.) for _ in samples]
    lp = 1. - exp(-tau * high / RATE)
    hp = 1. - exp(-tau * low / RATE)
    fast = mid = slow = 0.
    # Warm up with the end of this exact loop, including the slowest bass pole.
    for i in range(-RATE // 5, count):
        fast += lp * (noise[i] - fast)
        mid += lp * (fast - mid)
        slow += hp * (mid - slow)
        if i >= 0:
            noise[i] = mid - slow

    scale = gain * sqrt(count / sum(x*x for x in noise))
    knots = [rng.uniform(-1., 1.) for _ in range(surges)]
    knots.append(knots[0])
    for i, value in enumerate(noise):
        k, fraction = divmod(i * surges, count)
        blend = .5 - .5 * cos(.5 * tau * fraction / count)
        pressure = knots[k] + (knots[k+1] - knots[k]) * blend
        samples[i] += scale * value * (1. + .38 * pressure)


def bubbles(rng, samples, clusters, low, high, gain):
    """Scatter short, rising bubble resonances in irregular groups around eddies."""
    count = len(samples)
    for _ in range(clusters):
        origin = rng.randrange(count)
        center = low * (high / low) ** rng.random()
        level = gain * rng.uniform(.35, 1.)
        for _ in range(rng.randrange(5, 16)):
            start = origin + int(rng.expovariate(24.) * RATE)
            pitch = center * rng.uniform(.67, 1.45)
            bend = rng.uniform(.025, .18)
            length = int(RATE * rng.uniform(.012, .047) * sqrt(900. / pitch))
            amp = level * rng.uniform(.15, 1.)
            phase = rng.random() * tau
            # A soft onset and a faster decay at high frequencies avoid a pitched whistle.
            for i in range(length):
                t = i / length
                envelope = min(1., i / 18.) * (1. - t)**4
                phase += tau * pitch * (1. + bend * t) / RATE
                samples[(start+i) % count] += amp * envelope * sin(phase)


def water(seed, seconds, bands, eddies):
    """Mix a circular, mono field of rushing water and intermittent close bubbles."""
    rng = random.Random(seed)
    samples = [0.] * (seconds * RATE)
    for band in bands:
        turbulence(rng, samples, *band)
    for density, low, high, gain in eddies:
        bubbles(rng, samples, seconds * density, low, high, gain)
    # The measured headphone response strongly emphasizes 2.3 kHz. A broad
    # bell cut keeps continuous spray from masking bubbles and the landing's bass.
    # Bake it into these loops so other positional effects keep their presence peak.
    omega = tau * 2350. / RATE
    alpha = sin(omega) / (2. * 1.25)
    gain = 10. ** (-13. / 40.)
    b0, b2 = 1. + alpha * gain, 1. - alpha * gain
    a0, a2 = 1. + alpha / gain, 1. - alpha / gain
    middle = -2. * cos(omega)
    x1 = x2 = y1 = y2 = 0.
    for i in range(-RATE // 20, len(samples)):
        # Round rare overlapping transients before filtering the circular signal.
        v = samples[i]
        x = v / sqrt(1. + .64*v*v)
        y = (b0*x + middle*(x1-y1) + b2*x2 - a2*y2) / a0
        x1, x2, y1, y2 = x, x1, y, y1
        if i >= 0:
            samples[i] = y
    return samples


# Order is part of the seed contract. Each surface has two modes, a noise band and a tone mix.
MATERIALS = {
    "wood": (185, 425, 240, 2600, .58),
    "stone": (380, 1060, 620, 5400, .36),
    "earth": (105, 175, 170, 1850, .18),
    "snow": (130, 220, 850, 4800, .06),
}
# Duration, attack and decay in milliseconds, pitch ratio, then secondary impacts (ms, gain).
ACTIONS = {
    "step": (155, 3, 34, .94, [(42, .45)]),
    "land": (245, 2, 58, .73, [(24, .65), (77, .30)]),
    "hit": (105, 1, 22, 1.22, [(17, .16)]),
    "break": (285, 1, 46, 1.08, [(26, .73), (64, .50), (114, .24)]),
    "place": (175, 2, 38, .82, [(33, .40)]),
}


def impact(rng, material, action, variant):
    """Mix independently enveloped resonances and filtered grains into one dry impact."""
    first, second, low, high, share = MATERIALS[material]
    duration, attack, decay, pitch, echoes = ACTIONS[action]
    per_ms = RATE // 1000
    samples = [0.] * (duration * per_ms)
    pitch *= (.97, 1.03)[variant]
    lp = 1. - exp(-tau * low / RATE)
    hp = 1. - exp(-tau * high / RATE)
    for pulse, (delay, gain) in enumerate([(0, 1.), *echoes]):
        # Stagger only the second pulse so the two files have distinct contact rhythms.
        if pulse == 1 and variant:
            delay *= 1.12
        start = round(delay * per_ms)
        count = len(samples) - start
        slow = fast = 0.
        grain, tone = [], []
        for i in range(count):
            white = rng.uniform(-1., 1.)
            slow += lp * (white - slow)
            fast += hp * (white - fast)
            grain.append(fast - slow)
            phase = tau * pitch * i / RATE
            tone.append(sin(first * phase) + .45 * sin(second * phase))
        # Match RMS before blending so changing the band cannot overpower the resonance.
        tone_scale = share * sqrt(count / sum(x*x for x in tone))
        grain_scale = (1. - share) * sqrt(count / sum(x*x for x in grain))
        for i in range(count):
            t = i / per_ms
            envelope = gain * min(1., t / attack) * exp(-t / decay)
            noise = grain[i] * grain_scale
            if material == "snow":
                noise *= .4 + .6 * sin(.5 * tau * 7 * i / count)**2
            samples[start+i] += envelope * (tone[i] * tone_scale + noise)

    # Finish at zero even when the last fragment still has energy at the cut.
    fade = 8 * per_ms
    for i in range(fade):
        samples[-1-i] *= .5 - .5 * cos(.5 * tau * i / (fade - 1))
    if material == "snow":
        # Preserve the brittle crests but lower the dense grain bed relative to
        # them before peak normalization. Vorbis otherwise overshoots on snow.
        peak = max(map(abs, samples))
        samples = [x * (1. + .4 * (x / peak)**4) for x in samples]
    return samples


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    encode("rain", rain(random.Random(42391)))
    encode("thunder", thunder(random.Random(19504)))
    # Stagger loop durations so nearby sources do not breathe in lockstep.
    encode("stream", water(17853, 11, [
        (165, 470, .030, 13), (550, 1800, .055, 43), (2300, 6400, .036, 88),
    ], [(18, 410, 1520, .41), (29, 1350, 4500, .19)]))
    encode("river", water(81493, 9, [
        (80, 355, .074, 8), (270, 1300, .098, 24), (1300, 5300, .062, 57),
    ], [(29, 280, 1300, .31), (42, 1100, 3500, .15)]))
    encode("waterfall", water(26137, 10, [
        (40, 174, .147, 14), (125, 470, .145, 36),
        (430, 1450, .059, 64), (1900, 6900, .031, 120),
    ], [(23, 120, 550, .45), (28, 1050, 3200, .09)]))
    # Independent seeds keep each action stable when unrelated loops change.
    for a, action in enumerate(ACTIONS):
        for m, material in enumerate(MATERIALS):
            directory = OUT.parent / "material" / material
            directory.mkdir(parents=True, exist_ok=True)
            for v in range(2):
                rng = random.Random(640000 + 100*m + 10*a + v)
                encode(f"{action}_{v+1:02}", impact(rng, material, action, v), directory)
