"""Casting look-dev candidates into a scene: load, fix, rig, scale, seat, and hold the mug.

Implements 5:4:7j, 5:4:7m (collar tuck through shape keys), 5:4:7n (scalp under the groom) (with the pose
conventions of 5:4:7a and 5:4:7c). A candidate is a
self-contained `.blend` under `.cache/candidates/` (5:4:7d) facing -y with its feet at
z = 0; everything here works in the character's own frame (faces +y, its left is -x
after the turn), so it holds for Mixamo-style and MPFB game-engine rigs alike.
"""

from __future__ import annotations

import math
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

from ..cache import candidate_path
from ..recipe import Character, Recipe
from . import prims as P

# Character-frame directions (faces +y, its left is -x); `s` is -1 for the left side, +1 for the right.
THIGH = (0.1, 1.0, -0.04)  # forward, knees a little apart, thighs on the seat
SHIN = (0.02, 0.1, -1.0)  # down, feet just ahead of the knees
LEAN_DEG = 12.0  # lean toward the table and the partner
SEAT_SINK = 0.012  # a little into the seat cushion
THIGH_RADIUS = 0.075  # x height: how far below a thigh bone the body surface may lie and still bear on the seat
PELVIS_BACK = 0.02  # pelvis behind the seat centre
ELBOW_POLE = (1.0, -0.35, -1.0)  # elbows out, back and down
# Palm centre beside the mug (gap past its radius, `back` radii behind its centre so the fingers wrap its
# front, `up` of its height, low so the rim shows above the hands); hands point forward, inward and a
# little down; the palm centre lies `palm` x height ahead of the wrist.
GRIP = {"gap": 0.022, "back": 0.4, "up": 0.25, "inward": 0.4, "down": 0.1, "palm": 0.042}
# Seated partners look at each other's eyes, cheated this far toward the audience side (-y, where the
# cameras are) so faces turn three-quarter to camera; the neck takes this share of the turn, the head the rest.
GAZE_CHEAT = 0.35
AUDIENCE = (0.0, -1.0, 0.0)
NECK_SHARE = 0.4
EYE_MAX_DEG = 30.0  # the furthest the eyes turn in their sockets toward the partner's eyes


def cast(path: str, ch: Character, recipe: Recipe) -> dict:
    """Load the candidate, give it a rig if it has none, scale it to `height`, and pose it; returns what
    `gaze` needs once every character is in place."""
    src = candidate_path(ch.candidate)
    if not src.exists():
        raise RuntimeError(f"{path}.candidate {ch.candidate}: {src.name} is not in the local cache (run `studio cache pull`)")
    objs = _load(src)
    arm = next((o for o in objs if o.type == "ARMATURE"), None)
    body = _named(objs, "body")
    if arm is None:
        if not ch.rig_donor:
            raise RuntimeError(f"{path}: candidate {ch.candidate} has no armature; set {path}.rig_donor")
        arm = _rig_from_donor(body, candidate_path(ch.rig_donor), objs)
        objs.append(arm)
    else:
        _settle_arms(arm, body)
    bpy.context.view_layer.update()
    eye_parts = _eye_parts(objs)
    for fix in ch.retouch:
        _retouch(objs, fix.box, fix.below)
    if (ch.collar_height, ch.collar_girth, ch.collar_tuck) != (1.0, 1.0, 0.0):
        _collar(objs, ch.collar_height, ch.collar_girth, ch.collar_tuck)
    _scalp(objs)
    head_bone = _bone_name(arm, "head")
    for o in objs:
        if o is not arm and o is not body and o.parent is None:
            _parent_to_bone(o, arm, head_bone)
    neck = _find(arm, "neck", "neck_01")
    for o in objs:  # a collar follows the neck, not the turning head, so it stays seated on the scarf
        if neck is not None and o.name.split(".")[0] == "turtleneck":
            _parent_to_bone(o, arm, neck.name)
    _mitten_fingers(arm, body)
    for o in objs:
        P.tag(o, path)

    g = P.root(path, ch.position, ch.rotation_deg)
    holder = bpy.data.objects.new(f"{path}.holder", None)
    bpy.context.scene.collection.objects.link(holder)
    holder.parent = g
    P.tag(holder, path)
    bpy.context.view_layer.update()
    lo, hi = _mesh_bounds(objs)
    for o in objs:
        if o.parent is None:
            o.parent = holder
    s = ch.height / (hi.z - lo.z)
    holder.scale = (s, s, s)
    holder.rotation_euler = (0, 0, math.pi)  # look-dev faces -y; the kit's characters face +y
    holder.location.z = -lo.z * s
    bpy.context.view_layer.update()
    if (ch.bulk, ch.torso_length, ch.arm_bulk) != (1.0, 1.0, 1.0):
        _bulk(arm, ch.bulk, ch.torso_length, ch.arm_bulk)
    head = _find(arm, "head")
    rot = g.matrix_world.to_3x3().normalized()
    face_local = None
    if head is not None:  # the face's forward direction in the head bone's frame
        face_local = _bone_rot(arm, head).inverted() @ (rot @ Vector((0, 1, 0)))

    if ch.pose.startswith("seated"):
        _seat(arm, body, holder, g, ch, recipe)
        if "mug" in ch.pose:
            mug = _nearest_mug(ch, recipe)
            if mug is not None:
                _hold(arm, body, g, mug, ch.height, GRIP["up"] if ch.grip_up is None else ch.grip_up)
    else:
        _arms_down(arm, g)
    eyes = [o for o in objs if o.type == "MESH" and o.name.startswith("eye_") and "_ball" in o.name]
    cheat = GAZE_CHEAT if ch.gaze_cheat is None else ch.gaze_cheat
    return {"path": path, "arm": arm, "eyes": eyes, "face_local": face_local, "seated": ch.pose.startswith("seated"), "cheat": cheat,
            "eye_parts": eye_parts, "eye_aim": ch.eye_aim, "eye_cheat": ch.eye_cheat}


def _bone_rot(arm, pb):
    bpy.context.view_layer.update()
    return (arm.matrix_world.to_3x3() @ pb.matrix.to_3x3()).normalized()


def _eye_centre(c) -> Vector | None:
    if not c["eyes"]:
        return None
    bpy.context.view_layer.update()
    return sum((o.matrix_world.translation for o in c["eyes"]), Vector()) / len(c["eyes"])


def gaze(casts: list[dict]) -> None:
    """Seated partners look at each other (5:4:7j): each head turns, the neck taking a share, toward the
    nearest other character's eyes moved toward the audience side (its `gaze_cheat`, GAZE_CHEAT unless the
    recipe says otherwise), so faces read three-quarter; then each character's eyes turn `eye_aim` of the
    way from there onto a point `eye_cheat` metres toward the audience from the partner's real eyes, so the
    irises meet while the faces stay cheated, without jamming into the eye corners."""
    seated = [c for c in casts if c["seated"] and c["face_local"] is not None and c["eyes"]]
    targets, partner = {}, {}
    for c in seated:
        e = _eye_centre(c)
        others = [(( _eye_centre(o) - e).length, o) for o in seated if o is not c]
        if others:
            partner[c["path"]] = min(others, key=lambda t: t[0])[1]
            targets[c["path"]] = _eye_centre(partner[c["path"]]) + Vector(AUDIENCE) * c.get("cheat", GAZE_CHEAT)
    for c in seated:
        if c["path"] not in targets:
            continue
        arm = c["arm"]
        head, neck = _find(arm, "head"), _find(arm, "neck", "neck_01")
        for pb, share in ((neck, NECK_SHARE), (head, 1.0)):
            if pb is None:
                continue
            f = _bone_rot(arm, head) @ c["face_local"]
            d = (targets[c["path"]] - _eye_centre(c)).normalized()
            q = f.rotation_difference(d)
            _turn(arm, pb, q.axis, math.degrees(q.angle) * share)
    bpy.context.view_layer.update()
    for c in seated:  # then the eyes, in their sockets, onto (just in front of) the partner's real eyes
        if c["path"] in partner and c.get("eye_aim", 0.0) > 0:
            aim = _eye_centre(partner[c["path"]]) + Vector(AUDIENCE) * c.get("eye_cheat", 0.0)
            _aim_eyes(c, aim, c["eye_aim"])


def _eye_parts(objs) -> dict:
    """{side: (ball, [ball and cornea objects], look axis in each object's own frame)} at load, when the
    candidate still faces -y as built: the look axis is the direction from the ball's centre to its cornea's."""
    parts = {}
    for side in ("L", "R"):
        ball = next((o for o in objs if o.type == "MESH" and o.name.split(".")[0] == f"eye_{side}_ball"), None)
        if ball is None:
            continue
        group = [o for o in objs if o.type == "MESH" and o.name.split(".")[0].startswith(f"eye_{side}_")]
        cornea = next((o for o in group if "cornea" in o.name), None)
        look = (_world_centre(cornea) - _world_centre(ball)) if cornea is not None else Vector((0, -1, 0))
        if look.length < 1e-6:
            look = Vector((0, -1, 0))
        parts[side] = (ball, [(o, (o.matrix_world.inverted().to_3x3() @ look).normalized()) for o in group])
    return parts


def _world_centre(o) -> Vector:
    return o.matrix_world @ (sum((Vector(b) for b in o.bound_box), Vector()) / 8)


def _aim_eyes(c: dict, target: Vector, share: float) -> None:
    """Turn each eye (ball and cornea together, about the ball's centre) `share` of the way from where the
    head leaves it looking onto `target`, at most EYE_MAX_DEG."""
    for ball, group in c["eye_parts"].values():
        centre = _world_centre(ball)
        look = (ball.matrix_world.to_3x3() @ next(a for o, a in group if o is ball)).normalized()
        q = look.rotation_difference((target - centre).normalized())
        ang = min(math.degrees(q.angle) * share, EYE_MAX_DEG)
        if ang < 1e-3:
            continue
        r = Matrix.Translation(centre) @ Matrix.Rotation(math.radians(ang), 4, q.axis) @ Matrix.Translation(-centre)
        for o, _ in group:
            o.matrix_world = r @ o.matrix_world
    bpy.context.view_layer.update()


def _bulk(arm, k: float, length: float = 1.0, arm_k: float = 1.0) -> None:
    """Reproportion a bulky body on its bones: the hips and spine bones' width and depth scale by k and
    their length by `length` (a shorter torso), the upper and lower arms' thickness by arm_k; every child
    of a scaled bone stops inheriting scale, so hands, legs, neck and head keep their size."""
    trunk = [pb for pb in arm.pose.bones if pb.name.split(":")[-1].lower() in ("hips", "pelvis") or "spine" in pb.name.lower()]
    limbs = [pb for side in ("left", "right") for pb in (_limb(arm, side, "upper"), _limb(arm, side, "fore")) if pb is not None]
    for pb in trunk:
        pb.scale = (k, length, k)
    for pb in limbs:
        pb.scale = (arm_k, 1.0, arm_k)
    names = {pb.name for pb in trunk + limbs}
    for b in arm.data.bones:
        if b.parent is not None and b.parent.name in names:
            b.inherit_scale = "NONE"
    bpy.context.view_layer.update()


def _mitten_fingers(arm, body) -> None:
    """A rig with no finger bones gets two per hand (5:4:7j): knuckle and middle joint at 55 % and 78 % of
    the hand's carried vertices along the bone, the finger vertices' hand weight handed over smoothly, so
    the fingers can curl around a mug."""
    for side in ("left", "right"):
        if _finger_chain(arm, side, "index") is not None:
            continue
        hand = _limb(arm, side, "hand")
        grp = body.vertex_groups.get(hand.name) if hand is not None else None
        if grp is None or f"{hand.name}_fingers1" in arm.data.bones:
            continue
        to_bone = hand.bone.matrix_local.inverted() @ arm.matrix_world.inverted() @ body.matrix_world
        gi = grp.index
        carried = []
        for v in body.data.vertices:
            w = next((ge.weight for ge in v.groups if ge.group == gi), 0.0)
            if w > 0:
                carried.append((v.index, w, (to_bone @ v.co).y))
        strong = [y for _, w, y in carried if w > 0.5]
        if len(strong) < 20:
            continue
        y0, y1 = min(strong), max(strong)
        L = y1 - y0
        k1, k2 = y0 + 0.55 * L, y0 + 0.78 * L
        ml = hand.bone.matrix_local
        bpy.context.view_layer.objects.active = arm
        bpy.ops.object.mode_set(mode="EDIT")
        eb = arm.data.edit_bones
        parent = eb[hand.name]
        z_axis = ml.to_3x3() @ Vector((0, 0, 1))
        prev = parent
        for n, (a_, b_) in enumerate(((k1, k2), (k2, y1)), start=1):
            nb = eb.new(f"{hand.name}_fingers{n}")
            nb.head, nb.tail = ml @ Vector((0, a_, 0)), ml @ Vector((0, b_, 0))
            nb.align_roll(z_axis)
            nb.parent = prev
            nb.use_deform = True
            prev = nb
        bpy.ops.object.mode_set(mode="OBJECT")
        g1 = body.vertex_groups.new(name=f"{hand.name}_fingers1")
        g2 = body.vertex_groups.new(name=f"{hand.name}_fingers2")
        band = 0.06 * L

        def ramp(y, k):
            t = min(1.0, max(0.0, (y - (k - band)) / (2 * band)))
            return t * t * (3 - 2 * t)

        for i, w, y in carried:
            f1, f2 = ramp(y, k1), ramp(y, k2)
            grp.add([i], w * (1 - f1), "REPLACE")
            if f1 - f2 > 0:
                g1.add([i], w * (f1 - f2), "REPLACE")
            if f2 > 0:
                g2.add([i], w * f2, "REPLACE")
    bpy.context.view_layer.update()


# ---------------------------------------------------------------- candidate fixes on the assembled copy


def _collar(objs, height: float, girth: float, tuck: float = 0.0) -> None:
    """Raise a `turtleneck` collar toward the jaw (height about its hem) and widen it about its axis, then
    clamp the head mesh's neck (which turns with the head and otherwise swings out through a slim collar)
    to `tuck` metres inside it; works on the assembled copy, in the file's own frame."""
    for o in objs:
        if o.type != "MESH" or o.name.split(".")[0] != "turtleneck":
            continue
        mw = o.matrix_world
        inv = mw.inverted()
        pts = [mw @ v.co for v in o.data.vertices]
        lo, hi = _box(pts)
        cx, cy = (lo.x + hi.x) / 2, (lo.y + hi.y) / 2
        moved = []
        for v, p in zip(o.data.vertices, pts):
            q = Vector((cx + (p.x - cx) * girth, cy + (p.y - cy) * girth, lo.z + (p.z - lo.z) * height))
            v.co = inv @ q
            moved.append(q)
        o.data.update()
        if tuck > 0:
            head = next((h for h in objs if h.type == "MESH" and h.name.split(".")[0] == "head"), None)
            if head is not None:  # the head keeps its jaw: only its neck, below the collar's top, is tucked
                _tuck(head, moved, cx, cy, tuck, top_margin=0.012)


def tuck_points(pts, collar, cx: float, cy: float, tuck: float, top_margin: float = 0.0):
    """Points (n x 3) with those within the collar's height (less `top_margin`) that lie further out than `tuck`
    inside its outer radius (per 8 mm of height and 10 degrees around) pulled in to that radius, height kept."""
    import numpy as np

    pts = np.array(pts, dtype=np.float64).reshape(-1, 3)
    collar = np.asarray(collar, dtype=np.float64).reshape(-1, 3)
    z0 = collar[:, 2].min()
    z1 = collar[:, 2].max() - top_margin

    def cells(p):
        zi = np.floor((p[:, 2] - z0) / 0.008).astype(np.int64)
        ai = np.floor((np.arctan2(p[:, 1] - cy, p[:, 0] - cx) + math.pi) / math.radians(10)).astype(np.int64) % 36
        return zi, ai

    zi, ai = cells(collar)
    outer = np.full((zi.max() + 1, 36), np.nan)
    np.fmax.at(outer, (zi, ai), np.hypot(collar[:, 0] - cx, collar[:, 1] - cy))
    out = pts.copy()
    zi, ai = cells(pts)
    r = np.hypot(pts[:, 0] - cx, pts[:, 1] - cy)
    ok = (pts[:, 2] > z0) & (pts[:, 2] < z1) & (zi >= 0) & (zi < outer.shape[0]) & (r >= 1e-6)
    r_out = np.full(len(pts), np.nan)
    r_out[ok] = outer[zi[ok], ai[ok]]
    pull = ok & ~np.isnan(r_out) & (r > r_out - tuck)
    k = (r_out[pull] - tuck) / r[pull]
    out[pull, 0] = cx + (pts[pull, 0] - cx) * k
    out[pull, 1] = cy + (pts[pull, 1] - cy) * k
    return out


def _tuck(ob, collar, cx: float, cy: float, tuck: float, top_margin: float = 0.0) -> None:
    """Tuck the vertices of `ob` inside the collar (`tuck_points`, 5:4:7j). A mesh with shape keys (a wrapped
    head's face keys, 5:4:7k) renders from its key blocks, not its vertices, so every key block is tucked
    the same way; tucking only the vertices left a wrap head's neck through the collar (take 0076)."""
    import numpy as np

    me = ob.data
    mw = np.array(ob.matrix_world)
    inv = np.linalg.inv(mw)
    n = len(me.vertices)

    def tucked(co):
        w = co.reshape(-1, 3) @ mw[:3, :3].T + mw[:3, 3]
        t = tuck_points(w, collar, cx, cy, tuck, top_margin)
        return (t @ inv[:3, :3].T + inv[:3, 3]).astype(np.float32).ravel()

    blocks = [(me.vertices, "co")] + ([(kb.data, "co") for kb in me.shape_keys.key_blocks] if me.shape_keys else [])
    for data, attr in blocks:
        co = np.empty(n * 3, dtype=np.float32)
        data.foreach_get(attr, co)
        data.foreach_set(attr, tucked(co.astype(np.float64)))
    me.update()


# Scalp under the groom (5:4:7j): a head vertex is scalp when hair roots surround it on the skin. Within
# SCALP_RADIUS (metres, the candidate's own frame) of the vertex, the kernel-weighted centroid of the roots, taken
# along the skin, sits on the vertex inside the root field, across a side part and at the crown's whorl, and
# 0.29 x the radius off it at a straight hairline; SCALP_FADE gives the centroid offsets (as fractions of the radius)
# at which the weight is 1 and 0, so it fades across the hairline (about half on it, none a few mm past). Scalp takes the hair's own tone,
# matte, with no specular, coat or subsurface, so a part reads as hair in shadow, not as dark glossy skin.
SCALP_RADIUS = 0.035  # wide enough to average over the groom's clumped roots (1 cm cells hold 1 to 100+)
SCALP_FADE = (0.2, 0.4)
SCALP_ROOTS = 4000  # roots kept (evenly strided) for the centroid
SCALP_GAIN = 2.0  # times the hair's tone: a lit strand reads lighter than a matte surface of its colour


def hair_tone(parametrization: str, color=(0.0, 0.0, 0.0), melanin: float = 0.8, redness: float = 1.0,
              tint=(1.0, 1.0, 1.0), absorption=(0.245531, 0.52, 1.365), radial_roughness: float = 0.3) -> tuple:
    """The linear RGB a Principled Hair BSDF's settings stand for, in its own colour parametrisation (Chiang et
    al. 2016, as Blender maps colour to absorption): exp(-sqrt(sigma_a) x f(radial roughness)). Colour
    returns its colour; melanin and absorption go through their absorption coefficient."""
    if parametrization == "COLOR":
        return tuple(float(c) for c in color[:3])
    if parametrization == "MELANIN":
        qty = -math.log(max(1.0 - melanin, 1e-4))
        eu, pheo = qty * (1.0 - redness), qty * redness
        sigma = [eu * a + pheo * b for a, b in zip((0.506, 0.841, 1.653), (0.343, 0.733, 1.924))]
        t = [max(c, 1e-4) for c in tint[:3]]
        f = _radial_factor(radial_roughness)
        sigma = [s + (math.log(c) / f) ** 2 for s, c in zip(sigma, t)]
    else:  # ABSORPTION
        sigma = [float(a) for a in absorption[:3]]
    f = _radial_factor(radial_roughness)
    return tuple(math.exp(-math.sqrt(max(s, 0.0)) * f) for s in sigma)


def _radial_factor(b: float) -> float:
    return 5.969 - 0.215 * b + 2.532 * b ** 2 - 10.73 * b ** 3 + 5.574 * b ** 4 + 0.245 * b ** 5


def scalp_weight(verts, normals, roots, radius: float = SCALP_RADIUS, fade=SCALP_FADE, chunk: int = 512):
    """Per vertex (n x 3, unit normals n x 3), 1 where hair roots (m x 3) surround it along the skin and 0 where
    they lie to one side (past the hairline) or none lie within `radius`; smooth in between."""
    import numpy as np

    verts = np.asarray(verts, dtype=np.float64).reshape(-1, 3)
    normals = np.asarray(normals, dtype=np.float64).reshape(-1, 3)
    roots = np.asarray(roots, dtype=np.float64).reshape(-1, 3)
    w = np.zeros(len(verts))
    lo, hi = roots.min(axis=0) - radius, roots.max(axis=0) + radius
    near = np.nonzero(np.all((verts >= lo) & (verts <= hi), axis=1))[0]
    for c in range(0, len(near), chunk):
        idx = near[c:c + chunk]
        d = roots[None, :, :] - verts[idx, None, :]  # (k, m, 3)
        k = np.clip(1.0 - (d * d).sum(axis=2) / radius ** 2, 0.0, None) ** 2
        tot = k.sum(axis=1)
        has = tot > 1e-9
        m = (k[:, :, None] * d).sum(axis=1) / np.where(has, tot, 1.0)[:, None]
        nrm = normals[idx]
        m -= (m * nrm).sum(axis=1)[:, None] * nrm  # along the skin
        ratio = np.linalg.norm(m, axis=1) / radius
        t = np.clip((fade[1] - ratio) / (fade[1] - fade[0]), 0.0, 1.0)
        w[idx] = np.where(has, t * t * (3.0 - 2.0 * t), 0.0)
    return w


def _hair_tone_of(hair) -> tuple | None:
    for m in hair.data.materials:
        if m is None or not m.use_nodes:
            continue
        n = next((n for n in m.node_tree.nodes if n.type == "BSDF_HAIR_PRINCIPLED"), None)
        if n is None:
            continue
        i = {s.name: s for s in n.inputs}  # by name lookup misses the sockets of the other parametrisations
        return hair_tone(n.parametrization, color=tuple(i["Color"].default_value), melanin=i["Melanin"].default_value,
                         redness=i["Melanin Redness"].default_value, tint=tuple(i["Tint"].default_value),
                         absorption=tuple(i["Absorption Coefficient"].default_value),
                         radial_roughness=i["Radial Roughness"].default_value)
    return None


def _scalp(objs) -> None:
    """Shade the scalp under the `hair` groom as the hair (`scalp_weight`): a point attribute `cast_scalp` on the
    head blends its Principled BSDF toward the hair's tone, roughness 1, and no specular, coat or subsurface.
    The groom's roots are sparse at a side part and the crown's whorl, and there the head's own scalp, painted
    near black and glossy, showed as a dark band (take 0076)."""
    import numpy as np

    head = next((o for o in objs if o.type == "MESH" and o.name.split(".")[0] == "head"), None)
    hairs = [o for o in objs if o.type == "CURVES" and o.name.split(".")[0] == "hair"]
    if head is None or not hairs:
        return
    tone = next((t for t in map(_hair_tone_of, hairs) if t is not None), None)
    if tone is None:
        return
    roots = []
    for h in hairs:
        cv = h.data
        offs = np.empty(len(cv.curves) + 1, dtype=np.int32)
        cv.curve_offset_data.foreach_get("value", offs)
        pos = np.empty(len(cv.points) * 3, dtype=np.float32)
        cv.attributes["position"].data.foreach_get("vector", pos)
        mw = np.array(h.matrix_world)
        r = pos.reshape(-1, 3)[offs[:-1]].astype(np.float64)
        roots.append(r @ mw[:3, :3].T + mw[:3, 3])
    roots = np.concatenate(roots)
    roots = roots[:: max(1, len(roots) // SCALP_ROOTS)]
    me = head.data
    n = len(me.vertices)
    co, nr = np.empty(n * 3, dtype=np.float32), np.empty(n * 3, dtype=np.float32)
    me.vertices.foreach_get("co", co)
    me.vertices.foreach_get("normal", nr)
    hw = np.array(head.matrix_world)
    world = co.reshape(-1, 3).astype(np.float64) @ hw[:3, :3].T + hw[:3, 3]
    nw = nr.reshape(-1, 3).astype(np.float64) @ np.linalg.inv(hw[:3, :3])
    nw /= np.maximum(np.linalg.norm(nw, axis=1), 1e-12)[:, None]
    w = scalp_weight(world, nw, roots).astype(np.float32)
    if not (w > 0).any():
        return
    me.attributes.new("cast_scalp", "FLOAT", "POINT").data.foreach_set("value", w)
    colour = (*(min(c * SCALP_GAIN, 1.0) for c in tone), 1.0)
    for i, m in enumerate(me.materials):
        if m is None or not m.use_nodes:
            continue
        b = next((n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None:
            continue
        if m.users > 1:
            m = m.copy()
            me.materials[i] = m
            b = next(n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
        nt = m.node_tree
        attr = nt.nodes.new("ShaderNodeAttribute")
        attr.attribute_type, attr.attribute_name = "GEOMETRY", "cast_scalp"
        for name, target in (("Base Color", colour), ("Roughness", 1.0), ("Specular IOR Level", 0.0),
                             ("Coat Weight", 0.0), ("Subsurface Weight", 0.0)):
            if name in b.inputs:
                _blend_input(nt, b.inputs[name], attr.outputs["Fac"], target)
    print(f"scalp: {int((w > 0.5).sum())} head vertices under the groom take the hair's tone {tuple(round(c, 3) for c in tone)}")


def _blend_input(nt, sock, fac, target) -> None:
    """Feed `sock` a mix, by `fac`, of what it had (its link or its value) and `target`."""
    rgba = isinstance(target, tuple)
    mix = nt.nodes.new("ShaderNodeMix")
    mix.data_type = "RGBA" if rgba else "FLOAT"
    kind = "RGBA" if rgba else "VALUE"
    a, bb = (next(i for i in mix.inputs if i.name == n and i.type == kind) for n in ("A", "B"))
    out = next(o for o in mix.outputs if o.name == "Result" and o.type == kind)
    if sock.is_linked:
        nt.links.new(sock.links[0].from_socket, a)
    else:
        a.default_value = sock.default_value
    bb.default_value = target
    nt.links.new(fac, mix.inputs["Factor"])
    nt.links.new(out, sock)


def _retouch(objs, box, below: float) -> None:
    """Overpaint a flaw baked into a candidate's texture (5:4:7j): over the UV triangles of the mesh faces
    whose centres lie in `box` (the file's own frame), texels darker than `below` x the patch's median
    brightness, and a 4-texel rim around them, take a smooth fill from the light texels at their edge
    plus the grain of a random light texel of the patch. The image is the assembled copy, repacked."""
    lo, hi = Vector(box[:3]), Vector(box[3:])
    for o in objs:
        if o.type != "MESH" or not o.data.uv_layers:
            continue
        me, mw = o.data, o.matrix_world
        uv = me.uv_layers.active.data
        by_mat: dict[int, list] = {}
        for poly in me.polygons:
            c = mw @ poly.center
            if all(lo[i] <= c[i] <= hi[i] for i in range(3)):
                by_mat.setdefault(poly.material_index, []).append([tuple(uv[li].uv) for li in poly.loop_indices])
        for mi, polys in by_mat.items():
            mat = me.materials[mi] if mi < len(me.materials) else None
            img = next((n.image for n in mat.node_tree.nodes if n.type == "TEX_IMAGE" and n.image), None) if mat and mat.node_tree else None
            if img is not None:
                _overpaint(img, polys, below)


def _overpaint(img, polys, below: float) -> None:
    import numpy as np

    w, h = img.size
    px = np.empty(w * h * 4, dtype=np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(h, w, 4)
    patch = np.zeros((h, w), dtype=bool)
    for poly in polys:
        for k in range(1, len(poly) - 1):  # fan triangles, rasterised by barycentric test over their box
            tri = np.array([poly[0], poly[k], poly[k + 1]]) * (w, h)
            x0, y0 = np.floor(tri.min(axis=0)).astype(int)
            x1, y1 = np.ceil(tri.max(axis=0)).astype(int)
            xs, ys = np.meshgrid(np.arange(x0, x1 + 1) + 0.5, np.arange(y0, y1 + 1) + 0.5)
            (ax, ay), (bx, by), (qx, qy) = tri
            d = (by - qy) * (ax - qx) + (qx - bx) * (ay - qy)
            if abs(d) < 1e-9:
                continue
            l1 = ((by - qy) * (xs - qx) + (qx - bx) * (ys - qy)) / d
            l2 = ((qy - ay) * (xs - qx) + (ax - qx) * (ys - qy)) / d
            inside = (l1 >= -0.02) & (l2 >= -0.02) & (l1 + l2 <= 1.02)
            patch[np.clip(ys[inside].astype(int), 0, h - 1), np.clip(xs[inside].astype(int), 0, w - 1)] = True
    if patch.sum() < 16:
        return
    val = px[..., :3].max(axis=2)
    dark = patch & (val < below * np.median(val[patch]))
    for _ in range(4):  # the soft rim around a painted spot
        grown = dark.copy()
        grown[1:] |= dark[:-1]
        grown[:-1] |= dark[1:]
        grown[:, 1:] |= dark[:, :-1]
        grown[:, :-1] |= dark[:, 1:]
        dark = grown & patch
    light = patch & ~dark
    if not dark.any() or light.sum() < 16:
        return
    ys, xs = np.nonzero(dark)
    r0, r1 = max(ys.min() - 8, 0), min(ys.max() + 9, h)
    c0, c1 = max(xs.min() - 8, 0), min(xs.max() + 9, w)
    rgb = px[r0:r1, c0:c1, :3].copy()
    todo = dark[r0:r1, c0:c1]
    known = ~todo
    smooth = np.where(known[..., None], rgb, 0.0)
    nbrs = ((1, 0), (-1, 0), (0, 1), (0, -1))
    while True:  # diffuse the surrounding colours inward until every dark texel has one
        k = known.astype(np.float32)
        acc = sum(np.roll(smooth * k[..., None], d, axis=(0, 1)) for d in nbrs)
        cnt = sum(np.roll(k, d, axis=(0, 1)) for d in nbrs)
        grow = ~known & (cnt > 0)
        if not grow.any():
            break
        smooth[grow] = acc[grow] / cnt[grow][:, None]
        known |= grow
    for _ in range(80):  # relax the fill toward a smooth membrane over its fixed edge
        smooth[todo] = (sum(np.roll(smooth, d, axis=(0, 1)) for d in nbrs) / 4)[todo]
    pool = px[..., :3][light]
    grain = pool[np.random.default_rng(0).integers(0, len(pool), int(todo.sum()))] - pool.mean(axis=0)
    rgb[todo] = np.clip(smooth[todo] + grain, 0.0, 1.0)
    px[r0:r1, c0:c1, :3] = rgb
    img.pixels.foreach_set(px.ravel())
    img.update()
    if img.packed_file is not None:
        img.pack()


# ---------------------------------------------------------------- loading and rigging


def _load(src: Path) -> list[bpy.types.Object]:
    with bpy.data.libraries.load(str(src), link=False) as (data_from, data_to):
        data_to.objects = list(data_from.objects)
    objs = [o for o in data_to.objects if o is not None and o.type not in ("CAMERA", "LIGHT")]
    for o in objs:
        bpy.context.scene.collection.objects.link(o)
    return objs


def _named(objs, name: str):
    o = next((o for o in objs if o.name.split(".")[0] == name), None)
    if o is None:
        raise RuntimeError(f"candidate has no `{name}` object")
    return o


def _rig_from_donor(body, donor: Path, objs) -> bpy.types.Object:
    """Copy the donor's armature onto `body` (5:4:7j): align the donor body's bounds to ours, refit the
    arm chains to the body's own arms, and skin the body by Blender's bone-heat automatic weights.

    (Copying weights from the nearest donor vertex was tried first: the MPFB donor's arms do not lie
    in the Rodin body's arms, so the hanging forearms took the thigh's weights and stayed in the lap.)"""
    if not donor.exists():
        raise RuntimeError(f"rig donor {donor.name} is not in the local cache (run `studio cache pull`)")
    with bpy.data.libraries.load(str(donor), link=False) as (data_from, data_to):
        data_to.objects = ["body"]  # its armature modifier's rig comes along as a dependency
    dbody = data_to.objects[0]
    darm = next(m.object for m in dbody.modifiers if m.type == "ARMATURE")
    bpy.context.scene.collection.objects.link(darm)

    def pts(o):
        mw = o.matrix_world
        return [mw @ v.co for v in o.data.vertices]

    bpy.context.view_layer.update()
    mine, theirs = pts(body), pts(dbody)
    lo_a, hi_a = _box(mine)
    lo_b, hi_b = _box(theirs)
    k = (hi_a.z - lo_a.z) / (hi_b.z - lo_b.z)
    c_a, c_b = (lo_a + hi_a) / 2, (lo_b + hi_b) / 2
    fit = Matrix.Translation(Vector((c_a.x, c_a.y, lo_a.z))) @ Matrix.Scale(k, 4) @ Matrix.Translation(-Vector((c_b.x, c_b.y, lo_b.z)))
    darm.matrix_world = fit @ darm.matrix_world
    darm.parent = None
    bpy.data.objects.remove(dbody, do_unlink=True)
    bpy.context.view_layer.update()
    _fit_arms(darm, mine, hi_a.z - lo_a.z)

    with bpy.context.temp_override(active_object=darm, object=darm, selected_objects=[body, darm], selected_editable_objects=[body, darm]):
        bpy.ops.object.parent_set(type="ARMATURE_AUTO")
    darm.name = f"{body.name}_rig"
    return darm


def _fit_arms(arm, pts, height: float) -> None:
    """Lay each arm chain along the body's own arm: below the armpit an A-posed arm is a separate
    cluster in each horizontal slice; a line through those clusters' centres from the shoulder gives
    the elbow and wrist, the arm's lowest point the fingertips. Finger bones stop deforming."""
    inv = arm.matrix_world.inverted()
    for side, s in (("left", 1), ("right", -1)):  # the candidate faces -y: its own left is +x
        lo_z = min(p.z for p in pts if s * p.x > 0.8 * max(s * q.x for q in pts))
        centres, tip = [], None
        z = lo_z + 0.01
        while z < lo_z + 0.6 * height:
            xs = sorted((s * p.x, p) for p in pts if abs(p.z - z) < 0.008 and s * p.x > 0)
            gaps = [(xs[i + 1][0] - xs[i][0], i) for i in range(len(xs) - 1)]
            g = max(gaps, default=(0, 0))
            if g[0] < 0.02:
                break
            outer = [p for _, p in xs[g[1] + 1 :]]
            centres.append(sum(outer, Vector()) / len(outer))
            z += 0.02
        if len(centres) < 4:
            continue  # arms not separate from the body: keep the donor's chain
        tip = min((p for p in pts if s * p.x > 0 and abs(p.x) > abs(centres[0].x) - 0.05), key=lambda p: p.z)
        upper, fore, hand = (_find(arm, *n) for n in ((f"upperarm_{side[0]}",), (f"lowerarm_{side[0]}",), (f"hand_{side[0]}",)))
        if upper is None or fore is None or hand is None:
            continue
        shoulder = arm.matrix_world @ upper.bone.head_local
        # The arm's axis: from the shoulder through the mean of the separated slices' centres.
        mid = sum(centres, Vector()) / len(centres)
        axis = (mid - shoulder).normalized()
        wrist = tip - axis * 0.1 * height
        elbow = shoulder + (wrist - shoulder) * 0.53
        bpy.context.view_layer.objects.active = arm
        bpy.ops.object.mode_set(mode="EDIT")
        if True:
            eb = arm.data.edit_bones
            u, f, h = eb[upper.name], eb[fore.name], eb[hand.name]
            u.tail = inv @ elbow
            f.head, f.tail = inv @ elbow, inv @ wrist
            h.head, h.tail = inv @ wrist, inv @ (wrist + (tip - wrist) * 0.6)
            for b in h.children_recursive:
                b.use_deform = False
            bpy.ops.object.mode_set(mode="OBJECT")
    bpy.context.view_layer.update()


ARM_SLIP = 0.025  # metres: an arm bone further than this from the middle of its own vertices is moved onto them


def _settle_arms(arm, body) -> None:
    """Move a candidate's own arm chains onto its arm mesh (5:4:7j): a body reshaped after rigging (bram_B2's
    narrower shoulders) can leave the bones centimetres outside the sleeves, so posed hands miss the mug.
    Each of the upper arm, forearm and hand is offset by the perpendicular distance from its bone to the
    centre of the vertices it carries (weight > 0.5), joints by the mean of the two bones meeting there,
    and everything below the hand moves with it; the skin binding is unchanged, the mesh stays put."""
    from mathutils.geometry import intersect_point_line

    inv = arm.matrix_world.inverted()
    pts = [body.matrix_world @ v.co for v in body.data.vertices]
    for side in ("left", "right"):
        chain = [_limb(arm, side, k) for k in ("upper", "fore", "hand")]
        if any(pb is None for pb in chain):
            continue
        offs = []
        for pb in chain:
            grp = body.vertex_groups.get(pb.name)
            if grp is None:
                break
            gi = grp.index
            mine = [pts[v.index] for v in body.data.vertices if any(ge.group == gi and ge.weight > 0.5 for ge in v.groups)]
            if len(mine) < 10:
                break
            c = sum(mine, Vector()) / len(mine)
            h, t = arm.matrix_world @ pb.bone.head_local, arm.matrix_world @ pb.bone.tail_local
            foot, _ = intersect_point_line(c, h, t)
            offs.append(c - foot)
        if len(offs) < 3 or max(o.length for o in offs) < ARM_SLIP:
            continue
        ou, of, oh = offs
        heads = [arm.matrix_world @ pb.bone.head_local for pb in chain] + [arm.matrix_world @ chain[2].bone.tail_local]
        new = [heads[0] + ou, heads[1] + (ou + of) / 2, heads[2] + (of + oh) / 2, heads[3] + oh]
        bpy.context.view_layer.objects.active = arm
        bpy.ops.object.mode_set(mode="EDIT")
        eb = arm.data.edit_bones
        u, f, hb = (eb[pb.name] for pb in chain)
        shift = inv.to_3x3() @ oh
        below = list(hb.children_recursive)
        u.head, u.tail = inv @ new[0], inv @ new[1]
        f.head, f.tail = inv @ new[1], inv @ new[2]
        hb.head, hb.tail = inv @ new[2], inv @ new[3]
        for b in below:
            b.head, b.tail = b.head + shift, b.tail + shift
        for b in eb:  # e.g. a forearm twist bone parented to the forearm, or the shoulder ending at the arm
            if b.parent is not None and b.parent.name == f.name and b.name not in (hb.name,):
                b.head, b.tail = b.head + inv.to_3x3() @ ((of + oh) / 2), b.tail + inv.to_3x3() @ ((of + oh) / 2)
        if u.parent is not None and not u.use_connect:
            u.parent.tail = inv @ new[0]
        bpy.ops.object.mode_set(mode="OBJECT")
    bpy.context.view_layer.update()


def _bone_name(arm, want: str) -> str:
    for b in arm.data.bones:
        if b.name.split(":")[-1].lower() == want:
            return b.name
    raise RuntimeError(f"armature {arm.name} has no {want} bone")


def _parent_to_bone(o, arm, bone: str) -> None:
    bpy.context.view_layer.update()
    mw = o.matrix_world.copy()
    o.parent = arm
    o.parent_type = "BONE"
    o.parent_bone = bone
    bpy.context.view_layer.update()
    o.matrix_world = mw


def _box(pts):
    lo = Vector((min(p.x for p in pts), min(p.y for p in pts), min(p.z for p in pts)))
    hi = Vector((max(p.x for p in pts), max(p.y for p in pts), max(p.z for p in pts)))
    return lo, hi


def _mesh_bounds(objs):
    """Bounds of the meshes (the crown, not the hair curves), as the look-dev stage measures height."""
    return _box([o.matrix_world @ Vector(c) for o in objs if o.type == "MESH" for c in o.bound_box])


def _evaluated_points(o):
    bpy.context.view_layer.update()
    dg = bpy.context.evaluated_depsgraph_get()
    ev = o.evaluated_get(dg)
    me = ev.to_mesh()
    out = [ev.matrix_world @ v.co for v in me.vertices]
    ev.to_mesh_clear()
    return out


# ---------------------------------------------------------------- bones


def _find(arm, *names):
    low = {b.name.split(":")[-1].lower(): b for b in arm.pose.bones}
    for n in names:
        for k, b in low.items():
            if k.endswith(n):
                return b
    return None


def _limb(arm, side: str, part: str):
    l = side[0]
    table = {
        "thigh": (f"{side}upleg", f"thigh_{l}", f"upperleg_{l}"),
        "calf": (f"{side}leg", f"calf_{l}", f"lowerleg_{l}", f"{side}shin"),
        "upper": (f"{side}arm", f"upperarm_{l}", f"{side}upperarm"),
        "fore": (f"{side}forearm", f"lowerarm_{l}", f"{side}lowerarm"),
        "hand": (f"{side}hand", f"hand_{l}"),
    }
    return _find(arm, *table[part])


def _world(arm, v) -> Vector:
    return arm.matrix_world @ v


def _aim(arm, pb, d_world: Vector) -> None:
    """Rotate a pose bone about its head so its length axis points along a world direction."""
    bpy.context.view_layer.update()
    m = pb.matrix.copy()
    d = (arm.matrix_world.to_3x3().inverted() @ d_world).normalized()
    q = m.to_3x3().col[1].normalized().rotation_difference(d)
    new = (q.to_matrix() @ m.to_3x3()).to_4x4()
    new.translation = m.translation
    pb.matrix = new
    bpy.context.view_layer.update()


def _turn(arm, pb, axis_world: Vector, deg: float) -> None:
    """Rotate a pose bone about its head by `deg` about a world axis."""
    bpy.context.view_layer.update()
    axis = (arm.matrix_world.to_3x3().inverted() @ axis_world).normalized()
    m = pb.matrix.copy()
    head = m.translation.copy()
    pb.matrix = Matrix.Translation(head) @ Matrix.Rotation(math.radians(deg), 4, axis) @ Matrix.Translation(-head) @ m
    bpy.context.view_layer.update()


def _roll_toward(arm, pb, axis_local: Vector, toward_world: Vector) -> None:
    """Twist a pose bone about its own length so a bone-local axis points as nearly as it can along a world direction."""
    bpy.context.view_layer.update()
    m = pb.matrix.copy()
    y = m.to_3x3().col[1].normalized()
    a = (m.to_3x3() @ axis_local).normalized()
    u = (arm.matrix_world.to_3x3().inverted() @ toward_world).normalized()
    a_p, u_p = a - y * a.dot(y), u - y * u.dot(y)
    if a_p.length < 1e-6 or u_p.length < 1e-6:
        return
    a_p.normalize()
    u_p.normalize()
    ang = math.atan2(a_p.cross(u_p).dot(y), a_p.dot(u_p))
    head = m.translation.copy()
    pb.matrix = Matrix.Translation(head) @ Matrix.Rotation(ang, 4, y) @ Matrix.Translation(-head) @ m
    bpy.context.view_layer.update()


# ---------------------------------------------------------------- seated


def _seat(arm, body, holder, g, ch: Character, recipe: Recipe) -> None:
    """Thighs forward, shins down, pelvis over the chair, the seat of the body resting on the chair's seat."""
    rot = g.matrix_world.to_3x3().normalized()
    lean = LEAN_DEG if ch.lean_deg is None else ch.lean_deg
    for side, s in (("left", -1), ("right", 1)):
        thigh, calf = _limb(arm, side, "thigh"), _limb(arm, side, "calf")
        if thigh is not None:
            _aim(arm, thigh, rot @ Vector((s * THIGH[0], THIGH[1], THIGH[2])).normalized())
        if calf is not None:
            _aim(arm, calf, rot @ Vector((s * SHIN[0], SHIN[1], SHIN[2])).normalized())
    hips = _find(arm, "hips", "pelvis")
    chair = _nearest_prop(ch, recipe, "chair", 0.6)
    centre = Vector(chair.position if chair else ch.position)
    seat_z = _seat_height(chair_path=f"props.{_prop_id(recipe, chair)}" if chair else None, centre=centre)
    fwd = rot @ Vector((0, 1, 0))
    target = centre - fwd * PELVIS_BACK
    p = _world(arm, hips.head) if hips is not None else holder.matrix_world.translation
    _shift(holder, Vector((target.x - p.x, target.y - p.y, 0)))
    # The underside of the thighs rests on the seat: the body surface close below each thigh bone (a
    # coat skirt hanging further down is ignored), its lowest few percent taken as the contact.
    segs = []
    for side in ("left", "right"):
        thigh = _limb(arm, side, "thigh")
        if thigh is not None:
            segs.append((_world(arm, thigh.head), _world(arm, thigh.tail)))
    under = []
    reach = THIGH_RADIUS * ch.height
    for q in _evaluated_points(body):
        for a, b in segs:
            ab = b - a
            t = (q - a).dot(ab) / ab.length_squared
            if 0.15 < t < 0.75:
                foot = a + ab * t
                if q.z < foot.z and (q - foot).length < reach:
                    under.append(q.z)
                    break
    if under:
        under.sort()
        contact = under[len(under) // 50]
        _shift(holder, Vector((0, 0, seat_z - SEAT_SINK - contact)))
    # Lean toward the table from the lowest spine bone.
    spine = next((c for c in (hips.children if hips is not None else []) if "spine" in c.name.lower()), None)
    if spine is not None:
        _turn(arm, spine, rot @ Vector((1, 0, 0)), -lean)
        head = _find(arm, "head")
        if head is not None:  # keep the gaze level, on the partner
            _turn(arm, head, rot @ Vector((1, 0, 0)), lean)


def _shift(ob, d: Vector) -> None:
    m = ob.matrix_world.copy()
    m.translation += d
    ob.matrix_world = m
    bpy.context.view_layer.update()


def _prop_id(recipe: Recipe, prop) -> str:
    return next(k for k, v in recipe.props.items() if v is prop)


def _nearest_prop(ch: Character, recipe: Recipe, kind: str, within: float, ahead: bool = False):
    pos = Vector(ch.position)
    fwd = Vector((-math.sin(math.radians(ch.rotation_deg)), math.cos(math.radians(ch.rotation_deg)), 0))
    best = None
    for p in recipe.props.values():
        if p.kind != kind:
            continue
        d = Vector(p.position) - pos
        d.z = 0
        if ahead and d.dot(fwd) <= 0:
            continue
        if d.length <= within and (best is None or d.length < best[0]):
            best = (d.length, p)
    return best[1] if best else None


def _seat_height(chair_path: str | None, centre: Vector) -> float:
    """Top of the chair's seat: rays cast straight down onto the chair's meshes around its centre."""
    fallback = 0.47
    if chair_path is None:
        return fallback
    meshes = [o for o in bpy.context.scene.objects if o.type == "MESH" and o.get("dma_path") == chair_path]
    hits = []
    for dx, dy in ((0, 0), (0.06, 0), (-0.06, 0), (0, 0.06), (0, -0.06)):
        origin = Vector((centre.x + dx, centre.y + dy, 1.2))
        best = None
        for o in meshes:
            inv = o.matrix_world.inverted()
            o_l = inv @ origin
            d_l = (inv.to_3x3() @ Vector((0, 0, -1))).normalized()
            ok, loc, _, _ = o.ray_cast(o_l, d_l)
            if ok:
                z = (o.matrix_world @ loc).z
                if z < 0.9 and (best is None or z > best):
                    best = z
        if best is not None:
            hits.append(best)
    if not hits:
        return fallback
    hits.sort()
    return hits[len(hits) // 2]


# ---------------------------------------------------------------- hands


def _nearest_mug(ch: Character, recipe: Recipe):
    prop = _nearest_prop(ch, recipe, "mug", 1.0, ahead=True)
    if prop is None:
        return None
    path = f"props.{_prop_id(recipe, prop)}"
    pts = [o.matrix_world @ Vector(c) for o in bpy.context.scene.objects if o.type == "MESH" and o.get("dma_path") == path for c in o.bound_box]
    if not pts:
        return None
    lo, hi = _box(pts)
    # The body's half-width: the smaller horizontal half-extent (the handle widens the other).
    r = min(hi.x - lo.x, hi.y - lo.y) / 2
    c = Vector(prop.position)
    return {"centre": Vector((c.x, c.y, lo.z)), "radius": r, "height": hi.z - lo.z}


def _palm_axis(arm, body, hand, side_sign: float, rot) -> Vector:
    """The hand bone's local axis through the palm: the thinner of its X and Z spreads over the vertices the
    hand bone carries at rest, signed toward the body and behind it (where an A-posed palm faces)."""
    m = (arm.matrix_world.to_3x3() @ hand.bone.matrix_local.to_3x3()).normalized()
    toward = rot @ Vector((-side_sign, -1.0, 0)).normalized()
    grp = body.vertex_groups.get(hand.name)
    axes = (Vector((1, 0, 0)), Vector((0, 0, 1)))
    if grp is not None:
        to_bone = hand.bone.matrix_local.inverted() @ arm.matrix_world.inverted() @ body.matrix_world
        gi = grp.index
        loc = [to_bone @ v.co for v in body.data.vertices if any(ge.group == gi and ge.weight > 0.5 for ge in v.groups)]
        if len(loc) > 20:
            def spread(i):
                mu = sum(p[i] for p in loc) / len(loc)
                return sum((p[i] - mu) ** 2 for p in loc)

            ax = axes[0] if spread(0) < spread(2) else axes[1]
            return ax if (m @ ax).dot(toward) >= 0 else -ax
    best = max((a for b in axes for a in (b, -b)), key=lambda a: (m @ a).dot(rot @ Vector((-side_sign, 0, 0))))
    return best


def _hold(arm, body, g, mug, height: float, grip_up: float = GRIP["up"]) -> None:
    """Both hands around the mug: each arm a two-bone chain to a wrist beside the mug, each hand aimed
    past it with the palm toward it at `grip_up` of its height, fingers curled around it (5:4:7j)."""
    rot = g.matrix_world.to_3x3().normalized()
    fwd, up = rot @ Vector((0, 1, 0)), Vector((0, 0, 1))
    c = mug["centre"]
    for side, s in (("left", -1), ("right", 1)):
        upper, fore, hand = (_limb(arm, side, k) for k in ("upper", "fore", "hand"))
        if upper is None or fore is None:
            continue
        palm = _palm_axis(arm, body, hand, s, rot) if hand is not None else None
        lateral = rot @ Vector((s, 0, 0))
        inward = -lateral
        hand_dir = (fwd + inward * GRIP["inward"] - up * GRIP["down"]).normalized()
        palm_c = c + lateral * (mug["radius"] + GRIP["gap"]) - fwd * mug["radius"] * GRIP["back"] + up * mug["height"] * grip_up
        wrist = palm_c - hand_dir * GRIP["palm"] * height
        sh = _world(arm, upper.head)
        a = (_world(arm, upper.tail) - sh).length
        b = (_world(arm, fore.tail) - _world(arm, fore.head)).length
        d = wrist - sh
        L = min(max(d.length, abs(a - b) + 1e-3), (a + b) * 0.995)
        n = d.normalized()
        pole = rot @ Vector((s * ELBOW_POLE[0], ELBOW_POLE[1], ELBOW_POLE[2]))
        pole = (pole - n * pole.dot(n)).normalized()
        ca = (a * a + L * L - b * b) / (2 * a * L)
        elbow = sh + n * a * ca + pole * a * math.sqrt(max(0.0, 1 - ca * ca))
        _aim(arm, upper, elbow - sh)
        _aim(arm, fore, sh + n * L - _world(arm, fore.head))
        if hand is not None:
            _aim(arm, hand, hand_dir)
            _roll_toward(arm, hand, palm, (inward + fwd * 0.2).normalized())
        _curl_fingers(arm, side, c + up * mug["height"] * 0.5)
        if hand is not None and palm is not None:
            _curl_mitten(arm, hand, palm, c + up * mug["height"] * 0.4)


def _arms_down(arm, g) -> None:
    rot = g.matrix_world.to_3x3().normalized()
    for side, s in (("left", -1), ("right", 1)):
        for part, d in (("upper", (s * 0.14, 0.04, -1.0)), ("fore", (s * 0.04, 0.2, -1.0))):
            pb = _limb(arm, side, part)
            if pb is not None:
                _aim(arm, pb, rot @ Vector(d).normalized())


FINGER_CURL = {"thumb": (15, 20, 15), "index": (35, 45, 30), "middle": (40, 50, 30), "ring": (45, 50, 30), "pinky": (50, 50, 30)}


def _finger_chain(arm, side: str, finger: str):
    """A finger's three bones under Mixamo (LeftHandIndex1) or MPFB game-engine (index_01_l) names."""
    pb = {b.name.split(":")[-1].lower(): b for b in arm.pose.bones}
    for names in ([f"{side}hand{finger}{k}" for k in (1, 2, 3)], [f"{finger}_0{k}_{side[0]}" for k in (1, 2, 3)]):
        chain = [pb.get(n) for n in names]
        if all(chain):
            return chain
    return None


MITTEN_CURL = (55.0, 50.0)  # degrees at the knuckle and the middle joint of a generated finger pair


def _curl_mitten(arm, hand, palm_local: Vector, target: Vector) -> None:
    """Curl a generated finger pair toward the palm side, about the axis across the knuckles."""
    pb = {b.name: b for b in arm.pose.bones}
    chain = [pb.get(f"{hand.name}_fingers1"), pb.get(f"{hand.name}_fingers2")]
    if not all(chain):
        return
    mw = arm.matrix_world
    for b, deg in zip(chain, MITTEN_CURL):
        bpy.context.view_layer.update()
        across = (b.matrix.to_3x3() @ palm_local.cross(Vector((0, 1, 0)))).normalized()
        best = None
        for sign in (1, -1):
            saved = b.matrix.copy()
            head = saved.translation.copy()
            b.matrix = Matrix.Translation(head) @ Matrix.Rotation(math.radians(sign * deg), 4, across) @ Matrix.Translation(-head) @ saved
            bpy.context.view_layer.update()
            dist = (mw @ chain[-1].tail - target).length
            if best is None or dist < best[0]:
                best = (dist, b.matrix.copy())
            b.matrix = saved
            bpy.context.view_layer.update()
        b.matrix = best[1]
    bpy.context.view_layer.update()


def _curl_fingers(arm, side: str, target: Vector) -> None:
    """Curl each finger joint about the knuckle line, whichever way brings the fingertip nearer the mug."""
    i1, p1 = _finger_chain(arm, side, "index"), _finger_chain(arm, side, "pinky")
    if i1 is None or p1 is None:
        return  # a rig without finger bones keeps its hands as sculpted
    mw = arm.matrix_world
    inv = mw.inverted()
    bpy.context.view_layer.update()
    knuckles = (mw @ p1[0].head - mw @ i1[0].head).normalized()
    axis = (inv.to_3x3() @ knuckles).normalized()
    for finger, angles in FINGER_CURL.items():
        chain = _finger_chain(arm, side, finger)
        if chain is None:
            continue
        for b, deg in zip(chain, angles):
            best = None
            for sign in (1, -1):
                saved = b.matrix.copy()
                head = saved.translation.copy()
                b.matrix = Matrix.Translation(head) @ Matrix.Rotation(math.radians(sign * deg), 4, axis) @ Matrix.Translation(-head) @ saved
                bpy.context.view_layer.update()
                dist = (mw @ chain[-1].tail - target).length
                if best is None or dist < best[0]:
                    best = (dist, b.matrix.copy())
                b.matrix = saved
                bpy.context.view_layer.update()
            b.matrix = best[1]
            bpy.context.view_layer.update()
