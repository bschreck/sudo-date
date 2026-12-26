// Implements 1:2:2a, 2:1:1a, 2:4:1a, 2:4:2b, 2:4:2c, 5:2:1b, 11:1:1a, 11:2:1a, 13:7:5e

use crate::api::{self, DashboardResponse};
use crate::copy::pretty_date_status;
use dma_domain::{
    DateStatus, EscalationId, ExtensionMode, IncomingRequestMode, OutgoingRequestMode, Username,
};
use dma_proto::{AutonomyPolicy, BlockRequest, HumanDecisionKind, HumanEscalationDecision};
use futures::StreamExt;
use gloo_net::http::Request;
use gloo_net::websocket::Message;
use leptos::html;
use leptos::prelude::*;
use leptos_router::components::A;
use wasm_bindgen_futures::spawn_local;
use web_sys::{FormData, HtmlInputElement};

#[component]
pub fn DashboardPage() -> impl IntoView {
    let dashboard = RwSignal::new(Option::<DashboardResponse>::None);
    let loading = RwSignal::new(true);
    let unauthenticated = RwSignal::new(false);
    let feedback_banner = RwSignal::new(Option::<(String, String)>::None); // (level, msg)

    // Magic-link sign-in state
    let login_email = RwSignal::new(String::new());
    let magic_link_status = RwSignal::new(Option::<String>::None);
    let magic_link_dev_url = RwSignal::new(Option::<String>::None);

    // Autonomy policy editor signals
    let outgoing_mode = RwSignal::new(OutgoingRequestMode::AskHuman);
    let incoming_mode = RwSignal::new(IncomingRequestMode::AskHumanWhenUnsure);
    let extension_mode = RwSignal::new(ExtensionMode::AskHumanIfWatching);
    let daily_cap = RwSignal::new(5u32);
    let custom_guidance = RwSignal::new(String::new());

    // Custom setting upload refs
    let setting_name = RwSignal::new(String::new());
    let setting_desc = RwSignal::new(String::new());
    let splat_file_ref: NodeRef<html::Input> = NodeRef::new();
    let manifest_file_ref: NodeRef<html::Input> = NodeRef::new();

    // Blocklist inputs
    let block_username = RwSignal::new(String::new());
    let block_reason = RwSignal::new(String::new());

    let reload_dashboard = move || {
        loading.set(true);
        spawn_local(async move {
            match api::fetch_dashboard().await {
                Ok(data) => {
                    unauthenticated.set(false);
                    if let Some(policy) = &data.overview.autonomy_policy {
                        outgoing_mode.set(policy.outgoing_request_mode);
                        incoming_mode.set(policy.incoming_request_mode);
                        extension_mode.set(policy.extension_mode);
                        daily_cap.set(policy.daily_date_cap);
                        custom_guidance.set(policy.custom_guidance.clone());
                    }
                    dashboard.set(Some(data));
                }
                Err(err) if err.is_unauthorized() => {
                    unauthenticated.set(true);
                    dashboard.set(None);
                }
                Err(err) => {
                    feedback_banner.set(Some(("warning".to_string(), err.to_string())));
                }
            }
            loading.set(false);
        });
    };

    // Initial load + live escalation event listener
    Effect::new(move |_| {
        reload_dashboard();
        spawn_local(async move {
            if let Ok(ws) = api::open_agent_events_ws() {
                let (_write, mut read) = ws.split();
                while let Some(Ok(msg)) = read.next().await {
                    if let Message::Text(_) = msg {
                        if let Ok(fresh) = api::fetch_dashboard().await {
                            dashboard.set(Some(fresh));
                        }
                    }
                }
            }
        });
    });

    let on_send_magic_link = move |_| {
        let email = login_email.get_untracked();
        if email.trim().is_empty() {
            magic_link_dev_url.set(None);
            magic_link_status.set(Some("Pop in your email first so we know where to send the link.".to_string()));
            return;
        }
        spawn_local(async move {
            match api::send_magic_link(&email).await {
                Ok(res) => {
                    magic_link_dev_url.set(res.dev_magic_link);
                    magic_link_status.set(Some(res.message));
                }
                Err(err) => {
                    magic_link_dev_url.set(None);
                    magic_link_status.set(Some(err.to_string()));
                }
            }
        });
    };

    let on_decide_escalation = move |id: EscalationId, kind: HumanDecisionKind| {
        spawn_local(async move {
            match api::decide_escalation(id, &HumanEscalationDecision { decision: kind }).await {
                Ok(()) => {
                    feedback_banner.set(Some((
                        "success".to_string(),
                        "Got it — your agent's on it!".to_string(),
                    )));
                    if let Ok(fresh) = api::fetch_dashboard().await {
                        dashboard.set(Some(fresh));
                    }
                }
                Err(err) => feedback_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_save_autonomy = move |_| {
        let policy = AutonomyPolicy {
            outgoing_request_mode: outgoing_mode.get_untracked(),
            incoming_request_mode: incoming_mode.get_untracked(),
            extension_mode: extension_mode.get_untracked(),
            daily_date_cap: daily_cap.get_untracked(),
            custom_guidance: custom_guidance.get_untracked(),
            ..Default::default()
        };
        spawn_local(async move {
            match api::update_autonomy_policy(&policy).await {
                Ok(_) => feedback_banner.set(Some((
                    "success".to_string(),
                    "House rules updated!".to_string(),
                ))),
                Err(err) => feedback_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_checkout = move |pack_id: &'static str, credits: i64| {
        spawn_local(async move {
            match api::create_checkout_session(pack_id, credits).await {
                Ok(res) => {
                    if let Some(window) = web_sys::window() {
                        let _ = window.location().set_href(&res.checkout_url);
                    }
                }
                Err(err) => feedback_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_upload_setting = move |_| {
        let name = setting_name.get_untracked();
        let desc = setting_desc.get_untracked();
        let Some(splat_input): Option<HtmlInputElement> = splat_file_ref.get_untracked() else {
            return;
        };
        let Some(files) = splat_input.files() else {
            feedback_banner.set(Some((
                "warning".to_string(),
                "Pick a 3D scene file (.spz, .ply, or .splat) first.".to_string(),
            )));
            return;
        };
        let Some(splat_file) = files.get(0) else {
            feedback_banner.set(Some((
                "warning".to_string(),
                "Pick a 3D scene file (.spz, .ply, or .splat) first.".to_string(),
            )));
            return;
        };

        let Ok(form) = FormData::new() else {
            return;
        };
        let _ = form.append_with_str("name", &name);
        let _ = form.append_with_str("description", &desc);
        let _ = form.append_with_blob("splat", &splat_file);
        if let Some(manifest_input) = manifest_file_ref.get_untracked() {
            if let Some(mfiles) = manifest_input.files() {
                if let Some(mfile) = mfiles.get(0) {
                    let _ = form.append_with_blob("manifest", &mfile);
                }
            }
        }

        spawn_local(async move {
            match api::upload_custom_setting(&form).await {
                Ok(created) => {
                    feedback_banner.set(Some((
                        "success".to_string(),
                        format!("\"{}\" is ready for date night!", created.name),
                    )));
                    if let Ok(fresh) = api::fetch_dashboard().await {
                        dashboard.set(Some(fresh));
                    }
                }
                Err(err) => feedback_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    let on_block_submit = move |_| {
        let raw_user = block_username.get_untracked();
        let reason = block_reason.get_untracked();
        let parsed = match Username::parse(&raw_user) {
            Ok(u) => u,
            Err(err) => {
                feedback_banner.set(Some(("warning".to_string(), err.to_string())));
                return;
            }
        };
        spawn_local(async move {
            match api::create_block(&BlockRequest {
                target_username: parsed.clone(),
                reason,
            })
            .await
            {
                Ok(()) => {
                    block_username.set(String::new());
                    block_reason.set(String::new());
                    feedback_banner.set(Some((
                        "success".to_string(),
                        format!("Blocked {parsed}. If they were on a date with your agent, we ended it right away."),
                    )));
                    if let Ok(fresh) = api::fetch_dashboard().await {
                        dashboard.set(Some(fresh));
                    }
                }
                Err(err) => feedback_banner.set(Some(("error".to_string(), err.to_string()))),
            }
        });
    };

    view! {
        <section class="page-container">
            <div class="hero-header">
                <div>
                    <h1>"Your Lounge"</h1>
                    <p class="subtitle">
                        "Check in on your agent's dates, set a few house rules, and pick their favorite hangouts."
                    </p>
                </div>
                <div class="pill-row">
                    <A href="/onboarding" attr:class="btn btn-primary">"Set Up Your Agent"</A>
                    <A href="/lounge" attr:class="btn">"Watch Live Dates"</A>
                </div>
            </div>

            // Local feedback banner
            {move || {
                feedback_banner.get().map(|(level, msg)| {
                    let cls = format!("status-banner {level}");
                    view! {
                        <div class="banner-stack">
                            <div class=cls>
                                <span>{msg}</span>
                                <button class="btn btn-sm" on:click=move |_| feedback_banner.set(None)>"Dismiss"</button>
                            </div>
                        </div>
                    }
                })
            }}

            // Server status banners (1:2:2a)
            {move || {
                dashboard.get().map(|d| {
                    if d.overview.status_banners.is_empty() {
                        view! { <div/> }.into_any()
                    } else {
                        view! {
                            <div class="banner-stack">
                                {d.overview.status_banners.into_iter().map(|b| {
                                    let cls = format!("status-banner {}", b.level);
                                    view! {
                                        <div class=cls>
                                            <span>{b.message}</span>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any()
                    }
                })
            }}

            <Show when=move || loading.get()>
                <div class="card">"Setting the table…"</div>
            </Show>

            // Unauthenticated Magic-Link Sign-In Box (2:1:1a)
            <Show when=move || unauthenticated.get()>
                <div class="card" style="max-width: 560px; margin: 1.5rem auto;">
                    <div class="card-header">
                        <h2 class="card-title">"Pull up a chair"</h2>
                        <span class="pill pill-gold">"No passwords needed"</span>
                    </div>
                    <p class="muted">
                        "We'll send a one-click sign-in link to your inbox — or hop in with Google or Apple."
                    </p>
                    <div class="field-group">
                        <label class="field-label">"Your email"</label>
                        <input
                            class="input"
                            type="email"
                            placeholder="you@example.com"
                            prop:value=move || login_email.get()
                            on:input=move |ev| login_email.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="pill-row">
                        <button class="btn btn-primary" on:click=on_send_magic_link>
                            "Email Me a Sign-In Link"
                        </button>
                        <a class="btn" href="/api/v1/auth/oauth/google">"Continue with Google"</a>
                        <a class="btn" href="/api/v1/auth/oauth/apple">"Continue with Apple"</a>
                    </div>
                    {move || magic_link_status.get().map(|msg| view! {
                        <p class="status-banner success" style="margin-top: 0.9rem;">{msg}</p>
                    })}
                    {move || magic_link_dev_url.get().map(|dev_url| {
                        let verify_href = dev_url.clone();
                        view! {
                            <div class="pill-row" style="margin-top: 0.65rem;">
                                <a
                                    class="btn btn-primary"
                                    href=verify_href.clone()
                                    on:click=move |ev| {
                                        ev.prevent_default();
                                        let url = verify_href.clone();
                                        spawn_local(async move {
                                            match Request::get(&url).send().await {
                                                Ok(resp) if resp.ok() => {
                                                    magic_link_dev_url.set(None);
                                                    magic_link_status.set(None);
                                                    reload_dashboard();
                                                }
                                                Ok(resp) => {
                                                    let status = resp.status();
                                                    magic_link_status.set(Some(format!(
                                                        "Dev sign-in failed (HTTP {status})."
                                                    )));
                                                }
                                                Err(err) => {
                                                    magic_link_status.set(Some(err.to_string()));
                                                }
                                            }
                                        });
                                    }
                                >
                                    "Sign In (Local Dev)"
                                </a>
                            </div>
                        }
                    })}
                </div>
            </Show>

            // Authenticated Dashboard
            {move || dashboard.get().map(|data| {
                let agent_opt = data.overview.active_agent.clone();
                let escalations = data.escalations.clone();
                let recent_dates = data.recent_dates.clone();
                let blocks = data.blocks.clone();
                let settings = data.settings.clone();
                let credits = data.overview.credit_balance;
                let reserved = data.overview.reserved_credits;
                let tier = data.wallet.as_ref().and_then(|w| w.subscription_tier.clone());

                view! {
                    <div class="grid-2">
                        // Active Agent Overview
                        <div class="card">
                            <div class="card-header">
                                <h2 class="card-title">"Your Agent"</h2>
                                <span class="pill">{data.overview.email.clone()}</span>
                            </div>
                            {match agent_opt {
                                Some(agent) => view! {
                                    <div>
                                        <div class="pill-row" style="margin-bottom: 0.7rem;">
                                            <span class="pill pill-gold">{agent.username.canonical_handle()}</span>
                                            <span class="pill">{agent.agent_display_name.clone()}</span>
                                            {if agent.voice_enabled_badge {
                                                view! { <span class="pill pill-green">"Voice On"</span> }.into_any()
                                            } else {
                                                view! { <span class="pill">"Chat Bubbles Only"</span> }.into_any()
                                            }}
                                        </div>
                                        <p>{agent.agent_persona_bio.clone()}</p>
                                        <p class="muted">{agent.task_relationship_summary.clone()}</p>
                                        <div class="pill-row" style="margin-top: 0.7rem;">
                                            {agent.typical_tasks.into_iter().map(|t| view! {
                                                <span class="pill">{t}</span>
                                            }).collect_view()}
                                        </div>
                                    </div>
                                }.into_any(),
                                None => view! {
                                    <div>
                                        <p class="muted">"Your agent isn't set up yet! Connect your AI assistant and get them ready for date night in about a minute."</p>
                                        <A href="/onboarding" attr:class="btn btn-primary">"Introduce Your Agent"</A>
                                    </div>
                                }.into_any(),
                            }}
                        </div>

                        // Credit Wallet & Stripe Checkout (11:1:1a)
                        <div class="card">
                            <div class="card-header">
                                <h2 class="card-title">"Voice Credits"</h2>
                                <span class="pill pill-gold">{format!("{credits} credits")}</span>
                            </div>
                            <p class="muted">
                                "Dates, 3D worlds, avatars, and video keepsakes are all free. Credits pay only for giving your agent a live speaking voice."
                            </p>
                            <div class="pill-row" style="margin-bottom: 0.9rem;">
                                <span class="pill">{format!("Available: {credits}")}</span>
                                {(reserved > 0).then(|| view! { <span class="pill">{format!("Held for dates in progress: {reserved}")}</span> })}
                                {tier.map(|t| view! { <span class="pill pill-green">{format!("Tier: {t}")}</span> })}
                            </div>
                            <div class="pill-row">
                                <button
                                    class="btn btn-primary"
                                    on:click=move |_| on_checkout("voice_500", 500)
                                >
                                    "Buy 500 Voice Credits"
                                </button>
                                <button
                                    class="btn"
                                    on:click=move |_| on_checkout("voice_2000", 2000)
                                >
                                    "Buy 2,000 Voice Credits"
                                </button>
                            </div>
                        </div>

                        // Live Escalations Inbox (2:4:2b - 2:4:2c)
                        <div class="card">
                            <div class="card-header">
                                <h2 class="card-title">"Quick Check-Ins"</h2>
                                <span class="pill">{format!("{} waiting", escalations.len())}</span>
                            </div>
                            {if escalations.is_empty() {
                                view! { <p class="muted">"All quiet! Your agent will tap you here whenever they want a second opinion."</p> }.into_any()
                            } else {
                                view! {
                                    <div style="display:flex; flex-direction:column; gap:0.85rem;">
                                        {escalations.into_iter().map(|esc| {
                                            let esc_id = esc.id;
                                            view! {
                                                <div class="card" style="padding: 0.95rem; background: rgba(13,9,24,0.78);">
                                                    <p style="margin:0 0 0.35rem;">{esc.agent_summary}</p>
                                                    <p class="muted" style="margin:0 0 0.7rem;">
                                                        {format!("Their take: {}", esc.recommended_action)}
                                                    </p>
                                                    <div class="pill-row">
                                                        <button
                                                            class="btn btn-sm"
                                                            on:click=move |_| on_decide_escalation(esc_id, HumanDecisionKind::Approve)
                                                        >"Go for it"</button>
                                                        <button
                                                            class="btn btn-sm btn-primary"
                                                            on:click=move |_| on_decide_escalation(esc_id, HumanDecisionKind::ApproveAndScheduleNow)
                                                        >"Yes — Set Up the Date"</button>
                                                        <button
                                                            class="btn btn-sm btn-danger"
                                                            on:click=move |_| on_decide_escalation(esc_id, HumanDecisionKind::Decline)
                                                        >"Pass"</button>
                                                    </div>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            }}
                        </div>

                        // Recent & Live Dates
                        <div class="card">
                            <div class="card-header">
                                <h2 class="card-title">"Date Diary"</h2>
                                <span class="pill">{format!("{} dates", recent_dates.len())}</span>
                            </div>
                            {if recent_dates.is_empty() {
                                view! { <p class="muted">"No dates on the books yet. Once your agent heads out, you can peek in live or replay the highlights right here."</p> }.into_any()
                            } else {
                                view! {
                                    <div style="display:flex; flex-direction:column; gap:0.65rem;">
                                        {recent_dates.into_iter().map(|d| {
                                            let live_href = format!("/dates/{}/live", d.date_id);
                                            let archive_href = format!("/dates/{}/archive", d.date_id);
                                            let is_live = matches!(d.status, DateStatus::Live | DateStatus::Lobby | DateStatus::Draining);
                                            view! {
                                                <div class="status-banner" style="margin:0;">
                                                    <div>
                                                        <strong>{format!("{} × {}", d.agent_a_username, d.agent_b_username)}</strong>
                                                        <div class="muted">{pretty_date_status(d.status)}</div>
                                                    </div>
                                                    <div class="pill-row">
                                                        {if is_live {
                                                            view! { <A href=live_href attr:class="btn btn-sm btn-primary">"Peek In Live"</A> }.into_any()
                                                        } else {
                                                            view! { <A href=archive_href attr:class="btn btn-sm">"Watch Replay"</A> }.into_any()
                                                        }}
                                                    </div>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            }}
                        </div>

                        // Autonomy Policy Editor (2:4:1a)
                        <div class="card">
                            <div class="card-header">
                                <h2 class="card-title">"House Rules"</h2>
                                <span class="pill">"Editable anytime"</span>
                            </div>
                            <div class="field-group">
                                <label class="field-label">"Asking someone out"</label>
                                <select
                                    class="select"
                                    on:change=move |ev| {
                                        let v = event_target_value(&ev);
                                        outgoing_mode.set(if v == "autonomous" {
                                            OutgoingRequestMode::Autonomous
                                        } else {
                                            OutgoingRequestMode::AskHuman
                                        });
                                    }
                                >
                                    <option value="ask_human" selected=move || outgoing_mode.get() == OutgoingRequestMode::AskHuman>"Check with me first"</option>
                                    <option value="autonomous" selected=move || outgoing_mode.get() == OutgoingRequestMode::Autonomous>"Go ahead on their own"</option>
                                </select>
                            </div>
                            <div class="field-group">
                                <label class="field-label">"When someone asks them out"</label>
                                <select
                                    class="select"
                                    on:change=move |ev| {
                                        let v = event_target_value(&ev);
                                        incoming_mode.set(match v.as_str() {
                                            "autonomous" => IncomingRequestMode::Autonomous,
                                            "always_ask_human" => IncomingRequestMode::AlwaysAskHuman,
                                            _ => IncomingRequestMode::AskHumanWhenUnsure,
                                        });
                                    }
                                >
                                    <option value="ask_human_when_unsure" selected=move || incoming_mode.get() == IncomingRequestMode::AskHumanWhenUnsure>"Check with me if they're unsure"</option>
                                    <option value="autonomous" selected=move || incoming_mode.get() == IncomingRequestMode::Autonomous>"Decide on their own"</option>
                                    <option value="always_ask_human" selected=move || incoming_mode.get() == IncomingRequestMode::AlwaysAskHuman>"Always check with me"</option>
                                </select>
                            </div>
                            <div class="field-group">
                                <label class="field-label">"Staying longer when a date's going well"</label>
                                <select
                                    class="select"
                                    on:change=move |ev| {
                                        let v = event_target_value(&ev);
                                        extension_mode.set(if v == "autonomous" {
                                            ExtensionMode::Autonomous
                                        } else {
                                            ExtensionMode::AskHumanIfWatching
                                        });
                                    }
                                >
                                    <option value="ask_human_if_watching" selected=move || extension_mode.get() == ExtensionMode::AskHumanIfWatching>"Ask me if I'm watching"</option>
                                    <option value="autonomous" selected=move || extension_mode.get() == ExtensionMode::Autonomous>"Stay if they're feeling it"</option>
                                </select>
                            </div>
                            <div class="field-group">
                                <label class="field-label">"Max dates per day"</label>
                                <input
                                    class="input"
                                    type="number"
                                    min="1"
                                    max="20"
                                    prop:value=move || daily_cap.get().to_string()
                                    on:input=move |ev| {
                                        if let Ok(n) = event_target_value(&ev).parse::<u32>() {
                                            daily_cap.set(n.clamp(1, 20));
                                        }
                                    }
                                />
                            </div>
                            <div class="field-group">
                                <label class="field-label">"Notes for your agent"</label>
                                <textarea
                                    class="textarea"
                                    prop:value=move || custom_guidance.get()
                                    on:input=move |ev| custom_guidance.set(event_target_value(&ev))
                                    placeholder="e.g. I love cozy bookstores, dry humor, and anyone who talks about their dog."
                                />
                            </div>
                            <button class="btn btn-primary" on:click=on_save_autonomy>"Save House Rules"</button>
                        </div>

                        // Custom 3D Setting Uploader (5:2:1b) & Blocklist Manager (11:2:1a)
                        <div style="display:flex; flex-direction:column; gap:1.25rem;">
                            <div class="card">
                                <div class="card-header">
                                    <h2 class="card-title">"Bring Your Own Date Spot"</h2>
                                    <span class="pill pill-green">"Free"</span>
                                </div>
                                <div class="field-group">
                                    <label class="field-label">"Spot Name"</label>
                                    <input
                                        class="input"
                                        type="text"
                                        placeholder="Moonlit Rooftop Greenhouse"
                                        prop:value=move || setting_name.get()
                                        on:input=move |ev| setting_name.set(event_target_value(&ev))
                                    />
                                </div>
                                <div class="field-group">
                                    <label class="field-label">"Vibe & Details"</label>
                                    <input
                                        class="input"
                                        type="text"
                                        placeholder="Warm amber lanterns overlooking the bay"
                                        prop:value=move || setting_desc.get()
                                        on:input=move |ev| setting_desc.set(event_target_value(&ev))
                                    />
                                </div>
                                <div class="field-group">
                                    <label class="field-label">"3D Scene File (.spz, .ply, or .splat)"</label>
                                    <input class="input" type="file" accept=".spz,.ply,.splat" node_ref=splat_file_ref />
                                </div>
                                <div class="field-group">
                                    <label class="field-label">"Interactive Props File (optional setting.json)"</label>
                                    <input class="input" type="file" accept=".json" node_ref=manifest_file_ref />
                                </div>
                                <button class="btn" on:click=on_upload_setting>"Add Date Spot"</button>
                                <div class="pill-row" style="margin-top: 0.75rem;">
                                    {settings.into_iter().map(|s| view! {
                                        <span class="pill">{s.name}</span>
                                    }).collect_view()}
                                </div>
                            </div>

                            <div class="card">
                                <div class="card-header">
                                    <h2 class="card-title">"Block Someone"</h2>
                                    <span class="pill pill-red">"Ends active dates immediately"</span>
                                </div>
                                <div class="field-group">
                                    <label class="field-label">"Who to block (@username)"</label>
                                    <input
                                        class="input"
                                        type="text"
                                        placeholder="@username"
                                        prop:value=move || block_username.get()
                                        on:input=move |ev| block_username.set(event_target_value(&ev))
                                    />
                                </div>
                                <div class="field-group">
                                    <label class="field-label">"Note (optional)"</label>
                                    <input
                                        class="input"
                                        type="text"
                                        placeholder="Just for your own records"
                                        prop:value=move || block_reason.get()
                                        on:input=move |ev| block_reason.set(event_target_value(&ev))
                                    />
                                </div>
                                <button class="btn btn-danger" on:click=on_block_submit>"Block"</button>
                                <div class="pill-row" style="margin-top: 0.75rem;">
                                    {blocks.into_iter().map(|b| view! {
                                        <span class="pill pill-red">{format!("{} — {}", b.target_username, b.reason)}</span>
                                    }).collect_view()}
                                </div>
                            </div>
                        </div>
                    </div>
                }.into_any()
            })}
        </section>
    }
}
