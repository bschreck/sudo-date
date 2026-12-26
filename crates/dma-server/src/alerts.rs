// Implements 13:6:7d, 13:10:1, 13:10:1a, 13:10:1b, 13:10:1c, 13:10:1d, 13:10:1e, 13:10:1f, 13:10:1g, 13:11:4b, 13:11:5a — operator alerts:
// one plain email per kind a day, claimed in the store so several servers never each send.
use crate::store::{self, StoreExt, TxExt, records::{AlertRecord, ErasureRecord, PendingDeletion, SweepMeta, WaitlistRecord}};
use crate::*;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

/// At most one email per kind in this window.
pub const THROTTLE_HOURS: i64 = 24;
/// Consecutive failed sweeps on one server before `sweep_failing`.
pub const SWEEP_FAILURES: u32 = 3;
/// Consecutive failed moderation checks on one server before `typesafe_failing` (13:11:5a).
pub const MODERATION_FAILURES: u32 = 5;
/// How often the sweep reads the voice plan, per server.
pub const PLAN_CHECK_MINUTES: i64 = 30;
/// How often the sweep looks for new waitlist sign-ups, per server.
pub const WAITLIST_CHECK_MINUTES: i64 = 60;

pub const VOICE_SLOTS_90: &str = "elevenlabs_voice_slots_90";
pub const VOICE_SLOTS_FULL: &str = "elevenlabs_voice_slots_full";
pub const CREDITS_80: &str = "elevenlabs_credits_80";
pub const CREDITS_95: &str = "elevenlabs_credits_95";
pub const CREDITS_EXHAUSTED: &str = "elevenlabs_credits_exhausted";
pub const ELEVENLABS_AUTH: &str = "elevenlabs_auth";
pub const ELEVENLABS_QUOTA: &str = "elevenlabs_quota";
pub const GENERATION_CAP_80: &str = "generation_cap_80";
pub const GENERATION_CAP_REACHED: &str = "generation_cap_reached";
pub const RENDER_FAILED: &str = "render_failed";
pub const KIT_FAILED: &str = "kit_failed";
pub const SWEEP_FAILING: &str = "sweep_failing";
/// No sweep has run for `SWEEP_STALLED_MINUTES` (13:6:7d): the `dma-sweep` schedule paused or failing.
pub const SWEEP_STALLED: &str = "sweep_stalled";
/// How long without a sweep before `sweep_stalled`.
pub const SWEEP_STALLED_MINUTES: i64 = 30;
/// How often one server records that it swept.
pub const SWEEP_BEAT_MINUTES: i64 = 5;
pub const STRIPE_SIGNATURE: &str = "stripe_webhook_signature";
pub const STRIPE_PROCESSING: &str = "stripe_webhook_processing";
pub const ERASURE_STUCK: &str = "erasure_stuck";
pub const EMAIL_SEND_FAILED: &str = "email_send_failed";
pub const WAITLIST_DIGEST: &str = "waitlist_digest";
pub const ALERT_TEST: &str = "alert_test";
pub const TYPESAFE_FAILING: &str = "typesafe_failing";
pub const AGENT_SUSPENDED: &str = "agent_suspended";
/// The film job could not be started (13:10:1e, 13:14:7i).
pub const FILM_DISPATCH_FAILED: &str = "film_dispatch_failed";
/// A voiced date's voicing failed for good; it is drawn captioned and its voices given back (13:14:5o).
pub const VOICE_FAILED: &str = "voice_failed";
/// An agent's uploads were locked after three severe image refusals (13:3:5c); sent every time.
pub const UPLOAD_LOCK: &str = "upload_lock";
/// The worker-VM sweeper deleted a VM still running past its deadline (13:6:10b); sent every time.
pub const WORKER_VM_STUCK: &str = "worker_vm_stuck";
/// The look-alike check of an uploaded character could not answer; it was made ready unchecked (13:3:1l).
pub const LOOKALIKE_CHECK_FAILED: &str = "lookalike_check_failed";

/// Every kind the server sends (13:10:1c-f), for the Bible and the tests.
pub const KINDS: &[&str] = &[
    VOICE_SLOTS_90, VOICE_SLOTS_FULL, CREDITS_80, CREDITS_95, CREDITS_EXHAUSTED, ELEVENLABS_AUTH, ELEVENLABS_QUOTA,
    GENERATION_CAP_80, GENERATION_CAP_REACHED, RENDER_FAILED, KIT_FAILED, SWEEP_FAILING, SWEEP_STALLED, STRIPE_SIGNATURE,
    STRIPE_PROCESSING, ERASURE_STUCK, EMAIL_SEND_FAILED, WAITLIST_DIGEST, TYPESAFE_FAILING, AGENT_SUSPENDED,
    FILM_DISPATCH_FAILED, VOICE_FAILED, UPLOAD_LOCK, WORKER_VM_STUCK, LOOKALIKE_CHECK_FAILED,
];

/// Per-server state of the periodic checks (13:10:1c, 13:10:1e, 13:10:1f).
#[derive(Default)]
pub struct Local {
    sweep_failures: AtomicU32,
    moderation_failures: AtomicU32,
    plan_checked_at: AtomicI64,
    waitlist_checked_at: AtomicI64,
    sweep_beat_at: AtomicI64,
}

/// Replaces anything that looks like an email address or a key (13:10:1b).
pub fn scrub(detail: &str) -> String {
    const KEYISH: &[&str] = &["sk_", "sk-", "whsec_", "re_", "rk_", "xi-", "dma_", "Bearer"];
    detail
        .split(' ')
        .map(|w| {
            if w.contains('@') {
                "[email]".to_string()
            } else if KEYISH.iter().any(|k| w.trim_start_matches(['"', '\'', '(']).starts_with(k)) && w.len() > 8 {
                "[secret]".to_string()
            } else {
                w.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(1500)
        .collect()
}

/// The highest threshold `used` of `limit` has reached, as `(percent, kind)` pairs in rising order.
pub fn level(used: u64, limit: u64, thresholds: &[(u64, &'static str)]) -> Option<&'static str> {
    if limit == 0 {
        return None;
    }
    thresholds.iter().rev().find(|(pct, _)| used * 100 >= limit * pct).map(|(_, k)| *k)
}
pub fn slot_level(used: u64, limit: u64) -> Option<&'static str> {
    level(used, limit, &[(90, VOICE_SLOTS_90), (100, VOICE_SLOTS_FULL)])
}
pub fn credit_level(used: u64, limit: u64) -> Option<&'static str> {
    level(used, limit, &[(80, CREDITS_80), (95, CREDITS_95), (100, CREDITS_EXHAUSTED)])
}

/// Claims the day's email for `kind`: true when this caller should send it, with the alerts suppressed since.
async fn claim(s: &AppState, kind: &str) -> Result<Option<u32>> {
    let kind = kind.to_string();
    let kind = &kind;
    store::transact(&*s.store, txn!(tx => {
        let now = Utc::now();
        let mut r: AlertRecord = tx.load(kind).await?.unwrap_or_else(|| AlertRecord::new(kind));
        if r.last_sent_at.is_some_and(|t| t + Duration::hours(THROTTLE_HOURS) > now) {
            r.suppressed += 1;
            tx.save(&r)?;
            return Ok(None);
        }
        let suppressed = r.suppressed;
        r.last_sent_at = Some(now);
        r.suppressed = 0;
        tx.save(&r)?;
        Ok(Some(suppressed))
    }))
    .await
}

/// Sends `kind` to the operator, at most once a day (13:10:1b). Never fails the caller.
pub async fn notify(s: &AppState, kind: &str, detail: &str) {
    let detail = scrub(detail);
    tracing::warn!(kind, detail = %detail, "operator alert");
    let (Some(to), Some(mailer)) = (s.alert_email.clone(), s.mailer.clone()) else {
        return;
    };
    let suppressed = match claim(s, kind).await {
        Ok(Some(n)) => n,
        Ok(None) => return,
        Err(e) => {
            tracing::error!(kind, error = %e.1, "could not claim an operator alert; not sending");
            return;
        }
    };
    let (subject, text, html) = email(kind, &detail, suppressed);
    if let Err(e) = mailer.send(&to, &subject, &text, &html).await {
        tracing::error!(kind, error = %e.1, "operator alert email not sent");
    }
}

/// Sends `kind` every time, without the daily throttle: for alerts each of which needs a person, such as an agent's
/// suspension (13:11:4b). Never fails the caller.
pub async fn notify_each(s: &AppState, kind: &str, detail: &str) {
    let detail = scrub(detail);
    tracing::warn!(kind, detail = %detail, "operator alert");
    let (Some(to), Some(mailer)) = (s.alert_email.clone(), s.mailer.clone()) else {
        return;
    };
    let _ = send_each(&*mailer, &to, kind, &detail).await;
}

/// The unthrottled alert email itself, for callers with no store (13:6:10b's sweeper); logs a failure and answers it.
pub async fn send_each(mailer: &dyn crate::intros::Mailer, to: &str, kind: &str, detail: &str) -> Result<()> {
    let detail = scrub(detail);
    let now = Utc::now().format("%Y-%m-%d %H:%M UTC");
    let text = format!("{detail}\n\nKind: {kind}\nTime: {now}\n");
    let esc = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let html = format!("<pre style=\"font-family:monospace;white-space:pre-wrap\">{esc}</pre>");
    let r = mailer.send(to, &format!("sudo.date alert: {kind}"), &text, &html).await;
    if let Err(e) = &r {
        tracing::error!(kind, error = %e.1, "operator alert email not sent");
    }
    r
}

/// One date-line moderation check's outcome on this server (13:11:5a): alerts after five failures in a row.
pub async fn on_moderation(s: &AppState, ok: bool) {
    if ok {
        s.alerts.moderation_failures.store(0, Ordering::Relaxed);
        return;
    }
    let n = s.alerts.moderation_failures.fetch_add(1, Ordering::Relaxed) + 1;
    if n >= MODERATION_FAILURES {
        notify(s, TYPESAFE_FAILING, &format!("TypeSafe date-line moderation has failed {n} times in a row on one server; date lines are refused until it answers (fail closed). See the server logs.")).await;
    }
}

/// The alert email: plain text with an equally plain HTML twin.
pub fn email(kind: &str, detail: &str, suppressed: u32) -> (String, String, String) {
    let now = Utc::now().format("%Y-%m-%d %H:%M UTC");
    let mut text = format!("{detail}\n\nKind: {kind}\nTime: {now}\n");
    if suppressed > 0 {
        text += &format!("{suppressed} more {kind} alert(s) were held back since the last email.\n");
    }
    text += &format!("No more {kind} alerts will be emailed for {THROTTLE_HOURS} hours.\n");
    let esc = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    (format!("sudo.date alert: {kind}"), text, format!("<pre style=\"font-family:monospace;white-space:pre-wrap\">{esc}</pre>"))
}

/// Alerts for a voice-provider error (13:10:1c), by the messages of `voices::provider_error`.
pub async fn on_voice_error(s: &AppState, e: &ApiError) {
    if e.1 == crate::voices::NO_LIBRARY && s.voice_library.is_some() {
        notify(s, ELEVENLABS_AUTH, "The ElevenLabs voice key was refused (401 or 403). Voice search, premium voices and cloning are unavailable until the key is fixed.").await;
    } else if e.1 == crate::voices::QUOTA {
        notify(s, ELEVENLABS_QUOTA, "ElevenLabs answered quota_exceeded: the plan's credits are used up.").await;
    } else if e.1 == crate::voices::SLOTS_FULL {
        notify(s, VOICE_SLOTS_FULL, "ElevenLabs refused a voice clone because the plan's custom voice slots are full.").await;
    }
}

/// Reads the voice plan and alerts on slots and credits (13:10:1c). `force` skips the per-server spacing.
pub async fn check_voice_plan(s: &AppState, force: bool) {
    let Some(lib) = s.voice_library.clone() else { return };
    let now = Utc::now().timestamp();
    let last = s.alerts.plan_checked_at.load(Ordering::Relaxed);
    if !force && now - last < PLAN_CHECK_MINUTES * 60 {
        return;
    }
    s.alerts.plan_checked_at.store(now, Ordering::Relaxed);
    match lib.slots().await {
        Ok(p) => {
            if let Some(kind) = slot_level(p.used as u64, p.limit as u64) {
                notify(s, kind, &format!("ElevenLabs custom voice slots: {} of {} used.", p.used, p.limit)).await;
            }
            if let Some(kind) = credit_level(p.characters_used, p.character_limit) {
                notify(s, kind, &format!(
                    "ElevenLabs characters: {} of {} used this period ({}%).",
                    p.characters_used, p.character_limit, p.characters_used * 100 / p.character_limit.max(1)
                )).await;
            }
        }
        Err(e) => on_voice_error(s, &e).await,
    }
}

/// A render or kit job's failure (13:10:1e); `last` is true when no retry is left.
pub async fn on_job_failed(s: &AppState, kind: &'static str, job: &str, attempts: u32, last: bool, error: &str) {
    let lower = error.to_ascii_lowercase();
    if lower.contains("quota_exceeded") || (lower.contains("elevenlabs") && (lower.contains("401") || lower.contains("invalid_api_key"))) {
        notify(s, ELEVENLABS_QUOTA, &format!("A worker job ({job}) failed with a speech provider quota or key error: {error}")).await;
    }
    if last {
        notify(s, kind, &format!("Job {job} failed after {attempts} attempt(s): {error}")).await;
    }
}

/// One sweep's outcome on this server (13:10:1e): alerts after three failures in a row.
pub async fn on_sweep(s: &AppState, failed: bool) {
    if !failed {
        s.alerts.sweep_failures.store(0, Ordering::Relaxed);
        return;
    }
    let n = s.alerts.sweep_failures.fetch_add(1, Ordering::Relaxed) + 1;
    if n >= SWEEP_FAILURES {
        notify(s, SWEEP_FAILING, &format!("The background sweep has failed {n} times in a row on one server; see the server logs.")).await;
    }
}

/// Erasures that have waited too long (13:10:1e).
pub async fn check_erasures(s: &AppState) {
    let day_ago = Utc::now() - Duration::hours(24);
    let old: Vec<PendingDeletion> = s
        .store
        .find(store::Query::of::<PendingDeletion>().asc("queued_at").limit(1))
        .await
        .unwrap_or_default();
    if let Some(p) = old.first().filter(|p| p.queued_at < day_ago) {
        let kind = p.object.split('/').next().unwrap_or("object");
        notify(s, ERASURE_STUCK, &format!(
            "A stored {kind} of a deleted account has waited since {} to be deleted. The sweep retries it every minute; check the logs for why it fails.",
            p.queued_at.format("%Y-%m-%d %H:%M UTC")
        )).await;
    }
    let markers: Vec<ErasureRecord> = s.store.find(store::Query::of::<ErasureRecord>().limit(20)).await.unwrap_or_default();
    let stuck = markers.iter().filter(|m| m.started_at < day_ago).count();
    if stuck > 0 {
        notify(s, ERASURE_STUCK, &format!("{stuck} account erasure(s) started over 24 hours ago are unfinished.")).await;
    }
}

/// The day's waitlist digest (13:10:1f): only when someone new joined, and only counts.
pub async fn check_waitlist(s: &AppState) {
    if s.alert_email.is_none() {
        return;
    }
    let now = Utc::now();
    let last = s.alerts.waitlist_checked_at.load(Ordering::Relaxed);
    if now.timestamp() - last < WAITLIST_CHECK_MINUTES * 60 {
        return;
    }
    s.alerts.waitlist_checked_at.store(now.timestamp(), Ordering::Relaxed);
    let since = match s.store.load::<AlertRecord>(WAITLIST_DIGEST).await {
        Ok(r) => r.and_then(|r| r.last_sent_at),
        Err(_) => return,
    };
    if since.is_some_and(|t| t + Duration::hours(THROTTLE_HOURS) > now) {
        return;
    }
    let since = since.unwrap_or(now - Duration::hours(24));
    let Ok(new) = s.store.count(&store::Query::of::<WaitlistRecord>().gt("created_at", since)).await else { return };
    if new == 0 {
        return;
    }
    let total = s.store.count(&store::Query::of::<WaitlistRecord>()).await.unwrap_or(new);
    notify(s, WAITLIST_DIGEST, &format!(
        "{new} new waitlist sign-up(s) since {}; {total} on the list in all. Run `dma-server waitlist list` to see them.",
        since.format("%Y-%m-%d %H:%M UTC")
    )).await;
}

/// The checks the minute sweep runs (13:10:1c, 13:10:1e, 13:10:1f).
pub async fn on_sweep_tick(s: &AppState) {
    check_voice_plan(s, false).await;
    check_erasures(s).await;
    check_waitlist(s).await;
}

/// Records that a sweep ran, at most every `SWEEP_BEAT_MINUTES` per server (13:6:7d). Never fails the sweep.
pub async fn sweep_beat(s: &AppState) {
    let now = Utc::now();
    let last = s.alerts.sweep_beat_at.load(Ordering::Relaxed);
    if now.timestamp() - last < SWEEP_BEAT_MINUTES * 60 {
        return;
    }
    s.alerts.sweep_beat_at.store(now.timestamp(), Ordering::Relaxed);
    if let Err(e) = s.store.save(&SweepMeta { last_at: now }).await {
        tracing::warn!(error = %e.1, "could not record the sweep");
    }
}

/// What the watch sends when the last sweep is older than `SWEEP_STALLED_MINUTES` at `now`, if it should.
pub fn stalled(last: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<String> {
    let fix = "If the dma-sweep schedule is paused (a deploy that stopped half-way can leave it so), resume it: \
               gcloud scheduler jobs resume dma-sweep --location=us-central1. Until then no turn is nudged or \
               timed out, no film or kit job is dispatched and no erasure is retried.";
    match last {
        None => Some(format!("No minute sweep has been recorded. {fix}")),
        Some(t) if now - t > Duration::minutes(SWEEP_STALLED_MINUTES) => Some(format!(
            "No minute sweep has run since {} ({} minutes). {fix}",
            t.format("%Y-%m-%d %H:%M UTC"),
            (now - t).num_minutes()
        )),
        Some(_) => None,
    }
}

/// `POST /api/v1/worker/sweep-watch` (worker token; its own schedule, `dma-sweep-watch`, every 10 minutes): alerts
/// `sweep_stalled` when no sweep has run for 30 minutes (13:6:7d, 13:10:1e).
pub(crate) async fn sweep_watch(State(s): State<AppState>, h: axum::http::HeaderMap) -> Result<Json<Value>> {
    crate::render_queue::worker_auth(&s, &h)?;
    let last = s.store.load::<SweepMeta>("sweep").await?.map(|m| m.last_at);
    let detail = stalled(last, Utc::now());
    if let Some(d) = &detail {
        notify(&s, SWEEP_STALLED, d).await;
    }
    Ok(Json(json!({"last_sweep_at": last, "stalled": detail.is_some()})))
}

/// `POST /api/v1/worker/alert` (worker token): an alert from the studio (13:10:1d).
pub(crate) async fn from_worker(State(s): State<AppState>, h: axum::http::HeaderMap, Json(v): Json<Value>) -> Result<Json<Value>> {
    crate::render_queue::worker_auth(&s, &h)?;
    let kind = v["kind"].as_str().unwrap_or_default();
    let ok = (kind.starts_with("generation_cap_") || kind.starts_with("worker_"))
        && kind.len() <= 64
        && kind.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !ok {
        return Err(ApiError::bad("kind must start with generation_cap_ or worker_ and use a-z, 0-9 and _"));
    }
    let detail: String = v["detail"].as_str().unwrap_or_default().chars().take(1000).collect();
    notify(&s, kind, &detail).await;
    Ok(Json(json!({"ok": true})))
}

/// `dma-server alert test` (13:10:1g): one email through the real path, without the throttle or a store.
pub async fn send_test(mailer: &dyn crate::intros::Mailer, to: &str) -> Result<()> {
    let (subject, text, html) = email(ALERT_TEST, "A test alert from dma-server alert test. If you can read this, operator alerts reach you.", 0);
    mailer.send(to, &subject, &text, &html).await
}

impl AlertRecord {
    pub fn new(kind: &str) -> Self {
        Self { kind: kind.to_string(), last_sent_at: None, suppressed: 0 }
    }
}
