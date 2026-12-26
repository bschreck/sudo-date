// Implements 13:5:5, 13:5:5a, 13:5:5c, 13:5:5d — every human's first 5 voiced dates are free up to 5 minutes each:
// counted per human and per verified identity, as keyed one-way claims that outlive the account.
// Implements 13:5:5a, 13:5:5e, 13:5:5g — only for a human with a verified email (not disposable) or phone.
// Implements 13:17:3b — referrals add to both counts.
// Implements 13:5:6, 13:5:6a, 13:5:6d — the first live stream is free on the same terms, with its own claims.
use crate::store::{
    self, ContactCardRecord, FreeStreamRecord, FreeVoicedRecord, HumanRecord, LoginPhoneRecord,
    PurchaseRecord, Query, StoreExt, TxExt,
};
use crate::{AppState, Result};
use dma_domain::HumanId;
use dma_proto::{HumanContactCard, PurchaseItem, PurchaseStatus};

/// 13:5:6: how many live streams each human gets free.
pub const FREE_STREAMS: u32 = 5;
/// 13:5:5: how many voiced dates each human gets free, up to 5 minutes each.
pub const FREE_VOICED: u32 = 5;

/// Which free first extra (13:5:5, 13:5:6): each has its own claims, so using one never uses the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extra {
    /// 13:5:5: the first voiced date, up to 5 minutes.
    Voiced,
    /// 13:5:6: the first live stream.
    Stream,
}
impl Extra {
    /// The extra's own hash purposes (13:5:6a): `human`, `email`, `phone`.
    fn purposes(self) -> [&'static str; 3] {
        match self {
            Self::Voiced => ["free-voiced-human", "free-voiced-email", "free-voiced-phone"],
            Self::Stream => ["free-stream-human", "free-stream-email", "free-stream-phone"],
        }
    }
    /// The purchase item a human may have paid for before (13:5:5d, 13:5:6d).
    #[must_use]
    pub fn item(self) -> PurchaseItem {
        match self {
            Self::Voiced => PurchaseItem::VoicedDate,
            Self::Stream => PurchaseItem::LiveStream,
        }
    }
    /// How many of this extra each human gets free (13:5:5, 13:5:6).
    #[must_use]
    pub fn free(self) -> u32 {
        match self {
            Self::Voiced => FREE_VOICED,
            Self::Stream => FREE_STREAMS,
        }
    }
    /// The extra free first for this item, if any.
    #[must_use]
    pub fn of(item: PurchaseItem) -> Option<Self> {
        match item {
            PurchaseItem::VoicedDate => Some(Self::Voiced),
            PurchaseItem::LiveStream => Some(Self::Stream),
            _ => None,
        }
    }
}

/// One claim a free first extra makes: its extra, kind (`human`, `email`, `phone`) and keyed hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub extra: Extra,
    pub kind: &'static str,
    pub hash: String,
}

/// 13:5:5a: the free voiced date's claims of this human.
pub async fn claims(s: &AppState, human: HumanId) -> Result<Vec<Claim>> {
    claims_of(s, human, Extra::Voiced).await
}

/// 13:5:5a, 13:5:6a: the claims of this human for one extra: their id, the card's normalised address, the account
/// email when it is a real one, and the card's phone when it is their verified sign-in number. Duplicates are dropped.
pub async fn claims_of(s: &AppState, human: HumanId, extra: Extra) -> Result<Vec<Claim>> {
    let key = &s.ban_key;
    let [p_human, p_email, p_phone] = extra.purposes();
    let mut out = vec![Claim {
        extra,
        kind: "human",
        hash: key.keyed_hash(p_human, &human.to_string()),
    }];
    let mut push = |c: Claim| {
        if !out.contains(&c) {
            out.push(c);
        }
    };
    if let Some(h) = s.store.load::<HumanRecord>(&human.to_string()).await?
        && !h
            .email
            .trim()
            .to_lowercase()
            .ends_with("@agent-only.invalid")
        && let Some(hash) = key.purpose_hash(p_email, &h.email)
    {
        push(Claim {
            extra,
            kind: "email",
            hash,
        });
    }
    if let Some(r) = s
        .store
        .load::<ContactCardRecord>(&human.to_string())
        .await?
    {
        let card: HumanContactCard = s.cipher.decrypt(human.0, &r.encrypted)?;
        if let Some(hash) = key.purpose_hash(p_email, &card.email) {
            push(Claim {
                extra,
                kind: "email",
                hash,
            });
        }
        if let Some(phone) = card.phone.as_deref().filter(|p| !p.trim().is_empty())
            && let Some(login) = crate::phone::login_hash(s, phone)
            && s.store
                .load::<LoginPhoneRecord>(&login)
                .await?
                .is_some_and(|l| l.human_id == human)
            && let Some(hash) = key.phone_hash(p_phone, phone)
        {
            push(Claim {
                extra,
                kind: "phone",
                hash,
            });
        }
    }
    Ok(out)
}

/// 13:5:5d, 13:5:6d: how many of this extra this human has paid for at a price (how those who bought one before it
/// was free have used their free one, or some of their 5 free streams).
async fn bought_count(s: &AppState, human: HumanId, extra: Extra) -> Result<u32> {
    let item = extra.item();
    let tag = serde_json::to_value(item)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    let mine: Vec<PurchaseRecord> = s
        .store
        .find(
            Query::of::<PurchaseRecord>()
                .contains("humans", human.to_string())
                .eq("item", tag)
                .eq("status", "paid")
                .limit(50),
        )
        .await?;
    let n = mine
        .iter()
        .filter(|p| {
            p.item == item
                && p.status == PurchaseStatus::Paid
                && !p.comped
                && !p.free_first
                && p.amount_cents > 0
        })
        .count();
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// 13:5:5a: where a human stands with their free first voiced date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreeFirst {
    /// Some left and verified: these claims are counted when one is used; `cap` is the most uses any claim may
    /// already have for one more to be free, and `left` how many are left (13:5:5a, 13:5:6a).
    Available { claims: Vec<Claim>, cap: u32, left: u32 },
    /// Unused, but the human has neither a verified email nor a verified phone yet.
    NeedsVerification,
    /// None left: all used, or paid for before.
    Used,
}
impl FreeFirst {
    /// The state without its claims, for what agents read (13:5:5c).
    #[must_use]
    pub fn kind(&self) -> FreeFirstKind {
        match self {
            Self::Available { .. } => FreeFirstKind::Available,
            Self::NeedsVerification => FreeFirstKind::NeedsVerification,
            Self::Used => FreeFirstKind::Used,
        }
    }
}
/// 13:5:5c: `FreeFirst` as agents are told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreeFirstKind {
    Available,
    NeedsVerification,
    Used,
}

/// 13:5:5a: where this human stands with their free first voiced date.
pub async fn status(s: &AppState, human: HumanId) -> Result<FreeFirst> {
    status_of(s, human, Extra::Voiced).await
}

/// 13:5:5a, 13:5:6a: whether this human still has this free first extra and may use it now, with the claims that
/// using it makes. Claims are checked first, so a used one reads as used whatever is verified.
pub async fn status_of(s: &AppState, human: HumanId, extra: Extra) -> Result<FreeFirst> {
    let claims = claims_of(s, human, extra).await?;
    // 13:5:5a, 13:5:6a, 13:5:5d, 13:5:6d: 5, less the most uses on any claim, less those already paid for.
    let mut most = 0;
    for c in &claims {
        let uses = match extra {
            Extra::Voiced => s.store.load::<FreeVoicedRecord>(&c.hash).await?.map(|r| r.uses),
            Extra::Stream => s.store.load::<FreeStreamRecord>(&c.hash).await?.map(|r| r.uses),
        };
        most = most.max(uses.unwrap_or(0));
    }
    // 13:17:3b: plus what the human's referrals added.
    let free = extra.free() + crate::referrals::bonus(s, human, extra).await?;
    let cap = free.saturating_sub(bought_count(s, human, extra).await?);
    let left = cap.saturating_sub(most);
    if left == 0 {
        return Ok(FreeFirst::Used);
    }
    if !verified(s, human).await? {
        return Ok(FreeFirst::NeedsVerification);
    }
    Ok(FreeFirst::Available { claims, cap, left })
}

/// 13:5:5c, 13:5:6c: where this human stands with a free first extra, and how many are left.
pub async fn left_of(s: &AppState, human: HumanId, extra: Extra) -> Result<(FreeFirstKind, u32)> {
    let st = status_of(s, human, extra).await?;
    let left = match &st {
        FreeFirst::Available { left, .. } => *left,
        FreeFirst::NeedsVerification => extra.free() + crate::referrals::bonus(s, human, extra).await?,
        FreeFirst::Used => 0,
    };
    Ok((st.kind(), left))
}

/// 13:5:6c: where this human stands with their free first 5 live streams, and how many are left.
pub async fn streams_left(s: &AppState, human: HumanId) -> Result<(FreeFirstKind, u32)> {
    left_of(s, human, Extra::Stream).await
}


/// 13:5:5c: where this human stands with the free voiced date, for what agents read.
pub async fn kind(s: &AppState, human: HumanId) -> Result<FreeFirstKind> {
    kind_of(s, human, Extra::Voiced).await
}

/// 13:5:5c, 13:5:6c: where this human stands with this free first extra, for what agents read.
pub async fn kind_of(s: &AppState, human: HumanId, extra: Extra) -> Result<FreeFirstKind> {
    Ok(status_of(s, human, extra).await?.kind())
}

/// 13:5:5a: a verified email (the account email, set only by a sign-in that proved the mailbox, not a placeholder
/// and not disposable) or a verified phone (the card's phone, when it is this human's sign-in number).
pub async fn verified(s: &AppState, human: HumanId) -> Result<bool> {
    if let Some(h) = s.store.load::<HumanRecord>(&human.to_string()).await?
        && verified_email(&h.email)
    {
        return Ok(true);
    }
    let Some(r) = s
        .store
        .load::<ContactCardRecord>(&human.to_string())
        .await?
    else {
        return Ok(false);
    };
    let card: HumanContactCard = s.cipher.decrypt(human.0, &r.encrypted)?;
    let Some(login) = card
        .phone
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .and_then(|p| crate::phone::login_hash(s, p))
    else {
        return Ok(false);
    };
    Ok(s.store
        .load::<LoginPhoneRecord>(&login)
        .await?
        .is_some_and(|l| l.human_id == human))
}

/// 13:5:5a: whether an account email counts as verified: a real address, not a placeholder, not disposable.
#[must_use]
pub fn verified_email(account_email: &str) -> bool {
    let e = account_email.trim().to_lowercase();
    !crate::comp::is_placeholder(&e)
        && crate::moderation::normalise_identity(&e).is_some()
        && !is_disposable(&e)
}

/// 13:5:5g: the vendored list of disposable mail domains.
const DISPOSABLE: &str = include_str!("disposable_domains.txt");

/// 13:5:5g: whether an address is at a disposable mail domain, or a subdomain of one, normalised as the claims are.
#[must_use]
pub fn is_disposable(email: &str) -> bool {
    use std::collections::HashSet;
    use std::sync::OnceLock;
    static LIST: OnceLock<HashSet<&'static str>> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        DISPOSABLE
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    });
    let Some(id) = crate::moderation::normalise_identity(email) else {
        return false;
    };
    let Some((_, mut domain)) = id.rsplit_once('@') else {
        return false;
    };
    loop {
        if list.contains(domain) {
            return true;
        }
        match domain.split_once('.') {
            Some((_, rest)) if rest.contains('.') => domain = rest,
            _ => return false,
        }
    }
}

/// 13:5:5b, 13:5:6b: inside the transaction that records a free first extra, whether every claim has been used fewer
/// than `cap` times; if so, each is counted once more for this purchase, in its extra's own collection.
pub async fn tx_claim(
    tx: &mut dyn store::Tx,
    claims: &[Claim],
    cap: u32,
    purchase: dma_domain::PurchaseId,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<bool> {
    enum Seen {
        Voiced(Option<FreeVoicedRecord>),
        Stream(Option<FreeStreamRecord>),
    }
    let mut seen = vec![];
    for c in claims {
        // 13:5:5b, 13:5:6b: one more is free only while every claim has fewer uses than the cap.
        let (uses, r) = match c.extra {
            Extra::Voiced => {
                let r = tx.load::<FreeVoicedRecord>(&c.hash).await?;
                (r.as_ref().map(|r| r.uses), Seen::Voiced(r))
            }
            Extra::Stream => {
                let r = tx.load::<FreeStreamRecord>(&c.hash).await?;
                (r.as_ref().map(|r| r.uses), Seen::Stream(r))
            }
        };
        if uses.is_some_and(|u| u >= cap) {
            return Ok(false);
        }
        seen.push((c, r));
    }
    for (c, r) in seen {
        match r {
            Seen::Voiced(Some(mut r)) => {
                r.uses += 1;
                r.purchase_ids.push(purchase);
                r.claimed_at = now;
                tx.save(&r)?;
            }
            Seen::Voiced(None) => tx.create(&FreeVoicedRecord {
                claim_hash: c.hash.clone(),
                kind: c.kind.to_string(),
                purchase_id: purchase,
                claimed_at: now,
                uses: 1,
                purchase_ids: vec![],
            })?,
            Seen::Stream(Some(mut r)) => {
                r.uses += 1;
                r.purchase_ids.push(purchase);
                r.claimed_at = now;
                tx.save(&r)?;
            }
            Seen::Stream(None) => tx.create(&FreeStreamRecord {
                claim_hash: c.hash.clone(),
                kind: c.kind.to_string(),
                uses: 1,
                purchase_ids: vec![purchase],
                claimed_at: now,
            })?,
        }
    }
    Ok(true)
}
