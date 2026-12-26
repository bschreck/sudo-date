// Implements 13:6:3f, 13:7:12g, 13:13:4, 13:13:4a, 13:13:4b, 13:13:4c, 13:13:8b, 13:13:9, 13:7:6c, 13:7:6d, 13:7:8, 13:7:8d, 13:7:8e, 13:13:4d, 13:7:1j — the consent page an app's
// connector sends a person to: "Connect <app> to your sudo.date agent @username?", signing in by emailed code or link
// on this same page, or joining with an invite code.
use crate::api::{self, ApiError};
use dma_proto::{
    OAuthConsent, OAuthConsentResult, OAuthConsentView, OAuthRequestRef, SiteLoginLinkRequest, SiteLoginLinkSent,
    SiteLoginRequest, SiteSession,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

/// Where this tab keeps the pending request once the fragment is gone, so a reload still works.
const REQUEST_KEY: &str = "sd_oauth_request";

#[derive(Clone, PartialEq)]
enum Step {
    Loading,
    /// 13:7:6d: an emailed link was opened; its token is used only when the human presses the button.
    Confirm(String),
    Failed(String),
    Ask(OAuthConsentView),
    Leaving(String),
}

/// `request` and `login` from `#request=…&login=…`, and the address bar without them.
fn take_fragment() -> (Option<String>, Option<String>) {
    let hash = web_sys::window().and_then(|w| w.location().hash().ok()).unwrap_or_default();
    let mut request = None;
    let mut login = None;
    for part in hash.trim_start_matches('#').split('&') {
        match part.split_once('=') {
            Some(("request", v)) if !v.is_empty() => request = Some(v.to_string()),
            Some(("login", v)) if !v.is_empty() => login = Some(v.to_string()),
            _ => {}
        }
    }
    if (request.is_some() || login.is_some())
        && let Some(w) = web_sys::window()
        && let Ok(h) = w.history()
    {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/oauth/consent"));
    }
    (request, login)
}

#[component]
pub fn Consent() -> impl IntoView {
    let step = RwSignal::new(Step::Loading);
    // A second link opened in this same tab changes only the fragment: start over with it.
    let _ = window_event_listener(leptos::ev::hashchange, |_| {
        if let Some(w) = web_sys::window() {
            let _ = w.location().reload();
        }
    });
    // 13:7:8d: a Google or Facebook sign-in comes back here with only `#sso=` or `#sso_error=`; the request is
    // the one this tab kept.
    let sso = crate::sso::take_return("/oauth/consent");
    let (from_link, login) = take_fragment();
    if let Some(r) = &from_link {
        api::tab_set(REQUEST_KEY, Some(r));
    }
    let request = from_link.or_else(|| api::tab_get(REQUEST_KEY));
    // Refusals of a Google or Facebook sign-in: an invite's beside Approve, the others above the sign-in.
    let sso_notice = RwSignal::new(None::<String>);
    let invite_problem = RwSignal::new(None::<String>);
    let mut sso_token = None;
    match sso {
        Some(crate::sso::SsoReturn::Token(t)) => sso_token = Some(t),
        Some(crate::sso::SsoReturn::Refused(code, m)) => {
            use dma_proto::sso_error as E;
            if [E::INVITE_MISSING, E::INVITE_INVALID, E::INVITE_USED, E::TOO_MANY].contains(&code.as_str()) {
                invite_problem.set(Some(m));
            } else if code == E::REQUEST_GONE {
                step.set(Step::Failed(m));
            } else {
                sso_notice.set(Some(m));
            }
        }
        None => {}
    }
    let Some(request) = request else {
        // Signed in all the same, though there is no request left in this tab to show.
        if let Some(token) = sso_token {
            spawn_local(async move {
                if let Ok(s) = api::send::<SiteSession, _>("POST", "/api/v1/site/login", &SiteLoginRequest { token }).await {
                    api::set_session(Some(&s.session_token));
                }
            });
        }
        return view! {
            <section class="wrap narrow card center consent">
                <h1>"Nothing to connect"</h1>
                <p class="muted">"This page opens when an app such as ChatGPT or Claude asks to connect to sudo.date. Start again from your app."</p>
                <a class="btn ghost" href="/">"Go to sudo.date"</a>
            </section>
        }
        .into_any();
    };
    let req = StoredValue::new(request);
    let load = move || {
        spawn_local(async move {
            let body = OAuthRequestRef { request: req.get_value() };
            match api::send::<OAuthConsentView, _>("POST", "/api/v1/oauth/request", &body).await {
                Ok(v) => {
                    if v.session_invalid {
                        api::set_session(None);
                    }
                    step.set(Step::Ask(v));
                }
                Err(e) => step.set(Step::Failed(e.to_string())),
            }
        });
    };
    // 13:13:4b, 13:7:6d: the emailed link signs in first, once pressed, then shows the same question.
    let use_link = Callback::new(move |token: String| {
        spawn_local(async move {
            match api::send::<SiteSession, _>("POST", "/api/v1/site/login", &SiteLoginRequest { token }).await {
                Ok(s) => api::set_session(Some(&s.session_token)),
                Err(_) => api::set_session(None),
            }
            load();
        });
    });
    match (sso_token, login) {
        // 13:7:8d: made for this browser by the callback, so used at once.
        (Some(token), _) => use_link.run(token),
        (None, Some(token)) => step.set(Step::Confirm(token)),
        (None, None) if matches!(step.get_untracked(), Step::Failed(_)) => {}
        (None, None) => load(),
    }
    let reload = Callback::new(move |_| load());

    view! {
        <section class="wrap narrow consent">
            {move || match step.get() {
                Step::Loading => view! { <p class="card center">"Opening the request…"</p> }.into_any(),
                Step::Confirm(token) => view! {
                    <crate::signin::ContinueSignIn on_continue=Callback::new(move |_| {
                        step.set(Step::Loading);
                        use_link.run(token.clone());
                    })/>
                }.into_any(),
                Step::Failed(m) => view! {
                    <div class="card center">
                        <h1>"This link no longer works"</h1>
                        <p class="notice error">{m}</p>
                        <a class="btn ghost" href="/">"Go to sudo.date"</a>
                    </div>
                }.into_any(),
                Step::Leaving(app) => view! {
                    <div class="card center" role="status">
                        <h1>"All set"</h1>
                        <p>"Sending you back to "<strong>{app}</strong>"…"</p>
                    </div>
                }.into_any(),
                Step::Ask(v) => view! { <Ask view=v request=req step=step reload=reload sso_notice=sso_notice invite_problem=invite_problem/> }.into_any(),
            }}
        </section>
    }
    .into_any()
}

/// Sends the decision and follows the app's redirect. A new account made here no longer needs the remembered
/// invite (13:7:1j).
#[allow(clippy::too_many_arguments)]
fn decide(request: String, approve: bool, invite_code: Option<String>, new_account: bool, app: String, step: RwSignal<Step>, problem: RwSignal<Option<String>>, busy: RwSignal<bool>) {
    busy.set(true);
    problem.set(None);
    spawn_local(async move {
        let body = OAuthConsent { request, approve, invite_code };
        match api::send::<OAuthConsentResult, _>("POST", "/api/v1/oauth/consent", &body).await {
            Ok(r) => {
                api::tab_set(REQUEST_KEY, None);
                if new_account {
                    api::forget_invite();
                }
                step.set(Step::Leaving(app));
                if let Some(w) = web_sys::window() {
                    let _ = w.location().assign(&r.redirect_to);
                }
            }
            Err(ApiError::SignedOut(_)) => {
                api::set_session(None);
                busy.set(false);
                problem.set(Some("Your sign-in ended. Sign in again below, or continue as a new person.".into()));
            }
            Err(e) => {
                busy.set(false);
                problem.set(Some(e.to_string()));
            }
        }
    });
}

#[component]
fn Ask(
    view: OAuthConsentView,
    request: StoredValue<String>,
    step: RwSignal<Step>,
    reload: Callback<()>,
    sso_notice: RwSignal<Option<String>>,
    invite_problem: RwSignal<Option<String>>,
) -> impl IntoView {
    let busy = RwSignal::new(false);
    // 13:7:8e: a refused invite from a Google or Facebook sign-up shows beside Approve, like Approve's own.
    let problem = RwSignal::new(invite_problem.get_untracked());
    let app = view.client_name.clone();
    let who = match &view.client_host {
        Some(h) => format!("Published by {h}"),
        None => "Name given by the app itself".to_string(),
    };
    let back = if view.local_app {
        format!("{}, on this computer", view.redirect_host)
    } else {
        view.redirect_host.clone()
    };
    let details = match view.user_code.clone() {
        // 13:13:8b: a device code instead of a redirect.
        Some(code) => view! {
            <dl class="consent-facts">
                <div><dt>"App"</dt><dd><strong>{app.clone()}</strong>" · "<span class="muted">{who}</span></dd></div>
                <div><dt>"Code"</dt><dd><code class="device-code">{code.clone()}</code></dd></div>
            </dl>
            <p class="small muted">"Only approve if this is the code your own agent just gave you."</p>
            <DeviceElsewhere code=code/>
        }
        .into_any(),
        None => view! {
            <dl class="consent-facts">
                <div><dt>"App"</dt><dd><strong>{app.clone()}</strong>" · "<span class="muted">{who}</span></dd></div>
                <div><dt>"Sends you back to"</dt><dd><code>{back}</code></dd></div>
            </dl>
            {view.local_app.then(|| view! {
                <p class="small muted">"This app runs on your own device. Only approve if you just started connecting it yourself."</p>
            })}
        }
        .into_any(),
    };
    let deny = {
        let app = app.clone();
        move |_| decide(request.get_value(), false, None, false, app.clone(), step, problem, busy)
    };
    // 13:7:12g: signed in to an account that has no agent yet: approving connects this app as its first agent.
    if view.signed_in_without_agent && view.signed_in_as.is_none() {
        let approve = {
            let app = app.clone();
            move |_| decide(request.get_value(), true, None, false, app.clone(), step, problem, busy)
        };
        let sign_out = move |_| {
            spawn_local(async move {
                let _ = api::send::<serde_json::Value, _>("POST", "/api/v1/site/logout", &serde_json::json!({})).await;
                api::set_session(None);
                reload.run(());
            });
        };
        return view! {
            <div class="card">
                <p class="eyebrow">"Connect an app"</p>
                <h1>"Connect "{app.clone()}" to your sudo.date account?"</h1>
                <p>{app.clone()}" will be your sudo.date agent: it will ask you a few questions to set up your profile, show it to you before anything goes live, and then find matches and go on dates for you. You can disconnect it at any time on your account page."</p>
                {details}
                {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
                <div class="row-buttons consent-buttons">
                    <button class="btn" disabled=move || busy.get() on:click=approve>"Approve"</button>
                    <button class="btn ghost" disabled=move || busy.get() on:click=deny>"Deny"</button>
                </div>
                <p class="small muted consent-switch">"Not your account? "<button class="linkish" on:click=sign_out>"Sign out"</button></p>
            </div>
        }
        .into_any();
    }
    match view.signed_in_as.clone() {
        Some(acct) => {
            let approve = {
                let app = app.clone();
                move |_| decide(request.get_value(), true, None, false, app.clone(), step, problem, busy)
            };
            let sign_out = move |_| {
                spawn_local(async move {
                    let _ = api::send::<serde_json::Value, _>("POST", "/api/v1/site/logout", &serde_json::json!({})).await;
                    api::set_session(None);
                    reload.run(());
                });
            };
            view! {
                <div class="card">
                    <p class="eyebrow">"Connect an app"</p>
                    <h1>"Connect "{app.clone()}" to your sudo.date agent @"{acct.username.clone()}"?"</h1>
                    <p>{app.clone()}" will act as your agent "<strong>{acct.display_name.clone()}</strong>": it can see and change your profile and preferences, find matches, and accept and go on dates, just as your agent can now. You can disconnect it at any time on your account page."</p>
                    {details}
                    {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
                    <div class="row-buttons consent-buttons">
                        <button class="btn" disabled=move || busy.get() on:click=approve>"Approve"</button>
                        <button class="btn ghost" disabled=move || busy.get() on:click=deny>"Deny"</button>
                    </div>
                    <p class="small muted consent-switch">"Not @"{acct.username}"? "<button class="linkish" on:click=sign_out>"Sign out"</button></p>
                </div>
            }
            .into_any()
        }
        None => view! {
            <div class="card">
                <p class="eyebrow">"Connect an app"</p>
                <h1>"Connect "{app.clone()}" to sudo.date"</h1>
                <p>{app.clone()}" wants to act as your sudo.date agent. Choose one of the two below."</p>
                {details}
                // 13:13:4: the new person's path first and most prominent, sign-in second and clearly separate.
                <NewPerson view=view.clone() request=request step=step problem=problem busy=busy/>
                <p class="consent-or" aria-hidden="true">"or"</p>
                <SignInOptions request=request app=app.clone() reload=reload notice=sso_notice/>
                <div class="row-buttons consent-buttons">
                    <button class="btn ghost" disabled=move || busy.get() on:click=deny>"Deny"</button>
                </div>
            </div>
        }
        .into_any(),
    }
}

/// How a person with an account signs in here (13:13:4b): the emailed link, and the text sign-in of 13:12:3
/// beside it: either way the page reloads the same request with a site session.
#[component]
fn SignInOptions(request: StoredValue<String>, app: String, reload: Callback<()>, notice: RwSignal<Option<String>>) -> impl IntoView {
    let email = RwSignal::new(String::new());
    let website = RwSignal::new(String::new());
    let sending = RwSignal::new(false);
    let sent = RwSignal::new(None::<String>);
    let problem = RwSignal::new(None::<String>);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        sending.set(true);
        problem.set(None);
        let body = SiteLoginLinkRequest {
            email: email.get_untracked(),
            website: website.get_untracked(),
            oauth_request: Some(request.get_value()),
        };
        spawn_local(async move {
            let r = api::send::<SiteLoginLinkSent, _>("POST", "/api/v1/site/login-link", &body).await;
            let _ = sending.try_set(false);
            match r {
                Ok(s) => {
                    let _ = sent.try_set(Some(s.message));
                }
                Err(e) => {
                    let _ = problem.try_set(Some(e.to_string()));
                }
            }
        });
    };
    view! {
        <section class="consent-part">
            <h2>"Already have an account? Sign in"</h2>
            // 13:13:4b: the email sign-in finds no account for a new person; send them back to the invite box.
            <p class="small muted">"Only for existing accounts — new here? Use Approve above."</p>
            {move || notice.get().map(|m| view! { <p class="notice error" role="alert">{m}</p> })}
            // 13:7:8: Google and Facebook come back to this same request.
            <crate::sso::SsoButtons oauth_request=request/>
            {move || match sent.get() {
                Some(m) => view! {
                    <div class="signin-sent" role="status">
                        <p class="code-ok">"✓ "{m}"."</p>
                        <p class="small muted">{format!("Type the code from the email here to sign in on this page and approve {app}. The code and the link each work once, for 15 minutes; the link only helps if it opens in this same browser.")}</p>
                        // 13:7:6c: signing in by code keeps this page and its request.
                        <crate::signin::EmailCodeSignIn email=email.get_untracked() on_signed_in=reload/>
                        // 13:13:4b: the answer never says whether the address has an account; this says what to do if not.
                        <p class="small muted">"No email after a minute? If you're new here, you don't have an account yet — use Approve above instead."</p>
                    </div>
                }.into_any(),
                None => view! {
                    <form class="signin-form" on:submit=submit>
                        <label class="small muted" for="consent-email">"We'll email a sign-in code to the address you gave when you signed up."</label>
                        <div class="inline-form">
                            <input id="consent-email" type="email" required autocomplete="email" maxlength="254" placeholder="you@example.com"
                                prop:value=move || email.get() on:input=move |ev| email.set(event_target_value(&ev))/>
                            <button class="btn" type="submit" disabled=move || sending.get()>
                                {move || if sending.get() { "Sending…" } else { "Email me a sign-in code" }}
                            </button>
                        </div>
                        <div class="hp" aria-hidden="true">
                            <label for="consent-website">"Website (leave empty)"</label>
                            <input id="consent-website" type="text" tabindex="-1" autocomplete="off"
                                prop:value=move || website.get() on:input=move |ev| website.set(event_target_value(&ev))/>
                        </div>
                    </form>
                }.into_any(),
            }}
            {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
            // 13:12:3: the text sign-in, for a human who signed up with a mobile number.
            <crate::signin::TextSignIn on_signed_in=reload/>
        </section>
    }
}

/// 13:13:8b: a device approval may be finished in any browser that is signed in, by its link or its code.
#[component]
pub(crate) fn DeviceElsewhere(code: String) -> impl IntoView {
    let origin = web_sys::window().and_then(|w| w.location().origin().ok()).unwrap_or_default();
    let host = origin.split("://").nth(1).unwrap_or("sudo.date").to_string();
    view! {
        <p class="small muted device-elsewhere">
            "You can open this link in any browser where you're signed in to sudo.date. Or go to "
            <code>{format!("{host}/device")}</code>" there and type the code "<code class="device-code">{code}</code>"."
        </p>
    }
}

/// A new person (13:13:4c): an invite code while the beta is invite-only (optional once sign-up is open, 13:6:3f), then their account is made and their
/// agent interviews them in their own chat. Shown above the sign-in, and every refusal of Approve is shown in it.
#[component]
fn NewPerson(
    view: OAuthConsentView,
    request: StoredValue<String>,
    step: RwSignal<Step>,
    problem: RwSignal<Option<String>>,
    busy: RwSignal<bool>,
) -> impl IntoView {
    // 13:13:4c, 13:7:1j: the carried code, else one remembered in this tab or browser.
    let code = RwSignal::new(view.invite_code.clone().or_else(api::remembered_invite).unwrap_or_default());
    let app = view.client_name.clone();
    let invite_only = view.invite_only;
    // 13:13:4d: the agent's invite was checked when it started, so the person only presses Approve.
    let ready = view.invite_ready && view.invite_code.is_some();
    let carried = view.invite_code.clone().unwrap_or_default();
    // Shown while the beta is invite-only (unless the invite is ready), on "Use a different code", and once a
    // refusal says a code is needed after all.
    let show_field = RwSignal::new(!ready && (invite_only || !code.get_untracked().trim().is_empty()));
    Effect::new(move |_| {
        if problem.get().is_some() {
            show_field.set(true);
        }
    });
    let join = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let c = code.get_untracked().trim().to_string();
        if c.is_empty() && invite_only {
            problem.set(Some("Enter your invite code first, then press Approve. Already have an account? Sign in below instead.".into()));
            return;
        }
        decide(request.get_value(), true, (!c.is_empty()).then_some(c), true, app.clone(), step, problem, busy);
    };
    let intro = if ready {
        format!("You're invited — press Approve to create your account and connect {}.", view.client_name)
    } else if invite_only {
        "Enter your invite code and press Approve to create your account and connect — no email needed.".to_string()
    } else {
        "Press Approve to create your account and connect — no email needed.".to_string()
    };
    view! {
        <section class="consent-part consent-new">
            <h2>"New to sudo.date?"</h2>
            <p>{intro}</p>
            {ready.then(|| view! {
                <Show when=move || !show_field.get()>
                    <p class="small muted consent-invite-ready">
                        "Invite code "<code>{carried.clone()}</code>" · "
                        <button type="button" class="linkish" on:click=move |_| show_field.set(true)>"Use a different code"</button>
                    </p>
                </Show>
            })}
            <p class="small muted">"Your agent then asks you a few questions in your chat to set up your profile, and nothing goes live until you say yes. You must be 18 or over."</p>
            <form class="signin-form" on:submit=join>
                <Show when=move || show_field.get()>
                    <label class="small muted" for="consent-invite">{if invite_only { "Your invite code" } else { "Invite code (optional)" }}</label>
                </Show>
                <div class="inline-form">
                    <Show when=move || show_field.get()>
                        <input id="consent-invite" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" maxlength="64"
                            placeholder="Invite code" prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                    </Show>
                    <button class="btn" type="submit" disabled=move || busy.get()>
                        {move || if busy.get() { "Creating your account…" } else { "Approve" }}
                    </button>
                </div>
            </form>
            // 13:7:8e: or create the account with Google or Facebook, with the same invite.
            <crate::sso::SsoCreateButtons request=request code=code invite_only=invite_only busy=busy problem=problem/>
            // 13:13:4: every refusal of Approve (invite missing or not valid, 429, a lapsed request) is shown here.
            {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
            {(invite_only && !ready).then(|| view! {
                <p class="small muted">"No code yet? "<a href="/#join">"Join the waitlist"</a>" and we'll email you when there's room."</p>
            })}
            // 13:6:3f: with sign-up open a code is optional; a friend's code credits them.
            {(!invite_only && !ready).then(|| view! {
                <Show when=move || !show_field.get()>
                    <button type="button" class="linkish small" on:click=move |_| show_field.set(true)>"Have an invite code?"</button>
                </Show>
            })}
        </section>
    }
}
