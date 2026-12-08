"""Keyframed player animations, written into the shape file by `texgen.py`.

Every value is original; only the conventions follow Vintage Story's: 30 frames per second,
rotations in degrees and offsets in 1/16 m relative to the rest pose. First person plays the
same animations on the same model, seen from its eyes, so carrying and swinging poses hold the
tool where the eyes can see it.

Angle conventions on this rig (the model faces -Z, its right is +X):
- `rotationX` > 0 swings a hanging limb forward; on a shin it bends the knee the wrong way, so
  knees bend with negative values and elbows with positive ones. On the chest, < 0 leans forward.
- `rotationZ` > 0 lifts the right arm out to the side (the left arm uses < 0).
- `rotationY` > 0 turns toward the body's left.

Cycles are sampled from smooth functions of the phase.
"""
import math

import avatar

# Joints every movement animation names, one per body group, so each group is fully posed and
# the engine's view pitch never piles onto a stale pose.
GROUP_KEYS = tuple(name for name, role in avatar.ROLES.items() if "group" in role)
MOVEMENT = {"idle", "walk", "sprint", "jump", "fall", "land", "swim", "swimidle"}
# Stroke keyframes: ready, wind-up, impact (half the swing), follow-through, ready.
STROKE_FRAMES = (0, 9, 15, 22, 30)


def _animation(code, frames, end, keyframes):
    """One animation entry in the shape file's format, with rounded values; movement animations
    must name a joint of every body group in every keyframe."""
    out = []
    for frame, elements in keyframes:
        clean = {}
        for joint, channels in elements.items():
            kept = {k: round(v, 2) + 0.0 for k, v in channels.items() if abs(v) > 1e-3}
            clean[joint] = kept or {"rotationX": 0.0}
        if code in MOVEMENT:
            missing = set(GROUP_KEYS) - set(clean)
            assert not missing, f"{code} frame {frame} leaves {sorted(missing)} unposed"
        out.append({"frame": round(frame, 3), "elements": clean})
    return {"code": code, "quantityframes": frames, "onAnimationEnd": end, "keyframes": out}


def _cycle(frames, steps, pose):
    """Keyframes sampling `pose(phase)` at `steps` even points over one loop, ending on the
    first pose so the loop is seamless."""
    return [(frames * i / steps, pose((i % steps) / steps)) for i in range(steps + 1)]


def _r(x=0.0, y=0.0, z=0.0):
    """A rotation channel set in degrees."""
    return {"rotationX": x, "rotationY": y, "rotationZ": z}


# --- Poses. -----------------------------------------------------------------------------------

# Arms relaxed: a little forward and out, elbows soft.
REST_ARMS = {
    "UpperArmR": _r(4, 0, 5), "LowerArmR": _r(10),
    "UpperArmL": _r(4, 0, -5), "LowerArmL": _r(10),
}
# A tool carried ahead of the body, its head low in the eyes' view (about 18 degrees down).
READY_R = {"UpperArmR": _r(30, 0, 6), "LowerArmR": _r(52)}
# A block or item held up before the chest, high enough that the eyes see it, as a torch is
# carried.
HOLD_R = {"UpperArmR": _r(60, 0, 0), "LowerArmR": _r(55)}


def idle(phase):
    """Breathing: the chest rises and falls, the arms sway with it."""
    breath = math.sin(2 * math.pi * phase)
    return {
        "LowerTorso": _r(),
        "UpperTorso": _r(0.8 * breath),
        "UpperLegR": _r(0, 0, 1.5), "UpperLegL": _r(0, 0, -1.5),
        **{k: v | {"rotationZ": v["rotationZ"] + (0.8 * breath if "Upper" in k else 0),
                   "rotationX": v["rotationX"] + 0.6 * breath}
           for k, v in REST_ARMS.items()},
    }


def stride(legs, knee, arms, elbow, lean, twist, bob):
    """A walking or running cycle with the given amplitudes in degrees (bob in units)."""
    def pose(phase):
        s, c = math.sin(2 * math.pi * phase), math.cos(2 * math.pi * phase)
        return {
            # The pelvis dips while the legs are spread and turns against the shoulders.
            "LowerTorso": _r(0, twist * 0.8 * s) | {"offsetY": -bob * s * s},
            "UpperTorso": _r(-lean, -twist * s),
            "Neck": _r(0, twist * 0.2 * s),
            "UpperLegR": _r(legs * s), "UpperLegL": _r(-legs * s),
            # The leg swinging forward lifts its foot; the planted one stays nearly straight.
            "LowerLegR": _r(-(4 + knee * max(0.0, c))), "LowerLegL": _r(-(4 + knee * max(0.0, -c))),
            "UpperArmR": _r(-arms * s, 0, 5), "UpperArmL": _r(arms * s, 0, -5),
            "LowerArmR": _r(12 + elbow * max(0.0, -s)), "LowerArmL": _r(12 + elbow * max(0.0, s)),
        }
    return pose


WALK = stride(legs=28, knee=48, arms=22, elbow=18, lean=3, twist=5, bob=1.0)
SPRINT = stride(legs=44, knee=85, arms=42, elbow=55, lean=11, twist=8, bob=1.6)


def swim(phase):
    """Breaststroke with the body pitched forward and the head raised to look ahead."""
    s, c = math.sin(2 * math.pi * phase), math.cos(2 * math.pi * phase)
    reach = 0.5 + 0.5 * c
    return {
        "LowerTorso": _r(-62),
        "UpperTorso": _r(0),
        "Neck": _r(45),
        "UpperArmR": _r(150 - 55 * (1 - reach), 0, 10 + 45 * (1 - reach)),
        "UpperArmL": _r(150 - 55 * (1 - reach), 0, -10 - 45 * (1 - reach)),
        "LowerArmR": _r(15 + 45 * max(0.0, s)), "LowerArmL": _r(15 + 45 * max(0.0, s)),
        "UpperLegR": _r(-6 + 14 * s), "UpperLegL": _r(-6 - 14 * s),
        "LowerLegR": _r(-18), "LowerLegL": _r(-18),
    }


def swim_idle(phase):
    """Treading water: upright, arms sculling at the sides, slow kicks."""
    s = math.sin(2 * math.pi * phase)
    return {
        "LowerTorso": _r(-12, 0, 0),
        "UpperTorso": _r(0),
        "UpperArmR": _r(25, 0, 35 + 10 * s), "UpperArmL": _r(25, 0, -35 - 10 * s),
        "LowerArmR": _r(35), "LowerArmL": _r(35),
        "UpperLegR": _r(10 * s), "UpperLegL": _r(-10 * s),
        "LowerLegR": _r(-25), "LowerLegL": _r(-25),
    }


# Held poses in the air: knees drawn up while rising, arms out while falling.
JUMP = {"LowerTorso": _r(), "UpperTorso": _r(-4),
        "UpperLegR": _r(30), "LowerLegR": _r(-45), "UpperLegL": _r(8), "LowerLegL": _r(-22),
        "UpperArmR": _r(-15, 0, 14), "UpperArmL": _r(25, 0, -14),
        "LowerArmR": _r(25), "LowerArmL": _r(25)}
FALL = {"LowerTorso": _r(), "UpperTorso": _r(2),
        "UpperLegR": _r(12), "LowerLegR": _r(-18), "UpperLegL": _r(-6), "LowerLegL": _r(-10),
        "UpperArmR": _r(18, 0, 32), "UpperArmL": _r(18, 0, -32),
        "LowerArmR": _r(20), "LowerArmL": _r(20)}
# A short crouch absorbing the fall, then standing.
LANDING = [(0, {"LowerTorso": _r() | {"offsetY": -2.2}, "UpperTorso": _r(-14),
                "UpperLegR": _r(32), "LowerLegR": _r(-58), "UpperLegL": _r(32), "LowerLegL": _r(-58),
                "UpperArmR": _r(20, 0, 12), "UpperArmL": _r(20, 0, -12)}),
           (6, idle(0))]


def stroke(windup, impact, follow, ready=None):
    """A 30-frame stroke over the right arm, the left arm and the chest."""
    ready = ready or {**READY_R, "UpperArmL": REST_ARMS["UpperArmL"], "LowerArmL": REST_ARMS["LowerArmL"],
                      "UpperTorso": _r()}
    return list(zip(STROKE_FRAMES, (ready, windup, impact, follow, ready)))


PICKAXE = stroke(
    windup={"UpperTorso": _r(6, -8), "UpperArmR": _r(165, 0, 14), "LowerArmR": _r(48),
            "UpperArmL": _r(120, 0, -18), "LowerArmL": _r(60)},
    impact={"UpperTorso": _r(-16, 6), "UpperArmR": _r(72, 0, 2), "LowerArmR": _r(10),
            "UpperArmL": _r(52, 0, -10), "LowerArmL": _r(30)},
    follow={"UpperTorso": _r(-9, 3), "UpperArmR": _r(48, 0, 6), "LowerArmR": _r(26),
            "UpperArmL": _r(30, 0, -8), "LowerArmL": _r(25)},
)
AXE = stroke(
    windup={"UpperTorso": _r(2, -24), "UpperArmR": _r(128, 0, 48), "LowerArmR": _r(72),
            "UpperArmL": _r(60, 0, -12), "LowerArmL": _r(50)},
    impact={"UpperTorso": _r(-10, 16), "UpperArmR": _r(72, 0, -6), "LowerArmR": _r(12),
            "UpperArmL": _r(45, 0, -8), "LowerArmL": _r(35)},
    follow={"UpperTorso": _r(-6, 10), "UpperArmR": _r(50, 0, 2), "LowerArmR": _r(28),
            "UpperArmL": _r(25, 0, -8), "LowerArmL": _r(25)},
)
SHOVEL = stroke(
    # Drawn back high, then thrust forward into the face of the block ahead.
    windup={"UpperTorso": _r(4), "UpperArmR": _r(70, 0, 10), "LowerArmR": _r(100),
            "UpperArmL": _r(80, 0, -8), "LowerArmL": _r(70)},
    impact={"UpperTorso": _r(-10), "UpperArmR": _r(62, 0, 6), "LowerArmR": _r(22),
            "UpperArmL": _r(66, 0, -6), "LowerArmL": _r(28)},
    follow={"UpperTorso": _r(-7), "UpperArmR": _r(52, 0, 8), "LowerArmR": _r(36),
            "UpperArmL": _r(50, 0, -6), "LowerArmL": _r(35)},
)
PUNCH = stroke(
    windup={"UpperTorso": _r(0, -12), "UpperArmR": _r(40, 0, 12), "LowerArmR": _r(105),
            "UpperArmL": _r(20, 0, -8), "LowerArmL": _r(40)},
    impact={"UpperTorso": _r(-4, 12), "UpperArmR": _r(84, 0, -4), "LowerArmR": _r(6),
            "UpperArmL": _r(10, 0, -6), "LowerArmL": _r(30)},
    follow={"UpperTorso": _r(-2, 6), "UpperArmR": _r(60, 0, 4), "LowerArmR": _r(40),
            "UpperArmL": _r(8, 0, -6), "LowerArmL": _r(20)},
    ready={**REST_ARMS, "UpperTorso": _r()},
)
REACH = [(0, {**READY_R, "UpperTorso": _r()}),
         (3, {"UpperArmR": _r(62, 0, 4), "LowerArmR": _r(28), "UpperTorso": _r(-6, 4)}),
         (8, {**READY_R, "UpperTorso": _r()})]


# The left fist supports the lower-left corner; both elbows stay outside the working face.
# The right fist stays beside the flake so the protruding edge of its flint makes contact.
KNAP_HOLD = {"UpperArmL": _r(41, -34, -24), "LowerArmL": _r(96)}
KNAP_READY = {"UpperTorso": _r(), **KNAP_HOLD, "UpperArmR": _r(58, 24, 28), "LowerArmR": _r(112)}
KNAP_HIT = {"UpperTorso": _r(), **KNAP_HOLD, "UpperArmR": _r(43, 40.6, 42.6), "LowerArmR": _r(112.8)}
KNAP_RECOIL = {"UpperTorso": _r(), "UpperArmL": _r(40, -34, -24), "LowerArmL": _r(94),
               "UpperArmR": _r(61, 22, 28), "LowerArmR": _r(112)}


def _mirrored_name(joint):
    """The joint on the other side of the body: `…R` and `…L` swap, as do the two hand
    anchors; joints on the centre line keep their name."""
    if joint == "ItemAnchor":
        return "ItemAnchorL"
    if joint == "ItemAnchorL":
        return "ItemAnchor"
    if joint.endswith("R"):
        return joint[:-1] + "L"
    if joint.endswith("L"):
        return joint[:-1] + "R"
    return joint


def mirror(pose):
    """`pose` reflected across the body's centre plane: sides swap, and every joint's turns
    about Y and Z and its X offset change sign. Mirroring twice gives `pose` back."""
    flipped = {"rotationY", "rotationZ", "offsetX"}
    return {_mirrored_name(joint): {k: -v if k in flipped else v for k, v in channels.items()}
            for joint, channels in pose.items()}


def _mirror_keys(keyframes):
    """Each keyframe of `keyframes` mirrored."""
    return [(frame, mirror(pose)) for frame, pose in keyframes]


def animations():
    """Every animation."""
    out = []

    def add(code, frames, end, keyframes):
        out.append(_animation(code, frames, end, keyframes))

    def still(pose):
        return [(0, pose), (1, pose)]

    add("idle", 90, "Repeat", _cycle(90, 8, idle))
    add("walk", 20, "Repeat", _cycle(20, 8, WALK))
    add("sprint", 14, "Repeat", _cycle(14, 8, SPRINT))
    add("jump", 6, "Hold", still(JUMP))
    add("fall", 6, "Hold", still(FALL))
    add("land", 6, "Stop", LANDING)
    add("swim", 30, "Repeat", _cycle(30, 8, swim))
    add("swimidle", 40, "Repeat", _cycle(40, 8, swim_idle))
    add("pickaxe", 30, "Stop", PICKAXE)
    add("axechop", 30, "Stop", AXE)
    add("shoveldig", 30, "Stop", SHOVEL)
    add("breakhand", 30, "Stop", PUNCH)
    add("helditemready", 60, "Repeat", still(READY_R))
    add("holdblock", 60, "Repeat", still(HOLD_R))
    add("placeblock", 8, "Stop", REACH)
    add("interact", 8, "Stop", REACH)
    add("knapready", 60, "Repeat", still(KNAP_READY))
    add("knapstrike", 8, "Stop", [(0, KNAP_READY), (4, KNAP_HIT), (8, KNAP_READY)])
    add("knapbounce", 5, "Stop", [(0, KNAP_READY), (2, KNAP_RECOIL), (5, KNAP_READY)])
    # The off hand's carries and placement: the right hand's, mirrored onto the left.
    add("helditemready_l", 60, "Repeat", _mirror_keys(still(READY_R)))
    add("holdblock_l", 60, "Repeat", _mirror_keys(still(HOLD_R)))
    add("placeblock_l", 8, "Stop", _mirror_keys(REACH))
    return out


for _code, _keys in (("pickaxe", PICKAXE), ("placeblock", REACH), ("land", LANDING)):
    for _frame, _pose in _keys:
        assert mirror(mirror(_pose)) == _pose, f"{_code} frame {_frame} does not mirror back"
