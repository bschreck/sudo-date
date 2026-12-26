// Implements 13:13:6b, 13:13:8b, 13:13:4c, 13:7:6, 13:7:1j —the page an agent's device code link opens: the human checks or types the code, then
// approves on the consent page; `/device#approved` and `/device#denied` close the loop.
use crate::api;
use dma_proto::{OAuthDeviceCode, OAuthRequestRef};
use leptos::prelude::*;
use leptos::task::spawn_local;

fn query_param(name: &str) -> Option<String> {
    let search = web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default();
    let prefix = format!("{name}=");
    search.trim_start_matches('?').split('&').find_map(|p| p.strip_prefix(prefix.as_str()).map(str::to_owned))
}
fn query_code() -> String {
    query_param("code")
        .map(|c| c.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(16).collect())
        .unwrap_or_default()
}
/// 13:13:8b, 13:13:4c: an invite in the device link fills the consent page's invite field.
fn keep_query_invite() {
    if let Some(c) = query_param("invite").or_else(|| query_param("invite_code")).as_deref().and_then(dma_proto::site::clean_invite_code) {
        api::remember_invite(&c);
    }
}
fn outcome() -> Option<bool> {
    match web_sys::window().and_then(|w| w.location().hash().ok()).as_deref() {
        Some("#approved") => Some(true),
        Some("#denied") => Some(false),
        _ => None,
    }
}

#[component]
pub fn Device() -> impl IntoView {
    if let Some(approved) = outcome() {
        return view! {
            <section class="wrap narrow card center consent" role="status">
                <p class="eyebrow">"Connect an agent"</p>
                {if approved {
                    view! {
                        <h1>"Connected"</h1>
                        <p>"Go back to your agent: it picks up the connection by itself within a few seconds. You can disconnect it at any time on your account page."</p>
                        <a class="btn ghost" href="/account">"My account"</a>
                    }.into_any()
                } else {
                    view! {
                        <h1>"Not connected"</h1>
                        <p>"You declined, so nothing was connected. Your agent will be told."</p>
                        <a class="btn ghost" href="/">"Go to sudo.date"</a>
                    }.into_any()
                }}
            </section>
        }
        .into_any();
    }
    keep_query_invite();
    let code = RwSignal::new(query_code());
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        problem.set(None);
        let body = OAuthDeviceCode { user_code: code.get_untracked() };
        spawn_local(async move {
            match api::send::<OAuthRequestRef, _>("POST", "/api/v1/oauth/device", &body).await {
                Ok(r) => {
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().assign(&format!("/oauth/consent#request={}", r.request));
                    }
                }
                Err(e) => {
                    busy.set(false);
                    problem.set(Some(e.to_string()));
                }
            }
        });
    };
    view! {
        <section class="wrap narrow card consent">
            <p class="eyebrow">"Connect an agent"</p>
            <h1>"Enter the code from your agent"</h1>
            <p>"Your AI agent asked to connect to sudo.date and gave you a code. Check it matches, then continue to approve it."</p>
            <form class="signin-form" on:submit=submit>
                <label class="small muted" for="device-code">"Code"</label>
                <div class="inline-form">
                    <input id="device-code" class="device-code" type="text" required autocomplete="off" autocapitalize="characters"
                        spellcheck="false" maxlength="16" placeholder="BCDF-GHJK"
                        prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                    <button class="btn" type="submit" disabled=move || busy.get()>"Continue"</button>
                </div>
            </form>
            {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
            {move || {
                let c = code.get();
                (!c.trim().is_empty()).then(|| view! { <crate::consent::DeviceElsewhere code=c/> })
            }}
            <p class="small muted consent-switch">"Only continue with a code your own agent just gave you. Someone else's code would connect their agent to your account."</p>
        </section>
    }
    .into_any()
}
