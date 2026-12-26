// Implements 6:1:1a, 6:1:1b, 5:3:1a, 5:3:1b, 5:3:1c, 3:3:1b
use crate::{SIM_TICK_MS, WALK_SPEED_MPS};
use dma_domain::{AgentId, DateId, EmotiveMarkupParser, SettingId, Username};
use dma_proto::*;
use glam::{Quat, Vec3 as V};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SimError {
    #[error("invalid setting manifest geometry or references")]
    InvalidManifest,
    #[error("agent is not a participant")]
    UnknownAgent,
    #[error("unknown movement target")]
    UnknownTarget,
    #[error("position must be finite and walkable")]
    InvalidPosition,
    #[error("unknown affordance or action")]
    UnknownAction,
    #[error("affordance is out of range")]
    OutOfRange,
    #[error("action is cooling down")]
    Cooldown,
    #[error("activity requirements are not satisfied")]
    InvalidState,
    #[error("action parameters do not match the declared schema")]
    InvalidParams,
    #[error("invalid spoken utterance")]
    InvalidSpeech,
}
pub(crate) fn v(p: Vec3) -> V {
    V::new(p.x, p.y, p.z)
}
pub(crate) fn wire(p: V) -> Vec3 {
    Vec3::new(p.x, p.y, p.z)
}

#[derive(Clone)]
pub struct WorldInstance {
    date_id: DateId,
    manifest: SettingManifest,
    avatars: [AvatarFrameState; 2],
    targets: [Option<V>; 2],
    gaze: [Option<V>; 2],
    tick: u64,
    scheduled_ms: u64,
    events: Vec<DateWorldEvent>,
    recent_events: Vec<DateWorldEvent>,
    state: String,
    vars: BTreeMap<String, serde_json::Value>,
    cooldowns: BTreeMap<(usize, String, String), u64>,
    gesture_until: [u64; 2],
    speech_until: [u64; 2],
    seq: u64,
}
impl WorldInstance {
    pub fn new(
        date_id: DateId,
        agent_a_id: AgentId,
        agent_a_user: Username,
        agent_b_id: AgentId,
        agent_b_user: Username,
        manifest: SettingManifest,
    ) -> Self {
        let avatar = |agent_id, username, pose| AvatarFrameState {
            agent_id,
            username,
            pose,
            velocity: Vec3::default(),
            active_gesture: None,
            is_speaking: false,
            viseme_amplitude: 0.,
            speech_bubble: None,
        };
        Self {
            date_id,
            avatars: [
                avatar(agent_a_id, agent_a_user, manifest.spawn_point_a),
                avatar(agent_b_id, agent_b_user, manifest.spawn_point_b),
            ],
            targets: [None; 2],
            gaze: [None; 2],
            tick: 0,
            scheduled_ms: 300_000,
            events: vec![],
            recent_events: vec![],
            state: manifest.activity_fsm.initial_state.clone(),
            vars: manifest.activity_fsm.initial_vars.clone(),
            manifest,
            cooldowns: BTreeMap::new(),
            gesture_until: [0; 2],
            speech_until: [0; 2],
            seq: 0,
        }
    }
    fn index(&self, id: AgentId) -> Result<usize, SimError> {
        self.avatars
            .iter()
            .position(|a| a.agent_id == id)
            .ok_or(SimError::UnknownAgent)
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn manifest(&self) -> &SettingManifest {
        &self.manifest
    }
    pub fn set_scheduled_duration_ms(&mut self, ms: u64) {
        self.scheduled_ms = ms;
    }
    fn activity(&self) -> serde_json::Value {
        serde_json::json!({"state":self.state,"vars":self.vars})
    }
    pub fn snapshot(&self) -> WorldSnapshotDelta {
        WorldSnapshotDelta {
            date_id: self.date_id,
            tick: self.tick,
            remaining_ms: self.scheduled_ms.saturating_sub(self.tick * SIM_TICK_MS),
            total_elapsed_ms: self.tick * SIM_TICK_MS,
            avatars: self.avatars.clone(),
            activity_state: self.activity(),
            events: self.recent_events.clone(),
        }
    }
    fn walkable(&self, p: V) -> bool {
        if !p.is_finite() {
            return false;
        }
        let min = v(self.manifest.walkable_min);
        let max = v(self.manifest.walkable_max);
        if p.x < min.x || p.x > max.x || p.z < min.z || p.z > max.z || p.y < min.y || p.y > max.y {
            return false;
        }
        self.manifest.nav_polygons.is_empty()
            || self
                .manifest
                .nav_polygons
                .iter()
                .any(|poly| in_polygon(p, poly))
    }
    fn target(&self, target: &MoveTarget) -> Result<V, SimError> {
        let p = match target {
            MoveTarget::Point(p) => *p,
            MoveTarget::Zone(id) => self
                .manifest
                .zones
                .iter()
                .find(|z| z.id == *id)
                .map(|z| z.center)
                .ok_or(SimError::UnknownTarget)?,
            MoveTarget::Affordance(id) => self
                .manifest
                .affordances
                .iter()
                .find(|a| a.id == *id)
                .map(|a| a.anchor_position)
                .ok_or(SimError::UnknownTarget)?,
        };
        if !v(self.manifest.walkable_min).is_finite()
            || !v(self.manifest.walkable_max).is_finite()
            || !v(self.manifest.walkable_min)
                .cmple(v(self.manifest.walkable_max))
                .all()
        {
            return Err(SimError::InvalidManifest);
        }
        let mut point = v(p);
        if !point.is_finite() {
            return Err(SimError::InvalidPosition);
        }
        point = point.clamp(v(self.manifest.walkable_min), v(self.manifest.walkable_max));
        if self.walkable(point) {
            return Ok(point);
        }
        let mut nearest = None;
        let mut distance = f32::INFINITY;
        for poly in &self.manifest.nav_polygons {
            for j in 0..poly.len() {
                let a = v(poly[j]);
                let b = v(poly[(j + 1) % poly.len()]);
                let d = b - a;
                let q = a + d * ((point - a).dot(d) / d.length_squared().max(1e-10)).clamp(0., 1.);
                let dist = q.distance_squared(point);
                if self.walkable(q) && dist < distance {
                    nearest = Some(q);
                    distance = dist;
                }
            }
        }
        nearest.ok_or(SimError::InvalidPosition)
    }
    /// Validates the entire command before committing any effects.
    pub fn apply_intent(&mut self, id: AgentId, cmd: AgentIntentCommand) -> Result<(), SimError> {
        let i = self.index(id)?;
        let target = cmd.move_to.as_ref().map(|t| self.target(t)).transpose()?;
        let speech = cmd
            .speak
            .as_ref()
            .map(|s| {
                EmotiveMarkupParser::parse(&s.utterance_with_emotive_tags)
                    .map_err(|_| SimError::InvalidSpeech)
            })
            .transpose()?;
        let mut transition = None;
        let mut cooldown = None;
        if let Some(interact) = &cmd.interact {
            let a = self
                .manifest
                .affordances
                .iter()
                .find(|a| a.id == interact.affordance_id)
                .ok_or(SimError::UnknownAction)?;
            let action = a
                .allowed_actions
                .iter()
                .find(|a| a.action_name == interact.action_name)
                .ok_or(SimError::UnknownAction)?;
            // Capsule/ball intersection supplies deterministic trigger-volume testing.
            let capsule = parry3d::shape::Capsule::new_y(0.55, 0.3);
            let ball = parry3d::shape::Ball::new(a.interaction_radius_m);
            let p = v(self.avatars[i].pose.position);
            let q = v(a.anchor_position);
            let hit = parry3d::query::intersection_test(
                &nalgebra::Isometry3::translation(p.x, p.y + 0.85, p.z),
                &capsule,
                &nalgebra::Isometry3::translation(q.x, q.y + 0.85, q.z),
                &ball,
            )
            .unwrap_or(false);
            if !hit || p.distance(q) > a.interaction_radius_m {
                return Err(SimError::OutOfRange);
            }
            let key = (i, a.id.clone(), action.action_name.clone());
            if self
                .cooldowns
                .get(&key)
                .is_some_and(|until| self.tick < *until)
            {
                return Err(SimError::Cooldown);
            }
            if !valid_params(&interact.params, &action.params_schema) {
                return Err(SimError::InvalidParams);
            }
            let rule = self
                .manifest
                .activity_fsm
                .transitions
                .iter()
                .find(|r| {
                    r.affordance_id == a.id
                        && r.action_name == action.action_name
                        && r.required_state.as_ref().is_none_or(|s| s == &self.state)
                })
                .ok_or(SimError::InvalidState)?;
            if rule.requires_both_within_m.is_some_and(|r| {
                self.avatars
                    .iter()
                    .any(|av| v(av.pose.position).distance(q) > r)
            }) {
                return Err(SimError::OutOfRange);
            }
            transition = Some(rule.clone());
            cooldown = Some((key, self.tick + action.cooldown_ms.div_ceil(SIM_TICK_MS)));
        }
        if let Some(t) = target {
            self.targets[i] = Some(t);
        }
        if let Some(rule) = transition {
            self.gaze[i] = self
                .manifest
                .affordances
                .iter()
                .find(|a| a.id == rule.affordance_id)
                .map(|a| v(a.anchor_position));
            self.state = rule.next_state;
            self.vars.insert("last_actor".into(), serde_json::json!(id));
            self.vars.insert(
                "last_params".into(),
                cmd.interact.as_ref().unwrap().params.clone(),
            );
            self.events.push(DateWorldEvent::AffordanceTriggered {
                agent_id: id,
                affordance_id: rule.affordance_id,
                action_name: rule.action_name,
                summary: rule.event_description,
            });
        }
        if let Some((key, until)) = cooldown {
            self.cooldowns.insert(key, until);
        }
        if let Some(g) = cmd.gesture {
            self.avatars[i].active_gesture = Some(g);
            self.gesture_until[i] = self.tick + 30;
            self.events.push(DateWorldEvent::GesturePerformed {
                agent_id: id,
                gesture: g,
            });
        }
        if let Some(s) = speech {
            self.gaze[i] = None;
            if cmd.gesture.is_none()
                && let Some(gesture) = s.gestures.first() {
                    self.avatars[i].active_gesture = Some(*gesture);
                    self.gesture_until[i] = self.tick + 30;
                }
            self.seq += 1;
            self.avatars[i].speech_bubble = Some(s.display_text.clone());
            self.avatars[i].is_speaking = true;
            self.speech_until[i] = self.tick + 60;
            self.events.push(DateWorldEvent::SpeechSpoken {
                seq_no: self.seq,
                agent_id: id,
                display_text: s.display_text,
                raw_emotive_text: s.raw_emotive_text,
                gestures: s.gestures,
                audio_url: None,
                duration_ms: 3000,
            });
        }
        Ok(())
    }
    pub fn step_tick(&mut self) -> WorldSnapshotDelta {
        let old = [
            v(self.avatars[0].pose.position),
            v(self.avatars[1].pose.position),
        ];
        let mut next = old;
        for i in 0..2 {
            if let Some(t) = self.targets[i] {
                let waypoint = self.waypoint(old[i], t);
                let d = waypoint - old[i];
                let length = d.length();
                if length <= 0.0001 {
                    if old[i].distance(t) < 0.0001 {
                        self.targets[i] = None;
                    }
                } else {
                    let candidate = old[i] + d / length * length.min(WALK_SPEED_MPS * 0.05);
                    if self.segment_walkable(old[i], candidate) {
                        next[i] = candidate;
                    }
                    if next[i].distance(t) <= 0.0001 {
                        self.targets[i] = None;
                    }
                }
            }
        }
        // Reciprocal sideways steering, with a stable handedness when paths cross.
        let delta = next[1] - next[0];
        if (delta.length() < 0.62 || capsules_intersect(next[0], next[1]))
            && (next[0] != old[0] || next[1] != old[1])
        {
            let separation = old[1] - old[0];
            let side =
                V::new(-separation.z, 0., separation.x).normalize_or_zero() * WALK_SPEED_MPS * 0.05;
            let alternatives = [
                if self.targets[0].is_some() {
                    old[0] + side
                } else {
                    old[0]
                },
                if self.targets[1].is_some() {
                    old[1] - side
                } else {
                    old[1]
                },
            ];
            if side.length_squared() > 0.
                && (0..2).all(|i| self.segment_walkable(old[i], alternatives[i]))
                && alternatives[0].distance(alternatives[1]) >= 0.6
            {
                next = alternatives;
            } else {
                next = old;
            }
        }
        self.tick += 1;
        for i in 0..2 {
            self.avatars[i].velocity = wire((next[i] - old[i]) / 0.05);
            self.avatars[i].pose.position = wire(next[i]);
            let look = if next[i] != old[i] {
                next[i] - old[i]
            } else if self.avatars[1 - i].is_speaking {
                next[1 - i] - next[i]
            } else {
                self.gaze[i].unwrap_or(next[1 - i]) - next[i]
            };
            if look.length_squared() > 0.00001 {
                let target = look.x.atan2(look.z);
                let yaw = self.avatars[i].pose.yaw_rad;
                let diff = (target - yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                    - std::f32::consts::PI;
                let yaw = yaw + diff * 0.2;
                let q = Quat::from_rotation_y(yaw);
                self.avatars[i].pose.yaw_rad = yaw;
                self.avatars[i].pose.rotation = Quat4 {
                    x: q.x,
                    y: q.y,
                    z: q.z,
                    w: q.w,
                };
            }
            if old[i] != next[i] {
                self.events.push(DateWorldEvent::AvatarMoved {
                    agent_id: self.avatars[i].agent_id,
                    position: wire(next[i]),
                });
            }
            if self.tick >= self.gesture_until[i] {
                self.avatars[i].active_gesture = None;
            }
            if self.tick >= self.speech_until[i] {
                self.avatars[i].is_speaking = false;
                self.avatars[i].speech_bubble = None;
            }
        }
        self.recent_events = std::mem::take(&mut self.events);
        self.snapshot()
    }
    fn segment_walkable(&self, a: V, b: V) -> bool {
        if !self.walkable(a) || !self.walkable(b) {
            return false;
        }
        let mut cuts = vec![0., 1.];
        let d = b - a;
        for poly in &self.manifest.nav_polygons {
            for i in 0..poly.len() {
                let q = v(poly[i]);
                let edge = v(poly[(i + 1) % poly.len()]) - q;
                let cross = d.x * edge.z - d.z * edge.x;
                if cross.abs() > 1e-8 {
                    let delta = q - a;
                    let t = (delta.x * edge.z - delta.z * edge.x) / cross;
                    let u = (delta.x * d.z - delta.z * d.x) / cross;
                    if (0. ..=1.).contains(&t) && (0. ..=1.).contains(&u) {
                        cuts.push(t);
                    }
                }
            }
        }
        cuts.sort_by(f32::total_cmp);
        cuts.windows(2)
            .all(|p| self.walkable(a + d * ((p[0] + p[1]) * 0.5)))
    }
    fn waypoint(&self, start: V, end: V) -> V {
        if self.segment_walkable(start, end) {
            return end;
        }
        let mut nodes = vec![start, end];
        for poly in &self.manifest.nav_polygons {
            nodes.extend(poly.iter().map(|p| v(*p)));
        }
        let n = nodes.len();
        let mut distances = vec![f32::INFINITY; n];
        let mut previous = vec![0; n];
        let mut visited = vec![false; n];
        distances[0] = 0.;
        for _ in 0..n {
            let Some(i) = (0..n)
                .filter(|i| !visited[*i])
                .min_by(|a, b| distances[*a].total_cmp(&distances[*b]))
            else {
                break;
            };
            if !distances[i].is_finite() {
                break;
            }
            if i == 1 {
                let mut j = 1;
                while previous[j] != 0 {
                    j = previous[j];
                }
                return nodes[j];
            }
            visited[i] = true;
            for j in 0..n {
                let distance = distances[i] + nodes[i].distance(nodes[j]);
                if !visited[j]
                    && distance < distances[j]
                    && self.segment_walkable(nodes[i], nodes[j])
                {
                    distances[j] = distance;
                    previous[j] = i;
                }
            }
        }
        start
    }
    #[allow(clippy::too_many_arguments)]
    pub fn perception_for(
        &self,
        id: AgentId,
        remaining_ms: u64,
        total_elapsed_ms: u64,
        extensions_used_ms: u64,
        prior_dates_count: u32,
        previously_visited_setting_ids: Vec<SettingId>,
        pending_extension_offer: Option<ExtensionOffer>,
        private_human_whispers: Vec<WhisperMessage>,
    ) -> Result<AgentPerceptionFrame, SimError> {
        let i = self.index(id)?;
        let position = v(self.avatars[i].pose.position);
        Ok(AgentPerceptionFrame {
            date_id: self.date_id,
            tick: self.tick,
            remaining_ms,
            total_elapsed_ms,
            extensions_used_ms,
            prior_dates_count,
            previously_visited_setting_ids,
            self_pose: self.avatars[i].pose,
            partner_pose: self.avatars[1 - i].pose,
            nearby_affordances: self
                .manifest
                .affordances
                .iter()
                .map(|a| {
                    let distance_m = position.distance(v(a.anchor_position));
                    AffordanceView {
                        id: a.id.clone(),
                        label: a.label.clone(),
                        anchor_position: a.anchor_position,
                        distance_m,
                        in_range: distance_m <= a.interaction_radius_m,
                        allowed_actions: a
                            .allowed_actions
                            .iter()
                            .map(|a| a.action_name.clone())
                            .collect(),
                    }
                })
                .collect(),
            active_activity_state: self.activity(),
            recent_events: self.recent_events.clone(),
            pending_extension_offer,
            private_human_whispers,
        })
    }
}
fn in_polygon(p: V, poly: &[Vec3]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    for i in 0..poly.len() {
        let a = v(poly[i]);
        let b = v(poly[(i + 1) % poly.len()]);
        let ab = b - a;
        // Repeated vertices (including a repeated closing vertex) contribute no
        // boundary segment in the floor plane.
        if ab.x == 0. && ab.z == 0. {
            continue;
        }
        let ap = p - a;
        if (ab.x * ap.z - ab.z * ap.x).abs() < 1e-5
            && ap.x * ab.x + ap.z * ab.z >= 0.
            && ap.x * ab.x + ap.z * ab.z <= ab.x * ab.x + ab.z * ab.z
        {
            return true;
        }
        if (a.z > p.z) != (b.z > p.z) && p.x < (b.x - a.x) * (p.z - a.z) / (b.z - a.z) + a.x {
            inside = !inside;
        }
    }
    inside
}
fn valid_params(value: &serde_json::Value, schema: &serde_json::Value) -> bool {
    if let Some(t) = schema.get("type").and_then(|v| v.as_str()) {
        let ok = match t {
            "object" => value.is_object(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_i64() || value.is_u64(),
            "boolean" => value.is_boolean(),
            "array" => value.is_array(),
            "null" => value.is_null(),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    if let Some(items) = schema.get("enum").and_then(|v| v.as_array())
        && !items.contains(value) {
            return false;
        }
    if let Some(required) = schema.get("required").and_then(|v| v.as_array())
        && required
            .iter()
            .any(|key| key.as_str().is_none_or(|k| value.get(k).is_none()))
        {
            return false;
        }
    if let Some(props) = schema.get("properties").and_then(|v| v.as_object()) {
        for (key, rule) in props {
            if let Some(child) = value.get(key)
                && !valid_params(child, rule) {
                    return false;
                }
        }
    }
    if schema.get("additionalProperties") == Some(&serde_json::Value::Bool(false))
        && let Some(object) = value.as_object()
            && object
                .keys()
                .any(|k| schema.get("properties").and_then(|p| p.get(k)).is_none())
            {
                return false;
            }
    if let Some(number) = value.as_f64()
        && (schema
            .get("minimum")
            .and_then(|v| v.as_f64())
            .is_some_and(|min| number < min)
            || schema
                .get("maximum")
                .and_then(|v| v.as_f64())
                .is_some_and(|max| number > max))
        {
            return false;
        }
    if let Some(items) = value.as_array()
        && let Some(rule) = schema.get("items")
            && items.iter().any(|i| !valid_params(i, rule)) {
                return false;
            }
    true
}

fn capsules_intersect(a: V, b: V) -> bool {
    let capsule = parry3d::shape::Capsule::new_y(0.55, 0.3);
    parry3d::query::intersection_test(
        &nalgebra::Isometry3::translation(a.x, a.y + 0.85, a.z),
        &capsule,
        &nalgebra::Isometry3::translation(b.x, b.y + 0.85, b.z),
        &capsule,
    )
    .unwrap_or(true)
}
/// Validate untrusted manifests before creating a world. No script execution occurs.
pub fn validate_manifest(manifest: &SettingManifest) -> Result<(), SimError> {
    let min = v(manifest.walkable_min);
    let max = v(manifest.walkable_max);
    if manifest.slug.is_empty()
        || !min.is_finite()
        || !max.is_finite()
        || !min.cmple(max).all()
        || manifest.activity_fsm.initial_state.is_empty()
    {
        return Err(SimError::InvalidManifest);
    }
    for poly in &manifest.nav_polygons {
        if poly.len() < 3 || poly.iter().any(|p| !v(*p).is_finite()) {
            return Err(SimError::InvalidManifest);
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    for a in &manifest.affordances {
        if !ids.insert(&a.id)
            || !v(a.anchor_position).is_finite()
            || !a.interaction_radius_m.is_finite()
            || a.interaction_radius_m <= 0.
        {
            return Err(SimError::InvalidManifest);
        }
        let mut actions = std::collections::BTreeSet::new();
        for action in &a.allowed_actions {
            if !actions.insert(&action.action_name) {
                return Err(SimError::InvalidManifest);
            }
        }
    }
    for rule in &manifest.activity_fsm.transitions {
        if !manifest.affordances.iter().any(|a| {
            a.id == rule.affordance_id
                && a.allowed_actions
                    .iter()
                    .any(|action| action.action_name == rule.action_name)
        }) || rule
            .requires_both_within_m
            .is_some_and(|r| !r.is_finite() || r <= 0.)
        {
            return Err(SimError::InvalidManifest);
        }
    }
    for pose in [manifest.spawn_point_a, manifest.spawn_point_b] {
        let p = v(pose.position);
        if !p.is_finite()
            || !p.cmpge(min).all()
            || !p.cmple(max).all()
            || (!manifest.nav_polygons.is_empty()
                && !manifest.nav_polygons.iter().any(|poly| in_polygon(p, poly)))
        {
            return Err(SimError::InvalidManifest);
        }
    }
    Ok(())
}
