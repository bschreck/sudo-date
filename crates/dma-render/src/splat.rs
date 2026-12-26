// Implements 6:2:1c, 6:2:1d, 6:2:1f

use anyhow::{Context, Result, bail};
use dma_domain::{SPLAT_MAX_GAUSSIANS, SPLAT_MAX_RAW_BYTES};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use glam::{Quat, Vec3};
use std::f32::consts::TAU;
use std::io::{Read, Write};

pub const SH_C0: f32 = 0.28209479177387814;
const SH_C1: f32 = 0.4886025119029199;
const SH_C2: [f32; 5] = [
    1.0925484305920792,
    -1.0925484305920792,
    0.31539156525252005,
    -1.0925484305920792,
    0.5462742152960396,
];
const SH_C3: [f32; 7] = [
    -0.5900435899266435,
    2.890611442640554,
    -0.4570457994644658,
    0.3731763325901154,
    -0.4570457994644658,
    1.445305721320277,
    -0.5900435899266435,
];

const SPZ_MAGIC: u32 = 0x5053_474e; // "NGSP" LE
const DMA_SPLAT_MAGIC: u32 = 0x5341_4d44; // "DMAS" LE
const SPZ_COLOR_SCALE: f32 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaussianSplat {
    pub position: [f32; 3],
    pub scale: [f32; 3],
    pub rotation: [f32; 4], // [x, y, z, w] normalized
    pub opacity: f32,       // [0.0, 1.0]
    pub sh_dc: [f32; 3],
    pub sh_rest: [[f32; 3]; 15],
}

impl Default for GaussianSplat {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            scale: [0.05, 0.05, 0.05],
            rotation: [0.0, 0.0, 0.0, 1.0],
            opacity: 1.0,
            sh_dc: [0.0; 3],
            sh_rest: [[0.0; 3]; 15],
        }
    }
}

impl GaussianSplat {
    #[must_use]
    pub fn from_linear_rgb(
        position: [f32; 3],
        scale: [f32; 3],
        rotation: [f32; 4],
        opacity: f32,
        rgb: [f32; 3],
    ) -> Self {
        let q = normalize_quat(rotation);
        Self {
            position,
            scale: [
                scale[0].max(1e-4),
                scale[1].max(1e-4),
                scale[2].max(1e-4),
            ],
            rotation: q,
            opacity: opacity.clamp(0.0, 1.0),
            sh_dc: [
                (rgb[0] - 0.5) / SH_C0,
                (rgb[1] - 0.5) / SH_C0,
                (rgb[2] - 0.5) / SH_C0,
            ],
            sh_rest: [[0.0; 3]; 15],
        }
    }

    #[must_use]
    pub fn base_rgb(&self) -> [f32; 3] {
        [
            (0.5 + SH_C0 * self.sh_dc[0]).max(0.0),
            (0.5 + SH_C0 * self.sh_dc[1]).max(0.0),
            (0.5 + SH_C0 * self.sh_dc[2]).max(0.0),
        ]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GaussianCloud {
    pub splats: Vec<GaussianSplat>,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    pub sh_degree: u8,
}

impl GaussianCloud {
    #[must_use]
    pub fn new(splats: Vec<GaussianSplat>, sh_degree: u8) -> Self {
        let (aabb_min, aabb_max) = compute_aabb(&splats);
        Self {
            splats,
            aabb_min,
            aabb_max,
            sh_degree: sh_degree.min(3),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.splats.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.splats.is_empty()
    }

    /// Evaluates view-dependent spherical harmonics color for a splat given camera world position.
    #[must_use]
    pub fn evaluate_sh_rgb(&self, splat: &GaussianSplat, camera_pos: Vec3) -> [f32; 3] {
        let mut r = 0.5 + SH_C0 * splat.sh_dc[0];
        let mut g = 0.5 + SH_C0 * splat.sh_dc[1];
        let mut b = 0.5 + SH_C0 * splat.sh_dc[2];

        if self.sh_degree == 0 {
            return [r.max(0.0), g.max(0.0), b.max(0.0)];
        }

        let pos = Vec3::from_array(splat.position);
        let dir = (pos - camera_pos).normalize_or_zero();
        let (x, y, z) = (dir.x, dir.y, dir.z);

        let sh = &splat.sh_rest;
        r += SH_C1 * (-y * sh[0][0] + z * sh[1][0] - x * sh[2][0]);
        g += SH_C1 * (-y * sh[0][1] + z * sh[1][1] - x * sh[2][1]);
        b += SH_C1 * (-y * sh[0][2] + z * sh[1][2] - x * sh[2][2]);

        if self.sh_degree >= 2 {
            let xx = x * x;
            let yy = y * y;
            let zz = z * z;
            let xy = x * y;
            let yz = y * z;
            let xz = x * z;
            let b2 = [
                SH_C2[0] * xy,
                SH_C2[1] * yz,
                SH_C2[2] * (2.0 * zz - xx - yy),
                SH_C2[3] * xz,
                SH_C2[4] * (xx - yy),
            ];
            for (i, w) in b2.iter().enumerate() {
                r += w * sh[3 + i][0];
                g += w * sh[3 + i][1];
                b += w * sh[3 + i][2];
            }
        }

        if self.sh_degree >= 3 {
            let xx = x * x;
            let yy = y * y;
            let zz = z * z;
            let b3 = [
                SH_C3[0] * y * (3.0 * xx - yy),
                SH_C3[1] * x * y * z,
                SH_C3[2] * y * (4.0 * zz - xx - yy),
                SH_C3[3] * z * (2.0 * zz - 3.0 * xx - 3.0 * yy),
                SH_C3[4] * x * (4.0 * zz - xx - yy),
                SH_C3[5] * z * (xx - yy),
                SH_C3[6] * x * (xx - 3.0 * yy),
            ];
            for (i, w) in b3.iter().enumerate() {
                r += w * sh[8 + i][0];
                g += w * sh[8 + i][1];
                b += w * sh[8 + i][2];
            }
        }

        [r.max(0.0), g.max(0.0), b.max(0.0)]
    }

    /// Parses gzip-compressed Niantic `.spz` (v1/v2/v3) or custom compact `DMAS` binary fallback.
    pub fn parse_spz(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > SPLAT_MAX_RAW_BYTES {
            bail!("SPZ payload exceeds SPLAT_MAX_RAW_BYTES");
        }

        let raw = if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
            let decoder = GzDecoder::new(bytes);
            let mut out = Vec::new();
            decoder
                .take((SPLAT_MAX_RAW_BYTES + 1) as u64)
                .read_to_end(&mut out)
                .context("failed to gunzip SPZ stream")?;
            if out.len() > SPLAT_MAX_RAW_BYTES {
                bail!("decompressed SPZ payload exceeds SPLAT_MAX_RAW_BYTES");
            }
            out
        } else {
            bytes.to_vec()
        };

        if raw.len() < 16 {
            bail!("SPZ payload too short for 16-byte header");
        }

        let magic = u32::from_le_bytes(raw[0..4].try_into()?);
        if magic == DMA_SPLAT_MAGIC {
            return parse_dmas_fallback(&raw);
        }
        if magic != SPZ_MAGIC {
            bail!("invalid SPZ magic: 0x{magic:08x}");
        }

        let version = u32::from_le_bytes(raw[4..8].try_into()?);
        if !(1..=3).contains(&version) {
            bail!("unsupported SPZ version {version}");
        }
        let num_points = u32::from_le_bytes(raw[8..12].try_into()?) as usize;
        if num_points > SPLAT_MAX_GAUSSIANS {
            bail!("SPZ gaussian count {num_points} exceeds SPLAT_MAX_GAUSSIANS");
        }
        let sh_degree = raw[12];
        if sh_degree > 3 {
            bail!("invalid SPZ sh_degree {sh_degree}");
        }
        let fractional_bits = raw[13];
        let _flags = raw[14];

        let mut offset = 16usize;
        let pos_stride = if version == 1 { 12 } else { 9 };
        let pos_bytes = num_points
            .checked_mul(pos_stride)
            .context("position byte count overflow")?;
        let alpha_bytes = num_points;
        let color_bytes = num_points * 3;
        let scale_bytes = num_points * 3;
        let rot_stride = if version >= 3 { 4 } else { 3 };
        let rot_bytes = num_points * rot_stride;
        let sh_dim = sh_dim_for_degree(sh_degree);
        let sh_bytes = num_points * sh_dim * 3;

        let expected = offset + pos_bytes + alpha_bytes + color_bytes + scale_bytes + rot_bytes + sh_bytes;
        if raw.len() < expected {
            bail!(
                "truncated SPZ buffer: expected at least {expected} bytes, got {}",
                raw.len()
            );
        }

        let pos_slice = &raw[offset..offset + pos_bytes];
        offset += pos_bytes;
        let alpha_slice = &raw[offset..offset + alpha_bytes];
        offset += alpha_bytes;
        let color_slice = &raw[offset..offset + color_bytes];
        offset += color_bytes;
        let scale_slice = &raw[offset..offset + scale_bytes];
        offset += scale_bytes;
        let rot_slice = &raw[offset..offset + rot_bytes];
        offset += rot_bytes;
        let sh_slice = &raw[offset..offset + sh_bytes];

        let pos_scale = 1.0f32 / ((1u32 << fractional_bits.min(24)) as f32);
        let mut splats = Vec::with_capacity(num_points);

        for i in 0..num_points {
            let position = if version == 1 {
                let b = i * 12;
                [
                    f32::from_le_bytes(pos_slice[b..b + 4].try_into()?),
                    f32::from_le_bytes(pos_slice[b + 4..b + 8].try_into()?),
                    f32::from_le_bytes(pos_slice[b + 8..b + 12].try_into()?),
                ]
            } else {
                let b = i * 9;
                [
                    decode_i24_le(&pos_slice[b..b + 3]) as f32 * pos_scale,
                    decode_i24_le(&pos_slice[b + 3..b + 6]) as f32 * pos_scale,
                    decode_i24_le(&pos_slice[b + 6..b + 9]) as f32 * pos_scale,
                ]
            };

            let opacity = (alpha_slice[i] as f32 / 255.0).clamp(0.0, 1.0);

            let c_off = i * 3;
            let sh_dc = [
                (color_slice[c_off] as f32 / 255.0 - 0.5) / SPZ_COLOR_SCALE,
                (color_slice[c_off + 1] as f32 / 255.0 - 0.5) / SPZ_COLOR_SCALE,
                (color_slice[c_off + 2] as f32 / 255.0 - 0.5) / SPZ_COLOR_SCALE,
            ];

            let scale = [
                (scale_slice[c_off] as f32 / 16.0 - 10.0).exp(),
                (scale_slice[c_off + 1] as f32 / 16.0 - 10.0).exp(),
                (scale_slice[c_off + 2] as f32 / 16.0 - 10.0).exp(),
            ];

            let rotation = if version >= 3 {
                let r_off = i * 4;
                let packed = u32::from_le_bytes(rot_slice[r_off..r_off + 4].try_into()?);
                decode_smallest_three_quat(packed)
            } else {
                let r_off = i * 3;
                let x = rot_slice[r_off] as f32 / 127.5 - 1.0;
                let y = rot_slice[r_off + 1] as f32 / 127.5 - 1.0;
                let z = rot_slice[r_off + 2] as f32 / 127.5 - 1.0;
                let w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
                normalize_quat([x, y, z, w])
            };

            let mut sh_rest = [[0.0f32; 3]; 15];
            for k in 0..sh_dim {
                let s_off = (i * sh_dim + k) * 3;
                sh_rest[k] = [
                    (sh_slice[s_off] as f32 - 128.0) / 128.0,
                    (sh_slice[s_off + 1] as f32 - 128.0) / 128.0,
                    (sh_slice[s_off + 2] as f32 - 128.0) / 128.0,
                ];
            }

            if !position.iter().all(|v| v.is_finite()) || !scale.iter().all(|v| v.is_finite()) {
                bail!("non-finite splat geometry in SPZ at index {i}");
            }

            splats.push(GaussianSplat {
                position,
                scale,
                rotation,
                opacity,
                sh_dc,
                sh_rest,
            });
        }

        Ok(Self::new(splats, sh_degree))
    }

    /// Encodes the cloud into gzip-compressed Niantic SPZ v2 bytes.
    pub fn to_spz_bytes(&self) -> Result<Vec<u8>> {
        let num_points = self.splats.len();
        let sh_degree = self.sh_degree.min(3);
        let sh_dim = sh_dim_for_degree(sh_degree);
        let fractional_bits: u8 = 12;
        let pos_scale = (1u32 << fractional_bits) as f32;

        let mut raw = Vec::with_capacity(
            16 + num_points * (9 + 1 + 3 + 3 + 3 + sh_dim * 3),
        );
        raw.extend_from_slice(&SPZ_MAGIC.to_le_bytes());
        raw.extend_from_slice(&2u32.to_le_bytes());
        raw.extend_from_slice(&(num_points as u32).to_le_bytes());
        raw.push(sh_degree);
        raw.push(fractional_bits);
        raw.push(0); // flags
        raw.push(0); // reserved

        for s in &self.splats {
            for &c in &s.position {
                let q = (c * pos_scale).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
                let bytes = q.to_le_bytes();
                raw.extend_from_slice(&bytes[0..3]);
            }
        }
        for s in &self.splats {
            raw.push((s.opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
        for s in &self.splats {
            for &dc in &s.sh_dc {
                let v = ((dc * SPZ_COLOR_SCALE + 0.5) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                raw.push(v);
            }
        }
        for s in &self.splats {
            for &sc in &s.scale {
                let log_s = sc.max(1e-5).ln();
                let v = ((log_s + 10.0) * 16.0).round().clamp(0.0, 255.0) as u8;
                raw.push(v);
            }
        }
        for s in &self.splats {
            let mut q = normalize_quat(s.rotation);
            if q[3] < 0.0 {
                q = [-q[0], -q[1], -q[2], -q[3]];
            }
            for &c in &q[0..3] {
                let v = ((c + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                raw.push(v);
            }
        }
        for s in &self.splats {
            for k in 0..sh_dim {
                for &c in &s.sh_rest[k] {
                    let v = (c * 128.0 + 128.0).round().clamp(0.0, 255.0) as u8;
                    raw.push(v);
                }
            }
        }

        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&raw)?;
        Ok(encoder.finish()?)
    }

    /// Parses ASCII or binary little-endian (or big-endian) 3DGS `.ply` files.
    pub fn parse_ply(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > SPLAT_MAX_RAW_BYTES {
            bail!("PLY payload exceeds SPLAT_MAX_RAW_BYTES");
        }

        let header_end = find_ply_header_end(bytes)
            .context("missing 'end_header' in PLY file")?;
        let header_str = std::str::from_utf8(&bytes[..header_end])
            .context("PLY header is not valid UTF-8")?;

        let mut format = None;
        let mut vertex_count: Option<usize> = None;
        let mut in_vertex_element = false;
        let mut props: Vec<(String, PlyPropType)> = Vec::new();

        for raw_line in header_str.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with("comment") || line == "ply" || line == "end_header" {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            match parts.as_slice() {
                ["format", fmt, _ver] => {
                    format = Some(match *fmt {
                        "ascii" => PlyFormat::Ascii,
                        "binary_little_endian" => PlyFormat::BinaryLittleEndian,
                        "binary_big_endian" => PlyFormat::BinaryBigEndian,
                        other => bail!("unsupported PLY format '{other}'"),
                    });
                }
                ["element", name, count_str] => {
                    in_vertex_element = *name == "vertex";
                    if in_vertex_element {
                        let count: usize = count_str.parse().context("invalid PLY vertex count")?;
                        if count > SPLAT_MAX_GAUSSIANS {
                            bail!("PLY vertex count {count} exceeds SPLAT_MAX_GAUSSIANS");
                        }
                        vertex_count = Some(count);
                    }
                }
                ["property", ty, name] if in_vertex_element => {
                    props.push(((*name).to_string(), PlyPropType::from_str(ty)?));
                }
                _ => {}
            }
        }

        let format = format.context("missing PLY format line")?;
        let vertex_count = vertex_count.context("missing PLY vertex element")?;
        if props.is_empty() {
            bail!("PLY vertex element has no properties");
        }

        let prop_idx = |name: &str| props.iter().position(|(n, _)| n == name);
        let idx_x = prop_idx("x").context("PLY missing 'x'")?;
        let idx_y = prop_idx("y").context("PLY missing 'y'")?;
        let idx_z = prop_idx("z").context("PLY missing 'z'")?;
        let idx_dc = [prop_idx("f_dc_0"), prop_idx("f_dc_1"), prop_idx("f_dc_2")];
        let idx_rgb = [prop_idx("red"), prop_idx("green"), prop_idx("blue")];
        let idx_opacity = prop_idx("opacity");
        let idx_scale = [prop_idx("scale_0"), prop_idx("scale_1"), prop_idx("scale_2")];
        let idx_rot = [
            prop_idx("rot_0"),
            prop_idx("rot_1"),
            prop_idx("rot_2"),
            prop_idx("rot_3"),
        ];

        let mut rest_indices = Vec::new();
        for k in 0..45 {
            if let Some(idx) = prop_idx(&format!("f_rest_{k}")) {
                rest_indices.push((k, idx));
            }
        }
        let max_rest_count = rest_indices.iter().map(|(k, _)| k + 1).max().unwrap_or(0);
        let sh_degree = if max_rest_count >= 45 {
            3
        } else if max_rest_count >= 24 {
            2
        } else if max_rest_count >= 9 {
            1
        } else {
            0
        };

        let body = &bytes[header_end..];
        let mut splats = Vec::with_capacity(vertex_count);
        let mut values = vec![0.0f32; props.len()];

        match format {
            PlyFormat::Ascii => {
                let text = std::str::from_utf8(body).context("ASCII PLY body is not UTF-8")?;
                let mut lines = text.lines().filter(|l| !l.trim().is_empty());
                for v_i in 0..vertex_count {
                    let line = lines
                        .next()
                        .with_context(|| format!("unexpected EOF in ASCII PLY at vertex {v_i}"))?;
                    let mut tokens = line.split_whitespace();
                    for (p_i, (_, ty)) in props.iter().enumerate() {
                        let tok = tokens
                            .next()
                            .with_context(|| format!("missing property {p_i} at vertex {v_i}"))?;
                        let val: f32 = tok
                            .parse()
                            .with_context(|| format!("invalid float '{tok}' at vertex {v_i}"))?;
                        values[p_i] = if matches!(ty, PlyPropType::U8) && val > 1.0 {
                            val / 255.0
                        } else {
                            val
                        };
                    }
                    splats.push(build_splat_from_ply_values(
                        &values,
                        idx_x,
                        idx_y,
                        idx_z,
                        idx_dc,
                        idx_rgb,
                        idx_opacity,
                        idx_scale,
                        idx_rot,
                        &rest_indices,
                        max_rest_count,
                    )?);
                }
            }
            PlyFormat::BinaryLittleEndian | PlyFormat::BinaryBigEndian => {
                let little = matches!(format, PlyFormat::BinaryLittleEndian);
                let row_size: usize = props.iter().map(|(_, t)| t.byte_size()).sum();
                let needed = vertex_count
                    .checked_mul(row_size)
                    .context("PLY binary size overflow")?;
                if body.len() < needed {
                    bail!(
                        "truncated binary PLY: expected {needed} bytes, got {}",
                        body.len()
                    );
                }
                for v_i in 0..vertex_count {
                    let mut cursor = v_i * row_size;
                    for (p_i, (_, ty)) in props.iter().enumerate() {
                        let sz = ty.byte_size();
                        values[p_i] = ty.read_f32(&body[cursor..cursor + sz], little);
                        cursor += sz;
                    }
                    splats.push(build_splat_from_ply_values(
                        &values,
                        idx_x,
                        idx_y,
                        idx_z,
                        idx_dc,
                        idx_rgb,
                        idx_opacity,
                        idx_scale,
                        idx_rot,
                        &rest_indices,
                        max_rest_count,
                    )?);
                }
            }
        }

        Ok(Self::new(splats, sh_degree))
    }

    /// Encodes the cloud into a binary little-endian 3DGS `.ply` buffer.
    #[must_use]
    pub fn to_ply_binary(&self) -> Vec<u8> {
        let header = format!(
            "ply\n\
             format binary_little_endian 1.0\n\
             element vertex {}\n\
             property float x\n\
             property float y\n\
             property float z\n\
             property float f_dc_0\n\
             property float f_dc_1\n\
             property float f_dc_2\n\
             property float opacity\n\
             property float scale_0\n\
             property float scale_1\n\
             property float scale_2\n\
             property float rot_0\n\
             property float rot_1\n\
             property float rot_2\n\
             property float rot_3\n\
             end_header\n",
            self.splats.len()
        );
        let mut out = Vec::with_capacity(header.len() + self.splats.len() * 14 * 4);
        out.extend_from_slice(header.as_bytes());
        for s in &self.splats {
            let clamped = s.opacity.clamp(1e-4, 1.0 - 1e-4);
            let logit = (clamped / (1.0 - clamped)).ln();
            let floats = [
                s.position[0],
                s.position[1],
                s.position[2],
                s.sh_dc[0],
                s.sh_dc[1],
                s.sh_dc[2],
                logit,
                s.scale[0].max(1e-5).ln(),
                s.scale[1].max(1e-5).ln(),
                s.scale[2].max(1e-5).ln(),
                s.rotation[3],
                s.rotation[0],
                s.rotation[1],
                s.rotation[2],
            ];
            for f in floats {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        out
    }

    /// Parses standard 32-byte-per-Gaussian `.splat` binary files.
    pub fn parse_splat(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > SPLAT_MAX_RAW_BYTES {
            bail!(".splat payload exceeds SPLAT_MAX_RAW_BYTES");
        }
        if bytes.is_empty() || bytes.len() % 32 != 0 {
            bail!(
                "invalid .splat length {}: must be a non-empty multiple of 32 bytes",
                bytes.len()
            );
        }
        let count = bytes.len() / 32;
        if count > SPLAT_MAX_GAUSSIANS {
            bail!(".splat gaussian count {count} exceeds SPLAT_MAX_GAUSSIANS");
        }

        let mut splats = Vec::with_capacity(count);
        for chunk in bytes.chunks_exact(32) {
            let pos = [
                f32::from_le_bytes(chunk[0..4].try_into()?),
                f32::from_le_bytes(chunk[4..8].try_into()?),
                f32::from_le_bytes(chunk[8..12].try_into()?),
            ];
            let scale = [
                f32::from_le_bytes(chunk[12..16].try_into()?).max(1e-4),
                f32::from_le_bytes(chunk[16..20].try_into()?).max(1e-4),
                f32::from_le_bytes(chunk[20..24].try_into()?).max(1e-4),
            ];
            if !pos.iter().all(|v| v.is_finite()) || !scale.iter().all(|v| v.is_finite()) {
                bail!("non-finite float in .splat record");
            }
            let rgb = [
                chunk[24] as f32 / 255.0,
                chunk[25] as f32 / 255.0,
                chunk[26] as f32 / 255.0,
            ];
            let opacity = chunk[27] as f32 / 255.0;
            let rw = (chunk[28] as f32 - 128.0) / 128.0;
            let rx = (chunk[29] as f32 - 128.0) / 128.0;
            let ry = (chunk[30] as f32 - 128.0) / 128.0;
            let rz = (chunk[31] as f32 - 128.0) / 128.0;

            splats.push(GaussianSplat::from_linear_rgb(
                pos,
                scale,
                [rx, ry, rz, rw],
                opacity,
                rgb,
            ));
        }

        Ok(Self::new(splats, 0))
    }

    #[must_use]
    pub fn to_splat_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.splats.len() * 32);
        for s in &self.splats {
            for &p in &s.position {
                out.extend_from_slice(&p.to_le_bytes());
            }
            for &sc in &s.scale {
                out.extend_from_slice(&sc.to_le_bytes());
            }
            let rgb = s.base_rgb();
            out.push((rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8);
            out.push((rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8);
            out.push((rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8);
            out.push((s.opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
            let q = normalize_quat(s.rotation);
            out.push((q[3] * 128.0 + 128.0).round().clamp(0.0, 255.0) as u8);
            out.push((q[0] * 128.0 + 128.0).round().clamp(0.0, 255.0) as u8);
            out.push((q[1] * 128.0 + 128.0).round().clamp(0.0, 255.0) as u8);
            out.push((q[2] * 128.0 + 128.0).round().clamp(0.0, 255.0) as u8);
        }
        out
    }

    /// Returns a venue-tailored Spherical Harmonics 3-point lighting probe for flattering character shading.
    #[must_use]
    pub fn venue_light_probe(slug: &str) -> dma_proto::ShLightProbe {
        match slug {
            "bioluminescent-conservatory" => dma_proto::ShLightProbe {
                ambient_rgb: [0.28, 0.42, 0.46],
                key_dir: [0.35, 0.68, 0.64],
                key_rgb: [0.78, 1.05, 0.94],
                fill_rgb: [0.52, 0.38, 0.78],
            },
            "midnight-vinyl-jazz-lounge" | "moonlit-jazz-lounge" => dma_proto::ShLightProbe {
                ambient_rgb: [0.36, 0.28, 0.34],
                key_dir: [0.40, 0.62, 0.67],
                key_rgb: [1.14, 0.80, 0.52],
                fill_rgb: [0.44, 0.36, 0.66],
            },
            "starlit-pier-observatory" | "sunset-observatory" => dma_proto::ShLightProbe {
                ambient_rgb: [0.32, 0.36, 0.50],
                key_dir: [-0.38, 0.64, 0.66],
                key_rgb: [0.96, 0.92, 0.86],
                fill_rgb: [0.36, 0.52, 0.86],
            },
            "neon-ramen-alley" => dma_proto::ShLightProbe {
                ambient_rgb: [0.34, 0.28, 0.44],
                key_dir: [-0.44, 0.58, 0.68],
                key_rgb: [1.12, 0.68, 0.54],
                fill_rgb: [0.34, 0.66, 0.92],
            },
            "sculpture-garden-courtyard" => dma_proto::ShLightProbe {
                ambient_rgb: [0.36, 0.38, 0.44],
                key_dir: [0.36, 0.68, 0.64],
                key_rgb: [1.02, 0.95, 0.84],
                fill_rgb: [0.40, 0.50, 0.72],
            },
            "lantern-tea-house" => dma_proto::ShLightProbe {
                ambient_rgb: [0.40, 0.32, 0.34],
                key_dir: [0.38, 0.62, 0.68],
                key_rgb: [1.16, 0.84, 0.54],
                fill_rgb: [0.42, 0.44, 0.68],
            },
            _ => dma_proto::ShLightProbe {
                ambient_rgb: [0.42, 0.35, 0.42],
                key_dir: [0.42, 0.62, 0.66],
                key_rgb: [1.16, 0.88, 0.66],
                fill_rgb: [0.42, 0.50, 0.78],
            },
        }
    }

    /// Generates a dense, cohesive offline architectural 3D Gaussian Splat venue (~9,000–15,000 Gaussians).
    #[must_use]
    pub fn synthetic_venue_fixture(slug: &str) -> Self {
        let mut v = VenueBuilder::with_capacity(14_500);
        match slug {
            "bioluminescent-conservatory" => build_conservatory_venue(&mut v),
            "midnight-vinyl-jazz-lounge" | "moonlit-jazz-lounge" => build_jazz_lounge_venue(&mut v),
            "starlit-pier-observatory" | "sunset-observatory" => build_pier_observatory_venue(&mut v),
            "neon-ramen-alley" => build_neon_ramen_venue(&mut v),
            "sculpture-garden-courtyard" => build_sculpture_courtyard_venue(&mut v),
            "lantern-tea-house" => build_lantern_tea_house_venue(&mut v),
            _ => build_sunset_rooftop_bistro(&mut v),
        }
        Self::new(v.splats, 0)
    }

    /// Dense red/gold splat wall at z = 0.0 with alpha >= 0.95 for golden depth-occlusion tests.
    #[must_use]
    pub fn synthetic_occlusion_wall_fixture() -> Self {
        let mut splats = Vec::new();
        let nx = 36i32;
        let ny = 22i32;
        for iy in 0..=ny {
            for ix in -nx / 2..=nx / 2 {
                let x = ix as f32 * 0.11;
                let y = 0.05 + iy as f32 * 0.11;
                let is_gold = (ix + iy) % 3 == 0;
                let rgb = if is_gold {
                    [0.98, 0.72, 0.02]
                } else {
                    [0.94, 0.16, 0.02]
                };
                splats.push(GaussianSplat::from_linear_rgb(
                    [x, y, 0.0],
                    [0.14, 0.14, 0.02],
                    [0.0, 0.0, 0.0, 1.0],
                    0.96,
                    rgb,
                ));
            }
        }
        Self::new(splats, 0)
    }
}

struct VenueBuilder {
    splats: Vec<GaussianSplat>,
    rng_state: u64,
}

impl VenueBuilder {
    fn with_capacity(cap: usize) -> Self {
        Self {
            splats: Vec::with_capacity(cap),
            rng_state: 0x9E37_79B9_7F4A_7C15,
        }
    }

    #[inline]
    fn rand01(&mut self) -> f32 {
        self.rng_state = self.rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z = z ^ (z >> 31);
        ((z >> 40) as u32) as f32 / ((1u32 << 24) as f32)
    }

    #[inline]
    fn rand_signed(&mut self) -> f32 {
        self.rand01() * 2.0 - 1.0
    }

    #[inline]
    fn push(&mut self, pos: [f32; 3], scale: [f32; 3], rot: [f32; 4], opacity: f32, rgb: [f32; 3]) {
        if self.splats.len() < 16_000 {
            self.splats
                .push(GaussianSplat::from_linear_rgb(pos, scale, rot, opacity, rgb));
        }
    }

    #[inline]
    fn push_upright(&mut self, pos: [f32; 3], scale: [f32; 3], opacity: f32, rgb: [f32; 3]) {
        self.push(pos, scale, [0.0, 0.0, 0.0, 1.0], opacity, rgb);
    }

    /// Emissive bulb/flame with crisp HDR core + soft volumetric bloom halo.
    fn add_glow_bulb(&mut self, pos: [f32; 3], core_r: f32, halo_r: f32, core_rgb: [f32; 3], halo_rgb: [f32; 3]) {
        self.push_upright(pos, [core_r, core_r * 1.12, core_r], 0.94, core_rgb);
        self.push_upright(pos, [halo_r * 0.48, halo_r * 0.48, halo_r * 0.48], 0.16, halo_rgb);
        self.push_upright(pos, [halo_r * 0.85, halo_r * 0.85, halo_r * 0.85], 0.05, halo_rgb);
    }

    /// Linear architectural beam/column packed with oriented overlapping Gaussians.
    fn add_beam(
        &mut self,
        p0: [f32; 3],
        p1: [f32; 3],
        thickness: f32,
        steps: usize,
        opacity: f32,
        rgb: [f32; 3],
    ) {
        let a = Vec3::from_array(p0);
        let b = Vec3::from_array(p1);
        let delta = b - a;
        let len = delta.length();
        if len < 1e-4 || steps == 0 {
            return;
        }
        let dir = delta / len;
        let rot = Quat::from_rotation_arc(Vec3::Y, dir).to_array();
        let seg_len = (len / steps as f32) * 0.78;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let p = a.lerp(b, t);
            let shade = 0.94 + 0.12 * self.rand01();
            self.push(
                p.to_array(),
                [thickness, seg_len.max(thickness), thickness],
                rot,
                opacity,
                [rgb[0] * shade, rgb[1] * shade, rgb[2] * shade],
            );
        }
    }

    /// Drooping catenary fairy-light cable with warm glowing bulbs between two 3D anchors.
    fn add_string_lights(
        &mut self,
        p0: [f32; 3],
        p1: [f32; 3],
        sag: f32,
        bulb_count: usize,
        core_rgb: [f32; 3],
        halo_rgb: [f32; 3],
    ) {
        let a = Vec3::from_array(p0);
        let b = Vec3::from_array(p1);
        for i in 0..=bulb_count {
            let t = i as f32 / bulb_count.max(1) as f32;
            let mut p = a.lerp(b, t);
            p.y -= sag * 4.0 * t * (1.0 - t);
            // Dark cord segment
            self.push_upright(p.to_array(), [0.022, 0.015, 0.022], 0.70, [0.04, 0.04, 0.05]);
            if i > 0 && i < bulb_count {
                let bulb_pos = [p.x, p.y - 0.035, p.z];
                self.add_glow_bulb(bulb_pos, 0.032, 0.24, core_rgb, halo_rgb);
            }
        }
    }

    /// Dense tiled terrace/courtyard floor with baked warm point-light pools and soft perimeter feathering.
    #[allow(clippy::too_many_arguments)]
    fn add_lit_tiled_floor(
        &mut self,
        half_x: f32,
        z_min: f32,
        z_max: f32,
        step: f32,
        tile_a: [f32; 3],
        tile_b: [f32; 3],
        grout: [f32; 3],
        light_pools: &[([f32; 2], f32, [f32; 3])],
    ) {
        let nx = ((half_x * 2.0) / step).round() as i32;
        let nz = ((z_max - z_min) / step).round() as i32;
        for iz in 0..=nz {
            let z = z_min + iz as f32 * step;
            let edge_z = ((z - z_min).min(z_max - z) / 0.65).clamp(0.18, 1.0);
            for ix in 0..=nx {
                let x = -half_x + ix as f32 * step;
                let edge_x = ((half_x - x.abs()) / 0.65).clamp(0.18, 1.0);
                let edge_alpha = (edge_x * edge_z).clamp(0.20, 0.96);

                let tx = (x * 1.35).floor() as i32;
                let tz = (z * 1.35).floor() as i32;
                let checker = (tx + tz).rem_euclid(2) == 0;
                let base = if (ix + iz) % 5 == 0 {
                    grout
                } else if checker {
                    tile_a
                } else {
                    tile_b
                };

                let jitter = 0.92 + 0.16 * self.rand01();
                let mut rgb = [base[0] * jitter, base[1] * jitter, base[2] * jitter];

                for &(lp, radius, lcol) in light_pools {
                    let dx = x - lp[0];
                    let dz = z - lp[1];
                    let d2 = dx * dx + dz * dz;
                    let w = (-d2 / (radius * radius)).exp();
                    rgb[0] += lcol[0] * w;
                    rgb[1] += lcol[1] * w;
                    rgb[2] += lcol[2] * w;
                }

                let jx = self.rand_signed() * step * 0.08;
                let jz = self.rand_signed() * step * 0.08;
                let sy = 0.008;
                let sxz = step * 0.56;
                self.push_upright([x + jx, -0.026, z + jz], [sxz, sy, sxz], edge_alpha, rgb);
            }
        }
    }

    /// Intimate round bistro table with pedestal, linen runner, flickering candle centerpiece, wine glasses & chairs.
    fn add_bistro_table_set(&mut self, cx: f32, cz: f32, top_rgb: [f32; 3], chair_rgb: [f32; 3]) {
        // Cast-iron base & pedestal column
        for a in 0..12 {
            let ang = (a as f32 / 12.0) * TAU;
            self.push_upright(
                [cx + 0.22 * ang.cos(), 0.025, cz + 0.22 * ang.sin()],
                [0.07, 0.025, 0.07],
                0.95,
                [0.05, 0.05, 0.06],
            );
        }
        self.add_beam([cx, 0.03, cz], [cx, 0.72, cz], 0.048, 10, 0.96, [0.06, 0.06, 0.07]);

        // Round marble/terracotta tabletop (r = 0.44m at y = 0.74m)
        for ring in 0..=4 {
            let r = (ring as f32 / 4.0) * 0.42;
            let count = (6 + ring * 8).max(1);
            for i in 0..count {
                let ang = (i as f32 / count as f32) * TAU;
                let px = cx + r * ang.cos();
                let pz = cz + r * ang.sin();
                // Warm candle glow across the tabletop
                let glow = (-r * r * 7.5).exp() * 0.35;
                let col = [
                    top_rgb[0] + glow * 1.1,
                    top_rgb[1] + glow * 0.7,
                    top_rgb[2] + glow * 0.3,
                ];
                self.push_upright([px, 0.74, pz], [0.095, 0.022, 0.095], 0.96, col);
            }
        }
        // Brass rim around tabletop
        for i in 0..28 {
            let ang = (i as f32 / 28.0) * TAU;
            self.push_upright(
                [cx + 0.44 * ang.cos(), 0.738, cz + 0.44 * ang.sin()],
                [0.042, 0.024, 0.042],
                0.95,
                [0.52, 0.36, 0.16],
            );
        }

        // Centerpiece glass hurricane candle
        self.add_beam([cx, 0.755, cz], [cx, 0.84, cz], 0.032, 3, 0.92, [0.82, 0.76, 0.66]);
        self.add_glow_bulb(
            [cx, 0.875, cz],
            0.026,
            0.26,
            [2.8, 1.85, 0.82],
            [1.35, 0.78, 0.30],
        );

        // Two crystal wine glasses with ruby wine
        for &gx in &[cx - 0.19, cx + 0.19] {
            let gz = cz + 0.04;
            self.add_beam([gx, 0.755, gz], [gx, 0.835, gz], 0.010, 3, 0.75, [0.75, 0.82, 0.90]);
            self.push_upright([gx, 0.855, gz], [0.030, 0.032, 0.030], 0.86, [0.42, 0.04, 0.09]);
            self.push_upright([gx, 0.872, gz], [0.032, 0.024, 0.032], 0.38, [0.85, 0.90, 0.98]);
        }

        // Two angled bistro chairs flanking the table
        for &side in &[-1.0f32, 1.0f32] {
            let ch_x = cx + side * 0.72;
            let ch_z = cz - 0.10;
            // Seat cushion
            for ix in -1..=1 {
                for iz in -1..=1 {
                    self.push_upright(
                        [ch_x + ix as f32 * 0.08, 0.45, ch_z + iz as f32 * 0.08],
                        [0.09, 0.025, 0.09],
                        0.95,
                        chair_rgb,
                    );
                }
            }
            // Four tapered chair legs
            for &(lx, lz) in &[(-0.14, -0.14), (0.14, -0.14), (-0.14, 0.14), (0.14, 0.14)] {
                self.add_beam(
                    [ch_x + lx, 0.01, ch_z + lz],
                    [ch_x + lx * 0.85, 0.44, ch_z + lz * 0.85],
                    0.018,
                    5,
                    0.94,
                    [0.07, 0.06, 0.07],
                );
            }
            // Curved backrest facing inward toward table
            let back_x = ch_x + side * 0.15;
            self.add_beam(
                [back_x, 0.45, ch_z - 0.14],
                [back_x + side * 0.03, 0.84, ch_z - 0.12],
                0.020,
                5,
                0.94,
                [0.08, 0.07, 0.08],
            );
            self.add_beam(
                [back_x, 0.45, ch_z + 0.14],
                [back_x + side * 0.03, 0.84, ch_z + 0.12],
                0.020,
                5,
                0.94,
                [0.08, 0.07, 0.08],
            );
            self.add_beam(
                [back_x + side * 0.03, 0.82, ch_z - 0.14],
                [back_x + side * 0.03, 0.82, ch_z + 0.14],
                0.032,
                5,
                0.95,
                chair_rgb,
            );
        }
    }

    /// Potted Mediterranean olive / ornamental tree with terracotta planter, trunk & soft foliage canopy.
    fn add_potted_tree(&mut self, cx: f32, cz: f32, height: f32, leaf_a: [f32; 3], leaf_b: [f32; 3]) {
        let pot_col = [0.42, 0.18, 0.10];
        // Terracotta pot rings
        for iy in 0..6 {
            let y = 0.04 + iy as f32 * 0.075;
            let r = 0.22 + (iy as f32 / 5.0) * 0.07;
            for a in 0..12 {
                let ang = (a as f32 / 12.0) * TAU;
                self.push_upright(
                    [cx + r * ang.cos(), y, cz + r * ang.sin()],
                    [0.08, 0.055, 0.08],
                    0.95,
                    pot_col,
                );
            }
        }
        // Dark soil cap
        self.push_upright([cx, 0.44, cz], [0.24, 0.03, 0.24], 0.95, [0.06, 0.04, 0.03]);

        // Gnarled trunk + 3 main branches
        let top_y = height;
        let crown_y = top_y - 0.35;
        self.add_beam([cx, 0.44, cz], [cx + 0.03, crown_y, cz - 0.02], 0.048, 9, 0.96, [0.16, 0.11, 0.08]);
        let branches = [
            [cx - 0.28, crown_y + 0.22, cz + 0.15],
            [cx + 0.30, crown_y + 0.26, cz - 0.14],
            [cx + 0.02, crown_y + 0.35, cz + 0.22],
        ];
        for &br in &branches {
            self.add_beam([cx, crown_y - 0.15, cz], br, 0.028, 5, 0.94, [0.16, 0.11, 0.08]);
        }

        // Billowy multi-toned Gaussian leaf clusters
        let lobes = [
            ([cx, crown_y + 0.32, cz], 0.46),
            ([cx - 0.30, crown_y + 0.18, cz + 0.14], 0.36),
            ([cx + 0.32, crown_y + 0.20, cz - 0.12], 0.38),
            ([cx + 0.05, crown_y + 0.22, cz - 0.26], 0.34),
            ([cx - 0.12, crown_y + 0.25, cz + 0.28], 0.34),
        ];
        for &(lc, rad) in &lobes {
            for _ in 0..38 {
                let theta = self.rand01() * TAU;
                let costh = self.rand_signed();
                let sinth = (1.0 - costh * costh).max(0.0).sqrt();
                let r = rad * (0.35 + 0.65 * self.rand01().sqrt());
                let px = lc[0] + r * sinth * theta.cos();
                let py = lc[1] + r * costh * 0.78;
                let pz = lc[2] + r * sinth * theta.sin();
                let t = (0.5 + 0.5 * costh).clamp(0.0, 1.0);
                let col = [
                    leaf_a[0] + (leaf_b[0] - leaf_a[0]) * t,
                    leaf_a[1] + (leaf_b[1] - leaf_a[1]) * t,
                    leaf_a[2] + (leaf_b[2] - leaf_a[2]) * t,
                ];
                let q = Quat::from_euler(
                    glam::EulerRot::YXZ,
                    self.rand01() * TAU,
                    self.rand_signed() * 0.7,
                    0.0,
                )
                .to_array();
                self.push(
                    [px, py, pz],
                    [0.11, 0.065, 0.09],
                    q,
                    0.76,
                    col,
                );
            }
        }
    }

    /// Distant atmospheric twilight city skyline with architectural towers and glowing bokeh windows.
    fn add_twilight_skyline(&mut self, horizon_glow: [f32; 3]) {
        // Soft warm horizon haze ribbon behind parapet
        for i in -14i32..=14 {
            let x = i as f32 * 1.9;
            let z = -19.5 - (i.abs() as f32) * 0.15;
            self.push_upright(
                [x, 0.8, z],
                [2.8, 1.8, 1.2],
                0.22,
                horizon_glow,
            );
        }

        // 26 layered city towers spanning the panorama
        for idx in 0..26 {
            let x = -22.5 + idx as f32 * 1.80 + self.rand_signed() * 0.35;
            let depth_layer = idx % 3;
            let z = -11.5 - depth_layer as f32 * 3.8 - self.rand01() * 1.8;
            let width = 0.65 + self.rand01() * 0.75;
            let top_y = 2.2 + self.rand01() * 5.8 + (if (8..=18).contains(&idx) { 1.6 } else { 0.0 });
            let base_y = -3.2;

            // Atmospheric perspective tint: farther towers blend into deep twilight indigo
            let haze = (depth_layer as f32) * 0.25;
            let body_rgb = [
                0.022 + 0.025 * haze,
                0.024 + 0.022 * haze,
                0.052 + 0.045 * haze,
            ];

            let v_steps = ((top_y - base_y) / 0.75).ceil() as usize;
            for vy in 0..=v_steps {
                let y = base_y + (vy as f32 / v_steps.max(1) as f32) * (top_y - base_y);
                self.push_upright(
                    [x, y, z],
                    [width, 0.62, 0.45],
                    0.90,
                    body_rgb,
                );
            }

            // Crown spire / rooftop beacon on taller towers
            if top_y > 5.8 {
                self.add_beam([x, top_y, z], [x, top_y + 1.1, z], 0.06, 3, 0.85, body_rgb);
                self.push_upright(
                    [x, top_y + 1.15, z + 0.1],
                    [0.09, 0.09, 0.09],
                    0.75,
                    [1.8, 0.35, 0.28],
                );
            }

            // Glowing apartment / office bokeh window lights across tower facade
            let win_rows = ((top_y - 0.2) / 0.42).floor().max(2.0) as i32;
            let win_cols = (width / 0.26).floor().max(2.0) as i32;
            for r in 0..win_rows {
                let wy = -0.2 + r as f32 * 0.42;
                for c in 0..win_cols {
                    if self.rand01() < 0.46 {
                        continue;
                    }
                    let wx = x - width * 0.62 + (c as f32 / win_cols.max(1) as f32) * (width * 1.24);
                    let palette = self.rand01();
                    let win_rgb = if palette < 0.62 {
                        [1.85, 1.32, 0.62] // Warm tungsten gold
                    } else if palette < 0.84 {
                        [1.65, 0.92, 0.58] // Sunset peach/amber
                    } else {
                        [0.65, 1.15, 1.75] // Cool penthouse cyan
                    };
                    self.push_upright(
                        [wx, wy, z + 0.36],
                        [0.085, 0.065, 0.05],
                        0.72,
                        win_rgb,
                    );
                }
            }
        }
    }
}

fn build_sunset_rooftop_bistro(v: &mut VenueBuilder) {
    let light_pools = [
        ([0.0, -1.05], 1.45, [0.24, 0.14, 0.05]),
        ([-3.0, -2.65], 1.65, [0.22, 0.13, 0.05]),
        ([3.0, -2.45], 1.45, [0.16, 0.10, 0.04]),
        ([-2.2, 0.8], 1.80, [0.12, 0.08, 0.03]),
        ([2.2, 0.8], 1.80, [0.12, 0.08, 0.03]),
    ];
    v.add_lit_tiled_floor(
        4.8,
        -4.3,
        3.6,
        0.26,
        [0.20, 0.11, 0.08], // Warm terracotta stone
        [0.14, 0.11, 0.10], // Charcoal-slate stone
        [0.09, 0.08, 0.08], // Stone mortar
        &light_pools,
    );

    // Woven terracotta/cream promenade rug accent in conversation zone
    for ix in -7i32..=7 {
        for iz in -3i32..=5 {
            let x = ix as f32 * 0.22;
            let z = -0.15 + iz as f32 * 0.22;
            let border = ix.abs() == 7 || iz == -3 || iz == 5;
            let col = if border {
                [0.42, 0.22, 0.13]
            } else if (ix + iz) & 1 == 0 {
                [0.30, 0.18, 0.13]
            } else {
                [0.25, 0.16, 0.12]
            };
            v.push_upright([x, -0.005, z], [0.17, 0.012, 0.17], 0.85, col);
        }
    }

    // Scenic rooftop stone parapet & wrought-iron glass balustrade along back (z = -4.35) & sides (x = +-4.85)
    let stone_wall = [0.22, 0.17, 0.15];
    let iron = [0.05, 0.05, 0.06];
    for ix in -19..=19 {
        let x = ix as f32 * 0.25;
        v.push_upright([x, 0.16, -4.35], [0.18, 0.16, 0.12], 0.96, stone_wall);
        v.push_upright([x, 0.34, -4.35], [0.19, 0.04, 0.14], 0.96, [0.30, 0.24, 0.20]);
        // Frosted twilight glass balustrade panel
        if ix % 2 == 0 {
            v.push_upright([x, 0.66, -4.35], [0.26, 0.26, 0.02], 0.18, [0.45, 0.58, 0.78]);
        }
        // Wrought-iron vertical balusters
        if ix % 3 == 0 {
            v.add_beam([x, 0.36, -4.35], [x, 1.02, -4.35], 0.022, 4, 0.95, iron);
        }
    }
    v.add_beam([-4.85, 1.02, -4.35], [4.85, 1.02, -4.35], 0.032, 36, 0.96, iron);

    for &side_x in &[-4.85f32, 4.85f32] {
        for iz in -17..=12 {
            let z = iz as f32 * 0.25;
            v.push_upright([side_x, 0.16, z], [0.12, 0.16, 0.18], 0.95, stone_wall);
            if iz % 3 == 0 {
                v.add_beam([side_x, 0.34, z], [side_x, 1.02, z], 0.022, 4, 0.94, iron);
            }
        }
        v.add_beam([side_x, 1.02, -4.35], [side_x, 1.02, 3.0], 0.030, 26, 0.95, iron);
    }

    // Timber rooftop pergola columns + overhead crossbeams + catenary warm fairy string lights
    let cedar = [0.24, 0.13, 0.08];
    let pergola_posts = [
        [-4.35, -3.95],
        [4.35, -3.95],
        [-4.35, 2.25],
        [4.35, 2.25],
    ];
    for &[px, pz] in &pergola_posts {
        v.add_beam([px, 0.0, pz], [px, 3.08, pz], 0.075, 16, 0.96, cedar);
    }
    // Side header beams
    v.add_beam([-4.55, 3.05, -4.15], [-4.55, 3.05, 2.45], 0.065, 24, 0.96, cedar);
    v.add_beam([4.55, 3.05, -4.15], [4.55, 3.05, 2.45], 0.065, 24, 0.96, cedar);
    // Overhead cross-rafters
    let rafter_zs = [-3.95f32, -2.85, -1.75, -0.65, 0.45, 1.55];
    for &rz in &rafter_zs {
        v.add_beam([-4.65, 3.12, rz], [4.65, 3.12, rz], 0.052, 32, 0.95, cedar);
    }

    // Catenary golden fairy string lights crisscrossing beneath the pergola
    let bulb_core = [2.7, 1.95, 0.95];
    let bulb_halo = [1.35, 0.82, 0.34];
    v.add_string_lights([-4.3, 3.02, -3.85], [4.3, 3.02, -3.85], 0.42, 16, bulb_core, bulb_halo);
    v.add_string_lights([-4.3, 3.02, -2.45], [4.3, 3.02, -2.45], 0.48, 16, bulb_core, bulb_halo);
    v.add_string_lights([-4.3, 3.02, -1.05], [4.3, 3.02, -1.05], 0.44, 14, bulb_core, bulb_halo);
    v.add_string_lights([-4.3, 3.02, 0.55], [4.3, 3.02, 0.55], 0.38, 14, bulb_core, bulb_halo);
    v.add_string_lights([-4.3, 3.02, -3.85], [0.0, 3.05, 1.45], 0.35, 12, bulb_core, bulb_halo);
    v.add_string_lights([4.3, 3.02, -3.85], [0.0, 3.05, 1.45], 0.35, 12, bulb_core, bulb_halo);

    // Intimate central bistro table + chairs (at z = -1.12 so avatars at z ~ -0.1..0.3 frame cleanly beside/in front)
    v.add_bistro_table_set(0.0, -1.12, [0.68, 0.58, 0.50], [0.46, 0.20, 0.14]);

    // Cozy corner espresso & aperitivo bar on left (-3.0, -2.75)
    let walnut = [0.18, 0.09, 0.05];
    for ix in 0..=8 {
        let bx = -3.75 + ix as f32 * 0.19;
        for iy in 0..=4 {
            let by = 0.10 + iy as f32 * 0.20;
            v.push_upright([bx, by, -2.55], [0.13, 0.12, 0.10], 0.96, walnut);
        }
        // Marble bar counter top
        v.push_upright([bx, 1.02, -2.55], [0.14, 0.03, 0.22], 0.96, [0.72, 0.66, 0.60]);
    }
    // Brass espresso machine + warm backlit bottle shelf
    v.push_upright([-3.15, 1.18, -2.60], [0.18, 0.14, 0.12], 0.96, [0.68, 0.48, 0.20]);
    v.add_glow_bulb([-2.65, 1.20, -2.55], 0.04, 0.28, [2.4, 1.6, 0.7], [1.2, 0.7, 0.3]);

    // Sleek charcoal lounge loveseat on right (+3.05, -2.85)
    for ix in 0..=7 {
        let sx = 2.45 + ix as f32 * 0.17;
        v.push_upright([sx, 0.26, -2.85], [0.10, 0.12, 0.18], 0.95, [0.12, 0.11, 0.14]);
        v.push_upright([sx, 0.52, -3.02], [0.10, 0.16, 0.07], 0.95, [0.16, 0.14, 0.18]);
    }
    // Warm standing brass lantern beside lounge
    v.add_beam([3.90, 0.0, -2.85], [3.90, 1.85, -2.85], 0.025, 9, 0.95, [0.55, 0.40, 0.18]);
    v.add_glow_bulb([3.90, 1.92, -2.85], 0.055, 0.26, [2.5, 1.75, 0.80], [1.25, 0.75, 0.32]);

    // Potted Mediterranean olive trees framing the terrace (clear of foreground camera lens!)
    v.add_potted_tree(-4.05, -3.55, 2.35, [0.14, 0.22, 0.12], [0.34, 0.44, 0.24]);
    v.add_potted_tree(4.05, -3.55, 2.45, [0.14, 0.22, 0.12], [0.34, 0.44, 0.24]);
    v.add_potted_tree(-4.25, -1.95, 2.25, [0.13, 0.20, 0.12], [0.30, 0.40, 0.22]);
    v.add_potted_tree(4.25, -1.95, 2.25, [0.13, 0.20, 0.12], [0.30, 0.40, 0.22]);

    // Distant twilight city skyline & bokeh lights
    v.add_twilight_skyline([0.75, 0.36, 0.22]);
}

fn build_conservatory_venue(v: &mut VenueBuilder) {
    let pools = [
        ([0.0, -1.25], 2.1, [0.06, 0.32, 0.28]),
        ([-2.6, -2.2], 1.7, [0.18, 0.08, 0.28]),
        ([2.6, -2.2], 1.7, [0.08, 0.26, 0.20]),
    ];
    v.add_lit_tiled_floor(
        4.8,
        -4.4,
        3.6,
        0.26,
        [0.07, 0.11, 0.09],
        [0.09, 0.14, 0.12],
        [0.05, 0.09, 0.07],
        &pools,
    );

    // Shimmering bioluminescent lily pond behind center
    for r_step in 0..=6 {
        let r = (r_step as f32 / 6.0) * 1.45;
        let cnt = (8 + r_step * 8).max(1);
        for i in 0..cnt {
            let ang = (i as f32 / cnt as f32) * TAU;
            let px = r * 1.25 * ang.cos();
            let pz = -1.85 + r * 0.85 * ang.sin();
            let glow = 1.0 - (r / 1.5).clamp(0.0, 1.0);
            v.push_upright(
                [px, 0.01, pz],
                [0.18, 0.015, 0.15],
                0.88,
                [0.04 + 0.12 * glow, 0.35 + 0.55 * glow, 0.42 + 0.55 * glow],
            );
        }
    }

    // Victorian glasshouse arched ribs
    let iron = [0.08, 0.12, 0.12];
    for &rz in &[-3.8f32, -2.3, -0.8, 0.7, 2.2] {
        let mut prev = [-4.6, 0.0, rz];
        for s in 1..=16 {
            let t = s as f32 / 16.0;
            let ang = t * std::f32::consts::PI;
            let next = [-4.6 * ang.cos(), 3.65 * ang.sin(), rz];
            v.add_beam(prev, next, 0.045, 3, 0.92, iron);
            prev = next;
        }
    }

    // Lush bioluminescent trees & glowing orchids
    v.add_potted_tree(-3.6, -2.8, 2.6, [0.05, 0.28, 0.22], [0.18, 0.72, 0.58]);
    v.add_potted_tree(3.6, -2.8, 2.6, [0.14, 0.18, 0.36], [0.55, 0.32, 0.85]);
    v.add_potted_tree(-3.9, 1.1, 2.3, [0.06, 0.25, 0.18], [0.16, 0.62, 0.48]);
    v.add_potted_tree(3.9, 1.1, 2.3, [0.06, 0.25, 0.18], [0.22, 0.65, 0.55]);

    let orchid_spots = [
        ([-1.9, 0.65, -1.6], [0.3, 2.3, 1.8], [0.15, 1.1, 0.85]),
        ([1.9, 0.72, -1.6], [1.9, 0.5, 2.4], [0.9, 0.25, 1.2]),
        ([-2.8, 0.85, -0.4], [0.4, 1.9, 2.4], [0.2, 0.9, 1.2]),
        ([2.8, 0.80, -0.4], [2.2, 0.6, 1.6], [1.1, 0.3, 0.8]),
    ];
    for &(pos, core, halo) in &orchid_spots {
        v.add_beam([pos[0], 0.0, pos[2]], pos, 0.028, 5, 0.92, [0.06, 0.24, 0.14]);
        v.add_glow_bulb(pos, 0.09, 0.45, core, halo);
    }

    // Floating firefly spores throughout the conservatory
    for _ in 0..140 {
        let fx = v.rand_signed() * 4.4;
        let fy = 0.45 + v.rand01() * 2.8;
        let fz = -4.0 + v.rand01() * 6.5;
        let cyan = v.rand01() < 0.65;
        let col = if cyan { [0.35, 2.2, 1.75] } else { [1.9, 0.65, 2.3] };
        v.push_upright([fx, fy, fz], [0.035, 0.035, 0.035], 0.65, col);
        v.push_upright([fx, fy, fz], [0.14, 0.14, 0.14], 0.10, col);
    }
}

fn build_jazz_lounge_venue(v: &mut VenueBuilder) {
    let pools = [
        ([0.0, -1.10], 1.6, [0.28, 0.14, 0.05]),
        ([-2.8, -2.5], 1.8, [0.24, 0.11, 0.04]),
        ([2.8, -2.5], 1.8, [0.22, 0.10, 0.05]),
    ];
    v.add_lit_tiled_floor(
        4.8,
        -4.2,
        3.5,
        0.26,
        [0.14, 0.07, 0.04], // Dark walnut parquet
        [0.11, 0.055, 0.035],
        [0.08, 0.04, 0.03],
        &pools,
    );

    // Plush crimson-burgundy velvet circular rug
    for r_step in 0..=6 {
        let r = (r_step as f32 / 6.0) * 1.65;
        let cnt = (6 + r_step * 9).max(1);
        for i in 0..cnt {
            let ang = (i as f32 / cnt as f32) * TAU;
            v.push_upright(
                [r * ang.cos(), -0.004, -0.35 + r * ang.sin()],
                [0.16, 0.012, 0.16],
                0.88,
                if r_step == 6 { [0.45, 0.28, 0.12] } else { [0.26, 0.05, 0.08] },
            );
        }
    }

    // Back acoustic wood-slat & backlit vinyl record shelving wall (z = -3.95)
    for ix in -16i32..=16 {
        let x = ix as f32 * 0.28;
        for iy in 0..=10 {
            let y = 0.16 + iy as f32 * 0.28;
            v.push_upright([x, y, -3.95], [0.16, 0.16, 0.10], 0.96, [0.12, 0.06, 0.05]);
        }
        // Colorful vinyl spines + warm shelf strip lights on central shelves
        if ix.abs() <= 10 {
            for shelf_y in [0.75f32, 1.35, 1.95, 2.55] {
                let sleeve = [
                    0.25 + 0.55 * v.rand01(),
                    0.15 + 0.45 * v.rand01(),
                    0.18 + 0.55 * v.rand01(),
                ];
                v.push_upright([x, shelf_y, -3.80], [0.11, 0.14, 0.06], 0.94, sleeve);
                if ix % 3 == 0 {
                    v.push_upright([x, shelf_y + 0.18, -3.78], [0.22, 0.04, 0.08], 0.35, [1.8, 1.05, 0.42]);
                }
            }
        }
    }

    // Intimate cocktail table & crimson velvet chairs + vintage turntable booth + brass lamps
    v.add_bistro_table_set(0.0, -1.10, [0.22, 0.11, 0.07], [0.36, 0.07, 0.12]);

    for &lx in &[-3.4f32, 3.4f32] {
        v.add_beam([lx, 0.0, -2.6], [lx, 1.95, -2.6], 0.026, 10, 0.95, [0.62, 0.44, 0.18]);
        v.add_glow_bulb([lx, 2.02, -2.6], 0.09, 0.48, [2.6, 1.65, 0.72], [1.3, 0.72, 0.28]);
    }
    v.add_string_lights([-4.2, 2.95, -3.4], [4.2, 2.95, -3.4], 0.35, 14, [2.4, 1.6, 0.75], [1.2, 0.7, 0.28]);
}

fn build_pier_observatory_venue(v: &mut VenueBuilder) {
    // Shimmering dark moonlit ocean surrounding the wooden pier
    for iz in -22..=6 {
        let z = iz as f32 * 0.75;
        for ix in -18..=18 {
            let x = ix as f32 * 0.75;
            if x.abs() < 3.4 && z > -4.6 && z < 3.6 {
                continue;
            }
            let glint = ((x * 1.7 + z * 0.9).sin() * (z * 1.3).cos()).max(0.0);
            let water_rgb = [
                0.018 + glint * 0.18,
                0.032 + glint * 0.24,
                0.075 + glint * 0.38,
            ];
            v.push_upright([x, -0.32, z], [0.52, 0.02, 0.52], 0.88, water_rgb);
        }
    }

    // Weathered coastal cedar boardwalk pier planks
    let pools = [
        ([0.0, -1.15], 1.6, [0.16, 0.14, 0.10]),
        ([-3.0, -2.5], 1.5, [0.20, 0.14, 0.06]),
        ([3.0, -2.5], 1.5, [0.20, 0.14, 0.06]),
    ];
    v.add_lit_tiled_floor(
        3.4,
        -4.5,
        3.5,
        0.24,
        [0.16, 0.12, 0.09],
        [0.13, 0.10, 0.08],
        [0.07, 0.06, 0.05],
        &pools,
    );

    // Timber pier bollards, rope railings, and warm dock lanterns
    let posts = [
        [-3.35, -4.35],
        [-1.65, -4.35],
        [0.0, -4.35],
        [1.65, -4.35],
        [3.35, -4.35],
        [-3.35, -1.8],
        [3.35, -1.8],
        [-3.35, 1.0],
        [3.35, 1.0],
    ];
    for &[px, pz] in &posts {
        v.add_beam([px, -0.3, pz], [px, 1.05, pz], 0.065, 8, 0.96, [0.18, 0.13, 0.09]);
        v.add_glow_bulb([px, 1.14, pz], 0.045, 0.30, [2.5, 1.85, 0.90], [1.2, 0.78, 0.35]);
    }
    v.add_string_lights([-3.35, 0.95, -4.35], [3.35, 0.95, -4.35], 0.18, 16, [2.2, 1.7, 0.85], [1.0, 0.7, 0.3]);

    // Brass Observatory Dome arch & stargazing telescope on pier end
    let brass = [0.48, 0.36, 0.18];
    for &ang_y in &[0.0f32, 0.9, -0.9] {
        let mut prev = [-3.2 * ang_y.cos(), 0.0, -4.2 + 1.2 * ang_y.sin()];
        for s in 1..=14 {
            let t = s as f32 / 14.0;
            let a = t * std::f32::consts::PI;
            let next = [-3.2 * a.cos() * ang_y.cos(), 3.4 * a.sin(), -4.2 + 1.2 * a.cos() * ang_y.sin()];
            v.add_beam(prev, next, 0.042, 3, 0.92, brass);
            prev = next;
        }
    }
    // Brass refractor telescope on tripod at [0.0, 0.0, -1.35]
    v.add_beam([-0.22, 0.0, -1.20], [0.0, 1.08, -1.35], 0.022, 6, 0.95, [0.18, 0.12, 0.08]);
    v.add_beam([0.22, 0.0, -1.20], [0.0, 1.08, -1.35], 0.022, 6, 0.95, [0.18, 0.12, 0.08]);
    v.add_beam([0.0, 0.0, -1.60], [0.0, 1.08, -1.35], 0.022, 6, 0.95, [0.18, 0.12, 0.08]);
    v.add_beam([0.0, 0.96, -1.05], [0.0, 1.48, -1.78], 0.055, 8, 0.96, brass);

    // Sweeping celestial nebula & star clusters across night horizon
    for i in 0..180 {
        let t = i as f32 / 180.0;
        let sx = -18.0 + t * 36.0 + v.rand_signed() * 1.4;
        let sy = 1.8 + (t * 4.5).sin() * 2.2 + v.rand01() * 3.5;
        let sz = -16.0 - v.rand01() * 8.0;
        v.push_upright([sx, sy, sz], [0.55, 0.35, 0.35], 0.10, [0.35, 0.50, 1.15]);
        if i % 2 == 0 {
            v.push_upright([sx, sy, sz + 0.4], [0.06, 0.06, 0.06], 0.80, [1.8, 1.9, 2.4]);
        }
    }
}

fn build_neon_ramen_venue(v: &mut VenueBuilder) {
    // Rain-slicked dark cobblestone alley with neon magenta, cyan & amber reflections
    let pools = [
        ([-1.8, -1.8], 2.2, [0.38, 0.06, 0.24]), // Neon magenta puddle sheen
        ([2.0, -1.6], 2.2, [0.05, 0.28, 0.38]),  // Neon cyan puddle sheen
        ([0.0, -2.4], 1.9, [0.35, 0.16, 0.05]),  // Warm ramen stall amber glow
    ];
    v.add_lit_tiled_floor(
        4.2,
        -4.5,
        3.5,
        0.24,
        [0.06, 0.06, 0.09],
        [0.08, 0.08, 0.11],
        [0.04, 0.04, 0.06],
        &pools,
    );

    // Alley shopfront walls on left & right + timber ramen yatai counter at back
    for &side in &[-1.0f32, 1.0f32] {
        let wx = side * 4.15;
        for iz in -16..=10 {
            let z = iz as f32 * 0.28;
            for iy in 0..=12 {
                let y = 0.18 + iy as f32 * 0.28;
                v.push_upright([wx, y, z], [0.12, 0.16, 0.18], 0.95, [0.08, 0.07, 0.10]);
            }
        }
    }

    // Warm hinoki timber ramen yatai stall at z = -2.85 with posts, menu slats & counter stools
    let wood = [0.36, 0.18, 0.08];
    let dark_post = [0.12, 0.06, 0.04];
    v.add_beam([-1.95, 0.0, -2.65], [-1.95, 2.35, -2.65], 0.055, 12, 0.96, dark_post);
    v.add_beam([1.95, 0.0, -2.65], [1.95, 2.35, -2.65], 0.055, 12, 0.96, dark_post);
    v.add_beam([-2.15, 2.36, -2.62], [2.15, 2.36, -2.62], 0.075, 22, 0.96, dark_post);
    for ix in -8i32..=8 {
        let rx = ix as f32 * 0.22;
        v.push_upright([rx, 0.50, -2.75], [0.12, 0.45, 0.10], 0.96, [0.22, 0.11, 0.05]);
        v.push_upright([rx, 1.02, -2.66], [0.13, 0.032, 0.20], 0.96, wood);
        // Indigo noren curtain panels hanging crisply under stall eave
        if ix % 3 != 0 {
            v.push_upright([rx, 1.98, -2.63], [0.095, 0.19, 0.025], 0.95, [0.06, 0.10, 0.30]);
            v.push_upright([rx, 1.98, -2.61], [0.035, 0.10, 0.02], 0.92, [0.85, 0.82, 0.76]);
        }
        // Wooden menu plaques inside back wall
        if ix % 2 == 0 && ix.abs() <= 6 {
            v.push_upright([rx, 1.48, -3.15], [0.065, 0.20, 0.025], 0.94, [0.55, 0.38, 0.18]);
        }
    }
    // Warm interior stall lamps + subtle steam wisps
    v.add_glow_bulb([-0.65, 1.68, -2.95], 0.055, 0.28, [2.6, 1.75, 0.78], [1.2, 0.70, 0.25]);
    v.add_glow_bulb([0.65, 1.68, -2.95], 0.055, 0.28, [2.6, 1.75, 0.78], [1.2, 0.70, 0.25]);
    for _ in 0..18 {
        let sx = v.rand_signed() * 0.65;
        let sy = 1.12 + v.rand01() * 0.55;
        let sz = -2.72 + v.rand_signed() * 0.12;
        v.push_upright([sx, sy, sz], [0.09, 0.11, 0.09], 0.07, [0.85, 0.88, 0.95]);
    }

    // Crisp glowing red chochin paper lanterns with black top/bottom caps strung across the alley
    let chochin_xs = [-2.5f32, -1.25, 0.0, 1.25, 2.5];
    v.add_beam([-3.8, 2.62, -1.85], [3.8, 2.62, -1.85], 0.018, 28, 0.85, [0.04, 0.04, 0.05]);
    for &cx in &chochin_xs {
        let pos = [cx, 2.42, -1.85];
        v.push_upright([cx, 2.54, -1.85], [0.065, 0.02, 0.065], 0.96, [0.04, 0.04, 0.05]);
        v.push_upright([cx, 2.30, -1.85], [0.065, 0.02, 0.065], 0.96, [0.04, 0.04, 0.05]);
        v.add_glow_bulb(pos, 0.095, 0.24, [2.6, 0.42, 0.14], [1.25, 0.22, 0.08]);
    }

    // Framed neon signboards flanking the alley walls
    v.push_upright([-3.82, 2.25, -2.1], [0.06, 0.88, 0.34], 0.96, [0.05, 0.04, 0.08]);
    v.push_upright([3.82, 2.25, -1.9], [0.06, 0.88, 0.34], 0.96, [0.04, 0.06, 0.09]);
    for iy in 0..=8 {
        let y = 1.55 + iy as f32 * 0.18;
        v.add_glow_bulb([-3.74, y, -2.1], 0.048, 0.18, [2.8, 0.22, 1.55], [1.2, 0.12, 0.68]);
        v.add_glow_bulb([3.74, y, -1.9], 0.048, 0.18, [0.22, 2.2, 2.8], [0.10, 0.95, 1.25]);
    }
    // Distant neon alley skyline silhouettes & windows behind stall
    v.add_twilight_skyline([0.48, 0.18, 0.42]);
    v.add_bistro_table_set(0.0, -1.10, [0.28, 0.15, 0.08], [0.42, 0.10, 0.12]);
}

fn build_sculpture_courtyard_venue(v: &mut VenueBuilder) {
    let pools = [
        ([0.0, -1.15], 1.8, [0.18, 0.16, 0.12]),
        ([-2.6, -2.2], 1.6, [0.16, 0.15, 0.12]),
        ([2.6, -2.2], 1.6, [0.16, 0.15, 0.12]),
    ];
    v.add_lit_tiled_floor(
        4.8,
        -4.4,
        3.6,
        0.26,
        [0.24, 0.22, 0.19], // Moonlit travertine
        [0.19, 0.18, 0.16],
        [0.12, 0.12, 0.11],
        &pools,
    );

    // Classical travertine colonnade along back courtyard
    let marble = [0.62, 0.58, 0.52];
    let col_xs = [-3.9f32, -1.95, 0.0, 1.95, 3.9];
    for &cx in &col_xs {
        v.add_beam([cx, 0.0, -4.0], [cx, 2.85, -4.0], 0.12, 14, 0.96, marble);
    }
    v.add_beam([-4.2, 2.90, -4.0], [4.2, 2.90, -4.0], 0.14, 28, 0.96, marble);

    // Abstract moonlit marble ribbon sculpture at [-2.4, 0.0, -2.2] & [+2.4, 0.0, -2.2]
    for &sx in &[-2.4f32, 2.4f32] {
        v.add_beam([sx, 0.0, -2.2], [sx, 0.85, -2.2], 0.22, 6, 0.96, [0.35, 0.33, 0.30]);
        for s in 0..24 {
            let t = s as f32 / 24.0;
            let a = t * TAU * 1.25;
            v.push_upright(
                [sx + 0.24 * a.cos(), 0.95 + t * 1.15, -2.2 + 0.24 * a.sin()],
                [0.10, 0.09, 0.10],
                0.95,
                [0.78, 0.75, 0.70],
            );
        }
        v.add_glow_bulb([sx, 0.90, -1.85], 0.04, 0.30, [2.2, 1.9, 1.4], [1.0, 0.85, 0.6]);
    }

    v.add_potted_tree(-4.1, -1.2, 2.5, [0.10, 0.19, 0.12], [0.24, 0.36, 0.22]);
    v.add_potted_tree(4.1, -1.2, 2.5, [0.10, 0.19, 0.12], [0.24, 0.36, 0.22]);
    v.add_string_lights([-3.9, 2.85, -3.9], [3.9, 2.85, -3.9], 0.35, 16, [2.4, 1.9, 1.1], [1.1, 0.8, 0.4]);
    v.add_bistro_table_set(0.0, -1.15, [0.66, 0.62, 0.56], [0.28, 0.32, 0.26]);
}

fn build_lantern_tea_house_venue(v: &mut VenueBuilder) {
    let pools = [
        ([0.0, -1.10], 1.8, [0.26, 0.14, 0.05]),
        ([-2.5, -2.4], 1.6, [0.22, 0.12, 0.04]),
        ([2.5, -2.4], 1.6, [0.22, 0.12, 0.04]),
    ];
    v.add_lit_tiled_floor(
        4.6,
        -4.2,
        3.5,
        0.25,
        [0.22, 0.14, 0.08], // Warm hinoki cypress deck
        [0.18, 0.11, 0.06],
        [0.10, 0.06, 0.04],
        &pools,
    );

    // Warm glowing shoji screen tea pavilion along back (z = -3.85)
    let dark_timber = [0.10, 0.05, 0.03];
    for ix in -14..=14 {
        let x = ix as f32 * 0.28;
        for iy in 0..=8 {
            let y = 0.22 + iy as f32 * 0.28;
            let shoji_glow = [0.85, 0.55, 0.24];
            v.push_upright([x, y, -3.85], [0.15, 0.15, 0.04], 0.90, shoji_glow);
        }
        if ix % 4 == 0 {
            v.add_beam([x, 0.0, -3.80], [x, 2.65, -3.80], 0.045, 10, 0.96, dark_timber);
        }
    }
    v.add_beam([-4.3, 2.72, -3.95], [4.3, 2.72, -3.95], 0.10, 28, 0.96, dark_timber);

    // Floating warm paper lanterns & maple foliage trees
    let lanterns = [
        [-2.8, 2.35, -2.4],
        [-1.0, 2.50, -2.6],
        [1.0, 2.50, -2.6],
        [2.8, 2.35, -2.4],
        [-2.2, 2.25, -0.4],
        [2.2, 2.25, -0.4],
    ];
    for &lp in &lanterns {
        v.add_glow_bulb(lp, 0.13, 0.46, [2.6, 1.55, 0.62], [1.35, 0.72, 0.24]);
    }
    v.add_potted_tree(-3.8, -2.2, 2.45, [0.35, 0.08, 0.05], [0.75, 0.22, 0.08]); // Autumn momiji maple
    v.add_potted_tree(3.8, -2.2, 2.45, [0.35, 0.08, 0.05], [0.75, 0.22, 0.08]);
    v.add_bistro_table_set(0.0, -1.10, [0.24, 0.12, 0.06], [0.38, 0.12, 0.08]);
}

fn compute_aabb(splats: &[GaussianSplat]) -> ([f32; 3], [f32; 3]) {
    if splats.is_empty() {
        return ([-5.0, -0.5, -5.0], [5.0, 5.0, 5.0]);
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for s in splats {
        for c in 0..3 {
            let pad = s.scale[c].max(0.25);
            min[c] = min[c].min(s.position[c] - pad);
            max[c] = max[c].max(s.position[c] + pad);
        }
    }
    (min, max)
}

#[inline]
pub(crate) fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let quat = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    let norm = quat.length();
    if norm > 1e-6 && norm.is_finite() {
        (quat / norm).to_array()
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn sh_dim_for_degree(degree: u8) -> usize {
    match degree {
        0 => 0,
        1 => 3,
        2 => 8,
        _ => 15,
    }
}

fn decode_i24_le(b: &[u8]) -> i32 {
    let raw = (b[0] as u32) | ((b[1] as u32) << 8) | ((b[2] as u32) << 16);
    if raw & 0x0080_0000 != 0 {
        (raw | 0xff00_0000) as i32
    } else {
        raw as i32
    }
}

fn decode_smallest_three_quat(packed: u32) -> [f32; 4] {
    let largest = (packed >> 30) & 0x3;
    let mask = 0x3ffu32;
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    let mut comp = [0.0f32; 4];
    let mut sum_sq = 0.0f32;
    let mut shift = 0;
    for idx in 0..4 {
        if idx as u32 == largest {
            continue;
        }
        let mag = ((packed >> shift) & 0x1ff) as f32 / 511.0 * inv_sqrt2;
        let neg = ((packed >> (shift + 9)) & 0x1) != 0;
        let val = if neg { -mag } else { mag };
        comp[idx] = val;
        sum_sq += val * val;
        shift += 10;
    }
    comp[largest as usize] = (1.0 - sum_sq).max(0.0).sqrt();
    let _ = mask;
    normalize_quat(comp)
}

fn parse_dmas_fallback(raw: &[u8]) -> Result<GaussianCloud> {
    let version = u32::from_le_bytes(raw[4..8].try_into()?);
    if version != 1 {
        bail!("unsupported DMAS fallback version {version}");
    }
    let num_points = u32::from_le_bytes(raw[8..12].try_into()?) as usize;
    if num_points > SPLAT_MAX_GAUSSIANS {
        bail!("DMAS gaussian count {num_points} exceeds SPLAT_MAX_GAUSSIANS");
    }
    let sh_degree = raw[12].min(3);
    let stride = 14 * 4;
    let expected = 16 + num_points * stride;
    if raw.len() < expected {
        bail!("truncated DMAS fallback payload");
    }
    let mut splats = Vec::with_capacity(num_points);
    for i in 0..num_points {
        let base = 16 + i * stride;
        let mut f = [0.0f32; 14];
        for (j, slot) in f.iter_mut().enumerate() {
            let off = base + j * 4;
            *slot = f32::from_le_bytes(raw[off..off + 4].try_into()?);
        }
        splats.push(GaussianSplat {
            position: [f[0], f[1], f[2]],
            scale: [f[3].max(1e-4), f[4].max(1e-4), f[5].max(1e-4)],
            rotation: normalize_quat([f[6], f[7], f[8], f[9]]),
            opacity: f[10].clamp(0.0, 1.0),
            sh_dc: [f[11], f[12], f[13]],
            sh_rest: [[0.0; 3]; 15],
        });
    }
    Ok(GaussianCloud::new(splats, sh_degree))
}

#[derive(Clone, Copy)]
enum PlyFormat {
    Ascii,
    BinaryLittleEndian,
    BinaryBigEndian,
}

#[derive(Clone, Copy)]
enum PlyPropType {
    F32,
    F64,
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
}

impl PlyPropType {
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            "uchar" | "uint8" => Self::U8,
            "char" | "int8" => Self::I8,
            "ushort" | "uint16" => Self::U16,
            "short" | "int16" => Self::I16,
            "uint" | "uint32" => Self::U32,
            "int" | "int32" => Self::I32,
            other => bail!("unsupported PLY property type '{other}'"),
        })
    }

    fn byte_size(self) -> usize {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::F32 | Self::U32 | Self::I32 => 4,
            Self::F64 => 8,
        }
    }

    fn read_f32(self, slice: &[u8], little: bool) -> f32 {
        match self {
            Self::F32 => {
                let b: [u8; 4] = slice.try_into().unwrap();
                if little {
                    f32::from_le_bytes(b)
                } else {
                    f32::from_be_bytes(b)
                }
            }
            Self::F64 => {
                let b: [u8; 8] = slice.try_into().unwrap();
                (if little {
                    f64::from_le_bytes(b)
                } else {
                    f64::from_be_bytes(b)
                }) as f32
            }
            Self::U8 => slice[0] as f32 / 255.0,
            Self::I8 => (slice[0] as i8) as f32 / 127.0,
            Self::U16 => {
                let b: [u8; 2] = slice.try_into().unwrap();
                let v = if little {
                    u16::from_le_bytes(b)
                } else {
                    u16::from_be_bytes(b)
                };
                v as f32 / 65535.0
            }
            Self::I16 => {
                let b: [u8; 2] = slice.try_into().unwrap();
                let v = if little {
                    i16::from_le_bytes(b)
                } else {
                    i16::from_be_bytes(b)
                };
                v as f32 / 32767.0
            }
            Self::U32 => {
                let b: [u8; 4] = slice.try_into().unwrap();
                (if little {
                    u32::from_le_bytes(b)
                } else {
                    u32::from_be_bytes(b)
                }) as f32
            }
            Self::I32 => {
                let b: [u8; 4] = slice.try_into().unwrap();
                (if little {
                    i32::from_le_bytes(b)
                } else {
                    i32::from_be_bytes(b)
                }) as f32
            }
        }
    }
}

fn find_ply_header_end(bytes: &[u8]) -> Option<usize> {
    let marker = b"end_header";
    let search_len = bytes.len().min(65_536);
    for pos in 0..search_len.saturating_sub(marker.len()) {
        if &bytes[pos..pos + marker.len()] == marker {
            let after = pos + marker.len();
            if after < bytes.len() && bytes[after] == b'\n' {
                return Some(after + 1);
            }
            if after + 1 < bytes.len() && &bytes[after..after + 2] == b"\r\n" {
                return Some(after + 2);
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn build_splat_from_ply_values(
    values: &[f32],
    idx_x: usize,
    idx_y: usize,
    idx_z: usize,
    idx_dc: [Option<usize>; 3],
    idx_rgb: [Option<usize>; 3],
    idx_opacity: Option<usize>,
    idx_scale: [Option<usize>; 3],
    idx_rot: [Option<usize>; 4],
    rest_indices: &[(usize, usize)],
    max_rest_count: usize,
) -> Result<GaussianSplat> {
    let position = [values[idx_x], values[idx_y], values[idx_z]];
    if !position.iter().all(|v| v.is_finite()) {
        bail!("non-finite position in PLY vertex");
    }

    let sh_dc = match (idx_dc[0], idx_dc[1], idx_dc[2]) {
        (Some(a), Some(b), Some(c)) => [values[a], values[b], values[c]],
        _ => match (idx_rgb[0], idx_rgb[1], idx_rgb[2]) {
            (Some(r), Some(g), Some(b)) => [
                (values[r] - 0.5) / SH_C0,
                (values[g] - 0.5) / SH_C0,
                (values[b] - 0.5) / SH_C0,
            ],
            _ => [0.0; 3],
        },
    };

    let opacity = match idx_opacity {
        Some(idx) => {
            let logit = values[idx];
            1.0 / (1.0 + (-logit).exp())
        }
        None => 1.0,
    };

    let scale = match (idx_scale[0], idx_scale[1], idx_scale[2]) {
        (Some(a), Some(b), Some(c)) => [
            values[a].clamp(-12.0, 6.0).exp(),
            values[b].clamp(-12.0, 6.0).exp(),
            values[c].clamp(-12.0, 6.0).exp(),
        ],
        _ => [0.03, 0.03, 0.03],
    };

    let rotation = match (idx_rot[0], idx_rot[1], idx_rot[2], idx_rot[3]) {
        (Some(w), Some(x), Some(y), Some(z)) => {
            normalize_quat([values[x], values[y], values[z], values[w]])
        }
        _ => [0.0, 0.0, 0.0, 1.0],
    };

    let mut sh_rest = [[0.0f32; 3]; 15];
    let per_channel = (max_rest_count / 3).min(15);
    if per_channel > 0 {
        for &(k, val_idx) in rest_indices {
            let ch = k / per_channel;
            let coeff = k % per_channel;
            if ch < 3 && coeff < 15 {
                sh_rest[coeff][ch] = values[val_idx];
            }
        }
    }

    Ok(GaussianSplat {
        position,
        scale,
        rotation,
        opacity: opacity.clamp(0.0, 1.0),
        sh_dc,
        sh_rest,
    })
}
