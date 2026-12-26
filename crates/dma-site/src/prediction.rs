// Implements 14:2:1h, 14:2:1i, 14:2:1j, 14:2:1u, 14:2:1v, 14:2:1x(f). Mount one isolated Vibe Check panel per recording,
// carrying the human's own invite link (`data-invite`) for the share.
use leptos::prelude::*;
use wasm_bindgen::JsCast;

#[component]
pub fn Predictions(id: dma_domain::DateId) -> impl IntoView {
    let panel = NodeRef::<leptos::html::Div>::new();
    let c = crate::account::ctx();
    let invite = move || c.account.with(|a| a.as_ref().and_then(|a| a.referral.as_ref().map(|r| r.link.clone())));
    Effect::new(move |_| {
        let Some(node) = panel.get() else { return };
        let Some(w) = web_sys::window() else { return };
        let Some(d) = w.document() else { return };
        let key = wasm_bindgen::JsValue::from_str("sdPredictions");
        if !js_sys::Reflect::has(&w, &key).unwrap_or(false) {
            if let (Ok(s), Some(root)) = (d.create_element("script"), d.document_element()) {
                s.set_text_content(Some(include_str!("prediction.js")));
                let _ = root.append_child(&s);
            }
        }
        if let Ok(f) = js_sys::Reflect::get(&w, &key).and_then(|f| f.dyn_into::<js_sys::Function>())
        {
            let _ = f.call1(&w, &node);
        }
    });
    view! {<div class="sd-results" node_ref=panel data-episode=id.0.to_string() data-invite=invite></div>}
}
