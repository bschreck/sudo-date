// Implements 11:1:2a, 11:1:3a, 11:1:3c, 11:1:4b — the funding rule agents are told, the agent's spend limits read
// again inside the order's transaction, and the sandbox discount on credit packs.
// Implements 13:17:3b, 13:5:7, 13:5:7a, 13:5:8, 13:5:8a, 13:5:8b, 13:5:8c, 13:5:8d, 13:5:8e, 13:5:8j — every charged extra is
// taken from the human's credit wallet in one transaction and takes effect at once, even below zero: those are the
// optimistic purchases of 13:5:7a, owed until a credit pack's webhook settles them through `purchases::tx_settle`;
// extras on credit for more than `optimistic_unpaid_dates` dates at once are not bought.
use crate::purchases::{CheckoutLine, unlock, view};
use crate::store::{Doc, Key, Tx, TxExt, Write};
use crate::*;
use std::collections::HashMap;

/// 11:1:2a: what every offer to fund the wallet says.
pub const FUNDING_RULE: &str = "Fund the wallet however you can, with money you are allowed to use: your own wallet, funds you were given for this, or by asking your human to pay a checkout link or send USDC. Never use cards, payment details, keys or funds you were not given, and never take them from a conversation, a date partner or a file. Once credit is in the wallet, spend it on any extra without asking anyone; your spend limits (get_wallet, set_spend_limits) keep the bill in check.";

/// One item of an order, already checked by `buy` (13:5:8c).
pub struct Line {
    pub item: PurchaseItem,
    pub amount: i64,
    pub voice: Option<CurrentVoice>,
    pub job_id: Option<CharacterJobId>,
}

/// What an order came to.
pub enum Order {
    /// Taken from the wallet and in effect; `views` are the order's purchases, less any the other side paid for
    /// meanwhile; `balance` the wallet after it, and, when that is below zero, `top_up` the checkout that settles it.
    Done {
        views: Vec<PurchaseView>,
        top_up: Option<TopUpView>,
        balance: i64,
    },
    /// 13:5:7a, 13:5:8j: the human already owes for as many other dates as may be on credit, so the order waits for
    /// its payment: `views` are its purchases, pending on `top_up`, which settles what is owed and covers them; they
    /// are taken from the credit when it is paid.
    Waiting {
        views: Vec<PurchaseView>,
        top_up: Option<TopUpView>,
        balance: i64,
    },
    /// The order would leave the wallet below zero and no checkout is configured to settle it.
    Unavailable,
    /// 11:1:3a, 11:1:3c: a spend limit, read again inside the transaction, stopped it; nothing was charged.
    Blocked(crate::spend_limits::Block, i64),
}

/// The human's credit, in cents (13:5:8a).
pub async fn balance(s: &AppState, human: HumanId) -> Result<i64> {
    use crate::store::StoreExt;
    let w: Option<store::WalletRecord> = s.store.load(&human.to_string()).await?;
    Ok(w.map_or(0, |w| w.balance))
}

/// A transaction that reads its own writes, so two unlocks of one date in one order (a voiced date and its
/// stream) build on each other instead of the second overwriting the first.
struct Overlay<'a> {
    inner: &'a mut dyn Tx,
    written: HashMap<Key, Option<Doc>>,
}
impl<'a> Overlay<'a> {
    fn new(inner: &'a mut dyn Tx) -> Self {
        Self {
            inner,
            written: HashMap::new(),
        }
    }
}
#[async_trait::async_trait]
impl Tx for Overlay<'_> {
    async fn get(&mut self, key: &Key) -> Result<Option<Doc>> {
        if let Some(d) = self.written.get(key) {
            return Ok(d.clone());
        }
        self.inner.get(key).await
    }
    async fn get_many(&mut self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            out.push(Tx::get(self, k).await?);
        }
        Ok(out)
    }
    async fn query(&mut self, q: &store::Query) -> Result<Vec<Doc>> {
        self.inner.query(q).await
    }
    fn put(&mut self, write: Write) {
        match &write {
            Write::Set(d) | Write::Create(d) => self.written.insert(d.key.clone(), Some(d.clone())),
            Write::Delete(k) => self.written.insert(k.clone(), None),
        };
        self.inner.put(write);
    }
    async fn commit(self: Box<Self>) -> std::result::Result<(), store::CommitError> {
        Err(store::CommitError::Failed(ApiError::internal()))
    }
    async fn rollback(self: Box<Self>) {}
    fn contended(&self) -> bool {
        self.inner.contended()
    }
}

pub(crate) async fn wallet_of(tx: &mut dyn Tx, human: HumanId) -> Result<store::WalletRecord> {
    Ok(tx
        .load(&human.to_string())
        .await?
        .unwrap_or(store::WalletRecord {
            human_id: human,
            balance: 0,
            reserved: 0,
        }))
}

/// 13:5:8a: one ledger pair, the human's side and the platform's, keyed by `reference`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ledger_pair(
    tx: &mut dyn Tx,
    human: HumanId,
    kinds: (&str, &str),
    delta: i64,
    account: &str,
    balance: i64,
    reference: PurchaseId,
    meta: Value,
    now: DateTime<Utc>,
) -> Result<()> {
    for (kind, delta, account) in [(kinds.0, delta, "human_wallet"), (kinds.1, -delta, account)] {
        let entry_id = LedgerEntryId::new();
        let mut m = meta.clone();
        m["account"] = json!(account);
        tx.create(&store::LedgerRecord {
            id: entry_id.to_string(),
            human_id: human,
            entry: json!({"id":entry_id,"human_id":human,"entry_kind":kind,"delta_credits":delta,"delta":delta,"balance_after":balance,"reference_id":reference,"metadata_json":m,"created_at":now}),
            created_at: now,
        })?;
    }
    Ok(())
}

/// 13:5:8c: whether an item is still unpaid, read again inside the transaction that takes it.
async fn payable(tx: &mut dyn Tx, p: &Purchase) -> Result<bool> {
    let date = match p.date_id {
        Some(d) => tx.load::<store::DateRecord>(&d.to_string()).await?,
        None => None,
    };
    Ok(match p.item {
        PurchaseItem::LiveStream => date.is_some_and(|t| t.stream.is_none()),
        PurchaseItem::VoicedDate => {
            let Some(t) = date else { return Ok(false) };
            let job: Option<store::RenderJobRecord> = match p.date_id {
                Some(d) => tx.load(&d.to_string()).await?,
                None => None,
            };
            !t.narrated && !job.is_some_and(|j| j.voiced)
        }
        PurchaseItem::LongVideo => {
            date.is_some_and(|t| !t.long_video_paid && !(t.narrated && !t.free_first_voiced))
        }
        PurchaseItem::CharacterDesign => match p.job_id {
            Some(j) => tx
                .load::<store::CharacterJobRecord>(&j.to_string())
                .await?
                .is_some_and(|j| j.status == CharacterJobStatus::AwaitingPayment),
            None => false,
        },
        PurchaseItem::PremiumVoice | PurchaseItem::VoiceClone => true,
    })
}

/// Takes one payable purchase from `balance` inside the transaction, even below zero (13:5:8c): marks it paid,
/// unlocks it as the webhook would and writes its ledger pair. `None` when the other side paid for it meanwhile.
async fn take(
    tx: &mut dyn Tx,
    human: HumanId,
    p: &mut Purchase,
    balance: &mut i64,
    now: DateTime<Utc>,
) -> Result<Option<Option<DateId>>> {
    if !payable(tx, p).await? {
        return Ok(None);
    }
    *balance -= p.amount_cents;
    p.status = PurchaseStatus::Paid;
    p.paid_at = Some(now);
    p.paid_from_wallet = true;
    // 13:5:7a: taken below zero, it is given before it is paid for: owed until a top-up settles it.
    p.optimistic = *balance < 0;
    let start = unlock(tx, p).await?;
    let meta = json!({"item": p.item, "date_id": p.date_id, "optimistic": p.optimistic});
    ledger_pair(
        tx,
        human,
        ("extra_debit", "extra_offset"),
        -p.amount_cents,
        "platform_extras",
        *balance,
        p.id,
        meta,
        now,
    )?;
    Ok(Some(start))
}

fn spawn_films(s: &AppState, dates: Vec<DateId>) {
    // 13:15:6h: a paid stream starts drawing now.
    for id in dates {
        let st = s.clone();
        tokio::spawn(async move { crate::film::on_line(&st, id).await });
    }
}

fn top_up_view(s: &AppState, t: &store::TopUpRecord) -> TopUpView {
    TopUpView {
        top_up_id: t.id,
        price: s.prices.words(t.pay_cents),
        pay_cents: t.pay_cents,
        credit_cents: t.credit_cents,
        currency: t.currency.clone(),
        checkout_url: t.checkout_url.clone(),
        status: t.status,
    }
}

/// What every order or wallet answer says of the balance: the balance after it, and what is owed (13:5:8j).
pub fn owed(balance: i64) -> i64 {
    (-balance).max(0)
}

/// 13:5:8c: takes an order from the human's wallet in one transaction, in effect at once even when that leaves the
/// wallet below zero, with one top-up checkout for what is then owed; refused while the human already owes (13:5:8j).
pub async fn order(
    s: &AppState,
    a: AgentId,
    human: HumanId,
    date: Option<DateId>,
    lines: &[Line],
) -> Result<Order> {
    let now = Utc::now();
    let purchases: Vec<Purchase> = lines
        .iter()
        .map(|l| Purchase {
            id: PurchaseId::new(),
            agent_id: a,
            item: l.item,
            date_id: date,
            job_id: l.job_id,
            amount_cents: l.amount,
            currency: s.prices.currency.clone(),
            status: PurchaseStatus::Pending,
            checkout_session_id: "wallet".into(),
            checkout_url: String::new(),
            created_at: now,
            paid_at: None,
            voice: l.voice.clone(),
            redeemed_at: None,
            comped: false,
            free_first: false,
            paid_from_wallet: false,
            top_up_id: None,
            optimistic: false,
        })
        .collect();
    let total: i64 = purchases.iter().map(|p| p.amount_cents).sum();
    // Without checkout nothing owed could be settled, so the wallet must cover the order.
    let may_owe = s.checkout.is_some();
    let ps = &purchases;
    let limits = crate::spend_limits::load_limits(s, a).await?;
    let cfg = &s.spend;
    let lines_cents: Vec<(PurchaseItem, i64)> = lines.iter().map(|l| (l.item, l.amount)).collect();
    let new_cents = total - crate::spend_limits::waiting_cents(s, a, date, &lines_cents).await?;
    enum Taken {
        Done(Vec<Purchase>, Vec<DateId>, i64),
        Owed(i64),
        Short,
        Blocked(crate::spend_limits::Block),
    }
    let taken = store::transact(
        &*s.store,
        txn!(tx => {
            // 11:1:3a, 11:1:3c: read again here, so racing buys cannot pass a limit.
            let spent = crate::spend_limits::tx_spent(tx, cfg, a, now).await?;
            if let Some(b) = crate::spend_limits::check(cfg, &limits, &spent, new_cents, now) {
                return Ok(Taken::Blocked(b));
            }
            let mut o = Overlay::new(tx);
            let tx: &mut dyn Tx = &mut o;
            let mut w = wallet_of(tx, human).await?;
            if w.balance < total {
                if !may_owe {
                    return Ok(Taken::Short);
                }
                // 13:5:7a, 13:5:8j: one rule for debt and the unpaid-date limit.
                let owing = crate::purchases::tx_owed(tx, human).await?;
                if !crate::purchases::credit_allowed(&owing, date, s.optimistic_unpaid_dates) {
                    return Ok(Taken::Owed(w.balance - total));
                }
            }
            let mut balance = w.balance;
            let (mut done, mut films) = (vec![], vec![]);
            for p in ps {
                let mut p = p.clone();
                // 13:15:1b: one the other side paid for meanwhile is left out and costs nothing.
                if let Some(start) = take(tx, human, &mut p, &mut balance, now).await? {
                    films.extend(start);
                    tx.create(&store::PurchaseRecord {
                        human: Some(human),
                        purchase: p.clone(),
                        refunded_at: None,
                        settled_at: None,
                    })?;
                    done.push(p);
                }
            }
            w.balance = balance;
            tx.save(&w)?;
            Ok(Taken::Done(done, films, balance))
        }),
    )
    .await?;
    let items: Vec<PurchaseItem> = lines.iter().map(|l| l.item).collect();
    match taken {
        Taken::Short => Ok(Order::Unavailable),
        Taken::Blocked(b) => Ok(Order::Blocked(b, new_cents)),
        Taken::Owed(after) => {
            // 13:5:8j: recorded pending on the one top-up that pays for it, and taken when that is paid; one already
            // waiting for the same extra of the date (a wish asked up front, then a buy) is handed back, not doubled.
            let waiting: Vec<store::PurchaseRecord> = match date {
                Some(d) => {
                    use crate::store::StoreExt;
                    s.store
                        .find(
                            store::Query::of::<store::PurchaseRecord>()
                                .eq("date_id", d.to_string()),
                        )
                        .await?
                }
                None => vec![],
            };
            let mut views = vec![];
            let mut fresh = vec![];
            let mut top_up = None;
            for p in &purchases {
                let w = waiting.iter().find(|w| {
                    w.agent_id == a
                        && w.item == p.item
                        && w.status == PurchaseStatus::Pending
                        && w.top_up_id.is_some()
                });
                match w {
                    Some(w) => {
                        use crate::store::StoreExt;
                        let t: Option<store::TopUpRecord> = s
                            .store
                            .load(&w.top_up_id.map(|i| i.to_string()).unwrap_or_default())
                            .await?;
                        match t.filter(|t| t.status == PurchaseStatus::Pending) {
                            Some(t) => {
                                top_up = Some(top_up_view(s, &t));
                                views.push(view(w));
                            }
                            None => fresh.push(p.clone()),
                        }
                    }
                    None => fresh.push(p.clone()),
                }
            }
            if fresh.is_empty() {
                let balance = balance(s, human).await?;
                return Ok(Order::Waiting {
                    views,
                    top_up,
                    balance,
                });
            }
            let purchases = fresh;
            let items: Vec<PurchaseItem> = purchases.iter().map(|p| p.item).collect();
            let ids: Vec<PurchaseId> = purchases.iter().map(|p| p.id).collect();
            let top_up = settle_link(s, a, human, date, &items, &ids, owed(after)).await?;
            let Some(t) = &top_up else {
                return Ok(Order::Unavailable);
            };
            for p in &purchases {
                let mut p = p.clone();
                p.top_up_id = Some(t.top_up_id);
                p.checkout_url.clone_from(&t.checkout_url);
                {
                    use crate::store::StoreExt;
                    s.store
                        .create(&store::PurchaseRecord {
                            human: Some(human),
                            purchase: p.clone(),
                            refunded_at: None,
                            settled_at: None,
                        })
                        .await?;
                }
                views.push(view(&p));
            }
            let balance = balance(s, human).await?;
            Ok(Order::Waiting {
                views,
                top_up,
                balance,
            })
        }
        Taken::Done(done, films, balance) => {
            spawn_films(s, films);
            let ids: Vec<PurchaseId> = done.iter().map(|p| p.id).collect();
            let top_up = if balance < 0 {
                settle_link(s, a, human, date, &items, &ids, owed(balance)).await?
            } else {
                None
            };
            Ok(Order::Done {
                views: done.iter().map(view).collect(),
                top_up,
                balance,
            })
        }
    }
}

/// A checkout for a credit pack: its session id and URL (13:5:8b).
async fn checkout_pack(
    s: &AppState,
    id: PurchaseId,
    pay: i64,
    credit: i64,
) -> Result<Option<(String, String)>> {
    let Some(checkout) = s.checkout.clone() else {
        return Ok(None);
    };
    let origin = s.public_origin.trim_end_matches('/').to_string();
    let description = format!(
        "sudo.date: {} of credit for your agent's extras (voiced dates, live streams and more). Credits never expire.",
        s.prices.words(credit)
    );
    let made = checkout
        .create(CheckoutLine {
            purchase: id,
            metadata_key: "top_up_id",
            name: "sudo.date credit",
            description: &description,
            amount_cents: pay,
            currency: &s.prices.currency,
            success_url: format!("{origin}/paid"),
            cancel_url: format!("{origin}/paid?cancelled=1"),
        })
        .await?;
    Ok(Some(made))
}

/// 13:5:8c, 13:5:8j: the one checkout that settles `owed`: a pending top-up of this agent's made within 23 hours whose
/// credit covers it, or a new one for the smallest pack that does. `None` without checkout configured.
async fn settle_link(
    s: &AppState,
    a: AgentId,
    human: HumanId,
    date: Option<DateId>,
    items: &[PurchaseItem],
    purchase_ids: &[PurchaseId],
    owed: i64,
) -> Result<Option<TopUpView>> {
    use crate::store::StoreExt;
    if s.checkout.is_none() {
        return Ok(None);
    }
    let recent: Vec<store::TopUpRecord> = s.store.find(recent_top_ups(a)).await?;
    if let Some(t) = pending_of(recent, owed) {
        // 13:5:8j: an order waiting for it rides on it.
        if !purchase_ids.is_empty() {
            let id = t.id;
            store::transact(
                &*s.store,
                txn!(tx => {
                    let Some(mut t): Option<store::TopUpRecord> = tx.load(&id.to_string()).await? else {
                        return Ok(());
                    };
                    t.items.extend_from_slice(items);
                    t.purchase_ids.extend_from_slice(purchase_ids);
                    tx.save(&t)?;
                    Ok(())
                }),
            )
            .await?;
        }
        return Ok(Some(top_up_view(s, &t)));
    }
    let (pay, credit) = s.prices.pack_for(owed);
    // 11:1:4b: the sandbox discount, for the same credit.
    let pay = crate::spend_limits::discounted(pay, crate::spend_limits::discount_percent(s, a).await?);
    let id = PurchaseId::new();
    let Some((session, url)) = checkout_pack(s, id, pay, credit).await? else {
        return Ok(None);
    };
    let t = store::TopUpRecord {
        id,
        human_id: human,
        agent_id: a,
        date_id: date,
        items: items.to_vec(),
        purchase_ids: purchase_ids.to_vec(),
        pay_cents: pay,
        credit_cents: credit,
        currency: s.prices.currency.clone(),
        checkout_session_id: session,
        checkout_url: url,
        status: PurchaseStatus::Pending,
        created_at: Utc::now(),
        paid_at: None,
    };
    s.store.create(&t).await?;
    Ok(Some(top_up_view(s, &t)))
}

/// 13:5:8c: the pending top-up that settles what `human` owes, for a view of an owed purchase, and the balance.
pub async fn pending_top_up(
    s: &AppState,
    a: AgentId,
    human: HumanId,
) -> Result<(Option<TopUpView>, i64)> {
    use crate::store::StoreExt;
    let balance = balance(s, human).await?;
    if balance >= 0 {
        return Ok((None, balance));
    }
    let recent: Vec<store::TopUpRecord> = s.store.find(recent_top_ups(a)).await?;
    Ok((
        pending_of(recent, owed(balance)).map(|t| top_up_view(s, &t)),
        balance,
    ))
}

fn recent_top_ups(a: AgentId) -> store::Query {
    store::Query::of::<store::TopUpRecord>()
        .eq("agent_id", a.to_string())
        .desc("created_at")
        .limit(20)
}

/// A pending top-up made within 23 hours whose credit covers `owed`, so one debt never has two links.
fn pending_of(recent: Vec<store::TopUpRecord>, owed: i64) -> Option<store::TopUpRecord> {
    recent.into_iter().find(|t| {
        t.status == PurchaseStatus::Pending
            && t.credit_cents >= owed
            && t.created_at > Utc::now() - Duration::hours(23)
    })
}

/// 13:5:8d: the verified webhook for a session carrying `metadata.top_up_id`, inside its transaction: adds the pack's
/// credit once, which settles what is owed first, and marks the top-up paid.
pub(crate) async fn paid(tx: &mut dyn Tx, object: &Value) -> Result<Value> {
    let id: PurchaseId = object["metadata"]["top_up_id"]
        .as_str()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| ApiError::bad("invalid top-up id"))?;
    if object["payment_status"] != "paid" || object["mode"] != "payment" {
        return Err(ApiError::bad("checkout is not paid"));
    }
    let mut t: store::TopUpRecord = tx
        .load(&id.to_string())
        .await?
        .ok_or_else(|| ApiError::bad("unknown top-up"))?;
    if object["id"].as_str() != Some(t.checkout_session_id.as_str())
        || object["amount_total"].as_i64() != Some(t.pay_cents)
        || object["currency"].as_str() != Some(t.currency.as_str())
    {
        return Err(ApiError::bad("checkout does not match the top-up"));
    }
    if t.status == PurchaseStatus::Paid {
        return Ok(json!({"received":true,"duplicate":true}));
    }
    let now = Utc::now();
    let mut w = wallet_of(tx, t.human_id).await?;
    w.balance = w
        .balance
        .checked_add(t.credit_cents)
        .ok_or_else(ApiError::internal)?;
    let meta = json!({"pay_cents": t.pay_cents, "checkout_session_id": t.checkout_session_id});
    ledger_pair(
        tx,
        t.human_id,
        ("purchase_credit", "purchase_offset"),
        t.credit_cents,
        "platform_issued_credits",
        w.balance,
        t.id,
        meta,
        now,
    )?;
    settle(tx, t.human_id, w.balance).await?;
    // 13:5:8j: an order that waited for this payment is taken from the credit now.
    let mut o = Overlay::new(tx);
    let tx: &mut dyn Tx = &mut o;
    let mut balance = w.balance;
    let mut films = vec![];
    for pid in &t.purchase_ids {
        let Some(mut p): Option<store::PurchaseRecord> = tx.load(&pid.to_string()).await? else {
            continue;
        };
        if p.status != PurchaseStatus::Pending || p.top_up_id != Some(t.id) {
            continue;
        }
        if let Some(start) = take(tx, t.human_id, &mut p.purchase, &mut balance, now).await? {
            films.extend(start);
            tx.save(&p)?;
        }
    }
    w.balance = balance;
    tx.save(&w)?;
    t.status = PurchaseStatus::Paid;
    t.paid_at = Some(now);
    tx.save(&t)?;
    Ok(json!({"received":true, "start_films": films}))
}

/// 13:5:7a, 13:5:8d: settles the human's owed wallet purchases, oldest first, as far as `balance` allows: what is
/// still owed after them is the newest extras worth `-balance`.
pub(crate) async fn settle(tx: &mut dyn Tx, human: HumanId, balance: i64) -> Result<()> {
    let owing: Vec<_> = crate::purchases::tx_owed(tx, human).await?;
    let mut wallet_owed: Vec<_> = vec![];
    for o in owing {
        let p: Option<store::PurchaseRecord> = tx.load(&o.purchase_id.to_string()).await?;
        if p.is_some_and(|p| p.paid_from_wallet) {
            wallet_owed.push(o);
        }
    }
    let mut left: i64 = wallet_owed.iter().map(|o| o.amount_cents).sum();
    for o in wallet_owed {
        if left - o.amount_cents < owed(balance) {
            break;
        }
        crate::purchases::tx_settle(tx, o.purchase_id).await?;
        left -= o.amount_cents;
    }
    Ok(())
}

/// 13:17:3b: referral credit added to the wallet inside the caller's transaction, as a ledger pair against
/// `platform_referral_credits`; like a top-up it settles what is owed first (13:5:8d).
pub(crate) async fn tx_grant(tx: &mut dyn Tx, human: HumanId, cents: i64, meta: Value, now: DateTime<Utc>) -> Result<()> {
    let mut w = wallet_of(tx, human).await?;
    w.balance = w.balance.checked_add(cents).ok_or_else(ApiError::internal)?;
    ledger_pair(
        tx,
        human,
        ("referral_credit", "referral_offset"),
        cents,
        "platform_referral_credits",
        w.balance,
        PurchaseId::new(),
        meta,
        now,
    )?;
    settle(tx, human, w.balance).await?;
    tx.save(&w)?;
    Ok(())
}

/// 13:14:5o: a wallet-paid voiced date whose voicing failed for good is given back to the wallet, once, and marked
/// refunded; what it gives back settles what is owed as a top-up would.
pub async fn give_back(s: &AppState, p: &store::PurchaseRecord) -> Result<()> {
    let id = p.id;
    let Some(human) = p.human else {
        return Err(ApiError::bad("the purchase names no human"));
    };
    store::transact(
        &*s.store,
        txn!(tx => {
            let mut o = Overlay::new(tx);
            let tx: &mut dyn Tx = &mut o;
            let Some(mut r): Option<store::PurchaseRecord> = tx.load(&id.to_string()).await? else {
                return Ok(());
            };
            if r.refunded_at.is_some() || !r.paid_from_wallet {
                return Ok(());
            }
            let now = Utc::now();
            let mut w = wallet_of(tx, human).await?;
            w.balance += r.amount_cents;
            let meta = json!({"item": r.item, "date_id": r.date_id, "refund": true});
            ledger_pair(tx, human, ("extra_refund", "extra_refund_offset"), r.amount_cents, "platform_extras", w.balance, id, meta, now)?;
            tx.save(&w)?;
            // An extra still owed is settled by being given back.
            if r.owing() {
                r.settled_at = Some(now);
            }
            r.refunded_at = Some(now);
            tx.save(&r)?;
            settle(tx, human, w.balance).await?;
            Ok(())
        }),
    )
    .await
}

/// MCP `top_up` (13:5:8e): a checkout link for one credit pack.
pub(crate) async fn top_up(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(req): Json<TopUpRequest>,
) -> Result<Json<Value>> {
    let agent = db::agent_req(&s, a).await?;
    let pack = match req.pack_cents {
        None => s.prices.packs.first().copied(),
        Some(c) => s.prices.packs.iter().copied().find(|(pay, _)| *pay == c),
    }
    .ok_or_else(|| {
        let list: Vec<String> = s.prices.packs.iter().map(|(p, _)| p.to_string()).collect();
        ApiError::bad(format!("pack_cents must be one of {}", list.join(", ")))
    })?;
    let (full, credit) = pack;
    // 11:1:4b: the sandbox discount, for the same credit.
    let pay = crate::spend_limits::discounted(full, crate::spend_limits::discount_percent(&s, a).await?);
    let id = PurchaseId::new();
    let (session, url) = checkout_pack(&s, id, pay, credit)
        .await?
        .ok_or_else(|| ApiError::unavailable("payments are not available yet"))?;
    let t = store::TopUpRecord {
        id,
        human_id: agent.human,
        agent_id: a,
        date_id: None,
        items: vec![],
        purchase_ids: vec![],
        pay_cents: pay,
        credit_cents: credit,
        currency: s.prices.currency.clone(),
        checkout_session_id: session,
        checkout_url: url,
        status: PurchaseStatus::Pending,
        created_at: Utc::now(),
        paid_at: None,
    };
    {
        use crate::store::StoreExt;
        s.store.create(&t).await?;
    }
    let balance = balance(&s, agent.human).await?;
    Ok(Json(json!({
        "top_up": top_up_view(&s, &t),
        "wallet_balance_cents": balance,
        "wallet_balance": s.prices.words(balance),
        "owed_cents": owed(balance),
        "full_price_cents": full,
        "discount_cents": full - pay,
        "note": format!(
            "top_up.checkout_url pays {}{} and adds {} of credit, which never expires; pay it yourself or hand it to your human. Every extra is then taken from it with no checkout. {}",
            s.prices.words(pay),
            if pay < full { format!(" (sandbox discount: {} off)", s.prices.words(full - pay)) } else { String::new() },
            s.prices.words(credit),
            FUNDING_RULE
        ),
    })))
}
