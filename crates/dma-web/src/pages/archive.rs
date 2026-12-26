// Implements 6:1:1d, 9:1:1b, 9:2:1a, 9:2:1b, 9:2:1c, 9:2:1d, 10:1:1a, 10:2:1b, 10:2:1c, 13:7:5e

use crate::api::{self, ReplayBundle};
use crate::copy::{is_debug_mode, pretty_camera_mode, pretty_transcript_kind};
use crate::audio::SpatialAudioEngine;
use crate::components::{DateViewportCanvas, ViewportAvatar};
use crate::export::{self, ExportStatus, WebCodecsCapabilities};
use dma_domain::{CameraMode, DateId, DebriefRecommendation, IntroStatus, PairThreadId, Username};
use dma_proto::{
    AvatarFrameState, DateSummaryView, DebriefView, IntroductionView, ProposeIntroRequest,
    ReplayArchive, TranscriptEntry, Vec3, WorldSnapshotDelta,
};
use dma_sim::{PoseInterpolator, ReplayPlayer, ReplayRecorder, SIM_TICK_HZ, SIM_TICK_MS};
use leptos::html;
use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use std::cell::RefCell;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::spawn_local;

thread_local! {
    static ARCHIVE_AUDIO: RefCell<Option<SpatialAudioEngine>> = const { RefCell::new(None) };
}

fn format_timestamp_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
}

struct ArchiveReplayEngine {
    player: ReplayPlayer,
    prev_snap: WorldSnapshotDelta,
    next_snap: WorldSnapshotDelta,
}

fn advance_replay_tick(
    player: &mut ReplayPlayer,
    fallback: &WorldSnapshotDelta,
) -> WorldSnapshotDelta {
    match player.step_tick() {
        Ok(Some(snap)) => snap,
        Ok(None) | Err(_) => fallback.clone(),
    }
}

fn build_player_from_archive(
    archive: &ReplayArchive,
    summary: Option<&DateSummaryView>,
    min_duration_ms: u64,
) -> Result<ReplayPlayer, String> {
    let mut header = archive.header.clone();
    header.version = 1;
    header.tick_hz = SIM_TICK_HZ;
    header.setting_slug = archive.manifest.slug.clone();

    let usernames = [
        summary
            .map(|s| s.agent_a_username.clone())
            .unwrap_or_else(|| Username::parse("agent_a").expect("valid fallback username")),
        summary
            .map(|s| s.agent_b_username.clone())
            .unwrap_or_else(|| Username::parse("agent_b").expect("valid fallback username")),
    ];

    let mut recorder =
        ReplayRecorder::new(header.clone(), archive.manifest.clone(), usernames.clone());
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
            .map_err(|e| format!("Invalid replay event: {e}"))?;
    }

    let min_ticks = min_duration_ms.div_ceil(SIM_TICK_MS).max(200);
    let final_tick = (last_event_tick + 200).max(min_ticks);
    let placeholder = |agent_id, username, pose| AvatarFrameState {
        agent_id,
        username,
        pose,
        velocity: Vec3::default(),
        active_gesture: None,
        is_speaking: false,
        viseme_amplitude: 0.0,
        speech_bubble: None,
    };
    recorder.record_tick(&WorldSnapshotDelta {
        date_id: header.date_id,
        tick: final_tick,
        remaining_ms: 0,
        total_elapsed_ms: final_tick * SIM_TICK_MS,
        avatars: [
            placeholder(header.agent_a, usernames[0].clone(), archive.manifest.spawn_point_a),
            placeholder(header.agent_b, usernames[1].clone(), archive.manifest.spawn_point_b),
        ],
        activity_state: serde_json::Value::Null,
        events: Vec::new(),
    });

    let bytes = recorder
        .to_bytes()
        .map_err(|e| format!("Failed to encode replay stream: {e}"))?;
    ReplayPlayer::from_bytes(&bytes)
        .map_err(|e| format!("Failed to create ReplayPlayer: {e}"))
}

impl ArchiveReplayEngine {
    fn from_bundle(
        bundle: &ReplayBundle,
        summary: Option<&DateSummaryView>,
        min_duration_ms: u64,
    ) -> Result<Self, String> {
        let mut player = if let Some(raw) = bundle.raw_replay_bytes.as_deref() {
            ReplayPlayer::from_bytes(raw)
                .or_else(|_| build_player_from_archive(&bundle.archive, summary, min_duration_ms))?
        } else {
            build_player_from_archive(&bundle.archive, summary, min_duration_ms)?
        };

        let prev_snap = player.world().snapshot();
        let next_snap = advance_replay_tick(&mut player, &prev_snap);
        Ok(Self {
            player,
            prev_snap,
            next_snap,
        })
    }

    fn duration_ms(&self) -> u64 {
        self.player.final_tick() * SIM_TICK_MS
    }

    fn sample_avatars(
        &mut self,
        playback_ms: u64,
        transcript: &[TranscriptEntry],
        summary: Option<&DateSummaryView>,
    ) -> Vec<ViewportAvatar> {
        let final_tick = self.player.final_tick();
        let max_lo = final_tick.saturating_sub(1);
        let target_lo = (playback_ms / SIM_TICK_MS).min(max_lo);
        let alpha = if final_tick == 0 {
            0.0
        } else {
            let sub_ms = playback_ms.saturating_sub(target_lo * SIM_TICK_MS);
            (sub_ms as f32 / SIM_TICK_MS as f32).clamp(0.0, 1.0)
        };

        if target_lo < self.prev_snap.tick {
            if let Ok(snap) = self.player.seek(target_lo) {
                self.prev_snap = snap;
                self.next_snap = advance_replay_tick(&mut self.player, &self.prev_snap);
            }
        } else {
            while self.prev_snap.tick < target_lo {
                let advanced = advance_replay_tick(&mut self.player, &self.next_snap);
                if self.next_snap.tick == self.prev_snap.tick {
                    break;
                }
                self.prev_snap = self.next_snap.clone();
                self.next_snap = advanced;
            }
        }

        let agent_a_id = self.player.archive().header.agent_a;
        let agent_b_id = self.player.archive().header.agent_b;

        let mut bubble_a = None;
        let mut bubble_b = None;
        let mut transcript_speaking_a = false;
        let mut transcript_speaking_b = false;
        for entry in transcript {
            if entry.offset_ms <= playback_ms && playback_ms <= entry.offset_ms + 4_500 {
                if entry.actor_agent_id == Some(agent_a_id) {
                    bubble_a = Some(entry.display_text.clone());
                    transcript_speaking_a = true;
                } else if entry.actor_agent_id == Some(agent_b_id) {
                    bubble_b = Some(entry.display_text.clone());
                    transcript_speaking_b = true;
                }
            }
        }

        let pulse = ((playback_ms as f32 / 140.0).sin().abs() * 0.75).clamp(0.15, 0.9);
        let name_overrides = [
            summary.map(|s| s.agent_a_username.canonical_handle()),
            summary.map(|s| s.agent_b_username.canonical_handle()),
        ];

        [0usize, 1usize]
            .into_iter()
            .map(|idx| {
                let a = &self.prev_snap.avatars[idx];
                let b = &self.next_snap.avatars[idx];
                let pose = PoseInterpolator::interpolate(a, b, alpha);
                let active_frame = if alpha < 0.5 { a } else { b };

                let mut av = ViewportAvatar::from_frame(active_frame, idx);
                if let Some(name) = &name_overrides[idx] {
                    av.username = name.clone();
                }
                av.position = [pose.position.x, pose.position.y, pose.position.z];
                av.yaw_rad = pose.yaw_rad;

                if idx == 0 {
                    if let Some(txt) = bubble_a.clone() {
                        av.speech_bubble = Some(txt);
                    }
                    av.is_speaking = av.is_speaking || transcript_speaking_a;
                } else {
                    if let Some(txt) = bubble_b.clone() {
                        av.speech_bubble = Some(txt);
                    }
                    av.is_speaking = av.is_speaking || transcript_speaking_b;
                }

                if av.is_speaking && av.viseme_amplitude <= 0.01 {
                    av.viseme_amplitude = pulse;
                } else if !av.is_speaking {
                    av.viseme_amplitude = 0.0;
                }
                av
            })
            .collect()
    }
}

fn evaluate_default_replay_avatars(
    transcript: &[TranscriptEntry],
    playback_ms: u64,
    summary: Option<&DateSummaryView>,
) -> Vec<ViewportAvatar> {
    let agent_a_id = summary.map(|s| s.agent_a_id);
    let agent_b_id = summary.map(|s| s.agent_b_id);

    let mut bubble_a = None;
    let mut bubble_b = None;
    let mut speaking_a = false;
    let mut speaking_b = false;
    for entry in transcript {
        if entry.offset_ms <= playback_ms && playback_ms <= entry.offset_ms + 4_500 {
            if entry.actor_agent_id == agent_a_id {
                bubble_a = Some(entry.display_text.clone());
                speaking_a = true;
            } else if entry.actor_agent_id == agent_b_id {
                bubble_b = Some(entry.display_text.clone());
                speaking_b = true;
            }
        }
    }

    let name_a = summary
        .map(|s| s.agent_a_username.canonical_handle())
        .unwrap_or_else(|| "@agent_a".to_string());
    let name_b = summary
        .map(|s| s.agent_b_username.canonical_handle())
        .unwrap_or_else(|| "@agent_b".to_string());
    let pulse = ((playback_ms as f32 / 140.0).sin().abs() * 0.75).clamp(0.15, 0.9);

    vec![
        ViewportAvatar {
            username: name_a,
            position: [-1.4, 0.0, 0.4],
            yaw_rad: 0.35,
            gesture: None,
            is_speaking: speaking_a,
            viseme_amplitude: if speaking_a { pulse } else { 0.0 },
            speech_bubble: bubble_a,
            tint_rgb: [0.92, 0.62, 0.68],
        },
        ViewportAvatar {
            username: name_b,
            position: [1.4, 0.0, -0.4],
            yaw_rad: -2.75,
            gesture: None,
            is_speaking: speaking_b,
            viseme_amplitude: if speaking_b { pulse } else { 0.0 },
            speech_bubble: bubble_b,
            tint_rgb: [0.74, 0.66, 0.96],
        },
    ]
}

#[component]
pub fn ArchivePage() -> impl IntoView {
    let params = use_params_map();
    let date_id_memo = Memo::new(move |_| {
        params
            .read()
            .get("id")
            .and_then(|raw| DateId::from_str(&raw).ok())
    });

    let date_summary = RwSignal::new(Option::<DateSummaryView>::None);
    let replay_engine: Arc<Mutex<Option<ArchiveReplayEngine>>> = Arc::new(Mutex::new(None));
    let replay_loaded = RwSignal::new(0u32);
    let transcript = RwSignal::new(Vec::<TranscriptEntry>::new());
    let debrief = RwSignal::new(Option::<DebriefView>::None);
    let introduction = RwSignal::new(Option::<IntroductionView>::None);
    let pair_thread_id = RwSignal::new(Option::<PairThreadId>::None);

    let camera_mode = RwSignal::new(CameraMode::DirectorAuto);
    let setting_slug = RwSignal::new("sunset-rooftop-bistro".to_string());
    let splat_bytes = RwSignal::new(Option::<Vec<u8>>::None);
    let playback_ms = RwSignal::new(0u64);
    let total_duration_ms = RwSignal::new(300_000u64);
    let is_playing = RwSignal::new(false);
    let export_status = RwSignal::new(Option::<ExportStatus>::None);
    let exported_video = RwSignal::new(Option::<(String, Vec<u8>)>::None);
    let uploading_recording = RwSignal::new(false);
    let status_banner = RwSignal::new(Option::<(String, String)>::None);
    let canvas_ref: NodeRef<html::Canvas> = NodeRef::new();

    let webcodecs_caps = WebCodecsCapabilities::detect();
    let mounted = RwSignal::new(true);
    on_cleanup(move || mounted.set(false));

    // Fetch replay, transcript, debrief, summary, and introduction status
    let engine_for_fetch = Arc::clone(&replay_engine);
    Effect::new(move |_| {
        let Some(did) = date_id_memo.get() else {
            return;
        };
        let engine_cell = Arc::clone(&engine_for_fetch);
        spawn_local(async move {
            let mut summary_loaded: Option<DateSummaryView> = None;
            if let Ok(sum) = api::fetch_date_summary(did).await {
                let ptid = sum.pair_thread_id;
                pair_thread_id.set(Some(ptid));
                total_duration_ms.set(u64::from(sum.scheduled_duration_secs) * 1000);
                summary_loaded = Some(sum.clone());
                date_summary.set(Some(sum));
                if let Ok(intro) = api::fetch_introduction(ptid).await {
                    introduction.set(intro);
                }
            }
            if let Ok(entries) = api::fetch_transcript(did).await {
                if let Some(last) = entries.last() {
                    let max_t = total_duration_ms.get_untracked().max(last.offset_ms + 5000);
                    total_duration_ms.set(max_t);
                }
                transcript.set(entries);
            }
            if let Ok(bundle) = api::fetch_replay_bundle(did).await {
                setting_slug.set(bundle.archive.header.setting_slug.clone());
                if let Some(cdn_url) = bundle.splat_cdn_url.clone() {
                    if let Ok(bytes) = api::fetch_binary_asset(&cdn_url).await {
                        splat_bytes.set(Some(bytes));
                    }
                }
                let min_dur = total_duration_ms.get_untracked();
                match ArchiveReplayEngine::from_bundle(&bundle, summary_loaded.as_ref(), min_dur) {
                    Ok(engine) => {
                        let engine_dur = engine.duration_ms();
                        if engine_dur > 0 {
                            total_duration_ms.update(|d| *d = (*d).max(engine_dur));
                        }
                        *engine_cell.lock().expect("replay_engine lock") = Some(engine);
                        replay_loaded.update(|n| *n += 1);
                    }
                    Err(err) => {
                        status_banner.set(Some(("warning".to_string(), err)));
                    }
                }
            }
            if let Ok(deb) = api::fetch_debrief(did).await {
                debrief.set(deb);
            }
        });
    });

    // 60-120 Hz display-refresh playback clock driving PoseInterpolator sub-tick frames (6:1:1d, 9:2:1b)
    Effect::new(move |_| {
        let raf_handle: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> =
            Rc::new(RefCell::new(None));
        let raf_handle_inner = Rc::clone(&raf_handle);
        let prev_now_ms: Rc<RefCell<Option<f64>>> = Rc::new(RefCell::new(None));

        let closure = Closure::wrap(Box::new(move |now_ms: f64| {
            if !mounted.get_untracked() {
                raf_handle_inner.borrow_mut().take();
                return;
            }
            let dt_ms = {
                let mut prev = prev_now_ms.borrow_mut();
                let delta = prev
                    .map(|p| (now_ms - p).clamp(1.0, 100.0).round() as u64)
                    .unwrap_or(16);
                *prev = Some(now_ms);
                delta
            };
            if is_playing.get_untracked() {
                let cur = playback_ms.get_untracked();
                let max = total_duration_ms.get_untracked();
                if cur.saturating_add(dt_ms) >= max {
                    playback_ms.set(max);
                    is_playing.set(false);
                } else {
                    playback_ms.set(cur + dt_ms);
                }
            }
            if let Some(window) = web_sys::window() {
                if let Some(cb) = raf_handle_inner.borrow().as_ref() {
                    let _ = window.request_animation_frame(cb.as_ref().unchecked_ref());
                }
            }
        }) as Box<dyn FnMut(f64)>);

        *raf_handle.borrow_mut() = Some(closure);
        if let Some(window) = web_sys::window() {
            if let Some(cb) = raf_handle.borrow().as_ref() {
                let _ = window.request_animation_frame(cb.as_ref().unchecked_ref());
            }
        }
    });

    let engine_for_memo = Arc::clone(&replay_engine);
    let replay_avatars = Memo::new(move |_| {
        let _loaded = replay_loaded.get();
        let ms = playback_ms.get();
        let entries = transcript.get();
        let sum = date_summary.get();
        let mut guard = engine_for_memo.lock().expect("replay_engine lock");
        match guard.as_mut() {
            Some(engine) => engine.sample_avatars(ms, &entries, sum.as_ref()),
            None => evaluate_default_replay_avatars(&entries, ms, sum.as_ref()),
        }
    });

    let seek_to_ms = move |target_ms: u64, stem_uri: Option<String>| {
        playback_ms.set(target_ms);
        if let Some(url) = stem_uri {
            spawn_local(async move {
                let eng_opt = ARCHIVE_AUDIO.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    if guard.is_none() {
                        if let Ok(eng) = SpatialAudioEngine::new() {
                            *guard = Some(eng);
                        }
                    }
                    guard.clone()
                });
                if let Some(eng) = eng_opt {
                    let _ = eng.play_spatial_url(&url, [0.0, 0.0, 0.0]).await;
                }
            });
        }
    };

    let on_export_video = move |_| {
        let Some(canvas) = canvas_ref.get_untracked() else {
            status_banner.set(Some((
                "warning".to_string(),
                "Hold on — the 3D scene is still warming up.".to_string(),
            )));
            return;
        };
        let filename = date_id_memo
            .get_untracked()
            .map(|id| format!("sudo-date-{id}.webm"))
            .unwrap_or_else(|| "sudo-date-replay.webm".to_string());
        is_playing.set(true);
        spawn_local(async move {
            match export::export_canvas_webm(canvas, &filename, 30, 8.0, move |st| {
                export_status.set(Some(st));
            })
            .await
            {
                Ok(bytes) => {
                    exported_video.set(Some((filename, bytes)));
                }
                Err(err) => {
                    status_banner.set(Some(("error".to_string(), err)));
                }
            }
        });
    };

    let on_upload_recording = move |_| {
        if uploading_recording.get_untracked() {
            return;
        }
        let Some(did) = date_id_memo.get_untracked() else {
            status_banner.set(Some((
                "error".to_string(),
                "Hmm, we couldn't find that date.".to_string(),
            )));
            return;
        };
        let cached = exported_video.get_untracked();
        let canvas_opt = canvas_ref.get_untracked();
        let default_filename = format!("sudo-date-{did}.webm");

        uploading_recording.set(true);
        if cached.is_none() {
            is_playing.set(true);
        }
        spawn_local(async move {
            let payload = match cached {
                Some(pair) => Ok(pair),
                None => match canvas_opt {
                    Some(canvas) => {
                        export::export_canvas_webm(
                            canvas,
                            &default_filename,
                            30,
                            8.0,
                            move |st| export_status.set(Some(st)),
                        )
                        .await
                        .map(|bytes| {
                            exported_video.set(Some((default_filename.clone(), bytes.clone())));
                            (default_filename, bytes)
                        })
                    }
                    None => Err("Hold on — the 3D scene is still warming up.".to_string()),
                },
            };

            match payload {
                Ok((fname, bytes)) => {
                    match api::upload_date_recording(did, &bytes, &fname).await {
                        Ok(res) => {
                            let size_kb = (res.byte_size.unwrap_or(bytes.len() as u64) as f64) / 1024.0;
                            status_banner.set(Some((
                                "success".to_string(),
                                format!(
                                    "Video saved to your private archive ({size_kb:.1} KB) — watch it from any device."
                                ),
                            )));
                        }
                        Err(err) => {
                            status_banner.set(Some(("error".to_string(), err.to_string())));
                        }
                    }
                }
                Err(err) => {
                    status_banner.set(Some(("error".to_string(), err)));
                }
            }
            uploading_recording.set(false);
        });
    };

    let on_propose_intro = move |_| {
        let Some(ptid) = pair_thread_id.get_untracked() else {
            return;
        };
        let ideas = vec![
            "Espresso & pastries near the waterfront".to_string(),
            "Evening jazz vinyl listening bar".to_string(),
        ];
        spawn_local(async move {
            match api::propose_introduction(
                ptid,
                &ProposeIntroRequest {
                    intro_note: "Our agents really hit it off — want to grab a coffee sometime?"
                        .to_string(),
                    suggested_first_date_ideas: ideas,
                },
            )
            .await
            {
                Ok(intro) => {
                    introduction.set(Some(intro));
                    status_banner.set(Some((
                        "success".to_string(),
                        "Sent! If they say yes too, we'll swap your contact cards right here."
                            .to_string(),
                    )));
                }
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_approve_intro = move |_| {
        let Some(ptid) = pair_thread_id.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match api::approve_introduction(ptid).await {
                Ok(intro) => {
                    let released = intro.status == IntroStatus::Released && intro.card.is_some();
                    introduction.set(Some(intro));
                    status_banner.set(Some((
                        "success".to_string(),
                        if released {
                            "It's a match! Your contact cards are unlocked below."
                                .to_string()
                        } else {
                            "You're in! Just waiting to see if they say yes too."
                                .to_string()
                        },
                    )));
                }
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    view! {
        <section class="page-container">
            <div class="hero-header">
                <div>
                    <h1>"Date Replay & Notes"</h1>
                    <p class="subtitle">
                        "Rewatch the date from any angle, jump to your favorite lines, save a video clip, and decide if you'd like to meet for real."
                    </p>
                </div>
                {is_debug_mode().then(|| view! {
                    <div class="pill-row">
                        <span class="pill">
                            {if webcodecs_caps.supports_local_webcodecs_export() {
                                "WebCodecs VideoEncoder Ready"
                            } else {
                                "WebCodecs Unavailable (Desktop Exporter Supported)"
                            }}
                        </span>
                    </div>
                })}
            </div>

            {move || status_banner.get().map(|(lvl, msg)| {
                let cls = format!("status-banner {lvl}");
                view! { <div class="banner-stack"><div class=cls><span>{msg}</span></div></div> }
            })}

            <div class="live-layout">
                // Left column: Local 3D Replay Player + Scrubber + Camera Switcher + WebCodecs Export
                <div style="display:flex; flex-direction:column; gap:1rem;">
                    <DateViewportCanvas
                        avatars=replay_avatars
                        camera_mode=camera_mode
                        setting_slug=setting_slug
                        splat_bytes=splat_bytes
                        canvas_ref_out=canvas_ref
                    />

                    <div class="card">
                        <div class="card-header" style="margin-bottom:0.65rem;">
                            <div class="pill-row">
                                <button
                                    class="btn btn-sm btn-primary"
                                    on:click=move |_| is_playing.update(|p| *p = !*p)
                                >
                                    {move || if is_playing.get() { "⏸ Pause" } else { "▶ Play" }}
                                </button>
                                <span class="pill mono">
                                    {move || format!(
                                        "{} / {}",
                                        format_timestamp_ms(playback_ms.get()),
                                        format_timestamp_ms(total_duration_ms.get())
                                    )}
                                </span>
                            </div>
                            <div class="pill-row">
                                <button class="btn btn-sm" on:click=on_export_video>
                                    "Download Video"
                                </button>
                                <button
                                    class="btn btn-sm btn-primary"
                                    disabled=move || uploading_recording.get()
                                    on:click=on_upload_recording
                                >
                                    {move || if uploading_recording.get() {
                                        "Saving…"
                                    } else {
                                        "Save to My Archive"
                                    }}
                                </button>
                            </div>
                        </div>

                        <input
                            class="scrubber"
                            type="range"
                            min="0"
                            max=move || total_duration_ms.get().to_string()
                            step="16"
                            prop:value=move || playback_ms.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<u64>() {
                                    playback_ms.set(v);
                                }
                            }
                        />

                        {move || export_status.get().map(|st| view! {
                            <p class="status-banner info" style="margin-top:0.75rem;">
                                <span>{st.message}</span>
                            </p>
                        })}

                        <div class="pill-row" style="margin-top:0.8rem;">
                            <button
                                class=move || if camera_mode.get() == CameraMode::DirectorAuto { "btn btn-sm btn-active" } else { "btn btn-sm" }
                                on:click=move |_| camera_mode.set(CameraMode::DirectorAuto)
                            >{pretty_camera_mode(CameraMode::DirectorAuto)}</button>
                            <button
                                class=move || if camera_mode.get() == CameraMode::FollowMyAgent { "btn btn-sm btn-active" } else { "btn btn-sm" }
                                on:click=move |_| camera_mode.set(CameraMode::FollowMyAgent)
                            >{pretty_camera_mode(CameraMode::FollowMyAgent)}</button>
                            <button
                                class=move || if camera_mode.get() == CameraMode::FollowPartnerAgent { "btn btn-sm btn-active" } else { "btn btn-sm" }
                                on:click=move |_| camera_mode.set(CameraMode::FollowPartnerAgent)
                            >{pretty_camera_mode(CameraMode::FollowPartnerAgent)}</button>
                            <button
                                class=move || if camera_mode.get() == CameraMode::FreeFly { "btn btn-sm btn-active" } else { "btn btn-sm" }
                                on:click=move |_| camera_mode.set(CameraMode::FreeFly)
                            >{pretty_camera_mode(CameraMode::FreeFly)}</button>
                        </div>
                    </div>

                    // Post-Date Agent Debrief Card (10:1:1a)
                    <div class="card">
                        <div class="card-header">
                            <h2 class="card-title">"Your Agent's Take"</h2>
                            {move || debrief.get().map(|d| view! {
                                <span class="pill pill-gold">{format!("Spark: {}%", d.overall_score_0_to_100)}</span>
                            })}
                        </div>
                        {move || match debrief.get() {
                            Some(d) => {
                                let rec_label = match d.recommendation {
                                    DebriefRecommendation::SecondAgentDate => "Verdict: Send us on date #2!",
                                    DebriefRecommendation::ProposeHumanIntro => "Verdict: You two should totally meet!",
                                    DebriefRecommendation::Pass => "Verdict: Sweet chat, probably not a match.",
                                };
                                view! {
                                    <div>
                                        <p><strong>{rec_label}</strong></p>
                                        <p>{d.chemistry_summary}</p>
                                        <div class="pill-row" style="margin-bottom:0.7rem;">
                                            {d.green_flags.into_iter().map(|g| view! {
                                                <span class="pill pill-green">{format!("+ {g}")}</span>
                                            }).collect_view()}
                                            {d.red_flags.into_iter().map(|r| view! {
                                                <span class="pill pill-red">{format!("! {r}")}</span>
                                            }).collect_view()}
                                        </div>
                                        {if !d.highlight_timestamps_ms.is_empty() {
                                            view! {
                                                <div class="pill-row">
                                                    <span class="muted">"Best moments:"</span>
                                                    {d.highlight_timestamps_ms.into_iter().map(|ts| {
                                                        let seek_fn = seek_to_ms.clone();
                                                        view! {
                                                            <button
                                                                class="btn btn-sm"
                                                                on:click=move |_| seek_fn(ts, None)
                                                            >{format_timestamp_ms(ts)}</button>
                                                        }
                                                    }).collect_view()}
                                                </div>
                                            }.into_any()
                                        } else {
                                            view! { <div/> }.into_any()
                                        }}
                                    </div>
                                }.into_any()
                            }
                            None => view! {
                                <p class="muted">"Your agent is still jotting down their thoughts — check back in a moment."</p>
                            }.into_any(),
                        }}
                    </div>
                </div>

                // Right column: Clickable Transcript + Double-Opt-In Human Introduction
                <div style="display:flex; flex-direction:column; gap:1rem;">
                    <div class="card">
                        <div class="card-header">
                            <h2 class="card-title">"Full Conversation"</h2>
                            <span class="pill">{move || format!("{} lines", transcript.get().len())}</span>
                        </div>
                        <p class="muted" style="margin-top:0;">"Click any line to jump right to that moment."</p>
                        <div class="transcript-list">
                            {move || {
                                let cur = playback_ms.get();
                                transcript.get().into_iter().map(|entry| {
                                    let offset = entry.offset_ms;
                                    let stem = entry.audio_stem_gcs_uri.clone();
                                    let active = cur >= offset && cur <= offset + 4_500;
                                    let seek_fn = seek_to_ms.clone();
                                    view! {
                                        <button
                                            class=if active { "transcript-row active" } else { "transcript-row" }
                                            on:click=move |_| seek_fn(offset, stem.clone())
                                        >
                                            <span class="speech-bubble-speaker mono">
                                                {match pretty_transcript_kind(entry.entry_kind) {
                                                    Some(kind) => format!("{} • {kind}", format_timestamp_ms(offset)),
                                                    None => format_timestamp_ms(offset),
                                                }}
                                            </span>
                                            <span>{entry.display_text}</span>
                                        </button>
                                    }
                                }).collect_view()
                            }}
                        </div>
                    </div>

                    // Double-Opt-In Human Introduction Gate (10:2:1b - 10:2:1c)
                    <div class="card intro-reveal-card">
                        <div class="card-header">
                            <h2 class="card-title">"Meet for Real?"</h2>
                            <span class="pill pill-gold">"Private until you both say yes"</span>
                        </div>
                        <p class="muted">
                            "Your contact info stays locked away unless you both decide you'd like to meet."
                        </p>
                        {move || match introduction.get() {
                            Some(intro) => view! {
                                <div>
                                    <div class="pill-row" style="margin-bottom:0.8rem;">
                                        <span class=if intro.human_a_approved { "pill pill-green" } else { "pill" }>
                                            {if intro.human_a_approved { "Side 1: Ready ✓" } else { "Side 1: Deciding…" }}
                                        </span>
                                        <span class=if intro.human_b_approved { "pill pill-green" } else { "pill" }>
                                            {if intro.human_b_approved { "Side 2: Ready ✓" } else { "Side 2: Deciding…" }}
                                        </span>
                                    </div>
                                    <button class="btn btn-primary" on:click=on_approve_intro>
                                        "Yes, Let's Meet — Share My Contact Card"
                                    </button>
                                    {intro.card.map(|card| view! {
                                        <div class="card" style="margin-top:1rem; background:rgba(13,8,24,0.86);">
                                            <h3 class="card-title" style="font-size:1.2rem;">"Say Hello!"</h3>
                                            <p>{card.intro_note}</p>
                                            <div class="grid-2">
                                                <div>
                                                    <strong>{card.human_a_contact.full_name}</strong>
                                                    <div class="muted">{card.human_a_contact.email}</div>
                                                    {card.human_a_contact.phone.map(|p| view! { <div class="muted">{p}</div> })}
                                                    {card.human_a_contact.instagram_or_socials.map(|s| view! { <div class="muted">{s}</div> })}
                                                </div>
                                                <div>
                                                    <strong>{card.human_b_contact.full_name}</strong>
                                                    <div class="muted">{card.human_b_contact.email}</div>
                                                    {card.human_b_contact.phone.map(|p| view! { <div class="muted">{p}</div> })}
                                                    {card.human_b_contact.instagram_or_socials.map(|s| view! { <div class="muted">{s}</div> })}
                                                </div>
                                            </div>
                                            <div class="pill-row" style="margin-top:0.75rem;">
                                                {card.suggested_first_date_ideas.into_iter().map(|idea| view! {
                                                    <span class="pill pill-gold">{idea}</span>
                                                }).collect_view()}
                                            </div>
                                        </div>
                                    })}
                                </div>
                            }.into_any(),
                            None => view! {
                                <div class="pill-row">
                                    <button class="btn btn-primary" on:click=on_propose_intro>
                                        "Ask to Meet in Real Life"
                                    </button>
                                    <button class="btn" on:click=on_approve_intro>
                                        "Yes, Let's Meet — Share My Contact Card"
                                    </button>
                                </div>
                            }.into_any(),
                        }}
                    </div>
                </div>
            </div>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dma_domain::AgentId;
    use dma_proto::{
        AgentIntentCommand, MoveTarget, ReplayEvent, ReplayHeader, SpeakCommand,
    };

    #[test]
    fn formats_timestamps_and_evaluates_default_replay_avatars() {
        assert_eq!(format_timestamp_ms(0), "00:00");
        assert_eq!(format_timestamp_ms(125_000), "02:05");
        let avatars = evaluate_default_replay_avatars(&[], 1_000, None);
        assert_eq!(avatars.len(), 2);
        assert_eq!(avatars[0].username, "@agent_a");
        assert_eq!(avatars[1].username, "@agent_b");
    }

    #[test]
    fn archive_replay_engine_interpolates_and_seeks_deterministically() {
        let agent_a = AgentId::new();
        let agent_b = AgentId::new();
        let mut manifest = dma_sim::builtin_settings().remove(0);
        manifest.spawn_point_a.position = Vec3::new(0.0, 0.0, 0.0);
        manifest.spawn_point_b.position = Vec3::new(3.0, 0.0, 0.0);

        let archive = ReplayArchive {
            header: ReplayHeader {
                version: 1,
                date_id: DateId::new(),
                setting_slug: manifest.slug.clone(),
                agent_a,
                agent_b,
                tick_hz: SIM_TICK_HZ,
            },
            manifest,
            events: vec![ReplayEvent {
                tick: 0,
                actor: agent_a,
                command: AgentIntentCommand {
                    move_to: Some(MoveTarget::Point(Vec3::new(1.35, 0.0, 0.0))),
                    speak: Some(SpeakCommand {
                        utterance_with_emotive_tags: "[warmly] Hello!".to_string(),
                        vocal_tone: None,
                    }),
                    ..Default::default()
                },
            }],
        };

        let bundle = ReplayBundle {
            archive,
            splat_cdn_url: None,
            audio_stems: Vec::new(),
            raw_replay_bytes: None,
        };
        let mut engine = ArchiveReplayEngine::from_bundle(&bundle, None, 2_000).unwrap();

        // Sub-tick 60-120 Hz interpolation at 25 ms (halfway between tick 0 and tick 1)
        let mid_tick = engine.sample_avatars(25, &[], None);
        assert!(mid_tick[0].position[0] > 0.01 && mid_tick[0].position[0] < 0.0675);

        // At 1000 ms (tick 20): moved 1.35 m/s * 1.0s = 1.35 m
        let at_1s = engine.sample_avatars(1_000, &[], None);
        assert!((at_1s[0].position[0] - 1.35).abs() < 1e-3);
        assert!(at_1s[0].is_speaking);

        // Backward scrub to 25 ms matches bit-for-bit
        let back = engine.sample_avatars(25, &[], None);
        assert!((back[0].position[0] - mid_tick[0].position[0]).abs() < 1e-6);
    }
}
