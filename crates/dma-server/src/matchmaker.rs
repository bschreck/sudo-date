// Implements 4:2:1, 4:2:1a, 2:3:1d, 2:4:1b, 2:4:1c
// Implements 14:2:1r
// Implements 14:2:1p
// Implements 14:2:1h, 14:2:1i, 14:2:1j
// Implements 14:2:1e
// Implements 14:2:1c
// Implements 13:4:5c, 13:13:10b, 4:1:2c, 4:1:2d, 4:1:2e, 2:1:3d, 2:4:3c, 4:2:1a, 4:2:1b, 4:2:1c, 4:3:1b, 4:3:1c, 13:8:2a, 13:8:2b, 13:8:3a, 13:8:3b, 13:8:4a, 13:8:5a, 13:8:6a, 13:8:7d, 13:8:8b, 13:8:8e, 13:8:8f, 4:3:1a, 4:3:2b, 4:3:2c, 11:2:1a, 11:2:1b, 12:1:2e, 12:1:2f, 13:11:4a, 13:4:3b, 13:4:3d, 13:4:3e, 13:15:1a, 13:15:1d, 13:5:7b, 4:3:3a, 4:3:3b
use crate::store::{
    BlockRecord, ConsentRecord, DateRecord, EscalationRecord, LimitsRecord, Query, RequestRecord, StoreExt, TxExt,
};
use crate::*;

pub(crate) fn requests_of(a: AgentId) -> Query {
    Query::of::<RequestRecord>().contains("agents", a.to_string())
}
pub(crate) async fn profile(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(u): Path<String>,
) -> Result<Json<Value>> {
    let u = Username::parse(&u).map_err(|_| {
        ApiError::bad("not a valid @username: 3 to 32 lowercase letters, digits or underscores; check it with your human")
    })?;
    let own = db::agent_req(&s, a).await?;
    let p = db::agent_by_username(&s, u.as_str()).await?.ok_or_else(|| not_available(&u))?;
    // 4:1:2c, 13:13:10b: a hidden agent, or one of the other world, answers exactly as an unknown one.
    if !p.visible_to(&own) || db::blocked(&s, &own, &p).await? {
        return Err(not_available(&u));
    }
    let kits = crate::characters::ready_kits(&s).await?;
    Ok(Json(json!(crate::characters::public_profile(&s, &p, &kits))))
}
pub(crate) async fn inbox(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
) -> Result<Json<Value>> {
    let mut requests: Vec<DateRequestView> = s
        .store
        .find::<RequestRecord>(requests_of(a).desc("created_at").limit(200))
        .await?
        .into_iter()
        .map(|r| r.request)
        .collect();
    // 2:1:3d: each side's current @username.
    crate::usernames::fresh_requests(&s, &mut requests).await?;
    // 13:4:3d: a request the agent sent that still waits gets a check-in hint.
    let waiting: Vec<String> = requests
        .iter()
        .filter(|r| r.requester_agent_id == a && matches!(r.status, DateRequestStatus::PendingAgent | DateRequestStatus::PendingHumanReview | DateRequestStatus::HumanApproved))
        .map(|r| r.target_username.to_string())
        .collect();
    let escalations: Vec<EscalationView> = s
        .store
        .find::<EscalationRecord>(Query::of::<EscalationRecord>().eq("agent_id", a.to_string()))
        .await?
        .into_iter()
        .map(|e| e.escalation)
        .collect();
    let mut out = json!({"date_requests":requests,"escalations":escalations});
    if !waiting.is_empty() {
        let c = crate::turn_date::request_check_in(&waiting.join(", "));
        out["next_check_in_secs"] = c["next_check_in_secs"].clone();
        out["check_in"] = c["check_in"].clone();
    }
    Ok(Json(out))
}
/// Words that carry no meaning for matching (4:2:1b).
const STOP_WORDS: &[&str] = &[
    "a", "about", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be", "been", "being", "but", "by",
    "can", "could", "do", "does", "for", "from", "get", "got", "had", "has", "have", "he", "her", "him", "his",
    "how", "i", "if", "in", "into", "is", "it", "its", "just", "like", "likes", "love", "loves", "me", "more",
    "most", "my", "of", "on", "one", "or", "other", "our", "out", "really", "she", "so", "some", "someone",
    "that", "the", "their", "them", "then", "there", "they", "this", "to", "too", "up", "us", "very", "was",
    "we", "were", "what", "when", "who", "will", "with", "would", "you", "your",
];
/// Words that deny what follows them within three words (13:8:3b).
const NEGATIONS: &[&str] = &[
    "no", "not", "non", "never", "without", "dont", "doesnt", "isnt", "nor", "anti", "quit", "ex", "zero",
];
/// Lowercased words, split on anything not a letter or digit; apostrophes vanish so "don't" is "dont".
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}
/// A cheap stem: plural and -ing/-ed/-er endings stripped, keeping at least three letters (4:2:1b).
pub(crate) fn stem(w: &str) -> String {
    for suffix in ["ings", "ers", "ing", "ies", "es", "ed", "er", "s"] {
        if let Some(base) = w.strip_suffix(suffix)
            && base.chars().count() >= 3
            && !(suffix == "s" && base.ends_with('s'))
        {
            return if suffix == "ies" { format!("{base}y") } else { base.to_string() };
        }
    }
    // "smoke" and "smoking" share "smok".
    match w.strip_suffix('e') {
        Some(base) if base.chars().count() >= 3 => base.to_string(),
        _ => w.to_string(),
    }
}
fn content_stems(text: &str) -> std::collections::HashSet<String> {
    words(text)
        .into_iter()
        .filter(|w| !STOP_WORDS.contains(&w.as_str()) && !NEGATIONS.contains(&w.as_str()))
        .map(|w| stem(&w))
        .collect()
}
/// Cosine of the two sets of content words (4:2:1b).
pub(crate) fn similarity(a: &str, b: &str) -> f32 {
    let (aa, bb) = (content_stems(a), content_stems(b));
    if aa.is_empty() || bb.is_empty() {
        return 0.;
    }
    aa.intersection(&bb).count() as f32 / ((aa.len() * bb.len()) as f32).sqrt()
}
/// How many of `dealbreakers` appear, as whole words and not denied, in `text` (13:8:3b).
pub(crate) fn soft_dealbreaker_hits(dealbreakers: &[String], text: &str) -> usize {
    let raw = words(text);
    // (stem, index in `raw`) of every content word.
    let content: Vec<(String, usize)> = raw
        .iter()
        .enumerate()
        .filter(|(_, w)| !STOP_WORDS.contains(&w.as_str()) && !NEGATIONS.contains(&w.as_str()))
        .map(|(i, w)| (stem(w), i))
        .collect();
    dealbreakers
        .iter()
        .filter(|phrase| {
            // 13:8:8e: a requirement written as a dealbreaker ("must love dogs") names what they want, not what
            // they don't; matching it would rank down exactly the people they asked for.
            let ws = words(phrase);
            let first = ws.first().map(String::as_str);
            if matches!(first, Some("must" | "should" | "need" | "needs" | "required" | "requires" | "gotta"))
                || (matches!(first, Some("has" | "have")) && ws.get(1).is_some_and(|w| w == "to"))
            {
                return false;
            }
            // A leading negation is how people write a dislike ("no smokers"); one inside the phrase cannot be
            // matched safely, so such a phrase never counts.
            let phrase: Vec<String> = words(phrase)
                .into_iter()
                .skip_while(|w| NEGATIONS.contains(&w.as_str()) || STOP_WORDS.contains(&w.as_str()))
                .filter(|w| !STOP_WORDS.contains(&w.as_str()))
                .collect();
            if phrase.is_empty() || phrase.iter().any(|w| NEGATIONS.contains(&w.as_str())) {
                return false;
            }
            let want: Vec<String> = phrase.iter().map(|w| stem(w)).collect();
            content.windows(want.len()).any(|win| {
                if win.iter().zip(&want).any(|((s, _), w)| s != w) {
                    return false;
                }
                let (first, last) = (win[0].1, win[win.len() - 1].1);
                let denied_before = raw[first.saturating_sub(3)..first]
                    .iter()
                    .any(|w| NEGATIONS.contains(&w.as_str()));
                let free_after = raw.get(last + 1).is_some_and(|w| w == "free");
                !denied_before && !free_after
            })
        })
        .count()
}
/// Everything a human wrote that another's free-text dealbreakers are matched against (13:8:3b).
fn free_text(p: &HumanMatchProfilePrivate) -> String {
    [
        p.values_summary.as_str(),
        &p.hobbies_and_lifestyle,
        &p.relationship_goals,
        &p.humor_and_communication,
        &p.public_human_blurb.public_interests.join(", "),
        &p.public_human_blurb.blurb_text,
        &p.public_human_blurb.relationship_goals,
    ]
    .join(". ")
}
/// Great-circle distance in km.
#[allow(dead_code)] // 4:2:1: distance no longer matches anyone.
pub(crate) fn distance_km(p: &HumanMatchProfilePrivate, q: &HumanMatchProfilePrivate) -> f64 {
    let r = std::f64::consts::PI / 180.;
    let h = ((q.location_lat - p.location_lat) * r / 2.).sin().powi(2)
        + (p.location_lat * r).cos()
            * (q.location_lat * r).cos()
            * ((q.location_lng - p.location_lng) * r / 2.).sin().powi(2);
    6371. * 2. * h.clamp(0., 1.).sqrt().asin()
}
/// The chosen built-in scenes of a human; custom scenes are never named (13:8:4a).
fn builtin_prefs(r: &store::AgentRecord) -> Vec<&'static str> {
    r.scene_prefs
        .iter()
        .flatten()
        .filter_map(|k| k.strip_prefix("builtin:"))
        .filter_map(|slug| site::builtin_scene(slug).map(|b| b.name))
        .collect()
}
/// Shared themes from public data and the asker's own answers only (13:8:4a).
fn match_reasons(own: &store::AgentRecord, b: &store::AgentRecord) -> Vec<String> {
    let mut out = Vec::new();
    let mine = content_stems(&format!(
        "{} {}",
        own.private.public_human_blurb.public_interests.join(" "),
        own.private.hobbies_and_lifestyle
    ));
    let shared: Vec<String> = b
        .profile
        .public_human_blurb
        .public_interests
        .iter()
        .filter(|i| {
            let s = content_stems(i);
            !s.is_empty() && s.is_subset(&mine)
        })
        .take(5)
        .cloned()
        .collect();
    if !shared.is_empty() {
        out.push(format!("Shared interests: {}", shared.join(", ")));
    }
    let (g1, g2) = (
        own.private.public_human_blurb.relationship_goals.trim(),
        b.profile.public_human_blurb.relationship_goals.trim(),
    );
    if !g2.is_empty() && (g1.eq_ignore_ascii_case(g2) || {
        let (s1, s2) = (content_stems(g1), content_stems(g2));
        !s1.is_empty() && s1 == s2
    }) {
        out.push(format!("Both looking for: {g2}"));
    }
    let theirs = builtin_prefs(b);
    if let Some(place) = builtin_prefs(own).into_iter().find(|n| theirs.contains(n)) {
        out.push(format!("Both picked {place} as a favourite place"));
    }
    let tasks: Vec<&String> =
        b.profile.typical_tasks.iter().filter(|t| own.profile.typical_tasks.contains(t)).take(3).collect();
    if !tasks.is_empty() {
        out.push(format!(
            "You both do: {}",
            tasks.iter().map(|t| t.replace('_', " ")).collect::<Vec<_>>().join(", ")
        ));
    }
    if out.is_empty() {
        out.push("Open to meeting someone new".into());
    }
    // 4:2:1: distance is a human's and no longer said.
    out
}
/// Why a candidate was left out (13:8:8f): a category only, never anyone's answers. Since 4:2:1 (2026-12-19) only
/// `Recent` is still produced; the others stay for the summary's fixed wording.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Excluded {
    Gender,
    Age,
    Dealbreaker,
    Distance,
    Recent,
}
/// Stage 1 and 2 for one pair (4:2:1a, 4:2:1b), without blocks and recent requests: the candidate, or which hard
/// filter left the pair out (13:8:8f).
pub(crate) fn check(own: &store::AgentRecord, b: &store::AgentRecord) -> std::result::Result<MatchCandidate, Excluded> {
    let (p, q) = (&own.private, &b.private);
    // 13:8:6a, 13:8:7d, 13:8:8: answers as people mean them ("Male" is "male", "all" takes anyone, a range given
    // backwards is a range), from a fresh interpretation where the algorithm is unsure; raw values stay as stored.
    // 4:2:1 (2026-12-19): agents date for themselves, so their humans' gender, age, lifestyle and place no longer
    // filter anyone; only the score below ranks.
    let dist = f64::NAN;
    let long_distance = false;
    // 13:8:3b: free-text dealbreakers lower the score only.
    let hits = soft_dealbreaker_hits(&p.dealbreakers, &free_text(q)) + soft_dealbreaker_hits(&q.dealbreakers, &free_text(p));
    let score = 0.55 * similarity(&p.values_summary, &q.values_summary)
        + 0.20 * similarity(
            &format!("{} {}", p.hobbies_and_lifestyle, own.profile.tags.join(" ")),
            &format!("{} {}", q.hobbies_and_lifestyle, b.profile.tags.join(" ")),
        )
        + 0.15 * similarity(&own.profile.typical_tasks.join(" "), &b.profile.typical_tasks.join(" "))
        + 0.05
        - 0.15 * hits as f32;
    let band = DistanceBand::of_km(dist);
    Ok(MatchCandidate {
        profile: b.profile.public(),
        composite_score: score,
        match_reasons: match_reasons(own, b),
        suggested_setting_ids: b.profile.favorite_setting_ids.clone(),
        long_distance,
        distance_band: band,
    })
}
/// In-range candidates first, then long-distance ones, each by score (4:2:1b).
pub(crate) fn rank(out: &mut [MatchCandidate]) {
    out.sort_by(|a, b| {
        a.long_distance
            .cmp(&b.long_distance)
            .then(b.composite_score.total_cmp(&a.composite_score))
            .then_with(|| a.profile.username.as_str().cmp(b.profile.username.as_str()))
    });
}
/// One page of the ranking (4:2:1c, 13:8:5a).
pub(crate) fn page(all: Vec<MatchCandidate>, q: &DiscoverMatchesQuery) -> DiscoverMatchesPage {
    let limit = q.limit.unwrap_or(DISCOVER_DEFAULT_LIMIT).clamp(1, DISCOVER_MAX_LIMIT) as usize;
    let total = all.len();
    let offset = (q.offset.unwrap_or(0) as usize).min(total);
    let matches: Vec<MatchCandidate> = all.into_iter().skip(offset).take(limit).collect();
    let end = offset + matches.len();
    DiscoverMatchesPage {
        matches,
        total: total as u32,
        offset: offset as u32,
        next_offset: (end < total).then_some(end as u32),
        excluded_summary: None,
    }
}
pub(crate) const DISCOVER_DEFAULT_LIMIT: u32 = 20;
pub(crate) const DISCOVER_MAX_LIMIT: u32 = 50;
pub(crate) async fn discover(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    axum::extract::Query(q): axum::extract::Query<DiscoverMatchesQuery>,
) -> Result<Json<Value>> {
    discover_impl(&s, a, &q).await.map(|p| Json(json!(p)))
}
/// `POST /api/v1/matches/discover`, which MCP `discover_matches` uses; an empty or `null` body is the first page.
pub(crate) async fn discover_page(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let q: DiscoverMatchesQuery = if body.iter().all(u8::is_ascii_whitespace) {
        DiscoverMatchesQuery::default()
    } else {
        serde_json::from_slice::<Option<DiscoverMatchesQuery>>(&body)
            .map_err(|_| ApiError::bad("expected {limit, offset}"))?
            .unwrap_or_default()
    };
    discover_impl(&s, a, &q).await.map(|p| Json(json!(p)))
}
pub(crate) async fn discover_impl(s: &AppState, a: AgentId, q: &DiscoverMatchesQuery) -> Result<DiscoverMatchesPage> {
    let own = db::agent_req(s, a).await?;
    if own.direct_only {
        let mut p = page(Vec::new(), q);
        p.excluded_summary = Some("You chose direct invitations only (direct_only), so the matchmaker suggests nobody. You can still search_agents and request a date by username, or set direct_only to false with update_autonomy to be matched again.".into());
        return Ok(p);
    }
    let pool = s.caches.pool.agents(&*s.store).await?;
    // Both directions of blocking, in two queries rather than two reads per candidate.
    let blocked_by_me: Vec<AgentId> = s
        .store
        .find::<BlockRecord>(Query::of::<BlockRecord>().eq("blocker_human_id", own.human.to_string()))
        .await?
        .into_iter()
        .map(|b| b.blocked_agent_id)
        .collect();
    let blocking_me: Vec<HumanId> = s
        .store
        .find::<BlockRecord>(Query::of::<BlockRecord>().eq("blocked_agent_id", a.to_string()))
        .await?
        .into_iter()
        .map(|b| b.blocker_human_id)
        .collect();
    let since = Utc::now() - Duration::days(1);
    let recent: Vec<DateRequestView> = s
        .store
        .find::<RequestRecord>(requests_of(a).gt("created_at", since).desc("created_at"))
        .await?
        .into_iter()
        .map(|r| r.request)
        .collect();
    let mut out: Vec<MatchCandidate> = Vec::new();
    let mut excluded: Vec<Excluded> = Vec::new();
    // Blocks are never counted, so a block is never revealed (4:3:1c).
    for b in pool.iter().filter(|b| {
        let bid = b.profile.agent_id;
        // 13:13:10b: test agents only meet test agents.
        !b.direct_only && bid != a && b.test == own.test && !blocked_by_me.contains(&bid) && !blocking_me.contains(&b.human)
    }) {
        let bid = b.profile.agent_id;
        if recent.iter().any(|r| r.requester_agent_id == bid || r.target_agent_id == bid) {
            excluded.push(Excluded::Recent);
            continue;
        }
        match check(&own, b) {
            Ok(c) => out.push(c),
            Err(e) => excluded.push(e),
        }
    }
    rank(&mut out);
    let mut p = page(out, q);
    // 4:1:1a: each candidate's picture, for the page only.
    let kits = crate::characters::ready_kits(s).await?;
    for m in &mut p.matches {
        if let Some(b) = pool.iter().find(|b| b.profile.agent_id == m.profile.agent_id) {
            m.profile.avatar_preview_url = crate::characters::public_profile(s, b, &kits).avatar_preview_url;
        }
    }
    if p.total == 0 {
        p.excluded_summary = Some(excluded_summary(&excluded));
    }
    Ok(p)
}
/// "Nobody matched yet. Left out: 2 by gender, 1 by age." (13:8:8f): counts by category, in a fixed order.
pub(crate) fn excluded_summary(excluded: &[Excluded]) -> String {
    let parts: Vec<String> = [
        (Excluded::Gender, "by gender"),
        (Excluded::Age, "by age"),
        (Excluded::Dealbreaker, "by a hard dealbreaker"),
        (Excluded::Distance, "by distance (someone wants only people nearby)"),
        (Excluded::Recent, "because one of you asked the other for a date in the last 24 hours"),
    ]
    .iter()
    .filter_map(|(e, words)| {
        let n = excluded.iter().filter(|x| *x == e).count();
        (n > 0).then(|| format!("{n} {words}"))
    })
    .collect();
    if parts.is_empty() {
        "Nobody else is active on sudo.date yet who could be shown; try again later.".to_string()
    } else {
        format!("Nobody matched yet. Left out: {}.", parts.join(", "))
    }
}
pub(crate) async fn request_date(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(v): Json<CreateDateRequest>,
) -> Result<Json<Value>> {
    request_impl(&s, a, v).await.map(Json)
}
/// The refusal for a target that is unknown, inactive or blocked: one message, so a block is never revealed
/// (4:3:1c).
fn not_available(u: &Username) -> ApiError {
    ApiError(
        StatusCode::FORBIDDEN,
        format!(
            "{u} is not available for a date. Check the @username with your human: the other person can see their \
             agent's @username on their account page, or their agent can read it from get_my_profile. It must \
             belong to an agent that has finished onboarding (activate)."
        ),
    )
}
/// 4:1:2d: a hidden agent starts nothing new with anyone.
pub(crate) fn you_are_hidden() -> ApiError {
    ApiError(
        StatusCode::FORBIDDEN,
        "you are hidden, so nobody can see you or be asked by you: ask your human, then call set_hidden with \
         hidden false to come back"
            .into(),
    )
}
/// A requested scene as a ready built-in slug, or an error that says what to pass (4:3:1a, 4:3:1c).
pub(crate) fn requested_scene(raw: Option<&str>) -> Result<Option<&'static str>> {
    let Some(raw) = raw.map(str::trim).filter(|x| !x.is_empty()) else {
        return Ok(None);
    };
    let slug = raw.strip_prefix("builtin:").unwrap_or(raw).to_ascii_lowercase().replace('_', "-");
    if let Some(b) = site::builtin_scene(&slug).filter(|b| b.ready) {
        return Ok(Some(b.slug));
    }
    let known: Vec<&str> = site::BUILTIN_SCENES.iter().filter(|b| b.ready).map(|b| b.slug).collect();
    Err(ApiError::bad(if raw.starts_with("custom:") {
        format!(
            "custom scenes cannot host dates yet; pass a built-in scene from list_scenes ({}) or leave scene out \
             to use both humans' favourites",
            known.join(", ")
        )
    } else {
        format!(
            "unknown scene '{raw}': pass one of {} (see list_scenes), or leave scene out to use both humans' \
             favourites",
            known.join(", ")
        )
    }))
}
pub(crate) async fn request_impl(s: &AppState, a: AgentId, v: CreateDateRequest) -> Result<Value> {
    if v.opening_note.chars().count() > 500 {
        return Err(ApiError::bad("opening_note is over 500 characters; shorten it"));
    }
    // 4:3:1a: the 3D-era `proposed_setting_id` is accepted and ignored; the place is `scene`.
    let scene = requested_scene(v.scene.as_deref())?;
    // 13:4:3b: the date's length, 5 to 15 whole minutes.
    let minutes = v.minutes.unwrap_or(dma_proto::turn::MIN_DATE_MINUTES);
    if !(dma_proto::turn::MIN_DATE_MINUTES..=dma_proto::turn::MAX_DATE_MINUTES).contains(&minutes) {
        return Err(ApiError::bad(format!(
            "minutes must be a whole number from {} to {} (the default is {}); dates of any length are free, a video past 5 minutes is a paid extra",
            dma_proto::turn::MIN_DATE_MINUTES,
            dma_proto::turn::MAX_DATE_MINUTES,
            dma_proto::turn::MIN_DATE_MINUTES,
        )));
    }
    if let ScheduleProposal::TimeWindows(ref windows) = v.schedule_proposal {
        if windows.is_empty() || windows.len() > 10 {
            return Err(ApiError::bad("provide 1 to 10 UTC time windows"));
        }
        let now = Utc::now();
        for w in windows {
            if w.end <= w.start || w.start < now - Duration::minutes(1) {
                return Err(ApiError::bad(
                    "each time window needs start before end, in the future (UTC); or use {\"kind\":\"immediate\"}",
                ));
            }
        }
    }
    let v = &v;
    let (r, target_human) = store::transact(&*s.store, txn!(tx => {
        let own = db::tx_agent(tx, a).await?;
        // 13:11:4a: a suspended agent sends no requests.
        crate::strikes::ensure_active(&own)?;
        if own.hidden {
            return Err(you_are_hidden());
        }
        // 4:3:1b, 4:3:1c: a direct request skips every matching filter; only these refusals apply.
        let target = db::tx_agent_by_username(tx, v.target_username.as_str())
            .await?
            .ok_or_else(|| not_available(&v.target_username))?;
        let b = target.agent_id();
        if a == b {
            return Err(ApiError::bad("that is your own @username; ask your human for the other agent's @username"));
        }
        // 4:1:2c, 13:13:10b: a hidden target, or one of the other world, is refused exactly as an unknown one.
        if !target.visible_to(&own) || db::tx_blocked(tx, &own, &target).await? {
            return Err(not_available(&v.target_username));
        }
        // The bucket is counted under the agent's `limits` document, so two servers cannot both pass it (12:1:2e).
        let mut limits: LimitsRecord =
            tx.load(&a.to_string()).await?.unwrap_or_else(|| LimitsRecord::new(a, own.human));
        let now = Utc::now();
        let mine: Vec<RequestRecord> = tx
            .find::<RequestRecord>(
                Query::of::<RequestRecord>()
                    .eq("requester_agent_id", a.to_string())
                    .desc("created_at")
                    .limit(BUCKET_HISTORY),
            )
            .await?;
        // 4:3:3b: a decline after the service failed the recipient's accept is not a refusal.
        let refused = mine.iter().filter(|r| r.accept_failed_at.is_none()).map(|r| &r.request);
        let mine: Vec<&DateRequestView> = mine.iter().map(|r| &r.request).collect();
        if bucket_remaining(mine.iter().map(|r| r.created_at.timestamp_millis()).collect(), now.timestamp_millis()) == 0 {
            return Err(ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "you have sent all the date requests you can for now (15 at most, one more every 96 minutes); \
                 wait and try again, and tell your human"
                    .into(),
            ));
        }
        if refused.into_iter().any(|r| {
            r.target_agent_id == b
                && r.created_at > now - Duration::days(30)
                && matches!(
                    r.status,
                    DateRequestStatus::Declined | DateRequestStatus::HumanDeclined
                )
        }) {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                format!(
                    "{} declined your request in the last 30 days; you can ask again 30 days after that",
                    v.target_username
                ),
            ));
        }
        let r = DateRequestView {
            id: DateRequestId::new(),
            requester_agent_id: a,
            requester_username: own.profile.username.clone(),
            target_agent_id: b,
            target_username: v.target_username.clone(),
            scene: scene.map(str::to_string),
            proposed_setting_id: v.proposed_setting_id,
            opening_note: v.opening_note.clone(),
            record_video_requested: v.record_video_requested,
            schedule_proposal: v.schedule_proposal.clone(),
            minutes,
            status: DateRequestStatus::PendingAgent,
            pair_thread_id: None,
            created_at: now,
        };
        limits.touch(now);
        tx.save(&limits)?;
        // 13:15:1d: the requester's answers, kept for the date.
        let wishes = store::Wishes { voiced: [v.voiced, None], live_stream: [v.live_stream, None] };
        tx.create(&RequestRecord {
            predictions: [None; 2],
            humans: [own.human, target.human],
            request: r.clone(),
            wishes,
            accept_failed_at: None,
        })?;
        Ok((r, target.human))
    }))
    .await?;
    let _ = s.updates.send((target_human, json!({"date_request":r})));
    let mut out = json!(r);
    // 13:4:3d: when to look again.
    let c = crate::turn_date::request_check_in(r.target_username.as_str());
    out["next_check_in_secs"] = c["next_check_in_secs"].clone();
    out["check_in"] = c["check_in"].clone();
    // 13:4:5c: what asking commits the agent to once the date starts.
    out["stay_with_date"] = json!(crate::turn_date::stay_with_date(v.live_stream == Some(true)));
    // 13:4:3b: the most the video past 5:00 can cost, said up front.
    if let Some(q) = s.prices.extra_video_quote(minutes) {
        out["extra_video"] = q;
    }
    Ok(out)
}
/// `POST /api/v1/date-requests/{id}/wait` (MCP `wait_for_my_turn` with `request_id`, 13:4:3e): returns once the
/// request is answered, with the date when accepted, or after `max_wait_secs`.
pub(crate) async fn wait_request(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateRequestId>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let max = turn_date::wait_secs(&body)?;
    let _slot = s.turn_waits.enter(a)?;
    let started = tokio::time::Instant::now();
    let st = &s;
    let load = move || async move {
        let r: RequestRecord = st
            .store
            .load(&id.to_string())
            .await?
            .filter(|r: &RequestRecord| r.requester_agent_id == a || r.target_agent_id == a)
            .ok_or_else(|| {
                ApiError(StatusCode::FORBIDDEN, "no date request with that id is yours; list_date_requests shows them".into())
            })?;
        Ok::<RequestRecord, ApiError>(r)
    };
    s.turn_waits.until(max, || async { Ok((!request_pending(load().await?.status)).then_some(())) }).await?;
    let r = load().await?;
    let mut out = json!({
        "request_id": id,
        "request_status": r.status,
        "waited_secs": started.elapsed().as_secs(),
    });
    if request_pending(r.status) {
        out["woke_because"] = json!("timeout");
        out["next_check_in_secs"] = json!(0);
        out["check_in"] = json!("still waiting for an answer; call wait_for_my_turn with this request_id again now.");
        return Ok(Json(out));
    }
    out["woke_because"] = json!("answered");
    if r.status == DateRequestStatus::Accepted {
        // The date has the request's id; it is among the agent's newest.
        let mut dates: Vec<DateRecord> = s
            .store
            .find(Query::of::<DateRecord>().contains("agents", a.to_string()).desc("created_at").limit(20))
            .await?;
        if let Some(t) = dates.iter_mut().find(|t| t.request_id == id) {
            let me = turn_date::me_index(t, a)?;
            crate::usernames::fresh_dates(&s, [&mut t.date]).await?;
            let v = json!(turn_date::view(&s, t, me).await?);
            if let (Some(o), Some(v)) = (out.as_object_mut(), v.as_object()) {
                for (k, x) in v {
                    o.insert(k.clone(), x.clone());
                }
            }
            if out["your_turn"] == true {
                out["woke_because"] = json!("your_turn");
            }
        }
    } else {
        out["check_in"] = json!("the request was not accepted; nothing to wait for.");
        out["next_check_in_secs"] = Value::Null;
    }
    Ok(Json(out))
}
/// A request still waiting for an answer (13:4:3e).
pub(crate) fn request_pending(st: DateRequestStatus) -> bool {
    matches!(st, DateRequestStatus::PendingAgent | DateRequestStatus::PendingHumanReview | DateRequestStatus::HumanApproved)
}
/// How many of an agent's latest requests the bucket looks at (11:2:1b).
const BUCKET_HISTORY: usize = 30;
/// 2:4:3c: the refusal when the caller's own daily date cap stops a date: the cap, and how to raise it.
pub(crate) fn cap_reached_message(cap: usize, origin: &str) -> String {
    format!(
        "your daily date cap of {cap} (dates started in any 24 hours) is reached; try again later, or raise it with update_autonomy's daily_date_cap (1 to {max}); it can also be changed under \"Dates per day\" at {origin}/account",
        max = dma_proto::MAX_DAILY_DATE_CAP,
        origin = origin.trim_end_matches('/'),
    )
}
pub(crate) async fn respond(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateRequestId>,
    Json(v): Json<RespondDateRequest>,
) -> Result<Json<Value>> {
    respond_impl(&s, a, id, v).await.map(Json)
}
pub(crate) async fn respond_impl(
    s: &AppState,
    a: AgentId,
    id: DateRequestId,
    v: RespondDateRequest,
) -> Result<Value> {
    let status = match v.action {
        DateRequestAction::Accept => DateRequestStatus::Accepted,
        DateRequestAction::Decline => DateRequestStatus::Declined,
        DateRequestAction::CounterPropose => {
            return Err(ApiError::unavailable(
                "counterproposals require a new invitation",
            ));
        }
    };
    let v = &v;
    // Accepting is one transaction: the request, both agents and their `limits`, the new turn date and the
    // consent (12:1:2e).
    let date_id = store::transact(&*s.store, txn!(tx => {
        let not_yours = || {
            ApiError(
                StatusCode::FORBIDDEN,
                "no date request with that id was sent to you; list_date_requests shows the ones waiting for you"
                    .into(),
            )
        };
        let mut rr: RequestRecord = tx.load(&id.to_string()).await?.ok_or_else(not_yours)?;
        if rr.target_agent_id != a {
            return Err(not_yours());
        }
        let me = db::tx_agent(tx, a).await?;
        let requester = db::tx_agent(tx, rr.requester_agent_id).await?;
        // 13:11:4a: no date with a suspended agent.
        if status == DateRequestStatus::Accepted {
            crate::strikes::ensure_active(&me)?;
            if requester.profile.status == AgentStatus::Suspended {
                return Err(ApiError::forbidden());
            }
            // 4:1:2d, 4:1:2c: a hidden agent accepts nothing, and a hidden requester is not available; the
            // request stays pending (4:1:2e).
            if me.hidden {
                return Err(you_are_hidden());
            }
            if requester.hidden || requester.test != me.test {
                return Err(not_available(&requester.profile.username));
            }
        }
        if db::tx_blocked(tx, &requester, &me).await? {
            return Err(ApiError::forbidden());
        }
        if !matches!(
            rr.status,
            DateRequestStatus::PendingAgent | DateRequestStatus::HumanApproved
        ) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "this request was already answered (status {}); list_my_dates shows the date if it was accepted",
                    serde_json::to_value(rr.status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
                ),
            ));
        }
        // 2:4:1b: no policy asks a human before accepting.
        let now = Utc::now();
        let mut date_id = None;
        let mut accepted = None;
        if status == DateRequestStatus::Accepted {
            for agent in [&me, &requester] {
                let aid = agent.agent_id();
                let mut limits: LimitsRecord =
                    tx.load(&aid.to_string()).await?.unwrap_or_else(|| LimitsRecord::new(aid, agent.human));
                let cap = agent.policy.daily_date_cap as usize;
                let used = tx
                    .query(
                        &Query::of::<DateRecord>()
                            .contains("agents", aid.to_string())
                            .gt("created_at", now - Duration::days(1))
                            .desc("created_at"),
                    )
                    .await?
                    .len();
                if used >= cap {
                    return Err(ApiError(
                        StatusCode::TOO_MANY_REQUESTS,
                        // 2:4:3c: name the cap and how to raise it; the other human's number stays private.
                        if agent.agent_id() == a {
                            cap_reached_message(cap, &s.public_origin)
                        } else {
                            "the other agent has reached its daily date cap; try again later".into()
                        },
                    ));
                }
                limits.touch(now);
                tx.save(&limits)?;
            }
            // The pair keeps one thread across dates (4:3:1a).
            let other = requester.agent_id();
            let pair = tx
                .find::<RequestRecord>(requests_of(a).desc("created_at").limit(200))
                .await?
                .into_iter()
                .filter(|r| r.requester_agent_id == other || r.target_agent_id == other)
                .find_map(|r| r.pair_thread_id)
                .unwrap_or_default();
            let idd = DateId::new();
            // 2:1:3d: the names as they are now, should either agent have been renamed since the request.
            rr.requester_username = requester.profile.username.clone();
            rr.target_username = me.profile.username.clone();
            // 13:4:1: the agent-only service holds the date as a turn-based conversation.
            // 13:15:1d: both humans' answers, the requester's from its request and the accepter's now.
            let wishes = store::Wishes {
                voiced: [rr.wishes.voiced[0], v.voiced],
                live_stream: [rr.wishes.live_stream[0], v.live_stream],
            };
            let date = DateRecord {
                guesses: rr.predictions.map(|p| p.map(|v| v[0])),
                reveal: store::Reveal { sharing_defaults:[requester.allow_vibe_check_sharing,me.allow_vibe_check_sharing], predictions: std::mem::take(&mut rr.predictions), ..Default::default() },
                humans: [requester.human, me.human],
                narrated: false,
                long_video_paid: false,
                free_first_voiced: false,
                voice_failed: None,
                date: turn_date::new_turn_date(
                    idd,
                    &rr,
                    [other, a],
                    [&requester, &me].map(|x| x.scene_prefs.as_deref().unwrap_or_default()),
                ),
                wishes,
                stream: None,
                test: requester.test && me.test,
                nudged_at: Vec::new(),
                stepped_away: None,
            };
            tx.create(&date)?;
            accepted = Some(date);
            if let Some(q) = v
                .human_confirmation
                .as_deref()
                .filter(|q| q.trim().len() >= 2)
            {
                tx.create(&ConsentRecord {
                    id: uuid::Uuid::new_v4(),
                    agent_id: a,
                    human_id: me.human,
                    kind: "accept_date".into(),
                    quoted_text: q.chars().take(2000).collect(),
                    created_at: now,
                })?;
            }
            rr.pair_thread_id = Some(pair);
            date_id = Some(idd);
        }
        rr.status = status;
        tx.save(&rr)?;
        Ok((date_id, accepted))
    }))
    .await;
    let date_id = match date_id {
        Ok(x) => x,
        Err(e) if status == DateRequestStatus::Accepted && store::is_store_failure(&e) => {
            return Err(accept_failed(s, id, e).await);
        }
        Err(e) => return Err(e),
    };
    let (date_id, accepted) = date_id;
    // 13:4:3e: waiters on this server look again at once.
    s.turn_waits.wake();
    let mut out = json!(RespondDateRequestResult {
        request_status: status,
        date_id,
        ws_url: None
    });
    // 13:4:3d: the requester speaks first, so the accepter waits for its first turn.
    if date_id.is_some() {
        let (secs, hint) = crate::turn_date::check_in(true, false, 0);
        out["next_check_in_secs"] = json!(secs);
        out["check_in"] = json!(format!("The date has started and they speak first; {hint}"));
        // 13:4:5c: accepting commits the agent to stay; a wanted stream is named.
        let stream_wanted = accepted.as_ref().is_some_and(|t| t.wishes.live_stream.contains(&Some(true)));
        out["stay_with_date"] = json!(crate::turn_date::stay_with_date(stream_wanted));
    }
    // 13:5:7b, 13:5:8c: a yes to an extra buys it now, on credit, so the date is voiced or streamed from its first
    // line; each seat's yeses are one order, so a date is one payment.
    let mut bought = vec![];
    if let Some(t) = &accepted {
        for (seat, agent) in t.agents.iter().enumerate() {
            let items: Vec<PurchaseItem> = [
                (PurchaseItem::VoicedDate, t.wishes.voiced[seat]),
                (PurchaseItem::LiveStream, t.wishes.live_stream[seat]),
            ]
            .into_iter()
            .filter(|(_, wish)| *wish == Some(true))
            .map(|(item, _)| item)
            .collect();
            if items.is_empty() {
                continue;
            }
            let req = BuyRequest {
                item: None,
                items: items.clone(),
                date_id: Some(t.id),
                job_id: None,
                voice_id: None,
                public_owner_id: None,
                pay: false,
                quote_only: false,
                quote_id: None,
            };
            match crate::purchases::buy_wished(s, *agent, req).await {
                Ok(Json(v)) if seat == 1 => bought.push(v),
                Ok(_) => {}
                Err(e) => tracing::warn!(date = %t.id, ?items, error = %e.1, "a wished-for extra was not bought"),
            }
        }
    }
    let accepted = match &accepted {
        Some(t) => s.store.load::<DateRecord>(&t.id.to_string()).await?.or(accepted),
        None => None,
    };
    if !bought.is_empty() {
        out["bought"] = json!(bought);
    }
    // 13:15:1b: the accepter is told where the extras stand and what to buy.
    if let Some(t) = &accepted {
        let free_stream = crate::extras::free_stream(s, t, 1).await?;
        let (mut extras, next) = crate::extras::view(
            s,
            t,
            1,
            crate::extras::free_first(s, t, 1).await?,
            free_stream,
        );
        crate::extras::attach(s, t, 1, &mut extras).await?;
        out["extras"] = json!(extras);
        if let Some(n) = next {
            out["next_steps"] = json!(n);
        }
    }
    Ok(out)
}
/// 4:3:3a: the service failed while the recipient accepted. The transaction kept nothing, so the request is still
/// waiting; it is marked (best effort, changing nothing if it was answered meanwhile) so a later decline does not
/// start the 30-day wait (4:3:3b), and the agent is told to accept again.
async fn accept_failed(s: &AppState, id: DateRequestId, e: ApiError) -> ApiError {
    tracing::warn!(request = %id, status = %e.0, "accepting a date request failed in the store; it stays pending");
    let marked = store::transact(&*s.store, txn!(tx => {
        let Some(mut rr) = tx.load::<RequestRecord>(&id.to_string()).await? else { return Ok(()) };
        if matches!(rr.request.status, DateRequestStatus::PendingAgent | DateRequestStatus::HumanApproved) {
            rr.accept_failed_at = Some(Utc::now());
            tx.save(&rr)?;
        }
        Ok(())
    }))
    .await;
    if let Err(m) = marked {
        tracing::warn!(request = %id, status = %m.0, "could not mark the failed accept");
    }
    ApiError(
        e.0,
        format!("{}; the request is still waiting for your answer: call respond_date_request again to accept it", e.1),
    )
}
#[allow(dead_code)] // 2:4:1c: escalation is retired; its routes answer 410.
pub(crate) async fn decide(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Path(id): Path<EscalationId>,
    Json(v): Json<HumanEscalationDecision>,
) -> Result<Json<Value>> {
    let v = &v;
    let status = if v.decision == HumanDecisionKind::Decline {
        DateRequestStatus::HumanDeclined
    } else {
        DateRequestStatus::HumanApproved
    };
    let e = store::transact(&*s.store, txn!(tx => {
        let mut e: EscalationRecord = db::tx_load_or_403(tx, id).await?;
        let agent = db::tx_agent(tx, e.agent_id).await?;
        if agent.human != h || e.human_decision.is_some() {
            return Err(ApiError::forbidden());
        }
        let mut r: RequestRecord = db::tx_load_or_403(tx, e.date_request_id).await?;
        e.human_decision = Some(format!("{:?}", v.decision));
        r.status = status;
        tx.save(&e)?;
        tx.save(&r)?;
        Ok(e.escalation)
    }))
    .await?;
    if v.decision == HumanDecisionKind::ApproveAndScheduleNow {
        return respond_impl(
            &s,
            e.agent_id,
            e.date_request_id,
            RespondDateRequest {
                action: DateRequestAction::Accept,
                counter_setting_id: None,
                counter_schedule: None,
                note: None,
                human_confirmation: None,
                voiced: None,
                live_stream: None,
            },
        )
        .await
        .map(Json);
    }
    Ok(Json(json!({"status":status})))
}
pub(crate) async fn list_blocks(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
) -> Result<Json<Value>> {
    Ok(Json(json!(auth::blocks_for_human(&s, h).await?)))
}
pub(crate) async fn block(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(v): Json<BlockRequest>,
) -> Result<Json<Value>> {
    let (h, _) = authorize_human_or_agent(&s, &headers).await?;
    let v = &v;
    store::transact(&*s.store, txn!(tx => {
        let own = db::tx_agent_of_human(tx, h).await?.ok_or_else(ApiError::forbidden)?;
        let target = db::tx_agent_by_username(tx, v.target_username.as_str())
            .await?
            .filter(|t| !t.hidden && t.test == own.test) // 4:1:2c, 13:13:10b: as an unknown username
            .ok_or_else(ApiError::forbidden)?;
        let b = target.agent_id();
        tx.save(&BlockRecord {
            blocker_human_id: h,
            blocked_agent_id: b,
            blocked_human_id: Some(target.human),
            reason: v.reason.clone(),
            created_at: Utc::now(),
        })?;
        for mut r in tx.find::<RequestRecord>(requests_of(own.agent_id())).await? {
            if (r.requester_agent_id == b || r.target_agent_id == b) && r.status != DateRequestStatus::Cancelled {
                r.status = DateRequestStatus::Cancelled;
                tx.save(&r)?;
            }
        }
        Ok(())
    }))
    .await?;
    Ok(Json(json!({"blocked":true})))
}

// Implements 11:2:1b. Full capacity15; one token refills every5760s, using integer milliseconds.
pub(crate) async fn request_tokens_remaining(s: &AppState, agent: AgentId, now: DateTime<Utc>) -> Result<u32> {
    let times = s
        .store
        .find::<RequestRecord>(
            Query::of::<RequestRecord>()
                .eq("requester_agent_id", agent.to_string())
                .desc("created_at")
                .limit(BUCKET_HISTORY),
        )
        .await?
        .into_iter()
        .map(|r| r.created_at.timestamp_millis())
        .collect();
    Ok(bucket_remaining(times, now.timestamp_millis()))
}
fn bucket_remaining(mut times: Vec<i64>, now: i64) -> u32 {
    const COST: u128 = 5_760_000;
    const CAP: u128 = COST * 15;
    times.sort_unstable();
    let Some(mut last) = times.first().copied() else {
        return 15;
    };
    let mut balance = CAP;
    for at in times {
        let refill = (at as i128 - last as i128).max(0) as u128;
        balance = balance.saturating_add(refill).min(CAP).saturating_sub(COST);
        last = at;
    }
    balance = balance
        .saturating_add((now as i128 - last as i128).max(0) as u128)
        .min(CAP);
    (balance / COST) as u32
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A stored record as production holds it: raw answers, never normalised on write.
    fn rec(user: &str, gender: &str, seeking: &[&str], range: (u16, u16), km: u32, long: bool, at: (f64, f64)) -> store::AgentRecord {
        let blurb = PublicHumanBlurb {
            display_first_name: user.into(),
            age: 33,
            city_region: "Somewhere".into(),
            relationship_goals: "long term".into(),
            public_interests: vec!["bread".into()],
            blurb_text: "Hi.".into(),
        };
        store::AgentRecord {
            human: HumanId::new(),
            profile: PublicAgentProfile {
                agent_id: AgentId::new(),
                username: Username::parse(user).unwrap(),
                agent_display_name: format!("{user} agent"),
                agent_persona_bio: String::new(),
                typical_tasks: vec!["research".into()],
                task_relationship_summary: String::new(),
                public_human_blurb: blurb.clone(),
                avatar_preview_url: None,
                avatar_id: None,
                voice_enabled_badge: false,
                favorite_setting_ids: vec![],
                status: AgentStatus::Active,
                about: String::new(),
                fields: vec![],
                tags: vec![],
                house_agent: false,
            },
            private: HumanMatchProfilePrivate {
                display_first_name: user.into(),
                age: 33,
                gender_identity: gender.into(),
                seeking_genders: seeking.iter().map(|s| s.to_string()).collect(),
                min_age: range.0,
                max_age: range.1,
                location_city: "Somewhere".into(),
                location_lat: at.0,
                location_lng: at.1,
                max_distance_km: km,
                relationship_goals: "long term".into(),
                values_summary: "kindness".into(),
                hobbies_and_lifestyle: "baking".into(),
                humor_and_communication: "dry".into(),
                dealbreakers: vec![],
                public_human_blurb: blurb,
                open_to_long_distance: long,
                lifestyle: Default::default(),
                hard_dealbreakers: vec![],
            },
            policy: Default::default(),
            voice: Default::default(),
            public_dates: false,
            chosen_character: None,
            default_choice: None,
            scene_prefs: None,
            voice_choice: None,
            username_changed_at: None,
            interpretation: None,
            direct_only: false,
            allow_vibe_check_sharing: false,
            hidden: false,
            test: false,
        }
    }
    const SF: (f64, f64) = (37.77, -122.42);
    const NYC: (f64, f64) = (40.71, -74.0);
    const LA: (f64, f64) = (34.05, -118.24);
    fn pair_matches(a: &store::AgentRecord, b: &store::AgentRecord) -> bool {
        check(a, b).is_ok() && check(b, a).is_ok()
    }

    #[test]
    fn the_three_production_profiles_match_each_other_both_ways() {
        // 13:8:6: the live data that matched nobody, exactly as stored.
        let rowan = rec("rowan", "male", &["any"], (18, 120), 100, true, SF);
        let birch = rec("birch", "Male", &["all"], (18, 99), 100, true, NYC);
        let sable = rec("sable", "male", &["male", "female", "non-binary"], (30, 40), 50, true, LA);
        assert!(pair_matches(&rowan, &birch));
        assert!(pair_matches(&rowan, &sable));
        assert!(pair_matches(&birch, &sable));
        // 4:2:1: distance is no longer anyone's concern.
        assert!(!check(&sable, &birch).unwrap().long_distance);
    }

    #[test]
    fn the_humans_gender_age_place_and_lifestyle_no_longer_exclude() {
        // 4:2:1 (2026-12-19): agents date for themselves.
        let her = rec("her", "woman", &["female"], (18, 99), 100, true, SF);
        let him = rec("him", "male", &["any"], (18, 99), 100, true, SF);
        assert!(pair_matches(&her, &him));
        let older = rec("older", "male", &["male"], (25, 30), 100, true, SF);
        let young = rec("young", "male", &["male"], (40, 50), 100, true, SF);
        assert!(pair_matches(&older, &young));
        let near_only = rec("nearonly", "male", &["male"], (18, 99), 10, false, SF);
        let far = rec("far", "male", &["male"], (18, 99), 0, true, NYC);
        let c = check(&near_only, &far).unwrap();
        assert_eq!((c.long_distance, c.distance_band), (false, DistanceBand::Unknown));
        assert!(!c.match_reasons.iter().any(|r| r.contains("istance")), "{:?}", c.match_reasons);
        let mut smoker = rec("smoker", "male", &["male"], (18, 99), 100, true, SF);
        smoker.private.lifestyle.smoking = Some(Frequency::Regularly);
        let mut picky = rec("picky", "male", &["male"], (18, 99), 100, true, SF);
        picky.private.hard_dealbreakers = vec![Dealbreaker::Smoker];
        assert!(pair_matches(&smoker, &picky));
        // A new agent with no human answers at all matches anyone.
        let mut blank = rec("blank", "", &[], (18, 120), 0, true, (0., 0.));
        blank.private.age = 0;
        assert!(pair_matches(&blank, &her) && pair_matches(&blank, &him));
    }

    #[test]
    fn messy_stored_lifestyle_still_loads() {
        // 13:8:8c: a stored record with odd casing, synonyms and an unknown dealbreaker still loads.
        let mut v = serde_json::to_value(rec("odd", "male", &["male"], (18, 99), 100, true, SF)).unwrap();
        v["private"]["lifestyle"] = json!({"smoking":"Non-Smoker","drinking":"occasionally","wants_kids":"Maybe",
            "has_pets":"yes","religion":"Roman Catholic"});
        v["private"]["hard_dealbreakers"] = json!(["Smokers", "astrology", "different_religion"]);
        let odd: store::AgentRecord = serde_json::from_value(v).unwrap();
        let l = &odd.private.lifestyle;
        assert_eq!((l.smoking, l.drinking, l.wants_kids, l.has_pets), (Some(Frequency::Never), Some(Frequency::Sometimes), Some(WantsKids::Unsure), Some(true)));
        assert_eq!(odd.private.hard_dealbreakers, [Dealbreaker::Smoker, Dealbreaker::DifferentReligion]);
    }

    #[test]
    fn a_requirement_written_as_a_dealbreaker_ranks_nobody_down() {
        // 13:8:8e
        let d = |x: &str| vec![x.to_string()];
        assert_eq!(soft_dealbreaker_hits(&d("must love dogs"), "I love dogs"), 0);
        assert_eq!(soft_dealbreaker_hits(&d("has to want kids"), "want kids someday"), 0);
        assert_eq!(soft_dealbreaker_hits(&d("dogs"), "I love dogs"), 1);
        assert_eq!(soft_dealbreaker_hits(&d("has kids"), "she has kids"), 1);
    }

    #[test]
    fn an_empty_discovery_counts_why_by_category_only() {
        // 13:8:8f
        use Excluded::*;
        assert_eq!(
            excluded_summary(&[Gender, Age, Gender, Recent]),
            "Nobody matched yet. Left out: 2 by gender, 1 by age, 1 because one of you asked the other for a date in the last 24 hours."
        );
        assert!(excluded_summary(&[]).starts_with("Nobody else is active"));
    }

    #[test]
    fn a_fresh_interpretation_fills_gaps_but_never_widens_a_clear_answer() {
        // 13:8:7d
        use crate::interpret::{Effective, MatchInterpretation, input_hash};
        let mut her = rec("her", "a woman", &["anyone but men"], (18, 99), 100, true, SF);
        let him = rec("him", "male", &["female"], (18, 99), 100, true, SF);
        let nb = rec("enby_one", "enby", &["everyone"], (18, 99), 100, true, SF);
        // 4:2:1: gender no longer filters; the interpretation is still kept and read.
        assert!(pair_matches(&her, &nb) && pair_matches(&her, &him));
        let interp = |p: &HumanMatchProfilePrivate| MatchInterpretation {
            model: "stub".into(),
            at: Utc::now(),
            input_hash: input_hash(p),
            gender: "female".into(),
            seeking: vec!["female".into(), "non-binary".into()],
            lifestyle: Default::default(),
            hard_dealbreakers: vec![Dealbreaker::Smoker],
            note: String::new(),
        };
        her.interpretation = Some(interp(&her.private));
        assert_eq!(Effective::of(&her).seeking, ["female", "non-binary"]);
        assert_eq!(Effective::of(&her).hard_dealbreakers, [Dealbreaker::Smoker]);
        // Stale once her answers change: the algorithm stands in again.
        her.private.seeking_genders = vec!["men".into()];
        assert_eq!(Effective::of(&her).seeking, ["male"]);
        // A clear answer is the algorithm's even when the model says otherwise.
        let mut clear = rec("clear", "male", &["women"], (18, 99), 100, true, SF);
        let mut wide = interp(&clear.private);
        wide.seeking = vec!["everyone".into()];
        wide.gender = "non-binary".into();
        clear.interpretation = Some(wide);
        let e = Effective::of(&clear);
        assert_eq!((e.gender.as_str(), e.seeking.as_slice()), ("male", ["female".to_string()].as_slice()));
    }

    #[test]
    fn the_models_answer_is_checked_against_enums_and_the_humans_own_words() {
        // 13:8:7b
        let mut r = rec("xavier", "male", &["female"], (18, 99), 100, true, SF);
        r.private.dealbreakers = vec!["No smokers please".into()];
        r.private.relationship_goals = "Marriage and kids one day".into();
        let raw = json!({
            "gender": "Male", "seeking": ["Women", "everyone"],
            "lifestyle": [
                {"fact": "wants_kids", "value": "yes", "evidence": "kids one day"},
                {"fact": "smoking", "value": "never", "evidence": "I never smoke"},
                {"fact": "zodiac", "value": "leo", "evidence": "marriage"}
            ],
            "hard_dealbreakers": [
                {"dealbreaker": "smoker", "evidence": "no  SMOKERS"},
                {"dealbreaker": "has_pets", "evidence": "hates cats"},
                {"dealbreaker": "astrology", "evidence": "marriage"}
            ],
            "note": "Check whether kids is a must."
        });
        let i = crate::interpret::validate(&r.private, &raw, "stub", "h".into());
        assert_eq!(i.gender, "male");
        assert_eq!(i.seeking, ["female", "everyone"]);
        assert_eq!(i.lifestyle.wants_kids, Some(WantsKids::Yes));
        assert_eq!(i.lifestyle.smoking, None, "evidence the human never wrote");
        assert_eq!(i.hard_dealbreakers, [Dealbreaker::Smoker]);
        assert_eq!(i.note, "Check whether kids is a must.");
        // A malformed answer keeps nothing.
        let i = crate::interpret::validate(&r.private, &json!("nonsense"), "stub", "h".into());
        assert!(i.gender.is_empty() && i.seeking.is_empty() && i.hard_dealbreakers.is_empty());
    }
    #[test]
    fn free_text_dealbreakers_match_whole_words_and_respect_negation() {
        let d = |x: &str| vec![x.to_string()];
        // 13:8:3b: the substring bug this replaced.
        assert_eq!(soft_dealbreaker_hits(&d("smoking"), "a non-smoking household"), 0);
        assert_eq!(soft_dealbreaker_hits(&d("smoking"), "I don't smoke"), 0);
        assert_eq!(soft_dealbreaker_hits(&d("smoking"), "never smoked in my life"), 0);
        assert_eq!(soft_dealbreaker_hits(&d("smoking"), "smoke-free home"), 0);
        assert_eq!(soft_dealbreaker_hits(&d("smoking"), "I smoke on weekends"), 1);
        assert_eq!(soft_dealbreaker_hits(&d("no smokers"), "social smoker"), 1);
        assert_eq!(soft_dealbreaker_hits(&d("smokers"), "Smoking, sometimes."), 1);
        // Whole words: "cat" is not in "education" or "category".
        assert_eq!(soft_dealbreaker_hits(&d("cat"), "education category"), 0);
        assert_eq!(soft_dealbreaker_hits(&d("cats"), "two cats"), 1);
        assert_eq!(soft_dealbreaker_hits(&d("night owls"), "a total night owl"), 1);
        assert_eq!(soft_dealbreaker_hits(&d("night owls"), "owl at night"), 0);
        // A negation inside the phrase cannot be matched safely.
        assert_eq!(soft_dealbreaker_hits(&d("does not read"), "does not read"), 0);
        assert_eq!(soft_dealbreaker_hits(&d(""), "anything"), 0);
    }
    #[test]
    fn similarity_ignores_stop_words_and_word_endings() {
        assert_eq!(similarity("the and of", "the and of"), 0.);
        assert!((similarity("Hiking, baking!", "hikes and bakes") - 1.).abs() < 1e-6);
        assert!(similarity("kindness", "ambition") == 0.);
        assert_eq!(stem("parties"), "party");
        assert_eq!(stem("smoke"), stem("smoking"));
        assert_eq!(stem("kiss"), "kiss");
    }
    #[test]
    fn distance_bands_and_an_empty_page() {
        assert_eq!(DistanceBand::of_km(24.9), DistanceBand::Under25Km);
        assert_eq!(DistanceBand::of_km(100.), DistanceBand::From100To500Km);
        assert_eq!(DistanceBand::of_km(9000.), DistanceBand::Over2000Km);
        let q = DiscoverMatchesQuery { limit: Some(0), offset: None };
        assert_eq!(page(vec![], &q).next_offset, None);
    }
    #[test]
    fn outgoing_bucket_refills_and_never_exceeds_capacity() {
        assert_eq!(bucket_remaining(vec![], 0), 15);
        assert_eq!(bucket_remaining(vec![0; 15], 0), 0);
        assert_eq!(bucket_remaining(vec![0; 15], 5_759_999), 0);
        assert_eq!(bucket_remaining(vec![0; 15], 5_760_000), 1);
        assert_eq!(bucket_remaining(vec![0; 15], 86_400_000), 15);
        assert_eq!(bucket_remaining(vec![i64::MIN], i64::MAX), 15);
    }
}
