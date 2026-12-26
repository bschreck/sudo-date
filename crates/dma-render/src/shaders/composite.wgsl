// Implements 6:2:1e

struct CompositeUniforms {
    is_srgb_target: u32,
    exposure: f32,
    _pad0: u32,
    _pad1: u32,
};

@group(0) @binding(0) var hdr_texture: texture_2d<f32>;
@group(0) @binding(1) var<uniform> comp: CompositeUniforms;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    var out: VertexOut;
    out.clip_pos = vec4<f32>(positions[vid], 0.0, 1.0);
    return out;
}

fn aces_filmic(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn linear_to_srgb(lin: vec3<f32>) -> vec3<f32> {
    let cutoff = step(vec3<f32>(0.0031308), lin);
    let higher = 1.055 * pow(max(lin, vec3<f32>(0.00001)), vec3<f32>(1.0 / 2.4)) - 0.055;
    let lower = 12.92 * lin;
    return mix(lower, higher, cutoff);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let coords = vec2<i32>(in.clip_pos.xy);
    let hdr = textureLoad(hdr_texture, coords, 0).rgb * comp.exposure;
    var mapped = aces_filmic(max(hdr, vec3<f32>(0.0)));
    if (comp.is_srgb_target == 0u) {
        mapped = linear_to_srgb(mapped);
    }
    return vec4<f32>(mapped, 1.0);
}
