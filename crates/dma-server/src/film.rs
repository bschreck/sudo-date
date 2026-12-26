// Implements 14:2:1x (g), 14:2:1w, 13:10:1e, 13:14:7g, 13:14:7n, 13:14:7p, 13:14:7q, 13:14:7h, 13:14:7i, 13:14:3l, 13:14:5h, 13:14:5i, 13:4:2f,
// 13:14:5j, 13:14:5k, 13:14:5l, 13:14:5m, 13:14:5n, 13:14:5o, 13:4:4, 13:15:6g, 13:5:4f, 13:14:10n — the film renderer's side of the server: film jobs and their tickets, the worker API under
// `/api/v1/worker/film/`, the server's own read and upload links, the art and song a date is drawn with,
// `film::Dispatch` (`cloud-run`, `cloud-run-gpu`, `modal`, `poll`, and the chain of 13:14:7g; `gce` is `film_gce`), the sweep's part,
// and the operator's requeue. Since milestone 9 it is the only renderer: no `DMA_RENDERER`, no shadows (old shadow
// records stay readable and are never dispatched).
use crate::render_queue::{
    Attempt, LEASE_MINUTES, MAX_FAILURES, ProgressReport, UploadSize, stale_claim,
};
use crate::store::{FilmJobRecord, RenderJobRecord, StoreExt, TxExt};
use crate::*;
use axum::extract::Query as UrlQuery;
use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

/// The baker's atlas version (13:14:3d); `atlas_version_matches_the_baker` checks it against `film/bake.py`.
pub const ATLAS_VERSION: &str = "atlas-1";
/// How long a ticket and a read link live (13:14:7h).
pub const TICKET_HOURS: i64 = 4;
/// The largest speech response a worker may keep (a 1,800-character stretch is about 3 MB).
pub const MAX_SPEECH_BYTES: u64 = 64 * 1024 * 1024;
/// What the minute sweep looks at each time.
const SWEEP_LIMIT: usize = 50;

/// Starts a film worker (13:14:7g). A dispatcher that cannot start one now (no quota, no capacity, its host down)
/// answers [`ApiError::unavailable`] (503) and a [`Chain`] tries the next; any other error stops the chain.
#[async_trait::async_trait]
pub trait Dispatch: Send + Sync {
    /// Whether this dispatcher starts anything; `poll` does not, so no ticket is made for it.
    fn starts(&self) -> bool {
        true
    }
    /// Its name in `DMA_FILM_DISPATCH` and in the logs.
    fn name(&self) -> &str {
        "dispatch"
    }
    /// Whether its workers draw on a GPU, which a chain prefers for stretches and streams (13:14:7g).
    fn gpu(&self) -> bool {
        false
    }
    /// Whether a whole date tries it before every other link, as the cheapest and fastest way to draw one after the
    /// fact (Modal, measured in 13:14:7o); otherwise a whole date tries the CPU links first.
    fn whole_first(&self) -> bool {
        false
    }
    async fn start(&self, kind: &str, date_id: DateId, ticket: &str) -> Result<()>;
    /// The minute sweep's part for a dispatcher whose machines can outlive their try (13:14:7n): deletes those and
    /// returns how many.
    async fn sweep(&self, _s: &AppState, _now: DateTime<Utc>) -> usize {
        0
    }
}

/// A try drawn while the date goes on, a run at a time (13:14:5k).
pub const STRETCH: &str = "stretch";
/// A stream's try, which stays with the date while lines come (13:15:6h; `live` in 13:15:6e).
pub const STAY: &str = "stay";
/// A date drawn after it ended.
pub const WHOLE: &str = "whole";
/// Every kind the server starts a worker with (13:14:7g). Each host's start check accepts exactly these:
/// deploy/modal/film.py's `KINDS` is checked against this list by `tests/film.rs` (13:14:7p).
pub const KINDS: [&str; 3] = [STRETCH, STAY, WHOLE];

/// Whether an error from [`Dispatch::start`] lets a chain try the next dispatcher: quota, capacity, unavailable,
/// or a host that does not exist ([`absent`]).
pub fn falls_through(e: &ApiError) -> bool {
    matches!(
        e.0,
        StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS
    ) || absent(e)
}

/// Whether a dispatcher answered that its host does not exist, as `cloud-run-gpu` does while its job was never made
/// (13:14:7q): the chain goes on with one log line and never reports it as the reason a job did not start.
pub fn absent(e: &ApiError) -> bool {
    e.0 == StatusCode::NOT_FOUND
}

/// Whether a try of `kind` is being waited for (a stretch, or a stream's `stay`) rather than drawn after the date
/// (`whole`).
pub fn urgent(kind: &str) -> bool {
    kind != WHOLE
}

/// An ordered, opportunistic chain of dispatchers (13:14:7g): `DMA_FILM_DISPATCH=modal,cloud-run-gpu,gce,cloud-run`
/// tries each in turn until one starts the worker, falling through on quota, capacity and unavailable errors. A
/// stretch or stream tries the GPU dispatchers first; a whole date tries the CPU ones first (spot or CPU will do, and
/// they are cheaper), after any link that is cheaper still for a whole date (`whole_first`, Modal: 13:14:7q); each
/// group keeps the configured order.
pub struct Chain {
    pub links: Vec<Arc<dyn Dispatch>>,
}
impl Chain {
    /// The order the links are tried in for `kind`.
    pub fn order(&self, kind: &str) -> Vec<&Arc<dyn Dispatch>> {
        let gpu_first = urgent(kind);
        let mut v: Vec<&Arc<dyn Dispatch>> = self.links.iter().collect();
        if gpu_first {
            v.sort_by_key(|d| !d.gpu());
        } else {
            v.sort_by_key(|d| (!d.whole_first(), d.gpu()));
        }
        v
    }
}
#[async_trait::async_trait]
impl Dispatch for Chain {
    fn name(&self) -> &str {
        "chain"
    }
    async fn start(&self, kind: &str, date_id: DateId, ticket: &str) -> Result<()> {
        let mut last = None;
        let mut missing = None;
        for d in self.order(kind) {
            match d.start(kind, date_id, ticket).await {
                Ok(()) => {
                    tracing::info!(%date_id, kind, dispatcher = d.name(), "film worker started");
                    return Ok(());
                }
                Err(e) if absent(&e) => {
                    tracing::info!(%date_id, kind, dispatcher = d.name(), error = %e.1, "film dispatcher absent; trying the next");
                    missing = Some(e);
                }
                Err(e) if falls_through(&e) => {
                    tracing::warn!(%date_id, kind, dispatcher = d.name(), error = %e.1, "film dispatcher unavailable; trying the next");
                    last = Some(e);
                }
                Err(e) => {
                    tracing::warn!(%date_id, kind, dispatcher = d.name(), error = %e.1, "film dispatcher failed");
                    return Err(e);
                }
            }
        }
        Err(last
            .or(missing)
            .unwrap_or_else(|| ApiError::unavailable("no film dispatcher is configured")))
    }
    async fn sweep(&self, s: &AppState, now: DateTime<Utc>) -> usize {
        let mut n = 0;
        for d in &self.links {
            n += d.sweep(s, now).await;
        }
        n
    }
}

/// `DMA_FILM_DISPATCH` (13:14:7g): `poll` (the default), or a chain of `modal`, `cloud-run-gpu`, `gce` and `cloud-run`
/// separated by commas, spaces or `+`, each read from its own settings (13:14:7q).
pub fn dispatch_from_env(spec: &str) -> std::result::Result<Arc<dyn Dispatch>, String> {
    let names: Vec<&str> = spec
        .split([',', ' ', '+'])
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() || names == ["poll"] {
        return Ok(Arc::new(Poll));
    }
    let mut links: Vec<Arc<dyn Dispatch>> = vec![];
    for n in names {
        links.push(match n {
            "cloud-run" => {
                let job = std::env::var("DMA_FILM_JOB").map_err(|_| {
                    "DMA_FILM_DISPATCH cloud-run needs DMA_FILM_JOB (Bible 13:14:7i)".to_string()
                })?;
                Arc::new(CloudRun::new(job))
            }
            "gce" => Arc::new(crate::film_gce::Gce::new(
                crate::film_gce::GceConfig::from_env()?,
            )),
            // The GPU hosts (13:14:7o, 13:14:7q).
            "cloud-run-gpu" => {
                let job = std::env::var("DMA_FILM_GPU_JOB").map_err(|_| {
                    "DMA_FILM_DISPATCH cloud-run-gpu needs DMA_FILM_GPU_JOB (Bible 13:14:7q)"
                        .to_string()
                })?;
                Arc::new(CloudRun::gpu(job))
            }
            "modal" => Arc::new(Modal::from_env()?),
            "poll" => {
                return Err(
                    "DMA_FILM_DISPATCH: poll starts nothing and is not chained (Bible 13:14:7g)"
                        .into(),
                );
            }
            other => {
                return Err(format!(
                    "DMA_FILM_DISPATCH: unknown dispatcher {other} (Bible 13:14:7g)"
                ));
            }
        });
    }
    Ok(if links.len() == 1 {
        links.remove(0)
    } else {
        Arc::new(Chain { links })
    })
}

/// `poll`: starts nothing; a worker with the worker token claims in a loop (13:14:7g).
pub struct Poll;
#[async_trait::async_trait]
impl Dispatch for Poll {
    fn starts(&self) -> bool {
        false
    }
    fn name(&self) -> &str {
        "poll"
    }
    async fn start(&self, _kind: &str, _date_id: DateId, _ticket: &str) -> Result<()> {
        Ok(())
    }
}

/// `cloud-run`: runs the job (`projects/P/locations/R/jobs/NAME`) with the ticket as an environment override. The same
/// type is `cloud-run-gpu` (13:14:7q), given the `dma-film-gpu` job (one NVIDIA L4). deploy/deploy.sh names that link
/// only once the job exists; should it be missing anyway, the run call answers 403 or 404 and the start is
/// [`absent`], which a chain passes over quietly.
pub struct CloudRun {
    job: String,
    gpu: bool,
    token: gcs::MetadataToken,
}
impl CloudRun {
    pub fn new(job: String) -> Self {
        Self {
            job,
            gpu: false,
            token: gcs::MetadataToken::default(),
        }
    }
    /// `cloud-run-gpu`: the job whose task has an L4 (13:14:7q).
    pub fn gpu(job: String) -> Self {
        Self {
            gpu: true,
            ..Self::new(job)
        }
    }
    /// The error for a run call answered 403 or 404: the job does not exist, or this server may not see it (13:14:7q).
    pub fn missing(job: &str, status: u16) -> ApiError {
        let name = job.rsplit('/').next().unwrap_or(job);
        ApiError(
            StatusCode::NOT_FOUND,
            format!("film job {name} not found or not runnable: {status}"),
        )
    }
    /// The run request's body.
    pub fn body(kind: &str, ticket: &str) -> Value {
        json!({"overrides": {"containerOverrides": [{"env": [
            {"name": "DMA_FILM_TICKET", "value": ticket},
            {"name": "DMA_FILM_KIND", "value": kind},
        ]}]}})
    }
}
#[async_trait::async_trait]
impl Dispatch for CloudRun {
    fn name(&self) -> &str {
        if self.gpu {
            "cloud-run-gpu"
        } else {
            "cloud-run"
        }
    }
    fn gpu(&self) -> bool {
        self.gpu
    }
    async fn start(&self, kind: &str, _date_id: DateId, ticket: &str) -> Result<()> {
        let tok = self.token.get().await?;
        let r = self
            .token
            .client()
            .post(format!("https://run.googleapis.com/v2/{}:run", self.job))
            .bearer_auth(tok)
            .json(&Self::body(kind, ticket))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("film job could not be started"))?;
        let status = r.status();
        if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::NOT_FOUND {
            return Err(Self::missing(&self.job, status.as_u16()));
        }
        if !status.is_success() {
            tracing::warn!(%status, "the film job was not started");
            return Err(ApiError::unavailable(format!(
                "film job could not be started: {status}"
            )));
        }
        Ok(())
    }
}

/// `modal`: posts `{kind, date_id, ticket, server}` to the `start` endpoint of deploy/modal/film.py (13:14:7p, 13:14:7q)
/// with the workspace's Modal API token as `X-Modal-Token-Id` and `X-Modal-Token-Secret`; the endpoint spawns
/// `dma-film work` on an NVIDIA GPU with that token and answers at once. The ticket goes only in the request's body
/// and is never logged; any refusal or silence is unavailable, so a chain goes on.
pub struct Modal {
    url: String,
    token_id: String,
    token_secret: String,
    server: String,
    client: reqwest::Client,
}
impl Modal {
    /// `url` the endpoint, `server` the address the worker calls back (13:14:7g).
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
    /// From `DMA_FILM_MODAL_URL`, `DMA_MODAL_TOKEN_ID`, `DMA_MODAL_TOKEN_SECRET` and the address its workers call:
    /// `DMA_FILM_SERVER_URL`, else `DMA_PUBLIC_ORIGIN` (13:14:7q).
    pub fn from_env() -> std::result::Result<Self, String> {
        let need = |k: &str| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| format!("DMA_FILM_DISPATCH modal needs {k} (Bible 13:14:7q)"))
        };
        let url = need("DMA_FILM_MODAL_URL")?;
        let (id, secret) = (need("DMA_MODAL_TOKEN_ID")?, need("DMA_MODAL_TOKEN_SECRET")?);
        let server = need("DMA_FILM_SERVER_URL").or_else(|_| need("DMA_PUBLIC_ORIGIN"))?;
        Ok(Self::new(url, id, secret, server))
    }
    /// The start request's body.
    pub fn body(&self, kind: &str, date_id: DateId, ticket: &str) -> Value {
        json!({"kind": kind, "date_id": date_id.to_string(), "ticket": ticket, "server": self.server})
    }
}
#[async_trait::async_trait]
impl Dispatch for Modal {
    fn name(&self) -> &str {
        "modal"
    }
    fn gpu(&self) -> bool {
        true
    }
    fn whole_first(&self) -> bool {
        true
    }
    async fn start(&self, kind: &str, date_id: DateId, ticket: &str) -> Result<()> {
        let r = self
            .client
            .post(&self.url)
            .header("X-Modal-Token-Id", &self.token_id)
            .header("X-Modal-Token-Secret", &self.token_secret)
            .json(&self.body(kind, date_id, ticket))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("modal could not be reached"))?;
        if !r.status().is_success() {
            tracing::warn!(status = %r.status(), "modal did not start the film worker");
            return Err(ApiError::unavailable(format!(
                "modal did not start the film worker: {}",
                r.status()
            )));
        }
        Ok(())
    }
}

/// The film renderer's configuration and per-server state.
#[derive(Clone)]
pub struct Film {
    pub dispatch: Arc<dyn Dispatch>,
    /// Signs the server's own read and upload links (13:14:7i).
    pub link_key: [u8; 32],
    /// The ElevenLabs key handed to ticketed workers with their claim, set only when a dispatcher starts workers on
    /// a host that keeps no secrets of ours (`modal`, 13:14:7h, 13:14:7p).
    pub voice_key: Option<String>,
    /// Uploads under way through the server's own upload links, by object.
    partials: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}
impl Default for Film {
    fn default() -> Self {
        let mut k = [0u8; 32];
        use rand::RngCore;
        rand::rngs::OsRng.fill_bytes(&mut k);
        Self {
            dispatch: Arc::new(Poll),
            link_key: k,
            voice_key: None,
            partials: Default::default(),
        }
    }
}
impl Film {
    /// The link key derived from the server's encryption key, so every instance signs alike (13:14:7i).
    pub fn derive_link_key(encryption_key: &[u8; 32]) -> [u8; 32] {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(encryption_key).expect("any key length");
        m.update(b"dma film links");
        m.finalize().into_bytes().into()
    }
    fn sign(&self, payload: &str) -> String {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&self.link_key).expect("any key length");
        m.update(payload.as_bytes());
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!(
            "{}.{}",
            b64.encode(payload),
            b64.encode(m.finalize().into_bytes())
        )
    }
    /// The payload of a link this server signed that has not expired.
    fn verify(&self, token: &str) -> Option<String> {
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let (p, sig) = token.split_once('.')?;
        let payload = String::from_utf8(b64.decode(p).ok()?).ok()?;
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&self.link_key).expect("any key length");
        m.update(payload.as_bytes());
        m.verify_slice(&b64.decode(sig).ok()?).ok()?;
        let (rest, exp) = payload.rsplit_once('\n')?;
        (exp.parse::<i64>().ok()? > Utc::now().timestamp()).then(|| rest.to_string())
    }
    /// A read link to `object`, as a path on this server (13:14:7i); the worker puts its server's address before it.
    pub fn read_link(&self, object: &str) -> String {
        let exp = (Utc::now() + Duration::hours(TICKET_HOURS)).timestamp();
        format!(
            "/api/v1/film/blob/{}",
            self.sign(&format!("{object}\n{exp}"))
        )
    }
    fn put_link(&self, object: &str, size: u64) -> String {
        let exp = (Utc::now() + Duration::hours(TICKET_HOURS)).timestamp();
        format!(
            "/api/v1/film/put/{}",
            self.sign(&format!("{object}\n{size}\n{exp}"))
        )
    }
}

/// The date's seed (13:14:7i): the first eight bytes of SHA-256 of its id, big-endian.
pub fn seed(id: DateId) -> u64 {
    let h = Sha256::digest(id.to_string().as_bytes());
    u64::from_be_bytes(h[..8].try_into().expect("eight bytes"))
}

/// Where a film job's files go (13:14:7i): under the render folder, so clean-up and erasure take them.
pub fn film_prefix(id: DateId) -> String {
    format!("{}film/", render_queue::checkpoint_prefix(id))
}
/// Whether an object under a date's render folder is the film renderer's own folder.
pub fn film_owned(id: DateId, object: &str) -> bool {
    object.starts_with(&film_prefix(id))
}
fn upload_name(attempt: u32) -> String {
    format!("upload-{attempt}.mp4")
}
/// Whether a worker may upload a file of this name and size (13:14:7i).
fn allowed_upload(name: &str, size: u64, attempt: u32) -> bool {
    let speech = |p: &str| {
        name.strip_prefix(p)
            .and_then(|r| r.strip_suffix(".json"))
            .is_some_and(|k| k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if speech("speech/dlg-") || speech("speech/tts-") {
        return (2..=MAX_SPEECH_BYTES).contains(&size);
    }
    // 13:14:5i: a run and its init, under `live-<key>/`.
    if let Some((key, file)) = name.strip_prefix("live-").and_then(|r| r.split_once('/')) {
        let run = file
            .strip_prefix("run-")
            .and_then(|r| r.strip_suffix(".m4s"))
            .is_some_and(|n| n.len() == 7 && n.bytes().all(|b| b.is_ascii_digit()));
        return is_key(key)
            && (file == "init.mp4" || run)
            && (1..=render_queue::MAX_UPLOAD_VIDEO_BYTES).contains(&size);
    }
    name == upload_name(attempt)
        && (render_queue::MIN_VIDEO_BYTES..=render_queue::MAX_UPLOAD_VIDEO_BYTES).contains(&size)
}
fn content_type(name: &str) -> &'static str {
    if name.ends_with(".json") {
        "application/json"
    } else if name.ends_with(".m4s") {
        "video/iso.segment"
    } else if name.ends_with(".jpg") {
        "image/jpeg"
    } else if name.ends_with(".vtt") {
        "text/vtt; charset=utf-8"
    } else {
        "video/mp4"
    }
}

/// A ticket (13:14:7i): `ft_<date id>_<random>`.
fn new_ticket(id: DateId) -> String {
    security::random_token(&format!("ft_{id}_"))
}
fn ticket_date(t: &str) -> Option<DateId> {
    let rest = t.strip_prefix("ft_")?;
    let (id, _) = rest.split_once('_')?;
    Some(DateId(id.parse().ok()?))
}

/// The art a seat is drawn from (13:14:3l): its pointer's name and the facing it needs.
pub fn seat_ref(slot: usize, kit: Option<CharacterJobId>, default_kit: Option<&str>) -> String {
    match (default_kit, kit) {
        (Some(d), _) => format!("default-{}", d.replace('/', "-")),
        (None, Some(k)) => format!("kit-{k}"),
        (None, None) => format!("builtin-{}", render_queue::PLACEHOLDER_RIGS[slot]),
    }
}
pub fn ref_object(name: &str) -> String {
    format!("film/ref/{ATLAS_VERSION}/{name}.json")
}
/// The left seat (slot 0) faces right, the right seat left (13:14:3l).
pub fn facing(slot: usize) -> &'static str {
    if slot == 0 { "right" } else { "left" }
}

async fn read_json(s: &AppState, object: &str) -> Option<Value> {
    let b = s.videos.get(object).await.ok()?;
    serde_json::from_slice(&b).ok()
}

/// What a try is drawn from: the scene pack, the two atlases and the song, or the missing pointer's name.
async fn art(
    s: &AppState,
    id: DateId,
    scene: &str,
    seats: &[String; 2],
) -> std::result::Result<(FilmFile, [FilmFile; 2], Option<FilmFile>, String), String> {
    let scene_ref = ref_object(&format!("scene-{scene}"));
    let sp = read_json(s, &scene_ref)
        .await
        .ok_or_else(|| scene_ref.clone())?;
    let pack = sp["pack"]
        .as_str()
        .ok_or_else(|| scene_ref.clone())?
        .to_string();
    let mut atlases = vec![];
    let mut identity = pack.clone();
    for (slot, r) in seats.iter().enumerate() {
        let o = ref_object(r);
        let p = read_json(s, &o).await.ok_or_else(|| o.clone())?;
        let obj = p[facing(slot)]
            .as_str()
            .ok_or_else(|| format!("{o} ({} seat)", facing(slot)))?
            .to_string();
        identity.push('|');
        identity.push_str(&obj);
        atlases.push(FilmFile {
            name: format!("seat{slot}.tar.zst"),
            url: s.film.read_link(&obj),
        });
    }
    let liked: Vec<String> = sp["music"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let song = pick_song(
        read_json(s, "art/music/library.json").await.as_ref(),
        &liked,
        seed(id),
    )
    .map(|f| FilmFile {
        name: f.clone(),
        url: s.film.read_link(&format!("art/music/{f}")),
    });
    let [a, b]: [FilmFile; 2] = atlases.try_into().map_err(|_| "atlases".to_string())?;
    Ok((
        FilmFile {
            name: "scene.tar.zst".into(),
            url: s.film.read_link(&pack),
        },
        [a, b],
        song,
        identity,
    ))
}

/// 13:14:5h, 13:14:7i: the date's song, the seed's pick among the library's songs of the scene's styles (all of
/// them when none of those styles is in the library).
pub fn pick_song(library: Option<&Value>, styles: &[String], seed: u64) -> Option<String> {
    let all: Vec<&Value> = library?
        .as_array()?
        .iter()
        .filter(|s| s["file"].as_str().is_some())
        .collect();
    let liked: Vec<&Value> = all
        .iter()
        .copied()
        .filter(|s| {
            s["style"]
                .as_str()
                .is_some_and(|x| styles.iter().any(|y| y == x))
        })
        .collect();
    let pool = if liked.is_empty() { all } else { liked };
    if pool.is_empty() {
        return None;
    }
    pool[(seed % pool.len() as u64) as usize]["file"]
        .as_str()
        .map(String::from)
}

fn job_view(j: &FilmJobRecord) -> &FilmJob {
    &j.job
}

/// The render job's `renderer` when the film renderer draws the date (13:14:5k).
pub const FILM: &str = "film";

/// A date's main film job, made at its first line (13:14:5k).
fn main_record(t: &store::DateRecord) -> FilmJobRecord {
    FilmJobRecord {
        humans: t.humans,
        agents: t.agents,
        job: FilmJob {
            date_id: t.id,
            purpose: FilmPurpose::Main,
            status: FilmStatus::Queued,
            voiced: t.narrated,
            created_at: Utc::now(),
            attempts: 0,
            failures: 0,
            dispatched_at: None,
            claimed_at: None,
            seen_at: None,
            finished_at: None,
            error: None,
            video_object: None,
            ticket_hash: None,
            ticket_attempt: None,
            ticket_expires_at: None,
            progress: None,
            kind: None,
            runs: vec![],
            paused_with: None,
        },
        parts: vec![],
        stream_kept: false,
        confessional: None,
    }
}

/// 13:14:5n: makes a captioned main film job voiced, inside the caller's transaction: its runs and a stream's
/// served parts are forgotten (their key says captioned) and it is queued again with no ticket, claim or pause, so
/// a try under way is over and a delivered job is drawn again. False (and nothing changed) for any other job.
pub fn voice_job(j: &mut FilmJobRecord) -> bool {
    if j.job.purpose != FilmPurpose::Main || j.job.voiced {
        return false;
    }
    j.job.voiced = true;
    requeue(j);
    true
}

/// 13:4:3c: a main job drawn cut at 5:00 is queued again from its first line once the full length is paid. False (and
/// nothing changed) for any other job.
pub fn full_length_job(j: &mut FilmJobRecord) -> bool {
    if j.job.purpose != FilmPurpose::Main {
        return false;
    }
    requeue(j);
    true
}

/// Queues a main job again from its first line (13:14:5n, 13:14:5o).
fn requeue(j: &mut FilmJobRecord) {
    j.job.runs.clear();
    j.parts.clear();
    j.job.status = FilmStatus::Queued;
    j.job.failures = 0;
    j.job.error = None;
    j.job.progress = None;
    j.job.kind = None;
    j.job.paused_with = None;
    j.job.dispatched_at = None;
    j.job.claimed_at = None;
    j.job.seen_at = None;
    j.job.finished_at = None;
    j.job.ticket_hash = None;
    j.job.ticket_attempt = None;
    j.job.ticket_expires_at = None;
}

/// 13:4:2f: the operator's retry of a video that failed for good: its main film job is queued again from its first
/// line (made, for a render job the Python worker failed before milestone 9) and mirrored onto the render job; the
/// film sweep dispatches it. `attempts` keeps counting. Nothing is charged. Returns the render job as it was when it
/// is in any other status (and changes nothing).
pub async fn requeue_failed(store: &dyn Store, id: DateId) -> Result<std::result::Result<RenderJob, RenderJob>> {
    store::transact(store, txn!(tx => {
        let mut r: RenderJobRecord = tx
            .load(&id.to_string())
            .await?
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no render job for that date".into()))?;
        if r.job.status != RenderStatus::Failed {
            return Ok(Err(r.job));
        }
        let mut j = match tx.load::<FilmJobRecord>(&id.to_string()).await?.filter(|f| f.job.purpose == FilmPurpose::Main) {
            Some(j) => j,
            None => {
                let t: store::DateRecord = tx
                    .load(&id.to_string())
                    .await?
                    .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no date for that render job".into()))?;
                main_record(&t)
            }
        };
        requeue(&mut j);
        // Mirrored here rather than by `save_job`, which reads the render job as it was before this transaction.
        r.job.renderer = Some(FILM.into());
        mirror(&j.job, &mut r.job);
        tx.save(&j)?;
        tx.save(&r)?;
        Ok(Ok(r.job))
    }))
    .await
}

/// 13:14:5n: a captioned main job of a date bought voiced whose voicing has not failed.
pub fn needs_voice(t: &store::DateRecord, j: &FilmJob) -> bool {
    t.narrated && t.voice_failed.is_none() && j.purpose == FilmPurpose::Main && !j.voiced
}

/// The render job's view of a main film job (13:14:5k).
pub fn mirror(f: &FilmJob, r: &mut RenderJob) {
    r.status = match f.status {
        FilmStatus::Queued => RenderStatus::Queued,
        FilmStatus::Running => RenderStatus::Rendering,
        FilmStatus::Done => RenderStatus::Done,
        FilmStatus::Failed => RenderStatus::Failed,
    };
    r.attempts = f.attempts;
    r.failures = f.failures;
    r.claimed_at = f.claimed_at;
    r.finished_at = f.finished_at;
    r.error = f.error.clone();
    r.progress = f.progress.clone();
    if f.video_object.is_some() {
        r.video_object = f.video_object.clone();
    }
}

/// Saves a film job; a main one is mirrored onto the date's render job when it has one (13:14:5k).
async fn save_job(tx: &mut dyn store::Tx, j: &FilmJobRecord) -> Result<()> {
    let render = if j.job.purpose == FilmPurpose::Main {
        tx.load::<RenderJobRecord>(&j.job.date_id.to_string())
            .await?
            .filter(|r| r.job.renderer.as_deref() == Some(FILM))
    } else {
        None
    };
    tx.save(j)?;
    if let Some(mut r) = render {
        mirror(&j.job, &mut r.job);
        tx.save(&r)?;
    }
    Ok(())
}

/// 13:14:5j: the first line said in `say_goodbye`: the first whose estimated start is within 30 s of the
/// scheduled end, or the first that sets `wants_to_end`.
pub fn goodbye_from(lines: &[TurnLine], scheduled_secs: u32) -> Option<usize> {
    let end = f64::from(scheduled_secs) - 30.0;
    let mut at = 0.0;
    for (i, l) in lines.iter().enumerate() {
        if at >= end || l.line.wants_to_end {
            return Some(i);
        }
        at += dma_proto::turn::estimated_secs(std::slice::from_ref(l));
    }
    None
}

/// The server's measure of a line's voiced text (13:14:5j, 13:14:5m): the worker's own.
fn voiced_len(l: &TurnLine) -> usize {
    dma_proto::film::voiced_chars(&l.line.say, &l.line.tone)
}

/// 13:14:5k: the kind of try the date needs now, if any.
pub fn start_kind(t: &store::DateRecord, j: &FilmJob) -> Option<&'static str> {
    if t.status != TurnDateStatus::Live {
        return Some(if j.runs.is_empty() { WHOLE } else { STRETCH });
    }
    if j.paused_with.is_some_and(|n| t.lines.len() <= n) {
        return None;
    }
    if goodbye_from(&t.lines, t.scheduled_secs).is_some() {
        return Some(STAY);
    }
    let drawn = j.runs.last().map_or(0, |r| r.lines).min(t.lines.len());
    // 13:15:6h: a streamed date has a try stay with it whenever a line is not yet drawn.
    if t.stream.is_some() {
        return (t.lines.len() > drawn).then_some(STAY);
    }
    if t.narrated {
        let sizes: Vec<usize> = t.lines.iter().map(voiced_len).collect();
        (closed_lines(&sizes, None, false, dma_proto::film::SPEECH_RUN) > drawn).then_some(STRETCH)
    } else {
        (dma_proto::turn::estimated_secs(&t.lines[drawn..]) >= 60.0).then_some(STRETCH)
    }
}

/// 13:14:5k: the start rules, after every line and every ending: the main job is made at the date's first line and a
/// try started when the date needs one. Returns whether a try was started.
pub async fn on_line(s: &AppState, id: DateId) -> bool {
    let kind = store::transact(&*s.store, txn!(tx => {
        let Some(t): Option<store::DateRecord> = tx.load(&id.to_string()).await? else { return Ok(None) };
        if t.lines.is_empty() {
            return Ok(None);
        }
        let render: Option<RenderJobRecord> = tx.load(&id.to_string()).await?;
        let job = match tx.load::<FilmJobRecord>(&id.to_string()).await? {
            // 13:14:5n: a job made captioned before its voices were paid is voiced before any try starts.
            Some(mut j) if needs_voice(&t, &j.job) && j.job.status != FilmStatus::Done => {
                voice_job(&mut j);
                save_job(tx, &j).await?;
                tracing::warn!(%id, "a captioned film job of a voiced date was voiced by the start rules");
                j
            }
            Some(j) => j,
            None => {
                // a date the Python worker began before milestone 9, or one over the free allowance, is not the film's
                // (an over-limit one becomes `queued` when its voices are bought, and is then)
                if render.as_ref().is_some_and(|r| r.job.status != RenderStatus::Queued || r.job.attempts > 0) {
                    return Ok(None);
                }
                // 13:15:5b: a paid stream is drawn even past the free weekly limit; 13:5:4f: a comped human's
                // agent is never counted against it.
                // 13:6:3g, 13:6:11a, 13:6:11b: a free captioned video needs a verified side while sign-up is open,
                // pauses with free spending, and is counted against the day's cap when its job is made.
                // (a date already queued by `enqueue_if_finished` was decided, and counted, there)
                if render.is_none() && !t.narrated && t.stream.is_none() {
                    match render_queue::free_video(s, tx, &t, Utc::now()).await? {
                        render_queue::FreeVideo::Refused(_) => return Ok(None),
                        render_queue::FreeVideo::Free => {
                            let cap = s.free_spend_cap_cents;
                            let a = crate::free_spend::tx_charge(tx, cap, crate::free_spend::Kind::Captioned, Utc::now()).await?;
                            crate::free_spend::spawn_send(s, a);
                        }
                        render_queue::FreeVideo::Exempt => {}
                    }
                }
                let j = main_record(&t);
                tx.save(&j)?;
                if let Some(mut r) = render {
                    r.job.renderer = Some(FILM.into());
                    tx.save(&r)?;
                }
                j
            }
        };
        if job.job.purpose != FilmPurpose::Main || job.job.status != FilmStatus::Queued {
            return Ok(None);
        }
        Ok(start_kind(&t, &job.job))
    }))
    .await;
    match kind {
        Ok(Some(k)) => dispatch_one(s, id, k).await,
        Ok(None) => false,
        Err(e) => {
            tracing::warn!(%id, error = %e.1, "the film start rules could not run");
            false
        }
    }
}

/// Deletes every object under `prefix` that `keep` does not keep; a store that cannot list deletes the folder.
pub(crate) async fn delete_except(s: &AppState, prefix: &str, keep: impl Fn(&str) -> bool) {
    match s.videos.list(prefix).await {
        Ok(names) => {
            for n in names.into_iter().filter(|n| !keep(n)) {
                let _ = s.videos.delete(&n).await;
            }
        }
        Err(_) => tracing::warn!(prefix, "could not list the render folder to clear it"),
    }
}

/// Makes a ticket for the job's next try of `kind` and starts a worker with it (13:14:7i), when the job is queued
/// and no ticket of its is still waiting to be claimed; for a `poll` worker, marks the job ready to claim.
pub async fn dispatch_one(s: &AppState, id: DateId, kind: &str) -> bool {
    debug_assert!(KINDS.contains(&kind), "unknown film kind {kind}");
    let starts = s.film.dispatch.starts();
    let ticket = new_ticket(id);
    let hash = security::token_hash(&ticket);
    let h = &hash;
    let made = store::transact(&*s.store, txn!(tx => {
        let Some(mut j): Option<FilmJobRecord> = tx.load(&id.to_string()).await? else { return Ok(None) };
        let now = Utc::now();
        if j.job.status != FilmStatus::Queued
            || j.job.dispatched_at.is_some_and(|t| t + Duration::minutes(LEASE_MINUTES) > now)
        {
            return Ok(None);
        }
        j.job.kind = Some(kind.to_string());
        if starts {
            j.job.ticket_hash = Some(h.clone());
            j.job.ticket_attempt = Some(j.job.attempts + 1);
            j.job.ticket_expires_at = Some(now + Duration::hours(TICKET_HOURS));
            j.job.dispatched_at = Some(now);
        }
        save_job(tx, &j).await?;
        Ok(Some(()))
    }))
    .await;
    if !matches!(made, Ok(Some(()))) || !starts {
        return false;
    }
    match s.film.dispatch.start(kind, id, &ticket).await {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(%id, error = %e.1, "the film worker was not started; the sweep tries again");
            // 13:10:1e: a job that never starts never fails, so nothing else would tell the operator. With a chain
            // (13:14:7g) this is reached only when every dispatcher in it fell through or one stopped it.
            crate::alerts::notify(
                s,
                crate::alerts::FILM_DISPATCH_FAILED,
                &format!("date {id}: {}; the sweep tries again each minute", e.1),
            )
            .await;
            let _ = store::transact(
                &*s.store,
                txn!(tx => {
                    if let Some(mut j) = tx.load::<FilmJobRecord>(&id.to_string()).await?
                        && j.job.ticket_hash.as_deref() == Some(h.as_str())
                    {
                        j.job.dispatched_at = None;
                        save_job(tx, &j).await?;
                    }
                    Ok(())
                }),
            )
            .await;
            false
        }
    }
}

/// A film try that went quiet, or a ticket never claimed, within the lease (13:14:7i).
pub fn stalled(j: &FilmJob, now: DateTime<Utc>) -> bool {
    let lease = Duration::minutes(LEASE_MINUTES);
    match j.status {
        FilmStatus::Running => j.seen_at.or(j.claimed_at).is_none_or(|t| t + lease < now),
        FilmStatus::Queued => j.dispatched_at.is_some_and(|t| t + lease < now),
        _ => false,
    }
}

/// The sweep's part (13:14:7i): quiet tries are bad tries, then every queued job without a live ticket is
/// dispatched. Returns how many jobs changed.
pub async fn sweep(s: &AppState, now: DateTime<Utc>) -> usize {
    let jobs = s
        .store
        .find::<FilmJobRecord>(
            store::Query::of::<FilmJobRecord>()
                .is_in(
                    "status",
                    vec![
                        store::tag(&FilmStatus::Queued),
                        store::tag(&FilmStatus::Running),
                    ],
                )
                .asc("created_at")
                .limit(SWEEP_LIMIT),
        )
        .await
        .unwrap_or_default();
    let mut changed = 0;
    for j in &jobs {
        if stalled(&j.job, now) {
            let id = j.job.date_id;
            let what = if j.job.status == FilmStatus::Running {
                "stopped responding"
            } else {
                "was never claimed"
            };
            if let Some((attempt, last)) = bad_try(s, id, None, &format!("film try {what}")).await {
                changed += 1;
                tracing::warn!(%id, attempt, last, "film try {what}");
            }
        }
    }
    // 13:14:7n: machines that outlived their try are deleted (they are not jobs, so not counted).
    s.film.dispatch.sweep(s, now).await;
    for j in jobs {
        let started = match j.job.purpose {
            // 14:2:1w: a confessional clip has no date of its own for the start rules; it is simply dispatched.
            FilmPurpose::Main if j.confessional.is_some() => {
                j.job.status == FilmStatus::Queued && dispatch_one(s, j.job.date_id, WHOLE).await
            }
            FilmPurpose::Main => on_line(s, j.job.date_id).await,
            // 13:14:10n: shadows are no longer drawn; an old record is never dispatched.
            FilmPurpose::Shadow => false,
        };
        if started {
            changed += 1;
        }
    }
    changed
}

/// Counts a bad try: back to `queued`, or `failed` after the third (13:4:2b). `attempt` names the try that
/// reports it (none for the sweep, which re-checks the lease). Returns the try and whether it was the last.
async fn bad_try(
    s: &AppState,
    id: DateId,
    attempt: Option<u32>,
    error: &str,
) -> Option<(u32, bool)> {
    let error: String = error.chars().take(500).collect();
    let e = &error;
    let r = store::transact(&*s.store, txn!(tx => {
        let Some(mut j): Option<FilmJobRecord> = tx.load(&id.to_string()).await? else { return Ok(None) };
        match attempt {
            Some(a) => {
                if j.job.status != FilmStatus::Running || j.job.attempts != a {
                    return Err(stale_claim());
                }
            }
            None => {
                if !stalled(&j.job, Utc::now()) {
                    return Ok(None);
                }
            }
        }
        j.job.failures += 1;
        j.job.error = Some(e.clone());
        j.job.status = if j.job.failures >= MAX_FAILURES { FilmStatus::Failed } else { FilmStatus::Queued };
        j.job.dispatched_at = None;
        j.job.ticket_hash = None;
        j.job.ticket_attempt = None;
        j.job.ticket_expires_at = None;
        j.job.progress = None;
        let n = j.job.attempts.max(1);
        // 13:14:5o: a voiced date whose voicing failed for good is drawn captioned and its voices given back.
        if j.job.status == FilmStatus::Failed && j.job.purpose == FilmPurpose::Main && j.job.voiced
            && let Some(mut t) = tx.load::<store::DateRecord>(&id.to_string()).await?
            && t.narrated
            && t.voice_failed.is_none()
        {
            t.voice_failed = Some(e.clone());
            tx.save(&t)?;
            j.job.voiced = false;
            requeue(&mut j);
            save_job(tx, &j).await?;
            return Ok(Some((n, false, j.job.purpose, true, false)));
        }
        save_job(tx, &j).await?;
        Ok(Some((n, j.job.status == FilmStatus::Failed, j.job.purpose, false, j.confessional.is_some())))
    }))
    .await
    .ok()
    .flatten()?;
    let (n, last, purpose, voice_failed, clip) = r;
    if voice_failed {
        let given = crate::purchases::refund_voiced(s, id).await;
        crate::alerts::notify_each(
            s,
            crate::alerts::VOICE_FAILED,
            &format!("film {id}: voicing failed for good after {n} tries ({error}); drawn captioned instead. {given}"),
        )
        .await;
        on_line(s, id).await;
        return Some((n, false));
    }
    let what = if purpose == FilmPurpose::Shadow { "film shadow" } else if clip { "confessional clip" } else { "film" };
    crate::alerts::on_job_failed(
        s,
        crate::alerts::RENDER_FAILED,
        &format!("{what} {id}"),
        n,
        last,
        &error,
    )
    .await;
    Some((n, last))
}

/// The worker's per-job routes (13:14:7i), behind `gone_when_erased`.
pub fn job_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/worker/film/{id}/progress", post(progress))
        .route("/api/v1/worker/film/{id}/upload", post(upload))
        .route("/api/v1/worker/film/{id}/finished", post(finished))
        .route("/api/v1/worker/film/{id}/fail", post(fail))
        .route("/api/v1/worker/film/{id}/reel", post(reel_upload_start))
        .route("/api/v1/worker/film/{id}/reel/finished", post(reel_upload_finished))
        .route("/api/v1/worker/film/{id}/runs", post(runs))
        .route("/api/v1/worker/film/{id}/lines/wait", post(lines_wait))
        .route("/api/v1/worker/film/{id}/pause", post(pause))
        .route_layer(axum::middleware::from_fn_with_state(state.clone(), gone_when_erased))
        .with_state(state)
}

/// What a worker is told when its job's date was erased (13:14:7i): stop the try, report nothing.
pub const GONE: &str = "this date was erased; stop the try";

/// 13:14:7i: a 403 for a film job whose record is gone becomes 410 Gone, but only for the worker token or a ticket
/// naming that date, so the worker stops quietly and a stranger still learns nothing about which dates existed.
async fn gone_when_erased(
    State(s): State<AppState>,
    Path(params): Path<std::collections::HashMap<String, String>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let bearer = crate::auth::bearer(req.headers()).map(str::to_string);
    let r = next.run(req).await;
    if r.status() != StatusCode::FORBIDDEN {
        return r;
    }
    let Some(id) = params.get("id").and_then(|v| v.parse().ok()).map(DateId) else { return r };
    let Some(bearer) = bearer else { return r };
    let by_token = s.worker_token.as_deref().is_some_and(|w| ct_eq(w.as_bytes(), bearer.as_bytes()));
    if !by_token && ticket_date(&bearer) != Some(id) {
        return r;
    }
    match s.store.load::<FilmJobRecord>(&id.to_string()).await {
        Ok(None) => ApiError(StatusCode::GONE, GONE.into()).into_response(),
        _ => r,
    }
}

/// Whether the bearer may act for try `attempt` of this job: the worker token, or that try's ticket (13:14:7i).
fn authorized(s: &AppState, h: &HeaderMap, j: &FilmJob, attempt: u32) -> Result<()> {
    let got = crate::auth::bearer(h).ok_or_else(ApiError::unauthorized)?;
    if s.worker_token
        .as_deref()
        .is_some_and(|w| ct_eq(w.as_bytes(), got.as_bytes()))
    {
        return Ok(());
    }
    let ok = got.starts_with("ft_")
        && j.ticket_hash
            .as_deref()
            .is_some_and(|t| ct_eq(t.as_bytes(), security::token_hash(got).as_bytes()))
        && j.ticket_attempt == Some(attempt)
        && j.ticket_expires_at.is_some_and(|e| e > Utc::now());
    if ok {
        Ok(())
    } else {
        Err(ApiError::unauthorized())
    }
}
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The job, when `attempt` is its current try and the bearer may act for it (401, 403 or 409 otherwise).
async fn current(s: &AppState, h: &HeaderMap, id: DateId, attempt: u32) -> Result<FilmJobRecord> {
    let j: FilmJobRecord = db::load_or_403(s, id).await?;
    authorized(s, h, &j.job, attempt)?;
    if j.job.status != FilmStatus::Running || j.job.attempts != attempt {
        return Err(stale_claim());
    }
    Ok(j)
}

/// `POST /api/v1/worker/film/claim` (13:14:7i).
pub(crate) async fn claim(State(s): State<AppState>, h: HeaderMap) -> Result<Response> {
    let bearer = crate::auth::bearer(&h)
        .ok_or_else(ApiError::unauthorized)?
        .to_string();
    let by_token = s
        .worker_token
        .as_deref()
        .is_some_and(|w| ct_eq(w.as_bytes(), bearer.as_bytes()));
    let id = if by_token {
        let queued = s
            .store
            .find::<FilmJobRecord>(
                store::Query::of::<FilmJobRecord>()
                    .eq("status", store::tag(&FilmStatus::Queued))
                    .asc("created_at")
                    .limit(SWEEP_LIMIT),
            )
            .await?;
        match queued.iter().find(|j| j.job.kind.is_some()) {
            Some(j) => j.job.date_id,
            None => return Ok(StatusCode::NO_CONTENT.into_response()),
        }
    } else {
        ticket_date(&bearer).ok_or_else(ApiError::unauthorized)?
    };
    let hash = security::token_hash(&bearer);
    let hash = &hash;
    let claimed = store::transact(&*s.store, txn!(tx => {
        let Some(mut j): Option<FilmJobRecord> = tx.load(&id.to_string()).await? else {
            return Err(ApiError::unauthorized());
        };
        let now = Utc::now();
        if !by_token {
            let ok = j.job.ticket_hash.as_deref().is_some_and(|t| ct_eq(t.as_bytes(), hash.as_bytes()))
                && j.job.ticket_expires_at.is_some_and(|e| e > now);
            if !ok {
                return Err(ApiError::unauthorized());
            }
            if j.job.status != FilmStatus::Queued || j.job.ticket_attempt != Some(j.job.attempts + 1) {
                return Err(ApiError(StatusCode::CONFLICT, "this ticket was used or its try is over".into()));
            }
        } else if j.job.status != FilmStatus::Queued {
            return Ok(None);
        } else {
            // A poll worker's try needs no ticket; one waiting for a dispatched worker is void.
            j.job.ticket_hash = None;
            j.job.ticket_expires_at = None;
        }
        j.job.attempts += 1;
        j.job.ticket_attempt = Some(j.job.attempts);
        j.job.status = FilmStatus::Running;
        j.job.claimed_at = Some(now);
        j.job.seen_at = Some(now);
        j.job.progress = None;
        save_job(tx, &j).await?;
        Ok(Some(j))
    }))
    .await?;
    let Some(j) = claimed else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    match work(&s, &j).await {
        Ok(mut w) => {
            // 13:14:7h: a ticketed worker on a host that keeps none of our secrets is handed the voice key.
            if !by_token {
                w.voice_key = s.film.voice_key.clone();
            }
            Ok(Json(w).into_response())
        }
        Err(missing) => {
            let msg = format!("missing film art: {missing}");
            let _ = bad_try(&s, id, Some(j.job.attempts), &msg).await;
            Err(ApiError(StatusCode::FAILED_DEPENDENCY, msg))
        }
    }
}

/// What one try needs (13:14:7i); the missing art's name when it cannot be drawn.
async fn work(s: &AppState, j: &FilmJobRecord) -> std::result::Result<FilmWork, String> {
    let id = j.job.date_id;
    // 14:2:1w: a confessional clip draws its date's cast and voices under its own id (14:2:1x: alone, on its set).
    let date = j.confessional.map_or(id, |c| c.date);
    let st = s;
    let loaded = store::transact(&*st.store, txn!(tx => {
        let mut t: store::DateRecord = tx.load(&date.to_string()).await?.ok_or_else(ApiError::forbidden)?;
        let ids = t.agents.map(|a| a.to_string());
        let agents = tx.load_many::<store::AgentRecord>(&ids).await?;
        crate::usernames::Names::of_records(agents.iter().flatten()).date(&mut t.date);
        let names = [0, 1].map(|i| agents[i].as_ref().map(|r| r.profile.agent_display_name.clone()).unwrap_or_default());
        let defaults = [0, 1].map(|i| agents[i].as_ref().and_then(crate::default_cast::active_default));
        let mut kits = [None, None];
        for i in 0..2 {
            if defaults[i].is_none()
                && let Some(r) = &agents[i]
            {
                kits[i] = crate::characters::tx_active_kit(tx, r).await?;
            }
        }
        let voices = [0, 1].map(|i| agents[i].as_ref().and_then(crate::voices::chosen_voice_id));
        Ok((t, names, defaults, kits, voices))
    }))
    .await
    .map_err(|e| format!("the date ({})", e.1))?;
    let (t, names, defaults, kits, voices) = loaded;
    let voiced = j.job.voiced;
    let (lines, keep_lines, goodbye, ended, stream) = match j.confessional {
        Some(c) => (clip_lines(&t, c).ok_or("the confessional")?, None, None, true, false),
        None => {
            let (lines, keep_lines) = drawn_lines(&t, voiced);
            let goodbye = goodbye_from(lines, t.scheduled_secs);
            (film_lines(lines), keep_lines, goodbye, t.status != TurnDateStatus::Live, t.stream.is_some())
        }
    };
    let mut scene = crate::turn_date::scene_of(&t).slug.to_string();
    // 14:2:1x: a clip is drawn on its scene's confessional set for that seat, when one is published; else the café.
    if let Some(c) = j.confessional {
        let set = confessional_scene(&scene, c.seat);
        if read_json(s, &ref_object(&format!("scene-{set}"))).await.is_some() {
            scene = set;
        }
    }
    let seats = [0, 1].map(|i| seat_ref(i, kits[i], defaults[i].as_deref()));
    let (scene_pack, atlases, song, art_id) = art(s, date, &scene, &seats).await?;
    let song = song.filter(|_| j.confessional.is_none());
    let speech: Vec<FilmFile> = s
        .videos
        .list(&format!("{}speech/", film_prefix(id)))
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|o| {
            let name = o.rsplit('/').next()?.to_string();
            Some(FilmFile {
                url: s.film.read_link(&o),
                name,
            })
        })
        .collect();
    let held: Vec<FilmRunHeld> = j
        .job
        .runs
        .iter()
        .map(|r| FilmRunHeld {
            run: r.clone(),
            url: s.film.read_link(&run_object(id, &r.key, r.first)),
        })
        .collect();
    let init = j.job.runs.first().map(|r| FilmFile {
        name: "init.mp4".into(),
        url: s
            .film
            .read_link(&format!("{}live-{}/init.mp4", film_prefix(id), r.key)),
    });
    Ok(FilmWork {
        date_id: id,
        attempt: j.job.attempts,
        purpose: j.job.purpose,
        kind: j.job.kind.clone().unwrap_or_else(|| WHOLE.into()),
        voiced,
        seed: seed(date),
        scene,
        names,
        lines,
        ended,
        voices,
        scene_pack,
        atlases,
        song,
        speech,
        goodbye_from: goodbye,
        runs: held,
        init,
        art: art_id,
        keep_lines,
        stream,
        voice_key: None,
        solo: j.confessional.map(|c| c.seat),
    })
}

/// 14:2:1x: the scenes with a confessional set drawn, published (`scene-confessional-<scene>-<seat>`) and shipped as
/// the site's stills (`/assets/scenes/confessional-<scene>-<seat>-800.webp`).
pub const CONFESSIONAL_SETS: &[&str] = &["moon-diner"];

/// 14:2:1x: the site still of a seat's confessional: its set when the scene has one, else the scene's own still.
pub fn confessional_still(scene: &str, seat: usize) -> String {
    if CONFESSIONAL_SETS.contains(&scene) {
        format!("/assets/scenes/{}-800.webp", confessional_scene(scene, seat))
    } else {
        format!("/assets/scenes/{scene}-800.webp")
    }
}

/// 14:2:1x: the scene pack of `scene`'s confessional set with the seat's chair (0 left, 1 right): `confessional-<scene>-<seat>`.
pub fn confessional_scene(scene: &str, seat: usize) -> String {
    format!("confessional-{scene}-{seat}")
}

/// 14:2:1w: a clip's one line, its seat's confessional quote said sincerely; none once the interview is gone.
fn clip_lines(t: &store::DateRecord, c: store::Confessional) -> Option<Vec<FilmLine>> {
    let quote = t.reveal.interviews.get(c.seat)?.as_ref()?.quote.clone();
    Some(vec![FilmLine { say: quote, tone: "sincere".into(), action: store::tag(&DateLineAction::None), slot: c.seat }])
}

/// The lines a try draws and, for a streamed date, how many of them its recording keeps: a stream shows every line
/// live while the free cut of 13:4:3c still applies to the recording (13:15:5b, 13:15:6g).
fn drawn_lines(t: &store::DateRecord, voiced: bool) -> (&[TurnLine], Option<usize>) {
    let cut = render_queue::free_cut(t, voiced);
    match (cut, t.stream.is_some()) {
        (true, true) => (&t.lines[..], Some(render_queue::free_cut_lines(&t.lines))),
        (true, false) => (&t.lines[..render_queue::free_cut_lines(&t.lines)], None),
        _ => (&t.lines[..], None),
    }
}

/// 13:15:3b: the bucket object of the date's song, as a try is given it.
pub async fn song_object(s: &AppState, id: DateId, scene: &str) -> Option<String> {
    let sp = read_json(s, &ref_object(&format!("scene-{scene}"))).await?;
    let liked: Vec<String> = sp["music"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let f = pick_song(
        read_json(s, "art/music/library.json").await.as_ref(),
        &liked,
        seed(id),
    )?;
    Some(format!("art/music/{f}"))
}

/// The date's lines as a film try takes them.
fn film_lines(lines: &[TurnLine]) -> Vec<FilmLine> {
    lines
        .iter()
        .map(|l| FilmLine {
            say: l.line.say.clone(),
            tone: if l.line.tone.is_empty() {
                "warm".into()
            } else {
                l.line.tone.clone()
            },
            action: store::tag(&l.line.action),
            slot: (l.seq % 2) as usize,
        })
        .collect()
}

/// Where a run is kept (13:14:5i).
pub fn run_object(id: DateId, key: &str, first: u64) -> String {
    format!("{}live-{key}/run-{first:07}.m4s", film_prefix(id))
}

fn is_key(k: &str) -> bool {
    k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `POST /api/v1/worker/film/{id}/runs?attempt=N` (13:14:5i): a run is uploaded; the server keeps it, dropping
/// any it held from its first frame on.
pub(crate) async fn runs(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(at): UrlQuery<Attempt>,
    Json(r): Json<FilmRun>,
) -> Result<Json<Value>> {
    current(&s, &h, id, at.attempt).await?;
    if !is_key(&r.key) || r.frames == 0 || r.lines_hash.len() > 64 {
        return Err(ApiError::bad(
            "a run has a 16-hex key, frames and a lines_hash",
        ));
    }
    for o in [
        format!("{}live-{}/init.mp4", film_prefix(id), r.key),
        run_object(id, &r.key, r.first),
    ] {
        if s.videos.size(&o).await?.is_none() {
            return Err(ApiError::bad(format!("upload {o} first")));
        }
    }
    let (attempt, r) = (at.attempt, &r);
    let n = store::transact(
        &*s.store,
        txn!(tx => {
            let mut j: FilmJobRecord = db::tx_load_or_403(tx, id).await?;
            if j.job.status != FilmStatus::Running || j.job.attempts != attempt {
                return Err(stale_claim());
            }
            j.job.runs.retain(|x| x.key == r.key && x.first < r.first);
            let next = j.job.runs.last().map_or(0, |x| x.first + x.frames);
            if r.first != next {
                return Err(ApiError::bad(format!("the next run starts at frame {next}")));
            }
            j.job.runs.push(r.clone());
            j.job.seen_at = Some(Utc::now());
            save_job(tx, &j).await?;
            Ok(j.job.runs.len())
        }),
    )
    .await?;
    Ok(Json(json!({"ok": true, "runs": n})))
}

#[derive(serde::Deserialize)]
pub(crate) struct Have {
    attempt: u32,
    have: usize,
    /// Seconds to wait for more, at most (and by default) 50.
    wait: Option<u64>,
}

/// `POST /api/v1/worker/film/{id}/lines/wait?attempt=N&have=N` (13:14:5k): the date's lines once there are more
/// than `have` or the date has ended, else after 50 s; renews the try's lease.
pub(crate) async fn lines_wait(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(q): UrlQuery<Have>,
) -> Result<Json<FilmLines>> {
    let j = current(&s, &h, id, q.attempt).await?;
    let attempt = q.attempt;
    store::transact(
        &*s.store,
        txn!(tx => {
            let mut j: FilmJobRecord = db::tx_load_or_403(tx, id).await?;
            if j.job.status != FilmStatus::Running || j.job.attempts != attempt {
                return Err(stale_claim());
            }
            j.job.seen_at = Some(Utc::now());
            save_job(tx, &j).await?;
            Ok(())
        }),
    )
    .await?;
    // 14:2:1x: a clip's lines are its one line, already ended; its id is no date, so its date is never read by it.
    if let Some(c) = j.confessional {
        let t: store::DateRecord = db::load_or_403(&s, c.date).await?;
        return Ok(Json(FilmLines {
            lines: clip_lines(&t, c).ok_or_else(ApiError::forbidden)?,
            ended: true,
            goodbye_from: None,
            keep_lines: None,
            stream: false,
        }));
    }
    let (st, have) = (&s, q.have);
    let read = || async move {
        let t: store::DateRecord = db::load_or_403(st, id).await?;
        Ok((t.lines.len() > have || t.status != TurnDateStatus::Live).then_some(t))
    };
    let most = u64::from(crate::turn_date::TurnWaits::DEFAULT_WAIT_SECS);
    let wait = std::time::Duration::from_secs(q.wait.unwrap_or(most).min(most));
    let t = match s.turn_waits.until(wait, read).await? {
        Some(t) => t,
        None => db::load_or_403(&s, id).await?,
    };
    let (lines, keep_lines) = drawn_lines(&t, j.job.voiced);
    Ok(Json(FilmLines {
        lines: film_lines(lines),
        ended: t.status != TurnDateStatus::Live,
        goodbye_from: goodbye_from(lines, t.scheduled_secs),
        keep_lines,
        stream: t.stream.is_some(),
    }))
}

/// `POST /api/v1/worker/film/{id}/pause?attempt=N` (13:14:5k): the try drew what it could; the job waits for the
/// start rules again, which run at once.
pub(crate) async fn pause(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(at): UrlQuery<Attempt>,
) -> Result<Json<Value>> {
    let date = current(&s, &h, id, at.attempt).await?.confessional.map_or(id, |c| c.date);
    let attempt = at.attempt;
    store::transact(
        &*s.store,
        txn!(tx => {
            let t: store::DateRecord = db::tx_load_or_403(tx, date).await?;
            let mut j: FilmJobRecord = db::tx_load_or_403(tx, id).await?;
            if j.job.status != FilmStatus::Running || j.job.attempts != attempt {
                return Err(stale_claim());
            }
            j.job.status = FilmStatus::Queued;
            j.job.dispatched_at = None;
            j.job.ticket_hash = None;
            j.job.ticket_attempt = None;
            j.job.ticket_expires_at = None;
            j.job.progress = None;
            j.job.kind = None;
            j.job.paused_with = Some(t.lines.len());
            save_job(tx, &j).await?;
            Ok(())
        }),
    )
    .await?;
    let started = on_line(&s, id).await;
    Ok(Json(json!({"status": "queued", "started": started})))
}

/// `POST /api/v1/worker/film/{id}/progress?attempt=N`: renews the try's lease (13:4:2d).
pub(crate) async fn progress(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(at): UrlQuery<Attempt>,
    Json(p): Json<ProgressReport>,
) -> Result<Json<Value>> {
    current(&s, &h, id, at.attempt).await?;
    if !matches!(p.stage.as_str(), "preparing" | "rendering") || p.frames_done > p.frames_total {
        return Err(ApiError::bad(
            "stage is preparing or rendering, and frames_done at most frames_total",
        ));
    }
    let (attempt, p) = (at.attempt, &p);
    store::transact(
        &*s.store,
        txn!(tx => {
            let mut j: FilmJobRecord = db::tx_load_or_403(tx, id).await?;
            if j.job.status != FilmStatus::Running || j.job.attempts != attempt {
                return Err(stale_claim());
            }
            let now = Utc::now();
            j.job.seen_at = Some(now);
            j.job.progress = Some(RenderProgress {
                stage: p.stage.clone(),
                frames_done: p.frames_done,
                frames_total: p.frames_total,
                seconds_left: p.seconds_left,
                at: now,
            });
            save_job(tx, &j).await?;
            Ok(())
        }),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

/// `POST /api/v1/worker/film/{id}/upload?attempt=N` (13:14:7i): an upload session for one of the try's files.
pub(crate) async fn upload(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(at): UrlQuery<Attempt>,
    Json(u): Json<FilmUpload>,
) -> Result<Json<Value>> {
    current(&s, &h, id, at.attempt).await?;
    if !allowed_upload(&u.name, u.size, at.attempt) {
        return Err(ApiError::bad(format!(
            "a film try uploads speech/dlg-<key>.json, speech/tts-<key>.json or {} at a size it may have",
            upload_name(at.attempt)
        )));
    }
    let object = format!("{}{}", film_prefix(id), u.name);
    let url = match s
        .videos
        .start_upload(&object, content_type(&u.name), u.size)
        .await?
    {
        Some(url) => url,
        None => s.film.put_link(&object, u.size),
    };
    Ok(Json(json!({"upload_url": url, "object": object})))
}

/// `POST /api/v1/worker/film/{id}/finished?attempt=N` (13:14:7i): the uploaded video is checked and delivered.
pub(crate) async fn finished(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(at): UrlQuery<Attempt>,
    Json(u): Json<UploadSize>,
) -> Result<Json<Value>> {
    let j = current(&s, &h, id, at.attempt).await?;
    // 13:14:5n: a captioned try of a date bought voiced never delivers; the job is voiced and started again.
    if j.job.purpose == FilmPurpose::Main && !j.job.voiced {
        let attempt = at.attempt;
        let voiced = store::transact(&*s.store, txn!(tx => {
            let Some(t): Option<store::DateRecord> = tx.load(&id.to_string()).await? else { return Ok(false) };
            let mut j: FilmJobRecord = db::tx_load_or_403(tx, id).await?;
            if j.job.status != FilmStatus::Running || j.job.attempts != attempt || !needs_voice(&t, &j.job) {
                return Ok(false);
            }
            voice_job(&mut j);
            save_job(tx, &j).await?;
            Ok(true)
        }))
        .await?;
        if voiced {
            tracing::warn!(%id, attempt, "a captioned film try of a voiced date was refused at its end");
            on_line(&s, id).await;
            return Err(ApiError(
                StatusCode::CONFLICT,
                "this date was bought voiced; this captioned try is over and the video is drawn again voiced".into(),
            ));
        }
    }
    let upload = format!("{}{}", film_prefix(id), upload_name(at.attempt));
    match s.videos.size(&upload).await? {
        None => {
            return Err(ApiError::bad(
                "no uploaded video found for this try; upload it first",
            ));
        }
        Some(n) if n != u.size => {
            return Err(ApiError::bad(format!(
                "the uploaded video has {n} bytes, not {}",
                u.size
            )));
        }
        Some(_) => {}
    }
    let head = s.videos.read_prefix(&upload, 16).await?;
    if head.len() < 8 || &head[4..8] != b"ftyp" {
        return Err(ApiError::bad("the uploaded file is not an MP4"));
    }
    // 13:14:10n: only main jobs are drawn since milestone 9; an old shadow record is never claimed again.
    if j.job.purpose != FilmPurpose::Main {
        return Err(stale_claim());
    }
    if let Some(c) = j.confessional {
        return confessional_finished(&s, &j, c, &upload, at.attempt).await;
    }
    let object = render_queue::video_object(id);
    s.videos.copy(&upload, &object).await?;
    let (attempt, obj) = (at.attempt, &object);
    store::transact(
        &*s.store,
        txn!(tx => {
            let mut j: FilmJobRecord = db::tx_load_or_403(tx, id).await?;
            if j.job.status != FilmStatus::Running || j.job.attempts != attempt {
                return Err(stale_claim());
            }
            j.job.status = FilmStatus::Done;
            j.job.finished_at = Some(Utc::now());
            j.job.video_object = Some(obj.clone());
            j.job.error = None;
            j.job.progress = None;
            // 13:14:5l: the ticket stays until it expires, so the try that delivered can send the reel's files.
            save_job(tx, &j).await?;
            Ok(())
        }),
    )
    .await?;
    // 13:14:5k: the render folder (runs and speech) goes; 13:15:6f: a streamed date's runs and init stay 7 days
    // more, so its watch links play the whole date.
    let keep = object.clone();
    let streamed = s.store
            .load::<store::DateRecord>(&id.to_string())
            .await?
            .is_some_and(|t| t.stream.is_some());
    let live = format!("{}live-", film_prefix(id));
    let folder = render_queue::checkpoint_prefix(id);
    delete_except(&s, &folder, |o| o == keep || (streamed && o.starts_with(&live))).await;
    if streamed {
        let _ = store::transact(&*s.store, txn!(tx => {
            let Some(mut j): Option<FilmJobRecord> = tx.load(&id.to_string()).await? else { return Ok(()) };
            j.stream_kept = true;
            tx.save(&j)?;
            Ok(())
        }))
        .await;
    }
    if j.job.voiced {
        // 13:10:1c: a voiced render spent the speech provider's characters.
        crate::alerts::check_voice_plan(&s, true).await;
        // 14:2:1w: interviews saved before the voiced video was delivered get their clips now.
        start_confessionals(&s, id).await;
    }
    Ok(Json(json!({"status": "done", "object": object})))
}

/// The job, when `attempt` is the try that delivered its video and the bearer may act for it (13:14:5l).
async fn delivered(s: &AppState, h: &HeaderMap, id: DateId, attempt: u32) -> Result<FilmJobRecord> {
    let j: FilmJobRecord = db::load_or_403(s, id).await?;
    authorized(s, h, &j.job, attempt)?;
    if j.job.status != FilmStatus::Done || j.job.attempts != attempt {
        return Err(stale_claim());
    }
    Ok(j)
}

/// Whether a file's first bytes are what its name says.
type Looks = fn(&[u8]) -> bool;
/// 13:14:5l, 13:7:2d: a reel file's largest size, and whether its first bytes are what its name says.
fn reel_kind(name: &str) -> Option<(u64, Looks)> {
    match name {
        "web.mp4" => Some((32 * 1024 * 1024, |b| b.len() >= 8 && &b[4..8] == b"ftyp")),
        "poster.jpg" => Some((1024 * 1024, |b| b.starts_with(&[0xFF, 0xD8, 0xFF]))),
        "captions.vtt" => Some((256 * 1024, |b| b.starts_with(b"WEBVTT"))),
        _ => None,
    }
}
fn reel_upload(id: DateId, attempt: u32, name: &str) -> String {
    format!("{}reel-{attempt}/{name}", film_prefix(id))
}
/// Where a delivered reel file goes: beside the video for the main job (13:14:5l); beside an old shadow's video for a
/// shadow drawn before milestone 9 (13:14:10n), never written now.
pub fn reel_object(id: DateId, purpose: FilmPurpose, name: &str) -> String {
    match purpose {
        FilmPurpose::Main => format!("dates/{id}/{name}"),
        FilmPurpose::Shadow => format!("{}film-shadow-{name}", render_queue::checkpoint_prefix(id)),
    }
}
fn bad_reel_file() -> ApiError {
    ApiError::bad(
        "expected web.mp4 (an MP4 of at most 32 MB), poster.jpg (a JPEG of at most 1 MB) or captions.vtt (WebVTT, at most 256 KB)",
    )
}

/// `POST /api/v1/worker/film/{id}/reel?attempt=N` (13:14:5l): an upload session for one of the reel's files, for
/// the try that delivered the video.
pub(crate) async fn reel_upload_start(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(at): UrlQuery<Attempt>,
    Json(u): Json<FilmUpload>,
) -> Result<Json<Value>> {
    delivered(&s, &h, id, at.attempt).await?;
    let (max, _) = reel_kind(&u.name).ok_or_else(bad_reel_file)?;
    if !(1..=max).contains(&u.size) {
        return Err(bad_reel_file());
    }
    let object = reel_upload(id, at.attempt, &u.name);
    let url = match s
        .videos
        .start_upload(&object, content_type(&u.name), u.size)
        .await?
    {
        Some(url) => url,
        None => s.film.put_link(&object, u.size),
    };
    Ok(Json(json!({"upload_url": url, "object": object})))
}

/// `POST /api/v1/worker/film/{id}/reel/finished?attempt=N` (13:14:5l): the uploaded reel file is checked, put where
/// the reel finds it and, for the main job, listed on the render job as the Python worker's are (13:7:2d).
pub(crate) async fn reel_upload_finished(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(at): UrlQuery<Attempt>,
    Json(u): Json<FilmUpload>,
) -> Result<Json<Value>> {
    let j = delivered(&s, &h, id, at.attempt).await?;
    let (_, looks_right) = reel_kind(&u.name).ok_or_else(bad_reel_file)?;
    let upload = reel_upload(id, at.attempt, &u.name);
    match s.videos.size(&upload).await? {
        Some(n) if n == u.size => {}
        Some(n) => {
            return Err(ApiError::bad(format!(
                "the uploaded {} has {n} bytes, not {}",
                u.name, u.size
            )));
        }
        None => {
            return Err(ApiError::bad(format!(
                "no uploaded {} found; upload it first",
                u.name
            )));
        }
    }
    if !looks_right(&s.videos.read_prefix(&upload, 16).await?) {
        let _ = s.videos.delete(&upload).await;
        return Err(bad_reel_file());
    }
    let purpose = j.job.purpose;
    // 14:2:1w: a clip keeps its poster and captions beside the date's video; its web copy is not kept.
    if let Some(c) = j.confessional {
        let ext = match u.name.as_str() {
            "poster.jpg" => "jpg",
            "captions.vtt" => "vtt",
            _ => {
                let _ = s.videos.delete(&upload).await;
                return Ok(Json(json!({"ok": true, "kept": false})));
            }
        };
        let object = confessional_object(c.date, c.seat, ext);
        s.videos.copy(&upload, &object).await?;
        let _ = s.videos.delete(&upload).await;
        return Ok(Json(json!({"ok": true, "object": object})));
    }
    let object = reel_object(id, purpose, &u.name);
    s.videos.copy(&upload, &object).await?;
    let _ = s.videos.delete(&upload).await;
    if purpose == FilmPurpose::Main {
        let obj = &object;
        let listed = store::transact(
            &*s.store,
            txn!(tx => {
                let Some(mut r): Option<RenderJobRecord> = tx.load(&id.to_string()).await? else {
                    return Ok(false);
                };
                if r.job.renderer.as_deref() != Some(FILM) {
                    return Ok(false);
                }
                if !r.reel_files.contains(obj) {
                    r.reel_files.push(obj.clone());
                    tx.save(&r)?;
                }
                Ok(true)
            }),
        )
        .await?;
        if !listed {
            // 13:6:4b: the date's render job went away (an erasure); keep nothing of it.
            let _ = s.videos.delete(&object).await;
            return Err(ApiError::forbidden());
        }
        s.caches.forget_reel();
    }
    Ok(Json(json!({"ok": true, "object": object})))
}

/// `POST /api/v1/worker/film/{id}/fail?attempt=N`.
pub(crate) async fn fail(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<DateId>,
    UrlQuery(at): UrlQuery<Attempt>,
    Json(v): Json<Value>,
) -> Result<Json<Value>> {
    current(&s, &h, id, at.attempt).await?;
    let error = v["error"]
        .as_str()
        .unwrap_or("film render failed")
        .to_string();
    let (_, last) = bad_try(&s, id, Some(at.attempt), &error)
        .await
        .ok_or_else(stale_claim)?;
    if !last {
        let j: FilmJobRecord = db::load_or_403(&s, id).await?;
        if j.confessional.is_some() {
            dispatch_one(&s, id, WHOLE).await;
        } else if j.job.purpose == FilmPurpose::Main {
            on_line(&s, id).await;
        }
    }
    Ok(Json(
        json!({"status": if last { "failed" } else { "queued" }}),
    ))
}

/// The id of a confessional clip's own film job (14:2:1w): the first 16 bytes of SHA-256 of
/// `{date}-confessional-{seat}`, as a UUID.
pub fn confessional_id(date: DateId, seat: usize) -> DateId {
    let h = Sha256::digest(format!("{date}-confessional-{seat}").as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&h[..16]);
    DateId::from_uuid(uuid::Uuid::from_bytes(b))
}

/// Where a delivered clip's file is kept, by extension: `mp4`, `jpg` or `vtt` (14:2:1w).
pub fn confessional_object(date: DateId, seat: usize, ext: &str) -> String {
    format!("dates/{date}/confessional-{seat}.{ext}")
}

/// 14:2:1w: starts each seat's clip that can be made and is not yet queued, running or delivered.
pub async fn start_confessionals(s: &AppState, date: DateId) {
    for (seat, queued) in queue_confessionals(&*s.store, date, false).await {
        match queued {
            Ok(Queued::New | Queued::Kept(FilmStatus::Queued)) => {
                dispatch_one(s, confessional_id(date, seat), WHOLE).await;
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(%date, seat, error = %e.1, "a confessional clip could not be started"),
        }
    }
}

/// What `queue_confessionals` did for one seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queued {
    /// Queued now; the caller dispatches it, or the minute sweep does.
    New,
    /// Already queued, running or delivered, and left so.
    Kept(FilmStatus),
    /// This seat cannot have a clip: a captioned date, voicing failed for good, no interview, or not completed.
    NotEligible,
}

/// Implements 14:2:1w, 14:2:1x: queues each seat's clip of a voiced, completed date with that seat's interview. An
/// existing job is left alone unless `again` (the operator's backfill after the confessional set changed), which
/// queues a delivered or failed clip anew with fresh tries; a queued or running one is never touched.
pub async fn queue_confessionals(store: &dyn Store, date: DateId, again: bool) -> Vec<(usize, Result<Queued>)> {
    let mut out = vec![];
    for seat in 0..2 {
        let id = confessional_id(date, seat);
        let r = store::transact(store, txn!(tx => {
            let Some(t): Option<store::DateRecord> = tx.load(&date.to_string()).await? else { return Ok(Queued::NotEligible) };
            if t.status != TurnDateStatus::Completed
                || !t.narrated
                || t.voice_failed.is_some()
                || t.reveal.interviews[seat].is_none()
            {
                return Ok(Queued::NotEligible);
            }
            if let Some(mut j) = tx.load::<FilmJobRecord>(&id.to_string()).await? {
                let busy = matches!(j.job.status, FilmStatus::Queued | FilmStatus::Running);
                if !again || busy {
                    return Ok(Queued::Kept(j.job.status));
                }
                requeue(&mut j);
                j.job.kind = Some(WHOLE.into());
                tx.save(&j)?;
                return Ok(Queued::New);
            }
            let mut j = main_record(&t);
            j.job.date_id = id;
            j.job.voiced = true;
            j.confessional = Some(store::Confessional { date, seat });
            // A clip is always drawn whole, so a poll worker can take it before any dispatch (13:14:7i).
            j.job.kind = Some(WHOLE.into());
            tx.save(&j)?;
            Ok(Queued::New)
        }))
        .await;
        out.push((seat, r));
    }
    out
}

/// 14:2:1w: a clip's checked upload becomes `confessional-{seat}.mp4` beside the date's video; its own render folder goes.
async fn confessional_finished(
    s: &AppState,
    j: &FilmJobRecord,
    c: store::Confessional,
    upload: &str,
    attempt: u32,
) -> Result<Json<Value>> {
    let id = j.job.date_id;
    let object = confessional_object(c.date, c.seat, "mp4");
    s.videos.copy(upload, &object).await?;
    let obj = &object;
    store::transact(
        &*s.store,
        txn!(tx => {
            let mut j: FilmJobRecord = db::tx_load_or_403(tx, id).await?;
            if j.job.status != FilmStatus::Running || j.job.attempts != attempt {
                return Err(stale_claim());
            }
            j.job.status = FilmStatus::Done;
            j.job.finished_at = Some(Utc::now());
            j.job.video_object = Some(obj.clone());
            j.job.error = None;
            j.job.progress = None;
            save_job(tx, &j).await?;
            Ok(())
        }),
    )
    .await?;
    delete_except(s, &render_queue::checkpoint_prefix(id), |o| o.contains("/reel-")).await;
    crate::alerts::check_voice_plan(s, true).await;
    Ok(Json(json!({"status": "done", "object": object})))
}

/// 14:2:1w: a signed link to a delivered clip's file for the site, valid for the film ticket's hours.
pub fn clip_link(s: &AppState, object: &str) -> String {
    let exp = (Utc::now() + Duration::hours(TICKET_HOURS)).timestamp();
    format!("/api/v1/site/clips/{}", s.film.sign(&format!("clip\n{object}\n{exp}")))
}

/// `GET /api/v1/site/clips/{token}` (14:2:1w): a clip's file, with byte ranges for the player.
pub(crate) async fn clip(
    State(s): State<AppState>,
    Path(token): Path<String>,
    method: axum::http::Method,
    h: HeaderMap,
) -> Result<Response> {
    let object = s
        .film
        .verify(&token)
        .and_then(|p| p.strip_prefix("clip\n").map(str::to_string))
        .filter(|o| o.starts_with("dates/") && o.contains("/confessional-") && !o.contains('\n'))
        .ok_or_else(ApiError::forbidden)?;
    let kind = match object.rsplit('.').next() {
        Some("mp4") => "video/mp4",
        Some("jpg") => "image/jpeg",
        Some("vtt") => "text/vtt; charset=utf-8",
        _ => return Err(ApiError::forbidden()),
    };
    crate::reel::serve_object(
        &s,
        &object,
        kind,
        &[(axum::http::header::CACHE_CONTROL, "private, max-age=3600")],
        &method,
        &h,
        ApiError::forbidden,
    )
    .await
}

/// `GET /api/v1/film/blob/{token}`: a read link (13:14:7i), streamed from the bucket.
pub(crate) async fn blob(State(s): State<AppState>, Path(token): Path<String>) -> Result<Response> {
    let object = s
        .film
        .verify(&token)
        .filter(|o| !o.contains('\n'))
        .ok_or_else(ApiError::forbidden)?;
    let size = s
        .videos
        .size(&object)
        .await?
        .ok_or_else(ApiError::forbidden)?;
    let body = s.videos.stream(&object).await?;
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/octet-stream".to_string(),
            ),
            (axum::http::header::CONTENT_LENGTH, size.to_string()),
            (axum::http::header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response())
}

/// `PUT /api/v1/film/put/{token}`: the server's own upload session for a store without them (13:14:7i), taking
/// the pieces of 13:4:2e: `Content-Range: bytes A-B/SIZE` appends at A, `bytes */SIZE` asks where it stands
/// (308 with `Range` while incomplete, 200 once the object is whole).
pub(crate) async fn put(
    State(s): State<AppState>,
    Path(token): Path<String>,
    h: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response> {
    let payload = s.film.verify(&token).ok_or_else(ApiError::forbidden)?;
    let (object, size) = payload.split_once('\n').ok_or_else(ApiError::forbidden)?;
    let size: u64 = size.parse().map_err(|_| ApiError::forbidden())?;
    let range = h
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut partials = s.film.partials.lock().await;
    let have = partials.get(object).map_or(0, |b| b.len() as u64);
    let incomplete = |n: u64| -> Response {
        let mut r = StatusCode::PERMANENT_REDIRECT.into_response();
        if n > 0 {
            r.headers_mut().insert(
                "range",
                format!("bytes=0-{}", n - 1).parse().expect("header"),
            );
        }
        r
    };
    if range == format!("bytes */{size}") {
        if have == 0 && s.videos.size(object).await?.is_some_and(|n| n == size) {
            return Ok(StatusCode::OK.into_response());
        }
        return Ok(incomplete(have));
    }
    let r = range
        .strip_prefix("bytes ")
        .and_then(|r| r.split_once('/'))
        .and_then(|(ab, total)| {
            let (a, b) = ab.split_once('-')?;
            Some((
                a.parse::<u64>().ok()?,
                b.parse::<u64>().ok()?,
                total.parse::<u64>().ok()?,
            ))
        });
    let (a, b) = match r {
        Some((a, b, total))
            if total == size && b >= a && b - a + 1 == body.len() as u64 && b < size =>
        {
            (a, b)
        }
        None if range.is_empty() && body.len() as u64 == size => (0, size.saturating_sub(1)),
        _ => {
            return Err(ApiError::bad(
                "Content-Range must name this upload's size and the body's bytes",
            ));
        }
    };
    if a != have {
        return Ok(incomplete(have));
    }
    let buf = partials.entry(object.to_string()).or_default();
    buf.extend_from_slice(&body);
    if b + 1 < size {
        return Ok(incomplete(b + 1));
    }
    let all = partials.remove(object).unwrap_or_default();
    drop(partials);
    s.videos.put(object, &all).await?;
    Ok(StatusCode::OK.into_response())
}

/// For `dma-server render show|compare` (13:14:8h).
pub async fn load(store: &dyn Store, id: DateId) -> Result<Option<FilmJob>> {
    Ok(store
        .load::<FilmJobRecord>(&id.to_string())
        .await?
        .map(|j| job_view(&j).clone()))
}

/// One line about a film job, for `render show` (13:14:8h).
pub fn describe(f: &FilmJob) -> String {
    format!(
        "film {:?} status={:?} attempts={} failures={} error={:?} video={:?}",
        f.purpose, f.status, f.attempts, f.failures, f.error, f.video_object
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_version_matches_the_baker() {
        let bake = include_str!("../../../studio/src/dma_studio/film/bake.py");
        assert!(bake.contains(&format!("ATLAS_VERSION = \"{ATLAS_VERSION}\"")));
    }

    #[test]
    fn links_are_signed_and_expire() {
        let f = Film::default();
        let l = f.read_link("dates/x/date.mp4");
        let tok = l.strip_prefix("/api/v1/film/blob/").unwrap();
        assert_eq!(f.verify(tok).as_deref(), Some("dates/x/date.mp4"));
        assert_eq!(Film::default().verify(tok), None, "another key");
        let forged = format!(
            "{}{}",
            &tok[..tok.len() - 2],
            if tok.ends_with('A') { "BB" } else { "AA" }
        );
        assert_eq!(f.verify(&forged), None);
        let old = f.sign(&format!("dates/x/date.mp4\n{}", Utc::now().timestamp() - 1));
        assert_eq!(f.verify(&old), None, "expired");
    }

    #[test]
    fn seats_songs_and_seeds() {
        let k = CharacterJobId(uuid::Uuid::nil());
        assert_eq!(seat_ref(0, None, None), "builtin-ada");
        assert_eq!(seat_ref(1, None, None), "builtin-bram");
        assert_eq!(seat_ref(1, Some(k), None), format!("kit-{k}"));
        assert_eq!(
            seat_ref(0, Some(k), Some("bot-gent/blue")),
            "default-bot-gent-blue"
        );
        assert_eq!((facing(0), facing(1)), ("right", "left"));
        let lib = json!([{"file":"a.mp3","style":"jazz"},{"file":"b.mp3","style":"folk"},{"file":"c.mp3","style":"jazz"}]);
        assert_eq!(
            pick_song(Some(&lib), &["folk".into()], 7).as_deref(),
            Some("b.mp3")
        );
        assert_eq!(
            pick_song(Some(&lib), &["jazz".into()], 3).as_deref(),
            Some("c.mp3")
        );
        assert_eq!(
            pick_song(Some(&lib), &["harp".into()], 4).as_deref(),
            Some("b.mp3"),
            "none liked: all"
        );
        assert_eq!(pick_song(None, &[], 4), None);
        let id = DateId(uuid::Uuid::nil());
        assert_eq!(seed(id), seed(id));
        assert_ne!(seed(id), seed(DateId(uuid::Uuid::from_u128(1))));
    }

    #[test]
    fn uploads_are_named() {
        assert!(allowed_upload("speech/dlg-0123456789abcdef.json", 100, 1));
        assert!(allowed_upload("speech/tts-0123456789abcdef.json", 100, 1));
        assert!(!allowed_upload("speech/dlg-0123456789abcdeg.json", 100, 1));
        assert!(!allowed_upload("speech/../date.mp4", 100, 1));
        assert!(allowed_upload("upload-2.mp4", 4096, 2));
        assert!(
            !allowed_upload("upload-1.mp4", 4096, 2),
            "another try's name"
        );
        assert!(!allowed_upload("upload-2.mp4", 10, 2), "too small");
        assert_eq!(
            ticket_date(&new_ticket(DateId(uuid::Uuid::nil()))),
            Some(DateId(uuid::Uuid::nil()))
        );
        assert_eq!(ticket_date("ft_nope_x"), None);
    }
}
