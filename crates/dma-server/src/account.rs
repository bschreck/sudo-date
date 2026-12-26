// Implements 13:2:6d, 2:1:2b, 13:7:3j, 13:13:1e — the human replaces their agent's key.
// Implements 13:6:2, 13:6:2a, 13:6:4, 13:6:4a, 13:6:4b, 13:6:4c, 13:6:4d, 13:7:3f — account deletion: a human's
// data is erased at once where possible, partners keep their own lines, payments and consents stay as anonymous
// rows, and stored objects that could not be deleted are retried by every sweep.
use crate::store::{self, StoreExt, TxExt};
use crate::*;

/// The reserved username shown in a deleted person's place (13:6:4a); refused at onboarding.
pub const DELETED_USERNAME: &str = "deleted_user";
/// The display name shown in a deleted person's place (13:6:4a).
pub const DELETED_NAME: &str = "a deleted user";
/// What a deleted person's line in a shared date reads afterwards (13:6:4a).
pub const REMOVED_LINE: &str = "(This line was removed because its speaker deleted their account.)";
/// Everything is erased within this many hours (13:6:2a).
pub const ERASE_WITHIN_HOURS: i64 = 24;

/// The agent id left in a deleted person's place: no person (13:6:4a, 13:6:4b).
pub const NO_AGENT: AgentId = AgentId(uuid::Uuid::nil());
pub const NO_HUMAN: HumanId = HumanId(uuid::Uuid::nil());

pub fn deleted_username() -> Username {
    Username::parse(DELETED_USERNAME).expect("the reserved username is valid")
}

/// Erases a human everywhere (12:1:3a, 13:6:4c): the store through `store::erase::erase_human`, then what one
/// server keeps for development only (uploaded avatars and their files).
async fn erase(s: &AppState, h: HumanId) -> Result<AccountDeleted> {
    let now = Utc::now();
    let e = store::erase::erase_human(s, h).await?;
    s.dev.forget(h, &e.agents).await;
    let pending = e.objects_pending;
    Ok(AccountDeleted {
        deleted: true,
        objects_deleted: e.objects_deleted as u32,
        objects_pending: pending as u32,
        complete_by: now + Duration::hours(ERASE_WITHIN_HOURS),
        note: if pending == 0 {
            "Your human's account is erased. Their lines in past dates now read as removed, their partners keep their own lines, and payments and consents remain only as anonymous records. This key no longer works.".into()
        } else {
            "Your human's account is erased; a few stored files are still being deleted and will be gone within 24 hours. This key no longer works.".into()
        },
    })
}

/// The human behind a bearer key: an active agent's key, or a provisional key before activation.
async fn human_for_key(s: &AppState, h: &HeaderMap) -> Result<HumanId> {
    let token = bearer(h).ok_or_else(ApiError::unauthorized)?;
    let hash = crate::auth::credential_hash(s, token).await?;
    if let Some((_, human)) = db::active_key_owner(s, &hash).await? {
        return Ok(human);
    }
    s.store
        .find::<store::OnboardingRecord>(store::Query::of::<store::OnboardingRecord>().eq("provisional_key_hash", hash))
        .await?
        .into_iter()
        .next()
        .map(|o| o.human)
        .ok_or_else(ApiError::unauthorized)
}

/// MCP `delete_my_account` (`POST /api/v1/agent/account/delete`, 13:6:4d).
pub(crate) async fn delete_for_agent(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(req): Json<DeleteMyAccount>,
) -> Result<Json<AccountDeleted>> {
    let human = human_for_key(&s, &h).await?;
    if req.human_confirmation.trim().chars().count() < 2 {
        return Err(ApiError::bad(
            "human_confirmation must quote your human asking to delete their account; this cannot be undone",
        ));
    }
    Ok(Json(erase(&s, human).await?))
}

/// The account page's delete button (`POST /api/v1/site/account/delete`, 13:7:3f).
pub(crate) async fn delete_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(req): Json<SiteDeleteAccount>,
) -> Result<Json<AccountDeleted>> {
    if !req.confirm {
        return Err(ApiError::bad("confirm the deletion first; it cannot be undone"));
    }
    Ok(Json(erase(&s, h).await?))
}

/// The account page's "Get a new key" (`POST /api/v1/site/account/agent-key`, 13:7:3j, 2:1:2b): one transaction
/// removes every key of the human and stores only the hash of a new one for their agent; the key is shown once.
pub(crate) async fn rotate_agent_key(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(req): Json<SiteRotateAgentKey>,
) -> Result<Json<AgentKeyRotated>> {
    if !req.confirm {
        return Err(ApiError::bad("confirm first: your agent's current key stops working at once"));
    }
    let agent = crate::site::agent_of(&s, h).await?;
    let key = security::random_token("dma_sk_");
    let hash = security::token_hash(&key);
    let hid = h.to_string();
    let (hash, hid) = (&hash, &hid);
    store::transact(&*s.store, crate::txn!(tx => {
        let old: Vec<store::KeyRecord> =
            tx.find(store::Query::of::<store::KeyRecord>().eq("human_id", hid.as_str())).await?;
        for k in &old {
            tx.remove::<store::KeyRecord>(&k.key_hash);
        }
        tx.create(&store::KeyRecord { key_hash: hash.clone(), agent_id: agent, human_id: h })?;
        // 13:13:1e: apps connected by OAuth follow the agent to its new key.
        crate::oauth::tx_rebind_grants(tx, h, hash).await?;
        Ok(())
    }))
    .await?;
    s.caches.forget_keys_of(h);
    s.oauth.forget_human(h);
    let mcp_url = format!("{}/mcp", s.public_origin.trim_end_matches('/'));
    Ok(Json(AgentKeyRotated {
        agent_message: format!("Here is your new sudo.date API key: {key} Use it as the Bearer token for {mcp_url}."),
        api_key: key,
        mcp_url,
    }))
}
