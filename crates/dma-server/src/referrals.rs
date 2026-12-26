// Implements 13:17:1, 13:17:1a, 13:17:1b, 13:17:1c — every human's personal invite link: its code, the `/i/{code}`
// redirect, and accepting it as an invite.
// Implements 13:17:2, 13:17:2a, 13:17:2b, 13:17:2c — when a referral counts, checked again and paid once in one
// transaction.
// Implements 13:17:3, 13:17:3a, 13:17:3b, 13:17:3c, 13:17:3d — the reward ladder, its counters and ledger.
// Implements 13:17:4, 13:17:4a, 13:17:4b, 13:17:4c, 13:17:5a — what humans, agents and the operator are shown.
// Implements 13:17:6, 13:17:6a, 13:17:6b — the link as a multi-use invite: disabling it, its daily limit, its log.
use crate::store::{
    AgentRecord, DateRecord, ReferralClaimRecord, ReferralCodeRecord, ReferralRecord, ReferralRewardRecord,
    ReferralStatus, ReferralTotalsRecord, Tx, TxExt,
};
use crate::*;
use store::StoreExt;

/// Every referral code starts with this (13:17:1a).
pub const PREFIX: &str = "ref-";
/// The code's characters: lower-case letters and digits that cannot be misread.
const ALPHABET: &[u8] = b"23456789abcdefghjkmnpqrstuvwxyz";
const LEN: usize = 10;
/// 13:17:3a: the referrals whose free extras are paid; the count and tiers go on.
pub const PER_REFERRAL_CAP: u32 = 25;
/// 13:17:3a: the credit tier.
pub const CREDIT_TIER: u32 = 3;
pub const CREDIT_CENTS: i64 = 500;
/// 13:17:3a: the comped tier.
pub const COMP_TIER: u32 = 10;
pub const COMP_DAYS: i64 = 30;
/// 13:17:4c: at most one share suggestion a week.
pub const SHARE_HINT_DAYS: i64 = 7;
/// 13:17:6b: new humans one link admits in 24 hours unless `DMA_INVITE_LINK_DAILY_CAP` says otherwise.
pub const DEFAULT_DAILY_CAP: u32 = 50;
/// 13:17:6b: the refusal at the limit.
pub const FULL_TODAY: &str = "This invite link has had all the sign-ups it can take today. Try again tomorrow, or join the waitlist.";
/// 13:17:2b: a referrer's pending referrals checked when their account page loads.
const PENDING_CHECKED: usize = 20;

/// A fresh referral code (13:17:1a).
pub fn new_code() -> String {
    use rand::Rng;
    let mut r = rand::rngs::OsRng;
    let tail: String = (0..LEN).map(|_| ALPHABET[r.gen_range(0..ALPHABET.len())] as char).collect();
    format!("{PREFIX}{tail}")
}

/// Whether `code` has the shape of a referral code, so only those are looked up.
#[must_use]
pub fn looks_referral(code: &str) -> bool {
    code.strip_prefix(PREFIX).is_some_and(|r| r.len() == LEN && r.bytes().all(|b| ALPHABET.contains(&b)))
}

/// `{origin}/i/{code}` (13:17:1b).
#[must_use]
pub fn link(origin: &str, code: &str) -> String {
    format!("{}/i/{code}", origin.trim_end_matches('/'))
}

/// What a referral code does now (13:17:1c, 13:17:6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeState {
    /// Not a code, an erased human's, one the operator disabled, or its human has no active agent.
    Unknown,
    /// Admits a new human, attributed to this human.
    Live(HumanId),
    /// 13:17:6b: at its limit for the last 24 hours.
    Full(HumanId),
}

/// The sign-ups of the last 24 hours.
fn recent(uses: &[DateTime<Utc>], now: DateTime<Utc>) -> Vec<DateTime<Utc>> {
    uses.iter().copied().filter(|t| *t > now - Duration::hours(24)).collect()
}
fn at_cap(cap: u32, n: usize) -> bool {
    cap > 0 && n >= cap as usize
}

/// 13:17:1c, 13:17:6: what a code does now, read outside any transaction.
pub async fn code_state(s: &AppState, code: &str) -> Result<CodeState> {
    if !looks_referral(code) {
        return Ok(CodeState::Unknown);
    }
    let Some(r) = s.store.load::<ReferralCodeRecord>(code).await? else { return Ok(CodeState::Unknown) };
    if r.disabled_at.is_some() || db::agent_of_human(s, r.human_id).await?.is_none() {
        return Ok(CodeState::Unknown);
    }
    if at_cap(s.invite_link_daily_cap, recent(&r.uses, Utc::now()).len()) {
        return Ok(CodeState::Full(r.human_id));
    }
    Ok(CodeState::Live(r.human_id))
}

/// 13:17:1c: the human a referral code names, while they have an active agent and the code is live (13:17:6).
pub async fn referrer_of(s: &AppState, code: &str) -> Result<Option<HumanId>> {
    Ok(match code_state(s, code).await? {
        CodeState::Live(h) => Some(h),
        _ => None,
    })
}

/// 13:17:6b: counts one sign-up through `code` inside the transaction that creates `referred`, checking again that
/// the code is enabled and under its limit, so racing sign-ups never pass it.
pub async fn tx_use(tx: &mut dyn Tx, code: &str, cap: u32, referrer: HumanId, referred: HumanId) -> Result<()> {
    let Some(mut r) = tx.load::<ReferralCodeRecord>(code).await? else { return Err(crate::invites::unknown_code()) };
    if r.disabled_at.is_some() {
        return Err(crate::invites::unknown_code());
    }
    let now = Utc::now();
    r.uses = recent(&r.uses, now);
    if at_cap(cap, r.uses.len()) {
        tracing::warn!(code, %referrer, uses = r.uses.len(), cap, "referral invite refused: daily limit");
        return Err(ApiError(StatusCode::FORBIDDEN, FULL_TODAY.into()));
    }
    r.uses.push(now);
    tracing::info!(code, %referrer, %referred, uses_24h = r.uses.len(), "referral invite used");
    tx.save(&r)?;
    Ok(())
}

/// 13:17:6a: disables or enables a human's code (`target` is a code, a human id or `@username`); the line to print.
pub async fn set_disabled(store: &dyn Store, target: &str, disabled: bool, reason: Option<&str>) -> Result<String> {
    let t = target.trim();
    let code = if looks_referral(t) {
        t.to_string()
    } else {
        let h = resolve(store, t).await?;
        let totals: Option<ReferralTotalsRecord> = store.load(&h.to_string()).await?;
        totals.and_then(|x| x.code).ok_or_else(|| ApiError::bad(format!("{t} has no invite link yet")))?
    };
    let code = &code;
    let reason = &reason.map(str::to_string);
    let r = store::transact(
        store,
        txn!(tx => {
            let mut r = tx
                .load::<ReferralCodeRecord>(code)
                .await?
                .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no invite code {code}")))?;
            if disabled {
                r.disabled_at.get_or_insert_with(Utc::now);
                r.disabled_reason.clone_from(reason);
            } else {
                r.disabled_at = None;
                r.disabled_reason = None;
            }
            tx.save(&r)?;
            Ok(r)
        }),
    )
    .await?;
    tracing::info!(code = %r.code, human = %r.human_id, disabled, "referral invite code changed by the operator");
    Ok(format!("{} {} ({})", r.code, if disabled { "disabled" } else { "enabled" }, who(store, r.human_id).await?))
}

async fn totals(s: &AppState, human: HumanId) -> Result<ReferralTotalsRecord> {
    Ok(s.store
        .load::<ReferralTotalsRecord>(&human.to_string())
        .await?
        .unwrap_or_else(|| ReferralTotalsRecord { human_id: human, ..Default::default() }))
}
async fn tx_totals(tx: &mut dyn Tx, human: HumanId) -> Result<ReferralTotalsRecord> {
    Ok(tx
        .load::<ReferralTotalsRecord>(&human.to_string())
        .await?
        .unwrap_or_else(|| ReferralTotalsRecord { human_id: human, ..Default::default() }))
}

/// 13:17:1a: the human's code, made the first time it is asked for; racing first reads make one.
pub async fn code_of(s: &AppState, human: HumanId) -> Result<String> {
    if let Some(c) = totals(s, human).await?.code {
        return Ok(c);
    }
    let code = new_code();
    let code = &code;
    store::transact(
        &*s.store,
        txn!(tx => {
            let mut t = tx_totals(tx, human).await?;
            if let Some(c) = t.code.clone() {
                return Ok(c);
            }
            tx.create(&ReferralCodeRecord {
                code: code.clone(),
                human_id: human,
                created_at: Utc::now(),
                disabled_at: None,
                disabled_reason: None,
                uses: vec![],
            })?;
            t.code = Some(code.clone());
            tx.save(&t)?;
            Ok(code.clone())
        }),
    )
    .await
}

/// 13:17:3b: the free voiced dates or live streams a human's referrals added to their first 5.
pub async fn bonus(s: &AppState, human: HumanId, extra: crate::free_first::Extra) -> Result<u32> {
    let Some(t) = s.store.load::<ReferralTotalsRecord>(&human.to_string()).await? else { return Ok(0) };
    Ok(match extra {
        crate::free_first::Extra::Voiced => t.voiced_bonus,
        crate::free_first::Extra::Stream => t.stream_bonus,
    })
}

/// 13:17:3b: whether a referral tier has this human comped now.
pub async fn comped_now(store: &dyn Store, human: HumanId) -> Result<bool> {
    let t: Option<ReferralTotalsRecord> = store.load(&human.to_string()).await?;
    Ok(t.and_then(|t| t.comped_until).is_some_and(|u| u > Utc::now()))
}
/// `comped_now`, read inside the caller's transaction.
pub async fn tx_comped_now(tx: &mut dyn Tx, human: HumanId) -> Result<bool> {
    let t: Option<ReferralTotalsRecord> = tx.load(&human.to_string()).await?;
    Ok(t.and_then(|t| t.comped_until).is_some_and(|u| u > Utc::now()))
}

/// One reward of the ladder (13:17:3a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reward {
    VoicedDate,
    LiveStream,
    /// Cents of wallet credit.
    Credit(i64),
    /// Days of comped extras.
    CompedDays(i64),
}
impl Reward {
    #[must_use]
    pub fn kind(self) -> &'static str {
        match self {
            Self::VoicedDate => "voiced_date",
            Self::LiveStream => "live_stream",
            Self::Credit(_) => "credit",
            Self::CompedDays(_) => "comped_days",
        }
    }
    #[must_use]
    pub fn amount(self) -> i64 {
        match self {
            Self::VoicedDate | Self::LiveStream => 1,
            Self::Credit(c) => c,
            Self::CompedDays(d) => d,
        }
    }
}

/// 13:17:3a: what the referrer gets for their `n`th counted referral.
#[must_use]
pub fn referrer_rewards(n: u32) -> Vec<Reward> {
    let mut v = vec![];
    if n <= PER_REFERRAL_CAP {
        v.extend([Reward::VoicedDate, Reward::LiveStream]);
    }
    if n == CREDIT_TIER {
        v.push(Reward::Credit(CREDIT_CENTS));
    }
    if n == COMP_TIER {
        v.push(Reward::CompedDays(COMP_DAYS));
    }
    v
}

/// 13:17:3a: the next tier after `n` counted referrals: where it is and what it gives.
#[must_use]
pub fn next_tier(prices: &crate::purchases::Prices, n: u32) -> Option<ReferralNextTier> {
    let (at, reward) = if n < CREDIT_TIER {
        (CREDIT_TIER, format!("{} of credit", prices.words(CREDIT_CENTS)))
    } else if n < COMP_TIER {
        (COMP_TIER, format!("{COMP_DAYS} days of free extras"))
    } else {
        return None;
    };
    Some(ReferralNextTier { at, more: at - n, reward })
}

/// 13:17:4a: the one line to tell the human.
#[must_use]
pub fn note(next: Option<&ReferralNextTier>, n: u32) -> String {
    match next {
        Some(t) => format!(
            "Share your link: {} more sign-up{} gets {}. Each friend who joins and goes on a date also gets you a free voiced date and a free live stream.",
            t.more,
            if t.more == 1 { "" } else { "s" },
            t.reward
        ),
        None if n < PER_REFERRAL_CAP => {
            "Share your link: each friend who joins and goes on a date gets you a free voiced date and a free live stream.".into()
        }
        None => "Thanks for sharing sudo.date: your link has earned every reward it can.".into(),
    }
}

/// 13:17:4a: the human's link, counts, what it earned and the next tier.
pub async fn summary(s: &AppState, human: HumanId) -> Result<ReferralSummary> {
    let code = code_of(s, human).await?;
    let t = totals(s, human).await?;
    let pending = s
        .store
        .count(
            &store::Query::of::<ReferralRecord>()
                .eq("referrer", human.to_string())
                .eq("status", store::tag(&ReferralStatus::Pending)),
        )
        .await?;
    let next = next_tier(&s.prices, t.qualified);
    Ok(ReferralSummary {
        link: link(&s.public_origin, &code),
        code,
        referrals: t.qualified,
        pending: u32::try_from(pending).unwrap_or(u32::MAX),
        earned: ReferralEarned {
            voiced_dates: t.voiced_bonus,
            live_streams: t.stream_bonus,
            credit_cents: t.credit_cents,
            credit: s.prices.words(t.credit_cents),
            comped_until: t.comped_until.filter(|u| *u > Utc::now()),
        },
        note: note(next.as_ref(), t.qualified),
        next_tier: next,
    })
}

/// 13:17:1d: the referral a new human's sign-up records, inside the transaction that creates them.
pub fn tx_attribute(tx: &mut dyn Tx, referred: HumanId, referrer: HumanId, code: &str, self_referral: bool) -> Result<()> {
    if referred == referrer {
        return Ok(());
    }
    tx.create(&ReferralRecord {
        referred,
        referrer,
        code: code.to_string(),
        created_at: Utc::now(),
        status: if self_referral { ReferralStatus::Refused } else { ReferralStatus::Pending },
        reason: self_referral.then(|| "self_referral".into()),
        qualified_at: None,
        rewards: vec![],
    })
}

/// 13:17:2a: the identity claims (email, phone) a referral compares and counts.
async fn identity_claims(s: &AppState, human: HumanId) -> Result<Vec<crate::free_first::Claim>> {
    Ok(crate::free_first::claims(s, human).await?.into_iter().filter(|c| c.kind != "human").collect())
}

/// 13:17:2a: the activity check: an active agent that said at least two lines on a date that has ended.
async fn has_dated(s: &AppState, human: HumanId) -> Result<bool> {
    let Some(a) = db::agent_of_human(s, human).await? else { return Ok(false) };
    let id = a.agent_id();
    let ended = vec![store::tag(&TurnDateStatus::Completed), store::tag(&TurnDateStatus::EndedEarly)];
    let dates: Vec<DateRecord> = s
        .store
        .find(store::Query::of::<DateRecord>().contains("agents", id.to_string()).is_in("status", ended).limit(20))
        .await?;
    Ok(dates.iter().any(|d| d.date.lines.iter().filter(|l| l.speaker == id).count() >= 2))
}

async fn refuse(s: &AppState, referred: HumanId, reason: &'static str) -> Result<()> {
    store::transact(
        &*s.store,
        txn!(tx => {
            let Some(mut r) = tx.load::<ReferralRecord>(&referred.to_string()).await? else { return Ok(()) };
            if r.status == ReferralStatus::Pending {
                r.status = ReferralStatus::Refused;
                r.reason = Some(reason.into());
                tx.save(&r)?;
            }
            Ok(())
        }),
    )
    .await
}

/// 13:17:2a, 13:17:2c: checks the referral that brought `referred` and pays it, once, when it counts. Returns
/// whether this call paid it.
pub async fn check(s: &AppState, referred: HumanId) -> Result<bool> {
    let Some(r) = s.store.load::<ReferralRecord>(&referred.to_string()).await? else { return Ok(false) };
    if r.status != ReferralStatus::Pending {
        return Ok(false);
    }
    if !crate::free_first::verified(s, referred).await? || !has_dated(s, referred).await? {
        return Ok(false);
    }
    let mine = identity_claims(s, referred).await?;
    if mine.is_empty() {
        return Ok(false);
    }
    let theirs = identity_claims(s, r.referrer).await?;
    if mine.iter().any(|c| theirs.iter().any(|t| t.hash == c.hash)) {
        refuse(s, referred, "shared_identity").await?;
        return Ok(false);
    }
    for c in &mine {
        if s.store.load::<ReferralClaimRecord>(&c.hash).await?.is_some() {
            refuse(s, referred, "identity_already_referred").await?;
            return Ok(false);
        }
    }
    let referrer = r.referrer;
    let (mine, comp) = (&mine, &s.comp_emails);
    let paid = store::transact(
        &*s.store,
        txn!(tx => {
            let Some(mut r) = tx.load::<ReferralRecord>(&referred.to_string()).await? else { return Ok(None) };
            if r.status != ReferralStatus::Pending {
                return Ok(None);
            }
            for c in mine {
                if tx.load::<ReferralClaimRecord>(&c.hash).await?.is_some() {
                    r.status = ReferralStatus::Refused;
                    r.reason = Some("identity_already_referred".into());
                    tx.save(&r)?;
                    return Ok(None);
                }
            }
            let now = Utc::now();
            let comped_referrer = crate::comp::tx_is_comped(tx, comp, referrer).await?;
            let comped_referred = crate::comp::tx_is_comped(tx, comp, referred).await?;
            let mut theirs = tx_totals(tx, referrer).await?;
            let mut mine_t = tx_totals(tx, referred).await?;
            let mut credit = 0;
            for c in mine {
                tx.create(&ReferralClaimRecord { claim_hash: c.hash.clone(), kind: c.kind.to_string(), counted_at: now })?;
            }
            theirs.qualified += 1;
            let mut ids = vec![];
            let mut pay = |tx: &mut dyn Tx, t: &mut ReferralTotalsRecord, w: Reward, comped: bool| -> Result<()> {
                let id = format!("{referred}:{}:{}", t.human_id, w.kind());
                tx.create(&ReferralRewardRecord {
                    id: id.clone(),
                    human_id: t.human_id,
                    referral: referred,
                    kind: w.kind().into(),
                    amount: w.amount(),
                    comped,
                    created_at: now,
                })?;
                ids.push(id);
                if comped {
                    return Ok(());
                }
                match w {
                    Reward::VoicedDate => t.voiced_bonus += 1,
                    Reward::LiveStream => t.stream_bonus += 1,
                    Reward::Credit(c) => {
                        t.credit_cents += c;
                        credit += c;
                    }
                    Reward::CompedDays(d) => {
                        let from = t.comped_until.filter(|u| *u > now).unwrap_or(now);
                        t.comped_until = Some(from + Duration::days(d));
                    }
                }
                Ok(())
            };
            for w in referrer_rewards(theirs.qualified) {
                pay(tx, &mut theirs, w, comped_referrer)?;
            }
            pay(tx, &mut mine_t, Reward::VoicedDate, comped_referred)?;
            if credit > 0 {
                crate::wallet::tx_grant(tx, referrer, credit, json!({"referral": referred}), now).await?;
            }
            tx.save(&theirs)?;
            tx.save(&mine_t)?;
            r.status = ReferralStatus::Qualified;
            r.qualified_at = Some(now);
            r.rewards = ids;
            tx.save(&r)?;
            Ok(Some(()))
        }),
    )
    .await?;
    Ok(paid.is_some())
}

/// 13:17:2b: `check`, with a failure logged rather than passed on, for the places that check in passing.
pub async fn check_quietly(s: &AppState, referred: HumanId) {
    if let Err(e) = check(s, referred).await {
        tracing::warn!(human = %referred, error = %e.1, "referral check failed");
    }
}

/// 13:17:2b: a date has ended: both its humans' referrals are checked.
pub async fn after_date(s: &AppState, t: &DateRecord) {
    if t.date.status == TurnDateStatus::Live {
        return;
    }
    for h in t.humans {
        check_quietly(s, h).await;
    }
}

/// 13:17:2b: the referrer's newest pending referrals, checked when their account page loads.
pub async fn check_referrer(s: &AppState, referrer: HumanId) {
    let q = store::Query::of::<ReferralRecord>()
        .eq("referrer", referrer.to_string())
        .eq("status", store::tag(&ReferralStatus::Pending))
        .desc("created_at")
        .limit(PENDING_CHECKED);
    match s.store.find::<ReferralRecord>(q).await {
        Ok(v) => {
            for r in v {
                check_quietly(s, r.referred).await;
            }
        }
        Err(e) => tracing::warn!(error = %e.1, "pending referrals not read"),
    }
}

/// 13:17:4c: the share suggestion an ended date's `next_steps` ends with, at most once a week per human.
pub async fn share_hint(s: &AppState, human: HumanId, date: DateId) -> Result<Option<String>> {
    let now = Utc::now();
    let fresh = |t: &ReferralTotalsRecord| match t.share_hint {
        Some((d, _)) if d == date => Some(true),
        Some((_, at)) if now - at < Duration::days(SHARE_HINT_DAYS) => None,
        _ => Some(false),
    };
    match fresh(&totals(s, human).await?) {
        None => return Ok(None),
        Some(true) => {}
        Some(false) => {
            let took = store::transact(
                &*s.store,
                txn!(tx => {
                    let mut t = tx_totals(tx, human).await?;
                    match fresh(&t) {
                        None => Ok(false),
                        Some(true) => Ok(true),
                        Some(false) => {
                            t.share_hint = Some((date, now));
                            tx.save(&t)?;
                            Ok(true)
                        }
                    }
                }),
            )
            .await?;
            if !took {
                return Ok(None);
            }
        }
    }
    let sum = summary(s, human).await?;
    Ok(Some(format!(
        "If your human enjoyed this date, you may mention once that they can invite friends with their own link, {}: {} Don't bring it up again unless they ask.",
        sum.link, sum.note
    )))
}

/// `GET /i/{code}` (13:17:1b): to the landing page with the code filled in and, for a live code, the sharer's agent
/// as the date target, on the sign-up section (13:17:6).
pub(crate) async fn redirect(State(s): State<AppState>, Path(code): Path<String>) -> Response {
    let to = match dma_proto::site::clean_invite_code(&code) {
        Some(c) => {
            let target = match code_state(&s, &c).await {
                Ok(CodeState::Live(h) | CodeState::Full(h)) => db::agent_of_human(&s, h).await.ok().flatten(),
                _ => None,
            };
            match target {
                Some(a) => format!("/?invite={c}&with={}#join", a.profile.username.as_str()),
                None => format!("/?invite={c}"),
            }
        }
        None => "/".into(),
    };
    (StatusCode::FOUND, [("location", to), ("cache-control", "no-store".into())]).into_response()
}

/// MCP `get_invite_link` (`GET /api/v1/agent/invite_link`, 13:17:4b).
pub(crate) async fn invite_link(State(s): State<AppState>, AgentAuth(a): AgentAuth) -> Result<Json<ReferralSummary>> {
    let r = db::agent_req(&s, a).await?;
    Ok(Json(summary(&s, r.human).await?))
}

/// How the operator commands name a human: `@username` when they have an agent, else `human <id>`.
async fn who(store: &dyn Store, h: HumanId) -> Result<String> {
    let a: Vec<AgentRecord> = store.find(store::Query::of::<AgentRecord>().eq("human_id", h.to_string())).await?;
    Ok(match a.first() {
        Some(a) => format!("@{}", a.profile.username.as_str()),
        None => format!("human {h}"),
    })
}

fn status_word(r: &ReferralRecord) -> String {
    let s = store::tag(&r.status);
    match &r.reason {
        Some(why) => format!("{s} ({why})"),
        None => s,
    }
}

/// `dma-server referrals list` (13:17:5a): the newest referrals first.
pub async fn list(store: &dyn Store, limit: usize) -> Result<Vec<String>> {
    let mut v: Vec<ReferralRecord> = store.find(store::Query::of::<ReferralRecord>()).await?;
    v.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    v.truncate(limit);
    let mut out = vec![];
    for r in v {
        out.push(format!(
            "{}  {} -> {}  {}",
            r.created_at.format("%Y-%m-%d %H:%M"),
            who(store, r.referrer).await?,
            who(store, r.referred).await?,
            status_word(&r)
        ));
    }
    Ok(out)
}

/// The human an operator names: a human id or `@username`.
pub async fn resolve(store: &dyn Store, target: &str) -> Result<HumanId> {
    let t = target.trim();
    if let Some(u) = t.strip_prefix('@') {
        let a: Vec<AgentRecord> = store.find(store::Query::of::<AgentRecord>().eq("username", u.to_lowercase())).await?;
        return a.first().map(|a| a.human).ok_or_else(|| ApiError::bad(format!("no agent @{u}")));
    }
    t.parse::<uuid::Uuid>().map(HumanId).map_err(|_| ApiError::bad("give a human id or @username"))
}

/// `dma-server referrals show HUMAN` (13:17:5a).
pub async fn show(store: &dyn Store, origin: &str, human: HumanId) -> Result<String> {
    use std::fmt::Write as _;
    let t: ReferralTotalsRecord = store
        .load(&human.to_string())
        .await?
        .unwrap_or_else(|| ReferralTotalsRecord { human_id: human, ..Default::default() });
    let mut o = String::new();
    let _ = writeln!(o, "{} ({human})", who(store, human).await?);
    match &t.code {
        Some(c) => {
            let _ = writeln!(o, "link: {}", link(origin, c));
            if let Some(r) = store.load::<ReferralCodeRecord>(c).await? {
                let state = match (&r.disabled_at, &r.disabled_reason) {
                    (Some(at), Some(why)) => format!("disabled {} ({why})", at.format("%Y-%m-%d %H:%M")),
                    (Some(at), None) => format!("disabled {}", at.format("%Y-%m-%d %H:%M")),
                    (None, _) => "enabled".into(),
                };
                let _ = writeln!(o, "code: {state}  sign-ups in the last 24 hours: {}", recent(&r.uses, Utc::now()).len());
            }
        }
        None => {
            let _ = writeln!(o, "link: not made yet");
        }
    }
    let _ = writeln!(
        o,
        "counted: {}  earned: {} voiced, {} streams, {} cents credit, comped until {}",
        t.qualified,
        t.voiced_bonus,
        t.stream_bonus,
        t.credit_cents,
        t.comped_until.map_or("-".into(), |u| u.format("%Y-%m-%d").to_string())
    );
    if let Some(r) = store.load::<ReferralRecord>(&human.to_string()).await? {
        let _ = writeln!(o, "brought by: {}  {}", who(store, r.referrer).await?, status_word(&r));
    }
    let made: Vec<ReferralRecord> = store
        .find(store::Query::of::<ReferralRecord>().eq("referrer", human.to_string()).desc("created_at").limit(500))
        .await?;
    let _ = writeln!(o, "referrals made: {}", made.len());
    for r in made {
        let _ = writeln!(o, "  {}  {}  {}", r.created_at.format("%Y-%m-%d %H:%M"), who(store, r.referred).await?, status_word(&r));
    }
    let rewards: Vec<ReferralRewardRecord> = store
        .find(store::Query::of::<ReferralRewardRecord>().eq("human_id", human.to_string()).desc("created_at").limit(500))
        .await?;
    let _ = writeln!(o, "reward ledger: {}", rewards.len());
    for w in rewards {
        let _ = writeln!(
            o,
            "  {}  {} {}{}  (referral of {})",
            w.created_at.format("%Y-%m-%d %H:%M"),
            w.kind,
            w.amount,
            if w.comped { " comped: nothing added" } else { "" },
            who(store, w.referral).await?
        );
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_have_their_shape() {
        for _ in 0..50 {
            let c = new_code();
            assert!(looks_referral(&c), "{c}");
            assert!(dma_proto::site::clean_invite_code(&c).is_some());
            assert!(!crate::invites::looks_personal(&c));
        }
        assert!(!looks_referral("ref-0123456789"));
        assert!(!looks_referral("ref-abc"));
        assert!(!looks_referral("inv-abcdefghjk"));
    }

    #[test]
    fn the_ladder() {
        assert_eq!(referrer_rewards(1), vec![Reward::VoicedDate, Reward::LiveStream]);
        assert_eq!(referrer_rewards(3), vec![Reward::VoicedDate, Reward::LiveStream, Reward::Credit(500)]);
        assert_eq!(referrer_rewards(10), vec![Reward::VoicedDate, Reward::LiveStream, Reward::CompedDays(30)]);
        assert_eq!(referrer_rewards(25), vec![Reward::VoicedDate, Reward::LiveStream]);
        assert!(referrer_rewards(26).is_empty());
        let p = crate::purchases::Prices::default();
        let n = next_tier(&p, 1).unwrap();
        assert_eq!((n.at, n.more), (3, 2));
        assert_eq!(note(Some(&n), 1).split('.').next().unwrap(), "Share your link: 2 more sign-ups gets $5");
        assert_eq!(next_tier(&p, 3).unwrap().at, 10);
        assert!(next_tier(&p, 10).is_none());
    }
}
