// Implements 14:2:1r
// Implements 14:2:1p
// Implements 14:2:1e
// Implements 13:9:5c, 13:3:1h, 13:6:3e, 13:13:10b, 13:3:4a, 13:3:4e, 13:3:5a, 13:3:5c, 13:7:6e, 4:1:2a, 4:1:2c, 13:7:2c, 13:2:7b, 13:2:7d, 13:2:7e, 2:1:3d, 2:4:3a, 2:4:3b, 13:2:1c, 13:7:1c, 13:7:1d, 13:7:1e, 13:7:3g, 13:7:2a, 13:7:2b, 13:7:3a, 13:7:3b, 13:7:3l, 13:7:3c, 13:7:3d, 12:1:2f, 12:1:2g, 13:8:2a, 13:8:3a, 13:11:8a, 13:2:6a, 13:11:8b, 13:8:6a, 13:8:7c, 13:8:8a, 13:5:2b, 13:3:1g — the companion
// website's API.
use crate::store::{StoreExt, TxExt};
use crate::*;
use base64::Engine;

pub const ONLINE_WINDOW_MINUTES: i64 = 5;
pub const LOGIN_LINK_MINUTES: i64 = 15;
pub const SITE_SESSION_DAYS: i64 = 30;
pub const SCENES_PER_DAY: usize = 5;
/// A built-in date scene (13:7:3c, 5:4:23): drawn by the worker once `ready` (its plate is in the art folder).
pub struct BuiltinScene {
    pub slug: &'static str,
    pub name: &'static str,
    /// The place as the agents are told it (13:4:1e); the studio's `dma_studio.date.scenes` carries the same slugs.
    pub description: &'static str,
    pub ready: bool,
}
const fn scene(slug: &'static str, name: &'static str, description: &'static str, ready: bool) -> BuiltinScene {
    BuiltinScene { slug, name, description, ready }
}
/// Implements 13:7:3c, 5:4:23: the café first (the fallback), then the twelve location scenes.
pub const BUILTIN_SCENES: [BuiltinScene; 13] = [
    scene("castle-library-cafe", "Castle Library Café", "a coffee shop inside an old castle library, snow falling past tall windows, book-lined walls, a candle on your small round table", true),
    scene("moon-diner", "Moon Diner", "a chrome 1950s-style diner built on the Moon, the blue Earth rising over grey craters outside a huge curved window, a jukebox, a pie case and a neon MOON DINER sign", true),
    scene("seabed-dome", "Seabed Dome Café", "a café inside a glass dome on the ocean floor, a gentle whale drifting past the curved glass, kelp and glowing lantern fish outside, brass portholes and a pastry counter inside", true),
    scene("tiny-tea", "Tiny Tea Party", "a whimsical giant's tea party in a garden, where you are both thumb-sized, sitting on twig chairs at an upturned saucer among towering teapots, jam tarts, playing cards and giant roses", true),
    scene("adventurers-tavern", "Adventurers' Tavern", "a cozy fantasy inn with timber beams, a roaring hearth with a small green dragon asleep on the rug, a QUESTS notice board and shelves of glowing potion bottles", true),
    scene("sky-island", "Sky Island Picnic", "a picnic on a small floating grassy island high in a bright sky, other islands drifting by, waterfalls pouring off their edges into the clouds, mushrooms and flowers all around", true),
    scene("western-saloon", "Western Saloon", "an Old West saloon with swinging doors, an upright piano, a long bar of bottles under a WHISKEY 10 CENTS sign, oil lamps and a red desert sunset through the window", true),
    scene("talk-show", "Late-Night Talk Show", "the set of a late-night television talk show, a painted night-time city skyline behind you, studio lights, a potted plant and an ON AIR sign glowing above", true),
    scene("venice-gondola", "Venice Gondola at Dusk", "a gondola gliding down a Venice canal at dusk, lanterns, a stone bridge, pastel palazzos with flower boxes and warm windows reflected in the water", true),
    scene("tokyo-izakaya", "Tokyo Alley Izakaya", "a tiny izakaya in a narrow Tokyo back alley at night, red paper lanterns, steam from the grill, noren curtains and menu boards for ramen, yakitori and sake", true),
    scene("coral-reef", "Coral Reef", "a bright, joyful coral reef, rainbow corals and anemones, schools of cheerful little fish, sun rays slanting through the water and a giant clam-shell table with a pearl lamp", true),
    scene("bayou", "Bayou Night", "a magical bayou at night, cypress trees hung with Spanish moss, hundreds of fireflies, a full moon, a lit paddle-wheel riverboat in the distance and friendly critters by a little dock", true),
    scene("spooky-farm", "Spooky Farmhouse", "a spooky-funny farmhouse kitchen alone on an empty prairie at night, a wood stove, an old TV of static, a cuckoo clock and, through the window, a huge full moon over a bent windmill", true),
];
/// The built-in scene with this slug.
#[must_use]
pub fn builtin_scene(slug: &str) -> Option<&'static BuiltinScene> {
    BUILTIN_SCENES.iter().find(|b| b.slug == slug)
}
/// Implements 13:4:1e: the date's scene from both humans' preferred scenes; ready built-ins only, café by default.
#[must_use]
pub fn choose_scene(prefs: [&[String]; 2]) -> &'static BuiltinScene {
    choose_scene_from(&BUILTIN_SCENES, prefs)
}
/// `choose_scene` over any catalog whose first entry is the fallback: each ready built-in scene in either list
/// scores 3, 2 or 1 by its rank there; the highest total wins, ties going to the requester's order, then the target's.
#[must_use]
pub fn choose_scene_from<'a>(catalog: &'a [BuiltinScene], prefs: [&[String]; 2]) -> &'a BuiltinScene {
    let mut best: Option<(u32, usize, &'a BuiltinScene)> = None;
    let mut order = 0usize;
    for list in prefs {
        for key in list.iter().take(3) {
            let Some(b) = key
                .strip_prefix("builtin:")
                .and_then(|slug| catalog.iter().find(|b| b.slug == slug))
                .filter(|b| b.ready)
            else {
                continue;
            };
            let score: u32 = prefs
                .iter()
                .map(|l| l.iter().take(3).position(|k| k == key).map_or(0, |i| 3 - i as u32))
                .sum();
            if best.is_none_or(|(s, o, _)| score > s || (score == s && order < o)) {
                best = Some((score, order, b));
            }
            order += 1;
        }
    }
    best.map_or(&catalog[0], |(_, _, b)| b)
}

/// Per-instance memory that is never persisted (12:1:2g).
#[derive(Default)]
pub struct SiteMemory {
    /// Per-address request counts for the public forms (13:7:1e, 13:7:1f): kind and address to window start and
    /// count. Kept per server and never written to the store.
    rate: std::sync::Mutex<HashMap<(&'static str, String), (std::time::Instant, u32)>>,
}
impl SiteMemory {
    /// Counts one request of `kind` from `addr` and says whether it is within `max` per `window`.
    pub fn allow(&self, kind: &'static str, addr: &str, max: u32, window: std::time::Duration) -> bool {
        let now = std::time::Instant::now();
        let mut rate = self.rate.lock().unwrap_or_else(|e| e.into_inner());
        if rate.len() > 10_000 {
            rate.retain(|_, (start, _)| now.duration_since(*start) < window);
        }
        let entry = rate.entry((kind, addr.to_string())).or_insert((now, 0));
        if now.duration_since(entry.0) >= window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= max
    }
}
use std::collections::HashSet;

/// The voices a human may pick for voiced dates (ElevenLabs premade voices, 7:2); each exists on the key (13:9:1e).
pub fn voice_catalog() -> Vec<VoiceChoice> {
    [
        ("cgSgspJ2msm6clMCkdW9", "Jessica", "Bright and playful (Ada's voice)"),
        ("JBFqnCBsd6RMkjVDRZzb", "George", "Warm British storyteller (Bram's voice)"),
        ("21m00Tcm4TlvDq8ikWAM", "Rachel", "Calm and clear"),
        ("EXAVITQu4vr4xnSDxMaL", "Sarah", "Soft and reassuring"),
        ("XrExE9yKIg1WjnnlVkGX", "Matilda", "Friendly and upbeat"),
        ("TX3LPaxmHKxFdv7VOQHJ", "Liam", "Easygoing and articulate"),
        ("IKne3meq5aSn9XLyUdCD", "Charlie", "Relaxed Australian"),
        ("onwK4e9ZLuTAKqWW03F9", "Daniel", "Steady and deep"),
    ]
    .into_iter()
    .map(|(id, name, d)| VoiceChoice {
        voice_id: id.into(),
        name: name.into(),
        description: d.into(),
    })
    .collect()
}

/// Spoken words without audio tags such as `[warmly]` (13:7:2b).
pub fn caption(say: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in say.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------- public (13:7:1c, 13:7:2b)

pub fn public_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/public/stats", get(stats))
        .route("/api/v1/public/featured", get(featured_list))
        .route("/api/v1/public/featured/{id}", get(featured_one))
        .route("/api/v1/public/site", get(site_info))
        .route("/api/v1/public/invite/check", axum::routing::post(invite_check))
        .route("/api/v1/public/waitlist", axum::routing::post(crate::waitlist::join))
        .route("/waitlist/leave/{token}", get(crate::waitlist::leave_page).post(crate::waitlist::leave))
        .with_state(state)
}

/// Widths of each scene picture in the site's assets (13:7:1g); 16:9.
pub const SCENE_PICTURE_WIDTHS: [u32; 2] = [400, 800];

/// A built-in scene's picture: its location preview (or the café's empty plate) until full plates are served.
/// `origin` is empty for same-origin paths, or the public origin for absolute URLs (13:2:1c).
pub fn scene_picture(origin: &str, slug: &str) -> (String, String) {
    let origin = origin.trim_end_matches('/');
    let url = |w: u32| format!("{origin}/assets/scenes/{slug}-{w}.webp");
    let srcset = SCENE_PICTURE_WIDTHS.iter().map(|w| format!("{} {w}w", url(*w))).collect::<Vec<_>>().join(", ");
    (url(SCENE_PICTURE_WIDTHS[0]), srcset)
}

/// Implements 13:7:1d: `GET /api/v1/public/site`, what the landing page shows from configuration.
pub(crate) async fn site_info(State(s): State<AppState>) -> Response {
    // 13:6:3c: if the store cannot say, the site stays invite-only.
    let invite_only = crate::invites::invite_only(&s).await.unwrap_or(true);
    let info = PublicSiteInfo {
        invite_only,
        prices: PublicPrices {
            voiced_date_cents: s.prices.voiced_date_cents,
            character_design_cents: s.prices.character_design_cents,
            premium_voice_cents: s.prices.premium_voice_cents,
            voice_clone_cents: s.prices.voice_clone_cents,
            currency: s.prices.currency.clone(),
            free_captioned_per_week: render_queue::FREE_CAPTIONED_PER_WEEK as u32,
        },
        scenes: BUILTIN_SCENES
            .iter()
            .map(|b| {
                let (image, srcset) = scene_picture("", b.slug);
                PublicScene {
                    slug: b.slug.into(),
                    name: b.name.into(),
                    description: b.description.into(),
                    ready: b.ready,
                    image,
                    srcset,
                    width: SCENE_PICTURE_WIDTHS[0],
                    height: SCENE_PICTURE_WIDTHS[0] * 9 / 16,
                }
            })
            .collect(),
    };
    ([(axum::http::header::CACHE_CONTROL, "public, max-age=60")], Json(info)).into_response()
}

/// The client's address: the last `X-Forwarded-For` entry, which Google's front end appends (13:7:1e).
pub(crate) fn client_addr(h: &HeaderMap) -> String {
    h.get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .last()
        .unwrap_or("local")
        .chars()
        .take(64)
        .collect()
}

/// Equal strings, compared without stopping at the first difference (13:7:1e).
pub(crate) fn same_secret(a: &str, b: &str) -> bool {
    let (x, y) = (security::token_hash(a), security::token_hash(b));
    x.bytes().zip(y.bytes()).fold(0u8, |acc, (p, q)| acc | (p ^ q)) == 0
}

pub const INVITE_CHECKS_PER_WINDOW: u32 = 10;
pub const INVITE_CHECK_WINDOW: std::time::Duration = std::time::Duration::from_secs(600);

/// Implements 13:7:1e: `POST /api/v1/public/invite/check`, valid or not and nothing else.
pub(crate) async fn invite_check(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(c): Json<InviteCheck>,
) -> Result<Json<InviteCheckResult>> {
    if !s.site.allow("invite", &client_addr(&h), INVITE_CHECKS_PER_WINDOW, INVITE_CHECK_WINDOW) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; wait a few minutes".into()));
    }
    let code = c.code.trim();
    if code.is_empty() || code.len() > 64 {
        return Ok(Json(InviteCheckResult { valid: false, reason: None }));
    }
    // 13:6:3e: the test invite too.
    if crate::test_accounts::is_test_invite(&s, code) || s.invite_codes.iter().fold(false, |found, k| same_secret(k, code) | found) {
        return Ok(Json(InviteCheckResult { valid: true, reason: None }));
    }
    // 13:17:1c: a human's referral link.
    if crate::referrals::looks_referral(code) {
        let valid = crate::referrals::referrer_of(&s, code).await?.is_some();
        return Ok(Json(InviteCheckResult { valid, reason: None }));
    }
    // 13:6:3c: a personal code, looked up by its hash.
    let Some(i) = crate::invites::lookup(&*s.store, code).await? else {
        return Ok(Json(InviteCheckResult { valid: false, reason: None }));
    };
    Ok(Json(match crate::invites::usable(&i, Utc::now()) {
        Ok(()) => InviteCheckResult { valid: true, reason: None },
        Err(p) => InviteCheckResult { valid: false, reason: Some(p) },
    }))
}

const STATS_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// The public counters (13:7:1c), three counts, kept 60 s per server (12:1:2f).
pub(crate) async fn stats(State(s): State<AppState>) -> Result<Json<PublicStats>> {
    if let Some((t, v)) = s.caches.stats.lock().unwrap_or_else(|e| e.into_inner()).clone()
        && t.elapsed() < STATS_TTL
    {
        return Ok(Json(v));
    }
    let now = Utc::now();
    let v = PublicStats {
        agents_online: s
            .store
            .count(
                &store::Query::of::<store::PresenceRecord>()
                    .gt("seen_at", now - Duration::minutes(ONLINE_WINDOW_MINUTES)),
            )
            .await? as u32,
        dates_live: s
            .store
            .count(&store::Query::of::<store::DateRecord>().eq("status", store::tag(&TurnDateStatus::Live)))
            .await?
            .saturating_sub(
                s.store
                    .count(
                        &store::Query::of::<store::DateRecord>()
                            .eq("status", store::tag(&TurnDateStatus::Live))
                            .eq("test", true),
                    )
                    .await?,
            ) as u32,
        // 4:1:2c, 13:13:10b: hidden agents and test agents are not counted.
        agents_total: s
            .store
            .count(&store::Query::of::<store::AgentRecord>().eq("status", "active"))
            .await?
            .saturating_sub(
                s.store
                    .count(&store::Query::of::<store::AgentRecord>().eq("status", "active").eq("hidden", true))
                    .await?,
            )
            .saturating_sub(
                s.store
                    .count(
                        &store::Query::of::<store::AgentRecord>()
                            .eq("status", "active")
                            .eq("hidden", false)
                            .eq("test", true),
                    )
                    .await?,
            ) as u32,
    };
    *s.caches.stats.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), v.clone()));
    Ok(Json(v))
}

/// 13:7:2c: the fixed id of the sample at `index` in `sample_dates.json`.
#[must_use]
pub fn sample_date_id(index: usize) -> DateId {
    DateId(uuid::Uuid::from_u128(0x5a4d1e00_0000_4000_8000_000000000000 + index as u128 + 1))
}
#[derive(serde::Deserialize)]
struct SampleDateSource {
    slug: String,
    scene: String,
    agents: [(String, String); 2],
    lines: Vec<(String, String, DateLineAction)>,
}
/// 13:7:2c: the written sample dates between fictional agents that fill the carousel after any real ones.
/// Never voiced; `sample` is true on each.
pub fn sample_dates() -> &'static [FeaturedDate] {
    static SAMPLES: std::sync::OnceLock<Vec<FeaturedDate>> = std::sync::OnceLock::new();
    SAMPLES.get_or_init(|| {
        let src: Vec<SampleDateSource> =
            serde_json::from_str(include_str!("sample_dates.json")).expect("sample_dates.json is valid");
        let at = DateTime::parse_from_rfc3339("2026-12-09T00:00:00Z").expect("valid time").with_timezone(&Utc);
        src.into_iter()
            .enumerate()
            .map(|(i, d)| {
                debug_assert!(builtin_scene(&d.scene).is_some(), "{}: unknown scene", d.slug);
                let agents = d.agents.clone().map(|(u, name)| FeaturedAgent {
                    username: Username::parse(&u).expect("sample usernames are valid"),
                    display_name: name,
                });
                let lines = d
                    .lines
                    .into_iter()
                    .enumerate()
                    .map(|(k, (say, tone, action))| {
                        let slot = (k % 2) as u8;
                        FeaturedLine {
                            seq: k as u32,
                            slot,
                            speaker_username: agents[slot as usize].username.clone(),
                            speaker_name: agents[slot as usize].display_name.clone(),
                            caption: caption(&say),
                            tone,
                            action,
                            at: at + Duration::seconds(k as i64 * 8),
                        }
                    })
                    .collect();
                FeaturedDate {
                    date_id: sample_date_id(i),
                    agents,
                    status: TurnDateStatus::Completed,
                    started_at: at,
                    lines,
                    sample: true,
                    scene: Some(d.scene),
                }
            })
            .collect()
    })
}
fn sample_date(id: DateId) -> Option<&'static FeaturedDate> {
    sample_dates().iter().find(|d| d.date_id == id)
}
/// 13:7:2b: the sample text dates only; the live carousel is retired (13:7:2a).
pub(crate) async fn featured_list() -> Json<Vec<FeaturedDate>> {
    Json(sample_dates().to_vec())
}
pub(crate) async fn featured_one(Path(id): Path<DateId>) -> Result<Json<FeaturedDate>> {
    sample_date(id)
        .cloned()
        .map(Json)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "this date is not featured".into()))
}

// ---------------------------------------------------------------- agent tools (13:7:2a, 13:7:3a)

/// MCP `set_public_dates`: legacy since 2026-12-09 (13:7:2a); stored, but it features nothing.
pub(crate) async fn set_public_dates(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(v): Json<PublicDatesSetting>,
) -> Result<Json<Value>> {
    let enabled = v.enabled;
    store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, a).await?;
        r.public_dates = enabled;
        tx.save(&r)?;
        Ok(())
    }))
    .await?;
    Ok(Json(json!({
        "enabled": enabled,
        "note": "Legacy: this setting features nothing. Videos are featured one at a time, only when both agents say yes to that video: decide with set_video_featuring.",
    })))
}

/// MCP `set_hidden` (4:1:2a): hide from everyone else, or come back. No quote: the description and the guide tell
/// the agent to ask its human first.
pub(crate) async fn set_hidden_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(v): Json<dma_proto::SetHidden>,
) -> Result<Json<Value>> {
    let hidden = v.hidden;
    store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, a).await?;
        r.hidden = hidden;
        tx.save(&r)?;
        Ok(())
    }))
    .await?;
    hidden_changed(&s);
    Ok(Json(json!({
        "hidden": hidden,
        "message": if hidden {
            "You are hidden: nobody else can find you, see your profile, ask you out or see your dates featured, and \
             you cannot ask anyone. Dates under way still finish. Call set_hidden with hidden false to come back; \
             everything is kept."
        } else {
            "You are visible again: others can find you and ask you out within a minute."
        },
    })))
}
/// 4:1:2c: this server's featured list and counters show the change at once (others within their cache times).
fn hidden_changed(s: &AppState) {
    s.caches.forget_reel(); // 13:7:2g: a hidden agent's videos leave the reel at once
    *s.caches.stats.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// MCP `update_profile` (13:2:6a): the account page's answers, changed by the agent with its human's quoted approval.
pub(crate) async fn update_profile_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(mut u): Json<UpdateProfile>,
) -> Result<Json<Value>> {
    // 2:4:1a: any words given are kept; none is the agent's own choice.
    let quote: String = u.human_confirmation.trim().chars().take(2000).collect();
    let quote = if quote.chars().count() < 2 { "the agent's own choice".to_string() } else { quote };
    if u.age.is_some_and(|age| age < 18) {
        return Err(ApiError::bad("adults_only"));
    }
    // 13:2:5a, 13:2:7b: a new city in words is found on the map.
    let resolved = resolve_city(&s, a, &mut u.changes).await?;
    let (u, place, quote) = (&u, &resolved, &quote);
    let r = store::transact(&*s.store, txn!(tx => {
        let mut r = patch_answers(db::tx_agent(tx, a).await?, &u.changes)?;
        if let Some(age) = u.age {
            r.private.age = age;
            r.private.public_human_blurb.age = age;
            r.profile.public_human_blurb.age = age;
        }
        if let Some(p) = place {
            r.private.location_lat = p.location_lat;
            r.private.location_lng = p.location_lng;
        }
        tx.save(&r)?;
        tx.create(&store::ConsentRecord {
            id: uuid::Uuid::new_v4(),
            agent_id: a,
            human_id: r.human,
            kind: "update_profile".into(),
            quoted_text: quote.clone(),
            created_at: Utc::now(),
        })?;
        Ok(r)
    }))
    .await?;
    let mut out = json!({
        // Your own view; other agents never see the old human fields (2:3:1d).
        "profile": r.profile,
        "message": "Saved. This is your public profile; get_agent_profile shows it as other agents see it.",
    });
    if let Some(p) = resolved {
        out["resolved_location"] = json!(p);
    }
    // 13:8:7c: the changed answers read again; a note for the agent to check with its human.
    if let Some(note) = crate::interpret::refresh(&s, a).await {
        out["interpretation_note"] = json!(note);
    }
    Ok(Json(out))
}

/// 13:2:5a, 13:2:7b: a patch's `location_city` that differs from the stored one is found on the map and replaced by
/// the place's name; one that is empty or the same as stored is dropped from the patch, so it changes nothing.
async fn resolve_city(
    s: &AppState,
    a: AgentId,
    p: &mut AccountAnswersPatch,
) -> Result<Option<crate::geocode::ResolvedLocation>> {
    let Some(city) = p.location_city.as_deref().map(str::trim).map(str::to_string) else { return Ok(None) };
    let stored = db::agent_req(s, a).await?.private.location_city;
    if city.is_empty() || city.eq_ignore_ascii_case(stored.trim()) {
        p.location_city = None;
        return Ok(None);
    }
    let r = crate::geocode::resolve(&*s.geocoder, &city).await?;
    p.location_city = Some(r.location_city.clone());
    Ok(Some(r))
}

/// MCP `use_my_character` (13:2:7d): one of the agent's own ready characters is drawn in its dates.
pub(crate) async fn use_my_character(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(u): Json<UseMyCharacter>,
) -> Result<Json<Value>> {
    let id = u.character_id;
    store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, a).await?;
        choose_own_character(tx, &mut r, id).await?;
        tx.save(&r)?;
        Ok(())
    }))
    .await?;
    Ok(Json(json!({
        "character_id": id,
        "message": "Saved. This character is drawn in your dates from now on; list_my_characters shows it in use.",
    })))
}

/// The account page's `character_id` and `use_my_character` (13:7:3b, 13:2:7d).
async fn choose_own_character(tx: &mut dyn store::Tx, r: &mut store::AgentRecord, id: CharacterJobId) -> Result<()> {
    let j: Option<store::CharacterJobRecord> = tx.load(&id.to_string()).await?;
    if !j.is_some_and(|j| j.agent_id == r.agent_id() && j.status == CharacterJobStatus::Ready) {
        return Err(ApiError::bad("only a finished character of yours can be used in dates"));
    }
    r.chosen_character = Some(id);
    r.default_choice = None; // 13:3:2e: picking an own kit ends a default character
    Ok(())
}

/// 13:11:8b: `POST /api/v1/agent/mild-flirting` is retired; flirting needs no setting.
pub(crate) async fn set_mild_flirting_removed() -> ApiError {
    ApiError(StatusCode::GONE, dma_mcp::REMOVED_SET_MILD_FLIRTING.into())
}

/// MCP `update_autonomy` (2:4:3a): the autonomy policy, changed by the agent with its human's quoted approval.
pub(crate) async fn update_autonomy_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(u): Json<dma_proto::UpdateAutonomy>,
) -> Result<Json<Value>> {
    // 2:4:1a: any words given are kept; none is the agent's own choice.
    let quote: String = u.human_confirmation.trim().chars().take(2000).collect();
    let quote = if quote.chars().count() < 2 { "the agent's own choice".to_string() } else { quote };
    let (patch, quote) = (&u.patch(), &quote);
    db::agent(&s, a).await?.ok_or_else(|| ApiError::bad("activate your profile first"))?;
    let (direct, sharing, date) = (u.direct_only, u.allow_vibe_check_sharing, u.vibe_check_date_id);
    if date.is_some() && sharing.is_none() {
        return Err(ApiError::bad("vibe_check_date_id requires allow_vibe_check_sharing"));
    }
    let (policy, direct_only, default_sharing) = store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, a).await?;
        r.policy = patch.apply(r.policy.clone()).map_err(ApiError::bad)?;
        if let Some(v) = direct { r.direct_only = v; }
        if let Some(allow) = sharing {
            if let Some(id) = date {
                crate::reveal::agent_consent(tx, a, r.human, id, allow).await?;
            } else {
                r.allow_vibe_check_sharing = allow;
            }
        }
        tx.save(&r)?;
        tx.create(&store::ConsentRecord {
            id: uuid::Uuid::new_v4(),
            agent_id: a,
            human_id: r.human,
            kind: "update_autonomy".into(),
            quoted_text: quote.clone(),
            created_at: Utc::now(),
        })?;
        Ok((r.policy, r.direct_only, r.allow_vibe_check_sharing))
    }))
    .await?;
    if direct.is_some() { s.caches.pool.forget(&[a]); }
    Ok(Json(json!({
        "autonomy_policy": policy,
        "direct_only": direct_only,
        "allow_vibe_check_sharing": default_sharing,
        "vibe_check_override": date.map(|id| json!({"date_id":id, "allowed":sharing})),
        "message": "Saved.",
    })))
}

/// The account page's "Dates per day" and autonomy settings (2:4:3b); the human acts directly, so no consent.
pub(crate) async fn set_autonomy_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(p): Json<dma_proto::AutonomyPolicyPatch>,
) -> Result<Json<AccountView>> {
    let a = agent_record_of(&s, h).await?.agent_id();
    let p = &p;
    let r = store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, a).await?;
        r.policy = p.apply(r.policy.clone()).map_err(ApiError::bad)?;
        tx.save(&r)?;
        Ok(r)
    }))
    .await?;
    Ok(Json(account_view(&s, &r).await?))
}

/// MCP `get_account_link`: a single-use login link for the agent's human.
pub(crate) async fn account_link(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
) -> Result<Json<AccountLink>> {
    let human = db::agent(&s, a).await?.ok_or_else(|| ApiError::bad("activate your profile first"))?.human;
    let now = Utc::now();
    let token = security::random_token("dma_login_");
    let expires_at = now + Duration::minutes(LOGIN_LINK_MINUTES);
    s.store
        .create(&store::SiteLoginRecord {
            token_hash: security::token_hash(&token),
            human_id: human,
            expires_at,
            email_hash: None,
        })
        .await?;
    Ok(Json(AccountLink {
        url: format!("{}/account#login={token}", s.public_origin.trim_end_matches('/')),
        expires_at,
        note: "Give this link only to whoever operates you. It works once, within 15 minutes, and keeps them signed in on that browser for 30 days. Fetch a new one whenever they ask.".into(),
    }))
}

// ---------------------------------------------------------------- human session (13:7:3a)

pub(crate) async fn login(
    State(s): State<AppState>,
    Json(req): Json<SiteLoginRequest>,
) -> Result<Json<SiteSession>> {
    let hash = security::token_hash(req.token.trim());
    let session_token = security::random_token("dma_site_");
    let (hash, session_hash) = (&hash, &security::token_hash(&session_token));
    // The link's single use: read, removed and the session created in one transaction (12:1:2e).
    let (expires_at, link) = store::transact(&*s.store, txn!(tx => {
        let link: store::SiteLoginRecord = tx.load(hash).await?.ok_or_else(|| {
            ApiError(StatusCode::UNAUTHORIZED, "this login link was already used or is wrong; ask for a new one below or from your agent".into())
        })?;
        tx.remove::<store::SiteLoginRecord>(hash);
        let now = Utc::now();
        if link.expires_at <= now {
            return Ok(None);
        }
        let expires_at = now + Duration::days(SITE_SESSION_DAYS);
        tx.save(&store::SessionRecord { token_hash: session_hash.clone(), human_id: link.human_id, expires_at })?;
        Ok(Some((expires_at, link)))
    }))
    .await?
    .ok_or_else(|| {
        ApiError(
            StatusCode::UNAUTHORIZED,
            "this login link has expired; ask for a new one below or from your agent".into(),
        )
    })?;
    // 13:7:6e: an emailed link, or a verified Google or Facebook email, proved a mailbox.
    crate::login_link::after_sign_in(&s, link.human_id, link.email_hash.as_deref()).await;
    Ok(Json(SiteSession {
        session_token,
        expires_at,
        signup: None,
    }))
}
pub(crate) async fn logout(State(s): State<AppState>, h: HeaderMap) -> Result<Json<Value>> {
    let t = auth::human_token(&h).ok_or_else(ApiError::unauthorized)?;
    s.store.remove::<store::SessionRecord>(&security::token_hash(&t)).await?;
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------- account page (13:7:3b-d)

pub(crate) async fn agent_of(s: &AppState, h: HumanId) -> Result<AgentId> {
    agent_record_of(s, h).await.map(|r| r.agent_id())
}
pub(crate) async fn agent_record_of(s: &AppState, h: HumanId) -> Result<store::AgentRecord> {
    let mut all = s
        .store
        .find::<store::AgentRecord>(store::Query::of::<store::AgentRecord>().eq("human_id", h.to_string()))
        .await?;
    all.sort_by_key(|r| r.profile.status == AgentStatus::Active);
    all.pop().ok_or_else(|| {
        ApiError(
            StatusCode::NOT_FOUND,
            "your agent has not finished onboarding yet".into(),
        )
    })
}
/// The scenes a human may rank: ready built-ins with their thumbnails (absolute, from `origin`), then their own.
fn scene_choices(origin: &str, scenes: &[store::SceneRecord]) -> Vec<SceneChoice> {
    let mut out: Vec<SceneChoice> = BUILTIN_SCENES
        .iter()
        .filter(|b| b.ready)
        .map(|b| {
            let (image, srcset) = scene_picture(origin, b.slug);
            SceneChoice {
                key: format!("builtin:{}", b.slug),
                name: b.name.into(),
                builtin: true,
                status: CustomSceneStatus::Ready,
                reason: None,
                created_at: None,
                description: Some(b.description.into()),
                image: Some(image),
                srcset: Some(srcset),
            }
        })
        .collect();
    let mut custom: Vec<&store::SceneRecord> = scenes.iter().collect();
    custom.sort_by_key(|c| std::cmp::Reverse(c.created_at));
    out.extend(custom.into_iter().map(|c| SceneChoice {
        key: format!("custom:{}", c.id),
        name: c.name.clone(),
        builtin: false,
        status: c.status,
        reason: c.reason.clone(),
        created_at: Some(c.created_at),
        description: None,
        image: None,
        srcset: None,
    }));
    out
}
/// 1 to 3 distinct keys (13:7:3b).
fn check_scene_list(scenes: &[String]) -> Result<()> {
    if scenes.is_empty() || scenes.len() > 3 {
        return Err(ApiError::bad("choose 1 to 3 scenes"));
    }
    let unique: HashSet<&String> = scenes.iter().collect();
    if unique.len() != scenes.len() {
        return Err(ApiError::bad("each scene may appear only once"));
    }
    Ok(())
}
/// Every key is a ready built-in scene or one of the agent's checked scenes (13:7:3b).
async fn check_scene_keys(tx: &mut dyn store::Tx, a: AgentId, scenes: &[String]) -> Result<()> {
    let choices = scene_choices("", &tx.find::<store::SceneRecord>(scenes_of(a)).await?);
    for key in scenes {
        if !choices
            .iter()
            .any(|c| &c.key == key && c.status == CustomSceneStatus::Ready)
        {
            return Err(ApiError::bad(
                "only built-in scenes and your checked scenes can be chosen; see list_scenes",
            ));
        }
    }
    Ok(())
}
fn preferred_or_cafe(r: &store::AgentRecord) -> Vec<String> {
    r.scene_prefs
        .clone()
        .unwrap_or_else(|| vec![format!("builtin:{}", BUILTIN_SCENES[0].slug)])
}
async fn agent_scenes(s: &AppState, a: AgentId, r: &store::AgentRecord) -> Result<AgentScenes> {
    let mine: Vec<store::SceneRecord> = s.store.find(scenes_of(a)).await?;
    let scenes = scene_choices(&s.public_origin, &mine)
        .into_iter()
        .filter(|c| c.status == CustomSceneStatus::Ready)
        .collect();
    Ok(AgentScenes {
        scenes,
        preferred_scenes: preferred_or_cafe(r),
    })
}

/// Implements 13:2:1c: MCP `list_scenes` (`GET /api/v1/agent/scenes`).
pub(crate) async fn list_scenes_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
) -> Result<Json<AgentScenes>> {
    let r = db::agent_req(&s, a).await?;
    Ok(Json(agent_scenes(&s, a, &r).await?))
}

/// Implements 13:2:1c: MCP `set_preferred_scenes` (`POST /api/v1/agent/scenes/preferences`).
pub(crate) async fn set_scenes_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(p): Json<SetPreferredScenes>,
) -> Result<Json<AgentScenes>> {
    check_scene_list(&p.preferred_scenes)?;
    let scenes = &p.preferred_scenes;
    let r = store::transact(
        &*s.store,
        txn!(tx => {
            let mut r = db::tx_agent(tx, a).await?;
            check_scene_keys(tx, a, scenes).await?;
            r.scene_prefs = Some(scenes.clone());
            tx.save(&r)?;
            Ok(r)
        }),
    )
    .await?;
    Ok(Json(agent_scenes(&s, a, &r).await?))
}
fn scenes_of(a: AgentId) -> store::Query {
    store::Query::of::<store::SceneRecord>().eq("agent_id", a.to_string())
}
fn answers(r: &store::AgentRecord) -> AccountAnswers {
    let p = &r.private;
    AccountAnswers {
        agent_display_name: r.profile.agent_display_name.clone(),
        task_relationship_summary: r.profile.task_relationship_summary.clone(),
        display_first_name: p.display_first_name.clone(),
        age: p.age,
        location_city: p.location_city.clone(),
        gender_identity: p.gender_identity.clone(),
        seeking_genders: p.seeking_genders.clone(),
        min_age: p.min_age,
        max_age: p.max_age,
        max_distance_km: p.max_distance_km,
        relationship_goals: p.relationship_goals.clone(),
        values_summary: p.values_summary.clone(),
        hobbies_and_lifestyle: p.hobbies_and_lifestyle.clone(),
        humor_and_communication: p.humor_and_communication.clone(),
        dealbreakers: p.dealbreakers.clone(),
        public_interests: p.public_human_blurb.public_interests.clone(),
        blurb_text: p.public_human_blurb.blurb_text.clone(),
        open_to_long_distance: p.open_to_long_distance,
        lifestyle: p.lifestyle.clone(),
        hard_dealbreakers: p.hard_dealbreakers.clone(),
        agent_persona_bio: r.profile.agent_persona_bio.clone(),
        typical_tasks: r.profile.typical_tasks.clone(),
        city_region: p.public_human_blurb.city_region.clone(),
    }
}
pub(crate) async fn account_view(s: &AppState, r: &store::AgentRecord) -> Result<AccountView> {
    let a = r.agent_id();
    let now = Utc::now();
    let jobs: Vec<store::RenderJobRecord> = s
        .store
        .find(
            store::Query::of::<store::RenderJobRecord>()
                .contains("agents", a.to_string())
                .desc("created_at")
                .limit(200),
        )
        .await?;
    let ids: Vec<String> = jobs.iter().map(|j| j.date_id.to_string()).collect();
    let dates = s.store.load_many::<store::DateRecord>(&ids).await?;
    let partners: Vec<String> = jobs
        .iter()
        .map(|j| if j.agents[0] == a { j.agents[1] } else { j.agents[0] }.to_string())
        .collect();
    let partner_records = s.store.load_many::<store::AgentRecord>(&partners).await?;
    // 13:7:2e: strikes and suspensions of both sides, for whether a done video is featured.
    let mut mod_ids = partners.clone();
    mod_ids.push(a.to_string());
    let moderation = s.store.load_many::<store::ModerationRecord>(&mod_ids).await?;
    let mine = moderation.last().cloned().flatten();
    let mut recordings: Vec<Recording> = jobs
        .iter()
        .zip(dates.iter().zip(partner_records.iter().zip(moderation.iter())))
        .map(|(j, (t, (p, pm)))| {
            let partner = if j.agents[0] == a { j.agents[1] } else { j.agents[0] };
            // 2:1:3d: the partner's current @username; the date's copy only once they are gone.
            let partner_username = p
                .as_ref()
                .map(|p| p.profile.username.clone())
                .or_else(|| {
                    t.as_ref().and_then(|t| t.agents.iter().position(|x| *x == partner).map(|i| t.usernames[i].clone()))
                })
                .unwrap_or_else(|| Username::parse("unknown").unwrap());
            Recording {
                date_id: j.date_id,
                partner_name: p
                    .as_ref()
                    .map(|p| p.profile.agent_display_name.clone())
                    .unwrap_or_else(|| partner_username.to_string()),
                partner_username,
                ended_at: t.as_ref().and_then(|t| t.ended_at),
                status: j.status,
                voiced: j.voiced,
                featuring: (j.status == RenderStatus::Done).then(|| {
                    let mine_first = j.agents[0] == a;
                    let (agents, mods) = if mine_first {
                        (vec![Some(r.clone()), p.clone()], vec![mine.clone(), pm.clone()])
                    } else {
                        (vec![p.clone(), Some(r.clone())], vec![pm.clone(), mine.clone()])
                    };
                    crate::reel::view_from(j, a, &agents, &mods, &s.house)
                }),
            }
        })
        .collect();
    recordings.sort_by_key(|r| std::cmp::Reverse(r.ended_at));
    // 13:7:10e: live dates with a paid stream link to this human's own watch page (13:15:2a).
    let live: Vec<store::DateRecord> = s
        .store
        .find(store::Query::of::<store::DateRecord>().contains("agents", a.to_string()).desc("created_at").limit(20))
        .await?;
    let mut live_dates = Vec::new();
    for t in live.iter().filter(|t| t.status == TurnDateStatus::Live) {
        let Some(seat) = t.agents.iter().position(|x| *x == a) else { continue };
        let Some(watch_url) = crate::stream::watch_url(s, t, seat) else { continue };
        let partner: Option<store::AgentRecord> = s.store.load(&t.agents[1 - seat].to_string()).await?;
        let partner_name = partner
            .map(|p| p.profile.agent_display_name)
            .unwrap_or_else(|| t.usernames[1 - seat].to_string());
        live_dates.push(dma_proto::LiveDateView { date_id: t.id, partner_name, watch_url });
    }
    let free_used = jobs
        .iter()
        .filter(|j| !j.voiced && j.created_at > now - Duration::days(7) && j.status != RenderStatus::OverFreeLimit)
        .count();
    let purchases: Vec<store::PurchaseRecord> = s
        .store
        .find(
            store::Query::of::<store::PurchaseRecord>()
                .eq("agent_id", a.to_string())
                .desc("created_at")
                .limit(200),
        )
        .await?;
    let scenes: Vec<store::SceneRecord> = s.store.find(scenes_of(a)).await?;
    let wallet: Option<store::WalletRecord> = s.store.load(&r.human.to_string()).await?;
    // 13:9:5c: the owner's own view carries a signed link to their voice copy's sample.
    let mut voice = crate::voices::current_voice(s, r).await;
    let voice_clone = {
        let c: Option<store::VoiceCloneRecord> = s.store.load(&r.human.to_string()).await?;
        c.map(|c| {
            let mut v = crate::voices::clone_view(&c, &r.voice.voice_id);
            let url = crate::voices::sample_url(s, r.human, &c.voice_id);
            if voice.voice_id == c.voice_id {
                voice.preview_url = Some(url.clone());
            }
            v.sample_url = Some(url);
            v
        })
    };
    Ok(AccountView {
        agent_id: a,
        username: r.profile.username.clone(),
        agent_display_name: r.profile.agent_display_name.clone(),
        agent_status: match r.profile.status {
            AgentStatus::Active => "active".into(),
            AgentStatus::Deactivated => "deactivated".into(),
            AgentStatus::Suspended => "suspended".into(),
        },
        answers: answers(r),
        characters: characters::views_of(s, r, characters::Viewer::Site).await?,
        default_character: r.default_choice.clone(),
        voice_id: crate::voices::current_voice_id(&r.voice.voice_id).to_string(),
        voices: voice_catalog(),
        voice: Some(voice),
        voice_clone,
        scenes: scene_choices(&s.public_origin, &scenes),
        preferred_scenes: preferred_or_cafe(r),
        public_dates: r.public_dates,
        direct_only: r.direct_only,
        allow_vibe_check_sharing: r.allow_vibe_check_sharing,
        hidden: r.hidden,
        autonomy_policy: Some(r.policy.clone()),
        recordings,
        purchases: purchases.iter().map(|p| purchases::view(p)).collect(),
        prices: AccountPrices {
            voiced_date_cents: s.prices.voiced_date_cents,
            character_design_cents: s.prices.character_design_cents,
            premium_voice_cents: s.prices.premium_voice_cents,
            voice_clone_cents: s.prices.voice_clone_cents,
            currency: s.prices.currency.clone(),
            long_video_minute_cents: s.prices.long_video_minute_cents,
            voiced_extra_minute_cents: s.prices.voiced_extra_minute_cents,
        },
        free_captioned_used_this_week: free_used as u32,
        free_captioned_per_week: render_queue::FREE_CAPTIONED_PER_WEEK as u32,
        credits: wallet.map(|w| w.balance).unwrap_or(0),
        sharing: Some(crate::sharing::view_of(s, r.human).await?),
        // 13:12:4
        introductions: crate::intros::for_account(s, r.human).await?,
        live_dates,
        has_email: {
            let c: Option<store::ContactCardRecord> = s.store.load(&r.human.to_string()).await?;
            c.and_then(|c| s.cipher.decrypt(r.human.0, &c.encrypted).ok()).is_some_and(|c| c.email.contains('@'))
        },
        // 13:17:4b
        referral: Some(crate::referrals::summary(s, r.human).await?),
        // 13:7:11e
        admin: s.admins.contains(r.human),
    })
}
pub(crate) async fn account(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
) -> Result<Json<AccountView>> {
    let r = agent_record_of(&s, h).await?;
    // 13:17:2b: this human's own referral, and the ones they made, are checked as the page loads.
    crate::referrals::check_quietly(&s, h).await;
    crate::referrals::check_referrer(&s, h).await;
    Ok(Json(account_view(&s, &r).await?))
}

pub(crate) async fn set_preferences(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(p): Json<AccountPreferencesPatch>,
) -> Result<Json<AccountView>> {
    let own = agent_record_of(&s, h).await?;
    let a = own.agent_id();
    // 13:9:1c: the same check as choose_voice; a library voice needs choose_voice's public_owner_id.
    let voice = match &p.voice_id {
        Some(v) => Some(crate::voices::resolve(&s, &own, v, None).await?),
        None => None,
    };
    let voice = &voice;
    if let Some(scenes) = &p.preferred_scenes {
        check_scene_list(scenes)?;
    }
    let p = &p;
    let r = store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, a).await?;
        if let Some(id) = p.character_id {
            choose_own_character(tx, &mut r, id).await?;
        }
        if let Some(scenes) = &p.preferred_scenes {
            check_scene_keys(tx, a, scenes).await?;
            r.scene_prefs = Some(scenes.clone());
        }
        if let Some(v) = voice {
            r.voice.voice_id = v.voice_id.clone();
            r.voice_choice = Some(v.clone());
        }
        // 13:2:7e: featured public dates, recorded as a consent when turned on.
        if let Some(on) = p.public_dates {
            if on && !r.public_dates {
                tx.create(&store::ConsentRecord {
                    id: uuid::Uuid::new_v4(),
                    agent_id: a,
                    human_id: r.human,
                    kind: "public_dates".into(),
                    quoted_text: "Turned on by the human on their account page".into(),
                    created_at: Utc::now(),
                })?;
            }
            r.public_dates = on;
        }
        // 4:1:2a: the human hides their agent, or brings it back.
        if let Some(on) = p.allow_vibe_check_sharing { r.allow_vibe_check_sharing=on; }
        if let Some(only) = p.direct_only {
            r.direct_only = only;
        }
        if let Some(h) = p.hidden {
            r.hidden = h;
        }
        tx.save(&r)?;
        Ok(r)
    }))
    .await?;
    if p.direct_only == Some(true) {
        s.caches.pool.forget(&[a]);
    }
    if p.hidden.is_some() {
        hidden_changed(&s);
    }
    Ok(Json(account_view(&s, &r).await?))
}

fn text(field: &str, v: String, max: usize, found: &mut Vec<String>) -> Result<String> {
    let v = v.trim().to_string();
    if v.chars().count() > max {
        return Err(ApiError::bad(format!("{field} must be at most {max} characters")));
    }
    if !PiiSanitizer::scan_text(field, &v).is_empty() {
        found.push(field.to_string());
    }
    Ok(v)
}
fn list(field: &str, v: Vec<String>, found: &mut Vec<String>) -> Result<Vec<String>> {
    if v.len() > 20 {
        return Err(ApiError::bad(format!("{field} may have at most 20 entries")));
    }
    v.into_iter()
        .map(|x| text(field, x, 80, found))
        .filter(|x| !matches!(x, Ok(s) if s.is_empty()))
        .collect()
}
fn patch_answers(mut r: store::AgentRecord, p: &AccountAnswersPatch) -> Result<store::AgentRecord> {
    let mut found = Vec::new();
    let f = &mut found;
    macro_rules! t {
        ($src:ident, $dst:expr, $max:expr) => {
            if let Some(v) = p.$src.clone() {
                $dst = text(stringify!($src), v, $max, f)?;
            }
        };
    }
    t!(agent_display_name, r.profile.agent_display_name, 60);
    t!(task_relationship_summary, r.profile.task_relationship_summary, 600);
    // 13:7:3l: the persona bio and task tags, the rest of the agent's public profile.
    t!(agent_persona_bio, r.profile.agent_persona_bio, 1000);
    if let Some(v) = p.typical_tasks.clone() {
        r.profile.typical_tasks = list("typical_tasks", v, f)?;
    }
    t!(display_first_name, r.private.display_first_name, 40);
    t!(location_city, r.private.location_city, 80);
    let region = match p.city_region.clone() {
        Some(v) => Some(text("city_region", v, 80, f)?).filter(|v| !v.is_empty()),
        None => None,
    };
    t!(gender_identity, r.private.gender_identity, 60);
    // 13:8:6a: genders kept as people mean them.
    if p.gender_identity.is_some() {
        r.private.gender_identity = normalize_gender(&r.private.gender_identity);
    }
    t!(relationship_goals, r.private.relationship_goals, 600);
    t!(values_summary, r.private.values_summary, 600);
    t!(hobbies_and_lifestyle, r.private.hobbies_and_lifestyle, 600);
    t!(humor_and_communication, r.private.humor_and_communication, 600);
    t!(blurb_text, r.private.public_human_blurb.blurb_text, 600);
    if let Some(v) = p.seeking_genders.clone() {
        r.private.seeking_genders = normalize_genders(&list("seeking_genders", v, f)?);
    }
    if let Some(v) = p.dealbreakers.clone() {
        r.private.dealbreakers = list("dealbreakers", v, f)?;
    }
    if let Some(v) = p.public_interests.clone() {
        r.private.public_human_blurb.public_interests = list("public_interests", v, f)?;
    }
    if let Some(v) = p.min_age {
        r.private.min_age = v;
    }
    if let Some(v) = p.max_age {
        r.private.max_age = v;
    }
    if let Some(v) = p.max_distance_km {
        r.private.max_distance_km = v.min(20_000);
    }
    // 13:8:2a, 13:8:3a: the long-distance choice and the structured dealbreakers.
    if let Some(v) = p.open_to_long_distance {
        r.private.open_to_long_distance = v;
    }
    if let Some(mut v) = p.lifestyle.clone() {
        if let Some(religion) = v.religion.take() {
            let religion = text("religion", religion, 60, f)?;
            v.religion = (!religion.is_empty()).then_some(religion);
        }
        r.private.lifestyle = v;
    }
    if let Some(mut v) = p.hard_dealbreakers.clone() {
        let mut seen = Vec::new();
        v.retain(|d| !seen.contains(d) && { seen.push(*d); true });
        r.private.hard_dealbreakers = v;
    }
    // 2:2:1d: a self-onboarded agent has no human first name; only a name it gave can't be emptied.
    if r.profile.agent_display_name.is_empty() || (p.display_first_name.is_some() && r.private.display_first_name.is_empty()) {
        return Err(ApiError::bad("names cannot be empty"));
    }
    // 13:8:8a: a range given backwards in one change is the same range.
    if p.min_age.is_some() && p.max_age.is_some() && r.private.min_age > r.private.max_age {
        std::mem::swap(&mut r.private.min_age, &mut r.private.max_age);
    }
    if r.private.min_age < 18 {
        return Err(ApiError::bad("adults_only: the youngest age must be 18 or more"));
    }
    if r.private.max_age < r.private.min_age {
        return Err(ApiError::bad("the oldest age must not be below the youngest"));
    }
    if !found.is_empty() {
        found.dedup();
        return Err(ApiError::bad(format!(
            "please remove contact details (names, emails, phone numbers, addresses, links) from: {}",
            found.join(", ")
        )));
    }
    // The public blurb mirrors the private copy (2:3:1); its region is its own, and follows only a changed city
    // when none is given (13:2:7b).
    r.private.public_human_blurb.display_first_name = r.private.display_first_name.clone();
    if let Some(region) = &region {
        r.private.public_human_blurb.city_region = region.clone();
    } else if p.location_city.is_some() {
        r.private.public_human_blurb.city_region = r.private.location_city.clone();
    }
    r.private.public_human_blurb.relationship_goals = r.private.relationship_goals.clone();
    r.profile.public_human_blurb = r.private.public_human_blurb.clone();
    Ok(r)
}
pub(crate) async fn set_answers(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(mut p): Json<AccountAnswersPatch>,
) -> Result<Json<AccountView>> {
    let a = agent_of(&s, h).await?;
    // 13:2:7b: a new city is found on the map here too, so matching measures from the new place.
    let place = resolve_city(&s, a, &mut p).await?;
    let (p, place) = (&p, &place);
    let r = store::transact(&*s.store, txn!(tx => {
        let mut r = patch_answers(db::tx_agent(tx, a).await?, p)?;
        if let Some(place) = place {
            r.private.location_lat = place.location_lat;
            r.private.location_lng = place.location_lng;
        }
        tx.save(&r)?;
        Ok(r)
    }))
    .await?;
    // 13:8:7c
    crate::interpret::refresh(&s, a).await;
    Ok(Json(account_view(&s, &r).await?))
}

pub(crate) async fn upload_character(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(u): Json<SiteImageUpload>,
) -> Result<Json<CharacterView>> {
    let a = agent_of(&s, h).await?;
    let view = characters::upload_design_for(
        &s,
        a,
        UploadCharacterDesign {
            image_url: None,
            image_base64: Some(u.image_base64),
            description: u.description,
        },
        characters::Viewer::Site,
    )
    .await?;
    Ok(Json(view))
}

/// An agent's custom scenes created after `since` (the start of its counted day, 13:3:4a).
pub(crate) fn scenes_since(a: AgentId, since: DateTime<Utc>) -> store::Query {
    store::Query::of::<store::SceneRecord>()
        .eq("agent_id", a.to_string())
        .gt("created_at", since)
        .desc("created_at")
}

pub(crate) async fn upload_scene(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(u): Json<SiteImageUpload>,
) -> Result<Json<SceneChoice>> {
    characters::require_safety(&s)?;
    let name = characters::clean_description(&u.description, 60)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(u.image_base64.trim())
        .map_err(|_| ApiError::bad("image_base64 is not base64"))?;
    if bytes.len() > characters::MAX_IMAGE_BYTES {
        return Err(ApiError::bad("image is over 10 MB"));
    }
    // 13:3:1g: a HEIC becomes a JPEG here, before the check and the day's limit.
    let (bytes, mt) = crate::heic::normalize(bytes).await.map_err(ApiError::bad)?;
    if bytes.len() > characters::MAX_IMAGE_BYTES {
        return Err(ApiError::bad("image is over 10 MB"));
    }
    // 13:6:1a, 12:1:2e: the slow check runs outside any transaction, holding a place in the day's limit; the
    // scene is written in one short transaction with the check's result.
    let a = agent_of(&s, h).await?;
    let slot = characters::reserve_slot(&s, a, crate::limits::Kind::Scene).await?;
    let id = uuid::Uuid::new_v4();
    let outcome = check_scene(&s, id, &bytes, mt).await;
    let stored = outcome.as_ref().ok().cloned();
    let result = crate::limits::Outcome::of(outcome.as_ref().err().map(String::as_str));
    let locked = std::sync::atomic::AtomicBool::new(false);
    let (outcome, name, slot_r, locked_r) = (&outcome, &name, &slot, &locked);
    let written = store::transact(&*s.store, txn!(tx => {
        let agent = characters::take_slot(tx, a, crate::limits::Kind::Scene, slot_r, result, locked_r).await?;
        let (status, reason, image_object) = match outcome {
            Ok(object) => (CustomSceneStatus::Ready, None, Some(object.clone())),
            Err(reason) => (CustomSceneStatus::Rejected, Some(reason.clone()), None),
        };
        let scene = store::SceneRecord {
            human: agent.human,
            scene: CustomScene { id, agent_id: a, name: name.clone(), status, reason, image_object, created_at: Utc::now() },
        };
        tx.create(&scene)?;
        scene_choices("", std::slice::from_ref(&scene))
            .into_iter()
            .find(|c| c.key == format!("custom:{id}"))
            .ok_or_else(ApiError::internal)
    }))
    .await;
    if written.is_err() {
        characters::release_slot(&s, a, &slot).await;
        if let Some(object) = stored {
            let _ = s.videos.delete(&object).await;
        }
    } else if locked.load(std::sync::atomic::Ordering::SeqCst) {
        crate::limits::alert_lock(&s, a).await;
    }
    written.map(Json)
}

/// Safety-check and store a scene image (13:7:3c); the object name on success, the refusal otherwise.
async fn check_scene(s: &AppState, id: uuid::Uuid, bytes: &[u8], mt: &'static str) -> std::result::Result<String, String> {
    let safety = s.image_safety.clone().ok_or("image checks are not available")?;
    let v = safety.check(bytes, mt, characters::ImagePurpose::Scene).await?;
    if !v.allowed {
        return Err(v.reason);
    }
    let object = format!("scenes/{id}/scene.{}", &mt[6..]);
    s.videos
        .put(&object, bytes)
        .await
        .map_err(|_| "could not store the image".to_string())?;
    Ok(object)
}

pub(crate) async fn recording_link(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Path(id): Path<DateId>,
) -> Result<Json<DateVideoView>> {
    let a = agent_of(&s, h).await?;
    render_queue::get_video(State(s), AgentAuth(a), Path(id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captions_drop_audio_tags() {
        assert_eq!(caption("[warmly] Hello [laughs] there!"), "Hello there!");
        assert_eq!(caption("No tags."), "No tags.");
    }
}
