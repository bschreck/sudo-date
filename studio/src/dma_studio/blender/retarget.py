"""Retarget a motion clip (GLB or FBX) onto a character's rig, every frame, in world space (5:4:17e).

Implements 5:4:17e and the face reach of 5:4:17m.

Both skeletons are matched to canonical joints by name (presets/retarget/skeletons.toml). For each canonical
bone the source's rotation since its own rest pose is carried over to the target after the target's rest is
first swung so the bone points where the source's rest bone points; so a T-pose clip drives an A-pose rig (and
the other way round), twist included. The clip is turned about the vertical so its rest facing is the
character's facing; the pelvis and legs keep the seated cast pose (with `legs`, the clip turns the pelvis about
a pin at the seat and drives the legs). A mitten hand (two finger blocks) takes the middle finger's motion; a five-finger hand driven
by a mitten clip gives every finger the mitten's.
"""

from __future__ import annotations

import math
import tomllib
from pathlib import Path

import bpy
from mathutils import Matrix, Quaternion, Vector

UP = Vector((0.0, 0.0, 1.0))
FINGERS = ("thumb", "index", "middle", "ring", "pinky")
CHAIN = ["hips", "spine1", "spine2", "spine3", "neck", "head"]
ARM = ["clavicle", "upperarm", "forearm", "hand"]
LEG = ["thigh", "calf", "foot"]
# the joint each bone points at, for the rest swing
TIP = {"hips": "spine1", "spine1": "spine2", "spine2": "spine3", "spine3": "neck", "neck": "head",
       "clavicle": "upperarm", "upperarm": "forearm", "forearm": "hand", "hand": "middle1",
       "thigh": "calf", "calf": "foot"}


def skeletons(presets_dir: Path) -> dict[str, dict[str, str]]:
    raw = tomllib.loads((presets_dir / "retarget" / "skeletons.toml").read_text())
    out = {}
    for name, d in raw.items():
        m = {}
        for k, pat in d.items():
            if k == "palm_r":
                m["__palm_r"] = tuple(pat)
                continue
            sides = ("l", "r") if "{s}" in pat or "{Side}" in pat else (None,)
            idx = (1, 2, 3) if "{i}" in pat else (None,)
            for s in sides:
                for i in idx:
                    nm = pat.format(s=s or "", Side={"l": "Left", "r": "Right"}.get(s, ""), i=i or "")
                    key = k + (str(i) if i else "") + (f"_{s}" if s else "")
                    m[key] = nm
        out[name] = m
    return out


def match(arm, skels: dict) -> tuple[str, dict[str, str]]:
    """The skeleton whose names the rig carries most of, as canonical joint -> bone name (a prefix such as
    `mixamorig:` is allowed)."""
    names = [b.name for b in arm.data.bones]

    def find(n):
        for b in names:
            if b == n or b.endswith(":" + n):
                return b
        return None

    best = None
    for sk, m in skels.items():
        hit = {c: find(n) for c, n in m.items() if not c.startswith("__")}
        hit = {c: b for c, b in hit.items() if b}
        if best is None or len(hit) > len(best[1]):
            best = (sk, hit)
    return best


def _canon_order(legs: bool) -> list[str]:
    order = list(CHAIN)
    for s in ("l", "r"):
        order += [f"{k}_{s}" for k in ARM]
        order += [f"{f}{i}_{s}" for f in FINGERS for i in (1, 2, 3)] + [f"mitten{i}_{s}" for i in (1, 2)]
        if legs:
            order += [f"{k}_{s}" for k in LEG]
    return order


def _rot(m: Matrix) -> Matrix:
    return m.to_3x3().normalized()


class Clip:
    """A motion clip imported into the scene (hidden), mapped onto one character's rig."""

    def __init__(self, path: Path, tgt, tgt_fwd: Vector, skels: dict, legs: bool = False, mirror: bool = False,
                 span: tuple[float, float] | None = None):
        before = set(bpy.data.objects)
        if path.suffix.lower() in (".glb", ".gltf"):
            bpy.ops.import_scene.gltf(filepath=str(path))
        elif path.suffix.lower() == ".fbx":
            bpy.ops.import_scene.fbx(filepath=str(path), automatic_bone_orientation=True)
        else:
            raise ValueError(f"clip {path}: GLB or FBX expected")
        new = [o for o in bpy.data.objects if o not in before]
        self.imported = new
        arms = [o for o in new if o.type == "ARMATURE"]
        if not arms:
            raise ValueError(f"clip {path}: no armature")
        self.src = max(arms, key=lambda o: len(o.data.bones))
        for o in new:
            o.hide_render = True
            o.hide_set(True)
        self.tgt = tgt
        self.src_skel, self.src_map = match(self.src, skels)
        self.tgt_skel, self.tgt_map = match(tgt, skels)
        self.palm = {"src": skels[self.src_skel].get("__palm_r"), "tgt": skels[self.tgt_skel].get("__palm_r")}
        if "hips" not in self.src_map or "upperarm_l" not in self.src_map:
            raise ValueError(f"clip {path}: no humanoid skeleton found (best match {self.src_skel})")
        act = self.src.animation_data.action if self.src.animation_data else None
        self.frame_range = tuple(act.frame_range) if act else (1.0, 1.0)

        def rest_head(arm, b):
            return arm.matrix_world @ arm.data.bones[b].head_local

        def facing(arm, m):
            across = rest_head(arm, m["upperarm_l"]) - rest_head(arm, m["upperarm_r"])
            f = across.cross(UP)
            f.z = 0
            return f.normalized()

        tf = facing(tgt, self.tgt_map)
        sign = 1 if tf.dot(Vector((tgt_fwd.x, tgt_fwd.y, 0))) >= 0 else -1  # the same handedness for both rigs
        sf = facing(self.src, self.src_map) * sign
        self.Y = (Vector((sf.x, sf.y, 0)).rotation_difference(Vector((tf.x, tf.y, 0)) * sign)).to_matrix()
        # a clip filmed off-axis turns the whole body away from its rest facing (video-to-motion keeps the camera's
        # view): that heading, averaged over the clip, comes off before mapping, so the character faces its own way
        sc = bpy.context.scene
        f0 = sc.frame_current
        acc = Vector()
        h0, h1 = span if span is not None else self.frame_range  # a segment's heading is its own stretch's
        for fr in range(int(h0), int(h1) + 1, 4):
            sc.frame_set(fr)
            ul, ur = (self.src.matrix_world @ self.src.pose.bones[self.src_map[s]].head for s in ("upperarm_l", "upperarm_r"))
            pf = (ul - ur).cross(UP)
            pf.z = 0
            if pf.length > 1e-6:
                acc += pf.normalized()
        sc.frame_set(f0)
        rf = facing(self.src, self.src_map)
        ang = math.atan2(acc.x * rf.y - acc.y * rf.x, acc.x * rf.x + acc.y * rf.y) if acc.length > 1e-6 else 0.0
        self.Hi = Matrix.Rotation(ang, 3, "Z")  # about UP, even when the clip faces opposite its rest
        self.heading_deg = -math.degrees(ang)

        # mirrored: each side takes the other side's motion, reflected across the character's midplane
        self.mirror = mirror
        lat = UP.cross(Vector((tf.x, tf.y, 0))).normalized()
        self.F = Matrix.Identity(3) - 2 * Matrix(((lat.x * lat.x, lat.x * lat.y, lat.x * lat.z),
                                                  (lat.y * lat.x, lat.y * lat.y, lat.y * lat.z),
                                                  (lat.z * lat.x, lat.z * lat.y, lat.z * lat.z)))
        if mirror:
            self.Y = self.F @ self.Y
        # canonical bone pairs: target bone <- source bone (and the joint each points at)
        self.pairs = []
        for c in _canon_order(legs):
            if c == "hips" and not legs:
                continue  # seated: the pelvis and legs keep the cast pose, the spine turns from it
            tb = self.tgt_map.get(c)
            sc = self._src_canon(c)
            if tb is None or sc is None:
                continue
            base = c.split("_")[0]
            side = c.split("_")[1] if "_" in c else None
            kind = base.rstrip("123")
            i = base[len(kind):]
            tip = None
            if kind in TIP and not i:
                tip = TIP[kind] + (f"_{side}" if side and TIP[kind] not in CHAIN else "")
            elif kind in FINGERS + ("mitten",) and i in ("1", "2"):
                tip = f"{kind}{int(i) + 1}_{side}"
            tip_t = self._tgt_joint(tip) if tip else None
            tip_s = self._src_canon(tip) if tip else None
            self.pairs.append((c, tb, self.src_map[sc], tip_t, self.src_map.get(tip_s) if tip_s else None))
        self.rest_t = {tb: _rot(tgt.matrix_world @ tgt.data.bones[tb].matrix_local) for _, tb, _, _, _ in self.pairs}
        self.rest_s = {sb: _rot(self.src.matrix_world @ self.src.data.bones[sb].matrix_local) for _, _, sb, _, _ in self.pairs}
        # the hands' roll: the target's rest palm turned about the hand's aim to the source's rest palm
        fw = Vector((tgt_fwd.x, tgt_fwd.y, 0)).normalized()
        frame = Matrix((fw.cross(UP), fw, UP)).transposed()  # character frame -> world

        def palm(skel_palm, side):
            if skel_palm is None:
                return None
            x, y, z = skel_palm
            return frame @ Vector((x if side == "r" else -x, y, z))

        self.roll = {}
        for c, tb, sb, tt, ts in self.pairs:
            if not c.startswith("hand_") or not (tt and ts):
                continue
            side = c[-1]
            src_side = ("l" if side == "r" else "r") if mirror else side
            pt, ps = palm(self.palm["tgt"], side), palm(self.palm["src"], src_side)
            if pt is None or ps is None:
                continue
            if mirror:
                ps = self.F @ ps  # the source's other-side palm, reflected onto this side
            vt = rest_head(tgt, tt) - rest_head(tgt, tb)
            vs = self.Y @ (rest_head(self.src, ts) - rest_head(self.src, sb))
            S = vt.rotation_difference(vs).to_matrix()
            a = vs.normalized()
            p1 = S @ pt
            p1 = (p1 - a * p1.dot(a)).normalized()
            p2 = (ps - a * ps.dot(a)).normalized()
            ang = math.atan2(a.dot(p1.cross(p2)), p1.dot(p2))
            self.roll[side] = Matrix.Rotation(ang, 3, a)
        self.swing = {}
        for c, tb, sb, tt, ts in self.pairs:
            side = c[-1] if c[-2:] in ("_l", "_r") else None
            kind = c.split("_")[0].rstrip("123")
            # the hand's roll carries to its fingers, applied before their own swing
            R0 = self.roll.get(side, Matrix.Identity(3)) if kind in FINGERS + ("mitten",) else Matrix.Identity(3)
            S = Matrix.Identity(3)
            if tt and ts:
                vt = R0 @ (rest_head(tgt, tt) - rest_head(tgt, tb))
                vs = self.Y @ (rest_head(self.src, ts) - rest_head(self.src, sb))
                if vt.length > 1e-6 and vs.length > 1e-6:
                    S = vt.rotation_difference(vs).to_matrix()
            if kind == "hand" and side in self.roll:
                S = self.roll[side] @ S
            else:
                S = S @ R0
            self.swing[tb] = S
        self.hips_pin = None
        self.face: dict[str, tuple[Vector, float]] = {}

    def _src_canon(self, c: str | None) -> str | None:
        """The source joint that drives canonical joint `c` (mitten and five-finger hands stand in for each other;
        mirrored, the other side's)."""
        if c is None:
            return None
        if self.mirror and c[-2:] in ("_l", "_r"):
            c = c[:-1] + ("r" if c[-1] == "l" else "l")
        if c in self.src_map:
            return c
        base, _, side = c.partition("_")
        kind = base.rstrip("123")
        i = int(base[len(kind):] or 0)
        if kind in ("index", "middle", "ring", "pinky") and f"mitten1_{side}" in self.src_map:
            return f"mitten{min(i, 2)}_{side}"
        if kind == "mitten" and f"middle{i}_{side}" in self.src_map:
            return f"middle{i}_{side}"
        return None

    def _tgt_joint(self, c: str) -> str | None:
        if c in self.tgt_map:
            return self.tgt_map[c]
        base, _, side = c.partition("_")
        if base == "middle1" and f"mitten1_{side}" in self.tgt_map:
            return self.tgt_map[f"mitten1_{side}"]
        return None

    def names(self) -> list[str]:
        return [tb for _, tb, _, _, _ in self.pairs]

    def rots(self) -> dict[str, Matrix]:
        """Each target bone's world turn from the source's evaluated pose at the current frame."""
        src = self.src
        Yi = self.Y.transposed()
        out = {}
        self.chest_q = None
        for c, tb, sb, _, _ in self.pairs:
            q = self.Y @ self.Hi @ _rot(src.matrix_world @ src.pose.bones[sb].matrix) @ self.rest_s[sb].transposed() @ Yi
            if c.startswith("clavicle"):
                # a shoulder girdle moves little: video-to-motion's shrugs are held to 12 deg past the clip's
                # own torso turn (5:4:17m), so the shoulders do not ride up round the neck
                par = self.chest_q
                if par is not None:
                    d = (par.transposed() @ q).to_quaternion()
                    lim = math.radians(12.0)
                    if d.angle > lim:
                        d = Quaternion(d.axis, lim)
                    q = par @ d.to_matrix()
            if c == "spine3":
                self.chest_q = q
            out[tb] = q @ self.swing[tb] @ self.rest_t[tb]
        return out

    def apply(self) -> None:
        """Pose the target from the source's evaluated pose at the current frame (the pelvis pinned)."""
        bpy.context.view_layer.update()
        self.write(self.rots())
        self.face = self._face_reach()

    def place(self, at: float, start: float, end: float, speed: float) -> None:
        """Play the source's frames `start` to `end` from scene frame `at`, `speed` times as fast (an NLA strip
        holding its ends), so a shot can cut between clips (5:4:17m)."""
        ad = self.src.animation_data
        act = ad.action
        ad.action = None
        tr = ad.nla_tracks.new()
        st = tr.strips.new(act.name, int(round(at)), act)
        st.action_frame_start, st.action_frame_end = start, end
        st.scale = 1.0 / speed
        st.frame_start_ui = at
        st.extrapolation = "HOLD"
        self.window = (at, at + (end - start) / speed)

    def write(self, rots: dict[str, Matrix], pairs: list | None = None) -> None:
        tgt = self.tgt
        vl = bpy.context.view_layer
        inv = tgt.matrix_world.inverted()
        inv_rot = tgt.matrix_world.to_3x3().normalized().inverted()  # the object's scale is not the bone's
        for c, tb, sb, _, _ in pairs if pairs is not None else self.pairs:
            pb = tgt.pose.bones[tb]
            if self.hips_pin is None and c == "hips":
                self.hips_pin = (tgt.matrix_world @ pb.matrix).translation.copy()
            r = rots[tb]
            m = pb.matrix.copy()
            head = self.hips_pin if c == "hips" else (tgt.matrix_world @ m).translation
            new = (inv_rot @ r).to_4x4() @ Matrix.Diagonal((*m.to_scale(), 1.0))
            new.translation = inv @ head
            pb.matrix = new
            vl.update()

    def _face_reach(self) -> dict[str, tuple[Vector, float]]:
        """Each hand's palm against the source's head (5:4:17m): its offset from the head joint, turned into the
        target's world and counted in source neck lengths, and its distance from the middle of the face in the
        same unit (1.4 to 1.6 when the hand cups the cheek or chin, about 2 for a cup at the lips, 4 or more down at the table)."""
        src, m = self.src, self.src_map
        if not all(k in m for k in ("neck", "head")):
            return {}
        W = lambda c: src.matrix_world @ src.pose.bones[m[c]].head
        head, neck = W("head"), W("neck")
        L = (head - neck).length
        if L < 1e-6:
            return {}
        mid = head + (head - neck).normalized() * L * 0.8
        out = {}
        for s in ("l", "r"):
            hc, kc = self._src_canon(f"hand_{s}"), self._src_canon(f"middle1_{s}")
            if hc is None or kc is None:
                continue
            palm = (W(hc) + W(kc)) / 2
            out[s] = (self.Y @ self.Hi @ (palm - head) / L, (palm - mid).length / L)
        return out

    def remove(self) -> None:
        """Delete the imported clip (its skeleton, any mesh and its actions) from the scene."""
        acts = {o.animation_data.action for o in self.imported if o.animation_data and o.animation_data.action}
        for o in self.imported:
            bpy.data.objects.remove(o, do_unlink=True)
        for a in acts:
            bpy.data.actions.remove(a)



def fill_rots(rots: dict[str, Matrix], bones: list[str], rest: dict[str, Matrix], parent: dict[str, str | None]) -> dict[str, Matrix]:
    """One clip's target turns made whole over `bones` (parents first), so clips whose sources map different
    bones (a Mixamo thumb against smartrig mitten fingers) can be blended and written alike (5:4:17m): a bone
    the clip does not drive keeps its rest turn relative to its parent as posed (its rest world turn where it
    has no posed parent)."""
    out = dict(rots)
    for b in bones:
        if b in out:
            continue
        p = parent.get(b)
        out[b] = out[p] @ (rest[p].transposed() @ rest[b]) if p is not None and p in out else rest[b].copy()
    return out


def cut_weights(cuts: list[tuple[tuple[float, float], float]], f: float) -> list[tuple[int, float]]:
    """The clips of a cut (each its shot window (a, b) and fade frames, in shot order) that play at frame f, in
    order, each with its smoothstep blend weight over what comes before it (5:4:17m). A clip is held at its last
    frame past its window while the next one is still fading in, so adjacent or barely overlapping cuts
    cross-fade instead of snapping; before the first and after the last the ends hold."""
    n, out = len(cuts), []
    for i, ((a, b), fade) in enumerate(cuts):
        if f < a and i > 0:
            continue
        if f > b and i < n - 1:
            (a2, _), fade2 = cuts[i + 1]
            if f < a2 or f >= a2 + fade2:  # a gap before the next (held by the caller), or the next fully in
                continue
        w = 1.0 if not out else min(1.0, max(0.0, (f - a) / max(fade, 1e-6)))
        out.append((i, w * w * (3 - 2 * w)))
    return out

class ClipSeq:
    """Several clips cut together on one rig (5:4:17m): each plays its stretch of its source at its place in the
    shot, and where one begins over the last the body's turns cross-fade over `fade` frames. Before the first
    and after the last the ends hold."""

    def __init__(self, clips: list[tuple[Clip, float]]):
        self.clips = clips  # (clip, fade frames), in shot order, each already placed
        c0 = clips[0][0]
        self.src_skel, self.tgt_skel, self.pairs = c0.src_skel, c0.tgt_skel, c0.pairs
        self.heading_deg = c0.heading_deg
        self.face: dict[str, tuple[Vector, float]] = {}
        # every target bone any clip drives, parents first, with the rest turns that fill a clip's missing ones
        seen: dict[str, tuple] = {}
        for c, _ in clips:
            for pr in c.pairs:
                seen.setdefault(pr[1], pr)
        tgt = c0.tgt
        depth = lambda b: len(tgt.data.bones[b].parent_recursive)
        self.all_pairs = sorted(seen.values(), key=lambda pr: depth(pr[1]))
        self.bones = [pr[1] for pr in self.all_pairs]
        self.rest = {b: _rot(tgt.matrix_world @ tgt.data.bones[b].matrix_local) for b in self.bones}
        self.parent = {}
        for b in self.bones:
            p = tgt.data.bones[b].parent
            while p is not None and p.name not in self.rest:
                p = p.parent
            self.parent[b] = p.name if p is not None else None

    def names(self) -> list[str]:
        return list(self.bones)

    def apply(self) -> None:
        f = bpy.context.scene.frame_current
        bpy.context.view_layer.update()
        rots, face = None, {}
        for i, w in cut_weights([(c.window, fade) for c, fade in self.clips], f):
            c = self.clips[i][0]
            r = fill_rots(c.rots(), self.bones, self.rest, self.parent)  # past its window a clip holds its last frame (the strip's HOLD)
            fc = c._face_reach()
            if rots is None or w >= 1.0:
                rots, face = r, fc
            else:
                rots = {k: rots[k].to_quaternion().slerp(r[k].to_quaternion(), w).to_matrix() for k in rots}
                if w > 0.5:
                    face = fc
        if rots is None:  # between two stretches that do not meet: hold the one before
            c = max((c for c, _ in self.clips if c.window[1] <= f), key=lambda c: c.window[1])
            rots, face = fill_rots(c.rots(), self.bones, self.rest, self.parent), c._face_reach()
        self.clips[0][0].write(rots, self.all_pairs)
        self.face = face

    def remove(self) -> None:
        for c, _ in self.clips:
            c.remove()
