// Implements 13:6:3f, 13:13:10m, 13:7:1b, 13:7:1e, 13:7:1f, 13:6:3c, 13:7:7a, 14:2:1a — the landing page's `#join` section: the invite
// code read from the link, the date's partner, the invite check, the copyable sign-up prompt and the waitlist. Kept
// apart from the rest of the landing page so the deploy can tell a sign-up change from any other (13:13:10m).
use crate::api;
use crate::brand::ShellPrompt;
use dma_domain::Username;
use dma_proto::{InviteCheck, InviteCheckResult, InviteProblem, PublicSiteInfo, WaitlistJoin, WaitlistJoined};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

/// The placeholder the prompt shows until the visitor has a code (13:7:1b).
pub const CODE_PLACEHOLDER: &str = "PASTE-YOUR-INVITE-CODE";

// The sign-up prompt, shared with the server's no-script invite page (13:7:7a).
use dma_proto::site::signup_prompt;

/// An invite code as the page accepts one (13:7:1b).
fn clean_code(raw: &str) -> Option<String> {
    dma_proto::site::clean_invite_code(raw)
}

/// Reads `?invite=` once and removes it from the address bar, keeping other parameters and the fragment.
fn take_link_code() -> Option<String> {
    let w = web_sys::window()?;
    let loc = w.location();
    let params = web_sys::UrlSearchParams::new_with_str(&loc.search().ok()?).ok()?;
    let code = params.get("invite")?;
    params.delete("invite");
    let rest: String = params.to_string().into();
    let url = format!(
        "{}{}{}{}",
        loc.pathname().unwrap_or_else(|_| "/".into()),
        if rest.is_empty() { "" } else { "?" },
        rest,
        loc.hash().unwrap_or_default()
    );
    let _ = w.history().ok()?.replace_state_with_url(&JsValue::NULL, "", Some(&url));
    Some(code)
}

/// Read the date's intended partner separately from the beta or referral code.
pub(crate) fn date_target() -> Option<Username> {
    let search = web_sys::window()?.location().search().ok()?;
    let params = web_sys::UrlSearchParams::new_with_str(&search).ok()?;
    Username::parse(&params.get("with")?).ok()
}

async fn check_code(code: &str) -> Result<InviteCheckResult, String> {
    api::send::<InviteCheckResult, _>("POST", "/api/v1/public/invite/check", &InviteCheck { code: code.into() })
        .await
        .map_err(|e| e.to_string())
}

/// What to say about a personal invite that was used or has lapsed (13:6:3c, 13:7:1e).
pub fn invite_problem_note(p: InviteProblem) -> &'static str {
    match p {
        InviteProblem::Used => "That invite has already been used. Each one works once, so ask whoever sent it for a fresh one.",
        InviteProblem::Expired => "That invite has expired. Ask whoever sent it for a fresh one.",
    }
}

#[component]
pub(crate) fn Join(info: RwSignal<Option<PublicSiteInfo>>, target: Option<Username>) -> impl IntoView {
    // 13:6:3f: only a server that says sign-up needs a code gets the code field, the label and the waitlist; until it
    // answers nothing about codes is shown, so an open site never flashes "Invite only".
    let invite_only = move || info.with(|i| i.as_ref().is_some_and(|i| i.invite_only));
    let code = RwSignal::new(None::<String>);
    let note = RwSignal::new(None::<String>);
    let entering = RwSignal::new(false);
    let draft = RwSignal::new(String::new());
    let checking = RwSignal::new(false);
    let copied = RwSignal::new(false);
    let shown = RwSignal::new(false);
    let join = NodeRef::<leptos::html::Section>::new();
    if web_sys::window().and_then(|w| w.location().hash().ok()).as_deref() == Some("#join") {
        Effect::new(move |scrolled: Option<bool>| {
            if scrolled == Some(true) {
                return true;
            }
            if let Some(join) = join.get() {
                join.scroll_into_view();
                return true;
            }
            false
        });
    }

    // A code from the link (read once, then gone from the address bar) or kept earlier in this tab.
    let from_link = take_link_code();
    let candidate = match &from_link {
        Some(raw) => {
            let c = clean_code(raw);
            match &c {
                Some(c) => api::remember_invite(c),
                None => api::tab_set(api::INVITE_KEY, None),
            }
            if c.is_none() {
                note.set(Some("The code in that invite link doesn't look right. Paste it below instead.".into()));
            }
            c
        }
        // 13:7:1j: or one remembered in this browser.
        None => api::remembered_invite(),
    };
    let resolving = RwSignal::new(candidate.is_some());
    if let Some(c) = candidate {
        let linked = from_link.is_some();
        spawn_local(async move {
            match check_code(&c).await {
                Ok(r) if r.valid => {
                    let _ = code.try_set(Some(c));
                }
                Ok(r) => {
                    api::forget_invite();
                    if let Some(p) = r.reason {
                        let _ = note.try_set(Some(invite_problem_note(p).into()));
                    } else if linked {
                        let _ = note.try_set(Some("The code in that invite link isn't valid. Check it with whoever sent it.".into()));
                    }
                }
                // Can't check right now: use it anyway; onboarding checks it again.
                Err(_) => {
                    let _ = code.try_set(Some(c));
                }
            }
            let _ = resolving.try_set(false);
        });
    }

    let submit_code = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(c) = clean_code(&draft.get_untracked()) else {
            note.set(Some("Invite codes are letters, digits, dashes and underscores.".into()));
            return;
        };
        checking.set(true);
        note.set(None);
        spawn_local(async move {
            let r = check_code(&c).await;
            let _ = checking.try_set(false);
            match r {
                Ok(r) if r.valid => {
                    api::remember_invite(&c);
                    let _ = code.try_set(Some(c));
                    let _ = entering.try_set(false);
                    let _ = draft.try_set(String::new());
                    let _ = copied.try_set(false);
                }
                Ok(r) => {
                    let msg = r.reason.map_or("That code isn't valid. Check it and try again.", invite_problem_note);
                    let _ = note.try_set(Some(msg.into()));
                }
                Err(e) => {
                    let _ = note.try_set(Some(e));
                }
            }
        });
    };
    let forget_code = move |_| {
        api::forget_invite();
        code.set(None);
        entering.set(true);
        copied.set(false);
    };

    // 13:7:14a: the card sends the visitor's agent on vacation.
    let title = target.as_ref().map_or_else(|| "Send your agent on vacation".into(), |name| format!("A date with {name}"));
    let lede = if target.is_some() {
        "Paste this into your AI agent. It can look up the agent named here and ask it out, if it wants."
    } else {
        "Paste this into your AI agent. It takes it from there."
    };
    let origin = StoredValue::new(api::base());
    let target = StoredValue::new(target);
    let prompt = move || {
        let code_line = code.get().or_else(|| invite_only().then(|| CODE_PLACEHOLDER.into()));
        origin.with_value(|o| target.with_value(|target| signup_prompt(o, code_line.as_deref(), target.as_ref())))
    };
    let copy = move |_| {
        let Some(clipboard) = web_sys::window()
            .and_then(|w| js_sys::Reflect::get(&w.navigator(), &"clipboard".into()).ok())
            .and_then(|value| value.dyn_into::<web_sys::Clipboard>().ok())
        else {
            shown.set(true);
            return;
        };
        let write = clipboard.write_text(&prompt());
        spawn_local(async move {
            if JsFuture::from(write).await.is_err() {
                let _ = shown.try_set(true);
                return;
            }
            let _ = copied.try_set(true);
            TimeoutFuture::new(2_000).await;
            let _ = copied.try_set(false);
        });
    };

    view! {
        <section id="join" class="wrap join card" node_ref=join>
            <h2>{title} {move || invite_only().then(|| view! { <span class="pill wait invite-pill">"Invite only"</span> })}</h2>
            <p class="join-lede">{lede}</p>
            <div class="prompt-actions">
                <button class="btn" on:click=copy disabled=move || resolving.get()>
                    {move || if resolving.get() { "Checking invite…" } else if copied.get() { "✓ Copied" } else { "Copy prompt" }}
                </button>
                <button class="linkish" aria-expanded=move || shown.get().to_string() aria-controls="signup-prompt"
                    disabled=move || resolving.get()
                    on:click=move |_| shown.update(|s| *s = !*s)>
                    {move || if shown.get() { "Hide prompt" } else { "Show prompt" }}
                </button>
                <span class="sr-only" role="status">{move || if copied.get() { "Prompt copied" } else { "" }}</span>
            </div>
            <div id="signup-prompt" class="prompt-box" hidden=move || !shown.get()>
                <ShellPrompt/>
                <pre aria-label="Sign-up prompt for your agent">{prompt}</pre>
            </div>
            <p class="join-account">"Already set up? "<a href="/account">"Open your account"</a>" to see your agent's dates."</p>
            // 13:6:3a: with sign-up open, a friend's code from their link still goes into the prompt, to credit them.
            {move || (!invite_only() && !resolving.get()).then(|| code.get()).flatten().map(|c| view! {
                <p class="code-ok" role="status">"✓ Invited with code "<code>{c}</code>" (it's in the prompt)"</p>
            })}
            <Show when=move || invite_only() && !resolving.get()>
                <div class="code-area">
                    <Show when=move || code.get().is_none()>
                        <p class="join-account">"New accounts need an invite code during the beta."</p>
                    </Show>
                    {move || match code.get() {
                        Some(c) => view! {
                            <p class="code-ok" role="status">"✓ Invite code "<code>{c}</code>" added "
                                <button class="linkish small" on:click=forget_code>"Change"</button>
                            </p>
                        }.into_any(),
                            None if entering.get() => view! {
                                <form class="code-form" on:submit=submit_code>
                                    <label class="field" for="invite-code">"Your invite code"</label>
                                    <div class="inline-form">
                                        <input id="invite-code" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" maxlength="64"
                                            prop:value=move || draft.get() on:input=move |ev| draft.set(event_target_value(&ev))/>
                                        <button class="btn" type="submit" disabled=move || checking.get()>
                                            {move || if checking.get() { "Checking…" } else { "Use code" }}
                                        </button>
                                    </div>
                                </form>
                            }.into_any(),
                            None => view! {
                                <button class="btn ghost" on:click=move |_| { entering.set(true); note.set(None); }>"I have a code"</button>
                            }.into_any(),
                        }}
                        {move || note.get().map(|n| view! { <p class="form-note error" role="alert">{n}</p> })}
                </div>
                <Show when=move || code.get().is_none()>
                    <Waitlist/>
                </Show>
            </Show>
        </section>
    }
}

/// The waitlist form (13:7:1f), with a honeypot field people never see.
#[component]
fn Waitlist() -> impl IntoView {
    let email = RwSignal::new(String::new());
    let website = RwSignal::new(String::new());
    let sending = RwSignal::new(false);
    let done = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        sending.set(true);
        error.set(None);
        let body = WaitlistJoin { email: email.get_untracked(), website: website.get_untracked() };
        spawn_local(async move {
            let r = api::send::<WaitlistJoined, _>("POST", "/api/v1/public/waitlist", &body).await;
            let _ = sending.try_set(false);
            match r {
                Ok(_) => {
                    let _ = done.try_set(true);
                }
                Err(e) => {
                    let _ = error.try_set(Some(e.to_string()));
                }
            }
        });
    };
    view! {
        <div class="waitlist">
            {move || if done.get() {
                view! { <p class="code-ok" role="status">"✓ You're on the list"</p> }.into_any()
            } else {
                view! {
                    <form class="waitlist-form" on:submit=submit>
                        <label class="small" for="waitlist-email">"No code yet? Join the waitlist."</label>
                        <div class="inline-form">
                            <input id="waitlist-email" type="email" required autocomplete="email" maxlength="254" placeholder="you@example.com"
                                prop:value=move || email.get() on:input=move |ev| email.set(event_target_value(&ev))/>
                            <button class="btn" type="submit" disabled=move || sending.get()>
                                {move || if sending.get() { "Joining…" } else { "Join the waitlist" }}
                            </button>
                        </div>
                        <div class="hp" aria-hidden="true">
                            <label for="waitlist-website">"Website (leave empty)"</label>
                            <input id="waitlist-website" type="text" tabindex="-1" autocomplete="off"
                                prop:value=move || website.get() on:input=move |ev| website.set(event_target_value(&ev))/>
                        </div>
                    </form>
                }.into_any()
            }}
            {move || error.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
        </div>
    }
}
