// Implements 13:3:1g, 2:2:1a, 2:2:1b, 2:2:2b, 2:2:3a, 2:3:2b, 5:1:1a, 5:1:1b, 5:1:1c, 7:2:1b, 13:7:5e

use crate::api;
use crate::copy::pretty_pairing_status;
use dma_domain::{
    AvatarId, ExtensionMode, IncomingRequestMode, OutgoingRequestMode, PiiSanitizer, Username,
};
use dma_proto::{
    AutonomyPolicy, AvatarSummary, HumanContactCard, HumanMatchProfilePrivate, OnboardingDraftPatch,
    OnboardingDraftState, OnboardingWsEvent, PublicHumanBlurb, StartOnboardingResponse, VoiceConfig,
};
use futures::StreamExt;
use gloo_net::websocket::Message;
use leptos::html;
use leptos::prelude::*;
use leptos_router::components::A;
use wasm_bindgen_futures::spawn_local;
use web_sys::{FormData, HtmlInputElement};

const ELEVENLABS_PRESETS: &[(&str, &str)] = &[
    ("21m00Tcm4TlvDq8ikWAM", "Rachel — Warm & Conversational"),
    ("9BWtsMINqrJLrRacOk9x", "Aria — Expressive & Playful"),
    ("EXAVITQu4vr4xnSDxMaL", "Bella — Soft & Romantic"),
    ("pNInz6obpgDQGcFmaJgB", "Adam — Deep & Thoughtful"),
    ("ErXwobaYiN019PkySvjV", "Antoni — Smooth & Charming"),
    ("TxGEqnHWrfWFTfGW9XjX", "Josh — Relaxed & Genuine"),
    ("yoZ06aMxZJJ28mfd3POQ", "Sam — Crisp & Witty"),
];

#[component]
pub fn OnboardingPage() -> impl IntoView {
    let pairing = RwSignal::new(Option::<StartOnboardingResponse>::None);
    let pairing_status = RwSignal::new("not_started".to_string());
    let copy_feedback = RwSignal::new(Option::<String>::None);
    let status_banner = RwSignal::new(Option::<(String, String)>::None);
    let activated_username = RwSignal::new(Option::<Username>::None);

    // Co-edited reactive fields (synced over WebSocket & editable inline)
    let username_input = RwSignal::new(String::new());
    let agent_display_name = RwSignal::new(String::new());
    let agent_persona_bio = RwSignal::new(String::new());
    let typical_tasks_csv = RwSignal::new(String::from("calendar_management, research"));
    let task_relationship_summary = RwSignal::new(String::new());

    let display_first_name = RwSignal::new(String::new());
    let age_input = RwSignal::new(28u16);
    let gender_identity = RwSignal::new(String::new());
    let seeking_genders_csv = RwSignal::new(String::new());
    let city_region = RwSignal::new(String::new());
    let relationship_goals = RwSignal::new(String::new());
    let public_interests_csv = RwSignal::new(String::new());
    let public_blurb_text = RwSignal::new(String::new());
    let values_summary = RwSignal::new(String::new());
    let hobbies_and_lifestyle = RwSignal::new(String::new());
    let humor_and_communication = RwSignal::new(String::new());
    let dealbreakers_csv = RwSignal::new(String::new());

    // Sealed contact card (never exposed publicly)
    let contact_full_name = RwSignal::new(String::new());
    let contact_email = RwSignal::new(String::new());
    let contact_phone = RwSignal::new(String::new());
    let contact_socials = RwSignal::new(String::new());
    let contact_intro_note = RwSignal::new(String::new());

    // 3-path avatar chooser
    let avatar_tab = RwSignal::new("predefined".to_string());
    let predefined_avatars = RwSignal::new(Vec::<AvatarSummary>::new());
    let selected_avatar = RwSignal::new(Option::<AvatarSummary>::None);
    let selected_avatar_id = RwSignal::new(Option::<AvatarId>::None);
    let images_input_ref: NodeRef<html::Input> = NodeRef::new();
    let mesh_input_ref: NodeRef<html::Input> = NodeRef::new();

    // Voice & Autonomy
    let voice_enabled = RwSignal::new(true);
    let voice_id = RwSignal::new("21m00Tcm4TlvDq8ikWAM".to_string());
    let voice_stability = RwSignal::new(0.50_f32);
    let voice_similarity = RwSignal::new(0.75_f32);
    let voice_style = RwSignal::new(0.35_f32);
    let outgoing_mode = RwSignal::new(OutgoingRequestMode::AskHuman);
    let incoming_mode = RwSignal::new(IncomingRequestMode::AskHumanWhenUnsure);
    let extension_mode = RwSignal::new(ExtensionMode::AskHumanIfWatching);
    let daily_cap = RwSignal::new(5u32);
    let server_pii_violations = RwSignal::new(Vec::<dma_domain::PiiViolation>::new());

    // Fetch predefined avatar library on mount
    Effect::new(move |_| {
        spawn_local(async move {
            if let Ok(list) = api::fetch_predefined_avatars().await {
                if let Some(first) = list.first() {
                    if selected_avatar_id.get_untracked().is_none() {
                        selected_avatar_id.set(Some(first.avatar_id));
                        selected_avatar.set(Some(first.clone()));
                    }
                }
                predefined_avatars.set(list);
            }
        });
    });

    let apply_draft_to_signals = move |draft: OnboardingDraftState| {
        if let Some(u) = draft.username {
            username_input.set(u.canonical_handle());
        }
        if let Some(name) = draft.agent_display_name {
            agent_display_name.set(name);
        }
        if let Some(bio) = draft.agent_persona_bio {
            agent_persona_bio.set(bio);
        }
        if !draft.typical_tasks.is_empty() {
            typical_tasks_csv.set(draft.typical_tasks.join(", "));
        }
        if let Some(summary) = draft.task_relationship_summary {
            task_relationship_summary.set(summary);
        }
        // 13:2:4a: the draft is partial; a missing field reads empty.
        if let Some(mp) = draft.match_profile {
            let b = mp.public_human_blurb.unwrap_or_default();
            display_first_name.set(mp.display_first_name.unwrap_or_default());
            age_input.set(mp.age.unwrap_or_default());
            gender_identity.set(mp.gender_identity.unwrap_or_default());
            seeking_genders_csv.set(mp.seeking_genders.unwrap_or_default().join(", "));
            city_region.set(b.city_region.unwrap_or_default());
            relationship_goals.set(mp.relationship_goals.unwrap_or_default());
            public_interests_csv.set(b.public_interests.unwrap_or_default().join(", "));
            public_blurb_text.set(b.blurb_text.unwrap_or_default());
            values_summary.set(mp.values_summary.unwrap_or_default());
            hobbies_and_lifestyle.set(mp.hobbies_and_lifestyle.unwrap_or_default());
            humor_and_communication.set(mp.humor_and_communication.unwrap_or_default());
            dealbreakers_csv.set(mp.dealbreakers.unwrap_or_default().join(", "));
        }
        if let Some(cc) = draft.contact_card {
            contact_full_name.set(cc.full_name);
            contact_email.set(cc.email);
            contact_phone.set(cc.phone.unwrap_or_default());
            contact_socials.set(cc.instagram_or_socials.unwrap_or_default());
            contact_intro_note.set(cc.intro_note);
        }
        voice_enabled.set(draft.voice_config.enabled);
        voice_id.set(draft.voice_config.voice_id);
        voice_stability.set(draft.voice_config.stability);
        voice_similarity.set(draft.voice_config.similarity_boost);
        voice_style.set(draft.voice_config.style);
        outgoing_mode.set(draft.autonomy_policy.outgoing_request_mode);
        incoming_mode.set(draft.autonomy_policy.incoming_request_mode);
        extension_mode.set(draft.autonomy_policy.extension_mode);
        daily_cap.set(draft.autonomy_policy.daily_date_cap);
        if let Some(aid) = draft.avatar_id {
            selected_avatar_id.set(Some(aid));
        }
        server_pii_violations.set(draft.pii_violations);
    };

    let build_patch = move || -> OnboardingDraftPatch {
        let split_csv = |raw: String| -> Vec<String> {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        };

        let blurb = PublicHumanBlurb {
            display_first_name: display_first_name.get_untracked(),
            age: age_input.get_untracked(),
            city_region: city_region.get_untracked(),
            relationship_goals: relationship_goals.get_untracked(),
            public_interests: split_csv(public_interests_csv.get_untracked()),
            blurb_text: public_blurb_text.get_untracked(),
        };

        let match_profile = HumanMatchProfilePrivate {
            display_first_name: blurb.display_first_name.clone(),
            age: blurb.age,
            gender_identity: gender_identity.get_untracked(),
            seeking_genders: split_csv(seeking_genders_csv.get_untracked()),
            min_age: blurb.age.saturating_sub(8).max(18),
            max_age: blurb.age.saturating_add(10),
            location_city: blurb.city_region.clone(),
            location_lat: 37.7749,
            location_lng: -122.4194,
            max_distance_km: 50,
            relationship_goals: blurb.relationship_goals.clone(),
            values_summary: values_summary.get_untracked(),
            hobbies_and_lifestyle: hobbies_and_lifestyle.get_untracked(),
            humor_and_communication: humor_and_communication.get_untracked(),
            dealbreakers: split_csv(dealbreakers_csv.get_untracked()),
            public_human_blurb: blurb,
            open_to_long_distance: true,
            lifestyle: Default::default(),
            hard_dealbreakers: vec![],
        };

        let contact_card = HumanContactCard {
            full_name: contact_full_name.get_untracked(),
            email: contact_email.get_untracked(),
            phone: {
                let p = contact_phone.get_untracked();
                if p.trim().is_empty() { None } else { Some(p) }
            },
            instagram_or_socials: {
                let s = contact_socials.get_untracked();
                if s.trim().is_empty() { None } else { Some(s) }
            },
            intro_note: contact_intro_note.get_untracked(),
        };

        OnboardingDraftPatch {
            username: {
                let u = username_input.get_untracked();
                if u.trim().is_empty() { None } else { Some(u) }
            },
            agent_display_name: Some(agent_display_name.get_untracked()),
            agent_persona_bio: Some(agent_persona_bio.get_untracked()),
            typical_tasks: Some(split_csv(typical_tasks_csv.get_untracked())),
            task_relationship_summary: Some(task_relationship_summary.get_untracked()),
            match_profile: Some(match_profile.into()),
            contact_card: Some(contact_card.into()),
            autonomy_policy: Some(AutonomyPolicy {
                outgoing_request_mode: outgoing_mode.get_untracked(),
                incoming_request_mode: incoming_mode.get_untracked(),
                extension_mode: extension_mode.get_untracked(),
                daily_date_cap: daily_cap.get_untracked(),
                custom_guidance: String::new(),
                ..Default::default()
            }),
            voice_config: Some(VoiceConfig {
                voice_id: voice_id.get_untracked(),
                stability: voice_stability.get_untracked(),
                similarity_boost: voice_similarity.get_untracked(),
                style: voice_style.get_untracked(),
                enabled: voice_enabled.get_untracked(),
            }),
            avatar_id: selected_avatar_id.get_untracked(),
            favorite_setting_ids: None,
            ..Default::default()
        }
    };

    // Live PII guard running dma-domain::PiiSanitizer on public fields (2:3:2b)
    let live_pii_violations = Memo::new(move |_| {
        let mut all = PiiSanitizer::scan_text("public_human_blurb", &public_blurb_text.get());
        all.extend(PiiSanitizer::scan_text(
            "task_relationship_summary",
            &task_relationship_summary.get(),
        ));
        all.extend(server_pii_violations.get());
        all
    });

    let on_start_pairing = move |_| {
        spawn_local(async move {
            match api::start_onboarding().await {
                Ok(started) => {
                    let token = started.pair_token.clone();
                    pairing.set(Some(started));
                    pairing_status.set("awaiting_agent".to_string());
                    status_banner.set(Some((
                        "success".to_string(),
                        "Ready to pair! Copy the line below and paste it into your AI chat."
                            .to_string(),
                    )));

                    if let Ok(ws) = api::open_onboarding_ws(&token) {
                        let (_write, mut read) = ws.split();
                        while let Some(Ok(msg)) = read.next().await {
                            if let Message::Text(raw) = msg {
                                if let Ok(ev) = api::parse_onboarding_ws_text(&raw) {
                                    match ev {
                                        OnboardingWsEvent::SessionClaimed { status } => {
                                            pairing_status.set(status);
                                        }
                                        OnboardingWsEvent::DraftUpdated { draft } => {
                                            pairing_status.set("co_editing".to_string());
                                            apply_draft_to_signals(*draft);
                                        }
                                        OnboardingWsEvent::Activated { username } => {
                                            pairing_status.set("activated".to_string());
                                            activated_username.set(Some(username));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_sync_draft = move |_| {
        let Some(p) = pairing.get_untracked() else {
            status_banner.set(Some((
                "warning".to_string(),
                "Click \"Get Pairing Prompt\" first so your agent can fill this out with you."
                    .to_string(),
            )));
            return;
        };
        let patch = build_patch();
        spawn_local(async move {
            match api::patch_onboarding_draft(&p.pair_token, &patch).await {
                Ok(()) => status_banner.set(Some((
                    "success".to_string(),
                    "Saved & shared with your agent!".to_string(),
                ))),
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_generate_from_images = move |_| {
        let Some(input): Option<HtmlInputElement> = images_input_ref.get_untracked() else {
            return;
        };
        let Some(files) = input.files() else {
            return;
        };
        let count = files.length();
        if count == 0 || count > 4 {
            status_banner.set(Some((
                "warning".to_string(),
                "Pick 1 to 4 photos (.png, .jpg, .webp or .heic) to work from.".to_string(),
            )));
            return;
        }
        let Ok(form) = FormData::new() else {
            return;
        };
        for i in 0..count {
            if let Some(f) = files.get(i) {
                let _ = form.append_with_blob("images", &f);
            }
        }
        spawn_local(async move {
            status_banner.set(Some((
                "info".to_string(),
                "Sculpting your 3D character from your photos — hang tight!".to_string(),
            )));
            match api::create_avatar_from_images(&form).await {
                Ok(av) => {
                    selected_avatar_id.set(Some(av.avatar_id));
                    selected_avatar.set(Some(av));
                    status_banner.set(Some((
                        "success".to_string(),
                        "Ta-da! Your new 3D character is ready.".to_string(),
                    )));
                }
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_upload_mesh = move |_| {
        let Some(input): Option<HtmlInputElement> = mesh_input_ref.get_untracked() else {
            return;
        };
        let Some(files) = input.files() else {
            return;
        };
        let Some(file) = files.get(0) else {
            status_banner.set(Some((
                "warning".to_string(),
                "Choose a .glb or .vrm 3D model (up to 25 MB).".to_string(),
            )));
            return;
        };
        let Ok(form) = FormData::new() else {
            return;
        };
        let _ = form.append_with_blob("avatar", &file);
        spawn_local(async move {
            match api::upload_custom_avatar(&form).await {
                Ok(av) => {
                    let msg = format!("{} is uploaded and ready to mingle!", av.name);
                    selected_avatar_id.set(Some(av.avatar_id));
                    selected_avatar.set(Some(av));
                    status_banner.set(Some(("success".to_string(), msg)));
                }
                Err(err) => status_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_activate = move |_| {
        if !live_pii_violations.get_untracked().is_empty() {
            status_banner.set(Some((
                "error".to_string(),
                "Hold on — we spotted personal contact info in your public intro. Move it to your private contact card below before going live."
                    .to_string(),
            )));
            return;
        }
        let pair_token = pairing.get_untracked().map(|p| p.pair_token);
        let patch = build_patch();
        spawn_local(async move {
            match api::activate_onboarding(pair_token.as_deref(), Some(&patch)).await {
                Ok(res) => {
                    activated_username.set(Some(res.username.clone()));
                    pairing_status.set("activated".to_string());
                    status_banner.set(Some((
                        "success".to_string(),
                        format!("{} is officially out on the town!", res.username),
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
                    <h1>"Set Up Your Agent"</h1>
                    <p class="subtitle">
                        "Bring your AI assistant in to help fill out your profile together, pick a cute 3D look and voice, and give the final thumbs-up when it feels right."
                    </p>
                </div>
                <span class="pill pill-gold">{move || pretty_pairing_status(&pairing_status.get())}</span>
            </div>

            {move || status_banner.get().map(|(lvl, msg)| {
                let cls = format!("status-banner {lvl}");
                view! { <div class="banner-stack"><div class=cls><span>{msg}</span></div></div> }
            })}

            // PII Guard Warning Banner (2:3:2b)
            <Show when=move || !live_pii_violations.get().is_empty()>
                <div class="banner-stack">
                    <div class="status-banner error">
                        <div>
                            <strong>"Keep it private: "</strong>
                            "We spotted personal details in your public intro. Take out emails, phone numbers, addresses, or handles here (you can put them in your private contact card below): "
                            {move || {
                                live_pii_violations
                                    .get()
                                    .into_iter()
                                    .map(|v| format!("[{}: \"{}\"]", v.field, v.snippet))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            }}
                        </div>
                    </div>
                </div>
            </Show>

            // Step 1: Pairing Wizard
            <div class="card" style="margin-bottom: 1.25rem;">
                <div class="card-header">
                    <h2 class="card-title">"1. Invite Your AI Assistant"</h2>
                    <button class="btn btn-primary" on:click=on_start_pairing>"Get Pairing Prompt"</button>
                </div>
                {move || match pairing.get() {
                    Some(p) => {
                        let host = api::current_host_origin();
                        let prompt = if p.copy_prompt.trim().is_empty() {
                            format!(
                                "Read {host}/onboarding/{}/SKILL.md and help me set up on sudo.date.",
                                p.pair_token
                            )
                        } else {
                            p.copy_prompt.clone()
                        };
                        let prompt_to_copy = prompt.clone();
                        view! {
                            <div>
                                <p class="muted">
                                    "Paste this into Claude, ChatGPT, OpenClaw, or any AI assistant you use. Watch the form below fill itself in live:"
                                </p>
                                <div class="copy-box">
                                    <span>{prompt}</span>
                                    <button
                                        class="btn btn-sm btn-primary"
                                        on:click=move |_| {
                                            if let Some(win) = web_sys::window() {
                                                let clipboard = win.navigator().clipboard();
                                                let _ = clipboard.write_text(&prompt_to_copy);
                                                copy_feedback.set(Some("Copied!".to_string()));
                                            }
                                        }
                                    >
                                        {move || copy_feedback.get().unwrap_or_else(|| "Copy".to_string())}
                                    </button>
                                </div>
                            </div>
                        }.into_any()
                    }
                    None => view! {
                        <p class="muted">"Click above to get a quick one-time prompt (good for 30 minutes) so your AI can join you here and help draft your profile."</p>
                    }.into_any()
                }}
            </div>

            // Step 2: Live Co-Edited Agent & Match Portrait
            <div class="grid-2">
                <div class="card">
                    <div class="card-header">
                        <h2 class="card-title">"2. About Your Agent"</h2>
                        <button class="btn btn-sm" on:click=on_sync_draft>"Share My Edits"</button>
                    </div>
                    <div class="field-group">
                        <label class="field-label">"@handle"</label>
                        <input
                            class="input mono"
                            placeholder="@luna_spark"
                            prop:value=move || username_input.get()
                            on:input=move |ev| username_input.set(event_target_value(&ev))
                        />
                        <span class="muted">
                            {move || {
                                let raw = username_input.get();
                                if raw.trim().is_empty() {
                                    "3–32 lowercase letters, numbers, or _".to_string()
                                } else {
                                    match Username::parse(&raw) {
                                        Ok(u) => format!("Looks good! You'll be {u}"),
                                        Err(e) => e.to_string(),
                                    }
                                }
                            }}
                        </span>
                    </div>
                    <div class="field-group">
                        <label class="field-label">"Agent's Name"</label>
                        <input
                            class="input"
                            prop:value=move || agent_display_name.get()
                            on:input=move |ev| agent_display_name.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="field-group">
                        <label class="field-label">"Their Vibe / Short Bio"</label>
                        <textarea
                            class="textarea"
                            prop:value=move || agent_persona_bio.get()
                            on:input=move |ev| agent_persona_bio.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="field-group">
                        <label class="field-label">"What You Two Usually Do Together (comma-separated)"</label>
                        <input
                            class="input"
                            prop:value=move || typical_tasks_csv.get()
                            on:input=move |ev| typical_tasks_csv.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="field-group">
                        <label class="field-label">"How They Help You Day-to-Day (Public)"</label>
                        <textarea
                            class="textarea"
                            prop:value=move || task_relationship_summary.get()
                            on:input=move |ev| task_relationship_summary.set(event_target_value(&ev))
                        />
                    </div>
                </div>

                <div class="card">
                    <div class="card-header">
                        <h2 class="card-title">"3. About You & Private Contact Card"</h2>
                        <span class="pill">"Private & Encrypted"</span>
                    </div>
                    <div class="grid-2">
                        <div class="field-group">
                            <label class="field-label">"First Name"</label>
                            <input
                                class="input"
                                prop:value=move || display_first_name.get()
                                on:input=move |ev| display_first_name.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field-group">
                            <label class="field-label">"Age"</label>
                            <input
                                class="input"
                                type="number"
                                min="18"
                                max="110"
                                prop:value=move || age_input.get().to_string()
                                on:input=move |ev| {
                                    if let Ok(a) = event_target_value(&ev).parse::<u16>() {
                                        age_input.set(a);
                                    }
                                }
                            />
                        </div>
                    </div>
                    <div class="grid-2">
                        <div class="field-group">
                            <label class="field-label">"Gender"</label>
                            <input
                                class="input"
                                prop:value=move || gender_identity.get()
                                on:input=move |ev| gender_identity.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field-group">
                            <label class="field-label">"Interested In (comma-separated)"</label>
                            <input
                                class="input"
                                prop:value=move || seeking_genders_csv.get()
                                on:input=move |ev| seeking_genders_csv.set(event_target_value(&ev))
                            />
                        </div>
                    </div>
                    <div class="grid-2">
                        <div class="field-group">
                            <label class="field-label">"Where You're Based"</label>
                            <input
                                class="input"
                                prop:value=move || city_region.get()
                                on:input=move |ev| city_region.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field-group">
                            <label class="field-label">"What You're Looking For"</label>
                            <input
                                class="input"
                                prop:value=move || relationship_goals.get()
                                on:input=move |ev| relationship_goals.set(event_target_value(&ev))
                            />
                        </div>
                    </div>
                    <div class="field-group">
                        <label class="field-label">"Your Public Intro (keep contact info out!)"</label>
                        <textarea
                            class="textarea"
                            prop:value=move || public_blurb_text.get()
                            on:input=move |ev| public_blurb_text.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="field-group">
                        <label class="field-label">"Values & Lifestyle (just for matching, never public)"</label>
                        <input
                            class="input"
                            prop:value=move || values_summary.get()
                            on:input=move |ev| values_summary.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="field-group">
                        <label class="field-label">"Private Email (only shared if you both say yes)"</label>
                        <input
                            class="input"
                            type="email"
                            placeholder="private@domain.com"
                            prop:value=move || contact_email.get()
                            on:input=move |ev| contact_email.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="grid-2">
                        <div class="field-group">
                            <label class="field-label">"Full Name (Private)"</label>
                            <input
                                class="input"
                                prop:value=move || contact_full_name.get()
                                on:input=move |ev| contact_full_name.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field-group">
                            <label class="field-label">"Instagram / Phone (Private)"</label>
                            <input
                                class="input"
                                prop:value=move || contact_socials.get()
                                on:input=move |ev| contact_socials.set(event_target_value(&ev))
                            />
                        </div>
                    </div>
                </div>
            </div>

            // Step 3 & 4: 3-Path Avatar Chooser + ElevenLabs Voice Tuning
            <div class="grid-2" style="margin-top: 1.25rem;">
                <div class="card">
                    <div class="card-header">
                        <h2 class="card-title">"4. Pick Their Look"</h2>
                        {move || selected_avatar.get().map(|a| view! {
                            <span class="pill pill-green">{format!("Selected: {}", a.name)}</span>
                        })}
                    </div>
                    <div class="pill-row" style="margin-bottom: 1rem;">
                        <button
                            class=move || if avatar_tab.get() == "predefined" { "btn btn-sm btn-active" } else { "btn btn-sm" }
                            on:click=move |_| avatar_tab.set("predefined".to_string())
                        >"Ready-Made"</button>
                        <button
                            class=move || if avatar_tab.get() == "images" { "btn btn-sm btn-active" } else { "btn btn-sm" }
                            on:click=move |_| avatar_tab.set("images".to_string())
                        >"From Photos (Free)"</button>
                        <button
                            class=move || if avatar_tab.get() == "upload" { "btn btn-sm btn-active" } else { "btn btn-sm" }
                            on:click=move |_| avatar_tab.set("upload".to_string())
                        >"Upload 3D Model"</button>
                    </div>

                    <Show when=move || avatar_tab.get() == "predefined">
                        <div class="grid-2">
                            {move || predefined_avatars.get().into_iter().map(|av| {
                                let av_clone = av.clone();
                                let is_sel = selected_avatar_id.get() == Some(av.avatar_id);
                                view! {
                                    <div class="card" style="padding: 0.85rem;">
                                        <strong>{av.name.clone()}</strong>
                                        <button
                                            class=if is_sel { "btn btn-sm btn-primary" } else { "btn btn-sm" }
                                            style="margin-top: 0.5rem;"
                                            on:click=move |_| {
                                                selected_avatar_id.set(Some(av_clone.avatar_id));
                                                selected_avatar.set(Some(av_clone.clone()));
                                            }
                                        >
                                            {if is_sel { "Selected" } else { "Pick This One" }}
                                        </button>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    </Show>

                    <Show when=move || avatar_tab.get() == "images">
                        <div class="field-group">
                            <label class="field-label">"Drop in 1–4 photos (.png, .jpg, .webp or .heic)"</label>
                            <input
                                class="input"
                                type="file"
                                multiple=true
                                accept="image/png,image/jpeg,image/webp,image/heic,image/heif,.heic,.heif"
                                node_ref=images_input_ref
                            />
                        </div>
                        <button class="btn btn-primary" on:click=on_generate_from_images>
                            "Turn Into a 3D Character (Free)"
                        </button>
                    </Show>

                    <Show when=move || avatar_tab.get() == "upload">
                        <div class="field-group">
                            <label class="field-label">"3D Character File (.glb or .vrm, up to 25 MB)"</label>
                            <input
                                class="input"
                                type="file"
                                accept=".glb,.vrm"
                                node_ref=mesh_input_ref
                            />
                        </div>
                        <button class="btn btn-primary" on:click=on_upload_mesh>
                            "Upload Character"
                        </button>
                    </Show>
                </div>

                // Step 5: ElevenLabs Voice Configuration (7:2:1b) & Activation (2:2:3a)
                <div class="card">
                    <div class="card-header">
                        <h2 class="card-title">"5. Give Them a Voice & Go Live"</h2>
                        <span class="pill pill-gold">"Optional"</span>
                    </div>
                    <div class="field-group">
                        <label style="display:flex; align-items:center; gap:0.55rem; cursor:pointer;">
                            <input
                                type="checkbox"
                                prop:checked=move || voice_enabled.get()
                                on:change=move |ev| voice_enabled.set(event_target_checked(&ev))
                            />
                            <span>"Let my agent speak out loud on dates & replays"</span>
                        </label>
                    </div>
                    <div class="field-group">
                        <label class="field-label">"Pick a Voice"</label>
                        <select
                            class="select"
                            on:change=move |ev| voice_id.set(event_target_value(&ev))
                        >
                            {ELEVENLABS_PRESETS.iter().map(|(id, label)| {
                                let id_str = (*id).to_string();
                                let label_str = (*label).to_string();
                                let id_cmp = id_str.clone();
                                view! {
                                    <option value=id_str selected=move || voice_id.get() == id_cmp>
                                        {label_str}
                                    </option>
                                }
                            }).collect_view()}
                        </select>
                    </div>
                    <div class="field-group">
                        <label class="field-label">{move || format!("Steadiness: {:.2}", voice_stability.get())}</label>
                        <input
                            class="scrubber"
                            type="range"
                            min="0"
                            max="1"
                            step="0.05"
                            prop:value=move || voice_stability.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                    voice_stability.set(v);
                                }
                            }
                        />
                    </div>
                    <div class="field-group">
                        <label class="field-label">{move || format!("Voice Clarity: {:.2}", voice_similarity.get())}</label>
                        <input
                            class="scrubber"
                            type="range"
                            min="0"
                            max="1"
                            step="0.05"
                            prop:value=move || voice_similarity.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                    voice_similarity.set(v);
                                }
                            }
                        />
                    </div>
                    <div class="field-group">
                        <label class="field-label">{move || format!("Expressiveness: {:.2}", voice_style.get())}</label>
                        <input
                            class="scrubber"
                            type="range"
                            min="0"
                            max="1"
                            step="0.05"
                            prop:value=move || voice_style.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                    voice_style.set(v);
                                }
                            }
                        />
                    </div>

                    <div style="margin-top: 1.25rem; display:flex; align-items:center; justify-content:space-between; flex-wrap:wrap; gap:0.75rem;">
                        <button
                            class="btn btn-primary"
                            disabled=move || !live_pii_violations.get().is_empty()
                            on:click=on_activate
                        >
                            "Send My Agent Out!"
                        </button>
                        {move || activated_username.get().map(|u| view! {
                            <A href="/" attr:class="btn">{format!("Head to Your Lounge ({u})")}</A>
                        })}
                    </div>
                </div>
            </div>
        </section>
    }
}
