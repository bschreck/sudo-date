// Implements 13:4:5d, 13:5:4g, 13:15:2, 13:15:2a, 13:15:2c, 13:15:3, 13:15:3a, 13:15:3b, 13:15:3c, 13:15:3d, 13:15:4, 13:15:4a,
// 13:15:4b, 13:15:4c, 13:15:6, 13:15:6a, 13:15:6b, 13:15:6c, 13:15:6f — the private live stream: each human's watch
// link, the event playlist written from the film job's runs, their fragments, the date's song and status, renewing a
// link, and the public stream both humans must agree to.
// Implements 13:4:4, 13:4:4b — a voiced date's stream never shows captioned pictures: until its voiced runs exist the
// status says the date, with voices, is on its way.
use crate::store::{DateRecord, FilmJobRecord, ModerationRecord, RunParts, StoreExt, TxExt};
use crate::*;
use axum::extract::Query as UrlQuery;
use axum::http::header;
use base64::Engine as _;
use dma_proto::film::{FilmRun, FilmStatus};
use dma_proto::turn::WishAnswer;
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// A watch link lives this long after its date ends, and a streamed date's runs are kept as long (13:15:2a, 13:15:6c).
pub const WATCH_DAYS: i64 = 7;
/// Frames in a whole fragment (13:14:5a: 2 s at 30 fps).
pub const FRAGMENT_FRAMES: u64 = 60;
pub const FPS: f64 = 30.0;
/// How much of a run is read at a time to find its fragments (13:15:6f).
const INDEX_WINDOW: u64 = 8 * 1024 * 1024;
/// The longest a `status` call waits for something to change (13:15:3d).
pub const STATUS_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
/// The consent quote of an answer given on the watch page (13:15:4c).
pub const PAGE_QUOTE: &str = "Chosen by the human on the watch page";

/// The routes a token or a public date opens, outside the agent API (13:15:2a, 13:15:4a).
pub fn public_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/watch/{token}/status", get(watch_status))
        .route("/api/v1/watch/{token}/live.m3u8", get(watch_playlist))
        .route("/api/v1/watch/{token}/seg/{name}", get(watch_segment))
        .route("/api/v1/watch/{token}/song", get(watch_song))
        .route("/api/v1/watch/{token}/public", post(watch_public))
        .route("/api/v1/public/live", get(public_list))
        .route("/api/v1/public/live/{id}/status", get(public_status))
        .route("/api/v1/public/live/{id}/live.m3u8", get(public_playlist))
        .route("/api/v1/public/live/{id}/seg/{name}", get(public_segment))
        .route("/api/v1/public/live/{id}/song", get(public_song))
        .with_state(state)
}

// ---------------------------------------------------------------- tokens (13:15:2c)

fn watch_mac(s: &AppState, id: DateId, seat: usize, generation: u32) -> [u8; 32] {
    let mut k = <Hmac<Sha256> as Mac>::new_from_slice(&s.film.link_key).expect("any key length");
    k.update(b"dma watch links");
    let key = k.finalize().into_bytes();
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&key).expect("any key length");
    m.update(format!("watch\n{id}\n{seat}\n{generation}").as_bytes());
    m.finalize().into_bytes().into()
}
/// A seat's watch token for a generation.
pub fn token(s: &AppState, id: DateId, seat: usize, generation: u32) -> String {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!(
        "{}.{}",
        id.as_uuid().simple(),
        b64.encode(watch_mac(s, id, seat, generation))
    )
}
/// A seat's watch link, once the stream is paid (13:15:2a).
pub fn watch_url(s: &AppState, t: &DateRecord, seat: usize) -> Option<String> {
    let st = t.stream.as_ref()?;
    Some(format!(
        "{}/watch/{}",
        s.public_origin.trim_end_matches('/'),
        token(s, t.id, seat, st.generation[seat])
    ))
}
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
fn not_found() -> ApiError {
    ApiError(
        StatusCode::NOT_FOUND,
        "this link does not play anything".into(),
    )
}
fn split_token(token: &str) -> Option<(DateId, Vec<u8>)> {
    let (id, mac) = token.split_once('.')?;
    if id.len() != 32 || mac.len() != 43 {
        return None;
    }
    let id = DateId(uuid::Uuid::parse_str(id).ok()?);
    let mac = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(mac)
        .ok()?;
    Some((id, mac))
}
fn seat_of(t: &DateRecord, a: AgentId) -> Result<usize> {
    t.agents
        .iter()
        .position(|x| *x == a)
        .ok_or_else(ApiError::forbidden)
}

/// What a request plays: the date, its film job, the seat of the token's human (none on the public page), and both
/// agents with their moderation records.
struct Source {
    date: DateRecord,
    job: Option<FilmJobRecord>,
    seat: Option<usize>,
    agents: Vec<Option<store::AgentRecord>>,
    moderation: Vec<Option<ModerationRecord>>,
}

async fn load_context(s: &AppState, date: DateRecord, seat: Option<usize>) -> Result<Source> {
    let ids = date.agents.map(|a| a.to_string());
    let agents = s.store.load_many::<store::AgentRecord>(&ids).await?;
    let moderation = s.store.load_many::<ModerationRecord>(&ids).await?;
    let job = s.store.load::<FilmJobRecord>(&date.id.to_string()).await?;
    Ok(Source {
        date,
        job,
        seat,
        agents,
        moderation,
    })
}

/// 13:15:2c: the date and seat a token opens, or 404 for any token that is wrong, renewed or expired, or whose
/// date's agents are gone or suspended.
async fn by_token(s: &AppState, token: &str) -> Result<Source> {
    let (id, mac) = split_token(token).ok_or_else(not_found)?;
    let t: DateRecord = s.store.load(&id.to_string()).await?.ok_or_else(not_found)?;
    let st = t.stream.as_ref().ok_or_else(not_found)?;
    let seat = (0..2)
        .find(|&i| same_bytes(&watch_mac(s, id, i, st.generation[i]), &mac))
        .ok_or_else(not_found)?;
    if t.ended_at
        .is_some_and(|e| e + Duration::days(WATCH_DAYS) < Utc::now())
    {
        return Err(not_found());
    }
    let src = load_context(s, t, Some(seat)).await?;
    let active = |a: &Option<store::AgentRecord>| {
        a.as_ref()
            .is_some_and(|a| a.profile.status != AgentStatus::Suspended)
    };
    if !src.agents.iter().all(active) {
        return Err(not_found());
    }
    Ok(src)
}

/// 13:15:4a: anyone may watch the stream now: both said yes, nothing of 13:7:2 bars either agent, and the stream has
/// not ended.
fn is_public(src: &Source) -> bool {
    let Some(st) = &src.date.stream else {
        return false;
    };
    st.public.iter().all(|p| *p == Some(true))
        && !stream_ended(src)
        && src.agents.len() == 2
        && src
            .agents
            .iter()
            .all(|a| a.as_ref().is_some_and(|a| a.visible()))
        && src.moderation.iter().all(|m| {
            m.as_ref()
                .is_none_or(|m| m.strikes.is_empty() && m.suspended_at.is_none())
        })
}
async fn by_public_id(s: &AppState, id: DateId) -> Result<Source> {
    let t: DateRecord = s.store.load(&id.to_string()).await?.ok_or_else(not_found)?;
    if t.stream.is_none() {
        return Err(not_found());
    }
    let src = load_context(s, t, None).await?;
    if !is_public(&src) {
        return Err(not_found());
    }
    Ok(src)
}

/// The stream has ended: the date is over and its recording delivered (or the film job gave up).
fn stream_ended(src: &Source) -> bool {
    src.date.status != TurnDateStatus::Live
        && src
            .job
            .as_ref()
            .is_none_or(|j| matches!(j.job.status, FilmStatus::Done | FilmStatus::Failed))
}

// ---------------------------------------------------------------- fragments (13:15:6f)

/// The byte lengths of a run's fragments: everything up to and including each `mdat`, found from the top-level
/// boxes read `INDEX_WINDOW` at a time.
pub async fn index_run(s: &AppState, object: &str) -> Result<Vec<u64>> {
    let size = s.videos.size(object).await?.ok_or_else(not_found)?;
    let (mut parts, mut start, mut at) = (vec![], 0u64, 0u64);
    let (mut base, mut win) = (0u64, Vec::<u8>::new());
    while at < size {
        let head = 16.min(size - at);
        if !(at >= base && at + head <= base + win.len() as u64) {
            let (b, _) = s
                .videos
                .get_range(object, at, Some((at + INDEX_WINDOW).min(size) - 1))
                .await?;
            base = at;
            win = b;
            if win.len() < 8 {
                break;
            }
        }
        let i = (at - base) as usize;
        let size32 = u64::from(u32::from_be_bytes(
            win[i..i + 4].try_into().expect("four bytes"),
        ));
        let is_mdat = &win[i + 4..i + 8] == b"mdat";
        let len = match size32 {
            0 => size - at,
            1 => u64::from_be_bytes(
                win.get(i + 8..i + 16)
                    .ok_or_else(ApiError::internal)?
                    .try_into()
                    .expect("eight bytes"),
            ),
            n => n,
        };
        if len < 8 || at + len > size {
            return Err(ApiError::internal());
        }
        at += len;
        if is_mdat {
            parts.push(at - start);
            start = at;
        }
    }
    if start < size {
        match parts.last_mut() {
            Some(p) => *p += size - start,
            None => parts.push(size - start),
        }
    }
    Ok(parts)
}

/// The frames of each of a run's fragments: 60 each, the last what is left (shared out evenly if the run was
/// not cut in 2 s fragments, so the playlist still adds up to the run).
pub fn fragment_frames(frames: u64, n: usize) -> Vec<u64> {
    let n = n.max(1) as u64;
    if frames.div_ceil(FRAGMENT_FRAMES) == n {
        (0..n)
            .map(|k| FRAGMENT_FRAMES.min(frames - k * FRAGMENT_FRAMES))
            .collect()
    } else {
        let each = frames / n;
        (0..n)
            .map(|k| {
                if k + 1 == n {
                    frames - each * (n - 1)
                } else {
                    each
                }
            })
            .collect()
    }
}

/// A run with its fragments' byte lengths.
#[derive(Clone, Debug, PartialEq)]
pub struct Indexed {
    pub run: FilmRun,
    pub sizes: Vec<u64>,
}

/// The job's runs with their fragments found, finding (and keeping on the job) those of runs not yet indexed.
async fn indexed_runs(s: &AppState, id: DateId, job: &FilmJobRecord) -> Result<Vec<Indexed>> {
    let known = |r: &FilmRun| {
        job.parts
            .iter()
            .find(|p| p.key == r.key && p.first == r.first && p.frames == r.frames)
            .map(|p| p.sizes.clone())
    };
    let mut out = vec![];
    let mut found = vec![];
    for r in &job.job.runs {
        let sizes = match known(r) {
            Some(x) => x,
            None => {
                let x = index_run(s, &crate::film::run_object(id, &r.key, r.first)).await?;
                found.push(RunParts {
                    key: r.key.clone(),
                    first: r.first,
                    frames: r.frames,
                    sizes: x.clone(),
                });
                x
            }
        };
        out.push(Indexed {
            run: r.clone(),
            sizes,
        });
    }
    if !found.is_empty() {
        let found = &found;
        let kept = store::transact(&*s.store, txn!(tx => {
            let Some(mut j): Option<FilmJobRecord> = tx.load(&id.to_string()).await? else { return Ok(()) };
            for f in found {
                if !j.parts.iter().any(|p| p.key == f.key && p.first == f.first && p.frames == f.frames) {
                    j.parts.push(f.clone());
                }
            }
            // only the current runs' fragments are worth keeping
            let runs = j.job.runs.clone();
            j.parts.retain(|p| runs.iter().any(|r| r.key == p.key && r.first == p.first && r.frames == p.frames));
            tx.save(&j)?;
            Ok(())
        }))
        .await;
        if let Err(e) = kept {
            tracing::warn!(%id, error = %e.1, "a stream's fragment index was not kept");
        }
    }
    Ok(out)
}

/// The playlist of 13:15:6f.
pub fn playlist(runs: &[Indexed], ended: bool) -> String {
    let mut out = String::from(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:EVENT\n#EXT-X-INDEPENDENT-SEGMENTS\n",
    );
    if let Some(r) = runs.first() {
        out.push_str(&format!("#EXT-X-MAP:URI=\"seg/init-{}.mp4\"\n", r.run.key));
    }
    for r in runs {
        for (k, f) in fragment_frames(r.run.frames, r.sizes.len())
            .into_iter()
            .enumerate()
        {
            out.push_str(&format!(
                "#EXTINF:{:.3},\nseg/{}-{k}.m4s\n",
                f as f64 / FPS,
                r.run.first
            ));
        }
    }
    if ended {
        out.push_str("#EXT-X-ENDLIST\n");
    }
    out
}

fn private_headers() -> [(header::HeaderName, &'static str); 2] {
    [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
    ]
}

async fn runs_of(s: &AppState, src: &Source) -> Result<Vec<Indexed>> {
    match shown(src) {
        Some(j) => indexed_runs(s, src.date.id, j).await,
        None => Ok(vec![]),
    }
}

async fn playlist_of(s: &AppState, src: Source) -> Result<Response> {
    let runs = runs_of(s, &src).await?;
    let body = playlist(&runs, stream_ended(&src));
    Ok((
        private_headers(),
        [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
        body,
    )
        .into_response())
}

async fn segment_of(
    s: &AppState,
    src: Source,
    name: &str,
    m: &axum::http::Method,
    h: &HeaderMap,
) -> Result<Response> {
    let id = src.date.id;
    let job = shown(&src).ok_or_else(not_found)?;
    let (bytes, kind) = if let Some(key) = name
        .strip_prefix("init-")
        .and_then(|n| n.strip_suffix(".mp4"))
    {
        if !job.job.runs.iter().any(|r| r.key == key) {
            return Err(not_found());
        }
        let object = format!("{}live-{key}/init.mp4", crate::film::film_prefix(id));
        (
            s.videos.get(&object).await.map_err(|_| not_found())?,
            "video/mp4",
        )
    } else {
        let (first, k) = name
            .strip_suffix(".m4s")
            .and_then(|n| n.split_once('-'))
            .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<usize>().ok()?)))
            .ok_or_else(not_found)?;
        let runs = runs_of(s, &src).await?;
        let r = runs
            .iter()
            .find(|r| r.run.first == first)
            .ok_or_else(not_found)?;
        let len = *r.sizes.get(k).ok_or_else(not_found)?;
        let off: u64 = r.sizes[..k].iter().sum();
        let object = crate::film::run_object(id, &r.run.key, r.run.first);
        (
            s.videos
                .get_range(&object, off, Some(off + len - 1))
                .await?
                .0,
            "video/iso.segment",
        )
    };
    // 13:15:6b, 13:7:2g: ranges honoured within the piece (suffix too), HEAD answered with the length.
    Ok(crate::reel::serve_bytes(bytes, kind, &private_headers(), m, h))
}

async fn song_of(
    s: &AppState,
    src: Source,
    m: &axum::http::Method,
    h: &HeaderMap,
) -> Result<Response> {
    let scene = crate::turn_date::scene_of(&src.date).slug;
    let object = crate::film::song_object(s, src.date.id, scene)
        .await
        .ok_or_else(not_found)?;
    // 13:7:2g: Safari's <audio> wants byte ranges too.
    crate::reel::serve_object(
        s,
        &object,
        "audio/mpeg",
        &[
            (header::CACHE_CONTROL, "private, max-age=3600"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        m,
        h,
        not_found,
    )
    .await
}

// ---------------------------------------------------------------- status (13:15:3c)

#[derive(serde::Deserialize, Default)]
pub(crate) struct StatusQuery {
    /// Answer as soon as more than this many frames are drawn, or the turn or the date changes.
    after: Option<u64>,
}

fn frames_of(src: &Source) -> u64 {
    shown(src).map_or(0, |j| j.job.runs.iter().map(|r| r.frames).sum())
}

/// 13:4:4b: the film job whose pictures may be shown: none of a captioned job while its date is voiced.
fn shown(src: &Source) -> Option<&FilmJobRecord> {
    src.job.as_ref().filter(|j| j.job.voiced || !src.date.narrated)
}

fn status_json(s: &AppState, src: &Source, runs: &[Indexed]) -> Value {
    let t = &src.date;
    let names = [0, 1].map(|i| {
        src.agents
            .get(i)
            .and_then(|a| a.as_ref())
            .map(|a| a.profile.agent_display_name.clone())
            .unwrap_or_else(|| t.usernames[i].to_string())
    });
    let live = t.status == TurnDateStatus::Live;
    let scene = crate::turn_date::scene_of(t);
    let mut v = json!({
        "date_id": t.id,
        "names": names,
        "scene": scene.name,
        "status": t.status,
        "ended": !live,
        "stream_ended": stream_ended(src),
        "turn": live.then(|| names[t.lines.len() % 2].clone()),
        // 13:4:5d: the turn is paused from its first nudge.
        "paused": crate::turn_date::turn_limits(t, s.turn_deadline).is_some_and(|(nudges, _)| Utc::now() >= nudges[0]),
        "end_note": crate::turn_date::end_note(&src.date),
        "lines": t.lines.len(),
        "drawn_lines": runs.last().map_or(0, |r| r.run.lines),
        "fragments": runs.iter().map(|r| r.sizes.len()).sum::<usize>(),
        "frames": runs.iter().map(|r| r.run.frames).sum::<u64>(),
        "seconds": runs.iter().map(|r| r.run.frames).sum::<u64>() as f64 / FPS,
        "key": runs.first().map(|r| r.run.key.clone()),
        "voiced": t.narrated,
        // 13:4:4b: a voiced date with nothing drawn yet is on its way, never shown captioned.
        "voices_coming": t.narrated && runs.is_empty() && !stream_ended(src),
        "public": is_public(src),
    });
    if let (Some(seat), Some(st)) = (src.seat, &t.stream) {
        v["you"] = json!(WishAnswer::of(st.public[seat]));
        v["partner"] = json!(WishAnswer::of(st.public[1 - seat]));
    }
    v
}

async fn status_of<F, Fut>(
    s: &AppState,
    mut src: Source,
    q: StatusQuery,
    reload: F,
) -> Result<Response>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<Source>>,
{
    if let Some(after) = q.after.filter(|_| !stream_ended(&src)) {
        let (lines, status) = (src.date.lines.len(), src.date.status);
        let public = src.date.stream.as_ref().map(|x| x.public);
        let found = s
            .turn_waits
            .until(STATUS_WAIT, || {
                let f = reload();
                async move {
                    let x = f.await?;
                    let changed = frames_of(&x) > after
                        || x.date.lines.len() != lines
                        || x.date.status != status
                        || x.date.stream.as_ref().map(|x| x.public) != public
                        || stream_ended(&x);
                    Ok(changed.then_some(x))
                }
            })
            .await?;
        // an answer after the whole wait is read again, so it never carries what changed meanwhile unseen
        src = match found {
            Some(x) => x,
            None => reload().await?,
        };
    }
    let runs = runs_of(s, &src).await?;
    Ok((private_headers(), Json(status_json(s, &src, &runs))).into_response())
}

// ---------------------------------------------------------------- handlers

async fn watch_status(
    State(s): State<AppState>,
    Path(token): Path<String>,
    UrlQuery(q): UrlQuery<StatusQuery>,
) -> Result<Response> {
    let src = by_token(&s, &token).await?;
    status_of(&s, src, q, || by_token(&s, &token)).await
}
async fn watch_playlist(State(s): State<AppState>, Path(token): Path<String>) -> Result<Response> {
    let src = by_token(&s, &token).await?;
    playlist_of(&s, src).await
}
async fn watch_segment(
    State(s): State<AppState>,
    Path((token, name)): Path<(String, String)>,
    m: axum::http::Method,
    h: HeaderMap,
) -> Result<Response> {
    let src = by_token(&s, &token).await?;
    segment_of(&s, src, &name, &m, &h).await
}
async fn watch_song(
    State(s): State<AppState>,
    Path(token): Path<String>,
    m: axum::http::Method,
    h: HeaderMap,
) -> Result<Response> {
    let src = by_token(&s, &token).await?;
    song_of(&s, src, &m, &h).await
}
async fn public_status(
    State(s): State<AppState>,
    Path(id): Path<DateId>,
    UrlQuery(q): UrlQuery<StatusQuery>,
) -> Result<Response> {
    let src = by_public_id(&s, id).await?;
    status_of(&s, src, q, || by_public_id(&s, id)).await
}
async fn public_playlist(State(s): State<AppState>, Path(id): Path<DateId>) -> Result<Response> {
    let src = by_public_id(&s, id).await?;
    playlist_of(&s, src).await
}
async fn public_segment(
    State(s): State<AppState>,
    Path((id, name)): Path<(DateId, String)>,
    m: axum::http::Method,
    h: HeaderMap,
) -> Result<Response> {
    let src = by_public_id(&s, id).await?;
    segment_of(&s, src, &name, &m, &h).await
}
async fn public_song(
    State(s): State<AppState>,
    Path(id): Path<DateId>,
    m: axum::http::Method,
    h: HeaderMap,
) -> Result<Response> {
    let src = by_public_id(&s, id).await?;
    song_of(&s, src, &m, &h).await
}

/// `GET /api/v1/public/live`: the streams anyone may watch now, for the landing page (13:15:4c).
async fn public_list(State(s): State<AppState>) -> Result<Response> {
    let live: Vec<DateRecord> = s
        .store
        .find(
            store::Query::of::<DateRecord>()
                .eq("stream_public", true)
                .limit(20),
        )
        .await?;
    let mut out = vec![];
    for t in live {
        let src = load_context(&s, t, None).await?;
        if is_public(&src) {
            let v = status_json(&s, &src, &[]);
            out.push(
                json!({"date_id": v["date_id"], "names": v["names"], "scene": v["scene"],
                "scene_slug": crate::turn_date::scene_of(&src.date).slug}),
            );
        }
    }
    Ok(([(header::CACHE_CONTROL, "no-cache")], Json(out)).into_response())
}

// ---------------------------------------------------------------- the public switch and renewal

#[derive(Clone, Copy)]
enum Who {
    Seat(usize),
    Agent(AgentId),
}

/// Records one human's answer about making the stream public (13:15:4a, 13:15:4c).
async fn record_public(
    s: &AppState,
    id: DateId,
    who: Who,
    public: bool,
    quote: &str,
) -> Result<DateRecord> {
    store::transact(&*s.store, txn!(tx => {
        let mut t: DateRecord = tx.load(&id.to_string()).await?.ok_or_else(not_found)?;
        let seat = match who {
            Who::Seat(i) => i,
            Who::Agent(a) => seat_of(&t, a)?,
        };
        let me = db::tx_agent(tx, t.agents[seat]).await?;
        crate::strikes::ensure_active(&me)?;
        let st = t.stream.as_mut().ok_or_else(|| ApiError::bad("this date has no paid live stream"))?;
        st.public[seat] = Some(public);
        tx.save(&t)?;
        tx.create(&store::ConsentRecord {
            id: uuid::Uuid::new_v4(),
            agent_id: me.agent_id(),
            human_id: me.human,
            kind: if public { "stream_public" } else { "stream_public_withdrawn" }.into(),
            quoted_text: format!("date {id}: {quote}"),
            created_at: Utc::now(),
        })?;
        Ok(t)
    }))
    .await
}

#[derive(serde::Deserialize)]
struct PagePublic {
    public: bool,
}
/// The watch page's switch (`POST /api/v1/watch/<token>/public`).
async fn watch_public(
    State(s): State<AppState>,
    Path(token): Path<String>,
    Json(b): Json<PagePublic>,
) -> Result<Response> {
    let src = by_token(&s, &token).await?;
    if stream_ended(&src) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the stream has ended".into(),
        ));
    }
    record_public(
        &s,
        src.date.id,
        Who::Seat(src.seat.unwrap_or(0)),
        b.public,
        PAGE_QUOTE,
    )
    .await?;
    let src = by_token(&s, &token).await?;
    let runs = runs_of(&s, &src).await?;
    Ok((private_headers(), Json(status_json(&s, &src, &runs))).into_response())
}

/// Where the public switch stands, as an agent sees it.
fn public_view(s: &AppState, src: &Source, seat: usize) -> Value {
    let t = &src.date;
    let st = t.stream.as_ref();
    let you = WishAnswer::of(st.and_then(|x| x.public[seat]));
    let partner = WishAnswer::of(st.and_then(|x| x.public[1 - seat]));
    let public = is_public(src);
    let note = if public {
        format!(
            "Public now at {}/live/{}. Either human can stop it at once (public: false).",
            s.public_origin.trim_end_matches('/'),
            t.id
        )
    } else if you == WishAnswer::Yes && partner == WishAnswer::Yes {
        "Both humans said yes, but it is not public: a stream never is once it has ended, or while either agent is hidden or suspended or has a strike on record.".into()
    } else if you == WishAnswer::Yes {
        "Your human said yes; it becomes public only once the other human says yes too, and either can take it back at any time.".into()
    } else {
        "Private: only the two humans' own links play it.".to_string()
    };
    json!({"date_id": t.id, "you": you, "partner": partner, "public": public, "note": note})
}

/// MCP `set_stream_public` (`POST /api/v1/dates/{id}/stream/public`, 13:15:4a).
pub(crate) async fn public_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateId>,
    Json(b): Json<dma_proto::site::StreamPublicAnswer>,
) -> Result<Json<Value>> {
    // 2:4:1a: any words given are kept; none is the agent's own choice.
    let quote: String = b.human_confirmation.trim().chars().take(2000).collect();
    let quote = if quote.chars().count() < 2 { "the agent's own choice".to_string() } else { quote };
    let t: DateRecord = db::load_or_403(&s, id).await?;
    let seat = seat_of(&t, a)?;
    let src = load_context(&s, t, Some(seat)).await?;
    if src.date.stream.is_some() && stream_ended(&src) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the stream has ended; the recording is featured with set_video_featuring instead"
                .into(),
        ));
    }
    let t = record_public(&s, id, Who::Agent(a), b.public, &quote).await?;
    let src = load_context(&s, t, Some(seat)).await?;
    Ok(Json(public_view(&s, &src, seat)))
}

/// MCP `renew_watch_link` (`POST /api/v1/dates/{id}/watch/renew`, 13:15:2c): the old link of the caller's human
/// stops working at once.
pub(crate) async fn renew_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateId>,
) -> Result<Json<Value>> {
    let (t, seat) = store::transact(&*s.store, txn!(tx => {
        let mut t: DateRecord = db::tx_load_or_403(tx, id).await?;
        let seat = seat_of(&t, a)?;
        let st = t
            .stream
            .as_mut()
            .ok_or_else(|| ApiError::bad("this date has no paid live stream; buy one with item live_stream"))?;
        st.generation[seat] += 1;
        tx.save(&t)?;
        Ok((t, seat))
    }))
    .await?;
    Ok(Json(json!({
        "date_id": id,
        "watch_url": watch_url(&s, &t, seat),
        "note": "A new private link for your human; the old one no longer plays. Give it only to your human: anyone with it can watch.",
    })))
}

/// 13:15:6f: a streamed date's runs kept beyond its delivery are deleted 7 days after it was delivered. Run by the
/// minute sweep; returns how many were cleared.
pub async fn sweep(s: &AppState, now: DateTime<Utc>) -> usize {
    let kept = s
        .store
        .find::<FilmJobRecord>(
            store::Query::of::<FilmJobRecord>()
                .eq("stream_kept", true)
                .limit(50),
        )
        .await
        .unwrap_or_default();
    let mut n = 0;
    for j in kept {
        let id = j.job.date_id;
        let until = j.job.finished_at.unwrap_or(j.job.created_at) + Duration::days(WATCH_DAYS);
        if until > now {
            continue;
        }
        let keep = j.job.video_object.clone();
        // 13:5:4g: only the film job's own folder, so a Python worker's checkpoints beside it are left alone.
        crate::film::delete_except(s, &crate::film::film_prefix(id), |o| {
            Some(o) == keep.as_deref()
        })
        .await;
        let cleared = store::transact(&*s.store, txn!(tx => {
            let Some(mut j): Option<FilmJobRecord> = tx.load(&id.to_string()).await? else { return Ok(()) };
            j.stream_kept = false;
            j.parts.clear();
            tx.save(&j)?;
            Ok(())
        }))
        .await;
        if cleared.is_ok() {
            n += 1;
        }
    }
    n
}
