"""Grey-box kit: parametric castle hall shell, placeholder props and characters.

Implements 5:4:5, 5:4:5a, 5:4:7c, 5:4:7j, 5:4:9a, 5:4:12a. Every piece is placed from
the recipe and tagged with `dma_path`; prop-local axes: origin at base centre,
front faces +y, rotation about z by `rotation_deg`.
"""

from __future__ import annotations

import math
import random

import bmesh
import bpy
from mathutils import Matrix, Vector

from ..recipe import Character, Environment, Prop, Recipe
from . import prims as P

STONE = "#e0c9a2"
STONE_DARK = "#c8ad84"
OAK = "#4e3020"
OAK_DARK = "#2f1d13"
LEATHER = "#8a3f26"
BRASS = "#c9a14a"
MARBLE = "#e9e2d6"
CREAM = "#efe3c8"
BOOK_COLORS = ["#5a1a1c", "#6e2426", "#7a2a22", "#4a2c1c", "#5c3a22", "#24402a", "#2e4a30", "#9a7430", "#b08a3c", "#3a2418", "#682018"]
WALNUT = "#6a3322"  # reddish walnut: bookcases and the bar front, as in the target
WALNUT_DARK = "#3f1d14"


def build(recipe: Recipe) -> None:
    P.reset()
    _TEMPLATES.clear()
    from ..props import backdrop_image

    shell(recipe.environment, backdrop_image(recipe))
    for pid, prop in recipe.props.items():
        build_prop(f"props.{pid}", prop, recipe)
    from . import dressing

    dressing.dress(recipe)
    from ..characters import rigged_glb

    casts = []
    for cid, ch in recipe.characters.items():
        glb = rigged_glb(recipe, cid)
        if ch.candidate:
            from . import cast
            from ..cache import candidate_path

            if candidate_path(ch.candidate).exists():
                casts.append(cast.cast(f"characters.{cid}", ch, recipe))
            else:  # reported by scene_keys (`studio cache pull`); the key records the absence
                build_character(f"characters.{cid}", ch)
        elif glb is not None:
            import_character(f"characters.{cid}", ch, glb)
        else:
            build_character(f"characters.{cid}", ch)
    if casts:
        from . import cast

        cast.gaze(casts)


# ---------------------------------------------------------------- shell


def shell(env: Environment, backdrop=None) -> None:
    L, W, H, t = env.length, env.width, env.wall_height, env.wall_thickness
    path = "environment"
    bs = 1.0 / env.block_size
    stone = P.material("stone", STONE, 0.85, pattern="stone", pattern_scale=bs, pattern_color2=STONE_DARK)
    floor = P.material("floor_flags", "#8d8173", 0.7, pattern="flagstone", pattern_scale=0.75, pattern_color2="#7a6e62")
    grp = P.root(path, (0, 0, 0))
    R = W / 2

    P.box("floor", (L + 2 * t, W + 2 * t, 0.2), (0, 0, -0.1), floor, grp, path)
    end_h = H + R + t
    stone_x = P.material("stone_x", STONE, 0.85, pattern="stone", pattern_scale=bs, pattern_color2=STONE_DARK, facing_x=True)
    for sx in (-1, 1):
        P.box(f"end_wall_{'w' if sx < 0 else 'e'}", (t, W + 2 * t, end_h), (sx * (L / 2 + t / 2), 0, end_h / 2), stone_x, grp, path)
    back = P.box("wall_shelves", (L + 2 * t, t, H), (0, -(W / 2 + t / 2), H / 2), stone, grp, path)
    front = P.box("wall_windows", (L + 2 * t, t, H), (0, W / 2 + t / 2, H / 2), stone, grp, path)

    # Arched window openings through the window wall.
    cutters = []
    ww, sill, wh = env.window_width, env.window_sill, env.window_height
    rect_h = wh - ww / 2
    for x in env.windows:
        cutters.append(P.box("cut", (ww, t * 3, rect_h), (x, W / 2 + t / 2, sill + rect_h / 2), stone))
        cutters.append(P.cylinder("cut", ww / 2, t * 3, (x, W / 2 + t / 2, sill + rect_h), stone, axis="Y", segments=32))
    P.boolean_cut(front, cutters)

    # Wall niches in the shelf wall.
    cutters = []
    for x in env.niches:
        cutters.append(P.box("cut", (0.9, t, 0.9), (x, -(W / 2 + t / 2) + t * 0.25, 1.35 + 0.15), stone))
        cutters.append(P.cylinder("cut", 0.45, t, (x, -(W / 2 + t / 2) + t * 0.25, 1.95), stone, axis="Y"))
    P.boolean_cut(back, cutters)

    # Mullions, transoms, and a carved stone surround around each opening.
    iron = P.material("iron", "#2b2723", 0.5, metallic=0.6)
    carved = P.material("stone_surround", "#d8c09c", 0.8, pattern="stone", pattern_scale=bs * 2.2, pattern_color2="#bfa37e")
    r = ww / 2
    for i, x in enumerate(env.windows):
        y = W / 2 + t * 0.7
        n = env.window_mullions
        for k in range(n):
            dx = -r + (k + 1) * ww / (n + 1)
            top = rect_h + math.sqrt(max(r * r - dx * dx, 0.0))
            P.box(f"mullion_{i}_{k}", (0.05, 0.05, top), (x + dx, y, sill + top / 2), iron, grp, path)
        for k in range(1, 3):
            P.box(f"transom_{i}_{k}", (ww, 0.04, 0.04), (x, y, sill + k * rect_h / 2), iron, grp, path)
        if env.window_surround > 0:
            sw = env.window_surround
            # Stepped orders: the inner one deepest, each further order wider and set back.
            # Never past half the pier to the next window: overlapping surrounds render black in Cycles.
            others = [abs(x - wx) for wx in env.windows if wx != x]
            limit = r + (min(others) - ww) / 2 - 0.01 if others else 1e9
            for o in range(env.window_surround_steps):
                ri, ro = r + o * sw * 0.6, min(r + sw + o * sw * 0.6, limit)
                if ro <= ri + 0.02:
                    break
                dep = 0.2 - o * 0.06
                yc = W / 2 + 0.02 - dep / 2
                for sx in (-1, 1):
                    P.box(f"jamb_{i}_{o}_{sx}", (ro - ri, dep, rect_h + 0.02), (x + sx * (ri + ro) / 2, yc, sill + rect_h / 2), carved, grp, path, bevel=0.02)
                P.arch_ring(f"arch_{i}_{o}", ri, ro, dep, (x, yc, sill + rect_h), carved, grp, path)
            P.box(f"sill_{i}", (ww + 2 * sw + 0.1, 0.3, 0.08), (x, W / 2 - 0.05, sill - 0.04), carved, grp, path, bevel=0.015)

    # Glass in every opening (casts no shadow, so sky light still enters).
    glass = P.material("window_glass", "#cfe0f4", 0.05, alpha=0.12)
    for i, x in enumerate(env.windows):
        y = W / 2 + t * 0.66
        panes = [
            P.box(f"glass_{i}", (ww, 0.01, rect_h), (x, y, sill + rect_h / 2), glass, grp, path),
            P.cylinder(f"glass_arch_{i}", ww / 2, 0.01, (x, y, sill + rect_h), glass, grp, path, axis="Y", segments=32),
        ]
        for o in panes:
            o.visible_shadow = False
    if backdrop is not None:
        _backdrop(env, grp, path, backdrop)
    else:
        _exterior(env, grp, path)

    if env.vault == "barrel":
        P.arc_solid("vault", R, R + t, -L / 2 - t, L / 2 + t, H, stone, grp, path)
        n = int(L // env.rib_spacing)
        rib = P.material("stone_rib", "#a8977f", 0.85, pattern="stone", pattern_scale=1.5, pattern_color2=STONE_DARK)
        for k in range(n + 1):
            x = -n * env.rib_spacing / 2 + k * env.rib_spacing
            if abs(x) > L / 2 - 0.2:
                continue
            P.arc_solid(f"rib_{k}", R - 0.2, R + 0.01, x - 0.16, x + 0.16, H, rib, grp, path)
            if all(abs(x - wx) > ww / 2 + 0.25 for wx in env.windows):
                P.box(f"pilaster_{k}", (0.32, 0.2, H), (x, W / 2 - 0.1, H / 2), rib, grp, path)
        # string course at the vault springing line
        for sy in (-1, 1):
            P.box(f"cornice_{sy}", (L, 0.22, 0.18), (0, sy * (R - 0.11), H), rib, grp, path)
    else:
        P.box("ceiling", (L + 2 * t, W + 2 * t, t), (0, 0, H + t / 2), stone, grp, path)


def _backdrop(env: Environment, grp, path: str, image) -> None:
    """A painted panorama on a curved, self-lit screen outside the window wall, over a near snowfield."""
    W, t = env.width, env.wall_thickness
    P.box("snowfield", (60, 14, 0.2), (0, W / 2 + t + 7, -0.25), P.material("snow", "#d9dff0", 0.9), grp, path)
    R, z0, z1, span = 16.0, -4.0 + env.backdrop_lift, 13.0 + env.backdrop_lift, math.radians(150)
    bm = bmesh.new()
    uv = bm.loops.layers.uv.new()
    n = 48
    verts = []
    for i in range(n + 1):
        a = -span / 2 + span * i / n
        x, y = R * math.sin(a), R * math.cos(a) - 2.0
        verts.append((bm.verts.new((x, y, z0)), bm.verts.new((x, y, z1)), i / n))
    for (b0, t0, u0), (b1, t1, u1) in zip(verts, verts[1:]):
        f = bm.faces.new((b0, b1, t1, t0))
        for loop, (u, v) in zip(f.loops, ((u0, 0), (u1, 0), (u1, 1), (u0, 1))):
            loop[uv].uv = (u, v)
    me = bpy.data.meshes.new("backdrop")
    bm.to_mesh(me)
    bm.free()
    ob = bpy.data.objects.new("backdrop", me)
    bpy.context.scene.collection.objects.link(ob)
    ob.parent = grp
    m = bpy.data.materials.new("backdrop")
    nt = m.node_tree
    for nd in list(nt.nodes):
        nt.nodes.remove(nd)
    tex = nt.nodes.new("ShaderNodeTexImage")
    tex.image = bpy.data.images.load(str(image), check_existing=True)
    em = nt.nodes.new("ShaderNodeEmission")
    em.inputs["Strength"].default_value = env.backdrop_strength
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    color = tex.outputs["Color"]
    if env.backdrop_glow > 0:
        # Warm the lower half (the sunset band and snow seen through the windows) and brighten it.
        tc = nt.nodes.new("ShaderNodeTexCoord")
        sep = nt.nodes.new("ShaderNodeSeparateXYZ")
        nt.links.new(tc.outputs["UV"], sep.inputs[0])
        ramp = nt.nodes.new("ShaderNodeMapRange")
        ramp.inputs["From Min"].default_value, ramp.inputs["From Max"].default_value = 0.95, 0.3
        nt.links.new(sep.outputs["Y"], ramp.inputs["Value"])
        mix = nt.nodes.new("ShaderNodeMix")
        mix.data_type, mix.blend_type = "RGBA", "MIX"
        ins = {(i.name, i.type): i for i in mix.inputs}
        fac = nt.nodes.new("ShaderNodeMath")
        fac.operation = "MULTIPLY"
        fac.inputs[1].default_value = 0.45 * env.backdrop_glow
        nt.links.new(ramp.outputs["Result"], fac.inputs[0])
        nt.links.new(fac.outputs[0], ins[("Factor", "VALUE")])
        nt.links.new(color, ins[("A", "RGBA")])
        ins[("B", "RGBA")].default_value = P.srgb(env.backdrop_glow_color)
        color = next(o for o in mix.outputs if o.type == "RGBA")
        gain = nt.nodes.new("ShaderNodeMath")
        gain.operation = "MULTIPLY_ADD"
        gain.inputs[1].default_value, gain.inputs[2].default_value = 0.4 * env.backdrop_glow * env.backdrop_strength, env.backdrop_strength
        nt.links.new(ramp.outputs["Result"], gain.inputs[0])
        nt.links.new(gain.outputs[0], em.inputs["Strength"])
    if env.backdrop_saturation != 1.0:
        hs = nt.nodes.new("ShaderNodeHueSaturation")
        hs.inputs["Saturation"].default_value = env.backdrop_saturation
        nt.links.new(color, hs.inputs["Color"])
        color = hs.outputs["Color"]
    nt.links.new(color, em.inputs["Color"])
    # The lighting stage divides this emission by the exposure, so the painted sky keeps its colours (5:4:6b).
    em["dma_fixed_emission"] = True
    nt.links.new(em.outputs[0], out.inputs["Surface"])
    me.materials.append(m)
    ob.visible_shadow = False
    P.tag(ob, path)
    # Snowy pines just outside, standing in front of the painting; self-lit like it, so they keep their colours.
    # Each tier is shaded in nodes (dark at its top, lighter toward the fringe with patchy snow on it, darker at
    # the silhouette, broken by needle noise) so stacked tiers read as boughs rather than one flat shape.
    snow, pine = _painted("painted_snow", "#f2eef8"), _painted_pine()
    for k, (x, dy, h) in enumerate(env.backdrop_pines):
        y = W / 2 + t + dy
        tiers = 6
        for tier in range(tiers):
            f = tier / tiers
            r0 = h * 0.27 * (1 - f * 0.75)
            z0 = h * (0.06 + f * 0.62)
            th = h * 0.3
            P.cylinder(f"near_pine_{k}_{tier}", r0, th, (x, y, z0 + th / 2), pine, grp, path, radius2=0.0, segments=11)
        P.cylinder(f"near_pine_snow_{k}", r0 * 0.3, th * 0.2, (x, y, z0 + th * 0.72), snow, grp, path, radius2=0.0, segments=11)


def _painted(name: str, color: str, strength: float = 0.8) -> bpy.types.Material:
    """A flat self-lit colour, exposure-compensated like the backdrop (dma_fixed_emission)."""
    if name in bpy.data.materials:
        return bpy.data.materials[name]
    m = bpy.data.materials.new(name)
    nt = m.node_tree
    for nd in list(nt.nodes):
        nt.nodes.remove(nd)
    em = nt.nodes.new("ShaderNodeEmission")
    em.inputs["Color"].default_value = P.srgb(color)
    em.inputs["Strength"].default_value = strength
    em["dma_fixed_emission"] = True
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    nt.links.new(em.outputs[0], out.inputs["Surface"])
    return m


def _painted_pine() -> bpy.types.Material:
    """Self-lit pine boughs (exposure-held like the backdrop), shaded per tier in nodes (5:4:5c)."""
    if "painted_pine" in bpy.data.materials:
        return bpy.data.materials["painted_pine"]
    m = bpy.data.materials.new("painted_pine")
    nt = m.node_tree
    for nd in list(nt.nodes):
        nt.nodes.remove(nd)
    tc = nt.nodes.new("ShaderNodeTexCoord")
    z = nt.nodes.new("ShaderNodeSeparateXYZ")
    nt.links.new(tc.outputs["Generated"], z.inputs[0])
    ramp = nt.nodes.new("ShaderNodeValToRGB")
    els = ramp.color_ramp.elements
    els[0].position, els[0].color = 0.0, P.srgb("#355a40")
    els[1].position, els[1].color = 0.6, P.srgb("#102016")
    nt.links.new(z.outputs["Z"], ramp.inputs[0])
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 18.0
    noise.inputs["Detail"].default_value = 6.0
    mul = nt.nodes.new("ShaderNodeMix")
    mul.data_type, mul.blend_type = "RGBA", "MULTIPLY"
    mul.inputs["Factor"].default_value = 0.45
    nt.links.new(ramp.outputs[0], mul.inputs["A"])
    nt.links.new(noise.outputs["Fac"], mul.inputs["B"])
    edge = nt.nodes.new("ShaderNodeLayerWeight")
    edge.inputs["Blend"].default_value = 0.35
    rim = nt.nodes.new("ShaderNodeMix")
    rim.data_type = "RGBA"
    rim.inputs["B"].default_value = P.srgb("#0e1c15")
    nt.links.new(edge.outputs["Facing"], rim.inputs["Factor"])
    nt.links.new(mul.outputs["Result"], rim.inputs["A"])
    # Patchy snow lying on each bough's fringe: a band just above the tier's lower edge, broken by noise.
    band = nt.nodes.new("ShaderNodeValToRGB")
    be = band.color_ramp.elements
    be[0].position, be[0].color = 0.04, (0, 0, 0, 1)
    be[1].position, be[1].color = 0.12, (1, 1, 1, 1)
    e3 = be.new(0.3)
    e3.color = (1, 1, 1, 1)
    e4 = be.new(0.4)
    e4.color = (0, 0, 0, 1)
    nt.links.new(z.outputs["Z"], band.inputs[0])
    clumps = nt.nodes.new("ShaderNodeTexNoise")
    clumps.inputs["Scale"].default_value = 7.0
    clumps.inputs["Detail"].default_value = 3.0
    thr = nt.nodes.new("ShaderNodeMapRange")
    thr.inputs["From Min"].default_value, thr.inputs["From Max"].default_value = 0.45, 0.55
    nt.links.new(clumps.outputs["Fac"], thr.inputs["Value"])
    mask = nt.nodes.new("ShaderNodeMath")
    mask.operation = "MULTIPLY"
    nt.links.new(band.outputs[0], mask.inputs[0])
    nt.links.new(thr.outputs[0], mask.inputs[1])
    snowy = nt.nodes.new("ShaderNodeMix")
    snowy.data_type = "RGBA"
    snowy.inputs["B"].default_value = P.srgb("#dcdbe6")
    nt.links.new(mask.outputs[0], snowy.inputs["Factor"])
    nt.links.new(rim.outputs["Result"], snowy.inputs["A"])
    em = nt.nodes.new("ShaderNodeEmission")
    em.inputs["Strength"].default_value = 0.7
    em["dma_fixed_emission"] = True
    nt.links.new(snowy.outputs["Result"], em.inputs["Color"])
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    nt.links.new(em.outputs[0], out.inputs["Surface"])
    return m


def _exterior(env: Environment, grp, path: str) -> None:
    """Snowfield, snow-capped pines, and low hills seen through the windows."""
    W, t = env.width, env.wall_thickness
    snow = P.material("snow", "#d9dff0", 0.9)
    pine = P.material("pine", "#4a6658", 0.85)
    P.box("snowfield", (120, 80, 0.2), (0, W / 2 + t + 40, -0.25), snow, grp, path)
    rng = random.Random(env.seed)
    for k in range(5):
        P.sphere(f"hill_{k}", rng.uniform(14, 24), (rng.uniform(-40, 40), rng.uniform(55, 80), -11), snow, grp, path, scale=(1.6, 1, 0.45))
    for k in range(38):
        x, y = rng.uniform(-40, 40), rng.uniform(W / 2 + t + 12, 48)
        h = rng.uniform(3.0, 7.5)
        for tier in range(3):
            f = tier / 3
            r0 = h * 0.3 * (1 - f * 0.55)
            z0 = h * (0.12 + f * 0.27)
            P.cylinder(f"pine_{k}_{tier}", r0, h * 0.45, (x, y, z0 + h * 0.225), pine, grp, path, radius2=0.0, segments=12)
            P.cylinder(f"pine_snow_{k}_{tier}", r0 * 0.92, h * 0.2, (x, y, z0 + h * 0.36), snow, grp, path, radius2=r0 * 0.25, segments=12)


# ---------------------------------------------------------------- props


# Height a generated mesh is scaled to when the recipe gives no size or mesh_height.
KIND_HEIGHT = {
    "armchair": 1.05, "sofa": 0.9, "ottoman": 0.42, "chair": 0.9, "stool": 0.76, "table": 0.75, "side_table": 0.6,
    "espresso_machine": 0.6, "pastry_case": 0.45, "cake_dome": 0.42, "lantern": 0.3, "pendant_lamp": 0.45,
    "chandelier": 0.9, "floor_lamp": 1.65, "ladder": 4.2, "fireplace": 2.2, "plant": 1.3, "hanging_plant": 0.9,
    "basket": 0.45, "sconce": 0.35,
}
# Where a practical light sits on a generated mesh, as a fraction of its height.
EMIT_AT = {"pendant_lamp": 0.15, "chandelier": 0.25, "floor_lamp": 0.85, "lantern": 0.5, "sconce": 0.6, "fireplace": 0.12}
HANGING = {"pendant_lamp", "chandelier", "hanging_plant"}
_TEMPLATES: dict = {}  # GLB path -> template object; (path, finishes) -> finished mesh data


def _template(glb) -> bpy.types.Object:
    """Import a normalised GLB once; placements share its mesh data (instancing, 5:4:5a)."""
    key = str(glb)
    if key not in _TEMPLATES:
        before = set(bpy.data.objects)
        bpy.ops.import_scene.gltf(filepath=key)
        new = [o for o in bpy.data.objects if o not in before]
        ob = next(o for o in new if o.type == "MESH")
        for o in new:
            for c in list(o.users_collection):
                c.objects.unlink(o)
        _TEMPLATES[key] = ob
    return _TEMPLATES[key]


# Simple PBR values per finish (5:4:5c); anything a finish leaves out stays matte and dielectric.
FINISHES: dict[str, dict[str, float]] = {
    "brass": {"Metallic": 1.0, "Roughness": 0.28},
    "chrome": {"Metallic": 1.0, "Roughness": 0.12},
    "iron": {"Metallic": 0.8, "Roughness": 0.5},
    "glass": {"Roughness": 0.04, "Coat Weight": 1.0, "Alpha": 0.45},
    "polished_wood": {"Roughness": 0.32, "Coat Weight": 0.35},
    "wood": {"Roughness": 0.6},
    "leather": {"Roughness": 0.42, "Coat Weight": 0.15},
    "velvet": {"Roughness": 0.85, "Sheen Weight": 0.8},
    "fabric": {"Roughness": 0.9, "Sheen Weight": 0.3},
    "ceramic": {"Roughness": 0.18, "Coat Weight": 0.4},
    "marble": {"Roughness": 0.15, "Coat Weight": 0.3},
    "glow": {"Roughness": 0.5, "Emission Strength": 2.0},
    "hair": {"Roughness": 0.38, "Sheen Weight": 0.5, "Coat Weight": 0.25},
}
_PBR_DEFAULTS = {"Metallic": 0.0, "Roughness": 0.7, "Alpha": 1.0, "Coat Weight": 0.0, "Sheen Weight": 0.0, "Emission Strength": 0.0}


def _apply_finishes(mat: bpy.types.Material, finish: str | None, hints) -> None:
    """Drive the generated material's PBR inputs from a finish and colour-range masks on its texture."""
    nt = mat.node_tree
    bsdf = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
    if bsdf is None:
        return
    base = dict(_PBR_DEFAULTS, **FINISHES.get(finish or "", {}))
    src = bsdf.inputs["Base Color"].links[0].from_socket if bsdf.inputs["Base Color"].is_linked else None
    if src is None or not hints:
        for k, v in base.items():
            if not bsdf.inputs[k].is_linked:
                bsdf.inputs[k].default_value = v
    else:
        # Judge colours as seen (sRGB-ish), not in linear light.
        gam = nt.nodes.new("ShaderNodeGamma")
        gam.inputs["Gamma"].default_value = 1 / 2.2
        nt.links.new(src, gam.inputs["Color"])
        hsv = nt.nodes.new("ShaderNodeSeparateColor")
        hsv.mode = "HSV"
        nt.links.new(gam.outputs["Color"], hsv.inputs["Color"])

        def op(kind, a, b=None, clamp=False):
            n = nt.nodes.new("ShaderNodeMath")
            n.operation = kind
            n.use_clamp = clamp
            for i, x in enumerate((a, b)):
                if x is None:
                    continue
                if isinstance(x, (int, float)):
                    n.inputs[i].default_value = x
                else:
                    nt.links.new(x, n.inputs[i])
            return n.outputs[0]

        def within(sock, lo, hi):
            if lo <= hi:
                return op("MULTIPLY", op("GREATER_THAN", sock, lo - 1e-4), op("LESS_THAN", sock, hi + 1e-4))
            return op("ADD", op("GREATER_THAN", sock, lo - 1e-4), op("LESS_THAN", sock, hi + 1e-4), clamp=True)

        def rgb_mix(blend, fac, a, b):
            n = nt.nodes.new("ShaderNodeMix")
            n.data_type, n.blend_type = "RGBA", blend
            ins = {(i.name, i.type): i for i in n.inputs}
            for sock, x in ((ins[("Factor", "VALUE")], fac), (ins[("A", "RGBA")], a), (ins[("B", "RGBA")], b)):
                if isinstance(x, (int, float)):
                    sock.default_value = x
                elif isinstance(x, tuple):
                    sock.default_value = x
                else:
                    nt.links.new(x, sock)
            return next(o for o in n.outputs if o.type == "RGBA")

        values = {k: v for k, v in base.items()}
        color = src
        for h in hints:
            m = op("MULTIPLY", within(hsv.outputs[0], h.hue[0] / 360, h.hue[1] / 360), within(hsv.outputs[1], *h.sat))
            m = op("MULTIPLY", m, within(hsv.outputs[2], *h.val))
            if h.tint or h.value != 1.0:
                # Recolour the range: the tint's hue and saturation over the texture's own shading, then darken.
                tinted = rgb_mix("COLOR", 1.0, src, tuple(P.srgb(h.tint))) if h.tint else src
                if h.value != 1.0:
                    hs = nt.nodes.new("ShaderNodeHueSaturation")
                    hs.inputs["Value"].default_value = h.value
                    nt.links.new(tinted, hs.inputs["Color"])
                    tinted = hs.outputs["Color"]
                color = rgb_mix("MIX", m, color, tinted)
            fin = dict(_PBR_DEFAULTS, **FINISHES[h.finish])
            for k in values:
                prev = values[k]
                # prev * (1 - m) + new * m
                values[k] = op("ADD", op("MULTIPLY", prev, op("SUBTRACT", 1.0, m)), op("MULTIPLY", m, fin[k]))
        for k, v in values.items():
            if isinstance(v, (int, float)):
                bsdf.inputs[k].default_value = v
            else:
                nt.links.new(v, bsdf.inputs[k])
        if color is not src:
            nt.links.new(color, bsdf.inputs["Base Color"])
        if any(FINISHES[h.finish].get("Emission Strength") for h in hints):
            nt.links.new(src, bsdf.inputs["Emission Color"])
    if finish == "glow" and src is not None:
        nt.links.new(src, bsdf.inputs["Emission Color"])
    uses_alpha = base["Alpha"] < 1 or any("Alpha" in FINISHES[h.finish] for h in hints)
    if uses_alpha and hasattr(mat, "surface_render_method"):
        mat.surface_render_method = "BLENDED"


def _finished_data(glb, prop: Prop | None):
    """The template's mesh data, or a copy with its own materials (finishes) or trimmed geometry."""
    t = _template(glb)
    if prop is None or (prop.finish is None and not prop.material_hints and prop.trim_above is None):
        return t.data
    key = (str(glb), prop.finish, tuple(h.model_dump_json() for h in prop.material_hints), prop.trim_above)
    if key not in _TEMPLATES:
        data = t.data.copy()
        if prop.finish is not None or prop.material_hints:
            for i, m in enumerate(data.materials):
                if m is not None:
                    m2 = m.copy()
                    _apply_finishes(m2, prop.finish, prop.material_hints)
                    data.materials[i] = m2
        if prop.trim_above is not None:
            _trim(data, prop.trim_above)
        _TEMPLATES[key] = data
    return _TEMPLATES[key]


TRIM_CAP = "#d9c09a"  # pale sandstone: the cap closes a cut mantel or shelf top


def _trim(data: bpy.types.Mesh, frac: float) -> None:
    """Cut a generated mesh above `frac` of its height and cap the cut with a thin slab (5:4:5c)."""
    bm = bmesh.new()
    bm.from_mesh(data)
    zs = [v.co.z for v in bm.verts]
    z0, z1 = min(zs), max(zs)
    zc = z0 + frac * (z1 - z0)
    bmesh.ops.bisect_plane(bm, geom=bm.verts[:] + bm.edges[:] + bm.faces[:], plane_co=(0, 0, zc), plane_no=(0, 0, 1), clear_outer=True)
    rim = [v.co for v in bm.verts if abs(v.co.z - zc) < 1e-4]
    if rim:
        x0, x1 = min(c.x for c in rim), max(c.x for c in rim)
        y0, y1 = min(c.y for c in rim), max(c.y for c in rim)
        th = 0.012 * (z1 - z0)
        data.materials.append(P.material("trim_cap", TRIM_CAP, 0.8))
        slot = len(data.materials) - 1
        res = bmesh.ops.create_cube(bm, size=1.0)
        for v in res["verts"]:
            v.co.x = (x0 + x1) / 2 + v.co.x * (x1 - x0)
            v.co.y = (y0 + y1) / 2 + v.co.y * (y1 - y0)
            v.co.z = zc - th / 2 + v.co.z * th
        for f in {f for v in res["verts"] for f in v.link_faces}:
            f.material_index = slot
    bm.to_mesh(data)
    bm.free()


def place_generated(g, path: str, glb, height: float, name: str = "mesh", prop: Prop | None = None) -> bpy.types.Object:
    t = _template(glb)
    ob = bpy.data.objects.new(f"{path}.{name}", _finished_data(glb, prop))
    bpy.context.scene.collection.objects.link(ob)
    ob.parent = g
    h = max(t.dimensions.z, 1e-4)
    s = height / h
    ob.scale = (s, s, s)
    if prop is not None and prop.mesh_fit == "size" and prop.size:
        # Stretch to the recipe's footprint: a generated bar or bookcase fills its planned span.
        dx, dy = max(t.dimensions.x, 1e-4), max(t.dimensions.y, 1e-4)
        ob.scale = (prop.size[0] / dx, prop.size[1] / dy, s)
    return P.tag(ob, path)


def _generated_height(prop: Prop) -> float:
    return prop.mesh_height or (prop.size[2] if prop.size else KIND_HEIGHT.get(prop.kind, 1.0))


def build_prop(path: str, prop: Prop, recipe: Recipe) -> None:
    if "library" in prop.tags:
        return
    from ..props import generated_glb

    glb = None if prop.procedural else generated_glb(recipe, path.split(".", 1)[1])
    if glb is not None:
        g = P.root(path, prop.position, prop.rotation_deg, prop.scale)
        if prop.affordance:
            g["dma_affordance"] = prop.affordance
        h = _generated_height(prop)
        ob = place_generated(g, path, glb, h, prop=prop)
        if prop.kind in HANGING:
            # Hang it: the recipe position is the fixture's centre; a cord runs to the vault.
            ob.location.z = -h / 2
            top = recipe.environment.wall_height + recipe.environment.width / 2 - prop.position[2]
            P.cylinder("cord", 0.006, top - h / 2, (0, 0, h / 2 + (top - h / 2) / 2), P.material("iron", "#2b2723", 0.5, metallic=0.6), g, path, segments=6)
        if prop.kind == "fireplace":
            # A generated surround is a solid shell: set a dark firebox and the fire on its front face,
            # sized to the opening of the concept (about 38% of the width, 8-40% of the height).
            sc = ob.scale.x
            dims = _template(glb).dimensions
            fw, fd = dims.x * sc, dims.y * sc
            soot = _matte_black()
            P.box("firebox_back", (0.38 * fw, 0.02, 0.3 * h), (0, fd / 2 + 0.01, 0.24 * h), soot, g, path)
            fs = P.root(f"{path}.fire", (0, fd / 2 + 0.06, 0.06 * h), 0.0, 0.34 * fw / 0.9)
            fs.parent = g
            P.emitter(g, path, "fireplace", (0, fd / 2 + 1.0, 0.35 * h))
            _fire(fs, path, firebox_w=0.0, d=0.0)
            w, d, _ = prop.size or (2.4, 0.8, 2.6)
            if h < 2.0:
                return  # a small stove-like fireplace between windows has no chimney breast
            stone = P.material("stone_carved", "#958877", 0.8, pattern="stone", pattern_scale=1.3, pattern_color2="#776b5d", facing_x=True)
            above = recipe.environment.wall_height + 1.0 - h
            P.box("breast", (w - 0.4, d * 0.6, above), (0, -d * 0.3, h + above / 2), stone, g, path)
        if "emits" in prop.tags and prop.kind in EMIT_AT and prop.kind != "fireplace":
            P.emitter(g, path, prop.kind if prop.kind not in ("sconce", "floor_lamp") else "lantern", (0, 0, ob.location.z + h * EMIT_AT[prop.kind]))
        return
    g = P.root(path, prop.position, prop.rotation_deg, prop.scale)
    if prop.mirror:
        g.scale.x = -g.scale.x
    if prop.affordance:
        g["dma_affordance"] = prop.affordance
    fn = _BUILDERS.get(prop.kind)
    if fn is None:
        P.box(prop.kind, prop.size or (0.5, 0.5, 0.5), (0, 0, (prop.size or (0, 0, 0.5))[2] / 2), P.material("unknown", "#ff00ff"), g, path)
        return
    fn(g, path, prop, recipe)


def _bookshelf(g, path, prop: Prop, recipe: Recipe) -> None:
    w, d, h = prop.size or (4.6, 0.45, 4.3)
    oak = P.material("walnut_case", WALNUT, 0.45)
    dark = P.material("walnut_dark", WALNUT_DARK, 0.55)
    P.box("back", (w, 0.03, h), (0, -d / 2 + 0.015, h / 2), dark, g, path)
    bays = max(1, round(w / 1.15))
    for k in range(bays + 1):
        x = -w / 2 + k * w / bays
        P.box(f"upright_{k}", (0.05, d, h), (x, 0, h / 2), oak, g, path)
    rows = max(2, round(h / 0.3))
    row_h = (h - 0.25) / rows
    for r in range(rows + 1):
        P.box(f"shelf_{r}", (w, d, 0.035), (0, 0, 0.12 + r * row_h), oak, g, path)
    P.box("crown", (w + 0.1, d + 0.06, 0.12), (0, 0.02, h - 0.02), oak, g, path, bevel=0.01)
    P.box("plinth", (w + 0.04, d + 0.02, 0.12), (0, 0.01, 0.06), dark, g, path)
    # Warm wash lights in front of the shelves, about one per 1.5 m (practical `shelf_wash` when tagged emits).
    for k in range(max(1, round(w / 1.5))):
        P.emitter(g, path, "shelf_wash", (-w / 2 + (k + 0.5) * w / max(1, round(w / 1.5)), d / 2 + 0.9, min(h * 0.6, 2.6)))
    if h >= 2.5:
        # Arched heads: each bay's top row sits under an oak arch, like the target's library wall.
        bm_a = bmesh.new()
        bw = w / bays
        for k in range(bays):
            _arch_panel(bm_a, -w / 2 + (k + 0.5) * bw, d / 2 - 0.01, h - 0.08 - bw * 0.5, bw - 0.05, 0.05)
        P._link("arches", bm_a, [oak], g, path)

    # Books: one instanced mesh with seeded variation (5:4:5a).
    rng = random.Random(prop.seed)
    bm = bmesh.new()
    books = []
    for r in range(rows):
        z0 = 0.12 + r * row_h + 0.018
        for k in range(bays):
            x = -w / 2 + k * w / bays + 0.03
            x_end = -w / 2 + (k + 1) * w / bays - 0.03
            while x < x_end - 0.03:
                bw = rng.uniform(0.011, 0.024)
                if rng.random() < 0.05:
                    x += rng.uniform(0.04, 0.1)
                    continue
                bh = min(row_h - 0.04, rng.uniform(0.15, 0.23))
                bd = rng.uniform(0.16, 0.24)
                lean = rng.uniform(-0.12, 0.12) if rng.random() < 0.08 else 0.0
                books.append(((bw, bd, bh), (x + bw / 2, d / 2 - bd / 2 - 0.02, z0 + bh / 2), 0.0, rng.randrange(len(BOOK_COLORS))))
                x += bw + (0.002 if lean == 0 else 0.01)
    P.add_boxes(bm, books)
    mats = [P.material(f"book_{i}", c, 0.65) for i, c in enumerate(BOOK_COLORS)]
    P._link("books", bm, mats, g, path)


def _arch_panel(bm, cx: float, y: float, spring_z: float, width: float, depth: float, segs: int = 16) -> None:
    """A board with a round-arched opening: the arch springs at spring_z and rises to the board's top."""
    r = width / 2 * 0.86
    top = spring_z + width / 2
    inner, outer = [], []
    corner = math.atan2(top - spring_z, width / 2)
    # Include the corner angles so neighbouring outer points always share a board edge.
    for a in sorted({math.pi * i / segs for i in range(segs + 1)} | {corner, math.pi - corner}):
        ix, iz = r * math.cos(a), r * math.sin(a)
        # Outer point: the ray from the arch centre through the inner point, cut by the board's edge.
        cx_, cz_ = math.cos(a), math.sin(a)
        tx = (width / 2) / abs(cx_) if abs(cx_) > 1e-6 else 1e9
        tz = (top - spring_z) / cz_ if cz_ > 1e-6 else 1e9
        t = min(tx, tz)
        inner.append((cx + ix, spring_z + iz))
        outer.append((cx + cx_ * t, spring_z + cz_ * t))
    for (x0, z0), (x1, z1), (x2, z2), (x3, z3) in zip(inner, inner[1:], outer[1:], outer):
        quad = [(x0, z0), (x1, z1), (x2, z2), (x3, z3)]
        front = [bm.verts.new((x, y, z)) for x, z in quad]
        back = [bm.verts.new((x, y - depth, z)) for x, z in quad]
        bm.faces.new(front[::-1])
        bm.faces.new(back)
        for a_, b_ in ((0, 1), (2, 3)):
            bm.faces.new((front[a_], front[b_], back[b_], back[a_]))


def _ladder(g, path, prop: Prop, recipe: Recipe) -> None:
    w, _, h = prop.size or (0.55, 0.1, 4.2)
    oak = P.material("oak", OAK, 0.55)
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    lean = 0.34  # top sits this far back (-y)
    for sx in (-1, 1):
        P.capsule(f"rail_{sx}", 0.025, (sx * w / 2, 0, 0.02), (sx * w / 2, -lean, h), oak, g, path)
    n = int(h / 0.3)
    for k in range(1, n):
        f = k / n
        P.cylinder(f"rung_{k}", 0.018, w, (0, -lean * f, h * f), oak, g, path, axis="X", segments=10)
    P.cylinder("hook", 0.02, w + 0.1, (0, -lean - 0.02, h), brass, g, path, axis="X", segments=10)


def _fireplace(g, path, prop: Prop, recipe: Recipe) -> None:
    w, d, h = prop.size or (2.4, 0.8, 2.6)
    fx = round(prop.rotation_deg) % 180 == 90
    stone = P.material(f"stone_carved_{'x' if fx else 'y'}", "#cbb48e", 0.8, pattern="stone", pattern_scale=1.3, pattern_color2="#b09a76", facing_x=fx)
    soot = P.material("soot", "#1c1612", 0.95)
    fire = P.material("fire", "#ff6a14", 0.5, emission=7.0)
    core = P.material("fire_core", "#ffc24a", 0.5, emission=10.0)
    ember = P.material("ember", "#ff4a10", 0.5, emission=8.0)
    wood = P.material("logs", "#3b2616", 0.9)
    P.box("hearth", (w + 0.4, d + 0.5, 0.12), (0, 0.25, 0.06), stone, g, path)
    for sx in (-1, 1):
        P.box(f"jamb_{sx}", (0.42, d, 1.45), (sx * (w / 2 - 0.21), 0, 0.12 + 0.725), stone, g, path, bevel=0.02)
    P.box("lintel", (w, d, 0.4), (0, 0, 1.77), stone, g, path, bevel=0.02)
    P.box("mantel", (w + 0.3, d + 0.2, 0.12), (0, 0.1, 2.03), stone, g, path, bevel=0.02)
    P.box("breast", (w - 0.2, d - 0.1, h + 3.0), (0, -0.05, 2.09 + (h + 3.0) / 2), stone, g, path)
    P.box("firebox", (w - 0.84, 0.06, 1.45), (0, -d / 2 + 0.03, 0.85), soot, g, path)
    _fire(g, path, firebox_w=w - 0.84, d=d)


def _teardrop(nt) -> tuple:
    """Soft teardrop flame from the card's UVs, in nodes (no image to pack): (heat, coverage) sockets.

    Width profile: a round belly up to 30% of the height, then a taper to a lick at the top,
    leaning slightly as if in a draught. Heat is brightest in the core and low down.
    """

    def op(kind, a, b=None, clamp=False):
        n = nt.nodes.new("ShaderNodeMath")
        n.operation, n.use_clamp = kind, clamp
        for i, x in enumerate((a, b)):
            if x is None:
                continue
            if isinstance(x, (int, float)):
                n.inputs[i].default_value = x
            else:
                nt.links.new(x, n.inputs[i])
        return n.outputs[0]

    tc = nt.nodes.new("ShaderNodeTexCoord")
    sep = nt.nodes.new("ShaderNodeSeparateXYZ")
    nt.links.new(tc.outputs["UV"], sep.inputs[0])
    u0, v = op("SUBTRACT", op("MULTIPLY", sep.outputs["X"], 2.0), 1.0), sep.outputs["Y"]
    belly = op("SQRT", op("MINIMUM", op("DIVIDE", v, 0.3), 1.0))
    taper = op("MINIMUM", op("POWER", op("MAXIMUM", op("DIVIDE", op("SUBTRACT", 1.0, v), 0.7), 0.0), 0.9), 1.0)
    wv = op("MAXIMUM", op("MULTIPLY", op("MULTIPLY", belly, taper), 0.85), 0.001)
    u = op("SUBTRACT", u0, op("MULTIPLY", op("MULTIPLY", op("SINE", op("MULTIPLY", v, 3.0)), v), 0.12))
    d = op("DIVIDE", op("ABSOLUTE", u), wv)
    edge = op("POWER", op("DIVIDE", op("SUBTRACT", 1.0, d), 0.45, clamp=True), 1.2)
    alpha = op("MULTIPLY", edge, op("DIVIDE", v, 0.06, clamp=True), clamp=True)
    heat = op("MULTIPLY", op("POWER", op("MAXIMUM", op("SUBTRACT", 1.0, d), 0.0), 0.6), op("SUBTRACT", 1.0, op("MULTIPLY", v, 0.6)), clamp=True)
    return heat, alpha


def _flame_card_material() -> bpy.types.Material:
    """Emission ramped by heat (deep orange edge to pale-yellow core) over transparency (5:4:6a)."""
    name = "fire_cards"
    if name in bpy.data.materials:
        return bpy.data.materials[name]
    m = bpy.data.materials.new(name)
    nt = m.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    heat, alpha = _teardrop(nt)
    ramp = nt.nodes.new("ShaderNodeValToRGB")
    els = ramp.color_ramp.elements
    els[0].position, els[0].color = 0.0, P.srgb("#c8380a")
    els[1].position, els[1].color = 1.0, P.srgb("#fff0b0")
    for pos, c in ((0.35, "#ff7a1a"), (0.7, "#ffb43a")):
        e = els.new(pos)
        e.color = P.srgb(c)
    em = nt.nodes.new("ShaderNodeEmission")
    em.inputs["Strength"].default_value = 1.0
    tr = nt.nodes.new("ShaderNodeBsdfTransparent")
    mix = nt.nodes.new("ShaderNodeMixShader")
    nt.links.new(heat, ramp.inputs["Fac"])
    nt.links.new(ramp.outputs["Color"], em.inputs["Color"])
    nt.links.new(alpha, mix.inputs["Fac"])
    nt.links.new(tr.outputs[0], mix.inputs[1])
    nt.links.new(em.outputs[0], mix.inputs[2])
    nt.links.new(mix.outputs[0], out.inputs["Surface"])
    if hasattr(m, "surface_render_method"):
        m.surface_render_method = "BLENDED"
    m.use_backface_culling = False
    return m


# Flame cards in the fire's frame: (x, y, width, height, yaw degrees); tall ones behind, small licks in front.
FLAME_CARDS = (
    (-0.20, -0.10, 0.46, 0.54, -20), (0.04, -0.12, 0.56, 0.68, 8), (0.24, -0.10, 0.44, 0.5, 25),
    (0.04, -0.12, 0.48, 0.62, 98), (-0.26, -0.02, 0.36, 0.38, 35), (0.12, 0.0, 0.38, 0.44, -30),
    (-0.04, 0.03, 0.30, 0.32, 5), (0.30, 0.01, 0.28, 0.3, -10),
)


def _flame_cards(g, path) -> None:
    """Layered, soft-edged teardrop cards rising off the logs, crossed so the fire reads from an angle."""
    bm = bmesh.new()
    uv = bm.loops.layers.uv.new("UVMap")
    for x, y, w, h, yaw in FLAME_CARDS:
        c, s_ = math.cos(math.radians(yaw)), math.sin(math.radians(yaw))
        z0 = 0.2
        corners = [(-w / 2, z0, 0, 0), (w / 2, z0, 1, 0), (w / 2, z0 + h, 1, 1), (-w / 2, z0 + h, 0, 1)]
        vs = [bm.verts.new((x + px_ * c, y + px_ * s_, pz)) for px_, pz, _, _ in corners]
        f = bm.faces.new(vs)
        for loop, (_, _, uu, vv) in zip(f.loops, corners):
            loop[uv].uv = (uu, vv)
    ob = P._link("flames", bm, [_flame_card_material()], g, path)
    ob.visible_shadow = False


def _matte_black() -> bpy.types.Material:
    """Soot with no specular: the flames right in front must not light it up."""
    m = P.material("soot_matte", "#0e0b09", 1.0)
    m.node_tree.nodes["Principled BSDF"].inputs["Specular IOR Level"].default_value = 0.0
    return m


def _fire(g, path, firebox_w: float = 1.2, d: float = 0.6, back_y: float | None = None) -> None:
    """Logs, embers, and gradient flames in front of a dark firebox; also used inside a generated surround."""
    soot = P.material("soot", "#1c1612", 0.95)
    ember = P.material("ember_bed", "#5a1e08", 0.8, emission=0.15)
    wood = P.material("logs", "#3b2616", 0.9)
    wood.node_tree.nodes["Principled BSDF"].inputs["Specular IOR Level"].default_value = 0.1
    if firebox_w > 0:
        P.box("firebox_floor", (firebox_w, d, 0.02), (0, 0, 0.13), soot, g, path)
    if back_y is not None:
        P.box("firebox_back", (firebox_w, 0.03, 0.8), (0, back_y, 0.52), soot, g, path)
    for i, x in enumerate((-0.25, 0.0, 0.25)):
        P.cylinder(f"log_{i}", 0.07, 0.75, (x * 0.4, -0.05, 0.22 + (i % 2) * 0.08), wood, g, path, axis="X", segments=10)
    P.sphere("embers", 0.26, (0, -0.12, 0.17), ember, g, path, scale=(1.2, 0.6, 0.12))
    _flame_cards(g, path)
    if not any(o.get("dma_emits") == "fireplace" and o.parent == g for o in bpy.data.objects):
        # In front of the opening, so the glow falls on the room rather than burning out the surround.
        P.emitter(g, path, "fireplace", (0, d / 2 + 0.45, 0.55))


def _armchair(g, path, prop: Prop, recipe: Recipe) -> None:
    leather = P.material("leather", LEATHER, 0.45)
    wood = P.material("oak_dark", OAK_DARK, 0.6)
    P.box("seat", (0.78, 0.72, 0.22), (0, 0.02, 0.36), leather, g, path, bevel=0.06)
    P.box("back", (0.82, 0.2, 0.75), (0, -0.33, 0.78), leather, g, path, bevel=0.07)
    for sx in (-1, 1):
        P.box(f"arm_{sx}", (0.16, 0.74, 0.3), (sx * 0.44, 0.0, 0.55), leather, g, path, bevel=0.06)
        P.box(f"wing_{sx}", (0.1, 0.25, 0.42), (sx * 0.4, -0.25, 1.02), leather, g, path, bevel=0.04)
        for sy in (-1, 1):
            P.cylinder(f"leg_{sx}_{sy}", 0.03, 0.25, (sx * 0.36, sy * 0.3, 0.125), wood, g, path, radius2=0.02, segments=8)
    P.box("cushion", (0.66, 0.62, 0.16), (0, 0.05, 0.54), P.material("cushion", "#9a4a30", 0.6), g, path, bevel=0.07)
    P.box("back_cushion", (0.64, 0.16, 0.5), (0, -0.2, 0.86), P.material("cushion", "#9a4a30", 0.6), g, path, bevel=0.07)
    rng = random.Random(prop.seed)
    if rng.random() < 0.6:
        throw = P.material("throw_" + str(prop.seed % 3), ["#d8c7a4", "#5b6e57", "#a8563c"][prop.seed % 3], 0.95)
        P.box("throw", (0.5, 0.05, 0.62), (rng.choice((-0.12, 0.12)), -0.08, 0.9), throw, g, path, bevel=0.02)


def _rug(g, path, prop: Prop, recipe: Recipe) -> None:
    w, d, _ = prop.size or (3, 3, 0.02)
    rug = P.material("rug", "#7d3a3a", 0.95)
    border = P.material("rug_border", "#c9a36a", 0.95)
    if abs(w - d) > 1e-3:
        rug = P.material(f"rug_{prop.seed}", ["#2f4a5a", "#6a3a2a", "#5a5a3a", "#7d3a3a"][prop.seed % 4], 0.95)
        P.box("rug", (w, d, 0.012), (0, 0, 0.006 + 0.002 * (prop.seed % 3)), border, g, path)
        P.box("rug_inner", (w - 0.24, d - 0.24, 0.014), (0, 0, 0.008 + 0.002 * (prop.seed % 3)), rug, g, path)
        return
    P.cylinder("rug", w / 2, 0.012, (0, 0, 0.006), border, g, path, segments=48)
    P.cylinder("rug_inner", w / 2 - 0.18, 0.014, (0, 0, 0.007), rug, g, path, segments=48)


def _bar(g, path, prop: Prop, recipe: Recipe) -> None:
    w, d, h = prop.size or (3.6, 0.7, 1.05)
    oak = P.material("walnut_bar", WALNUT, 0.4)
    dark = P.material("walnut_dark", WALNUT_DARK, 0.55)
    # Cream marble with a polished, candle-catching sheen.
    marble = P.material("marble_cream", "#efe3cc", 0.12, pattern="stone", pattern_scale=0.6, pattern_color2="#e2d2b4")
    marble.node_tree.nodes["Principled BSDF"].inputs["Coat Weight"].default_value = 0.6
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    P.box("body", (w, d, h - 0.05), (0, 0, (h - 0.05) / 2), oak, g, path)
    P.cylinder("end", d / 2, h - 0.05, (-w / 2, 0, (h - 0.05) / 2), oak, g, path, segments=32)
    P.cylinder("top_end", d / 2 + 0.11, 0.06, (-w / 2, 0.05, h - 0.03), marble, g, path, segments=32)
    from ..props import generated_glb

    pid = next((k for k, p in recipe.props.items() if p.kind == "bar_panel" and "library" in p.tags), None)
    glb = generated_glb(recipe, pid) if pid else None
    pw, ph = w / 6 - 0.1, h - 0.35
    for k in range(6):
        x = -w / 2 + (k + 0.5) * w / 6
        if glb is not None:
            # A generated carved panel, stretched to each bay of the bar front (5:4:5c).
            panel = recipe.props[pid].model_copy(update={"size": (pw, 0.05, ph), "mesh_fit": "size"})
            ob = place_generated(g, path, glb, ph, f"panel_{k}", prop=panel)
            ob.location = (x, d / 2, 0.2)
        else:
            P.box(f"panel_{k}", (pw, 0.02, ph), (x, d / 2 + 0.01, h / 2), dark, g, path, bevel=0.01)
    P.box("kick", (w, 0.04, 0.12), (0, d / 2 + 0.01, 0.06), dark, g, path)
    P.box("top", (w + 0.14, d + 0.22, 0.06), (0, 0.08, h - 0.03), marble, g, path, bevel=0.012)
    P.cylinder("foot_rail", 0.025, w, (0, d / 2 + 0.15, 0.22), brass, g, path, axis="X", segments=10)
    # back shelf with cups behind the bar
    P.box("back_counter", (w, 0.5, 0.95), (0, -1.0, 0.475), dark, g, path)
    cup = P.material("ceramic", CREAM, 0.3)
    for k in range(10):
        P.cylinder(f"cup_{k}", 0.045, 0.09, (-w / 2 + 0.3 + k * 0.32, -1.0, 1.0), cup, g, path, segments=12)


def _espresso_machine(g, path, prop: Prop, recipe: Recipe) -> None:
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    steel = P.material("steel", "#b8b8b8", 0.25, metallic=1.0)
    P.box("body", (0.7, 0.45, 0.42), (0, 0, 0.21), steel, g, path, bevel=0.03)
    P.cylinder("boiler", 0.17, 0.35, (0, -0.05, 0.6), brass, g, path)
    P.sphere("dome", 0.17, (0, -0.05, 0.78), brass, g, path, scale=(1, 1, 0.8))
    P.sphere("eagle", 0.05, (0, -0.05, 0.95), brass, g, path)
    for sx in (-1, 1):
        P.cylinder(f"group_{sx}", 0.05, 0.08, (sx * 0.18, 0.25, 0.3), brass, g, path, segments=12)
        P.capsule(f"lever_{sx}", 0.015, (sx * 0.18, 0.27, 0.34), (sx * 0.18, 0.3, 0.62), steel, g, path)


def _lantern(g, path, prop: Prop, recipe: Recipe) -> None:
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    glow = P.material("candle_glow", "#ffb060", 0.4, emission=6.0)
    P.box("base", (0.16, 0.16, 0.03), (0, 0, 0.015), brass, g, path)
    P.box("cap", (0.18, 0.18, 0.04), (0, 0, 0.28), brass, g, path)
    for sx in (-1, 1):
        for sy in (-1, 1):
            P.box(f"post_{sx}_{sy}", (0.015, 0.015, 0.25), (sx * 0.07, sy * 0.07, 0.15), brass, g, path)
    P.cylinder("candle", 0.03, 0.1, (0, 0, 0.08), glow, g, path, segments=10)
    P.emitter(g, path, "lantern", (0, 0, 0.17))


def _pendant(g, path, prop: Prop, recipe: Recipe) -> None:
    """Pendant fixture; `environment.fixture_style` picks the design (5:4:12a)."""
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    iron = P.material("iron", "#2b2723", 0.5, metallic=0.6)
    warm = P.material("warm_glass", "#ffc879", 0.3, emission=4.0)
    top = recipe.environment.wall_height + recipe.environment.width / 2 - prop.position[2]
    style = recipe.environment.fixture_style
    P.cylinder("cord", 0.006, top, (0, 0, 0.15 + top / 2), iron, g, path, segments=6)
    if style == "brass_dome":
        P.cylinder("cap", 0.04, 0.06, (0, 0, 0.2), brass, g, path, segments=16)
        P.cylinder("shade", 0.05, 0.2, (0, 0, 0.08), brass, g, path, radius2=0.04, segments=24)
        P.cylinder("bell", 0.24, 0.16, (0, 0, -0.08), brass, g, path, radius2=0.06, segments=32)
        P.cylinder("diffuser", 0.22, 0.01, (0, 0, -0.16), warm, g, path, segments=32)
    elif style == "iron_lantern":
        P.cylinder("cap", 0.16, 0.12, (0, 0, 0.12), iron, g, path, radius2=0.03, segments=6)
        P.cylinder("glass", 0.12, 0.3, (0, 0, -0.1), warm, g, path, segments=6)
        for k in range(6):
            a = k * math.pi / 3
            P.box(f"bar_{k}", (0.015, 0.015, 0.32), (0.125 * math.cos(a), 0.125 * math.sin(a), -0.1), iron, g, path)
        P.cylinder("base", 0.13, 0.04, (0, 0, -0.27), iron, g, path, radius2=0.08, segments=6)
    else:
        globe = P.material("globe", "#ffd59a", 0.3, emission=5.0)
        P.cylinder("cap", 0.06, 0.08, (0, 0, 0.17), brass, g, path, radius2=0.02, segments=16)
        P.sphere("globe", 0.13, (0, 0, 0.02), globe, g, path)
    P.emitter(g, path, "pendant_lamp", (0, 0, -0.2))


def _chandelier(g, path, prop: Prop, recipe: Recipe) -> None:
    """Wrought-iron ring chandelier with candles, hung from the vault on a chain."""
    iron = P.material("iron", "#2b2723", 0.5, metallic=0.6)
    wax = P.material("wax", "#f4ead2", 0.4)
    flame = P.material("flame", "#ffb24a", 0.4, emission=25.0)
    R = (prop.size or (1.2, 1.2, 1.0))[0] / 2
    top = recipe.environment.wall_height + recipe.environment.width / 2 - prop.position[2]
    P.cylinder("chain", 0.012, top, (0, 0, top / 2), iron, g, path, segments=6)
    P.torus("ring", R, 0.02, (0, 0, 0), iron, g, path, axis="Z")
    P.torus("ring_inner", R * 0.55, 0.015, (0, 0, 0.25), iron, g, path, axis="Z")
    n = 8
    for k in range(n):
        a = 2 * math.pi * k / n
        x, y = R * math.cos(a), R * math.sin(a)
        P.capsule(f"strap_{k}", 0.008, (x, y, 0), (0, 0, 0.7), iron, g, path)
        P.cylinder(f"cup_{k}", 0.035, 0.03, (x, y, 0.025), iron, g, path, segments=10)
        P.cylinder(f"candle_{k}", 0.02, 0.13, (x, y, 0.1), wax, g, path, segments=10)
        P.sphere(f"flame_{k}", 0.012, (x, y, 0.18), flame, g, path, scale=(1, 1, 2.0), segments=8)
    P.emitter(g, path, "chandelier", (0, 0, 0.15))


def _sofa(g, path, prop: Prop, recipe: Recipe) -> None:
    w = (prop.size or (1.8, 0.85, 0.85))[0]
    velvet = P.material("velvet_" + str(prop.seed % 3), ["#4f6a5a", "#7a3b2e", "#3e4f6e"][prop.seed % 3], 0.75)
    wood = P.material("oak_dark", OAK_DARK, 0.6)
    pillows = [P.material("pillow_a", "#d9a13b", 0.8), P.material("pillow_b", "#c46a4a", 0.8), P.material("pillow_c", "#e8dcc2", 0.85)]
    P.box("base", (w, 0.82, 0.3), (0, 0, 0.3), velvet, g, path, bevel=0.08)
    for k, x in enumerate((-w / 4 - 0.01, w / 4 + 0.01)):
        P.box(f"seat_{k}", (w / 2 - 0.2, 0.66, 0.16), (x, 0.06, 0.52), velvet, g, path, bevel=0.07)
        P.box(f"back_{k}", (w / 2 - 0.2, 0.22, 0.5), (x, -0.3, 0.8), velvet, g, path, bevel=0.09)
    for sx in (-1, 1):
        P.box(f"arm_{sx}", (0.2, 0.82, 0.46), (sx * (w / 2 - 0.1), 0, 0.58), velvet, g, path, bevel=0.09)
        for sy in (-1, 1):
            P.cylinder(f"leg_{sx}_{sy}", 0.03, 0.15, (sx * (w / 2 - 0.12), sy * 0.32, 0.075), wood, g, path, radius2=0.02, segments=8)
    rng = random.Random(prop.seed)
    for k in range(3):
        P.box(f"pillow_{k}", (0.36, 0.12, 0.34), (-w / 2 + 0.4 + k * (w - 0.8) / 2, -0.12, 0.78), pillows[k % 3], g, path, bevel=0.06)
    P.box("throw", (0.55, 0.62, 0.04), (w / 2 - 0.45, 0.1, 0.62), P.material("throw_0", "#d8c7a4", 0.95), g, path, bevel=0.02)


def _ottoman(g, path, prop: Prop, recipe: Recipe) -> None:
    leather = P.material("leather", LEATHER, 0.45)
    P.cylinder("pouf", 0.32, 0.42, (0, 0, 0.21), leather, g, path, segments=32)
    P.torus("seam", 0.32, 0.012, (0, 0, 0.42), P.material("brass", BRASS, 0.3, metallic=1.0), g, path, axis="Z")
    _book_stack(g, path, random.Random(prop.seed), (0.05, 0.0, 0.42), 3)


def _side_table(g, path, prop: Prop, recipe: Recipe) -> None:
    oak = P.material("oak", OAK, 0.55)
    P.cylinder("top", 0.25, 0.035, (0, 0, 0.56), oak, g, path, segments=32)
    P.cylinder("stem", 0.03, 0.54, (0, 0, 0.27), oak, g, path, segments=12)
    P.cylinder("foot", 0.18, 0.03, (0, 0, 0.015), oak, g, path, segments=24)
    rng = random.Random(prop.seed)
    _book_stack(g, path, rng, (-0.06, 0.02, 0.575), rng.randint(2, 4))
    P.cylinder("mug", 0.04, 0.085, (0.12, -0.06, 0.62), P.material("mug", "#d98c5f", 0.35), g, path, segments=16)


def _floor_lamp(g, path, prop: Prop, recipe: Recipe) -> None:
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    shade = P.material("lamp_shade", "#f2d7a6", 0.7, emission=2.5)
    P.cylinder("base", 0.16, 0.03, (0, 0, 0.015), brass, g, path, segments=24)
    P.cylinder("pole", 0.012, 1.45, (0, 0, 0.74), brass, g, path, segments=8)
    P.cylinder("shade", 0.22, 0.28, (0, 0, 1.5), shade, g, path, radius2=0.14, segments=32)
    P.emitter(g, path, "lantern", (0, 0, 1.45))


def _basket(g, path, prop: Prop, recipe: Recipe) -> None:
    wicker = P.material("wicker", "#a87b4a", 0.9)
    P.cylinder("basket", 0.22, 0.32, (0, 0, 0.16), wicker, g, path, radius2=0.26, segments=24)
    P.box("blanket", (0.36, 0.3, 0.14), (0, 0, 0.36), P.material("throw_1", "#5b6e57", 0.95), g, path, bevel=0.06)


def _plant(g, path, prop: Prop, recipe: Recipe) -> None:
    """Potted floor plant (fiddle-leaf style) from seeded leaves."""
    h = (prop.size or (0.6, 0.6, 1.4))[2]
    _potted_plant(g, path, random.Random(prop.seed), (0, 0, 0), h)


def _hanging_plant(g, path, prop: Prop, recipe: Recipe) -> None:
    top = recipe.environment.wall_height + recipe.environment.width / 2 - prop.position[2]
    rope = P.material("rope", "#c8b08a", 0.9)
    P.cylinder("rope", 0.006, min(top, 2.5), (0, 0, min(top, 2.5) / 2 + 0.15), rope, g, path, segments=6)
    _trailing_plant(g, path, random.Random(prop.seed), (0, 0, 0), 0.9)


def _coffee_sign(g, path, prop: Prop, recipe: Recipe) -> None:
    """Round carved sign with a glowing coffee-cup icon (no lettering)."""
    wood = P.material("oak_dark", OAK_DARK, 0.6)
    glow = P.material("sign_glow", "#ffd89a", 0.4, emission=6.0)
    P.cylinder("plaque", 0.35, 0.04, (0, 0.02, 0), wood, g, path, axis="Y", segments=48)
    P.torus("rim", 0.35, 0.015, (0, 0.045, 0), P.material("brass", BRASS, 0.3, metallic=1.0), g, path, axis="Y")
    P.box("cup", (0.22, 0.02, 0.17), (0, 0.05, -0.04), glow, g, path, bevel=0.04)
    P.torus("handle", 0.05, 0.014, (0.13, 0.05, -0.03), glow, g, path, axis="Y")
    P.box("saucer", (0.32, 0.02, 0.025), (0, 0.05, -0.14), glow, g, path, bevel=0.01)
    for k, x in enumerate((-0.05, 0.0, 0.05)):
        P.capsule(f"steam_{k}", 0.01, (x, 0.05, 0.07), (x + 0.02, 0.05, 0.17), glow, g, path)


def _panel(g, path, prop: Prop, recipe: Recipe) -> None:
    """Cream plaster wall panel in an oak frame (behind a bar's cup shelves)."""
    w, d, h = prop.size or (3.0, 0.05, 2.4)
    P.box("plaster", (w, d, h), (0, 0, h / 2), P.material("plaster", "#d8c29c", 0.85), g, path)
    oak = P.material("oak", OAK, 0.55)
    for k, (bw, bh, x, z) in enumerate(((w, 0.08, 0, h - 0.04), (w, 0.1, 0, 0.05), (0.08, h, -w / 2 + 0.04, h / 2), (0.08, h, w / 2 - 0.04, h / 2))):
        P.box(f"frame_{k}", (bw, d + 0.04, bh), (x, 0.02, z), oak, g, path)


def _cup_shelf(g, path, prop: Prop, recipe: Recipe) -> None:
    """Wall shelf of cups and saucers on brass brackets."""
    w, d, _ = prop.size or (1.3, 0.24, 0.035)
    rng = random.Random(prop.seed)
    P.box("board", (w, d, 0.035), (0, 0, 0), P.material("walnut_case", WALNUT, 0.45), g, path)
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    for sx in (-1, 1):
        P.box(f"bracket_{sx}", (0.03, d * 0.8, 0.12), (sx * (w / 2 - 0.12), -0.02, -0.07), brass, g, path)
    cer = P.material("ceramic", CREAM, 0.25)
    tones = [cer, P.material("ceramic_white", "#f6f2ea", 0.2), P.material("ceramic_terracotta", "#b8684a", 0.3)]
    n = max(3, int(w / 0.11))
    for j in range(n):
        x = -w / 2 + 0.08 + j * (w - 0.16) / (n - 1)
        m = tones[rng.randrange(len(tones))] if rng.random() < 0.35 else cer
        r = rng.random()
        if r < 0.3:
            for k in range(rng.randint(3, 6)):
                P.cylinder(f"saucer_{j}_{k}", 0.06, 0.012, (x, 0.02, 0.024 + k * 0.014), m, g, path, segments=16)
        elif r < 0.5:
            # A stack of nested cups.
            for k in range(rng.randint(2, 4)):
                P.cylinder(f"stack_{j}_{k}", 0.04, 0.06, (x, 0.0, 0.048 + k * 0.04), m, g, path, radius2=0.033, segments=14)
        else:
            P.cylinder(f"saucer_{j}", 0.06, 0.01, (x, 0.02, 0.022), m, g, path, segments=16)
            P.cylinder(f"cup_{j}", 0.045, 0.09, (x, 0.02, 0.072), m, g, path, radius2=0.038, segments=14)
            P.torus(f"handle_{j}", 0.025, 0.008, (x + 0.05, 0.02, 0.079), m, g, path, axis="Y")


# ---------------------------------------------------------------- shared dressing pieces


PLANT_GREENS = ["#3d6b3a", "#4f7d42", "#2f5a35", "#5e8a4a"]


def _book_stack(g, path, rng, at, n) -> None:
    x, y, z = at
    for k in range(n):
        bw, bd, bh = rng.uniform(0.16, 0.24), rng.uniform(0.11, 0.17), rng.uniform(0.025, 0.05)
        m = P.material(f"book_{rng.randrange(len(BOOK_COLORS))}", BOOK_COLORS[rng.randrange(len(BOOK_COLORS))], 0.65)
        P.box(f"stack_book_{k}_{rng.randrange(10**6)}", (bw, bd, bh), (x + rng.uniform(-0.015, 0.015), y + rng.uniform(-0.015, 0.015), z + bh / 2), m, g, path)
        z += bh


def _potted_plant(g, path, rng, at, h) -> None:
    x, y, z = at
    pot = P.material(f"pot_{rng.randrange(3)}", ["#b5673f", "#d8d0c0", "#3b4a52"][rng.randrange(3)], 0.6)
    pr = 0.12 + h * 0.06
    P.cylinder(f"pot_{rng.randrange(10**6)}", pr, pr * 1.4, (x, y, z + pr * 0.7), pot, g, path, radius2=pr * 0.75, segments=20)
    bm = bmesh.new()
    leaves = int(10 + h * 14)
    stems: list[tuple[float, float, float]] = []
    for k in range(leaves):
        a = rng.uniform(0, 2 * math.pi)
        f = rng.uniform(0.25, 1.0)
        rad = rng.uniform(0.05, 0.25) * (0.6 + h * 0.4) * (1.1 - f * 0.4)
        cx, cy, cz = x + rad * math.cos(a), y + rad * math.sin(a), z + pr * 1.4 + f * h * 0.85
        size = rng.uniform(0.06, 0.11) * (0.8 + h * 0.3)
        stems.append((cx - 0.6 * size * math.cos(a), cy - 0.6 * size * math.sin(a), cz))
        ret = bmesh.ops.create_uvsphere(bm, u_segments=6, v_segments=4, radius=size)
        from mathutils import Matrix

        bmesh.ops.transform(bm, matrix=Matrix.Translation((cx, cy, cz)) @ Matrix.Rotation(a, 4, "Z") @ Matrix.Diagonal((1.0, 0.45, 0.12, 1.0)) @ Matrix.Rotation(rng.uniform(-0.6, 0.6), 4, "X"), verts=ret["verts"])
    mats = [P.material(f"leaf_{i}", c, 0.6) for i, c in enumerate(PLANT_GREENS)]
    ob = P._link(f"leaves_{rng.randrange(10**6)}", bm, mats[rng.randrange(len(mats))], g, path)
    for p in ob.data.polygons:
        p.use_smooth = True
    # Stems from the soil to each leaf, so no leaf floats when the pot is hidden.
    sm = bmesh.new()
    base = Vector((x, y, z + pr * 1.3))
    for c in stems:
        d = Vector(c) - base
        ret = bmesh.ops.create_cone(sm, cap_ends=False, segments=5, radius1=0.006, radius2=0.004, depth=d.length)
        q = d.to_track_quat("Z", "Y")
        bmesh.ops.transform(sm, matrix=Matrix.Translation(base + d / 2) @ q.to_matrix().to_4x4(), verts=ret["verts"])
    P._link(f"stems_{rng.randrange(10**6)}", sm, P.material("stem", "#4f5a2c", 0.7), g, path)


def _trailing_plant(g, path, rng, at, length) -> None:
    """A pot with vines draping down (pothos style)."""
    from mathutils import Matrix

    x, y, z = at
    pot = P.material("pot_1", "#d8d0c0", 0.6)
    P.cylinder(f"hpot_{rng.randrange(10**6)}", 0.13, 0.16, (x, y, z), pot, g, path, radius2=0.1, segments=20)
    bm = bmesh.new()
    for v in range(9):
        a = rng.uniform(0, 2 * math.pi)
        L = length * rng.uniform(0.4, 1.0)
        steps = int(L / 0.06)
        for k in range(steps):
            f = k / max(steps - 1, 1)
            px = x + math.cos(a) * (0.12 + 0.1 * math.sin(f * 3))
            py = y + math.sin(a) * (0.12 + 0.1 * math.sin(f * 3))
            pz = z + 0.06 - f * L
            ret = bmesh.ops.create_uvsphere(bm, u_segments=5, v_segments=3, radius=rng.uniform(0.035, 0.05))
            bmesh.ops.transform(bm, matrix=Matrix.Translation((px + rng.uniform(-0.03, 0.03), py + rng.uniform(-0.03, 0.03), pz)) @ Matrix.Rotation(rng.uniform(0, 6.28), 4, "Z") @ Matrix.Diagonal((1.0, 0.5, 0.15, 1.0)), verts=ret["verts"])
    for k in range(10):
        a = rng.uniform(0, 2 * math.pi)
        ret = bmesh.ops.create_uvsphere(bm, u_segments=5, v_segments=3, radius=0.07)
        bmesh.ops.transform(bm, matrix=Matrix.Translation((x + 0.08 * math.cos(a), y + 0.08 * math.sin(a), z + 0.1)) @ Matrix.Rotation(a, 4, "Z") @ Matrix.Diagonal((1.0, 0.5, 0.2, 1.0)), verts=ret["verts"])
    ob = P._link(f"vines_{rng.randrange(10**6)}", bm, P.material("leaf_1", PLANT_GREENS[1], 0.6), g, path)
    for p in ob.data.polygons:
        p.use_smooth = True


def _table(g, path, prop: Prop, recipe: Recipe) -> None:
    w, _, h = prop.size or (0.8, 0.8, 0.75)
    oak = P.material("oak", OAK, 0.55)
    iron = P.material("iron", "#2b2723", 0.5, metallic=0.6)
    P.cylinder("top", w / 2, 0.04, (0, 0, h - 0.02), oak, g, path, segments=40)
    P.cylinder("pedestal", 0.04, h - 0.06, (0, 0, (h - 0.06) / 2 + 0.02), iron, g, path, segments=12)
    P.cylinder("foot", 0.25, 0.04, (0, 0, 0.02), iron, g, path, radius2=0.18, segments=24)


def _chair(g, path, prop: Prop, recipe: Recipe) -> None:
    wood = P.material("bentwood", "#5c3a22", 0.5)
    P.cylinder("seat", 0.22, 0.04, (0, 0, 0.46), wood, g, path, segments=24)
    for k, a in enumerate((45, 135, 225, 315)):
        x, y = 0.15 * math.cos(math.radians(a)), 0.15 * math.sin(math.radians(a))
        P.capsule(f"leg_{k}", 0.015, (x * 1.25, y * 1.25, 0.0), (x, y, 0.45), wood, g, path)
    P.torus("back", 0.2, 0.015, (0, -0.2, 0.75), wood, g, path, axis="Y")
    for sx in (-1, 1):
        P.capsule(f"back_post_{sx}", 0.016, (sx * 0.16, -0.17, 0.46), (sx * 0.18, -0.2, 0.75), wood, g, path)


def _candle(g, path, prop: Prop, recipe: Recipe) -> None:
    wax = P.material("wax", "#f4ead2", 0.4)
    flame = P.material("flame", "#ffb24a", 0.4, emission=25.0)
    rng = random.Random(prop.seed)
    n = 1 if "table" in path else 4
    for k in range(n):
        x, y = (0, 0) if n == 1 else (rng.uniform(-0.18, 0.18), rng.uniform(-0.08, 0.08))
        hh = 0.12 if n == 1 else rng.uniform(0.08, 0.22)
        P.cylinder(f"wax_{k}", 0.035, hh, (x, y, hh / 2), wax, g, path, segments=16)
        P.sphere(f"flame_{k}", 0.012, (x, y, hh + 0.02), flame, g, path, scale=(1, 1, 2.0), segments=10)
    P.emitter(g, path, "candle", (0, 0, 0.2))


def _mug(g, path, prop: Prop, recipe: Recipe) -> None:
    cer = P.material("mug", "#d98c5f", 0.35)
    foam = P.material("foam", "#e8d2b0", 0.6)
    P.cylinder("mug", 0.045, 0.09, (0, 0, 0.045), cer, g, path, segments=20)
    P.cylinder("foam", 0.04, 0.005, (0, 0, 0.088), foam, g, path, segments=20)
    P.torus("handle", 0.028, 0.008, (0.055, 0, 0.05), cer, g, path, axis="Y")


def _window_seat(g, path, prop: Prop, recipe: Recipe) -> None:
    w, d, h = prop.size or (1.4, 0.8, 0.5)
    stone = P.material("stone", STONE, 0.85, pattern="stone", pattern_color2=STONE_DARK)
    cushion = P.material("cushion_sage", "#8aa38b", 0.8)
    pillows = [P.material("pillow_a", "#d9a13b", 0.8), P.material("pillow_b", "#c46a4a", 0.8)]
    P.box("base", (w, d, h - 0.12), (0, 0, (h - 0.12) / 2), stone, g, path)
    P.box("cushion", (w - 0.04, d - 0.04, 0.12), (0, 0, h - 0.06), cushion, g, path, bevel=0.04)
    for k, sx in enumerate((-1, 1)):
        P.box(f"pillow_{k}", (0.12, 0.38, 0.34), (sx * (w / 2 - 0.12), 0, h + 0.17), pillows[k], g, path, bevel=0.05)
    P.box("pillow_mid", (0.34, 0.12, 0.3), (-0.15, -d / 2 + 0.16, h + 0.15), P.material("pillow_c", "#e8dcc2", 0.85), g, path, bevel=0.05)
    P.box("throw", (0.5, d - 0.1, 0.035), (0.25, 0.0, h + 0.02), P.material("throw_2", "#a8563c", 0.95), g, path, bevel=0.015)
    rng = random.Random(prop.seed)
    _book_stack(g, path, rng, (-w / 2 + 0.35, 0.15, h), 4)
    P.cylinder("mug", 0.04, 0.085, (0.05, 0.2, h + 0.0425), P.material("mug", "#d98c5f", 0.35), g, path, segments=16)


def _stool(g, path, prop: Prop, recipe: Recipe) -> None:
    h = (prop.size or (0.4, 0.4, 0.76))[2]
    wood = P.material("bentwood", "#5c3a22", 0.5)
    leather = P.material("leather", LEATHER, 0.55)
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    P.cylinder("seat", 0.19, 0.07, (0, 0, h - 0.035), leather, g, path, segments=24)
    for k, a in enumerate((45, 135, 225, 315)):
        x, y = 0.13 * math.cos(math.radians(a)), 0.13 * math.sin(math.radians(a))
        P.capsule(f"leg_{k}", 0.016, (x * 1.4, y * 1.4, 0.0), (x, y, h - 0.07), wood, g, path)
    P.torus("ring", 0.16, 0.01, (0, 0, 0.28), brass, g, path, axis="Z")


def _pastry_case(g, path, prop: Prop, recipe: Recipe) -> None:
    """Glass display case on the bar, two shelves of pastries."""
    w, d, h = prop.size or (0.7, 0.4, 0.45)
    oak = P.material("oak_dark", OAK_DARK, 0.6)
    glass = P.material("case_glass", "#eef3f6", 0.03, alpha=0.15)
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    pastry = [P.material("croissant", "#c98a3e", 0.6), P.material("tart", "#a6413a", 0.5), P.material("bun", "#e0b27a", 0.7), P.material("macaron", "#c7d9a6", 0.6)]
    P.box("base", (w, d, 0.05), (0, 0, 0.025), oak, g, path, bevel=0.01)
    P.box("glass", (w - 0.02, d - 0.02, h - 0.08), (0, 0, 0.05 + (h - 0.08) / 2), glass, g, path)
    P.box("lid", (w, d, 0.03), (0, 0, h - 0.015), oak, g, path, bevel=0.01)
    P.box("shelf", (w - 0.04, d - 0.04, 0.01), (0, 0, 0.05 + (h - 0.08) / 2), brass, g, path)
    rng = random.Random(prop.seed)
    for lvl, z in enumerate((0.05, 0.05 + (h - 0.08) / 2 + 0.005)):
        for k in range(5):
            x = -w / 2 + 0.08 + k * (w - 0.16) / 4
            m = pastry[(k + lvl) % 4]
            P.sphere(f"pastry_{lvl}_{k}", 0.04, (x, rng.uniform(-0.05, 0.05), z + 0.025), m, g, path, scale=(1.3, 1, 0.6), segments=12)


def _cake_dome(g, path, prop: Prop, recipe: Recipe) -> None:
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    glass = P.material("case_glass", "#eef3f6", 0.03, alpha=0.15)
    cake = P.material("cake", "#e8d6b8", 0.6)
    berry = P.material("tart", "#a6413a", 0.5)
    P.cylinder("foot", 0.07, 0.12, (0, 0, 0.06), brass, g, path, radius2=0.03, segments=16)
    P.cylinder("plate", 0.17, 0.015, (0, 0, 0.13), brass, g, path, segments=32)
    P.cylinder("cake", 0.12, 0.1, (0, 0, 0.19), cake, g, path, segments=32)
    for k in range(8):
        a = k * math.pi / 4
        P.sphere(f"berry_{k}", 0.014, (0.09 * math.cos(a), 0.09 * math.sin(a), 0.25), berry, g, path, segments=8)
    P.sphere("dome", 0.165, (0, 0, 0.14), glass, g, path, scale=(1, 1, 1.25))


def _sconce(g, path, prop: Prop, recipe: Recipe) -> None:
    """Two-candle wrought-iron wall sconce, about 0.5 m tall; mounted on its back (local -y)."""
    iron = P.material("iron", "#2b2723", 0.5, metallic=0.6)
    wax = P.material("wax", "#f4ead2", 0.4)
    flame = P.material("flame", "#ffb24a", 0.4, emission=25.0)
    P.box("plate", (0.09, 0.02, 0.36), (0, 0.01, 0), iron, g, path, bevel=0.008)
    P.sphere("finial_top", 0.022, (0, 0.02, 0.2), iron, g, path, segments=10)
    P.sphere("finial_bottom", 0.02, (0, 0.02, -0.2), iron, g, path, scale=(1, 1, 1.6), segments=10)
    P.capsule("arm", 0.012, (0, 0.02, -0.08), (0, 0.15, -0.05), iron, g, path)
    for sx in (-1, 1):
        x = sx * 0.17
        # A scrolled arm out to each side, a drip pan, and a candle.
        P.capsule(f"arm_{sx}", 0.01, (0, 0.15, -0.05), (x, 0.17, 0.0), iron, g, path)
        P.torus(f"scroll_{sx}", 0.035, 0.007, (sx * 0.07, 0.14, -0.08), iron, g, path, axis="Y")
        P.cylinder(f"pan_{sx}", 0.045, 0.012, (x, 0.17, 0.006), iron, g, path, segments=16)
        P.cylinder(f"candle_{sx}", 0.02, 0.15, (x, 0.17, 0.087), wax, g, path, segments=12)
        P.sphere(f"flame_{sx}", 0.011, (x, 0.17, 0.18), flame, g, path, scale=(1, 1, 2.2), segments=10)
    # One light between the flames, a hand's width off the wall, so the stone around it glows.
    P.emitter(g, path, "sconce", (0, 0.16, 0.17))


def _mantel_clock(g, path, prop: Prop, recipe: Recipe) -> None:
    """Brass-trimmed walnut bracket clock with an arched top and a cream dial facing +y."""
    walnut = P.material("walnut", "#4a2c1a", 0.35)
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    dial = P.material("dial", "#efe4c8", 0.5)
    ink = P.material("ink", "#1d1712", 0.6)
    P.box("base", (0.24, 0.12, 0.03), (0, 0, 0.015), walnut, g, path, bevel=0.005)
    P.box("case", (0.2, 0.1, 0.22), (0, 0, 0.14), walnut, g, path, bevel=0.008)
    P.cylinder("arch", 0.1, 0.1, (0, 0, 0.25), walnut, g, path, axis="Y", segments=24)
    P.sphere("finial", 0.018, (0, 0, 0.37), brass, g, path, segments=10)
    for sx in (-1, 1):
        P.sphere(f"foot_{sx}", 0.015, (sx * 0.1, 0.04, 0.0), brass, g, path, segments=8)
    P.torus("bezel", 0.07, 0.008, (0, 0.055, 0.22), brass, g, path, axis="Y")
    P.cylinder("dial", 0.068, 0.006, (0, 0.053, 0.22), dial, g, path, axis="Y", segments=32)
    P.box("hour_hand", (0.008, 0.004, 0.04), (0.008, 0.059, 0.235), ink, g, path)
    P.box("minute_hand", (0.055, 0.004, 0.006), (-0.024, 0.059, 0.222), ink, g, path)
    for k in range(12):
        a = k * math.pi / 6
        P.box(f"tick_{k}", (0.006, 0.003, 0.006), (0.056 * math.sin(a), 0.058, 0.22 + 0.056 * math.cos(a)), ink, g, path)


def _candlestick(g, path, prop: Prop, recipe: Recipe) -> None:
    """Brass candlestick with a lit taper (practical: candle)."""
    brass = P.material("brass", BRASS, 0.3, metallic=1.0)
    wax = P.material("wax", "#f4ead2", 0.4)
    flame = P.material("flame", "#ffb24a", 0.4, emission=25.0)
    P.cylinder("foot", 0.06, 0.02, (0, 0, 0.01), brass, g, path, segments=24, radius2=0.045)
    P.sphere("knop", 0.025, (0, 0, 0.06), brass, g, path, segments=12)
    P.cylinder("stem", 0.014, 0.14, (0, 0, 0.14), brass, g, path, segments=12, radius2=0.018)
    P.cylinder("pan", 0.035, 0.01, (0, 0, 0.215), brass, g, path, segments=20)
    P.cylinder("taper", 0.012, 0.2, (0, 0, 0.32), wax, g, path, segments=12)
    P.sphere("flame", 0.01, (0, 0, 0.435), flame, g, path, scale=(1, 1, 2.2), segments=10)
    P.emitter(g, path, "candle", (0, 0, 0.44))


CHALK_FONTS = ("/System/Library/Fonts/Supplemental/Chalkduster.ttf", "/Library/Fonts/Chalkduster.ttf")


def _chalk_font():
    for f in CHALK_FONTS:
        try:
            return bpy.data.fonts.load(f, check_existing=True)
        except RuntimeError:
            continue
    return None  # Blender's built-in font


def _chalkboard(g, path, prop: Prop, recipe: Recipe) -> None:
    """Slate board with the recipe's text as real Blender text objects (5:4:4b)."""
    w, d, h = prop.size or (1.0, 0.05, 1.3)
    oak = P.material("oak", OAK, 0.55)
    slate = P.material("slate", "#2c2a28", 0.9)
    chalk = P.material("chalk", "#eeeae0", 0.95, emission=0.15)
    P.box("frame", (w + 0.08, d, h + 0.08), (0, 0, h / 2), oak, g, path, bevel=0.01)
    P.box("slate", (w, 0.01, h), (0, d / 2 + 0.004, h / 2), slate, g, path)
    lines = prop.text or [""]
    font = _chalk_font()
    margin = 0.07 * w
    line_h = (h - 2 * margin) / max(len(lines), 4)
    y = h - margin - line_h * 0.8
    for i, line in enumerate(lines):
        heading = i == 0 or line.isupper()
        cu = bpy.data.curves.new(f"{path}.text{i}", "FONT")
        cu.body = line
        if font:
            cu.font = font
        cu.size = line_h * (0.8 if heading else 0.62)
        cu.align_x = "CENTER" if heading else "LEFT"
        ob = bpy.data.objects.new(f"{path}.text{i}", cu)
        bpy.context.scene.collection.objects.link(ob)
        ob.parent = g
        ob.data.materials.append(chalk)
        ob.rotation_euler = (math.pi / 2, 0, math.pi)  # text reads correctly from the board's front (+y)
        bpy.context.view_layer.update()
        width = ob.dimensions.x
        maxw = w - 2 * margin
        if width > maxw:  # shrink long lines to fit the board
            cu.size *= maxw / width
        ob.location = (0 if heading else w / 2 - margin, d / 2 + 0.012, y)  # local +x is the viewer's left
        P.tag(ob, path, dma_text=line)
        y -= line_h


_BUILDERS = {
    "chalkboard": _chalkboard,
    "bookshelf": _bookshelf,
    "ladder": _ladder,
    "fireplace": _fireplace,
    "armchair": _armchair,
    "rug": _rug,
    "bar": _bar,
    "espresso_machine": _espresso_machine,
    "lantern": _lantern,
    "pendant_lamp": _pendant,
    "table": _table,
    "chair": _chair,
    "candle": _candle,
    "mug": _mug,
    "window_seat": _window_seat,
    "stool": _stool,
    "pastry_case": _pastry_case,
    "cake_dome": _cake_dome,
    "sconce": _sconce,
    "mantel_clock": _mantel_clock,
    "candlestick": _candlestick,
    "chandelier": _chandelier,
    "sofa": _sofa,
    "ottoman": _ottoman,
    "side_table": _side_table,
    "floor_lamp": _floor_lamp,
    "basket": _basket,
    "plant": _plant,
    "hanging_plant": _hanging_plant,
    "coffee_sign": _coffee_sign,
    "panel": _panel,
    "cup_shelf": _cup_shelf,
}


# ---------------------------------------------------------------- characters


def build_character(path: str, ch: Character) -> None:
    """Capsule-proportioned placeholder, seated, facing +y (5:4:7c dials)."""
    g = P.root(path, ch.position, ch.rotation_deg)
    skin_c, outfit_c, hair_c = (ch.palette + ["#e8a87c", "#8aa38b", "#3a2a20"][len(ch.palette) :])[:3]
    skin = P.material(f"{path}.skin", skin_c, 0.55)
    outfit = P.material(f"{path}.outfit", outfit_c, 0.8)
    hair = P.material(f"{path}.hair", hair_c, 0.6)
    pants = P.material(f"{path}.pants", "#3b3430", 0.8)
    white = P.material("eye_white", "#f6f3ee", 0.2)
    pupil = P.material("eye_pupil", "#1a1410", 0.1)

    H = ch.height
    head_r = H * ch.head_ratio / 2
    seat = 0.48
    torso_len = H * (1 - ch.head_ratio) * 0.42
    body_r = 0.11 + 0.04 * (H - 1.0)
    hip = (0, -0.02, seat + body_r * 0.6)
    neck = (0, -0.04, seat + body_r * 0.6 + torso_len)
    P.capsule("torso", body_r, hip, neck, outfit, g, path)
    head_c = (0, 0.0, neck[2] + head_r * 0.95)
    P.sphere("head", head_r, head_c, skin, g, path)
    P.sphere("hair", head_r * 1.06, (0, -head_r * 0.12, head_c[2] + head_r * 0.12), hair, g, path, scale=(1.02, 1.0, 0.92))
    eye_r = head_r * 0.17 * ch.eye_scale
    for sx in (-1, 1):
        ex, ey, ez = sx * head_r * 0.36, head_r * 0.86, head_c[2] - head_r * 0.02
        P.sphere(f"eye_{sx}", eye_r, (ex, ey, ez), white, g, path, scale=(1, 0.6, 1.15))
        P.sphere(f"pupil_{sx}", eye_r * 0.55, (ex, ey + eye_r * 0.45, ez - eye_r * 0.05), pupil, g, path, scale=(1, 0.5, 1.15))
        # legs: thighs forward, shins down
        thigh = 0.26 * H
        knee = (sx * 0.09, thigh, seat + 0.04)
        P.capsule(f"thigh_{sx}", 0.065, (sx * 0.09, 0.0, seat + 0.05), knee, pants, g, path)
        P.capsule(f"shin_{sx}", 0.055, knee, (sx * 0.09, thigh + 0.06, 0.06), pants, g, path)
        P.sphere(f"shoe_{sx}", 0.06, (sx * 0.09, thigh + 0.11, 0.04), pants, g, path, scale=(0.9, 1.5, 0.6))
        # arms: shoulders to hands resting at the mug on the table edge
        sh = (sx * (body_r + 0.03), -0.04, neck[2] - 0.06)
        elbow = (sx * (body_r + 0.06), 0.14, neck[2] - 0.24)
        hand = (sx * 0.05, 0.36, 0.8)
        P.capsule(f"upper_arm_{sx}", 0.045, sh, elbow, outfit, g, path)
        P.capsule(f"fore_arm_{sx}", 0.04, elbow, hand, outfit, g, path)
        P.sphere(f"hand_{sx}", 0.045, hand, skin, g, path)
    P.sphere("nose", head_r * 0.1, (0, head_r * 0.98, head_c[2] - head_r * 0.2), skin, g, path)


# ---------------------------------------------------------------- generated characters

_SEAT_HEIGHT = 0.47


def import_character(path: str, ch: Character, glb) -> None:
    """Import a generated, rigged character and pose it from the recipe (5:4:7a, 5:4:7c)."""
    before = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=str(glb))
    new = [o for o in bpy.data.objects if o not in before]
    if any(o.type == "ARMATURE" for o in new):
        # Meshy GLBs carry an unskinned helper sphere; keep only skinned meshes and the rig.
        for o in [o for o in new if o.type == "MESH" and not any(m.type == "ARMATURE" for m in o.modifiers)]:
            new.remove(o)
            bpy.data.objects.remove(o, do_unlink=True)
    g = P.root(path, ch.position, ch.rotation_deg)
    tops = [o for o in new if o.parent is None]
    for o in new:
        P.tag(o, path)
    arm = next((o for o in new if o.type == "ARMATURE"), None)
    # glTF is +Y up and faces +Z in its own space; the importer converts to Blender's
    # Z-up, so the character faces -Y. Turn it to face the kit's local +Y.
    holder = bpy.data.objects.new(f"{path}.holder", None)
    bpy.context.scene.collection.objects.link(holder)
    holder.parent = g
    for o in tops:
        o.parent = holder
    bpy.context.view_layer.update()
    lo, hi = _bounds(new)
    height = hi.z - lo.z
    s = ch.height / height if height > 0 else 1.0
    holder.scale = (s, s, s)
    holder.rotation_euler = (0, 0, math.pi)
    bpy.context.view_layer.update()
    lo, hi = _bounds(new)
    holder.location.z -= lo.z - g.matrix_world.translation.z
    if ch.material_hints:
        done = {}
        for o in new:
            if o.type != "MESH":
                continue
            for i, m in enumerate(o.data.materials):
                if m is None:
                    continue
                if m.name not in done:
                    m2 = m.copy()
                    _apply_finishes(m2, None, ch.material_hints)
                    done[m.name] = m2
                o.data.materials[i] = done[m.name]
    if arm is not None and ch.pose.startswith("seated"):
        _pose_seated(arm, holder, g, new)
    if arm is not None:
        _pose_arms(arm, g, seated=ch.pose.startswith("seated"))


def _bounds(objs):
    from mathutils import Vector

    pts = [o.matrix_world @ Vector(c) for o in objs if o.type == "MESH" for c in o.bound_box]
    lo = Vector((min(p.x for p in pts), min(p.y for p in pts), min(p.z for p in pts)))
    hi = Vector((max(p.x for p in pts), max(p.y for p in pts), max(p.z for p in pts)))
    return lo, hi


def _aim(arm, pb, d_world) -> None:
    """Rotate a pose bone so its length axis points along a world direction."""
    bpy.context.view_layer.update()
    m = pb.matrix.copy()
    d = (arm.matrix_world.to_3x3().inverted() @ d_world).normalized()
    q = m.to_3x3().col[1].normalized().rotation_difference(d)
    new = (q.to_matrix() @ m.to_3x3()).to_4x4()
    new.translation = m.translation
    pb.matrix = new
    bpy.context.view_layer.update()


def _pose_arms(arm, g, seated: bool) -> None:
    """Out of A-pose: arms at the sides when standing, forearms on the table when seated.

    Directions are in the character's frame (faces +Y, its left is -X), so the
    pose holds for any rig whose arm bones run shoulder to hand.
    """
    from mathutils import Vector

    rot = g.matrix_world.to_3x3()
    for side, s in (("left", -1), ("right", 1)):
        upper = _find(arm, f"{side}arm", f"upperarm_{side[0]}", f"{side}upperarm")
        fore = _find(arm, f"{side}forearm", f"lowerarm_{side[0]}", f"{side}lowerarm")
        if seated:
            dirs = ((upper, (s * 0.18, 0.32, -0.93)), (fore, (-s * 0.3, 0.95, 0.04)))
        else:
            dirs = ((upper, (s * 0.14, 0.04, -1.0)), (fore, (s * 0.04, 0.2, -1.0)))
        for pb, d in dirs:
            if pb is not None:
                _aim(arm, pb, rot @ Vector(d).normalized())
        if seated:
            # Wrap the fingers around the mug: a point on the table in front of the character.
            target = g.matrix_world @ Vector((0.0, 0.62, 0.84))
            _curl_fingers(arm, side, target)


FINGER_CURL = {"Thumb": (15, 20, 15), "Index": (35, 45, 30), "Middle": (40, 50, 30), "Ring": (45, 50, 30), "Pinky": (50, 50, 30)}


def _curl_fingers(arm, side: str, target) -> None:
    """Curl each finger chain toward a target (5:4:7c): rotate every joint about the hand's knuckle line,
    choosing the direction that brings the fingertip closer to the target."""
    from mathutils import Matrix

    side_c = side.capitalize()
    pb = {b.name.split(":")[-1]: b for b in arm.pose.bones}
    i1, p1 = pb.get(f"{side_c}HandIndex1"), pb.get(f"{side_c}HandPinky1")
    if i1 is None or p1 is None:
        return  # a rig without finger bones keeps its mitten hands
    mw = arm.matrix_world
    bpy.context.view_layer.update()
    knuckles = (mw @ p1.head - mw @ i1.head).normalized()
    inv = mw.inverted()
    for finger, angles in FINGER_CURL.items():
        chain = [pb.get(f"{side_c}Hand{finger}{k}") for k in (1, 2, 3)]
        if any(b is None for b in chain):
            continue

        def tip():
            bpy.context.view_layer.update()
            return mw @ chain[-1].tail

        for b, deg in zip(chain, angles):
            best = None
            for sign in (1, -1):
                saved = b.matrix.copy()
                head = b.matrix.translation.copy()
                axis = (inv.to_3x3() @ knuckles).normalized()
                r = Matrix.Rotation(math.radians(sign * deg), 4, axis)
                b.matrix = Matrix.Translation(head) @ r @ Matrix.Translation(-head) @ saved
                d = (tip() - target).length
                if best is None or d < best[0]:
                    best = (d, b.matrix.copy())
                b.matrix = saved
                bpy.context.view_layer.update()
            b.matrix = best[1]
            bpy.context.view_layer.update()


def _find(arm, *names):
    low = {b.name.lower(): b for b in arm.pose.bones}
    for n in names:
        for k, b in low.items():
            if k.endswith(n):
                return b
    return None


def _pose_seated(arm, holder, g, objs) -> None:
    """Bend hips and knees about 90 degrees and sit the pelvis on the chair."""
    from mathutils import Euler

    bones = {b.name for b in arm.pose.bones}
    arm["dma_bones"] = ",".join(sorted(bones))
    for side in ("left", "right"):
        up = _find(arm, f"{side}upleg", f"{side}_upleg", f"{side}thigh", f"thigh_{side[0]}", f"upperleg_{side[0]}", f"{side}upperleg")
        knee = _find(arm, f"{side}leg", f"{side}_leg", f"{side}calf", f"calf_{side[0]}", f"lowerleg_{side[0]}", f"{side}lowerleg", f"{side}shin")
        if up is not None:
            up.rotation_mode = "XYZ"
            up.rotation_euler = Euler((math.radians(-90), 0, 0))
        if knee is not None:
            knee.rotation_mode = "XYZ"
            knee.rotation_euler = Euler((math.radians(90), 0, 0))
    bpy.context.view_layer.update()
    hips = _find(arm, "hips", "pelvis", "root")
    if hips is not None:
        z = (arm.matrix_world @ hips.head).z
        holder.location.z += _SEAT_HEIGHT + 0.05 - (z - g.matrix_world.translation.z)
