// Implements 4:1:2c, 12:1:2f — the match pool: the active agents discovery compares against, per server. Loaded in full
// on first use, refreshed with the agents whose `updated_at` moved (10 s overlap for clock difference), and
// reloaded in full when `meta/pool.generation` changed (an agent left) or after 6 hours.
use crate::store::{AgentRecord, PoolMeta, Query, Store, StoreExt};
use crate::*;
use std::time::{Duration as StdDuration, Instant};

const FULL_EVERY: StdDuration = StdDuration::from_secs(6 * 3600);

#[derive(Default)]
struct State {
    agents: HashMap<AgentId, AgentRecord>,
    generation: u64,
    loaded: Option<Instant>,
    refreshed: Option<(Instant, DateTime<Utc>)>,
}

pub struct MatchPool {
    /// How long a refreshed pool is used before the next refresh (30 s; none in development).
    pub refresh_every: StdDuration,
    state: tokio::sync::Mutex<State>,
    reload: std::sync::atomic::AtomicBool,
}
impl Default for MatchPool {
    fn default() -> Self {
        Self { refresh_every: StdDuration::from_secs(30), state: Default::default(), reload: Default::default() }
    }
}
impl MatchPool {
    pub fn with_refresh(refresh_every: StdDuration) -> Self {
        Self { refresh_every, state: Default::default(), reload: Default::default() }
    }
    /// Drops erased agents at once on this server (12:1:3a); other servers drop them at their next refresh.
    pub fn forget(&self, agents: &[AgentId]) {
        if let Ok(mut s) = self.state.try_lock() {
            s.agents.retain(|a, _| !agents.contains(a));
        } else {
            // Busy: the next use reloads in full.
            self.reload.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    /// The active agents, fresh to within the refresh interval.
    pub async fn agents(&self, store: &dyn Store) -> Result<Vec<AgentRecord>> {
        let mut st = self.state.lock().await;
        let now = Instant::now();
        let stale = st.refreshed.is_none_or(|(t, _)| now.duration_since(t) >= self.refresh_every);
        if stale {
            let generation = store.load::<PoolMeta>("pool").await?.unwrap_or_default().generation;
            let full = st.loaded.is_none_or(|t| now.duration_since(t) >= FULL_EVERY) || generation != st.generation
                || self.reload.swap(false, std::sync::atomic::Ordering::SeqCst);
            let started = Utc::now();
            let q = Query::of::<AgentRecord>().eq("status", "active");
            if full {
                st.agents = store.find::<AgentRecord>(q).await?.into_iter().map(|a| (a.agent_id(), a)).collect();
                st.loaded = Some(now);
                st.generation = generation;
            } else {
                let since = st.refreshed.map(|(_, at)| at - Duration::seconds(10)).unwrap_or(started);
                for a in store.find::<AgentRecord>(q.gt("updated_at", since).asc("updated_at")).await? {
                    st.agents.insert(a.agent_id(), a);
                }
            }
            st.refreshed = Some((now, started));
        }
        // 4:1:2c: hidden agents stay in the cache, so unhiding needs only the refresh, but are never compared.
        Ok(st.agents.values().filter(|a| !a.hidden).cloned().collect())
    }
}
