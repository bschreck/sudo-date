"""Export a candidate's animation head for the face gain calibration (bpy).

Implements 5:4:15k: the head's basis, every shape key's delta from it, its lip vertices (`wrap_lips`) and
the response of every key its drivers set from a control, in the head's own frame, as an `.npz` that `perform/facecal.py` measures with numpy.
"""

from __future__ import annotations

from pathlib import Path

import bpy
import numpy as np


def export(blend: Path, out: Path) -> dict:
    """Open a candidate .blend and write its animation head's controls to `out` (.npz)."""
    bpy.ops.wm.open_mainfile(filepath=str(blend))
    heads = [o for o in bpy.data.objects if o.type == "MESH" and o.data.shape_keys
             and "jawOpen" in o.data.shape_keys.key_blocks and "eyeBlinkLeft" in o.data.shape_keys.key_blocks]
    if len(heads) != 1:
        raise RuntimeError(f"{blend.name}: {len(heads)} meshes carry the ARKit controls (an animation head has one, 5:4:15g)")
    h = heads[0]
    me = h.data
    if "wrap_lips" not in h.vertex_groups:
        raise RuntimeError(f"{blend.name}: the head has no wrap_lips vertex group")
    kbs = me.shape_keys.key_blocks
    n = len(me.vertices)

    def co(kb):
        a = np.empty(n * 3)
        kb.data.foreach_get("co", a)
        return a.reshape(-1, 3)

    basis = co(kbs[0])
    keys = [kb for kb in kbs[1:] if kb.relative_key == kbs[0]]
    gi = h.vertex_groups["wrap_lips"].index
    lips = np.array([v.index for v in me.vertices if any(e.group == gi and e.weight > 0.5 for e in v.groups)])
    # keys the rig drives from one control (ada_wrap10's eased `<name>_ease`, 5:4:15m): their response,
    # sampled through the rig's own drivers at control values 0 to 2
    xs = np.linspace(0.0, 2.0, 81)
    driven, by, ys = [], [], []
    for fc in (me.shape_keys.animation_data.drivers if me.shape_keys.animation_data else []):
        if not fc.data_path.startswith('key_blocks["') or not fc.data_path.endswith('"].value'):
            continue
        dk = fc.data_path[len('key_blocks["'):-len('"].value')]
        tg = [t.data_path for v in fc.driver.variables for t in v.targets if t.data_path.startswith('key_blocks["')]
        if len(tg) != 1 or dk not in kbs:
            continue
        ctrl = tg[0][len('key_blocks["'):-len('"].value')]
        row = []
        for x in xs:
            kbs[ctrl].slider_max = max(kbs[ctrl].slider_max, 2.0)
            kbs[ctrl].value = float(x)
            bpy.context.view_layer.update()
            row.append(kbs[dk].value)
        kbs[ctrl].value = 0.0
        driven.append(dk), by.append(ctrl), ys.append(row)
    bpy.context.view_layer.update()
    out.parent.mkdir(parents=True, exist_ok=True)
    extra = dict(driven_names=np.array(driven), driven_by=np.array(by), driven_x=xs, driven_y=np.array(ys)) if driven else {}
    np.savez_compressed(out, basis=basis, names=np.array([kb.name for kb in keys]),
                        deltas=np.stack([co(kb) - basis for kb in keys]).astype(np.float32), lips=lips, up_axis=2, **extra)
    return {"head": h.name, "vertices": n, "controls": len(keys), "lips": len(lips), "driven": len(driven)}
