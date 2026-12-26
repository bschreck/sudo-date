// Implements 5:2:1a, 5:2:1b, 5:3:1a, 5:3:1b, 5:3:1c

use dma_domain::SettingId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    #[must_use]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Quat4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Default for Quat4 {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Pose3D {
    pub position: Vec3,
    pub rotation: Quat4,
    pub yaw_rad: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CameraPreset {
    pub id: String,
    pub label: String,
    pub eye: Vec3,
    pub target: Vec3,
    pub fov_deg: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ShLightProbe {
    pub ambient_rgb: [f32; 3],
    pub key_dir: [f32; 3],
    pub key_rgb: [f32; 3],
    pub fill_rgb: [f32; 3],
}

impl Default for ShLightProbe {
    fn default() -> Self {
        Self {
            ambient_rgb: [0.38, 0.33, 0.42],
            key_dir: [0.42, 0.64, 0.64],
            key_rgb: [1.08, 0.88, 0.70],
            fill_rgb: [0.38, 0.48, 0.76],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ZoneDef {
    pub id: String,
    pub label: String,
    pub center: Vec3,
    pub radius_m: f32,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AffordanceActionDef {
    pub action_name: String,
    pub label: String,
    pub params_schema: serde_json::Value,
    pub cooldown_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AffordanceDef {
    pub id: String,
    pub label: String,
    pub anchor_position: Vec3,
    pub interaction_radius_m: f32,
    pub prop_glb_uri: Option<String>,
    pub allowed_actions: Vec<AffordanceActionDef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FsmTransitionRule {
    pub affordance_id: String,
    pub action_name: String,
    pub required_state: Option<String>,
    pub next_state: String,
    pub event_description: String,
    pub requires_both_within_m: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActivityStateMachine {
    pub initial_state: String,
    pub initial_vars: BTreeMap<String, serde_json::Value>,
    pub transitions: Vec<FsmTransitionRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SettingManifest {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub spawn_point_a: Pose3D,
    pub spawn_point_b: Pose3D,
    pub walkable_min: Vec3,
    pub walkable_max: Vec3,
    pub nav_polygons: Vec<Vec<Vec3>>,
    pub camera_presets: Vec<CameraPreset>,
    pub ambient_audio_url: Option<String>,
    pub sh_light_probe: ShLightProbe,
    pub zones: Vec<ZoneDef>,
    pub affordances: Vec<AffordanceDef>,
    pub activity_fsm: ActivityStateMachine,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SettingSummary {
    pub setting_id: SettingId,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub is_builtin: bool,
    pub splat_cdn_url: String,
    pub splat_format: String,
    pub gaussian_count: u32,
    pub manifest: SettingManifest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AffordanceView {
    pub id: String,
    pub label: String,
    pub anchor_position: Vec3,
    pub distance_m: f32,
    pub in_range: bool,
    pub allowed_actions: Vec<String>,
}
