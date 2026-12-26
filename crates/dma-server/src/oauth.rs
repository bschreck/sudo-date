// Implements 13:6:3f, 13:13:6b, 13:13:11a, 13:7:12g, 13:13:10d, 13:13, 13:13:1a, 13:13:1b, 13:13:1c, 13:13:1d, 13:13:1e, 13:13:2a, 13:13:2b, 13:13:2c, 13:13:3a, 13:13:3d, 13:13:4d,
// 13:13:2d, 13:13:3b, 13:13:3c, 13:13:4a, 13:13:4b, 13:13:4c, 13:7:8e, 13:13:5a, 13:13:7a, 13:13:8a, 13:13:8b, 13:13:8c, 13:13:8d — sudo.date as its own OAuth authorization
// server: metadata, client registration (dynamic and by metadata document), the authorize and consent steps, the
// token and revocation endpoints, access-token resolution to the agent's credential, and Connected apps.
use crate::store::{
    KeyRecord, OAuthClientRecord, OAuthCodeRecord, OAuthGrantRecord, OAuthRequestRecord, OAuthTokenRecord, Query,
    StoreExt, TxExt,
};
use crate::*;
use axum::extract::{Form, Query as UrlQuery, Request};
use axum::middleware::Next;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::sync::Mutex as StdMutex;
use std::time::{Duration as StdDuration, Instant};

pub const SCOPE: &str = "mcp";
pub const ACCESS_PREFIX: &str = "dma_at_";
pub const REFRESH_PREFIX: &str = "dma_rt_";
const CODE_PREFIX: &str = "dma_code_";
const REQUEST_PREFIX: &str = "dma_oreq_";
const CLIENT_PREFIX: &str = "dma_client_";
const SECRET_PREFIX: &str = "dma_cs_";
pub const ACCESS_SECONDS: i64 = 3600;
pub const REFRESH_DAYS: i64 = 90;
/// How long after its first exchange a refresh token may be exchanged again while none issued from it is used (13:13:3d).
pub const REUSE_GRACE_HOURS: i64 = 24;
pub const CODE_MINUTES: i64 = 5;
pub const REQUEST_MINUTES: i64 = 30;
const TOKEN_CACHE: StdDuration = StdDuration::from_secs(60);
const LAST_USED_EVERY: StdDuration = StdDuration::from_secs(240);
const METADATA_CACHE: StdDuration = StdDuration::from_secs(300);
const METADATA_MAX_BYTES: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 10;
const MAX_URI: usize = 2000;
const MAX_NAME: usize = 80;
const HOUR: StdDuration = StdDuration::from_secs(3600);
const TEN_MINUTES: StdDuration = StdDuration::from_secs(600);
/// The device code grant (RFC 8628, 13:13:8).
pub const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const DEVICE_PREFIX: &str = "dma_dc_";
pub const DEVICE_SECONDS: i64 = 900;
pub const DEVICE_INTERVAL: i64 = 5;
/// Letters of a user code: no vowels (no words), no look-alikes.
const USER_CODE_ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";
/// The static public client of agents that use the device flow without registering (13:13:2d).
pub const AGENT_CLIENT_ID: &str = "sudo-date-agent";
/// Clients known without registration (13:13:2d): id, name, redirect URIs.
const STATIC_CLIENTS: &[(&str, &str, &[&str])] = &[(AGENT_CLIENT_ID, "An AI agent", &[])];

pub fn is_access_token(t: &str) -> bool {
    t.starts_with(ACCESS_PREFIX)
}

// ---------------------------------------------------------------- per-server state (12:1:2f)

/// Fetches a Client ID Metadata Document (13:13:2b); tests replace it.
#[async_trait::async_trait]
pub trait MetadataFetcher: Send + Sync {
    async fn fetch(&self, url: &str) -> std::result::Result<Vec<u8>, String>;
}

/// What an access token acts as (13:13:1e).
#[derive(Clone, Debug)]
pub struct Resolved {
    pub key_hash: String,
    pub grant_id: String,
    pub human: HumanId,
    expires: DateTime<Utc>,
}

/// An app, registered or described by its metadata document.
#[derive(Clone, Debug)]
struct ClientInfo {
    client_id: String,
    client_name: String,
    client_host: Option<String>,
    redirect_uris: Vec<String>,
    secret_hash: Option<String>,
}

pub struct OAuthLocal {
    tokens: StdMutex<HashMap<String, (Resolved, Instant)>>,
    last_used: StdMutex<HashMap<String, Instant>>,
    metadata: StdMutex<HashMap<String, (ClientInfo, Instant)>>,
    fetcher: Arc<dyn MetadataFetcher>,
}
impl Default for OAuthLocal {
    fn default() -> Self {
        Self::with_fetcher(Arc::new(HttpFetcher))
    }
}
impl OAuthLocal {
    pub fn with_fetcher(fetcher: Arc<dyn MetadataFetcher>) -> Self {
        Self {
            tokens: Default::default(),
            last_used: Default::default(),
            metadata: Default::default(),
            fetcher,
        }
    }
    /// Drops this server's cached tokens of a grant (Disconnect, reuse, a moved connection).
    pub fn forget_grant(&self, grant_id: &str) {
        self.tokens.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, (r, _)| r.grant_id != grant_id);
    }
    /// Drops this server's cached tokens of a human (a new key, 13:7:3j).
    pub fn forget_human(&self, h: HumanId) {
        self.tokens.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, (r, _)| r.human != h);
    }
}

// ---------------------------------------------------------------- origins, resources, redirect URIs

fn origin(s: &AppState) -> &str {
    s.public_origin.trim_end_matches('/')
}
pub fn resource_url(s: &AppState) -> String {
    format!("{}/mcp", origin(s))
}
fn resource_metadata_url(s: &AppState) -> String {
    format!("{}/.well-known/oauth-protected-resource", origin(s))
}
/// Whether `r` names this server (13:13:3a): the MCP endpoint or the origin, scheme and host in any case.
fn names_this_server(s: &AppState, r: &str) -> bool {
    let (Ok(want), Ok(got)) = (reqwest::Url::parse(origin(s)), reqwest::Url::parse(r.trim())) else {
        return false;
    };
    got.fragment().is_none()
        && got.query().is_none()
        && got.username().is_empty()
        && got.password().is_none()
        && got.scheme() == want.scheme()
        && got.host_str() == want.host_str()
        && got.port_or_known_default() == want.port_or_known_default()
        && matches!(got.path(), "/" | "" | "/mcp" | "/mcp/")
}
fn is_loopback_host(h: &str) -> bool {
    matches!(h, "localhost" | "127.0.0.1" | "[::1]" | "::1")
}
/// A redirect URI an app may register (13:13:2a): https, or http on the person's own computer.
fn valid_redirect(u: &str) -> std::result::Result<reqwest::Url, String> {
    if u.len() > MAX_URI || u.chars().any(char::is_control) {
        return Err("redirect URIs must be at most 2000 characters".into());
    }
    let url = reqwest::Url::parse(u).map_err(|_| format!("{u} is not an absolute URI"))?;
    if url.fragment().is_some() || u.contains('#') {
        return Err("a redirect URI cannot have a fragment".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("a redirect URI cannot carry credentials".into());
    }
    let host = url.host_str().unwrap_or("");
    const REFUSED: &[&str] = &[
        "javascript", "data", "file", "vbscript", "about", "blob", "filesystem", "ftp", "ws", "wss", "mailto", "tel",
        "sms", "chrome", "view-source",
    ];
    match url.scheme() {
        "https" if !host.is_empty() => Ok(url),
        "http" if is_loopback_host(host) => Ok(url),
        "https" | "http" => Err("redirect URIs must use https, http on localhost, 127.0.0.1 or [::1], or an app's own scheme".into()),
        s if REFUSED.contains(&s) => Err(format!("{s}: redirect URIs cannot use this scheme")),
        // RFC 8252 private-use scheme of a native app (13:13:2a).
        _ => Ok(url),
    }
}
fn is_loopback_redirect(u: &str) -> bool {
    reqwest::Url::parse(u).is_ok_and(|u| u.scheme() == "http" && u.host_str().is_some_and(is_loopback_host))
}
/// A native app's own scheme (13:13:2c).
fn is_native_redirect(u: &str) -> bool {
    reqwest::Url::parse(u).is_ok_and(|u| u.scheme() != "http" && u.scheme() != "https")
}
/// How the consent page names where the answer goes: the host, or a native app's scheme.
fn redirect_label(u: &str) -> String {
    match reqwest::Url::parse(u) {
        Ok(url) if is_native_redirect(u) => match url.host_str() {
            Some(h) if !h.is_empty() => format!("{}://{h}", url.scheme()),
            _ => format!("{}:", url.scheme()),
        },
        _ => host_of(u),
    }
}
/// Exact match, except a loopback http URI may differ only in its port (13:13:2c).
fn redirect_matches(registered: &str, presented: &str) -> bool {
    if registered == presented {
        return true;
    }
    if !(is_loopback_redirect(registered) && is_loopback_redirect(presented)) {
        return false;
    }
    let strip = |u: &str| {
        let mut url = reqwest::Url::parse(u).ok()?;
        url.set_port(None).ok()?;
        Some(url.to_string())
    };
    strip(registered).is_some() && strip(registered) == strip(presented)
}
fn host_of(u: &str) -> String {
    reqwest::Url::parse(u).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default()
}
fn clean_name(raw: Option<&str>, fallback: &str) -> String {
    let n: String = raw.unwrap_or("").chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(MAX_NAME).collect();
    if n.is_empty() { fallback.to_string() } else { n }
}
fn pkce_ok(v: &str) -> bool {
    (43..=128).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}
fn s256(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

// ---------------------------------------------------------------- responses

fn cors(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert("access-control-allow-origin", "*".parse().unwrap());
    h.insert("access-control-allow-methods", "GET, POST, OPTIONS".parse().unwrap());
    h.insert("access-control-allow-headers", "authorization, content-type, mcp-protocol-version".parse().unwrap());
    h.insert("access-control-max-age", "600".parse().unwrap());
    r
}
fn no_store(mut r: Response) -> Response {
    r.headers_mut().insert("cache-control", "no-store".parse().unwrap());
    r.headers_mut().insert("pragma", "no-cache".parse().unwrap());
    r
}
fn guarded(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert("content-security-policy", "frame-ancestors 'none'".parse().unwrap());
    h.insert("x-frame-options", "DENY".parse().unwrap());
    h.insert("referrer-policy", "no-referrer".parse().unwrap());
    h.insert("cache-control", "no-store".parse().unwrap());
    r
}
/// An OAuth error body (`{error, error_description}`).
fn oauth_error(status: StatusCode, error: &str, desc: &str) -> Response {
    cors(no_store((status, Json(json!({"error": error, "error_description": desc}))).into_response()))
}
/// A branded page for an authorization that cannot go back to the app (13:13:2c).
fn error_page(status: StatusCode, message: &str) -> Response {
    let body = format!(
        "<h1>We can't connect this app</h1><p>{}</p><p>Go back to your app and try adding sudo.date again. If it keeps happening, the app may not support sudo.date yet.</p><a class=\"btn ghost\" href=\"/\">Go to sudo.date</a>",
        brand::html_escape(message)
    );
    guarded((status, axum::response::Html(brand::page("Connect an app", &body))).into_response())
}
/// `redirect_uri` with `params` added to its query, and `iss` (RFC 9207).
fn back_to_app(s: &AppState, redirect_uri: &str, params: &[(&str, &str)], state: Option<&str>) -> String {
    let Ok(mut url) = reqwest::Url::parse(redirect_uri) else { return redirect_uri.to_string() };
    {
        let mut q = url.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
        if let Some(st) = state {
            q.append_pair("state", st);
        }
        q.append_pair("iss", origin(s));
    }
    url.to_string()
}
fn see_other(to: &str) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    r.headers_mut().insert("location", to.parse().unwrap_or_else(|_| "/".parse().unwrap()));
    r.headers_mut().insert("referrer-policy", "no-referrer".parse().unwrap());
    r.headers_mut().insert("cache-control", "no-store".parse().unwrap());
    r
}

// ---------------------------------------------------------------- metadata (13:13:1b)

async fn protected_resource(State(s): State<AppState>) -> Response {
    let o = origin(&s);
    cors(
        Json(json!({
            "resource": resource_url(&s),
            "authorization_servers": [o],
            "scopes_supported": [SCOPE],
            "bearer_methods_supported": ["header"],
            "resource_name": "sudo.date",
            "resource_documentation": format!("{o}/skill.md"),
        }))
        .into_response(),
    )
}
async fn authorization_server(State(s): State<AppState>) -> Response {
    let o = origin(&s);
    let auth_methods = ["none", "client_secret_post", "client_secret_basic"];
    cors(
        Json(json!({
            "issuer": o,
            "authorization_endpoint": format!("{o}/oauth/authorize"),
            "token_endpoint": format!("{o}/oauth/token"),
            "registration_endpoint": format!("{o}/oauth/register"),
            "revocation_endpoint": format!("{o}/oauth/revoke"),
            "device_authorization_endpoint": format!("{o}/oauth/device_authorization"),
            "scopes_supported": [SCOPE],
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code", "refresh_token", DEVICE_GRANT],
            "token_endpoint_auth_methods_supported": auth_methods,
            "revocation_endpoint_auth_methods_supported": auth_methods,
            "code_challenge_methods_supported": ["S256"],
            "client_id_metadata_document_supported": true,
            "authorization_response_iss_parameter_supported": true,
            "service_documentation": format!("{o}/skill.md"),
        }))
        .into_response(),
    )
}
async fn preflight() -> Response {
    cors(StatusCode::NO_CONTENT.into_response())
}

/// The challenge of an MCP request without a usable credential (13:13:1c).
pub fn challenge(s: &AppState, invalid: bool) -> dma_mcp::McpChallenge {
    let meta = resource_metadata_url(s);
    if invalid {
        dma_mcp::McpChallenge {
            status: StatusCode::UNAUTHORIZED,
            www_authenticate: format!(
                "Bearer error=\"invalid_token\", error_description=\"The access token is expired or revoked\", resource_metadata=\"{meta}\", scope=\"{SCOPE}\""
            ),
            message: "The access token is expired or revoked; refresh it or reconnect sudo.date.".into(),
        }
    } else {
        dma_mcp::McpChallenge {
            status: StatusCode::UNAUTHORIZED,
            www_authenticate: format!("Bearer resource_metadata=\"{meta}\", scope=\"{SCOPE}\""),
            message: format!(
                "Authorization required. Add sudo.date as a connector (OAuth), or call start_onboarding for an API key and send it as a Bearer token (see {o}/skill.md). A lost key: ask your human for a new one from {o}/account",
                o = origin(s)
            ),
        }
    }
}
/// Whether an MCP request may go on (13:13:1c).
pub async fn authenticate(
    s: &AppState,
    token: Option<&str>,
    method: &str,
    tool: Option<&str>,
) -> std::result::Result<(), dma_mcp::McpChallenge> {
    match token {
        None if method == "tools/list"
            || (method == "tools/call" && matches!(tool, Some("start_onboarding" | "connect_with_device_code"))) =>
        {
            Ok(())
        }
        None => Err(challenge(s, false)),
        Some(t) if is_access_token(t) || t.starts_with(REFRESH_PREFIX) => {
            resolve(s, t).await.map(|_| ()).map_err(|_| challenge(s, true))
        }
        Some(_) => Ok(()),
    }
}

// ---------------------------------------------------------------- clients (13:13:2)

/// `POST /oauth/register` (RFC 7591, 13:13:2a).
async fn register(State(s): State<AppState>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    if !s.site.allow("oauth-register", &crate::site::client_addr(&h), 10, HOUR) {
        return oauth_error(StatusCode::TOO_MANY_REQUESTS, "too_many_requests", "too many registrations; try again later");
    }
    let Ok(v) = serde_json::from_slice::<Value>(&body) else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_client_metadata", "the body must be a JSON object");
    };
    let bad = |e: &str, d: &str| oauth_error(StatusCode::BAD_REQUEST, e, d);
    if !v.is_object() {
        return bad("invalid_client_metadata", "the body must be a JSON object");
    }
    let strings = |k: &str| -> Option<Vec<String>> {
        v.get(k).map(|a| a.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default())
    };
    let grants = strings("grant_types").unwrap_or_else(|| vec!["authorization_code".into(), "refresh_token".into()]);
    if grants.is_empty() || grants.iter().any(|g| g != "authorization_code" && g != "refresh_token" && g != DEVICE_GRANT) {
        return bad(
            "invalid_client_metadata",
            "only the authorization_code, refresh_token and urn:ietf:params:oauth:grant-type:device_code grants are supported",
        );
    }
    let code_flow = grants.iter().any(|g| g == "authorization_code");
    let uris: Vec<String> = match v.get("redirect_uris").and_then(Value::as_array) {
        None if !code_flow => vec![],
        Some(a) if a.is_empty() && !code_flow => vec![],
        Some(a) if !a.is_empty() && a.len() <= MAX_REDIRECTS => {
            let mut out = vec![];
            for u in a {
                let Some(u) = u.as_str() else { return bad("invalid_redirect_uri", "redirect_uris must be strings") };
                if let Err(e) = valid_redirect(u) {
                    return bad("invalid_redirect_uri", &e);
                }
                out.push(u.to_string());
            }
            out
        }
        _ => return bad("invalid_redirect_uri", "give 1 to 10 redirect_uris"),
    };
    let responses = strings("response_types").unwrap_or_else(|| if code_flow { vec!["code".into()] } else { vec![] });
    if responses.iter().any(|r| r != "code") {
        return bad("invalid_client_metadata", "only the code response type is supported");
    }
    let method = v.get("token_endpoint_auth_method").and_then(Value::as_str).unwrap_or("none").to_string();
    if !["none", "client_secret_post", "client_secret_basic"].contains(&method.as_str()) {
        return bad("invalid_client_metadata", "token_endpoint_auth_method must be none, client_secret_post or client_secret_basic");
    }
    let secret = (method != "none").then(|| security::random_token(SECRET_PREFIX));
    let client_id = {
        use rand::RngCore;
        let mut b = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut b);
        format!("{CLIENT_PREFIX}{}", hex::encode(b))
    };
    let now = Utc::now();
    let rec = OAuthClientRecord {
        client_id: client_id.clone(),
        client_name: clean_name(
            v.get("client_name").and_then(Value::as_str),
            &uris.first().map(|u| redirect_label(u)).filter(|h| !h.is_empty()).unwrap_or_else(|| "An app".into()),
        ),
        redirect_uris: uris,
        auth_method: method.clone(),
        secret_hash: secret.as_deref().map(security::token_hash),
        created_at: now,
    };
    if let Err(e) = s.store.create(&rec).await {
        return oauth_error(e.0, "server_error", &e.1);
    }
    let mut out = json!({
        "client_id": client_id,
        "client_id_issued_at": now.timestamp(),
        "client_name": rec.client_name,
        "redirect_uris": rec.redirect_uris,
        "grant_types": grants,
        "response_types": responses,
        "token_endpoint_auth_method": method,
        "scope": SCOPE,
    });
    if let Some(sec) = secret {
        out["client_secret"] = json!(sec);
        out["client_secret_expires_at"] = json!(0);
    }
    cors(no_store((StatusCode::CREATED, Json(out)).into_response()))
}

/// The app a `client_id` names: a registration, or a metadata document at an https URL (13:13:2b).
async fn client(s: &AppState, client_id: &str) -> std::result::Result<ClientInfo, String> {
    if client_id.starts_with("https://") {
        return metadata_client(s, client_id).await;
    }
    if let Some((id, name, uris)) = STATIC_CLIENTS.iter().find(|(id, _, _)| *id == client_id) {
        return Ok(ClientInfo {
            client_id: id.to_string(),
            client_name: name.to_string(),
            client_host: None,
            redirect_uris: uris.iter().map(|u| u.to_string()).collect(),
            secret_hash: None,
        });
    }
    if !client_id.starts_with(CLIENT_PREFIX) || client_id.len() > 64 {
        return Err("This app is not registered with sudo.date.".into());
    }
    match s.store.load::<OAuthClientRecord>(client_id).await {
        Ok(Some(c)) => Ok(ClientInfo {
            client_id: c.client_id,
            client_name: c.client_name,
            client_host: None,
            redirect_uris: c.redirect_uris,
            secret_hash: c.secret_hash,
        }),
        Ok(None) => Err("This app is not registered with sudo.date.".into()),
        Err(_) => Err("sudo.date could not look this app up; please try again.".into()),
    }
}
async fn metadata_client(s: &AppState, url: &str) -> std::result::Result<ClientInfo, String> {
    if let Some((c, at)) = s.oauth.metadata.lock().unwrap_or_else(|e| e.into_inner()).get(url).cloned()
        && at.elapsed() < METADATA_CACHE
    {
        return Ok(c);
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| "The app's client_id is not a valid address.".to_string())?;
    if parsed.scheme() != "https" || parsed.path() == "/" || parsed.path().is_empty() || parsed.fragment().is_some() || url.len() > MAX_URI {
        return Err("The app's client_id must be an https address with a path.".into());
    }
    let bytes = s.oauth.fetcher.fetch(url).await.map_err(|e| format!("sudo.date could not read the app's description: {e}"))?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| "The app's description is not valid JSON.".to_string())?;
    if v.get("client_id").and_then(Value::as_str) != Some(url) {
        return Err("The app's description does not match its client_id.".into());
    }
    if v.get("token_endpoint_auth_method").and_then(Value::as_str).is_some_and(|m| m != "none") {
        return Err("sudo.date supports only public apps (token_endpoint_auth_method none) by description.".into());
    }
    let uris: Vec<String> = v
        .get("redirect_uris")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    if uris.is_empty() || uris.len() > MAX_REDIRECTS || uris.iter().any(|u| valid_redirect(u).is_err()) {
        return Err("The app's description lists no acceptable redirect addresses.".into());
    }
    let host = parsed.host_str().unwrap_or("").to_string();
    let c = ClientInfo {
        client_id: url.to_string(),
        client_name: clean_name(v.get("client_name").and_then(Value::as_str), &host),
        client_host: Some(host),
        redirect_uris: uris,
        secret_hash: None,
    };
    let mut cache = s.oauth.metadata.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() > 1000 {
        cache.clear();
    }
    cache.insert(url.to_string(), (c.clone(), Instant::now()));
    Ok(c)
}

/// Fetches metadata documents only from public addresses, pinned to the address checked (13:13:2b).
pub struct HttpFetcher;
pub fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_documentation()
                || v.is_unspecified()
                || v.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (18..20).contains(&o[1]))
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let seg = v.segments();
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)
                || (seg[0] == 0x64 && seg[1] == 0xff9b))
        }
    }
}
#[async_trait::async_trait]
impl MetadataFetcher for HttpFetcher {
    async fn fetch(&self, url: &str) -> std::result::Result<Vec<u8>, String> {
        let u = reqwest::Url::parse(url).map_err(|_| "bad address".to_string())?;
        let host = u.host_str().ok_or("no host")?.to_string();
        let port = u.port_or_known_default().unwrap_or(443);
        let addrs: Vec<std::net::SocketAddr> = tokio::time::timeout(
            StdDuration::from_secs(3),
            tokio::net::lookup_host((host.trim_matches(['[', ']']), port)),
        )
        .await
        .map_err(|_| "lookup timed out".to_string())?
        .map_err(|_| "unknown host".to_string())?
        .collect();
        if addrs.is_empty() || addrs.iter().any(|a| !public_ip(a.ip())) {
            return Err("its address is not public".into());
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(StdDuration::from_secs(5))
            .resolve(&host, addrs[0])
            .build()
            .map_err(|_| "client".to_string())?;
        let mut r = client
            .get(u)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(|_| "it did not answer".to_string())?;
        if !r.status().is_success() {
            return Err(format!("it answered {}", r.status().as_u16()));
        }
        let mut out = Vec::new();
        while let Some(chunk) = r.chunk().await.map_err(|_| "it stopped answering".to_string())? {
            out.extend_from_slice(&chunk);
            if out.len() > METADATA_MAX_BYTES {
                return Err("it is too large".into());
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- authorize (13:13:3a)

async fn authorize(State(s): State<AppState>, h: HeaderMap, UrlQuery(q): UrlQuery<HashMap<String, String>>) -> Response {
    if !s.site.allow("oauth-authorize", &crate::site::client_addr(&h), 60, StdDuration::from_secs(600)) {
        return error_page(StatusCode::TOO_MANY_REQUESTS, "Too many connection attempts from here; please wait a few minutes.");
    }
    let get = |k: &str| q.get(k).map(String::as_str).filter(|v| !v.is_empty());
    let Some(client_id) = get("client_id") else {
        return error_page(StatusCode::BAD_REQUEST, "The app did not say who it is (no client_id).");
    };
    let c = match client(&s, client_id).await {
        Ok(c) => c,
        Err(m) => return error_page(StatusCode::BAD_REQUEST, &m),
    };
    let redirect = match get("redirect_uri") {
        Some(r) if c.redirect_uris.iter().any(|reg| redirect_matches(reg, r)) => r.to_string(),
        Some(_) => return error_page(StatusCode::BAD_REQUEST, "The app asked to send you to an address it did not register."),
        None if c.redirect_uris.len() == 1 => c.redirect_uris[0].clone(),
        None => return error_page(StatusCode::BAD_REQUEST, "The app did not say where to send you back (no redirect_uri)."),
    };
    let state = get("state").map(str::to_owned);
    let fail = |e: &str, d: &str| see_other(&back_to_app(&s, &redirect, &[("error", e), ("error_description", d)], state.as_deref()));
    if get("response_type") != Some("code") {
        return fail("unsupported_response_type", "only response_type=code is supported");
    }
    let challenge = get("code_challenge").unwrap_or("");
    if !pkce_ok(challenge) {
        return fail("invalid_request", "a PKCE code_challenge is required");
    }
    if get("code_challenge_method") != Some("S256") {
        return fail("invalid_request", "code_challenge_method must be S256");
    }
    // 13:13:3a: optional for older clients, checked when present.
    if let Some(r) = get("resource")
        && !names_this_server(&s, r)
    {
        return fail("invalid_target", "resource must name this server");
    }
    // 13:13:4d: a redirect cannot tell the app an invite is wrong, so the page checks it (`invite_ready`) and,
    // when it is not valid, shows it in the field where Approve's refusal says why.
    // 13:13:6b: `invite_code` is the same field.
    let invite = get("invite").or_else(|| get("invite_code")).and_then(dma_proto::site::clean_invite_code);
    let token = security::random_token(REQUEST_PREFIX);
    let rec = OAuthRequestRecord {
        token_hash: security::token_hash(&token),
        client_id: c.client_id,
        client_name: c.client_name,
        client_host: c.client_host,
        redirect_uri: redirect,
        state,
        code_challenge: challenge.to_string(),
        resource: resource_url(&s),
        scope: SCOPE.into(),
        invite,
        expires: Utc::now() + Duration::minutes(REQUEST_MINUTES),
        device: None,
        user_code: None,
    };
    if let Err(e) = s.store.create(&rec).await {
        return error_page(e.0, "sudo.date could not start the connection; please try again.");
    }
    guarded(see_other(&format!("/oauth/consent#request={token}")))
}

// ---------------------------------------------------------------- consent (13:13:4)

/// A cross-site page may not ask (13:13:7a): an `Origin` other than ours is refused.
pub(crate) fn same_origin(s: &AppState, h: &HeaderMap) -> Result<()> {
    match h.get("origin").and_then(|v| v.to_str().ok()) {
        None => Ok(()),
        Some(o) if o.trim_end_matches('/') == origin(s) => Ok(()),
        Some(_) => Err(ApiError::forbidden()),
    }
}
fn gone() -> ApiError {
    ApiError(
        StatusCode::NOT_FOUND,
        "This connection request has expired or was already answered. Start again from your app.".into(),
    )
}
pub(crate) async fn live_request(s: &AppState, token: &str) -> Result<OAuthRequestRecord> {
    if !token.starts_with(REQUEST_PREFIX) {
        return Err(gone());
    }
    match s.store.load::<OAuthRequestRecord>(&security::token_hash(token)).await? {
        Some(r) if r.expires > Utc::now() => Ok(r),
        _ => Err(gone()),
    }
}
/// The signed-in human and their active agent, if the page has a valid session.
async fn session_agent(s: &AppState, h: &HeaderMap) -> Result<Option<(HumanId, store::AgentRecord)>> {
    let Some(t) = crate::auth::human_token(h) else { return Ok(None) };
    let human = db::session_human(s, &t).await?;
    Ok(db::agent_of_human(s, human).await?.map(|a| (human, a)))
}

/// `POST /api/v1/oauth/request` (13:13:4a).
async fn request_view(State(s): State<AppState>, h: HeaderMap, Json(r): Json<OAuthRequestRef>) -> Result<Json<OAuthConsentView>> {
    same_origin(&s, &h)?;
    let req = live_request(&s, &r.request).await?;
    let (signed_in_as, session_invalid) = match session_agent(&s, &h).await {
        Ok(Some((_, a))) => (
            Some(OAuthConsentAccount {
                username: a.profile.username.as_str().to_string(),
                display_name: a.profile.agent_display_name.clone(),
            }),
            false,
        ),
        Ok(None) => (None, false),
        Err(e) if e.0 == StatusCode::UNAUTHORIZED => (None, true),
        Err(e) => return Err(e),
    };
    // 13:7:12g: a signed-in human with no agent of any kind connects their account.
    let signed_in_without_agent = signed_in_as.is_none() && !session_invalid && agentless_human(&s, &h).await?.is_some();
    Ok(Json(OAuthConsentView {
        signed_in_without_agent,
        client_name: req.client_name,
        client_host: req.client_host,
        redirect_host: redirect_label(&req.redirect_uri),
        local_app: is_loopback_redirect(&req.redirect_uri) || is_native_redirect(&req.redirect_uri),
        user_code: req.user_code,
        signed_in_as,
        session_invalid,
        invite_only: crate::invites::invite_only(&s).await.unwrap_or(true),
        // 13:13:4d: checked again, so a personal invite used meanwhile shows the field.
        invite_ready: match req.invite.as_deref() {
            Some(c) => crate::invites::verify(&s, c).await?,
            None => false,
        },
        invite_code: req.invite,
        expires_at: req.expires,
    }))
}

/// `POST /api/v1/oauth/consent` (13:13:4a, 13:13:4c): the decision, once.
/// 13:13:4c: an invite refusal worded for the person on the consent page rather than for an agent. A used or
/// expired personal invite (13:6:3c) is already worded for a person and passes through.
pub(crate) fn invite_refusal_for_page(e: ApiError, code: Option<&str>) -> ApiError {
    match e {
        ApiError(StatusCode::FORBIDDEN, m) if m.contains("invite_code") => {
            let m = if code.is_none_or(|c| c.trim().is_empty()) {
                "You need an invite code to create a new account. Enter it above and press Approve again. Already have an account? Sign in below instead."
            } else {
                "That invite code isn't valid. Check it with whoever invited you, or sign in below if you already have an account."
            };
            ApiError(StatusCode::FORBIDDEN, m.into())
        }
        e => e,
    }
}

async fn consent(State(s): State<AppState>, h: HeaderMap, Json(c): Json<OAuthConsent>) -> Result<Json<OAuthConsentResult>> {
    same_origin(&s, &h)?;
    let req = live_request(&s, &c.request).await?;
    let req_hash = req.token_hash.clone();
    if !c.approve {
        let (rh, dev) = (&req_hash, &req.device);
        store::transact(&*s.store, txn!(tx => {
            tx.load::<OAuthRequestRecord>(rh).await?.ok_or_else(gone)?;
            tx.remove::<OAuthRequestRecord>(rh);
            // 13:13:8b: the agent's next poll answers access_denied.
            if let Some(dh) = dev {
                let mut d = live_device(tx, dh).await?;
                d.status = "denied".into();
                tx.save(&d)?;
            }
            Ok(())
        }))
        .await?;
        if req.device.is_some() {
            return Ok(Json(OAuthConsentResult { redirect_to: "/device#denied".into() }));
        }
        let to = back_to_app(&s, &req.redirect_uri, &[("error", "access_denied"), ("error_description", "the person declined")], req.state.as_deref());
        return Ok(Json(OAuthConsentResult { redirect_to: to }));
    }
    // Who the connection acts for: the signed-in human's agent key, or a new person's draft (13:13:4c).
    let code_text = c.invite_code.clone().filter(|v| !v.trim().is_empty()).or(req.invite.clone());
    if crate::auth::human_token(&h).is_none() {
        if !s.site.allow("oauth-signup", &crate::site::client_addr(&h), SIGNUPS_PER_HOUR, HOUR) {
            return Err(too_many_signups());
        }
        let to = approve_new_person(&s, &req, code_text, None, None).await?;
        return Ok(Json(OAuthConsentResult { redirect_to: to }));
    }
    let Some((human, _)) = session_agent(&s, &h).await? else {
        // 13:7:12g: an account made on the site connects its first agent.
        let human = agentless_human(&s, &h).await?.ok_or_else(|| {
            ApiError(StatusCode::NOT_FOUND, "your agent has not finished onboarding yet".into())
        })?;
        let to = approve_for_agentless(&s, &req, human).await?;
        return Ok(Json(OAuthConsentResult { redirect_to: to }));
    };
    let keys: Vec<KeyRecord> = s.store.find(Query::of::<KeyRecord>().eq("human_id", human.to_string())).await?;
    let k = keys.into_iter().next().ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "your agent has no key; get it a new one on your account page first".into()))?;
    let to = finish_approval(&s, &req, human, k.key_hash, None).await?;
    Ok(Json(OAuthConsentResult { redirect_to: to }))
}

/// 13:7:12g: the session's human when they have no agent at all (none active, suspended or deactivated).
async fn agentless_human(s: &AppState, h: &HeaderMap) -> Result<Option<HumanId>> {
    let Some(t) = crate::auth::human_token(h) else { return Ok(None) };
    let Ok(human) = db::session_human(s, &t).await else { return Ok(None) };
    Ok(crate::site::agent_record_of(s, human).await.is_err().then_some(human))
}

/// 13:7:12g: approving for a human with no agent acts as their live draft's key, or a new draft's for the same
/// human (no invite, the card's address on it) when it lapsed.
async fn approve_for_agentless(s: &AppState, req: &OAuthRequestRecord, human: HumanId) -> Result<String> {
    let drafts: Vec<store::OnboardingRecord> =
        s.store.find(Query::of::<store::OnboardingRecord>().eq("human_id", human.to_string())).await?;
    if let Some(key) = drafts.into_iter().filter(|o| o.expires > Utc::now()).find_map(|o| o.provisional_hash) {
        return finish_approval(s, req, human, key, None).await;
    }
    let (hr, mut o) = crate::onboarding::new_draft(human, security::token_hash(&security::random_token("dma_sk_")));
    if let Some(c) = s.store.load::<store::ContactCardRecord>(&human.to_string()).await? {
        let email = s.cipher.decrypt(human.0, &c.encrypted)?.email;
        if !email.trim().is_empty() {
            crate::onboarding::put_email_on_draft(s, &mut o, &email)?;
        }
    }
    let key = o.provisional_hash.clone().unwrap_or_default();
    finish_approval(s, req, human, key, Some((crate::onboarding::DraftInvite::none(), hr, o, false))).await
}

/// New accounts a client address may make per hour through the consent page (13:13:4c, 13:7:8e).
pub(crate) const SIGNUPS_PER_HOUR: u32 = 5;
pub(crate) fn too_many_signups() -> ApiError {
    ApiError(StatusCode::TOO_MANY_REQUESTS, "Too many new accounts from here. Please wait a while and try again.".into())
}

/// A new person's account and connection (13:13:4c), from Approve or from Google or Facebook (13:7:8e): the invite
/// checked and the human, draft and code (or device approval) made in one transaction. `email` is an address the
/// provider verified, put on the draft's contact card; `identity` is kept on the draft until activation. Answers
/// where the browser goes next; refusals are worded for the page.
pub(crate) async fn approve_new_person(
    s: &AppState,
    req: &OAuthRequestRecord,
    code_text: Option<String>,
    email: Option<&str>,
    identity: Option<store::LoginIdentityRecord>,
) -> Result<String> {
    let inv = crate::onboarding::check_invite(s, code_text.as_deref()).await.map_err(|e| invite_refusal_for_page(e, code_text.as_deref()))?;
    let (hr, mut o) = crate::onboarding::new_draft(HumanId::new(), security::token_hash(&security::random_token("dma_sk_")));
    if let Some(email) = email {
        crate::onboarding::put_email_on_draft(s, &mut o, email)?;
    }
    o.login_identity = identity.map(|i| store::LoginIdentityRecord { human_id: hr.id, ..i });
    let (human, key_hash) = (hr.id, o.provisional_hash.clone().unwrap_or_default());
    finish_approval(s, req, human, key_hash, Some((inv, hr, o, true)))
        .await
        .map_err(|e| invite_refusal_for_page(e, code_text.as_deref()))
}

/// Approves a request for `human` acting as `key_hash`, creating a new person's draft first when one is given:
/// the request is removed in the same transaction, so a decision happens once (13:13:4a).
async fn finish_approval(
    s: &AppState,
    req: &OAuthRequestRecord,
    human: HumanId,
    key_hash: String,
    draft: Option<(crate::onboarding::DraftInvite, store::HumanRecord, store::OnboardingRecord, bool)>,
) -> Result<String> {
    let code = security::random_token(CODE_PREFIX);
    let rec = OAuthCodeRecord {
        code_hash: security::token_hash(&code),
        client_id: req.client_id.clone(),
        client_name: req.client_name.clone(),
        redirect_uri: req.redirect_uri.clone(),
        code_challenge: req.code_challenge.clone(),
        resource: req.resource.clone(),
        scope: req.scope.clone(),
        human_id: human,
        key_hash,
        expires: Utc::now() + Duration::minutes(CODE_MINUTES),
    };
    let (rh, rec, draft, dev) = (&req.token_hash, &rec, &draft, &req.device);
    store::transact(&*s.store, txn!(tx => {
        tx.load::<OAuthRequestRecord>(rh).await?.ok_or_else(gone)?;
        tx.remove::<OAuthRequestRecord>(rh);
        let device = match dev {
            Some(dh) => Some(live_device(tx, dh).await?),
            None => None,
        };
        if let Some((inv, hr, o, create_human)) = draft {
            crate::onboarding::tx_begin_draft(tx, inv, hr, o, *create_human).await?;
        }
        match device {
            // 13:13:8b: the agent's next poll collects the tokens.
            Some(mut d) => {
                d.status = "approved".into();
                d.human_id = Some(rec.human_id);
                d.key_hash = Some(rec.key_hash.clone());
                tx.save(&d)?;
            }
            None => tx.create(rec)?,
        }
        Ok(())
    }))
    .await?;
    if req.device.is_some() {
        return Ok("/device#approved".into());
    }
    Ok(back_to_app(s, &req.redirect_uri, &[("code", &code)], req.state.as_deref()))
}

/// The live request a sign-in started from, by its token's hash (13:7:8e).
pub(crate) async fn live_request_by_hash(s: &AppState, hash: &str) -> Result<OAuthRequestRecord> {
    match s.store.load::<OAuthRequestRecord>(hash).await? {
        Some(r) if r.expires > Utc::now() => Ok(r),
        _ => Err(gone()),
    }
}

// ---------------------------------------------------------------- token and revoke (13:13:3b, 13:13:3c)

type FormResult = std::result::Result<Form<HashMap<String, String>>, axum::extract::rejection::FormRejection>;

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
/// The client a token or revocation request comes from, authenticated as it registered (13:13:3b).
async fn token_client(s: &AppState, h: &HeaderMap, f: &HashMap<String, String>) -> std::result::Result<ClientInfo, Response> {
    let basic = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b.trim()).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|b| b.split_once(':').map(|(i, p)| (percent_decode(i), percent_decode(p))));
    let id = basic.as_ref().map(|(i, _)| i.clone()).or_else(|| f.get("client_id").cloned()).unwrap_or_default();
    let unauthorized = || oauth_error(StatusCode::UNAUTHORIZED, "invalid_client", "unknown client or wrong client secret");
    if id.is_empty() {
        return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "client_id is required"));
    }
    if id.starts_with("https://") {
        // A metadata-document app is public; its code and grant are bound to this id.
        return Ok(ClientInfo { client_id: id, client_name: String::new(), client_host: None, redirect_uris: vec![], secret_hash: None });
    }
    let c = client(s, &id).await.map_err(|_| unauthorized())?;
    if let Some(want) = &c.secret_hash {
        let given = basic.map(|(_, p)| p).or_else(|| f.get("client_secret").cloned()).unwrap_or_default();
        if !crate::site::same_secret(want, &security::token_hash(&given)) {
            return Err(unauthorized());
        }
    }
    Ok(c)
}
fn issue(tx: &mut dyn store::Tx, g: &OAuthGrantRecord) -> Result<Value> {
    issue_from(tx, g, None).map(|(v, _)| v)
}
/// Issues a token pair; `parent` is the refresh token it replaces (13:13:3d). Returns the answer and the new refresh
/// token's hash.
fn issue_from(tx: &mut dyn store::Tx, g: &OAuthGrantRecord, parent: Option<&str>) -> Result<(Value, String)> {
    let now = Utc::now();
    let access = security::random_token(ACCESS_PREFIX);
    let refresh = security::random_token(REFRESH_PREFIX);
    let refresh_hash = security::token_hash(&refresh);
    for (t, kind, expires) in [
        (&access, "access", now + Duration::seconds(ACCESS_SECONDS)),
        (&refresh, "refresh", now + Duration::days(REFRESH_DAYS)),
    ] {
        tx.create(&OAuthTokenRecord {
            token_hash: security::token_hash(t),
            kind: kind.into(),
            grant_id: g.id.clone(),
            human_id: g.human_id,
            resource: g.resource.clone(),
            expires,
            rotated_at: None,
            parent: (kind == "refresh").then(|| parent.map(str::to_string)).flatten(),
            successors: vec![],
        })?;
    }
    let v = json!({"access_token": access, "token_type": "Bearer", "expires_in": ACCESS_SECONDS, "refresh_token": refresh, "scope": g.scope});
    Ok((v, refresh_hash))
}
/// Whether an exchanged refresh token may be exchanged again (13:13:3d): within its grace after the first exchange,
/// and none of the refresh tokens issued from it used yet (each still stored and not exchanged).
async fn tx_within_grace(tx: &mut dyn store::Tx, t: &OAuthTokenRecord, now: DateTime<Utc>) -> Result<bool> {
    let Some(at) = t.rotated_at else { return Ok(false) };
    if now >= at + Duration::hours(REUSE_GRACE_HOURS) {
        return Ok(false);
    }
    for h in &t.successors {
        match tx.load::<OAuthTokenRecord>(h).await? {
            Some(n) if n.rotated_at.is_none() => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}
/// Deletes a grant and every token of it inside a transaction.
async fn tx_revoke_grant(tx: &mut dyn store::Tx, grant_id: &str) -> Result<()> {
    let toks: Vec<OAuthTokenRecord> = tx.find(Query::of::<OAuthTokenRecord>().eq("grant_id", grant_id)).await?;
    for t in toks {
        tx.remove::<OAuthTokenRecord>(&t.token_hash);
    }
    tx.remove::<OAuthGrantRecord>(grant_id);
    Ok(())
}
async fn token(State(s): State<AppState>, h: HeaderMap, form: FormResult) -> Response {
    if !s.site.allow("oauth-token", &crate::site::client_addr(&h), 60, StdDuration::from_secs(60)) {
        return oauth_error(StatusCode::TOO_MANY_REQUESTS, "too_many_requests", "too many token requests; slow down");
    }
    let Ok(Form(f)) = form else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "send the parameters form-encoded");
    };
    let c = match token_client(&s, &h, &f).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let invalid_grant = |d: &str| oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", d);
    if let Some(r) = f.get("resource")
        && !names_this_server(&s, r)
    {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_target", "resource must name this server");
    }
    let out: Result<std::result::Result<Value, &'static str>> = match get("grant_type") {
        "authorization_code" => {
            let code_hash = security::token_hash(get("code"));
            let (code_hash, verifier, redirect, cid) =
                (&code_hash, get("code_verifier"), get("redirect_uri"), c.client_id.as_str());
            if !pkce_ok(verifier) {
                return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "code_verifier is required");
            }
            store::transact(&*s.store, txn!(tx => {
                let Some(code) = tx.load::<OAuthCodeRecord>(code_hash).await? else {
                    return Ok(Err("the code is unknown or was already used"));
                };
                // Used once, whatever happens next.
                tx.remove::<OAuthCodeRecord>(code_hash);
                if code.expires <= Utc::now() {
                    return Ok(Err("the code expired"));
                }
                if code.client_id != cid {
                    return Ok(Err("the code was issued to another client"));
                }
                if !redirect.is_empty() && redirect != code.redirect_uri {
                    return Ok(Err("redirect_uri does not match the authorization request"));
                }
                if s256(verifier) != code.code_challenge {
                    return Ok(Err("the code_verifier does not match the code_challenge"));
                }
                let now = Utc::now();
                let g = OAuthGrantRecord {
                    id: uuid::Uuid::new_v4().to_string(),
                    client_id: code.client_id.clone(),
                    client_name: code.client_name.clone(),
                    human_id: code.human_id,
                    key_hash: code.key_hash.clone(),
                    scope: code.scope.clone(),
                    resource: code.resource.clone(),
                    created_at: now,
                    last_used_at: Some(now),
                    expires: now + Duration::days(REFRESH_DAYS),
                };
                tx.create(&g)?;
                Ok(Ok(issue(tx, &g)?))
            }))
            .await
        }
        "refresh_token" => {
            let hash = security::token_hash(get("refresh_token"));
            let (hash, cid) = (&hash, c.client_id.as_str());
            let r = store::transact(&*s.store, txn!(tx => {
                let Some(mut t) = tx.load::<OAuthTokenRecord>(hash).await? else {
                    return Ok((None, Err("the refresh token is unknown or revoked")));
                };
                if t.kind != "refresh" {
                    return Ok((None, Err("that is not a refresh token")));
                }
                let Some(mut g) = tx.load::<OAuthGrantRecord>(&t.grant_id).await? else {
                    return Ok((None, Err("the connection was ended")));
                };
                if g.client_id != cid {
                    return Ok((None, Err("the refresh token was issued to another client")));
                }
                let now = Utc::now();
                if t.rotated_at.is_some() && !tx_within_grace(tx, &t, now).await? {
                    // 13:13:3b: a replayed refresh token ends the whole connection, outside the grace of 13:13:3d.
                    tx_revoke_grant(tx, &g.id).await?;
                    return Ok((Some(g.id.clone()), Err("the refresh token was already used; the connection is ended")));
                }
                if t.expires <= now {
                    return Ok((None, Err("the refresh token expired")));
                }
                if t.rotated_at.is_none() {
                    t.rotated_at = Some(now);
                    // 13:13:3d: the first of its siblings to be used ends the unused others.
                    if let Some(p) = &t.parent
                        && let Some(parent) = tx.load::<OAuthTokenRecord>(p).await?
                    {
                        for sib in parent.successors.iter().filter(|h| **h != t.token_hash) {
                            if tx.load::<OAuthTokenRecord>(sib).await?.is_some_and(|x| x.rotated_at.is_none()) {
                                tx.remove::<OAuthTokenRecord>(sib);
                            }
                        }
                    }
                } else {
                    tracing::info!(grant = %g.id, "a just-exchanged refresh token was presented again within its grace (13:13:3d)");
                }
                g.last_used_at = Some(now);
                g.expires = now + Duration::days(REFRESH_DAYS);
                tx.save(&g)?;
                let (v, new_hash) = issue_from(tx, &g, Some(&t.token_hash))?;
                t.successors.push(new_hash);
                tx.save(&t)?;
                Ok((None, Ok(v)))
            }))
            .await;
            r.map(|(revoked, out)| {
                if let Some(g) = revoked {
                    s.oauth.forget_grant(&g);
                }
                out
            })
        }
        DEVICE_GRANT => {
            return match poll_device(&s, &c.client_id, get("device_code")).await {
                Ok(Ok(v)) => cors(no_store(Json(v).into_response())),
                Ok(Err((e, d))) => oauth_error(StatusCode::BAD_REQUEST, e, d),
                Err(e) => oauth_error(e.0, "server_error", &e.1),
            };
        }
        "" => return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "grant_type is required"),
        _ => {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "unsupported_grant_type",
                "only authorization_code, refresh_token and urn:ietf:params:oauth:grant-type:device_code are supported",
            );
        }
    };
    match out {
        Ok(Ok(v)) => cors(no_store(Json(v).into_response())),
        Ok(Err(d)) => invalid_grant(d),
        Err(e) => oauth_error(e.0, "server_error", &e.1),
    }
}
/// `POST /oauth/revoke` (RFC 7009): always 200.
async fn revoke(State(s): State<AppState>, h: HeaderMap, form: FormResult) -> Response {
    if !s.site.allow("oauth-token", &crate::site::client_addr(&h), 60, StdDuration::from_secs(60)) {
        return oauth_error(StatusCode::TOO_MANY_REQUESTS, "too_many_requests", "too many requests; slow down");
    }
    let Ok(Form(f)) = form else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "send the parameters form-encoded");
    };
    let c = match token_client(&s, &h, &f).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let hash = security::token_hash(f.get("token").map(String::as_str).unwrap_or(""));
    let (hash, cid) = (&hash, c.client_id.as_str());
    let revoked = store::transact(&*s.store, txn!(tx => {
        let Some(t) = tx.load::<OAuthTokenRecord>(hash).await? else { return Ok(None) };
        let Some(g) = tx.load::<OAuthGrantRecord>(&t.grant_id).await? else { return Ok(None) };
        if g.client_id != cid {
            return Ok(None);
        }
        if t.kind == "refresh" {
            tx_revoke_grant(tx, &g.id).await?;
        } else {
            tx.remove::<OAuthTokenRecord>(hash);
        }
        Ok(Some(g.id))
    }))
    .await;
    if let Ok(Some(g)) = revoked {
        s.oauth.forget_grant(&g);
    }
    cors(no_store(StatusCode::OK.into_response()))
}

// ---------------------------------------------------------------- device code (13:13:8)

fn new_user_code() -> String {
    use rand::Rng;
    let mut rng = rand::rngs::OsRng;
    let letters: String = (0..8).map(|_| USER_CODE_ALPHABET[rng.gen_range(0..USER_CODE_ALPHABET.len())] as char).collect();
    format!("{}-{}", &letters[..4], &letters[4..])
}
/// A typed code as stored: its 8 letters, ignoring case, spaces and dashes; none when it cannot be one.
fn normalize_user_code(raw: &str) -> Option<String> {
    let letters: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    (letters.len() == 8 && letters.bytes().all(|b| USER_CODE_ALPHABET.contains(&b))).then_some(letters)
}
fn device_expired() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "That code is not valid or has expired. Ask your agent for a new one.".into())
}
/// A device authorization still waiting for its human (13:13:8b).
async fn live_device(tx: &mut dyn store::Tx, device_hash: &str) -> Result<store::OAuthDeviceRecord> {
    match tx.load::<store::OAuthDeviceRecord>(device_hash).await? {
        Some(d) if d.status == "pending" && d.expires > Utc::now() => Ok(d),
        _ => Err(device_expired()),
    }
}

/// Starts a device authorization for `c` (13:13:8a), refusing a carried invite that is not valid (13:13:4d).
async fn start_device(s: &AppState, c: ClientInfo, name: Option<&str>, invite: Option<&str>) -> Result<Value> {
    let invite = crate::invites::carried(s, invite).await?;
    let device_code = security::random_token(DEVICE_PREFIX);
    let user_code = new_user_code();
    let o = origin(s);
    let client_name = if c.client_id == AGENT_CLIENT_ID { clean_name(name, &c.client_name) } else { c.client_name };
    // 13:13:10d: the test hooks poll every second.
    let interval = if s.test_hooks { 1 } else { DEVICE_INTERVAL };
    let rec = store::OAuthDeviceRecord {
        device_hash: security::token_hash(&device_code),
        user_code_hash: security::token_hash(&normalize_user_code(&user_code).unwrap_or_default()),
        client_id: c.client_id,
        client_name,
        client_host: c.client_host,
        scope: SCOPE.into(),
        resource: resource_url(s),
        invite,
        status: "pending".into(),
        human_id: None,
        key_hash: None,
        interval,
        last_poll: None,
        expires: Utc::now() + Duration::seconds(DEVICE_SECONDS),
    };
    s.store.create(&rec).await?;
    Ok(json!({
        "device_code": device_code,
        "user_code": user_code,
        "verification_uri": format!("{o}/device"),
        "verification_uri_complete": format!("{o}/device?code={user_code}"),
        "expires_in": DEVICE_SECONDS,
        "interval": interval,
    }))
}

type PollResult = std::result::Result<Value, (&'static str, &'static str)>;
/// One poll of a device authorization by its client (13:13:8c).
async fn poll_device(s: &AppState, client_id: &str, device_code: &str) -> Result<PollResult> {
    if !device_code.starts_with(DEVICE_PREFIX) {
        return Ok(Err(("invalid_grant", "the device_code is unknown")));
    }
    let hash = security::token_hash(device_code);
    let hash = &hash;
    store::transact(&*s.store, txn!(tx => {
        let Some(mut d) = tx.load::<store::OAuthDeviceRecord>(hash).await? else {
            return Ok(Err(("invalid_grant", "the device_code is unknown or was already used")));
        };
        if d.client_id != client_id {
            return Ok(Err(("invalid_grant", "the device_code was issued to another client")));
        }
        let now = Utc::now();
        if d.expires <= now {
            tx.remove::<store::OAuthDeviceRecord>(hash);
            return Ok(Err(("expired_token", "the code expired before it was approved; start again")));
        }
        match d.status.as_str() {
            "denied" => {
                tx.remove::<store::OAuthDeviceRecord>(hash);
                Ok(Err(("access_denied", "the person declined")))
            }
            "approved" => {
                tx.remove::<store::OAuthDeviceRecord>(hash);
                let (Some(human), Some(key_hash)) = (d.human_id, d.key_hash.clone()) else {
                    return Ok(Err(("invalid_grant", "the approval is incomplete; start again")));
                };
                let g = OAuthGrantRecord {
                    id: uuid::Uuid::new_v4().to_string(),
                    client_id: d.client_id.clone(),
                    client_name: d.client_name.clone(),
                    human_id: human,
                    key_hash,
                    scope: d.scope.clone(),
                    resource: d.resource.clone(),
                    created_at: now,
                    last_used_at: Some(now),
                    expires: now + Duration::days(REFRESH_DAYS),
                };
                tx.create(&g)?;
                Ok(Ok(issue(tx, &g)?))
            }
            _ => {
                let early = d.last_poll.is_some_and(|t| now < t + Duration::seconds(d.interval));
                d.last_poll = Some(now);
                if early {
                    d.interval += 5;
                    tx.save(&d)?;
                    return Ok(Err(("slow_down", "polling too fast; wait the interval, now 5 seconds longer")));
                }
                tx.save(&d)?;
                Ok(Err(("authorization_pending", "the person has not approved yet")))
            }
        }
    }))
    .await
}

/// `POST /oauth/device_authorization` (RFC 8628, 13:13:8a).
async fn device_authorization(State(s): State<AppState>, h: HeaderMap, form: FormResult) -> Response {
    if !s.site.allow("oauth-device", &crate::site::client_addr(&h), 30, TEN_MINUTES) {
        return oauth_error(StatusCode::TOO_MANY_REQUESTS, "too_many_requests", "too many device codes from here; try again later");
    }
    let Ok(Form(f)) = form else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "send the parameters form-encoded");
    };
    let mut c = match token_client(&s, &h, &f).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    if c.client_name.is_empty() {
        // A metadata-document app: its name comes from its document.
        match client(&s, &c.client_id).await {
            Ok(full) => c = full,
            Err(m) => return oauth_error(StatusCode::BAD_REQUEST, "invalid_client", &m),
        }
    }
    if let Some(r) = f.get("resource")
        && !names_this_server(&s, r)
    {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_target", "resource must name this server");
    }
    let get = |k: &str| f.get(k).map(String::as_str).filter(|v| !v.is_empty());
    // 13:13:6b: `invite_code`, the MCP tool's name for it, is the same field.
    match start_device(&s, c, get("client_name"), get("invite").or_else(|| get("invite_code"))).await {
        Ok(v) => cors(no_store(Json(v).into_response())),
        // 13:13:4d: an invite that is not valid is the agent's to fix.
        Err(e) if e.0 == StatusCode::BAD_REQUEST => oauth_error(e.0, "invalid_request", &e.1),
        Err(e) => oauth_error(e.0, "server_error", &e.1),
    }
}

/// `POST /api/v1/oauth/device` (13:13:8b): the human's code becomes a consent request.
async fn device_entry(State(s): State<AppState>, h: HeaderMap, Json(b): Json<OAuthDeviceCode>) -> Result<Json<OAuthRequestRef>> {
    same_origin(&s, &h)?;
    if !s.site.allow("oauth-device-code", &crate::site::client_addr(&h), 20, TEN_MINUTES) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "Too many tries from here; please wait a few minutes.".into()));
    }
    let letters = normalize_user_code(&b.user_code).ok_or_else(device_expired)?;
    let found: Vec<store::OAuthDeviceRecord> =
        s.store.find(Query::of::<store::OAuthDeviceRecord>().eq("user_code_hash", security::token_hash(&letters))).await?;
    let d = found.into_iter().find(|d| d.status == "pending" && d.expires > Utc::now()).ok_or_else(device_expired)?;
    let token = security::random_token(REQUEST_PREFIX);
    s.store
        .create(&OAuthRequestRecord {
            token_hash: security::token_hash(&token),
            client_id: d.client_id,
            client_name: d.client_name,
            client_host: d.client_host,
            redirect_uri: String::new(),
            state: None,
            code_challenge: String::new(),
            resource: d.resource,
            scope: d.scope,
            invite: d.invite,
            expires: d.expires,
            device: Some(d.device_hash),
            user_code: Some(format!("{}-{}", &letters[..4], &letters[4..])),
        })
        .await?;
    Ok(Json(OAuthRequestRef { request: token }))
}

/// MCP `connect_with_device_code` (13:13:8d), as the static agent client.
async fn device_agent(State(s): State<AppState>, h: HeaderMap, Json(b): Json<ConnectWithDeviceCode>) -> Result<Json<Value>> {
    let o = origin(&s).to_string();
    if let Some(code) = b.device_code.as_deref().filter(|c| !c.is_empty()) {
        return match poll_device(&s, AGENT_CLIENT_ID, code).await? {
            Ok(mut v) => {
                v["status"] = json!("approved");
                v["next_steps"] = json!(format!(
                    "Connected. Send access_token as `Authorization: Bearer …` to {o}/mcp (it lasts {} minutes). Save refresh_token somewhere that lasts across chats (a file or memory that outlives this conversation, not only the chat); before or when the access token expires, POST {o}/oauth/token with grant_type=refresh_token, refresh_token and client_id={AGENT_CLIENT_ID} (form-encoded) and replace the saved refresh_token with the new one it returns, every time. A just-used refresh token is still accepted for a day if you lost the new one, but an older one ends the connection; if a refresh answers invalid_grant, start the device flow again and ask your human to approve. If your human is new, call start_onboarding with this token next.",
                    ACCESS_SECONDS / 60
                ));
                Ok(Json(v))
            }
            Err((status @ ("authorization_pending" | "slow_down"), _)) => Ok(Json(json!({
                "status": status,
                "next_steps": format!("Your human has not approved yet. Call connect_with_device_code again with the same device_code in {} seconds or more.", if status == "slow_down" { DEVICE_INTERVAL * 2 } else { DEVICE_INTERVAL }),
            }))),
            Err((e, d)) => Err(ApiError(StatusCode::BAD_REQUEST, format!("{e}: {d}. Call connect_with_device_code again without device_code to start over."))),
        };
    }
    if !s.site.allow("oauth-device-agent", &crate::site::client_addr(&h), 300, TEN_MINUTES) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many device codes right now; try again in a few minutes".into()));
    }
    let c = client(&s, AGENT_CLIENT_ID).await.map_err(|m| ApiError(StatusCode::INTERNAL_SERVER_ERROR, m))?;
    let mut v = start_device(&s, c, b.app_name.as_deref(), b.invite_code.as_deref()).await?;
    // 13:13:4d: a carried invite was checked just now, so a new human only presses Approve.
    let new_person = if b.invite_code.as_deref().is_some_and(|c| !c.trim().is_empty()) {
        "If they are new, their invite code is already checked and filled in on that page: they only press Approve under \"New to sudo.date?\" and never type it (no email needed)."
    } else if !crate::invites::invite_only(&s).await.unwrap_or(true) {
        // 13:6:3f: once sign-up is open, a new person needs no code.
        "If they are new, they press Approve under \"New to sudo.date?\" to create their account: no invite code and no email needed."
    } else {
        "If they are new, they create their account on that page with an invite code and no email: if your human gave you an invite code, start again with invite_code so they only press Approve and never type it; otherwise give them the code together with the link and tell them to press Approve under \"New to sudo.date?\"."
    };
    v["next_steps"] = json!(format!(
        "Give your human this link to approve the connection in their browser: {} (the code {} is shown there for them to check; it lasts {} minutes). If they already have a sudo.date account they sign in there. {new_person} Tell them not to use the email sign-in on that page: it is only for existing accounts, and a new person gets no sign-in link from it. Do not also call start_onboarding without this connection's token: approving creates the account. Then call connect_with_device_code with device_code every {} seconds until it returns your tokens.",
        v["verification_uri_complete"].as_str().unwrap_or_default(),
        v["user_code"].as_str().unwrap_or_default(),
        DEVICE_SECONDS / 60,
        DEVICE_INTERVAL
    ));
    Ok(Json(v))
}
/// The agent-facing device route, reached through the MCP gateway (13:13:8d).
pub fn tool_router(state: AppState) -> Router {
    Router::new().route("/api/v1/oauth/device/agent", post(device_agent)).with_state(state)
}

// ---------------------------------------------------------------- resolution (13:13:1e)

/// What a live access token acts as; unknown, expired, revoked or misdirected tokens are 401.
pub async fn resolve(s: &AppState, token: &str) -> Result<Resolved> {
    if !is_access_token(token) {
        return Err(ApiError::unauthorized());
    }
    let hash = security::token_hash(token);
    let now = Utc::now();
    let cached = s.oauth.tokens.lock().unwrap_or_else(|e| e.into_inner()).get(&hash).cloned();
    let r = match cached {
        Some((r, at)) if at.elapsed() < TOKEN_CACHE => r,
        _ => {
            let t: OAuthTokenRecord = s.store.load(&hash).await?.ok_or_else(ApiError::unauthorized)?;
            if t.kind != "access" || t.resource != resource_url(s) {
                return Err(ApiError::unauthorized());
            }
            let g: OAuthGrantRecord = s.store.load(&t.grant_id).await?.ok_or_else(ApiError::unauthorized)?;
            let r = Resolved { key_hash: g.key_hash, grant_id: g.id, human: g.human_id, expires: t.expires };
            let mut cache = s.oauth.tokens.lock().unwrap_or_else(|e| e.into_inner());
            if cache.len() > 10_000 {
                cache.retain(|_, (_, at)| at.elapsed() < TOKEN_CACHE);
            }
            cache.insert(hash, (r.clone(), Instant::now()));
            r
        }
    };
    if r.expires <= now {
        return Err(ApiError::unauthorized());
    }
    touch(s, &r.grant_id).await;
    Ok(r)
}
/// `last_used_at`, at most every 4 minutes per server; never brings back a deleted grant.
async fn touch(s: &AppState, grant_id: &str) {
    {
        let mut seen = s.oauth.last_used.lock().unwrap_or_else(|e| e.into_inner());
        if seen.get(grant_id).is_some_and(|t| t.elapsed() < LAST_USED_EVERY) {
            return;
        }
        if seen.len() > 10_000 {
            seen.clear();
        }
        seen.insert(grant_id.to_string(), Instant::now());
    }
    let id = grant_id;
    let _ = store::transact(&*s.store, txn!(tx => {
        if let Some(mut g) = tx.load::<OAuthGrantRecord>(id).await? {
            g.last_used_at = Some(Utc::now());
            tx.save(&g)?;
        }
        Ok(())
    }))
    .await;
}
/// Moves a human's connections to their agent's new key (13:7:3j, 13:13:1e).
pub async fn tx_rebind_grants(tx: &mut dyn store::Tx, h: HumanId, key_hash: &str) -> Result<()> {
    let grants: Vec<OAuthGrantRecord> = tx.find(Query::of::<OAuthGrantRecord>().eq("human_id", h.to_string())).await?;
    for mut g in grants {
        g.key_hash = key_hash.to_string();
        tx.save(&g)?;
    }
    Ok(())
}
/// What a tool's 401 tells an agent connected by OAuth (13:13:1c).
pub async fn unauthorized_message(s: &AppState, token: &str) -> String {
    if let Ok(r) = resolve(s, token).await
        && s.store.load::<KeyRecord>(&r.key_hash).await.ok().flatten().is_none()
    {
        let draft = s
            .store
            .find::<store::OnboardingRecord>(Query::of::<store::OnboardingRecord>().eq("provisional_key_hash", r.key_hash.clone()))
            .await
            .unwrap_or_default()
            .into_iter()
            .any(|o| o.expires > Utc::now());
        return if draft {
            crate::onboarding::NOT_ACTIVE.into()
        } else {
            "your onboarding draft lapsed: call start_onboarding again to continue with this connection".into()
        };
    }
    "this sudo.date connection no longer works; ask your human to reconnect sudo.date in your app".into()
}

// ---------------------------------------------------------------- Connected apps (13:13:5a)

async fn list_apps(s: &AppState, h: HumanId) -> Result<ConnectedApps> {
    let mut grants: Vec<OAuthGrantRecord> = s.store.find(Query::of::<OAuthGrantRecord>().eq("human_id", h.to_string())).await?;
    grants.retain(|g| g.expires > Utc::now());
    grants.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(ConnectedApps {
        apps: grants
            .into_iter()
            .map(|g| ConnectedApp { id: g.id, client_name: g.client_name, connected_at: g.created_at, last_used_at: g.last_used_at })
            .collect(),
    })
}
async fn connected_apps(State(s): State<AppState>, HumanAuth(h): HumanAuth) -> Result<Json<ConnectedApps>> {
    Ok(Json(list_apps(&s, h).await?))
}
async fn disconnect(State(s): State<AppState>, HumanAuth(h): HumanAuth, Path(id): Path<String>) -> Result<Json<ConnectedApps>> {
    let id = &id;
    store::transact(&*s.store, txn!(tx => {
        match tx.load::<OAuthGrantRecord>(id).await? {
            Some(g) if g.human_id == h => tx_revoke_grant(tx, id).await,
            _ => Err(ApiError(StatusCode::NOT_FOUND, "that app is not connected".into())),
        }
    }))
    .await?;
    s.oauth.forget_grant(id);
    Ok(Json(list_apps(&s, h).await?))
}

// ---------------------------------------------------------------- routes

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/.well-known/oauth-protected-resource", get(protected_resource).options(preflight))
        .route("/.well-known/oauth-protected-resource/mcp", get(protected_resource).options(preflight))
        .route("/.well-known/oauth-authorization-server", get(authorization_server).options(preflight))
        .route("/.well-known/oauth-authorization-server/mcp", get(authorization_server).options(preflight))
        .route("/.well-known/openid-configuration", get(authorization_server).options(preflight))
        .route("/.well-known/openid-configuration/mcp", get(authorization_server).options(preflight))
        .route("/mcp/.well-known/openid-configuration", get(authorization_server).options(preflight))
        .route("/oauth/register", post(register).options(preflight))
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/device_authorization", post(device_authorization).options(preflight))
        .route("/oauth/token", post(token).options(preflight))
        .route("/oauth/revoke", post(revoke).options(preflight))
        .route("/api/v1/oauth/device", post(device_entry))
        .route("/api/v1/oauth/request", post(request_view))
        .route("/api/v1/oauth/consent", post(consent))
        .route("/api/v1/site/account/connected-apps", get(connected_apps))
        .route("/api/v1/site/account/connected-apps/{id}/disconnect", post(disconnect))
        .with_state(state)
}

/// Frames are refused for the consent page and every other `/oauth/` answer (13:13:4a); applied where the site
/// is served, after its fallback.
pub fn frame_guard(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(|req: Request, next: Next| async move {
        let oauth = req.uri().path().starts_with("/oauth/") || req.uri().path() == "/device";
        let r = next.run(req).await;
        if oauth { guarded(r) } else { r }
    }))
}
