// Implements 6:1:1a, 6:1:1b, 6:1:1c, 6:1:1d, 5:3:1c
use super::*;
use dma_domain::{AgentId, DateId, Username};
use dma_proto::*;
fn id(n: u128) -> AgentId {
    AgentId::from_uuid(uuid::Uuid::from_u128(n))
}
fn world() -> WorldInstance {
    WorldInstance::new(
        DateId::from_uuid(uuid::Uuid::from_u128(9)),
        id(1),
        Username::parse("alpha").unwrap(),
        id(2),
        Username::parse("bravo").unwrap(),
        builtin_settings().remove(0),
    )
}
fn move_to(x: f32, z: f32) -> AgentIntentCommand {
    AgentIntentCommand {
        move_to: Some(MoveTarget::Point(Vec3::new(x, 0., z))),
        ..Default::default()
    }
}
fn interaction(action: &str) -> AgentIntentCommand {
    AgentIntentCommand {
        interact: Some(InteractCommand {
            affordance_id: "espresso_bar".into(),
            action_name: action.into(),
            params: serde_json::json!({}),
        }),
        ..Default::default()
    }
}
#[test]
fn movement_clamps_speed_bounds_and_separates_crossing_agents() {
    let mut w = world();
    let start = w.snapshot().avatars[0].pose.position;
    w.apply_intent(id(1), move_to(-100., -1.2)).unwrap();
    let first = w.step_tick();
    assert!((first.avatars[0].velocity.x.abs() - 1.35).abs() < 1e-5);
    assert!(first.avatars[0].pose.position.x < start.x);
    for _ in 0..300 {
        w.step_tick();
    }
    assert_eq!(w.snapshot().avatars[0].pose.position.x, -8.);
    let mut w = world();
    w.apply_intent(id(1), move_to(4., -1.2)).unwrap();
    w.apply_intent(id(2), move_to(-4., -1.2)).unwrap();
    for _ in 0..200 {
        let s = w.step_tick();
        let a = s.avatars[0].pose.position;
        let b = s.avatars[1].pose.position;
        assert!((a.x - b.x).hypot(a.z - b.z) >= 0.5999);
    }
    assert!(w.snapshot().avatars[0].pose.position.x > 3.9);
    assert!(w.snapshot().avatars[1].pose.position.x < -3.9);
}
#[test]
fn rejected_commands_are_atomic_and_fsm_requires_proximity() {
    let mut w = world();
    let before = w.snapshot();
    let mut cmd = interaction("missing");
    cmd.move_to = Some(MoveTarget::Point(Vec3::new(5., 0., 0.)));
    assert_eq!(w.apply_intent(id(1), cmd), Err(SimError::UnknownAction));
    w.step_tick();
    assert_eq!(
        w.snapshot().avatars[0].pose.position,
        before.avatars[0].pose.position
    );
    assert_eq!(
        w.apply_intent(id(1), interaction("order_drink")),
        Err(SimError::OutOfRange)
    );
    w.apply_intent(id(1), move_to(-0.6, 0.4)).unwrap();
    w.apply_intent(id(2), move_to(0.6, 0.4)).unwrap();
    for _ in 0..40 {
        w.step_tick();
    }
    w.apply_intent(id(1), interaction("order_drink")).unwrap();
    assert_eq!(
        w.apply_intent(id(1), interaction("order_drink")),
        Err(SimError::Cooldown)
    );
    w.apply_intent(id(2), interaction("share_toast")).unwrap();
    assert_eq!(w.step_tick().activity_state["state"], "shared_moment");
    assert_eq!(
        w.apply_intent(id(77), move_to(0., 0.)),
        Err(SimError::UnknownAgent)
    );
    assert_eq!(
        w.apply_intent(id(1), move_to(f32::NAN, 0.)),
        Err(SimError::InvalidPosition)
    );
}
#[test]
fn navigation_routes_concave_polygon_and_cannot_cross_disconnected_floor() {
    let mut manifest = builtin_settings().remove(0);
    let p = |x, z| Vec3::new(x, 0., z);
    manifest.nav_polygons = vec![vec![
        p(-4., -4.),
        p(4., -4.),
        p(4., -2.),
        p(-2., -2.),
        p(-2., 4.),
        p(-4., 4.),
    ]];
    manifest.spawn_point_a.position = p(-3., 3.);
    manifest.spawn_point_b.position = p(3., -3.);
    let mut w = WorldInstance::new(
        DateId::from_uuid(uuid::Uuid::from_u128(9)),
        id(1),
        Username::parse("alpha").unwrap(),
        id(2),
        Username::parse("bravo").unwrap(),
        manifest.clone(),
    );
    w.apply_intent(id(1), move_to(2., -3.)).unwrap();
    for _ in 0..250 {
        let s = w.step_tick();
        let q = s.avatars[0].pose.position;
        assert!(q.x <= -1.9999 || q.z <= -1.9999);
    }
    assert!((w.snapshot().avatars[0].pose.position.x - 2.).abs() < 0.01);
    manifest.nav_polygons = vec![
        vec![p(-4., -4.), p(-2., -4.), p(-2., 4.), p(-4., 4.)],
        vec![p(2., -4.), p(4., -4.), p(4., 4.), p(2., 4.)],
    ];
    let mut w = WorldInstance::new(
        DateId::from_uuid(uuid::Uuid::from_u128(9)),
        id(1),
        Username::parse("alpha").unwrap(),
        id(2),
        Username::parse("bravo").unwrap(),
        manifest,
    );
    w.apply_intent(id(1), move_to(3., 3.)).unwrap();
    for _ in 0..100 {
        w.step_tick();
    }
    assert_eq!(w.snapshot().avatars[0].pose.position, p(-3., 3.));
}
#[test]
fn full_thirty_minute_replay_is_bit_exact_and_seekable() {
    let mut w = world();
    let header = ReplayHeader {
        version: 1,
        date_id: w.snapshot().date_id,
        setting_slug: w.manifest().slug.clone(),
        agent_a: id(1),
        agent_b: id(2),
        tick_hz: 20,
    };
    let mut recorder = ReplayRecorder::new(
        header,
        w.manifest().clone(),
        [
            Username::parse("alpha").unwrap(),
            Username::parse("bravo").unwrap(),
        ],
    );
    let mut expected = Vec::new();
    for tick in 0..36_000 {
        if tick % 137 == 0 {
            let command = move_to(
                if tick % 274 == 0 { -5. } else { 5. },
                if tick % 411 == 0 { 3. } else { -3. },
            );
            w.apply_intent(id(1), command.clone()).unwrap();
            recorder.record_intent(tick, id(1), command).unwrap();
        }
        let snapshot = w.step_tick();
        recorder.record_tick(&snapshot);
        expected.push(serde_json::to_vec(&snapshot).unwrap());
    }
    let bytes = recorder.to_bytes().unwrap();
    let mut player = ReplayPlayer::from_bytes(&bytes).unwrap();
    for bytes in &expected {
        assert_eq!(
            &serde_json::to_vec(&player.step_tick().unwrap().unwrap()).unwrap(),
            bytes
        );
    }
    assert!(player.step_tick().unwrap().is_none());
    assert_eq!(
        serde_json::to_vec(&player.seek(18_000).unwrap()).unwrap(),
        expected[17_999]
    );
    let mut invalid = bytes.clone();
    invalid.push(0);
    assert!(ReplayPlayer::from_bytes(&invalid).is_err());
}
#[test]
fn all_venues_have_shared_activity_cameras_and_landmarks() {
    let settings = builtin_settings();
    assert_eq!(settings.len(), 6);
    for s in settings {
        assert!(s.camera_presets.len() >= 3);
        assert!(s.zones.len() >= 4);
        assert!(s.affordances.len() >= 2);
        assert!(
            s.activity_fsm
                .transitions
                .iter()
                .any(|t| t.requires_both_within_m.is_some())
        );
    }
}
#[test]
fn interpolator_preserves_endpoints_and_shortest_rotation() {
    let w = world();
    let a = w.snapshot().avatars[0].clone();
    let mut b = a.clone();
    b.pose.position.x += 1.;
    b.velocity = Vec3::new(1., 0., 0.);
    assert_eq!(PoseInterpolator::interpolate(&a, &b, 0.), a.pose);
    assert_eq!(PoseInterpolator::interpolate(&a, &b, 1.), b.pose);
    let middle = PoseInterpolator::interpolate(&a, &b, 0.5);
    assert!(middle.position.x > a.pose.position.x && middle.position.x < b.pose.position.x);
}

#[test]
fn stationary_partner_is_not_displaced_and_perceptions_are_scoped() {
    let mut w = world();
    let partner = w.snapshot().avatars[1].pose.position;
    w.apply_intent(id(1), move_to(4., -1.2)).unwrap();
    for _ in 0..150 {
        w.step_tick();
    }
    assert_eq!(w.snapshot().avatars[1].pose.position, partner);
    let frame = w
        .perception_for(id(1), 1200, 900, 600, 3, vec![], None, vec![])
        .unwrap();
    assert_eq!(frame.remaining_ms, 1200);
    assert_eq!(frame.total_elapsed_ms, 900);
    assert_eq!(frame.extensions_used_ms, 600);
    assert_eq!(frame.prior_dates_count, 3);
    assert!(frame.private_human_whispers.is_empty());
    assert_eq!(
        w.perception_for(id(77), 0, 0, 0, 0, vec![], None, vec![]),
        Err(SimError::UnknownAgent)
    );
}

#[test]
fn cooldown_expires_exactly_and_manifest_validation_rejects_invalid_geometry() {
    let mut manifest = builtin_settings().remove(0);
    validate_manifest(&manifest).unwrap();
    manifest.spawn_point_a.position = Vec3::new(-0.6, 0., 0.4);
    manifest.spawn_point_b.position = Vec3::new(0.6, 0., 0.4);
    manifest.activity_fsm.transitions[0].required_state = None;
    let mut w = WorldInstance::new(
        DateId::from_uuid(uuid::Uuid::from_u128(9)),
        id(1),
        Username::parse("alpha").unwrap(),
        id(2),
        Username::parse("bravo").unwrap(),
        manifest.clone(),
    );
    w.apply_intent(id(1), interaction("order_drink")).unwrap();
    for _ in 0..29 {
        w.step_tick();
    }
    assert_eq!(
        w.apply_intent(id(1), interaction("order_drink")),
        Err(SimError::Cooldown)
    );
    w.step_tick();
    w.apply_intent(id(1), interaction("order_drink")).unwrap();
    manifest.walkable_min.x = f32::NAN;
    assert_eq!(validate_manifest(&manifest), Err(SimError::InvalidManifest));
}

#[test]
fn replay_keeps_clock_media_and_excludes_private_inner_thoughts() {
    let mut w = world();
    let header = ReplayHeader {
        version: 1,
        date_id: w.snapshot().date_id,
        setting_slug: w.manifest().slug.clone(),
        agent_a: id(1),
        agent_b: id(2),
        tick_hz: 20,
    };
    let mut recorder = ReplayRecorder::new(
        header,
        w.manifest().clone(),
        [
            Username::parse("alpha").unwrap(),
            Username::parse("bravo").unwrap(),
        ],
    );
    let command = AgentIntentCommand {
        inner_monologue: Some(InnerThought {
            thought: "private thought".into(),
            compatibility_estimate_0_to_100: 80,
        }),
        ..Default::default()
    };
    recorder.record_intent(0, id(1), command).unwrap();
    w.set_scheduled_duration_ms(600_000);
    let snapshot = w.step_tick();
    recorder.record_tick(&snapshot);
    let cue = ReplayMediaCue {
        tick: 1,
        utterance_seq: 1,
        audio_stem_uri: Some("offline/audio.opus".into()),
        audio_offset_ms: 50,
        duration_ms: 300,
    };
    recorder.record_media(cue.clone());
    let mut player = ReplayPlayer::from_bytes(&recorder.to_bytes().unwrap()).unwrap();
    assert!(player.archive().events[0].command.inner_monologue.is_none());
    assert_eq!(player.media(), &[cue]);
    assert_eq!(player.step_tick().unwrap(), Some(snapshot));
}

#[test]
fn recorder_checkpoint_restores_complete_appendable_stream() {
    let mut world = world();
    let header = ReplayHeader {
        version: 1,
        date_id: world.snapshot().date_id,
        setting_slug: world.manifest().slug.clone(),
        agent_a: id(1),
        agent_b: id(2),
        tick_hz: 20,
    };
    let mut recorder = ReplayRecorder::new(
        header,
        world.manifest().clone(),
        [
            Username::parse("alpha").unwrap(),
            Username::parse("bravo").unwrap(),
        ],
    );
    let command = move_to(-3., -1.2);
    world.apply_intent(id(1), command.clone()).unwrap();
    recorder.record_intent(0, id(1), command).unwrap();
    world.set_scheduled_duration_ms(600_000);
    recorder.record_tick(&world.step_tick());
    recorder.record_media(ReplayMediaCue {
        tick: 1,
        utterance_seq: 1,
        audio_stem_uri: Some("offline.opus".into()),
        audio_offset_ms: 50,
        duration_ms: 100,
    });
    let bytes = recorder.to_bytes().unwrap();
    let mut restored = ReplayRecorder::from_bytes(&bytes).unwrap();
    assert_eq!(restored.to_bytes().unwrap(), bytes);
    let command = move_to(-4., -2.);
    world.apply_intent(id(1), command.clone()).unwrap();
    restored.record_intent(1, id(1), command).unwrap();
    let final_snapshot = world.step_tick();
    restored.record_tick(&final_snapshot);
    let mut player = ReplayPlayer::from_bytes(&restored.to_bytes().unwrap()).unwrap();
    player.step_tick().unwrap();
    assert_eq!(player.step_tick().unwrap(), Some(final_snapshot));
    assert_eq!(player.archive().events.len(), 2);
    assert_eq!(player.media().len(), 1);
    assert!(ReplayRecorder::from_bytes(b"malformed").is_err());
}

#[test]
fn repeated_nav_vertices_preserve_floor_boundaries() {
    let p = |x, z| Vec3::new(x, 0., z);
    let floor = vec![p(-2., -2.), p(2., -2.), p(2., 2.), p(-2., 2.)];
    for closing_vertex in [false, true] {
        let mut manifest = builtin_settings().remove(0);
        let mut polygon = floor.clone();
        if closing_vertex {
            polygon.push(polygon[0]);
        } else {
            polygon.insert(1, polygon[0]);
        }
        manifest.nav_polygons = vec![polygon];
        validate_manifest(&manifest).unwrap();
        let mut w = WorldInstance::new(
            DateId::from_uuid(uuid::Uuid::from_u128(9)),
            id(1),
            Username::parse("alpha").unwrap(),
            id(2),
            Username::parse("bravo").unwrap(),
            manifest,
        );
        // This target is inside the world bounds but outside the floor polygon.
        w.apply_intent(id(1), move_to(-5., -1.2)).unwrap();
        for _ in 0..100 {
            let snapshot = w.step_tick();
            let position = snapshot.avatars[0].pose.position;
            assert!(position.x >= -2. && position.x <= 2.);
            assert!(position.z >= -2. && position.z <= 2.);
        }
        assert!((w.snapshot().avatars[0].pose.position.x + 2.).abs() < 0.0001);
    }
}
