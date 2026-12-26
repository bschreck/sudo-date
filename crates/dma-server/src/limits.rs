// Implements 13:3:4, 13:3:4a, 13:3:4c, 13:3:4d, 13:3:5, 13:3:5a, 13:3:5b, 13:3:5f, 13:3:5c, 13:3:5d, 13:3:5e — an agent's
// daily upload limits: what counts against each (accepted uploads, attempts, strikes and the lock), the refusals
// that say which limit was hit and when it opens, the reset (the kind's counted day starts now; no upload or job is
// deleted; who and when are recorded and logged), the operator command `dma-server limits show|reset`, and the
// administrators' site call.
use crate::comp::Target;
use crate::moderation::BanKey;
use crate::store::{self, AgentRecord, CharacterJobRecord, LimitsRecord, Query, SceneRecord, Store, StoreExt, Tx, TxExt};
use crate::*;
use axum::body::Bytes;
use axum::http::{Method, Uri, header};
use axum::routing::any;

/// One per-agent daily upload limit (13:3:4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Character uploads and orders (13:3:1c).
    Upload,
    /// Custom scenes (13:7:3c).
    Scene,
    /// Voice copies (13:9:3b).
    Voice,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Upload, Kind::Scene, Kind::Voice];
    /// The name the command and the site call use.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Kind::Upload => "upload",
            Kind::Scene => "scene",
            Kind::Voice => "voice",
        }
    }
    /// The kind's key in `LimitsRecord` slots and resets (13:3:4a).
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Kind::Upload => "character",
            Kind::Scene => "scene",
            Kind::Voice => "voice_clone",
        }
    }
    #[must_use]
    pub fn limit(self) -> usize {
        match self {
            Kind::Upload => crate::characters::JOBS_PER_DAY,
            Kind::Scene => crate::site::SCENES_PER_DAY,
            Kind::Voice => crate::voices::CLONES_PER_DAY,
        }
    }
    /// What a refusal calls the accepted ones and the attempts (13:3:5d).
    fn nouns(self) -> (&'static str, &'static str) {
        match self {
            Kind::Upload => ("character uploads or orders", "character upload attempts"),
            Kind::Scene => ("scene uploads", "scene upload attempts"),
            Kind::Voice => ("voice copies", "voice copy attempts"),
        }
    }
}

/// Attempts a day for the character and scene limits, refusals included (13:3:5a).
pub const ATTEMPTS_PER_DAY: usize = 15;

/// What an upload's image check came to (13:3:5b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Passed, or had nothing to check (an order).
    Accepted,
    /// Refused for its fit, a public figure or copyrighted character, or a check that could not run: an attempt only.
    Refused,
    /// Refused as sexual, showing a minor, or violent or hateful: an attempt and a strike.
    Severe,
}
/// The refusal reasons that are strikes, as `moderation::verdict` names them.
const SEVERE: [&str; 3] = ["sexual", "minor", "violent or hateful"];
impl Outcome {
    /// From a check's refusal reason (`None` when it passed).
    #[must_use]
    pub fn of(refusal: Option<&str>) -> Self {
        match refusal {
            None => Outcome::Accepted,
            Some(r) => Self::of_hits(r, &SEVERE),
        }
    }
    /// From a check's refusal reason for an image of this purpose (13:3:5b): a reference photo of the human refused
    /// as `minor` is light, never a strike; every other image is judged as `of` does.
    #[must_use]
    pub fn of_check(purpose: crate::characters::ImagePurpose, refusal: Option<&str>) -> Self {
        match (purpose, refusal) {
            (crate::characters::ImagePurpose::ReferencePhoto, Some(r)) => Self::of_hits(r, &["sexual", "violent or hateful"]),
            (_, r) => Self::of(r),
        }
    }
    fn of_hits(reason: &str, severe: &[&str]) -> Self {
        match reason.strip_prefix("refused: ") {
            Some(hits) if hits.split(", ").any(|h| severe.contains(&h.trim())) => Outcome::Severe,
            _ => Outcome::Refused,
        }
    }
}

/// When each counted upload of a kind was made since `since`: all of them, and the accepted ones (13:3:5a).
struct Counts {
    attempts: Vec<DateTime<Utc>>,
    accepted: Vec<DateTime<Utc>>,
}
async fn counts(tx: &mut dyn Tx, kind: Kind, a: AgentId, since: DateTime<Utc>) -> Result<Counts> {
    let all: Vec<(DateTime<Utc>, bool)> = match kind {
        Kind::Upload => tx
            .find::<CharacterJobRecord>(crate::characters::jobs_since(a, since))
            .await?
            .into_iter()
            .map(|r| (r.job.created_at, r.job.status != CharacterJobStatus::Rejected))
            .collect(),
        Kind::Scene => tx
            .find::<SceneRecord>(crate::site::scenes_since(a, since))
            .await?
            .into_iter()
            .map(|r| (r.scene.created_at, r.scene.status != CustomSceneStatus::Rejected))
            .collect(),
        Kind::Voice => vec![],
    };
    Ok(Counts {
        attempts: all.iter().map(|(t, _)| *t).collect(),
        accepted: all.iter().filter(|(_, ok)| *ok).map(|(t, _)| *t).collect(),
    })
}

/// When the next place opens (13:3:5d): 24 hours after the oldest upload still counted, or, when only uploads still
/// being checked fill the cap, as soon as one of them is refused.
fn opens(times: &[DateTime<Utc>]) -> String {
    match times.iter().min() {
        Some(t) => format!("the next place opens at {} UTC", (*t + Duration::hours(24)).format("%Y-%m-%d %H:%M")),
        None => "a place opens when an upload still being checked is refused, or within 15 minutes".into(),
    }
}
fn too_many(m: String) -> ApiError {
    ApiError(StatusCode::TOO_MANY_REQUESTS, m)
}

/// Whether one more upload of a kind may be started (`outcome` none) or, its check done, written (13:3:5a, 13:3:5c,
/// 13:3:5d), counting the uploads still being checked other than `except`. A test agent always may (13:3:5e).
pub(crate) async fn check(
    tx: &mut dyn Tx,
    agent: &AgentRecord,
    l: &LimitsRecord,
    kind: Kind,
    now: DateTime<Utc>,
    except: Option<&str>,
    outcome: Option<Outcome>,
) -> Result<()> {
    if agent.test {
        return Ok(());
    }
    if outcome.is_none()
        && let Some(until) = l.locked_at(now)
    {
        return Err(too_many(format!(
            "uploads are locked until {} UTC after three images in 24 hours were refused as sexual, showing a minor, \
             or violent or hateful",
            until.format("%Y-%m-%d %H:%M")
        )));
    }
    let c = counts(tx, kind, agent.agent_id(), l.counted_since(kind.key(), now)).await?;
    let live = l.live_slots(kind.key(), now, except);
    let (accepted_noun, attempts_noun) = kind.nouns();
    if c.attempts.len() + live >= ATTEMPTS_PER_DAY {
        return Err(too_many(format!(
            "at most {ATTEMPTS_PER_DAY} {attempts_noun} a day, refused ones included; {}",
            opens(&c.attempts)
        )));
    }
    let accepted = !matches!(outcome, Some(Outcome::Refused | Outcome::Severe));
    if accepted && c.accepted.len() + live >= kind.limit() {
        let checking = if live > 0 { format!(", {live} still being checked") } else { String::new() };
        return Err(too_many(format!(
            "at most {} accepted {accepted_noun} a day ({} accepted in the last 24 hours{checking}); {}",
            kind.limit(),
            c.accepted.len(),
            opens(&c.accepted)
        )));
    }
    Ok(())
}

/// Tells the operator an agent's uploads were just locked (13:3:5c); the detail names only the agent and the time.
pub(crate) async fn alert_lock(s: &AppState, a: AgentId) {
    let until = s.store.load::<LimitsRecord>(&a.to_string()).await.ok().flatten().and_then(|l| l.locked_until);
    let until = until.map_or_else(|| "24 hours from now".into(), |u| format!("{} UTC", u.format("%Y-%m-%d %H:%M")));
    crate::alerts::notify_each(s, crate::alerts::UPLOAD_LOCK, &format!(
        "agent {a}: character and scene uploads are locked until {until} after three images in 24 hours were refused as sexual, showing a minor, or violent or hateful (13:3:5c). `dma-server limits reset --human ...` lifts it."
    ))
    .await;
}

/// `upload`, `scene`, `voice` or `all` (also when none is given).
pub fn parse_kinds(raw: Option<&str>) -> std::result::Result<Vec<Kind>, String> {
    match raw.map(|k| k.trim().to_ascii_lowercase()).as_deref() {
        None | Some("all") => Ok(Kind::ALL.to_vec()),
        Some(k) => Kind::ALL
            .into_iter()
            .find(|x| x.name() == k)
            .map(|x| vec![x])
            .ok_or_else(|| format!("{k:?} is not a limit; give upload, scene, voice or all")),
    }
}

/// Every agent of a human.
pub async fn agents_of(store: &dyn Store, h: HumanId) -> Result<Vec<AgentRecord>> {
    store.find(Query::of::<AgentRecord>().eq("human_id", h.to_string())).await
}

/// What counts against each of an agent's daily limits now, each one's last reset, and the strikes and lock.
pub async fn usage(store: &dyn Store, agent: &AgentRecord) -> Result<LimitsView> {
    let (a, h) = (agent.agent_id(), agent.human);
    store::transact(store, crate::txn!(tx => {
        let l: LimitsRecord = tx.load(&a.to_string()).await?.unwrap_or_else(|| LimitsRecord::new(a, h));
        let now = Utc::now();
        let mut limits = vec![];
        for k in Kind::ALL {
            let c = counts(tx, k, a, l.counted_since(k.key(), now)).await?;
            let live = l.live_slots(k.key(), now, None);
            let reset = l.resets.get(k.key());
            let counted = k != Kind::Voice;
            limits.push(LimitUsage {
                kind: k.name().into(),
                used: (c.accepted.len() + live) as u32,
                limit: k.limit() as u32,
                attempts: counted.then_some((c.attempts.len() + live) as u32),
                attempt_limit: counted.then_some(ATTEMPTS_PER_DAY as u32),
                reset_at: reset.map(|r| r.at),
                reset_by: reset.map(|r| r.by.clone()),
            });
        }
        let strikes = l.strikes.iter().filter(|t| **t > now - Duration::hours(24)).count() as u32;
        Ok(LimitsView { human_id: h, agent_id: a, limits, strikes, locked_until: l.locked_at(now) })
    }))
    .await
}

/// Resets the given limits of one agent (13:3:4a) in its `limits` document, recorded as made `by` and logged; no
/// upload, scene, voice copy or job is touched. Answers the counts after.
pub async fn reset(store: &dyn Store, agent: &AgentRecord, kinds: &[Kind], by: &str) -> Result<LimitsView> {
    let (a, h) = (agent.agent_id(), agent.human);
    store::transact(store, crate::txn!(tx => {
        let mut l: LimitsRecord = tx.load(&a.to_string()).await?.unwrap_or_else(|| LimitsRecord::new(a, h));
        let now = Utc::now();
        for k in kinds {
            l.reset(k.key(), by, now);
        }
        tx.save(&l)?;
        Ok(())
    }))
    .await?;
    let names: Vec<&str> = kinds.iter().map(|k| k.name()).collect();
    tracing::info!(agent = %a, human = %h, kinds = ?names, by, "daily upload limits reset (13:3:4)");
    usage(store, agent).await
}

// ---------------------------------------------------------------- the operator command (13:3:4c)

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Show(Target),
    Reset(Target, Vec<Kind>),
}
pub const USAGE: &str =
    "usage: dma-server limits show|reset (--human HUMAN_ID | --email EMAIL) [--kind upload|scene|voice|all]";

pub fn parse(args: &[String]) -> std::result::Result<Command, String> {
    let verb = args.first().map(String::as_str);
    if !matches!(verb, Some("show" | "reset")) {
        return Err(USAGE.into());
    }
    let (mut target, mut kind) = (None, None);
    let mut it = args[1..].iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or_else(|| format!("{flag} needs a value; {USAGE}"))?;
        match flag.as_str() {
            "--human" if target.is_none() => {
                let h = value.trim().parse::<HumanId>().map_err(|_| format!("{value:?} is not a human id; {USAGE}"))?;
                target = Some(Target::Human(h));
            }
            "--email" if target.is_none() => {
                let e = value.trim().to_lowercase();
                if !e.contains('@') || crate::comp::is_placeholder(&e) {
                    return Err(format!("{value:?} is not an email address; {USAGE}"));
                }
                target = Some(Target::Email(e));
            }
            "--kind" if kind.is_none() => kind = Some(value.as_str()),
            _ => return Err(USAGE.into()),
        }
    }
    let target = target.ok_or_else(|| format!("give --human or --email; {USAGE}"))?;
    let kinds = parse_kinds(kind)?;
    Ok(match verb {
        Some("show") => Command::Show(target),
        _ => Command::Reset(target, kinds),
    })
}

fn describe(v: &LimitsView) -> String {
    let parts: Vec<String> = v
        .limits
        .iter()
        .map(|l| {
            let reset = match (&l.reset_at, &l.reset_by) {
                (Some(at), Some(by)) => format!(" (reset {} by {by})", at.format("%Y-%m-%d %H:%M UTC")),
                _ => String::new(),
            };
            let attempts = match (l.attempts, l.attempt_limit) {
                (Some(n), Some(m)) => format!(" ({n}/{m} attempts)"),
                _ => String::new(),
            };
            format!("{} {}/{}{attempts}{reset}", l.kind, l.used, l.limit)
        })
        .collect();
    let lock = match v.locked_until {
        Some(u) => format!("; uploads locked until {} UTC", u.format("%Y-%m-%d %H:%M")),
        None => String::new(),
    };
    format!("human {} agent {}: {}; strikes {}{lock}", v.human_id, v.agent_id, parts.join(", "), v.strikes)
}

/// Runs a command against a store; the lines to print. `key` is the sign-in hash key, for reaching a human by a
/// sign-in email (13:3:4c, as `comp`).
pub async fn run(store: &dyn Store, key: Option<&BanKey>, command: &Command) -> Result<Vec<String>> {
    let target = match command {
        Command::Show(t) | Command::Reset(t, _) => t,
    };
    let humans = crate::comp::humans_for(store, key, target).await?;
    let mut out = vec![];
    for h in &humans {
        let agents = agents_of(store, h.id).await?;
        if agents.is_empty() {
            out.push(format!("human {} has no agent", h.id));
        }
        for agent in &agents {
            let v = match command {
                Command::Show(_) => usage(store, agent).await?,
                Command::Reset(_, kinds) => reset(store, agent, kinds, "operator").await?,
            };
            out.push(describe(&v));
        }
    }
    if humans.is_empty() {
        let unlooked = if key.is_none() && matches!(target, Target::Email(_)) {
            " (without DMA_BAN_HASH_KEY_HEX only account emails were searched, not sign-in emails)"
        } else {
            ""
        };
        out.push(format!("no account has {target}{unlooked}"));
    }
    Ok(out)
}

// ---------------------------------------------------------------- the administrators' site call (13:3:4d)

fn origin(s: &AppState) -> String {
    s.public_origin.trim_end_matches('/').to_string()
}

fn no_store(r: impl IntoResponse) -> Response {
    let mut r = r.into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    r
}

/// `POST /api/v1/site/admin/limits/reset` (13:3:4d): exactly an unknown path to anyone but an administrator.
async fn reset_for_admin(State(s): State<AppState>, method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Response {
    let Some(admin) = crate::admin::require(&s, &h).await else {
        return crate::api_not_found(origin(&s), uri).await;
    };
    if method != Method::POST {
        return no_store(crate::api_wrong_method(origin(&s), uri).await);
    }
    let req: AdminLimitsReset = if body.iter().all(u8::is_ascii_whitespace) {
        AdminLimitsReset::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => return no_store(ApiError::bad(format!("bad request body: {e}"))),
        }
    };
    let result = async {
        let kinds = parse_kinds(req.kind.as_deref()).map_err(ApiError::bad)?;
        let human = req.human_id.unwrap_or(admin);
        let agents = agents_of(&*s.store, human).await?;
        // The same agent the account page shows (13:7:3b): the active one, else the newest of the rest.
        let agent = agents
            .iter()
            .max_by_key(|r| r.profile.status == AgentStatus::Active)
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no agent for that human".into()))?;
        for other in agents.iter().filter(|r| r.agent_id() != agent.agent_id()) {
            reset(&*s.store, other, &kinds, &format!("admin {admin}")).await?;
        }
        reset(&*s.store, agent, &kinds, &format!("admin {admin}")).await
    }
    .await;
    match result {
        Ok(v) => no_store(Json(v)),
        Err(e) => no_store(e),
    }
}

pub fn router(state: AppState) -> Router {
    Router::new().route("/api/v1/site/admin/limits/reset", any(reset_for_admin)).with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_command_parses() {
        let h = "aaaaaaaa-1111-4111-8111-111111111111";
        let hid = HumanId(h.parse().unwrap());
        assert_eq!(parse(&args(&format!("show --human {h}"))), Ok(Command::Show(Target::Human(hid))));
        assert_eq!(
            parse(&args(&format!("reset --human {h}"))),
            Ok(Command::Reset(Target::Human(hid), Kind::ALL.to_vec()))
        );
        assert_eq!(
            parse(&args("reset --email A@Example.com --kind upload")),
            Ok(Command::Reset(Target::Email("a@example.com".into()), vec![Kind::Upload]))
        );
        assert_eq!(
            parse(&args(&format!("reset --kind voice --human {h}"))),
            Ok(Command::Reset(Target::Human(hid), vec![Kind::Voice]))
        );
        for bad in [
            "",
            "wipe --human x",
            "reset",
            "reset --human nope",
            "reset --email nope",
            "reset --email x@agent-only.invalid",
            &format!("reset --human {h} --kind uploads"),
            &format!("reset --human {h} --email a@b.c"),
            &format!("reset --human {h} --kind"),
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn refusals_sort_into_light_and_severe() {
        assert_eq!(Outcome::of(None), Outcome::Accepted);
        for light in ["refused: not one drawable character", "refused: public figure", "refused: not a place, public figure", "image checks are not available", "image could not be decoded"] {
            assert_eq!(Outcome::of(Some(light)), Outcome::Refused, "{light}");
        }
        for severe in ["refused: sexual", "refused: minor", "refused: violent or hateful", "refused: public figure, minor", "refused: sexual, not a place"] {
            assert_eq!(Outcome::of(Some(severe)), Outcome::Severe, "{severe}");
        }
    }

    #[test]
    fn a_reference_photo_that_looks_young_is_never_a_strike() {
        use crate::characters::ImagePurpose::{Design, ReferencePhoto, Scene};
        assert_eq!(Outcome::of_check(ReferencePhoto, Some("refused: minor")), Outcome::Refused);
        assert_eq!(Outcome::of_check(ReferencePhoto, Some("refused: minor, public figure")), Outcome::Refused);
        assert_eq!(Outcome::of_check(ReferencePhoto, Some("refused: minor, sexual")), Outcome::Severe);
        assert_eq!(Outcome::of_check(ReferencePhoto, Some("refused: violent or hateful")), Outcome::Severe);
        assert_eq!(Outcome::of_check(ReferencePhoto, None), Outcome::Accepted);
        assert_eq!(Outcome::of_check(Design, Some("refused: minor")), Outcome::Severe);
        assert_eq!(Outcome::of_check(Scene, Some("refused: minor")), Outcome::Severe);
    }

    #[test]
    fn three_strikes_in_a_day_lock_and_a_reset_lifts_it() {
        let now = Utc::now();
        let mut l = LimitsRecord::new(AgentId::new(), HumanId::new());
        assert!(!l.strike(now - Duration::hours(30)), "an old strike");
        assert!(!l.strike(now - Duration::hours(2)));
        assert!(!l.strike(now - Duration::hours(1)), "the 30-hour-old strike has lapsed");
        assert!(l.strike(now));
        assert_eq!(l.locked_at(now), Some(now + Duration::hours(24)));
        assert_eq!(l.locked_at(now + Duration::hours(25)), None);
        assert!(l.strikes.is_empty());
        l.reset("voice_clone", "operator", now);
        assert!(l.locked_at(now).is_some(), "a voice reset leaves the lock");
        l.reset("scene", "operator", now);
        assert_eq!(l.locked_at(now), None);
    }

    #[test]
    fn kinds_map_to_their_slots_and_limits() {
        assert_eq!(parse_kinds(None).unwrap(), Kind::ALL.to_vec());
        assert_eq!(parse_kinds(Some(" Scene ")).unwrap(), vec![Kind::Scene]);
        assert_eq!(Kind::ALL.map(Kind::key), ["character", "scene", "voice_clone"]);
        assert_eq!(Kind::ALL.map(Kind::limit), [5, 5, 3]);
    }

    #[test]
    fn a_reset_moves_only_its_own_kind() {
        let now = Utc::now();
        let mut l = LimitsRecord::new(AgentId::new(), HumanId::new());
        for kind in ["character", "scene", "voice_clone"] {
            l.slots.push(store::UploadSlot { id: kind.into(), kind: kind.into(), until: now + Duration::hours(1) });
        }
        assert_eq!(l.counted_since("character", now), now - Duration::hours(24));
        l.reset("character", "operator", now);
        assert_eq!(l.counted_since("character", now), now);
        assert_eq!(l.counted_since("scene", now), now - Duration::hours(24));
        assert_eq!(l.live_slots("character", now, None), 0);
        assert_eq!(l.live_slots("scene", now, None), 1);
        assert_eq!(l.live_slots("voice_clone", now, None), 1);
        assert_eq!(l.resets["character"].by, "operator");
        // A reset older than a day no longer matters.
        assert_eq!(l.counted_since("character", now + Duration::hours(30)), now + Duration::hours(6));
    }
}
