"""Seeded set dressing for the kit shell: art, banners, shelves, plants, bar clutter.

Implements 5:4:5a, 5:4:12a. Everything here hangs off `environment.dressing`:
`density` scales every group (0 leaves the bare kit, 1 is target-look busy) and
each group has its own toggle, so the whole pass is tweakable from the recipe.
Positions are derived from the shell (walls, windows, vault ribs) and the props
already in the recipe, so moving a window or table moves its dressing with it.
"""

from __future__ import annotations

import math
import random

import bmesh
import bpy
from mathutils import Matrix

from ..recipe import Recipe
from . import kit as K
from . import prims as P

PATH = "environment.dressing"

FRAME_COLORS = ["#b08d3c", "#2b211b", "#4e3020", "#1c1c1c"]
PALETTES = [
    ("#30405e", "#c98f6a", "#efd7a8"),  # dusk landscape
    ("#2f4a3a", "#7d9a6a", "#e3dcc0"),  # forest
    ("#5a2e2e", "#c0563c", "#f2c27a"),  # warm abstract
    ("#283a4f", "#6d8fb4", "#dfe8f0"),  # winter sea
    ("#3e2f4f", "#9a6a8c", "#f0c9b4"),  # violet evening
    ("#4a3b22", "#b38a4a", "#efe2c0"),  # wheat field
    ("#1f2f2c", "#4f7d6a", "#c9d8b0"),  # botanical
    ("#6a4a2a", "#c9a46a", "#f6ecd6"),  # sepia portrait
]


def dress(recipe: Recipe) -> None:
    d = recipe.environment.dressing
    if d.density <= 0:
        return
    rng = random.Random(d.seed)
    root = P.root(PATH, (0, 0, 0))
    D = _Ctx(recipe, root, rng, d.density)
    if d.art:
        D.art()
    if d.banners:
        D.banners()
    if d.wall_shelves:
        D.wall_shelves()
    if d.clock:
        D.clock()
    if d.hanging_plants:
        D.hanging_plants()
    if d.potted_plants:
        D.potted_plants()
    if d.bar_dressing:
        D.bar()
    if d.book_stacks:
        D.book_stacks()
    if d.snowfall:
        D.snowfall()


class _Ctx:
    def __init__(self, recipe: Recipe, root, rng: random.Random, density: float):
        self.r = recipe
        self.env = recipe.environment
        self.root = root
        self.rng = rng
        self.density = density
        e = self.env
        self.L, self.W, self.H = e.length, e.width, e.wall_height
        from ..props import painting_images

        self.paintings = painting_images(recipe)
        self.rng.shuffle(self.paintings)
        self._next_painting = 0

    def library(self, kind: str) -> list:
        """Generated meshes of `library` props of this kind, for instancing (5:4:5a)."""
        from ..props import generated_glb

        out = []
        for pid, p in self.r.props.items():
            if p.kind == kind and "library" in p.tags:
                glb = generated_glb(self.r, pid)
                if glb is not None:
                    out.append(glb)
        return out

    def _instance(self, name: str, glb, at, height: float) -> None:
        g = P.root(f"{PATH}.{name}", at, self.rng.uniform(0, 360))
        K.place_generated(g, f"{PATH}.{name}", glb, height)

    def n(self, base: int) -> int:
        return max(0, round(base * self.density))

    def keep(self) -> bool:
        """Thin out optional pieces when density < 1."""
        return self.rng.random() < min(1.0, self.density)

    # ------------------------------------------------------------ walls

    def _wall_point(self, wall: str, u: float, z: float, off: float):
        L, W = self.L, self.W
        if wall == "N":
            return (u, W / 2 - off, z)
        if wall == "S":
            return (u, -W / 2 + off, z)
        if wall == "W":
            return (-L / 2 + off, u, z)
        return (L / 2 - off, u, z)

    def _flat(self, name, wall, u, z, w, h, depth, off, mat, bevel=0.0):
        size = (w, depth, h) if wall in ("N", "S") else (depth, w, h)
        return P.box(name, size, self._wall_point(wall, u, z, off), mat, self.root, PATH, bevel=bevel)

    def _free_spans(self) -> list[tuple[float, float]]:
        """Stretches of the window wall clear of window surrounds."""
        e = self.env
        half = e.window_width / 2 + e.window_surround + 0.2
        cuts = [(x - half, x + half) for x in e.windows]
        for p in self.r.props.values():
            if p.kind == "fireplace" and p.position[1] > self.W / 2 - 1.0:
                fw = (p.size or (2.4, 0.8, 2.6))[0] / 2 + 0.35
                cuts.append((p.position[0] - fw, p.position[0] + fw))
            if p.kind in ("bookshelf", "panel") and p.position[1] > self.W / 2 - 0.8:
                bw = (p.size or (4.6, 0.45, 4.3))[0] / 2 + 0.1
                cuts.append((p.position[0] - bw, p.position[0] + bw))
        cuts.sort()
        spans, at = [], -self.L / 2 + 0.2
        for a, b in cuts:
            if a - at > 0.3:
                spans.append((at, a))
            at = max(at, b)
        if self.L / 2 - 0.2 - at > 0.3:
            spans.append((at, self.L / 2 - 0.2))
        return spans

    def _shelved(self, wall: str) -> bool:
        """True when a bookshelf stands against this end wall."""
        sx = 1 if wall == "E" else -1
        return any(p.kind == "bookshelf" and sx * p.position[0] > self.L / 2 - 0.8 for p in self.r.props.values())

    def art(self) -> None:
        regions = [("N", a, b, 1.35, 3.6) for a, b in self._free_spans() if b - a > 1.0]
        regions += [("W", 0.3, 3.4, 1.15, 3.3), ("W", -3.3, -0.6, 1.45, 3.3)]
        if not self._shelved("E"):
            regions += [("E", 1.6, 3.6, 1.3, 3.4), ("E", -3.6, -1.6, 1.3, 3.4)]
        for i, reg in enumerate(regions):
            self._gallery(i, *reg)

    def _gallery(self, gi, wall, u0, u1, z0, z1) -> None:
        rng = self.rng
        zc = (z0 + z1) / 2
        u = u0 + 0.05
        k = 0
        while u < u1 - 0.3:
            fw = rng.uniform(0.3, min(0.85, u1 - u))
            if fw < 0.28:
                break
            col_h = 0.0
            stack = 2 if (fw < 0.5 and rng.random() < 0.6) else 1
            heights = [rng.uniform(0.32, 0.55) if stack == 2 else rng.uniform(0.45, min(1.0, z1 - z0)) for _ in range(stack)]
            col_h = sum(heights) + 0.12 * (stack - 1)
            z = zc + col_h / 2 + rng.uniform(-0.12, 0.12)
            for fh in heights:
                if self.keep():
                    self._frame(f"art_{gi}_{k}", wall, u + fw / 2, z - fh / 2, fw, fh)
                z -= fh + 0.12
                k += 1
            u += fw + rng.uniform(0.1, 0.18)

    def _frame(self, name, wall, u, z, w, h) -> None:
        rng = self.rng
        border = rng.uniform(0.035, 0.07)
        fm = P.material(f"frame_{rng.randrange(len(FRAME_COLORS))}", FRAME_COLORS[rng.randrange(len(FRAME_COLORS))], 0.4, metallic=0.5 if rng.random() < 0.3 else 0.0)
        self._flat(f"{name}_frame", wall, u, z, w, h, 0.04, 0.02, fm, bevel=0.008)
        if self.paintings:
            img = self.paintings[self._next_painting % len(self.paintings)]
            self._next_painting += 1
            ob = self._flat(f"{name}_canvas", wall, u, z, w - 2 * border, h - 2 * border, 0.044, 0.024, _image_mat(img))
            _project_uv(ob, wall)
            return
        canvas = _painting(rng.randrange(len(PALETTES)))
        self._flat(f"{name}_canvas", wall, u, z, w - 2 * border, h - 2 * border, 0.044, 0.024, canvas)

    def banners(self) -> None:
        rng = self.rng
        cloth = [P.material("banner_red", "#7a2a26", 0.9), P.material("banner_blue", "#2c3d5e", 0.9), P.material("banner_green", "#2f4a3a", 0.9)]
        gold = P.material("banner_gold", "#c9a14a", 0.6)
        rod = P.material("iron", "#2b2723", 0.5, metallic=0.6)
        # A large tapestry high on the west end wall.
        self._flat("tapestry_rod", "W", -0.2, 5.35, 2.2, 0.04, 0.04, 0.08, rod)
        self._flat("tapestry", "W", -0.2, 4.45, 1.9, 1.75, 0.02, 0.05, cloth[1])
        self._flat("tapestry_field", "W", -0.2, 4.5, 1.6, 1.4, 0.022, 0.052, cloth[0])
        self._flat("tapestry_emblem", "W", -0.2, 4.55, 0.5, 0.6, 0.024, 0.054, gold, bevel=0.05)
        # Narrow heraldic banners high on the east end wall (above the shelves if any).
        for k, u in enumerate((-2.6, 2.6)):
            if not self.keep():
                continue
            c = cloth[(k + 2) % 3]
            if self._shelved("E"):
                continue
            self._flat(f"banner_rod_{k}", "E", u, 5.3, 0.8, 0.035, 0.035, 0.08, rod)
            self._flat(f"banner_{k}", "E", u, 4.55, 0.65, 1.45, 0.02, 0.05, c)
            self._flat(f"banner_stripe_{k}", "E", u, 4.55, 0.12, 1.45, 0.022, 0.052, gold)

    def wall_shelves(self) -> None:
        rng = self.rng
        wood = P.material("oak", K.OAK, 0.55)
        for k, z in enumerate((1.75, 2.25)):
            self._flat(f"wshelf_W_{k}", "W", -2.5, z, 1.4, 0.035, 0.24, 0.12, wood)
            self._shelf_items("W", -2.5, z + 0.02, 1.4, 0.12)
        # Narrow tiered shelves in the west span of the window wall.
        spans = self._free_spans()
        if spans:
            a, b = spans[0]
            u, w = (a + b) / 2, min(0.7, b - a - 0.1)
            for k, z in enumerate((1.4, 1.9, 2.4)):
                self._flat(f"wshelf_N_{k}", "N", u, z, w, 0.035, 0.22, 0.11, wood)
                self._shelf_items("N", u, z + 0.02, w, 0.11)

    def _shelf_items(self, wall, uc, z, width, off) -> None:
        rng = self.rng
        u = uc - width / 2 + 0.06
        while u < uc + width / 2 - 0.08:
            kind = rng.random()
            if kind < 0.4 and self.keep():
                w = rng.uniform(0.12, 0.25)
                self._books_upright(wall, u, z, w, off)
                u += w + 0.04
            elif kind < 0.6 and self.keep():
                x, y, _ = self._wall_point(wall, u + 0.06, z, off)
                K._potted_plant(self.root, PATH, rng, (x, y, z), 0.35)
                u += 0.2
            elif kind < 0.85 and self.keep():
                x, y, _ = self._wall_point(wall, u + 0.04, z, off)
                jar = P.material("jar_glass", "#cfe0d8", 0.1, alpha=0.35)
                hh = rng.uniform(0.1, 0.18)
                P.cylinder(f"jar_{rng.randrange(10**6)}", 0.045, hh, (x, y, z + hh / 2), jar, self.root, PATH, segments=14)
                P.cylinder(f"jar_fill_{rng.randrange(10**6)}", 0.04, hh * 0.6, (x, y, z + hh * 0.3), P.material("beans", "#3b2416", 0.7), self.root, PATH, segments=12)
                u += 0.12
            else:
                x, y, _ = self._wall_point(wall, u + 0.04, z, off)
                P.cylinder(f"cup_{rng.randrange(10**6)}", 0.045, 0.09, (x, y, z + 0.045), P.material("ceramic", K.CREAM, 0.3), self.root, PATH, segments=12)
                u += 0.12

    def _books_upright(self, wall, u0, z, width, off) -> None:
        rng = self.rng
        u = u0
        while u < u0 + width:
            bw, bh = rng.uniform(0.025, 0.05), rng.uniform(0.16, 0.26)
            m = P.material(f"book_{rng.randrange(len(K.BOOK_COLORS))}", K.BOOK_COLORS[rng.randrange(len(K.BOOK_COLORS))], 0.65)
            self._flat(f"sbook_{rng.randrange(10**6)}", wall, u + bw / 2, z + bh / 2, bw, bh, 0.15, off, m)
            u += bw + 0.003

    def clock(self) -> None:
        brass = P.material("brass", K.BRASS, 0.3, metallic=1.0)
        face = P.material("clock_face", "#efe3c8", 0.5)
        dark = P.material("iron", "#2b2723", 0.5, metallic=0.6)
        x, y, z = self._wall_point("W", -0.9, 2.75, 0.04)
        P.cylinder("clock_rim", 0.32, 0.06, (x, y, z), brass, self.root, PATH, axis="X", segments=48)
        P.cylinder("clock_face", 0.28, 0.065, (x + 0.002, y, z), face, self.root, PATH, axis="X", segments=48)
        for k in range(12):
            a = 2 * math.pi * k / 12
            P.box(f"clock_tick_{k}", (0.07, 0.012, 0.035), (x + 0.035, y + 0.24 * math.cos(a), z + 0.24 * math.sin(a)), dark, self.root, PATH)
        P.box("clock_hour", (0.07, 0.016, 0.14), (x + 0.04, y + 0.03, z + 0.05), dark, self.root, PATH)
        P.box("clock_minute", (0.07, 0.19, 0.012), (x + 0.042, y - 0.09, z + 0.01), dark, self.root, PATH)

    # ------------------------------------------------------------ plants

    def hanging_plants(self) -> None:
        rng, e = self.rng, self.env
        R = self.W / 2 - 0.2
        rope = P.material("rope", "#c8b08a", 0.9)
        n_ribs = int(self.L // e.rib_spacing)
        ribs = [-n_ribs * e.rib_spacing / 2 + k * e.rib_spacing for k in range(n_ribs + 1)]
        ribs = [x for x in ribs if abs(x) < self.L / 2 - 0.2]
        spots = [(x, sy * 2.7) for x in ribs for sy in (-1, 1)]
        rng.shuffle(spots)
        lib = self.library("hanging_plant")
        for k, (x, y) in enumerate(spots[: self.n(len(spots))]):
            ztop = self.H + math.sqrt(R * R - y * y)
            z = max(3.7, ztop - rng.uniform(1.2, 2.2))
            if lib:
                h = rng.uniform(0.7, 1.0)
                P.cylinder(f"hang_rope_{k}", 0.006, ztop - z, (x, y, (z + ztop) / 2), rope, self.root, PATH, segments=6)
                self._instance(f"hanging_plant_{k}", lib[k % len(lib)], (x, y, z - h), h)
                continue
            P.cylinder(f"hang_rope_{k}", 0.006, ztop - z, (x, y, (z + ztop) / 2), rope, self.root, PATH, segments=6)
            K._trailing_plant(self.root, PATH, rng, (x, y, z), rng.uniform(0.6, 1.1))
        # Trailing plants on the bookshelf crowns, spilling down the books.
        shelves = [p for p in self.r.props.values() if p.kind == "bookshelf"]
        for p in shelves:
            w, dd, h = p.size or (4.6, 0.45, 4.3)
            for k in range(self.n(2)):
                x = p.position[0] + (k - 0.5) * w * 0.55 + rng.uniform(-0.2, 0.2)
                K._trailing_plant(self.root, PATH, rng, (x, p.position[1] + 0.05, h + 0.08), rng.uniform(0.7, 1.3))

    def potted_plants(self) -> None:
        rng, e = self.rng, self.env
        L, W = self.L, self.W
        floor = [(-L / 2 + 0.45, W / 2 - 0.45), (L / 2 - 0.45, W / 2 - 0.45), (-L / 2 + 0.45, 1.6), (-1.9, -3.2), (L / 2 - 0.5, -3.3)]
        lib = self.library("plant")
        for k, (x, y) in enumerate(floor[: self.n(len(floor))]):
            if lib:
                self._instance(f"floor_plant_{k}", lib[k % len(lib)], (x, y, 0), rng.uniform(1.1, 1.6))
            else:
                K._potted_plant(self.root, PATH, rng, (x, y, 0), rng.uniform(1.0, 1.6))
        # Small pots on window sills, inside the reveal.
        for i, x in enumerate(e.windows):
            if self.keep():
                dx = rng.choice((-1, 1)) * (e.window_width / 2 - 0.18)
                K._potted_plant(self.root, PATH, rng, (x + dx, W / 2 + 0.15, e.window_sill), 0.35)

    # ------------------------------------------------------------ bar

    def bar(self) -> None:
        """Cup shelves and sign on the wall behind the bar, clutter on the bar, jars on the back counter.

        Works in the bar's own frame (front faces local +y), so it follows the bar anywhere.
        """
        rng = self.rng
        bar = next((p for p in self.r.props.values() if p.kind == "bar"), None)
        if bar is None:
            return
        bx, by, _ = bar.position
        w, dd, h = bar.size or (3.6, 0.7, 1.05)
        a = math.radians(bar.rotation_deg)
        ca, sa = math.cos(a), math.sin(a)

        flip = -1.0 if bar.mirror else 1.0

        def at(lx, ly, z):
            lx *= flip
            return (bx + lx * ca - ly * sa, by + lx * sa + ly * ca, z)

        back = (sa, -ca)  # local -y in world
        if abs(back[0]) > abs(back[1]):
            wall_dist = (math.copysign(self.L / 2, back[0]) - bx) / back[0]
        else:
            wall_dist = (math.copysign(self.W / 2, back[1]) - by) / back[1]
        shelf_ly = -(wall_dist - 0.55)  # just in front of a bookshelf on that wall
        rot = bar.rotation_deg
        wood = P.material("oak", K.OAK, 0.55)
        cer = P.material("ceramic", K.CREAM, 0.3)
        x0, x1 = -w / 2 + 0.1, -w / 2 + 1.7
        placed = {p.kind for p in self.r.props.values()}
        for k, z in enumerate(() if "cup_shelf" in placed else (1.45, 1.85)):
            g = P.root(f"{PATH}.cup_shelf_{k}", at((x0 + x1) / 2, shelf_ly, z), rot)
            P.box("board", (x1 - x0, 0.24, 0.035), (0, 0, 0), wood, g, f"{PATH}.cup_shelf_{k}")
            for j in range(self.n(9)):
                lx = -(x1 - x0) / 2 + 0.1 + j * (x1 - x0 - 0.2) / 8
                P.cylinder(f"cup_{j}", 0.045, 0.09, (lx, 0, 0.06), cer, g, f"{PATH}.cup_shelf_{k}", segments=12)
        if "coffee_sign" not in placed:
            sign = P.root(f"{PATH}.coffee_sign", at((x0 + x1) / 2, shelf_ly + 0.1, 2.55), rot)
            K._coffee_sign(sign, f"{PATH}.coffee_sign", None, self.r)
        top = h
        glass = P.material("jar_glass", "#cfe0d8", 0.1, alpha=0.35)
        for k in range(self.n(3)):
            for j in range(4):
                P.cylinder(f"stack_cup_{k}_{j}", 0.045, 0.05, at(-w / 2 + 0.45 + k * 0.12, -0.15, top + 0.025 + j * 0.045), cer, self.root, PATH, radius2=0.035, segments=12)
        P.cylinder("tip_jar", 0.07, 0.18, at(w / 2 - 0.35, 0.1, top + 0.09), glass, self.root, PATH, segments=18)
        P.cylinder("tip_coins", 0.06, 0.04, at(w / 2 - 0.35, 0.1, top + 0.02), P.material("brass", K.BRASS, 0.3, metallic=1.0), self.root, PATH, segments=14)
        plate = P.material("plate", "#f1ece2", 0.3)
        pastry = [P.material("croissant", "#c98a3e", 0.6), P.material("bun", "#e0b27a", 0.7)]
        for k in range(self.n(2)):
            lx = 0.6 - k * 0.55
            P.cylinder(f"plate_{k}", 0.14, 0.015, at(lx, 0.1, top + 0.008), plate, self.root, PATH, segments=24)
            for j in range(3):
                P.sphere(f"plate_pastry_{k}_{j}", 0.045, at(lx + (j - 1) * 0.07, 0.1 + rng.uniform(-0.03, 0.03), top + 0.035), pastry[(k + j) % 2], self.root, PATH, scale=(1.4, 1, 0.6), segments=10)
        for k in range(self.n(6)):
            lx = -w / 2 + 2.0 + k * 0.28
            P.cylinder(f"bean_jar_{k}", 0.06, 0.2, at(lx, -1.0, 1.05), glass, self.root, PATH, segments=16)
            P.cylinder(f"bean_fill_{k}", 0.055, 0.13, at(lx, -1.0, 1.015), P.material("beans", "#3b2416", 0.7), self.root, PATH, segments=14)

    def book_stacks(self) -> None:
        rng = self.rng
        for pid, p in self.r.props.items():
            if p.kind == "table" and pid != "cafe_table" and self.keep():
                x, y, _ = p.position
                h = (p.size or (0.8, 0.8, 0.75))[2]
                K._book_stack(self.root, PATH, rng, (x - 0.15, y + 0.1, h), rng.randint(2, 4))
        for k, (x, y) in enumerate([(-4.4, -1.9), (2.4, 0.9), (-5.6, -0.2)][: self.n(3)]):
            K._book_stack(self.root, PATH, rng, (x, y, 0), rng.randint(4, 8))

    # ------------------------------------------------------------ outside

    def snowfall(self) -> None:
        rng = self.rng
        W, t = self.W, self.env.wall_thickness
        bm = bmesh.new()
        for _ in range(self.n(1400)):
            x, y, z = rng.uniform(-8, 8), rng.uniform(W / 2 + t + 0.3, W / 2 + t + 12), rng.uniform(0.2, 9)
            ret = bmesh.ops.create_icosphere(bm, subdivisions=1, radius=rng.uniform(0.012, 0.028))
            bmesh.ops.transform(bm, matrix=Matrix.Translation((x, y, z)), verts=ret["verts"])
        flake = P.material("snowflake", "#f4f7ff", 0.5, emission=0.6)
        P._link("snowfall", bm, flake, self.root, PATH)


_PAINTINGS: dict[int, bpy.types.Material] = {}


def _painting(i: int) -> bpy.types.Material:
    """Soft painterly canvas: a vertical sky-to-ground ramp broken up by noise."""
    name = f"painting_{i}"
    if name in bpy.data.materials:
        return bpy.data.materials[name]
    a, b, c = PALETTES[i]
    m = bpy.data.materials.new(name)
    nt = m.node_tree
    bsdf = nt.nodes["Principled BSDF"]
    bsdf.inputs["Roughness"].default_value = 0.8
    coord = nt.nodes.new("ShaderNodeTexCoord")
    sep = nt.nodes.new("ShaderNodeSeparateXYZ")
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 3.0 + i
    noise.inputs["Detail"].default_value = 4.0
    add = nt.nodes.new("ShaderNodeMath")
    add.operation = "MULTIPLY_ADD"
    add.inputs[1].default_value = 0.35
    ramp = nt.nodes.new("ShaderNodeValToRGB")
    els = ramp.color_ramp.elements
    els[0].position, els[0].color = 0.15, P.srgb(a)
    els[1].position, els[1].color = 0.85, P.srgb(c)
    mid = els.new(0.5)
    mid.color = P.srgb(b)
    nt.links.new(coord.outputs["Generated"], sep.inputs["Vector"])
    nt.links.new(coord.outputs["Generated"], noise.inputs["Vector"])
    nt.links.new(noise.outputs["Fac"], add.inputs[0])
    nt.links.new(sep.outputs["Z"], add.inputs[2])
    nt.links.new(add.outputs["Value"], ramp.inputs["Fac"])
    nt.links.new(ramp.outputs["Color"], bsdf.inputs["Base Color"])
    return m


def _image_mat(path) -> bpy.types.Material:
    name = f"painting_img_{path.parent.name[:12]}"
    if name in bpy.data.materials:
        return bpy.data.materials[name]
    m = bpy.data.materials.new(name)
    nt = m.node_tree
    tex = nt.nodes.new("ShaderNodeTexImage")
    tex.image = bpy.data.images.load(str(path), check_existing=True)
    bsdf = nt.nodes["Principled BSDF"]
    bsdf.inputs["Roughness"].default_value = 0.75
    nt.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    return m


def _project_uv(ob, wall: str) -> None:
    """Map the canvas face to the full image: u along the wall, v up."""
    me = ob.data
    uv = me.uv_layers.new(name="UVMap") if not me.uv_layers else me.uv_layers[0]
    xs = [v.co for v in me.vertices]
    ax = 1 if wall in ("W", "E") else 0
    lo_u, hi_u = min(c[ax] for c in xs), max(c[ax] for c in xs)
    lo_v, hi_v = min(c[2] for c in xs), max(c[2] for c in xs)
    flip = wall in ("E", "S")  # seen facing +x / -y, so the viewer's right runs toward -u
    for loop in me.loops:
        c = me.vertices[loop.vertex_index].co
        fu = (c[ax] - lo_u) / max(hi_u - lo_u, 1e-6)
        uv.data[loop.index].uv = (1 - fu if flip else fu, (c[2] - lo_v) / max(hi_v - lo_v, 1e-6))
