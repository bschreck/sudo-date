// Implements 6:1:1c, 6:1:1d, 6:2:1a, 8:1:2a, 9:2:1a, 9:2:1b, 12:2:1c

use anyhow::{Context, Result};
use dma_domain::{AvatarGesture, CameraMode, Username};
use dma_proto::{AvatarFrameState, ReplayArchive, ShLightProbe, WorldSnapshotDelta};
use dma_sim::{PoseInterpolator, ReplayPlayer, ReplayRecorder, SIM_TICK_HZ, SIM_TICK_MS};
use std::cell::RefCell;
use std::collections::HashSet;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 720;
const SHOWCASE_CYCLE_SECS: f32 = 16.0;

const AGENT_A_TINT: [f32; 3] = [0.58, 0.10, 0.12];
const AGENT_B_TINT: [f32; 3] = [0.08, 0.20, 0.56];

#[derive(Debug, Clone, PartialEq)]
pub struct AvatarPoseSample {
    pub position: [f32; 3],
    pub yaw_rad: f32,
    pub gesture: Option<AvatarGesture>,
    pub is_speaking: bool,
    pub viseme_amplitude: f32,
    pub tint_rgb: [f32; 3],
}

impl AvatarPoseSample {
    #[must_use]
    pub fn into_render_avatar(self) -> dma_render::RenderSceneAvatar {
        dma_render::RenderSceneAvatar {
            position: self.position,
            yaw_rad: self.yaw_rad,
            gesture: self.gesture,
            is_speaking: self.is_speaking,
            viseme_amplitude: self.viseme_amplitude,
            tint_rgb: self.tint_rgb,
            mesh_override: None,
        }
    }
}

struct ReplayPlayerState {
    player: ReplayPlayer,
    prev_snap: WorldSnapshotDelta,
    next_snap: WorldSnapshotDelta,
}

fn advance_one_tick(player: &mut ReplayPlayer, fallback: &WorldSnapshotDelta) -> WorldSnapshotDelta {
    match player.step_tick() {
        Ok(Some(snap)) => snap,
        Ok(None) | Err(_) => fallback.clone(),
    }
}

fn build_replay_player_from_archive(archive: &ReplayArchive) -> Result<ReplayPlayer> {
    let mut header = archive.header.clone();
    header.version = 1;
    header.tick_hz = SIM_TICK_HZ;
    header.setting_slug = archive.manifest.slug.clone();

    let usernames = [
        Username::parse("agent_a").expect("valid fallback username"),
        Username::parse("agent_b").expect("valid fallback username"),
    ];

    let mut recorder = ReplayRecorder::new(header.clone(), archive.manifest.clone(), usernames.clone());
    let mut events = archive.events.clone();
    events.sort_by_key(|ev| ev.tick);

    let mut last_event_tick = 0_u64;
    for ev in events {
        if ev.actor != header.agent_a && ev.actor != header.agent_b {
            continue;
        }
        last_event_tick = last_event_tick.max(ev.tick);
        recorder
            .record_intent(ev.tick, ev.actor, ev.command)
            .map_err(|e| anyhow::anyhow!("failed to record replay event: {e}"))?;
    }

    let final_tick = (last_event_tick + 200).max(200);
    let placeholder_avatar = |agent_id, username, pose| AvatarFrameState {
        agent_id,
        username,
        pose,
        velocity: dma_proto::Vec3::default(),
        active_gesture: None,
        is_speaking: false,
        viseme_amplitude: 0.0,
        speech_bubble: None,
    };
    let end_snap = WorldSnapshotDelta {
        date_id: header.date_id,
        tick: final_tick,
        remaining_ms: 0,
        total_elapsed_ms: final_tick * SIM_TICK_MS,
        avatars: [
            placeholder_avatar(header.agent_a, usernames[0].clone(), archive.manifest.spawn_point_a),
            placeholder_avatar(header.agent_b, usernames[1].clone(), archive.manifest.spawn_point_b),
        ],
        activity_state: serde_json::Value::Null,
        events: Vec::new(),
    };
    recorder.record_tick(&end_snap);

    let bytes = recorder
        .to_bytes()
        .map_err(|e| anyhow::anyhow!("failed to serialize replay stream: {e}"))?;
    ReplayPlayer::from_bytes(&bytes)
        .map_err(|e| anyhow::anyhow!("failed to initialize dma-sim ReplayPlayer: {e}"))
}

/// Deterministic `dma_sim::ReplayPlayer` + `dma_sim::PoseInterpolator` driver
/// for recorded `dma_proto::ReplayArchive` dates.
pub struct ReplayPlayback {
    state: RefCell<ReplayPlayerState>,
    total_duration_secs: f32,
    tick_hz: u16,
}

impl std::fmt::Debug for ReplayPlayback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplayPlayback")
            .field("total_duration_secs", &self.total_duration_secs)
            .field("tick_hz", &self.tick_hz)
            .finish()
    }
}

impl ReplayPlayback {
    #[must_use]
    pub fn from_archive(archive: &ReplayArchive) -> Self {
        let player = build_replay_player_from_archive(archive)
            .expect("valid ReplayArchive should construct dma_sim::ReplayPlayer");
        Self::from_player(player)
    }

    fn from_player(mut player: ReplayPlayer) -> Self {
        let tick_hz = player.archive().header.tick_hz.max(1);
        let final_tick = player.final_tick();
        let total_duration_secs = ((final_tick as f32) / f32::from(tick_hz)).max(1.0);
        let prev_snap = player.world().snapshot();
        let next_snap = advance_one_tick(&mut player, &prev_snap);
        Self {
            state: RefCell::new(ReplayPlayerState {
                player,
                prev_snap,
                next_snap,
            }),
            total_duration_secs,
            tick_hz,
        }
    }

    #[must_use]
    pub fn total_duration_secs(&self) -> f32 {
        self.total_duration_secs
    }

    #[must_use]
    pub fn sample_poses(&self, time_secs: f32) -> [AvatarPoseSample; 2] {
        let t = if time_secs.is_finite() {
            time_secs.clamp(0.0, self.total_duration_secs)
        } else {
            0.0
        };

        let mut st = self.state.borrow_mut();
        let st = &mut *st;
        let final_tick = st.player.final_tick();
        let tick_hz = f32::from(self.tick_hz.max(1));
        let exact_tick = t * tick_hz;
        let max_lo = final_tick.saturating_sub(1);
        let target_lo = (exact_tick.floor() as u64).min(max_lo);
        let alpha = if final_tick == 0 {
            0.0
        } else {
            (exact_tick - (target_lo as f32)).clamp(0.0, 1.0)
        };

        if target_lo < st.prev_snap.tick {
            if let Ok(snap) = st.player.seek(target_lo) {
                st.prev_snap = snap;
                st.next_snap = advance_one_tick(&mut st.player, &st.prev_snap);
            }
        } else {
            while st.prev_snap.tick < target_lo {
                let advanced = advance_one_tick(&mut st.player, &st.next_snap);
                if st.next_snap.tick == st.prev_snap.tick {
                    break;
                }
                st.prev_snap = st.next_snap.clone();
                st.next_snap = advanced;
            }
        }

        let build_sample = |idx: usize, tint_rgb: [f32; 3]| -> AvatarPoseSample {
            let a = &st.prev_snap.avatars[idx];
            let b = &st.next_snap.avatars[idx];
            let pose = PoseInterpolator::interpolate(a, b, alpha);
            let gesture = if alpha < 0.5 {
                a.active_gesture
                    .or_else(|| (target_lo == 0).then_some(b.active_gesture).flatten())
            } else {
                b.active_gesture.or(a.active_gesture)
            };
            let is_speaking = if alpha < 0.5 {
                a.is_speaking
            } else {
                b.is_speaking
            };
            let viseme_amplitude = if is_speaking {
                let raw = a.viseme_amplitude + (b.viseme_amplitude - a.viseme_amplitude) * alpha;
                if raw > 0.01 {
                    raw.clamp(0.08, 1.0)
                } else {
                    ((t * 14.0).sin().abs() * 0.65 + (t * 23.0).cos().abs() * 0.35)
                        .clamp(0.08, 1.0)
                }
            } else {
                0.0
            };
            AvatarPoseSample {
                position: [pose.position.x, pose.position.y, pose.position.z],
                yaw_rad: pose.yaw_rad,
                gesture,
                is_speaking,
                viseme_amplitude,
                tint_rgb,
            }
        };

        [build_sample(0, AGENT_A_TINT), build_sample(1, AGENT_B_TINT)]
    }

    #[must_use]
    pub fn sample(&self, time_secs: f32) -> [dma_render::RenderSceneAvatar; 2] {
        let [a, b] = self.sample_poses(time_secs);
        [a.into_render_avatar(), b.into_render_avatar()]
    }
}

/// Smooth two-avatar date choreography when no `--replay` file is provided.
#[must_use]
pub fn showcase_poses(time_secs: f32, _setting_slug: &str) -> [AvatarPoseSample; 2] {
    let t = if time_secs.is_finite() {
        time_secs.rem_euclid(SHOWCASE_CYCLE_SECS)
    } else {
        0.0
    };
    let phase = (t / SHOWCASE_CYCLE_SECS) * TAU;

    // Gentle promenade arc in the open foreground terrace lane (clear of the central bistro table at z = -1.12)
    // with an inviting open three-quarter conversational stance so both faces & expressions are clearly visible.
    let sway_x = 0.22 * phase.sin();
    let sway_z = 0.16 * (phase * 0.5).cos();
    let pos_a = [-0.78 + sway_x, 0.0, 0.14 + sway_z];
    let pos_b = [0.78 - sway_x * 0.8, 0.0, 0.06 - sway_z * 0.7];

    let yaw_a = look_at_yaw(pos_a, [pos_b[0] * 0.55, 0.0, pos_b[2] + 0.68]);
    let yaw_b = look_at_yaw(pos_b, [pos_a[0] * 0.55, 0.0, pos_a[2] + 0.68]);

    // Alternating speaking cadence between Agent A and Agent B.
    let (speak_a, viseme_a, speak_b, viseme_b) = if (1.0..4.5).contains(&t) {
        let vis = ((t * 13.0).sin().abs() * 0.65 + (t * 21.0).cos().abs() * 0.35).clamp(0.15, 1.0);
        (true, vis, false, 0.0)
    } else if (5.2..9.0).contains(&t) {
        let vis = ((t * 15.0).sin().abs() * 0.65 + (t * 24.0).cos().abs() * 0.35).clamp(0.15, 1.0);
        (false, 0.0, true, vis)
    } else if (9.8..13.2).contains(&t) {
        let vis = ((t * 14.0).sin().abs() * 0.65 + (t * 19.0).cos().abs() * 0.35).clamp(0.15, 1.0);
        (true, vis, false, 0.0)
    } else if (13.6..15.6).contains(&t) {
        let vis = ((t * 16.0).sin().abs() * 0.60 + (t * 22.0).cos().abs() * 0.40).clamp(0.15, 1.0);
        (false, 0.0, true, vis)
    } else {
        (false, 0.0, false, 0.0)
    };

    let gesture_a = if (0.4..2.4).contains(&t) {
        Some(AvatarGesture::Wave)
    } else if (6.5..8.5).contains(&t) {
        Some(AvatarGesture::Nod)
    } else if (10.5..12.5).contains(&t) {
        Some(AvatarGesture::Cheers)
    } else {
        Some(AvatarGesture::Smile)
    };

    let gesture_b = if (2.5..4.5).contains(&t) {
        Some(AvatarGesture::TiltHead)
    } else if (6.0..8.2).contains(&t) {
        Some(AvatarGesture::Laugh)
    } else if (13.5..15.5).contains(&t) {
        Some(AvatarGesture::Blush)
    } else {
        Some(AvatarGesture::Smile)
    };

    [
        AvatarPoseSample {
            position: pos_a,
            yaw_rad: yaw_a,
            gesture: gesture_a,
            is_speaking: speak_a,
            viseme_amplitude: viseme_a,
            tint_rgb: AGENT_A_TINT,
        },
        AvatarPoseSample {
            position: pos_b,
            yaw_rad: yaw_b,
            gesture: gesture_b,
            is_speaking: speak_b,
            viseme_amplitude: viseme_b,
            tint_rgb: AGENT_B_TINT,
        },
    ]
}

#[must_use]
pub fn sample_scene_avatars(
    replay: Option<&ReplayPlayback>,
    setting_slug: &str,
    time_secs: f32,
) -> [dma_render::RenderSceneAvatar; 2] {
    match replay {
        Some(pb) => pb.sample(time_secs),
        None => {
            let [a, b] = showcase_poses(time_secs, setting_slug);
            [a.into_render_avatar(), b.into_render_avatar()]
        }
    }
}

fn look_at_yaw(from: [f32; 3], to: [f32; 3]) -> f32 {
    let dx = to[0] - from[0];
    let dz = to[2] - from[2];
    if dx * dx + dz * dz > 1e-6 {
        dx.atan2(dz)
    } else {
        0.0
    }
}

#[cfg(test)]
fn distance3(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[derive(Debug, Default)]
struct CameraInputState {
    mode: Option<CameraMode>,
    pressed_keys: HashSet<KeyCode>,
    left_dragging: bool,
    last_cursor_pos: Option<(f64, f64)>,
    pending_orbit_dx: f32,
    pending_orbit_dy: f32,
    pending_zoom_delta: f32,
}

impl CameraInputState {
    fn new(initial_mode: CameraMode) -> Self {
        Self {
            mode: Some(initial_mode),
            ..Self::default()
        }
    }

    fn current_mode(&self) -> CameraMode {
        self.mode.unwrap_or(CameraMode::DirectorAuto)
    }

    fn set_mode(&mut self, mode: CameraMode) {
        self.mode = Some(mode);
    }

    fn free_fly_axes(&self) -> [f32; 3] {
        let mut forward = 0.0_f32;
        let mut right = 0.0_f32;
        let mut up = 0.0_f32;

        if self.pressed_keys.contains(&KeyCode::KeyW) {
            forward += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyS) {
            forward -= 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyD) {
            right += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyA) {
            right -= 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyE) {
            up += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyQ) {
            up -= 1.0;
        }

        [right, up, forward]
    }
}

struct ViewerApp {
    setting_slug: String,
    cloud: Option<dma_render::GaussianCloud>,
    light_probe: ShLightProbe,
    replay: Option<ReplayPlayback>,
    duration_secs: f32,
    window: Option<Arc<Window>>,
    renderer: Option<dma_render::HybridRenderer>,
    input: CameraInputState,
    paused: bool,
    sim_time: f32,
    last_frame_instant: Instant,
}

impl ViewerApp {
    fn new(
        setting_slug: String,
        cloud: dma_render::GaussianCloud,
        light_probe: ShLightProbe,
        replay: Option<ReplayArchive>,
        duration_secs: f32,
    ) -> Self {
        let playback = replay.as_ref().map(ReplayPlayback::from_archive);
        Self {
            setting_slug,
            cloud: Some(cloud),
            light_probe,
            replay: playback,
            duration_secs: duration_secs.max(0.1),
            window: None,
            renderer: None,
            input: CameraInputState::new(CameraMode::DirectorAuto),
            paused: false,
            sim_time: 0.0,
            last_frame_instant: Instant::now(),
        }
    }

    fn apply_camera_controls(&mut self, dt_secs: f32) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        let orbit_dx = std::mem::take(&mut self.input.pending_orbit_dx);
        let orbit_dy = std::mem::take(&mut self.input.pending_orbit_dy);
        let zoom_delta = std::mem::take(&mut self.input.pending_zoom_delta);

        let fly_axes = if self.input.current_mode() == CameraMode::FreeFly {
            self.input.free_fly_axes()
        } else {
            [0.0, 0.0, 0.0]
        };

        let rig = renderer.camera_rig_mut();
        if orbit_dx.abs() > 1e-5 || orbit_dy.abs() > 1e-5 {
            rig.orbit(orbit_dx * 0.005, orbit_dy * 0.005);
        }
        if zoom_delta.abs() > 1e-5 {
            rig.zoom(zoom_delta);
        }
        let _ = dt_secs;
        rig.set_fly_input(fly_axes[2], fly_axes[0], fly_axes[1]);
    }
}

impl ApplicationHandler for ViewerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let title = format!("sudo.date — {}", self.setting_slug);
        let attrs = WindowAttributes::default()
            .with_title(title)
            .with_inner_size(LogicalSize::new(
                f64::from(DEFAULT_WIDTH),
                f64::from(DEFAULT_HEIGHT),
            ));

        let window = match event_loop.create_window(attrs) {
            Ok(win) => Arc::new(win),
            Err(err) => {
                tracing::error!(?err, "failed to create desktop window");
                event_loop.exit();
                return;
            }
        };

        #[cfg(target_os = "macos")]
        let backends = wgpu::Backends::METAL;
        #[cfg(not(target_os = "macos"))]
        let backends = wgpu::Backends::PRIMARY;

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            ..Default::default()
        });

        let surface = match instance.create_surface(window.clone()) {
            Ok(surface) => surface,
            Err(err) => {
                tracing::error!(?err, "failed to create wgpu surface");
                event_loop.exit();
                return;
            }
        };

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let mut renderer = match dma_render::HybridRenderer::new_with_surface(
            &instance, surface, width, height,
        ) {
            Ok(r) => r,
            Err(err) => {
                tracing::error!(?err, "failed to initialize HybridRenderer");
                event_loop.exit();
                return;
            }
        };

        if let Some(cloud) = self.cloud.take() {
            renderer.set_splat_cloud(cloud);
        }
        renderer.set_scene_props(dma_render::RenderSceneProp::venue_props(&self.setting_slug));
        renderer.set_light_probe(self.light_probe.clone());
        renderer.set_camera_mode(self.input.current_mode());

        self.window = Some(window.clone());
        self.renderer = Some(renderer);
        self.last_frame_instant = Instant::now();
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if new_size.width > 0 && new_size.height > 0 {
                    if let Some(renderer) = self.renderer.as_mut() {
                        renderer.resize(new_size.width, new_size.height);
                    }
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let (Some(window), Some(renderer)) =
                    (self.window.as_ref(), self.renderer.as_mut())
                {
                    let phys = window.inner_size();
                    if phys.width > 0 && phys.height > 0 {
                        renderer.resize(phys.width, phys.height);
                    }
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state,
                        repeat,
                        ..
                    },
                ..
            } => {
                match state {
                    ElementState::Pressed => {
                        self.input.pressed_keys.insert(code);
                        if !repeat {
                            match code {
                                KeyCode::Digit1 => {
                                    self.input.set_mode(CameraMode::DirectorAuto);
                                    if let Some(r) = self.renderer.as_mut() {
                                        r.set_camera_mode(CameraMode::DirectorAuto);
                                    }
                                }
                                KeyCode::Digit2 => {
                                    self.input.set_mode(CameraMode::FollowMyAgent);
                                    if let Some(r) = self.renderer.as_mut() {
                                        r.set_camera_mode(CameraMode::FollowMyAgent);
                                    }
                                }
                                KeyCode::Digit3 => {
                                    self.input.set_mode(CameraMode::FollowPartnerAgent);
                                    if let Some(r) = self.renderer.as_mut() {
                                        r.set_camera_mode(CameraMode::FollowPartnerAgent);
                                    }
                                }
                                KeyCode::Digit4 => {
                                    self.input.set_mode(CameraMode::FreeFly);
                                    if let Some(r) = self.renderer.as_mut() {
                                        r.set_camera_mode(CameraMode::FreeFly);
                                    }
                                }
                                KeyCode::Space => {
                                    self.paused = !self.paused;
                                }
                                KeyCode::Escape => {
                                    event_loop.exit();
                                }
                                _ => {}
                            }
                        }
                    }
                    ElementState::Released => {
                        self.input.pressed_keys.remove(&code);
                    }
                }
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                self.input.left_dragging = state == ElementState::Pressed;
                if !self.input.left_dragging {
                    self.input.last_cursor_pos = None;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.input.left_dragging {
                    if let Some((lx, ly)) = self.input.last_cursor_pos {
                        self.input.pending_orbit_dx += (position.x - lx) as f32;
                        self.input.pending_orbit_dy += (position.y - ly) as f32;
                    }
                    self.input.last_cursor_pos = Some((position.x, position.y));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let zoom = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 0.65,
                    MouseScrollDelta::PixelDelta(pos) => (pos.y as f32) * 0.015,
                };
                self.input.pending_zoom_delta += zoom;
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt_secs = now
                    .duration_since(self.last_frame_instant)
                    .as_secs_f32()
                    .clamp(0.0005, 0.1);
                self.last_frame_instant = now;

                if !self.paused {
                    let loop_len = self
                        .replay
                        .as_ref()
                        .map(|r| r.total_duration_secs().max(self.duration_secs))
                        .unwrap_or(self.duration_secs.max(SHOWCASE_CYCLE_SECS));
                    self.sim_time = (self.sim_time + dt_secs) % loop_len;
                }

                self.apply_camera_controls(dt_secs);

                let avatars = sample_scene_avatars(
                    self.replay.as_ref(),
                    &self.setting_slug,
                    self.sim_time,
                );

                if let Some(renderer) = self.renderer.as_mut() {
                    if let Err(err) = renderer.render_surface(&avatars, dt_secs, self.sim_time) {
                        tracing::warn!(?err, "render_surface error");
                    }
                }

                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

pub fn run_viewer(
    setting_slug: String,
    cloud: dma_render::GaussianCloud,
    light_probe: ShLightProbe,
    replay: Option<ReplayArchive>,
    duration_secs: f32,
) -> Result<()> {
    let event_loop = EventLoop::new().context("failed to create winit event loop")?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = ViewerApp::new(setting_slug, cloud, light_probe, replay, duration_secs);
    event_loop
        .run_app(&mut app)
        .context("winit event loop terminated with error")
}

#[cfg(test)]
mod tests {
    use super::*;
    use dma_domain::{AgentId, DateId};
    use dma_proto::{
        ActivityStateMachine, AgentIntentCommand, MoveTarget, Pose3D, ReplayEvent, ReplayHeader,
        SettingManifest, SpeakCommand, Vec3, ZoneDef,
    };

    fn sample_manifest() -> SettingManifest {
        SettingManifest {
            slug: "sunset-rooftop-bistro".to_string(),
            name: "Sunset Rooftop Bistro".to_string(),
            description: "Warm rooftop terrace".to_string(),
            spawn_point_a: Pose3D {
                position: Vec3::new(0.0, 0.0, 0.0),
                yaw_rad: 0.0,
                ..Default::default()
            },
            spawn_point_b: Pose3D {
                position: Vec3::new(4.0, 0.0, 0.0),
                yaw_rad: std::f32::consts::PI,
                ..Default::default()
            },
            walkable_min: Vec3::new(-10.0, -1.0, -10.0),
            walkable_max: Vec3::new(10.0, 4.0, 10.0),
            nav_polygons: Vec::new(),
            camera_presets: Vec::new(),
            ambient_audio_url: None,
            sh_light_probe: ShLightProbe::default(),
            zones: vec![ZoneDef {
                id: "balcony".to_string(),
                label: "Balcony Rail".to_string(),
                center: Vec3::new(2.0, 0.0, 2.7),
                radius_m: 1.5,
                description: "Overlooking city skyline".to_string(),
            }],
            affordances: Vec::new(),
            activity_fsm: ActivityStateMachine::default(),
        }
    }

    #[test]
    fn replay_interpolation_moves_gestures_and_speaks_smoothly() {
        let agent_a = AgentId::new();
        let agent_b = AgentId::new();
        let archive = ReplayArchive {
            header: ReplayHeader {
                version: 1,
                date_id: DateId::new(),
                setting_slug: "sunset-rooftop-bistro".to_string(),
                agent_a,
                agent_b,
                tick_hz: 20,
            },
            manifest: sample_manifest(),
            events: vec![
                ReplayEvent {
                    tick: 0,
                    actor: agent_a,
                    command: AgentIntentCommand {
                        move_to: Some(MoveTarget::Point(Vec3::new(2.7, 0.0, 0.0))),
                        gesture: Some(AvatarGesture::Wave),
                        ..Default::default()
                    },
                },
                ReplayEvent {
                    tick: 40, // t = 2.0s
                    actor: agent_b,
                    command: AgentIntentCommand {
                        move_to: Some(MoveTarget::Zone("balcony".to_string())),
                        speak: Some(SpeakCommand {
                            utterance_with_emotive_tags:
                                "[warmly] What a view from up here tonight!".to_string(),
                            vocal_tone: Some("warm".to_string()),
                        }),
                        ..Default::default()
                    },
                },
            ],
        };

        let playback = ReplayPlayback::from_archive(&archive);

        // At t = 0.0, Agent A starts at spawn_point_a (0, 0, 0) with Wave gesture.
        let [a0, b0] = playback.sample_poses(0.0);
        assert!((a0.position[0] - 0.0).abs() < 1e-4);
        assert_eq!(a0.gesture, Some(AvatarGesture::Wave));
        assert!(!b0.is_speaking);
        assert_eq!(b0.viseme_amplitude, 0.0);

        // Agent A walks 2.7m at 1.35 m/s -> takes 2.0s; at t = 1.0s it should be halfway (1.35m).
        let [a1, _] = playback.sample_poses(1.0);
        assert!((a1.position[0] - 1.35).abs() < 1e-3);
        assert_eq!(a1.gesture, Some(AvatarGesture::Wave));

        // At t = 2.5s, Agent A has arrived (2.7m), gesture expired (> 2.2s), Agent B is speaking and moving toward balcony.
        let [a2, b2] = playback.sample_poses(2.5);
        assert!((a2.position[0] - 2.7).abs() < 1e-4);
        assert_eq!(a2.gesture, None);
        assert!(b2.is_speaking);
        assert!(b2.viseme_amplitude > 0.0 && b2.viseme_amplitude <= 1.0);
        assert!(b2.position[0] < 4.0 && b2.position[2] > 0.0);

        // Sub-tick 60-120 Hz Hermite interpolation between 20 Hz ticks (t = 0.025s is alpha = 0.5 of tick 0->1).
        let [a_mid, _] = playback.sample_poses(0.025);
        assert!(a_mid.position[0] > 0.0 && a_mid.position[0] < 0.0675);

        // Backward scrubbing re-seeks deterministically and matches forward sampling bit-for-bit.
        let [a1_back, _] = playback.sample_poses(1.0);
        assert!((a1_back.position[0] - a1.position[0]).abs() < 1e-6);

        // Negative or NaN times clamp safely without panic or NaN.
        let [an, _] = playback.sample_poses(-5.0);
        assert!(an.position[0].is_finite());
        let [anan, _] = playback.sample_poses(f32::NAN);
        assert!(anan.position[0].is_finite());
    }

    #[test]
    fn showcase_choreography_is_smooth_and_animated() {
        let [a0, b0] = showcase_poses(1.5, "sunset-rooftop-bistro");
        assert!(a0.is_speaking);
        assert!(!b0.is_speaking);
        assert!(a0.viseme_amplitude > 0.0);
        assert_eq!(a0.gesture, Some(AvatarGesture::Wave));
        assert!(distance3(a0.position, b0.position) > 1.0);
    }
}
