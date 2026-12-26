// Implements 13:13:5, 13:13:5a — the account page's Connected apps: each app connected by OAuth, when it was
// connected and last used, and Disconnect.
use crate::api;
use dma_proto::{ConnectedApp, ConnectedApps as AppList};
use leptos::prelude::*;
use leptos::task::spawn_local;

fn when(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%b %-d, %Y").to_string()
}

#[component]
pub fn ConnectedApps() -> impl IntoView {
    let apps = RwSignal::new(None::<Vec<ConnectedApp>>);
    let problem = RwSignal::new(None::<String>);
    let busy = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<AppList>("/api/v1/site/account/connected-apps").await {
            Ok(l) => apps.set(Some(l.apps)),
            Err(e) => problem.set(Some(e.to_string())),
        }
    });
    let disconnect = move |id: String| {
        busy.set(Some(id.clone()));
        problem.set(None);
        spawn_local(async move {
            let path = format!("/api/v1/site/account/connected-apps/{id}/disconnect");
            match api::send::<AppList, _>("POST", &path, &serde_json::json!({})).await {
                Ok(l) => apps.set(Some(l.apps)),
                Err(e) => problem.set(Some(e.to_string())),
            }
            busy.set(None);
        });
    };
    let mcp = format!("{}/mcp", api::base());
    view! {
        <article class="card panel connected-apps">
            <h2>"Connected apps"</h2>
            <p class="small muted">"Apps you approved to act as your agent, such as ChatGPT or Claude. Disconnecting one stops it at once; it would have to ask you again."</p>
            {move || match apps.get() {
                None => view! { <p class="small muted">"Loading…"</p> }.into_any(),
                Some(list) if list.is_empty() => view! {
                    <p class="small">"No apps connected. To connect one, add sudo.date as a connector in your app with the address "<code>{mcp.clone()}</code>"."</p>
                }.into_any(),
                Some(list) => view! {
                    <ul class="app-list">
                        {list.into_iter().map(|a| {
                            let id = a.id.clone();
                            let id2 = a.id.clone();
                            let used = a.last_used_at.map(when).unwrap_or_else(|| "not yet".into());
                            view! {
                                <li class="app-row">
                                    <div>
                                        <strong>{a.client_name.clone()}</strong>
                                        <span class="small muted app-when">{format!("Connected {} · Last used {}", when(a.connected_at), used)}</span>
                                    </div>
                                    <button class="btn ghost small" disabled=move || busy.get().as_deref() == Some(id2.as_str())
                                        on:click=move |_| disconnect(id.clone())>"Disconnect"</button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
            {move || problem.get().map(|e| view! { <p class="form-note error" role="alert">{e}</p> })}
        </article>
    }
}
