// Implements 14:2:2, 14:2:1y, 14:2:1x, 14:2:1w, 14:2:1u, 14:2:1s, 14:2:1q, 14:2:1i, 14:2:1k, 13:7:2e, 13:7:10e — one past date's recap: a sequence of
// full-card slides built only from what the reveal already computes, with every consent gate kept server-side.
use crate::account::{Ctx, copy_text, ctx, download_video, featuring_line, recording_status, set_featuring};
use crate::api;
use dma_proto::{DateVideoView, FeaturingAnswer, Recording, RenderStatus};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;

/// The participant's view of `/api/v1/site/recordings/{id}/reveal` (its unknown fields are ignored).
#[derive(Deserialize, Clone, PartialEq, Default)]
struct RevealData {
    names: [String; 2],
    #[serde(default)]
    legacy: bool,
    seat: usize,
    #[serde(default)]
    mine: Option<[u8; 3]>,
    #[serde(default)]
    partner: Option<[u8; 3]>,
    #[serde(default)]
    skipped: bool,
    #[serde(default)]
    submitted: [bool; 2],
    #[serde(default)]
    reveal: Option<Results>,
}

#[derive(Deserialize, Clone, PartialEq)]
struct Results {
    interviews: [Option<Interview>; 2],
    result: [u8; 3],
    #[serde(default)]
    card: Option<Card>,
    #[serde(default)]
    scores: Option<[u8; 2]>,
    /// 14:2:1w: each seat's delivered clip, on signed links.
    #[serde(default)]
    clips: [Option<Clip>; 2],
    /// 14:2:1x: each seat's confessional-set still, until its clip is ready.
    #[serde(default)]
    stills: [Option<String>; 2],
    /// 14:2:1y: each seat's character picture, for the line of the night.
    #[serde(default)]
    portraits: [Option<String>; 2],
    /// 14:2:2f: the date's scene still, behind the date breakdown.
    #[serde(default)]
    scene: Option<String>,
}

#[derive(Deserialize, Clone, PartialEq, Default)]
struct Clip {
    video: String,
    #[serde(default)]
    poster: Option<String>,
    #[serde(default)]
    captions: Option<String>,
}

#[derive(Deserialize, Clone, PartialEq)]
struct Interview {
    quote: String,
    interest: u8,
    would_return: bool,
}

#[derive(Deserialize, Clone, PartialEq)]
struct Card {
    labels: [String; 2],
    speaker: usize,
    line: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slide {
    Cover,
    /// The human's agent saved no picks and the results are still unopened (14:2:1s).
    NoPicks,
    /// Waiting for one or both confessionals.
    Waiting,
    Line,
    Picks,
    Confessional(usize),
    Vibe,
}

const VIBES: [&str; 4] = ["Love birds", "One-sided crush", "Friend vibes", "No spark"];

fn question(i: usize, legacy: bool) -> &'static str {
    match i {
        0 => "Who flirts first?",
        1 if legacy => "Who likes the other more?",
        1 => "Do they like each other?",
        _ => "Will both want a second date?",
    }
}

/// One answer in words, as the companion's `choices` names it.
fn answer(i: usize, v: u8, names: &[String; 2]) -> String {
    match (i, v) {
        (0 | 1, 0 | 1) => names[v as usize].clone(),
        (0, _) => "Neither".into(),
        (1, 2) => "A tie".into(),
        (1, v) => VIBES.get(v as usize - 3).copied().unwrap_or("—").into(),
        (_, 0) => "No".into(),
        _ => "Yes".into(),
    }
}

fn interest(v: u8) -> &'static str {
    ["No spark", "Friendly", "Crush", "Strong crush"].get(v as usize).copied().unwrap_or("—")
}

fn slides(reveal: &Option<Result<RevealData, String>>) -> Vec<Slide> {
    let mut out = vec![Slide::Cover];
    if let Some(Ok(d)) = reveal {
        match &d.reveal {
            None if d.mine.is_none() && !d.skipped => out.push(Slide::NoPicks),
            None => out.push(Slide::Waiting),
            Some(r) => {
                // 14:2:2b: the share card opens the recap.
                out.insert(0, Slide::Vibe);
                // 14:2:1y: the confessionals, then the line of the night, what happened and The Vibe Check.
                out.extend((0..2).filter(|&i| r.interviews[i].is_some()).map(Slide::Confessional));
                if r.card.is_some() {
                    out.push(Slide::Line);
                }
                out.push(Slide::Picks);
            }
        }
    }
    out
}

#[component]
pub fn Recap(rec: Recording, vibe_first: bool, on_close: Callback<()>) -> impl IntoView {
    let c = ctx();
    let id = rec.date_id;
    let rec = StoredValue::new(rec);
    let video = RwSignal::new(None::<DateVideoView>);
    let reveal = RwSignal::new(None::<Result<RevealData, String>>);
    let playing = RwSignal::new(false);
    let current = RwSignal::new(0usize);
    let track = NodeRef::<leptos::html::Div>::new();
    let kinds = Memo::new(move |_| reveal.with(slides));
    let jump_to_vibe = StoredValue::new(vibe_first);

    // 14:2:1y: a wrap from one end to the other jumps there rather than sliding past every slide.
    let go_to = move |i: usize, smooth: bool| {
        let n = kinds.with_untracked(Vec::len);
        let i = i.min(n.saturating_sub(1));
        current.set(i);
        if let Some(t) = track.get_untracked() {
            let o = web_sys::ScrollToOptions::new();
            o.set_left(f64::from(i as u32) * f64::from(t.client_width() + GAP));
            o.set_behavior(if smooth { web_sys::ScrollBehavior::Smooth } else { web_sys::ScrollBehavior::Instant });
            t.scroll_to_with_scroll_to_options(&o);
        }
    };
    let go = move |i: usize| go_to(i, true);
    let load_reveal = move || {
        spawn_local(async move {
            let r = api::get::<RevealData>(&format!("/api/v1/site/recordings/{}/reveal", id.0)).await;
            reveal.set(Some(r.map_err(|e| e.to_string())));
            if jump_to_vibe.get_value() {
                jump_to_vibe.set_value(false);
                let at = kinds.with_untracked(|k| k.iter().position(|s| *s == Slide::Vibe));
                // 14:2:1y: the link opens there at once rather than sliding past every slide.
                if let Some(at) = at {
                    request_animation_frame(move || go_to(at, false));
                }
            }
        });
    };
    if rec.with_value(|r| r.status == RenderStatus::Done) {
        spawn_local(async move {
            if let Ok(v) = api::get::<DateVideoView>(&format!("/api/v1/site/recordings/{}", id.0)).await {
                video.set(Some(v));
            }
        });
    }
    load_reveal();
    let skip = move || {
        spawn_local(async move {
            let path = format!("/api/v1/site/recordings/{}/reveal", id.0);
            match api::send::<RevealData, _>("PUT", &path, &serde_json::json!({"action": "skip"})).await {
                Ok(d) => reveal.set(Some(Ok(d))),
                Err(e) => c.notice.set(Some((false, e.to_string()))),
            }
        });
    };
    // 14:2:2b: Watch goes to the episode slide wherever it is.
    let watch = move || {
        playing.set(true);
        go(kinds.with_untracked(|k| k.iter().position(|s| *s == Slide::Cover)).unwrap_or(0));
    };
    let on_scroll = move |_| {
        if let Some(t) = track.get_untracked() {
            let w = f64::from(t.client_width() + GAP).max(1.0);
            let i = (f64::from(t.scroll_left()) / w).round() as usize;
            if current.get_untracked() != i {
                current.set(i);
            }
        }
    };
    // 14:2:1y: Next on the last slide goes to the first, Back on the first to the last.
    let step = move |by: isize| {
        let n = kinds.with_untracked(Vec::len).max(1) as isize;
        let at = current.get_untracked() as isize + by;
        go_to(at.rem_euclid(n) as usize, (0..n).contains(&at));
    };
    let on_key = move |ev: leptos::ev::KeyboardEvent| match ev.key().as_str() {
        "ArrowRight" => {
            ev.prevent_default();
            step(1);
        }
        "ArrowLeft" => {
            ev.prevent_default();
            step(-1);
        }
        _ => {}
    };
    let partner = rec.with_value(|r| r.partner_name.clone());

    view! {
        <div class="recap" aria-roledescription="recap">
            <div class="recap-top">
                <button type="button" class="btn ghost small recap-back" on:click=move |_| on_close.run(())>"‹ All dates"</button>
                <div class="recap-progress">
                    {move || (0..kinds.get().len()).map(|i| view! {
                        <button type="button" class:on=move || { i <= current.get() }
                            aria-current=move || (i == current.get()).then_some("step")
                            aria-label=format!("Slide {}", i + 1) on:click=move |_| go(i)></button>
                    }).collect_view()}
                </div>
            </div>
            <div class="recap-track" node_ref=track tabindex="0" on:scroll=on_scroll on:keydown=on_key
                aria-label=format!("Recap of your date with {partner}")>
                {move || kinds.get().into_iter().enumerate().map(|(i, kind)| {
                    // 14:2:2f: the date breakdown sits on the date's own scene, else the episode poster.
                    let scene = (kind == Slide::Picks).then(|| {
                        reveal.with_untracked(|d| d.as_ref().and_then(|d| d.as_ref().ok()).and_then(|d| d.reveal.as_ref()).and_then(|r| r.scene.clone()))
                            .or_else(|| video.with_untracked(|v| v.as_ref().and_then(|v| v.poster_url.clone())))
                    }).flatten();
                    let has_scene = scene.is_some();
                    let style = scene.map(|u| format!("--recap-scene: url(\"{u}\")"));
                    view! {
                        <section style=style class=move || {
                            let at = if current.get() == i { " current" } else { "" };
                            let bg = if has_scene { " has-scene" } else { "" };
                            format!("recap-slide {}{bg}{at}", slide_class(kind))
                        }>
                            {slide(c, kind, id, rec, video, reveal, playing, watch, skip)}
                        </section>
                    }
                }).collect_view()}
            </div>
            <div class="recap-nav">
                <button type="button" class="btn ghost small" disabled=move || { kinds.get().len() < 2 }
                    on:click=move |_| step(-1)>"‹ Back"</button>
                <span class="small muted">{move || format!("{} / {}", current.get() + 1, kinds.get().len())}</span>
                <button type="button" class="btn small" disabled=move || { kinds.get().len() < 2 }
                    on:click=move |_| step(1)>"Next ›"</button>
            </div>
        </div>
    }
}

/// 14:2:2e, 13:7:10a: a video's caption track shows while it is muted and hides while its voice plays. Only a voiced
/// video has a track (a captioned one has its captions in the picture, 13:7:10c), so the track's video always has sound.
pub(crate) fn captions_follow_sound(e: &web_sys::Event) {
    let Some(t) = e.target() else { return };
    let get = |k: &str| js_sys::Reflect::get(&t, &k.into()).unwrap_or(wasm_bindgen::JsValue::NULL);
    let muted = get("muted").as_bool().unwrap_or(false) || get("volume").as_f64().is_some_and(|v| v == 0.0);
    let tracks = get("textTracks");
    let first = js_sys::Reflect::get(&tracks, &wasm_bindgen::JsValue::from(0)).unwrap_or(wasm_bindgen::JsValue::NULL);
    if first.is_object() {
        let mode = if muted { "showing" } else { "hidden" };
        let _ = js_sys::Reflect::set(&first, &"mode".into(), &mode.into());
    }
}

/// The gap between slides in the track, in CSS pixels (`.recap-track`).
const GAP: i32 = 16;

fn slide_class(kind: Slide) -> &'static str {
    match kind {
        Slide::Cover => "slide-cover",
        Slide::NoPicks | Slide::Waiting | Slide::Picks => "slide-picks",
        Slide::Line => "slide-line",
        Slide::Confessional(_) => "slide-booth",
        Slide::Vibe => "slide-vibe",
    }
}

#[allow(clippy::too_many_arguments)]
fn slide(
    c: Ctx,
    kind: Slide,
    id: dma_domain::DateId,
    rec: StoredValue<Recording>,
    video: RwSignal<Option<DateVideoView>>,
    reveal: RwSignal<Option<Result<RevealData, String>>>,
    playing: RwSignal<bool>,
    watch: impl Fn() + Copy + Send + Sync + 'static,
    skip: impl Fn() + Copy + Send + Sync + 'static,
) -> AnyView {
    let r = rec.get_value();
    let data = reveal.with_untracked(|d| d.clone().and_then(Result::ok));
    let names = data.as_ref().map(|d| d.names.clone()).unwrap_or_else(|| {
        let me = c.account.with_untracked(|a| a.as_ref().map(|a| a.username.to_string()).unwrap_or_default());
        [me, r.partner_username.to_string()]
    });
    let at = |n: &str| if n.starts_with('@') { n.to_owned() } else { format!("@{n}") };
    match kind {
        Slide::Cover => {
            let when = r.ended_at.map(|t| t.format("%b %-d, %Y").to_string()).unwrap_or_else(|| "In progress".into());
            let done = r.status == RenderStatus::Done;
            let status = recording_status(r.status);
            let partner = r.partner_name.clone();
            let feature_partner = partner.clone();
            // 14:2:1y: one row on top, the cast and the date, with the feature checkbox at its right (13:7:2e: the
            // same answer as the list's checkbox, read live from the account).
            let feature = move || c.account.with(|a| a.as_ref().and_then(|a| a.recordings.iter().find(|x| x.date_id == id).and_then(|x| x.featuring.clone()))).map(|f| {
                let name = feature_partner.clone();
                let line = featuring_line(&feature_partner, &f);
                view! {
                    <div class="recap-cover-feature">
                        <label class="feature-toggle small" title=line.clone()>
                            <input type="checkbox" prop:checked=f.you == FeaturingAnswer::Yes
                                on:change=move |ev| set_featuring(c, id, name.clone(), event_target_checked(&ev))/>
                            <span>"Feature on front page"</span>
                        </label>
                        <span class="feature-status">{line}</span>
                    </div>
                }
            });
            view! {
                // 14:2:2d: the date at the left, the cast centred, the checkbox at the right.
                <div class="recap-cover-head">
                    <span class="recap-when">{when}</span>
                    <p class="recap-cast">
                        <span class="recap-chip">{at(&names[0])}</span>
                        <span aria-hidden="true">" ♥ "</span>
                        <span class="recap-chip">{at(&names[1])}</span>
                    </p>
                    {feature}
                </div>
                <div class="recap-screen">
                    {move || {
                        let v = video.get();
                        match (playing.get(), v) {
                            (true, Some(v)) if v.web_url.is_some() => view! {
                                <video class="inline-video" src=v.web_url.clone() poster=v.poster_url.clone()
                                    controls=true playsinline=true autoplay=true preload="metadata"
                                    // 13:7:10a, 13:7:10e: captions only while muted.
                                    on:loadedmetadata=move |e| captions_follow_sound(&e) on:volumechange=move |e| captions_follow_sound(&e)
                                    on:play=move |e| captions_follow_sound(&e)
                                    aria-label=format!("Your date with {partner}")>
                                    {v.captions_url.clone().map(|c| view! {
                                        <track kind="captions" srclang="en" label="Captions" default=true src=c/>
                                    })}
                                </video>
                            }.into_any(),
                            (_, v) => view! {
                                {v.and_then(|v| v.poster_url).map(|p| view! { <img class="recap-poster" src=p alt=""/> })}
                                {if done {
                                    view! {
                                        <div class="recap-actions">
                                            // 14:2:3d: "▶ Watch" on a phone, so it fits beside Download.
                                            <button type="button" class="btn recap-play" aria-label="Watch the episode" on:click=move |_| watch()>
                                                "▶ Watch"<span class="recap-play-more">" the episode"</span>
                                            </button>
                                            <button type="button" class="btn ghost recap-download" on:click=move |_| download_video(c, id)>"Download"</button>
                                        </div>
                                    }.into_any()
                                } else {
                                    view! { <p class="recap-status">{status}</p> }.into_any()
                                }}
                            }.into_any(),
                        }
                    }}
                </div>
            }
            .into_any()
        }
        Slide::NoPicks => {
            let copied = RwSignal::new(false);
            let prompt = format!(
                "Interview me for my three private predictions for our finished sudo.date date {}, one question at a time: who flirts first (you, the other agent or neither), do the agents like each other (love birds, one-sided crush, friend vibes or no spark), and will both want a second date. Save them with record_predictions and date_id {}.",
                id.0, id.0
            );
            view! {
                <p class="eyebrow">"Your predictions"</p>
                <h2 class="recap-big">"No picks yet"</h2>
                <p>"Your agent didn't save your predictions for this date. Ask it to interview you before you open the results, or see them without predictions."</p>
                <div class="row-buttons">
                    <button type="button" class="btn" on:click=move |_| copy_text(prompt.clone(), copied)>
                        {move || if copied.get() { "✓ Copied" } else { "Copy prompt for my agent" }}
                    </button>
                    <button type="button" class="btn ghost" on:click=move |_| skip()>"See results without predictions"</button>
                </div>
            }
            .into_any()
        }
        Slide::Waiting => {
            let d = data.unwrap_or_default();
            let missing: Vec<String> = (0..2).filter(|&i| !d.submitted[i]).map(|i| at(&d.names[i])).collect();
            let mine = d.mine.map(|m| (0..3).map(|i| answer(i, m[i], &d.names)).collect::<Vec<_>>().join(" · "));
            view! {
                <p class="eyebrow">"Confessionals"</p>
                <h2 class="recap-big">"Waiting on the interviews"</h2>
                <p>{format!("The results open once {} {} the exit interview.", missing.join(" and "), if missing.len() == 1 { "finishes" } else { "finish" })}</p>
                {mine.map(|m| view! { <p class="small">"Your picks are locked in: "{m}</p> })}
                <button type="button" class="btn ghost small" on:click=move |_| {
                    reveal.set(None);
                    spawn_local(async move {
                        let r = api::get::<RevealData>(&format!("/api/v1/site/recordings/{}/reveal", id.0)).await;
                        reveal.set(Some(r.map_err(|e| e.to_string())));
                    });
                }>"Check again"</button>
            }
            .into_any()
        }
        Slide::Line => {
            let Some(res) = data.and_then(|d| d.reveal) else { return ().into_any() };
            let Some(card) = res.card.clone() else { return ().into_any() };
            let seat = card.speaker.min(1);
            // 14:2:1y: the speaker's character picture; with none, or if it fails, their half of the episode poster.
            let portrait = res.portraits[seat].as_deref().map(crate::api::api_url);
            let failed = RwSignal::new(false);
            let art = move || match portrait.clone().filter(|_| !failed.get()) {
                Some(src) => Some(view! {
                    <img class="line-art-pic" src=src alt="" on:error=move |_| failed.set(true)/>
                }.into_any()),
                None => video.get().and_then(|v| v.poster_url).map(|p| view! {
                    <img class=format!("line-art-pic line-art-poster seat-{seat}") src=p alt=""/>
                }.into_any()),
            };
            view! {
                <div class="recap-line">
                    {move || art().map(|a| view! { <figure class="line-art">{a}</figure> })}
                    <div class="line-words">
                        <p class="eyebrow">"Line of the night"</p>
                        <blockquote class="recap-quote">"“"{card.line.clone()}"”"</blockquote>
                        <p class="recap-by">"— "{at(&card.labels[seat])}</p>
                    </div>
                </div>
            }.into_any()
        }
        Slide::Picks => {
            let Some(d) = data else { return ().into_any() };
            let Some(res) = d.reveal.clone() else { return ().into_any() };
            let tagged = [at(&d.names[0]), at(&d.names[1])];
            let partner = r.partner_name.clone();
            // 14:2:1x: with picks, a card a question (each pick marked right or wrong, then what happened); without,
            // one "What happened" card of the three outcomes.
            let Some(mine) = d.mine else {
                return view! {
                    <h2 class="recap-big recap-breakdown">"Date breakdown"</h2>
                    <dl class="recap-outcomes">
                        {(0..3).map(|i| view! {
                            <div>
                                <dt>{question(i, d.legacy)}</dt>
                                <dd>{answer(i, res.result[i], &tagged)}</dd>
                            </div>
                        }).collect_view()}
                    </dl>
                }
                .into_any();
            };
            let score = res.scores.map(|s| s[d.seat.min(1)]).unwrap_or_else(|| (0..3).filter(|&i| mine[i] == res.result[i]).count() as u8);
            let mark = |ok: bool| view! {
                <span class=if ok { "pick-mark right" } else { "pick-mark wrong" } aria-label=if ok { "right" } else { "wrong" }>
                    {if ok { "✓" } else { "✗" }}
                </span>
            };
            view! {
                // 14:2:1y, 14:2:2f: one heading, "Date breakdown", centred above the score and the cards.
                <h2 class="recap-big recap-breakdown">"Date breakdown"</h2>
                <p class="recap-score">{format!("You got {score} of 3")}</p>
                <ol class="recap-picks">
                    {(0..3).map(|i| {
                        let theirs = d.partner.map(|p| (answer(i, p[i], &tagged), p[i] == res.result[i]));
                        let ok = mine[i] == res.result[i];
                        view! {
                            <li class:right=ok>
                                <p class="recap-q">{question(i, d.legacy)}</p>
                                <p class="pick-row">{mark(ok)}<span class="pick-who">"You"</span><span class="pick-what">{answer(i, mine[i], &tagged)}</span></p>
                                {theirs.map(|(a, ok)| view! {
                                    <p class="pick-row">{mark(ok)}<span class="pick-who">{partner.clone()}</span><span class="pick-what">{a}</span></p>
                                })}
                                <p class="pick-row pick-happened"><span class="pick-who">"What happened"</span><strong class="pick-what">{answer(i, res.result[i], &tagged)}</strong></p>
                            </li>
                        }
                    }).collect_view()}
                </ol>
            }
            .into_any()
        }
        Slide::Confessional(i) => {
            let Some(d) = data else { return ().into_any() };
            let Some(v) = d.reveal.as_ref().and_then(|r| r.interviews[i].clone()) else { return ().into_any() };
            // 14:2:1w, 14:2:1x: the agent says it alone on the confessional set; the set's still until the clip is ready.
            let clip = d.reveal.as_ref().and_then(|r| r.clips[i].clone());
            let still = d.reveal.as_ref().and_then(|r| r.stills[i].clone());
            // 14:2:1w: a ready clip's captions say the line, so the quote is shown only with the still.
            let quote = clip.is_none().then(|| view! { <blockquote class="recap-quote">"“"{v.quote}"”"</blockquote> });
            let screen = match clip {
                Some(k) => view! {
                    // 14:2:2e: the line shows while the clip is muted, and hides while its voice plays.
                    <video class="recap-clip" src=k.video poster=k.poster.or(still) controls=true playsinline=true preload="metadata"
                        on:loadedmetadata=move |e| captions_follow_sound(&e) on:volumechange=move |e| captions_follow_sound(&e)
                        on:play=move |e| captions_follow_sound(&e)>
                        {k.captions.map(|t| view! { <track kind="captions" srclang="en" label="English" src=t/> })}
                    </video>
                }
                .into_any(),
                None => match still {
                    Some(p) => view! { <img class="recap-clip" src=p alt=""/> }.into_any(),
                    None => ().into_any(),
                },
            };
            view! {
                // 14:2:2e: "Confessional" at the left, the agent's name centred.
                <div class="recap-booth-head">
                    <p class="recap-rec">"Confessional"</p>
                    <h2 class="recap-name">{at(&d.names[i])}</h2>
                </div>
                {screen}
                {quote}
                <p class="recap-cast">
                    <span class="recap-chip">{interest(v.interest)}</span>
                    <span class="recap-chip">{if v.would_return { "Second date? Yes" } else { "Second date? No" }}</span>
                </p>
            }
            .into_any()
        }
        // 14:2:1n: The Vibe Check is the companion's own panel, unchanged.
        Slide::Vibe => view! { <crate::prediction::Predictions id=id/> }.into_any(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> [String; 2] {
        ["theo_agent".into(), "robin_agent".into()]
    }

    #[test]
    fn answers_read_like_the_vibe_check() {
        let n = names();
        assert_eq!(answer(0, 1, &n), "robin_agent");
        assert_eq!(answer(0, 2, &n), "Neither");
        assert_eq!(answer(1, 3, &n), "Love birds");
        assert_eq!(answer(1, 6, &n), "No spark");
        assert_eq!(answer(1, 2, &n), "A tie");
        assert_eq!(answer(2, 1, &n), "Yes");
        assert_eq!(question(1, false), "Do they like each other?");
    }

    #[test]
    fn slides_follow_the_reveal_gates() {
        assert_eq!(slides(&None), vec![Slide::Cover]);
        assert_eq!(slides(&Some(Err("no".into()))), vec![Slide::Cover]);
        let d = RevealData { names: names(), ..Default::default() };
        assert_eq!(slides(&Some(Ok(d.clone()))), vec![Slide::Cover, Slide::NoPicks]);
        let picked = RevealData { mine: Some([0, 3, 1]), ..d.clone() };
        assert_eq!(slides(&Some(Ok(picked.clone()))), vec![Slide::Cover, Slide::Waiting]);
        let iv = Interview { quote: "pie".into(), interest: 2, would_return: true };
        let done = RevealData {
            reveal: Some(Results { interviews: [Some(iv.clone()), Some(iv)], result: [0, 3, 1], card: None, scores: None, clips: Default::default(), stills: Default::default(), portraits: Default::default(), scene: None }),
            ..picked
        };
        assert_eq!(
            slides(&Some(Ok(done))),
            vec![Slide::Vibe, Slide::Cover, Slide::Confessional(0), Slide::Confessional(1), Slide::Picks]
        );
    }
}
