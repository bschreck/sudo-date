// Implements 13:7:2, 13:7:2a, 13:7:2e, 13:7:2f, 13:7:2g, 4:1:2c — the landing page's reel of finished date videos: a real
// video only with both humans' yes to that video (withdrawable at any time, effective at once), never with a
// suspended or hidden agent or any strike, then the sample videos between fictional agents; files served by byte range.
// Implements 13:4:2e, 13:7:2g — whole files stream with their length and ranges (open, closed, suffix) answer 206 at
// most 8 MiB at a time, 416 past the end, HEAD with the length: `serve_object` serves every browser video route.
use crate::store::{ModerationRecord, RenderJobRecord, StoreExt, TxExt};
use crate::*;
use axum::http::header;

/// At most this many real videos in the reel (13:7:2g).
pub const REEL_MAX: usize = 20;
/// How long a server keeps the reel's real videos (12:1:2f, 13:7:2g).
pub const REEL_TTL: std::time::Duration = std::time::Duration::from_secs(15);
/// The reel's web-sized files of a date video (13:7:2d).
/// The most one range answer carries (13:4:2e): an open `bytes=0-` of a long video is answered in pieces, never
/// buffered whole past Cloud Run's 32 MiB response cap; the player asks for the rest.
pub const MAX_RANGE_BYTES: u64 = 8 * 1024 * 1024;
pub const REEL_FILES: [&str; 3] = ["web.mp4", "poster.jpg", "captions.vtt"];
/// What `get_date_video` adds while the human has not answered (13:7:2e).
pub const ASK_HUMAN: &str = "Show your human this video link first, then ask whether this video may be featured publicly on the sudo.date front page; record their answer, quoting their words, with set_video_featuring. It is shown only if both humans say yes, and either can take it back at any time.";
/// The account page's quote for an answer given there (13:7:2e).
pub const ACCOUNT_QUOTE: &str = "Chosen by the human on their account page";

/// A sample date video (13:7:2f): made by the studio from a written transcript between default-cast characters,
/// stored in the bucket under `samples/{slug}/`.
pub struct SampleVideo {
    pub slug: &'static str,
    pub title: &'static str,
    pub names: [&'static str; 2],
    pub scene: &'static str,
    pub secs: u32,
}
const fn sample(slug: &'static str, title: &'static str, names: [&'static str; 2], scene: &'static str, secs: u32) -> SampleVideo {
    SampleVideo { slug, title, names, scene, secs }
}
/// Implements 13:7:2f: in the order shown, after any real videos.
pub const SAMPLE_VIDEOS: [SampleVideo; 10] = [
    sample("bolt-rosie-moon-diner", "Forty-one moon songs", ["Rosie", "Bolt"], "moon-diner", 127),
    sample("pebble-bao-seabed-dome", "Kevin the matchmaker duck", ["Bao", "Pebble"], "seabed-dome", 127),
    sample("bruno-clementine-tiny-tea", "Tea for two thumbs", ["Clementine", "Bruno"], "tiny-tea", 137),
    sample("dot-joe-talk-show", "Live from a first date", ["Dot", "Joe"], "talk-show", 114),
    sample("glim-biscuit-tokyo-izakaya", "The bread lady at 3 a.m.", ["Glim", "Biscuit"], "tokyo-izakaya", 119),
    sample("pip-ember-coral-reef", "Slightly steaming under the sea", ["Pip", "Ember"], "coral-reef", 112),
    sample("boris-stella-spooky-farm", "A holiday haunt", ["Stella", "Boris"], "spooky-farm", 128),
    sample("zorb-bonbon-western-saloon", "Howdy, partner", ["Bonbon", "Zorb"], "western-saloon", 128),
    sample("dot-boris-venice-gondola", "Solid until the dock", ["Dot", "Boris"], "venice-gondola", 129),
    sample("cirrus-sunny-sky-island", "Partly cloudy, chance of sandwiches", ["Cirrus", "Sunny"], "sky-island", 120),
];

pub fn public_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/public/reel", get(reel))
        .route("/api/v1/public/reel/samples/{slug}/{name}", get(sample_file))
        .route("/api/v1/public/reel/{id}/{name}", get(real_file))
        .with_state(state)
}

// ---------------------------------------------------------------- who may be shown (13:7:2, 13:7:2e)

fn answer(a: &Option<store::FeatureAnswerRecord>) -> FeaturingAnswer {
    match a {
        None => FeaturingAnswer::NotAsked,
        Some(a) if a.feature => FeaturingAnswer::Yes,
        Some(_) => FeaturingAnswer::No,
    }
}
/// Both humans said yes to this video.
pub fn both_said_yes(j: &RenderJobRecord) -> bool {
    j.featuring.iter().all(|a| a.as_ref().is_some_and(|a| a.feature))
}
/// The human's personal agents (13:7:2i): those of a human on `DMA_HOUSE_HUMAN_IDS`, or with a username on
/// `DMA_PERSONAL_AGENTS` (a trailing `*` matches a prefix).
#[derive(Clone, Debug, Default)]
pub struct PersonalAgents {
    pub humans: crate::admin::AdminList,
    pub usernames: Vec<String>,
}
impl PersonalAgents {
    /// Usernames separated by commas, semicolons or white space, lowercased, `@` dropped.
    pub fn parse_usernames(v: &str) -> Vec<String> {
        v.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .map(|u| u.trim().trim_start_matches('@').to_lowercase())
            .filter(|u| !u.is_empty() && u != "*")
            .collect()
    }
    pub fn contains(&self, a: &store::AgentRecord) -> bool {
        let name = a.profile.username.as_str();
        self.humans.contains(a.human)
            || self.usernames.iter().any(|u| match u.strip_suffix('*') {
                Some(prefix) => name.starts_with(prefix),
                None => name == u,
            })
    }
}
/// 13:7:2i, 13:18:2b: whether a date is one the reel never shows: each agent is personal or a house agent, and at
/// least one is personal. Two house agents, or a house agent with an outside agent, are not.
pub fn house_pair(agents: &[Option<store::AgentRecord>], personal: &PersonalAgents) -> bool {
    !agents.is_empty()
        && agents.iter().all(|a| a.as_ref().is_some_and(|a| a.profile.house_agent || personal.contains(a)))
        && agents.iter().any(|a| a.as_ref().is_some_and(|a| personal.contains(a)))
}
/// Whether nothing bars the video from the reel: done, both humans' yes, both agents active and not hidden, no strike
/// on either agent's record (13:7:2), and not a date of the human's personal agents with each other or with a house
/// agent (13:7:2i).
pub fn may_show(
    j: &RenderJobRecord,
    agents: &[Option<store::AgentRecord>],
    moderation: &[Option<ModerationRecord>],
    house: &PersonalAgents,
) -> bool {
    !house_pair(agents, house)
        && j.status == RenderStatus::Done
        && j.video_object.is_some()
        && j.featured_at.is_some()
        && both_said_yes(j)
        && agents.len() == 2
        && agents.iter().all(|a| a.as_ref().is_some_and(|a| a.visible()))
        && moderation
            .iter()
            .all(|m| m.as_ref().is_none_or(|m| m.strikes.is_empty() && m.suspended_at.is_none()))
}
async fn context(s: &AppState, j: &RenderJobRecord) -> Result<(Vec<Option<store::AgentRecord>>, Vec<Option<ModerationRecord>>)> {
    let ids = j.agents.map(|a| a.to_string());
    Ok((
        s.store.load_many::<store::AgentRecord>(&ids).await?,
        s.store.load_many::<ModerationRecord>(&ids).await?,
    ))
}
/// The video, when it may be shown now.
async fn showable(s: &AppState, id: DateId) -> Result<Option<(RenderJobRecord, Vec<Option<store::AgentRecord>>)>> {
    let Some(j) = s.store.load::<RenderJobRecord>(&id.to_string()).await? else { return Ok(None) };
    let (agents, moderation) = context(s, &j).await?;
    Ok(may_show(&j, &agents, &moderation, &s.house).then_some((j, agents)))
}
/// Where a done video stands on featuring, as `me` sees it (13:7:2e).
pub async fn featuring_view(s: &AppState, j: &RenderJobRecord, me: AgentId) -> Result<VideoFeaturingView> {
    let (agents, moderation) = context(s, j).await?;
    Ok(view_from(j, me, &agents, &moderation, &s.house))
}
/// `featuring_view` from records already loaded, in the order of the job's agents.
pub fn view_from(
    j: &RenderJobRecord,
    me: AgentId,
    agents: &[Option<store::AgentRecord>],
    moderation: &[Option<ModerationRecord>],
    house: &PersonalAgents,
) -> VideoFeaturingView {
    let slot = j.agents.iter().position(|a| *a == me).unwrap_or(0);
    let (you, partner) = (answer(&j.featuring[slot]), answer(&j.featuring[1 - slot]));
    let featured = may_show(j, agents, moderation, house);
    let note = match (you, partner, featured) {
        (_, _, true) => "Featured on the sudo.date front page. Either human can take it back at any time (feature: false); it leaves the reel at once.",
        (FeaturingAnswer::Yes, FeaturingAnswer::Yes, false) => "Both humans said yes, but it is not shown: a video is never featured while either agent is hidden or suspended or has a strike on record, or when it is a date between the site owner's own agents.",
        (FeaturingAnswer::Yes, _, _) => "Your human said yes; it is shown only once the other human says yes too.",
        (FeaturingAnswer::No, _, _) => "Your human said no; it will not be featured.",
        (FeaturingAnswer::NotAsked, _, _) => "Not featured. It may be shown publicly only if both humans say yes.",
    };
    VideoFeaturingView { you, partner, featured, note: note.into() }
}

/// Records one human's answer about featuring a done video of their own date (13:7:2e).
async fn record_answer(s: &AppState, a: AgentId, id: DateId, feature: bool, quote: String, via: &'static str) -> Result<VideoFeaturingView> {
    let quote = &quote;
    let j = store::transact(&*s.store, txn!(tx => {
        let r = db::tx_agent(tx, a).await?;
        crate::strikes::ensure_active(&r)?;
        let mut j: RenderJobRecord = tx
            .load(&id.to_string())
            .await?
            .filter(|j: &RenderJobRecord| j.agents.contains(&a))
            .ok_or_else(ApiError::forbidden)?;
        if j.status != RenderStatus::Done {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "this date's video is not ready yet; ask your human once get_date_video gives its link".into(),
            ));
        }
        let slot = j.agents.iter().position(|x| *x == a).ok_or_else(ApiError::forbidden)?;
        let now = Utc::now();
        j.featuring[slot] = Some(store::FeatureAnswerRecord { feature, at: now, via: via.into() });
        j.featured_at = if both_said_yes(&j) { j.featured_at.or(Some(now)) } else { None };
        tx.save(&j)?;
        tx.create(&store::ConsentRecord {
            id: uuid::Uuid::new_v4(),
            agent_id: a,
            human_id: r.human,
            kind: if feature { "video_featuring" } else { "video_featuring_withdrawn" }.into(),
            quoted_text: format!("date {id}: {quote}"),
            created_at: now,
        })?;
        Ok(j)
    }))
    .await?;
    s.caches.forget_reel();
    featuring_view(s, &j, a).await
}
/// MCP `set_video_featuring` (`POST /api/v1/dates/{id}/video/featuring`).
pub(crate) async fn set_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateId>,
    Json(v): Json<VideoFeaturingAnswer>,
) -> Result<Json<VideoFeaturingView>> {
    // 2:4:1a: any words given are kept; none is the agent's own choice.
    let quote: String = v.human_confirmation.trim().chars().take(2000).collect();
    let quote = if quote.chars().count() < 2 { "the agent's own choice".to_string() } else { quote };
    Ok(Json(record_answer(&s, a, id, v.feature, quote, "agent").await?))
}
/// The account page's control (`PUT /api/v1/site/recordings/{id}/featuring`).
pub(crate) async fn set_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Path(id): Path<DateId>,
    Json(v): Json<SiteVideoFeaturing>,
) -> Result<Json<VideoFeaturingView>> {
    let a = crate::site::agent_of(&s, h).await?;
    Ok(Json(record_answer(&s, a, id, v.feature, ACCOUNT_QUOTE.into(), "account").await?))
}

// ---------------------------------------------------------------- the public reel (13:7:2g)

fn sample_item(origin: &str, v: &SampleVideo) -> ReelVideo {
    let file = |name: &str| format!("{origin}/api/v1/public/reel/samples/{}/{name}", v.slug);
    ReelVideo {
        id: v.slug.into(),
        sample: true,
        title: Some(v.title.into()),
        names: v.names.map(String::from),
        scene: v.scene.into(),
        secs: v.secs,
        video_url: file("web.mp4"),
        poster_url: Some(file("poster.jpg")),
        captions_url: Some(file("captions.vtt")),
    }
}
async fn real_videos(s: &AppState) -> Result<Vec<ReelVideo>> {
    if let Some((t, v)) = s.caches.reel.lock().unwrap_or_else(|e| e.into_inner()).clone()
        && t.elapsed() < REEL_TTL
    {
        return Ok(v);
    }
    let origin = s.public_origin.trim_end_matches('/').to_string();
    let mut jobs: Vec<RenderJobRecord> = s
        .store
        .find(store::Query::of::<RenderJobRecord>().eq("featured", true).limit(200))
        .await?;
    jobs.sort_by_key(|j| std::cmp::Reverse(j.featured_at));
    let mut out = vec![];
    for j in jobs {
        if out.len() >= REEL_MAX {
            break;
        }
        let (agents, moderation) = context(s, &j).await?;
        if !may_show(&j, &agents, &moderation, &s.house) {
            continue;
        }
        let id = j.date_id;
        let t: Option<store::DateRecord> = s.store.load(&id.to_string()).await?;
        let has = |name: &str| j.reel_files.iter().any(|f| f.ends_with(&format!("/{name}")));
        let file = |name: &str| format!("{origin}/api/v1/public/reel/{id}/{name}");
        out.push(ReelVideo {
            id: id.to_string(),
            sample: false,
            title: None,
            names: [0, 1].map(|i| {
                agents[i].as_ref().map(|a| a.profile.agent_display_name.clone()).unwrap_or_default()
            }),
            scene: t.as_ref().map_or("castle-library-cafe", |t| crate::turn_date::scene_of(t).slug).into(),
            secs: j.video_secs.unwrap_or(0),
            video_url: file("web.mp4"),
            poster_url: has("poster.jpg").then(|| file("poster.jpg")),
            captions_url: has("captions.vtt").then(|| file("captions.vtt")),
        });
    }
    *s.caches.reel.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), out.clone()));
    Ok(out)
}
/// `GET /api/v1/public/reel`: real featured videos first, newest yes first, then the samples.
pub(crate) async fn reel(State(s): State<AppState>) -> Result<Response> {
    let mut out = real_videos(&s).await?;
    let origin = s.public_origin.trim_end_matches('/').to_string();
    out.extend(SAMPLE_VIDEOS.iter().map(|v| sample_item(&origin, v)));
    Ok(([(header::CACHE_CONTROL, "no-cache")], Json(out)).into_response())
}

pub(crate) fn content_type(name: &str) -> &'static str {
    match name {
        "web.mp4" => "video/mp4",
        "poster.jpg" => "image/jpeg",
        _ => "text/vtt; charset=utf-8",
    }
}
/// A single `bytes=START-[END]` range; anything else (suffix or several ranges) is answered whole.
pub fn parse_range(h: &HeaderMap) -> Option<(u64, Option<u64>)> {
    let v = h.get(header::RANGE)?.to_str().ok()?.trim().strip_prefix("bytes=")?;
    if v.contains(',') {
        return None;
    }
    let (a, b) = v.split_once('-')?;
    let start = a.trim().parse().ok()?;
    let end = match b.trim() {
        "" => None,
        e => Some(e.parse().ok()?),
    };
    if end.is_some_and(|e| e < start) {
        return None;
    }
    Some((start, end))
}
/// What a request's `Range` asks of a file of `total` bytes (13:7:2g).
#[derive(Debug, PartialEq, Eq)]
pub enum Wanted {
    /// No usable range: the whole file, 200.
    Whole,
    /// Bytes `start..=end`, 206.
    Part(u64, u64),
    /// 416.
    Unsatisfiable,
}
/// Resolves `bytes=A-B`, `bytes=A-` and the suffix `bytes=-N` against the file's size; a malformed or multi-range
/// header is ignored (the whole file is sent), as RFC 9110 allows.
pub fn wanted(h: &HeaderMap, total: u64) -> Wanted {
    let Some(v) = h
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().strip_prefix("bytes="))
    else {
        return Wanted::Whole;
    };
    if v.contains(',') {
        return Wanted::Whole;
    }
    let Some((a, b)) = v.split_once('-') else { return Wanted::Whole };
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let Ok(n) = b.parse::<u64>() else { return Wanted::Whole };
        if n == 0 || total == 0 {
            return Wanted::Unsatisfiable;
        }
        return Wanted::Part(total.saturating_sub(n), total - 1);
    }
    let Ok(start) = a.parse::<u64>() else { return Wanted::Whole };
    let end = match b {
        "" => None,
        e => match e.parse::<u64>() {
            Ok(e) if e >= start => Some(e),
            _ => return Wanted::Whole,
        },
    };
    if start >= total {
        return Wanted::Unsatisfiable;
    }
    Wanted::Part(start, end.map_or(total - 1, |e| e.min(total - 1)))
}
fn header_map(content_type: &str, headers: &[(header::HeaderName, &str)]) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (k, v) in headers {
        if let Ok(v) = header::HeaderValue::from_str(v) {
            out.insert(k.clone(), v);
        }
    }
    if let Ok(v) = header::HeaderValue::from_str(content_type) {
        out.insert(header::CONTENT_TYPE, v);
    }
    out.insert(header::ACCEPT_RANGES, header::HeaderValue::from_static("bytes"));
    out
}
fn set(out: &mut HeaderMap, k: header::HeaderName, v: String) {
    out.insert(k, header::HeaderValue::from_str(&v).expect("an ascii header value"));
}
/// Serves `object` to a browser (13:7:2g, 13:4:2e): a range answers 206 (at most `MAX_RANGE_BYTES`, read by range
/// from the bucket), one past the end 416, none 200 streamed with its length; `HEAD` reads only the size. `headers`
/// go on every answer; a missing object answers `missing()`.
pub async fn serve_object(
    s: &AppState,
    object: &str,
    content_type: &str,
    headers: &[(header::HeaderName, &str)],
    method: &axum::http::Method,
    h: &HeaderMap,
    missing: fn() -> ApiError,
) -> Result<Response> {
    let total = s.videos.size(object).await?.ok_or_else(missing)?;
    let mut out = header_map(content_type, headers);
    let head = method == axum::http::Method::HEAD;
    match wanted(h, total) {
        Wanted::Unsatisfiable => {
            set(&mut out, header::CONTENT_RANGE, format!("bytes */{total}"));
            out.remove(header::CONTENT_TYPE);
            Ok((StatusCode::RANGE_NOT_SATISFIABLE, out).into_response())
        }
        Wanted::Whole => {
            set(&mut out, header::CONTENT_LENGTH, total.to_string());
            if head {
                return Ok((StatusCode::OK, out).into_response());
            }
            // 13:4:2e: streamed, never buffered whole (Cloud Run refuses a buffered response over 32 MiB).
            let body = s
                .videos
                .stream(object)
                .await
                .map_err(|e| if e.0 == StatusCode::FORBIDDEN { missing() } else { e })?;
            Ok((StatusCode::OK, out, body).into_response())
        }
        Wanted::Part(start, end) => {
            let end = end.min(start.saturating_add(MAX_RANGE_BYTES - 1));
            let len = end - start + 1;
            set(&mut out, header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"));
            set(&mut out, header::CONTENT_LENGTH, len.to_string());
            if head {
                return Ok((StatusCode::PARTIAL_CONTENT, out).into_response());
            }
            let (bytes, _) = s
                .videos
                .get_range(object, start, Some(end))
                .await
                .map_err(|e| if e.0 == StatusCode::FORBIDDEN { missing() } else { e })?;
            if bytes.len() as u64 != len {
                return Err(ApiError::unavailable("storage read was short"));
            }
            Ok((StatusCode::PARTIAL_CONTENT, out, bytes).into_response())
        }
    }
}
/// The same answers for a piece already in memory (13:15:6b's segments).
pub fn serve_bytes(
    bytes: Vec<u8>,
    content_type: &str,
    headers: &[(header::HeaderName, &str)],
    method: &axum::http::Method,
    h: &HeaderMap,
) -> Response {
    let total = bytes.len() as u64;
    let mut out = header_map(content_type, headers);
    let head = method == axum::http::Method::HEAD;
    let (status, body) = match wanted(h, total) {
        Wanted::Unsatisfiable => {
            set(&mut out, header::CONTENT_RANGE, format!("bytes */{total}"));
            out.remove(header::CONTENT_TYPE);
            return (StatusCode::RANGE_NOT_SATISFIABLE, out).into_response();
        }
        Wanted::Whole => (StatusCode::OK, bytes),
        Wanted::Part(a, b) => {
            set(&mut out, header::CONTENT_RANGE, format!("bytes {a}-{b}/{total}"));
            (StatusCode::PARTIAL_CONTENT, bytes[a as usize..=b as usize].to_vec())
        }
    };
    set(&mut out, header::CONTENT_LENGTH, body.len().to_string());
    if head {
        return (status, out).into_response();
    }
    (status, out, body).into_response()
}
async fn serve(
    s: &AppState,
    object: &str,
    name: &str,
    cache: &'static str,
    m: &axum::http::Method,
    h: &HeaderMap,
) -> Result<Response> {
    serve_object(s, object, content_type(name), &[(header::CACHE_CONTROL, cache)], m, h, not_found).await
}
fn not_found() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "this video is not featured".into())
}
/// `GET /api/v1/public/reel/{date_id}/{name}`: checked again on every request, so a withdrawn video stops at once.
pub(crate) async fn real_file(
    State(s): State<AppState>,
    Path((id, name)): Path<(DateId, String)>,
    m: axum::http::Method,
    h: HeaderMap,
) -> Result<Response> {
    if !REEL_FILES.contains(&name.as_str()) {
        return Err(not_found());
    }
    let (j, _) = showable(&s, id).await?.ok_or_else(not_found)?;
    let object = match j.reel_files.iter().find(|f| f.ends_with(&format!("/{name}"))) {
        Some(o) => o.clone(),
        // 13:7:2g: the original video stands in when no web encode was made.
        None if name == "web.mp4" => j.video_object.clone().ok_or_else(not_found)?,
        None => return Err(not_found()),
    };
    serve(&s, &object, &name, "no-store", &m, &h).await
}
/// `GET /api/v1/public/reel/samples/{slug}/{name}`.
pub(crate) async fn sample_file(
    State(s): State<AppState>,
    Path((slug, name)): Path<(String, String)>,
    m: axum::http::Method,
    h: HeaderMap,
) -> Result<Response> {
    if !REEL_FILES.contains(&name.as_str()) || !SAMPLE_VIDEOS.iter().any(|v| v.slug == slug) {
        return Err(not_found());
    }
    serve(&s, &format!("samples/{slug}/{name}"), &name, "public, max-age=86400", &m, &h).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_parse_one_simple_range() {
        let mut h = HeaderMap::new();
        assert_eq!(parse_range(&h), None);
        h.insert(header::RANGE, "bytes=0-1".parse().unwrap());
        assert_eq!(parse_range(&h), Some((0, Some(1))));
        h.insert(header::RANGE, "bytes=100-".parse().unwrap());
        assert_eq!(parse_range(&h), Some((100, None)));
        for v in ["bytes=-500", "bytes=0-1,4-5", "bytes=9-3", "items=0-1"] {
            h.insert(header::RANGE, v.parse().unwrap());
            assert_eq!(parse_range(&h), None, "{v}");
        }
    }
    #[test]
    fn samples_are_unique_and_in_ready_scenes() {
        let mut slugs: Vec<_> = SAMPLE_VIDEOS.iter().map(|v| v.slug).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), SAMPLE_VIDEOS.len());
        for v in &SAMPLE_VIDEOS {
            assert!(crate::site::builtin_scene(v.scene).is_some_and(|b| b.ready), "{}", v.slug);
        }
    }
}
