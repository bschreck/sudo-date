// Implements 6:2:1b, 6:2:1f

use anyhow::{Context, Result, bail};
use bytemuck::{Pod, Zeroable};
use dma_domain::{AVATAR_MAX_TRIANGLES, AVATAR_MAX_UPLOAD_BYTES, AVATAR_NORMALIZED_HEIGHT_M};
use glam::{Mat4, Quat, Vec3};
use std::f32::consts::{PI, TAU};

pub const MAX_JOINTS: usize = 64;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct MeshVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 3],
    pub joint_indices: [u32; 4],
    pub joint_weights: [f32; 4],
    pub morph_position: [f32; 3],
    /// `[tint_mix, roughness]`: `tint_mix` blends `color` with `color * instance_tint_rgb`.
    pub material: [f32; 2],
}

impl MeshVertex {
    pub const BUFFER_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 12,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 36,
                shader_location: 3,
                format: wgpu::VertexFormat::Uint32x4,
            },
            wgpu::VertexAttribute {
                offset: 52,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 68,
                shader_location: 5,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 80,
                shader_location: 6,
                format: wgpu::VertexFormat::Float32x2,
            },
        ],
    };
}

#[derive(Debug, Clone, PartialEq)]
pub struct JointDesc {
    pub name: String,
    pub parent: Option<usize>,
    pub rest_translation: [f32; 3],
    pub rest_rotation: [f32; 4], // [x, y, z, w]
    pub rest_scale: [f32; 3],
    pub inverse_bind_matrix: [f32; 16],
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SemanticJointMap {
    pub hips: Option<usize>,
    pub spine: Option<usize>,
    pub chest: Option<usize>,
    pub neck: Option<usize>,
    pub head: Option<usize>,
    pub left_upper_arm: Option<usize>,
    pub left_forearm: Option<usize>,
    pub right_upper_arm: Option<usize>,
    pub right_forearm: Option<usize>,
    pub left_leg: Option<usize>,
    pub right_leg: Option<usize>,
    pub jaw: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AvatarRigDescriptor {
    pub joints: Vec<JointDesc>,
    pub semantic: SemanticJointMap,
    /// Transform mapping GLB mesh space into 1.70m normalized avatar space.
    pub normalization_matrix: [f32; 16],
}

impl Default for AvatarRigDescriptor {
    fn default() -> Self {
        Self {
            joints: vec![JointDesc {
                name: "Root".to_string(),
                parent: None,
                rest_translation: [0.0; 3],
                rest_rotation: [0.0, 0.0, 0.0, 1.0],
                rest_scale: [1.0, 1.0, 1.0],
                inverse_bind_matrix: Mat4::IDENTITY.to_cols_array(),
            }],
            semantic: SemanticJointMap::default(),
            normalization_matrix: Mat4::IDENTITY.to_cols_array(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AvatarMeshData {
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
    pub rig: AvatarRigDescriptor,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
}

#[inline]
fn srgb_to_linear(c: [f32; 3]) -> [f32; 3] {
    let conv = |v: f32| -> f32 {
        let x = v.clamp(0.0, 1.0);
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    [conv(c[0]), conv(c[1]), conv(c[2])]
}

#[inline]
fn mul_rgb(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

impl AvatarMeshData {
    /// Parses a binary `.glb` asset, validates finite vertices & bounds, and normalizes height to 1.70m.
    pub fn from_glb_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > AVATAR_MAX_UPLOAD_BYTES {
            bail!("GLB payload exceeds AVATAR_MAX_UPLOAD_BYTES");
        }
        if bytes.is_empty() {
            bail!("GLB payload is empty");
        }

        let (document, buffers, _images) =
            gltf::import_slice(bytes).context("failed to import GLB bytes")?;

        let rig_raw = extract_rig(&document, &buffers)?;

        let mut vertices = Vec::new();
        let mut indices = Vec::new();

        let node_count = document.nodes().count();
        let mut world_transforms = vec![Mat4::IDENTITY; node_count];
        for scene in document.scenes() {
            for node in scene.nodes() {
                collect_node_transforms(&node, Mat4::IDENTITY, &mut world_transforms);
            }
        }

        for node in document.nodes() {
            let Some(mesh) = node.mesh() else {
                continue;
            };
            let is_skinned = node.skin().is_some();
            let node_xform = if is_skinned {
                Mat4::IDENTITY
            } else {
                world_transforms[node.index()]
            };
            let normal_mat = node_xform.inverse().transpose();

            for primitive in mesh.primitives() {
                if primitive.mode() != gltf::mesh::Mode::Triangles {
                    continue;
                }
                let reader = primitive.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
                let Some(positions) = reader.read_positions() else {
                    continue;
                };
                let pos_vec: Vec<[f32; 3]> = positions.collect();
                if pos_vec.is_empty() {
                    continue;
                }

                let normals_vec: Vec<[f32; 3]> = match reader.read_normals() {
                    Some(iter) => iter.collect(),
                    None => vec![[0.0, 1.0, 0.0]; pos_vec.len()],
                };

                let pbr = primitive.material().pbr_metallic_roughness();
                let base_color = pbr.base_color_factor();
                let roughness = pbr.roughness_factor().clamp(0.08, 0.95);
                let has_vertex_colors = reader.read_colors(0).is_some();
                let is_neutral_white = !has_vertex_colors
                    && (base_color[0] - 1.0).abs() < 0.03
                    && (base_color[1] - 1.0).abs() < 0.03
                    && (base_color[2] - 1.0).abs() < 0.03;
                let tint_mix = if is_neutral_white { 0.85 } else { 0.12 };

                let colors_vec: Vec<[f32; 3]> = match reader.read_colors(0) {
                    Some(iter) => iter
                        .into_rgb_f32()
                        .map(|c| [c[0] * base_color[0], c[1] * base_color[1], c[2] * base_color[2]])
                        .collect(),
                    None => vec![[base_color[0], base_color[1], base_color[2]]; pos_vec.len()],
                };

                let joints_vec: Vec<[u32; 4]> = match reader.read_joints(0) {
                    Some(iter) => iter
                        .into_u16()
                        .map(|j| {
                            [
                                (j[0] as usize).min(MAX_JOINTS - 1) as u32,
                                (j[1] as usize).min(MAX_JOINTS - 1) as u32,
                                (j[2] as usize).min(MAX_JOINTS - 1) as u32,
                                (j[3] as usize).min(MAX_JOINTS - 1) as u32,
                            ]
                        })
                        .collect(),
                    None => vec![[0, 0, 0, 0]; pos_vec.len()],
                };

                let weights_vec: Vec<[f32; 4]> = match reader.read_weights(0) {
                    Some(iter) => iter
                        .into_f32()
                        .map(|w| {
                            let sum = w[0] + w[1] + w[2] + w[3];
                            if sum > 1e-6 {
                                [w[0] / sum, w[1] / sum, w[2] / sum, w[3] / sum]
                            } else {
                                [1.0, 0.0, 0.0, 0.0]
                            }
                        })
                        .collect(),
                    None => vec![[1.0, 0.0, 0.0, 0.0]; pos_vec.len()],
                };

                let morph_vec: Vec<[f32; 3]> = match reader.read_morph_targets().next() {
                    Some((Some(pos_deltas), _, _)) => pos_deltas.collect(),
                    _ => vec![[0.0, 0.0, 0.0]; pos_vec.len()],
                };

                let base_vertex = vertices.len() as u32;
                for i in 0..pos_vec.len() {
                    let p = pos_vec[i];
                    let n = *normals_vec.get(i).unwrap_or(&[0.0, 1.0, 0.0]);
                    let c = *colors_vec.get(i).unwrap_or(&[1.0, 1.0, 1.0]);
                    let j = *joints_vec.get(i).unwrap_or(&[0, 0, 0, 0]);
                    let w = *weights_vec.get(i).unwrap_or(&[1.0, 0.0, 0.0, 0.0]);
                    let m = *morph_vec.get(i).unwrap_or(&[0.0, 0.0, 0.0]);

                    if !p.iter().all(|v| v.is_finite())
                        || !n.iter().all(|v| v.is_finite())
                        || !c.iter().all(|v| v.is_finite())
                        || !w.iter().all(|v| v.is_finite())
                        || !m.iter().all(|v| v.is_finite())
                    {
                        bail!("GLB contains non-finite vertex attribute at vertex {i}");
                    }

                    let wp = node_xform.transform_point3(Vec3::from_array(p));
                    let wn = normal_mat
                        .transform_vector3(Vec3::from_array(n))
                        .normalize_or_zero();
                    let wm = node_xform.transform_vector3(Vec3::from_array(m));

                    vertices.push(MeshVertex {
                        position: wp.to_array(),
                        normal: if wn.length_squared() > 1e-6 {
                            wn.to_array()
                        } else {
                            [0.0, 1.0, 0.0]
                        },
                        color: c,
                        joint_indices: j,
                        joint_weights: w,
                        morph_position: wm.to_array(),
                        material: [tint_mix, roughness],
                    });
                }

                match reader.read_indices() {
                    Some(ind) => {
                        for idx in ind.into_u32() {
                            indices.push(base_vertex + idx);
                        }
                    }
                    None => {
                        for i in 0..pos_vec.len() as u32 {
                            indices.push(base_vertex + i);
                        }
                    }
                }
            }
        }

        if vertices.is_empty() || indices.len() < 3 {
            bail!("GLB contains no renderable triangle meshes");
        }
        let tri_count = indices.len() / 3;
        if tri_count > AVATAR_MAX_TRIANGLES {
            bail!("GLB triangle count {tri_count} exceeds AVATAR_MAX_TRIANGLES");
        }

        let (min, max) = compute_mesh_aabb(&vertices);
        let height = max[1] - min[1];
        if !height.is_finite() || height <= 1e-5 {
            bail!("GLB mesh has degenerate height {height}");
        }

        let scale = AVATAR_NORMALIZED_HEIGHT_M / height;
        let center_x = 0.5 * (min[0] + max[0]);
        let center_z = 0.5 * (min[2] + max[2]);
        let translation = Vec3::new(-center_x * scale, -min[1] * scale, -center_z * scale);
        let norm_mat = Mat4::from_translation(translation) * Mat4::from_scale(Vec3::splat(scale));

        for v in &mut vertices {
            let p = norm_mat.transform_point3(Vec3::from_array(v.position));
            v.position = p.to_array();
            v.morph_position = [
                v.morph_position[0] * scale,
                v.morph_position[1] * scale,
                v.morph_position[2] * scale,
            ];
        }

        let (aabb_min, aabb_max) = compute_mesh_aabb(&vertices);
        let mut rig = rig_raw;
        rig.normalization_matrix = norm_mat.to_cols_array();

        Ok(Self {
            vertices,
            indices,
            rig,
            aabb_min,
            aabb_max,
        })
    }

    /// Generates a sculpted, smooth stylized humanoid character (1.70m tall) with 12-bone rig,
    /// multi-tone skin/hair/eyes/tailored-outfit palette, and seamless lip-sync jaw morph blendshapes.
    #[must_use]
    pub fn procedural_humanoid(tint: [f32; 3]) -> Self {
        let joint_defs: [(&str, Option<usize>, [f32; 3]); 12] = [
            ("Hips", None, [0.0, 0.90, 0.0]),
            ("Spine", Some(0), [0.0, 0.15, 0.0]),
            ("Chest", Some(1), [0.0, 0.20, 0.0]),
            ("Neck", Some(2), [0.0, 0.17, 0.0]),
            ("Head", Some(3), [0.0, 0.14, 0.0]),
            ("LeftUpperArm", Some(2), [-0.19, 0.10, 0.0]),
            ("LeftForearm", Some(5), [-0.035, -0.24, 0.0]),
            ("RightUpperArm", Some(2), [0.19, 0.10, 0.0]),
            ("RightForearm", Some(7), [0.035, -0.24, 0.0]),
            ("LeftLeg", Some(0), [-0.095, -0.05, 0.0]),
            ("RightLeg", Some(0), [0.095, -0.05, 0.0]),
            ("Jaw", Some(4), [0.0, -0.065, 0.055]),
        ];

        let mut world_pos = [[0.0f32; 3]; 12];
        let mut joints = Vec::with_capacity(12);
        for (i, &(name, parent, local_t)) in joint_defs.iter().enumerate() {
            let wp = match parent {
                Some(p) => [
                    world_pos[p][0] + local_t[0],
                    world_pos[p][1] + local_t[1],
                    world_pos[p][2] + local_t[2],
                ],
                None => local_t,
            };
            world_pos[i] = wp;
            let ibm = Mat4::from_translation(-Vec3::from_array(wp)).to_cols_array();
            joints.push(JointDesc {
                name: name.to_string(),
                parent,
                rest_translation: local_t,
                rest_rotation: [0.0, 0.0, 0.0, 1.0],
                rest_scale: [1.0, 1.0, 1.0],
                inverse_bind_matrix: ibm,
            });
        }

        let rig = AvatarRigDescriptor {
            joints,
            semantic: SemanticJointMap {
                hips: Some(0),
                spine: Some(1),
                chest: Some(2),
                neck: Some(3),
                head: Some(4),
                left_upper_arm: Some(5),
                left_forearm: Some(6),
                right_upper_arm: Some(7),
                right_forearm: Some(8),
                left_leg: Some(9),
                right_leg: Some(10),
                jaw: Some(11),
            },
            normalization_matrix: Mat4::IDENTITY.to_cols_array(),
        };

        // Natural linear-space stylized character palette
        let skin = srgb_to_linear([0.86, 0.67, 0.55]);
        let skin_rosy = srgb_to_linear([0.87, 0.56, 0.49]);
        let lips = srgb_to_linear([0.68, 0.29, 0.31]);
        let mouth_inner = srgb_to_linear([0.24, 0.08, 0.10]);
        let hair = srgb_to_linear([0.17, 0.11, 0.08]);
        let hair_hi = srgb_to_linear([0.25, 0.16, 0.11]);
        let sclera = srgb_to_linear([0.96, 0.96, 0.95]);
        let iris = srgb_to_linear([0.32, 0.23, 0.16]);
        let pupil = srgb_to_linear([0.06, 0.05, 0.06]);
        let shirt_cream = srgb_to_linear([0.92, 0.89, 0.84]);
        let jacket_base = mul_rgb([0.92, 0.92, 0.95], tint);
        let jacket_trim = mul_rgb([0.74, 0.74, 0.80], tint);
        let trousers = srgb_to_linear([0.16, 0.18, 0.24]);
        let belt_leather = srgb_to_linear([0.16, 0.10, 0.08]);
        let belt_gold = srgb_to_linear([0.88, 0.70, 0.35]);
        let boot_leather = srgb_to_linear([0.20, 0.12, 0.09]);
        let boot_sole = srgb_to_linear([0.09, 0.09, 0.11]);

        let mut b = MeshBuilder::default();

        // 1. Sculpted Boots & Legs (Left = joint 9, Right = joint 10)
        for &(side, leg_j) in &[(-1.0f32, 9u32), (1.0f32, 10u32)] {
            let lx = side * 0.095;
            // Boot sole -> toe-box -> ankle collar
            let boot_rings = [
                LoftRing::new([lx, 0.000, 0.032], [0.050, 0.092], boot_sole, 0.02, 0.70, [leg_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                LoftRing::new([lx, 0.018, 0.034], [0.052, 0.095], boot_sole, 0.02, 0.65, [leg_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                LoftRing::new([lx, 0.024, 0.030], [0.051, 0.091], boot_leather, 0.06, 0.28, [leg_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                LoftRing::new([lx, 0.052, 0.018], [0.048, 0.072], boot_leather, 0.06, 0.28, [leg_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                LoftRing::new([lx, 0.092, 0.003], [0.046, 0.050], boot_leather, 0.06, 0.30, [leg_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                LoftRing::new([lx, 0.112, 0.000], [0.045, 0.048], boot_leather, 0.06, 0.32, [leg_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            ];
            b.add_vertical_loft(&boot_rings, 18, true, true);

            // Tailored trousers from ankle cuff -> sculpted calf -> knee -> thigh -> hip blend
            let leg_rings = [
                LoftRing::new([lx, 0.105, 0.000], [0.051, 0.053], trousers, 0.16, 0.64, [leg_j, 0, 0, 0], [0.98, 0.02, 0.0, 0.0]),
                LoftRing::new([lx, 0.180, -0.003], [0.054, 0.056], trousers, 0.16, 0.64, [leg_j, 0, 0, 0], [0.98, 0.02, 0.0, 0.0]),
                LoftRing::new([lx, 0.300, -0.008], [0.062, 0.066], trousers, 0.16, 0.64, [leg_j, 0, 0, 0], [0.96, 0.04, 0.0, 0.0]),
                LoftRing::new([lx, 0.460, 0.002], [0.058, 0.060], trousers, 0.16, 0.64, [leg_j, 0, 0, 0], [0.94, 0.06, 0.0, 0.0]),
                LoftRing::new([lx, 0.630, 0.001], [0.071, 0.075], trousers, 0.16, 0.64, [leg_j, 0, 0, 0], [0.88, 0.12, 0.0, 0.0]),
                LoftRing::new([lx * 0.96, 0.780, 0.000], [0.080, 0.085], trousers, 0.16, 0.64, [leg_j, 0, 0, 0], [0.76, 0.24, 0.0, 0.0]),
                LoftRing::new([lx * 0.88, 0.875, -0.002], [0.083, 0.088], trousers, 0.16, 0.64, [leg_j, 0, 0, 0], [0.55, 0.45, 0.0, 0.0]),
            ];
            b.add_vertical_loft(&leg_rings, 18, true, true);
        }

        // 2. Pelvis, Belt & Tailored Jacket Torso (y = 0.82..1.41)
        let torso_rings = [
            // Smooth rounded hip/pelvis saddle
            LoftRing::new([0.0, 0.825, -0.004], [0.145, 0.095], trousers, 0.16, 0.64, [0, 9, 10, 0], [0.76, 0.12, 0.12, 0.0]),
            LoftRing::new([0.0, 0.875, -0.003], [0.158, 0.104], trousers, 0.16, 0.64, [0, 1, 0, 0], [0.85, 0.15, 0.0, 0.0]),
            LoftRing::new([0.0, 0.908, -0.001], [0.154, 0.102], trousers, 0.16, 0.64, [0, 1, 0, 0], [0.75, 0.25, 0.0, 0.0]),
            // Leather belt band
            LoftRing::new([0.0, 0.912, 0.000], [0.157, 0.105], belt_leather, 0.04, 0.34, [0, 1, 0, 0], [0.70, 0.30, 0.0, 0.0]),
            LoftRing::new([0.0, 0.942, 0.000], [0.153, 0.103], belt_leather, 0.04, 0.34, [0, 1, 0, 0], [0.62, 0.38, 0.0, 0.0]),
            // Tailored jacket hem -> tapered waist -> contoured chest -> shoulder slope (matte tailored wool roughness 0.72)
            LoftRing::new([0.0, 0.946, 0.002], [0.159, 0.108], jacket_trim, 1.0, 0.68, [0, 1, 0, 0], [0.58, 0.42, 0.0, 0.0]),
            LoftRing::new([0.0, 1.025, 0.003], [0.142, 0.099], jacket_base, 1.0, 0.72, [1, 0, 2, 0], [0.65, 0.25, 0.10, 0.0]),
            LoftRing::new([0.0, 1.135, 0.006], [0.156, 0.108], jacket_base, 1.0, 0.72, [1, 2, 0, 0], [0.45, 0.55, 0.0, 0.0]),
            LoftRing::new([0.0, 1.245, 0.008], [0.172, 0.116], jacket_base, 1.0, 0.72, [2, 1, 0, 0], [0.80, 0.20, 0.0, 0.0]),
            LoftRing::new([0.0, 1.335, 0.004], [0.182, 0.112], jacket_base, 1.0, 0.72, [2, 1, 0, 0], [0.92, 0.08, 0.0, 0.0]),
            LoftRing::new([0.0, 1.385, 0.000], [0.132, 0.088], jacket_trim, 1.0, 0.68, [2, 3, 0, 0], [0.85, 0.15, 0.0, 0.0]),
            LoftRing::new([0.0, 1.408, 0.000], [0.068, 0.064], shirt_cream, 0.08, 0.48, [3, 2, 0, 0], [0.55, 0.45, 0.0, 0.0]),
        ];
        b.add_vertical_loft(&torso_rings, 24, true, true);

        // Brushed-gold belt buckle accent at front waist
        b.add_ellipsoid(
            [0.0, 0.927, 0.106],
            [0.024, 0.017, 0.008],
            8,
            12,
            belt_gold,
            [0.0, 0.22],
            [0, 1, 0, 0],
            [0.65, 0.35, 0.0, 0.0],
            |_| [0.0; 3],
        );

        // Clean tailored V-collar trim & shirt collar band (no protruding circle)
        for &side in &[-1.0f32, 1.0f32] {
            let collar_band = [
                CurveRing::new([0.0, 1.355, 0.088], [0.011, 0.008], shirt_cream, 0.06, 0.45, [2, 3, 0, 0], [0.85, 0.15, 0.0, 0.0]),
                CurveRing::new([side * 0.042, 1.388, 0.068], [0.013, 0.009], shirt_cream, 0.06, 0.45, [2, 3, 0, 0], [0.75, 0.25, 0.0, 0.0]),
                CurveRing::new([side * 0.058, 1.404, 0.015], [0.011, 0.008], shirt_cream, 0.06, 0.45, [3, 2, 0, 0], [0.60, 0.40, 0.0, 0.0]),
            ];
            b.add_curve_loft(&collar_band, 10, true, true);

            let lapel_pts = [
                CurveRing::new([0.0, 1.248, 0.112], [0.012, 0.007], jacket_trim, 1.0, 0.52, [2, 1, 0, 0], [0.85, 0.15, 0.0, 0.0]),
                CurveRing::new([side * 0.046, 1.320, 0.104], [0.016, 0.008], jacket_trim, 1.0, 0.52, [2, 1, 0, 0], [0.90, 0.10, 0.0, 0.0]),
                CurveRing::new([side * 0.072, 1.380, 0.072], [0.014, 0.008], jacket_trim, 1.0, 0.52, [2, 3, 0, 0], [0.88, 0.12, 0.0, 0.0]),
            ];
            b.add_curve_loft(&lapel_pts, 10, true, true);
        }

        // 3. Sleek Tailored Shoulders, Sleeves, Cuffs & Sculpted Hands (smooth sloped shoulder cap, zero sharp edge!)
        for &(side, up_j, fore_j) in &[(-1.0f32, 5u32, 6u32), (1.0f32, 7u32, 8u32)] {
            b.add_ellipsoid(
                [side * 0.168, 1.332, 0.002],
                [0.048, 0.034, 0.046],
                10,
                14,
                jacket_base,
                [1.0, 0.72],
                [2, up_j, 0, 0],
                [0.55, 0.45, 0.0, 0.0],
                |_| [0.0; 3],
            );
            let arm_rings = [
                CurveRing::new([side * 0.176, 1.332, 0.002], [0.043, 0.043], jacket_base, 1.0, 0.72, [up_j, 2, 0, 0], [0.72, 0.28, 0.0, 0.0]),
                CurveRing::new([side * 0.194, 1.235, 0.000], [0.043, 0.043], jacket_base, 1.0, 0.72, [up_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                CurveRing::new([side * 0.212, 1.115, -0.004], [0.041, 0.041], jacket_base, 1.0, 0.72, [up_j, fore_j, 0, 0], [0.55, 0.45, 0.0, 0.0]),
                CurveRing::new([side * 0.224, 1.015, 0.010], [0.038, 0.038], jacket_base, 1.0, 0.72, [fore_j, up_j, 0, 0], [0.88, 0.12, 0.0, 0.0]),
                CurveRing::new([side * 0.232, 0.935, 0.024], [0.034, 0.035], jacket_trim, 1.0, 0.68, [fore_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                CurveRing::new([side * 0.234, 0.916, 0.027], [0.031, 0.032], shirt_cream, 0.08, 0.55, [fore_j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            ];
            b.add_curve_loft(&arm_rings, 16, false, true);

            // Sculpted skin-toned hand + soft thumb
            b.add_ellipsoid(
                [side * 0.242, 0.875, 0.034],
                [0.024, 0.046, 0.032],
                10,
                14,
                skin,
                [0.0, 0.52],
                [fore_j, 0, 0, 0],
                [1.0, 0.0, 0.0, 0.0],
                |_| [0.0; 3],
            );
            b.add_ellipsoid(
                [side * 0.225, 0.885, 0.058],
                [0.012, 0.022, 0.013],
                8,
                10,
                skin,
                [0.0, 0.52],
                [fore_j, 0, 0, 0],
                [1.0, 0.0, 0.0, 0.0],
                |_| [0.0; 3],
            );
        }

        // 4. Sculpted Neck (y = 1.395..1.485)
        let neck_rings = [
            LoftRing::new([0.0, 1.395, 0.000], [0.054, 0.052], skin, 0.0, 0.52, [3, 2, 0, 0], [0.75, 0.25, 0.0, 0.0]),
            LoftRing::new([0.0, 1.440, 0.003], [0.046, 0.046], skin, 0.0, 0.52, [3, 4, 0, 0], [0.70, 0.30, 0.0, 0.0]),
            LoftRing::new([0.0, 1.485, 0.006], [0.048, 0.048], skin, 0.0, 0.52, [4, 3, 0, 0], [0.75, 0.25, 0.0, 0.0]),
        ];
        b.add_vertical_loft(&neck_rings, 18, true, true);

        // 5. Stylized Head with Tapered Jawline, Rosy Cheeks, and Smooth Jaw Morph Target (NO boxy mouth plate!)
        b.add_sculpted_head(
            [0.0, 1.564, 0.008],
            [0.098, 0.114, 0.104],
            24,
            32,
            skin,
            skin_rosy,
        );

        // Ears
        for &side in &[-1.0f32, 1.0f32] {
            b.add_ellipsoid(
                [side * 0.096, 1.556, -0.002],
                [0.014, 0.024, 0.016],
                8,
                12,
                skin_rosy,
                [0.0, 0.52],
                [4, 3, 0, 0],
                [0.95, 0.05, 0.0, 0.0],
                |_| [0.0; 3],
            );
        }

        // Cute sculpted nose
        b.add_ellipsoid(
            [0.0, 1.548, 0.109],
            [0.013, 0.018, 0.016],
            10,
            12,
            skin_rosy,
            [0.0, 0.48],
            [4, 0, 0, 0],
            [1.0, 0.0, 0.0, 0.0],
            |_| [0.0; 3],
        );

        // Expressive Eyes (sclera + iris + glossy pupil + upper lash + arched brow)
        for &side in &[-1.0f32, 1.0f32] {
            let ex = side * 0.037;
            // Sclera
            b.add_ellipsoid(
                [ex, 1.568, 0.094],
                [0.019, 0.015, 0.012],
                10,
                14,
                sclera,
                [0.0, 0.18],
                [4, 0, 0, 0],
                [1.0, 0.0, 0.0, 0.0],
                |_| [0.0; 3],
            );
            // Iris
            b.add_ellipsoid(
                [ex * 0.98, 1.568, 0.101],
                [0.0115, 0.0115, 0.008],
                10,
                14,
                iris,
                [0.22, 0.14],
                [4, 0, 0, 0],
                [1.0, 0.0, 0.0, 0.0],
                |_| [0.0; 3],
            );
            // Glossy pupil
            b.add_ellipsoid(
                [ex * 0.97, 1.568, 0.1045],
                [0.0065, 0.0065, 0.006],
                8,
                12,
                pupil,
                [0.0, 0.07],
                [4, 0, 0, 0],
                [1.0, 0.0, 0.0, 0.0],
                |_| [0.0; 3],
            );
            // Upper lash line
            let lash_pts = [
                CurveRing::new([side * 0.020, 1.577, 0.099], [0.0032, 0.0032], pupil, 0.0, 0.25, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                CurveRing::new([side * 0.037, 1.582, 0.102], [0.0040, 0.0038], pupil, 0.0, 0.25, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                CurveRing::new([side * 0.055, 1.576, 0.095], [0.0034, 0.0032], pupil, 0.0, 0.25, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            ];
            b.add_curve_loft(&lash_pts, 8, true, true);

            // Arched eyebrow
            let brow_pts = [
                CurveRing::new([side * 0.018, 1.594, 0.098], [0.0048, 0.0042], hair, 0.06, 0.35, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                CurveRing::new([side * 0.038, 1.600, 0.099], [0.0052, 0.0044], hair, 0.06, 0.35, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                CurveRing::new([side * 0.058, 1.593, 0.090], [0.0038, 0.0036], hair, 0.06, 0.35, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            ];
            b.add_curve_loft(&brow_pts, 8, true, true);
        }

        // Natural Upper & Lower Lips positioned cleanly on the front facial surface (z = 0.108..0.116)
        b.add_ellipsoid(
            [0.0, 1.522, 0.111],
            [0.016, 0.0065, 0.005],
            8,
            12,
            mouth_inner,
            [0.0, 0.70],
            [4, 11, 0, 0],
            [0.65, 0.35, 0.0, 0.0],
            |p| {
                if p[1] < 1.522 {
                    [0.0, -0.016, 0.003]
                } else {
                    [0.0; 3]
                }
            },
        );
        let upper_lip = [
            CurveRing::new([-0.020, 1.526, 0.108], [0.0032, 0.0032], lips, 0.0, 0.36, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            CurveRing::new([0.000, 1.525, 0.1155], [0.0044, 0.0042], lips, 0.0, 0.36, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            CurveRing::new([0.020, 1.526, 0.108], [0.0032, 0.0032], lips, 0.0, 0.36, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
        ];
        b.add_curve_loft(&upper_lip, 8, true, true);

        b.add_ellipsoid(
            [0.0, 1.519, 0.114],
            [0.017, 0.0048, 0.0055],
            8,
            12,
            lips,
            [0.0, 0.34],
            [11, 4, 0, 0],
            [0.75, 0.25, 0.0, 0.0],
            |_| [0.0, -0.022, -0.002],
        );

        // 6. Stylized Volumetric Hair (back/crown dome + side locks + swept bangs framing forehead)
        // Main crown & back hair volume (offset slightly -Z and +Y so face in +Z stays crisp and open)
        b.add_ellipsoid(
            [0.0, 1.592, -0.012],
            [0.108, 0.112, 0.110],
            18,
            24,
            hair,
            [0.10, 0.28],
            [4, 0, 0, 0],
            [1.0, 0.0, 0.0, 0.0],
            |_| [0.0; 3],
        );
        // Nape / back hair taper
        b.add_ellipsoid(
            [0.0, 1.530, -0.048],
            [0.094, 0.078, 0.072],
            12,
            18,
            hair,
            [0.10, 0.30],
            [4, 3, 0, 0],
            [0.85, 0.15, 0.0, 0.0],
            |_| [0.0; 3],
        );
        // Swept front crown wave + temple locks
        let bang_right = [
            CurveRing::new([-0.035, 1.658, 0.055], [0.034, 0.026], hair_hi, 0.12, 0.26, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            CurveRing::new([0.022, 1.646, 0.078], [0.038, 0.026], hair_hi, 0.12, 0.26, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            CurveRing::new([0.072, 1.618, 0.068], [0.028, 0.022], hair, 0.10, 0.28, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            CurveRing::new([0.096, 1.575, 0.032], [0.018, 0.018], hair, 0.10, 0.28, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
        ];
        b.add_curve_loft(&bang_right, 12, true, true);

        let bang_left = [
            CurveRing::new([-0.015, 1.654, 0.060], [0.030, 0.024], hair, 0.10, 0.28, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            CurveRing::new([-0.064, 1.628, 0.068], [0.028, 0.022], hair_hi, 0.12, 0.26, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            CurveRing::new([-0.096, 1.580, 0.032], [0.018, 0.018], hair, 0.10, 0.28, [4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
        ];
        b.add_curve_loft(&bang_left, 12, true, true);

        // Normalize exact vertical span to [0.0, AVATAR_NORMALIZED_HEIGHT_M] (1.70m)
        let (raw_min, raw_max) = compute_mesh_aabb(&b.vertices);
        let raw_h = (raw_max[1] - raw_min[1]).max(1e-5);
        let y_scale = AVATAR_NORMALIZED_HEIGHT_M / raw_h;
        for v in &mut b.vertices {
            v.position[1] = (v.position[1] - raw_min[1]) * y_scale;
        }

        let (aabb_min, aabb_max) = compute_mesh_aabb(&b.vertices);
        Self {
            vertices: b.vertices,
            indices: b.indices,
            rig,
            aabb_min,
            aabb_max,
        }
    }

    /// Generates a smooth lathe bistro/pedestal prop mesh (~0.98m tall) for interactive setting affordances.
    #[must_use]
    pub fn procedural_prop(tint: [f32; 3]) -> Self {
        let mut b = MeshBuilder::default();
        let j = [0, 0, 0, 0];
        let w = [1.0, 0.0, 0.0, 0.0];

        let base_col = mul_rgb([0.78, 0.76, 0.80], tint);
        let stem_col = mul_rgb([0.62, 0.60, 0.66], tint);
        let top_col = mul_rgb([0.96, 0.96, 0.96], tint);
        let orb_col = mul_rgb([1.0, 0.98, 0.94], tint);

        // Turned pedestal + sculpted tabletop (y = 0.00..0.77, wide r = 0.31 tabletop at y = 0.72)
        let lathe_rings = [
            LoftRing::new([0.0, 0.000, 0.0], [0.24, 0.24], base_col, 0.85, 0.42, j, w),
            LoftRing::new([0.0, 0.045, 0.0], [0.23, 0.23], base_col, 0.85, 0.40, j, w),
            LoftRing::new([0.0, 0.095, 0.0], [0.15, 0.15], base_col, 0.85, 0.40, j, w),
            LoftRing::new([0.0, 0.150, 0.0], [0.085, 0.085], stem_col, 0.85, 0.38, j, w),
            LoftRing::new([0.0, 0.380, 0.0], [0.062, 0.062], stem_col, 0.85, 0.36, j, w),
            LoftRing::new([0.0, 0.620, 0.0], [0.075, 0.075], stem_col, 0.85, 0.36, j, w),
            LoftRing::new([0.0, 0.675, 0.0], [0.16, 0.16], top_col, 1.0, 0.30, j, w),
            LoftRing::new([0.0, 0.700, 0.0], [0.31, 0.31], top_col, 1.0, 0.26, j, w),
            LoftRing::new([0.0, 0.755, 0.0], [0.315, 0.315], top_col, 1.0, 0.24, j, w),
            LoftRing::new([0.0, 0.770, 0.0], [0.29, 0.29], top_col, 1.0, 0.24, j, w),
        ];
        b.add_vertical_loft(&lathe_rings, 24, true, true);

        // Decorative brass/crystal collar + glowing centerpiece lantern orb (top y = 0.98)
        let collar_rings = [
            LoftRing::new([0.0, 0.770, 0.0], [0.075, 0.075], base_col, 0.90, 0.25, j, w),
            LoftRing::new([0.0, 0.805, 0.0], [0.055, 0.055], base_col, 0.90, 0.25, j, w),
        ];
        b.add_vertical_loft(&collar_rings, 18, false, true);

        b.add_ellipsoid(
            [0.0, 0.885, 0.0],
            [0.095, 0.095, 0.095],
            14,
            20,
            orb_col,
            [1.0, 0.16],
            j,
            w,
            |_| [0.0; 3],
        );

        let (aabb_min, aabb_max) = compute_mesh_aabb(&b.vertices);
        Self {
            vertices: b.vertices,
            indices: b.indices,
            rig: AvatarRigDescriptor::default(),
            aabb_min,
            aabb_max,
        }
    }
}

#[derive(Clone, Copy)]
struct LoftRing {
    center: [f32; 3],
    radii_xz: [f32; 2],
    color: [f32; 3],
    tint_mix: f32,
    roughness: f32,
    joints: [u32; 4],
    weights: [f32; 4],
}

impl LoftRing {
    #[allow(clippy::too_many_arguments)]
    const fn new(
        center: [f32; 3],
        radii_xz: [f32; 2],
        color: [f32; 3],
        tint_mix: f32,
        roughness: f32,
        joints: [u32; 4],
        weights: [f32; 4],
    ) -> Self {
        Self {
            center,
            radii_xz,
            color,
            tint_mix,
            roughness,
            joints,
            weights,
        }
    }
}

#[derive(Clone, Copy)]
struct CurveRing {
    center: [f32; 3],
    radii: [f32; 2],
    color: [f32; 3],
    tint_mix: f32,
    roughness: f32,
    joints: [u32; 4],
    weights: [f32; 4],
}

impl CurveRing {
    #[allow(clippy::too_many_arguments)]
    const fn new(
        center: [f32; 3],
        radii: [f32; 2],
        color: [f32; 3],
        tint_mix: f32,
        roughness: f32,
        joints: [u32; 4],
        weights: [f32; 4],
    ) -> Self {
        Self {
            center,
            radii,
            color,
            tint_mix,
            roughness,
            joints,
            weights,
        }
    }
}

#[derive(Default)]
struct MeshBuilder {
    vertices: Vec<MeshVertex>,
    indices: Vec<u32>,
}

impl MeshBuilder {
    /// Smooth multi-ring vertical loft (`y` ascending) with smooth analytical-slope normals and optional end caps.
    fn add_vertical_loft(
        &mut self,
        rings: &[LoftRing],
        sectors: usize,
        cap_bottom: bool,
        cap_top: bool,
    ) {
        if rings.len() < 2 || sectors < 3 {
            return;
        }
        let base = self.vertices.len() as u32;
        let stride = (sectors + 1) as u32;

        for (ri, ring) in rings.iter().enumerate() {
            let prev = &rings[ri.saturating_sub(1)];
            let next = &rings[(ri + 1).min(rings.len() - 1)];
            let dy = (next.center[1] - prev.center[1]).max(1e-4);
            let drx_dy = (next.radii_xz[0] - prev.radii_xz[0]) / dy;
            let drz_dy = (next.radii_xz[1] - prev.radii_xz[1]) / dy;

            for s in 0..=sectors {
                let theta = (s as f32 / sectors as f32) * TAU;
                let (sin_t, cos_t) = theta.sin_cos();
                let pos = [
                    ring.center[0] + ring.radii_xz[0] * cos_t,
                    ring.center[1],
                    ring.center[2] + ring.radii_xz[1] * sin_t,
                ];
                let nx = cos_t / ring.radii_xz[0].max(1e-3);
                let nz = sin_t / ring.radii_xz[1].max(1e-3);
                let slope = drx_dy * cos_t * cos_t + drz_dy * sin_t * sin_t;
                let n = Vec3::new(nx, -slope * (nx * nx + nz * nz).sqrt(), nz).normalize_or_zero();
                self.vertices.push(MeshVertex {
                    position: pos,
                    normal: if n.length_squared() > 1e-6 {
                        n.to_array()
                    } else {
                        [cos_t, 0.0, sin_t]
                    },
                    color: ring.color,
                    joint_indices: ring.joints,
                    joint_weights: ring.weights,
                    morph_position: [0.0; 3],
                    material: [ring.tint_mix, ring.roughness],
                });
            }
        }

        for r in 0..(rings.len() - 1) as u32 {
            for s in 0..sectors as u32 {
                let i0 = base + r * stride + s;
                let i1 = i0 + 1;
                let i2 = i0 + stride;
                let i3 = i2 + 1;
                // Outward CCW for y-ascending rings (`(i2-i0) x (i1-i0)` points radially outward)
                self.indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
            }
        }

        if cap_bottom {
            let r0 = &rings[0];
            let center_idx = self.vertices.len() as u32;
            self.vertices.push(MeshVertex {
                position: r0.center,
                normal: [0.0, -1.0, 0.0],
                color: r0.color,
                joint_indices: r0.joints,
                joint_weights: r0.weights,
                morph_position: [0.0; 3],
                material: [r0.tint_mix, r0.roughness],
            });
            for s in 0..sectors as u32 {
                let p0 = base + s;
                let p1 = base + s + 1;
                self.indices.extend_from_slice(&[center_idx, p0, p1]);
            }
        }

        if cap_top {
            let rl = &rings[rings.len() - 1];
            let top_ring_base = base + ((rings.len() - 1) as u32) * stride;
            let center_idx = self.vertices.len() as u32;
            self.vertices.push(MeshVertex {
                position: rl.center,
                normal: [0.0, 1.0, 0.0],
                color: rl.color,
                joint_indices: rl.joints,
                joint_weights: rl.weights,
                morph_position: [0.0; 3],
                material: [rl.tint_mix, rl.roughness],
            });
            for s in 0..sectors as u32 {
                let p0 = top_ring_base + s;
                let p1 = top_ring_base + s + 1;
                self.indices.extend_from_slice(&[center_idx, p1, p0]);
            }
        }
    }

    /// Smooth loft along an arbitrary 3D curve using parallel-transported right-handed cross-section frames.
    fn add_curve_loft(
        &mut self,
        rings: &[CurveRing],
        sectors: usize,
        cap_start: bool,
        cap_end: bool,
    ) {
        if rings.len() < 2 || sectors < 3 {
            return;
        }
        let base = self.vertices.len() as u32;
        let stride = (sectors + 1) as u32;

        // Build smooth tangents + parallel-transported orthonormal basis `(u_axis, v_axis)` where `u_axis x v_axis == tangent`
        let mut tangents = Vec::with_capacity(rings.len());
        for i in 0..rings.len() {
            let p_prev = Vec3::from_array(rings[i.saturating_sub(1)].center);
            let p_next = Vec3::from_array(rings[(i + 1).min(rings.len() - 1)].center);
            let t = (p_next - p_prev).normalize_or_zero();
            tangents.push(if t.length_squared() > 1e-6 { t } else { Vec3::Y });
        }

        let t0 = tangents[0];
        let ref_up = if t0.z.abs() < 0.85 { Vec3::Z } else { Vec3::Y };
        let mut u_axis = ref_up.cross(t0).normalize_or_zero();
        if u_axis.length_squared() < 1e-6 {
            u_axis = Vec3::X;
        }

        for (ri, ring) in rings.iter().enumerate() {
            let t = tangents[ri];
            // Project previous u_axis perpendicular to current tangent to avoid twist
            u_axis = (u_axis - t * u_axis.dot(t)).normalize_or_zero();
            if u_axis.length_squared() < 1e-6 {
                u_axis = Vec3::Z.cross(t).normalize_or_zero();
            }
            // `t x u_axis = v_axis` => `u_axis x v_axis = t` (right-handed!)
            let v_axis = t.cross(u_axis).normalize_or_zero();
            let c = Vec3::from_array(ring.center);

            for s in 0..=sectors {
                let theta = (s as f32 / sectors as f32) * TAU;
                let (sin_t, cos_t) = theta.sin_cos();
                let offset = u_axis * (ring.radii[0] * cos_t) + v_axis * (ring.radii[1] * sin_t);
                let n = (u_axis * (cos_t / ring.radii[0].max(1e-3))
                    + v_axis * (sin_t / ring.radii[1].max(1e-3)))
                .normalize_or_zero();

                self.vertices.push(MeshVertex {
                    position: (c + offset).to_array(),
                    normal: if n.length_squared() > 1e-6 {
                        n.to_array()
                    } else {
                        [0.0, 1.0, 0.0]
                    },
                    color: ring.color,
                    joint_indices: ring.joints,
                    joint_weights: ring.weights,
                    morph_position: [0.0; 3],
                    material: [ring.tint_mix, ring.roughness],
                });
            }
        }

        // Because `u_axis x v_axis == tangent`, `dp/dr` is `+tangent` and `dp/dtheta` at `theta=0` is `+v_axis`.
        // Outward normal at `theta=0` is `+u_axis = (+v_axis) x (+tangent) = dp/dtheta x dp/dr`!
        // Therefore `(i1 - i0) x (i2 - i0)` points radially OUTWARD!
        for r in 0..(rings.len() - 1) as u32 {
            for s in 0..sectors as u32 {
                let i0 = base + r * stride + s;
                let i1 = i0 + 1;
                let i2 = i0 + stride;
                let i3 = i2 + 1;
                self.indices.extend_from_slice(&[i0, i1, i2, i1, i3, i2]);
            }
        }

        if cap_start {
            let r0 = &rings[0];
            let n0 = (-tangents[0]).to_array();
            let center_idx = self.vertices.len() as u32;
            self.vertices.push(MeshVertex {
                position: r0.center,
                normal: n0,
                color: r0.color,
                joint_indices: r0.joints,
                joint_weights: r0.weights,
                morph_position: [0.0; 3],
                material: [r0.tint_mix, r0.roughness],
            });
            // `(p1 - c) x (p0 - c)` = `(+v) x (+u) = -tangent` (outward at start!)
            for s in 0..sectors as u32 {
                let p0 = base + s;
                let p1 = base + s + 1;
                self.indices.extend_from_slice(&[center_idx, p1, p0]);
            }
        }

        if cap_end {
            let rl = &rings[rings.len() - 1];
            let nl = tangents[rings.len() - 1].to_array();
            let end_base = base + ((rings.len() - 1) as u32) * stride;
            let center_idx = self.vertices.len() as u32;
            self.vertices.push(MeshVertex {
                position: rl.center,
                normal: nl,
                color: rl.color,
                joint_indices: rl.joints,
                joint_weights: rl.weights,
                morph_position: [0.0; 3],
                material: [rl.tint_mix, rl.roughness],
            });
            // `(p0 - c) x (p1 - c)` = `(+u) x (+v) = +tangent` (outward at end!)
            for s in 0..sectors as u32 {
                let p0 = end_base + s;
                let p1 = end_base + s + 1;
                self.indices.extend_from_slice(&[center_idx, p0, p1]);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_ellipsoid(
        &mut self,
        center: [f32; 3],
        radii: [f32; 3],
        rings: usize,
        sectors: usize,
        color: [f32; 3],
        material: [f32; 2],
        joint_indices: [u32; 4],
        joint_weights: [f32; 4],
        morph_fn: impl Fn([f32; 3]) -> [f32; 3],
    ) {
        let base = self.vertices.len() as u32;
        for r in 0..=rings {
            let v = r as f32 / rings as f32;
            let phi = v * PI;
            let (sin_phi, cos_phi) = phi.sin_cos();
            for s in 0..=sectors {
                let u = s as f32 / sectors as f32;
                let theta = u * TAU;
                let (sin_t, cos_t) = theta.sin_cos();
                let ux = sin_phi * cos_t;
                let uy = cos_phi;
                let uz = sin_phi * sin_t;
                let pos = [
                    center[0] + radii[0] * ux,
                    center[1] + radii[1] * uy,
                    center[2] + radii[2] * uz,
                ];
                let grad = Vec3::new(
                    ux / radii[0].max(1e-4),
                    uy / radii[1].max(1e-4),
                    uz / radii[2].max(1e-4),
                )
                .normalize_or_zero();
                self.vertices.push(MeshVertex {
                    position: pos,
                    normal: if grad.length_squared() > 1e-6 {
                        grad.to_array()
                    } else {
                        [0.0, 1.0, 0.0]
                    },
                    color,
                    joint_indices,
                    joint_weights,
                    morph_position: morph_fn(pos),
                    material,
                });
            }
        }
        let stride = (sectors + 1) as u32;
        for r in 0..rings as u32 {
            for s in 0..sectors as u32 {
                let i0 = base + r * stride + s;
                let i1 = i0 + 1;
                let i2 = i0 + stride;
                let i3 = i2 + 1;
                self.indices.extend_from_slice(&[i0, i1, i2, i1, i3, i2]);
            }
        }
    }

    /// Sculpted stylized human head with gentle jawline taper, cheek warmth, and smooth jaw morph target.
    fn add_sculpted_head(
        &mut self,
        center: [f32; 3],
        radii: [f32; 3],
        rings: usize,
        sectors: usize,
        skin: [f32; 3],
        skin_rosy: [f32; 3],
    ) {
        let base = self.vertices.len() as u32;
        for r in 0..=rings {
            let v = r as f32 / rings as f32;
            let phi = v * PI;
            let (sin_phi, cos_phi) = phi.sin_cos();
            for s in 0..=sectors {
                let u = s as f32 / sectors as f32;
                let theta = u * TAU;
                let (sin_t, cos_t) = theta.sin_cos();
                let ux = sin_phi * cos_t;
                let uy = cos_phi;
                let uz = sin_phi * sin_t;

                // Subtle human jawline taper in lower face (`uy < 0`) + chin forward contour (`uz > 0`)
                let jaw_t = (-uy).clamp(0.0, 1.0);
                let x_taper = 1.0 - 0.18 * jaw_t * jaw_t;
                let chin_fwd = if uz > 0.0 {
                    0.012 * (1.0 - (uy + 0.52).abs() * 2.2).clamp(0.0, 1.0) * uz
                } else {
                    0.0
                };

                let pos = [
                    center[0] + radii[0] * ux * x_taper,
                    center[1] + radii[1] * uy,
                    center[2] + radii[2] * uz + chin_fwd,
                ];

                let grad = Vec3::new(
                    ux / (radii[0] * x_taper).max(1e-4),
                    uy / radii[1].max(1e-4),
                    uz / radii[2].max(1e-4),
                )
                .normalize_or_zero();

                // Soft blush warmth on cheeks
                let cheek_dist = ((pos[0].abs() - 0.056).powi(2) + (pos[1] - 1.542).powi(2)).sqrt();
                let blush = if uz > 0.25 {
                    (1.0 - (cheek_dist / 0.036).clamp(0.0, 1.0)) * 0.45
                } else {
                    0.0
                };
                let col = [
                    skin[0] + (skin_rosy[0] - skin[0]) * blush,
                    skin[1] + (skin_rosy[1] - skin[1]) * blush,
                    skin[2] + (skin_rosy[2] - skin[2]) * blush,
                ];

                // Smooth lower-jaw/mouth blendshape displacement & Jaw bone (11) skinning weight
                let mouth_dx = pos[0] / 0.055;
                let mouth_dy = (pos[1] - 1.495) / 0.048;
                let mouth_r2 = mouth_dx * mouth_dx + mouth_dy * mouth_dy;
                let jaw_influence = if pos[2] > 0.025 && pos[1] < 1.535 {
                    (-mouth_r2 * 1.1).exp().clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let morph = if jaw_influence > 0.02 {
                    [0.0, -0.036 * jaw_influence, -0.008 * jaw_influence]
                } else {
                    [0.0; 3]
                };
                let jw = jaw_influence * 0.55;
                let head_w = 1.0 - jw;

                self.vertices.push(MeshVertex {
                    position: pos,
                    normal: if grad.length_squared() > 1e-6 {
                        grad.to_array()
                    } else {
                        [0.0, 1.0, 0.0]
                    },
                    color: col,
                    joint_indices: [4, 11, 3, 0],
                    joint_weights: [head_w, jw, 0.0, 0.0],
                    morph_position: morph,
                    material: [0.0, 0.50],
                });
            }
        }
        let stride = (sectors + 1) as u32;
        for r in 0..rings as u32 {
            for s in 0..sectors as u32 {
                let i0 = base + r * stride + s;
                let i1 = i0 + 1;
                let i2 = i0 + stride;
                let i3 = i2 + 1;
                self.indices.extend_from_slice(&[i0, i1, i2, i1, i3, i2]);
            }
        }
    }
}

fn collect_node_transforms(node: &gltf::Node<'_>, parent_world: Mat4, out: &mut [Mat4]) {
    let local = Mat4::from_cols_array_2d(&node.transform().matrix());
    let world = parent_world * local;
    out[node.index()] = world;
    for child in node.children() {
        collect_node_transforms(&child, world, out);
    }
}

fn extract_rig(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
) -> Result<AvatarRigDescriptor> {
    let Some(skin) = document.skins().next() else {
        return Ok(AvatarRigDescriptor::default());
    };

    let joint_nodes: Vec<gltf::Node<'_>> = skin.joints().take(MAX_JOINTS).collect();
    if joint_nodes.is_empty() {
        return Ok(AvatarRigDescriptor::default());
    }

    let mut node_to_joint = std::collections::HashMap::new();
    for (j_idx, node) in joint_nodes.iter().enumerate() {
        node_to_joint.insert(node.index(), j_idx);
    }

    let mut parent_map = vec![None; joint_nodes.len()];
    for node in document.nodes() {
        if let Some(&parent_j) = node_to_joint.get(&node.index()) {
            for child in node.children() {
                if let Some(&child_j) = node_to_joint.get(&child.index()) {
                    parent_map[child_j] = Some(parent_j);
                }
            }
        }
    }

    let reader = skin.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
    let ibms: Vec<[[f32; 4]; 4]> = match reader.read_inverse_bind_matrices() {
        Some(iter) => iter.take(MAX_JOINTS).collect(),
        None => vec![Mat4::IDENTITY.to_cols_array_2d(); joint_nodes.len()],
    };

    let mut joints = Vec::with_capacity(joint_nodes.len());
    let mut semantic = SemanticJointMap::default();

    for (j_idx, node) in joint_nodes.iter().enumerate() {
        let name = node.name().unwrap_or("joint").to_string();
        let (t, r, s) = node.transform().decomposed();
        let ibm_2d = ibms
            .get(j_idx)
            .copied()
            .unwrap_or_else(|| Mat4::IDENTITY.to_cols_array_2d());
        let ibm_flat = Mat4::from_cols_array_2d(&ibm_2d).to_cols_array();
        if !ibm_flat.iter().all(|v| v.is_finite()) {
            bail!("GLB contains non-finite inverse bind matrix at joint {j_idx}");
        }

        let lower = name.to_ascii_lowercase();
        if semantic.hips.is_none() && (lower.contains("hips") || lower.contains("pelvis")) {
            semantic.hips = Some(j_idx);
        } else if semantic.chest.is_none() && lower.contains("chest") {
            semantic.chest = Some(j_idx);
        } else if semantic.spine.is_none() && lower.contains("spine") {
            semantic.spine = Some(j_idx);
        } else if semantic.neck.is_none() && lower.contains("neck") {
            semantic.neck = Some(j_idx);
        } else if semantic.head.is_none() && lower.contains("head") {
            semantic.head = Some(j_idx);
        } else if semantic.jaw.is_none() && lower.contains("jaw") {
            semantic.jaw = Some(j_idx);
        } else if semantic.left_upper_arm.is_none()
            && (lower.contains("left") || lower.ends_with("_l") || lower.ends_with(".l"))
            && (lower.contains("upperarm")
                || lower.contains("upper_arm")
                || lower.contains("shoulder")
                || lower.contains("arm"))
        {
            semantic.left_upper_arm = Some(j_idx);
        } else if semantic.left_forearm.is_none()
            && (lower.contains("left") || lower.ends_with("_l") || lower.ends_with(".l"))
            && (lower.contains("forearm")
                || lower.contains("lowerarm")
                || lower.contains("lower_arm"))
        {
            semantic.left_forearm = Some(j_idx);
        } else if semantic.right_upper_arm.is_none()
            && (lower.contains("right") || lower.ends_with("_r") || lower.ends_with(".r"))
            && (lower.contains("upperarm")
                || lower.contains("upper_arm")
                || lower.contains("shoulder")
                || lower.contains("arm"))
        {
            semantic.right_upper_arm = Some(j_idx);
        } else if semantic.right_forearm.is_none()
            && (lower.contains("right") || lower.ends_with("_r") || lower.ends_with(".r"))
            && (lower.contains("forearm")
                || lower.contains("lowerarm")
                || lower.contains("lower_arm"))
        {
            semantic.right_forearm = Some(j_idx);
        } else if semantic.left_leg.is_none()
            && (lower.contains("left") || lower.ends_with("_l") || lower.ends_with(".l"))
            && (lower.contains("upleg")
                || lower.contains("thigh")
                || lower.contains("upperleg")
                || lower.contains("leg"))
        {
            semantic.left_leg = Some(j_idx);
        } else if semantic.right_leg.is_none()
            && (lower.contains("right") || lower.ends_with("_r") || lower.ends_with(".r"))
            && (lower.contains("upleg")
                || lower.contains("thigh")
                || lower.contains("upperleg")
                || lower.contains("leg"))
        {
            semantic.right_leg = Some(j_idx);
        }

        joints.push(JointDesc {
            name,
            parent: parent_map[j_idx],
            rest_translation: t,
            rest_rotation: Quat::from_xyzw(r[0], r[1], r[2], r[3])
                .normalize()
                .to_array(),
            rest_scale: s,
            inverse_bind_matrix: ibm_flat,
        });
    }

    Ok(AvatarRigDescriptor {
        joints,
        semantic,
        normalization_matrix: Mat4::IDENTITY.to_cols_array(),
    })
}

fn compute_mesh_aabb(vertices: &[MeshVertex]) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in vertices {
        for c in 0..3 {
            min[c] = min[c].min(v.position[c]);
            max[c] = max[c].max(v.position[c]);
        }
    }
    (min, max)
}
