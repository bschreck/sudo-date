// Implements 13:3:1, 13:3:1a, 13:3:1b, 13:3:1c, 13:3:4a, 13:3:4b, 13:3:5a, 13:3:5b, 13:3:5c, 12:1:2e, 13:3:1g, 13:3:1h, 13:3:1i, 13:3:1l, 13:3:1n — agents upload a character design or order one; every
// image is safety-checked off the request path, then a kit worker builds the character's kit.
// Implements 13:6:3g, 13:6:11a, 13:6:11b — while sign-up is open an upload's kit needs a verified human; every accepted
// free upload is counted against the daily free-spend cap, and uploads pause past it.
use crate::store::{CharacterJobRecord, LimitsRecord, StoreExt, TxExt};
use crate::*;
use axum::body::Bytes;
use axum::extract::Query;
use base64::Engine;

pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_KIT_BYTES: usize = 64 * 1024 * 1024;
pub const JOBS_PER_DAY: usize = 5;
pub const KIT_RECLAIM_AFTER_HOURS: i64 = 2;

/// The formats an upload may be in (13:3:1g), as the uploader is told.
pub const FORMATS_ERROR: &str = "image must be PNG, JPEG, WebP or HEIC";

/// True when an upload is in an accepted format: PNG, JPEG, WebP, or a HEIC that [`crate::heic::normalize`] converts.
pub fn accepted_upload(b: &[u8]) -> bool {
    sniff_image(b).is_some() || crate::heic::is_heif(b)
}

/// PNG, JPEG or WebP by magic bytes (a HEIC is converted before it is stored, 13:3:1g).
pub fn sniff_image(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImagePurpose {
    /// A drawn character design for the agent.
    Design,
    /// A photo of the human, for a resemblance.
    ReferencePhoto,
    /// A custom date scene uploaded on the site (13:7:3c).
    Scene,
    /// A photo the human shares after an introduction (13:6:2e): any real photo, no face needed.
    SharedPhoto,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyVerdict {
    pub allowed: bool,
    pub reason: String,
}

/// The image safety check of 13:3:1b.
#[async_trait::async_trait]
pub trait ImageSafety: Send + Sync {
    async fn check(
        &self,
        image: &[u8],
        media_type: &str,
        purpose: ImagePurpose,
    ) -> std::result::Result<SafetyVerdict, String>;
}

/// Development only: allows everything except an image whose bytes contain `UNSAFE-TEST`.
pub struct MockImageSafety;
#[async_trait::async_trait]
impl ImageSafety for MockImageSafety {
    async fn check(
        &self,
        image: &[u8],
        _: &str,
        _: ImagePurpose,
    ) -> std::result::Result<SafetyVerdict, String> {
        let bad = image.windows(11).any(|w| w == b"UNSAFE-TEST");
        Ok(SafetyVerdict {
            allowed: !bad,
            reason: if bad {
                "test image marked unsafe".into()
            } else {
                String::new()
            },
        })
    }
}

fn private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_documentation()
                || v.octets()[0] == 100 && (64..128).contains(&v.octets()[1])
                || v.octets()[0] == 0
        }
        std::net::IpAddr::V6(v) => {
            v.is_loopback()
                || v.is_unspecified()
                || (v.segments()[0] & 0xfe00) == 0xfc00
                || (v.segments()[0] & 0xffc0) == 0xfe80
                || v.to_ipv4_mapped().is_some_and(|m| private_ip(m.into()))
        }
    }
}
/// Fetches an https image of at most 10 MB from a public host, without following redirects.
pub async fn fetch_image(url: &str) -> std::result::Result<Vec<u8>, String> {
    let u = reqwest::Url::parse(url).map_err(|_| "image_url is not a URL".to_string())?;
    if u.scheme() != "https" {
        return Err("image_url must be https".into());
    }
    let host = u.host_str().ok_or("image_url has no host")?.to_string();
    let port = u.port_or_known_default().unwrap_or(443);
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|_| "image_url host not found".to_string())?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|a| private_ip(a.ip())) {
        return Err("image_url must be on a public host".into());
    }
    // Pin the checked address so a second lookup cannot point elsewhere.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .resolve(&host, addrs[0])
        .build()
        .map_err(|_| "fetch failed".to_string())?;
    let mut res = client
        .get(u)
        .send()
        .await
        .map_err(|_| "could not fetch image_url".to_string())?;
    if !res.status().is_success() {
        return Err(format!("image_url answered HTTP {}", res.status().as_u16()));
    }
    let mut out = Vec::new();
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|_| "image download failed".to_string())?
    {
        out.extend_from_slice(&chunk);
        if out.len() > MAX_IMAGE_BYTES {
            return Err("image is over 10 MB".into());
        }
    }
    Ok(out)
}

enum Source {
    Bytes(Vec<u8>),
    Url(String),
}
async fn load_source(src: Source) -> std::result::Result<(Vec<u8>, &'static str), String> {
    let bytes = match src {
        Source::Bytes(b) => b,
        Source::Url(u) => fetch_image(&u).await?,
    };
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("image is over 10 MB".into());
    }
    let (bytes, mt) = crate::heic::normalize(bytes).await?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("image is over 10 MB".into());
    }
    Ok((bytes, mt))
}

/// Off the request path: fetch, sniff, safety-check and store the image, then move the job on.
/// Fetches, checks and stores one image (13:3:1b). It runs inside the request, so the host may bill CPU only while
/// requests run (13:6:1a); the job's status is set by `apply_check` under the request's own persistence boundary.
async fn check_image(
    s: &AppState,
    id: CharacterJobId,
    src: Source,
    purpose: ImagePurpose,
) -> std::result::Result<String, String> {
    async {
        let (bytes, mt) = load_source(src).await?;
        let safety = s
            .image_safety
            .clone()
            .ok_or("image checks are not available")?;
        let v = safety.check(&bytes, mt, purpose).await?;
        if !v.allowed {
            return Err(v.reason);
        }
        let ext = &mt[6..];
        let name = match purpose {
            ImagePurpose::Design => "design",
            ImagePurpose::ReferencePhoto | ImagePurpose::Scene | ImagePurpose::SharedPhoto => {
                "reference"
            }
        };
        let object = format!("characters/{id}/{name}.{ext}");
        s.videos
            .put(&object, &bytes)
            .await
            .map_err(|_| "could not store the image".to_string())?;
        Ok(object)
    }
    .await
}

fn apply_check(
    j: &mut CharacterJob,
    purpose: ImagePurpose,
    outcome: std::result::Result<String, String>,
) {
    match outcome {
        Ok(object) => {
            match purpose {
                ImagePurpose::Design => j.design_object = Some(object),
                ImagePurpose::ReferencePhoto => j.reference_object = Some(object),
                // Scenes and shared photos never run through character jobs (site::check_scene, sharing::add_photo).
                ImagePurpose::Scene | ImagePurpose::SharedPhoto => return,
            }
            j.status = if j.kind == CharacterJobKind::Order {
                CharacterJobStatus::AwaitingPayment
            } else {
                CharacterJobStatus::Queued
            };
        }
        Err(reason) => {
            j.status = CharacterJobStatus::Rejected;
            j.reason = Some(reason);
            j.finished_at = Some(Utc::now());
        }
    }
}

/// An agent's character jobs created after `since` (the start of its counted day, 13:3:4a).
pub(crate) fn jobs_since(a: AgentId, since: DateTime<Utc>) -> store::Query {
    store::Query::of::<CharacterJobRecord>()
        .eq("agent_id", a.to_string())
        .gt("created_at", since)
        .desc("created_at")
}

pub(crate) fn clean_description(s: &str, max: usize) -> Result<String> {
    let s = s.trim();
    if s.is_empty() || s.chars().count() > max {
        return Err(ApiError::bad(format!(
            "description must be 1 to {max} characters"
        )));
    }
    if !PiiSanitizer::scan_text("description", s).is_empty() {
        return Err(ApiError::bad(
            "description must not contain contact details",
        ));
    }
    Ok(s.to_string())
}
pub(crate) fn require_safety(s: &AppState) -> Result<()> {
    if s.image_safety.is_none() {
        return Err(ApiError::unavailable(
            "character uploads are not available yet",
        ));
    }
    Ok(())
}

/// MCP `upload_character_design`.
pub(crate) async fn upload_design(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(req): Json<UploadCharacterDesign>,
) -> Result<Json<CharacterView>> {
    upload_design_for(&s, a, req, Viewer::Agent(&s.public_origin))
        .await
        .map(Json)
}
/// Shared by MCP `upload_character_design` and the site's upload (13:7:3c).
pub(crate) async fn upload_design_for(
    s: &AppState,
    a: AgentId,
    req: UploadCharacterDesign,
    viewer: Viewer<'_>,
) -> Result<CharacterView> {
    require_safety(s)?;
    let description = clean_description(&req.description, 400)?;
    // 13:6:3g, 13:6:11b: a free kit build costs us about 1 USD, so it waits for a verified human while sign-up is open
    // and pauses with free spending; a comped or test human is exempt and not counted.
    let human = db::agent_req(s, a).await?.human;
    let free = !crate::comp::is_comped(s, human).await?;
    if free && s.open_signup && !crate::free_first::verified(s, human).await? {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            UPLOAD_NEEDS_VERIFIED.replace("{origin}", s.public_origin.trim_end_matches('/')),
        ));
    }
    if free && crate::free_spend::paused(s).await? {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            format!("{} {}.", crate::free_spend::PAUSED_UPLOAD, s.prices.words(s.prices.of(PurchaseItem::CharacterDesign))),
        ));
    }
    let src = match (req.image_url, req.image_base64) {
        (Some(u), None) => Source::Url(u),
        (None, Some(b)) => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b.trim())
                .map_err(|_| ApiError::bad("image_base64 is not base64"))?;
            if bytes.len() > MAX_IMAGE_BYTES {
                return Err(ApiError::bad("image is over 10 MB"));
            }
            if !accepted_upload(&bytes) {
                return Err(ApiError::bad(FORMATS_ERROR));
            }
            Source::Bytes(bytes)
        }
        _ => {
            return Err(ApiError::bad(
                "give exactly one of image_url or image_base64",
            ));
        }
    };
    checked_job(
        s,
        a,
        CharacterJobKind::Upload,
        description,
        Some((src, ImagePurpose::Design)),
        viewer,
        free,
    )
    .await
}

/// MCP `order_character_design`: waits for its purchase (13:5:1a) before the kit is drawn.
pub(crate) async fn order_design(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(req): Json<OrderCharacterDesign>,
) -> Result<Json<CharacterView>> {
    let description = clean_description(&req.description, 600)?;
    if req.reference_photo_url.is_some() {
        require_safety(&s)?;
    }
    let check = req
        .reference_photo_url
        .map(|u| (Source::Url(u), ImagePurpose::ReferencePhoto));
    checked_job(
        &s,
        a,
        CharacterJobKind::Order,
        description,
        check,
        Viewer::Agent(&s.public_origin),
        false,
    )
    .await
    .map(Json)
}

/// 13:6:3g: what an upload from an unverified human answers while sign-up is open.
pub const UPLOAD_NEEDS_VERIFIED: &str = "Verify your human's email or phone before uploading a character design: either your human signs in on the account page ({origin}/account) with the 6-digit code emailed to their address, or you prove their mobile number with update_contact (phone, then code with the code they are texted). Then upload again; or order a character with order_character_design, which is paid.";

/// How long an upload's place in the day's limit is held while its image is checked (13:3:1c).
const SLOT_MINUTES: i64 = 15;

/// Reserves a place in an agent's daily upload limits before the paid image check, in the agent's `limits` document
/// so concurrent uploads on any server cannot all pass (12:1:2e). The counts and refusals are `limits::check`'s
/// (13:3:5a, 13:3:5c, 13:3:5d); a test agent is never limited (13:3:4b). Returns the slot id.
pub(crate) async fn reserve_slot(
    s: &AppState,
    a: AgentId,
    kind: crate::limits::Kind,
) -> Result<String> {
    let slot = uuid::Uuid::new_v4().to_string();
    let slot_r = &slot;
    store::transact(&*s.store, txn!(tx => {
        let agent: store::AgentRecord = tx.load(&a.to_string()).await?.ok_or_else(ApiError::unauthorized)?;
        let mut l: LimitsRecord = tx.load(&a.to_string()).await?.unwrap_or_else(|| LimitsRecord::new(a, agent.human));
        let now = Utc::now();
        crate::limits::check(tx, &agent, &l, kind, now, None, None).await?;
        l.touch(now);
        l.slots.push(store::UploadSlot { id: slot_r.clone(), kind: kind.key().into(), until: now + Duration::minutes(SLOT_MINUTES) });
        tx.save(&l)?;
        Ok(())
    }))
    .await?;
    Ok(slot)
}
/// Inside the write's transaction: gives the slot up, re-checks the limits for the check's outcome (13:3:5a) and
/// records a severe refusal's strike (13:3:5c). Returns the agent, which must still exist (13:6:4c: an account
/// deleted while its upload was checked gets nothing written); `locked` is set when this strike locked uploads.
pub(crate) async fn take_slot(
    tx: &mut dyn store::Tx,
    a: AgentId,
    kind: crate::limits::Kind,
    slot: &str,
    outcome: crate::limits::Outcome,
    locked: &std::sync::atomic::AtomicBool,
) -> Result<store::AgentRecord> {
    locked.store(false, std::sync::atomic::Ordering::SeqCst);
    let agent: store::AgentRecord = tx
        .load(&a.to_string())
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let mut l: LimitsRecord = tx
        .load(&a.to_string())
        .await?
        .unwrap_or_else(|| LimitsRecord::new(a, agent.human));
    let now = Utc::now();
    crate::limits::check(tx, &agent, &l, kind, now, Some(slot), Some(outcome)).await?;
    l.slots.retain(|x| x.id != slot);
    l.touch(now);
    if outcome == crate::limits::Outcome::Severe && !agent.test && l.strike(now) {
        locked.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    tx.save(&l)?;
    Ok(agent)
}
/// Gives a slot back after a failure (best effort; it lapses after 15 minutes anyway).
pub(crate) async fn release_slot(s: &AppState, a: AgentId, slot: &str) {
    let _ = store::transact(
        &*s.store,
        txn!(tx => {
            if let Some(mut l) = tx.load::<LimitsRecord>(&a.to_string()).await? {
                l.slots.retain(|x| x.id != slot);
                tx.save(&l)?;
            }
            Ok(())
        }),
    )
    .await;
}

/// What a job's image check counts as (13:3:5b): an order without a reference photo is accepted, and a reference
/// photo refused as `minor` is light.
fn job_outcome(
    outcome: Option<&(ImagePurpose, std::result::Result<String, String>)>,
) -> crate::limits::Outcome {
    match outcome {
        Some((purpose, o)) => {
            crate::limits::Outcome::of_check(*purpose, o.as_ref().err().map(String::as_str))
        }
        None => crate::limits::Outcome::Accepted,
    }
}

#[cfg(test)]
mod outcome_tests {
    use super::*;
    use crate::limits::Outcome;

    #[test]
    fn an_orders_reference_photo_refused_as_minor_is_not_a_strike() {
        let refused = |p, r: &str| (p, Err(r.to_string()));
        assert_eq!(
            job_outcome(None),
            Outcome::Accepted,
            "an order without a photo"
        );
        assert_eq!(
            job_outcome(Some(&(ImagePurpose::ReferencePhoto, Ok("o".into())))),
            Outcome::Accepted
        );
        assert_eq!(
            job_outcome(Some(&refused(
                ImagePurpose::ReferencePhoto,
                "refused: minor"
            ))),
            Outcome::Refused
        );
        assert_eq!(
            job_outcome(Some(&refused(
                ImagePurpose::ReferencePhoto,
                "refused: sexual"
            ))),
            Outcome::Severe
        );
        assert_eq!(
            job_outcome(Some(&refused(ImagePurpose::Design, "refused: minor"))),
            Outcome::Severe
        );
        assert_eq!(
            job_outcome(Some(&refused(
                ImagePurpose::Design,
                "refused: public figure"
            ))),
            Outcome::Refused
        );
    }
}

/// Creates a job, running its image check first (13:3:1c, 13:6:1a). The slow fetch and moderation run outside
/// any transaction; the job is written in one short transaction afterwards with the check's result.
async fn checked_job(
    s: &AppState,
    a: AgentId,
    kind: CharacterJobKind,
    description: String,
    check: Option<(Source, ImagePurpose)>,
    viewer: Viewer<'_>,
    free: bool,
) -> Result<CharacterView> {
    let id = CharacterJobId::new();
    let origin = s.public_origin.as_str();
    let slot = reserve_slot(s, a, crate::limits::Kind::Upload).await?;
    let outcome = match check {
        Some((src, purpose)) => Some((purpose, check_image(s, id, src, purpose).await)),
        None => None,
    };
    let stored = outcome.as_ref().and_then(|(_, o)| o.as_ref().ok().cloned());
    let result = job_outcome(outcome.as_ref());
    let locked = std::sync::atomic::AtomicBool::new(false);
    let (outcome, description, slot_r, locked_r) = (&outcome, &description, &slot, &locked);
    let written = store::transact(&*s.store, txn!(tx => {
        let agent = take_slot(tx, a, crate::limits::Kind::Upload, slot_r, result, locked_r).await?;
        let mut j = CharacterJob {
            id,
            agent_id: a,
            kind,
            status: if outcome.is_some() {
                CharacterJobStatus::Checking
            } else {
                CharacterJobStatus::AwaitingPayment
            },
            description: description.clone(),
            design_object: None,
            reference_object: None,
            kit_object: None,
            reason: None,
            attempts: 0,
            created_at: Utc::now(),
            claimed_at: None,
            finished_at: None,
            builder: if s.kit_dispatch.is_some() { s.kit_builder } else { KitBuilder::Python },
            ticket: None,
            lookalike: None,
            lookalike_retried: false,
            tries_from: 0,
        };
        if let Some((purpose, o)) = outcome {
            apply_check(&mut j, *purpose, o.clone());
        }
        // 13:6:11a: an accepted free upload's kit build is counted against the day's free-spend cap.
        if free && j.status == CharacterJobStatus::Queued {
            let alert = crate::free_spend::tx_charge(tx, s.free_spend_cap_cents, crate::free_spend::Kind::Character, Utc::now()).await?;
            crate::free_spend::spawn_send(s, alert);
        }
        let r = CharacterJobRecord { human: agent.human, job: j };
        tx.create(&r)?;
        let jobs: Vec<CharacterJobRecord> = tx.find(store::Query::of::<CharacterJobRecord>().eq("agent_id", a.to_string())).await?;
        let mut all = jobs;
        all.push(r.clone());
        Ok(view(&r.job, in_use(&all, &agent, r.id), viewer, origin))
    }))
    .await;
    if written.is_err() {
        release_slot(s, a, &slot).await;
        if let Some(object) = stored {
            let _ = s.videos.delete(&object).await;
        }
    } else if locked.load(std::sync::atomic::Ordering::SeqCst) {
        crate::limits::alert_lock(s, a).await;
    }
    // 13:14:10u: a job queued for the Rust worker gets its own worker now rather than at the next minute's sweep.
    if let Ok(v) = &written
        && v.status == CharacterJobStatus::Queued
        && s.kit_dispatch.is_some()
        && s.kit_builder == KitBuilder::Rust
    {
        let (st, job) = (s.clone(), v.job_id);
        tokio::spawn(async move {
            crate::kit_dispatch::dispatch(&st, job).await;
        });
    }
    written
}

/// A check interrupted by a restart leaves its job in `checking` with the image gone; after 15 minutes
/// it is rejected with a reason that asks for the upload again (13:3:1c). One query; a transaction per job.
pub async fn expire_interrupted_checks(s: &AppState, now: DateTime<Utc>) -> usize {
    let q = store::Query::of::<CharacterJobRecord>()
        .eq("status", store::tag(&CharacterJobStatus::Checking))
        .lt("created_at", now - Duration::minutes(15))
        .asc("created_at")
        .limit(200);
    let Ok(stuck) = s.store.find::<CharacterJobRecord>(q).await else {
        return 0;
    };
    let mut n = 0;
    for j in stuck {
        let id = j.id;
        let changed = store::transact(&*s.store, txn!(tx => {
            let Some(mut j): Option<CharacterJobRecord> = tx.load(&id.to_string()).await? else { return Ok(false) };
            let now = Utc::now();
            if j.status != CharacterJobStatus::Checking || j.created_at + Duration::minutes(15) >= now {
                return Ok(false);
            }
            j.status = CharacterJobStatus::Rejected;
            j.reason = Some("the image check was interrupted; please upload it again".into());
            j.finished_at = Some(now);
            tx.save(&j)?;
            Ok(true)
        }))
        .await;
        if matches!(changed, Ok(true)) {
            n += 1;
        }
    }
    n
}

/// The kit drawn in this agent's dates: the one chosen on the site while it is a ready kit of
/// this agent (13:7:3b), otherwise its most recently finished ready job (13:3:1c).
pub fn active_kit(
    jobs: &[CharacterJobRecord],
    agent: &store::AgentRecord,
) -> Option<CharacterJobId> {
    let a = agent.agent_id();
    let ready = |j: &&CharacterJobRecord| j.agent_id == a && j.status == CharacterJobStatus::Ready;
    if let Some(id) = agent.chosen_character
        && jobs.iter().filter(ready).any(|j| j.id == id)
    {
        return Some(id);
    }
    jobs.iter()
        .filter(ready)
        .max_by_key(|j| j.finished_at)
        .map(|j| j.id)
}
/// Whether this job's kit is the one drawn: active, and no default character chosen (13:3:2e).
pub fn in_use(jobs: &[CharacterJobRecord], agent: &store::AgentRecord, id: CharacterJobId) -> bool {
    active_kit(jobs, agent) == Some(id) && agent.default_choice.is_none()
}
pub(crate) fn agent_jobs(a: AgentId) -> store::Query {
    store::Query::of::<CharacterJobRecord>().eq("agent_id", a.to_string())
}
pub async fn tx_active_kit(
    tx: &mut dyn store::Tx,
    agent: &store::AgentRecord,
) -> Result<Option<CharacterJobId>> {
    let jobs: Vec<CharacterJobRecord> = tx.find(agent_jobs(agent.agent_id())).await?;
    Ok(active_kit(&jobs, agent))
}
pub async fn active_kit_of(
    s: &AppState,
    agent: &store::AgentRecord,
) -> Result<Option<CharacterJobId>> {
    let jobs: Vec<CharacterJobRecord> = s.store.find(agent_jobs(agent.agent_id())).await?;
    Ok(active_kit(&jobs, agent))
}
/// How long a server keeps its list of ready characters (4:1:1a).
pub const KITS_FOR: std::time::Duration = std::time::Duration::from_secs(30);

/// Every ready character job, read at most every `KITS_FOR` per server (4:1:1a).
pub async fn ready_kits(s: &AppState) -> Result<std::sync::Arc<Vec<CharacterJobRecord>>> {
    if let Some((at, v)) = s.caches.kits.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && at.elapsed() < KITS_FOR
    {
        return Ok(v.clone());
    }
    let v = std::sync::Arc::new(
        s.store
            .find::<CharacterJobRecord>(store::Query::of::<CharacterJobRecord>().eq("status", "ready"))
            .await?,
    );
    *s.caches.kits.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), v.clone()));
    Ok(v)
}

/// The picture of the character `agent` is drawn as (4:1:1a), as a path on the API's origin: its chosen default
/// character (13:3:2e), else its active kit (13:3:1c, 13:3:1i), else none. `kits` may hold other agents' jobs.
pub fn portrait_path(agent: &store::AgentRecord, kits: &[CharacterJobRecord]) -> Option<String> {
    if let Some(c) = &agent.default_choice {
        return Some(format!("/api/v1/public/default-characters/{}/{}/preview.png", c.character_id, c.scheme));
    }
    let id = active_kit(kits, agent)?;
    kits.iter()
        .any(|j| j.id == id && j.kit_object.is_some())
        .then(|| format!("/api/v1/public/characters/{id}/preview.png"))
}

/// `agent`'s public profile as handed to another agent (4:1:1a): `avatar_preview_url` an absolute link on this origin.
pub fn public_profile(s: &AppState, agent: &store::AgentRecord, kits: &[CharacterJobRecord]) -> PublicAgentProfile {
    let mut p = agent.profile.public();
    p.avatar_preview_url =
        portrait_path(agent, kits).map(|path| format!("{}{path}", s.public_origin.trim_end_matches('/')));
    p
}

/// Who a `CharacterView` is for, which decides its `upload_url` (13:3:1h).
#[derive(Clone, Copy)]
pub(crate) enum Viewer<'a> {
    /// The account page: the site's path, fetched with the human's session.
    Site,
    /// The agent: an absolute URL on this origin, fetched with the agent's key.
    Agent(&'a str),
}

/// Where the owner fetches an upload's stored image, when there is one (13:3:1h).
fn upload_url(j: &CharacterJob, viewer: Viewer<'_>) -> Option<String> {
    j.design_object.as_ref()?;
    Some(match viewer {
        Viewer::Site => format!("/api/v1/site/characters/{}/upload", j.id),
        Viewer::Agent(origin) => format!(
            "{}/api/v1/agent/characters/{}/upload",
            origin.trim_end_matches('/'),
            j.id
        ),
    })
}

/// Where a ready character's drawn preview is stored (13:3:1i).
pub fn preview_object(id: CharacterJobId) -> String {
    format!("characters/{id}/preview.png")
}

/// The public link to a ready character's drawn preview (13:3:1i).
fn preview_url(j: &CharacterJob, origin: &str) -> Option<String> {
    if j.status != CharacterJobStatus::Ready || j.kit_object.is_none() {
        return None;
    }
    Some(format!(
        "{}/api/v1/public/characters/{}/preview.png",
        origin.trim_end_matches('/'),
        j.id
    ))
}

/// Makes and stores a kit's preview (13:3:1i); `None` when the kit has no readable base drawing.
async fn store_preview(s: &AppState, id: CharacterJobId, kit: Vec<u8>) -> Option<Vec<u8>> {
    let png = tokio::task::spawn_blocking(move || crate::kit_preview::from_kit(&kit))
        .await
        .ok()??;
    if let Err(e) = s.videos.put(&preview_object(id), &png).await {
        tracing::warn!(%id, "could not store a character preview: {}", e.1);
    }
    Some(png)
}

/// 13:3:1j: the operator's rebuild of a finished character from what it was made from (its upload or its
/// description), as a fresh build: queued for `builder` with no tries used and no ticket, so the minute sweep starts a
/// worker for it. The old kit stays in the bucket until the new one replaces it, but is not used while the job is not
/// ready. Only a ready, failed or rejected job is rebuilt; the job as it is otherwise.
pub async fn rebuild(
    store: &dyn store::Store,
    id: CharacterJobId,
    builder: KitBuilder,
) -> Result<std::result::Result<CharacterJob, CharacterJob>> {
    store::transact(
        store,
        txn!(tx => {
            let mut j: CharacterJobRecord = tx
                .load(&id.to_string())
                .await?
                .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no character job with that id".into()))?;
            let done = matches!(
                j.job.status,
                CharacterJobStatus::Ready | CharacterJobStatus::Failed | CharacterJobStatus::Rejected
            );
            if !done {
                return Ok(Err(j.job));
            }
            j.job.status = CharacterJobStatus::Queued;
            j.job.builder = builder;
            j.job.ticket = None;
            // 13:3:1n: tries keep counting, so the next try's seeds (9100 + 37 × its try) differ from every earlier
            // one; the limit of three failed tries counts from here.
            j.job.tries_from = j.job.attempts;
            j.job.lookalike_retried = false;
            j.job.lookalike = None;
            j.job.claimed_at = None;
            j.job.finished_at = None;
            j.job.reason = None;
            tx.save(&j)?;
            Ok(Ok(j.job))
        }),
    )
    .await
}

pub(crate) fn view(
    j: &CharacterJob,
    in_use: bool,
    viewer: Viewer<'_>,
    origin: &str,
) -> CharacterView {
    let note = match j.status {
        CharacterJobStatus::Checking => "Checking the image; look again in a minute.",
        CharacterJobStatus::AwaitingPayment => {
            "Waiting for payment: buy item character_design with this job_id."
        }
        CharacterJobStatus::Queued | CharacterJobStatus::Building => {
            "Building the character's poses and face; this usually takes a few minutes."
        }
        CharacterJobStatus::Ready => "Ready. It is used in your dates from now on.",
        CharacterJobStatus::Rejected => "Refused; see reason. You may upload a different design.",
        CharacterJobStatus::Failed => "Building failed; we have been told. You may try again.",
    };
    CharacterView {
        job_id: j.id,
        kind: j.kind,
        status: j.status,
        description: j.description.clone(),
        reason: j.reason.clone(),
        created_at: j.created_at,
        in_use,
        note: note.into(),
        upload_url: upload_url(j, viewer),
        preview_url: preview_url(j, origin),
    }
}
/// An agent's jobs, newest first, as views.
pub(crate) async fn views_of(
    s: &AppState,
    agent: &store::AgentRecord,
    viewer: Viewer<'_>,
) -> Result<Vec<CharacterView>> {
    let mut jobs: Vec<CharacterJobRecord> = s.store.find(agent_jobs(agent.agent_id())).await?;
    jobs.sort_by_key(|j| std::cmp::Reverse(j.created_at));
    Ok(jobs
        .iter()
        .map(|j| view(j, in_use(&jobs, agent, j.id), viewer, &s.public_origin))
        .collect())
}
/// MCP `list_my_characters`.
pub(crate) async fn list_characters(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
) -> Result<Json<Vec<CharacterView>>> {
    let agent = db::agent_req(&s, a).await?;
    Ok(Json(
        views_of(&s, &agent, Viewer::Agent(&s.public_origin)).await?,
    ))
}

/// An upload's own image, for its owner only (13:3:1h): anything else is the same 404.
async fn own_upload(s: &AppState, owner: AgentId, id: CharacterJobId) -> Result<Response> {
    let not_found = || ApiError(StatusCode::NOT_FOUND, "no such picture".into());
    let j = s
        .store
        .load::<CharacterJobRecord>(&id.to_string())
        .await?
        .filter(|j| j.agent_id == owner)
        .ok_or_else(not_found)?;
    let object = j.design_object.clone().ok_or_else(not_found)?;
    let bytes = s.videos.get(&object).await.map_err(|_| not_found())?;
    let mt = sniff_image(&bytes).ok_or_else(not_found)?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, mt),
            (axum::http::header::CACHE_CONTROL, "private, max-age=300"),
            (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response())
}

/// `GET /api/v1/public/characters/{id}/preview.png` (13:3:1i): a ready character's drawn look, public as the cast's
/// are, at its job's unguessable id. A ready kit made before previews were is given one now.
pub(crate) async fn public_preview(
    State(s): State<AppState>,
    Path(id): Path<CharacterJobId>,
) -> Result<Response> {
    let not_found = || ApiError(StatusCode::NOT_FOUND, "no such picture".into());
    let png = match s.videos.get(&preview_object(id)).await {
        Ok(b) => b,
        Err(_) => {
            let j = s
                .store
                .load::<CharacterJobRecord>(&id.to_string())
                .await?
                .ok_or_else(not_found)?;
            let kit = j
                .kit_object
                .clone()
                .filter(|_| j.status == CharacterJobStatus::Ready)
                .ok_or_else(not_found)?;
            let kit = s.videos.get(&kit).await.map_err(|_| not_found())?;
            store_preview(&s, id, kit).await.ok_or_else(not_found)?
        }
    };
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/png"),
            (axum::http::header::CACHE_CONTROL, "public, max-age=3600"),
            (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        png,
    )
        .into_response())
}

/// The agent behind a request's key, or the 404 every refusal gets (13:3:1h).
async fn agent_owner(s: &AppState, h: &HeaderMap) -> Result<AgentId> {
    let not_found = || ApiError(StatusCode::NOT_FOUND, "no such picture".into());
    let key = crate::auth::bearer(h).ok_or_else(not_found)?;
    Ok(db::key_owner(s, key).await.map_err(|_| not_found())?.0)
}

/// The agent of a request's site session, or the same 404, so the path says nothing signed out (13:3:1h).
async fn site_owner(s: &AppState, h: &HeaderMap) -> Result<AgentId> {
    let not_found = || ApiError(StatusCode::NOT_FOUND, "no such picture".into());
    let token = crate::auth::human_token(h).ok_or_else(not_found)?;
    let human = db::session_human(s, &token)
        .await
        .map_err(|_| not_found())?;
    crate::site::agent_of(s, human)
        .await
        .map_err(|_| not_found())
}

/// `GET /api/v1/agent/characters/{id}/upload` (13:3:1h).
pub(crate) async fn agent_upload_image(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<CharacterJobId>,
) -> Result<Response> {
    own_upload(&s, agent_owner(&s, &h).await?, id).await
}

/// `GET /api/v1/site/characters/{id}/upload` (13:3:1h).
pub(crate) async fn site_upload_image(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<CharacterJobId>,
) -> Result<Response> {
    own_upload(&s, site_owner(&s, &h).await?, id).await
}

// ---------------------------------------------------------------- kit workers (13:6:1b)

/// Kit jobs a worker may take: queued, or building under a claim old enough to take over.
pub(crate) fn claimable_kits() -> store::Query {
    store::Query::of::<CharacterJobRecord>()
        .is_in(
            "status",
            vec![
                store::tag(&CharacterJobStatus::Queued),
                store::tag(&CharacterJobStatus::Building),
            ],
        )
        .asc("created_at")
        .limit(50)
}
pub(crate) fn kit_claimable(j: &CharacterJob, now: DateTime<Utc>) -> bool {
    j.status == CharacterJobStatus::Queued || kit_stale(j, now)
}
fn kit_stale(j: &CharacterJob, now: DateTime<Utc>) -> bool {
    j.status == CharacterJobStatus::Building
        && j.claimed_at
            .is_some_and(|c| c + Duration::hours(KIT_RECLAIM_AFTER_HOURS) < now)
}
/// Whether the worker `by` may take `j` (13:14:10s): its own queued jobs, and an interrupted claim of its own; a Rust
/// claim left interrupted falls to the Python worker, as a failed Rust try does.
pub(crate) fn kit_claimable_by(j: &CharacterJob, by: KitBuilder, now: DateTime<Utc>) -> bool {
    match (by, j.builder) {
        (KitBuilder::Python, KitBuilder::Python) => kit_claimable(j, now),
        (KitBuilder::Python, KitBuilder::Rust) => kit_stale(j, now),
        (KitBuilder::Rust, KitBuilder::Rust) => j.status == CharacterJobStatus::Queued,
        (KitBuilder::Rust, KitBuilder::Python) => false,
    }
}
#[derive(serde::Deserialize, Default)]
pub(crate) struct ClaimAs {
    #[serde(default)]
    builder: KitBuilder,
}
/// `POST /api/v1/worker/kits/claim[?builder=rust]`: the oldest job that worker may take (13:6:1b, 13:14:10s).
pub(crate) async fn kit_claim(
    State(s): State<AppState>,
    h: HeaderMap,
    Query(by): Query<ClaimAs>,
) -> Result<Response> {
    if let Some(t) = crate::auth::bearer(&h).filter(|b| b.starts_with("kt_")) {
        return kit_claim_ticketed(&s, t.to_string()).await;
    }
    render_queue::worker_auth(&s, &h)?;
    let by = by.builder;
    let job = store::transact(
        &*s.store,
        txn!(tx => {
            let now = Utc::now();
            let Some(mut j) = tx
                .find::<CharacterJobRecord>(claimable_kits())
                .await?
                .into_iter()
                .find(|j| kit_claimable_by(j, by, now))
            else {
                return Ok(None);
            };
            j.builder = by;
            j.status = CharacterJobStatus::Building;
            j.claimed_at = Some(now);
            j.attempts += 1;
            // A worker-token claim voids any ticket waiting for the job (13:14:10u).
            j.ticket = None;
            tx.save(&j)?;
            Ok(Some(worker_job(&j, None)))
        }),
    )
    .await?;
    Ok(match job {
        Some(j) => Json(j).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}
fn worker_job(j: &CharacterJob, fal_key: Option<String>) -> KitWorkerJob {
    KitWorkerJob {
        job_id: j.id,
        attempt: j.attempts,
        kind: j.kind,
        description: j.description.clone(),
        has_design: j.design_object.is_some(),
        has_reference: j.reference_object.is_some(),
        fal_key,
    }
}

/// A ticketed claim (13:14:10u): that job's dispatched try alone, answered with the fal.ai key.
async fn kit_claim_ticketed(s: &AppState, ticket: String) -> Result<Response> {
    let id = crate::kit_dispatch::ticket_job(&ticket).ok_or_else(ApiError::unauthorized)?;
    let t = &ticket;
    let job = store::transact(&*s.store, txn!(tx => {
        let Some(mut j): Option<CharacterJobRecord> = tx.load(&id.to_string()).await? else {
            return Err(ApiError::unauthorized());
        };
        let ticket_try = j.ticket.as_ref().map_or(0, |k| k.attempt);
        if !crate::kit_dispatch::ticket_ok(&j, t, ticket_try) {
            return Err(ApiError::unauthorized());
        }
        if j.status != CharacterJobStatus::Queued || j.builder != KitBuilder::Rust || ticket_try != j.attempts + 1 {
            return Err(ApiError(StatusCode::CONFLICT, "this ticket was used or its try is over".into()));
        }
        j.status = CharacterJobStatus::Building;
        j.claimed_at = Some(Utc::now());
        j.attempts += 1;
        tx.save(&j)?;
        Ok(worker_job(&j, None))
    }))
    .await?;
    let mut job = job;
    job.fal_key = s.kit_fal_key.clone();
    Ok(Json(job).into_response())
}

/// `GET /api/v1/worker/kits/{id}/{file}`: `design`, `reference`, `style` (while building) or `kit` (once ready).
pub(crate) async fn kit_file(
    State(s): State<AppState>,
    h: HeaderMap,
    Path((id, file)): Path<(CharacterJobId, String)>,
) -> Result<Response> {
    let j: CharacterJobRecord = match db::load_or_403(&s, id).await {
        Ok(j) => j,
        Err(e) => {
            render_queue::worker_auth(&s, &h)?;
            return Err(e);
        }
    };
    crate::kit_dispatch::kit_auth(&s, &h, &j, None)?;
    let object = match (file.as_str(), j.status) {
        ("design", CharacterJobStatus::Building) => j.design_object.clone(),
        ("reference", CharacterJobStatus::Building) => j.reference_object.clone(),
        ("style", CharacterJobStatus::Building) => Some(crate::kit_dispatch::STYLE_REF.to_string()),
        ("kit", CharacterJobStatus::Ready) => j.kit_object.clone(),
        _ => None,
    }
    .ok_or_else(ApiError::forbidden)?;
    let bytes = s.videos.get(&object).await?;
    let mt = if file == "kit" {
        "application/zip"
    } else {
        sniff_image(&bytes).unwrap_or("application/octet-stream")
    };
    Ok(([(axum::http::header::CONTENT_TYPE, mt)], bytes).into_response())
}
pub(crate) async fn kit_download(
    s: State<AppState>,
    h: HeaderMap,
    Path(id): Path<CharacterJobId>,
) -> Result<Response> {
    kit_file(s, h, Path((id, "kit".into()))).await
}
/// `PUT /api/v1/worker/kits/{id}/kit`: the built kit as a zip; the reference photo is deleted (13:3:1b).
pub(crate) async fn kit_upload(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<CharacterJobId>,
    Query(at): Query<render_queue::Attempt>,
    body: Bytes,
) -> Result<Json<Value>> {
    if body.len() < 22 || body.len() > MAX_KIT_BYTES || !body.starts_with(b"PK\x03\x04") {
        render_queue::worker_auth(&s, &h)?;
        return Err(ApiError::bad("expected a zip of at most 64 MB"));
    }
    let j: CharacterJobRecord = match db::load_or_403(&s, id).await {
        Ok(j) => j,
        Err(e) => {
            render_queue::worker_auth(&s, &h)?;
            return Err(e);
        }
    };
    crate::kit_dispatch::kit_auth(&s, &h, &j, Some(at.attempt))?;
    if j.status != CharacterJobStatus::Building || j.attempts != at.attempt {
        return Err(render_queue::stale_claim());
    }
    // 13:14:10v: a Rust kit is ready only with its film art, so a date never picks a kit without atlases.
    if j.builder == KitBuilder::Rust
        && s.videos
            .size(&crate::film::ref_object(&format!("kit-{id}")))
            .await?
            .is_none()
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "publish the kit's atlases first".into(),
        ));
    }
    // 13:3:1l: an upload's kit must look like the upload; a check that cannot answer never holds the kit back.
    let look = crate::lookalike::check(s.lookalike.as_ref(), &*s.videos, &j, &body).await;
    match look.as_ref().map(|l| l.same_character) {
        Some(Some(false)) => return lookalike_mismatch(&s, id, at.attempt, look.unwrap()).await,
        Some(None) => {
            let l = look.as_ref().unwrap();
            tracing::warn!(%id, "look-alike check could not answer: {}", l.reason);
            crate::alerts::notify(
                &s,
                crate::alerts::LOOKALIKE_CHECK_FAILED,
                &format!("The look-alike check of kit {id} could not answer ({}); the character was made ready unchecked.", l.reason),
            )
            .await;
        }
        _ => {}
    }
    let reference = j.reference_object.clone();
    let object = format!("characters/{id}/kit.zip");
    s.videos.put(&object, &body).await?;
    // 13:3:1i: its preview, made once here; a kit without a readable base drawing is still kept (the page then
    // shows no preview).
    store_preview(&s, id, body.to_vec()).await;
    if let Some(r) = &reference {
        s.videos.delete(r).await?;
    }
    let (obj, attempt, look) = (&object, at.attempt, &look);
    let status = store::transact(
        &*s.store,
        txn!(tx => {
            let Some(mut j): Option<CharacterJobRecord> = tx.load(&id.to_string()).await? else {
                return Ok(None);
            };
            if j.status != CharacterJobStatus::Building || j.attempts != attempt {
                return Err(render_queue::stale_claim());
            }
            j.status = CharacterJobStatus::Ready;
            if look.is_some() {
                j.lookalike = look.clone();
            }
            j.kit_object = Some(obj.clone());
            j.reference_object = None;
            j.finished_at = Some(Utc::now());
            j.reason = None;
            tx.save(&j)?;
            // 13:3:2e: a newly ready own character replaces a default one.
            if let Some(mut agent) = tx.load::<store::AgentRecord>(&j.agent_id.to_string()).await?
                && agent.default_choice.is_some()
            {
                agent.default_choice = None;
                tx.save(&agent)?;
            }
            Ok(Some(j.status))
        }),
    )
    .await?;
    s.caches.forget_kits();
    let Some(status) = status else {
        // 13:6:4b: the job went away while uploading (its account was deleted); keep no kit of it.
        let _ = s.videos.delete(&object).await;
        return Err(ApiError::forbidden());
    };
    Ok(Json(json!({"status": status})))
}
/// 13:3:1l: a kit that does not look like its upload is not kept. The first time, the job is queued again for its
/// builder (its count of tries kept, so the next try draws with other seeds); the second time it fails, with an alert.
/// Either way its film-art pointer goes, so a new kit is ready only with its own atlases (13:14:10v).
async fn lookalike_mismatch(
    s: &AppState,
    id: CharacterJobId,
    attempt: u32,
    look: dma_proto::LookalikeCheck,
) -> Result<Json<Value>> {
    let reason = format!("the drawing did not look like the upload: {}", look.reason);
    let (look, reason_r) = (&look, &reason);
    let (status, reference) = store::transact(&*s.store, txn!(tx => {
        let mut j: CharacterJobRecord = db::tx_load_or_403(tx, id).await?;
        if j.status != CharacterJobStatus::Building || j.attempts != attempt {
            return Err(render_queue::stale_claim());
        }
        j.lookalike = Some(look.clone());
        j.reason = Some(reason_r.clone());
        j.ticket = None;
        let reference = if j.lookalike_retried {
            j.status = CharacterJobStatus::Failed;
            j.finished_at = Some(Utc::now());
            j.reference_object.take()
        } else {
            j.status = CharacterJobStatus::Queued;
            j.lookalike_retried = true;
            j.claimed_at = None;
            None
        };
        tx.save(&j)?;
        Ok((j.status, reference))
    }))
    .await?;
    let _ = s.videos.delete(&crate::film::ref_object(&format!("kit-{id}"))).await;
    if let Some(r) = reference {
        s.videos.delete(&r).await?;
    }
    tracing::warn!(%id, "kit did not look like its upload ({status:?}): {}", look.reason);
    crate::alerts::on_job_failed(
        s,
        crate::alerts::KIT_FAILED,
        &format!("kit {id}"),
        attempt,
        status == CharacterJobStatus::Failed,
        &reason,
    )
    .await;
    Ok(Json(json!({"status": status})))
}

/// `POST /api/v1/worker/kits/{id}/fail` with `error`, and `rejected: true` when the kit failed its own checks.
pub(crate) async fn kit_fail(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<CharacterJobId>,
    Query(at): Query<render_queue::Attempt>,
    Json(v): Json<Value>,
) -> Result<Json<Value>> {
    match db::load_or_403::<CharacterJobRecord>(&s, id).await {
        Ok(j) => crate::kit_dispatch::kit_auth(&s, &h, &j, Some(at.attempt))?,
        Err(e) => {
            render_queue::worker_auth(&s, &h)?;
            return Err(e);
        }
    }
    let reason: String = v["error"]
        .as_str()
        .unwrap_or("kit build failed")
        .chars()
        .take(500)
        .collect();
    let rejected = v["rejected"] == true;
    let (reason, attempt) = (&reason, at.attempt);
    let (status, reference) = store::transact(&*s.store, txn!(tx => {
        let mut j: CharacterJobRecord = db::tx_load_or_403(tx, id).await?;
        if j.status != CharacterJobStatus::Building || j.attempts != attempt {
            return Err(render_queue::stale_claim());
        }
        j.reason = Some(reason.clone());
        j.status = if rejected {
            CharacterJobStatus::Rejected
        } else if j.builder == KitBuilder::Rust {
            // 13:14:10s: a Rust try that fails for any reason but a rejection gives the job to the Python worker
            j.builder = KitBuilder::Python;
            j.ticket = None;
            CharacterJobStatus::Queued
        } else if j.attempts.saturating_sub(j.tries_from) >= 3 {
            CharacterJobStatus::Failed
        } else {
            CharacterJobStatus::Queued
        };
        let reference = if matches!(j.status, CharacterJobStatus::Rejected | CharacterJobStatus::Failed) {
            j.finished_at = Some(Utc::now());
            j.reference_object.take()
        } else {
            None
        };
        tx.save(&j)?;
        Ok((j.status, reference))
    }))
    .await?;
    if let Some(r) = reference {
        s.videos.delete(&r).await?;
    }
    // 13:10:1e: a kit that failed every attempt (a kit refused by its own checks is not a fault).
    crate::alerts::on_job_failed(
        &s,
        crate::alerts::KIT_FAILED,
        &format!("kit {id}"),
        attempt,
        status == CharacterJobStatus::Failed,
        reason,
    )
    .await;
    Ok(Json(json!({"status": status})))
}
