// Implements 13:14:10u, 13:14:10s, 13:3:1d — one Rust kit try per kit, started at once on Modal or Cloud Run with a
// ticket for that try alone (as film tries are, 13:14:7g, 13:14:7i), and the server side of a ticketed worker that keeps
// no secrets and touches no bucket: its spend reservations, its atlases and their pointer.
use crate::store::{CharacterJobRecord, StoreExt, TxExt};
use crate::*;
use axum::body::Bytes;
use axum::extract::Query;
use dma_proto::{CharacterJobStatus, KitBuilder, KitTicket};

/// How long a ticket lives (13:14:10u).
pub const TICKET_HOURS: i64 = 4;
/// A ticket not claimed within this gives the job to the Python worker (13:14:10u).
pub const CLAIM_WITHIN_MINUTES: i64 = 10;
/// The largest atlas archive a worker may send.
pub const MAX_ATLAS_BYTES: usize = 64 << 20;
/// The ledger every paid kit edit is reserved in, and its scene (13:3:1d).
pub const LEDGER: &str = "state/ledger.jsonl";
pub const SCENE: &str = "character_kits";
pub const NB_MODEL: &str = "fal-ai/nano-banana-pro/edit";
/// The style reference every kit is drawn in (13:14:10u: the bucket's `art/work/` copy).
pub const STYLE_REF: &str = "art/work/in/concept/flat2d_s23.png";

/// Starts a Rust kit worker with a ticket (13:14:10u). Unavailable (503), too many (429) and absent (404) let a chain
/// try its next link, as film's do (13:14:7g).
#[async_trait::async_trait]
pub trait KitDispatch: Send + Sync {
    fn name(&self) -> &str;
    async fn start(&self, job: CharacterJobId, ticket: &str) -> Result<()>;
}

/// `modal`: posts `{job_id, ticket, server}` to deploy/modal/kit.py's `start` endpoint with the workspace's Modal token.
pub struct Modal {
    url: String,
    token_id: String,
    token_secret: String,
    server: String,
    client: reqwest::Client,
}
impl Modal {
    pub fn new(url: String, token_id: String, token_secret: String, server: String) -> Self {
        Self {
            url,
            token_id,
            token_secret,
            server: server.trim_end_matches('/').to_string(),
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
        }
    }
    /// From `DMA_KIT_MODAL_URL`, `DMA_MODAL_TOKEN_ID`, `DMA_MODAL_TOKEN_SECRET` and the address its workers call:
    /// `DMA_FILM_SERVER_URL`, else `DMA_PUBLIC_ORIGIN`.
    pub fn from_env() -> std::result::Result<Self, String> {
        let need = |k: &str| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| format!("DMA_KIT_DISPATCH modal needs {k} (Bible 13:14:10u)"))
        };
        let url = need("DMA_KIT_MODAL_URL")?;
        let (id, secret) = (need("DMA_MODAL_TOKEN_ID")?, need("DMA_MODAL_TOKEN_SECRET")?);
        let server = need("DMA_FILM_SERVER_URL").or_else(|_| need("DMA_PUBLIC_ORIGIN"))?;
        Ok(Self::new(url, id, secret, server))
    }
    pub fn body(&self, job: CharacterJobId, ticket: &str) -> Value {
        json!({"job_id": job.to_string(), "ticket": ticket, "server": self.server})
    }
}
#[async_trait::async_trait]
impl KitDispatch for Modal {
    fn name(&self) -> &str {
        "modal"
    }
    async fn start(&self, job: CharacterJobId, ticket: &str) -> Result<()> {
        let r = self
            .client
            .post(&self.url)
            .header("X-Modal-Token-Id", &self.token_id)
            .header("X-Modal-Token-Secret", &self.token_secret)
            .json(&self.body(job, ticket))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("modal could not be reached"))?;
        if !r.status().is_success() {
            return Err(ApiError::unavailable(format!(
                "modal did not start the kit worker: {}",
                r.status()
            )));
        }
        Ok(())
    }
}

/// `cloud-run`: runs the `dma-kit` job with the ticket as an environment override.
pub struct CloudRun {
    job: String,
    token: gcs::MetadataToken,
}
impl CloudRun {
    pub fn new(job: String) -> Self {
        Self {
            job,
            token: gcs::MetadataToken::default(),
        }
    }
    pub fn body(ticket: &str) -> Value {
        json!({"overrides": {"containerOverrides": [{"env": [{"name": "DMA_KIT_TICKET", "value": ticket}]}]}})
    }
}
#[async_trait::async_trait]
impl KitDispatch for CloudRun {
    fn name(&self) -> &str {
        "cloud-run"
    }
    async fn start(&self, _job: CharacterJobId, ticket: &str) -> Result<()> {
        let tok = self.token.get().await?;
        let r = self
            .token
            .client()
            .post(format!("https://run.googleapis.com/v2/{}:run", self.job))
            .bearer_auth(tok)
            .json(&Self::body(ticket))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("the kit job could not be started"))?;
        let st = r.status();
        if st == reqwest::StatusCode::FORBIDDEN || st == reqwest::StatusCode::NOT_FOUND {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                format!("kit job not runnable: {st}"),
            ));
        }
        if !st.is_success() {
            return Err(ApiError::unavailable(format!(
                "the kit job could not be started: {st}"
            )));
        }
        Ok(())
    }
}

/// The links in order; each falls through to the next as film's chain does (13:14:7g).
pub struct Chain(pub Vec<Arc<dyn KitDispatch>>);
#[async_trait::async_trait]
impl KitDispatch for Chain {
    fn name(&self) -> &str {
        "chain"
    }
    async fn start(&self, job: CharacterJobId, ticket: &str) -> Result<()> {
        let mut last = None;
        for d in &self.0 {
            match d.start(job, ticket).await {
                Ok(()) => {
                    tracing::info!(%job, dispatcher = d.name(), "kit worker started");
                    return Ok(());
                }
                Err(e) if crate::film::falls_through(&e) => {
                    tracing::warn!(%job, dispatcher = d.name(), error = %e.1, "kit dispatcher unavailable; trying the next");
                    last = Some(e);
                }
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| ApiError::unavailable("no kit dispatcher is configured")))
    }
}

/// `DMA_KIT_DISPATCH`: `modal` and `cloud-run` in order, `+`, `,` or spaces between; unset, `cloud-run` when
/// `DMA_KIT_RUST_JOB` is set; none otherwise.
pub fn from_env(spec: Option<&str>) -> std::result::Result<Option<Arc<dyn KitDispatch>>, String> {
    let job = std::env::var("DMA_KIT_RUST_JOB")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let spec = spec.map(str::to_string).unwrap_or_else(|| {
        if job.is_some() {
            "cloud-run".into()
        } else {
            String::new()
        }
    });
    let mut links: Vec<Arc<dyn KitDispatch>> = vec![];
    for n in spec.split([',', ' ', '+']).filter(|n| !n.is_empty()) {
        links.push(match n {
            "modal" => Arc::new(Modal::from_env()?),
            "cloud-run" => Arc::new(CloudRun::new(
                job.clone()
                    .ok_or("DMA_KIT_DISPATCH cloud-run needs DMA_KIT_RUST_JOB (Bible 13:14:10u)")?,
            )),
            other => {
                return Err(format!(
                    "DMA_KIT_DISPATCH: unknown dispatcher {other} (Bible 13:14:10u)"
                ));
            }
        });
    }
    Ok(match links.len() {
        0 => None,
        1 => links.pop(),
        _ => Some(Arc::new(Chain(links))),
    })
}

// ---------------------------------------------------------------- tickets

fn new_ticket(id: CharacterJobId) -> String {
    security::random_token(&format!("kt_{id}_"))
}
/// The job a ticket names.
pub fn ticket_job(t: &str) -> Option<CharacterJobId> {
    let (id, _) = t.strip_prefix("kt_")?.split_once('_')?;
    id.parse().ok()
}
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
/// Whether `bearer` is this job's live ticket for try `attempt` (13:14:10u).
pub fn ticket_ok(j: &dma_proto::CharacterJob, bearer: &str, attempt: u32) -> bool {
    bearer.starts_with("kt_")
        && ticket_job(bearer) == Some(j.id)
        && j.ticket.as_ref().is_some_and(|t| {
            ct_eq(t.hash.as_bytes(), security::token_hash(bearer).as_bytes())
                && t.attempt == attempt
                && t.expires_at > Utc::now()
        })
}
/// The worker token, or this job's ticket for its current try (`attempt`, or the job's own when none is given).
pub fn kit_auth(
    s: &AppState,
    h: &HeaderMap,
    j: &dma_proto::CharacterJob,
    attempt: Option<u32>,
) -> Result<()> {
    let got = crate::auth::bearer(h).ok_or_else(ApiError::unauthorized)?;
    if s.worker_token
        .as_deref()
        .is_some_and(|w| ct_eq(w.as_bytes(), got.as_bytes()))
    {
        return Ok(());
    }
    if ticket_ok(j, got, attempt.unwrap_or(j.attempts)) && attempt.is_none_or(|a| a == j.attempts) {
        Ok(())
    } else {
        Err(ApiError::unauthorized())
    }
}

/// Gives a Rust job to the Python worker (13:14:10s, 13:14:10u).
fn to_python(j: &mut dma_proto::CharacterJob, why: &str) {
    j.builder = KitBuilder::Python;
    j.ticket = None;
    j.reason = Some(why.into());
}

/// Dispatches the job's next try when it is a queued Rust job with no ticket of its waiting; a dispatch no link can
/// start gives it to the Python worker. True when a worker was started.
pub async fn dispatch(s: &AppState, id: CharacterJobId) -> bool {
    let Some(d) = s.kit_dispatch.clone() else {
        return false;
    };
    let ticket = new_ticket(id);
    let hash = security::token_hash(&ticket);
    let h = &hash;
    let made = store::transact(&*s.store, txn!(tx => {
        let Some(mut j): Option<CharacterJobRecord> = tx.load(&id.to_string()).await? else { return Ok(false) };
        if j.status != CharacterJobStatus::Queued || j.builder != KitBuilder::Rust || j.ticket.is_some() {
            return Ok(false);
        }
        let now = Utc::now();
        j.ticket = Some(KitTicket {
            hash: h.clone(),
            attempt: j.attempts + 1,
            expires_at: now + Duration::hours(TICKET_HOURS),
            dispatched_at: now,
        });
        tx.save(&j)?;
        Ok(true)
    }))
    .await;
    if !matches!(made, Ok(true)) {
        return false;
    }
    match d.start(id, &ticket).await {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(%id, error = %e.1, "no kit dispatcher started the Rust worker; the Python worker takes the job");
            let _ = store::transact(
                &*s.store,
                txn!(tx => {
                    if let Some(mut j) = tx.load::<CharacterJobRecord>(&id.to_string()).await?
                        && j.ticket.as_ref().is_some_and(|t| &t.hash == h)
                        && j.status == CharacterJobStatus::Queued
                    {
                        to_python(&mut j, "the Rust kit worker could not be started");
                        tx.save(&j)?;
                    }
                    Ok(())
                }),
            )
            .await;
            false
        }
    }
}

/// The sweep's part: every queued Rust job without a ticket is dispatched; one whose ticket went unclaimed for
/// `CLAIM_WITHIN_MINUTES` goes to the Python worker. Returns how many jobs it changed.
pub async fn sweep(s: &AppState, now: DateTime<Utc>) -> usize {
    if s.kit_dispatch.is_none() {
        return 0;
    }
    let Ok(queued) = s
        .store
        .find::<CharacterJobRecord>(
            store::Query::of::<CharacterJobRecord>()
                .eq("status", store::tag(&CharacterJobStatus::Queued))
                .asc("created_at")
                .limit(50),
        )
        .await
    else {
        return 0;
    };
    let mut n = 0;
    for j in queued.into_iter().filter(|j| j.builder == KitBuilder::Rust) {
        match &j.ticket {
            None => n += dispatch(s, j.id).await as usize,
            Some(t) if t.dispatched_at + Duration::minutes(CLAIM_WITHIN_MINUTES) < now => {
                let (id, h) = (j.id, t.hash.clone());
                let h = &h;
                let moved = store::transact(&*s.store, txn!(tx => {
                    let Some(mut j) = tx.load::<CharacterJobRecord>(&id.to_string()).await? else { return Ok(false) };
                    if j.status != CharacterJobStatus::Queued || j.ticket.as_ref().is_none_or(|t| &t.hash != h) {
                        return Ok(false);
                    }
                    to_python(&mut j, "the Rust kit worker never claimed its try");
                    tx.save(&j)?;
                    Ok(true)
                }))
                .await;
                if matches!(moved, Ok(true)) {
                    tracing::warn!(%id, "an unclaimed Rust kit ticket: the Python worker takes the job");
                    n += 1;
                }
            }
            Some(_) => {}
        }
    }
    n
}

// ---------------------------------------------------------------- the ticketed worker's server side

/// One ledger row, as `kit.build._row` writes it (13:3:1d).
pub fn ledger_row(name: &str, est: f64, at: &str) -> String {
    let q = |v: &str| serde_json::to_string(v).unwrap_or_default();
    format!(
        "{{\"at\": {}, \"cache_key\": {}, \"element\": {}, \"est_usd\": {est}, \"model\": {}, \"provider\": \"fal\", \"scene\": {}}}\n",
        q(at),
        q(name),
        q(&format!("kit:{name}")),
        q(NB_MODEL),
        q(SCENE)
    )
}
fn spent(text: &str) -> f64 {
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["scene"] == SCENE)
        .map(|v| v["est_usd"].as_f64().unwrap_or(0.0))
        .sum()
}
/// 13:3:1m, 13:3:1p: the character-kit cap, 30 USD unless `DMA_KIT_CAP_USD` says otherwise.
fn cap() -> f64 {
    std::env::var("DMA_KIT_CAP_USD")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(30.0)
}

/// The job, when the bearer is its worker token or ticket and `attempt` is its current try in one of `statuses`.
async fn current(
    s: &AppState,
    h: &HeaderMap,
    id: CharacterJobId,
    attempt: u32,
    statuses: &[CharacterJobStatus],
) -> Result<CharacterJobRecord> {
    let j: CharacterJobRecord = db::load_or_403(s, id).await?;
    kit_auth(s, h, &j, Some(attempt))?;
    if !statuses.contains(&j.status) || j.attempts != attempt {
        return Err(render_queue::stale_claim());
    }
    Ok(j)
}

#[derive(serde::Deserialize)]
pub(crate) struct Booking {
    name: String,
    est_usd: f64,
}
/// `POST /api/v1/worker/kits/{id}/book?attempt=N`: reserves one paid edit in the ledger under the cap (13:14:10u).
pub(crate) async fn book(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<CharacterJobId>,
    Query(at): Query<render_queue::Attempt>,
    Json(b): Json<Booking>,
) -> Result<Json<Value>> {
    current(&s, &h, id, at.attempt, &[CharacterJobStatus::Building]).await?;
    let ok_name = b.name.strip_prefix(&format!("kit_{id}/")).is_some_and(|r| {
        !r.is_empty() && r.len() <= 32 && r.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
    });
    if !ok_name || !(0.0..=1.0).contains(&b.est_usd) {
        return Err(ApiError::bad(
            "a booking names an edit of its own kit and costs at most 1 USD",
        ));
    }
    let at_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    for _ in 0..20 {
        let (text, generation) = match s.videos.get_versioned(LEDGER).await? {
            Some((b, g)) => (String::from_utf8_lossy(&b).into_owned(), g),
            None => (String::new(), "0".into()),
        };
        let total = spent(&text);
        if total + b.est_usd > cap() + 1e-9 {
            return Err(ApiError(
                StatusCode::PAYMENT_REQUIRED,
                format!(
                    "{}: {:.2} USD would take character kits to {:.2} USD, past the {} cap",
                    b.name,
                    b.est_usd,
                    total + b.est_usd,
                    cap()
                ),
            ));
        }
        let mut next = text;
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(&ledger_row(&b.name, b.est_usd, &at_iso));
        if s.videos
            .put_if(LEDGER, next.as_bytes(), &generation)
            .await?
        {
            return Ok(Json(json!({"total_usd": total + b.est_usd})));
        }
    }
    Err(ApiError::unavailable("the ledger kept changing; try again"))
}

/// Whether `key` is one the baker makes: 64 hex digits and `-right` or `-left`.
fn atlas_key(key: &str) -> bool {
    key.rsplit_once('-').is_some_and(|(h, f)| {
        h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()) && (f == "right" || f == "left")
    })
}
fn atlas_object(key: &str) -> String {
    format!("film/atlas/{}/{key}.tar.zst", crate::film::ATLAS_VERSION)
}

/// `PUT /api/v1/worker/kits/{id}/atlas/{key}?attempt=N`: one of the kit's two baked atlases (13:14:10u).
pub(crate) async fn atlas_put(
    State(s): State<AppState>,
    h: HeaderMap,
    Path((id, key)): Path<(CharacterJobId, String)>,
    Query(at): Query<render_queue::Attempt>,
    body: Bytes,
) -> Result<Json<Value>> {
    current(
        &s,
        &h,
        id,
        at.attempt,
        &[CharacterJobStatus::Building, CharacterJobStatus::Ready],
    )
    .await?;
    if !atlas_key(&key) {
        return Err(ApiError::bad("not an atlas key"));
    }
    if body.len() < 4
        || body.len() > MAX_ATLAS_BYTES
        || !body.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
    {
        return Err(ApiError::bad("expected a zstd archive of at most 64 MB"));
    }
    s.videos.put(&atlas_object(&key), &body).await?;
    Ok(Json(json!({"object": atlas_object(&key)})))
}

#[derive(serde::Deserialize)]
pub(crate) struct AtlasRef {
    right: String,
    left: String,
}
/// The pointer `kit-<job>` names the two archives with, as `film.bake.pointer` writes it.
pub fn pointer(right: &str, left: &str) -> String {
    format!(
        "{{\n \"right\": {},\n \"left\": {}\n}}",
        json!(atlas_object(right)),
        json!(atlas_object(left))
    )
}
/// `POST /api/v1/worker/kits/{id}/atlas-ref?attempt=N` with `{right, left}`: the kit's pointer, once both are there.
pub(crate) async fn atlas_ref(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<CharacterJobId>,
    Query(at): Query<render_queue::Attempt>,
    Json(r): Json<AtlasRef>,
) -> Result<Json<Value>> {
    // 13:14:10v: published while the try builds, before the kit; once ready only as a repair.
    current(
        &s,
        &h,
        id,
        at.attempt,
        &[CharacterJobStatus::Building, CharacterJobStatus::Ready],
    )
    .await?;
    if !atlas_key(&r.right)
        || !r.right.ends_with("-right")
        || !atlas_key(&r.left)
        || !r.left.ends_with("-left")
    {
        return Err(ApiError::bad("right and left name the kit's two atlases"));
    }
    for k in [&r.right, &r.left] {
        if s.videos.size(&atlas_object(k)).await?.is_none() {
            return Err(ApiError::bad(format!("no atlas {k} was sent")));
        }
    }
    let object = crate::film::ref_object(&format!("kit-{id}"));
    s.videos
        .put(&object, pointer(&r.right, &r.left).as_bytes())
        .await?;
    Ok(Json(json!({"object": object})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_pointers_are_pythons() {
        assert_eq!(
            ledger_row("kit_x/rest", 0.15, "2026-12-12T03:00:22+00:00"),
            "{\"at\": \"2026-12-12T03:00:22+00:00\", \"cache_key\": \"kit_x/rest\", \"element\": \"kit:kit_x/rest\", \"est_usd\": 0.15, \"model\": \"fal-ai/nano-banana-pro/edit\", \"provider\": \"fal\", \"scene\": \"character_kits\"}\n"
        );
        let k = "a".repeat(64);
        assert_eq!(
            pointer(&format!("{k}-right"), &format!("{k}-left")),
            format!(
                "{{\n \"right\": \"film/atlas/atlas-1/{k}-right.tar.zst\",\n \"left\": \"film/atlas/atlas-1/{k}-left.tar.zst\"\n}}"
            )
        );
        assert!(
            atlas_key(&format!("{k}-left"))
                && !atlas_key("../x-left")
                && !atlas_key(&format!("{k}-up"))
        );
    }
}
