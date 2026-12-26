// Implements 13:7:11, 13:7:11a, 13:7:11b — the site's admin routes: who is an administrator (`DMA_ADMIN_HUMAN_IDS`),
// the check every call makes before anything else, and the waitlist's list, file and removal. To anyone who is not an
// administrator every route, whatever the method or body, is an unknown API path's 404 (13:1:1d).
use crate::*;
use axum::body::Bytes;
use axum::http::{Method, Uri, header};
use axum::routing::any;

/// `DMA_ADMIN_HUMAN_IDS`, parsed (13:7:11a).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdminList {
    ids: Vec<HumanId>,
}

impl AdminList {
    pub fn from_env() -> Self {
        Self::parse(&std::env::var("DMA_ADMIN_HUMAN_IDS").unwrap_or_default())
    }
    /// Human ids separated by `;`, `,` or spaces; anything that is not a UUID (or is the nil one) is ignored.
    pub fn parse(raw: &str) -> Self {
        let ids = raw
            .split(|c: char| c == ';' || c == ',' || c.is_whitespace())
            .filter_map(|e| uuid::Uuid::parse_str(e.trim()).ok())
            .filter(|u| !u.is_nil())
            .map(HumanId)
            .collect();
        Self { ids }
    }
    pub fn of(ids: impl IntoIterator<Item = HumanId>) -> Self {
        Self { ids: ids.into_iter().collect() }
    }
    pub fn contains(&self, h: HumanId) -> bool {
        self.ids.contains(&h)
    }
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

/// The administrator making this call, or `None`: no site session, an unknown or expired one, any `Authorization`
/// header (an agent's key is never an administrator), or a human not listed (13:7:11a).
pub async fn require(s: &AppState, h: &HeaderMap) -> Option<HumanId> {
    if s.admins.is_empty() || h.contains_key(header::AUTHORIZATION) {
        return None;
    }
    let token = crate::auth::human_token(h)?;
    let human = db::session_human(s, &token).await.ok()?;
    s.admins.contains(human).then_some(human)
}

/// Whether this call is an administrator's (13:7:11a): the shared check for every admin-only route. A route that
/// must stay hidden answers `false` with `api_not_found`, as the waitlist routes do.
pub async fn is_admin(s: &AppState, h: &HeaderMap) -> bool {
    require(s, h).await.is_some()
}

fn origin(s: &AppState) -> String {
    s.public_origin.trim_end_matches('/').to_string()
}

/// Exactly what an unknown API path answers (13:1:1d).
async fn absent(s: &AppState, uri: Uri) -> Response {
    crate::api_not_found(origin(s), uri).await
}

fn no_store(r: impl IntoResponse) -> Response {
    let mut r = r.into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    r
}

async fn entries(s: &AppState) -> Result<Vec<AdminWaitlistEntry>> {
    let mut all = crate::waitlist::all(&*s.store).await?;
    all.reverse();
    Ok(all.into_iter().map(|r| AdminWaitlistEntry { email: r.email, joined_at: r.created_at }).collect())
}

/// `GET /api/v1/site/admin/waitlist`: the list, newest first (13:7:11b).
async fn list(State(s): State<AppState>, method: Method, uri: Uri, h: HeaderMap) -> Response {
    if require(&s, &h).await.is_none() {
        return absent(&s, uri).await;
    }
    if method != Method::GET {
        return no_store(crate::api_wrong_method(origin(&s), uri).await);
    }
    match entries(&s).await {
        Ok(entries) => no_store(Json(AdminWaitlist { count: entries.len() as u32, entries })),
        Err(e) => no_store(e),
    }
}

/// `GET /api/v1/site/admin/waitlist.csv`: the list as a file to save (13:7:11b, 13:7:11c).
async fn file(State(s): State<AppState>, method: Method, uri: Uri, h: HeaderMap) -> Response {
    if require(&s, &h).await.is_none() {
        return absent(&s, uri).await;
    }
    if method != Method::GET {
        return no_store(crate::api_wrong_method(origin(&s), uri).await);
    }
    match entries(&s).await {
        Ok(entries) => {
            let name = format!("sudo-date-waitlist-{}.csv", Utc::now().format("%Y-%m-%d"));
            no_store((
                [
                    (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
                    (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
                ],
                crate::waitlist::csv(&entries),
            ))
        }
        Err(e) => no_store(e),
    }
}

/// `POST /api/v1/site/admin/waitlist/remove` (`{email}`): the CLI's removal (13:7:11b). The body is read only after
/// the check, so a stranger's malformed body still gets the 404.
async fn remove(State(s): State<AppState>, method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Response {
    let Some(admin) = require(&s, &h).await else {
        return absent(&s, uri).await;
    };
    if method != Method::POST {
        return no_store(crate::api_wrong_method(origin(&s), uri).await);
    }
    let Ok(req) = serde_json::from_slice::<AdminWaitlistRemove>(&body) else {
        return no_store(ApiError::bad("send {\"email\": \"...\"}"));
    };
    let result = async {
        let removed = crate::waitlist::remove(&*s.store, &req.email).await?;
        let count = crate::waitlist::all(&*s.store).await?.len() as u32;
        Ok::<_, ApiError>(AdminWaitlistRemoved { removed, count })
    }
    .await;
    match result {
        Ok(r) => {
            tracing::info!(admin = %admin.0, removed = r.removed, "admin removed a waitlist entry");
            no_store(Json(r))
        }
        Err(e) => no_store(e),
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/site/admin/waitlist", any(list))
        .route("/api/v1/site/admin/waitlist.csv", any(file))
        .route("/api/v1/site/admin/waitlist/remove", any(remove))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_takes_uuids_and_ignores_the_rest() {
        let first = "aaaaaaaa-1111-4111-8111-111111111111";
        let other = "bbbbbbbb-2222-4222-8222-222222222222";
        let l = AdminList::parse(&format!(" {first};{other}, not-a-uuid 00000000-0000-0000-0000-000000000000 "));
        assert!(l.contains(HumanId(uuid::Uuid::parse_str(first).unwrap())));
        assert!(l.contains(HumanId(uuid::Uuid::parse_str(other).unwrap())));
        assert!(!l.contains(HumanId(uuid::Uuid::nil())));
        assert_eq!(l.ids.len(), 2);
        assert!(AdminList::parse("").is_empty());
        assert!(AdminList::parse("  ; ,").is_empty());
    }
}
