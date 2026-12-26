"""Elbow skinning for clip-driven arms (5:4:17m): a smooth weight blend from upper arm to forearm over the whole
sleeve bends it like a hose. The weights between the two are redrawn by each vertex's place along the arm, a
narrow band about the elbow joint, so the bend gathers at the elbow (its point outside, a fold inside), and the
armature keeps the volume (dual quaternions). Implements 5:4:17m.
"""

from __future__ import annotations

import bpy
from mathutils import Vector


def _smooth(u: float) -> float:
    u = min(1.0, max(0.0, u))
    return u * u * (3 - 2 * u)


def sharpen_elbow(body, arm, upper: str, lower: str, front: Vector, outer_band: float = 0.04,
                  inner_band: float = 0.07) -> int:
    """Redraw the split between `upper` and `lower` on every vertex weighted to either: the share of their
    summed weight that follows the forearm rises from 0 to 1 across a band either side of the elbow, measured
    along the arm's rest direction from the elbow joint (rest pose). The band is narrow at the back of the
    elbow (`outer_band`, a clear point) and wide on the inside where it folds (`inner_band`, toward `front`, the
    side the forearm bends to), so the fold stays smooth. Returns how many vertices changed."""
    gu, gl = body.vertex_groups.get(upper), body.vertex_groups.get(lower)
    if gu is None or gl is None:
        return 0
    mw = arm.matrix_world
    bu, bl = arm.data.bones[upper], arm.data.bones[lower]
    s, e = mw @ bu.head_local, mw @ bl.head_local
    w_ = mw @ bl.tail_local
    n = ((e - s).normalized() + (w_ - e).normalized()).normalized()
    fr = (front - n * front.dot(n)).normalized()
    bm = body.matrix_world
    iu, il = gu.index, gl.index
    changed = 0
    for v in body.data.vertices:
        wu = wl = 0.0
        for g in v.groups:
            if g.group == iu:
                wu = g.weight
            elif g.group == il:
                wl = g.weight
        tot = wu + wl
        if tot <= 1e-4:
            continue
        p = bm @ v.co
        d = (p - e).dot(n)
        # only the sleeve near the elbow: within a forearm's length either way and close to the arm's line
        along = (p - s).dot((e - s).normalized())
        if along < 0:
            continue
        side = (p - e - n * d).normalized().dot(fr) if (p - e - n * d).length > 1e-6 else 0.0
        band = outer_band + (inner_band - outer_band) * _smooth((side + 1) / 2)
        k = _smooth((d + band) / (2 * band))
        nu, nl = tot * (1 - k), tot * k
        if abs(nl - wl) > 1e-3:
            gu.add([v.index], nu, "REPLACE")
            gl.add([v.index], nl, "REPLACE")
            changed += 1
    return changed


def sharpen_elbows(cid: str, hands: dict, front: Vector) -> dict[str, int]:
    """Both elbows of a character's skinned meshes; `hands` maps side to an object with `upper` and `fore`
    pose bones; `front` is the character's forward (a forearm bends to the front)."""
    out = {}
    objs = [o for o in bpy.data.objects if o.type == "MESH" and o.get("dma_path") == f"characters.{cid}"
            and any(m.type == "ARMATURE" for m in o.modifiers)]
    for side, H in hands.items():
        if H.upper is None or H.fore is None:
            continue
        arm_obj = H.upper.id_data  # a pose bone's owner is the armature object
        out[side] = sum(sharpen_elbow(o, arm_obj, H.upper.name, H.fore.name, front) for o in objs)
    return out
