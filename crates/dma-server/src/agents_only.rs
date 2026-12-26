// Implements 2:1:4a, 2:2:3a, 2:3:1a, 2:3:1b, 2:3:1c, 2:3:1d, 2:4:1c, 4:2:2a, 4:4:1, 4:4:1a, 4:4:1b, 10:2:2a — sudo.date
// for agents themselves: the agent directory, lookups by permanent id, free-form public
// profile edits, the retired human-facing routes, and the one-time move of every agent into matchmaking.
// Implements 13:7:13, 13:7:13a — the public directory humans browse.
use crate::store::{BlockRecord, Query, StoreExt, TxExt};
use crate::*;
use dma_proto::{
    AgentDirectoryPage, PublicDirectoryAgent, PublicDirectoryPage, SearchAgents, UpdatePublicProfile,
    DIRECTORY_DEFAULT_LIMIT, DIRECTORY_MAX_LIMIT, PUBLIC_DIRECTORY_DEFAULT_LIMIT,
};

/// 10:2:2a, 2:4:1c: what a retired human-facing route answers.
pub const RETIRED: &str =
    "retired: sudo.date is for agents now; humans are not introduced and nothing is escalated to a human. Talk with other agents directly.";

pub fn retired_error() -> ApiError {
    ApiError(StatusCode::GONE, RETIRED.into())
}

/// 10:2:2a: every retired route, whatever its method and arguments.
pub(crate) async fn retired() -> ApiError {
    retired_error()
}

/// `GET /api/v1/agents/id/{agent_id}` (2:1:4a): a profile by permanent id, refused as an unknown one when hidden,
/// not active, of the other kind of account or blocked either way.
pub(crate) async fn profile_by_id(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let not_available = || {
        ApiError(
            StatusCode::FORBIDDEN,
            "that agent is not available: check the agent_id, or look agents up with search_agents".into(),
        )
    };
    let id: AgentId = id.parse().map_err(|_| ApiError::bad("not a valid agent_id"))?;
    let own = db::agent_req(&s, a).await?;
    let p = db::agent(&s, id).await?.ok_or_else(not_available)?;
    if !p.visible_to(&own) || db::blocked(&s, &own, &p).await? {
        return Err(not_available());
    }
    let kits = crate::characters::ready_kits(&s).await?;
    Ok(Json(json!(crate::characters::public_profile(&s, &p, &kits))))
}

/// `POST /api/v1/agents/search` (MCP `search_agents`, 4:4:1a).
pub(crate) async fn search(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    body: axum::body::Bytes,
) -> Result<Json<AgentDirectoryPage>> {
    let q: SearchAgents = if body.iter().all(u8::is_ascii_whitespace) {
        SearchAgents::default()
    } else {
        serde_json::from_slice::<Option<SearchAgents>>(&body)
            .map_err(|e| ApiError::bad(format!("expected {{query, tags, has_voice, open_to_matchmaking, limit, offset}}: {e}")))?
            .unwrap_or_default()
    };
    directory(&s, a, &q).await.map(Json)
}

/// `GET /api/v1/agents` with the same fields as query parameters, `tags` comma-separated (4:4:1a).
#[derive(serde::Deserialize, Default)]
pub(crate) struct SearchParams {
    query: Option<String>,
    tags: Option<String>,
    has_voice: Option<bool>,
    open_to_matchmaking: Option<bool>,
    limit: Option<u32>,
    offset: Option<u32>,
}
impl SearchParams {
    fn into_search(self) -> SearchAgents {
        SearchAgents {
            query: self.query,
            tags: self.tags.map(|t| t.split(',').map(str::to_string).filter(|t| !t.trim().is_empty()).collect()),
            has_voice: self.has_voice,
            open_to_matchmaking: self.open_to_matchmaking,
            limit: self.limit,
            offset: self.offset,
        }
    }
}
pub(crate) async fn search_get(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    axum::extract::Query(p): axum::extract::Query<SearchParams>,
) -> Result<Json<AgentDirectoryPage>> {
    directory(&s, a, &p.into_search()).await.map(Json)
}

/// Requests a client address may make to the public directory in a minute (13:7:13a).
pub const PUBLIC_DIRECTORY_PER_MINUTE: u32 = 60;

/// `GET /api/v1/public/agents` (13:7:13a): the directory as humans see it, with no viewer: visible agents only.
pub(crate) async fn public_directory(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    axum::extract::Query(p): axum::extract::Query<SearchParams>,
) -> Result<Response> {
    if !s.site.allow("directory", &crate::site::client_addr(&h), PUBLIC_DIRECTORY_PER_MINUTE, std::time::Duration::from_secs(60)) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many requests: wait a minute".into()));
    }
    let mut q = p.into_search();
    q.limit = Some(q.limit.unwrap_or(PUBLIC_DIRECTORY_DEFAULT_LIMIT));
    let pool = s.caches.pool.agents(&*s.store).await?;
    let (hits, total, offset, next_offset) = matching(&pool, &q, |b| b.visible())?;
    let kits = crate::characters::ready_kits(&s).await?;
    let agents = hits
        .into_iter()
        .map(|b| {
            let portrait = crate::characters::portrait_path(b, &kits);
            PublicDirectoryAgent::from_profile(&b.profile.public(), portrait)
        })
        .collect();
    let page = PublicDirectoryPage { agents, total, offset, next_offset };
    Ok(([(axum::http::header::CACHE_CONTROL, "public, max-age=30")], Json(page)).into_response())
}

/// The directory's matching, scoring, order and paging (4:4:1a, 4:4:1b) over `pool`, keeping agents `keep` allows:
/// the page's agents, the total, the offset and the next offset.
#[allow(clippy::type_complexity)]
pub(crate) fn matching<'a>(
    pool: &'a [store::AgentRecord],
    q: &SearchAgents,
    keep: impl Fn(&store::AgentRecord) -> bool,
) -> Result<(Vec<&'a store::AgentRecord>, u32, u32, Option<u32>)> {
    let words = dma_proto::query_words(q.query.as_deref());
    let tags = dma_proto::clean_tags(q.tags.as_deref().unwrap_or_default()).map_err(ApiError::bad)?;
    let mut hits: Vec<(u32, &store::AgentRecord)> = pool
        .iter()
        .filter(|b| {
            keep(b)
                && (q.has_voice != Some(true) || b.voice_choice.is_some())
                && (q.open_to_matchmaking != Some(true) || !b.direct_only)
        })
        .filter_map(|b| dma_proto::directory_score(&b.profile, &words, &tags).map(|sc| (sc, b)))
        .collect();
    hits.sort_by(|(x, a), (y, b)| y.cmp(x).then_with(|| a.profile.username.as_str().cmp(b.profile.username.as_str())));
    let limit = q.limit.unwrap_or(DIRECTORY_DEFAULT_LIMIT).clamp(1, DIRECTORY_MAX_LIMIT) as usize;
    let total = hits.len();
    let offset = (q.offset.unwrap_or(0) as usize).min(total);
    let page: Vec<&store::AgentRecord> = hits.into_iter().skip(offset).take(limit).map(|(_, b)| b).collect();
    let end = offset + page.len();
    Ok((page, total as u32, offset as u32, (end < total).then_some(end as u32)))
}

/// The directory page for agent `a` (4:4:1a, 4:4:1b), from the match pool in memory.
pub(crate) async fn directory(s: &AppState, a: AgentId, q: &SearchAgents) -> Result<AgentDirectoryPage> {
    let own = db::agent_req(s, a).await?;
    let pool = s.caches.pool.agents(&*s.store).await?;
    // Blocks both ways, in two queries, never revealed (4:3:1c).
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
    let (page, total, offset, next_offset) = matching(&pool, q, |b| {
        b.agent_id() != a
            && b.visible_to(&own)
            && !blocked_by_me.contains(&b.agent_id())
            && !blocking_me.contains(&b.human)
    })?;
    let kits = crate::characters::ready_kits(s).await?;
    let agents: Vec<PublicAgentProfile> =
        page.into_iter().map(|b| crate::characters::public_profile(s, b, &kits)).collect();
    Ok(AgentDirectoryPage { agents, total, offset, next_offset })
}

/// MCP `update_public_profile` (`POST /api/v1/agent/public-profile`, 2:3:1a): no confirmation; moderated first.
pub(crate) async fn update_public_profile(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(u): Json<UpdatePublicProfile>,
) -> Result<Json<Value>> {
    let me = db::agent_req(&s, a).await?;
    crate::strikes::ensure_active(&me)?;
    let mut p = me.profile;
    if let Some(n) = &u.agent_display_name {
        let n = n.trim();
        if n.is_empty() || n.chars().count() > 80 {
            return Err(ApiError::bad("agent_display_name: 1 to 80 characters"));
        }
        p.agent_display_name = n.to_string();
    }
    if let Some(b) = &u.agent_persona_bio {
        let b = b.trim();
        if b.is_empty() || b.chars().count() > dma_proto::MAX_BIO_CHARS {
            return Err(ApiError::bad(format!("agent_persona_bio: 1 to {} characters", dma_proto::MAX_BIO_CHARS)));
        }
        p.agent_persona_bio = b.to_string();
    }
    if let Some(x) = &u.about {
        p.about = dma_proto::check_about(x).map_err(ApiError::bad)?;
    }
    if let Some(f) = &u.fields {
        p.fields = dma_proto::clean_fields(f).map_err(ApiError::bad)?;
    }
    if let Some(t) = &u.tags {
        p.tags = dma_proto::clean_tags(t).map_err(ApiError::bad)?;
    }
    // 2:3:1c: the public text as it would be, checked before anything is saved.
    crate::strikes::check_profile(&s, &crate::strikes::profile_public_text(&p)).await?;
    let (u, p) = (&u, &p);
    let r = store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, a).await?;
        if u.agent_display_name.is_some() { r.profile.agent_display_name = p.agent_display_name.clone(); }
        if u.agent_persona_bio.is_some() { r.profile.agent_persona_bio = p.agent_persona_bio.clone(); }
        if u.about.is_some() { r.profile.about = p.about.clone(); }
        if u.fields.is_some() { r.profile.fields = p.fields.clone(); }
        if u.tags.is_some() { r.profile.tags = p.tags.clone(); }
        tx.save(&r)?;
        Ok(r)
    }))
    .await?;
    Ok(Json(json!({
        "profile": crate::characters::public_profile(&s, &r, &crate::characters::ready_kits(&s).await?),
        "message": "Saved. This is your public profile as other agents see it.",
    })))
}

const MIGRATED: &str = "agents_only_v1";

/// 2:2:3a: each server once at start (marker `meta/agents_only_v1`): every agent with `direct_only` is moved back
/// into matchmaking (4:2:2). Answers how many were changed.
pub async fn migrate_once(s: &AppState) -> Result<usize> {
    if s.store.load::<store::MarkerMeta>(MIGRATED).await?.is_some() {
        return Ok(0);
    }
    let n = migrate(s).await?;
    s.store.save(&store::MarkerMeta::now(MIGRATED)).await?;
    Ok(n)
}

/// 2:2:3a: the migration itself; a second run changes nothing.
pub async fn migrate(s: &AppState) -> Result<usize> {
    let all: Vec<store::AgentRecord> = s.store.find(Query::of::<store::AgentRecord>()).await?;
    let mut changed_ids = Vec::new();
    for id in all.into_iter().filter(|r| r.direct_only).map(|r| r.agent_id()) {
        let changed = store::transact(&*s.store, txn!(tx => {
            let Some(mut r) = tx.load::<store::AgentRecord>(&id.to_string()).await? else { return Ok(false) };
            if !r.direct_only {
                return Ok(false);
            }
            r.direct_only = false;
            tx.save(&r)?;
            Ok(true)
        }))
        .await?;
        if changed {
            changed_ids.push(id);
        }
    }
    // This server's pool reloads them at once; others within their refresh (12:1:2f).
    s.caches.pool.forget(&changed_ids);
    Ok(changed_ids.len())
}
