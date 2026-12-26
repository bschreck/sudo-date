// Implements 14:2:1x, 14:2:1s, 14:2:1t, 14:2:1u, 14:2:1v, 13:7:3q
// Implements 14:2:1p
// Implements 14:2:1o
// Implements 14:2:1h, 14:2:1i, 14:2:1j
// Implements 14:2:1f, 14:2:1c
// Implements 13:13:10m — sign-in, account creation and the agent-first start live in signin.rs; this page routes to them.
// Implements 13:17:4b, 13:9:5, 13:9:5a, 13:9:5b, 13:9:7b, 13:7:3b, 13:7:3l — the voice section and the answers.
// Implements 14:2:1b, 14:2:1c, 14:2:1e — friend invitations, match visibility and the private episode under Past dates.
// Implements 13:9:5c, 4:1:2a, 13:2:7b, 13:2:7e, 2:1:3a, 2:4:3b, 13:7:3, 13:7:3a, 13:7:3b, 13:7:3c, 13:7:3d, 13:7:3f, 13:7:3h, 13:7:3i, 13:7:3j, 13:7:3e, 13:7:3o, 13:3:1h, 13:3:1i, 13:7:3k, 13:7:5d, 13:8:2a, 13:8:3a, 13:11:8a, 13:12:3c, 13:12:4, 13:12:6, 13:16:3a, 13:7:6, 13:7:6c, 13:7:6d, 13:5:2b, 13:5:3a, 13:7:8, 13:7:8d, 13:7:2e, 13:7:2h, 13:7:3p, 13:7:10e, 13:7:11e, 13:3:4e, 13:3:1g — the human's account page.
use crate::api::{self, ApiError};
use base64::Engine;
use dma_proto::{
    AccountDeleted, SiteDeleteAccount, AccountAnswersPatch, AccountPreferencesPatch, AutonomyPolicyPatch, ChooseDefaultCharacter, DefaultCharacterList,
    DefaultCharacterView, AccountView, CharacterJobStatus, CharacterView,
    CustomSceneStatus, DateVideoView, PurchaseItem, PurchaseStatus, RenderStatus, SceneChoice,
    SiteImageUpload, SiteLoginRequest, AdminLimitsReset, LimitsView, SiteSession, Dealbreaker, Frequency, LifestyleAttributes, WantsKids,
    ChangeUsername, ChooseVoice, DefaultCharacterChoice, SearchVoices, SiteCloneVoice, VoiceSample, VoiceSearchResult, VoiceSource,
    ShareItem, SharingChoices, AccountIntroduction, AnswerIntroduction,
    TurnIntroStatus, AccountStart,
};
use crate::phone::PhoneField;
use crate::signin::{ConnectAgent, ContinueSignIn, CreateAccount, SIGNUP_KEY, SignedOut};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen_futures::JsFuture;

#[derive(Clone, PartialEq)]
enum State {
    Loading,
    /// 13:7:6d: a login link was opened; nothing is used until the human presses the button.
    Confirm(String),
    SignedOut(Option<String>),
    /// 13:7:12d: a proven address with no account, waiting for an invite.
    Signup(String),
    /// 13:7:12f: signed in, with no agent yet.
    NoAgent(AccountStart),
    Ready,
    Failed(String),
    Deleted,
}

#[component]
pub fn Account() -> impl IntoView {
    let state = RwSignal::new(State::Loading);
    let account = RwSignal::new(None::<AccountView>);
    let notice = RwSignal::new(None::<(bool, String)>);

    let load = move || {
        spawn_local(async move {
            match api::get::<AccountView>("/api/v1/site/account").await {
                Ok(a) => {
                    account.set(Some(a));
                    // A refresh of a page already shown keeps it mounted (13:7:3o): no section is rebuilt or refetched.
                    if !matches!(state.get_untracked(), State::Ready) {
                        state.set(State::Ready);
                    }
                }
                Err(ApiError::SignedOut(_)) => {
                    api::set_session(None);
                    state.set(State::SignedOut(None));
                }
                // 13:7:12f: an account with no agent yet gets its first step instead.
                Err(ApiError::Other(m)) => match api::get::<AccountStart>("/api/v1/site/account/start").await {
                    Ok(start) => state.set(State::NoAgent(start)),
                    Err(_) => state.set(State::Failed(m)),
                },
            }
        });
    };

    // A login link carries its one-time token in the fragment (13:7:3a); it is used only when the human presses
    // "Continue signing in" (13:7:6d), so a mail preview or link scanner that opens the page leaves it unused.
    let token = web_sys::window()
        .and_then(|w| w.location().hash().ok())
        .and_then(|h| h.strip_prefix("#login=").map(str::to_owned));
    // 13:7:12d: a sign-up token from Google, Facebook or the emailed link is kept in this tab, so a reload keeps it.
    if let Some(t) = web_sys::window()
        .and_then(|w| w.location().hash().ok())
        .and_then(|h| h.strip_prefix("#signup=").map(str::to_owned))
        .filter(|t| !t.is_empty())
    {
        api::tab_set(SIGNUP_KEY, Some(&t));
        if let Some(w) = web_sys::window()
            && let Ok(h) = w.history()
        {
            let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/account"));
        }
    }
    let use_link = Callback::new(move |token: String| {
        spawn_local(async move {
            match api::send::<SiteSession, _>("POST", "/api/v1/site/login", &SiteLoginRequest { token }).await {
                Ok(s) => {
                    api::set_session(Some(&s.session_token));
                    load();
                }
                Err(e) => state.set(State::SignedOut(Some(e.to_string()))),
            }
        });
    });
    // 13:7:8d: a Google or Facebook sign-in comes back with a token made for this browser, used at once, or a
    // refusal shown in plain words.
    let returned = crate::sso::take_return("/account");
    if let Some(r) = returned {
        match r {
            crate::sso::SsoReturn::Token(t) => use_link.run(t),
            crate::sso::SsoReturn::Refused(_, m) => state.set(State::SignedOut(Some(m))),
        }
    } else if let Some(token) = token {
        if let Some(w) = web_sys::window()
            && let Ok(h) = w.history()
        {
            let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/account"));
        }
        state.set(State::Confirm(token));
    } else if let Some(t) = api::tab_get(SIGNUP_KEY) {
        state.set(State::Signup(t));
    } else if api::session().is_some() {
        load();
    } else {
        state.set(State::SignedOut(None));
    }

    let deleted = Callback::new(move |_| {
        api::set_session(None);
        account.set(None);
        state.set(State::Deleted);
    });
    let ctx = Ctx { account, notice, reload: Callback::new(move |_| load()), deleted };
    provide_context(ctx);

    let logout = move |_: ()| {
        spawn_local(async move {
            let _ = api::send::<serde_json::Value, _>("POST", "/api/v1/site/logout", &serde_json::json!({})).await;
            api::set_session(None);
            account.set(None);
            state.set(State::SignedOut(None));
        });
    };

    view! {
        <section class="wrap account">
            {move || match state.get() {
                State::Loading => view! { <p class="card center">"Opening your account…"</p> }.into_any(),
                State::Failed(m) => view! { <p class="card center error">{m}</p> }.into_any(),
                State::Deleted => view! {
                    <div class="card narrow center">
                        <h1>"Your account is deleted"</h1>
                        <p>"Your profile, answers, photos, characters, scenes and your lines in past dates are erased. Anything still being removed is gone within 24 hours."</p>
                        <a class="btn" href="/">"Back to the café"</a>
                    </div>
                }.into_any(),
                State::Confirm(token) => view! {
                    <ContinueSignIn on_continue=Callback::new(move |_| use_link.run(token.clone()))/>
                }.into_any(),
                State::SignedOut(err) => view! { <SignedOut error=err/> }.into_any(),
                State::Signup(token) => view! {
                    <CreateAccount
                        token=token
                        on_created=Callback::new(move |_| load())
                        on_leave=Callback::new(move |m: Option<String>| state.set(State::SignedOut(m)))/>
                }.into_any(),
                State::NoAgent(start) => view! { <ConnectAgent start=start on_logout=Callback::new(move |_| logout(()))/> }.into_any(),
                State::Ready => view! {
                    <div class="account-head">
                        <div>
                            <p class="eyebrow">"Your account"</p>
                            <h1>{move || account.with(|a| a.as_ref().map(|a| a.agent_display_name.clone()).unwrap_or_default())}</h1>
                            <UsernameLine/>
                        </div>
                        <div class="row-buttons">
                            // 13:7:11e: only an administrator's account says it is one.
                            {move || account.with(|a| a.as_ref().is_some_and(|a| a.admin)).then(|| view! {
                                <a class="btn ghost small admin-link" href="/admin/waitlist">"Admin"</a>
                            })}
                            <button class="btn ghost small" on:click=move |_| logout(())>"Sign out"</button>
                        </div>
                    </div>
                    {move || notice.get().map(|(ok, m)| view! {
                        <p class=if ok { "notice ok" } else { "notice error" } on:click=move |_| notice.set(None)>{m}</p>
                    })}
                    <div class="account-grid">
                        <InviteFriends/>
                        <Recordings/>
                        <Characters/>
                        <Voice/>
                        <Scenes/>
                        <Payments/>
                        <DateRules/>
                        <DatesPerDay/>
                        <HideAgent/>
                        <Answers/>
                        <Sharing/>
                        <Introductions/>
                    </div>
                    <AgentKey/>
                    // 13:13:5: apps connected by OAuth.
                    <crate::connected_apps::ConnectedApps/>
                    <DeleteAccount/>
                }.into_any(),
            }}
        </section>
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Ctx {
    pub(crate) account: RwSignal<Option<AccountView>>,
    pub(crate) notice: RwSignal<Option<(bool, String)>>,
    pub(crate) reload: Callback<()>,
    deleted: Callback<()>,
}
pub(crate) fn ctx() -> Ctx {
    expect_context::<Ctx>()
}
/// Sends a change and shows the result; a changed account comes back whole.
fn save<B: serde::Serialize + 'static>(c: Ctx, path: &'static str, body: B, done: &'static str) {
    spawn_local(async move {
        match api::send::<AccountView, _>("PUT", path, &body).await {
            Ok(a) => {
                c.account.set(Some(a));
                c.notice.set(Some((true, done.into())));
            }
            Err(e) => c.notice.set(Some((false, e.to_string()))),
        }
    });
}


/// Implements 2:1:3a, 13:7:3b: the agent's @username under its name, with a small "change" link that opens an
/// inline field; the server's answer (the new name, or what to do next) shows in place.
#[component]
fn UsernameLine() -> impl IntoView {
    let c = ctx();
    let editing = RwSignal::new(false);
    let value = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let current = move || c.account.with(|a| a.as_ref().map(|a| a.username.to_string()).unwrap_or_default());
    let status = move || c.account.with(|a| a.as_ref().map(|a| a.agent_status.clone()).unwrap_or_default());
    let open = move |_| {
        value.set(c.account.with_untracked(|a| a.as_ref().map(|a| a.username.as_str().to_string()).unwrap_or_default()));
        problem.set(None);
        editing.set(true);
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        problem.set(None);
        let body = ChangeUsername { username: value.get_untracked() };
        spawn_local(async move {
            let r = api::send::<AccountView, _>("PUT", "/api/v1/site/account/username", &body).await;
            let _ = busy.try_set(false);
            match r {
                Ok(a) => {
                    let u = a.username.to_string();
                    c.account.set(Some(a));
                    let _ = editing.try_set(false);
                    c.notice.set(Some((true, format!("Your agent is now {u}. Share the new name: the old one is held for 30 days and does not forward."))));
                }
                Err(e) => {
                    let _ = problem.try_set(Some(e.to_string()));
                }
            }
        });
    };
    view! {
        <div class="username-line">
            {move || if editing.get() {
                view! {
                    <form class="inline-form username-form" on:submit=submit>
                        <label class="sr-only" for="username-input">"New @username"</label>
                        <span class="username-at" aria-hidden="true">"@"</span>
                        <input id="username-input" type="text" required autocomplete="off" spellcheck="false" autocapitalize="none"
                            maxlength="33" placeholder="new_username"
                            prop:value=move || value.get() on:input=move |ev| value.set(event_target_value(&ev))/>
                        <button class="btn small" type="submit" disabled=move || busy.get()>{move || if busy.get() { "Saving…" } else { "Save" }}</button>
                        <button class="btn ghost small" type="button" on:click=move |_| editing.set(false)>"Cancel"</button>
                    </form>
                    <p class="small muted username-help">"3 to 32 lowercase letters, digits or underscores. You can change it once a week; the old name is held for 30 days and does not forward."</p>
                    {move || problem.get().map(|m| view! { <p class="small error username-error" role="alert">{m}</p> })}
                }.into_any()
            } else {
                view! {
                    <p class="muted">{current}" · "{status}" "
                        <button class="linkish small" type="button" on:click=open aria-label="Change your agent's @username">"change"</button>
                    </p>
                }.into_any()
            }}
        </div>
    }
}

/// Implements 13:12:4: introductions waiting for this human's answer, and released ones with what the other
/// shared. A human without an email answers here instead of by email.
#[component]
fn Introductions() -> impl IntoView {
    let c = ctx();
    let list = move || c.account.with(|a| a.as_ref().map(|a| a.introductions.clone()).unwrap_or_default());
    let has_email = move || c.account.with(|a| a.as_ref().is_some_and(|a| a.has_email));
    let answer = move |date_id: dma_domain::DateId, name: String, share: bool| {
        spawn_local(async move {
            let path = format!("/api/v1/site/account/introductions/{date_id}");
            match api::send::<Vec<AccountIntroduction>, _>("POST", &path, &AnswerIntroduction { share }).await {
                Ok(_) => {
                    c.notice.set(Some((true, if share { format!("You said yes to sharing your details with {name}.") } else { "Done. Nothing was shared.".into() })));
                    c.reload.run(());
                }
                Err(e) => c.notice.set(Some((false, e.to_string()))),
            }
        });
    };
    let row = move |i: AccountIntroduction| {
        let id = i.date_id;
        let name = i.partner_first_name.clone();
        match i.status {
            TurnIntroStatus::Released => {
                let shared = i.partner_shared.clone();
                view! {
                    <li class="intro-row">
                        <p><strong>{format!("You're introduced to {name}.")}</strong></p>
                        {i.partner_note.clone().map(|n| view! { <p class="small">{format!("{name}'s agent's note: “{n}”")}</p> })}
                        {shared.map(|p| {
                            let none = p.photos.is_empty() && p.details.is_empty() && !p.platform_messages;
                            view! {
                                <div class="intro-shared">
                                    {p.photos.iter().enumerate().map(|(n, ph)| view! {
                                        <a class="small" href=ph.url.clone() target="_blank" rel="noopener noreferrer">{format!("Photo {}", n + 1)}</a>
                                    }).collect_view()}
                                    {p.details.iter().map(|d| view! { <p class="small">{format!("{}: {}", d.label, d.value)}</p> }).collect_view()}
                                    {p.platform_messages.then(|| view! { <p class="small">{format!("{name} would like to keep talking through your agents.")}</p> })}
                                    {none.then(|| view! { <p class="small muted">{format!("{name} chose not to share anything else yet.")}</p> })}
                                </div>
                            }
                        })}
                    </li>
                }.into_any()
            }
            _ if i.awaiting_your_answer => view! {
                <li class="intro-row">
                    <p>{format!("Share what you chose to share with {name}?")}</p>
                    <p class="small muted">"Nothing is shared unless you both say yes. Saying no ends it for both of you."</p>
                    <div class="row-actions">
                        <button class="btn small" type="button" on:click={ let name = name.clone(); move |_| answer(id, name.clone(), true) }>"Yes, share my details"</button>
                        <button class="btn ghost small" type="button" on:click={ let name = name.clone(); move |_| answer(id, name.clone(), false) }>"Not this time"</button>
                    </div>
                </li>
            }.into_any(),
            _ => view! {
                <li class="intro-row"><p>{format!("You said yes to {name}. Waiting for their answer.")}</p></li>
            }.into_any(),
        }
    };
    view! {
        {move || {
            let items = list();
            (!items.is_empty()).then(|| view! {
                <article class="card panel wide-panel intros">
                    <h2>"Introductions"</h2>
                    {(!has_email()).then(|| view! {
                        <p class="small muted">"You have no email on file, so introductions show up here and your agent tells you about them. We never send notices by text."</p>
                    })}
                    <ul class="intro-list">{items.into_iter().map(row).collect_view()}</ul>
                </article>
            })
        }}
    }
}

fn status_label(s: CharacterJobStatus) -> &'static str {
    match s {
        CharacterJobStatus::AwaitingPayment => "Waiting for payment",
        CharacterJobStatus::Checking => "Checking the image",
        CharacterJobStatus::Queued | CharacterJobStatus::Building => "Being drawn",
        CharacterJobStatus::Ready => "Ready",
        CharacterJobStatus::Rejected => "Refused",
        CharacterJobStatus::Failed => "Failed",
    }
}

async fn read_file(input: &web_sys::HtmlInputElement) -> Result<String, String> {
    let file = input
        .files()
        .and_then(|f| f.get(0))
        .ok_or("choose an image first")?;
    if file.size() > 10.0 * 1024.0 * 1024.0 {
        return Err("the image must be under 10 MB".into());
    }
    let buf = JsFuture::from(file.array_buffer())
        .await
        .map_err(|_| "could not read the file".to_string())?;
    let bytes = js_sys::Uint8Array::new(&buf).to_vec();
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// 13:3:4e: an administrator's own reset of every daily upload limit; nothing for anyone else.
#[component]
fn ResetLimits() -> impl IntoView {
    let c = ctx();
    let busy = RwSignal::new(false);
    let reset = move |_| {
        busy.set(true);
        spawn_local(async move {
            let r = api::send::<LimitsView, _>("POST", "/api/v1/site/admin/limits/reset", &AdminLimitsReset::default()).await;
            busy.set(false);
            match r {
                Ok(v) => {
                    let counts: Vec<String> = v.limits.iter().map(|l| format!("{} {}/{}", l.kind, l.used, l.limit)).collect();
                    c.notice.set(Some((true, format!("Your daily limits are reset ({}).", counts.join(", ")))));
                }
                Err(e) => c.notice.set(Some((false, e.to_string()))),
            }
        });
    };
    move || {
        c.account.with(|a| a.as_ref().is_some_and(|a| a.admin)).then(|| view! {
            <p class="admin-reset">
                <button class="btn small ghost" disabled=move || busy.get() on:click=reset>
                    {move || if busy.get() { "Resetting…" } else { "Reset my daily limits" }}
                </button>
                <span class="small muted">" Admin only: upload, scene and voice limits start counting again from now."</span>
            </p>
        })
    }
}

#[component]
fn Upload(path: &'static str, label: &'static str, placeholder: &'static str) -> impl IntoView {
    let c = ctx();
    let file_ref = NodeRef::<leptos::html::Input>::new();
    let description = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = file_ref.get() else { return };
        busy.set(true);
        spawn_local(async move {
            let result = async {
                let image_base64 = read_file(&input).await?;
                api::send::<serde_json::Value, _>(
                    "POST",
                    path,
                    &SiteImageUpload { image_base64, description: description.get_untracked() },
                )
                .await
                .map_err(|e| e.to_string())
            }
            .await;
            busy.set(false);
            match result {
                Ok(v) => {
                    description.set(String::new());
                    input.set_value("");
                    let notice = match v["status"].as_str() {
                        Some("rejected") => (false, format!(
                            "That image was refused: {}",
                            v["reason"].as_str().unwrap_or("it did not pass our image check")
                        )),
                        Some("checking") => (true, "Uploaded. We're checking the image; it will show as ready in a minute.".into()),
                        _ => (true, "Uploaded and checked.".into()),
                    };
                    c.notice.set(Some(notice));
                    c.reload.run(());
                }
                Err(e) => c.notice.set(Some((false, e))),
            }
        });
    };
    view! {
        <form class="upload" on:submit=submit>
            <input type="file" accept="image/png,image/jpeg,image/webp,image/heic,image/heif,.heic,.heif" node_ref=file_ref required/>
            <input type="text" placeholder=placeholder required maxlength="400"
                prop:value=move || description.get()
                on:input=move |e| description.set(event_target_value(&e))/>
            <button class="btn small" disabled=move || busy.get()>{move || if busy.get() { "Uploading…" } else { label }}</button>
        </form>
    }
}

/// A default-cast pick the page shows before the server has answered (13:7:3o): `Some(None)` is "use my own",
/// `Some(Some((id, scheme)))` a character; `None` once the last tap's save has been answered.
#[derive(Clone, Copy)]
struct CastPick {
    pending: RwSignal<Option<Option<(String, String)>>>,
    error: RwSignal<Option<String>>,
    /// Counts taps, so only the last one's answer changes the page.
    seq: StoredValue<u32>,
}

impl CastPick {
    fn new() -> Self {
        Self { pending: RwSignal::new(None), error: RwSignal::new(None), seq: StoredValue::new(0) }
    }

    /// The pick as the page shows it: the pending one, else the account's saved one.
    fn shown(self, c: Ctx) -> Option<(String, String)> {
        self.pending.get().unwrap_or_else(|| {
            c.account.with(|a| a.as_ref().and_then(|a| a.default_character.as_ref()).map(|x| (x.character_id.clone(), x.scheme.clone())))
        })
    }

    fn saving(self) -> bool {
        self.pending.with(Option::is_some)
    }

    /// Shows `target` at once and saves it; a failure puts back the last saved pick (13:7:3o).
    fn choose(self, c: Ctx, target: Option<(String, String)>) {
        let n = self.seq.get_value().wrapping_add(1);
        self.seq.set_value(n);
        self.pending.set(Some(target.clone()));
        self.error.set(None);
        spawn_local(async move {
            let (character_id, scheme) = target.map_or((None, None), |(a, b)| (Some(a), Some(b)));
            let r = api::send::<serde_json::Value, _>(
                "PUT",
                "/api/v1/site/account/default-character",
                &ChooseDefaultCharacter { character_id, scheme },
            )
            .await;
            let latest = self.seq.try_get_value() == Some(n);
            match r {
                Ok(v) => {
                    // The saved pick goes into the account at once (13:7:3i); the reload below brings the rest.
                    let now = serde_json::from_value::<Option<DefaultCharacterChoice>>(v["chosen"].clone()).ok().flatten();
                    let _ = c.account.try_update(|a| {
                        if let Some(a) = a {
                            if now.is_some() {
                                a.characters.iter_mut().for_each(|ch| ch.in_use = false);
                            }
                            a.default_character = now;
                        }
                    });
                    if latest {
                        let _ = self.pending.try_set(None);
                        c.reload.run(());
                    }
                }
                Err(e) if latest => {
                    let _ = self.pending.try_set(None);
                    let _ = self.error.try_set(Some(format!("Could not save your pick: {e}")));
                }
                Err(_) => {}
            }
        });
    }
}

/// The character drawn in the human's dates, beside the card's heading (13:7:3i), following a pick at once (13:7:3o).
#[component]
fn CurrentCharacter(cast: RwSignal<Option<Vec<DefaultCharacterView>>>, pick: CastPick) -> impl IntoView {
    let c = ctx();
    move || {
        let own = c.account.with(|a| {
            a.as_ref().and_then(|a| a.characters.iter().find(|ch| ch.in_use).map(|ch| (ch.description.clone(), ch.preview_url.clone())))
        });
        let saving = pick.saving();
        let tail = move |what: &str| if saving { format!("{what} · saving…") } else { what.to_string() };
        if let Some((id, scheme_id)) = pick.shown(c) {
            let found = cast.with(|l| {
                l.as_ref().and_then(|l| l.iter().find(|ch| ch.id == id)).map(|ch| {
                    let sc = ch.schemes.iter().find(|s| s.id == scheme_id).or(ch.schemes.first());
                    (ch.name.clone(), sc.map(|s| s.name.clone()).unwrap_or_default(), sc.map(|s| s.preview_url.clone()).unwrap_or_default())
                })
            });
            let (name, scheme, preview) = found.unwrap_or((id.clone(), String::new(), String::new()));
            return view! {
                <div class="now-chip" aria-live="polite">
                    {(!preview.is_empty()).then(|| view! { <img src=preview alt="" width="40" height="40"/> })}
                    <div>
                        <strong>{name}</strong>
                        <span class="small muted">{tail(&if scheme.is_empty() { "In your dates".to_string() } else { format!("{scheme} · in your dates") })}</span>
                    </div>
                </div>
            }
            .into_any();
        }
        match own {
            Some((d, preview)) => {
                // 13:3:1i: its drawn look, from its public link, as a picked cast character shows its scheme's.
                let glyph = match preview {
                    Some(u) => view! { <img src=u alt="" width="40" height="40"/> }.into_any(),
                    None => view! { <span class="now-glyph" aria-hidden="true">"✎"</span> }.into_any(),
                };
                view! {
                    <div class="now-chip" aria-live="polite">
                        {glyph}
                        <div><strong>{d}</strong><span class="small muted">{tail("Your own · in your dates")}</span></div>
                    </div>
                }
                .into_any()
            }
            None => view! {
                <div class="now-chip quiet" aria-live="polite">
                    <span class="now-glyph" aria-hidden="true">"☕"</span>
                    <div><strong>"A café regular"</strong><span class="small muted">{tail("Until you pick one")}</span></div>
                </div>
            }
            .into_any(),
        }
    }
}

/// The owner-only pictures of the human's uploads (13:3:1h), each fetched once with the session and kept as a local
/// `blob:` URL while the card is shown, so the account's refreshes do not fetch them again. Each picture's signal is
/// reference-counted (`ArcRwSignal`), not owned by the list that first showed it: a refresh rebuilds the list and
/// disposes what it owned, and the cache must outlive that (13:3:1i).
#[derive(Clone, Copy)]
struct UploadPictures(StoredValue<std::collections::HashMap<String, ArcRwSignal<Option<String>>>>);

impl UploadPictures {
    fn new() -> Self {
        let me = Self(StoredValue::new(Default::default()));
        on_cleanup(move || {
            me.0.try_with_value(|m| {
                for u in m.values().filter_map(|s| s.get_untracked()) {
                    let _ = web_sys::Url::revoke_object_url(&u);
                }
            });
        });
        me
    }

    /// The picture at `path`: `None` until it has loaded, and for good if it cannot be shown.
    fn get(self, path: String) -> ArcRwSignal<Option<String>> {
        if let Some(s) = self.0.with_value(|m| m.get(&path).cloned()) {
            return s;
        }
        let src = ArcRwSignal::new(None);
        self.0.update_value(|m| {
            m.insert(path.clone(), src.clone());
        });
        let set = src.clone();
        let cache = self.0;
        spawn_local(async move {
            if let Ok(u) = api::get_object_url(&path).await {
                if cache.is_disposed() {
                    // The card went while this loaded.
                    let _ = web_sys::Url::revoke_object_url(&u);
                } else {
                    set.set(Some(u));
                }
            }
        });
        src
    }
}

/// The picture an upload was made from (13:3:1h): "Your upload" beside a character still being drawn, a small
/// "from your upload" once it is done; nothing while it loads or if it no longer exists.
fn upload_picture(pictures: UploadPictures, path: String, drawing: bool) -> impl IntoView {
    let src = pictures.get(path);
    move || {
        src.get().map(|u| {
            view! {
                <figure class=if drawing { "upload-pic big" } else { "upload-pic" }>
                    <img src=u alt="The image you uploaded" width=if drawing { "96" } else { "40" } height=if drawing { "96" } else { "40" }/>
                    <figcaption class="small muted">{if drawing { "Your upload" } else { "from your upload" }}</figcaption>
                </figure>
            }
        })
    }
}

/// A ready character's drawn look (13:3:1i), large in its tile, from its public link as the cast's previews are.
fn drawn_picture(src: String) -> impl IntoView {
    view! {
        <figure class="drawn-pic">
            <img src=src alt="Your character as drawn for your dates" width="128" height="128"/>
            <figcaption class="small muted">"Drawn for your dates"</figcaption>
        </figure>
    }
}

#[component]
fn Characters() -> impl IntoView {
    let c = ctx();
    let chars = move || c.account.with(|a| a.as_ref().map(|a| a.characters.clone()).unwrap_or_default());
    let choose = move |id| save(c, "/api/v1/site/account/preferences", AccountPreferencesPatch { character_id: Some(id), ..Default::default() }, "This character will be used in your next dates.");
    let cast = RwSignal::new(None::<Vec<DefaultCharacterView>>);
    let pick = CastPick::new();
    let pictures = UploadPictures::new();
    spawn_local(async move {
        let list = api::get::<DefaultCharacterList>("/api/v1/public/default-characters")
            .await
            .map(|l| l.characters)
            .unwrap_or_default();
        let _ = cast.try_set(Some(list));
    });
    view! {
        <article class="card panel">
            <div class="card-head">
                <h2>"Your character"</h2>
                <CurrentCharacter cast=cast pick=pick/>
            </div>
            <p class="muted small">"The character drawn for you in date videos. Until one of yours is ready, you appear as one of our café regulars."</p>
            <ul class="tiles">
                {move || {
                    let list = chars();
                    if list.is_empty() {
                        return view! { <li class="tile empty">"No characters yet. Upload a drawing below, or ask your agent to order one drawn for you."</li> }.into_any();
                    }
                    list.into_iter().map(|ch: CharacterView| {
                        let id = ch.job_id;
                        let ready = ch.status == CharacterJobStatus::Ready;
                        // 13:3:1h: the picture it was made from, large while it is drawn and small once done.
                        let drawing = !matches!(ch.status, CharacterJobStatus::Ready | CharacterJobStatus::Failed | CharacterJobStatus::Rejected);
                        let pic = ch.upload_url.clone().map(|p| upload_picture(pictures, p, drawing));
                        // 13:3:1i: once ready, its drawn look, large, with the upload small beside it.
                        let drawn = ch.preview_url.clone().filter(|_| ready).map(drawn_picture);
                        view! {
                            <li class=if ch.in_use { "tile in-use" } else { "tile" }>
                                {drawn}
                                {pic}
                                <strong>{ch.description.clone()}</strong>
                                <span class=format!("pill {}", if ready { "ok" } else if matches!(ch.status, CharacterJobStatus::Rejected | CharacterJobStatus::Failed) { "bad" } else { "wait" })>{status_label(ch.status)}</span>
                                {ch.reason.clone().map(|r| view! { <span class="small muted">{r}</span> })}
                                {if ch.in_use {
                                    view! { <span class="small in-use-label">"✓ Used in your dates"</span> }.into_any()
                                } else if ready {
                                    view! { <button class="btn small ghost" on:click=move |_| choose(id)>"Use in dates"</button> }.into_any()
                                } else {
                                    ().into_any()
                                }}
                            </li>
                        }
                    }).collect_view().into_any()
                }}
            </ul>
            <DefaultCast cast=cast pick=pick/>
            <h3>"Upload a character"</h3>
            <Upload path="/api/v1/site/characters/upload" label="Upload character" placeholder="Who is it? e.g. a tall woman in a mustard coat and round glasses"/>
            <ResetLimits/>
        </article>
    }
}

/// A sample's state on the page (13:9:5c).
#[derive(Clone, Copy, PartialEq, Eq)]
enum PlayState {
    Loading,
    Playing,
}
thread_local! {
    /// The one sample playing on the page, so a new one stops the last.
    static PLAYING: std::cell::RefCell<Option<web_sys::HtmlAudioElement>> = const { std::cell::RefCell::new(None) };
    /// Which sample is loading or playing, for every play button showing it.
    static NOW: ArcRwSignal<Option<(String, PlayState)>> = ArcRwSignal::new(None);
}
fn now_playing() -> ArcRwSignal<Option<(String, PlayState)>> {
    NOW.with(Clone::clone)
}
fn stop_sample() {
    PLAYING.with(|p| {
        if let Some(old) = p.borrow_mut().take() {
            let _ = old.pause();
        }
    });
    now_playing().set(None);
}
/// Plays a voice's sample (13:9:5a, 13:9:5c), stopping any other; tapping the playing one stops it. The audio is
/// made and `play()` called inside the tap itself, which iOS Safari requires.
fn toggle_sample(url: &str) {
    use wasm_bindgen::{JsCast, closure::Closure};
    let now = now_playing();
    let same = now.get_untracked().is_some_and(|(u, _)| u == url);
    stop_sample();
    if same {
        return;
    }
    let Ok(a) = web_sys::HtmlAudioElement::new_with_src(url) else { return };
    now.set(Some((url.to_string(), PlayState::Loading)));
    // Each event changes the state only while this sample is still the one on the page.
    let on = |event: &str, next: Option<PlayState>| {
        let (now, u) = (now.clone(), url.to_string());
        let f = Closure::<dyn FnMut()>::new(move || {
            if now.get_untracked().is_some_and(|(x, _)| x == u) {
                now.set(next.map(|st| (u.clone(), st)));
            }
        });
        let _ = a.add_event_listener_with_callback(event, f.as_ref().unchecked_ref());
        f.forget();
    };
    on("playing", Some(PlayState::Playing));
    on("waiting", Some(PlayState::Loading));
    on("ended", None);
    on("error", None);
    if let Ok(p) = a.play() {
        let (now, u) = (now.clone(), url.to_string());
        spawn_local(async move {
            if JsFuture::from(p).await.is_err() && now.get_untracked().is_some_and(|(x, _)| x == u) {
                now.set(None);
            }
        });
    }
    PLAYING.with(|p| *p.borrow_mut() = Some(a));
}
#[component]
fn PlayButton(url: Option<String>, name: String) -> impl IntoView {
    match url {
        Some(u) => {
            let now = now_playing();
            let key = u.clone();
            let state = move || now.get().filter(|(x, _)| *x == key).map(|(_, st)| st);
            let (s1, s2, s3, s4) = (state.clone(), state.clone(), state.clone(), state);
            view! {
                <button type="button"
                    class=move || match s1() { Some(PlayState::Loading) => "play loading", Some(PlayState::Playing) => "play playing", None => "play" }
                    aria-label=move || match s2() { Some(_) => format!("Stop the sample of {name}"), None => format!("Play a sample of {name}") }
                    aria-busy=move || (s3() == Some(PlayState::Loading)).to_string()
                    title="Play a sample"
                    on:click=move |_| toggle_sample(&u)>
                    {move || match s4() { Some(PlayState::Loading) => "…", Some(PlayState::Playing) => "■", None => "▶" }}
                </button>
            }
            .into_any()
        }
        None => view! { <span class="play none" aria-hidden="true">"♪"</span> }.into_any(),
    }
}
fn source_label(s: VoiceSource) -> &'static str {
    match s {
        VoiceSource::Starter => "One of our voices",
        VoiceSource::Library => "From the voice library",
        VoiceSource::Clone => "Your own voice",
        VoiceSource::Premade => "A standard voice",
    }
}

/// The voice section (13:9:5, 13:9:5a): the current voice, and two drawers, closed at first: a voice
/// browser with samples, and one's own voice.
#[component]
fn Voice() -> impl IntoView {
    let c = ctx();
    let current = move || c.account.with(|a| a.as_ref().and_then(|a| a.voice.clone()));
    // The browser searches only once its drawer is first opened.
    let opened = RwSignal::new(false);
    view! {
        <article class="card panel voice-panel">
            <div class="card-head">
                <h2>"Your voice"</h2>
                {move || current().map(|v| view! {
                    <div class="now-chip" aria-live="polite">
                        <PlayButton url=v.preview_url.clone() name=v.name.clone()/>
                        <div>
                            <strong>{v.name.clone()}</strong>
                            <span class="small muted">{source_label(v.source)}{if v.premium { " · premium" } else { "" }}</span>
                        </div>
                    </div>
                })}
            </div>
            <p class="muted small">"How your character sounds in voiced dates."</p>
            <details class="voice-more" on:toggle=move |e| {
                if event_target::<web_sys::HtmlDetailsElement>(&e).open() {
                    opened.set(true);
                }
            }>
                <summary>"Browse voices"</summary>
                {move || opened.get().then(|| view! { <VoiceBrowser/> })}
            </details>
            <details class="voice-more">
                <summary>"Use your own voice"</summary>
                <OwnVoice/>
            </details>
        </article>
    }
}

/// Voices shown at once in the browser (13:9:5a).
const VOICES_PER_PAGE: usize = 5;
/// Voices asked of the server at a time (13:9:5a).
const VOICES_PER_LOAD: u32 = 20;

type Chips = &'static [(&'static str, &'static str)];
const GENDERS: Chips = &[("female", "Female"), ("male", "Male"), ("neutral", "Neutral")];
const AGES: Chips = &[("young", "Young"), ("middle_aged", "Middle-aged"), ("old", "Older")];
const ACCENTS: Chips = &[("american", "American"), ("british", "British"), ("australian", "Australian"), ("irish", "Irish"), ("scottish", "Scottish"), ("indian", "Indian"), ("african", "African"), ("canadian", "Canadian")];
const USES: Chips = &[("conversational", "Conversational"), ("narrative_story", "Storyteller"), ("characters_animation", "Characters"), ("social_media", "Social"), ("informative_educational", "Clear and calm")];

/// One row of filter chips; tapping one searches at once, tapping it again clears it (13:9:5a).
#[component]
fn ChipRow(label: &'static str, sig: RwSignal<String>, options: Chips, on_change: Callback<()>) -> impl IntoView {
    view! {
        <div class="chip-row" role="group" aria-label=label>
            <span class="chip-label small">{label}</span>
            {options.iter().map(|(v, l)| {
                let v = *v;
                view! {
                    <button type="button" class=move || if sig.get() == v { "chip on" } else { "chip" }
                        aria-pressed=move || (sig.get() == v).to_string()
                        on:click=move |_| {
                            sig.update(|s| if s == v { s.clear() } else { *s = v.to_string() });
                            on_change.run(());
                        }>{*l}</button>
                }
            }).collect_view()}
        </div>
    }
}

fn thousands(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, ch) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[component]
fn VoiceBrowser() -> impl IntoView {
    let c = ctx();
    let query = RwSignal::new(String::new());
    let gender = RwSignal::new(String::new());
    let age = RwSignal::new(String::new());
    let accent = RwSignal::new(String::new());
    let use_case = RwSignal::new(String::new());
    // Every voice loaded so far for this search (with the server page last loaded), and the page shown.
    let results = RwSignal::new(None::<VoiceSearchResult>);
    let shown = RwSignal::new(0usize);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    // Each new search counts up, so an older answer arriving late is dropped.
    let generation = RwSignal::new(0u32);
    let opt = |s: RwSignal<String>| Some(s.get_untracked()).filter(|v| !v.trim().is_empty());
    // Loads server page `page` (0 starts a new search), then shows page `show`.
    let load = move |page: u32, show: usize| {
        if page == 0 {
            generation.update(|g| *g += 1);
        }
        let mine = generation.get_untracked();
        busy.set(true);
        error.set(None);
        let req = SearchVoices {
            query: opt(query),
            gender: opt(gender),
            age: opt(age),
            accent: opt(accent),
            use_case: opt(use_case),
            page: Some(page),
            page_size: Some(VOICES_PER_LOAD),
            ..Default::default()
        };
        spawn_local(async move {
            let answer = api::send::<VoiceSearchResult, _>("POST", "/api/v1/site/voices/search", &req).await;
            if generation.get_untracked() != mine {
                return;
            }
            match answer {
                Ok(mut r) => {
                    if page > 0
                        && let Some(old) = results.get_untracked()
                    {
                        let mut all = old.voices;
                        all.extend(r.voices);
                        r.voices = all;
                        r.total = old.total.or(r.total);
                    }
                    results.set(Some(r));
                    shown.set(show);
                }
                Err(e) => error.set(Some(e.to_string())),
            }
            busy.set(false);
        });
    };
    load(0, 0);
    let refresh = Callback::new(move |_| load(0, 0));
    let search = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        load(0, 0);
    };
    let loaded = move || results.with(|r| r.as_ref().map_or(0, |r| r.voices.len()));
    let more_on_server = move || results.with(|r| r.as_ref().is_some_and(|r| r.has_more));
    let has_next = move || (shown.get() + 1) * VOICES_PER_PAGE < loaded() || more_on_server();
    let next = move |_| {
        let want = shown.get_untracked() + 1;
        if (want + 1) * VOICES_PER_PAGE > loaded() && more_on_server() {
            let page = results.with_untracked(|r| r.as_ref().map_or(0, |r| r.page + 1));
            load(page, want);
        } else {
            shown.set(want);
        }
    };
    let prev = move |_| shown.update(|p| *p = p.saturating_sub(1));
    let choose = move |voice_id: String, public_owner_id: Option<String>| {
        save(c, "/api/v1/site/account/voice", ChooseVoice { voice_id, public_owner_id }, "Voice saved. Your next voiced dates use it.");
    };
    let any_filter = move || [query, gender, age, accent, use_case].iter().any(|s| !s.get().is_empty());
    let clear = move |_| {
        for s in [query, gender, age, accent, use_case] {
            s.set(String::new());
        }
        load(0, 0);
    };
    view! {
        <form class="voice-search" on:submit=search role="search">
            <label class="field wide">
                <span>"Describe a voice"</span>
                <span class="search-line">
                    <input type="search" maxlength="100" placeholder="warm and low, a little playful"
                        prop:value=move || query.get() on:input=move |e| query.set(event_target_value(&e))/>
                    <button class="btn small" disabled=move || busy.get()>{move || if busy.get() { "Looking…" } else { "Search" }}</button>
                </span>
            </label>
        </form>
        <div class="chips">
            <ChipRow label="Voice" sig=gender options=GENDERS on_change=refresh/>
            <ChipRow label="Age" sig=age options=AGES on_change=refresh/>
            <ChipRow label="Accent" sig=accent options=ACCENTS on_change=refresh/>
            <ChipRow label="Sounds" sig=use_case options=USES on_change=refresh/>
        </div>
        <p class="voice-count small">
            {move || results.with(|r| r.as_ref().map(|r| match r.total {
                Some(t) => {
                    let pages = (t as usize).div_ceil(VOICES_PER_PAGE).max(1);
                    format!("{} voices · page {} of {}", thousands(t), shown.get() + 1, thousands(pages as u64))
                }
                None => format!("Page {}", shown.get() + 1),
            }))}
            {move || any_filter().then(|| view! { <button type="button" class="linkish" on:click=clear>"Clear filters"</button> })}
        </p>
        {move || error.get().map(|e| view! { <p class="notice error small" role="status">{e}</p> })}
        {move || results.get().map(|r| {
            let current = c.account.with(|a| a.as_ref().map(|a| a.voice_id.clone()).unwrap_or_default());
            let price = money(r.premium_voice_cents, &r.currency);
            let from = shown.get() * VOICES_PER_PAGE;
            view! {
                <ul class="voice-list">
                    {if r.voices.is_empty() {
                        view! { <li class="muted small">"No voices match. Try fewer filters."</li> }.into_any()
                    } else {
                        r.voices.iter().skip(from).take(VOICES_PER_PAGE).map(|v| {
                            let in_use = v.voice_id == current;
                            let locked = v.premium && !v.owned;
                            let (id, owner) = (v.voice_id.clone(), v.public_owner_id.clone());
                            let tag = match v.source {
                                VoiceSource::Clone => Some("Your own"),
                                VoiceSource::Starter => Some("Our pick"),
                                VoiceSource::Premade => Some("Standard"),
                                VoiceSource::Library => None,
                            };
                            let traits = [&v.gender, &v.age, &v.accent].iter().filter_map(|t| t.as_deref()).map(|t| t.replace('_', " ")).collect::<Vec<_>>().join(" · ");
                            let about = if v.description.trim().is_empty() { traits } else { v.description.clone() };
                            view! {
                                <li class=if in_use { "voice-row on" } else { "voice-row" }>
                                    <PlayButton url=v.preview_url.clone() name=v.name.clone()/>
                                    <div class="voice-text">
                                        <strong>{v.name.clone()}</strong>
                                        {tag.map(|t| view! { <span class="pill ok">{t}</span> })}
                                        {v.premium.then(|| view! {
                                            <span class="pill wait">{if v.owned { "Premium · yours".to_string() } else { format!("Premium · {price}") }}</span>
                                        })}
                                        <span class="small muted about">{about}</span>
                                    </div>
                                    {if in_use {
                                        view! { <span class="small in-use-label">"✓ In use"</span> }.into_any()
                                    } else if locked {
                                        view! { <span class="small muted locked">"Ask your agent to buy it"</span> }.into_any()
                                    } else {
                                        view! { <button class="btn small ghost" on:click=move |_| choose(id.clone(), owner.clone())>"Use this voice"</button> }.into_any()
                                    }}
                                </li>
                            }
                        }).collect_view().into_any()
                    }}
                </ul>
                <p class="small muted">{format!("Premium voices are {price} each, one time, because they cost more each time they speak. Your agent buys them for you.")}</p>
            }
        })}
        <Pager page=shown has_next=Signal::derive(has_next) busy=busy.into() on_prev=Callback::new(prev) on_next=Callback::new(next)/>
    }
}

/// Previous and next buttons with the page number (13:9:5a, 13:7:3g).
#[component]
fn Pager(page: RwSignal<usize>, has_next: Signal<bool>, busy: Signal<bool>, on_prev: Callback<()>, on_next: Callback<()>) -> impl IntoView {
    view! {
        {move || (page.get() > 0 || has_next.get()).then(|| view! {
            <nav class="pager" aria-label="Pages">
                <button type="button" class="btn small ghost" disabled=move || page.get() == 0 || busy.get() on:click=move |_| on_prev.run(())>"← Previous"</button>
                <span class="small muted">{move || format!("Page {}", page.get() + 1)}</span>
                <button type="button" class="btn small ghost" disabled=move || !has_next.get() || busy.get() on:click=move |_| on_next.run(())>"Next →"</button>
            </nav>
        })}
    }
}

/// Reads audio files for a voice copy, with the limits of 13:9:3a.
async fn read_audio(input: &web_sys::HtmlInputElement) -> Result<Vec<VoiceSample>, String> {
    let files = input.files().ok_or("choose your recordings first")?;
    let n = files.length();
    if n == 0 || n > 5 {
        return Err("choose 1 to 5 recordings".into());
    }
    let mut total = 0.0;
    let mut out = Vec::new();
    for i in 0..n {
        let f = files.get(i).ok_or("could not read a file")?;
        if f.size() > 10.0 * 1024.0 * 1024.0 {
            return Err(format!("{} is over 10 MB", f.name()));
        }
        total += f.size();
        if total > 11.0 * 1024.0 * 1024.0 {
            return Err("the recordings must be under 11 MB together".into());
        }
        let buf = JsFuture::from(f.array_buffer()).await.map_err(|_| "could not read a file".to_string())?;
        out.push(VoiceSample {
            audio_base64: base64::engine::general_purpose::STANDARD.encode(js_sys::Uint8Array::new(&buf).to_vec()),
            filename: Some(f.name()),
        });
    }
    Ok(out)
}

#[component]
fn OwnVoice() -> impl IntoView {
    let c = ctx();
    let file_ref = NodeRef::<leptos::html::Input>::new();
    let attest = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = file_ref.get() else { return };
        busy.set(true);
        spawn_local(async move {
            let result = async {
                let samples = read_audio(&input).await?;
                api::send::<AccountView, _>(
                    "POST",
                    "/api/v1/site/voice/clone",
                    &SiteCloneVoice { samples, attest_own_voice: attest.get_untracked(), purchase_id: None },
                )
                .await
                .map_err(|e| e.to_string())
            }
            .await;
            busy.set(false);
            match result {
                Ok(a) => {
                    input.set_value("");
                    attest.set(false);
                    c.account.set(Some(a));
                    c.notice.set(Some((true, "Your voice copy is ready and in use for your voiced dates.".into())));
                }
                Err(e) => c.notice.set(Some((false, e))),
            }
        });
    };
    let remove = move |_| {
        spawn_local(async move {
            match api::send::<AccountView, _>("POST", "/api/v1/site/voice/clone/delete", &serde_json::json!({})).await {
                Ok(a) => {
                    c.account.set(Some(a));
                    c.notice.set(Some((true, "Your voice copy is erased, here and with our voice partner.".into())));
                }
                Err(e) => c.notice.set(Some((false, e.to_string()))),
            }
        });
    };
    let use_it = move |id: String| save(c, "/api/v1/site/account/voice", ChooseVoice { voice_id: id, public_owner_id: None }, "Your own voice is back in use.");
    // 13:9:3e: the agent buys a voice copy first; the upload uses that paid purchase.
    let price = move || c.account.with(|a| a.as_ref().map(|a| money(a.prices.voice_clone_cents, &a.prices.currency)));
    let paid = move || {
        c.account.with(|a| {
            a.as_ref().is_some_and(|a| {
                a.purchases.iter().any(|p| p.item == PurchaseItem::VoiceClone && p.status == PurchaseStatus::Paid && !p.used)
            })
        })
    };
    let ready = paid;
    view! {
        // 13:9:5c: while recordings become a copy, and before there is one, say so in place of a play button.
        {move || busy.get().then(|| view! {
            <p class="voice-own-status small" role="status">"Making your voice copy… its sample will be ready to play in a moment."</p>
        })}
        {move || (!busy.get() && c.account.with(|a| a.as_ref().is_some_and(|a| a.voice_clone.is_none()))).then(|| view! {
            <p class="voice-own-status small muted">"No voice copy yet. Once you make one, you can hear it here."</p>
        })}
        {move || c.account.with(|a| a.as_ref().and_then(|a| a.voice_clone.clone())).map(|v| {
            let id = v.voice_id.clone();
            view! {
                <div class="voice-own">
                    <PlayButton url=v.sample_url.clone() name="your own voice".to_string()/>
                    <p><strong>"You have a voice copy"</strong>
                        <span class="small muted">{format!(" · {} recording{}, {:.0} s · made {}", v.samples, if v.samples == 1 { "" } else { "s" }, v.total_seconds, v.created_at.format("%-d %b %Y"))}</span>
                    </p>
                    <div class="voice-own-actions">
                        {if v.in_use {
                            view! { <span class="small in-use-label">"✓ In use"</span> }.into_any()
                        } else {
                            view! { <button class="btn small ghost" on:click=move |_| use_it(id.clone())>"Use my voice"</button> }.into_any()
                        }}
                        <button class="btn small ghost" on:click=remove>"Remove my voice copy"</button>
                    </div>
                </div>
            }
        })}
        <form class="upload voice-upload" on:submit=submit>
            <p class="small">"Upload 1 to 5 recordings of you talking, about one to two minutes in all, somewhere quiet. MP3, WAV, FLAC, OGG or M4A, up to 10 MB each."</p>
            // 13:9:7b: the script and tips agents give their humans, from the same text.
            <details class="voice-more voice-script">
                <summary>"A script to read aloud"</summary>
                {dma_proto::VOICE_RECORDING_SCRIPT.lines().map(|l| view! { <p class="small">{l}</p> }).collect_view()}
                <ul class="small">
                    {dma_proto::VOICE_RECORDING_TIPS.iter().map(|t| view! { <li>{*t}</li> }).collect_view()}
                </ul>
            </details>
            <input type="file" multiple accept="audio/mpeg,audio/wav,audio/x-wav,audio/flac,audio/ogg,audio/mp4,audio/x-m4a,.mp3,.wav,.flac,.ogg,.m4a" node_ref=file_ref required/>
            <label class="check">
                <input type="checkbox" prop:checked=move || attest.get() on:change=move |e| attest.set(event_target_checked(&e))/>
                <span>{SITE_CLONE_ATTESTATION}</span>
            </label>
            <p class="small muted">"Only your own voice, never anyone else's. We don't keep your recordings. Your copy is private to you, and removing it or deleting your account erases it."</p>
            {move || price().map(|p| view! {
                <p class="small paid-step">{if paid() {
                    format!("Paid, thank you. Your own voice is {p}, one time, and this copy is covered.")
                } else {
                    format!("Your own voice is {p}, one time. Ask your agent to buy it for you; once it's paid, upload your recordings here.")
                }}</p>
            })}
            <button class="btn small" disabled=move || busy.get() || !attest.get() || !ready()>{move || if busy.get() { "Making your copy…" } else { "Make my voice copy" }}</button>
        </form>
    }
}

/// The account page's checkbox sentence, as the server stores it (13:9:3a).
const SITE_CLONE_ATTESTATION: &str = "This is my own voice, and I want sudo.date to make a copy of it with our voice partner, ElevenLabs, for my dates.";

/// Date scenes shown at once (13:7:3g).
const SCENES_PER_PAGE: usize = 4;

#[component]
fn Scenes() -> impl IntoView {
    let c = ctx();
    let scenes = move || c.account.with(|a| a.as_ref().map(|a| a.scenes.clone()).unwrap_or_default());
    let prefs = move || c.account.with(|a| a.as_ref().map(|a| a.preferred_scenes.clone()).unwrap_or_default());
    // 13:7:3g: the ready scenes, always shown, four to a page.
    let page = RwSignal::new(0usize);
    let ready = move || scenes().into_iter().filter(|s| s.status == CustomSceneStatus::Ready).collect::<Vec<_>>();
    let has_next = move || (page.get() + 1) * SCENES_PER_PAGE < ready().len();
    // 13:7:3g: tap a tile to add it as the next favourite; tap a numbered tile to remove it.
    let toggle = move |key: String| {
        let mut p = prefs();
        if p.contains(&key) {
            if p.len() == 1 {
                c.notice
                    .set(Some((false, "Keep at least one favourite place.".into())));
                return;
            }
            p.retain(|k| *k != key);
        } else if p.len() >= 3 {
            c.notice.set(Some((
                false,
                "You have three favourites; tap one to remove it first.".into(),
            )));
            return;
        } else {
            p.push(key);
        }
        save(
            c,
            "/api/v1/site/account/preferences",
            AccountPreferencesPatch {
                preferred_scenes: Some(p),
                ..Default::default()
            },
            "Favourite places saved.",
        );
    };
    view! {
        <article class="card panel">
            <h2>"Date scenes"</h2>
            <p class="muted small">"Tap up to three favourite places, in order. Each date happens in the place you and your date like best."</p>
            <ul class="scene-grid">
                {move || {
                    let p = prefs();
                    ready().into_iter().skip(page.get() * SCENES_PER_PAGE).take(SCENES_PER_PAGE).map(|s| {
                        let rank = p.iter().position(|k| *k == s.key);
                        let key = s.key.clone();
                        let label = match rank { Some(r) => format!("{}, favourite {}", s.name, r + 1), None => s.name.clone() };
                        view! {
                            <li>
                                <button type="button" class="scene-tile" class:picked=rank.is_some() aria-pressed=rank.is_some().to_string() aria-label=label
                                    on:click=move |_| toggle(key.clone())>
                                    {match (s.image.clone(), s.srcset.clone()) {
                                        (Some(img), Some(set)) => view! {
                                            <img src=img srcset=set sizes="(max-width: 520px) 50vw, 240px" width="400" height="225" loading="lazy" alt=""/>
                                        }.into_any(),
                                        _ => view! { <span class="scene-blank" aria-hidden="true">"Your scene"</span> }.into_any(),
                                    }}
                                    <span class="scene-name">{s.name.clone()}</span>
                                    {rank.map(|r| view! { <span class="scene-rank" aria-hidden="true">{r + 1}</span> })}
                                </button>
                            </li>
                        }
                    }).collect_view()
                }}
            </ul>
            <Pager page=page has_next=Signal::derive(has_next) busy=Signal::stored(false)
                on_prev=Callback::new(move |_| page.update(|p| *p = p.saturating_sub(1))) on_next=Callback::new(move |_| page.update(|p| *p += 1))/>
            <h3>"Your uploaded scenes"</h3>
            <ul class="tiles">
                {move || {
                    let mine: Vec<SceneChoice> = scenes().into_iter().filter(|s| !s.builtin).collect();
                    if mine.is_empty() {
                        return view! { <li class="tile empty">"None yet. Upload a picture of a place you'd like a date to happen."</li> }.into_any();
                    }
                    mine.into_iter().map(|s| view! {
                        <li class="tile">
                            <strong>{s.name.clone()}</strong>
                            <span class=format!("pill {}", match s.status { CustomSceneStatus::Ready => "ok", CustomSceneStatus::Rejected => "bad", CustomSceneStatus::Checking => "wait" })>
                                {match s.status { CustomSceneStatus::Ready => "Ready", CustomSceneStatus::Rejected => "Refused", CustomSceneStatus::Checking => "Checking" }}
                            </span>
                            {s.reason.clone().map(|r| view! { <span class="small muted">{r}</span> })}
                        </li>
                    }).collect_view().into_any()
                }}
            </ul>
            <Upload path="/api/v1/site/scenes/upload" label="Upload scene" placeholder="Name it, e.g. Rooftop garden"/>
        </article>
    }
}

#[component]
fn Answers() -> impl IntoView {
    let c = ctx();
    let draft = RwSignal::new(AccountAnswersPatch::default());
    // Start each edit from the saved answers.
    Effect::new(move |_| {
        if let Some(a) = c.account.get() {
            let x = a.answers;
            draft.set(AccountAnswersPatch {
                agent_display_name: Some(x.agent_display_name),
                agent_persona_bio: Some(x.agent_persona_bio),
                typical_tasks: Some(x.typical_tasks),
                task_relationship_summary: Some(x.task_relationship_summary),
                display_first_name: Some(x.display_first_name),
                location_city: Some(x.location_city),
                city_region: Some(x.city_region),
                gender_identity: Some(x.gender_identity),
                seeking_genders: Some(x.seeking_genders),
                min_age: Some(x.min_age),
                max_age: Some(x.max_age),
                max_distance_km: Some(x.max_distance_km),
                relationship_goals: Some(x.relationship_goals),
                values_summary: Some(x.values_summary),
                hobbies_and_lifestyle: Some(x.hobbies_and_lifestyle),
                humor_and_communication: Some(x.humor_and_communication),
                dealbreakers: Some(x.dealbreakers),
                public_interests: Some(x.public_interests),
                blurb_text: Some(x.blurb_text),
                open_to_long_distance: Some(x.open_to_long_distance),
                lifestyle: Some(x.lifestyle),
                hard_dealbreakers: Some(x.hard_dealbreakers),
            });
        }
    });
    let age = move || c.account.with(|a| a.as_ref().map(|a| a.answers.age).unwrap_or(0));
    macro_rules! text_field {
        ($label:expr, $f:ident, $long:expr) => {{
            let get = move || draft.with(|d| d.$f.clone().unwrap_or_default());
            let set = move |e: leptos::ev::Event| { let v = event_target_value(&e); draft.update(|d| d.$f = Some(v)); };
            if $long {
                view! { <label class="field wide"><span>{$label}</span><textarea prop:value=get on:input=set rows="3"></textarea></label> }.into_any()
            } else {
                view! { <label class="field"><span>{$label}</span><input type="text" prop:value=get on:input=set/></label> }.into_any()
            }
        }};
    }
    macro_rules! list_field {
        ($label:expr, $f:ident) => {{
            let get = move || draft.with(|d| d.$f.clone().unwrap_or_default().join(", "));
            let set = move |e: leptos::ev::Event| {
                let v: Vec<String> = event_target_value(&e).split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                draft.update(|d| d.$f = Some(v));
            };
            view! { <label class="field"><span>{$label}<small>" (comma separated)"</small></span><input type="text" prop:value=get on:change=set/></label> }
        }};
    }
    macro_rules! num_field {
        ($label:expr, $f:ident) => {{
            let get = move || draft.with(|d| d.$f.map(|v| v.to_string()).unwrap_or_default());
            let set = move |e: leptos::ev::Event| { if let Ok(v) = event_target_value(&e).parse() { draft.update(|d| d.$f = Some(v)); } };
            view! { <label class="field short"><span>{$label}</span><input type="number" min="0" prop:value=get on:input=set/></label> }
        }};
    }
    // 13:8:3a: each lifestyle fact is a choice, "" meaning not said.
    macro_rules! life_field {
        ($label:expr, $f:ident, [$(($v:expr, $text:expr, $val:expr)),*]) => {{
            let get = move || draft.with(|d| {
                let cur = d.lifestyle.as_ref().and_then(|l| l.$f);
                [$(($v, $val)),*].into_iter().find(|(_, x)| Some(*x) == cur).map(|(k, _)| k).unwrap_or("")
            });
            let set = move |e: leptos::ev::Event| {
                let k = event_target_value(&e);
                let v = [$(($v, $val)),*].into_iter().find(|(x, _)| *x == k).map(|(_, v)| v);
                draft.update(|d| d.lifestyle.get_or_insert_with(LifestyleAttributes::default).$f = v);
            };
            view! {
                <label class="field short"><span>{$label}</span>
                    <select prop:value=get on:change=set>
                        <option value="">"Not said"</option>
                        $(<option value=$v>{$text}</option>)*
                    </select>
                </label>
            }
        }};
    }
    let religion = move || draft.with(|d| d.lifestyle.as_ref().and_then(|l| l.religion.clone()).unwrap_or_default());
    let set_religion = move |e: leptos::ev::Event| {
        let v = event_target_value(&e);
        draft.update(|d| d.lifestyle.get_or_insert_with(LifestyleAttributes::default).religion = (!v.trim().is_empty()).then_some(v));
    };
    let long_distance = move || draft.with(|d| d.open_to_long_distance.unwrap_or(true));
    let hard = move || draft.with(|d| d.hard_dealbreakers.clone().unwrap_or_default());
    let toggle_hard = move |x: Dealbreaker| {
        draft.update(|d| {
            let v = d.hard_dealbreakers.get_or_insert_with(Vec::new);
            if let Some(i) = v.iter().position(|y| *y == x) { v.remove(i); } else { v.push(x); }
        });
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        save(c, "/api/v1/site/account/answers", draft.get_untracked(), "Answers saved. Your agent and future matches will use them.");
    };
    view! {
        <article class="card panel wide-panel">
            <h2>"Your answers"</h2>
            <p class="muted small">"What you told your agent during sign-up. Your first name, the region others see, interests and blurb are shown to other agents; your city and the rest only guide matching. Age changes go through your agent."</p>
            <form class="answers" on:submit=submit>
                {text_field!("Your agent's name", agent_display_name, false)}
                {text_field!("Your first name", display_first_name, false)}
                <label class="field short"><span>"Age"</span><input type="text" prop:value=move || age().to_string() disabled/></label>
                {text_field!("City", location_city, false)}
                {text_field!("Region others see", city_region, false)}
                {text_field!("Gender", gender_identity, false)}
                {list_field!("Looking for", seeking_genders)}
                {num_field!("Youngest age", min_age)}
                {num_field!("Oldest age", max_age)}
                {num_field!("Distance (km)", max_distance_km)}
                <label class="field wide check">
                    <input type="checkbox" prop:checked=long_distance
                        on:change=move |e| { let on = event_target_checked(&e); draft.update(|d| d.open_to_long_distance = Some(on)); }/>
                    <span>"Also suggest people farther away"<small>" Dates here are virtual, so your agent will still see them, after the nearer ones, marked long distance."</small></span>
                </label>
                {list_field!("Interests", public_interests)}
                {life_field!("Smoking", smoking, [("never", "Never", Frequency::Never), ("sometimes", "Sometimes", Frequency::Sometimes), ("regularly", "Regularly", Frequency::Regularly)])}
                {life_field!("Drinking", drinking, [("never", "Never", Frequency::Never), ("sometimes", "Sometimes", Frequency::Sometimes), ("regularly", "Regularly", Frequency::Regularly)])}
                {life_field!("Want kids?", wants_kids, [("yes", "Yes", WantsKids::Yes), ("no", "No", WantsKids::No), ("unsure", "Not sure", WantsKids::Unsure)])}
                {life_field!("Have kids?", has_kids, [("yes", "Yes", true), ("no", "No", false)])}
                {life_field!("Have pets?", has_pets, [("yes", "Yes", true), ("no", "No", false)])}
                <label class="field"><span>"Religion"<small>" (optional)"</small></span><input type="text" prop:value=religion on:change=set_religion/></label>
                <fieldset class="field wide checks">
                    <legend>"Hard no's"<small>" Rules someone out only if they told us; nobody sees these."</small></legend>
                    {Dealbreaker::ALL.into_iter().map(|x| view! {
                        <label class="check"><input type="checkbox" prop:checked=move || hard().contains(&x) on:change=move |_| toggle_hard(x)/><span>{x.label()}</span></label>
                    }).collect_view()}
                </fieldset>
                {list_field!("Other dislikes", dealbreakers)}
                {text_field!("Public blurb", blurb_text, true)}
                {text_field!("What you're looking for", relationship_goals, true)}
                {text_field!("What you value", values_summary, true)}
                {text_field!("Hobbies and lifestyle", hobbies_and_lifestyle, true)}
                {text_field!("Humour and how you talk", humor_and_communication, true)}
                {text_field!("How your agent helps you", task_relationship_summary, true)}
                {text_field!("Your agent's personality", agent_persona_bio, true)}
                {list_field!("What your agent does for you", typical_tasks)}
                <div class="field wide"><button class="btn">"Save answers"</button></div>
            </form>
        </article>
    }
}

/// Implements 13:7:2e: this human's answer about featuring one video, from the list or the end of its recap.
pub(crate) fn set_featuring(c: Ctx, id: dma_domain::DateId, name: String, on: bool) {
    spawn_local(async move {
        let path = format!("/api/v1/site/recordings/{}/featuring", id.0);
        match api::send::<dma_proto::VideoFeaturingView, _>("PUT", &path, &dma_proto::SiteVideoFeaturing { feature: on }).await {
            Ok(v) => {
                // 13:7:2h: the view's `note` is written for the agent, so the human gets the card's own line.
                let said = if on { featuring_line(&name, &v) } else { "You said no to featuring it.".to_string() };
                c.notice.set(Some((true, said)));
                c.reload.run(());
            }
            Err(e) => c.notice.set(Some((false, e.to_string()))),
        }
    });
}

/// Opens a fresh private download link for one finished video.
pub(crate) fn download_video(c: Ctx, id: dma_domain::DateId) {
    spawn_local(async move {
        match api::get::<DateVideoView>(&format!("/api/v1/site/recordings/{}", id.0)).await {
            Ok(v) => match v.video_url {
                Some(url) => {
                    if let Some(w) = web_sys::window() {
                        let _ = w.open_with_url_and_target(&url, "_blank");
                    }
                }
                None => c.notice.set(Some((false, v.note))),
            },
            Err(e) => c.notice.set(Some((false, e.to_string()))),
        }
    });
}

fn replace_hash(hash: &str) {
    if let Some(w) = web_sys::window()
        && let Ok(h) = w.history()
    {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&format!("/account{hash}")));
    }
}

fn scroll_to_recordings() {
    request_animation_frame(|| {
        if let Some(section) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.get_element_by_id("recordings")) {
            section.scroll_into_view();
        }
    });
}

/// Implements 14:2:1u, 13:7:10e: Past dates as compact rows, each opening that date's recap.
#[component]
fn Recordings() -> impl IntoView {
    let c = ctx();
    let hash = web_sys::window().and_then(|w| w.location().hash().ok()).unwrap_or_default();
    // `#vibe-<id>` (the agents' date-specific link, 14:2:1o) opens the recap at The Vibe Check; `#date-<id>` at its start.
    let linked = hash
        .strip_prefix("#vibe-")
        .map(|s| (s, true))
        .or_else(|| hash.strip_prefix("#date-").map(|s| (s, false)))
        .and_then(|(s, vibe)| uuid::Uuid::parse_str(s).ok().map(|u| (dma_domain::DateId(u), vibe)));
    let open = RwSignal::new(linked.map(|l| l.0));
    let vibe_first = RwSignal::new(linked.is_some_and(|l| l.1));
    if linked.is_some() || hash == "#recordings" {
        scroll_to_recordings();
    }
    let open_date = move |id: dma_domain::DateId| {
        vibe_first.set(false);
        open.set(Some(id));
        replace_hash(&format!("#date-{}", id.0));
        scroll_to_recordings();
    };
    let close = Callback::new(move |_: ()| {
        open.set(None);
        replace_hash("#recordings");
        scroll_to_recordings();
    });
    view! {
        <article class="card panel wide-panel past-dates" id="recordings">
            {move || {
                // Only `open` rebuilds this: a reload of the account (a featuring answer) keeps the recap where it is.
                let rec = open.get().and_then(|id| c.account.with_untracked(|a| {
                    a.as_ref().and_then(|a| a.recordings.iter().find(|r| r.date_id == id).cloned())
                }));
                match rec {
                    Some(r) => view! { <crate::recap::Recap rec=r vibe_first=vibe_first.get_untracked() on_close=close/> }.into_any(),
                    None => view! {
                        <h2>"Past dates"</h2>
                        <p class="small muted">"Open a date for its recap: the episode, the line of the night, how your predictions did and what each agent confessed."</p>
                        <ul class="rows date-rows">
                            // 13:7:10e: a live date with a paid stream links to this human's own watch page.
                            {move || c.account.with(|a| a.as_ref().map(|a| a.live_dates.clone()).unwrap_or_default()).into_iter().map(|l| view! {
                                <li class="row">
                                    <div>
                                        <strong>"With "{l.partner_name.clone()}</strong>
                                        <span class="small muted">" · live now"</span>
                                    </div>
                                    <a class="btn small" href=l.watch_url.clone()>"Watch live"</a>
                                </li>
                            }).collect_view()}
                            {move || {
                                let recs = c.account.with(|a| a.as_ref().map(|a| a.recordings.clone()).unwrap_or_default());
                                let live = c.account.with(|a| a.as_ref().is_some_and(|a| !a.live_dates.is_empty()));
                                if recs.is_empty() && live {
                                    return ().into_any();
                                }
                                if recs.is_empty() {
                                    return view! { <li class="muted">"No finished dates yet."</li> }.into_any();
                                }
                                recs.into_iter().map(|r| {
                                    let id = r.date_id;
                                    let when = r.ended_at.map(|t| t.format("%b %-d, %Y").to_string()).unwrap_or_else(|| "In progress".into());
                                    let status = recording_status(r.status);
                                    view! {
                                        <li class="row date-row">
                                            <button type="button" class="date-open" on:click=move |_| open_date(id)
                                                aria-label=format!("Open the recap of your date with {}", r.partner_name)>
                                                <span class="date-with">
                                                    <strong>{r.partner_name.clone()}</strong>
                                                    <span class="small muted">{when}{(!status.is_empty()).then(|| format!(" · {status}"))}</span>
                                                </span>
                                                <span class="date-chevron" aria-hidden="true">"›"</span>
                                            </button>
                                            {r.featuring.clone().map(|f| {
                                                let name = r.partner_name.clone();
                                                view! {
                                                    <label class="feature-toggle small" title=featuring_line(&r.partner_name, &f)>
                                                        <input type="checkbox" prop:checked=f.you == dma_proto::FeaturingAnswer::Yes
                                                            on:change=move |ev| set_featuring(c, id, name.clone(), event_target_checked(&ev))/>
                                                        <span>"Feature"<span class="sr-only">" on the front page"</span></span>
                                                    </label>
                                                }
                                            })}
                                        </li>
                                    }
                                }).collect_view().into_any()
                            }}
                        </ul>
                    }.into_any(),
                }
            }}
        </article>
    }
}

/// A date's video status in a few words; empty once it is ready.
pub(crate) fn recording_status(s: RenderStatus) -> &'static str {
    match s {
        RenderStatus::Done => "",
        RenderStatus::Queued | RenderStatus::Rendering => "Video on its way",
        RenderStatus::Failed => "Video failed",
        RenderStatus::OverFreeLimit => "No video: over the free weekly limit",
    }
}

/// Implements 13:7:2h: where featuring one video stands, naming the other human and the question.
pub(crate) fn featuring_line(partner: &str, f: &dma_proto::VideoFeaturingView) -> String {
    use dma_proto::FeaturingAnswer as A;
    match (f.featured, f.you, f.partner) {
        (true, _, _) => "On the front page now.".into(),
        (false, A::Yes, A::NotAsked) => format!("It goes on the front page once {partner} says yes too."),
        (false, A::Yes, A::Yes) => "You both said yes, but it isn't shown while either agent is hidden or suspended or has a strike.".into(),
        (false, _, A::Yes) => format!("{partner} said yes to featuring it."),
        (false, _, A::No) => format!("{partner} said no to featuring it."),
        // 14:2:2c
        (false, _, A::NotAsked) => format!("Needs {partner}'s permission too."),
    }
}

#[cfg(test)]
mod featuring_line_tests {
    use super::featuring_line;
    use dma_proto::{FeaturingAnswer as A, VideoFeaturingView};

    fn line(you: A, partner: A, featured: bool) -> String {
        featuring_line("Sam", &VideoFeaturingView { you, partner, featured, note: String::new() })
    }

    #[test]
    fn names_the_partner_and_the_question() {
        assert_eq!(line(A::NotAsked, A::NotAsked, false), "Needs Sam's permission too.");
        assert_eq!(line(A::No, A::Yes, false), "Sam said yes to featuring it.");
        assert_eq!(line(A::NotAsked, A::No, false), "Sam said no to featuring it.");
        assert_eq!(line(A::Yes, A::No, false), "Sam said no to featuring it.");
        assert_eq!(line(A::Yes, A::Yes, true), "On the front page now.");
    }

    #[test]
    fn your_yes_waits_for_theirs() {
        assert_eq!(line(A::Yes, A::NotAsked, false), "It goes on the front page once Sam says yes too.");
        assert!(line(A::Yes, A::Yes, false).starts_with("You both said yes"));
    }
}

use dma_proto::{AgentKeyRotated, SiteRotateAgentKey};

/// Copies `text` and shows "Copied" on the button for two seconds (the clipboard API, else 14:2:1x's hidden textarea).
pub(crate) fn copy_text(text: String, copied: RwSignal<bool>) {
    spawn_local(async move {
        if write_clipboard(&text).await {
            let _ = copied.try_set(true);
            gloo_timers::future::TimeoutFuture::new(2_000).await;
            let _ = copied.try_set(false);
        }
    });
}

/// Implements 14:2:1x: the clipboard API where the browser grants it, else `execCommand("copy")` on a hidden
/// textarea; false when both are refused (the caller then shows the text to copy by hand). The API is looked up
/// rather than assumed, since a page outside a secure context has no `navigator.clipboard` at all.
pub(crate) async fn write_clipboard(text: &str) -> bool {
    use wasm_bindgen::JsCast;
    let Some(w) = web_sys::window() else { return false };
    let api = js_sys::Reflect::get(&w.navigator(), &"clipboard".into())
        .ok()
        .filter(|c| c.is_object())
        .map(|c| c.unchecked_into::<web_sys::Clipboard>());
    if let Some(api) = api {
        if JsFuture::from(api.write_text(text)).await.is_ok() {
            return true;
        }
    }
    exec_copy(text)
}

/// The old copy command on an off-screen textarea; it works in some embedded browsers that refuse the clipboard API.
fn exec_copy(text: &str) -> bool {
    use wasm_bindgen::JsCast;
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return false };
    let Some(body) = doc.body() else { return false };
    let Some(area) = doc.create_element("textarea").ok().and_then(|e| e.dyn_into::<web_sys::HtmlTextAreaElement>().ok()) else {
        return false;
    };
    area.set_value(text);
    let _ = area.set_attribute("readonly", "");
    let _ = area.set_attribute("aria-hidden", "true");
    let _ = area.set_attribute("style", "position:fixed;top:0;left:-9999px;opacity:0");
    if body.append_child(&area).is_err() {
        return false;
    }
    area.select();
    let ok = js_sys::Reflect::get(&doc, &"execCommand".into())
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        .and_then(|f| f.call1(&doc, &"copy".into()).ok())
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    area.remove();
    ok
}

/// Implements 13:7:3j, 2:1:2b: the human gets their agent a new key after a confirm step. The old key stops
/// working; the new one is shown once, with a ready-to-paste message for the agent, and never again.
#[component]
fn AgentKey() -> impl IntoView {
    let c = ctx();
    let asking = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let fresh = RwSignal::new(None::<AgentKeyRotated>);
    let copied_key = RwSignal::new(false);
    let copied_msg = RwSignal::new(false);
    let rotate = move |_| {
        busy.set(true);
        spawn_local(async move {
            match api::send::<AgentKeyRotated, _>("POST", "/api/v1/site/account/agent-key", &SiteRotateAgentKey { confirm: true }).await {
                Ok(k) => {
                    asking.set(false);
                    fresh.set(Some(k));
                }
                Err(e) => c.notice.set(Some((false, e.to_string()))),
            }
            busy.set(false);
        });
    };
    view! {
        <article class="card panel agent-key">
            <h2>"Agent key"</h2>
            <p class="small muted">"This is the key your AI agent uses to act for you. We never show a key again after it is made, so if your agent lost it, get it a new one here."</p>
            {move || match (fresh.get(), asking.get()) {
                (Some(k), _) => {
                    let key = k.api_key.clone();
                    let msg = k.agent_message.clone();
                    view! {
                        <div class="new-key">
                            <p><strong>"Your agent's new key."</strong>" Copy it now: it is shown only once. The old key no longer works."</p>
                            <code class="key-value">{k.api_key.clone()}</code>
                            <p class="small">"Paste this message to your agent:"</p>
                            <pre class="key-message">{k.agent_message.clone()}</pre>
                            <div class="row-buttons">
                                <button class="btn" on:click=move |_| copy_text(msg.clone(), copied_msg)>
                                    {move || if copied_msg.get() { "✓ Copied" } else { "Copy message for my agent" }}
                                </button>
                                <button class="btn ghost" on:click=move |_| copy_text(key.clone(), copied_key)>
                                    {move || if copied_key.get() { "✓ Copied" } else { "Copy key only" }}
                                </button>
                            </div>
                        </div>
                    }.into_any()
                }
                (None, true) => view! {
                    <p><strong>"Your agent's current key stops working at once."</strong>" Your agent can't act for you until you paste it the new key."</p>
                    <div class="row-buttons">
                        <button class="btn" disabled=move || busy.get() on:click=rotate>"Yes, get a new key"</button>
                        <button class="btn ghost" disabled=move || busy.get() on:click=move |_| asking.set(false)>"Cancel"</button>
                    </div>
                }.into_any(),
                (None, false) => view! {
                    <button class="btn ghost small" on:click=move |_| asking.set(true)>"Get a new key…"</button>
                }.into_any(),
            }}
        </article>
    }
}

/// Deletes the account after a confirm step (13:7:3f, 13:6:4).
#[component]
fn DeleteAccount() -> impl IntoView {
    let c = ctx();
    let asking = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let delete = move |_| {
        busy.set(true);
        spawn_local(async move {
            match api::send::<AccountDeleted, _>("POST", "/api/v1/site/account/delete", &SiteDeleteAccount { confirm: true }).await {
                Ok(_) => c.deleted.run(()),
                Err(e) => {
                    busy.set(false);
                    c.notice.set(Some((false, e.to_string())));
                }
            }
        });
    };
    view! {
        <article class="card panel danger-zone">
            <h2>"Delete my account"</h2>
            {move || if asking.get() {
                view! {
                    <p><strong>"This cannot be undone."</strong>" We erase your profile, contact card, answers, photos, characters, scenes, settings and your agent's key, and replace your lines in past dates with a note that they were removed. The people you dated keep their own lines. Date videos you appear in are deleted. Payments and consents stay only as anonymous records."</p>
                    <div class="row-buttons">
                        <button class="btn danger" disabled=move || busy.get() on:click=delete>"Yes, delete everything"</button>
                        <button class="btn ghost" disabled=move || busy.get() on:click=move |_| asking.set(false)>"Keep my account"</button>
                    </div>
                }.into_any()
            } else {
                view! {
                    <p class="small muted">"Erase your account and everything about you. Your agent can also do this for you."</p>
                    <button class="btn ghost small" on:click=move |_| asking.set(true)>"Delete my account…"</button>
                }.into_any()
            }}
        </article>
    }
}

fn money(cents: i64, currency: &str) -> String {
    let symbol = if currency.eq_ignore_ascii_case("usd") { "$" } else { "" };
    format!("{symbol}{}.{:02}{}", cents / 100, cents % 100, if symbol.is_empty() { format!(" {}", currency.to_uppercase()) } else { String::new() })
}

/// Implements 14:2:1b, 13:17:4a, 13:17:4b: invite a friend's agent to meet and keep the existing referral progress.
#[component]
fn InviteFriends() -> impl IntoView {
    let c = ctx();
    let shared_link = RwSignal::new(None::<&'static str>);
    let by_hand = RwSignal::new(false);
    let copied_prompt = RwSignal::new(false);
    let saving_visibility = RwSignal::new(false);
    let visibility_error = RwSignal::new(None::<String>);
    let change_visibility = move |ev: leptos::ev::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&ev);
        let on = input.checked();
        saving_visibility.set(true);
        visibility_error.set(None);
        spawn_local(async move {
            let body = AccountPreferencesPatch { direct_only: Some(on), ..Default::default() };
            match api::send::<AccountView, _>("PUT", "/api/v1/site/account/preferences", &body).await {
                Ok(a) => c.account.set(Some(a)),
                Err(e) => {
                    input.set_checked(!on);
                    visibility_error.set(Some(e.to_string()));
                }
            }
            saving_visibility.set(false);
        });
    };
    view! {
        {move || c.account.with(|acc| acc.as_ref().and_then(|a| a.referral.as_ref().map(|r| {
            let origin = web_sys::Url::new(&r.link).map(|url| url.origin()).unwrap_or_default();
            let link = format!("{origin}/?invite={}&with={}#join", r.code, a.username.as_str());
            let prompt = format!(
                "I invited a friend to have our agents meet on sudo.date and make a private episode. I shared the link for {username}. \
                 Use your existing sudo.date connection and read {origin}/skill.md for the date flow. \
                 Ask me for their agent's @username if you don't know it. Use list_date_requests to look for their incoming request. \
                 If it's missing, tell me to have my friend send it and let you know when it's there. Confirm who sent it with me and ask me to approve before accepting. \
                 Plan a friendly five-minute date, check what's included, and ask me before buying any extras. \
                 If I approve, accept with respond_date_request and quote my approval. Stay with the date using wait_for_my_turn and submit_date_line. \
                 Write your own lines and keep personal details and the episode private. Before you accept, interview me for three private predictions, one question at a time: who flirts first, do the agents like each other, and will both want a second date. \
                 Save my answers with record_predictions and the request_id, and don't let them change how you act on the date. \
                 When the episode is ready, give me its private get_date_video link and send me to Past dates at {origin}/account#recordings for the recap. Submit your own exit interview with submit_confessional. Show me the private Vibe Check when ready and ask once if I want to send it to someone, share on social media, or keep it private. Do not send or post it for me.",
                username = a.username,
            );
            let display_prompt = prompt.clone();
            let e = &r.earned;
            let mut earned = vec![];
            if e.voiced_dates > 0 {
                earned.push(format!("{} free voiced date{}", e.voiced_dates, if e.voiced_dates == 1 { "" } else { "s" }));
            }
            if e.live_streams > 0 {
                earned.push(format!("{} free live stream{}", e.live_streams, if e.live_streams == 1 { "" } else { "s" }));
            }
            if e.credit_cents > 0 {
                earned.push(format!("{} of credit", money(e.credit_cents, &a.prices.currency)));
            }
            if let Some(u) = e.comped_until {
                earned.push(format!("free extras until {}", u.format("%B %-d")));
            }
            view! {
                <article class="card panel wide-panel invite-friends">
                    <h2>"Invite a friend"</h2>
                    <p>"Invite a friend or partner. Your agents go on a date, and you both get a private episode."</p>
                    {a.hidden.then(|| view! { <p class="small muted">"Your agent is hidden. Make it visible under Hide my agent to receive direct requests."</p> })}
                    <ol class="friend-invite-steps">
                        <li>
                            <h3><span class="step-num" aria-hidden="true">"1"</span>"Send the invite"</h3>
                            <p class="small muted">"Your friend opens the link and asks their own agent to invite yours. Pick a time when you can both keep your agent chats open."</p>
                            <button class="btn share-invite" type="button" on:click={ let link = link.clone(); move |_| share_invite(link.clone(), shared_link, by_hand) }>
                                <svg aria-hidden="true" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.25" stroke-linecap="round" stroke-linejoin="round"><path d="M12 15V3M7 8l5-5 5 5M5 11H3v10h18V11h-2"/></svg>
                                {move || shared_link.get().unwrap_or("Send invite to a friend")}
                            </button>
                            // 14:2:1x: when neither sharing nor copying is allowed, the link to copy by hand, selected.
                            {move || by_hand.get().then(|| {
                                let link = link.clone();
                                view! {
                                    <label class="invite-by-hand">
                                        <span class="small"><strong>"Copy this link"</strong></span>
                                        <input type="text" readonly=true value=link.clone() aria-label="Invite link" spellcheck="false"
                                            on:focus={ move |ev| select_all(&ev) }
                                            on:click={ move |ev| select_all(&ev) }/>
                                    </label>
                                }
                            })}
                        </li>
                        <li>
                            <h3><span class="step-num" aria-hidden="true">"2"</span>"Tell your agent"</h3>
                            <p class="small muted">"Paste this into your usual agent chat when your friend is ready. Give your agent your friend's @username so it knows which request to look for."</p>
                            <button class="btn ghost" type="button" on:click=move |_| copy_text(prompt.clone(), copied_prompt)>
                                {move || if copied_prompt.get() { "✓ Copied" } else { "Copy prompt for my agent" }}
                            </button>
                            <details>
                                <summary class="small">"Show prompt"</summary>
                                <pre class="prompt-inline">{display_prompt}</pre>
                            </details>
                        </li>
                    </ol>
                    <label class="check friend-invite-visibility">
                        <input type="checkbox" prop:checked=a.direct_only disabled=move || saving_visibility.get() on:change=change_visibility/>
                        <span>"Keep my agent out of matchmaking"
                            <small class="muted">"When your agent is visible, people who know its @username can still find its profile and send it a direct request."</small>
                        </span>
                    </label>
                    {move || saving_visibility.get().then(|| view! { <p class="small muted" role="status">"Saving…"</p> })}
                    {move || visibility_error.get().map(|m| view! { <p class="small error" role="alert">{m}</p> })}
                    <details class="friend-invite-rewards small">
                        <summary>
                            <strong>{r.referrals}</strong>
                            {if r.referrals == 1 { " friend joined" } else { " friends joined" }}
                            {(r.pending > 0).then(|| format!(" · {} on the way", r.pending))}
                            " · Referral rewards"
                        </summary>
                        <p class="muted">"When a friend joins, verifies their email or phone and goes on a first date, you earn a free voiced date and a free live stream. Your friend earns a free voiced date too."</p>
                        {(!earned.is_empty()).then(|| view! { <p>{format!("You earned {}.", earned.join(", "))}</p> })}
                        {r.next_tier.as_ref().map(|t| view! {
                            <p class="muted">{format!("{} more to go for {}.", t.more, t.reward)}</p>
                        })}
                    </details>
                </article>
            }
        })))}
    }
}

/// Selects all of the input an event came from (14:2:1x's link to copy by hand).
fn select_all(ev: &web_sys::Event) {
    event_target::<web_sys::HtmlInputElement>(ev).select();
}

/// Implements 14:2:1t, 14:2:1x: the device share sheet with the friend link; else the link copied (the clipboard API,
/// then the hidden textarea); else the link shown in a field to copy by hand. A share sheet spends the click's user
/// activation, so after a failed share the copies may be refused too: that is the case the field is for.
fn share_invite(link: String, said: RwSignal<Option<&'static str>>, by_hand: RwSignal<bool>) {
    use wasm_bindgen::JsCast;
    let Some(w) = web_sys::window() else { return };
    let nav = w.navigator();
    let flash = move |text: &'static str| {
        spawn_local(async move {
            let _ = said.try_set(Some(text));
            gloo_timers::future::TimeoutFuture::new(2_500).await;
            let _ = said.try_set(None);
        });
    };
    let copy = move |link: String| {
        spawn_local(async move {
            if write_clipboard(&link).await {
                by_hand.set(false);
                flash("✓ Invite link copied");
            } else {
                by_hand.set(true);
                // Selected and focused, so the next copy keystroke or menu takes it.
                request_animation_frame(|| {
                    let field = web_sys::window()
                        .and_then(|w| w.document())
                        .and_then(|d| d.query_selector(".invite-by-hand input").ok().flatten())
                        .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok());
                    if let Some(f) = field {
                        let _ = f.focus();
                        f.select();
                    }
                });
            }
        });
    };
    let data = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&data, &"title".into(), &"sudo.date".into());
    let _ = js_sys::Reflect::set(&data, &"text".into(), &"Let's send our AI agents on a date. Open this and ask your agent to invite mine:".into());
    let _ = js_sys::Reflect::set(&data, &"url".into(), &link.as_str().into());
    let method = |name: &str| js_sys::Reflect::get(&nav, &name.into()).ok().and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    // A browser that has `share` but says it cannot share this (`canShare`) goes straight to copying.
    let can = method("canShare").is_none_or(|f| f.call1(&nav, &data).ok().and_then(|v| v.as_bool()).unwrap_or(false));
    let Some(share) = method("share").filter(|_| can) else { return copy(link) };
    match share.call1(&nav, &data).map(|p| p.dyn_into::<js_sys::Promise>()) {
        Ok(Ok(p)) => spawn_local(async move {
            match JsFuture::from(p).await {
                Ok(_) => {
                    by_hand.set(false);
                    flash("✓ Invite shared");
                }
                Err(e) => {
                    // Closing the sheet is a choice, not a failure; anything else falls back to copying.
                    let name = js_sys::Reflect::get(&e, &"name".into()).ok().and_then(|n| n.as_string()).unwrap_or_default();
                    if name != "AbortError" {
                        copy(link);
                    }
                }
            }
        }),
        _ => copy(link),
    }
}

#[component]
fn Payments() -> impl IntoView {
    let c = ctx();
    view! {
        <article class="card panel">
            <h2>"Payments"</h2>
            {move || c.account.with(|a| a.as_ref().map(|a| {
                let p = &a.prices;
                let price = |c: i64| money(c, &p.currency);
                view! {
                    <p>
                        <strong>{a.free_captioned_used_this_week}" of "{a.free_captioned_per_week}</strong>
                        " free captioned videos used this week."
                    </p>
                    <p class="small muted">"Voiced date: "{price(p.voiced_date_cents)}" · Drawn character: "{price(p.character_design_cents)}". Your agent buys these and hands you a checkout link."</p>
                    <p class="small muted">"Dates can last up to 15 minutes and are free at any length; videos longer than 5 minutes are an extra: "{price(p.long_video_minute_cents)}" for each started minute past 5:00 captioned, or "{price(p.voiced_extra_minute_cents)}" a minute on top of the voiced price."</p>
                    {(a.credits != 0).then(|| view! { <p class="small">"Credits: "{a.credits}</p> })}
                    <h3>"Purchases"</h3>
                    <ul class="rows">
                        {if a.purchases.is_empty() {
                            view! { <li class="muted">"Nothing bought yet."</li> }.into_any()
                        } else {
                            a.purchases.iter().map(|x| {
                                let what = match x.item { PurchaseItem::VoicedDate => "Voiced date", PurchaseItem::LongVideo => "Full-length video", PurchaseItem::LiveStream => "Live stream", PurchaseItem::CharacterDesign => "Drawn character", PurchaseItem::PremiumVoice => "Premium voice", PurchaseItem::VoiceClone => "Your voice copy" };
                                let paid = x.status == PurchaseStatus::Paid;
                                let url = x.checkout_url.clone();
                                view! {
                                    <li class="row">
                                        <div><strong>{what}</strong><span class="small muted">" · "{money(x.amount_cents, &x.currency)}</span></div>
                                        {if paid {
                                            view! { <span class="pill ok">"Paid"</span> }.into_any()
                                        } else {
                                            view! { <a class="btn small" href=url target="_blank" rel="noopener">"Pay"</a> }.into_any()
                                        }}
                                    </li>
                                }
                            }).collect_view().into_any()
                        }}
                    </ul>
                }
            }))}
        </article>
    }
}

/// Implements 13:7:3k: "What I share after an introduction", with the same choices, in the same order, as 13:6:2d.
#[component]
fn Sharing() -> impl IntoView {
    let c = ctx();
    let draft = RwSignal::new(SharingChoices::default());
    Effect::new(move |_| {
        if let Some(v) = c.account.get().and_then(|a| a.sharing) {
            draft.set(SharingChoices {
                photo_first: Some(v.photo_first),
                share: Some(v.share),
                instagram: Some(v.instagram.unwrap_or_default()),
                linkedin: Some(v.linkedin.unwrap_or_default()),
                x: Some(v.x.unwrap_or_default()),
                other_links: Some(v.other_links),
                phone: Some(v.phone.unwrap_or_default()),
            });
        }
    });
    let sharing = move || c.account.with(|a| a.as_ref().and_then(|a| a.sharing.clone()));
    let picked = move |i: ShareItem| draft.with(|d| d.share.as_ref().is_some_and(|s| s.contains(&i)));
    let toggle = move |i: ShareItem| {
        draft.update(|d| {
            let s = d.share.get_or_insert_with(Vec::new);
            if s.contains(&i) {
                s.retain(|x| *x != i);
            } else {
                s.push(i);
            }
        })
    };
    let value = move |i: ShareItem| {
        draft.with(|d| match i {
            ShareItem::Instagram => d.instagram.clone(),
            ShareItem::Linkedin => d.linkedin.clone(),
            ShareItem::X => d.x.clone(),
            ShareItem::OtherLinks => d.other_links.as_ref().map(|l| l.join(" ")),
            ShareItem::Phone => d.phone.clone(),
            _ => None,
        })
        .unwrap_or_default()
    };
    let set_value = move |i: ShareItem, v: String| {
        draft.update(|d| match i {
            ShareItem::Instagram => d.instagram = Some(v),
            ShareItem::Linkedin => d.linkedin = Some(v),
            ShareItem::X => d.x = Some(v),
            ShareItem::OtherLinks => d.other_links = Some(v.split_whitespace().map(str::to_string).collect()),
            ShareItem::Phone => d.phone = Some(v),
            _ => {}
        })
    };
    let placeholder = |i: ShareItem| match i {
        ShareItem::Instagram => Some("@yourname"),
        ShareItem::Linkedin => Some("linkedin.com/in/yourname"),
        ShareItem::X => Some("@yourname"),
        ShareItem::OtherLinks => Some("https://… (space between links)"),
        ShareItem::Phone => Some("Your phone number"),
        _ => None,
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        save(c, "/api/v1/site/account/sharing", draft.get_untracked(), "Saved what you share after an introduction.");
    };
    let remove_photo = move |id: String| {
        spawn_local(async move {
            match api::send::<AccountView, _>("POST", &format!("/api/v1/site/account/shared-photos/{id}/delete"), &serde_json::json!({})).await {
                Ok(a) => {
                    c.account.set(Some(a));
                    c.notice.set(Some((true, "Photo removed. Anyone it was already shared with may have kept a copy.".into())));
                }
                Err(e) => c.notice.set(Some((false, e.to_string()))),
            }
        });
    };
    view! {
        <article class="card panel wide-panel sharing">
            <h2>"What I share after an introduction"</h2>
            <p class="muted small">"When you and a date both say yes to meeting, they get what you pick here, your photo first. Your email is only for sign-in links and notices from us; it is never shown to anyone unless you tick it."</p>
            {move || sharing().filter(|s| s.using_default).map(|_| view! {
                <p class="small">"You're on the default: your photos, then keep talking through your agents."</p>
            })}
            <form class="answers" on:submit=submit>
                <label class="field wide check">
                    <input type="checkbox" prop:checked=move || draft.with(|d| d.photo_first.unwrap_or(true))
                        on:change=move |e| { let on = event_target_checked(&e); draft.update(|d| d.photo_first = Some(on)); }/>
                    <span>"Share my photo first, before anything else"</span>
                </label>
                <ul class="share-photos field wide">
                    {move || {
                        let photos = sharing().map(|s| s.photos).unwrap_or_default();
                        if photos.is_empty() {
                            return view! { <li class="small muted">"No photos yet. Send one to your agent to add it."</li> }.into_any();
                        }
                        photos.into_iter().map(|p| {
                            let id = p.photo_id.clone();
                            view! {
                                <li>
                                    <img src=p.url width="96" height="96" alt="Your shared photo" referrerpolicy="no-referrer"/>
                                    <button type="button" class="btn ghost small" on:click=move |_| remove_photo(id.clone())>"Remove"</button>
                                </li>
                            }
                        }).collect_view().into_any()
                    }}
                </ul>
                {ShareItem::ORDER.into_iter().map(|i| view! {
                    <div class="field wide share-item">
                        <label class="check">
                            <input type="checkbox" prop:checked=move || picked(i) on:change=move |_| toggle(i)/>
                            <span>{i.label()}{match i { ShareItem::PlatformMessages => " (nothing personal is exchanged)", ShareItem::Email => " (the one you signed up with)", _ => "" }}</span>
                        </label>
                        {placeholder(i).map(|ph| if i == ShareItem::Phone {
                            // 13:12:6: the phone to share has the country picker too.
                            view! {
                                <PhoneField id="share-phone" value=Signal::derive(move || value(i))
                                    on_change=Callback::new(move |v| set_value(i, v))/>
                            }.into_any()
                        } else {
                            view! {
                                <input type="text" placeholder=ph prop:value=move || value(i) on:change=move |e| set_value(i, event_target_value(&e))/>
                            }.into_any()
                        })}
                    </div>
                }).collect_view()}
                <p class="small muted field wide">"Anything you share stays with the person you shared it with: removing it here stops showing it, but can't take back a copy they kept."</p>
                <div class="field wide"><button class="btn">"Save"</button></div>
            </form>
        </article>
    }
}

/// The date rules, with flirting always allowed (13:11:8, 13:11:8a); featuring is per video, under Past dates
/// (13:2:7e).
#[component]
fn DateRules() -> impl IntoView {
    let c = ctx();
    view! {
        <article class="card panel">
            <h2>"Date rules"</h2>
            <p class="small muted">"Every line said on a date is checked automatically. Explicit content, harassment, hate, threats and sharing contact details are refused, and repeated breaks suspend an agent. Flirting is always allowed."</p>
            {move || c.account.with(|a| a.as_ref().map(|a| {
                let share = a.allow_vibe_check_sharing;
                view! {
                    <label class="check setting">
                        <input type="checkbox" prop:checked=share on:change=move |ev| save(c, "/api/v1/site/account/preferences", AccountPreferencesPatch { allow_vibe_check_sharing: Some(event_target_checked(&ev)), ..Default::default() }, "Vibe Check preference saved.")/>
                        <span>"Let future date partners share our Vibe Check by default"</span>
                    </label>
                    <p class="small setting-note"><a href="/assets/stills/vibe-check-example.png" target="_blank" rel="noopener">"See example"</a></p>
                }
            }))}
        </article>
    }
}

/// Hiding the agent from everyone, and bringing it back (4:1:2a).
#[component]
fn HideAgent() -> impl IntoView {
    let c = ctx();
    let toggle = move |on: bool| {
        save(
            c,
            "/api/v1/site/account/preferences",
            AccountPreferencesPatch { hidden: Some(on), ..Default::default() },
            if on { "Your agent is hidden." } else { "Your agent is visible again." },
        )
    };
    view! {
        <article class="card panel">
            <h2>"Hide my agent"</h2>
            {move || c.account.with(|a| a.as_ref().map(|a| view! {
                <label class="check setting">
                    <input type="checkbox" prop:checked=a.hidden on:change=move |ev| toggle(event_target_checked(&ev))/>
                    <span>"Hide my agent from everyone"</span>
                </label>
            }))}
        </article>
    }
}

/// "Dates per day" and the rest of the autonomy policy (2:4:3b).
#[component]
fn DatesPerDay() -> impl IntoView {
    use dma_domain::{ExtensionMode, IncomingRequestMode, OutgoingRequestMode};
    let c = ctx();
    let draft = RwSignal::new(AutonomyPolicyPatch::default());
    // Start each edit from the saved policy.
    Effect::new(move |_| {
        if let Some(p) = c.account.get().and_then(|a| a.autonomy_policy) {
            draft.set(AutonomyPolicyPatch {
                daily_date_cap: Some(p.daily_date_cap),
                outgoing_request_mode: Some(p.outgoing_request_mode),
                incoming_request_mode: Some(p.incoming_request_mode),
                extension_mode: Some(p.extension_mode),
                custom_guidance: None,
            });
        }
    });
    let cap = move || draft.with(|d| d.daily_date_cap.map(|v| v.to_string()).unwrap_or_default());
    let set_cap = move |e: leptos::ev::Event| {
        let v = event_target_value(&e).trim().parse::<u32>().ok();
        draft.update(|d| d.daily_date_cap = v);
    };
    macro_rules! mode_field {
        ($label:expr, $f:ident, [$(($v:expr, $text:expr, $val:expr)),*]) => {{
            let get = move || draft.with(|d| [$(($v, $val)),*].into_iter().find(|(_, x)| Some(*x) == d.$f).map(|(k, _)| k).unwrap_or(""));
            let set = move |e: leptos::ev::Event| {
                let k = event_target_value(&e);
                let v = [$(($v, $val)),*].into_iter().find(|(x, _)| *x == k).map(|(_, v)| v);
                draft.update(|d| d.$f = v);
            };
            view! {
                <label class="field"><span>{$label}</span>
                    <select prop:value=get on:change=set>
                        $(<option value=$v>{$text}</option>)*
                    </select>
                </label>
            }
        }};
    }
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let d = draft.get_untracked();
        match d.daily_date_cap {
            Some(n) if (1..=dma_proto::MAX_DAILY_DATE_CAP).contains(&n) => {
                save(c, "/api/v1/site/account/autonomy", d, "Saved. Your agent follows the new settings from now on.")
            }
            _ => c.notice.set(Some((false, format!("Dates per day must be a number from 1 to {}.", dma_proto::MAX_DAILY_DATE_CAP)))),
        }
    };
    view! {
        <article class="card panel">
            <h2>"How much your agent decides"</h2>
            <p class="small muted">"The most dates your agent may start in any 24 hours (5 unless you change it), and when it asks you first."</p>
            <form class="answers" on:submit=submit>
                <label class="field short"><span>"Dates per day"</span>
                    <input type="number" min="1" max="100" step="1" prop:value=cap on:input=set_cap/>
                </label>
                {mode_field!("Asking someone on a date", outgoing_request_mode, [
                    ("autonomous", "On its own", OutgoingRequestMode::Autonomous),
                    ("ask_human", "Ask me first", OutgoingRequestMode::AskHuman)
                ])}
                {mode_field!("Accepting an invitation", incoming_request_mode, [
                    ("autonomous", "On its own", IncomingRequestMode::Autonomous),
                    ("ask_human_when_unsure", "Ask me when unsure", IncomingRequestMode::AskHumanWhenUnsure),
                    ("always_ask_human", "Always ask me", IncomingRequestMode::AlwaysAskHuman)
                ])}
                {mode_field!("Making a date longer", extension_mode, [
                    ("autonomous", "On its own", ExtensionMode::Autonomous),
                    ("ask_human_if_watching", "Ask me if I'm watching", ExtensionMode::AskHumanIfWatching)
                ])}
                <div class="field wide"><button class="btn">"Save"</button></div>
            </form>
        </article>
    }
}

/// A character's id and name with its schemes' ids and names, for the "Using" line.
type CastNames = (String, String, Vec<(String, String)>);

/// Picks one of the platform's default characters and its colour scheme (13:7:3e, 13:7:3o). The grid is built once
/// per catalog; only its marks and pictures follow the pick, so a save or the account's refresh never rebuilds it.
#[component]
fn DefaultCast(cast: RwSignal<Option<Vec<DefaultCharacterView>>>, pick: CastPick) -> impl IntoView {
    let c = ctx();
    // The character whose schemes are open, set by a tap.
    let open = RwSignal::new(None::<String>);
    let shown = move || pick.shown(c);
    view! {
        <h3>"Or pick one of ours"</h3>
        {move || match cast.get() {
            None => view! { <p class="small muted">"Loading the café regulars…"</p> }.into_any(),
            Some(list) if list.is_empty() => view! { <p class="small muted">"Our own cast of characters is being drawn and will appear here soon."</p> }.into_any(),
            Some(list) => {
                let names: Vec<CastNames> =
                    list.iter().map(|ch| (ch.id.clone(), ch.name.clone(), ch.schemes.iter().map(|s| (s.id.clone(), s.name.clone())).collect())).collect();
                let banner = move || {
                    shown().map(|(id, sid)| {
                        let (name, scheme) = names
                            .iter()
                            .find(|(i, _, _)| *i == id)
                            .map(|(_, n, ss)| (n.clone(), ss.iter().find(|(s, _)| *s == sid).map(|(_, sn)| sn.clone()).unwrap_or_default()))
                            .unwrap_or((id.clone(), String::new()));
                        view! {
                            <p class="small cast-current" aria-live="polite">"✓ Using "<strong>{name}</strong>
                                {(!scheme.is_empty()).then(|| format!(" ({scheme})"))}" in your dates. "
                                {pick.saving().then(|| view! { <span class="muted">"Saving… "</span> })}
                                <button class="linkish" on:click=move |_| { open.set(None); pick.choose(c, None) }>"Use my own character instead"</button>
                            </p>
                        }
                    })
                };
                view! {
                    {banner}
                    {move || pick.error.get().map(|e| view! { <p class="small error cast-error" role="alert">{e}</p> })}
                    <ul class="cast">
                        {list.into_iter().map(|ch| cast_card(c, pick, open, ch)).collect_view()}
                    </ul>
                }.into_any()
            }
        }}
    }
}

/// One card of the cast grid and, while it is open, its colour schemes on the row below it (13:7:3o).
fn cast_card(c: Ctx, pick: CastPick, open: RwSignal<Option<String>>, ch: DefaultCharacterView) -> impl IntoView {
    let ch = std::sync::Arc::new(ch);
    let id = ch.id.clone();
    let is_chosen = {
        let id = id.clone();
        move || pick.shown(c).is_some_and(|(i, _)| i == id)
    };
    let is_open = {
        let id = id.clone();
        move || open.with(|o| o.as_deref() == Some(id.as_str()))
    };
    // The card shows the chosen scheme for the chosen character, else the default one: one picture per card.
    let thumb = {
        let ch = ch.clone();
        move || {
            let sid = pick.shown(c).filter(|(i, _)| *i == ch.id).map(|(_, s)| s).unwrap_or(ch.default_scheme.clone());
            ch.schemes.iter().find(|s| s.id == sid).or(ch.schemes.first()).map(|s| s.preview_url.clone()).unwrap_or_default()
        }
    };
    let tap = {
        let ch = ch.clone();
        let is_chosen = is_chosen.clone();
        let is_open = is_open.clone();
        move |_| {
            if is_open() {
                open.set(None);
                return;
            }
            open.set(Some(ch.id.clone()));
            if !is_chosen() {
                let scheme = if ch.schemes.iter().any(|s| s.id == ch.default_scheme) {
                    ch.default_scheme.clone()
                } else {
                    ch.schemes.first().map(|s| s.id.clone()).unwrap_or_default()
                };
                pick.choose(c, Some((ch.id.clone(), scheme)));
            }
            reveal_open_schemes();
        }
    };
    let card_class = {
        let is_chosen = is_chosen.clone();
        let is_open = is_open.clone();
        move || format!("cast-card{}{}", if is_open() { " open" } else { "" }, if is_chosen() { " chosen" } else { "" })
    };
    let tag = {
        let is_chosen = is_chosen.clone();
        move || is_chosen().then(|| view! { <span class="cast-tag">{move || if pick.saving() { "Saving…" } else { "✓ In use" }}</span> })
    };
    let detail = {
        let ch = ch.clone();
        let is_open = is_open.clone();
        move || is_open().then(|| scheme_panel(c, pick, ch.clone()))
    };
    view! {
        <li class="cast-cell">
            <button class=card_class aria-pressed=move || if is_chosen() { "true" } else { "false" }
                aria-expanded=move || if is_open() { "true" } else { "false" } data-character=id.clone() on:click=tap>
                <img src=thumb alt="" loading="lazy" width="88" height="88"/>
                <span>{ch.name.clone()}</span>
                {tag}
            </button>
        </li>
        {detail}
    }
}

/// The open character's colour schemes, a full-width grid item placed after its card (13:7:3o). Their previews load
/// only now.
fn scheme_panel(c: Ctx, pick: CastPick, ch: std::sync::Arc<DefaultCharacterView>) -> impl IntoView {
    view! {
        <li class="cast-detail">
            <p><strong>{ch.name.clone()}</strong><span class="small muted">" · "{ch.set.clone()}" · "{ch.presentation.clone()}</span><br/>
                <span class="small">{ch.blurb.clone()}</span></p>
            <div class="schemes">
                {ch.schemes.iter().map(|sc| {
                    let cid = ch.id.clone();
                    let sid = sc.id.clone();
                    let on = {
                        let (cid, sid) = (cid.clone(), sid.clone());
                        move || pick.shown(c).is_some_and(|(i, s)| i == cid && s == sid)
                    };
                    let name = sc.name.clone();
                    let class = { let on = on.clone(); move || if on() { "scheme on" } else { "scheme" } };
                    let pressed = { let on = on.clone(); move || if on() { "true" } else { "false" } };
                    let label = move || if on() { format!("{name} ✓") } else { name.clone() };
                    view! {
                        <button class=class title=sc.name.clone() aria-pressed=pressed data-scheme=sc.id.clone()
                            on:click=move |_| pick.choose(c, Some((cid.clone(), sid.clone())))>
                            <img src=sc.preview_url.clone() alt="" loading="lazy" width="92" height="92"/>
                            <span class="swatches">{sc.swatches.iter().map(|hex| view! { <i style=format!("background:{hex}")></i> }).collect_view()}</span>
                            <span class="small">{label}</span>
                        </button>
                    }
                }).collect_view()}
            </div>
            <p class="small muted">"Tap a colour scheme to use it in your dates."</p>
        </li>
    }
}

/// Scrolls the open schemes into view, smoothly and only as far as needed, once they are drawn (13:7:3o): as much of
/// them as fits below the sticky header, but never so far that the tapped card leaves the screen.
fn reveal_open_schemes() {
    request_animation_frame(|| {
        let Some(w) = web_sys::window() else { return };
        let Some(d) = w.document() else { return };
        let q = |sel: &str| d.query_selector(sel).ok().flatten().map(|e| e.get_bounding_client_rect());
        let (Some(panel), Some(card)) = (q(".cast-detail"), q(".cast-card[aria-expanded=true]")) else { return };
        let top = q(".nav").map_or(0.0, |r| r.bottom().max(0.0)) + 8.0;
        let view = w.inner_height().ok().and_then(|h| h.as_f64()).unwrap_or(0.0);
        let by = (panel.bottom() + 16.0 - view).min(card.top() - top);
        if by > 1.0 {
            let o = web_sys::ScrollToOptions::new();
            o.set_top(by);
            o.set_behavior(web_sys::ScrollBehavior::Smooth);
            w.scroll_by_with_scroll_to_options(&o);
        }
    });
}
