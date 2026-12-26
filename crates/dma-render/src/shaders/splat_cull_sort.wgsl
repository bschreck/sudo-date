// Implements 6:2:1c

struct CullUniforms {
    view: mat4x4<f32>,
    camera_pos: vec4<f32>,
    params: vec4<u32>, // splat_count, padded_count, sh_degree, 0
    sort_step: vec4<u32>, // j, k, 0, 0
};

struct RawSplatGpu {
    pos_opacity: vec4<f32>,   // xyz = pos, w = opacity
    scale_pad: vec4<f32>,     // xyz = scale, w = unused
    rot: vec4<f32>,           // xyzw quaternion
    sh_dc_pad: vec4<f32>,     // xyz = sh_dc, w = unused
    sh_rest: array<vec4<f32>, 15>, // xyz = sh coeff, w = unused
};

struct SortEntry {
    key: u32,
    idx: u32,
};

struct SplatInstanceOut {
    pos: vec3<f32>,
    _pad0: f32,
    scale: vec3<f32>,
    _pad1: f32,
    rot: vec4<f32>,
    color_opacity: vec4<f32>,
};

@group(0) @binding(0) var<uniform> cull: CullUniforms;
@group(0) @binding(1) var<storage, read> raw_splats: array<RawSplatGpu>;
@group(0) @binding(2) var<storage, read_write> sort_entries: array<SortEntry>;
@group(0) @binding(3) var<storage, read_write> evaluated_splats: array<SplatInstanceOut>;
@group(0) @binding(4) var<storage, read_write> sorted_instances: array<SplatInstanceOut>;

const SH_C0: f32 = 0.28209479177387814;
const SH_C1: f32 = 0.4886025119029199;

fn eval_sh(s: RawSplatGpu, sh_degree: u32) -> vec3<f32> {
    var rgb = vec3<f32>(0.5) + SH_C0 * s.sh_dc_pad.xyz;
    if (sh_degree == 0u) {
        return max(rgb, vec3<f32>(0.0));
    }
    let delta = s.pos_opacity.xyz - cull.camera_pos.xyz;
    let delta_len = length(delta);
    let dir = select(vec3<f32>(0.0), delta / max(delta_len, 1e-6), delta_len > 1e-6);
    let x = dir.x;
    let y = dir.y;
    let z = dir.z;
    rgb += SH_C1 * (-y * s.sh_rest[0].xyz + z * s.sh_rest[1].xyz - x * s.sh_rest[2].xyz);
    if (sh_degree >= 2u) {
        let xx = x * x;
        let yy = y * y;
        let zz = z * z;
        rgb += 1.0925484 * (x * y) * s.sh_rest[3].xyz;
        rgb += -1.0925484 * (y * z) * s.sh_rest[4].xyz;
        rgb += 0.31539157 * (2.0 * zz - xx - yy) * s.sh_rest[5].xyz;
        rgb += -1.0925484 * (x * z) * s.sh_rest[6].xyz;
        rgb += 0.5462742 * (xx - yy) * s.sh_rest[7].xyz;
        if (sh_degree >= 3u) {
            rgb += -0.5900436 * y * (3.0 * xx - yy) * s.sh_rest[8].xyz;
            rgb += 2.8906114 * x * y * z * s.sh_rest[9].xyz;
            rgb += -0.4570458 * y * (4.0 * zz - xx - yy) * s.sh_rest[10].xyz;
            rgb += 0.37317633 * z * (2.0 * zz - 3.0 * xx - 3.0 * yy) * s.sh_rest[11].xyz;
            rgb += -0.4570458 * x * (4.0 * zz - xx - yy) * s.sh_rest[12].xyz;
            rgb += 1.4453057 * z * (xx - yy) * s.sh_rest[13].xyz;
            rgb += -0.5900436 * x * (xx - 3.0 * yy) * s.sh_rest[14].xyz;
        }
    }
    return max(rgb, vec3<f32>(0.0));
}

@compute @workgroup_size(64)
fn cs_prepare(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= cull.params.y) {
        return;
    }
    if (i >= cull.params.x) {
        sort_entries[i] = SortEntry(0u, 0xffffffffu);
        return;
    }

    let s = raw_splats[i];
    let view_pos = (cull.view * vec4<f32>(s.pos_opacity.xyz, 1.0)).xyz;
    let depth = -view_pos.z;
    let opacity = s.pos_opacity.w;

    if (depth <= 0.06 || opacity <= 0.002) {
        sort_entries[i] = SortEntry(0u, 0xffffffffu);
        return;
    }

    // Positive IEEE-754 float bits preserve monotonic ordering for back-to-front sort.
    let key = bitcast<u32>(depth);
    let rgb = eval_sh(s, cull.params.z);

    var inst: SplatInstanceOut;
    inst.pos = s.pos_opacity.xyz;
    inst._pad0 = 0.0;
    inst.scale = s.scale_pad.xyz;
    inst._pad1 = 0.0;
    inst.rot = s.rot;
    inst.color_opacity = vec4<f32>(rgb, opacity);
    evaluated_splats[i] = inst;

    sort_entries[i] = SortEntry(key, i);
}

@compute @workgroup_size(64)
fn cs_bitonic_step(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= cull.params.y) {
        return;
    }
    let j = cull.sort_step.x;
    let k = cull.sort_step.y;
    let ixj = i ^ j;
    if (ixj > i) {
        let a = sort_entries[i];
        let b = sort_entries[ixj];
        // Sort descending by depth key so farthest splats come first (back-to-front)
        let ascending_block = (i & k) == 0u;
        let should_swap = select(a.key > b.key, a.key < b.key, ascending_block);
        if (should_swap) {
            sort_entries[i] = b;
            sort_entries[ixj] = a;
        }
    }
}

@compute @workgroup_size(64)
fn cs_scatter(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= cull.params.x) {
        return;
    }
    let src_idx = sort_entries[i].idx;
    if (src_idx < cull.params.x) {
        sorted_instances[i] = evaluated_splats[src_idx];
    } else {
        var culled: SplatInstanceOut;
        culled.pos = vec3<f32>(0.0);
        culled._pad0 = 0.0;
        culled.scale = vec3<f32>(0.0);
        culled._pad1 = 0.0;
        culled.rot = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        culled.color_opacity = vec4<f32>(0.0);
        sorted_instances[i] = culled;
    }
}
