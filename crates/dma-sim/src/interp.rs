// Implements 6:1:1d
use crate::world::{v, wire};
use dma_proto::{AvatarFrameState, Pose3D, Quat4};
use glam::Quat;

pub struct PoseInterpolator;
impl PoseInterpolator {
    /// Cubic Hermite translation with velocities in meters/second and shortest-path slerp.
    pub fn interpolate(a: &AvatarFrameState, b: &AvatarFrameState, alpha: f32) -> Pose3D {
        Self::between(a.pose, a.velocity, b.pose, b.velocity, alpha, 0.05)
    }
    pub fn between(
        a: Pose3D,
        velocity_a: dma_proto::Vec3,
        b: Pose3D,
        velocity_b: dma_proto::Vec3,
        alpha: f32,
        interval_secs: f32,
    ) -> Pose3D {
        let t = if alpha.is_finite() {
            alpha.clamp(0., 1.)
        } else {
            0.
        };
        if t == 0. {
            return a;
        }
        if t == 1. {
            return b;
        }
        let t2 = t * t;
        let t3 = t2 * t;
        let position = v(a.position) * (2. * t3 - 3. * t2 + 1.)
            + v(velocity_a) * (t3 - 2. * t2 + t) * interval_secs
            + v(b.position) * (-2. * t3 + 3. * t2)
            + v(velocity_b) * (t3 - t2) * interval_secs;
        let q = |p: Quat4| {
            let q = Quat::from_xyzw(p.x, p.y, p.z, p.w);
            if q.is_finite() && q.length_squared() > 1e-8 {
                q.normalize()
            } else {
                Quat::IDENTITY
            }
        };
        let rotation = q(a.rotation).slerp(q(b.rotation), t).normalize();
        let yaw_delta = (b.yaw_rad - a.yaw_rad + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        Pose3D {
            position: wire(position),
            rotation: Quat4 {
                x: rotation.x,
                y: rotation.y,
                z: rotation.z,
                w: rotation.w,
            },
            yaw_rad: a.yaw_rad + yaw_delta * t,
        }
    }
}
