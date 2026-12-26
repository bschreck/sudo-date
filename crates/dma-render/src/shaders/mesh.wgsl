// Implements 6:2:1b, 6:2:1f

struct SceneUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    ambient_rgb: vec4<f32>,
    key_dir: vec4<f32>,
    key_rgb: vec4<f32>,
    fill_rgb: vec4<f32>,
};

struct AvatarUniforms {
    model: mat4x4<f32>,
    tint_and_morph: vec4<f32>,
    joints: array<mat4x4<f32>, 64>,
};

@group(0) @binding(0)
var<uniform> scene: SceneUniforms;

@group(1) @binding(0)
var<uniform> avatar: AvatarUniforms;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) joint_indices: vec4<u32>,
    @location(4) joint_weights: vec4<f32>,
    @location(5) morph_position: vec3<f32>,
    @location(6) material: vec2<f32>, // x = tint_mix, y = roughness
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) color: vec3<f32>,
    @location(2) world_pos: vec3<f32>,
    @location(3) material: vec2<f32>,
    @location(4) local_height: f32,
};

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    let morphed = in.position + in.morph_position * avatar.tint_and_morph.w;

    let w = in.joint_weights;
    let w_sum = w.x + w.y + w.z + w.w;
    var skin_mat = mat4x4<f32>(
        vec4<f32>(1.0, 0.0, 0.0, 0.0),
        vec4<f32>(0.0, 1.0, 0.0, 0.0),
        vec4<f32>(0.0, 0.0, 1.0, 0.0),
        vec4<f32>(0.0, 0.0, 0.0, 1.0),
    );
    if (w_sum > 0.0001) {
        let nw = w / w_sum;
        skin_mat =
            avatar.joints[min(in.joint_indices.x, 63u)] * nw.x +
            avatar.joints[min(in.joint_indices.y, 63u)] * nw.y +
            avatar.joints[min(in.joint_indices.z, 63u)] * nw.z +
            avatar.joints[min(in.joint_indices.w, 63u)] * nw.w;
    }

    let skinned_pos = skin_mat * vec4<f32>(morphed, 1.0);
    let world_pos = avatar.model * skinned_pos;

    let skin_n = mat3x3<f32>(
        skin_mat[0].xyz,
        skin_mat[1].xyz,
        skin_mat[2].xyz,
    );
    let model_n = mat3x3<f32>(
        avatar.model[0].xyz,
        avatar.model[1].xyz,
        avatar.model[2].xyz,
    );
    let world_normal = normalize(model_n * (skin_n * in.normal));

    let tint_mix = clamp(in.material.x, 0.0, 1.0);
    let tinted = in.color * avatar.tint_and_morph.rgb;
    let final_albedo = mix(in.color, tinted, tint_mix);

    var out: VertexOut;
    out.clip_pos = scene.view_proj * world_pos;
    out.world_normal = world_normal;
    out.color = final_albedo;
    out.world_pos = world_pos.xyz;
    out.material = in.material;
    out.local_height = skinned_pos.y;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let v = normalize(scene.camera_pos.xyz - in.world_pos);
    let key_dir = normalize(scene.key_dir.xyz);
    let back_dir = normalize(vec3<f32>(-key_dir.x, max(0.25, key_dir.y * 0.5), -key_dir.z));

    // Soft subsurface-inspired wrap diffuse keeps stylized faces warm and flattering
    let raw_ndotl = dot(n, key_dir);
    let skin_factor = 1.0 - clamp(in.material.x * 2.0, 0.0, 1.0);
    let wrap = mix(0.12, 0.30, skin_factor);
    let ndotl = clamp((raw_ndotl + wrap) / (1.0 + wrap), 0.0, 1.0);

    // Subtle vertical ambient occlusion near shoes/ankles + hemisphere sky-ground probe
    let vertical_ao = mix(0.72, 1.0, smoothstep(0.0, 0.55, in.local_height));
    let hemi = 0.5 + 0.5 * n.y;
    let bounce = max(0.0, -n.y) * 0.14 * scene.key_rgb.rgb;
    let env_diffuse = (mix(scene.fill_rgb.rgb * 0.72, scene.ambient_rgb.rgb * 1.12, hemi) + bounce) * vertical_ao;

    // Warm key light + gentle cool-twilight kicker from opposite side
    let kicker = max(dot(n, back_dir), 0.0) * 0.22 * scene.fill_rgb.rgb;
    let direct_diffuse = scene.key_rgb.rgb * ndotl + kicker;

    // Microfacet-inspired Blinn-Phong specular highlight controlled by per-part roughness
    let roughness = clamp(in.material.y, 0.06, 0.98);
    let shininess = mix(160.0, 10.0, roughness * roughness);
    let spec_strength = mix(0.52, 0.015, sqrt(roughness));
    let h = normalize(key_dir + v);
    let ndoth = max(dot(n, h), 0.0);
    let specular = scene.key_rgb.rgb * pow(ndoth, shininess) * spec_strength * smoothstep(-0.05, 0.2, raw_ndotl);

    // Eye / glossy catchlight from camera-headlight angle so eyes sparkle naturally
    let cam_catch = pow(max(dot(n, v), 0.0), 96.0) * step(roughness, 0.11) * 0.35;

    // Stylized Fresnel rim lighting for crisp silhouette separation against evening splats
    let ndotv = max(dot(n, v), 0.0);
    let fresnel = pow(1.0 - ndotv, 3.4);
    let rim_tint = mix(scene.fill_rgb.rgb, scene.key_rgb.rgb, 0.5 + 0.5 * n.y);
    let rim = rim_tint * fresnel * 0.34 * (0.45 + 0.55 * hemi);

    let lit = in.color * max(env_diffuse + direct_diffuse, vec3<f32>(0.09)) + specular + vec3<f32>(cam_catch) + rim * mix(vec3<f32>(1.0), in.color + vec3<f32>(0.25), 0.5);
    return vec4<f32>(lit, 1.0);
}

struct SkyOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) ndc_xy: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) vid: u32) -> SkyOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    let p = positions[vid];
    var out: SkyOut;
    out.clip_pos = vec4<f32>(p, 0.9999, 1.0);
    out.ndc_xy = p;
    return out;
}

fn hash21(p: vec2<f32>) -> f32 {
    let h = dot(p, vec2<f32>(127.1, 311.7));
    return fract(sin(h) * 43758.5453123);
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let far_h = scene.inv_view_proj * vec4<f32>(in.ndc_xy, 1.0, 1.0);
    let world_far = far_h.xyz / max(abs(far_h.w), 1e-6);
    let dir = normalize(world_far - scene.camera_pos.xyz);

    let y = dir.y;
    let up_t = clamp(y, 0.0, 1.0);

    // Twilight palette harmonized with the venue's light probe
    let zenith = vec3<f32>(0.018, 0.026, 0.068) + scene.fill_rgb.rgb * 0.045;
    let mid_sky = vec3<f32>(0.055, 0.048, 0.115) + scene.ambient_rgb.rgb * 0.09;
    let horizon_base = vec3<f32>(0.11, 0.075, 0.12) + scene.key_rgb.rgb * 0.13 + scene.fill_rgb.rgb * 0.06;

    var sky = mix(mid_sky, zenith, smoothstep(0.14, 0.78, up_t));
    let horizon_band = pow(1.0 - smoothstep(0.0, 0.36, abs(y)), 2.4);
    sky = mix(sky, horizon_base, horizon_band);

    // Directional sunset / moonrise glow along horizontal azimuth of key_dir
    let sun_dir = normalize(vec3<f32>(scene.key_dir.x, 0.12, - abs(scene.key_dir.z) - 0.35));
    let sun_align = max(dot(dir, sun_dir), 0.0);
    let sunset_lobe = pow(sun_align, 5.0) * exp(-abs(y - 0.06) * 6.5);
    sky += scene.key_rgb.rgb * sunset_lobe * 0.24;

    // Below-horizon distant dark ground/water haze so floor edges never float in pure black
    if (y < 0.0) {
        let abyss = vec3<f32>(0.016, 0.016, 0.028) + scene.ambient_rgb.rgb * 0.03;
        sky = mix(sky, abyss, smoothstep(0.0, 0.32, -y));
    }

    // Crisp subtle procedural starfield in upper twilight sky
    if (y > 0.08) {
        let uv_star = vec2<f32>(atan2(dir.x, dir.z) * 42.0, asin(clamp(y, -1.0, 1.0)) * 42.0);
        let cell = floor(uv_star);
        let local = fract(uv_star) - vec2<f32>(0.5);
        let rnd = hash21(cell);
        if (rnd > 0.965) {
            let jitter = vec2<f32>(hash21(cell + vec2<f32>(7.3, 1.9)), hash21(cell + vec2<f32>(2.1, 9.4))) - vec2<f32>(0.5);
            let d = length(local - jitter * 0.55);
            let star = exp(-d * d * 52.0) * smoothstep(0.08, 0.42, y) * (0.35 + 0.65 * fract(rnd * 31.7));
            let star_tint = mix(vec3<f32>(0.85, 0.90, 1.0), vec3<f32>(1.0, 0.88, 0.72), fract(rnd * 13.3));
            sky += star_tint * star * 0.55;
        }
    }

    return vec4<f32>(sky, 1.0);
}

struct ShadowOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_uv: vec2<f32>,
};

@vertex
fn vs_shadow(@builtin(vertex_index) vid: u32) -> ShadowOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let uv = corners[vid];
    let world_center = avatar.model[3].xyz;
    let world_pos = vec4<f32>(
        world_center.x + uv.x * 0.46,
        world_center.y + 0.014,
        world_center.z + uv.y * 0.46,
        1.0,
    );

    var out: ShadowOut;
    out.clip_pos = scene.view_proj * world_pos;
    out.local_uv = uv;
    return out;
}

@fragment
fn fs_shadow(in: ShadowOut) -> @location(0) vec4<f32> {
    let r2 = dot(in.local_uv, in.local_uv);
    if (r2 > 1.0) {
        discard;
    }
    let falloff = (1.0 - r2);
    let alpha = exp(-3.6 * r2) * falloff * 0.52;
    return vec4<f32>(0.01, 0.01, 0.02, alpha);
}
