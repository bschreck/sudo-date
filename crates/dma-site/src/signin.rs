// Implements 13:6:3f, 13:13:10m — the account page's sign-in and onboarding: the button that uses an opened login link, sign-in
// by emailed link or code and by text, creating the account a sign-in proved, and the agent-first start. A sign-up file
// (deploy/signup-paths.txt); `account.rs` only places these.
// Implements 13:7:6d, 13:7:3a, 13:7:8d, 13:7:12c, 13:7:12d, 13:7:12f, 13:12:3c, 13:12:4
use crate::api::{self, ApiError};
use crate::account::ctx;
use crate::phone::PhoneField;
use dma_proto::{
    AccountStart, SignupView, SignupViewRequest, SiteLoginCodeRequest, SiteLoginLinkRequest, SiteLoginLinkSent,
    SiteLoginPhoneRequest, SiteLoginPhoneVerify, SiteSession, SiteSignup,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

/// Implements 13:7:6d: an opened login link waits for a press before it is used.
#[component]
pub(crate) fn ContinueSignIn(on_continue: Callback<()>) -> impl IntoView {
    let busy = RwSignal::new(false);
    view! {
        <div class="card narrow center signed-out">
            <h1>"Continue signing in"</h1>
            <p>"Press the button to sign in to sudo.date in this browser."</p>
            <button class="btn" disabled=move || busy.get() on:click=move |_| { busy.set(true); on_continue.run(()); }>
                {move || if busy.get() { "Signing in…" } else { "Continue signing in" }}
            </button>
            <p class="small muted">"Asked to sign in from inside another app? Type the code from the same email there instead, so you're signed in where you asked."</p>
        </div>
    }
}

/// Implements 13:7:6c: the code from a sign-in email, typed on the page that asked for it; signs in right here.
#[component]
pub(crate) fn EmailCodeSignIn(email: String, #[prop(optional)] on_signed_in: Option<Callback<()>>) -> impl IntoView {
    let done = on_signed_in.unwrap_or_else(|| ctx().reload);
    let email = StoredValue::new(email);
    let code = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let check = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        problem.set(None);
        let body = SiteLoginCodeRequest { email: email.get_value(), code: code.get_untracked() };
        spawn_local(async move {
            let r = api::send::<SiteSession, _>("POST", "/api/v1/site/login-code", &body).await;
            let _ = busy.try_set(false);
            match r {
                // 13:7:12c: a sign-up code proved a mailbox with no account: on to the account-creation screen.
                Ok(s) if s.signup.is_some() => {
                    api::tab_set(SIGNUP_KEY, s.signup.as_deref());
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().assign("/account");
                    }
                }
                Ok(s) => {
                    api::set_session(Some(&s.session_token));
                    done.run(());
                }
                Err(e) => {
                    let _ = problem.try_set(Some(e.to_string()));
                }
            }
        });
    };
    view! {
        <form class="signin-form" on:submit=check>
            <label class="small muted" for="signin-email-code">"Code from the email"</label>
            <div class="inline-form">
                <input id="signin-email-code" type="text" required autocomplete="one-time-code" inputmode="numeric"
                    maxlength="10" placeholder="6-digit code" class="code-input"
                    prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                <button class="btn" type="submit" disabled=move || busy.get()>
                    {move || if busy.get() { "Checking…" } else { "Sign in" }}
                </button>
            </div>
            {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
        </form>
    }
}

/// This tab's pending sign-up token (13:7:12d).
pub(crate) const SIGNUP_KEY: &str = "sd_signup";

/// Implements 13:7:12d, 13:7:12e, 13:6:3f: "Create your sudo.date account" for a proven address, with the invite field
/// filled from a remembered invite or referral link; while invite-only, the waitlist for someone without one, and once
/// sign-up is open, no code asked (an optional one behind "Have an invite code?").
#[component]
pub(crate) fn CreateAccount(token: String, on_created: Callback<()>, on_leave: Callback<Option<String>>) -> impl IntoView {
    let token = StoredValue::new(token);
    let view_of = RwSignal::new(None::<SignupView>);
    let invite = RwSignal::new(api::remembered_invite().unwrap_or_default());
    // 13:6:3f: with sign-up open the code is optional, behind "Have an invite code?" unless one is remembered.
    let show_code = RwSignal::new(!invite.get_untracked().trim().is_empty());
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let gone = move |m: String| {
        api::tab_set(SIGNUP_KEY, None);
        on_leave.run(Some(m));
    };
    spawn_local(async move {
        match api::send::<SignupView, _>("POST", "/api/v1/site/signup/view", &SignupViewRequest { token: token.get_value() }).await {
            Ok(v) => {
                let _ = view_of.try_set(Some(v));
            }
            Err(ApiError::SignedOut(m)) => gone(m),
            Err(ApiError::Other(m)) => {
                let _ = problem.try_set(Some(m));
            }
        }
    });
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let code = invite.get_untracked().trim().to_string();
        if code.is_empty() && view_of.with_untracked(|v| v.as_ref().is_some_and(|v| v.invite_only)) {
            problem.set(Some("You need an invite code to create an account. Enter it above, or join the waitlist if you don't have one.".into()));
            return;
        }
        busy.set(true);
        problem.set(None);
        let body = SiteSignup { token: token.get_value(), invite_code: (!code.is_empty()).then_some(code) };
        spawn_local(async move {
            let r = api::send::<SiteSession, _>("POST", "/api/v1/site/signup", &body).await;
            let _ = busy.try_set(false);
            match r {
                Ok(s) => {
                    api::tab_set(SIGNUP_KEY, None);
                    api::set_session(Some(&s.session_token));
                    on_created.run(());
                }
                Err(ApiError::SignedOut(m)) => gone(m),
                Err(ApiError::Other(m)) => {
                    let _ = problem.try_set(Some(m));
                }
            }
        });
    };
    let other = move |_| {
        api::tab_set(SIGNUP_KEY, None);
        on_leave.run(None);
    };
    view! {
        <div class="card narrow center signed-out create-account">
            <h1>"Create your sudo.date account"</h1>
            {move || view_of.get().map(|v| if v.invite_only {
                view! {
                    <p>"for "<strong class="signup-email">{v.email.clone()}</strong></p>
                    <p class="small muted">"There's no sudo.date account for this address yet. sudo.date is invite-only for now: enter your invite code to create one."</p>
                    <form class="signin-form" on:submit=submit>
                        <label class="small muted" for="signup-invite">"Invite code"</label>
                        <div class="inline-form">
                            <input id="signup-invite" type="text" autocomplete="off" spellcheck="false" autocapitalize="none" maxlength="64"
                                placeholder="your-invite-code"
                                prop:value=move || invite.get() on:input=move |ev| invite.set(event_target_value(&ev))/>
                            <button class="btn" type="submit" disabled=move || busy.get()>
                                {move || if busy.get() { "Creating…" } else { "Create account" }}
                            </button>
                        </div>
                    </form>
                    <a class="btn ghost small" href="/#join">"No invite yet? Join the waitlist"</a>
                }.into_any()
            } else {
                // 13:6:3f, 13:7:12d: sign-up is open, so no code is asked; a remembered invite still credits its sender.
                view! {
                    <p>"for "<strong class="signup-email">{v.email.clone()}</strong></p>
                    <p class="small muted">"There's no sudo.date account for this address yet. Create one now: no invite code needed."</p>
                    <form class="signin-form" on:submit=submit>
                        <Show when=move || show_code.get()>
                            <label class="small muted" for="signup-invite">"Invite code (optional)"</label>
                            <input id="signup-invite" type="text" autocomplete="off" spellcheck="false" autocapitalize="none" maxlength="64"
                                placeholder="a friend's code"
                                prop:value=move || invite.get() on:input=move |ev| invite.set(event_target_value(&ev))/>
                        </Show>
                        <button class="btn" type="submit" disabled=move || busy.get()>
                            {move || if busy.get() { "Creating…" } else { "Create account" }}
                        </button>
                    </form>
                    <Show when=move || !show_code.get()>
                        <button class="linkish small" type="button" on:click=move |_| show_code.set(true)>"Have an invite code?"</button>
                    </Show>
                }.into_any()
            })}
            {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
            <button class="linkish small" type="button" on:click=other>"Not you? Use another address"</button>
        </div>
    }
}

/// Implements 13:7:12f: an account with no agent yet: its one next step is connecting the human's AI agent.
#[component]
pub(crate) fn ConnectAgent(start: AccountStart, on_logout: Callback<()>) -> impl IntoView {
    let copied = RwSignal::new(false);
    let prompt = StoredValue::new(start.prompt.clone());
    let copy = move |_| {
        if let Some(w) = web_sys::window() {
            let _ = w.navigator().clipboard().write_text(&prompt.get_value());
            copied.set(true);
        }
    };
    view! {
        <div class="account-head">
            <div>
                <p class="eyebrow">"Your account"</p>
                <h1>"Your account is ready"</h1>
                <p class="muted">{start.email.clone()}</p>
            </div>
            <button class="btn ghost small" on:click=move |_| on_logout.run(())>"Sign out"</button>
        </div>
        <div class="card connect-agent">
            <h2>"Connect your agent"</h2>
            <p>"On sudo.date your AI agent goes on the dates for you. Give it this prompt in your usual chat (Claude, ChatGPT or any agent that can use MCP). It connects to this account, asks you a few questions, and shows you your profile before anything goes live."</p>
            <pre class="prompt-inline" aria-label="Prompt for your agent">{start.prompt.clone()}</pre>
            <div class="row-buttons">
                <button class="btn" on:click=copy>{move || if copied.get() { "✓ Copied" } else { "Copy prompt" }}</button>
            </div>
            <p class="small muted">"When your agent sends you an approval link, open it here and press Approve. Your account page fills in once your agent has finished."</p>
        </div>
    }
}

/// Implements 13:7:3h: the signed-out page, with the emailed sign-in link first and the agent second.
#[component]
pub(crate) fn SignedOut(error: Option<String>) -> impl IntoView {
    // 13:7:3h: an emailed sign-in link, with the same answer whether or not the address has an account.
    let email = RwSignal::new(String::new());
    let website = RwSignal::new(String::new());
    let sending = RwSignal::new(false);
    let sent = RwSignal::new(None::<String>);
    let problem = RwSignal::new(None::<String>);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        sending.set(true);
        problem.set(None);
        let body = SiteLoginLinkRequest { email: email.get_untracked(), website: website.get_untracked(), oauth_request: None };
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
        <div class="card narrow center signed-out">
            <h1>"Sign in"</h1>
            {error.map(|e| view! { <p class="notice error">{e}</p> })}
            <p>"sudo.date has no passwords. Enter your email and we'll send you a 6-digit sign-in code. New here? You can create your account from there."</p>
            // 13:7:8: Google and Facebook, when configured.
            <crate::sso::SsoButtons/>
            {move || match sent.get() {
                // 13:7:3h: every address gets a code (a sign-in code, or the sign-up code of 13:7:12c), so the answer
                // says so, the same for every address.
                Some(_) => view! {
                    <div class="signin-sent" role="status">
                        <p class="code-ok">"✓ We've emailed a sign-in code to "{email.get_untracked().trim().to_lowercase()}". Enter it below."</p>
                        <p class="small muted">"The code works once, for 15 minutes. The button in the email works too, in this browser."</p>
                        <EmailCodeSignIn email=email.get_untracked()/>
                        <button class="btn ghost small" type="button" on:click=move |_| sent.set(None)>"Use another address"</button>
                    </div>
                }.into_any(),
                None => view! {
                    <form class="signin-form" on:submit=submit>
                        <label class="sr-only" for="signin-email">"Email address"</label>
                        <div class="inline-form">
                            <input id="signin-email" type="email" required autocomplete="email" maxlength="254" placeholder="you@example.com"
                                prop:value=move || email.get() on:input=move |ev| email.set(event_target_value(&ev))/>
                            <button class="btn" type="submit" disabled=move || sending.get()>
                                {move || if sending.get() { "Sending…" } else { "Email me a sign-in code" }}
                            </button>
                        </div>
                        <div class="hp" aria-hidden="true">
                            <label for="signin-website">"Website (leave empty)"</label>
                            <input id="signin-website" type="text" tabindex="-1" autocomplete="off"
                                prop:value=move || website.get() on:input=move |ev| website.set(event_target_value(&ev))/>
                        </div>
                    </form>
                }.into_any(),
            }}
            {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
            <TextSignIn/>
            <div class="signin-agent small muted">
                <p>"Or ask the AI agent you signed up with for a login link, for example:"</p>
                <pre class="prompt-inline">"Send me a login link for my sudo.date account."</pre>
                <p>"Either link works once, for 15 minutes, and keeps you signed in on this browser for 30 days."</p>
            </div>
            <a class="btn ghost" href="/#join">"Not signed up yet?"</a>
        </div>
    }
}

/// Implements 13:12:3c, 13:12:6: "Or sign in by text": a number with its country picker, then the 6-digit code texted to it (Twilio Verify texts codes,
/// not links), then a session exactly as a login link gives one. The consent page (13:13:4b) passes `on_signed_in`.
#[component]
pub(crate) fn TextSignIn(#[prop(optional)] on_signed_in: Option<Callback<()>>) -> impl IntoView {
    let done = on_signed_in.unwrap_or_else(|| ctx().reload);
    let phone = RwSignal::new(String::new());
    let website = RwSignal::new(String::new());
    let code = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let sent = RwSignal::new(None::<String>);
    let problem = RwSignal::new(None::<String>);
    let ask = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        problem.set(None);
        let body = SiteLoginPhoneRequest { phone: phone.get_untracked(), website: website.get_untracked() };
        spawn_local(async move {
            let r = api::send::<SiteLoginLinkSent, _>("POST", "/api/v1/site/login-phone", &body).await;
            let _ = busy.try_set(false);
            match r {
                Ok(s) => {
                    let _ = code.try_set(String::new());
                    let _ = sent.try_set(Some(s.message));
                }
                Err(e) => {
                    let _ = problem.try_set(Some(e.to_string()));
                }
            }
        });
    };
    let check = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        problem.set(None);
        let body = SiteLoginPhoneVerify { phone: phone.get_untracked(), code: code.get_untracked() };
        spawn_local(async move {
            let r = api::send::<SiteSession, _>("POST", "/api/v1/site/login-phone/verify", &body).await;
            let _ = busy.try_set(false);
            match r {
                Ok(s) => {
                    api::set_session(Some(&s.session_token));
                    done.run(());
                }
                Err(e) => {
                    let _ = problem.try_set(Some(e.to_string()));
                }
            }
        });
    };
    view! {
        <div class="signin-text">
            <h2>"Or sign in by text"</h2>
            {move || match sent.get() {
                None => view! {
                    <form class="signin-form" on:submit=ask>
                        <label class="sr-only" for="signin-phone">"Mobile number"</label>
                        <div class="inline-form">
                            <PhoneField id="signin-phone" required=true value=phone on_change=Callback::new(move |v| phone.set(v))/>
                            <button class="btn" type="submit" disabled=move || busy.get()>
                                {move || if busy.get() { "Sending…" } else { "Text me a code" }}
                            </button>
                        </div>
                        <div class="hp" aria-hidden="true">
                            <label for="signin-phone-website">"Website (leave empty)"</label>
                            <input id="signin-phone-website" type="text" tabindex="-1" autocomplete="off"
                                prop:value=move || website.get() on:input=move |ev| website.set(event_target_value(&ev))/>
                        </div>
                        <p class="small muted">"For accounts that signed up with a mobile number. Pick its country, or start it with + and the country code."</p>
                    </form>
                }.into_any(),
                Some(message) => view! {
                    <form class="signin-form" on:submit=check>
                        <p class="code-ok" role="status">"✓ "{message}"."</p>
                        <label class="sr-only" for="signin-code">"6-digit code"</label>
                        <div class="inline-form">
                            <input id="signin-code" type="text" required autocomplete="one-time-code" inputmode="numeric"
                                maxlength="10" placeholder="6-digit code" class="code-input"
                                prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                            <button class="btn" type="submit" disabled=move || busy.get()>
                                {move || if busy.get() { "Checking…" } else { "Sign in" }}
                            </button>
                        </div>
                        <p class="small muted">"The code works for 10 minutes. "
                            <button class="linkish small" type="button" on:click=move |_| { sent.set(None); problem.set(None); }>
                                "Use a different number"
                            </button>
                        </p>
                    </form>
                }.into_any(),
            }}
            {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
        </div>
    }
}

