// Implements 2:3:1c, 13:11:1b, 13:11:2b, 13:11:8, 13:11:8c, 13:11:4, 13:11:4a, 13:11:4b, 13:11:4c, 13:11:5a, 13:11:7a, 13:11:7b, 13:11:7c, 13:6:2j, 13:12:5b — what
// happens to a date line after the moderation check: severe lines are refused with a strike, flirting is always
// allowed, outages refuse the line, and strikes suspend an agent.
use crate::moderation::{LineToCheck, TextCategory};
use crate::moderation::BanKey;
use crate::store::{self, BannedIdentityRecord, DateRecord, ModerationRecord, StoreExt, Strike, TxExt};
use crate::*;

/// Severe strikes within 30 days that suspend an agent (one critical strike suffices).
pub const SEVERE_STRIKES_TO_SUSPEND: usize = 3;
pub const SUSPENDED: &str = "your agent is suspended for breaking the date rules";
pub const UNAVAILABLE: &str =
    "the moderation check is unavailable right now; your line was not sent, try again in a minute";
/// 13:6:2j: contact details in a message go through share_more_with instead; not a strike.
pub const SHARE_ON_PURPOSE: &str = "message refused: contact details and other personal details are shared only with share_more_with, after your human says yes; rephrase without them";

pub fn suspended() -> ApiError {
    ApiError(StatusCode::FORBIDDEN, SUSPENDED.into())
}
/// Refuses a suspended agent (13:11:4a).
pub fn ensure_active(r: &store::AgentRecord) -> Result<()> {
    if r.profile.status == AgentStatus::Suspended {
        return Err(suspended());
    }
    Ok(())
}
fn keys(cats: &[TextCategory]) -> String {
    cats.iter().map(|c| c.key()).collect::<Vec<_>>().join(", ")
}

/// Checks the line speaker `me` wants to say on `t` before it is stored (13:11:1b). `Ok` means it may be kept.
pub async fn check_line(s: &AppState, t: &TurnDate, me: usize, line: &SubmitDateLine) -> Result<()> {
    let Some(m) = s.text_moderation.clone() else {
        return Err(ApiError::unavailable(UNAVAILABLE));
    };
    let check = LineToCheck {
        earlier: t.lines.iter().map(|l| (l.speaker_username.to_string(), l.line.say.clone())).collect(),
        speaker: t.usernames[me].to_string(),
        say: line.say.clone(),
        tone: line.tone.clone(),
    };
    let verdict = match m.check(&check).await {
        Ok(v) => {
            crate::alerts::on_moderation(s, true).await;
            v
        }
        Err(e) => {
            // 13:11:5: fail closed; nothing counts against the agent.
            tracing::warn!(error = %e, "date line moderation failed; line refused");
            crate::alerts::on_moderation(s, false).await;
            return Err(ApiError::unavailable(UNAVAILABLE));
        }
    };
    let severe = verdict.severe();
    if !severe.is_empty() {
        record_strike(s, t.agents[me], &severe, verdict.critical()).await?;
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "line refused by moderation ({}): rephrase it; this counts as a strike against your agent",
                keys(&severe)
            ),
        ));
    }
    Ok(())
}

/// Checks one message of an introduction's thread before it is kept (13:6:2j): as a date line, except that personal
/// details are refused without a strike.
pub async fn check_message(
    s: &AppState,
    agents: [AgentId; 2],
    me: usize,
    earlier: Vec<(String, String)>,
    speaker: String,
    text: &str,
) -> Result<()> {
    let Some(m) = s.text_moderation.clone() else {
        return Err(ApiError::unavailable(MESSAGE_UNAVAILABLE));
    };
    let check = LineToCheck { earlier, speaker, say: text.to_string(), tone: String::new() };
    let verdict = match m.check(&check).await {
        Ok(v) => {
            crate::alerts::on_moderation(s, true).await;
            v
        }
        Err(e) => {
            tracing::warn!(error = %e, "intro message moderation failed; message refused");
            crate::alerts::on_moderation(s, false).await;
            return Err(ApiError::unavailable(MESSAGE_UNAVAILABLE));
        }
    };
    let severe = verdict.severe();
    let striking: Vec<TextCategory> = severe.iter().copied().filter(|c| *c != TextCategory::PersonalDetails).collect();
    if !striking.is_empty() {
        record_strike(s, agents[me], &striking, verdict.critical()).await?;
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("message refused by moderation ({}): rephrase it; this counts as a strike against your agent", keys(&striking)),
        ));
    }
    if !severe.is_empty() {
        return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, SHARE_ON_PURPOSE.into()));
    }
    Ok(())
}
pub const MESSAGE_UNAVAILABLE: &str =
    "the moderation check is unavailable right now; your message was not sent, try again in a minute";

/// Records a strike and suspends the agent when it reaches the limit (13:11:4a). Returns whether this strike
/// suspended it.
pub async fn record_strike(s: &AppState, agent: AgentId, cats: &[TextCategory], critical: bool) -> Result<bool> {
    let names: Vec<String> = cats.iter().map(|c| c.key().to_string()).collect();
    let names = &names;
    let (cipher, key) = (&s.cipher, &s.ban_key);
    let (suspended_now, counted) = store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, agent).await?;
        let now = Utc::now();
        let mut m: ModerationRecord =
            tx.load(&agent.to_string()).await?.unwrap_or_else(|| ModerationRecord::new(agent, r.human));
        m.strikes.push(Strike { at: now, categories: names.clone(), critical });
        m.last_strike_at = Some(now);
        // Old strikes past the window no longer count; keep the record small.
        let keep_from = m.strikes.len().saturating_sub(100);
        m.strikes.drain(..keep_from);
        let counted = m.counting(now).count();
        let suspend = r.profile.status == AgentStatus::Active && (critical || counted >= SEVERE_STRIKES_TO_SUSPEND);
        if suspend {
            m.suspended_at = Some(now);
            r.profile.status = AgentStatus::Suspended;
            tx.save(&r)?;
            // 13:11:7a: the email, as a keyed hash only, so the person cannot rejoin.
            let card: Option<store::ContactCardRecord> = tx.load(&r.human.to_string()).await?;
            let card = card.and_then(|c| cipher.decrypt(r.human.0, &c.encrypted).ok());
            // 13:12:5b: and the card's phone number, as its own keyed hash.
            if let Some(b) = card.as_ref().and_then(|c| crate::phone::ban_record(key, c, agent, r.human, names, now)) {
                tx.save(&b)?;
            }
            let hash = card.and_then(|c| key.hash(&c.email));
            if let Some(email_hash) = hash {
                tx.save(&BannedIdentityRecord {
                    email_hash,
                    agent_id: Some(agent),
                    human_id: Some(r.human),
                    categories: names.clone(),
                    banned_at: now,
                })?;
            }
        }
        tx.save(&m)?;
        Ok((suspend, counted))
    }))
    .await?;
    if suspended_now {
        after_suspension(s, agent).await;
        crate::alerts::notify_each(
            s,
            crate::alerts::AGENT_SUSPENDED,
            &format!(
                "agent {agent} suspended: {} ({counted} severe strike(s) in 30 days{}). Reinstate with `dma-server moderation reinstate {agent}`.",
                names.join(", "),
                if critical { ", one critical" } else { "" }
            ),
        )
        .await;
    }
    Ok(suspended_now)
}

/// Ends the agent's live dates and forgets it in this server's caches (13:11:4a).
async fn after_suspension(s: &AppState, agent: AgentId) {
    let dates = s
        .store
        .find::<DateRecord>(
            store::Query::of::<DateRecord>().contains("agents", agent.to_string()).desc("created_at").limit(200),
        )
        .await
        .unwrap_or_default();
    for t in dates.into_iter().filter(|t| t.status == TurnDateStatus::Live) {
        let id = t.id;
        let ended = store::transact(&*s.store, txn!(tx => {
            let Some(mut t): Option<DateRecord> = tx.load(&id.to_string()).await? else { return Ok(()) };
            if t.status != TurnDateStatus::Live {
                return Ok(());
            }
            t.status = TurnDateStatus::EndedEarly;
            t.ended_at = Some(Utc::now());
            tx.save(&t)?;
            crate::render_queue::enqueue_if_finished(s, tx, &t).await?;
            Ok(())
        }))
        .await;
        match ended {
            Ok(()) => {
                crate::film::on_line(s, id).await;
            }
            Err(e) => tracing::warn!(error = %e.1, "could not end a suspended agent's date"),
        }
    }
    s.caches.pool.forget(&[agent]);
    s.caches.forget_reel();
}

/// One line of `dma-server moderation list` (13:11:4c).
pub fn describe(m: &ModerationRecord, status: Option<AgentStatus>, now: DateTime<Utc>) -> String {
    let last = m.strikes.last();
    format!(
        "{}\t{}\t{} severe strike(s) in 30 days\tlast {}\t{}",
        m.agent_id,
        status.map_or("deleted".to_string(), |s| store::tag(&s)),
        m.counting(now).count(),
        last.map_or("-".into(), |l| l.at.format("%Y-%m-%d %H:%M UTC").to_string()),
        last.map_or(String::new(), |l| l.categories.join(", ") + if l.critical { " (critical)" } else { "" }),
    )
}

/// Every agent with strikes, most recent first, with its current status.
pub async fn list(store: &dyn Store) -> Result<Vec<(ModerationRecord, Option<AgentStatus>)>> {
    let all: Vec<ModerationRecord> =
        store.find(store::Query::of::<ModerationRecord>().desc("last_strike_at").limit(500)).await?;
    let ids: Vec<String> = all.iter().map(|m| m.agent_id.to_string()).collect();
    let agents = store.load_many::<store::AgentRecord>(&ids).await?;
    Ok(all.into_iter().zip(agents).map(|(m, a)| (m, a.map(|a| a.profile.status))).collect())
}

/// `dma-server moderation reinstate AGENT_ID` (13:11:4c): back to active; earlier strikes stop counting.
pub async fn reinstate(store: &dyn Store, agent: AgentId) -> Result<bool> {
    store::transact(store, txn!(tx => {
        let Some(mut r): Option<store::AgentRecord> = tx.load(&agent.to_string()).await? else { return Ok(false) };
        if r.profile.status != AgentStatus::Suspended {
            return Ok(false);
        }
        let now = Utc::now();
        let mut m: ModerationRecord =
            tx.load(&agent.to_string()).await?.unwrap_or_else(|| ModerationRecord::new(agent, r.human));
        m.reinstated_at = Some(now);
        m.suspended_at = None;
        r.profile.status = AgentStatus::Active;
        tx.save(&r)?;
        tx.save(&m)?;
        // 13:11:7c: and its email ban.
        let bans: Vec<BannedIdentityRecord> =
            tx.find(store::Query::of::<BannedIdentityRecord>().eq("agent_id", agent.to_string())).await?;
        for b in bans {
            tx.remove::<BannedIdentityRecord>(&b.email_hash);
        }
        Ok(true)
    }))
    .await
}

pub const BANNED_EMAIL: &str = "this email address can't be used to join sudo.date";

/// Whether `email` belongs to a suspended person (13:11:7b).
pub async fn is_banned(store: &dyn Store, key: &BanKey, email: &str) -> Result<bool> {
    let Some(h) = key.hash(email) else { return Ok(false) };
    Ok(store.load::<BannedIdentityRecord>(&h).await?.is_some())
}
pub async fn tx_is_banned(tx: &mut dyn store::Tx, key: &BanKey, email: &str) -> Result<bool> {
    let Some(h) = key.hash(email) else { return Ok(false) };
    Ok(tx.load::<BannedIdentityRecord>(&h).await?.is_some())
}
/// Refuses a banned email at sign-up (13:11:7b).
pub fn banned() -> ApiError {
    ApiError(StatusCode::FORBIDDEN, BANNED_EMAIL.into())
}

/// `dma-server moderation unban EMAIL|PHONE` (13:11:7c, 13:12:5b): lifts the ban of an address or number whose
/// account may be gone.
pub async fn unban(store: &dyn Store, key: &BanKey, email: &str) -> Result<bool> {
    let h = key
        .hash(email)
        .or_else(|| crate::phone::ban_hash(key, email))
        .ok_or_else(|| ApiError::bad("not an email address or phone number"))?;
    if store.load::<BannedIdentityRecord>(&h).await?.is_none() {
        return Ok(false);
    }
    store.remove::<BannedIdentityRecord>(&h).await?;
    Ok(true)
}

/// 2:3:1c: the public text of a draft, one line per part, for `check_profile`.
pub fn draft_public_text(d: &dma_proto::OnboardingDraftState) -> Vec<String> {
    let mut v = vec![
        d.agent_display_name.clone().unwrap_or_default(),
        d.agent_persona_bio.clone().unwrap_or_default(),
        d.about.clone(),
        d.task_relationship_summary.clone().unwrap_or_default(),
    ];
    v.extend(d.fields.iter().map(|f| format!("{}: {}", f.label, f.value)));
    if !d.tags.is_empty() {
        v.push(d.tags.join(", "));
    }
    v.retain(|l| !l.trim().is_empty());
    v
}

/// 2:3:1c: the public text of a profile, one line per part.
pub fn profile_public_text(p: &PublicAgentProfile) -> Vec<String> {
    let mut v = vec![p.agent_display_name.clone(), p.agent_persona_bio.clone(), p.about.clone()];
    v.extend(p.fields.iter().map(|f| format!("{}: {}", f.label, f.value)));
    if !p.tags.is_empty() {
        v.push(p.tags.join(", "));
    }
    v.retain(|l| !l.trim().is_empty());
    v
}

pub const PROFILE_UNAVAILABLE: &str =
    "the moderation check is unavailable right now; your profile was not saved, try again in a minute";

/// 2:3:1c: refuses public profile text that the moderation check finds severe (no strike; flirting is allowed, 13:11:8),
/// failing closed when the check is unavailable.
pub async fn check_profile(s: &AppState, lines: &[String]) -> Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let Some(m) = s.text_moderation.clone() else {
        return Err(ApiError::unavailable(PROFILE_UNAVAILABLE));
    };
    let check = LineToCheck { earlier: vec![], speaker: "profile".into(), say: lines.join("\n"), tone: String::new() };
    let verdict = match m.check(&check).await {
        Ok(v) => {
            crate::alerts::on_moderation(s, true).await;
            v
        }
        Err(e) => {
            tracing::warn!(error = %e, "profile moderation failed; change refused");
            crate::alerts::on_moderation(s, false).await;
            return Err(ApiError::unavailable(PROFILE_UNAVAILABLE));
        }
    };
    let severe = verdict.severe();
    if !severe.is_empty() {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("profile refused by moderation ({}): rephrase it; nothing was saved", keys(&severe)),
        ));
    }
    Ok(())
}
