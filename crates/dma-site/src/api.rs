// Implements 13:7:1a, 13:7:3a, 13:7:1j, 13:7:11d — calls to the site API on the same origin (or DMA_API_BASE).
use gloo_net::http::{Request, RequestBuilder};
use serde::{Serialize, de::DeserializeOwned};

const SESSION_KEY: &str = "dma_site_session";

pub fn base() -> String {
    match option_env!("DMA_API_BASE") {
        Some(b) if !b.is_empty() => b.trim_end_matches('/').to_string(),
        _ => web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .unwrap_or_default(),
    }
}
/// A link the API gave as a path on its own origin, made absolute against it, so it also loads in the desktop app,
/// whose pages are not served from the API's origin (13:7:1a, 13:7:13b, 14:2:1y); a full URL is kept as it is.
pub fn api_url(p: &str) -> String {
    if p.starts_with('/') { format!("{}{p}", base()) } else { p.to_string() }
}
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}
/// This tab's `sessionStorage` (13:7:1b keeps the invite code there and nowhere else).
pub fn tab_get(key: &str) -> Option<String> {
    web_sys::window()?.session_storage().ok()??.get_item(key).ok()?
}
pub fn tab_set(key: &str, value: Option<&str>) {
    if let Some(s) = web_sys::window().and_then(|w| w.session_storage().ok().flatten()) {
        let _ = match value {
            Some(v) => s.set_item(key, v),
            None => s.remove_item(key),
        };
    }
}
/// This tab's invite code (13:7:1b).
pub const INVITE_KEY: &str = "sd_invite";
/// The invite code saved for other tabs of this browser, `{code, at}` (13:7:1j).
pub const SAVED_INVITE_KEY: &str = "sd_invite_saved";
/// How long a saved invite code is offered to other tabs (13:7:1j).
pub const SAVED_INVITE_MS: f64 = 7.0 * 24.0 * 3600.0 * 1000.0;

/// The code in a saved invite `raw` when it is younger than 7 days at `now_ms` and of the site's shape (13:7:1j).
pub fn saved_invite_code(raw: &str, now_ms: f64) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let at = v["at"].as_f64()?;
    if !(0.0..SAVED_INVITE_MS).contains(&(now_ms - at)) {
        return None;
    }
    dma_proto::site::clean_invite_code(v["code"].as_str()?)
}
/// The saved form of `code` at `now_ms` (13:7:1j).
pub fn saved_invite_value(code: &str, now_ms: f64) -> String {
    serde_json::json!({"code": code, "at": now_ms}).to_string()
}
/// Keeps an accepted invite code for this tab and, for 7 days, for other tabs of this browser (13:7:1j).
pub fn remember_invite(code: &str) {
    tab_set(INVITE_KEY, Some(code));
    if let Some(s) = storage() {
        let _ = s.set_item(SAVED_INVITE_KEY, &saved_invite_value(code, js_sys::Date::now()));
    }
}
/// This tab's invite code, else one saved in this browser in the last 7 days (an older one is removed) (13:7:1j).
pub fn remembered_invite() -> Option<String> {
    if let Some(c) = tab_get(INVITE_KEY).as_deref().and_then(dma_proto::site::clean_invite_code) {
        return Some(c);
    }
    let s = storage()?;
    let raw = s.get_item(SAVED_INVITE_KEY).ok()??;
    let code = saved_invite_code(&raw, js_sys::Date::now());
    if code.is_none() {
        let _ = s.remove_item(SAVED_INVITE_KEY);
    }
    code
}
/// Forgets the invite code in this tab and in this browser (13:7:1j).
pub fn forget_invite() {
    tab_set(INVITE_KEY, None);
    if let Some(s) = storage() {
        let _ = s.remove_item(SAVED_INVITE_KEY);
    }
}
pub fn session() -> Option<String> {
    storage()?.get_item(SESSION_KEY).ok()?
}
pub fn set_session(token: Option<&str>) {
    if let Some(s) = storage() {
        let _ = match token {
            Some(t) => s.set_item(SESSION_KEY, t),
            None => s.remove_item(SESSION_KEY),
        };
    }
}
fn with_session(r: RequestBuilder) -> RequestBuilder {
    match session() {
        Some(t) => r.header("x-human-session", &t),
        None => r,
    }
}
async fn finish<T: DeserializeOwned>(r: gloo_net::http::Response) -> Result<T, ApiError> {
    if r.ok() {
        return r.json::<T>().await.map_err(|e| ApiError::Other(e.to_string()));
    }
    let status = r.status();
    let message = r
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("request failed ({status})"));
    Err(if status == 401 {
        ApiError::SignedOut(message)
    } else {
        ApiError::Other(message)
    })
}
#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    SignedOut(String),
    Other(String),
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::SignedOut(m) | ApiError::Other(m) => f.write_str(m),
        }
    }
}
pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    let r = with_session(Request::get(&format!("{}{path}", base())))
        .send()
        .await
        .map_err(unreachable)?;
    finish(r).await
}

/// A GET whose 404 is an answer, not an error: `None` (13:7:11d, where a stranger is told the page does not exist).
pub async fn get_unless_absent<T: DeserializeOwned>(path: &str) -> Result<Option<T>, ApiError> {
    let r = with_session(Request::get(&format!("{}{path}", base())))
        .send()
        .await
        .map_err(unreachable)?;
    if r.status() == 404 {
        return Ok(None);
    }
    finish(r).await.map(Some)
}

/// The file name in a `content-disposition: attachment; filename="..."` header.
pub fn attachment_name(header: &str) -> Option<String> {
    let name = header.split("filename=\"").nth(1)?.split('"').next()?;
    (!name.is_empty() && !name.contains(['/', '\\'])).then(|| name.to_string())
}

/// Fetches `path` with the session and saves it as the file the server names, else `fallback` (13:7:11d).
pub async fn download(path: &str, fallback: &str) -> Result<(), ApiError> {
    use wasm_bindgen::JsCast;
    let js = |e: wasm_bindgen::JsValue| ApiError::Other(format!("could not save the file: {e:?}"));
    let r = with_session(Request::get(&format!("{}{path}", base())))
        .send()
        .await
        .map_err(unreachable)?;
    if !r.ok() {
        return finish::<serde_json::Value>(r).await.map(|_| ());
    }
    let name = r
        .headers()
        .get("content-disposition")
        .and_then(|h| attachment_name(&h))
        .unwrap_or_else(|| fallback.to_string());
    let text = r.text().await.map_err(|e| ApiError::Other(e.to_string()))?;
    let parts = js_sys::Array::of1(&wasm_bindgen::JsValue::from_str(&text));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("text/csv;charset=utf-8");
    let blob = web_sys::Blob::new_with_str_sequence_and_options(&parts, &opts).map_err(js)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(js)?;
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(|| ApiError::Other("could not save the file".into()))?;
    let a: web_sys::HtmlAnchorElement = doc.create_element("a").map_err(js)?.dyn_into().map_err(|e: web_sys::Element| js(e.into()))?;
    a.set_href(&url);
    a.set_download(&name);
    if let Some(body) = doc.body() {
        let _ = body.append_child(&a);
    }
    a.click();
    a.remove();
    // Revoked a little later, so the browser has started saving it.
    gloo_timers::callback::Timeout::new(10_000, move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    })
    .forget();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 13:7:1j: a saved invite is offered for 7 days, then not; a malformed one never.
    #[test]
    fn a_saved_invite_lasts_seven_days() {
        let now = 1_800_000_000_000.0;
        let raw = saved_invite_value("friends-dec", now);
        assert_eq!(saved_invite_code(&raw, now).as_deref(), Some("friends-dec"));
        assert_eq!(saved_invite_code(&raw, now + SAVED_INVITE_MS - 1.0).as_deref(), Some("friends-dec"));
        assert_eq!(saved_invite_code(&raw, now + SAVED_INVITE_MS), None);
        assert_eq!(saved_invite_code(&raw, now - 1.0), None, "a time in the future is not trusted");
        assert_eq!(saved_invite_code(&saved_invite_value("<script>", now), now), None);
        assert_eq!(saved_invite_code("friends-dec", now), None);
        assert_eq!(saved_invite_code(r#"{"code":"friends-dec"}"#, now), None);
    }

    /// 13:7:11d: the download is saved under the server's name, never a path.
    #[test]
    fn the_attachment_name_comes_from_the_header() {
        assert_eq!(
            attachment_name("attachment; filename=\"sudo-date-waitlist-2026-12-11.csv\"").as_deref(),
            Some("sudo-date-waitlist-2026-12-11.csv")
        );
        assert_eq!(attachment_name("attachment"), None);
        assert_eq!(attachment_name("attachment; filename=\"../x.csv\""), None);
        assert_eq!(attachment_name("attachment; filename=\"\""), None);
    }
}
/// A request that never reached the service (the browser's "Failed to fetch"): the server is down or
/// unreachable from this page. Said plainly instead of the browser's words (13:7:1a).
fn unreachable(e: gloo_net::Error) -> ApiError {
    web_sys::console::warn_1(&format!("request failed: {e}").into());
    ApiError::Other("We can't reach sudo.date right now. Check your connection and try again.".into())
}
/// An owner-only picture (13:3:1h), fetched with the session and handed back as a local `blob:` URL for an
/// `<img>`; the caller revokes it with `web_sys::Url::revoke_object_url` when the picture goes.
pub async fn get_object_url(path: &str) -> Result<String, ApiError> {
    let r = with_session(Request::get(&format!("{}{path}", base())))
        .send()
        .await
        .map_err(unreachable)?;
    if !r.ok() {
        return Err(ApiError::Other(format!("request failed ({})", r.status())));
    }
    let mt = r.headers().get("content-type").unwrap_or_default();
    let bytes = r.binary().await.map_err(|e| ApiError::Other(e.to_string()))?;
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes.as_slice()));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(&mt);
    let fail = |_| ApiError::Other("could not show the picture".into());
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts).map_err(fail)?;
    web_sys::Url::create_object_url_with_blob(&blob).map_err(fail)
}
pub async fn send<T: DeserializeOwned, B: Serialize>(
    method: &str,
    path: &str,
    body: &B,
) -> Result<T, ApiError> {
    let url = format!("{}{path}", base());
    let b = match method {
        "PUT" => Request::put(&url),
        _ => Request::post(&url),
    };
    let r = with_session(b)
        .json(body)
        .map_err(|e| ApiError::Other(e.to_string()))?
        .send()
        .await
        .map_err(unreachable)?;
    finish(r).await
}
