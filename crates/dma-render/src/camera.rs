// Implements 8:1:2a, 6:2:1e

use dma_domain::CameraMode;
use glam::{Mat4, Vec3, Vec4};

#[derive(Debug, Clone)]
pub struct CameraRig {
    mode: CameraMode,
    pub eye: Vec3,
    pub target: Vec3,
    pub fov_y_rad: f32,
    pub near: f32,
    pub far: f32,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    // FreeFly orbit & damped WASD state
    free_yaw: f32,
    free_pitch: f32,
    fly_input: Vec3,
    fly_velocity: Vec3,
    // Director framing memory
    last_speaker: Option<usize>,
    manual_override: bool,
}

impl Default for CameraRig {
    fn default() -> Self {
        let eye = Vec3::new(0.0, 1.50, 3.25);
        let target = Vec3::new(0.0, 1.18, -0.35);
        let dir = (target - eye).normalize_or_zero();
        Self {
            mode: CameraMode::DirectorAuto,
            eye,
            target,
            fov_y_rad: 44.0f32.to_radians(),
            near: 0.05,
            far: 150.0,
            bounds_min: Vec3::new(-8.0, 0.2, -8.0),
            bounds_max: Vec3::new(8.0, 6.0, 8.0),
            free_yaw: dir.x.atan2(dir.z),
            free_pitch: dir.y.asin(),
            fly_input: Vec3::ZERO,
            fly_velocity: Vec3::ZERO,
            last_speaker: None,
            manual_override: false,
        }
    }
}

impl CameraRig {
    #[must_use]
    pub fn mode(&self) -> CameraMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: CameraMode) {
        if self.mode != mode {
            self.mode = mode;
            self.manual_override = false;
            self.sync_free_angles_from_pose();
        }
    }

    pub fn set_bounds(&mut self, min: [f32; 3], max: [f32; 3]) {
        self.bounds_min = Vec3::new(
            min[0],
            min[1].max(-0.5),
            min[2],
        );
        self.bounds_max = Vec3::new(
            max[0].max(self.bounds_min.x + 0.5),
            max[1].max(self.bounds_min.y + 1.0),
            max[2].max(self.bounds_min.z + 0.5),
        );
        if self.mode == CameraMode::FreeFly {
            self.clamp_eye_to_bounds();
        }
    }

    /// Sets an exact camera eye and target (also disables automatic repositioning until mode changes or `resume_auto` is called).
    pub fn set_eye_target(&mut self, eye: [f32; 3], target: [f32; 3]) {
        self.eye = Vec3::from_array(eye);
        self.target = Vec3::from_array(target);
        self.fly_velocity = Vec3::ZERO;
        self.manual_override = true;
        self.sync_free_angles_from_pose();
    }

    pub fn resume_auto(&mut self) {
        self.manual_override = false;
    }

    pub fn orbit(&mut self, delta_yaw: f32, delta_pitch: f32) {
        self.free_yaw += delta_yaw;
        self.free_pitch = (self.free_pitch + delta_pitch).clamp(-1.45, 1.45);
        let dist = (self.target - self.eye).length().max(0.35);
        let forward = Vec3::new(
            self.free_yaw.sin() * self.free_pitch.cos(),
            self.free_pitch.sin(),
            self.free_yaw.cos() * self.free_pitch.cos(),
        )
        .normalize();
        self.eye = self.target - forward * dist;
        self.clamp_eye_to_bounds();
    }

    pub fn pan(&mut self, delta_right: f32, delta_up: f32) {
        let forward = (self.target - self.eye).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        let delta = right * delta_right + up * delta_up;
        self.eye += delta;
        self.target += delta;
        self.clamp_eye_to_bounds();
    }

    pub fn zoom(&mut self, delta: f32) {
        let to_target = self.target - self.eye;
        let dist = to_target.length();
        if dist > 1e-4 {
            let dir = to_target / dist;
            let new_dist = (dist - delta).clamp(0.4, 25.0);
            self.eye = self.target - dir * new_dist;
            self.clamp_eye_to_bounds();
        }
    }

    /// Sets instantaneous normalized WASD/QE input (`forward`, `right`, `up`) for damped FreeFly movement.
    pub fn set_fly_input(&mut self, forward: f32, right: f32, up: f32) {
        self.fly_input = Vec3::new(right, up, forward);
    }

    pub fn update(
        &mut self,
        dt_secs: f32,
        avatar_a: [f32; 3],
        avatar_b: [f32; 3],
        speaker_index: Option<usize>,
    ) {
        let dt = dt_secs.clamp(0.0, 0.25);
        if self.manual_override && self.mode != CameraMode::FreeFly {
            return;
        }

        let pos_a = Vec3::from_array(avatar_a);
        let pos_b = Vec3::from_array(avatar_b);

        match self.mode {
            CameraMode::DirectorAuto => {
                if speaker_index.is_some() {
                    self.last_speaker = speaker_index;
                }
                let mid = 0.5 * (pos_a + pos_b);
                let ab = pos_b - pos_a;
                let dist = ab.length().max(0.8);
                let dir_ab = if dist > 0.01 {
                    Vec3::new(ab.x, 0.0, ab.z).normalize_or_zero()
                } else {
                    Vec3::X
                };
                // Enforce the 180-degree cinema line: keep camera on the scenic +Z front side
                // looking across the avatars toward the bistro table, lanterns, and skyline (-Z).
                let mut front_perp = Vec3::new(-dir_ab.z, 0.0, dir_ab.x);
                if front_perp.z < 0.0 {
                    front_perp = -front_perp;
                }

                let two_shot_dist = (dist * 1.62).clamp(2.85, 4.8);
                let speaker_dist = (dist * 1.48).clamp(2.65, 4.4);

                let (desired_eye, desired_target) = match self.last_speaker {
                    Some(0) => {
                        // Smooth front-side three-quarter dolly favoring Speaker A while keeping Speaker B & backdrop in frame
                        let eye = mid + front_perp * speaker_dist + dir_ab * 0.55 + Vec3::Y * 1.48;
                        let focus = pos_a.lerp(pos_b, 0.38) + Vec3::new(0.0, 1.22, -0.22);
                        (eye, focus)
                    }
                    Some(1) => {
                        // Symmetrical front-side three-quarter dolly favoring Speaker B (never crosses the 180-degree line!)
                        let eye = mid + front_perp * speaker_dist - dir_ab * 0.55 + Vec3::Y * 1.48;
                        let focus = pos_b.lerp(pos_a, 0.38) + Vec3::new(0.0, 1.22, -0.22);
                        (eye, focus)
                    }
                    _ => {
                        // Balanced rule-of-thirds medium two-shot framing avatars, table, and skyline
                        let eye = mid + front_perp * two_shot_dist + Vec3::Y * 1.50;
                        let focus = mid + Vec3::new(0.0, 1.18, -0.28);
                        (eye, focus)
                    }
                };

                let alpha = 1.0 - (-2.8 * dt).exp();
                self.eye = self.eye.lerp(desired_eye, alpha);
                self.target = self.target.lerp(desired_target, alpha);
            }
            CameraMode::FollowMyAgent => {
                let to_partner = (pos_b - pos_a).normalize_or_zero();
                let back = if to_partner.length_squared() > 0.01 {
                    -Vec3::new(to_partner.x, 0.0, to_partner.z).normalize()
                } else {
                    Vec3::Z
                };
                let right = Vec3::Y.cross(back).normalize_or_zero();
                let desired_eye = pos_a + back * 2.1 + right * 0.45 + Vec3::Y * 1.55;
                let desired_target = pos_a + Vec3::Y * 1.25;
                let alpha = 1.0 - (-6.0 * dt).exp();
                self.eye = self.eye.lerp(desired_eye, alpha);
                self.target = self.target.lerp(desired_target, alpha);
            }
            CameraMode::FollowPartnerAgent => {
                let to_self = (pos_a - pos_b).normalize_or_zero();
                let back = if to_self.length_squared() > 0.01 {
                    -Vec3::new(to_self.x, 0.0, to_self.z).normalize()
                } else {
                    Vec3::Z
                };
                let right = Vec3::Y.cross(back).normalize_or_zero();
                let desired_eye = pos_b + back * 2.1 + right * 0.45 + Vec3::Y * 1.55;
                let desired_target = pos_b + Vec3::Y * 1.25;
                let alpha = 1.0 - (-6.0 * dt).exp();
                self.eye = self.eye.lerp(desired_eye, alpha);
                self.target = self.target.lerp(desired_target, alpha);
            }
            CameraMode::FreeFly => {
                let forward = Vec3::new(
                    self.free_yaw.sin() * self.free_pitch.cos(),
                    self.free_pitch.sin(),
                    self.free_yaw.cos() * self.free_pitch.cos(),
                )
                .normalize();
                let right = forward.cross(Vec3::Y).normalize_or_zero();
                let fly_speed = 3.5;
                let desired_vel = (forward * self.fly_input.z
                    + right * self.fly_input.x
                    + Vec3::Y * self.fly_input.y)
                    * fly_speed;
                let damp = 1.0 - (-10.0 * dt).exp();
                self.fly_velocity = self.fly_velocity.lerp(desired_vel, damp);
                let delta = self.fly_velocity * dt;
                self.eye += delta;
                self.clamp_eye_to_bounds();
                let dist = (self.target - self.eye).length().clamp(0.5, 10.0);
                self.target = self.eye + forward * dist;
            }
        }
    }

    pub fn clamp_eye_to_bounds(&mut self) {
        self.eye = self.eye.clamp(self.bounds_min, self.bounds_max);
    }

    #[must_use]
    pub fn view_matrix(&self) -> Mat4 {
        Mat4::look_at_rh(self.eye, self.target, Vec3::Y)
    }

    #[must_use]
    pub fn proj_matrix(&self, aspect: f32) -> Mat4 {
        Mat4::perspective_rh(self.fov_y_rad, aspect.max(0.01), self.near, self.far)
    }

    #[must_use]
    pub fn view_proj_matrix(&self, aspect: f32) -> Mat4 {
        self.proj_matrix(aspect) * self.view_matrix()
    }

    /// Projects a 3D world anchor into normalized `[0..1, 0..1]` screen coordinates (top-left origin).
    #[must_use]
    pub fn project_to_screen(&self, world_pos: [f32; 3], aspect: f32) -> Option<[f32; 2]> {
        let clip = self.view_proj_matrix(aspect)
            * Vec4::new(world_pos[0], world_pos[1], world_pos[2], 1.0);
        if clip.w <= 1e-4 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        if !(0.0..=1.0).contains(&ndc.z) {
            return None;
        }
        let x = 0.5 * (ndc.x + 1.0);
        let y = 0.5 * (1.0 - ndc.y);
        Some([x, y])
    }

    fn sync_free_angles_from_pose(&mut self) {
        let dir = (self.target - self.eye).normalize_or_zero();
        if dir.length_squared() > 1e-6 {
            self.free_yaw = dir.x.atan2(dir.z);
            self.free_pitch = dir.y.clamp(-0.99, 0.99).asin();
        }
    }
}
