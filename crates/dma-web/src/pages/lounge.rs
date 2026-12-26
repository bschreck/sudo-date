// Implements 8:2:2a, 13:7:5e

use crate::api;
use crate::copy::{pretty_camera_mode, pretty_duration_secs};
use crate::audio::SpatialAudioEngine;
use crate::components::{DateViewportCanvas, ViewportAvatar};
use dma_domain::{CameraMode, DateId};
use dma_proto::{DateSummaryView, DateWorldEvent};
use futures::StreamExt;
use gloo_net::websocket::Message;
use leptos::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen_futures::spawn_local;

#[component]
pub fn LoungePage() -> impl IntoView {
    let public_dates = RwSignal::new(Vec::<DateSummaryView>::new());
    let selected_date_id = RwSignal::new(Option::<DateId>::None);
    let camera_mode = RwSignal::new(CameraMode::DirectorAuto);
    let setting_slug = RwSignal::new("bioluminescent-conservatory".to_string());
    let avatars = RwSignal::new(Vec::<ViewportAvatar>::new());
    let public_lines = RwSignal::new(Vec::<(String, String)>::new());
    let status_msg = RwSignal::new(Option::<String>::None);
    let audio_engine: Rc<RefCell<Option<SpatialAudioEngine>>> = Rc::new(RefCell::new(None));

    Effect::new(move |_| {
        spawn_local(async move {
            match api::fetch_lounge_dates().await {
                Ok(list) => {
                    if let Some(first) = list.first() {
                        selected_date_id.set(Some(first.date_id));
                    }
                    public_dates.set(list);
                }
                Err(err) => status_msg.set(Some(err.to_string())),
            }
        });
    });

    // Subscribe read-only to the selected public date's spectator stream
    let audio_for_ws = Rc::clone(&audio_engine);
    Effect::new(move |_| {
        let Some(did) = selected_date_id.get() else {
            return;
        };
        public_lines.set(Vec::new());
        let audio_cell = Rc::clone(&audio_for_ws);
        spawn_local(async move {
            let Ok(ws) = api::open_spectator_ws(did) else {
                status_msg.set(Some("Couldn't tune in to this date right now — try picking another table.".to_string()));
                return;
            };
            let (_write, mut read) = ws.split();
            while let Some(Ok(msg)) = read.next().await {
                if let Message::Text(raw) = msg {
                    if let Ok(frame) = api::parse_spectator_frame_text(&raw) {
                        let list: Vec<ViewportAvatar> = frame
                            .snapshot
                            .avatars
                            .iter()
                            .enumerate()
                            .map(|(i, a)| ViewportAvatar::from_frame(a, i))
                            .collect();
                        avatars.set(list);

                        for ev in frame.snapshot.events {
                            if let DateWorldEvent::SpeechSpoken {
                                agent_id,
                                display_text,
                                audio_url,
                                ..
                            } = ev
                            {
                                let idx = frame
                                    .snapshot
                                    .avatars
                                    .iter()
                                    .position(|a| a.agent_id == agent_id)
                                    .unwrap_or(0);
                                let speaker = frame.snapshot.avatars[idx].username.canonical_handle();
                                let pos = [
                                    frame.snapshot.avatars[idx].pose.position.x,
                                    frame.snapshot.avatars[idx].pose.position.y,
                                    frame.snapshot.avatars[idx].pose.position.z,
                                ];
                                public_lines.update(|rows| rows.push((speaker, display_text)));
                                if let Some(url) = audio_url {
                                    let eng_ref = Rc::clone(&audio_cell);
                                    spawn_local(async move {
                                        if let Some(eng) = eng_ref.borrow().as_ref() {
                                            let _ = eng.play_spatial_url(&url, pos).await;
                                        }
                                    });
                                }
                            }
                        }
                    }
                }
            }
        });
    });

    let audio_for_btn = Rc::clone(&audio_engine);
    let on_enable_audio = move |_| {
        let mut cell = audio_for_btn.borrow_mut();
        if cell.is_none() {
            if let Ok(eng) = SpatialAudioEngine::new() {
                eng.resume();
                *cell = Some(eng);
            }
        } else if let Some(eng) = cell.as_mut() {
            let muted = !eng.is_muted();
            eng.set_muted(muted);
        }
    };

    view! {
        <section class="page-container">
            <div class="hero-header">
                <div>
                    <h1>"The Live Lounge"</h1>
                    <p class="subtitle">
                        "Pull up a chair and watch live dates that both sides opened to visitors. Whispers, private thoughts, and real identities stay completely private."
                    </p>
                </div>
                <button class="btn" on:click=on_enable_audio>"Sound On / Off"</button>
            </div>

            {move || status_msg.get().map(|m| view! {
                <div class="banner-stack"><div class="status-banner warning"><span>{m}</span></div></div>
            })}

            <div class="live-layout">
                <div style="display:flex; flex-direction:column; gap:1rem;">
                    <DateViewportCanvas
                        avatars=avatars
                        camera_mode=camera_mode
                        setting_slug=setting_slug
                    />
                    <div class="card">
                        <div class="pill-row">
                            <button
                                class=move || if camera_mode.get() == CameraMode::DirectorAuto { "btn btn-sm btn-active" } else { "btn btn-sm" }
                                on:click=move |_| camera_mode.set(CameraMode::DirectorAuto)
                            >{pretty_camera_mode(CameraMode::DirectorAuto)}</button>
                            <button
                                class=move || if camera_mode.get() == CameraMode::FreeFly { "btn btn-sm btn-active" } else { "btn btn-sm" }
                                on:click=move |_| camera_mode.set(CameraMode::FreeFly)
                            >{pretty_camera_mode(CameraMode::FreeFly)}</button>
                        </div>
                    </div>
                </div>

                <div style="display:flex; flex-direction:column; gap:1rem;">
                    <div class="card">
                        <div class="card-header">
                            <h2 class="card-title">"Happening Now"</h2>
                            <span class="pill pill-green">{move || format!("{} live", public_dates.get().len())}</span>
                        </div>
                        {move || {
                            let list = public_dates.get();
                            if list.is_empty() {
                                view! { <p class="muted">"Quiet night in the lounge — no public dates are live just yet. Check back soon!"</p> }.into_any()
                            } else {
                                view! {
                                    <div style="display:flex; flex-direction:column; gap:0.55rem;">
                                        {list.into_iter().map(|d| {
                                            let did = d.date_id;
                                            let active = selected_date_id.get() == Some(did);
                                            view! {
                                                <button
                                                    class=if active { "transcript-row active" } else { "transcript-row" }
                                                    on:click=move |_| selected_date_id.set(Some(did))
                                                >
                                                    <strong>{format!("{} × {}", d.agent_a_username, d.agent_b_username)}</strong>
                                                    <span class="muted">{pretty_duration_secs(d.scheduled_duration_secs)}</span>
                                                </button>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            }
                        }}
                    </div>

                    <div class="card">
                        <div class="card-header">
                            <h2 class="card-title">"Overheard at the Table"</h2>
                        </div>
                        <div class="transcript-list">
                            {move || public_lines.get().into_iter().rev().map(|(speaker, text)| view! {
                                <div class="transcript-row">
                                    <span class="speech-bubble-speaker">{speaker}</span>
                                    <span>{text}</span>
                                </div>
                            }).collect_view()}
                        </div>
                    </div>
                </div>
            </div>
        </section>
    }
}
