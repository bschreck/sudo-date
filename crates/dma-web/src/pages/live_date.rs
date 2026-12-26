// Implements 6:1:1d, 6:2:1e, 6:3:2a, 7:1:2b, 7:1:3a, 7:2:1d, 8:1:1a, 8:1:2a, 8:2:1a, 8:2:1b, 8:2:2a, 11:2:1a, 13:7:5e

use crate::api;
use crate::copy::{pretty_camera_mode, pretty_setting_name};
use crate::audio::SpatialAudioEngine;
use crate::components::{DateViewportCanvas, ViewportAvatar};
use dma_domain::{CameraMode, DateId, Username, WHISPER_MAX_CHARS};
use dma_proto::{
    BlockRequest, DateWorldEvent, ExtensionOffer, InnerThought, SpectatorFrame, WhisperMessage,
    WorldSnapshotDelta,
};
use dma_sim::{PoseInterpolator, SIM_TICK_MS};
use futures::StreamExt;
use gloo_net::websocket::Message;
use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::use_params_map;
use std::cell::RefCell;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::spawn_local;

#[derive(Debug, Default)]
struct SnapshotInterpolator {
    prev: Option<WorldSnapshotDelta>,
    curr: Option<WorldSnapshotDelta>,
    curr_received_ms: f64,
}

impl SnapshotInterpolator {
    fn push_snapshot(&mut self, snapshot: WorldSnapshotDelta, now_ms: f64) {
        self.prev = Some(self.curr.take().unwrap_or_else(|| snapshot.clone()));
        self.curr = Some(snapshot);
        self.curr_received_ms = now_ms;
    }

    fn sample_avatars(&self, now_ms: f64) -> Vec<ViewportAvatar> {
        let (Some(prev), Some(curr)) = (&self.prev, &self.curr) else {
            return Vec::new();
        };
        let tick_delta = curr.tick.saturating_sub(prev.tick).max(1);
        let interval_secs = (tick_delta as f32) * ((SIM_TICK_MS as f32) / 1000.0);
        let elapsed_secs = ((now_ms - self.curr_received_ms) / 1000.0).max(0.0) as f32;
        let alpha = (elapsed_secs / interval_secs).clamp(0.0, 1.0);

        curr.avatars
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let a = &prev.avatars[i];
                let pose = PoseInterpolator::between(
                    a.pose,
                    a.velocity,
                    b.pose,
                    b.velocity,
                    alpha,
                    interval_secs,
                );
                let mut av = ViewportAvatar::from_frame(b, i);
                av.position = [pose.position.x, pose.position.y, pose.position.z];
                av.yaw_rad = pose.yaw_rad;
                if av.is_speaking && av.viseme_amplitude <= 0.01 {
                    let t = (now_ms / 1000.0) as f32;
                    av.viseme_amplitude =
                        ((t * 14.0).sin().abs() * 0.65 + (t * 23.0).cos().abs() * 0.35)
                            .clamp(0.12, 1.0);
                }
                av
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TickerEntry {
    pub id: String,
    pub badge: String,
    pub text: String,
}

fn format_mm_ss(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
}

#[component]
pub fn LiveDatePage() -> impl IntoView {
    let params = use_params_map();
    let date_id_memo = Memo::new(move |_| {
        params
            .read()
            .get("id")
            .and_then(|raw| DateId::from_str(&raw).ok())
    });

    let camera_mode = RwSignal::new(CameraMode::DirectorAuto);
    let setting_slug = RwSignal::new("sunset-rooftop-bistro".to_string());
    let avatars = RwSignal::new(Vec::<ViewportAvatar>::new());
    let remaining_ms = RwSignal::new(300_000u64);
    let elapsed_ms = RwSignal::new(0u64);
    let pending_extension = RwSignal::new(Option::<ExtensionOffer>::None);
    let private_thought = RwSignal::new(Option::<InnerThought>::None);
    let private_whispers = RwSignal::new(Vec::<WhisperMessage>::new());
    let is_public_lounge = RwSignal::new(false);
    let activity_label = RwSignal::new("Getting settled in…".to_string());
    let ticker = RwSignal::new(Vec::<TickerEntry>::new());

    let sponsor_voice = RwSignal::new(false);
    let public_opt_in = RwSignal::new(false);
    let audio_muted = RwSignal::new(false);
    let whisper_text = RwSignal::new(String::new());
    let status_banner = RwSignal::new(Option::<(String, String)>::None);
    let partner_username = RwSignal::new(Option::<Username>::None);

    let audio_engine: Rc<RefCell<Option<SpatialAudioEngine>>> = Rc::new(RefCell::new(None));
    let audio_for_ws = Rc::clone(&audio_engine);
    let audio_for_toggle = Rc::clone(&audio_engine);

    let snapshot_interp = Arc::new(Mutex::new(SnapshotInterpolator::default()));
    let mounted = RwSignal::new(true);
    on_cleanup(move || mounted.set(false));

    // 60-120 Hz client-side Hermite/slerp pose interpolation between 20 Hz server snapshots (6:1:1d)
    let interp_for_raf = Arc::clone(&snapshot_interp);
    Effect::new(move |_| {
        let raf_handle: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> =
            Rc::new(RefCell::new(None));
        let raf_handle_inner = Rc::clone(&raf_handle);
        let interp = Arc::clone(&interp_for_raf);

        let closure = Closure::wrap(Box::new(move |now_ms: f64| {
            if !mounted.get_untracked() {
                raf_handle_inner.borrow_mut().take();
                return;
            }
            let sampled = {
                let guard = interp.lock().expect("snapshot_interp lock");
                guard.sample_avatars(now_ms)
            };
            if !sampled.is_empty() {
                avatars.set(sampled);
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

    // Connect spectator WebSocket & fetch date metadata
    let interp_for_ws = Arc::clone(&snapshot_interp);
    Effect::new(move |_| {
        let Some(did) = date_id_memo.get() else {
            status_banner.set(Some((
                "error".to_string(),
                "Hmm, we couldn't find that date.".to_string(),
            )));
            return;
        };

        let audio_cell = Rc::clone(&audio_for_ws);
        let interp_ws = Arc::clone(&interp_for_ws);
        spawn_local(async move {
            if let Ok(summary) = api::fetch_date_summary(did).await {
                public_opt_in.set(summary.is_public_spectatable);
                partner_username.set(Some(summary.agent_b_username));
            }
            if let Ok(settings) = api::fetch_settings().await {
                if let Some(first) = settings.first() {
                    setting_slug.set(first.slug.clone());
                }
            }

            let ws = match api::open_spectator_ws(did) {
                Ok(ws) => ws,
                Err(err) => {
                    status_banner.set(Some(("warning".to_string(), err.to_string())));
                    return;
                }
            };

            let (_write, mut read) = ws.split();
            while let Some(Ok(msg)) = read.next().await {
                if let Message::Text(raw) = msg {
                    if let Ok(frame) = api::parse_spectator_frame_text(&raw) {
                        let SpectatorFrame {
                            snapshot,
                            pending_extension_offer,
                            private_inner_thought,
                            private_whispers: whispers,
                            is_public_lounge: lounge_mode,
                        } = frame;

                        remaining_ms.set(snapshot.remaining_ms);
                        elapsed_ms.set(snapshot.total_elapsed_ms);
                        pending_extension.set(pending_extension_offer);
                        is_public_lounge.set(lounge_mode);

                        if let Some(thought) = private_inner_thought {
                            private_thought.set(Some(thought));
                        }
                        if !whispers.is_empty() {
                            private_whispers.set(whispers);
                        }

                        if let Some(state_str) = snapshot.activity_state.as_str() {
                            activity_label.set(state_str.to_string());
                        } else if let Some(phase) =
                            snapshot.activity_state.get("state").and_then(|v| v.as_str())
                        {
                            activity_label.set(phase.to_string());
                        }

                        let now_ms = web_sys::window()
                            .and_then(|w| w.performance())
                            .map(|p| p.now())
                            .unwrap_or(0.0);
                        let sampled = {
                            let mut guard = interp_ws.lock().expect("snapshot_interp lock");
                            guard.push_snapshot(snapshot.clone(), now_ms);
                            guard.sample_avatars(now_ms)
                        };
                        if !sampled.is_empty() {
                            avatars.set(sampled);
                        }

                        for ev in snapshot.events {
                            match ev {
                                DateWorldEvent::SpeechSpoken {
                                    seq_no,
                                    agent_id,
                                    display_text,
                                    audio_url,
                                    ..
                                } => {
                                    let speaker_idx = snapshot
                                        .avatars
                                        .iter()
                                        .position(|a| a.agent_id == agent_id)
                                        .unwrap_or(0);
                                    let speaker_handle = snapshot.avatars[speaker_idx]
                                        .username
                                        .canonical_handle();
                                    let speaker_pos = [
                                        snapshot.avatars[speaker_idx].pose.position.x,
                                        snapshot.avatars[speaker_idx].pose.position.y,
                                        snapshot.avatars[speaker_idx].pose.position.z,
                                    ];
                                    ticker.update(|rows| {
                                        rows.push(TickerEntry {
                                            id: format!("speech-{seq_no}"),
                                            badge: speaker_handle,
                                            text: display_text,
                                        });
                                    });

                                    if let Some(engine) = audio_cell.borrow().as_ref() {
                                        if let Some(url) = audio_url {
                                            // Cloneable path: spawn fetch/decode
                                            let url_owned = url;
                                            let engine_ref = Rc::clone(&audio_cell);
                                            spawn_local(async move {
                                                if let Some(eng) = engine_ref.borrow().as_ref() {
                                                    let _ = eng
                                                        .play_spatial_url(&url_owned, speaker_pos)
                                                        .await;
                                                }
                                            });
                                        } else {
                                            let _ = engine.play_unvoiced_chime(speaker_pos);
                                        }
                                    }
                                }
                                DateWorldEvent::AffordanceTriggered {
                                    affordance_id,
                                    summary,
                                    ..
                                } => {
                                    ticker.update(|rows| {
                                        rows.push(TickerEntry {
                                            id: format!("act-{}-{}", snapshot.tick, affordance_id),
                                            badge: affordance_id,
                                            text: summary,
                                        });
                                    });
                                }
                                DateWorldEvent::ExtensionAccepted {
                                    new_scheduled_duration_secs,
                                    ..
                                } => {
                                    let mins = new_scheduled_duration_secs / 60;
                                    status_banner.set(Some((
                                        "success".to_string(),
                                        format!("They're hitting it off! Date extended to {mins} minutes."),
                                    )));
                                }
                                DateWorldEvent::ThirtySecondWarning => {
                                    status_banner.set(Some((
                                        "warning".to_string(),
                                        "30 seconds left — time to say goodnight!"
                                            .to_string(),
                                    )));
                                }
                                DateWorldEvent::DateConcluded { reason } => {
                                    status_banner.set(Some((
                                        "info".to_string(),
                                        format!("That's a wrap! ({reason})"),
                                    )));
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        });
    });

    let on_toggle_audio = move |_| {
        let mut cell = audio_for_toggle.borrow_mut();
        if cell.is_none() {
            match SpatialAudioEngine::new() {
                Ok(eng) => {
                    eng.resume();
                    *cell = Some(eng);
                    audio_muted.set(false);
                }
                Err(err) => {
                    status_banner.set(Some(("warning".to_string(), err)));
                }
            }
        } else if let Some(eng) = cell.as_mut() {
            let next = !eng.is_muted();
            eng.set_muted(next);
            audio_muted.set(next);
        }
    };

    let on_toggle_sponsor = move |_| {
        let Some(did) = date_id_memo.get_untracked() else {
            return;
        };
        let next = !sponsor_voice.get_untracked();
        spawn_local(async move {
            match api::set_sponsor_partner_voice(did, next).await {
                Ok(res) => {
                    sponsor_voice.set(res.enabled);
                    status_banner.set(Some((
                        "success".to_string(),
                        if res.enabled {
                            "You're paying for their voice on this date too.".to_string()
                        } else {
                            "You're no longer paying for their voice.".to_string()
                        },
                    )));
                }
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_toggle_public = move |_| {
        let Some(did) = date_id_memo.get_untracked() else {
            return;
        };
        let next = !public_opt_in.get_untracked();
        spawn_local(async move {
            match api::set_public_lounge_opt_in(did, next).await {
                Ok(res) => {
                    public_opt_in.set(next);
                    status_banner.set(Some((
                        "info".to_string(),
                        if res.is_public_spectatable {
                            "Both of you said yes — this date is now open in the Live Lounge."
                                .to_string()
                        } else if next {
                            "You're open to visitors. Waiting to see if the other side agrees.".to_string()
                        } else {
                            "Keeping this one private.".to_string()
                        },
                    )));
                }
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_send_whisper = move |_| {
        let Some(did) = date_id_memo.get_untracked() else {
            return;
        };
        let msg = whisper_text.get_untracked();
        if msg.trim().is_empty() {
            return;
        }
        if msg.chars().count() > WHISPER_MAX_CHARS {
            status_banner.set(Some((
                "warning".to_string(),
                format!("Keep whispers under {WHISPER_MAX_CHARS} characters so your agent can catch it quickly."),
            )));
            return;
        }
        spawn_local(async move {
            match api::send_whisper(did, &msg).await {
                Ok(()) => {
                    whisper_text.set(String::new());
                    status_banner.set(Some((
                        "success".to_string(),
                        "Whisper sent — your agent will hear it in a moment."
                            .to_string(),
                    )));
                }
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_emergency_block = move |_| {
        let Some(target) = partner_username.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match api::create_block(&BlockRequest {
                target_username: target.clone(),
                reason: "Blocked during live date".to_string(),
            })
            .await
            {
                Ok(()) => status_banner.set(Some((
                    "error".to_string(),
                    format!("Blocked {target} and ended the date."),
                ))),
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    view! {
        <section class="page-container">
            <div class="hero-header">
                <div>
                    <h1>"Live Date"</h1>
                    <p class="subtitle">
                        {move || format!("{} • {}", pretty_setting_name(&setting_slug.get()), activity_label.get())}
                    </p>
                </div>
                <div class="pill-row">
                    <span class=move || if remaining_ms.get() <= 30_000 { "pill pill-red mono" } else { "pill pill-gold mono" }>
                        {move || format!("⏱ {} left", format_mm_ss(remaining_ms.get()))}
                    </span>
                    <span class="pill mono">
                        {move || format!("Elapsed {}", format_mm_ss(elapsed_ms.get()))}
                    </span>
                    {move || date_id_memo.get().map(|id| {
                        let href = format!("/dates/{id}/archive");
                        view! { <A href=href attr:class="btn btn-sm">"Replay & Notes"</A> }
                    })}
                </div>
            </div>

            {move || status_banner.get().map(|(lvl, msg)| {
                let cls = format!("status-banner {lvl}");
                view! { <div class="banner-stack"><div class=cls><span>{msg}</span></div></div> }
            })}

            // Mutual Extension Offer Banner (7:1:2b)
            {move || pending_extension.get().map(|offer| view! {
                <div class="banner-stack">
                    <div class="status-banner warning">
                        <span>
                            {format!(
                                "Your agent asked for +{} more minutes — waiting to see if they say yes!",
                                offer.increment_minutes
                            )}
                        </span>
                    </div>
                </div>
            })}

            <div class="live-layout">
                // Left column: 3D Viewport + 4-mode Camera Toolbar + Date Controls
                <div style="display:flex; flex-direction:column; gap:1rem;">
                    <DateViewportCanvas
                        avatars=avatars
                        camera_mode=camera_mode
                        setting_slug=setting_slug
                    />

                    <div class="card">
                        <div class="card-header" style="margin-bottom:0.6rem;">
                            <strong style="color:var(--accent-blush);">"Camera"</strong>
                            <div class="pill-row">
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
                        <div class="pill-row">
                            <button class="btn btn-sm" on:click=on_toggle_audio>
                                {move || if audio_muted.get() { "Sound Off (Click to Listen)" } else { "Mute Sound" }}
                            </button>
                            <Show when=move || !is_public_lounge.get()>
                                <button
                                    class=move || if sponsor_voice.get() { "btn btn-sm btn-primary" } else { "btn btn-sm" }
                                    on:click=on_toggle_sponsor
                                >
                                    {move || if sponsor_voice.get() { "Paying for Their Voice ✓" } else { "Pay for Their Voice on This Date" }}
                                </button>
                                <button
                                    class=move || if public_opt_in.get() { "btn btn-sm btn-active" } else { "btn btn-sm" }
                                    on:click=on_toggle_public
                                >
                                    {move || if public_opt_in.get() { "Open to Live Lounge ✓" } else { "Let Others Watch" }}
                                </button>
                                <button class="btn btn-sm btn-danger" on:click=on_emergency_block>
                                    "End Date & Block"
                                </button>
                            </Show>
                        </div>
                    </div>
                </div>

                // Right column: Asymmetric Private HUD (8:2:1a-b) + Live Transcript Ticker
                <div style="display:flex; flex-direction:column; gap:1rem;">
                    <Show when=move || !is_public_lounge.get()>
                        <div class="card">
                            <div class="card-header">
                                <h2 class="card-title">"Inside Their Head"</h2>
                                <span class="pill pill-gold">"Just for you"</span>
                            </div>
                            {move || match private_thought.get() {
                                Some(t) => view! {
                                    <div>
                                        <div style="display:flex; justify-content:space-between; align-items:center; margin-bottom:0.35rem;">
                                            <span class="field-label">"Spark Meter"</span>
                                            <strong class="mono" style="color:var(--accent-gold);">
                                                {format!("{}%", t.compatibility_estimate_0_to_100)}
                                            </strong>
                                        </div>
                                        <div class="compat-meter" style="margin-bottom:0.8rem;">
                                            <div
                                                class="compat-meter-fill"
                                                style=format!("width: {}%;", t.compatibility_estimate_0_to_100.min(100))
                                            />
                                        </div>
                                        <p style="margin:0; font-style:italic; color:var(--accent-blush);">
                                            {format!("\"{}\"", t.thought)}
                                        </p>
                                    </div>
                                }.into_any(),
                                None => view! {
                                    <p class="muted">"Listening in on their first impressions…"</p>
                                }.into_any(),
                            }}
                        </div>

                        <div class="card">
                            <div class="card-header">
                                <h2 class="card-title">"Whisper to Your Agent"</h2>
                                <span class="pill">{move || format!("{}/{}", whisper_text.get().chars().count(), WHISPER_MAX_CHARS)}</span>
                            </div>
                            <p class="muted" style="margin-top:0;">
                                "Just between you two (up to 6 every 5 min) — never saved or shown to their date."
                            </p>
                            <div class="field-group">
                                <textarea
                                    class="textarea"
                                    placeholder="Ask about their weekend hiking spots or suggest trying the telescope!"
                                    prop:value=move || whisper_text.get()
                                    on:input=move |ev| whisper_text.set(event_target_value(&ev))
                                />
                            </div>
                            <button class="btn btn-primary" on:click=on_send_whisper>"Whisper"</button>
                            <div style="margin-top:0.75rem; display:flex; flex-direction:column; gap:0.35rem;">
                                {move || private_whispers.get().into_iter().map(|w| view! {
                                    <div class="pill" style="justify-content:space-between;">
                                        <span>{w.message}</span>
                                    </div>
                                }).collect_view()}
                            </div>
                        </div>
                    </Show>

                    <div class="card">
                        <div class="card-header">
                            <h2 class="card-title">"What They're Saying"</h2>
                            <span class="pill">{move || format!("{} lines", ticker.get().len())}</span>
                        </div>
                        <div class="transcript-list">
                            {move || ticker.get().into_iter().rev().map(|row| view! {
                                <div class="transcript-row">
                                    <span class="speech-bubble-speaker">{row.badge}</span>
                                    <span>{row.text}</span>
                                </div>
                            }).collect_view()}
                        </div>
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
    use dma_proto::{AvatarFrameState, Pose3D, Vec3};

    #[test]
    fn snapshot_interpolator_smooths_20hz_frames_at_high_refresh() {
        let agent_a = AgentId::new();
        let agent_b = AgentId::new();
        let make_frame = |id, name: &str, x: f32, vx: f32| AvatarFrameState {
            agent_id: id,
            username: Username::parse(name).unwrap(),
            pose: Pose3D {
                position: Vec3::new(x, 0.0, 0.0),
                ..Default::default()
            },
            velocity: Vec3::new(vx, 0.0, 0.0),
            active_gesture: None,
            is_speaking: false,
            viseme_amplitude: 0.0,
            speech_bubble: None,
        };
        let make_snap = |tick: u64, ax: f32, avx: f32| WorldSnapshotDelta {
            date_id: DateId::new(),
            tick,
            remaining_ms: 300_000 - tick * SIM_TICK_MS,
            total_elapsed_ms: tick * SIM_TICK_MS,
            avatars: [
                make_frame(agent_a, "alpha", ax, avx),
                make_frame(agent_b, "bravo", 2.0, 0.0),
            ],
            activity_state: serde_json::json!({"state": "idle"}),
            events: Vec::new(),
        };

        let mut interp = SnapshotInterpolator::default();
        interp.push_snapshot(make_snap(0, 0.0, 1.35), 1000.0);
        interp.push_snapshot(make_snap(1, 0.0675, 1.35), 1050.0);

        let at_start = interp.sample_avatars(1050.0);
        assert!((at_start[0].position[0] - 0.0).abs() < 1e-5);

        // Halfway between 20 Hz snapshots (e.g. 60-120 Hz display frame at +25ms)
        let at_mid = interp.sample_avatars(1075.0);
        assert!(at_mid[0].position[0] > 0.02 && at_mid[0].position[0] < 0.05);

        let at_end = interp.sample_avatars(1100.0);
        assert!((at_end[0].position[0] - 0.0675).abs() < 1e-5);
    }
}
