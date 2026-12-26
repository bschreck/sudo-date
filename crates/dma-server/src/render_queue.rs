// Implements 14:2:1o
// Implements 13:5:4f, 2:1:3d, 13:4:2, 13:7:2g (`/videos/` answers byte ranges), 13:4:2a, 13:4:2b, 13:4:2d, 13:5:1b, 13:6:1, 12:1:2e,
// 13:14:10i, 13:14:10n — finished dates become render jobs, each the mirror of its main film job (13:14:5k; the Python
// worker's claim API is gone since milestone 9), and videos, old and new, are served by expiring private links.
// Implements 13:4:3c, 13:5:3b, 13:5:5b — a longer date's unpaid captioned video, or a free first voiced one, is its free
// first 5 minutes.
// Implements 13:4:4, 13:14:5o — `get_date_video` says when a voiced date's voicing failed and its voices were given back.
// Implements 13:7:2d, 13:7:2e — the reel's web-sized files, and asking to feature a done video.
// Implements 13:4:2e — videos are streamed out of the bucket.
// Implements 13:6:3g, 13:6:11a, 13:6:11b — while sign-up is open a free captioned video needs a verified side, and every
// free one is counted against the daily free-spend cap and paused past it.
use crate::store::{RenderJobRecord, StoreExt, TxExt};
use crate::*;
use tokio::sync::Mutex;
use subtle_compare::ct_eq;

pub const FREE_CAPTIONED_PER_WEEK: usize = 3;
pub const VIDEO_LINK_DAYS: i64 = 7;
/// A claim with no sign of life (the claim or a progress report) for this long is taken back (13:4:2b).
pub const LEASE_MINUTES: i64 = 15;
/// Tries that may end badly before the job fails for good (13:4:2b).
pub const MAX_FAILURES: u32 = 3;
/// The largest video a worker may upload straight to the bucket (13:4:2e).
pub const MAX_UPLOAD_VIDEO_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// The smallest file taken as a video.
pub const MIN_VIDEO_BYTES: u64 = 1024;
/// A slot without a ready character kit (13:3:1c) is drawn with Ada's rig (slot 0) or Bram's (slot 1).
pub const PLACEHOLDER_RIGS: [&str; 2] = ["ada", "bram"];

mod subtle_compare {
    pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

/// Captioned jobs of an agent in the last week that count toward the free allowance (13:5:1b).
pub(crate) async fn free_jobs_this_week(tx: &mut dyn store::Tx, a: AgentId, now: DateTime<Utc>) -> Result<usize> {
    Ok(tx
        .find::<RenderJobRecord>(
            store::Query::of::<RenderJobRecord>()
                .contains("agents", a.to_string())
                .gt("created_at", now - Duration::days(7))
                .desc("created_at"),
        )
        .await?
        .iter()
        .filter(|j| !j.voiced && j.status != RenderStatus::OverFreeLimit)
        .count())
}
/// 13:5:1b: what an agent past its free weekly limit is told.
pub const OVER_WEEKLY: &str = "Over the free allowance of 3 captioned dates a week; buy a voiced video to have it made.";
/// 13:6:3g: what a date with no verified human is told while sign-up is open.
pub const NEEDS_VERIFIED: &str = "Free date videos need one of the two humans to have a verified email or phone; verify, or buy voiced_date to have this one drawn now.";
/// Whether a date's captioned video is free (13:5:1b, 13:6:3g, 13:6:11b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FreeVideo {
    /// A comped or test human is on the date (13:5:4f): free, and not counted against the daily cap.
    Exempt,
    /// Free, counted against the daily cap when its film job is made (13:6:11a).
    Free,
    /// Not drawn unless voiced_date is bought; the reason.
    Refused(&'static str),
}
/// 13:5:1c, 13:5:4f, 13:6:3g, 13:6:11b: whether a date's captioned video is free: neither agent past its free weekly
/// limit (an agent whose human is comped is never counted against it), and, unless a human on it is comped, one of its
/// humans verified while sign-up is open and free spending not paused for the day.
pub(crate) async fn free_video(s: &AppState, tx: &mut dyn store::Tx, t: &store::DateRecord, now: DateTime<Utc>) -> Result<FreeVideo> {
    let (mut exempt, mut verified) = (false, false);
    for (a, h) in t.agents.iter().zip(t.humans) {
        if *a == crate::account::NO_AGENT {
            continue;
        }
        let comped = crate::comp::tx_is_comped(tx, &s.comp_emails, h).await?;
        if free_jobs_this_week(tx, *a, now).await? >= FREE_CAPTIONED_PER_WEEK && !comped {
            return Ok(FreeVideo::Refused(OVER_WEEKLY));
        }
        exempt |= comped;
        if s.open_signup && !verified {
            verified = crate::free_first::verified(s, h).await?;
        }
    }
    if exempt {
        return Ok(FreeVideo::Exempt);
    }
    if s.open_signup && !verified {
        return Ok(FreeVideo::Refused(NEEDS_VERIFIED));
    }
    if crate::free_spend::tx_paused(tx, s.free_spend_cap_cents, now).await? {
        return Ok(FreeVideo::Refused(crate::free_spend::PAUSED_VIDEO));
    }
    Ok(FreeVideo::Free)
}
/// Queues a finished date with at least two lines, once (13:4:2a), inside the caller's transaction.
pub(crate) async fn enqueue_if_finished(s: &AppState, tx: &mut dyn store::Tx, t: &store::DateRecord) -> Result<()> {
    if t.status == TurnDateStatus::Live || t.lines.len() < 2 {
        return Ok(());
    }
    let id = t.id;
    if tx.load::<RenderJobRecord>(&id.to_string()).await?.is_some() {
        return Ok(());
    }
    let now = Utc::now();
    let agents = t.agents;
    let voiced = t.narrated;
    // 13:14:5k: a date the film renderer draws as it goes keeps its film job's state; one without a film job yet is
    // handed one by the start rules (`film::on_line`), which run after this.
    let film = tx
        .load::<crate::store::FilmJobRecord>(&id.to_string())
        .await?
        .filter(|f| f.job.purpose == dma_proto::FilmPurpose::Main);
    let refused = if !voiced && film.is_none() {
        match free_video(s, tx, t, now).await? {
            FreeVideo::Refused(why) => Some(why),
            // 13:6:11a: counted here, since its film job is made by the start rules after this.
            FreeVideo::Free => {
                let a = crate::free_spend::tx_charge(tx, s.free_spend_cap_cents, crate::free_spend::Kind::Captioned, now).await?;
                crate::free_spend::spawn_send(s, a);
                None
            }
            FreeVideo::Exempt => None,
        }
    } else {
        None
    };
    let over = refused.is_some();
    let mut r = RenderJobRecord {
        humans: t.humans,
        job: RenderJob {
            date_id: id,
            status: if over {
                RenderStatus::OverFreeLimit
            } else {
                RenderStatus::Queued
            },
            voiced,
            agents,
            created_at: now,
            claimed_at: None,
            finished_at: None,
            attempts: 0,
            // 13:6:3g, 13:6:11b: why it is over the free allowance.
            error: refused.map(str::to_string),
            video_object: None,
            video_token: None,
            video_expires_at: None,
            failures: 0,
            video_secs: Some(video_secs(t, !free_cut(t, voiced))),
            progress: None,
            // 13:14:10n: every new job is the film renderer's; only old records have none.
            renderer: (!over).then(|| crate::film::FILM.into()),
        },
        featuring: [None, None],
        featured_at: None,
        reel_files: vec![],
    };
    if let Some(f) = &film {
        crate::film::mirror(&f.job, &mut r.job);
    }
    tx.create(&r)
}
/// 13:4:3c: whether this date's video is only its free first 5 minutes: a captioned date, or one voiced by a free
/// first voiced date (13:5:5b), asked for longer than 5 minutes, whose full length is not paid, that ran past 5:00.
pub fn free_cut(t: &store::DateRecord, voiced: bool) -> bool {
    (t.free_first_voiced || (!voiced && !t.narrated))
        && !t.long_video_paid
        && t.scheduled_secs > dma_proto::turn::FREE_VIDEO_SECS
        && dma_proto::turn::estimated_secs(&t.lines) > f64::from(dma_proto::turn::FREE_VIDEO_SECS)
}
/// 13:4:3c: how many lines end within the first 5:00 of estimated speaking time (at least two).
pub fn free_cut_lines(lines: &[TurnLine]) -> usize {
    let mut at = 0.0;
    let n = lines
        .iter()
        .take_while(|l| {
            at += dma_proto::turn::estimated_secs(std::slice::from_ref(*l));
            at <= f64::from(dma_proto::turn::FREE_VIDEO_SECS)
        })
        .count();
    n.max(2).min(lines.len())
}
/// The estimated length of the video in seconds: the whole date, or its free cut (13:4:2d, 13:4:3c).
pub fn video_secs(t: &store::DateRecord, full: bool) -> u32 {
    let lines = if full { &t.lines[..] } else { &t.lines[..free_cut_lines(&t.lines)] };
    dma_proto::turn::estimated_secs(lines).round() as u32
}
/// Where a render's checkpoints are kept (13:4:2c); an object name ending in `/` deletes everything under it.
pub fn checkpoint_prefix(id: DateId) -> String {
    format!("dates/{id}/render/")
}
/// 13:14:5g: the film renderer's minutes a minute of video, after the date.
pub const FILM_MIN_PER_VIDEO_MIN: f64 = 0.4;
/// The estimate of 13:14:5g (13:4:2d's, since milestone 9 the film renderer's for every job): minutes until the video
/// is ready; the second value, how much is done, is no longer known.
pub fn wait_estimate(j: &RenderJob) -> (Option<u32>, Option<u8>) {
    let video_min = f64::from(j.video_secs.unwrap_or(150)) / 60.0;
    let up = |m: f64| Some(m.ceil().max(1.0) as u32);
    match j.status {
        RenderStatus::Queued | RenderStatus::Rendering => (up(video_min * FILM_MIN_PER_VIDEO_MIN + 1.0), None),
        _ => (None, None),
    }
}
/// `?attempt=N` on worker callbacks: only the current claim may finish or fail a job.
#[derive(serde::Deserialize)]
pub struct Attempt {
    pub attempt: u32,
}
pub(crate) fn stale_claim() -> ApiError {
    ApiError(StatusCode::CONFLICT, "this claim is no longer current".into())
}
pub(crate) fn worker_auth(s: &AppState, h: &HeaderMap) -> Result<()> {
    let expected = s.worker_token.as_deref().ok_or_else(ApiError::forbidden)?;
    let got = bearer(h).ok_or_else(ApiError::unauthorized)?;
    if ct_eq(expected.as_bytes(), got.as_bytes()) {
        Ok(())
    } else {
        Err(ApiError::unauthorized())
    }
}
/// Where a finished video is delivered from.
pub fn video_object(id: DateId) -> String {
    format!("dates/{id}/date.mp4")
}
#[derive(serde::Deserialize)]
pub struct UploadSize {
    pub size: u64,
}
#[derive(serde::Deserialize)]
pub struct ProgressReport {
    pub stage: String,
    #[serde(default)]
    pub frames_done: u32,
    #[serde(default)]
    pub frames_total: u32,
    #[serde(default)]
    pub seconds_left: Option<u32>,
}
/// The note of 13:4:2d: what is happening and an honest wait, never a fixed promise.
pub fn video_note(j: &RenderJob) -> String {
    let (minutes, _) = wait_estimate(j);
    let mins = |m: Option<u32>| match m {
        Some(1) | None => "about a minute".to_string(),
        // 13:4:2d: a long date's wait reads in hours.
        Some(m) if m >= 60 => match (m / 60, m % 60) {
            (1, 0) => "about an hour".to_string(),
            (h, 0) => format!("about {h} hours"),
            (1, r) => format!("about 1 hour {r} minute{}", if r == 1 { "" } else { "s" }),
            (h, r) => format!("about {h} hours {r} minute{}", if r == 1 { "" } else { "s" }),
        },
        Some(m) => format!("about {m} minutes"),
    };
    let retry = if j.failures > 0 {
        format!(" An earlier try did not finish, so it is trying again (try {} of {MAX_FAILURES}).", j.failures + 1)
    } else {
        String::new()
    };
    match j.status {
        RenderStatus::Queued => format!("Queued; usually ready in {} from now, longer when other videos are ahead of it.{retry}", mins(minutes)),
        RenderStatus::Rendering => format!("Being drawn; usually ready in {}.{retry}", mins(minutes)),
        RenderStatus::Done => "Private link; share it only with your human. Call again after it expires for a fresh one.".into(),
        RenderStatus::Failed => format!("This video could not be made after {MAX_FAILURES} tries; we have been told and will look into it."),
        RenderStatus::OverFreeLimit => j.error.clone().unwrap_or_else(|| OVER_WEEKLY.into()),
    }
}
/// 13:4:4, 13:14:5o: what both agents are told when a voiced date's voicing failed for good.
pub const VOICE_FAILED_NOTE: &str = "Voicing this date failed, so its video is captioned instead of voiced. The voices were given back: a paid voiced date is refunded in full (to your human's credit when it was paid from it) and a free first voiced date is your human's to use again. Tell your human.";
/// MCP `get_date_video`: status, and a private link valid 7 days that either participant may renew.
pub(crate) async fn get_video(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateId>,
) -> Result<Json<DateVideoView>> {
    let origin = s.public_origin.trim_end_matches('/').to_string();
    let ((live, film_live, voice_failed, voiced_date), job, cut, record) = store::transact(&*s.store, txn!(tx => {
        let t: store::DateRecord = tx
            .load(&id.to_string())
            .await?
            .filter(|t: &store::DateRecord| t.agents.contains(&a))
            .ok_or_else(ApiError::forbidden)?;
        let live = t.status == TurnDateStatus::Live;
        let vf = t.voice_failed.is_some();
        let Some(mut j): Option<RenderJobRecord> = tx.load(&id.to_string()).await? else {
            let film = live && tx.load::<crate::store::FilmJobRecord>(&id.to_string()).await?.is_some();
            return Ok(((live, film, vf, t.narrated), None, None, None));
        };
        // 13:4:3c: a longer date's free video stops at 5:00; the note says what the full length costs.
        let cut = free_cut(&t, j.voiced).then(|| crate::purchases::billable_minutes(&t));
        let now = Utc::now();
        if j.status == RenderStatus::Done
            && j.video_expires_at.is_none_or(|e| e <= now)
        {
            j.video_token = Some(security::random_token("v_"));
            j.video_expires_at = Some(now + Duration::days(VIDEO_LINK_DAYS));
            tx.save(&j)?;
        }
        Ok(((live, false, vf, t.narrated), Some(j.job.clone()), cut, Some(j)))
    }))
    .await?;
    let Some(j) = job else {
        let mut note: String = if live {
            if film_live && voiced_date && !voice_failed {
                // 13:4:4b: nothing captioned is shown of a voiced date.
                "The date is still going; its video, with voices, is on its way and will be ready about a minute after it ends.".into()
            } else if film_live {
                // 13:14:5k
                "The date is still going; its video is being drawn as it goes and will be ready about a minute after it ends.".into()
            } else {
                "The date is still going; the video is made when it ends.".into()
            }
        } else {
            "This date was too short to make a video.".into()
        };
        if voice_failed {
            note.push(' ');
            note.push_str(VOICE_FAILED_NOTE);
        }
        return Ok(Json(DateVideoView {
            date_id: id,
            status: RenderStatus::Queued,
            voiced: false,
            video_url: None,
            expires_at: None,
            note,
            progress_percent: None,
            minutes_left: None,
            cut_at_secs: None,
            featuring: None,
            web_url: None,
            poster_url: None,
            captions_url: None,
        }));
    };
    let mut note = video_note(&j);
    // 13:4:4b
    if voiced_date && !voice_failed && j.status != RenderStatus::Done && j.status != RenderStatus::Failed {
        note = format!("The video, with voices, is on its way. {note}");
    }
    if voice_failed {
        note.push(' ');
        note.push_str(VOICE_FAILED_NOTE);
    }
    // 13:7:10e: which web files this video has, for the links below.
    let reel_files: Vec<String> = record.as_ref().map(|r| r.reel_files.clone()).unwrap_or_default();
    // 13:7:2e: a done video carries where it stands on featuring, and asks until the human has answered.
    let featuring = match record.filter(|r| r.status == RenderStatus::Done) {
        Some(r) => Some(crate::reel::featuring_view(&s, &r, a).await?),
        None => None,
    };
    if featuring.as_ref().is_some_and(|f| f.you == FeaturingAnswer::NotAsked) {
        note.push(' ');
        note.push_str(crate::reel::ASK_HUMAN);
    }
    if j.status == RenderStatus::Done && !live {
        note.push(' ');
        note.push_str(&crate::reveal::follow_up(&origin, id));
    }
    if let Some(extra) = cut.filter(|_| j.voiced) {
        // 13:5:5b: a free first voiced date stops at 5:00 until its minutes past 5:00 are paid.
        note.push_str(&format!(
            " This voiced video is one of your human's free first voiced dates, which covers its first 5:00; for the full length, buy item long_video with this date_id ({}, {extra} started minutes past 5:00 at {} each), with your human's say-so.",
            s.prices.words(s.prices.voiced_extra_cents(extra)),
            s.prices.words(s.prices.voiced_extra_minute_cents),
        ));
    } else if let Some(extra) = cut.filter(|_| j.status != RenderStatus::OverFreeLimit) {
        note.push_str(&format!(
            " This video is the free first 5:00 of a longer date; for the full length, buy item long_video with this date_id ({}, {extra} started minutes past 5:00), or a voiced video ({}), with your human's say-so.",
            s.prices.words(s.prices.long_video_cents(extra)),
            s.prices.words(s.prices.voiced_date_total(extra)),
        ));
    }
    let (minutes_left, progress_percent) = wait_estimate(&j);
    // 13:7:10e: the web copy, on the same token; `web.mp4` falls back to the original, so it is always there.
    let token = j.video_token.clone().filter(|_| j.status == RenderStatus::Done);
    let web = |name: &str, always: bool| {
        let has = always || reel_files.iter().any(|f| f.ends_with(&format!("/{name}")));
        token.as_ref().filter(|_| has).map(|t| format!("{origin}/videos/{t}/{name}"))
    };
    let (web_url, poster_url, captions_url) = (web("web.mp4", true), web("poster.jpg", false), web("captions.vtt", false));
    Ok(Json(DateVideoView {
        web_url,
        poster_url,
        captions_url,
        progress_percent,
        minutes_left,
        date_id: id,
        status: j.status,
        voiced: j.voiced,
        video_url: (j.status == RenderStatus::Done)
            .then(|| j.video_token.as_ref().map(|t| format!("{origin}/videos/{t}.mp4")))
            .flatten(),
        expires_at: j.video_expires_at.filter(|_| j.status == RenderStatus::Done),
        cut_at_secs: cut.map(|_| dma_proto::turn::FREE_VIDEO_SECS),
        note,
        featuring,
    }))
}
/// The done job a live `v_` link token belongs to (13:4:2b).
async fn job_of_token(s: &AppState, token: &str) -> Result<RenderJobRecord> {
    if !token.starts_with("v_") || token.len() > 200 {
        return Err(ApiError::forbidden());
    }
    let now = Utc::now();
    s.store
        .find::<RenderJobRecord>(store::Query::of::<RenderJobRecord>().eq("video_token", token))
        .await?
        .into_iter()
        .find(|j| {
            j.video_token.as_deref().is_some_and(|t| ct_eq(t.as_bytes(), token.as_bytes()))
                && j.video_expires_at.is_some_and(|e| e > now)
        })
        .ok_or_else(ApiError::forbidden)
}

/// `GET /videos/{token}/{web.mp4|poster.jpg|captions.vtt}` (13:7:10e): the web copy of a video on the same link as
/// its download, for the account page's player; `web.mp4` is the original when no web copy was made.
pub(crate) async fn serve_web_file(
    State(s): State<AppState>,
    Path((token, name)): Path<(String, String)>,
    method: axum::http::Method,
    h: axum::http::HeaderMap,
) -> Result<Response> {
    if !crate::reel::REEL_FILES.contains(&name.as_str()) {
        return Err(ApiError::forbidden());
    }
    let j = job_of_token(&s, &token).await?;
    let object = match j.reel_files.iter().find(|f| f.ends_with(&format!("/{name}"))) {
        Some(o) => o.clone(),
        None if name == "web.mp4" => j.job.video_object.clone().ok_or_else(ApiError::forbidden)?,
        None => return Err(ApiError::forbidden()),
    };
    crate::reel::serve_object(
        &s,
        &object,
        crate::reel::content_type(&name),
        &[(axum::http::header::CACHE_CONTROL, "private, max-age=3600")],
        &method,
        &h,
        ApiError::forbidden,
    )
    .await
}

pub(crate) async fn serve_video(
    State(s): State<AppState>,
    Path(file): Path<String>,
    method: axum::http::Method,
    h: axum::http::HeaderMap,
) -> Result<Response> {
    let token = file.strip_suffix(".mp4").ok_or_else(ApiError::forbidden)?;
    let object = job_of_token(&s, token).await?.job.video_object.ok_or_else(ApiError::forbidden)?;
    // 13:4:2e, 13:7:2g: byte ranges answered 206 (iOS will not play an MP4 without them), whole files streamed with
    // their length, since Cloud Run refuses a buffered response over 32 MiB.
    crate::reel::serve_object(
        &s,
        &object,
        "video/mp4",
        &[(axum::http::header::CACHE_CONTROL, "private, max-age=3600")],
        &method,
        &h,
        ApiError::forbidden,
    )
    .await
}

/// Where finished videos live: a local folder now; object storage arrives with the deploy (13:6:1b).
#[async_trait::async_trait]
pub trait VideoStore: Send + Sync {
    async fn put(&self, object: &str, bytes: &[u8]) -> Result<()>;
    async fn get(&self, object: &str) -> Result<Vec<u8>>;
    async fn delete(&self, object: &str) -> Result<()>;
    /// Bytes `start..=end` (to the end when `end` is none) and the object's whole size (13:7:2g).
    async fn get_range(&self, object: &str, start: u64, end: Option<u64>) -> Result<(Vec<u8>, u64)> {
        let all = self.get(object).await?;
        let total = all.len() as u64;
        if start >= total {
            return Ok((vec![], total));
        }
        let end = end.map_or(total - 1, |e| e.min(total - 1));
        Ok((all[start as usize..=end as usize].to_vec(), total))
    }
    /// A URL a worker may upload exactly `size` bytes of `object` to without other credentials (13:4:2e); `None`
    /// when this store takes uploads only through the server.
    async fn start_upload(&self, _object: &str, _content_type: &str, _size: u64) -> Result<Option<String>> {
        Ok(None)
    }
    /// The object's size, `None` when there is no such object.
    async fn size(&self, object: &str) -> Result<Option<u64>> {
        match self.get(object).await {
            Ok(b) => Ok(Some(b.len() as u64)),
            Err(e) if e.0 == StatusCode::FORBIDDEN => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// At most the first `n` bytes of the object.
    async fn read_prefix(&self, object: &str, n: usize) -> Result<Vec<u8>> {
        let mut b = self.get(object).await?;
        b.truncate(n);
        Ok(b)
    }
    /// Copies `from` to `to`, replacing `to`.
    async fn copy(&self, from: &str, to: &str) -> Result<()> {
        let b = self.get(from).await?;
        self.put(to, &b).await
    }
    /// Every object name under `prefix` (13:14:8h).
    async fn list(&self, prefix: &str) -> Result<Vec<String>>;
    /// The object and a version to write over with [`VideoStore::put_if`], or none when there is no such object
    /// (13:14:10u: the spend ledger). A store with no versions answers "1" and writes unconditionally.
    async fn get_versioned(&self, object: &str) -> Result<Option<(Vec<u8>, String)>> {
        match self.get(object).await {
            Ok(b) => Ok(Some((b, "1".into()))),
            Err(e) if e.0 == StatusCode::FORBIDDEN => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// Writes the object only over `version` ("0": only when there is none); false when it changed meanwhile.
    async fn put_if(&self, object: &str, bytes: &[u8], _version: &str) -> Result<bool> {
        self.put(object, bytes).await.map(|()| true)
    }
    /// The object as a response body; a store that can streams it rather than holding it whole (13:4:2e).
    async fn stream(&self, object: &str) -> Result<axum::body::Body> {
        Ok(axum::body::Body::from(self.get(object).await?))
    }
}
#[derive(Default)]
pub struct MemoryVideoStore(Mutex<HashMap<String, Vec<u8>>>);
#[async_trait::async_trait]
impl VideoStore for MemoryVideoStore {
    async fn put(&self, object: &str, bytes: &[u8]) -> Result<()> {
        self.0.lock().await.insert(object.into(), bytes.to_vec());
        Ok(())
    }
    async fn get(&self, object: &str) -> Result<Vec<u8>> {
        self.0.lock().await.get(object).cloned().ok_or_else(ApiError::forbidden)
    }
    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let mut v: Vec<String> = self.0.lock().await.keys().filter(|k| k.starts_with(prefix)).cloned().collect();
        v.sort();
        Ok(v)
    }
    /// A name ending in `/` deletes everything under it (13:4:2c).
    async fn delete(&self, object: &str) -> Result<()> {
        let mut m = self.0.lock().await;
        if object.ends_with('/') {
            m.retain(|k, _| !k.starts_with(object));
        } else {
            m.remove(object);
        }
        Ok(())
    }
}
pub struct FsVideoStore(pub std::path::PathBuf);
#[async_trait::async_trait]
impl VideoStore for FsVideoStore {
    async fn put(&self, object: &str, bytes: &[u8]) -> Result<()> {
        let p = self.0.join(object);
        if let Some(dir) = p.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(|_| ApiError::internal())?;
        }
        tokio::fs::write(&p, bytes).await.map_err(|_| ApiError::internal())
    }
    async fn get(&self, object: &str) -> Result<Vec<u8>> {
        tokio::fs::read(self.0.join(object)).await.map_err(|_| ApiError::forbidden())
    }
    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        // The folder the prefix is in, walked; names relative to the root, `/`-separated.
        let dir = match prefix.rfind('/') {
            Some(i) => &prefix[..=i],
            None => "",
        };
        let mut out = vec![];
        let mut todo = vec![self.0.join(dir)];
        while let Some(d) = todo.pop() {
            let Ok(mut rd) = tokio::fs::read_dir(&d).await else { continue };
            while let Ok(Some(e)) = rd.next_entry().await {
                let p = e.path();
                if p.is_dir() {
                    todo.push(p);
                } else if let Ok(rel) = p.strip_prefix(&self.0) {
                    let name = rel.to_string_lossy().replace('\\', "/");
                    if name.starts_with(prefix) {
                        out.push(name);
                    }
                }
            }
        }
        out.sort();
        Ok(out)
    }
    async fn delete(&self, object: &str) -> Result<()> {
        if object.ends_with('/') {
            // 13:4:2c: a folder of checkpoints
            return match tokio::fs::remove_dir_all(self.0.join(object)).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(ApiError::internal()),
                _ => Ok(()),
            };
        }
        match tokio::fs::remove_file(self.0.join(object)).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(ApiError::internal()),
            _ => Ok(()),
        }
    }
}
