// Implements 13:7:8, 13:7:8a, 13:7:8b, 13:7:8d, 13:7:8e, 13:7:8f — "Continue with Google" and "Continue with
// Facebook": only the configured providers, a same-tab redirect, the sign-in token or refusal that comes back in the
// fragment, and a hint instead of Google inside an app's own browser.
use crate::api;
use dma_proto::{SignInProviders, SsoStart, SsoStarted, sso_error_message};
use leptos::prelude::*;
use leptos::task::spawn_local;

/// What a Google or Facebook sign-in brought back in the fragment (13:7:8d).
#[derive(Clone, Debug, PartialEq)]
pub enum SsoReturn {
    /// A single-use token for `POST /api/v1/site/login`.
    Token(String),
    /// The refusal code and the fixed sentence for it.
    Refused(String, String),
}

/// Reads `#sso=…` or `#sso_error=…&provider=…` and clears it from the address bar, leaving `path`.
pub fn take_return(path: &str) -> Option<SsoReturn> {
    let hash = web_sys::window().and_then(|w| w.location().hash().ok()).unwrap_or_default();
    let (mut token, mut error, mut provider) = (None, None, String::new());
    for part in hash.trim_start_matches('#').split('&') {
        match part.split_once('=') {
            Some(("sso", v)) if !v.is_empty() => token = Some(v.to_string()),
            Some(("sso_error", v)) if !v.is_empty() => error = Some(v.to_string()),
            Some(("provider", v)) => provider = v.to_string(),
            _ => {}
        }
    }
    if token.is_none() && error.is_none() {
        return None;
    }
    if let Some(w) = web_sys::window()
        && let Ok(h) = w.history()
    {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(path));
    }
    match (token, error) {
        (Some(t), _) => Some(SsoReturn::Token(t)),
        (None, Some(code)) => {
            let message = sso_error_message(&code, &provider);
            Some(SsoReturn::Refused(code, message))
        }
        (None, None) => None,
    }
}

fn in_app_browser() -> bool {
    web_sys::window().and_then(|w| w.navigator().user_agent().ok()).is_some_and(|ua| dma_proto::is_in_app_browser(&ua))
}

/// The configured providers, read once per component (13:7:8a); none until the answer arrives.
fn providers() -> RwSignal<SignInProviders> {
    let p = RwSignal::new(SignInProviders::default());
    spawn_local(async move {
        if let Ok(v) = api::get::<SignInProviders>("/api/v1/public/sign-in").await {
            let _ = p.try_set(v);
        }
    });
    p
}

/// Starts a sign-in and leaves for the provider in this same tab (13:7:8b); a refusal is shown in `problem`.
pub fn start(body: SsoStart, busy: RwSignal<bool>, problem: RwSignal<Option<String>>) {
    busy.set(true);
    problem.set(None);
    spawn_local(async move {
        match api::send::<SsoStarted, _>("POST", "/api/v1/site/sso/start", &body).await {
            Ok(s) => {
                if let Some(w) = web_sys::window() {
                    let _ = w.location().assign(&s.url);
                }
            }
            Err(e) => {
                let _ = busy.try_set(false);
                let _ = problem.try_set(Some(e.to_string()));
            }
        }
    });
}

const GOOGLE_HINT: &str = "Google sign-in doesn't work inside this app's browser. Use an emailed or texted code instead, or open sudo.date in your phone's browser.";

/// "Continue with Google" and "Continue with Facebook" for a person with an account (13:7:8): the account page,
/// and the consent page with its request so the sign-in comes back to it.
#[component]
pub fn SsoButtons(#[prop(optional)] oauth_request: Option<StoredValue<String>>) -> impl IntoView {
    let on = providers();
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let in_app = in_app_browser();
    let go = move |provider: &'static str| {
        let body = SsoStart {
            provider: provider.into(),
            oauth_request: oauth_request.map(|r| r.get_value()),
            new_account: false,
            invite_code: None,
        };
        start(body, busy, problem);
    };
    view! {
        <Show when=move || { let p = on.get(); p.google || p.facebook }>
            <div class="sso-buttons">
                <Show when=move || on.get().google && !in_app>
                    <button class="btn ghost sso" type="button" disabled=move || busy.get() on:click=move |_| go("google")>
                        "Continue with Google"
                    </button>
                </Show>
                <Show when=move || on.get().facebook>
                    <button class="btn ghost sso" type="button" disabled=move || busy.get() on:click=move |_| go("facebook")>
                        "Continue with Facebook"
                    </button>
                </Show>
                <Show when=move || on.get().google && in_app>
                    <p class="small muted">{GOOGLE_HINT}</p>
                </Show>
                {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
            </div>
        </Show>
    }
}

/// "Create it with Google" and "Create it with Facebook" for a new person with an invite on the consent page
/// (13:7:8e). The invite is checked before leaving; a refusal shows in `problem`, beside Approve.
#[component]
pub fn SsoCreateButtons(
    request: StoredValue<String>,
    code: RwSignal<String>,
    invite_only: bool,
    busy: RwSignal<bool>,
    problem: RwSignal<Option<String>>,
) -> impl IntoView {
    let on = providers();
    let in_app = in_app_browser();
    let go = move |provider: &'static str| {
        let c = code.get_untracked().trim().to_string();
        if c.is_empty() && invite_only {
            problem.set(Some("Enter your invite code first. Already have an account? Sign in below instead.".into()));
            return;
        }
        let body = SsoStart {
            provider: provider.into(),
            oauth_request: Some(request.get_value()),
            new_account: true,
            invite_code: (!c.is_empty()).then_some(c),
        };
        start(body, busy, problem);
    };
    view! {
        <Show when=move || { let p = on.get(); (p.google && !in_app) || p.facebook }>
            <div class="sso-buttons">
                <p class="small muted">{if invite_only {
                    "Or, with your invite code above, create it with a login you already have. Your agent then gets your email from it:"
                } else {
                    "Or create it with a login you already have. Your agent then gets your email from it:"
                }}</p>
                <Show when=move || on.get().google && !in_app>
                    <button class="btn ghost sso" type="button" disabled=move || busy.get() on:click=move |_| go("google")>
                        "Create it with Google"
                    </button>
                </Show>
                <Show when=move || on.get().facebook>
                    <button class="btn ghost sso" type="button" disabled=move || busy.get() on:click=move |_| go("facebook")>
                        "Create it with Facebook"
                    </button>
                </Show>
            </div>
        </Show>
    }
}
