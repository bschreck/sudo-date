// Implements 1:2:1a, 6:2:1a, 6:2:1b, 6:2:1c, 6:2:1d, 6:2:1e, 6:2:1f, 6:3:1a, 8:1:2a, 12:3:1b

pub mod animation;
pub mod camera;
pub mod mesh;
pub mod renderer;
pub mod splat;

pub use animation::{AvatarAnimState, LocomotionState};
pub use camera::CameraRig;
pub use mesh::{AvatarMeshData, AvatarRigDescriptor, JointDesc, MAX_JOINTS, MeshVertex, SemanticJointMap};
pub use renderer::{HybridRenderer, RenderSceneAvatar, RenderSceneProp};
pub use splat::{GaussianCloud, GaussianSplat, SH_C0};

pub const RENDERER_VERSION: &str = "0.1.0";

#[cfg(test)]
mod tests {
    use super::*;
    use dma_domain::{AVATAR_NORMALIZED_HEIGHT_M, AvatarGesture, CameraMode};

    #[test]
    fn ply_ascii_and_binary_roundtrip() {
        let s0 = GaussianSplat::from_linear_rgb(
            [1.0, 2.0, -0.5],
            [0.2, 0.3, 0.4],
            [0.0, 0.0, 0.0, 1.0],
            0.9,
            [0.8, 0.3, 0.1],
        );
        let cloud = GaussianCloud::new(vec![s0], 0);
        let bin = cloud.to_ply_binary();
        let parsed_bin = GaussianCloud::parse_ply(&bin).expect("binary ply parse");
        assert_eq!(parsed_bin.len(), 1);
        assert!((parsed_bin.splats[0].position[0] - 1.0).abs() < 1e-4);
        assert!((parsed_bin.splats[0].opacity - 0.9).abs() < 1e-3);
        assert!((parsed_bin.splats[0].scale[1] - 0.3).abs() < 1e-4);

        let ascii_ply = "\
ply\n\
format ascii 1.0\n\
element vertex 1\n\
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
end_header\n\
0.5 1.5 -2.5 0.0 0.0 0.0 2.1972246 -1.609438 -1.609438 -1.609438 1.0 0.0 0.0 0.0\n";
        let parsed_ascii = GaussianCloud::parse_ply(ascii_ply.as_bytes()).expect("ascii ply parse");
        assert_eq!(parsed_ascii.len(), 1);
        assert!((parsed_ascii.splats[0].position[2] + 2.5).abs() < 1e-4);
        assert!((parsed_ascii.splats[0].opacity - 0.9).abs() < 1e-3);
        assert!((parsed_ascii.splats[0].scale[0] - 0.2).abs() < 1e-3);
    }

    #[test]
    fn splat_and_spz_roundtrip() {
        let splats = vec![
            GaussianSplat::from_linear_rgb(
                [0.25, 1.1, -0.75],
                [0.12, 0.08, 0.15],
                [0.0, 0.3826834, 0.0, 0.9238795],
                0.95,
                [0.2, 0.85, 0.9],
            ),
            GaussianSplat::from_linear_rgb(
                [-1.2, 0.5, 0.4],
                [0.25, 0.25, 0.05],
                [0.0, 0.0, 0.0, 1.0],
                0.65,
                [0.95, 0.4, 0.15],
            ),
        ];
        let cloud = GaussianCloud::new(splats, 0);

        let splat_bytes = cloud.to_splat_bytes();
        let from_splat = GaussianCloud::parse_splat(&splat_bytes).expect(".splat parse");
        assert_eq!(from_splat.len(), 2);
        assert!((from_splat.splats[0].position[1] - 1.1).abs() < 1e-4);
        assert!((from_splat.splats[1].opacity - 0.65).abs() < 0.01);

        let spz_bytes = cloud.to_spz_bytes().expect("spz encode");
        assert_eq!(&spz_bytes[0..2], &[0x1f, 0x8b]);
        let from_spz = GaussianCloud::parse_spz(&spz_bytes).expect("spz parse");
        assert_eq!(from_spz.len(), 2);
        assert!((from_spz.splats[0].position[0] - 0.25).abs() < 1e-3);
        assert!((from_spz.splats[0].opacity - 0.95).abs() < 0.01);
        assert!((from_spz.splats[1].scale[0] - 0.25).abs() < 0.03);
    }

    #[test]
    fn procedural_humanoid_is_normalized_and_articulated() {
        let mesh = AvatarMeshData::procedural_humanoid([0.2, 0.8, 0.9]);
        let height = mesh.aabb_max[1] - mesh.aabb_min[1];
        assert!((height - AVATAR_NORMALIZED_HEIGHT_M).abs() < 0.02);
        assert!(mesh.vertices.iter().all(|v| {
            v.position.iter().all(|x| x.is_finite()) && v.normal.iter().all(|x| x.is_finite())
        }));
        assert!(mesh.rig.joints.len() >= 10 && mesh.rig.joints.len() <= MAX_JOINTS);
        assert!(mesh.vertices.iter().any(|v| v.morph_position[1].abs() > 0.01));
    }

    #[test]
    fn glb_minimal_parse_and_normalization() {
        // Construct a minimal valid binary GLB containing a 3.4m tall triangle
        let positions: [[f32; 3]; 3] = [[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 3.4, 0.0]];
        let mut bin = Vec::new();
        for p in &positions {
            for f in p {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }

        let json = format!(
            "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[0]}}],\"nodes\":[{{\"mesh\":0}}],\"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0}}}}]}}],\"buffers\":[{{\"byteLength\":{}}}],\"bufferViews\":[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36}}],\"accessors\":[{{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\",\"min\":[-0.5,0.0,0.0],\"max\":[0.5,3.4,0.0]}}]}}",
            bin.len()
        );
        let mut json_bytes = json.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }

        let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total_len);
        glb.extend_from_slice(&0x4654_6C67u32.to_le_bytes()); // "glTF"
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total_len as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x4E4F_534Au32.to_le_bytes()); // "JSON"
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x004E_4942u32.to_le_bytes()); // "BIN\0"
        glb.extend_from_slice(&bin);

        let parsed = AvatarMeshData::from_glb_bytes(&glb).expect("minimal GLB parse");
        let h = parsed.aabb_max[1] - parsed.aabb_min[1];
        assert!((h - AVATAR_NORMALIZED_HEIGHT_M).abs() < 1e-4);
        assert!((parsed.aabb_min[1]).abs() < 1e-4);
    }

    #[test]
    fn camera_rig_freefly_clamps_to_splat_aabb() {
        let mut rig = CameraRig::default();
        rig.set_bounds([-3.0, 0.3, -3.0], [3.0, 3.5, 3.0]);
        rig.set_mode(CameraMode::FreeFly);
        rig.set_fly_input(1.0, 1.0, 1.0);
        for _ in 0..80 {
            rig.update(0.1, [-0.6, 0.0, 0.0], [0.6, 0.0, 0.0], None);
        }
        rig.pan(100.0, 100.0);
        rig.zoom(-100.0);
        assert!(rig.eye.x >= -3.0 && rig.eye.x <= 3.0);
        assert!(rig.eye.y >= 0.3 && rig.eye.y <= 3.5);
        assert!(rig.eye.z >= -3.0 && rig.eye.z <= 3.0);
    }

    #[test]
    fn avatar_anim_lip_sync_envelope_and_look_at() {
        let mut anim = AvatarAnimState::default();
        for _ in 0..20 {
            anim.update(
                0.02,
                0.0,
                false,
                false,
                Some(AvatarGesture::Wave),
                true,
                0.9,
                [0.0, 0.0, 0.0],
                0.0,
                Some([1.0, 1.5, 1.0]),
            );
        }
        assert!(anim.morph_weight() > 0.35);
        assert!(anim.look_yaw.abs() > 0.2);

        for _ in 0..40 {
            anim.update(
                0.05,
                0.0,
                false,
                false,
                None,
                false,
                0.0,
                [0.0, 0.0, 0.0],
                0.0,
                None,
            );
        }
        assert!(anim.morph_weight() < 0.02);
    }

    #[test]
    fn headless_golden_depth_occlusion_test() {
        let width = 320u32;
        let height = 240u32;
        let mut renderer = HybridRenderer::new_headless(width, height).expect("headless wgpu");
        renderer.set_splat_cloud(GaussianCloud::synthetic_occlusion_wall_fixture());
        renderer.set_light_probe(dma_proto::ShLightProbe {
            ambient_rgb: [0.65, 0.65, 0.65],
            key_dir: [0.2, 0.6, 0.8],
            key_rgb: [0.85, 0.85, 0.85],
            fill_rgb: [0.45, 0.45, 0.45],
        });
        renderer
            .camera_rig_mut()
            .set_eye_target([0.0, 1.2, 4.5], [0.0, 1.0, 0.0]);

        let avatars = [
            // Avatar A in FRONT of the wall (z = 1.5), bright cyan
            RenderSceneAvatar {
                position: [0.55, 0.0, 1.5],
                yaw_rad: 0.0,
                gesture: None,
                is_speaking: false,
                viseme_amplitude: 0.0,
                tint_rgb: [0.0, 1.0, 1.0],
                mesh_override: None,
            },
            // Avatar B BEHIND the wall (z = -1.5), bright magenta
            RenderSceneAvatar {
                position: [-0.55, 0.0, -1.5],
                yaw_rad: 0.0,
                gesture: None,
                is_speaking: false,
                viseme_amplitude: 0.0,
                tint_rgb: [1.0, 0.0, 1.0],
                mesh_override: None,
            },
        ];

        let rgba = renderer
            .render_offscreen_rgba(&avatars, 0.016, 0.0)
            .expect("offscreen render");
        assert_eq!(rgba.len(), (width * height * 4) as usize);

        let sample_patch = |world_pos: [f32; 3]| -> (f32, f32, f32) {
            let uv = renderer
                .project_anchor_to_screen(world_pos)
                .expect("projected point visible");
            let cx = (uv[0] * width as f32).round() as i32;
            let cy = (uv[1] * height as f32).round() as i32;
            let mut r_sum = 0.0f32;
            let mut g_sum = 0.0f32;
            let mut b_sum = 0.0f32;
            let mut n = 0.0f32;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let px = (cx + dx).clamp(0, width as i32 - 1) as u32;
                    let py = (cy + dy).clamp(0, height as i32 - 1) as u32;
                    let off = ((py * width + px) * 4) as usize;
                    r_sum += rgba[off] as f32;
                    g_sum += rgba[off + 1] as f32;
                    b_sum += rgba[off + 2] as f32;
                    n += 1.0;
                }
            }
            (r_sum / n, g_sum / n, b_sum / n)
        };

        // Avatar A torso center-right (z = 1.5): MUST show bright cyan (Avatar A occludes red/gold wall)
        let (ar, ag, ab) = sample_patch([0.55, 1.15, 1.5]);
        assert!(
            ag > 110.0 && ab > 110.0 && ar < 85.0,
            "expected cyan Avatar A in front of wall, got rgb=({ar:.1}, {ag:.1}, {ab:.1})"
        );

        // Avatar B torso center-left (z = -1.5): MUST show red/gold wall, NOT magenta Avatar B
        let (br, _bg, bb) = sample_patch([-0.55, 1.15, -1.5]);
        assert!(
            br > 120.0 && bb < 75.0,
            "expected red/gold splat wall occluding Avatar B behind wall, got rgb=({br:.1}, {_bg:.1}, {bb:.1})"
        );

        // Also smoke-test synthetic_venue_fixture rendering
        renderer.set_splat_cloud(GaussianCloud::synthetic_venue_fixture("rooftop-jazz-bistro"));
        renderer.camera_rig_mut().resume_auto();
        let venue_rgba = renderer
            .render_offscreen_rgba(&avatars, 0.016, 0.016)
            .expect("venue offscreen render");
        assert!(venue_rgba.chunks_exact(4).any(|px| px[0] > 20 || px[1] > 20 || px[2] > 20));
    }

    #[test]
    fn gpu_compute_splat_sort_and_prop_render_test() {
        let width = 320u32;
        let height = 240u32;
        let mut renderer = HybridRenderer::new_headless(width, height).expect("headless wgpu");
        if cfg!(target_os = "macos") {
            assert!(
                renderer.supports_compute(),
                "expected compute shader support on Metal backend"
            );
        }

        // Part A: Verify GPU compute back-to-front sorting & behind-camera culling.
        // Splat 0 (near, green, alpha=0.55) is uploaded BEFORE Splat 1 (far, blue, alpha=0.95).
        // Correct back-to-front sort draws blue first, then blends green on top.
        let sort_cloud = GaussianCloud::new(
            vec![
                GaussianSplat::from_linear_rgb(
                    [0.0, 1.0, 2.0],
                    [0.35, 0.35, 0.05],
                    [0.0, 0.0, 0.0, 1.0],
                    0.55,
                    [0.0, 1.0, 0.0],
                ),
                GaussianSplat::from_linear_rgb(
                    [0.0, 1.0, 0.0],
                    [0.45, 0.45, 0.05],
                    [0.0, 0.0, 0.0, 1.0],
                    0.95,
                    [0.0, 0.0, 1.0],
                ),
                GaussianSplat::from_linear_rgb(
                    [0.0, 1.0, 9.0],
                    [1.0, 1.0, 1.0],
                    [0.0, 0.0, 0.0, 1.0],
                    1.0,
                    [1.0, 0.0, 0.0],
                ),
                GaussianSplat::from_linear_rgb(
                    [0.0, 1.0, 3.0],
                    [1.0, 1.0, 1.0],
                    [0.0, 0.0, 0.0, 1.0],
                    0.0,
                    [1.0, 1.0, 0.0],
                ),
            ],
            0,
        );
        renderer.set_splat_cloud(sort_cloud);
        renderer.set_light_probe(dma_proto::ShLightProbe {
            ambient_rgb: [0.85, 0.85, 0.85],
            key_dir: [0.2, 0.8, 0.5],
            key_rgb: [0.9, 0.9, 0.9],
            fill_rgb: [0.5, 0.5, 0.5],
        });
        renderer
            .camera_rig_mut()
            .set_eye_target([0.0, 1.0, 5.0], [0.0, 1.0, 0.0]);

        let far_avatars = [
            RenderSceneAvatar {
                position: [20.0, 0.0, -20.0],
                ..Default::default()
            },
            RenderSceneAvatar {
                position: [-20.0, 0.0, -20.0],
                ..Default::default()
            },
        ];

        let sort_rgba = renderer
            .render_offscreen_rgba(&far_avatars, 0.016, 0.0)
            .expect("compute sort render");
        let center_off = (((height / 2) * width + (width / 2)) * 4) as usize;
        let cr = sort_rgba[center_off] as f32;
        let cg = sort_rgba[center_off + 1] as f32;
        let cb = sort_rgba[center_off + 2] as f32;
        assert!(
            cg > 85.0 && cb > 50.0 && cr < 40.0,
            "expected green-over-blue blended splats with culled red splat absent, got rgb=({cr:.1}, {cg:.1}, {cb:.1})"
        );

        // Part B: Dynamic Setting Props rendering, occlusion against splat wall, & anchor projection.
        renderer.set_splat_cloud(GaussianCloud::synthetic_occlusion_wall_fixture());
        renderer
            .camera_rig_mut()
            .set_eye_target([0.0, 1.2, 4.5], [0.0, 1.0, 0.0]);

        renderer.set_scene_props(vec![
            RenderSceneProp {
                id: "espresso_bar".to_string(),
                label: "Espresso Bar".to_string(),
                position: [0.65, 0.0, 1.6],
                yaw_rad: 0.0,
                scale: 1.0,
                tint_rgb: [0.1, 1.0, 0.25],
                active: true,
                mesh_override: None,
            },
            RenderSceneProp {
                id: "telescope".to_string(),
                label: "Telescope".to_string(),
                position: [-0.65, 0.0, -1.6],
                yaw_rad: 0.3,
                scale: 1.0,
                tint_rgb: [0.1, 0.25, 1.0],
                active: false,
                mesh_override: Some(AvatarMeshData::procedural_prop([1.0, 1.0, 1.0])),
            },
            RenderSceneProp {
                id: "hidden_prop".to_string(),
                label: "Behind Camera".to_string(),
                position: [0.0, 0.0, 10.0],
                yaw_rad: 0.0,
                scale: 1.0,
                tint_rgb: [1.0, 1.0, 1.0],
                active: false,
                mesh_override: None,
            },
        ]);

        let prop_rgba = renderer
            .render_offscreen_rgba(&far_avatars, 0.016, 0.25)
            .expect("prop offscreen render");

        let sample_patch = |world_pos: [f32; 3]| -> (f32, f32, f32) {
            let uv = renderer
                .project_anchor_to_screen(world_pos)
                .expect("projected point visible");
            let cx = (uv[0] * width as f32).round() as i32;
            let cy = (uv[1] * height as f32).round() as i32;
            let mut r_sum = 0.0f32;
            let mut g_sum = 0.0f32;
            let mut b_sum = 0.0f32;
            let mut n = 0.0f32;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let px = (cx + dx).clamp(0, width as i32 - 1) as u32;
                    let py = (cy + dy).clamp(0, height as i32 - 1) as u32;
                    let off = ((py * width + px) * 4) as usize;
                    r_sum += prop_rgba[off] as f32;
                    g_sum += prop_rgba[off + 1] as f32;
                    b_sum += prop_rgba[off + 2] as f32;
                    n += 1.0;
                }
            }
            (r_sum / n, g_sum / n, b_sum / n)
        };

        // Front active prop tabletop/orb (z = 1.6) must be visible in front of red/gold splat wall.
        let (pr, pg, _pb) = sample_patch([0.65, 0.72, 1.6]);
        assert!(
            pg > 120.0 && pg > pr,
            "expected green-tinted active prop in front of wall, got rgb=({pr:.1}, {pg:.1}, {_pb:.1})"
        );

        // Back prop behind splat wall (z = -1.6) must be occluded by red/gold wall.
        let (wr, _wg, wb) = sample_patch([-0.65, 0.72, -1.6]);
        assert!(
            wr > 120.0 && wb < 75.0,
            "expected red/gold splat wall occluding back prop, got rgb=({wr:.1}, {_wg:.1}, {wb:.1})"
        );

        let anchors = renderer.project_prop_anchors();
        let espresso = anchors
            .iter()
            .find(|(id, _, _)| id == "espresso_bar")
            .expect("espresso_bar anchor projected");
        assert_eq!(espresso.1, "Espresso Bar");
        assert!((0.0..=1.0).contains(&espresso.2[0]) && (0.0..=1.0).contains(&espresso.2[1]));
        assert!(
            !anchors.iter().any(|(id, _, _)| id == "hidden_prop"),
            "behind-camera prop should not project to visible viewport"
        );
    }

    #[test]
    fn splat_high_opacity_no_self_occlusion_test() {
        let width = 160u32;
        let height = 120u32;
        let mut renderer = HybridRenderer::new_headless(width, height).expect("headless wgpu");

        // Near green splat (alpha = 0.90 >= 0.85) in front of far blue splat (alpha = 0.98).
        // Under broken shared-depth prepass, near splat stamped depth at center (alpha 0.90 >= 0.85)
        // and completely rejected the far blue splat behind it instead of blending 10% blue through!
        // Actually even more dramatic: if near splat is pure black [0.0, 0.0, 0.0] with alpha = 0.86,
        // 14% of bright HDR blue [0.0, 0.0, 4.0] MUST still shine through (giving sRGB blue > 120),
        // whereas depth-rejection would kill the blue splat completely (blue < 35)!
        let cloud = GaussianCloud::new(
            vec![
                GaussianSplat::from_linear_rgb(
                    [0.0, 1.0, 2.0],
                    [0.45, 0.45, 0.05],
                    [0.0, 0.0, 0.0, 1.0],
                    0.86,
                    [0.0, 0.0, 0.0],
                ),
                GaussianSplat::from_linear_rgb(
                    [0.0, 1.0, 0.0],
                    [0.55, 0.55, 0.05],
                    [0.0, 0.0, 0.0, 1.0],
                    0.98,
                    [0.0, 0.0, 4.5],
                ),
            ],
            0,
        );
        renderer.set_splat_cloud(cloud);
        renderer
            .camera_rig_mut()
            .set_eye_target([0.0, 1.0, 5.0], [0.0, 1.0, 0.0]);
        let far_avatars = [
            RenderSceneAvatar {
                position: [20.0, 0.0, -20.0],
                ..Default::default()
            },
            RenderSceneAvatar {
                position: [-20.0, 0.0, -20.0],
                ..Default::default()
            },
        ];
        let rgba = renderer
            .render_offscreen_rgba(&far_avatars, 0.016, 0.0)
            .expect("offscreen render");
        let center_off = (((height / 2) * width + (width / 2)) * 4) as usize;
        let cb = rgba[center_off + 2] as f32;
        assert!(
            cb > 140.0,
            "expected far HDR blue splat to blend through alpha=0.86 foreground splat without self-occlusion, got blue={cb:.1}"
        );
    }

    #[test]
    #[ignore]
    fn render_visual_preview_pngs() {
        let out_dir = std::path::PathBuf::from(
            std::env::var("DMA_PREVIEW_DIR").unwrap_or_else(|_| ".".to_string()),
        );
        std::fs::create_dir_all(&out_dir).expect("create preview dir");

        let width = 1280u32;
        let height = 720u32;
        let mut renderer = HybridRenderer::new_headless(width, height).expect("headless 1280x720");

        let save_png = |name: &str, rgba: Vec<u8>| {
            let img = image::RgbaImage::from_raw(width, height, rgba).expect("valid rgba buffer");
            let path = out_dir.join(name);
            img.save(&path).expect("save png");
        };

        // 1. Sunset Rooftop Bistro — DirectorAuto framing conversing avatars
        let slug_bistro = "sunset-rooftop-bistro";
        renderer.set_splat_cloud(GaussianCloud::synthetic_venue_fixture(slug_bistro));
        renderer.set_scene_props(RenderSceneProp::venue_props(slug_bistro));
        renderer.set_light_probe(GaussianCloud::venue_light_probe(slug_bistro));
        renderer.set_camera_mode(CameraMode::DirectorAuto);

        let bistro_avatars = [
            RenderSceneAvatar {
                position: [-0.76, 0.0, 0.16],
                yaw_rad: 0.62,
                gesture: Some(AvatarGesture::Wave),
                is_speaking: true,
                viseme_amplitude: 0.72,
                tint_rgb: [0.58, 0.10, 0.12],
                mesh_override: None,
            },
            RenderSceneAvatar {
                position: [0.76, 0.0, 0.08],
                yaw_rad: -0.62,
                gesture: Some(AvatarGesture::Smile),
                is_speaking: false,
                viseme_amplitude: 0.0,
                tint_rgb: [0.08, 0.20, 0.56],
                mesh_override: None,
            },
        ];
        // Warm up animation & DirectorAuto damping for 1.5s
        for step in 0..30 {
            let _ = renderer.render_offscreen_rgba(&bistro_avatars, 0.05, step as f32 * 0.05);
        }
        let rgba_bistro = renderer
            .render_offscreen_rgba(&bistro_avatars, 0.016, 1.5)
            .expect("bistro render");
        save_png("preview_bistro.png", rgba_bistro);

        // 2. Close-up portrait framing of both stylized avatars & bistro table centerpiece
        renderer
            .camera_rig_mut()
            .set_eye_target([0.02, 1.50, 1.88], [0.0, 1.34, -0.20]);
        let closeup_avatars = [
            RenderSceneAvatar {
                position: [-0.46, 0.0, 0.12],
                yaw_rad: 0.48,
                gesture: Some(AvatarGesture::Cheers),
                is_speaking: true,
                viseme_amplitude: 0.80,
                tint_rgb: [0.58, 0.10, 0.12],
                mesh_override: None,
            },
            RenderSceneAvatar {
                position: [0.46, 0.0, 0.10],
                yaw_rad: -0.48,
                gesture: Some(AvatarGesture::TiltHead),
                is_speaking: false,
                viseme_amplitude: 0.0,
                tint_rgb: [0.08, 0.20, 0.56],
                mesh_override: None,
            },
        ];
        for step in 0..15 {
            let _ = renderer.render_offscreen_rgba(&closeup_avatars, 0.04, 2.0 + step as f32 * 0.04);
        }
        let rgba_closeup = renderer
            .render_offscreen_rgba(&closeup_avatars, 0.016, 2.6)
            .expect("closeup render");
        save_png("preview_closeup.png", rgba_closeup);

        // 3. Neon Ramen Alley — DirectorAuto framing
        let slug_neon = "neon-ramen-alley";
        renderer.set_splat_cloud(GaussianCloud::synthetic_venue_fixture(slug_neon));
        renderer.set_scene_props(RenderSceneProp::venue_props(slug_neon));
        renderer.set_light_probe(GaussianCloud::venue_light_probe(slug_neon));
        renderer.camera_rig_mut().resume_auto();
        renderer.set_camera_mode(CameraMode::DirectorAuto);
        let neon_avatars = [
            RenderSceneAvatar {
                position: [-0.74, 0.0, 0.15],
                yaw_rad: 0.62,
                gesture: Some(AvatarGesture::Laugh),
                is_speaking: false,
                viseme_amplitude: 0.0,
                tint_rgb: [0.62, 0.11, 0.22],
                mesh_override: None,
            },
            RenderSceneAvatar {
                position: [0.74, 0.0, 0.10],
                yaw_rad: -0.62,
                gesture: Some(AvatarGesture::Nod),
                is_speaking: true,
                viseme_amplitude: 0.72,
                tint_rgb: [0.08, 0.34, 0.62],
                mesh_override: None,
            },
        ];
        for step in 0..30 {
            let _ = renderer.render_offscreen_rgba(&neon_avatars, 0.05, step as f32 * 0.05);
        }
        let rgba_neon = renderer
            .render_offscreen_rgba(&neon_avatars, 0.016, 1.5)
            .expect("neon render");
        save_png("preview_neon.png", rgba_neon);
    }
}
