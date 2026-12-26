// Implements 13:7:1, 13:7:1k — a page left open notices a newer build of the site: the landing page, terms and
// privacy reload, and every other page offers a Reload bar, so nothing typed or playing is lost.
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::{cell::Cell, rc::Rc};
use wasm_bindgen::{JsCast, prelude::Closure};

/// How often a shown page checks (13:7:1k).
const EVERY_MS: u32 = 10 * 60 * 1000;
/// The least time between two checks when a tab is shown again.
const AGAIN_MS: f64 = 60.0 * 1000.0;

/// The name of the WebAssembly file a shell names (`dma-site-{hash}_bg.wasm`), if any.
pub fn wasm_name(html: &str) -> Option<&str> {
    let end = html.find("_bg.wasm")? + "_bg.wasm".len();
    let start = html[..end].rfind(['/', '"', '\'']).map_or(0, |i| i + 1);
    Some(&html[start..end])
}

/// The WebAssembly file this page started from, read from its own document.
fn running() -> Option<String> {
    let doc = web_sys::window()?.document()?;
    let html = doc.document_element()?.outer_html();
    wasm_name(&html).map(String::from)
}

/// The WebAssembly file the site serves now, or `None` when it could not be asked.
async fn served() -> Option<String> {
    let r = gloo_net::http::Request::get(&format!("{}/", crate::api::base()))
        .cache(web_sys::RequestCache::NoStore)
        .send()
        .await
        .ok()?;
    if !r.ok() {
        return None;
    }
    wasm_name(&r.text().await.ok()?).map(String::from)
}

/// Pages that hold nothing typed or playing, which reload at once (13:7:1k).
fn reloads_at_once(path: &str) -> bool {
    matches!(path.trim_end_matches('/'), "" | "/terms" | "/privacy")
}

fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// Watches for a newer build; mounts the Reload bar for pages that do not reload on their own.
#[component]
pub fn Fresh() -> impl IntoView {
    let updated = RwSignal::new(false);
    // 13:7:1a: the desktop app's window is not served by the site.
    let desktop = option_env!("DMA_API_BASE").is_some_and(|b| !b.is_empty());
    if let (false, Some(mine)) = (desktop, running()) {
        let mine = Rc::new(mine);
        let last = Rc::new(Cell::new(now_ms()));
        let busy = Rc::new(Cell::new(false));
        let check = {
            let (mine, last, busy) = (mine.clone(), last.clone(), busy.clone());
            move || {
                if busy.get() || updated.get_untracked() {
                    return;
                }
                busy.set(true);
                last.set(now_ms());
                let (mine, busy) = (mine.clone(), busy.clone());
                spawn_local(async move {
                    if let Some(theirs) = served().await
                        && theirs != *mine
                    {
                        let w = web_sys::window();
                        let path = w.as_ref().and_then(|w| w.location().pathname().ok()).unwrap_or_default();
                        if reloads_at_once(&path) {
                            if let Some(w) = w {
                                let _ = w.location().reload();
                            }
                        } else {
                            let _ = updated.try_set(true);
                        }
                    }
                    busy.set(false);
                });
            }
        };
        let shown = || web_sys::window().and_then(|w| w.document()).is_some_and(|d| !d.hidden());
        {
            let check = check.clone();
            spawn_local(async move {
                loop {
                    gloo_timers::future::TimeoutFuture::new(EVERY_MS).await;
                    if shown() {
                        check();
                    }
                }
            });
        }
        if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
            let on_show = Closure::<dyn FnMut()>::new(move || {
                if shown() && now_ms() - last.get() >= AGAIN_MS {
                    check();
                }
            });
            let _ = doc.add_event_listener_with_callback("visibilitychange", on_show.as_ref().unchecked_ref());
            on_show.forget();
        }
    }
    view! {
        <Show when=move || updated.get()>
            <div class="update-bar" role="status">
                <span>"sudo.date has been updated."</span>
                <button class="btn small" on:click=|_| {
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().reload();
                    }
                }>"Reload"</button>
            </div>
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wasm_name_is_read_from_the_shell() {
        let shell = r#"<script type="module">const wasm = await init({ module_or_path: '/dma-site-6dfd6e7aaa87361c_bg.wasm' });</script>
<link rel="preload" href="/dma-site-6dfd6e7aaa87361c_bg.wasm" crossorigin="anonymous">"#;
        assert_eq!(wasm_name(shell), Some("dma-site-6dfd6e7aaa87361c_bg.wasm"));
        assert_eq!(wasm_name(r#"href="dma-site-1_bg.wasm""#), Some("dma-site-1_bg.wasm"));
        assert_eq!(wasm_name("<html>no app</html>"), None);
    }

    #[test]
    fn only_pages_without_typing_or_playing_reload_at_once() {
        for p in ["/", "", "/terms", "/privacy/"] {
            assert!(reloads_at_once(p), "{p}");
        }
        for p in ["/account", "/oauth/consent", "/device", "/admin/waitlist", "/watch/t", "/live/x"] {
            assert!(!reloads_at_once(p), "{p}");
        }
    }
}
