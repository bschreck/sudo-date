// Implements 6:3:1a

use crate::mesh::{AvatarRigDescriptor, MAX_JOINTS};
use dma_domain::AvatarGesture;
use glam::{EulerRot, Mat4, Quat, Vec3};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocomotionState {
    #[default]
    Idle,
    Walk,
    Sit,
    Interact,
}

#[derive(Debug, Clone)]
pub struct AvatarAnimState {
    pub locomotion: LocomotionState,
    pub idle_weight: f32,
    pub walk_weight: f32,
    pub sit_weight: f32,
    pub interact_weight: f32,
    pub time_secs: f32,
    pub walk_phase: f32,
    pub active_gesture: Option<AvatarGesture>,
    pub gesture_timer: f32,
    pub gesture_weight: f32,
    pub look_yaw: f32,
    pub look_pitch: f32,
    pub viseme_envelope: f32,
    pub speech_phase: f32,
}

impl Default for AvatarAnimState {
    fn default() -> Self {
        Self {
            locomotion: LocomotionState::Idle,
            idle_weight: 1.0,
            walk_weight: 0.0,
            sit_weight: 0.0,
            interact_weight: 0.0,
            time_secs: 0.0,
            walk_phase: 0.0,
            active_gesture: None,
            gesture_timer: 0.0,
            gesture_weight: 0.0,
            look_yaw: 0.0,
            look_pitch: 0.0,
            viseme_envelope: 0.0,
            speech_phase: 0.0,
        }
    }
}

impl AvatarAnimState {
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        dt_secs: f32,
        speed_mps: f32,
        is_sitting: bool,
        is_interacting: bool,
        gesture: Option<AvatarGesture>,
        is_speaking: bool,
        target_viseme_amp: f32,
        self_pos: [f32; 3],
        self_yaw: f32,
        partner_pos: Option<[f32; 3]>,
    ) {
        let dt = dt_secs.clamp(0.0, 0.25);
        self.time_secs += dt;

        // 1. Locomotion state & smooth blend weights
        self.locomotion = if is_sitting {
            LocomotionState::Sit
        } else if is_interacting {
            LocomotionState::Interact
        } else if speed_mps > 0.15 {
            LocomotionState::Walk
        } else {
            LocomotionState::Idle
        };

        let target_idle = if self.locomotion == LocomotionState::Idle { 1.0 } else { 0.0 };
        let target_walk = if self.locomotion == LocomotionState::Walk {
            (speed_mps / 1.35).clamp(0.25, 1.0)
        } else {
            0.0
        };
        let target_sit = if self.locomotion == LocomotionState::Sit { 1.0 } else { 0.0 };
        let target_interact = if self.locomotion == LocomotionState::Interact { 1.0 } else { 0.0 };

        let blend_alpha = 1.0 - (-10.0 * dt).exp();
        self.idle_weight += (target_idle - self.idle_weight) * blend_alpha;
        self.walk_weight += (target_walk - self.walk_weight) * blend_alpha;
        self.sit_weight += (target_sit - self.sit_weight) * blend_alpha;
        self.interact_weight += (target_interact - self.interact_weight) * blend_alpha;

        if self.walk_weight > 0.02 {
            self.walk_phase += dt * (4.5 + speed_mps * 2.2);
        }

        // 2. Additive upper-body gesture state
        if gesture != self.active_gesture {
            self.active_gesture = gesture;
            if gesture.is_some() {
                self.gesture_timer = 0.0;
            }
        }
        if self.active_gesture.is_some() {
            self.gesture_timer += dt;
            self.gesture_weight += (1.0 - self.gesture_weight) * (1.0 - (-12.0 * dt).exp());
        } else {
            self.gesture_weight += (0.0 - self.gesture_weight) * (1.0 - (-8.0 * dt).exp());
        }

        // 3. Damped neck/eye look-at tracking toward partner (compare eye-to-eye height so heads stay level!)
        let (target_yaw, target_pitch) = if let Some(target) = partner_pos {
            let self_eye_y = self_pos[1] + 1.56;
            let dx = target[0] - self_pos[0];
            let dy = target[1] - self_eye_y;
            let dz = target[2] - self_pos[2];
            let horiz = (dx * dx + dz * dz).sqrt();
            if horiz > 0.05 {
                let world_yaw = dx.atan2(dz);
                let rel_yaw = wrap_angle(world_yaw - self_yaw).clamp(-0.62, 0.62);
                let rel_pitch = (-dy.atan2(horiz)).clamp(-0.25, 0.25);
                (rel_yaw, rel_pitch)
            } else {
                (0.0, 0.0)
            }
        } else {
            (0.0, 0.0)
        };
        let look_alpha = 1.0 - (-7.5 * dt).exp();
        self.look_yaw += (target_yaw - self.look_yaw) * look_alpha;
        self.look_pitch += (target_pitch - self.look_pitch) * look_alpha;

        // 4. Real-time jaw/viseme envelope
        let clamped_target = target_viseme_amp.clamp(0.0, 1.0);
        let desired = if is_speaking {
            self.speech_phase += dt * 15.0;
            let syllable = 0.65 + 0.35 * self.speech_phase.sin().abs();
            (clamped_target.max(0.25) * syllable).clamp(0.0, 1.0)
        } else {
            clamped_target
        };

        let rate = if desired > self.viseme_envelope { 24.0 } else { 12.0 };
        let env_alpha = 1.0 - (-rate * dt).exp();
        self.viseme_envelope = (self.viseme_envelope + (desired - self.viseme_envelope) * env_alpha)
            .clamp(0.0, 1.0);
    }

    #[must_use]
    pub fn morph_weight(&self) -> f32 {
        self.viseme_envelope
    }

    /// Evaluates full 64-joint skinning matrices (`norm * M_joint * IBM * norm^-1`).
    #[must_use]
    pub fn compute_skin_matrices(&self, rig: &AvatarRigDescriptor) -> [[f32; 16]; MAX_JOINTS] {
        let mut out = [Mat4::IDENTITY.to_cols_array(); MAX_JOINTS];
        let count = rig.joints.len().min(MAX_JOINTS);
        if count == 0 {
            return out;
        }

        let mut local_rots = vec![Quat::IDENTITY; count];
        let mut local_trans = vec![Vec3::ZERO; count];

        // Idle breathing
        let breath = (self.time_secs * 2.1).sin() * 0.015 * self.idle_weight;
        if let Some(j) = rig.semantic.chest {
            local_rots[j] *= Quat::from_rotation_x(breath);
        }

        // Walk cycle
        if self.walk_weight > 0.01 {
            let swing = self.walk_phase.sin() * 0.45 * self.walk_weight;
            let bob = (self.walk_phase * 2.0).sin().abs() * 0.03 * self.walk_weight;
            if let Some(j) = rig.semantic.hips {
                local_trans[j].y += bob;
                local_rots[j] *= Quat::from_rotation_y(swing * 0.15);
            }
            if let Some(j) = rig.semantic.left_leg {
                local_rots[j] *= Quat::from_rotation_x(swing);
            }
            if let Some(j) = rig.semantic.right_leg {
                local_rots[j] *= Quat::from_rotation_x(-swing);
            }
            if let Some(j) = rig.semantic.left_upper_arm {
                local_rots[j] *= Quat::from_rotation_x(-swing * 0.65);
            }
            if let Some(j) = rig.semantic.right_upper_arm {
                local_rots[j] *= Quat::from_rotation_x(swing * 0.65);
            }
        }

        // Sit pose
        if self.sit_weight > 0.01 {
            let w = self.sit_weight;
            if let Some(j) = rig.semantic.hips {
                local_trans[j].y -= 0.35 * w;
            }
            if let Some(j) = rig.semantic.left_leg {
                local_rots[j] *= Quat::from_rotation_x(-1.35 * w);
            }
            if let Some(j) = rig.semantic.right_leg {
                local_rots[j] *= Quat::from_rotation_x(-1.35 * w);
            }
        }

        // Interact pose (leaning slightly forward + reaching)
        if self.interact_weight > 0.01 {
            let w = self.interact_weight;
            if let Some(j) = rig.semantic.spine {
                local_rots[j] *= Quat::from_rotation_x(0.14 * w);
            }
            if let Some(j) = rig.semantic.right_upper_arm {
                local_rots[j] *= Quat::from_rotation_x(-0.65 * w);
            }
            if let Some(j) = rig.semantic.right_forearm {
                local_rots[j] *= Quat::from_rotation_x(-0.45 * w);
            }
        }

        // Damped neck/head look-at
        if let Some(j) = rig.semantic.neck {
            local_rots[j] *= Quat::from_euler(EulerRot::YXZ, self.look_yaw * 0.4, self.look_pitch * 0.4, 0.0);
        }
        if let Some(j) = rig.semantic.head {
            local_rots[j] *= Quat::from_euler(EulerRot::YXZ, self.look_yaw * 0.6, self.look_pitch * 0.6, 0.0);
        }

        // Jaw bone animation alongside morph target
        if let Some(j) = rig.semantic.jaw {
            local_rots[j] *= Quat::from_rotation_x(self.viseme_envelope * 0.28);
        }

        // Additive gesture motions
        if let Some(gesture) = self.active_gesture {
            let gw = self.gesture_weight;
            let gt = self.gesture_timer;
            match gesture {
                AvatarGesture::Wave => {
                    // Friendly natural bent-elbow wave to the side without shoulder pinch or head clip
                    if let Some(j) = rig.semantic.right_upper_arm {
                        local_rots[j] *= Quat::from_euler(
                            EulerRot::ZXY,
                            1.25 * gw,
                            -0.35 * gw,
                            0.12 * (gt * 7.0).sin() * gw,
                        );
                    }
                    if let Some(j) = rig.semantic.right_forearm {
                        local_rots[j] *= Quat::from_euler(
                            EulerRot::ZXY,
                            (1.05 + 0.35 * (gt * 7.0).sin()) * gw,
                            -0.55 * gw,
                            0.0,
                        );
                    }
                }
                AvatarGesture::Smile => {
                    if let Some(j) = rig.semantic.head {
                        local_rots[j] *= Quat::from_rotation_x(-0.08 * gw);
                    }
                }
                AvatarGesture::Laugh => {
                    let bounce = (gt * 11.0).sin().abs() * 0.12 * gw;
                    if let Some(j) = rig.semantic.chest {
                        local_rots[j] *= Quat::from_rotation_x(-bounce);
                    }
                    if let Some(j) = rig.semantic.head {
                        local_rots[j] *= Quat::from_rotation_x(-0.14 * gw - bounce * 0.5);
                    }
                }
                AvatarGesture::Nod => {
                    if let Some(j) = rig.semantic.head {
                        local_rots[j] *= Quat::from_rotation_x((gt * 6.5).sin() * 0.22 * gw);
                    }
                }
                AvatarGesture::TiltHead => {
                    if let Some(j) = rig.semantic.head {
                        local_rots[j] *= Quat::from_rotation_z(0.24 * gw);
                    }
                }
                AvatarGesture::Cheers => {
                    if let Some(j) = rig.semantic.right_upper_arm {
                        local_rots[j] *= Quat::from_euler(EulerRot::XYZ, -1.1 * gw, 0.0, -0.35 * gw);
                    }
                    if let Some(j) = rig.semantic.right_forearm {
                        local_rots[j] *= Quat::from_rotation_x(-0.65 * gw);
                    }
                }
                AvatarGesture::Think => {
                    if let Some(j) = rig.semantic.right_upper_arm {
                        local_rots[j] *= Quat::from_euler(EulerRot::XYZ, -0.85 * gw, 0.25 * gw, 0.0);
                    }
                    if let Some(j) = rig.semantic.right_forearm {
                        local_rots[j] *= Quat::from_rotation_x(-1.45 * gw);
                    }
                    if let Some(j) = rig.semantic.head {
                        local_rots[j] *= Quat::from_rotation_z(-0.14 * gw);
                    }
                }
                AvatarGesture::Blush => {
                    if let Some(j) = rig.semantic.head {
                        local_rots[j] *= Quat::from_euler(EulerRot::YXZ, -0.15 * gw, 0.16 * gw, 0.10 * gw);
                    }
                }
            }
        }

        let mut locals = Vec::with_capacity(count);
        for (i, joint) in rig.joints.iter().take(count).enumerate() {
            let rest_r = Quat::from_array(joint.rest_rotation);
            let rest_t = Vec3::from_array(joint.rest_translation);
            let rest_s = Vec3::from_array(joint.rest_scale);
            locals.push(Mat4::from_scale_rotation_translation(
                rest_s,
                rest_r * local_rots[i],
                rest_t + local_trans[i],
            ));
        }

        let mut worlds = vec![None; count];
        for i in 0..count {
            resolve_world(i, &rig.joints, &locals, &mut worlds);
        }

        let norm = Mat4::from_cols_array(&rig.normalization_matrix);
        let norm_inv = norm.inverse();
        for i in 0..count {
            let world = worlds[i].unwrap_or(Mat4::IDENTITY);
            let ibm = Mat4::from_cols_array(&rig.joints[i].inverse_bind_matrix);
            let skin = norm * world * ibm * norm_inv;
            out[i] = skin.to_cols_array();
        }
        out
    }
}

fn resolve_world(
    idx: usize,
    joints: &[crate::mesh::JointDesc],
    locals: &[Mat4],
    cache: &mut [Option<Mat4>],
) -> Mat4 {
    if let Some(w) = cache[idx] {
        return w;
    }
    let world = match joints[idx].parent {
        Some(p) if p < joints.len() && p != idx => {
            resolve_world(p, joints, locals, cache) * locals[idx]
        }
        _ => locals[idx],
    };
    cache[idx] = Some(world);
    world
}

fn wrap_angle(mut a: f32) -> f32 {
    while a > std::f32::consts::PI {
        a -= std::f32::consts::TAU;
    }
    while a < -std::f32::consts::PI {
        a += std::f32::consts::TAU;
    }
    a
}
