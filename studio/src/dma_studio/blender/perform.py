"""`studio perform`: bake a performance onto the lit scene, measure it, and render its playblast.

Implements 5:4:14a, 5:4:15i (the eye layer), 5:4:15j (the lip seal), 5:4:15k (the rig's gains), 5:4:17j (Cycles playblasts), 5:4:17k (the scene saved for a render host), 5:4:17l (contacts on a clip), 5:4:17m (a hand at the face), 5:4:17n (a shot's own lights), 5:4:15l
(upper-face life), 5:4:16b, 5:4:16c, 5:4:17, 5:4:17a, 5:4:17b,
5:4:17g, 5:4:18a (body and prop checks), 5:4:18c (face checks on the character's own mesh).

Body motion here is the placeholder authored arc of 5:4:19 (`motion = "authored_arc"`): each arm is a
two-bone chain solved analytically every frame toward a wrist target and keyed as rotations; a held prop's
world matrix is keyed from the hand's frame (hand frame at the grip times a fixed offset), so the hand and
the prop move as one by construction; fingers blend between an open and a closed pose by a grip scalar.
Human motion replaces the arc per shot behind the same keys (5:4:14b).
"""

from __future__ import annotations

import contextlib
import math
import time
from pathlib import Path
from typing import Any

import bpy
import numpy as np
from mathutils import Matrix, Quaternion, Vector

from ..perform import eyes as EY
from ..perform import facecal as FC
from ..perform import life as LF
from . import cast as C
from . import eevee as EV
from . import retarget as RT

UP = Vector((0.0, 0.0, 1.0))


# ------------------------------------------------------------------ timeline


def ease(u: float) -> float:
    """Minimum-jerk ease in and out on 0..1."""
    u = min(1.0, max(0.0, u))
    return u * u * u * (10 - 15 * u + 6 * u * u)


def hand_props(actions: list[dict], hand: str, cid: str = "") -> list[str]:
    """The props one hand handles across its actions. A hand's grip state (its grip and approach frames, its
    closed fingers and the mug it carries) is solved for one prop, so a hand given two props in separate
    actions is refused rather than having the last grip solved win."""
    pids = list(dict.fromkeys(a["prop"] for a in actions if a.get("prop") and a["hand"] in (hand, "both")))
    if len(pids) > 1:
        raise ValueError(f"{cid}: the {hand} hand handles {', '.join(pids)}; one prop per hand is supported")
    return pids


def _state_track(actions: list[dict], hand: str, timing: dict) -> list[tuple[float, str, float]]:
    """The hand's keyed states (time, state, grip) from its prop actions: rest, grip, lift, sip."""
    keys: list[tuple[float, str, float]] = [(0.0, "rest", 0.0)]
    # a sip timed by its clip (no start) has its own path: left out before the sort, which cannot order None
    for a in sorted((a for a in actions if a.get("start") is not None), key=lambda a: a["start"]):
        if a["hand"] not in (hand, "both"):
            continue
        s, e = a["start"], a["end"]
        T = e - s
        if a["action"] == "rest_hands":
            keys.append((s, keys[-1][1], keys[-1][2]))
            keys.append((e, "rest", 0.0))
        elif a["action"] == "pick_up":
            lead = min(timing["glance_lead"], T * 0.3)
            r = T - lead
            t_pre = s + lead + r * timing["reach"] * 0.75
            t_reach = s + lead + r * timing["reach"]
            t_grip = t_reach + r * timing["grip"]
            # the fingers shape to the mug on the way in (never a flat open palm over it)
            pre = timing["preshape"]
            keys += [(s + lead, "rest", 0.0), (t_pre, "pre", pre), (t_reach, "grip", pre), (t_grip, "grip", 1.0), (e, "lift", 1.0)]
        elif a["action"] == "sip":
            keys += [(s, "lift", 1.0), (s + T * timing["sip_rise"], "sip_in", 1.0), (e - T * timing["sip_lower"], "sip", 1.0), (e, "lift", 1.0)]
        elif a["action"] == "put_down":
            t_down = s + T * timing["lower"]
            t_rel = t_down + T * timing["release"]
            t_off = t_rel + (e - t_rel) * 0.3
            keys += [(s, "lift", 1.0), (t_down, "grip", 1.0), (t_rel, "grip", timing["preshape"]), (t_off, "pre", timing["preshape"]), (e, "rest", 0.0)]
    return keys


def _sample(track, t):
    """(state_a, state_b, eased u, grip) at time t."""
    if t <= track[0][0]:
        return track[0][1], track[0][1], 0.0, track[0][2]
    for (t0, s0, g0), (t1, s1, g1) in zip(track, track[1:]):
        if t0 <= t <= t1:
            u = 0.0 if t1 - t0 < 1e-6 else ease((t - t0) / (t1 - t0))
            return s0, s1, u, g0 + (g1 - g0) * u
    return track[-1][1], track[-1][1], 1.0, track[-1][2]


def _arrivals(track, states: tuple[str, ...]) -> list[float]:
    """Times the hand settles into one of `states` from a different one (for the wrist overshoot)."""
    return [t1 for (t0, s0, _), (t1, s1, _) in zip(track, track[1:]) if s1 in states and s0 != s1]


def _overshoot(t: float, arrivals: list[float], deg: float, period: float, decay: float) -> float:
    """A small damped wrist swing after each arrival, in radians."""
    a = 0.0
    for ta in arrivals:
        tau = t - ta
        if 0 <= tau < 4 * decay:
            a += math.radians(deg) * math.exp(-tau / decay) * math.sin(2 * math.pi * tau / period)
    return a


# ------------------------------------------------------------------ scene lookups


def _char_parts(cid: str):
    path = f"characters.{cid}"
    objs = [o for o in bpy.data.objects if o.get("dma_path") == path]
    arm = next(o for o in objs if o.type == "ARMATURE")
    body = next(o for o in objs if o.type == "MESH" and any(m.type == "ARMATURE" for m in o.modifiers))
    root = bpy.data.objects[path]
    eyes = []
    for o in objs:
        if o.type == "MESH" and o.name.startswith("eye_") and "_ball" in o.name:
            cornea = bpy.data.objects.get(o.name.replace("_ball", "_cornea"))
            eyes.append((o, cornea))
    head = next((o for o in objs if o.type == "MESH" and o.parent is arm and o.parent_type == "BONE" and o.name.split(".")[0] == "head"), None)
    return arm, body, root, eyes, head


def _prop_root(pid: str):
    return bpy.data.objects[f"props.{pid}"]


def _prop_meshes(pid: str):
    return [o for o in bpy.data.objects if o.type == "MESH" and o.get("dma_path") == f"props.{pid}"]


def _bounds(objs):
    pts = [o.matrix_world @ Vector(c) for o in objs for c in o.bound_box]
    lo = Vector([min(p[i] for p in pts) for i in range(3)])
    hi = Vector([max(p[i] for p in pts) for i in range(3)])
    return lo, hi


def _centroid(o) -> Vector:
    return o.matrix_world @ (sum((Vector(b) for b in o.bound_box), Vector()) / 8)


def _descendants(pb):
    out = []
    for c in pb.children:
        out.append(c)
        out += _descendants(c)
    return out


# ------------------------------------------------------------------ the solver


def solve_arm(arm, upper, fore, hand, wrist: Vector, pole_dir: Vector, hand_world_rot: Matrix | None) -> float:
    """Two-bone chain from the shoulder to `wrist` with the elbow toward `pole_dir`, then the hand bone set to
    a world rotation; returns how far the wrist ended from its target (0 when reachable)."""
    sh = C._world(arm, upper.head)
    a = (C._world(arm, upper.tail) - sh).length
    b = (C._world(arm, fore.tail) - C._world(arm, fore.head)).length
    d = wrist - sh
    L = min(max(d.length, abs(a - b) + 1e-3), (a + b) * 0.995)
    n = d.normalized()
    pole = (pole_dir - n * pole_dir.dot(n)).normalized()
    ca = (a * a + L * L - b * b) / (2 * a * L)
    elbow = sh + n * a * ca + pole * a * math.sqrt(max(0.0, 1 - ca * ca))
    C._aim(arm, upper, elbow - sh)
    C._aim(arm, fore, sh + n * L - C._world(arm, fore.head))
    if hand is not None and hand_world_rot is not None:
        bpy.context.view_layer.update()
        m = hand.matrix.copy()
        r = (arm.matrix_world.to_3x3().normalized().inverted() @ hand_world_rot).to_4x4()  # the object's scale is not the bone's
        # keep the bone's own length scale (armature space), set only its rotation
        s = m.to_scale()
        new = r @ Matrix.Diagonal(s).to_4x4()
        new.translation = m.translation
        hand.matrix = new
        bpy.context.view_layer.update()
    return (C._world(arm, fore.tail) - wrist).length


def _hand_world(arm, hand) -> Matrix:
    return arm.matrix_world @ hand.matrix


def _rot(m: Matrix) -> Matrix:
    return m.to_3x3().normalized()


# ------------------------------------------------------------------ bake


class _Hand:
    """One arm of one character: its bones, base pose, open and closed finger poses and its state frames."""

    def __init__(self, arm, side: str):
        self.arm, self.side = arm, side
        self.s = -1 if side == "left" else 1
        self.upper, self.fore, self.hand = (C._limb(arm, side, k) for k in ("upper", "fore", "hand"))
        self.fingers = _descendants(self.hand) if self.hand is not None else []
        self.bones = [b for b in (self.upper, self.fore, self.hand) if b is not None] + self.fingers
        self.base = {b.name: b.matrix_basis.copy() for b in self.bones}
        self.open = {b.name: Matrix.Identity(4) for b in self.fingers}  # fingers straight, as built
        self.closed = dict(self.open)
        self.frames: dict[str, tuple[Vector, Matrix]] = {}

    def reset_arm(self):
        for b in (self.upper, self.fore, self.hand):
            b.matrix_basis = self.base[b.name]
        bpy.context.view_layer.update()

    def reset(self):
        for b in self.bones:
            b.matrix_basis = self.base[b.name]
        bpy.context.view_layer.update()

    def set_fingers(self, g: float, extra: dict[str, float] | None = None):
        for b in self.fingers:
            qa, qb = self.open[b.name].to_quaternion(), self.closed[b.name].to_quaternion()
            m = qa.slerp(qb, g + (extra or {}).get(b.name, 0.0)).to_matrix().to_4x4()
            m.translation = self.open[b.name].translation
            b.matrix_basis = m


def bake(recipe, perf: dict, contacts: dict, lit_blend: Path, out_blend: Path) -> dict[str, Any]:
    """Pose every frame of the performance, key it, measure it, and save the baked .blend."""
    bpy.ops.wm.open_mainfile(filepath=str(lit_blend))
    sc = bpy.context.scene
    fps = perf["fps"]
    n_frames = int(round(perf["duration_s"] * fps))
    sc.render.fps = fps
    sc.frame_start, sc.frame_end = 1, n_frames
    mug_c, table_c, timing = contacts["mug"], contacts["table"], contacts["timing"]

    # The table the props stand on: its top and disc.
    tpath = perf.get("table", "cafe_table")
    tlo, thi = _bounds(_prop_meshes(tpath))
    table_top = thi.z
    table_centre = Vector(((tlo.x + thi.x) / 2, (tlo.y + thi.y) / 2, table_top))
    table_r = min(thi.x - tlo.x, thi.y - tlo.y) / 2

    rigs: dict[str, dict[str, Any]] = {}
    held: dict[str, dict[str, Any]] = {}
    for cid in perf["characters"]:
        arm, body, root, eyes, head = _char_parts(cid)
        rot = root.matrix_world.to_3x3().normalized()
        fwd = rot @ Vector((0, 1, 0))
        acts = [a for a in perf["actions"] if a["character"] == cid]
        hands = {side: _Hand(arm, side) for side in ("left", "right")}
        head_b, neck_b = C._find(arm, "head"), C._find(arm, "neck", "neck_01")
        spine_b = C._find(arm, "spine02", "spine_03")
        spine_low = C._find(arm, "spine_01", "spine02")
        neck_base = {b.name: b.matrix_basis.copy() for b in (head_b, neck_b, spine_b, spine_low) if b is not None}
        eye_base = [(ball, cornea, ball.matrix_basis.copy(), cornea.matrix_basis.copy() if cornea else None) for ball, cornea in eyes]
        prop_ids = {a["prop"] for a in acts if a.get("prop")}
        pc = perf["characters"][cid]
        listen = pc.get("listen")
        if listen is None and not acts and pc.get("motion") != "clip" and pc.get("auto_listen", True):
            # nobody stands frozen: with nothing of its own to do, a character listens to the one that moves
            # (5:4:17l), nodding now and then
            movers = [o for o, oc in perf["characters"].items() if o != cid and (oc.get("motion") == "clip" or
                      any(a["character"] == o for a in perf["actions"]))]
            if movers:
                from ..performance import Listen
                dur = perf["duration_s"]
                listen = Listen(watch=movers[0], nods=[round(2.2 + 3.6 * i, 2) for i in range(int((dur - 3.0) / 3.6) + 1)]).model_dump(mode="json")
                print(f"perform: {cid} listens to {movers[0]} (nothing of its own to do)")
        rigs[cid] = dict(contacts=contacts, height=recipe.characters[cid].height, mouth_below=perf["characters"][cid]["mouth_below_eyes"], arm=arm, body=body, rot=rot, fwd=fwd, hands=hands, acts=acts, head_b=head_b, neck_b=neck_b, spine_b=spine_b,
                         neck_base=neck_base, eye_base=eye_base, head=head, props=prop_ids,
                         listen=listen, cid=cid, spine_low=spine_low,
                         idle=perf["characters"][cid].get("idle", True), seed=sum(map(ord, cid)) % 97 / 97 * math.tau,
                         eyes=perf["characters"][cid].get("eyes"), life=perf["characters"][cid].get("life"))
        for pid in prop_ids:
            lo, hi = _bounds(_prop_meshes(pid))
            pr = _prop_root(pid)
            r = min(hi.x - lo.x, hi.y - lo.y) / 2
            centre = Vector((pr.matrix_world.translation.x, pr.matrix_world.translation.y, lo.z))
            if any(a.get("prop") == pid and a["action"] == "sip" and a.get("start") is None for a in acts):
                # a sip read off a clip starts with the cup standing on the table (the clip's hands find it there):
                # one cast held in the hands is set down below where it is, inside the table's edge
                flat = Vector((centre.x - table_centre.x, centre.y - table_centre.y))
                inside = min(flat.length, table_r - r - 0.03)
                xy = Vector((table_centre.x, table_centre.y)) + (flat.normalized() * inside if flat.length > 1e-6 else Vector())
                shift = Vector((xy.x - centre.x, xy.y - centre.y, table_top - lo.z))
                if shift.length > 0.002:
                    pr.matrix_world = Matrix.Translation(shift) @ pr.matrix_world
                    bpy.context.view_layer.update()
                    centre = centre + shift
                    print(f"perform: {pid} set down on the table for {cid}'s clip-timed sip ({shift.length * 100:.1f} cm)")
            held[pid] = dict(root=pr, rest=pr.matrix_world.copy(), centre=centre, radius=r, height=hi.z - lo.z, owner=cid)

    # Clips (5:4:17e): imported hidden and mapped onto the rig; they drive the body, and the hand states of
    # 5:4:17 ride on top of them.
    from ..recipe import PRESETS_DIR, scene_dir
    skels = RT.skeletons(PRESETS_DIR)
    for cid, R in rigs.items():
        pc = perf["characters"][cid]
        R["clip"] = None
        pv = pc.get("preserve_volume")
        if pv if pv is not None else pc.get("motion") == "clip":
            for o in bpy.data.objects:
                if o.type == "MESH" and o.get("dma_path") == f"characters.{cid}":
                    for md in o.modifiers:
                        if md.type == "ARMATURE":
                            md.use_deform_preserve_volume = True
            from . import skinfix as SF
            n = SF.sharpen_elbows(cid, R["hands"], R["fwd"])
            print(f"perform: {cid} skinned with volume kept, elbow weights redrawn ({n} vertices)")
        if pc.get("motion") == "clip":
            cdir = scene_dir(recipe.scene_id) / "clips"
            if pc.get("cuts"):
                # a shot cut from several stretches (5:4:17m), each its own import placed on the shot's frames
                parts = []
                for k in pc["cuts"]:
                    s0, s1 = k["start"] * fps + 1, k["end"] * fps + 1
                    c = RT.Clip(cdir / (k.get("clip") or pc["clip"]), R["arm"], R["fwd"], skels, pc.get("clip_legs", False),
                                pc.get("clip_mirror", False), span=(s0, s1))
                    c.place(k["at"] * fps + 1, s0, s1, k.get("speed", 1.0))
                    parts.append((c, k.get("fade", 0.4) * fps))
                    print(f"perform: {cid} cut {k.get('clip') or pc['clip']} {k['start']:.2f}-{k['end']:.2f} s at "
                          f"{k['at']:.2f} s x{k.get('speed', 1.0):.2f} (heading {c.heading_deg:+.0f} deg removed)")
                R["clip"] = RT.ClipSeq(parts)
            else:
                R["clip"] = RT.Clip(cdir / pc["clip"], R["arm"], R["fwd"], skels, pc.get("clip_legs", False),
                                    pc.get("clip_mirror", False))
            print(f"perform: {cid} takes {pc['clip']} ({R['clip'].src_skel} skeleton onto {R['clip'].tgt_skel}, "
                  f"{len(R['clip'].pairs)} bones, heading {R['clip'].heading_deg:+.0f} deg removed)")

    # State frames per hand: where the wrist sits and how the hand is turned in each state.
    for cid, R in rigs.items():
        arm, rot, fwd = R["arm"], R["rot"], R["fwd"]
        R["cast_hands"] = _keeps_cast_hands(R)
        if R["cast_hands"]:
            # a listener, or anyone idle, with nothing in hand keeps the hands where the cast put them, the elbow
            # swung (as little as it can) so the forearm clears the table
            for side, H in R["hands"].items():
                if H.upper is None or H.fore is None or H.hand is None:
                    continue
                H.reset()
                Hw = _hand_world(arm, H.hand)
                wrist, hrot = Hw.translation.copy(), _rot(Hw)
                sh = C._world(arm, H.upper.head)
                base_pole = (C._world(arm, H.fore.head) - sh)
                n = (wrist - sh).normalized()
                base_pole = (base_pole - n * base_pole.dot(n)).normalized()
                best = None
                for bi in range(-9, 10):
                    pole = Matrix.Rotation(math.radians(10 * bi), 3, n) @ base_pole
                    H.reset_arm()
                    solve_arm(arm, H.upper, H.fore, H.hand, wrist, pole, hrot)
                    depth = _table_depth(R["body"], _arm_groups(H), table_top, table_centre, table_r, (R["arm"], H))
                    cost = max(0.0, depth - table_c["penetration_tol"] / 2000) * 1000 + 0.4 * abs(10 * bi)
                    if best is None or cost < best[0]:
                        best = (cost, pole, depth)
                H.pole = best[1]
                H.frames["rest"] = (wrist, hrot)
                print(f"perform: {cid} {side} arm keeps its cast hand; elbow swung so the forearm is "
                      f"{best[2] * 1000:.1f} mm into the table, the hand rises to clear it")
                H.reset()
            pid = (R["listen"] or {}).get("cradles")
            if pid:
                pr = _prop_root(pid)
                H = R["hands"]["right"]
                R["cradle"] = (pr, _hand_world(arm, H.hand).inverted() @ pr.matrix_world, H)
            continue
        for side, H in R["hands"].items():
            if H.upper is None or H.fore is None or H.hand is None:
                continue
            s = H.s
            lateral = rot @ Vector((s, 0, 0))
            inward = -lateral
            pole = rot @ Vector((s * C.ELBOW_POLE[0], C.ELBOW_POLE[1], C.ELBOW_POLE[2]))
            H.pole = pole
            palm = C._palm_axis(arm, R["body"], H.hand, s, rot)
            H.palm_local = palm
            # rest: the hand flat on the table in front of the shoulder, palm down
            H.reset()
            sh = C._world(arm, H.upper.head)
            rest = sh + fwd * table_c["rest_reach"] + lateral * table_c["rest_out"]
            rest.z = table_top + table_c["rest_clearance"]
            flat = lambda v: Vector((v.x, v.y, 0))
            tc = flat(table_centre)
            if (flat(rest) - tc).length > table_r - 0.04:
                rest = (tc + (flat(rest) - tc).normalized() * (table_r - 0.04)).to_3d()
                rest.z = table_top + table_c["rest_clearance"]
            # a resting hand keeps clear of every prop on the table: slide it along the table's edge
            others = [m for m in held.values()] + [dict(centre=_prop_root(p).matrix_world.translation, radius=0.05) for p in table_c.get("avoid", [])]
            for _ in range(20):
                near = [m for m in others if (flat(rest) - flat(m["centre"])).length < m["radius"] + table_c["prop_clearance"]]
                if not near:
                    break
                side_off = (rest - near[0]["centre"]).project(lateral)
                rest = rest + (side_off.normalized() if side_off.length > 1e-6 else lateral) * 0.015
                rest.z = table_top + table_c["rest_clearance"]
            hand_dir = (fwd + inward * 0.25 - UP * 0.05).normalized()
            solve_arm(arm, H.upper, H.fore, H.hand, rest, pole, None)
            C._aim(arm, H.hand, hand_dir)
            C._roll_toward(arm, H.hand, palm, -UP)
            bpy.context.view_layer.update()
            H.frames["rest"] = (rest, _rot(_hand_world(arm, H.hand)))
            # grip on the prop this hand handles (one per hand: a hand's grip state holds one prop)
            hand_props(R["acts"], side, cid)
            for pid in R["props"]:
                acts = [a for a in R["acts"] if a.get("prop") == pid and a["hand"] in (side, "both")]
                if acts:
                    H.ctx = dict(cid=cid, R=R, side=side, lateral=lateral, inward=inward, palm=palm, grasp=acts[0].get("grasp", "wrap"))
                    _grip(H, held[pid], pid, 0.0)
            H.reset()

    # The sip target needs the head pose of the sip, so it is solved per frame (below) from the lips.
    def lips(R) -> tuple[Vector, Vector]:
        bpy.context.view_layer.update()
        balls = [b for b, _, _, _ in R["eye_base"]]
        cs = [_centroid(b) for b in balls]
        mid = sum(cs, Vector()) / len(cs)
        across = (cs[0] - cs[1]).normalized()
        face = across.cross(UP).normalized()
        if face.dot(R["fwd"]) < 0:
            face = -face
        up_h = R["head"].matrix_world.to_3x3().normalized() @ Vector((0, 0, 1)) if R["head"] else UP
        return mid - up_h.normalized() * R["mouth_below"] + face * mug_c["sip"]["mouth_ahead"], face

    def sip_place(R, H, tilt: float, spin: float) -> tuple[Vector, Matrix, Matrix, Vector]:
        """The mug tipped `tilt` toward the face (its top toward the mouth) and spun `spin` about its own
        axis, placed so its near rim rests on the lower lip, pushed forward until it clears the head.
        Returns the wrist, the hand's world rotation, the mug's matrix and the rim point."""
        mug = held[H.mug]
        lip, face = lips(R)
        f = Vector((face.x, face.y, 0)).normalized()
        m_up = (UP * math.cos(tilt) - f * math.sin(tilt)).normalized()
        rest_rot = _rot(mug["rest"])
        mrot = UP.rotation_difference(m_up).to_matrix() @ Matrix.Rotation(spin, 3, UP) @ rest_rot
        top_local = mug["rest"].inverted() @ (mug["centre"] + UP * mug["height"])
        off_rot, off_t = _rot(mug["offset"]), mug["offset"].translation
        hrot = mrot @ off_rot.inverted()
        toward = -f - m_up * (-f).dot(m_up)
        rim_from_origin = mrot @ (top_local * 1.0) + toward.normalized() * mug["radius"]
        hv = _head_verts(R)
        push = 0.0
        for _ in range(5):
            M = Matrix.Translation(lip + face * (mug_c["sip"]["rim_ahead"] + push) - rim_from_origin) @ mrot.to_4x4()
            d = _inside_mug(hv, M, mug, 0.0, -0.002)
            if d <= 0.0005:
                break
            push += d + 0.001
        rim = M.translation + rim_from_origin
        W = M.translation - hrot @ off_t
        return W, hrot, M, rim

    def sip_hand(R, H, tilt: float) -> tuple[Vector, Matrix, Vector]:
        """Bring the mug's near rim to the lower lip. The hand keeps its grip on the mug, so the choices are
        how the mug is spun about its own axis (where the hand sits around it) and where the elbow swings; the
        first sip of each tilt searches both for the pose that bends the wrist least away from its grip bend
        (a twist of the forearm is cheaper than a bend of the wrist), with the hand kept off the face side of
        the mug, and later frames keep that choice with the head where it is now. Returns the wrist, the
        hand's world rotation and the elbow pole."""
        mug, arm = held[H.mug], R["arm"]
        picks = H.__dict__.setdefault("sip_pick", {})
        key = round(tilt, 4)
        sh = C._world(arm, H.upper.head)

        def pole_for(W, beta):
            n = (W - sh).normalized()
            return Matrix.Rotation(beta, 3, n) @ H.pole

        if key not in picks:
            lip, face = lips(R)
            f = Vector((face.x, face.y, 0)).normalized()
            best = None
            for spin_i in range(24):
                spin = spin_i * math.tau / 24
                W, hrot, M, rim = sip_place(R, H, tilt, spin)
                # the hand stays on the far side of the mug from the mouth
                centre = M @ (mug["rest"].inverted() @ (mug["centre"] + UP * mug["height"] * 0.5))
                face_side = (W - centre).dot(-f)
                for beta_i in range(-6, 7):
                    beta = math.radians(15 * beta_i)
                    H.reset_arm()
                    miss = solve_arm(arm, H.upper, H.fore, H.hand, W, pole_for(W, beta), hrot)
                    fore_rot = _rot(arm.matrix_world @ H.fore.matrix)
                    dev = (H.grip_rel.inverted() @ fore_rot.inverted() @ hrot).to_quaternion()
                    swing, twist = dev.to_swing_twist("Y")
                    elbow = C._world(arm, H.fore.head)
                    sw, tw = math.degrees(swing.angle), abs(math.degrees(twist))
                    # a forearm turns about 60 deg either way before its skin wraps; a wrist bends about 35 deg
                    cost = sw + 3 * max(0.0, sw - 35) + 0.3 * tw + 3 * max(0.0, tw - 55) + 2000 * miss \
                        + 500 * max(0.0, face_side + 0.01) + 300 * max(0.0, table_top + 0.05 - elbow.z) \
                        + 0.05 * abs(15 * beta_i)
                    if best is None or cost < best[0]:
                        best = (cost, spin, beta, math.degrees(swing.angle), math.degrees(twist), miss)
            picks[key] = best[1:3]
            print(f"perform: {H.ctx['cid']} {H.side} hand sip at {math.degrees(tilt):.0f} deg: mug spun {math.degrees(best[1]):.0f} deg, "
                  f"elbow swung {math.degrees(best[2]):.0f} deg; wrist bend {best[3]:.1f} deg, forearm twist {best[4]:.1f} deg, "
                  f"reach miss {best[5] * 1000:.1f} mm")
        spin, beta = picks[key]
        W, hrot, M, rim = sip_place(R, H, tilt, spin)
        mug["rim_rel"] = M.inverted() @ rim
        return W, hrot, pole_for(W, beta)

    # The wrist bends at the lip, and skin weighted partly to the forearm moves toward the mug: try the
    # sip's hold pose and, if the skin enters the mug there, re-grip with that much clearance.
    for cid, R in rigs.items():
        for side, H in R["hands"].items():
            pid = getattr(H, "mug", None)
            if pid is None or not any(a["action"] == "sip" and a.get("prop") == pid for a in R["acts"]):
                continue
            mug = held[pid]
            margin = 0.0
            for _ in range(3):
                H.sip_pick = {}
                w, r, pole = sip_hand(R, H, math.radians(mug_c["sip"]["tilt_deg"]))
                H.reset()
                solve_arm(R["arm"], H.upper, H.fore, H.hand, w, pole, r)
                H.set_fingers(1.0)
                bpy.context.view_layer.update()
                Mh = _hand_world(R["arm"], H.hand) @ mug["offset"]
                d = _inside_mug(_world_verts(R["body"], _arm_groups(H) - {H.fore.name}), Mh, mug, 0.0, 0.0)
                H.reset()
                if d <= table_c["penetration_tol"] / 1000:
                    break
                margin += d + 0.001
                _grip(H, mug, pid, margin)

    # Sips read off a clip (5:4:17l): one pass over the clip finds each phase from the hand's own motion, and
    # the contacts then ride on the clip as a correction (below) instead of a timeline of their own.
    from .phases import ClipPhaseError, sip_phases
    for cid, R in rigs.items():
        R["clip_sip"] = {}
        timeless = [a for a in R["acts"] if a["action"] == "sip" and a.get("start") is None]
        if not timeless:
            continue
        arm = R["arm"]
        traj = {s: [] for s, H in R["hands"].items() if H.hand is not None}
        dist = {s: [] for s in traj}
        for f in range(1, n_frames + 1):
            sc.frame_set(f)
            for H in R["hands"].values():
                if H.upper is not None:
                    H.reset()
            R["clip"].apply()
            lip, _ = lips(R)
            for side in traj:
                Hw = _hand_world(arm, R["hands"][side].hand)
                traj[side].append((Hw.translation.copy(), _rot(Hw), C._world(arm, R["hands"][side].fore.head) - C._world(arm, R["hands"][side].upper.head)))
                dist[side].append((Hw.translation - lip).length)
        for H in R["hands"].values():
            if H.upper is not None:
                H.reset()
        for a in timeless:
            side = "right" if a["hand"] == "both" else a["hand"]
            H = R["hands"][side]
            ws = [w for w, _, _ in traj[side]]
            v = [0.0] + [(ws[i] - ws[i - 1]).length * fps for i in range(1, len(ws))]
            v = [sum(v[max(0, i - 2):i + 3]) / len(v[max(0, i - 2):i + 3]) for i in range(len(v))]
            try:
                ph = sip_phases([i / fps for i in range(n_frames)], [w.z - table_top for w in ws], dist[side], v)
            except ClipPhaseError as e:
                raise ValueError(f"{cid}: clip {perf['characters'][cid]['clip']}: {e}") from None
            gi = min(n_frames - 1, int(round(ph.grasp * fps)))
            gw, gr = H.frames["grip"]
            Wg, Rg, _ = traj[side][gi]
            other = "left" if side == "right" else "right"
            R["clip_sip"][side] = dict(ph=ph, pid=a["prop"], dT=gw - Wg, QT=gr @ Rg.transposed(), other=other)
            print(f"perform: {cid} {side} hand sip read off the clip: " + ", ".join(f"{k} {x:.2f} s" for k, x in ph.as_dict().items())
                  + f"; the hand moves {(gw - Wg).length * 100:.1f} cm onto the cup")

    def clip_sip_pose(R, H, side, t):
        """The carrying hand of a clip-timed sip at time t: the clip's own wrist path, carried onto the cup on the
        table (the offset at the grasp), warped so the rim meets the lips through the mouth phase, then eased
        back onto the clip after the release. Returns the wrist, hand rotation, elbow pole and grip."""
        cs = R["clip_sip"][side]
        ph, mug = cs["ph"], held[cs["pid"]]
        cw, cr, cel = R["clip_hand"][side]
        Pt, Pr = cw + cs["dT"], cs["QT"] @ cr
        pre = timing["preshape"]
        slerp = lambda a, b, u: a.to_quaternion().slerp(b.to_quaternion(), u).to_matrix()

        def at_mouth():
            u = ease((t - ph.mouth_in) / 0.4)
            wi, ri, pi = sip_hand(R, H, math.radians(mug_c["sip"]["tilt_in_deg"]))
            if u <= 0:
                return wi, ri, pi
            ws, rs, ps = sip_hand(R, H, math.radians(mug_c["sip"]["tilt_deg"]))
            return wi.lerp(ws, u), slerp(ri, rs, u), pi.lerp(ps, u)

        def clear_of_cup(w, r, k):
            # the clip's own hand, where it is not on the cup, rests beside it rather than in it: the palm kept
            # 5 cm outside the cup's wall (the clip's cup stood elsewhere)
            if k <= 0:
                return w
            palm = w + r @ _palm_offset(R["arm"], H)
            out = palm - mug["centre"]
            out.z = 0
            need = mug["radius"] + 0.05
            if out.length >= need:
                return w
            way = out.normalized() if out.length > 1e-6 else -R["fwd"]
            return w + way * (need - out.length) * k

        if t < ph.grasp:
            appr = max(0.4, ph.grasp - ph.reach)
            a = ease((t - (ph.grasp - appr)) / appr)
            g = pre * a if t < ph.grasp - 0.2 else pre + (1 - pre) * ease((t - (ph.grasp - 0.2)) / 0.2)
            r = slerp(cr, Pr, a)
            # by way of the grip's approach point (beside the cup, toward the body), so the hand and forearm come
            # onto the cup from the side rather than sweeping over its mouth
            via = Pt + (H.frames["pre"][0] - H.frames["grip"][0]) * 1.4 + UP * 0.012  # wide of the cup, a little up off the table
            start = clear_of_cup(cw, cr, 1.0)
            w = start.lerp(via, ease(a / 0.65)) if a < 0.65 else via.lerp(Pt, ease((a - 0.65) / 0.35))
            return w, r, cel, g
        if t < ph.release:
            if t <= ph.mouth_out:
                s = ease((t - ph.lift) / max(1e-3, ph.mouth_in - ph.lift))
            else:
                s = 1 - ease((t - ph.mouth_out) / max(1e-3, ph.down - ph.mouth_out))
            w, r, pole = Pt, Pr, cel
            if s > 0:
                ws, rs, ps = at_mouth()
                w, r, pole = Pt.lerp(ws, s), slerp(Pr, rs, s), cel.lerp(ps, s)
            if t > ph.mouth_out and t >= ph.down - 0.3:
                # the cup comes to stand on the table where the hand sets it down
                k = ease((t - (ph.down - 0.3)) / 0.3)
                scl = _hand_world(R["arm"], H.hand).to_scale()
                Mz = (Matrix.LocRotScale(w, r, scl) @ mug["offset"]).translation.z
                w = w + UP * (mug["rest"].translation.z - Mz) * k
            cs["last"] = (w.copy(), r.copy())
            cs["hold"] = 1.0
            return w, r, pole, 1.0
        if "placed" not in cs:
            # let go: the cup stays where it was set down, standing on the table
            M = mug["root"].matrix_world.copy()
            yaw = (M.to_3x3().normalized() @ Vector((1, 0, 0))).to_2d()
            up = Matrix.Rotation(math.atan2(yaw.y, yaw.x), 4, "Z")  # stood upright, keeping its turn
            new = Matrix.LocRotScale(Vector((M.translation.x, M.translation.y, mug["rest"].translation.z)),
                                     up.to_3x3(), M.to_scale())
            mug["centre"] = new @ (mug["rest"].inverted() @ mug["centre"])
            mug["rest"] = new
            cs["placed"] = True
            cs["rel_cw"] = cw.copy()
        # the hand stays where it let go of the cup until the clip takes it away, then eases back onto the clip
        k = 1 - ease(((cw - cs["rel_cw"]).length - 0.08) / 0.12)
        cs["hold"] = k
        # held still where it let go (not carried along by the clip's own wrist, which heads for the source's cup)
        wl, rl = cs.get("last", (cw, cr))
        return clear_of_cup(cw, cr, 1.0).lerp(wl, k), slerp(cr, rl, k), cel, pre * k

    def table_weight(R, side, t) -> float:
        k = 0.0
        for hand, t0, t1 in perf["characters"][R["cid"]].get("table_hands") or []:
            if hand == side:
                k = max(k, min(ease((t - t0) / 0.5), 1 - ease((t - t1) / 0.5)))
        return k

    def clip_sip_weight(R, t) -> float:
        w = 0.0
        for cs in R.get("clip_sip", {}).values():
            ph = cs["ph"]
            w = max(w, min(ease((t - (ph.mouth_in - 0.3)) / 0.3), 1 - ease((t - ph.mouth_out) / 0.3)))
        return w

    # ---- per frame
    metrics = {k: 0.0 for k in ("hand_table_mm", "forearm_table_mm", "prop_table_mm", "hand_prop_mm", "prop_head_mm",
                                "contact_drift_mm", "pelvis_drift_mm", "feet_drift_mm", "wrist_reach_mm", "lip_gap_mm", "arm_body_mm",
                                "hand_face_mm", "face_gap_mm")}
    face_c_near, face_c_band, face_c_gap = 1.7, 0.3, 0.002  # source neck lengths; m
    anchors0: dict[str, dict[str, Vector]] = {}
    tracks = {}
    for cid, R in rigs.items():
        for side, H in R["hands"].items():
            tracks[(cid, side)] = _state_track(R["acts"], side, timing)
    t_glance = {}
    for cid, R in rigs.items():
        timed = [a for a in R["acts"] if a.get("start") is not None]
        reaches = [a for a in timed if a["action"] == "pick_up"]
        sips = [a for a in timed if a["action"] == "sip"]
        puts = [a for a in timed if a["action"] == "put_down"]
        t_glance[cid] = [(a["start"], a["start"] + 0.9, a["prop"]) for a in reaches] + [(a["start"], a["end"], a["prop"]) for a in sips] + \
                        [(a["start"], a["start"] + (a["end"] - a["start"]) * 0.6, a["prop"]) for a in puts]
        for cs in R["clip_sip"].values():  # the eyes go to the cup for the reach and the set-down
            ph = cs["ph"]
            t_glance[cid] += [(ph.reach, ph.lift + 0.3, cs["pid"]), (ph.mouth_out, ph.down + 0.3, cs["pid"])]
    order = sorted(rigs.items(), key=lambda kv: kv[1]["listen"] is not None)  # listeners watch the posed speaker
    for cid, R in rigs.items():
        if R["eyes"]:
            _eye_setup(R, recipe, perf, n_frames, fps)
    t0 = time.perf_counter()
    for f in range(1, n_frames + 1):
        t = (f - 1) / fps
        sc.frame_set(f)
        for cid, R in order:
            arm = R["arm"]
            if R["clip"] is not None:
                for H in R["hands"].values():
                    if H.upper is not None:
                        H.reset()
                R["clip"].apply()
                # the palm's place against the head, in the head's frame before it is turned to the partner
                R["clip_face"] = {}
                if R["head_b"] is not None and R["neck_b"] is not None and R["clip"].face:
                    hw = arm.matrix_world @ R["head_b"].matrix
                    Lt = (hw.translation - C._world(arm, R["neck_b"].head)).length
                    for s_, (v, ratio) in R["clip"].face.items():
                        R["clip_face"]["left" if s_ == "l" else "right"] = (_rot(hw).transposed() @ (v * Lt), ratio)
                _face_partner(R, rigs, perf["characters"][cid])
                for name in R["neck_base"]:
                    R["neck_base"][name] = arm.pose.bones[name].matrix_basis.copy()
                R["clip_hand"] = {}
                for side, H in R["hands"].items():
                    if H.hand is None:
                        continue
                    Hw = _hand_world(arm, H.hand)
                    sh = C._world(arm, H.upper.head)
                    el = C._world(arm, H.fore.head)
                    R["clip_hand"][side] = (Hw.translation.copy(), _rot(Hw), el - sh)
                    R.setdefault("clip_fore", {})[side] = Hw.translation - el
                    H.open = {b.name: b.matrix_basis.copy() for b in H.fingers}
            # head and neck: tilt back through a sip
            for name, m in R["neck_base"].items():
                arm.pose.bones[name].matrix_basis = m
            if R["idle"] and R["clip"] is None:
                _idle(R, t)
            if R["eyes"]:
                _eye_head(R, t, f)
            sip_w = 0.5 * clip_sip_weight(R, t)  # a clip already tips its own head; the lean only helps it
            for a in R["acts"]:
                if a["action"] == "sip" and a.get("start") is not None:
                    T = a["end"] - a["start"]
                    u_in = ease((t - a["start"]) / (T * timing["sip_rise"]))
                    u_out = 1 - ease((t - (a["end"] - T * timing["sip_lower"])) / (T * timing["sip_lower"]))
                    sip_w = max(sip_w, min(u_in, u_out))
            if sip_w > 0:
                # lean in to meet the mug, the head tipping back as it drinks (about the body's right axis:
                # positive tips a bone's top backward)
                axis = R["rot"] @ Vector((1, 0, 0))
                if R["spine_b"] is not None:
                    C._turn(arm, R["spine_b"], axis, -mug_c["sip"]["lean_deg"] * sip_w)
                for pb, share in ((R["neck_b"], 0.4), (R["head_b"], 0.6)):
                    if pb is not None:
                        C._turn(arm, pb, axis, (mug_c["sip"]["head_back_deg"] + mug_c["sip"]["lean_deg"]) * share * sip_w)
            gaze = _listen(R, rigs, held, t) if R["listen"] else None
            bpy.context.view_layer.update()
            carry = None
            for side, H in sorted(R["hands"].items(), key=lambda kv: kv[0] not in R["clip_sip"]):
                if H.upper is None or not H.frames:
                    continue
                track = tracks[(cid, side)]
                sa, sb, u, g = _sample(track, t)
                if side in R["clip_sip"]:
                    wrist, hrot, pole, g = clip_sip_pose(R, H, side, t)
                    sa = sb = "clip_sip"
                    carry = (wrist, hrot, R["clip_hand"][side][0], R["clip_hand"][side][1], R["clip_sip"][side].get("hold", 1.0), R["clip_sip"][side]["pid"])

                def frame_of(state):
                    if state in ("sip_in", "sip"):
                        tilt = math.radians(mug_c["sip"]["tilt_in_deg"] if state == "sip_in" else mug_c["sip"]["tilt_deg"])
                        return sip_hand(R, H, tilt)
                    if state == "rest" and R["clip"] is not None:
                        k_t = table_weight(R, side, t)
                        if k_t > 0:
                            cw_, cr_, ce_ = R["clip_hand"][side]
                            tw, tr = H.frames["rest"]
                            return cw_.lerp(tw, k_t), cr_.to_quaternion().slerp(tr.to_quaternion(), k_t).to_matrix(), ce_.lerp(H.pole, k_t)
                        return R["clip_hand"][side]
                    w, r = H.frames.get(state, H.frames["rest"])
                    return w, r, H.pole

                if sa != "clip_sip":
                    wa, ra, pa = frame_of(sa)
                    wb, rb, pb_ = frame_of(sb)
                    wrist = wa.lerp(wb, u)
                    pole = pa.lerp(pb_, u)
                    q = ra.to_quaternion().slerp(rb.to_quaternion(), u)
                    ov = _overshoot(t, _arrivals(track, ("lift", "grip")), timing["overshoot_deg"], timing["overshoot_period"], timing["overshoot_decay"])
                    lateral = R["rot"] @ Vector((H.s, 0, 0))
                    hrot = Matrix.Rotation(ov, 3, lateral) @ q.to_matrix()
                    if carry is not None and sa == sb == "rest" and R["clip"] is not None:
                        # a supporting hand round the same cup keeps where it sits against the carrying hand in
                        # the clip, so both hands stay on the cup wherever the correction takes it
                        Wc, Rc, cwc, crc, gc, pid_c = carry
                        cw_ = R["clip_hand"][side][0]
                        k = min(1.0, max(0.0, (0.35 - (cw_ - cwc).length) / 0.10)) * min(1.0, gc) * (1 - table_weight(R, side, t))
                        if k > 0:
                            # its palm against the cup's near side, toward where the clip holds it
                            mug_c_ = held[pid_c]
                            Mm = mug_c_["root"].matrix_world  # where the carrying hand has just put it this frame
                            mid = Mm @ (mug_c_["rest"].inverted() @ (mug_c_["centre"] + UP * mug_c_["height"] * 0.45))
                            out = cw_ - mid
                            out.z = 0
                            out = out.normalized() if out.length > 1e-6 else -R["rot"] @ Vector((H.s, 0, 0))
                            target = mid + out * (mug_c_["radius"] + 0.05)
                            sh = C._world(arm, H.upper.head)
                            reach = (C._world(arm, H.fore.head) - sh).length + (C._world(arm, H.hand.head) - C._world(arm, H.fore.head)).length
                            if (target - sh).length > reach * 0.97:
                                target = sh + (target - sh).normalized() * reach * 0.97
                            wrist = wrist.lerp(target, k)
                # a clip's hand at the face (cupping a cheek, propping the chin) goes to the same place on this
                # head (5:4:17m): another body's arm would leave it hanging short of the face or push it in
                face_c = 0.0
                if R["clip"] is not None and sa == sb == "rest" and side not in R["clip_sip"] and side in R.get("clip_face", {}):
                    w_loc, ratio = R["clip_face"][side]
                    face_c = (1 - ease((ratio - face_c_near) / face_c_band)) * (1 - table_weight(R, side, t))
                    if face_c > 0:
                        hw = arm.matrix_world @ R["head_b"].matrix
                        palm_off = _palm_offset(arm, H)
                        want = hw.translation + _rot(hw) @ w_loc - hrot @ palm_off
                        wrist = wrist.lerp(want, face_c)
                # nothing rests below the table top
                if (Vector((wrist.x, wrist.y)) - Vector((table_centre.x, table_centre.y))).length < table_r:
                    wrist.z = max(wrist.z, table_top + table_c["hand_radius"])
                cs_f = R["clip_sip"].get(side)
                if cs_f is not None and (t < cs_f["ph"].reach or "placed" in cs_f):
                    g = max(g, 0.3 * (1 - cs_f.get("hold", 0.0)) if "placed" in cs_f else 0.3)  # a loose curl by the cup, not a splayed hand
                H.set_fingers(g, _finger_drift(H, t, R["seed"]) if R["idle"] and g < 0.02 else None)
                if R["clip"] is not None:
                    # a clip's forearm resting on the table swings its elbow clear before the wrist is raised, so a
                    # cup in the hand stays on the table
                    H.reset_arm()
                    solve_arm(arm, H.upper, H.fore, H.hand, wrist, pole, hrot)
                    tol = table_c["penetration_tol"] / 2000
                    best = (_table_depth(R["body"], _arm_groups(H), table_top, table_centre, table_r, (R["arm"], H)), pole)
                    if best[0] > tol:
                        axis = (wrist - C._world(arm, H.upper.head)).normalized()
                        for ang in (15, -15, 30, -30, 45, -45, 60, -60, 80, -80, 100, -100):
                            cand = Matrix.Rotation(math.radians(ang), 3, axis) @ pole
                            H.reset_arm()
                            solve_arm(arm, H.upper, H.fore, H.hand, wrist, cand, hrot)
                            d = _table_depth(R["body"], _arm_groups(H), table_top, table_centre, table_r, (R["arm"], H))
                            if d < best[0]:
                                best = (d, cand)
                            if d <= tol:
                                break
                    pole = best[1]
                # a clip's hand keeps its bend from the forearm (the source's relaxed wrist), not its world turn:
                # when the wrist is moved (onto the table top, round a cup) the hand turns with the forearm
                # rather than hanging from it
                relax = R["clip"] is not None and side not in R["clip_sip"] and sa == sb == "rest" and table_weight(R, side, t) < 0.5
                cs_r = R["clip_sip"].get(side)
                if cs_r is not None:
                    ph_r = cs_r["ph"]
                    # the sipping hand before it sets off for the cup (and once it has let go and left it) is
                    # the clip's resting hand: it keeps its bend from the forearm too
                    relax = t < ph_r.grasp - max(0.4, ph_r.grasp - ph_r.reach) or ("placed" in cs_r and cs_r.get("hold", 1.0) < 0.05)
                hrot0 = hrot
                best_w = None
                for _ in range(8):  # the table top is a no-pass surface for the hand and forearm
                    H.reset_arm()
                    miss = solve_arm(arm, H.upper, H.fore, H.hand, wrist, pole, hrot)
                    if relax:
                        fa = C._world(arm, H.hand.head) - C._world(arm, H.fore.head)
                        hrot = R["clip_fore"][side].rotation_difference(fa).to_matrix() @ hrot0
                        H.reset_arm()
                        miss = solve_arm(arm, H.upper, H.fore, H.hand, wrist, pole, hrot)
                    depth = _table_depth(R["body"], _arm_groups(H), table_top, table_centre, table_r, (R["arm"], H))
                    if depth <= table_c["penetration_tol"] / 2000:
                        break
                    if best_w is not None and depth >= best_w[0] - 0.0002:
                        # raising the wrist no longer lifts the arm off the table: keep the lowest wrist that helped
                        wrist, hrot = best_w[1], best_w[2]
                        H.reset_arm()
                        miss = solve_arm(arm, H.upper, H.fore, H.hand, wrist, pole, hrot)
                        break
                    if best_w is None or depth < best_w[0]:
                        best_w = (depth, wrist.copy(), hrot)
                    wrist = wrist + UP * (depth + 0.0025)
                cs_ = R["clip_sip"].get(side)
                # through the approach too, fading out before the grasp (the hand comes onto the handle from the
                # side, not down through the cup's mouth)
                # (the other hand, resting on the table, keeps off the cup as well)
                other = next(iter(R["clip_sip"].values()), None) if cs_ is None and R["clip"] is not None else None
                k_out = 0.0 if cs_ is None else 1 - ease((t - (cs_["ph"].grasp - 0.55)) / 0.35)
                if other is not None or cs_ is not None and ((t < cs_["ph"].grasp and k_out > 0) or cs_.get("hold", 1.0) < 0.5 and "placed" in cs_):
                    # a clip's free hand beside the cup, not in it or over its mouth: moved out across the table
                    # until its skin clears the wall by 1 cm (the clip's own cup stood elsewhere)
                    mug_ = held[(cs_ or other)["pid"]]
                    k_out = 1.0 if other is not None or "placed" in cs_ else k_out
                    for _ in range(4):
                        v_ = _world_verts(R["body"], {H.hand.name} | {b.name for b in H.fingers})
                        deep = _inside_mug(v_, mug_["root"].matrix_world, mug_, -0.03, -0.01)
                        if deep <= 0:
                            break
                        out = wrist - mug_["centre"]
                        out.z = 0
                        out = out.normalized() if out.length > 1e-6 else -R["fwd"]
                        wrist = wrist + out * (deep + 0.005) * k_out
                        H.reset_arm()
                        miss = solve_arm(arm, H.upper, H.fore, H.hand, wrist, pole, hrot)
                        # moved across the table, the forearm stays on its top, not in it
                        dt_ = _table_depth(R["body"], _arm_groups(H), table_top, table_centre, table_r, (R["arm"], H))
                        if dt_ > table_c["penetration_tol"] / 2000:
                            wrist = wrist + UP * (dt_ + 0.0025)
                            H.reset_arm()
                            miss = solve_arm(arm, H.upper, H.fore, H.hand, wrist, pole, hrot)
                if face_c > 0.2 and R["head"] is not None:
                    # the palm comes to rest on the skin: no gap, no push into the face
                    for _ in range(3):
                        gap, d = _hand_face_gap(R["body"], R["head"], H)
                        if gap is None or abs(gap - face_c_gap) < 0.0015:
                            break
                        wrist = wrist + d * (gap - face_c_gap) * face_c
                        H.reset_arm()
                        miss = solve_arm(arm, H.upper, H.fore, H.hand, wrist, pole, hrot)
                    if gap is not None:
                        if -gap * 1000 > metrics["hand_face_mm"]:
                            metrics["hand_face_mm"], metrics["hand_face_frame"] = -gap * 1000, float(f)
                        if face_c > 0.9:
                            metrics["face_gap_mm"] = max(metrics["face_gap_mm"], max(0.0, gap) * 1000)
                metrics["wrist_reach_mm"] = max(metrics["wrist_reach_mm"], miss * 1000)
                bpy.context.view_layer.update()
                for b in H.bones:
                    b.keyframe_insert("rotation_quaternion" if b.rotation_mode == "QUATERNION" else "rotation_euler", frame=f)
                    b.keyframe_insert("location", frame=f)
                # the held prop follows the hand frame
                pid = getattr(H, "mug", None)
                if pid is not None:
                    mug = held[pid]
                    Hw = _hand_world(arm, H.hand)
                    M = Hw @ mug["offset"] if g > 0.5 else mug["rest"]
                    mug["root"].matrix_world = M
                    mug["root"].keyframe_insert("location", frame=f)
                    mug["root"].keyframe_insert("rotation_euler", frame=f)
                    bpy.context.view_layer.update()
                    if g > 0.99:
                        d = (Hw @ mug["grip_local_hand"] - mug["root"].matrix_world @ mug["grip_local_mug"]).length
                        metrics["contact_drift_mm"] = max(metrics["contact_drift_mm"], d * 1000)
                    cs = R["clip_sip"].get(side)
                    if ((sa == "sip_in" and sb == "sip") or (cs is not None and cs["ph"].mouth_in + 0.4 <= t <= cs["ph"].mouth_out)) \
                            and "rim_rel" in mug:
                        lip, face = lips(R)
                        rim = mug["root"].matrix_world @ mug["rim_rel"]
                        metrics["lip_gap_mm"] = max(metrics["lip_gap_mm"], (rim - lip).length * 1000)
            if R.get("cradle"):
                pr, off, H = R["cradle"]
                pr.matrix_world = _hand_world(arm, H.hand) @ off
                pr.keyframe_insert("location", frame=f)
                pr.keyframe_insert("rotation_euler", frame=f)
                bpy.context.view_layer.update()
            if R["eyes"]:
                # the eye layer (5:4:15i) sets the face's eyeLook controls, which turn the eyeballs by drivers
                bpy.context.view_layer.update()
                R["eye_layer"][f] = _eye_keys(R, t)
                if R["head_b"] is not None:  # the head's pitch below level with everything on it, and its aim's (5:4:15i)
                    R.setdefault("pitch", []).append((_head_pitch_down(R), R.get("pitch_aim", 0.0)))
            # eyes lead the hand: glance at the prop before the reach, watch it through the sip and set-down
            for ball, cornea, bb, cb in ([] if R["eyes"] else R["eye_base"]):
                ball.matrix_basis = bb
                if cornea is not None:
                    cornea.matrix_basis = cb
            bpy.context.view_layer.update()
            w_eye = 0.0
            target = None
            for s0, s1, pid in t_glance[cid]:
                if s0 - timing["glance_lead"] <= t <= s1 + 0.4:
                    u = min(ease((t - (s0 - timing["glance_lead"])) / 0.15), 1 - ease((t - s1) / 0.4))
                    if u > w_eye:
                        w_eye, target = u, held[pid]["root"].matrix_world.translation + UP * held[pid]["height"] * 0.8
            if gaze is not None:
                w_eye, target = 1.0, gaze
            if target is not None and w_eye > 1e-3 and not R["eyes"]:
                for ball, cornea, _, _ in R["eye_base"]:
                    centre = _centroid(ball)
                    look = (_centroid(cornea) - centre).normalized() if cornea is not None else R["fwd"]
                    qd = look.rotation_difference((target - centre).normalized())
                    ang = min(qd.angle, math.radians(C.EYE_MAX_DEG)) * w_eye
                    rm = Matrix.Translation(centre) @ Matrix.Rotation(ang, 4, qd.axis) @ Matrix.Translation(-centre)
                    for o in (ball, cornea):
                        if o is not None:
                            o.matrix_world = rm @ o.matrix_world
                bpy.context.view_layer.update()
            for ball, cornea, _, _ in ([] if R["eyes"] else R["eye_base"]):
                for o in (ball, cornea):
                    if o is not None:
                        o.keyframe_insert("rotation_euler", frame=f)
                        o.keyframe_insert("location", frame=f)
            keyed = [R["head_b"], R["neck_b"], R["spine_b"], R["spine_low"]]
            if R["clip"] is not None:
                keyed += [arm.pose.bones[n] for n in R["clip"].names()]
            if R["listen"]:
                keyed += [H.upper for H in R["hands"].values()]
            for pb in keyed:
                if pb is not None:
                    pb.keyframe_insert("rotation_quaternion" if pb.rotation_mode == "QUATERNION" else "rotation_euler", frame=f)
        _measure(rigs, held, table_top, table_centre, table_r, metrics, anchors0, f)
    secs = time.perf_counter() - t0
    faces, face_checks = {}, {}
    for cid, R in rigs.items():
        face = perf["characters"][cid].get("face")
        if not face and not R["eyes"]:
            continue
        rec: dict[int, dict[str, float]] = {}
        faces[cid] = _face_curves(cid, face, fps, n_frames, R.get("eye_layer"), rec, perf["characters"][cid].get("life"))
        face_checks[cid] = _face_measure(R, rec, n_frames)
    import json
    for cid, fc in face_checks.items():
        (out_blend.parent / f"face_{cid}.json").write_text(json.dumps(fc))
    # the clip's own skeleton is not kept in the baked scene: only the motion on our rig is (5:4:17e)
    for R in rigs.values():
        if R["clip"] is not None:
            R["clip"].remove()
    out_blend.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.wm.save_as_mainfile(filepath=str(out_blend), compress=True)
    out = {"frames": n_frames, "bake_seconds": round(secs, 1), **{k: round(v, 2) for k, v in metrics.items()}}
    for cid, R in rigs.items():
        if R.get("pitch"):
            out[f"head_pitch_down_max_deg_{cid}"] = round(max(p for p, _ in R["pitch"]), 2)
            out[f"head_pitch_aim_max_deg_{cid}"] = round(max(a for _, a in R["pitch"]), 2)
            if R["eyes"].get("head_pitch_max_deg", HEAD_PITCH_MAX_DEG) is not None:
                out[f"head_pitch_limit_deg_{cid}"] = R["eyes"].get("head_pitch_max_deg", HEAD_PITCH_MAX_DEG)
    for cid, (n_on, missing) in faces.items():
        out[f"face_controls_{cid}"] = n_on
        out[f"face_controls_missing_{cid}"] = len(missing)
    return out


def _wobble(t: float, f1: float, f2: float, phase: float) -> float:
    """A slow drift in [-1, 1] that never repeats within a shot: two incommensurate sines."""
    return 0.6 * math.sin(math.tau * f1 * t + phase) + 0.4 * math.sin(math.tau * f2 * t + 1.7 * phase + 0.9)


def _idle(R, t: float) -> None:
    """The idle layer (5:4:17f), so a held pose never freezes: breath in the chest (in quicker than out), a
    slow weight shift in the lower spine, and a small drift of the head, each on its own unrelated timing and
    phased per character. A listener breathes through its own layer (5:4:17d)."""
    arm, ph = R["arm"], R["seed"]
    right = R["rot"] @ Vector((1, 0, 0))
    fwd = R["fwd"]
    if R["spine_b"] is not None and not R["listen"]:
        a = math.tau * 0.23 * t + ph
        C._turn(arm, R["spine_b"], right, 0.6 * math.sin(a + 0.35 * math.sin(a)))
    if R["spine_low"] is not None:
        C._turn(arm, R["spine_low"], fwd, 0.8 * _wobble(t, 0.11, 0.047, ph))
        C._turn(arm, R["spine_low"], UP, 0.5 * _wobble(t, 0.07, 0.13, ph + 2.1))
    if R["head_b"] is not None:
        C._turn(arm, R["head_b"], right, 0.7 * _wobble(t, 0.17, 0.29, ph + 4.2))
        C._turn(arm, R["head_b"], UP, 0.9 * _wobble(t, 0.09, 0.21, ph + 1.3))


def _finger_drift(H, t: float, phase: float) -> dict[str, float]:
    """Finger micro-motion for a hand at rest: each finger curls a little on its own slow timing."""
    out = {}
    for b in H.fingers:
        chain = b.name.rstrip("0123456789_lr").rstrip("_")
        k = sum(map(ord, chain)) % 13
        out[b.name] = 0.05 * (0.5 + 0.5 * _wobble(t, 0.13 + 0.02 * k, 0.31 + 0.01 * k, phase + k))
    return out


def _norm(name: str) -> str:
    return name.replace("_", "").replace(".", "").lower()


# Lip-parting controls: on a rig whose rest is a closed mouth they open the lips (5:4:15j).
PARTING = ("mouthRollUpper", "mouthRollLower", "mouthShrugUpper", "mouthShrugLower", "mouthFunnel", "mouthLowerDownLeft",
           "mouthLowerDownRight", "mouthUpperUpLeft", "mouthUpperUpRight", "jawLeft", "jawRight")


def _seal(w: dict[str, float], c: float, face: dict) -> dict[str, float]:
    """The lip seal (5:4:15j) at closure `c` (1 where the speech model's own lips are together): the jaw closes
    by `seal_jaw` of its opening but keeps at least `seal_floor`, the lip-parting controls fade out,
    `mouthClose` is set to `seal_close` times the remaining `jawOpen` (1: ARKit's matched sealed-lips pair, raised
    to it and capped at it, since on ada_wrap13 `mouthClose` past the jaw parts the lips; bram_wrap7's lips meet
    with it at twice the jaw) and both `mouthPress` add `seal_press`,
    each by `c`. The floor keeps a small matched pair where the curves leave the jaw shut: a head whose lips rest
    apart (ada_wrap13, 0.64 mm) closes them only with the pair."""
    if c <= 0:
        return w
    w = dict(w)
    if "jawOpen" in w:
        j = w["jawOpen"] * (1 - face.get("seal_jaw", 0.4) * c)
        w["jawOpen"] = j + c * max(0.0, face.get("seal_floor", 0.0) - j)
    for k in PARTING:
        if k in w:
            w[k] *= 1 - c
    if "mouthClose" in w and "jawOpen" in w:
        w["mouthClose"] += c * (face.get("seal_close", 1.0) * w["jawOpen"] - w["mouthClose"])
    for k in ("mouthPressLeft", "mouthPressRight"):
        if k in w:
            w[k] += c * face.get("seal_press", 0.25)
    return w


def _face_frame(w: dict[str, float], c: float, face: dict, t: float, life: dict | None) -> dict[str, float]:
    """One frame of the face from the speech curves `w` (after `face.gain`) at seal closure `c`: the
    upper-face life (5:4:15l) is read off the raw curves, both go through the rig's gains (5:4:15k; on
    the curves faded out by the closure, so a sealed frame keys the raw curves), the curves are sealed (5:4:15j, after the gains so `mouthClose` meets the jaw the rig actually opens),
    the life laid over them, and between phrases her resting expression (`life.rest`)."""
    gains = face.get("gains") or {}
    lay, share = {}, 0.0
    if life:
        lay = LF.layer(t, w, life.get("stress", []), life.get("brow_raise", 0.0), life.get("brow_outer", 0.6),
                       tuple(life.get("smile_squint", (0.0, 0.0))), life.get("brow_vary", 0.0), life.get("brow_seed", 1))
        share = lay.get("browInnerUp", 0.0) / life["brow_raise"] if life.get("brow_raise") else 0.0
        lay = FC.apply_gains(lay, gains)
    g = FC.apply_gains(w, gains)
    if c > 0:  # where the model's lips are shut the gains fade out, so the seal closes the raw curves it was built on
        g = {k: v * (1 - c) + w[k] * c for k, v in g.items()}
    w = _seal(g, c, face)
    w = LF.combine(w, lay, share) if lay else w
    if life and life.get("rest") and life.get("rest_mix"):
        # her resting expression between phrases, in the rig's own values (a `face_views` view, not gained)
        rw = life["rest"] * LF.rest_weight(t, life.get("phrases", []), life.get("rest_fade_s", 0.2))
        rk = life.get("rest_keys") or []
        if rk:
            i = next((j for j, (tk, _) in enumerate(rk) if tk > t), len(rk))
            if i == 0 or i == len(rk):
                rw *= rk[min(i, len(rk) - 1)][1]
            else:
                (t0, v0), (t1, v1) = rk[i - 1], rk[i]
                rw *= v0 + (v1 - v0) * ease((t - t0) / max(t1 - t0, 1e-6))
        if rw > 0:
            w = LF.combine(w, {k: rw * v for k, v in life["rest_mix"].items()})
    return w


def _face_curves(cid: str, face: dict | None, fps: int, n_frames: int, layer: dict[int, dict[str, float]] | None = None,
                 record: dict[int, dict[str, float]] | None = None, life: dict | None = None) -> tuple[int, list[str]]:
    """Key the character's face controls from a curves file (the `studio speech` output, 5:4:15e) over the
    body bake (5:4:19): every shape key on the character's meshes whose name is a control of the file (ARKit
    camel case, any capitalisation or underscores) takes that control's weight, sampled linearly at each frame's
    moment from `start`, times `gain`, through the rig's `gains` (5:4:15k), then sealed where the file's
    `closure` says the source's lips are shut (5:4:15j), with the upper-face `life` over it (5:4:15l); an eye `layer` (frame -> control -> weight, 5:4:15i) is laid on top, each control taking the
    larger of the two. Returns how many controls found a shape key, and those that found none (a stills head
    has none; the animation heads carry all 52); `record` receives every frame's keyed values."""
    import json

    if face:
        d = json.loads(Path(face["path"]).read_text())
        cf, names, W = d["fps"], d["names"], d["weights"]
    else:
        face, cf, W = {}, fps, []
        names = sorted({n for v in (layer or {}).values() for n in v})
    closure = face.get("closure")
    if life and life.get("rest"):
        view = life.get("rest_view", "rest_smile")
        views = [json.loads(o["face_views"]) for o in bpy.data.objects
                 if o.type == "MESH" and o.get("dma_path") == f"characters.{cid}" and "face_views" in o]
        if not views or view not in views[0]:
            raise RuntimeError(f"{cid}: life.rest needs the rig's face view {view!r} (face_views, 5:4:15g)")
        life = {**life, "rest_mix": views[0][view]}
        print(f"perform: {cid} rests at {life['rest']} of {view} {views[0][view]} between the phrases {life.get('phrases')}")
    want = {_norm(n): n for n in names}
    targets: dict[str, list] = {}
    for o in bpy.data.objects:
        if o.type != "MESH" or o.get("dma_path") != f"characters.{cid}" or not o.data.shape_keys:
            continue
        for kb in o.data.shape_keys.key_blocks[1:]:
            n = want.get(_norm(kb.name))
            if n is not None:
                targets.setdefault(n, []).append(kb)
    for f in range(1, n_frames + 1):
        x = ((f - 1) / fps - face.get("start", 0.0)) * cf
        i = math.floor(x)
        u = x - i
        if not W or x < 0 or x > len(W) - 1:
            w = {n: 0.0 for n in names}  # before the line starts and after it ends, the face rests at neutral,
            c = (closure[0] if x < 0 else closure[-1]) if closure and W else 0.0  # sealed as the line's ends are
        else:
            j = min(i + 1, len(W) - 1)
            w = {n: max(0.0, (W[i][n] * (1 - u) + W[j][n] * u) * face.get("gain", 1.0)) for n in names}
            c = closure[i] * (1 - u) + closure[j] * u if closure else 0.0
        w = _face_frame(w, c, face, (f - 1) / fps, life)
        lay = (layer or {}).get(f, {})
        for n, v in lay.items():
            if n in w:
                w[n] = max(w[n], v)
        if record is not None:
            record[f] = w
        for n, kbs in targets.items():
            v = w[n]
            for kb in kbs:
                kb.slider_max = max(kb.slider_max, v)  # tongue weights can pass 1 (5:4:15e)
                kb.value = v
                kb.keyframe_insert("value", frame=f)
    missing = [n for n in names if n not in targets]
    src = Path(face["path"]).name if face.get("path") else "the eye layer"
    print(f"perform: {cid} face curves {src}: {len(targets)} of {len(names)} controls drive shape keys")
    return len(targets), missing


# ------------------------------------------------------------------ the eye layer (5:4:15i)


def _shape_head(cid: str):
    """The character's mesh that carries the eye controls (an animation head, 5:4:15g), or None."""
    for o in bpy.data.objects:
        if o.type == "MESH" and o.get("dma_path") == f"characters.{cid}" and o.data.shape_keys and "eyeLookInLeft" in o.data.shape_keys.key_blocks:
            return o
    return None


def _eye_dir(ball, cornea) -> tuple[Vector, Vector]:
    """An eye's centre and look direction (world), as evaluated (drivers included)."""
    dg = bpy.context.evaluated_depsgraph_get()
    b, c = ball.evaluated_get(dg), cornea.evaluated_get(dg)
    cb = b.matrix_world @ (sum((Vector(v) for v in b.bound_box), Vector()) / 8)
    cc = c.matrix_world @ (sum((Vector(v) for v in c.bound_box), Vector()) / 8)
    return cb, (cc - cb).normalized()


def _yaw_pitch(d: Vector, E: dict) -> tuple[float, float]:
    """A world direction as (yaw deg toward the character's right, pitch deg up) against the eye's rest look,
    in the frame of the head the eye sits in."""
    P = E["ball"].parent.matrix_world.to_3x3().normalized()
    fwd, right, up = (P @ E[k] for k in ("fwd", "right", "up"))
    yaw = math.degrees(math.atan2(d.dot(right), d.dot(fwd)))
    pitch = math.degrees(math.asin(max(-1.0, min(1.0, d.dot(up))))) - E["pitch0"]
    return yaw, pitch


def _eye_setup(R, recipe, perf: dict, n_frames: int, fps: int) -> None:
    """Measure how far each eyeLook control turns its eye (the rig's drivers, 5:4:15g), and lay out the
    layer's timing: blinks, darts and the speech nod (5:4:15i)."""
    import json

    cid, cfg = R["cid"], R["eyes"]
    head = _shape_head(cid)
    if head is None:
        raise RuntimeError(f"{cid}: the eye layer needs eyeLook controls on the head (an animation head, 5:4:15g)")
    kbs = head.data.shape_keys.key_blocks
    look = [k for k in kbs if k.name.startswith("eyeLook")]
    for k in look:
        k.value = 0.0
    bpy.context.view_layer.update()
    R["eye_rig"] = []
    for ball, cornea, _, _ in R["eye_base"]:
        side = "Left" if "_L_" in ball.name else "Right"
        c0, d0 = _eye_dir(ball, cornea)
        P = ball.parent.matrix_world.to_3x3().normalized()
        dl = P.inverted() @ d0
        up = P.inverted() @ (R["rot"] @ Vector((0, 0, 1)))  # the character's up, in the head's frame at the cast pose
        up.normalize()
        fwd = (dl - up * dl.dot(up)).normalized()
        E = dict(ball=ball, cornea=cornea, side=side, fwd=fwd, up=up, right=fwd.cross(up).normalized(),
                 pitch0=math.degrees(math.asin(max(-1.0, min(1.0, dl.dot(up))))), unit={})
        for dname in ("In", "Out", "Up", "Down"):
            k = kbs[f"eyeLook{dname}{side}"]
            k.value = 1.0
            bpy.context.view_layer.update()
            E["unit"][dname] = _yaw_pitch(_eye_dir(ball, cornea)[1], E)
            k.value = 0.0
        bpy.context.view_layer.update()
        R["eye_rig"].append(E)
        print(f"perform: {cid} {side} eye per unit (yaw, pitch deg): " + ", ".join(f"{k} ({y:+.1f}, {p:+.1f})" for k, (y, p) in E["unit"].items()))
    dur = n_frames / fps
    R["blinks"] = EY.blink_times(dur, cfg["per_minute"], cfg["phrase_blinks"], cfg["seed"])
    R["darts"] = EY.darts(dur, cfg["darts_per_s"], cfg["dart_deg"], cfg["seed"])
    R["eye_layer"] = {}
    tgt = cfg.get("look")
    if tgt == "camera":
        cam = perf.get("cameras", {}).get(perf["playblast"]["camera"]) or recipe.cameras[perf["playblast"]["camera"]].model_dump()
        R["look_at"] = lambda: Vector(cam["position"])
    elif tgt:
        _, _, _, eyes_o, _ = _char_parts(tgt)
        fixed = sum((_centroid(b) for b, _ in eyes_o), Vector()) / len(eyes_o)
        if tgt in perf["characters"]:
            # a partner in the shot is followed where its head is this frame (a clip moves it, 5:4:17l)
            R["look_at"] = lambda: sum((_centroid(b) for b, _ in eyes_o), Vector()) / len(eyes_o)
        else:
            R["look_at"] = lambda: fixed  # a character not in the shot sits as cast
    else:
        R["look_at"] = None
    R["look_offset"] = Vector(cfg.get("look_offset", (0, 0, 0)))
    me = sum((_eye_dir(E["ball"], E["cornea"])[0] for E in R["eye_rig"]), Vector()) / len(R["eye_rig"])
    if R["look_at"] is not None and cfg.get("cheat"):
        # the eyeline cheat: the target turned `cheat` of the way toward the lens, as seen from her eyes, at
        # the target's own distance (5:4:15i); from where her eyes are each frame, so it holds on a moving head
        cam = perf.get("cameras", {}).get(perf["playblast"]["camera"]) or recipe.cameras[perf["playblast"]["camera"]].model_dump()
        lens, base, off = Vector(cam["position"]), R["look_at"], R["look_offset"]
        q = (base() + off - me).normalized().rotation_difference((lens - me).normalized())
        print(f"perform: {cid} eyeline cheated {math.degrees(q.angle) * cfg['cheat']:.1f} of the {math.degrees(q.angle):.1f} degrees "
              f"between the target and the lens")

        def cheated(R=R, base=base, off=off, lens=lens, share=cfg["cheat"]):
            here = sum((_eye_dir(E["ball"], E["cornea"])[0] for E in R["eye_rig"]), Vector()) / len(R["eye_rig"])
            return _cheat_point(here, base() + off, lens, share)

        R["look_at"], R["look_offset"] = cheated, Vector()
    if cfg.get("dart_pattern") == "triangle":
        if tgt in (None, "camera"):
            raise RuntimeError(f"{cid}: triangle darts need a character to look at")
        # the listener's eyes and mouth as seen from hers, about the listener's eye midpoint, scaled (5:4:15i)
        ls = [_centroid(b) for b, _ in eyes_o]
        mouth = fixed - UP * perf["characters"].get(tgt, {}).get("mouth_below_eyes", 0.07)
        E = R["eye_rig"][0]
        y0, p0 = _yaw_pitch((fixed - me).normalized(), E)
        k = cfg.get("triangle_scale", 1.0)
        pts = []
        for pnt in (*ls[:2], mouth):
            y, p = _yaw_pitch((pnt - me).normalized(), E)
            pts.append((k * (y - y0), k * (p - p0)))
        R["darts"] = EY.triangle_darts(dur, pts, tuple(cfg.get("triangle_hold", (0.35, 0.9))), seed=cfg["seed"])
        print(f"perform: {cid} triangle darts over " + ", ".join(f"({y:+.1f}, {p:+.1f})" for y, p in pts) + " deg")
    nod = [0.0] * (n_frames + 1)
    face = perf["characters"][cid].get("face")
    if cfg.get("speech_nod_deg") and face:
        d = json.loads(Path(face["path"]).read_text())
        jaw = []
        for f in range(1, n_frames + 1):
            x = ((f - 1) / fps - face.get("start", 0.0)) * d["fps"]
            i = int(round(x))
            jaw.append(d["weights"][i]["jawOpen"] if 0 <= i < len(d["weights"]) else 0.0)
        nod = [0.0] + EY.phrase_envelope(jaw, fps)
    R["nod"] = nod
    print(f"perform: {cid} eye layer: blinks at {', '.join(f'{t:.2f}' for t in R['blinks'])} s; {len(R['darts']) - 1} darts")


def _eye_head(R, t: float, f: int) -> None:
    """The head's share of the eye layer (5:4:15i): `head_follow` of the turn from where the eyes look at rest
    to the gaze target (at most 15 degrees) and of each glance, and a dip with the line's phrase-level
    loudness."""
    cfg, arm, hb = R["eyes"], R["arm"], R["head_b"]
    if hb is None:
        return
    right = R["rot"] @ Vector((1, 0, 0))
    gy, gp = EY.glance(t, cfg.get("glances", []))
    hf = cfg.get("head_follow", 0.0)
    if hf and R["look_at"] is not None:
        bpy.context.view_layer.update()
        eyes = [_eye_dir(E["ball"], E["cornea"]) for E in R["eye_rig"]]  # the eyeLook keys are at rest while the body bakes
        centre = sum((c for c, _ in eyes), Vector()) / len(eyes)
        look = sum((d for _, d in eyes), Vector()).normalized()
        turn = look.rotation_difference((R["look_at"]() + R["look_offset"] - centre).normalized())
        ang = min(math.degrees(turn.angle) * hf, 15.0)
        if ang > 0.05:
            C._turn(arm, hb, turn.axis, ang)
    if hf and (gy or gp):
        C._turn(arm, hb, UP, -gy * hf)
        C._turn(arm, hb, right, gp * hf)
    # the aim (cast, clip and follow) faces at most head_pitch_max_deg down; the nods and beats ride on it
    R["pitch_aim"] = _head_pitch_down(R) - _limit_head_pitch(R, cfg.get("head_pitch_max_deg", HEAD_PITCH_MAX_DEG))
    if cfg.get("speech_nod_deg"):
        C._turn(arm, hb, right, -cfg["speech_nod_deg"] * R["nod"][f])
    life = R.get("life")
    if life and life.get("beat_deg"):  # a quick dip on each stressed syllable (5:4:15l)
        C._turn(arm, hb, right, -life["beat_deg"] * LF.pulse(t, life.get("stress", []), lead_s=0.1, hold_s=0.04, fall_s=0.3))
    if life and (life.get("head_moves") or life.get("phrase_nod_deg") or life.get("phrase_tilt_deg")):
        # authored turns and the phrase-end nods and tilts (5:4:15l)
        hy, hp, hr = LF.head_gesture(t, life.get("head_moves", []), life.get("phrases", []),
                                     life.get("phrase_nod_deg", 0.0), life.get("phrase_tilt_deg", 0.0))
        if hy:
            C._turn(arm, hb, UP, -hy)
        if hp:
            C._turn(arm, hb, right, hp)
        if hr:
            C._turn(arm, hb, UP.cross(right).normalized(), hr)


def _eye_keys(R, t: float) -> dict[str, float]:
    """This frame's eye controls (5:4:15i): each eye turned onto the gaze target (with the eyeline offset),
    plus the glance and the current dart, through its eyeLook controls; and the blink on both lids."""
    cfg = R["eyes"]
    out: dict[str, float] = {}
    # the upper lids rest `lid_rest` of the way closed, over the top of the iris, between blinks
    b = max(EY.blink_value(t, R["blinks"], cfg["blink_s"]), cfg.get("lid_rest", 0.0))
    out["eyeBlinkLeft"] = out["eyeBlinkRight"] = b
    gy, gp = EY.glance(t, cfg.get("glances", []))
    dy, dp = EY.dart_offset(t, R["darts"])
    for E in R["eye_rig"]:
        centre, _ = _eye_dir(E["ball"], E["cornea"])
        if R["look_at"] is not None:
            yaw, pitch = _yaw_pitch((R["look_at"]() + R["look_offset"] - centre).normalized(), E)
        else:
            yaw = pitch = 0.0
        yaw, pitch = yaw + gy + dy, pitch + gp + dp
        for name in ("In", "Out", "Up", "Down"):
            out[f"eyeLook{name}{E['side']}"] = 0.0
        for val, pair, axis in ((yaw, ("In", "Out"), 0), (pitch, ("Up", "Down"), 1)):
            for name in pair:
                unit = E["unit"][name][axis]
                if abs(unit) > 1e-3 and val * unit > 0:
                    out[f"eyeLook{name}{E['side']}"] = min(1.0, val / unit)
    return out


# ------------------------------------------------------------------ face checks on the character's own mesh (5:4:18c)


def _driven_keys(me) -> list:
    """The shape keys the rig drives from one control by a scripted expression (ada_wrap10's eased
    `<name>_ease`, 5:4:15m), as (key, control, response function): the expression of the control's value,
    through the driver curve's own mapping when it has one."""
    out = []
    ad = me.shape_keys.animation_data
    for fc in (ad.drivers if ad else []):
        d = fc.driver
        if not (fc.data_path.startswith('key_blocks["') and fc.data_path.endswith('"].value')) or d.type != "SCRIPTED":
            continue
        tg = [(v.name, v.targets[0].data_path) for v in d.variables]
        if len(tg) != 1 or not tg[0][1].startswith('key_blocks["'):
            continue
        name, path = tg[0]
        code = compile(d.expression, "<driver>", "eval")

        def fn(x, code=code, name=name, fc=fc):
            y = float(eval(code, {"__builtins__": {}}, {name: x}))  # a rig's own one-line driver expression
            return fc.evaluate(y) if len(fc.keyframe_points) else y

        out.append((fc.data_path[len('key_blocks["'):-len('"].value')], path[len('key_blocks["'):-len('"].value')], fn))
    return out


def _keeps_cast_hands(R) -> bool:
    """A character with no actions and no clip keeps the cast's hands (a listener, or one idling while nobody
    moves): its arms are not put on the table, which a seated character may not reach from the chair."""
    return not R["acts"] and R.get("clip") is None


def _arm_check_key(R) -> str:
    """Hands kept from the cast are the cast's own (`cast_arm_body_mm`); arms this bake drives count against it."""
    return "cast_arm_body_mm" if R.get("cast_hands", _keeps_cast_hands(R)) else "arm_body_mm"


HEAD_PITCH_MAX_DEG = 8.0  # the default limit on a head's downward pitch from its rig's bind (5:4:15i)


def _head_pitch_down(R) -> float:
    """How far (degrees) the head faces below level: the character's forward carried by the head bone's turn
    from its bind (the rig's upright rest) to its pose now; positive is down (5:4:15i)."""
    arm, hb = R["arm"], R["head_b"]
    W = arm.matrix_world.to_3x3().normalized()
    D = (W @ hb.matrix.to_3x3()).normalized() @ (W @ hb.bone.matrix_local.to_3x3()).normalized().inverted()
    f = (D @ R.get("fwd", R["rot"] @ Vector((0, 1, 0)))).normalized()
    return -math.degrees(math.asin(max(-1.0, min(1.0, f.z))))


def _limit_head_pitch(R, max_deg: float | None) -> float:
    """Tip the head back up so it faces at most `max_deg` below level (5:4:15i): a downward look past that is
    left to the eyes, which are aimed after the head. Returns the degrees taken off."""
    if R.get("head_b") is None or max_deg is None:
        return 0.0
    arm, hb, taken = R["arm"], R["head_b"], 0.0
    for _ in range(3):  # a turn about the facing's own horizontal axis; repeated as the yaw shifts it
        bpy.context.view_layer.update()
        over = _head_pitch_down(R) - max_deg
        if over <= 0.01:
            break
        W = arm.matrix_world.to_3x3().normalized()
        D = (W @ hb.matrix.to_3x3()).normalized() @ (W @ hb.bone.matrix_local.to_3x3()).normalized().inverted()
        f = D @ R.get("fwd", R["rot"] @ Vector((0, 1, 0)))
        f.z = 0
        C._turn(arm, hb, f.normalized().cross(UP), over)
        taken += over
    return taken


def _cheat_point(eye: Vector, target: Vector, lens: Vector, share: float) -> Vector:
    """The cheated gaze point (5:4:15i): the target turned `share` of the way toward the lens about the eyes, at
    the target's own distance."""
    aim = target - eye
    q = aim.normalized().rotation_difference((lens - eye).normalized())
    return eye + (Quaternion(q.axis, q.angle * share) @ aim)


def _face_measure(R, rec: dict[int, dict[str, float]], n_frames: int) -> dict[str, Any]:
    """Per frame, from the keyed controls posed on the head's own shape keys (its cage, before subdivision) with
    the keys its drivers set from them:
    the lip gap across the middle of the mouth in mm (the larger over six strips across the middle 0.7 of
    the mouth's half-width of the smallest distance from an upper-lip vertex to the lower lip's surface; upper
    and lower told apart by `jawOpen`'s pull), and both blink controls. Empty for a head without lips known
    by vertex group (`wrap_lips`)."""
    from mathutils.bvhtree import BVHTree

    head = _shape_head(R["cid"])
    out: dict[str, Any] = {"blink": [max(rec[f].get("eyeBlinkLeft", 0.0), rec[f].get("eyeBlinkRight", 0.0)) for f in range(1, n_frames + 1)]}
    if head is None or "wrap_lips" not in head.vertex_groups or "jawOpen" not in head.data.shape_keys.key_blocks:
        return out
    me = head.data
    kbs = me.shape_keys.key_blocks
    n = len(me.vertices)

    def co(kb):
        a = np.empty(n * 3)
        kb.data.foreach_get("co", a)
        return a.reshape(-1, 3)

    basis = co(kbs[0])
    D = {kb.name: co(kb) - basis for kb in kbs[1:] if kb.relative_key == kbs[0]}
    driven = _driven_keys(me)
    gi = head.vertex_groups["wrap_lips"].index
    lips = np.array([v.index for v in me.vertices if any(e.group == gi and e.weight > 0.5 for e in v.groups)])
    drop = -D["jawOpen"][lips, 2]
    upper = lips[drop < 0.5 * np.percentile(drop, 95)]
    lower = np.zeros(n, bool)
    lower[lips] = True
    lower[upper] = False
    lo_polys = [tuple(p.vertices) for p in me.polygons if all(lower[i] for i in p.vertices)]
    xc = 0.5 * (basis[lips, 0].min() + basis[lips, 0].max())
    hw = 0.5 * (basis[lips, 0].max() - basis[lips, 0].min())
    edges = np.linspace(xc - 0.35 * hw, xc + 0.35 * hw, 7)
    strips = [upper[(basis[upper, 0] >= a) & (basis[upper, 0] < b)] for a, b in zip(edges[:-1], edges[1:])]
    scale = head.matrix_world.to_scale()[0]
    gaps = []
    for f in range(1, n_frames + 1):
        P = basis.copy()
        for k, v in rec[f].items():
            if v and k in D:
                P += v * D[k]
        for dk, ctrl, fn in driven:  # the rig's eased keys follow their control (5:4:15m), as on the render
            v = fn(rec[f].get(ctrl, 0.0))
            if v and dk in D:
                P += v * D[dk]
        bvh = BVHTree.FromPolygons([tuple(p) for p in P], lo_polys, all_triangles=False)
        g = max(min(bvh.find_nearest(tuple(P[i]))[3] for i in s) for s in strips if len(s))
        gaps.append(round(g * scale * 1000, 3))
    out["lip_gap_mm"] = gaps
    out["rest_gap_mm"] = round(float(max(min(BVHTree.FromPolygons([tuple(p) for p in basis], lo_polys, all_triangles=False).find_nearest(tuple(basis[i]))[3]
                                             for i in s) for s in strips if len(s))) * scale * 1000, 3)
    return out


def _eye_mid(R) -> Vector:
    cs = [_centroid(b) for b, _, _, _ in R["eye_base"]]
    return sum(cs, Vector()) / len(cs)


def _face_partner(R, rigs: dict, pc: dict) -> None:
    """A seated clip-driven character keeps chest and head toward the one across the table (5:4:17l): the
    clip's own turn survives up to `clip_chest_yaw_deg` and `clip_head_yaw_deg` either side of that line and is
    cut back beyond it, so a source that turned to the camera does not break the eyeline."""
    others = [o for o in rigs if o != R["cid"]]
    if not others or R["hands"]["left"].upper is None or R["hands"]["right"].upper is None:
        return
    target = _eye_mid(rigs[others[0]])
    arm = R["arm"]

    def signed(a: Vector, b: Vector) -> float:
        return math.atan2(a.x * b.y - a.y * b.x, a.x * b.x + a.y * b.y)

    def correct(across: Vector, origin: Vector, lim_deg: float, bones) -> None:
        f = across.cross(UP)
        f.z = 0
        if f.dot(R["fwd"]) < 0:
            f = -f
        to = target - origin
        to.z = 0
        a = signed(f, to)
        lim = math.radians(lim_deg)
        fix = math.degrees(a - max(-lim, min(lim, a)))
        if abs(fix) > 0.01:
            for pb, share in bones:
                if pb is not None:
                    C._turn(arm, pb, UP, fix * share)

    bpy.context.view_layer.update()
    ul, ur = (C._world(arm, R["hands"][s].upper.head) for s in ("left", "right"))
    correct(ul - ur, (ul + ur) / 2, pc.get("clip_chest_yaw_deg", 15.0), ((R["spine_low"], 0.4), (R["spine_b"], 0.6)))
    if R["eye_base"]:
        bpy.context.view_layer.update()
        cs = [_centroid(b) for b, _, _, _ in R["eye_base"]]
        if len(cs) == 2:
            correct(cs[0] - cs[1], (cs[0] + cs[1]) / 2, pc.get("clip_head_yaw_deg", 25.0), ((R["neck_b"], 0.4), (R["head_b"], 0.6)))


def _listen(R, rigs: dict, held: dict, t: float) -> Vector:
    """The listener layer (5:4:17d) for one frame: breath in the chest (the upper arms held still against it, so
    hands resting on a mug stay put), nods at the given moments, and the head turning part of the way toward
    the gaze target. Returns the gaze target: the speaker's mug from just after he reaches for it until it is
    on its way down, otherwise the speaker's eyes."""
    L = R["listen"]
    arm = R["arm"]
    right = R["rot"] @ Vector((1, 0, 0))
    for H in R["hands"].values():
        if H.upper is not None:
            H.upper.matrix_basis = H.base[H.upper.name]
    breath = L["breath_deg"] * math.sin(math.tau * L["breath_hz"] * t)
    if R["spine_b"] is not None:
        C._turn(arm, R["spine_b"], right, breath)
        for H in R["hands"].values():
            if H.upper is not None:
                C._turn(arm, H.upper, right, -breath)
    nod = 0.0
    for tn in L["nods"]:
        x = (t - tn) / (0.25 if t < tn else 0.5)  # down quicker than back up
        if abs(x) < 1:
            nod -= L["nod_deg"] * (1 + math.cos(math.pi * x)) / 2
    S = rigs[L["watch"]]
    eyes_s = _eye_mid(S)
    w, mug = 0.0, None
    acts = S["acts"]
    for a in acts:
        if a["action"] != "pick_up":
            continue
        downs = [b for b in acts if b["action"] == "put_down" and b["prop"] == a["prop"] and b["start"] >= a["end"] - 1e-6]
        t0 = a["start"] + 0.25
        t1 = downs[0]["start"] + (downs[0]["end"] - downs[0]["start"]) * 0.5 if downs else a["end"] + 0.5
        u = min(ease((t - t0) / 0.15), 1 - ease((t - t1) / 0.2))
        if u > w:
            w, mug = u, held[a["prop"]]
    target = eyes_s
    if mug is not None and w > 0:
        top = mug["root"].matrix_world @ (mug["rest"].inverted() @ (mug["centre"] + UP * mug["height"] * 0.7))
        target = eyes_s.lerp(top, w)
    bpy.context.view_layer.update()
    me = _eye_mid(R)
    turn = (eyes_s - me).normalized().rotation_difference((target - me).normalized())
    ang = min(math.degrees(turn.angle) * L["head_follow"], 12.0)
    if R["head_b"] is not None:
        if ang > 0.05:
            C._turn(arm, R["head_b"], turn.axis, ang)
        _limit_head_pitch(R, (R["eyes"] or {}).get("head_pitch_max_deg", HEAD_PITCH_MAX_DEG))
        if nod:
            C._turn(arm, R["head_b"], right, nod)
    return target


def _grip(H, mug: dict, pid: str, margin: float) -> None:
    """Solve the hand around the mug at rest on the table: open hand against it with its skin `margin`
    outside the mug's body, then fingers curled as far as they stay outside; sets the hand's grip, approach
    and lift frames and the mug's offset from the hand (5:4:17a)."""
    x = H.ctx
    R, side, lateral, inward, palm = x["R"], x["side"], x["lateral"], x["inward"], x["palm"]
    arm, fwd = R["arm"], R["fwd"]
    mug_c, table_c = R["contacts"]["mug"], R["contacts"]["table"]
    tol = table_c["penetration_tol"] / 1000
    c = mug["centre"]
    G = mug_c["grasp"][x["grasp"]]
    palm_c = c + lateral * (mug["radius"] + G["gap"]) * G.get("side", 1.0) - fwd * mug["radius"] * G["back"] + UP * mug["height"] * G["up"]
    # the palm faces the mug's axis and the fingers run round its surface toward the far side, tipped `inward`
    # into it and `down`
    n = Vector((c.x - palm_c.x, c.y - palm_c.y, 0)).normalized()
    tng = UP.cross(n)
    if tng.dot(fwd + inward) < 0:
        tng = -tng
    hd = (tng + n * G["inward"] - UP * G["down"]).normalized()
    wrist = palm_c - hd * G["palm"] * R["height"]
    groups = _arm_groups(H) - {H.fore.name}
    for _ in range(12):  # the open hand sits against the mug, its skin outside the mug's body
        H.reset()
        solve_arm(arm, H.upper, H.fore, H.hand, wrist, H.pole, None)
        C._aim(arm, H.hand, hd)
        C._roll_toward(arm, H.hand, palm, n)
        H.set_fingers(0.0)
        bpy.context.view_layer.update()
        v = _world_verts(R["body"], groups)
        depth = _inside_mug(v, mug["rest"], mug, 0.0, -margin)
        if depth <= tol / 2:
            break
        out = Vector((v[:, 0].mean() - c.x, v[:, 1].mean() - c.y, 0)).normalized()
        wrist = wrist + out * (depth + 0.002)
        palm_c = palm_c + out * (depth + 0.002)
    Hw = _hand_world(arm, H.hand)
    H.frames["grip"] = (wrist, _rot(Hw))
    H.grip_rel = _rot(arm.matrix_world @ H.fore.matrix).inverted() @ _rot(Hw)
    # the hand comes in to the grip at the mug's height, from its own side and from the body (the way a reach
    # arrives), never through the mug and never from above it
    away = Vector((palm_c.x - c.x, palm_c.y - c.y, 0)).normalized()
    back = Vector((fwd.x, fwd.y, 0)).normalized()
    H.frames["pre"] = (wrist + (away * 0.6 - back * 0.8).normalized() * mug_c["sip"]["approach"], _rot(Hw))
    # closed fingers, curled from straight and kept as local bases so they blend anywhere; only as far
    # as the skin stays outside the mug's body (the curl aims at its axis)
    H.closed = {b.name: Matrix.Identity(4) for b in H.fingers}
    H.set_fingers(0.0)
    bpy.context.view_layer.update()
    C._curl_fingers(arm, side, c + UP * mug["height"] * 0.5)
    C._curl_mitten(arm, H.hand, palm, c + UP * mug["height"] * 0.4)
    H.closed = {b.name: b.matrix_basis.copy() for b in H.fingers}
    # wrap: each joint, knuckle first, curls in tenths until its skin would enter the mug
    full = H.closed
    H.set_fingers(0.0)
    curls = []
    for b in H.fingers:
        qa, qb = H.open[b.name].to_quaternion(), full[b.name].to_quaternion()
        best = 0.0
        for k in range(1, 11):
            m = qa.slerp(qb, k / 10).to_matrix().to_4x4()
            m.translation = H.open[b.name].translation
            b.matrix_basis = m
            bpy.context.view_layer.update()
            if _inside_mug(_world_verts(R["body"], groups), mug["rest"], mug, 0.0, -margin) > tol:
                break
            best = k / 10
        m = qa.slerp(qb, best).to_matrix().to_4x4()
        m.translation = H.open[b.name].translation
        b.matrix_basis = m
        curls.append(best)
    bpy.context.view_layer.update()
    H.closed = {b.name: b.matrix_basis.copy() for b in H.fingers}
    print(f"perform: {x['cid']} {side} hand wraps {pid}: joint curls {curls}, skin {margin * 1000:.1f} mm clear at the grip")
    mug["offset"] = Hw.inverted() @ mug["rest"]
    mug["grip_local_hand"] = Hw.inverted() @ palm_c
    mug["grip_local_mug"] = mug["rest"].inverted() @ palm_c
    lift = wrist + UP * mug_c["sip"]["lift_up"] - fwd * mug_c["sip"]["lift_back"]
    H.frames["lift"] = (lift, _rot(Hw))
    H.mug = pid
    H.reset()


# ------------------------------------------------------------------ measured checks (5:4:18a)


def _arm_groups(H) -> set[str]:
    return {b.name for b in (H.fore, H.hand) if b is not None} | {b.name for b in H.fingers}


def _arm_near(v: np.ndarray, arm, H, r: float = 0.07) -> np.ndarray:
    """Which of these points lie within `r` of the forearm and hand bones: skin weighted to the arm but hanging
    far from it (a coat's side or hem) is not the arm, and no wrist or elbow move can lift it (5:4:17l)."""
    a = C._world(arm, H.fore.head)
    b = C._world(arm, H.hand.head)
    c = b + (b - a).normalized() * 0.22
    keep = np.zeros(len(v), bool)
    for p, q in ((a, b), (b, c)):
        p, q = np.array(p), np.array(q)
        d = q - p
        u = np.clip(((v - p) @ d) / max(float(d @ d), 1e-9), 0.0, 1.0)
        keep |= np.linalg.norm(v - (p + u[:, None] * d), axis=1) < r
    return keep


def _table_depth(body, groups: set[str], top: float, centre: Vector, radius: float, near=None) -> float:
    """How far (m) the lowest of these bones' skin over the table disc lies below its top (only skin near the arm's
    bones when `near` = (armature, hand) is given)."""
    v = _world_verts(body, groups)
    if near is not None and near[1].fore is not None and near[1].hand is not None:
        v = v[_arm_near(v, *near)]
    over = (np.hypot(v[:, 0] - centre.x, v[:, 1] - centre.y) < radius - 0.005) & (v[:, 2] > top - 0.1)
    return float((top - v[over, 2]).max()) if over.any() else 0.0


def _head_verts(R) -> np.ndarray:
    if R["head"] is None:
        return np.zeros((0, 3))
    if "head_local" not in R:
        me = R["head"].data
        co = np.empty(len(me.vertices) * 3)
        me.vertices.foreach_get("co", co)
        R["head_local"] = co.reshape(-1, 3)
    bpy.context.view_layer.update()
    M = np.array(R["head"].matrix_world)
    return R["head_local"] @ M[:3, :3].T + M[:3, 3]


def _inside_mug(v: np.ndarray, M: Matrix, mug: dict, top_margin: float, wall: float) -> float:
    """Deepest (m) any of these points sits inside the mug's body when the mug's root is at M."""
    if len(v) == 0:
        return 0.0
    Mi = np.array(M.inverted())
    base = np.array(mug["rest"].inverted() @ mug["centre"])
    lv = v @ Mi[:3, :3].T + Mi[:3, 3]
    rr = np.hypot(lv[:, 0] - base[0], lv[:, 1] - base[1])
    inside = (lv[:, 2] > base[2]) & (lv[:, 2] < base[2] + mug["height"] - top_margin) & (rr < mug["radius"] - wall)
    return float((mug["radius"] - wall - rr[inside]).max()) if inside.any() else 0.0


_MASKS: dict[tuple, np.ndarray] = {}


def _palm_offset(arm, H) -> Vector:
    """The palm's middle (between the wrist and the middle knuckle) in the hand's world-turned frame."""
    hw = _hand_world(arm, H.hand)
    mid = next((b for b in H.fingers if "middle" in b.name.lower() and b.parent == H.hand), None)
    knuckle = C._world(arm, mid.head) if mid is not None else C._world(arm, H.hand.tail)
    return _rot(hw).transposed() @ ((hw.translation + knuckle) / 2 - hw.translation)


def _hand_face_gap(body, head, H) -> tuple[float | None, Vector]:
    """The hand's nearest approach to the face (m, negative inside it) and the way to move the hand to close
    it: toward the face when apart, out of it when in."""
    from mathutils.bvhtree import BVHTree
    bpy.context.view_layer.update()
    dg = bpy.context.evaluated_depsgraph_get()
    bvh = BVHTree.FromObject(head, dg)
    Mh = head.matrix_world
    Mi = Mh.inverted()
    v = _world_verts(body, {H.hand.name} | {b.name for b in H.fingers})
    best = None
    for p in v[::2]:
        p = Vector(p)
        loc, nrm, _, _ = bvh.find_nearest(Mi @ p)
        if loc is None:
            continue
        q = Mh @ loc
        d = (q - p).length
        if d < 0.015 and (p - q).dot(Mh.to_3x3() @ nrm) < 0:
            d = -d  # inside the head: behind the skin it is nearest
        if best is None or d < best[0]:
            best = (d, q, p)
    if best is None:
        return None, Vector()
    d, q, p = best
    way = (q - p).normalized() if abs(d) > 1e-6 else Vector((0, 0, 1))
    return d, (way if d >= 0 else -way)


def _world_verts(o, groups: set[str] | None = None) -> np.ndarray:
    dg = bpy.context.evaluated_depsgraph_get()
    ev = o.evaluated_get(dg)
    me = ev.to_mesh()
    n = len(me.vertices)
    co = np.empty(n * 3)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    if groups is not None:
        ck = (o.name, tuple(sorted(groups)))
        if ck not in _MASKS:
            idx = {o.vertex_groups[g].index for g in groups if g in o.vertex_groups}
            keep = np.zeros(n, bool)
            for v in o.data.vertices:
                if any(ge.group in idx and ge.weight > 0.5 for ge in v.groups):
                    keep[v.index] = True
            _MASKS[ck] = keep
        co = co[_MASKS[ck]]
    ev.to_mesh_clear()
    M = np.array(o.matrix_world)
    return co @ M[:3, :3].T + M[:3, 3]


_GROUP_CACHE: dict[str, dict[str, np.ndarray]] = {}
_TORSO_KEYS = ("spine", "pelvis", "hips", "clavicle", "shoulder", "neck", "thigh", "upleg")


def _self_depth(body, arm_groups: set[str], torso_groups: set[str]) -> float:
    """How deep (m) the hands and forearms go into the character's own torso, lap and coat (5:4:17l): each arm
    vertex against its nearest torso vertex, inside when it lies behind that vertex's outward normal."""
    from mathutils import kdtree
    dg = bpy.context.evaluated_depsgraph_get()
    ev = body.evaluated_get(dg)
    me = ev.to_mesh()
    n = len(me.vertices)
    co = np.empty(n * 3)
    me.vertices.foreach_get("co", co)
    nm = np.empty(n * 3)
    me.vertices.foreach_get("normal", nm)
    ev.to_mesh_clear()
    co, nm = co.reshape(-1, 3), nm.reshape(-1, 3)
    masks = {}
    for key, groups in (("arm", arm_groups), ("torso", torso_groups)):
        ck = (body.name, key, tuple(sorted(groups)))
        if ck not in _MASKS:
            idx = {body.vertex_groups[g].index for g in groups if g in body.vertex_groups}
            keep = np.zeros(n, bool)
            for v in body.data.vertices:
                if any(ge.group in idx and ge.weight > 0.5 for ge in v.groups):
                    keep[v.index] = True
            _MASKS[ck] = keep
        masks[key] = _MASKS[ck]
    a, tc, tn = co[masks["arm"]][::2], co[masks["torso"]], nm[masks["torso"]]
    if len(a) == 0 or len(tc) == 0:
        return 0.0
    kd = kdtree.KDTree(len(tc))
    for i, p in enumerate(tc):
        kd.insert(p, i)
    kd.balance()
    deep = 0.0
    for p in a:
        q, i, d = kd.find(p)
        if d < 0.04:
            depth = -float(np.dot(p - tc[i], tn[i]))
            if depth > deep:
                deep = depth
    M = np.array(body.matrix_world)
    return deep * float(np.linalg.norm(M[:3, 0]))


def _measure(rigs, held, top, centre, radius, m, anchors0, f) -> None:
    for cid, R in rigs.items():
        arm, body = R["arm"], R["body"]
        if cid not in _GROUP_CACHE:
            hands, fores = set(), set()
            for H in R["hands"].values():
                if H.hand is not None:
                    hands |= {H.hand.name} | {b.name for b in H.fingers}
                if H.fore is not None:
                    fores.add(H.fore.name)
            torso = {g.name for g in body.vertex_groups if any(k in g.name.lower() for k in _TORSO_KEYS)}
            _GROUP_CACHE[cid] = {"hand": hands, "fore": fores, "torso": torso}
        for part, key in (("hand", "hand_table_mm"), ("fore", "forearm_table_mm")):
            v = _world_verts(body, _GROUP_CACHE[cid][part])
            near = np.zeros(len(v), bool)
            for H in R["hands"].values():
                if H.fore is not None and H.hand is not None:
                    near |= _arm_near(v, arm, H)
            v = v[near]
            over = np.hypot(v[:, 0] - centre.x, v[:, 1] - centre.y) < radius - 0.01
            band = over & (v[:, 2] > top - 0.08)
            if band.any():
                d = float((top - v[band, 2]).max()) * 1000
                if d > m[key]:
                    m[key] = d
                    m[key.replace("_mm", "_frame")] = float(f)  # where to look first in the playblast
            if part == "hand":
                for pid, mug in held.items():
                    Mi = np.array(mug["root"].matrix_world.inverted())
                    rest_inv = mug["rest"].inverted()
                    base = np.array(rest_inv @ mug["centre"])
                    lv = v @ Mi[:3, :3].T + Mi[:3, 3]
                    rr = np.hypot(lv[:, 0] - base[0], lv[:, 1] - base[1])
                    inside = (lv[:, 2] > base[2]) & (lv[:, 2] < base[2] + mug["height"]) & (rr < mug["radius"] * 0.92)
                    if inside.any():
                        d = float((mug["radius"] * 0.92 - rr[inside]).max()) * 1000
                        if d > m["hand_prop_mm"]:
                            m["hand_prop_mm"], m["hand_prop_frame"] = d, float(f)
        if "arm_body_mm" in m:
            # arms this bake drives count against it; hands kept from the cast are the cast's own (reported apart)
            key = _arm_check_key(R)
            d = _self_depth(body, _GROUP_CACHE[cid]["hand"] | _GROUP_CACHE[cid]["fore"], _GROUP_CACHE[cid]["torso"]) * 1000
            if d > m.get(key, 0.0):
                m[key], m[key.replace("_mm", "_frame")] = d, float(f)
        # seated anchors: pelvis and feet
        hips = C._find(arm, "hips", "pelvis")
        feet = [C._find(arm, n) for n in ("leftfoot", "foot_l")] + [C._find(arm, n) for n in ("rightfoot", "foot_r")]
        pts = {"pelvis": [hips] if hips else [], "feet": [b for b in feet if b is not None]}
        for k, bones in pts.items():
            for b in bones:
                p = arm.matrix_world @ b.head
                a0 = anchors0.setdefault(cid, {}).setdefault(b.name, p.copy())
                m[f"{k}_drift_mm"] = max(m[f"{k}_drift_mm"], (p - a0).length * 1000)
        if R["head"] is not None:
            hv = None
            for pid, mug in held.items():
                if mug["owner"] != cid:
                    continue
                if hv is None:
                    hv = _world_verts(R["head"])
                Mi = np.array(mug["root"].matrix_world.inverted())
                base = np.array(mug["rest"].inverted() @ mug["centre"])
                lv = hv @ Mi[:3, :3].T + Mi[:3, 3]
                rr = np.hypot(lv[:, 0] - base[0], lv[:, 1] - base[1])
                inside = (lv[:, 2] > base[2]) & (lv[:, 2] < base[2] + mug["height"] - 0.004) & (rr < mug["radius"] - 0.002)
                if inside.any():
                    m["prop_head_mm"] = max(m["prop_head_mm"], float((mug["radius"] - rr[inside]).max()) * 1000)
    for pid, mug in held.items():
        objs = _prop_meshes(pid)
        v = np.concatenate([_world_verts(o) for o in objs])
        over = np.hypot(v[:, 0] - centre.x, v[:, 1] - centre.y) < radius
        if over.any():
            m["prop_table_mm"] = max(m["prop_table_mm"], float((top - v[over, 2]).max()) * 1000)


# ------------------------------------------------------------------ playblast


def _shot_lights(sc, perf: dict) -> list:
    """The shot's own lights (5:4:17n): each an area disc about its character's eye midpoint, at `azimuth_deg`
    (counter-clockwise from above) from the camera's bearing as seen from the eyes and `elevation_deg` above
    them, aimed `lift` above the eyes and light-linked to that character's meshes and strands only."""
    from . import stage as S

    out = []
    for name, cfg in sorted((perf.get("lights") or {}).items()):
        cid = cfg["character"]
        path = f"characters.{cid}"
        objs = [o for o in sc.objects if o.get("dma_path") == path and o.type in ("MESH", "CURVES")]
        eyes = [o for o in objs if o.type == "MESH" and o.name.startswith("eye_") and "_ball" in o.name]
        if not eyes:
            raise RuntimeError(f"light {name}: {cid} has no eyes in the scene to place it by")
        e = sum((_centroid(o) for o in eyes), Vector()) / len(eyes)
        to_cam = sc.camera.matrix_world.translation - e
        to_cam.z = 0
        bearing = math.atan2(to_cam.y, to_cam.x) + math.radians(cfg.get("azimuth_deg", 0.0))
        el = math.radians(cfg.get("elevation_deg", 0.0))
        d = Vector((math.cos(bearing) * math.cos(el), math.sin(bearing) * math.cos(el), math.sin(el)))
        aim = e + Vector((0, 0, cfg.get("lift", 0.0)))
        lt = S._light(f"shot_{name}", "AREA", cfg.get("color"), cfg["watts"], cfg.get("kelvin"))
        lt.data.shape = "DISK"
        lt.data.size = cfg.get("size", 0.5)
        lt.data.volume_factor = 0.0
        lt.location = aim + d * cfg.get("distance", 1.2)
        lt.rotation_euler = (aim - lt.location).to_track_quat("-Z", "Y").to_euler()
        lit = bpy.data.collections.get(f"{path}.lit")
        if lit is None:
            lit = bpy.data.collections.new(f"{path}.lit")
            for o in objs:
                lit.objects.link(o)
        lt.light_linking.receiver_collection = lit
        lt["dma_path"] = f"performance.lights.{name}"
        out.append(lt)
    return out


def _playblast_scene(recipe, perf: dict, baked: Path, quality: str):
    """Open the baked performance and set it up to render from its camera (engine, samples, grade);
    returns the scene and the lock its renders hold."""
    from . import stage as S

    bpy.ops.wm.open_mainfile(filepath=str(baked))
    sc = bpy.context.scene
    pb = perf["playblast"]
    sc.camera = S.add_camera(recipe, pb["camera"])
    rs = sc.render
    rs.resolution_x, rs.resolution_y, rs.resolution_percentage = pb["width"], pb["height"], 100
    rs.image_settings.file_format = "PNG"
    _shot_lights(sc, perf)
    lock = contextlib.nullcontext()
    if quality == "preview" and pb.get("engine") == "cycles":
        # a close-up judged on the real face: path traced as the stills are (hair, skin, refracting corneas,
        # the final exposure and white balance), few samples and denoised (5:4:17j)
        from ..cache import gpu_lock
        from ..recipe import load_lighting

        rs.engine = "CYCLES"
        cy = sc.cycles
        cy.samples = pb["samples"]
        cy.use_adaptive_sampling = True
        cy.use_denoising = True
        # no prefilter on the denoiser's albedo and normal passes: at a few dozen samples the default ACCURATE
        # prefilter smooths hair, brows and beard into solid caps and bars; NONE keeps the strands (5:4:17j)
        cy.denoising_prefilter = "NONE"
        cy.max_bounces, cy.volume_bounces = 8, 1
        rs.use_persistent_data = True
        S._gpu(cy)
        lighting = load_lighting(recipe)
        sc.view_settings.exposure += float(lighting.get("final_exposure_offset", 0.0))
        S._hold_fixed_emission(sc)
        grade = lighting.get("grade", {})
        if "final_white_balance" in grade:
            sc.view_settings.use_white_balance = True
            sc.view_settings.white_balance_temperature = float(grade["final_white_balance"])
            sc.view_settings.white_balance_tint = float(grade.get("final_white_balance_tint", sc.view_settings.white_balance_tint))
        lock = gpu_lock()
    elif quality == "preview":
        rs.engine = "BLENDER_EEVEE"
        ee = sc.eevee
        ee.taa_render_samples = pb["samples"]
        for attr, val in (("use_raytracing", True), ("use_shadows", True), ("volumetric_tile_size", "8"), ("volumetric_samples", 48), ("shadow_pool_size", "2048")):
            if hasattr(ee, attr):
                setattr(ee, attr, val)
        S._CORNEAS.clear()  # materials of a previously opened file are gone
        for ob in sc.objects:
            if ob.type == "CURVES":
                ob.visible_shadow = False
            if ob.type == "MESH" and "cornea" in ob.name:
                for i, mat in enumerate(ob.data.materials):
                    if mat is not None:
                        ob.data.materials[i] = S._preview_cornea(mat)
        EV.pack_attributes(sc)  # an animation head's skin within EEVEE's attribute budget (5:4:17i)
    else:
        raise RuntimeError("--quality final for performances is not wired yet; preview playblasts only")
    return sc, lock


def playblast(recipe, perf: dict, baked: Path, frames_dir: Path, quality: str) -> float:
    """Render every frame of the baked performance from its camera; returns seconds per frame."""
    sc, lock = _playblast_scene(recipe, perf, baked, quality)
    rs = sc.render
    frames_dir.mkdir(parents=True, exist_ok=True)
    with lock:
        t0 = time.perf_counter()
        for f in range(sc.frame_start, sc.frame_end + 1):
            sc.frame_set(f)
            rs.filepath = str(frames_dir / f"f{f:04d}.png")
            bpy.ops.render.render(write_still=True)
        return (time.perf_counter() - t0) / (sc.frame_end - sc.frame_start + 1)


def playblast_blend(recipe, perf: dict, baked: Path, out_blend: Path, quality: str) -> tuple[list[Path], int, int]:
    """The playblast's scene, set up exactly as `playblast` renders it, saved for another machine to render
    (5:4:17k): returns every external file it reads (absolute), which must travel with it at the same
    relative place, and the frame range. Only a Cycles playblast is prepared (EEVEE's preview materials are built per machine)."""
    if perf["playblast"].get("engine") != "cycles":
        raise RuntimeError("only a Cycles playblast renders on another host (5:4:17k)")
    sc, _ = _playblast_scene(recipe, perf, baked, quality)
    out_blend.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.wm.save_as_mainfile(filepath=str(out_blend), relative_remap=True, compress=False)
    deps = set()
    for im in bpy.data.images:
        if im.source in {"FILE", "SEQUENCE", "TILED"} and im.packed_file is None and im.filepath:
            deps.add(Path(bpy.path.abspath(im.filepath)).resolve())
    for lib in bpy.data.libraries:
        deps.add(Path(bpy.path.abspath(lib.filepath)).resolve())
    for c in bpy.data.cache_files:
        deps.add(Path(bpy.path.abspath(c.filepath)).resolve())
    return sorted(deps), sc.frame_start, sc.frame_end
