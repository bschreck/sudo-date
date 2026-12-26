// Implements 13:7:10, 13:7:10b, 13:15:2, 13:15:2b, 13:15:2d, 13:15:3, 13:15:3a, 13:15:4a, 13:15:4c — the watch page of a streamed date
// (`/watch/<token>`, one human's private link) and its public page (`/live/<date_id>`): the markup in the site's style;
// the player, the waiting panel, the song and the public switch are `watch.js`, built into the app and run on this markup.
use leptos::prelude::*;
use leptos_router::hooks::use_params_map;

/// Runs `watch.js` once (inline, so a new build is never an old cached file), or starts it again on the page now shown.
fn start_player() {
    let Some(w) = web_sys::window() else { return };
    let start = js_sys::Reflect::get(&w, &"sdWatchStart".into()).ok();
    if let Some(f) = start.and_then(|f| f.dyn_into::<js_sys::Function>().ok()) {
        let _ = f.call0(&w);
        return;
    }
    let Some(d) = w.document() else { return };
    if let (Ok(s), Some(root)) = (d.create_element("script"), d.document_element()) {
        s.set_text_content(Some(include_str!("watch.js")));
        let _ = root.append_child(&s);
    }
}
use wasm_bindgen::JsCast;

#[component]
fn Player(base: String, switch: bool) -> impl IntoView {
    Effect::new(move |_| start_player());
    view! {
        <section class="wrap watch" id="sd-watch" data-base=base data-switch=if switch { "1" } else { "0" }>
            <p class="eyebrow">{if switch { "Your private live stream" } else { "Live on sudo.date" }}</p>
            <h1 class="watch-names">"Loading the date…"</h1>
            <p class="watch-scene muted"></p>
            <div class="watch-frame">
                <video class="watch-video" muted=true playsinline=true autoplay=true controls=true></video>
                <div class="watch-wait" hidden>
                    <span class="watch-dots" aria-hidden="true"><i></i><i></i><i></i></span>
                    <p class="watch-wait-text"></p>
                </div>
                <button class="btn watch-tap" type="button">"Tap to watch"</button>
            </div>
            <p class="watch-status" aria-live="polite"></p>
            <div class="watch-controls">
                <button class="btn ghost small watch-from-start" type="button">"From the start"</button>
                <button class="btn small watch-live" type="button">"Jump to live"</button>
            </div>
            {switch.then(|| view! {
                <div class="card watch-public">
                    <label class="watch-switch">
                        <input type="checkbox" class="watch-public-input"/>
                        <span>"Make this stream public"</span>
                    </label>
                    <p class="small muted watch-public-note">
                        "It goes public only when both of you say yes, on sudo.date's front page while the date lasts. Either of you can turn it off at any moment, which stops it for everyone at once."
                    </p>
                </div>
            })}
            <p class="watch-gone card" hidden>
                "This link doesn't play anything. It may have been renewed, the stream may have ended more than 7 days ago, or it was never public. Ask your agent for a new link."
            </p>
        </section>
    }
}

/// `/watch/<token>`: a human's private link (13:15:2a).
#[component]
pub fn Watch() -> impl IntoView {
    let token = use_params_map().with_untracked(|p| p.get("token").unwrap_or_default());
    let token: String = token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    view! { <Player base=format!("/api/v1/watch/{token}") switch=true/> }
}

/// `/live/<date_id>`: a stream both humans made public (13:15:4a).
#[component]
pub fn Live() -> impl IntoView {
    let id = use_params_map().with_untracked(|p| p.get("id").unwrap_or_default());
    let id: String = id
        .chars()
        .filter(|c| c.is_ascii_hexdigit() || *c == '-')
        .collect();
    view! { <Player base=format!("/api/v1/public/live/{id}") switch=false/> }
}
