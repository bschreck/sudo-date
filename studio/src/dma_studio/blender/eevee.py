"""EEVEE preview passes shared by scene renders and playblasts.

Implements 5:4:8b, shared by preview renders (5:4:8a) and playblasts (5:4:17i): a material that reads more geometry attributes than
EEVEE compiles (the wrapped head's `wrap_skin` of 5:4:7k reads fourteen: `EEVEE: Material wrap_skin uses too many
attributes`, a magenta head) reads the same values through fewer, packed three float point attributes to a vector
attribute. Only the opened copy changes; Cycles finals never run this.
"""

from __future__ import annotations

import bpy
import numpy as np

# Geometry attributes a mesh's materials may read before its float point attributes are packed. EEVEE's own
# budget is larger, but UVs, colour attributes and its internal attributes count against it too.
ATTRIBUTE_LIMIT = 8
PACK_PREFIX = "pv_pack"


def plan_packs(floats: list[str]) -> dict[str, tuple[str, int]]:
    """Each float attribute's (vector attribute, component), three to a vector, in the order given."""
    return {a: (f"{PACK_PREFIX}{i // 3}", i % 3) for i, a in enumerate(floats)}


def read_attributes(materials) -> set[str]:
    """The geometry attributes the node trees of `materials` read by name."""
    return {n.attribute_name for m in materials if m is not None and m.use_nodes for n in m.node_tree.nodes
            if n.type == "ATTRIBUTE" and n.attribute_type == "GEOMETRY"}


def pack_attributes(scene: bpy.types.Scene, limit: int = ATTRIBUTE_LIMIT) -> list[str]:
    """Pack the float point attributes read by the materials of every mesh that reads more than `limit`
    geometry attributes; returns the names of the meshes changed. A material shared with another mesh is
    copied first, so only the packed mesh's readers change."""
    changed = []
    for ob in scene.objects:
        if ob.type != "MESH":
            continue
        me = ob.data
        if any(a.name.startswith(PACK_PREFIX) for a in me.attributes):  # mesh data shared with an object already packed
            continue
        mats = [(i, m) for i, m in enumerate(me.materials) if m is not None and m.use_nodes]
        read = read_attributes([m for _, m in mats])
        if len(read) <= limit:
            continue
        floats = sorted(a for a in read if a in me.attributes and me.attributes[a].domain == "POINT"
                        and me.attributes[a].data_type == "FLOAT")
        packs = plan_packs(floats)
        nv = len(me.vertices)
        for name in sorted({p for p, _ in packs.values()}):
            vals = np.zeros((nv, 3), dtype=np.float32)
            for a, (p, j) in packs.items():
                if p == name:
                    buf = np.empty(nv, dtype=np.float32)
                    me.attributes[a].data.foreach_get("value", buf)
                    vals[:, j] = buf
            me.attributes.new(name, "FLOAT_VECTOR", "POINT").data.foreach_set("vector", vals.ravel())
        for i, m in mats:
            if m.users > 1:
                m = m.copy()
                me.materials[i] = m
            nt = m.node_tree
            for n in [n for n in nt.nodes if n.type == "ATTRIBUTE" and n.attribute_type == "GEOMETRY" and n.attribute_name in packs]:
                name, j = packs[n.attribute_name]
                outs = [(lk.from_socket.name, lk.to_socket) for lk in nt.links if lk.from_node == n]
                na = nt.nodes.new("ShaderNodeAttribute")
                na.attribute_type, na.attribute_name = "GEOMETRY", name
                sep = nt.nodes.new("ShaderNodeSeparateXYZ")
                nt.links.new(na.outputs["Vector"], sep.inputs[0])
                for out, to in outs:
                    if out == "Alpha":
                        one = nt.nodes.new("ShaderNodeValue")
                        one.outputs[0].default_value = 1.0
                        nt.links.new(one.outputs[0], to)
                    else:  # Fac, Color and Vector of a float attribute all carry its value
                        nt.links.new(sep.outputs[j], to)
                nt.nodes.remove(n)
        n_packs = len({p for p, _ in packs.values()})
        print(f"eevee: {ob.name} reads {len(read)} attributes; {len(floats)} floats packed into {n_packs}")
        changed.append(ob.name)
    return changed
