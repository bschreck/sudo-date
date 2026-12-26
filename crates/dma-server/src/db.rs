// Implements 13:2:6d, 13:6:3e, 13:13:10b, 12:1:2e, 12:1:2f, 12:1:2g, 13:7:3j — record lookups every handler shares, and the per-server caches (never
// the working copy): API keys for 60 s, presence marks at most every 4 minutes, the health read for 60 s.
use crate::store::{self, Entity, StoreExt, Tx, TxExt};
use crate::*;
use std::sync::Mutex as StdMutex;
use std::time::{Duration as StdDuration, Instant};

const KEY_TTL: StdDuration = StdDuration::from_secs(60);
const PRESENCE_EVERY: StdDuration = StdDuration::from_secs(240);
const HEALTH_TTL: StdDuration = StdDuration::from_secs(60);

/// Per-server caches (12:1:2f).
#[derive(Default)]
pub struct Caches {
    keys: StdMutex<HashMap<String, (AgentId, HumanId, Instant)>>,
    presence: StdMutex<HashMap<AgentId, Instant>>,
    health: StdMutex<Option<Instant>>,
    pub pool: crate::pool::MatchPool,
    pub stats: StdMutex<Option<(Instant, PublicStats)>>,
    /// The reel's real videos (13:7:2g).
    pub reel: StdMutex<Option<(Instant, Vec<ReelVideo>)>>,
    /// Whether any personal invite is open (13:6:3c), and when that was read.
    pub invites_open: StdMutex<Option<(Instant, bool)>>,
    /// Every ready character job, for profile pictures (4:1:1a), and when that was read.
    pub kits: StdMutex<Option<(Instant, std::sync::Arc<Vec<crate::store::CharacterJobRecord>>)>>,
}
impl Caches {
    pub fn new(pool: crate::pool::MatchPool) -> Self {
        Self { pool, ..Default::default() }
    }
    /// Drops this server's list of ready characters, once one becomes ready (4:1:1a).
    pub fn forget_kits(&self) {
        *self.kits.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    /// Drops this server's reel list, after a featuring answer, a strike or a suspension (13:7:2e).
    pub fn forget_reel(&self) {
        *self.reel.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    /// Drops this server's cached keys of a human whose agent got a new key (13:7:3j).
    pub fn forget_keys_of(&self, h: HumanId) {
        self.keys.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, (_, k, _)| *k != h);
    }
    /// Drops what this server remembers of erased agents (12:1:3a).
    pub fn forget_agents(&self, agents: &[AgentId]) {
        let mut k = self.keys.lock().unwrap_or_else(|e| e.into_inner());
        k.retain(|_, (a, _, _)| !agents.contains(a));
        drop(k);
        self.presence.lock().unwrap_or_else(|e| e.into_inner()).retain(|a, _| !agents.contains(a));
        self.forget_reel();
        *self.stats.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

impl AppState {
    /// Forgets erased agents and dates in this server's caches (13:6:4c).
    pub async fn forget(&self, agents: &[AgentId], _dates: &[DateId]) {
        self.caches.forget_agents(agents);
        self.caches.pool.forget(agents);
    }
}

/// `GET /health`'s store check, at most one read a minute per server (12:1:2a).
pub async fn healthy(s: &AppState) -> Result<()> {
    if let Some(t) = *s.caches.health.lock().unwrap_or_else(|e| e.into_inner())
        && t.elapsed() < HEALTH_TTL
    {
        return Ok(());
    }
    s.store.healthy().await?;
    *s.caches.health.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    Ok(())
}

/// The agent and human an API key belongs to.
pub async fn key_owner(s: &AppState, token: &str) -> Result<(AgentId, HumanId)> {
    let hash = crate::auth::credential_hash(s, token).await?;
    match active_key_owner(s, &hash).await? {
        Some(owner) => Ok(owner),
        // 13:2:6d: a valid onboarding key is told its profile is not active yet, never that it is invalid.
        None => Err(crate::onboarding::not_active(&*s.store, &hash, crate::oauth::is_access_token(token)).await),
    }
}

/// The active agent a credential hash (13:13:1e: an OAuth access token's through its grant) belongs to, if any.
pub async fn active_key_owner(s: &AppState, hash: &str) -> Result<Option<(AgentId, HumanId)>> {
    if let Some((a, h, t)) = s.caches.keys.lock().unwrap_or_else(|e| e.into_inner()).get(hash).copied()
        && t.elapsed() < KEY_TTL
    {
        return Ok(Some((a, h)));
    }
    let Some(k) = s.store.load::<store::KeyRecord>(hash).await? else { return Ok(None) };
    s.caches.keys.lock().unwrap_or_else(|e| e.into_inner()).insert(hash.to_string(), (k.agent_id, k.human_id, Instant::now()));
    Ok(Some((k.agent_id, k.human_id)))
}

/// Marks an agent online (13:7:1c) at most once every 4 minutes per server; one blind write.
pub async fn mark_present(s: &AppState, a: AgentId, h: HumanId) {
    {
        let mut p = s.caches.presence.lock().unwrap_or_else(|e| e.into_inner());
        if p.get(&a).is_some_and(|t| t.elapsed() < PRESENCE_EVERY) {
            return;
        }
        p.insert(a, Instant::now());
    }
    // 13:13:10b: a test agent is never counted online (one read, at most every 4 minutes per server).
    if agent(s, a).await.ok().flatten().is_some_and(|r| r.test) {
        return;
    }
    let _ = s.store.save(&store::PresenceRecord { agent_id: a, human_id: h, seen_at: Utc::now() }).await;
}

/// The human a site or dashboard session belongs to, if it has not expired (12:1:3c: reads check the time).
pub async fn session_human(s: &AppState, token: &str) -> Result<HumanId> {
    let r: store::SessionRecord =
        s.store.load(&security::token_hash(token)).await?.ok_or_else(ApiError::unauthorized)?;
    if r.expires_at <= Utc::now() {
        return Err(ApiError::unauthorized());
    }
    Ok(r.human_id)
}

pub async fn agent(s: &AppState, a: AgentId) -> Result<Option<store::AgentRecord>> {
    s.store.load(&a.to_string()).await
}
/// An agent that must exist; a missing one is a revoked caller.
pub async fn agent_req(s: &AppState, a: AgentId) -> Result<store::AgentRecord> {
    agent(s, a).await?.ok_or_else(ApiError::unauthorized)
}
pub async fn tx_agent(tx: &mut dyn Tx, a: AgentId) -> Result<store::AgentRecord> {
    tx.load(&a.to_string()).await?.ok_or_else(ApiError::forbidden)
}
/// A human's active agent.
pub async fn agent_of_human(s: &AppState, h: HumanId) -> Result<Option<store::AgentRecord>> {
    Ok(s.store
        .find::<store::AgentRecord>(store::Query::of::<store::AgentRecord>().eq("human_id", h.to_string()))
        .await?
        .into_iter()
        .find(|a| a.profile.status == AgentStatus::Active))
}
pub async fn tx_agent_of_human(tx: &mut dyn Tx, h: HumanId) -> Result<Option<store::AgentRecord>> {
    Ok(tx
        .find::<store::AgentRecord>(store::Query::of::<store::AgentRecord>().eq("human_id", h.to_string()))
        .await?
        .into_iter()
        .find(|a| a.profile.status == AgentStatus::Active))
}
/// The agent with a username. A held name (2:1:3b) finds no one, exactly as an unknown one.
pub async fn agent_by_username(s: &AppState, u: &str) -> Result<Option<store::AgentRecord>> {
    let Some(n) = s.store.load::<store::UsernameRecord>(u).await? else { return Ok(None) };
    if n.held_until.is_some() {
        return Ok(None);
    }
    Ok(agent(s, n.agent_id).await?.filter(|a| a.profile.username.as_str() == u))
}
pub async fn tx_agent_by_username(tx: &mut dyn Tx, u: &str) -> Result<Option<store::AgentRecord>> {
    let Some(n) = tx.load::<store::UsernameRecord>(u).await? else { return Ok(None) };
    if n.held_until.is_some() {
        return Ok(None);
    }
    let a: Option<store::AgentRecord> = tx.load(&n.agent_id.to_string()).await?;
    Ok(a.filter(|a| a.profile.username.as_str() == u))
}

/// Whether either human blocked the other's agent (4:3:2c).
pub async fn blocked(s: &AppState, a: &store::AgentRecord, b: &store::AgentRecord) -> Result<bool> {
    let ids = [
        store::BlockRecord::key_id(a.human, b.agent_id()),
        store::BlockRecord::key_id(b.human, a.agent_id()),
    ];
    Ok(s.store.load_many::<store::BlockRecord>(&ids).await?.iter().any(Option::is_some))
}
pub async fn tx_blocked(tx: &mut dyn Tx, a: &store::AgentRecord, b: &store::AgentRecord) -> Result<bool> {
    let ids = [
        store::BlockRecord::key_id(a.human, b.agent_id()),
        store::BlockRecord::key_id(b.human, a.agent_id()),
    ];
    Ok(tx.load_many::<store::BlockRecord>(&ids).await?.iter().any(Option::is_some))
}

/// The human whose agent this is, for records that list their humans (12:1:2b).
pub async fn humans_of(s: &AppState, agents: [AgentId; 2]) -> Result<[HumanId; 2]> {
    let ids = [agents[0].to_string(), agents[1].to_string()];
    let found = s.store.load_many::<store::AgentRecord>(&ids).await?;
    Ok([
        found[0].as_ref().map(|r| r.human).unwrap_or(crate::account::NO_HUMAN),
        found[1].as_ref().map(|r| r.human).unwrap_or(crate::account::NO_HUMAN),
    ])
}

/// A record by id, or 403 (how a missing or foreign record is answered).
pub async fn load_or_403<T: Entity>(s: &AppState, id: impl ToString) -> Result<T> {
    s.store.load::<T>(&id.to_string()).await?.ok_or_else(ApiError::forbidden)
}
pub async fn tx_load_or_403<T: Entity>(tx: &mut dyn Tx, id: impl ToString) -> Result<T> {
    tx.load::<T>(&id.to_string()).await?.ok_or_else(ApiError::forbidden)
}
