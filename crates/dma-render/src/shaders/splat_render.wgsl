// Implements 6:2:1c, 6:2:1d

struct SplatUniforms {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    viewport: vec4<f32>, // width, height, tan_half_fov_x, tan_half_fov_y
    params: vec4<f32>,   // alpha_clip_threshold, sh_c0, 0, 0
};

@group(0) @binding(0)
var<uniform> uniforms: SplatUniforms;

struct SplatInstance {
    @location(0) pos: vec3<f32>,
    @location(1) scale: vec3<f32>,
    @location(2) rot: vec4<f32>,
    @location(3) color_opacity: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_sigma: vec2<f32>,
    @location(1) color_opacity: vec4<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    inst: SplatInstance,
) -> VertexOut {
    var out: VertexOut;

    let view_pos4 = uniforms.view * vec4<f32>(inst.pos, 1.0);
    let view_pos = view_pos4.xyz;
    let d = -view_pos.z;

    if (d <= 0.06 || inst.color_opacity.a <= 0.002) {
        out.clip_pos = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        out.local_sigma = vec2<f32>(0.0, 0.0);
        out.color_opacity = vec4<f32>(0.0);
        return out;
    }

    let clip_center = uniforms.proj * view_pos4;
    if (clip_center.w <= 0.0001) {
        out.clip_pos = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        out.local_sigma = vec2<f32>(0.0, 0.0);
        out.color_opacity = vec4<f32>(0.0);
        return out;
    }
    let ndc_center = clip_center.xyz / clip_center.w;
    if (ndc_center.z < 0.0 || ndc_center.z > 1.0) {
        out.clip_pos = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        out.local_sigma = vec2<f32>(0.0, 0.0);
        out.color_opacity = vec4<f32>(0.0);
        return out;
    }

    // Quaternion [x, y, z, w] to rotation matrix
    let q = normalize(inst.rot);
    let x = q.x;
    let y = q.y;
    let z = q.z;
    let w = q.w;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;

    let r0 = vec3<f32>(1.0 - 2.0 * (yy + zz), 2.0 * (xy + wz), 2.0 * (xz - wy)) * inst.scale.x;
    let r1 = vec3<f32>(2.0 * (xy - wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz + wx)) * inst.scale.y;
    let r2 = vec3<f32>(2.0 * (xz + wy), 2.0 * (yz - wx), 1.0 - 2.0 * (xx + yy)) * inst.scale.z;

    let view_rot = mat3x3<f32>(
        uniforms.view[0].xyz,
        uniforms.view[1].xyz,
        uniforms.view[2].xyz,
    );
    let t0 = view_rot * r0;
    let t1 = view_rot * r1;
    let t2 = view_rot * r2;

    // Clamped perspective Jacobian rows in pixel space
    let lim_x = 1.3 * uniforms.viewport.z;
    let lim_y = 1.3 * uniforms.viewport.w;
    let tx = clamp(view_pos.x / d, -lim_x, lim_x) * d;
    let ty = clamp(view_pos.y / d, -lim_y, lim_y) * d;

    let fx = 0.5 * uniforms.viewport.x * uniforms.proj[0][0];
    let fy = 0.5 * uniforms.viewport.y * uniforms.proj[1][1];
    let inv_d = 1.0 / d;
    let inv_d2 = inv_d * inv_d;

    let j_row0 = vec3<f32>(fx * inv_d, 0.0, fx * tx * inv_d2);
    let j_row1 = vec3<f32>(0.0, fy * inv_d, fy * ty * inv_d2);

    let u = vec3<f32>(dot(j_row0, t0), dot(j_row0, t1), dot(j_row0, t2));
    let v = vec3<f32>(dot(j_row1, t0), dot(j_row1, t1), dot(j_row1, t2));

    let cov_a = dot(u, u) + 0.3;
    let cov_b = dot(u, v);
    let cov_c = dot(v, v) + 0.3;

    // 2x2 symmetric eigendecomposition
    let mid = 0.5 * (cov_a + cov_c);
    let det = cov_a * cov_c - cov_b * cov_b;
    let disc = sqrt(max(0.0, mid * mid - det));
    let lambda1 = max(0.1, mid + disc);
    let lambda2 = max(0.1, mid - disc);

    var axis1 = vec2<f32>(1.0, 0.0);
    if (abs(cov_b) > 1e-5) {
        axis1 = normalize(vec2<f32>(cov_b, lambda1 - cov_a));
    } else if (cov_c > cov_a) {
        axis1 = vec2<f32>(0.0, 1.0);
    }
    let axis2 = vec2<f32>(-axis1.y, axis1.x);

    let max_dim = max(uniforms.viewport.x, uniforms.viewport.y);
    let radius1 = min(3.0 * sqrt(lambda1), max_dim);
    let radius2 = min(3.0 * sqrt(lambda2), max_dim);

    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let corner = corners[vid];

    let offset_px = axis1 * (corner.x * radius1) + axis2 * (corner.y * radius2);
    let offset_ndc = vec2<f32>(
        2.0 * offset_px.x / uniforms.viewport.x,
        2.0 * offset_px.y / uniforms.viewport.y,
    );

    out.clip_pos = vec4<f32>(ndc_center.xy + offset_ndc, ndc_center.z, 1.0);
    out.local_sigma = corner * 3.0;
    out.color_opacity = inst.color_opacity;
    return out;
}

@fragment
fn fs_depth_prepass(in: VertexOut) {
    let power = -0.5 * dot(in.local_sigma, in.local_sigma);
    if (power < -4.5) {
        discard;
    }
    let alpha = in.color_opacity.a * exp(power);
    if (alpha < uniforms.params.x) {
        discard;
    }
}

@fragment
fn fs_blend(in: VertexOut) -> @location(0) vec4<f32> {
    let power = -0.5 * dot(in.local_sigma, in.local_sigma);
    if (power < -4.5) {
        discard;
    }
    // Smooth boundary taper prevents faint quad edges on bright HDR lantern/bloom splats
    let edge_taper = clamp((power + 4.5) * 1.1, 0.0, 1.0);
    let alpha = min(0.99, in.color_opacity.a * exp(power) * edge_taper);
    if (alpha < 0.0025) {
        discard;
    }
    return vec4<f32>(in.color_opacity.rgb, alpha);
}
