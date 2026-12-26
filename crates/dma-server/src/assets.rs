// Implements 5:1:1b, 5:1:1c, 5:2:1b, 5:2:1c, 9:2:1d, 11:2:1c, 13:3:1g
use crate::*;
use axum::{
    body::Bytes,
    extract::{FromRequest, Multipart, Request},
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::io::{Cursor, Read, Write};

const MAX_AVATAR_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const AVATAR_GEN_DAILY_QUOTA: usize = 10;
const SPZ_COLOR_SCALE: f32 = 0.15;
const SH_C0: f32 = 0.282_094_8;

#[derive(Clone, Debug, serde::Serialize)]
pub struct SplatValidation {
    pub gaussian_count: usize,
    pub raw_bytes: usize,
    pub format: String,
}

#[derive(Clone, Copy, Debug)]
struct ParsedSplat {
    pos: [f32; 3],
    scale: [f32; 3],
    rot: [f32; 4],
    opacity: f32,
    sh_dc: [f32; 3],
    rgb: [f32; 3],
}

fn decode_i24_le(bytes: &[u8]) -> i32 {
    let raw = (bytes[0] as i32) | ((bytes[1] as i32) << 8) | ((bytes[2] as i32) << 16);
    if raw & 0x0080_0000 != 0 {
        raw | !0x00ff_ffff
    } else {
        raw
    }
}

fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if len > 1e-6 && len.is_finite() {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

pub fn validate_splat(bytes: &[u8], format: &str) -> Result<SplatValidation> {
    if bytes.is_empty() || bytes.len() > SPLAT_MAX_RAW_BYTES {
        return Err(ApiError::bad("splat requires 1–150 MiB"));
    }
    let count = match format {
        "splat" => {
            if !bytes.len().is_multiple_of(32) {
                return Err(ApiError::bad("invalid splat record length"));
            }
            for p in bytes.as_chunks::<32>().0 {
                for (i, f) in p[..24].as_chunks::<4>().0.iter().enumerate() {
                    let n = f32::from_le_bytes(*f);
                    if !n.is_finite() || (i >= 3 && n <= 0.) {
                        return Err(ApiError::bad(
                            "nonfinite position or nonpositive splat scale",
                        ));
                    }
                }
            }
            bytes.len() / 32
        }
        "spz" => {
            let mut raw = Vec::new();
            GzDecoder::new(bytes)
                .take(SPLAT_MAX_RAW_BYTES as u64 + 1)
                .read_to_end(&mut raw)
                .map_err(|_| ApiError::bad("invalid gzip SPZ"))?;
            if raw.len() > SPLAT_MAX_RAW_BYTES || raw.len() < 16 || &raw[..4] != b"NGSP" {
                return Err(ApiError::bad("invalid SPZ header"));
            }
            let version = u32::from_le_bytes(raw[4..8].try_into().unwrap());
            if version != 2 {
                return Err(ApiError::bad("supported SPZ version is 2"));
            }
            let n = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
            let degree = raw[12] as usize;
            if degree > 3 || raw[13] > 24 {
                return Err(ApiError::bad("invalid SPZ packing"));
            }
            let sh = 3 * ((degree + 1) * (degree + 1) - 1);
            let expected = 16usize
                .checked_add(
                    n.checked_mul(19 + sh)
                        .ok_or_else(|| ApiError::bad("SPZ size overflow"))?,
                )
                .ok_or_else(|| ApiError::bad("SPZ size overflow"))?;
            if expected != raw.len() {
                return Err(ApiError::bad("SPZ payload length mismatch"));
            }
            n
        }
        "ply" => {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| ApiError::bad("only ASCII PLY is supported"))?;
            let (header, data) = text
                .split_once("end_header\n")
                .ok_or_else(|| ApiError::bad("PLY header missing"))?;
            if !header.starts_with("ply\nformat ascii 1.0\n") {
                return Err(ApiError::bad("ASCII PLY 1.0 required"));
            }
            let n = header
                .lines()
                .find_map(|l| l.strip_prefix("element vertex "))
                .and_then(|v| v.parse::<usize>().ok())
                .ok_or_else(|| ApiError::bad("PLY vertex count missing"))?;
            if n > SPLAT_MAX_GAUSSIANS {
                return Err(ApiError::bad("too many Gaussians"));
            }
            let properties: Vec<_> = header
                .lines()
                .filter_map(|l| l.strip_prefix("property float "))
                .collect();
            for required in ["x", "y", "z"] {
                if !properties.contains(&required) {
                    return Err(ApiError::bad("PLY xyz properties required"));
                }
            }
            let mut seen = 0;
            for line in data.lines().filter(|l| !l.trim().is_empty()) {
                let v: Vec<_> = line.split_whitespace().collect();
                if v.len() != properties.len()
                    || v.iter()
                        .any(|v| v.parse::<f32>().ok().is_none_or(|v| !v.is_finite()))
                {
                    return Err(ApiError::bad("invalid/nonfinite PLY vertex"));
                }
                seen += 1;
            }
            if seen != n {
                return Err(ApiError::bad("PLY vertex count mismatch"));
            }
            n
        }
        _ => return Err(ApiError::bad("format must be spz, ply or splat")),
    };
    if count == 0 || count > SPLAT_MAX_GAUSSIANS {
        return Err(ApiError::bad("Gaussian count must be 1–2000000"));
    }
    Ok(SplatValidation {
        gaussian_count: count,
        raw_bytes: bytes.len(),
        format: format.into(),
    })
}

fn parse_splats(bytes: &[u8], format: &str) -> Result<Vec<ParsedSplat>> {
    match format {
        "splat" => {
            let mut out = Vec::with_capacity(bytes.len() / 32);
            for p in bytes.as_chunks::<32>().0 {
                let f = |i: usize| f32::from_le_bytes(p[i..i + 4].try_into().unwrap());
                let pos = [f(0), f(4), f(8)];
                let scale = [f(12), f(16), f(20)];
                let rgb = [
                    p[24] as f32 / 255.0,
                    p[25] as f32 / 255.0,
                    p[26] as f32 / 255.0,
                ];
                let opacity = p[27] as f32 / 255.0;
                let rot = normalize_quat([
                    (p[29] as f32 - 128.0) / 128.0,
                    (p[30] as f32 - 128.0) / 128.0,
                    (p[31] as f32 - 128.0) / 128.0,
                    (p[28] as f32 - 128.0) / 128.0,
                ]);
                let sh_dc = [
                    (rgb[0] - 0.5) / SH_C0,
                    (rgb[1] - 0.5) / SH_C0,
                    (rgb[2] - 0.5) / SH_C0,
                ];
                out.push(ParsedSplat {
                    pos,
                    scale,
                    rot,
                    opacity,
                    sh_dc,
                    rgb,
                });
            }
            Ok(out)
        }
        "ply" => {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| ApiError::bad("only ASCII PLY is supported"))?;
            let (header, data) = text
                .split_once("end_header\n")
                .ok_or_else(|| ApiError::bad("PLY header missing"))?;
            let props: Vec<_> = header
                .lines()
                .filter_map(|l| l.strip_prefix("property float "))
                .collect();
            let idx = |name: &str| props.iter().position(|p| *p == name);
            let ix = idx("x").ok_or_else(|| ApiError::bad("PLY x missing"))?;
            let iy = idx("y").ok_or_else(|| ApiError::bad("PLY y missing"))?;
            let iz = idx("z").ok_or_else(|| ApiError::bad("PLY z missing"))?;
            let is0 = idx("scale_0");
            let is1 = idx("scale_1");
            let is2 = idx("scale_2");
            let idc0 = idx("f_dc_0");
            let idc1 = idx("f_dc_1");
            let idc2 = idx("f_dc_2");
            let ir = idx("red");
            let ig = idx("green");
            let ib = idx("blue");
            let iop = idx("opacity");
            let ir0 = idx("rot_0");
            let ir1 = idx("rot_1");
            let ir2 = idx("rot_2");
            let ir3 = idx("rot_3");
            let mut out = Vec::new();
            for line in data.lines().filter(|l| !l.trim().is_empty()) {
                let vals: Vec<f32> = line
                    .split_whitespace()
                    .map(|tok| tok.parse::<f32>().unwrap_or(0.0))
                    .collect();
                let pos = [vals[ix], vals[iy], vals[iz]];
                let scale = match (is0, is1, is2) {
                    (Some(a), Some(b), Some(c)) => [
                        vals[a].exp().clamp(1e-5, 100.0),
                        vals[b].exp().clamp(1e-5, 100.0),
                        vals[c].exp().clamp(1e-5, 100.0),
                    ],
                    _ => [0.05, 0.05, 0.05],
                };
                let (sh_dc, rgb) = match (idc0, idc1, idc2) {
                    (Some(a), Some(b), Some(c)) => {
                        let dc = [vals[a], vals[b], vals[c]];
                        let c = [
                            (0.5 + SH_C0 * dc[0]).clamp(0.0, 1.0),
                            (0.5 + SH_C0 * dc[1]).clamp(0.0, 1.0),
                            (0.5 + SH_C0 * dc[2]).clamp(0.0, 1.0),
                        ];
                        (dc, c)
                    }
                    _ => match (ir, ig, ib) {
                        (Some(a), Some(b), Some(c)) => {
                            let div = if vals[a] > 1.0 || vals[b] > 1.0 || vals[c] > 1.0 {
                                255.0
                            } else {
                                1.0
                            };
                            let c = [
                                (vals[a] / div).clamp(0.0, 1.0),
                                (vals[b] / div).clamp(0.0, 1.0),
                                (vals[c] / div).clamp(0.0, 1.0),
                            ];
                            (
                                [
                                    (c[0] - 0.5) / SH_C0,
                                    (c[1] - 0.5) / SH_C0,
                                    (c[2] - 0.5) / SH_C0,
                                ],
                                c,
                            )
                        }
                        _ => ([0.0, 0.0, 0.0], [0.5, 0.5, 0.5]),
                    },
                };
                let opacity = iop
                    .map(|i| 1.0 / (1.0 + (-vals[i]).exp()))
                    .unwrap_or(0.9)
                    .clamp(0.0, 1.0);
                let rot = match (ir0, ir1, ir2, ir3) {
                    (Some(w), Some(x), Some(y), Some(z)) => {
                        normalize_quat([vals[x], vals[y], vals[z], vals[w]])
                    }
                    _ => [0.0, 0.0, 0.0, 1.0],
                };
                out.push(ParsedSplat {
                    pos,
                    scale,
                    rot,
                    opacity,
                    sh_dc,
                    rgb,
                });
            }
            Ok(out)
        }
        "spz" => {
            let mut raw = Vec::new();
            GzDecoder::new(bytes)
                .take(SPLAT_MAX_RAW_BYTES as u64 + 1)
                .read_to_end(&mut raw)
                .map_err(|_| ApiError::bad("invalid gzip SPZ"))?;
            let n = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
            let fractional_bits = raw[13];
            let pos_scale = 1.0f32 / ((1u32 << fractional_bits.min(24)) as f32);
            let mut off = 16usize;
            let pos_slice = &raw[off..off + n * 9];
            off += n * 9;
            let alpha_slice = &raw[off..off + n];
            off += n;
            let color_slice = &raw[off..off + n * 3];
            off += n * 3;
            let scale_slice = &raw[off..off + n * 3];
            off += n * 3;
            let rot_slice = &raw[off..off + n * 3];
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let pb = i * 9;
                let pos = [
                    decode_i24_le(&pos_slice[pb..pb + 3]) as f32 * pos_scale,
                    decode_i24_le(&pos_slice[pb + 3..pb + 6]) as f32 * pos_scale,
                    decode_i24_le(&pos_slice[pb + 6..pb + 9]) as f32 * pos_scale,
                ];
                let c_off = i * 3;
                let sh_dc = [
                    (color_slice[c_off] as f32 / 255.0 - 0.5) / SPZ_COLOR_SCALE,
                    (color_slice[c_off + 1] as f32 / 255.0 - 0.5) / SPZ_COLOR_SCALE,
                    (color_slice[c_off + 2] as f32 / 255.0 - 0.5) / SPZ_COLOR_SCALE,
                ];
                let rgb = [
                    (0.5 + SH_C0 * sh_dc[0]).clamp(0.0, 1.0),
                    (0.5 + SH_C0 * sh_dc[1]).clamp(0.0, 1.0),
                    (0.5 + SH_C0 * sh_dc[2]).clamp(0.0, 1.0),
                ];
                let scale = [
                    (scale_slice[c_off] as f32 / 16.0 - 10.0).exp(),
                    (scale_slice[c_off + 1] as f32 / 16.0 - 10.0).exp(),
                    (scale_slice[c_off + 2] as f32 / 16.0 - 10.0).exp(),
                ];
                let x = rot_slice[c_off] as f32 / 127.5 - 1.0;
                let y = rot_slice[c_off + 1] as f32 / 127.5 - 1.0;
                let z = rot_slice[c_off + 2] as f32 / 127.5 - 1.0;
                let w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
                out.push(ParsedSplat {
                    pos,
                    scale,
                    rot: normalize_quat([x, y, z, w]),
                    opacity: alpha_slice[i] as f32 / 255.0,
                    sh_dc,
                    rgb,
                });
            }
            Ok(out)
        }
        _ => Err(ApiError::bad("format must be spz, ply or splat")),
    }
}

fn encode_spz_v2(splats: &[ParsedSplat]) -> Result<Vec<u8>> {
    let n = splats.len();
    let fractional_bits: u8 = 12;
    let pos_scale = (1u32 << fractional_bits) as f32;
    let mut raw = Vec::with_capacity(16 + n * 19);
    raw.extend_from_slice(b"NGSP");
    raw.extend_from_slice(&2u32.to_le_bytes());
    raw.extend_from_slice(&(n as u32).to_le_bytes());
    raw.push(0); // sh_degree 0
    raw.push(fractional_bits);
    raw.push(0); // flags
    raw.push(0); // reserved
    for s in splats {
        for &c in &s.pos {
            let q = (c * pos_scale).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
            raw.extend_from_slice(&q.to_le_bytes()[0..3]);
        }
    }
    for s in splats {
        raw.push((s.opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    for s in splats {
        for &dc in &s.sh_dc {
            let v = ((dc * SPZ_COLOR_SCALE + 0.5) * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            raw.push(v);
        }
    }
    for s in splats {
        for &sc in &s.scale {
            let v = ((sc.max(1e-5).ln() + 10.0) * 16.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            raw.push(v);
        }
    }
    for s in splats {
        let mut q = normalize_quat(s.rot);
        if q[3] < 0.0 {
            q = [-q[0], -q[1], -q[2], -q[3]];
        }
        for &c in &q[0..3] {
            raw.push(((c + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8);
        }
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&raw).map_err(|_| ApiError::internal())?;
    encoder.finish().map_err(|_| ApiError::internal())
}

fn extract_sh_light_probe(splats: &[ParsedSplat]) -> ShLightProbe {
    if splats.is_empty() {
        return ShLightProbe::default();
    }
    let count = splats.len() as f32;
    let mut sum_rgb = [0.0f32; 3];
    let mut best_lum = -1.0f32;
    let mut best_rgb = [0.85f32, 0.78f32, 0.70f32];
    let mut key_dir_accum = [0.0f32; 3];
    let mut fill_accum = [0.0f32; 3];
    let mut fill_count = 0.0f32;
    for s in splats {
        for c in 0..3 {
            sum_rgb[c] += s.rgb[c];
        }
        let lum = 0.2126 * s.rgb[0] + 0.7152 * s.rgb[1] + 0.0722 * s.rgb[2];
        if lum >= best_lum {
            best_lum = lum;
            best_rgb = s.rgb;
            key_dir_accum = [s.pos[0], s.pos[1].max(0.5), s.pos[2]];
        }
        if lum < 0.55 {
            for c in 0..3 {
                fill_accum[c] += s.rgb[c];
            }
            fill_count += 1.0;
        }
    }
    let avg = [sum_rgb[0] / count, sum_rgb[1] / count, sum_rgb[2] / count];
    let ambient_rgb = [
        (avg[0] * 0.55).clamp(0.08, 0.85),
        (avg[1] * 0.55).clamp(0.08, 0.85),
        (avg[2] * 0.55).clamp(0.08, 0.85),
    ];
    let key_len = (key_dir_accum[0] * key_dir_accum[0]
        + key_dir_accum[1] * key_dir_accum[1]
        + key_dir_accum[2] * key_dir_accum[2])
        .sqrt();
    let key_dir = if key_len > 1e-4 {
        [
            key_dir_accum[0] / key_len,
            key_dir_accum[1] / key_len,
            key_dir_accum[2] / key_len,
        ]
    } else {
        [0.4, 0.85, 0.35]
    };
    let key_rgb = [
        best_rgb[0].clamp(0.25, 1.25),
        best_rgb[1].clamp(0.25, 1.25),
        best_rgb[2].clamp(0.25, 1.25),
    ];
    let fill_rgb = if fill_count > 0.0 {
        [
            (fill_accum[0] / fill_count).clamp(0.12, 0.9),
            (fill_accum[1] / fill_count).clamp(0.12, 0.9),
            (fill_accum[2] / fill_count).clamp(0.12, 0.9),
        ]
    } else {
        [0.35, 0.45, 0.75]
    };
    ShLightProbe {
        ambient_rgb,
        key_dir,
        key_rgb,
        fill_rgb,
    }
}

fn splat_xz_bounds(splats: &[ParsedSplat]) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for s in splats {
        for c in 0..3 {
            min[c] = min[c].min(s.pos[c]);
            max[c] = max[c].max(s.pos[c]);
        }
    }
    if !min[0].is_finite() || !max[0].is_finite() {
        return ([-6.0, 0.0, -6.0], [6.0, 2.0, 6.0]);
    }
    for c in [0, 2] {
        if (max[c] - min[c]).abs() < 2.0 {
            let mid = 0.5 * (min[c] + max[c]);
            min[c] = mid - 3.0;
            max[c] = mid + 3.0;
        }
    }
    (min, max)
}

fn default_manifest_from_upload(
    name: String,
    description: String,
    slug: Option<String>,
    splats: &[ParsedSplat],
) -> SettingManifest {
    let clean_name = if name.trim().is_empty() {
        "Custom 3D Setting".to_string()
    } else {
        name.trim().to_string()
    };
    let clean_desc = if description.trim().is_empty() {
        "Custom uploaded Gaussian splat venue".to_string()
    } else {
        description.trim().to_string()
    };
    let generated_slug = slug
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            let base: String = clean_name
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let trimmed = base.trim_matches('-').to_string();
            if trimmed.is_empty() {
                format!("custom-{}", uuid::Uuid::new_v4().simple())
            } else {
                trimmed
            }
        });
    let (min_b, max_b) = splat_xz_bounds(splats);
    let floor_y = min_b[1].min(0.0);
    let walkable_min = Vec3::new(min_b[0], floor_y, min_b[2]);
    let walkable_max = Vec3::new(max_b[0], floor_y + 1.0, max_b[2]);
    let cx = 0.5 * (walkable_min.x + walkable_max.x);
    let cz = 0.5 * (walkable_min.z + walkable_max.z);
    let half_x = ((walkable_max.x - walkable_min.x) * 0.15).clamp(0.4, 1.0);
    SettingManifest {
        slug: generated_slug,
        name: clean_name,
        description: clean_desc,
        spawn_point_a: Pose3D {
            position: Vec3::new(cx - half_x, floor_y, cz),
            ..Default::default()
        },
        spawn_point_b: Pose3D {
            position: Vec3::new(cx + half_x, floor_y, cz),
            ..Default::default()
        },
        walkable_min,
        walkable_max,
        nav_polygons: vec![vec![
            Vec3::new(walkable_min.x, floor_y, walkable_min.z),
            Vec3::new(walkable_max.x, floor_y, walkable_min.z),
            Vec3::new(walkable_max.x, floor_y, walkable_max.z),
            Vec3::new(walkable_min.x, floor_y, walkable_max.z),
        ]],
        camera_presets: vec![CameraPreset {
            id: "arrival".into(),
            label: "Arrival".into(),
            eye: Vec3::new(cx, floor_y + 3.0, cz - 5.0),
            target: Vec3::new(cx, floor_y + 1.0, cz),
            fov_deg: 50.0,
        }],
        ambient_audio_url: None,
        sh_light_probe: extract_sh_light_probe(splats),
        zones: vec![ZoneDef {
            id: "arrival".into(),
            label: "Arrival".into(),
            center: Vec3::new(cx, floor_y, cz),
            radius_m: 2.0,
            description: "Meet here.".into(),
        }],
        affordances: vec![],
        activity_fsm: ActivityStateMachine {
            initial_state: "ready".into(),
            ..Default::default()
        },
    }
}

pub(crate) async fn process_and_store_setting(
    s: &AppState,
    mut manifest: SettingManifest,
    bytes: &[u8],
    format: &str,
    from_custom_manifest: bool,
) -> Result<SettingSummary> {
    if !s.development {
        return Err(ApiError::unavailable(
            "public asset moderation and durable object storage are not configured",
        ));
    }
    let validation = validate_splat(bytes, format)?;
    let splats = parse_splats(bytes, format)?;
    if from_custom_manifest {
        if manifest.sh_light_probe == ShLightProbe::default() {
            manifest.sh_light_probe = extract_sh_light_probe(&splats);
        }
        if manifest.nav_polygons.is_empty() {
            let (min_b, max_b) = splat_xz_bounds(&splats);
            let x0 = min_b[0].max(manifest.walkable_min.x);
            let x1 = max_b[0].min(manifest.walkable_max.x);
            let z0 = min_b[2].max(manifest.walkable_min.z);
            let z1 = max_b[2].min(manifest.walkable_max.z);
            let (ax0, ax1) = if x1 > x0 + 0.5 {
                (x0, x1)
            } else {
                (manifest.walkable_min.x, manifest.walkable_max.x)
            };
            let (az0, az1) = if z1 > z0 + 0.5 {
                (z0, z1)
            } else {
                (manifest.walkable_min.z, manifest.walkable_max.z)
            };
            let y = manifest.walkable_min.y;
            manifest.nav_polygons = vec![vec![
                Vec3::new(ax0, y, az0),
                Vec3::new(ax1, y, az0),
                Vec3::new(ax1, y, az1),
                Vec3::new(ax0, y, az1),
            ]];
        }
    }
    dma_sim::validate_manifest(&manifest).map_err(|e| ApiError::bad(e.to_string()))?;
    let stored_bytes = if format == "spz" {
        bytes.to_vec()
    } else {
        let spz = encode_spz_v2(&splats)?;
        validate_splat(&spz, "spz")?;
        spz
    };
    let id = SettingId::new();
    let url = format!("/api/v1/assets/setting/{id}");
    let summary = SettingSummary {
        setting_id: id,
        slug: manifest.slug.clone(),
        name: manifest.name.clone(),
        description: manifest.description.clone(),
        is_builtin: false,
        splat_cdn_url: url.clone(),
        splat_format: "spz".into(),
        gaussian_count: validation.gaussian_count as u32,
        manifest,
    };
    let mut d = s.dev.lock().await;
    if d.custom_settings.len() >= 100 {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "development setting quota".into(),
        ));
    }
    d.asset_blobs.insert(url, stored_bytes);
    d.custom_settings.insert(id, summary.clone());
    Ok(summary)
}

pub async fn avatars_from_images(
    State(s): State<AppState>,
    headers: HeaderMap,
    mut form: Multipart,
) -> Result<Json<AvatarSummary>> {
    let (human, _) = authorize_human_or_agent(&s, &headers).await?;
    let mut images: Vec<(Vec<u8>, &'static str)> = Vec::new();
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|_| ApiError::bad("invalid multipart upload"))?
    {
        let name = field.name().unwrap_or_default().to_owned();
        if !matches!(name.as_str(), "images" | "image" | "file") {
            continue;
        }
        let ct = field.content_type().map(str::to_ascii_lowercase);
        if let Some(ref media) = ct
            && !matches!(
                media.as_str(),
                "image/png" | "image/jpeg" | "image/jpg" | "image/webp" | "image/heic" | "image/heif"
            )
        {
            return Err(ApiError::bad(
                "reference images must be image/png, image/jpeg, image/webp or image/heic",
            ));
        }
        let data = field
            .bytes()
            .await
            .map_err(|_| ApiError::bad("invalid image payload"))?;
        if data.is_empty() || data.len() > MAX_AVATAR_IMAGE_BYTES {
            return Err(ApiError::bad("each reference image must be 1B–10 MB"));
        }
        // 13:3:1g: a HEIC becomes a JPEG before anything else reads it.
        let data = if crate::heic::is_heif(&data) {
            let jpeg = crate::heic::to_jpeg(data.to_vec()).await.map_err(ApiError::bad)?;
            if jpeg.len() > MAX_AVATAR_IMAGE_BYTES {
                return Err(ApiError::bad("each reference image must be 1B–10 MB"));
            }
            axum::body::Bytes::from(jpeg)
        } else {
            data
        };
        let reader = image::ImageReader::new(Cursor::new(data.as_ref()))
            .with_guessed_format()
            .map_err(|_| ApiError::bad("unrecognized image format"))?;
        let fmt = reader
            .format()
            .ok_or_else(|| ApiError::bad("unsupported image header"))?;
        let ext = match fmt {
            image::ImageFormat::Png => "png",
            image::ImageFormat::Jpeg => "jpg",
            image::ImageFormat::WebP => "webp",
            _ => {
                return Err(ApiError::bad(
                    "only PNG, JPEG, WebP and HEIC images are supported",
                ));
            }
        };
        let (w, h) = reader
            .into_dimensions()
            .map_err(|_| ApiError::bad("invalid image dimensions"))?;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err(ApiError::bad("image dimensions out of supported range"));
        }
        images.push((data.to_vec(), ext));
        if images.len() > 4 {
            return Err(ApiError::bad("upload between 1 and 4 reference images"));
        }
    }
    if images.is_empty() {
        return Err(ApiError::bad("at least 1 reference image is required"));
    }

    {
        let mut d = s.dev.lock().await;
        let now = Utc::now();
        let cutoff = now - Duration::days(1);
        let history = d.avatar_gen_usage.entry(human).or_default();
        history.retain(|ts| *ts > cutoff);
        if history.len() >= AVATAR_GEN_DAILY_QUOTA {
            return Err(ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "avatar generation fair-use quota reached".into(),
            ));
        }
        history.push(now);
    }

    let tripo_key = s
        .tripo_api_key
        .clone()
        .or_else(|| std::env::var("TRIPO_API_KEY").ok())
        .filter(|v| !v.trim().is_empty());
    let meshy_key = s
        .meshy_api_key
        .clone()
        .or_else(|| std::env::var("MESHY_API_KEY").ok())
        .filter(|v| !v.trim().is_empty());

    if tripo_key.is_some() || meshy_key.is_some() {
        let input_id = uuid::Uuid::new_v4();
        let input_path = format!("/api/v1/assets/avatar-input/{input_id}");
        {
            let mut d = s.dev.lock().await;
            d.asset_blobs.insert(input_path.clone(), images[0].0.clone());
        }
        let image_url = format!("{}{}", s.public_origin.trim_end_matches('/'), input_path);
        let provider: Box<dyn services::AvatarGenProvider> = if let Some(key) = tripo_key {
            Box::new(services::TripoAvatarProvider::new(key))
        } else {
            Box::new(services::MeshyAvatarProvider::new(meshy_key.unwrap()))
        };
        let _task_id = provider.submit(&image_url).await?;
        if !s.development {
            return Err(ApiError::unavailable(
                "3D avatar conversion queued with provider; asset storage callback not configured",
            ));
        }
    } else if !s.development {
        return Err(ApiError::unavailable(
            "avatar generation provider credentials (TRIPO_API_KEY or MESHY_API_KEY) not configured",
        ));
    }

    let id = AvatarId::new();
    let url = format!("/api/v1/assets/avatar/{id}");
    let glb = services::predefined_glb();
    let summary = AvatarSummary {
        avatar_id: id,
        name: "Photo-generated Avatar".into(),
        source_kind: "image_to_3d_dev_preview".into(),
        glb_uri: url.clone(),
        preview_url: String::new(),
        triangle_count: 12,
        is_predefined: false,
    };
    let mut d = s.dev.lock().await;
    d.asset_blobs.insert(url, glb);
    d.avatars.insert(id, summary.clone());
    d.avatar_owner.insert(id, human);
    Ok(Json(summary))
}

pub async fn upload_avatar(State(s): State<AppState>, req: Request) -> Result<Json<AvatarSummary>> {
    let (human, _) = authorize_human_or_agent(&s, req.headers()).await?;
    let is_multipart = req
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("multipart/form-data"));
    let (body, custom_name) = if is_multipart {
        let mut form = Multipart::from_request(req, &s)
            .await
            .map_err(|_| ApiError::bad("invalid multipart upload"))?;
        let mut payload = None;
        let mut name_field = None;
        while let Some(field) = form
            .next_field()
            .await
            .map_err(|_| ApiError::bad("invalid multipart field"))?
        {
            let fname = field.name().unwrap_or_default().to_owned();
            match fname.as_str() {
                "avatar" | "file" | "glb" => {
                    let data = field
                        .bytes()
                        .await
                        .map_err(|_| ApiError::bad("invalid avatar bytes"))?;
                    payload = Some(data);
                }
                "name" => {
                    let text = field
                        .text()
                        .await
                        .map_err(|_| ApiError::bad("invalid avatar name"))?;
                    if !text.trim().is_empty() {
                        name_field = Some(text.trim().to_string());
                    }
                }
                _ => {}
            }
        }
        (
            payload.ok_or_else(|| ApiError::bad("avatar GLB file required"))?,
            name_field,
        )
    } else {
        let data = Bytes::from_request(req, &s)
            .await
            .map_err(|_| ApiError::bad("invalid GLB payload"))?;
        (data, None)
    };
    let validation = services::validate_glb(&body)?;
    if !s.development {
        return Err(ApiError::unavailable(
            "public asset moderation and durable object storage are not configured",
        ));
    }
    let mut d = s.dev.lock().await;
    let count = d
        .avatars
        .values()
        .filter(|v| d.asset_blobs.contains_key(&v.glb_uri))
        .count();
    if count >= 100 {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "development asset quota".into(),
        ));
    }
    let id = AvatarId::new();
    let url = format!("/api/v1/assets/avatar/{id}");
    let summary = AvatarSummary {
        avatar_id: id,
        name: custom_name.unwrap_or_else(|| "Uploaded avatar".into()),
        source_kind: if validation.has_skin {
            "glb_rigged"
        } else {
            "glb_static_procedural_fallback"
        }
        .into(),
        glb_uri: url.clone(),
        preview_url: String::new(),
        triangle_count: validation.triangles as u32,
        is_predefined: false,
    };
    d.asset_blobs.insert(url, body.to_vec());
    d.avatars.insert(id, summary.clone());
    d.avatar_owner.insert(id, human);
    Ok(Json(summary))
}

pub async fn upload_setting(
    State(s): State<AppState>,
    headers: HeaderMap,
    mut form: Multipart,
) -> Result<Json<SettingSummary>> {
    let (_human, _) = authorize_human_or_agent(&s, &headers).await?;
    let mut manifest = None;
    let mut blob = None;
    let mut format = None;
    let mut name_field = String::new();
    let mut desc_field = String::new();
    let mut slug_field = None;
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|_| ApiError::bad("invalid multipart"))?
    {
        let name = field.name().unwrap_or_default().to_owned();
        let filename = field.file_name().unwrap_or_default().to_owned();
        let data = field
            .bytes()
            .await
            .map_err(|_| ApiError::bad("invalid multipart data"))?;
        match name.as_str() {
            "manifest" => {
                if data.len() > 256 * 1024 {
                    return Err(ApiError::bad("manifest too large"));
                }
                if !data.iter().all(u8::is_ascii_whitespace) {
                    manifest = Some(serde_json::from_slice::<SettingManifest>(&data)?);
                }
            }
            "splat" => {
                if blob.is_some() {
                    return Err(ApiError::bad("one splat required"));
                }
                format = filename.rsplit('.').next().map(str::to_lowercase);
                blob = Some(data)
            }
            "name" => {
                name_field = String::from_utf8_lossy(&data).trim().to_string();
            }
            "description" => {
                desc_field = String::from_utf8_lossy(&data).trim().to_string();
            }
            "slug" => {
                let text = String::from_utf8_lossy(&data).trim().to_string();
                if !text.is_empty() {
                    slug_field = Some(text);
                }
            }
            _ => return Err(ApiError::bad("unknown upload field")),
        }
    }
    let bytes = blob.ok_or_else(|| ApiError::bad("splat required"))?;
    let fmt = format.unwrap_or_default();
    let from_custom_manifest = manifest.is_some();
    let manifest = match manifest {
        Some(m) => m,
        None => {
            validate_splat(&bytes, &fmt)?;
            let splats = parse_splats(&bytes, &fmt)?;
            default_manifest_from_upload(name_field, desc_field, slug_field, &splats)
        }
    };
    let summary =
        process_and_store_setting(&s, manifest, &bytes, &fmt, from_custom_manifest).await?;
    Ok(Json(summary))
}

pub async fn fetch_asset(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((kind, id)): Path<(String, uuid::Uuid)>,
) -> Result<Response> {
    // Rooms that shared a setting publicly were retired (12:1:2g); every asset now needs a caller.
    let public_setting = false;
    if kind == "recording" {
        let token = human_token(&headers).ok_or_else(ApiError::unauthorized)?;
        let h = db::session_human(&s, &token).await?;
        let rec: store::DateRecordingRecord = db::load_or_403(&s, id).await?;
        if rec.owner_human_id != h {
            return Err(ApiError::forbidden());
        }
        let key = format!("/api/v1/assets/{kind}/{id}");
        let d = s.dev.lock().await;
        let bytes = d.asset_blobs.get(&key).ok_or_else(ApiError::forbidden)?;
        return Ok((
            [
                ("content-type", rec.content_type.as_str()),
                ("x-content-type-options", "nosniff"),
            ],
            bytes.clone(),
        )
            .into_response());
    }
    if !public_setting {
        let _ = authorize_human_or_agent(&s, &headers).await?;
    }
    let key = format!("/api/v1/assets/{kind}/{id}");
    let d = s.dev.lock().await;
    let bytes = d.asset_blobs.get(&key).ok_or_else(ApiError::forbidden)?;
    let mime = if kind == "avatar" {
        "model/gltf-binary"
    } else if kind == "avatar-input" {
        "image/png"
    } else {
        "application/octet-stream"
    };
    Ok((
        [
            ("content-type", mime),
            ("x-content-type-options", "nosniff"),
        ],
        bytes.clone(),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splat_records_reject_nan_zero_scales_and_overflow() {
        let mut b = vec![0u8; 32];
        for start in [12, 16, 20] {
            b[start..start + 4].copy_from_slice(&1f32.to_le_bytes());
        }
        assert_eq!(validate_splat(&b, "splat").unwrap().gaussian_count, 1);
        b[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(validate_splat(&b, "splat").is_err());
        assert!(validate_splat(&b[..31], "splat").is_err());
    }
    #[test]
    fn ascii_ply_must_match_vertex_count() {
        let b=b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nend_header\n0 0 0\n";
        assert_eq!(validate_splat(b, "ply").unwrap().gaussian_count, 1);
        assert!(validate_splat(b"ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nend_header\n0 0 0\n","ply").is_err());
    }
    #[test]
    fn ply_and_splat_transcode_to_valid_spz_and_extract_probe() {
        let ply = b"ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nproperty float f_dc_0\nproperty float f_dc_1\nproperty float f_dc_2\nend_header\n-2 0 -2 1.2 0.8 0.2\n2 1.5 2 0.5 0.3 0.1\n";
        let splats = parse_splats(ply, "ply").unwrap();
        let spz = encode_spz_v2(&splats).unwrap();
        assert_eq!(&spz[0..2], &[0x1f, 0x8b]);
        assert_eq!(validate_splat(&spz, "spz").unwrap().gaussian_count, 2);
        let probe = extract_sh_light_probe(&splats);
        assert_ne!(probe, ShLightProbe::default());
    }
}

/// What one development server keeps in memory only (12:1:2b): uploaded settings and avatars, their files, and
/// the avatar generation fair-use history. Never persisted and never in the cloud.
#[derive(Default)]
pub struct DevAssets(tokio::sync::Mutex<DevData>);
#[derive(Default)]
pub struct DevData {
    pub custom_settings: HashMap<SettingId, SettingSummary>,
    pub avatars: HashMap<AvatarId, AvatarSummary>,
    pub avatar_owner: HashMap<AvatarId, HumanId>,
    pub asset_blobs: HashMap<String, Vec<u8>>,
    pub avatar_gen_usage: HashMap<HumanId, Vec<DateTime<Utc>>>,
}
impl DevAssets {
    pub async fn lock(&self) -> tokio::sync::MutexGuard<'_, DevData> {
        self.0.lock().await
    }
    /// Drops an erased human's uploaded avatars and their files (13:6:4a).
    pub async fn forget(&self, h: HumanId, _agents: &[AgentId]) {
        let mut d = self.0.lock().await;
        let mine: Vec<AvatarId> = d.avatar_owner.iter().filter(|(_, o)| **o == h).map(|(a, _)| *a).collect();
        for a in mine {
            d.avatar_owner.remove(&a);
            if let Some(v) = d.avatars.remove(&a) {
                d.asset_blobs.remove(&v.glb_uri);
            }
        }
        d.avatar_gen_usage.remove(&h);
    }
}

/// The built-in settings (3D era; kept as the catalog date requests name, 12:1:2g).
pub fn builtin_settings() -> Vec<SettingSummary> {
    dma_sim::builtin_settings()
        .into_iter()
        .enumerate()
        .map(|(i, m)| SettingSummary {
            setting_id: SettingId(uuid::Uuid::from_u128(i as u128 + 1)),
            slug: m.slug.clone(),
            name: m.name.clone(),
            description: m.description.clone(),
            is_builtin: true,
            splat_cdn_url: String::new(),
            splat_format: "spz".into(),
            gaussian_count: 0,
            manifest: m,
        })
        .collect()
}
