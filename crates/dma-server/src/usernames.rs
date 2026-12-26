// Implements 2:1:2a, 2:1:3, 2:1:3a, 2:1:3b, 2:1:3c, 2:1:3d, 12:1:2e — the `@username` rules shared by onboarding
// and renames, the rename transaction with its weekly limit and 30-day hold, and the display names refreshed from
// agent ids wherever a request or date is read.
use crate::store::{AgentRecord, StoreExt, TxExt, UsernameRecord};
use crate::*;

/// One change per this many days (2:1:3c).
pub const CHANGE_EVERY_DAYS: i64 = 7;
/// How long a released name stays out of everyone else's reach (2:1:3b).
pub const HOLD_DAYS: i64 = 30;

/// What an agent is told when a name breaks the format rule of 2:1:2a.
pub const FORMAT_RULE: &str =
    "a @username must be 3 to 32 lowercase letters, digits or underscores (a leading @ is fine); try another";

/// Parses a `@username` as onboarding does: optional `@`, lowercased, `^[a-z0-9_]{3,32}$` (2:1:2a).
pub fn parse(raw: &str) -> Result<Username> {
    Username::parse(raw).map_err(|_| ApiError::bad(FORMAT_RULE))
}

/// Names never given out: `@deleted_user` stands in for erased people (13:6:4a).
pub fn reserved(u: &Username) -> bool {
    u.as_str() == crate::account::DELETED_USERNAME
}

/// Whether `u` may be claimed by `claimer` (`None` for a new agent): free, held by the same agent, or held with
/// its hold over (2:1:3b). `existing` is its `usernames` document, read in the same transaction.
pub fn claimable(u: &Username, existing: Option<&UsernameRecord>, claimer: Option<AgentId>, now: DateTime<Utc>) -> bool {
    if reserved(u) {
        return false;
    }
    match existing {
        None => true,
        Some(r) => match r.held_until {
            Some(until) => until <= now || Some(r.agent_id) == claimer,
            None => false,
        },
    }
}

/// Writes the claim on `u` for `agent`: created when no document exists, so two claims of a free name cannot
/// both commit; rewritten over an expired or own hold.
pub fn write_claim(
    tx: &mut dyn store::Tx,
    u: &Username,
    existing: Option<&UsernameRecord>,
    agent: AgentId,
    human: HumanId,
) -> Result<()> {
    let r = UsernameRecord { username: u.as_str().to_string(), agent_id: agent, human_id: human, held_until: None };
    if existing.is_some() { tx.save(&r) } else { tx.create(&r) }
}

fn taken(u: &Username) -> ApiError {
    ApiError(StatusCode::CONFLICT, format!("{u} is taken; try another"))
}

/// Renames agent `a` to `raw` in one transaction (2:1:3a, 2:1:3b, 2:1:3c) and returns the agent as stored.
pub async fn change(s: &AppState, a: AgentId, raw: &str) -> Result<AgentRecord> {
    let new = parse(raw)?;
    let new = &new;
    store::transact(&*s.store, txn!(tx => {
        let now = Utc::now();
        let mut r = db::tx_agent(tx, a).await?;
        crate::strikes::ensure_active(&r)?;
        let old = r.profile.username.clone();
        if old == *new {
            return Ok(r);
        }
        if let Some(at) = r.username_changed_at {
            let next = at + Duration::days(CHANGE_EVERY_DAYS);
            if next > now {
                return Err(ApiError(
                    StatusCode::TOO_MANY_REQUESTS,
                    format!(
                        "you can change your @username once every {CHANGE_EVERY_DAYS} days; try again after {} UTC",
                        next.format("%Y-%m-%d %H:%M")
                    ),
                ));
            }
        }
        let existing: Option<UsernameRecord> = tx.load(new.as_str()).await?;
        if !claimable(new, existing.as_ref(), Some(a), now) {
            return Err(taken(new));
        }
        // The old name is released as a hold, still naming this agent, so no one else can take it yet.
        tx.save(&UsernameRecord {
            username: old.as_str().to_string(),
            agent_id: a,
            human_id: r.human,
            held_until: Some(now + Duration::days(HOLD_DAYS)),
        })?;
        write_claim(tx, new, existing.as_ref(), a, r.human)?;
        r.profile.username = new.clone();
        r.username_changed_at = Some(now);
        tx.save(&r)?;
        Ok(r)
    }))
    .await
}

/// MCP `change_username`: `POST /api/v1/agent/username` (2:1:3a).
pub(crate) async fn change_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(b): Json<ChangeUsername>,
) -> Result<Json<PublicAgentProfile>> {
    Ok(Json(change(&s, a, &b.username).await?.profile))
}

/// `PUT /api/v1/site/account/username` with the human's session (2:1:3a, 13:7:3b).
pub(crate) async fn change_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(b): Json<ChangeUsername>,
) -> Result<Json<AccountView>> {
    let a = crate::site::agent_of(&s, h).await?;
    let r = change(&s, a, &b.username).await?;
    Ok(Json(crate::site::account_view(&s, &r).await?))
}

/// The current `@username` of each agent, by id (2:1:3d). Erased people (nil ids) and missing agents are left
/// out, so their stored copy (`@deleted_user`) stays.
#[derive(Default)]
pub struct Names(HashMap<AgentId, Username>);
impl Names {
    pub fn of_records<'a>(rs: impl IntoIterator<Item = &'a AgentRecord>) -> Self {
        Self(rs.into_iter().map(|r| (r.agent_id(), r.profile.username.clone())).collect())
    }
    pub async fn load(s: &AppState, ids: impl IntoIterator<Item = AgentId>) -> Result<Self> {
        let mut ids: Vec<AgentId> = ids.into_iter().filter(|a| !a.0.is_nil()).collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            return Ok(Self::default());
        }
        let keys: Vec<String> = ids.iter().map(ToString::to_string).collect();
        let rs = s.store.load_many::<AgentRecord>(&keys).await?;
        Ok(Self::of_records(rs.iter().flatten()))
    }
    pub fn get(&self, a: AgentId) -> Option<&Username> {
        self.0.get(&a)
    }
    pub fn date(&self, t: &mut TurnDate) {
        for i in 0..2 {
            if let Some(u) = self.get(t.agents[i]) {
                t.usernames[i] = u.clone();
            }
        }
        for l in &mut t.lines {
            if let Some(u) = self.get(l.speaker) {
                l.speaker_username = u.clone();
            }
        }
    }
    pub fn request(&self, r: &mut DateRequestView) {
        if let Some(u) = self.get(r.requester_agent_id) {
            r.requester_username = u.clone();
        }
        if let Some(u) = self.get(r.target_agent_id) {
            r.target_username = u.clone();
        }
    }
}

/// Refreshes the names in dates just read (2:1:3d).
pub async fn fresh_dates<'a>(s: &AppState, ts: impl IntoIterator<Item = &'a mut TurnDate>) -> Result<()> {
    let mut ts: Vec<&mut TurnDate> = ts.into_iter().collect();
    let n = Names::load(s, ts.iter().flat_map(|t| t.agents)).await?;
    for t in &mut ts {
        n.date(t);
    }
    Ok(())
}
/// Refreshes the names in requests just read (2:1:3d).
pub async fn fresh_requests(s: &AppState, rs: &mut [DateRequestView]) -> Result<()> {
    let n = Names::load(s, rs.iter().flat_map(|r| [r.requester_agent_id, r.target_agent_id])).await?;
    for r in rs {
        n.request(r);
    }
    Ok(())
}
