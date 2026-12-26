// Implements 13:7:11d — the administrators' waitlist page: the count, a search, the list newest first, the file and
// removal with a confirm. Whoever the server does not answer as an administrator sees the ordinary not-found view.
use crate::api::{self, ApiError};
use chrono::{DateTime, Utc};
use dma_proto::{AdminWaitlist, AdminWaitlistEntry, AdminWaitlistRemove, AdminWaitlistRemoved};
use leptos::prelude::*;
use leptos::task::spawn_local;
use crate::NotFound;

const LIST: &str = "/api/v1/site/admin/waitlist";
const FILE: &str = "/api/v1/site/admin/waitlist.csv";
const REMOVE: &str = "/api/v1/site/admin/waitlist/remove";

/// Whether an address is shown for the search `q`: case ignored, an empty search shows all.
pub fn matches(email: &str, q: &str) -> bool {
    let q = q.trim().to_lowercase();
    q.is_empty() || email.to_lowercase().contains(&q)
}

/// The joined column: `YYYY-MM-DD HH:MM UTC`.
pub fn joined(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// "1 person", "12 people".
pub fn people(n: u32) -> String {
    if n == 1 { "1 person".into() } else { format!("{n} people") }
}

#[derive(Clone, PartialEq)]
enum State {
    Loading,
    Absent,
    Ready,
    Failed(String),
}

#[component]
pub fn AdminWaitlistPage() -> impl IntoView {
    let state = RwSignal::new(State::Loading);
    let entries = RwSignal::new(Vec::<AdminWaitlistEntry>::new());
    let count = RwSignal::new(0u32);
    let query = RwSignal::new(String::new());
    let notice = RwSignal::new(None::<(bool, String)>);
    let removing = RwSignal::new(None::<String>);
    let downloading = RwSignal::new(false);

    let load = move || {
        spawn_local(async move {
            match api::get_unless_absent::<AdminWaitlist>(LIST).await {
                Ok(Some(w)) => {
                    count.set(w.count);
                    entries.set(w.entries);
                    state.set(State::Ready);
                }
                // 13:7:11a: the server answers a stranger as for a path that does not exist.
                Ok(None) | Err(ApiError::SignedOut(_)) => state.set(State::Absent),
                Err(ApiError::Other(m)) => state.set(State::Failed(m)),
            }
        });
    };
    load();

    let remove = move |email: String| {
        let asked = web_sys::window()
            .and_then(|w| w.confirm_with_message(&format!("Remove {email} from the waitlist?")).ok())
            .unwrap_or(false);
        if !asked {
            return;
        }
        removing.set(Some(email.clone()));
        spawn_local(async move {
            let body = AdminWaitlistRemove { email: email.clone() };
            match api::send::<AdminWaitlistRemoved, _>("POST", REMOVE, &body).await {
                Ok(r) => {
                    let m = if r.removed { format!("Removed {email}.") } else { format!("{email} was not on the list any more.") };
                    notice.set(Some((true, m)));
                    load();
                }
                Err(e) => notice.set(Some((false, e.to_string()))),
            }
            removing.set(None);
        });
    };

    let download = move |_| {
        downloading.set(true);
        spawn_local(async move {
            if let Err(e) = api::download(FILE, "sudo-date-waitlist.csv").await {
                notice.set(Some((false, e.to_string())));
            }
            downloading.set(false);
        });
    };

    let shown = move || {
        let q = query.get();
        entries.with(|v| v.iter().filter(|e| matches(&e.email, &q)).cloned().collect::<Vec<_>>())
    };

    move || match state.get() {
        State::Loading => view! { <section class="wrap admin"><p class="card center">"Opening the waitlist…"</p></section> }.into_any(),
        State::Absent => view! { <NotFound/> }.into_any(),
        State::Failed(m) => view! { <section class="wrap admin"><p class="card center error">{m}</p></section> }.into_any(),
        State::Ready => view! {
            <section class="wrap admin">
                <div class="account-head">
                    <div>
                        <p class="eyebrow">"Admin"</p>
                        <h1>"Waitlist"</h1>
                        <p class="muted admin-count">{move || format!("{} on the waitlist", people(count.get()))}</p>
                    </div>
                    <button class="btn small" disabled=move || downloading.get() on:click=download>"Download CSV"</button>
                </div>
                {move || notice.get().map(|(ok, m)| view! {
                    <p class=if ok { "notice ok" } else { "notice error" } on:click=move |_| notice.set(None)>{m}</p>
                })}
                <article class="card admin-list">
                    <input class="admin-search" type="search" placeholder="Search addresses" aria-label="Search addresses"
                        autocomplete="off" prop:value=move || query.get() on:input=move |ev| query.set(event_target_value(&ev))/>
                    <table class="admin-table">
                        <thead><tr><th>"Email"</th><th>"Joined"</th><th><span class="sr-only">"Remove"</span></th></tr></thead>
                        <tbody>
                            {move || shown().into_iter().map(|e| {
                                let email = e.email.clone();
                                let busy_email = e.email.clone();
                                view! {
                                    <tr>
                                        <td class="admin-email">{e.email.clone()}</td>
                                        <td class="admin-joined">{joined(e.joined_at)}</td>
                                        <td class="admin-actions">
                                            <button class="btn ghost small"
                                                disabled=move || removing.with(|r| r.as_deref() == Some(busy_email.as_str()))
                                                on:click=move |_| remove(email.clone())>"Remove"</button>
                                        </td>
                                    </tr>
                                }
                            }).collect_view()}
                        </tbody>
                    </table>
                    {move || shown().is_empty().then(|| view! {
                        <p class="muted center admin-empty">{if count.get() == 0 { "Nobody is on the waitlist yet." } else { "No address matches." }}</p>
                    })}
                </article>
            </section>
        }.into_any(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ignores_case_and_spaces() {
        assert!(matches("Ada@Example.com", ""));
        assert!(matches("ada@example.com", "  EXAMPLE "));
        assert!(!matches("ada@example.com", "bram"));
    }

    #[test]
    fn dates_and_counts_read_plainly() {
        let at = DateTime::parse_from_rfc3339("2026-12-11T09:05:59Z").unwrap().with_timezone(&Utc);
        assert_eq!(joined(at), "2026-12-11 09:05 UTC");
        assert_eq!(people(1), "1 person");
        assert_eq!(people(0), "0 people");
        assert_eq!(people(12), "12 people");
    }
}
