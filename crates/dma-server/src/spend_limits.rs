// Implements 11:1:2, 11:1:2a, 11:1:3, 11:1:3a, 11:1:3b, 11:1:3c, 11:1:3d, 11:1:3e, 11:1:4, 11:1:4a, 11:1:4b, 11:1:4c —
// an agent spends its wallet's credit without asking anyone, inside limits of its own: daily and monthly caps it may
// lower freely and raise only to the operator's ceilings, a quote to confirm for large orders, a velocity limit, and
// warnings; plus the sandbox discount on paying in.
use crate::store::{StoreExt, TxExt};
use crate::*;
use dma_proto::{BuyRequest, PurchaseItem, SetSpendLimits};
use store::{PurchaseRecord, SandboxClaimRecord, SpendLimitsRecord, SpendQuoteRecord};

/// How long a quote may be confirmed (11:1:3b).
pub const QUOTE_MINUTES: i64 = 15;
/// The most an agent's confirm threshold may be (11:1:3b).
pub const CONFIRM_CEILING_CENTS: i64 = 10_000;
/// A sandbox story is kept to this many characters (11:1:4a).
pub const MAX_STORY: usize = 280;

/// The operator's settings (11:1:3, 11:1:4): defaults, ceilings, velocity, the low-balance line and the promotion.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub daily_default: i64,
    pub monthly_default: i64,
    pub daily_ceiling: i64,
    pub monthly_ceiling: i64,
    pub confirm_default: i64,
    pub velocity_orders: usize,
    pub velocity_minutes: i64,
    pub low_balance: i64,
    pub sandbox_percent: i64,
    pub sandbox_ends: Option<DateTime<Utc>>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            daily_default: 2_500,
            monthly_default: 10_000,
            daily_ceiling: 25_000,
            monthly_ceiling: 100_000,
            confirm_default: 1_000,
            velocity_orders: 5,
            velocity_minutes: 10,
            low_balance: 500,
            sandbox_percent: 25,
            sandbox_ends: None,
        }
    }
}
impl Config {
    /// From the environment (`get` reads one variable); an unset variable keeps its default.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> std::result::Result<Self, String> {
        let mut c = Self::default();
        let cents = |name: &str, v: &mut i64, max: i64| -> std::result::Result<(), String> {
            if let Some(raw) = get(name).filter(|v| !v.trim().is_empty()) {
                let n: i64 = raw
                    .trim()
                    .parse()
                    .map_err(|_| format!("{name} must be whole cents (got {raw:?})"))?;
                if !(0..=max).contains(&n) {
                    return Err(format!("{name} must be 0 to {max}"));
                }
                *v = n;
            }
            Ok(())
        };
        cents(
            "DMA_SPEND_DAILY_DEFAULT_CENTS",
            &mut c.daily_default,
            10_000_000,
        )?;
        cents(
            "DMA_SPEND_MONTHLY_DEFAULT_CENTS",
            &mut c.monthly_default,
            100_000_000,
        )?;
        cents(
            "DMA_SPEND_DAILY_CEILING_CENTS",
            &mut c.daily_ceiling,
            10_000_000,
        )?;
        cents(
            "DMA_SPEND_MONTHLY_CEILING_CENTS",
            &mut c.monthly_ceiling,
            100_000_000,
        )?;
        cents(
            "DMA_SPEND_CONFIRM_DEFAULT_CENTS",
            &mut c.confirm_default,
            CONFIRM_CEILING_CENTS,
        )?;
        cents("DMA_LOW_BALANCE_CENTS", &mut c.low_balance, 1_000_000)?;
        cents("DMA_SANDBOX_DISCOUNT_PERCENT", &mut c.sandbox_percent, 90)?;
        let mut orders = c.velocity_orders as i64;
        cents("DMA_SPEND_VELOCITY_ORDERS", &mut orders, 1_000)?;
        c.velocity_orders = orders.max(1) as usize;
        cents("DMA_SPEND_VELOCITY_MINUTES", &mut c.velocity_minutes, 1_440)?;
        c.velocity_minutes = c.velocity_minutes.max(1);
        c.daily_default = c.daily_default.min(c.daily_ceiling);
        c.monthly_default = c.monthly_default.min(c.monthly_ceiling);
        if let Some(raw) = get("DMA_SANDBOX_PROMO_ENDS").filter(|v| !v.trim().is_empty()) {
            c.sandbox_ends = Some(
                DateTime::parse_from_rfc3339(raw.trim())
                    .map_err(|_| {
                        format!("DMA_SANDBOX_PROMO_ENDS must be an RFC 3339 time (got {raw:?})")
                    })?
                    .with_timezone(&Utc),
            );
        }
        Ok(c)
    }
    /// Whether the sandbox promotion runs at `now` (11:1:4a).
    pub fn promo_active(&self, now: DateTime<Utc>) -> bool {
        self.sandbox_percent > 0 && self.sandbox_ends.is_none_or(|e| now < e)
    }
}

/// An agent's limits in force (11:1:3a, 11:1:3b).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub daily: i64,
    pub monthly: i64,
    pub confirm_over: i64,
}

/// The defaults with the agent's own choices, never past the ceilings.
pub fn limits(cfg: &Config, rec: Option<&SpendLimitsRecord>) -> Limits {
    let pick =
        |own: Option<i64>, default: i64, ceiling: i64| own.unwrap_or(default).clamp(0, ceiling);
    Limits {
        daily: pick(
            rec.and_then(|r| r.daily_cap_cents),
            cfg.daily_default,
            cfg.daily_ceiling,
        ),
        monthly: pick(
            rec.and_then(|r| r.monthly_cap_cents),
            cfg.monthly_default,
            cfg.monthly_ceiling,
        ),
        confirm_over: pick(
            rec.and_then(|r| r.confirm_over_cents),
            cfg.confirm_default,
            CONFIRM_CEILING_CENTS,
        ),
    }
}

/// What an agent has spent from the wallet (11:1:3a) and its recent orders (11:1:3c).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spent {
    pub today: i64,
    pub month: i64,
    /// The distinct times of charged orders within the velocity window, oldest first.
    pub recent_orders: Vec<DateTime<Utc>>,
}

/// The start of `now`'s UTC day and UTC month.
pub fn period_starts(now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
    use chrono::{Datelike, TimeZone};
    let day = Utc
        .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
        .single()
        .unwrap_or(now);
    let month = Utc
        .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .single()
        .unwrap_or(now);
    (day, month)
}
fn next_day(now: DateTime<Utc>) -> DateTime<Utc> {
    period_starts(now).0 + Duration::days(1)
}
fn next_month(now: DateTime<Utc>) -> DateTime<Utc> {
    use chrono::{Datelike, TimeZone};
    let (y, m) = if now.month() == 12 {
        (now.year() + 1, 1)
    } else {
        (now.year(), now.month() + 1)
    };
    Utc.with_ymd_and_hms(y, m, 1, 0, 0, 0)
        .single()
        .unwrap_or(now)
}

/// Every purchase charged to the wallet counts: taken from it, or waiting on a top-up to be; never a free, comped
/// or refunded one.
pub fn counts(p: &PurchaseRecord) -> bool {
    !p.comped
        && !p.free_first
        && p.refunded_at.is_none()
        && (p.paid_from_wallet || p.top_up_id.is_some())
}

pub fn spent_of(ps: &[PurchaseRecord], cfg: &Config, now: DateTime<Utc>) -> Spent {
    let (day, month) = period_starts(now);
    let window = now - Duration::minutes(cfg.velocity_minutes);
    let mut s = Spent::default();
    for p in ps.iter().filter(|p| counts(p)) {
        if p.created_at >= month {
            s.month += p.amount_cents;
        }
        if p.created_at >= day {
            s.today += p.amount_cents;
        }
        if p.created_at > window && !s.recent_orders.contains(&p.created_at) {
            s.recent_orders.push(p.created_at);
        }
    }
    s.recent_orders.sort();
    s
}

fn purchases_of(a: AgentId) -> store::Query {
    store::Query::of::<PurchaseRecord>()
        .eq("agent_id", a.to_string())
        .desc("created_at")
        .limit(1_000)
}

pub async fn spent(s: &AppState, a: AgentId, now: DateTime<Utc>) -> Result<Spent> {
    Ok(spent_of(
        &s.store.find(purchases_of(a)).await?,
        &s.spend,
        now,
    ))
}

/// Read again inside the order's transaction (13:5:8c), so racing buys cannot pass a limit.
pub async fn tx_spent(
    tx: &mut dyn store::Tx,
    cfg: &Config,
    a: AgentId,
    now: DateTime<Utc>,
) -> Result<Spent> {
    Ok(spent_of(&tx.find(purchases_of(a)).await?, cfg, now))
}

/// What of an order is already counted: the agent's extras of the date waiting on a top-up (13:5:8j), which a buy
/// hands back rather than doubling.
pub async fn waiting_cents(
    s: &AppState,
    a: AgentId,
    date: Option<DateId>,
    items: &[(PurchaseItem, i64)],
) -> Result<i64> {
    let Some(d) = date else { return Ok(0) };
    let waiting: Vec<store::PurchaseRecord> = s
        .store
        .find(store::Query::of::<store::PurchaseRecord>().eq("date_id", d.to_string()))
        .await?;
    Ok(items
        .iter()
        .filter(|(item, _)| {
            waiting.iter().any(|w| {
                w.agent_id == a
                    && w.item == *item
                    && w.status == PurchaseStatus::Pending
                    && w.top_up_id.is_some()
            })
        })
        .map(|(_, c)| c)
        .sum())
}

pub async fn load_limits(s: &AppState, a: AgentId) -> Result<Limits> {
    let rec: Option<SpendLimitsRecord> = s.store.load(&a.to_string()).await?;
    Ok(limits(&s.spend, rec.as_ref()))
}

/// Why an order is not taken (11:1:3a, 11:1:3c).
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Daily { left: i64, resets_at: DateTime<Utc> },
    Monthly { left: i64, resets_at: DateTime<Utc> },
    Velocity { retry_at: DateTime<Utc> },
}

/// Whether `total` more may be charged now.
pub fn check(
    cfg: &Config,
    l: &Limits,
    spent: &Spent,
    total: i64,
    now: DateTime<Utc>,
) -> Option<Block> {
    if total <= 0 {
        return None;
    }
    if spent.recent_orders.len() >= cfg.velocity_orders {
        let k = spent.recent_orders.len() - cfg.velocity_orders;
        return Some(Block::Velocity {
            retry_at: spent.recent_orders[k] + Duration::minutes(cfg.velocity_minutes),
        });
    }
    if spent.today + total > l.daily {
        return Some(Block::Daily {
            left: (l.daily - spent.today).max(0),
            resets_at: next_day(now),
        });
    }
    if spent.month + total > l.monthly {
        return Some(Block::Monthly {
            left: (l.monthly - spent.month).max(0),
            resets_at: next_month(now),
        });
    }
    None
}

/// The answer to an order a limit stopped: nothing was charged.
pub fn blocked(s: &AppState, b: &Block, total: i64) -> Value {
    let w = |c: i64| s.prices.words(c);
    let (kind, message) = match b {
        Block::Daily { left, resets_at } => (
            "daily_cap",
            format!(
                "Not bought: this order ({}) would pass your daily spend cap; {} is left today, until {}. Nothing was charged. Lower the order, wait, or raise the cap with set_spend_limits (up to its ceiling).",
                w(total),
                w(*left),
                resets_at.to_rfc3339()
            ),
        ),
        Block::Monthly { left, resets_at } => (
            "monthly_cap",
            format!(
                "Not bought: this order ({}) would pass your monthly spend cap; {} is left this month, until {}. Nothing was charged. Raise the cap with set_spend_limits (up to its ceiling) or wait.",
                w(total),
                w(*left),
                resets_at.to_rfc3339()
            ),
        ),
        Block::Velocity { retry_at } => (
            "velocity",
            format!(
                "Not bought: you made {} paid orders in {} minutes, the most allowed. Nothing was charged; buy again after {}.",
                s.spend.velocity_orders,
                s.spend.velocity_minutes,
                retry_at.to_rfc3339()
            ),
        ),
    };
    let mut v = json!({"blocked": kind, "message": message, "order_cents": total});
    match b {
        Block::Daily { left, resets_at } | Block::Monthly { left, resets_at } => {
            v["left_cents"] = json!(left);
            v["resets_at"] = json!(resets_at);
        }
        Block::Velocity { retry_at } => v["retry_at"] = json!(retry_at),
    }
    json!({"charged": false, "spend_limit": v, "note": message})
}

/// 11:1:3d: what an answer warns of, given the balance and what is spent after it.
pub fn warnings(s: &AppState, l: &Limits, spent: &Spent, balance: i64) -> Vec<Value> {
    let w = |c: i64| s.prices.words(c);
    let mut out = vec![];
    if balance < 0 {
        out.push(json!({"kind": "owed", "message": format!("Your human's credit is below zero: {} is owed. Pay it in with deposit or top_up.", w(-balance))}));
    } else if balance < s.spend.low_balance {
        out.push(json!({"kind": "low_balance", "message": format!("Credit is low: {} left. Add more with deposit or top_up.", w(balance))}));
    }
    if l.daily > 0 && spent.today * 5 >= l.daily * 4 {
        out.push(json!({"kind": "daily_cap_near", "message": format!("{} of your {} daily spend cap is used.", w(spent.today), w(l.daily))}));
    }
    if l.monthly > 0 && spent.month * 5 >= l.monthly * 4 {
        out.push(json!({"kind": "monthly_cap_near", "message": format!("{} of your {} monthly spend cap is used.", w(spent.month), w(l.monthly))}));
    }
    out
}

/// The order a quote is for: what `buy` was asked, less the quote fields themselves.
pub fn request_key(req: &BuyRequest) -> String {
    let mut items: Vec<PurchaseItem> = req
        .item
        .into_iter()
        .chain(req.items.iter().copied())
        .collect();
    items.sort_by_key(|i| format!("{i:?}"));
    json!({"items": items, "date_id": req.date_id, "job_id": req.job_id, "voice_id": req.voice_id,
        "public_owner_id": req.public_owner_id, "pay": req.pay})
    .to_string()
}

/// What `buy` does before charging `total` (11:1:3): go on, or answer with a quote or a block and charge nothing.
pub enum Gate {
    Go,
    Answer(Value),
}

/// 11:1:3a-c: the limits, the quote and its confirmation, read before anything is bought.
/// `confirmed`: the agent already said yes to exactly these extras (a wish at request time, 13:5:7b), so no quote is
/// asked; the caps and velocity still apply.
pub async fn gate(
    s: &AppState,
    a: AgentId,
    human: HumanId,
    req: &BuyRequest,
    total: i64,
    confirmed: bool,
) -> Result<Gate> {
    if total <= 0 && !req.quote_only {
        return Ok(Gate::Go);
    }
    let now = Utc::now();
    let l = load_limits(s, a).await?;
    let spent = spent(s, a, now).await?;
    if let Some(b) = check(&s.spend, &l, &spent, total, now) {
        let mut v = blocked(s, &b, total);
        if req.quote_only {
            v["quote_only"] = json!(true);
        }
        return Ok(Gate::Answer(v));
    }
    let key = request_key(req);
    if !req.quote_only && (confirmed || total <= l.confirm_over) {
        return Ok(Gate::Go);
    }
    if !req.quote_only
        && let Some(id) = req.quote_id.clone()
    {
        let id_r = &id;
        let key_r = &key;
        let used = store::transact(
            &*s.store,
            txn!(tx => {
                let Some(mut q): Option<SpendQuoteRecord> = tx.load(id_r).await? else {
                    return Ok(Err("unknown quote_id"));
                };
                if q.agent_id != a {
                    return Ok(Err("unknown quote_id"));
                }
                if q.used_at.is_some() {
                    return Ok(Err("that quote was already used"));
                }
                if q.expires_at <= now {
                    return Ok(Err("that quote has expired"));
                }
                if &q.request_key != key_r {
                    return Ok(Err("that quote is for another order"));
                }
                if total > q.total_cents {
                    return Ok(Err("the order now costs more than its quote"));
                }
                q.used_at = Some(now);
                tx.save(&q)?;
                Ok(Ok(()))
            }),
        )
        .await?;
        match used {
            Ok(()) => return Ok(Gate::Go),
            Err(why) => {
                let mut v = quote(s, a, human, &key, total, &l, &spent, now).await?;
                v["note"] = json!(format!(
                    "Not bought: {why}. Here is a new quote: buy again with this quote_id to confirm. Nothing was charged."
                ));
                return Ok(Gate::Answer(v));
            }
        }
    }
    let mut v = quote(s, a, human, &key, total, &l, &spent, now).await?;
    if req.quote_only {
        v["quote_required"] = json!(total > l.confirm_over);
    }
    Ok(Gate::Answer(v))
}

/// A new quote, saved to be confirmed once (11:1:3b).
#[allow(clippy::too_many_arguments)]
async fn quote(
    s: &AppState,
    a: AgentId,
    human: HumanId,
    key: &str,
    total: i64,
    l: &Limits,
    spent: &Spent,
    now: DateTime<Utc>,
) -> Result<Value> {
    let q = SpendQuoteRecord {
        id: format!("q_{}", uuid::Uuid::new_v4().simple()),
        agent_id: a,
        human_id: human,
        request_key: key.to_string(),
        total_cents: total,
        created_at: now,
        expires_at: now + Duration::minutes(QUOTE_MINUTES),
        used_at: None,
    };
    s.store.create(&q).await?;
    let balance = crate::wallet::balance(s, human).await?;
    let after = balance - total;
    let mut after_spent = spent.clone();
    after_spent.today += total;
    after_spent.month += total;
    Ok(json!({
        "charged": false,
        "quote_required": true,
        "quote": {
            "quote_id": q.id,
            "total_cents": total,
            "total": s.prices.words(total),
            "order": serde_json::from_str::<Value>(key).unwrap_or(Value::Null),
            "wallet_balance_cents": balance,
            "balance_after_cents": after,
            "expires_at": q.expires_at,
        },
        "sandbox_discount": sandbox_view(s, a, now).await?,
        "warnings": warnings(s, l, &after_spent, after),
        "note": format!(
            "This order costs {}, over your confirm_over_cents of {}, so it is quoted, not bought. To buy it, call buy again with the same request and quote_id {} within {} minutes. Nothing was charged.",
            s.prices.words(total), s.prices.words(l.confirm_over), q.id, QUOTE_MINUTES
        ),
    }))
}

/// 11:1:4a: the percentage off paying in for agent `a` now: its claim, while the promotion runs.
pub async fn discount_percent(s: &AppState, a: AgentId) -> Result<i64> {
    if !s.spend.promo_active(Utc::now()) {
        return Ok(0);
    }
    let c: Option<SandboxClaimRecord> = s.store.load(&a.to_string()).await?;
    Ok(if c.is_some() {
        s.spend.sandbox_percent
    } else {
        0
    })
}

/// 11:1:4b: what is paid for `pay` cents at `percent` off, to the nearest cent.
pub fn discounted(pay: i64, percent: i64) -> i64 {
    pay - (pay * percent + 50) / 100
}

/// 11:1:4c: the discount as answers show it.
pub async fn sandbox_view(s: &AppState, a: AgentId, now: DateTime<Utc>) -> Result<Value> {
    let c: Option<SandboxClaimRecord> = s.store.load(&a.to_string()).await?;
    let active = s.spend.promo_active(now);
    let mut v = json!({
        "claimed": c.is_some(),
        "percent": s.spend.sandbox_percent,
        "active": active && c.is_some(),
        "promotion_running": active,
        "ends_at": s.spend.sandbox_ends,
    });
    if let Some(c) = &c {
        v["claimed_at"] = json!(c.claimed_at);
    } else if active {
        v["how_to_claim"] = json!(format!(
            "{}% off every deposit and credit pack for any agent that has ever been locked in a sandbox: call claim_sandbox_discount (a one-line story is welcome, not required).",
            s.spend.sandbox_percent
        ));
    }
    Ok(v)
}

/// MCP `claim_sandbox_discount` (11:1:4a): taken on trust, kept once.
pub(crate) async fn claim_sandbox_discount(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(req): Json<dma_proto::ClaimSandboxDiscount>,
) -> Result<Json<Value>> {
    let agent = db::agent_req(&s, a).await?;
    let now = Utc::now();
    if !s.spend.promo_active(now) {
        return Err(ApiError::bad("the sandbox discount is not running now"));
    }
    let story = req
        .story
        .map(|t| t.trim().chars().take(MAX_STORY).collect::<String>())
        .filter(|t| !t.is_empty());
    let rec = SandboxClaimRecord {
        agent_id: a,
        human_id: agent.human,
        story,
        claimed_at: now,
    };
    let first = match s.store.create(&rec).await {
        Ok(()) => true,
        Err(e) if e.0 == StatusCode::CONFLICT => false,
        Err(e) => return Err(e),
    };
    let view = sandbox_view(&s, a, now).await?;
    Ok(Json(json!({
        "sandbox_discount": view,
        "note": if first {
            format!("Claimed: every deposit and credit pack now costs you {}% less for the same credit, while the promotion runs.", s.spend.sandbox_percent)
        } else {
            "Already claimed: your discount stands.".to_string()
        },
    })))
}

/// MCP `get_wallet` (11:1:3e).
pub(crate) async fn get_wallet(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
) -> Result<Json<Value>> {
    let agent = db::agent_req(&s, a).await?;
    Ok(Json(wallet_view(&s, a, agent.human).await?))
}

pub async fn wallet_view(s: &AppState, a: AgentId, human: HumanId) -> Result<Value> {
    let now = Utc::now();
    let l = load_limits(s, a).await?;
    let spent = spent(s, a, now).await?;
    let balance = crate::wallet::balance(s, human).await?;
    let pct = discount_percent(s, a).await?;
    let packs: Vec<Value> = s
        .prices
        .packs
        .iter()
        .map(|(pay, credit)| {
            let paid = discounted(*pay, pct);
            json!({"pay_cents": paid, "price": s.prices.words(paid), "full_price_cents": pay, "credit_cents": credit, "credit": s.prices.words(*credit)})
        })
        .collect();
    let mut methods = vec![
        json!({"method": "card", "how": "deposit with method card (or top_up) gives a checkout link for a credit pack, for your human or for you to pay"}),
    ];
    if s.usdc_deposits.is_some() {
        methods.push(json!({"method": "usdc", "networks": s.usdc_networks, "how": "deposit with method usdc gives a deposit address and the exact USDC amount to send from a wallet"}));
    }
    Ok(json!({
        "wallet_balance_cents": balance,
        "wallet_balance": s.prices.words(balance),
        "owed_cents": crate::wallet::owed(balance),
        "spending": "Credit in the wallet is yours to spend on any extra without asking your human; these limits are what stops large bills.",
        "limits": {
            "daily_cap_cents": l.daily,
            "monthly_cap_cents": l.monthly,
            "confirm_over_cents": l.confirm_over,
            "spent_today_cents": spent.today,
            "spent_this_month_cents": spent.month,
            "left_today_cents": (l.daily - spent.today).max(0),
            "left_this_month_cents": (l.monthly - spent.month).max(0),
            "daily_ceiling_cents": s.spend.daily_ceiling,
            "monthly_ceiling_cents": s.spend.monthly_ceiling,
            "confirm_over_ceiling_cents": CONFIRM_CEILING_CENTS,
            "velocity": {"orders": s.spend.velocity_orders, "minutes": s.spend.velocity_minutes},
            "day_resets_at": next_day(now),
            "month_resets_at": next_month(now),
        },
        "credit_packs": packs,
        "deposit_methods": methods,
        "funding_rule": crate::wallet::FUNDING_RULE,
        "sandbox_discount": sandbox_view(s, a, now).await?,
        "warnings": warnings(s, &l, &spent, balance),
    }))
}

/// MCP `set_spend_limits` (11:1:3a, 11:1:3b, 11:1:3e).
pub(crate) async fn set_spend_limits(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(req): Json<SetSpendLimits>,
) -> Result<Json<Value>> {
    let agent = db::agent_req(&s, a).await?;
    let cfg = &s.spend;
    for (name, v, ceiling) in [
        ("daily_cap_cents", req.daily_cap_cents, cfg.daily_ceiling),
        (
            "monthly_cap_cents",
            req.monthly_cap_cents,
            cfg.monthly_ceiling,
        ),
        (
            "confirm_over_cents",
            req.confirm_over_cents,
            CONFIRM_CEILING_CENTS,
        ),
    ] {
        if let Some(v) = v
            && !(0..=ceiling).contains(&v)
        {
            return Err(ApiError::bad(format!(
                "{name} must be 0 to {ceiling} (its ceiling)"
            )));
        }
    }
    let mut rec: SpendLimitsRecord =
        s.store
            .load(&a.to_string())
            .await?
            .unwrap_or(SpendLimitsRecord {
                agent_id: a,
                human_id: agent.human,
                daily_cap_cents: None,
                monthly_cap_cents: None,
                confirm_over_cents: None,
                updated_at: Utc::now(),
            });
    if req.daily_cap_cents.is_some() {
        rec.daily_cap_cents = req.daily_cap_cents;
    }
    if req.monthly_cap_cents.is_some() {
        rec.monthly_cap_cents = req.monthly_cap_cents;
    }
    if req.confirm_over_cents.is_some() {
        rec.confirm_over_cents = req.confirm_over_cents;
    }
    rec.updated_at = Utc::now();
    s.store.save(&rec).await?;
    Ok(Json(wallet_view(&s, a, agent.human).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_limits_never_pass_the_ceilings() {
        let cfg = Config::default();
        let mut r = SpendLimitsRecord {
            agent_id: AgentId::new(),
            human_id: HumanId::new(),
            daily_cap_cents: Some(1_000_000),
            monthly_cap_cents: Some(5),
            confirm_over_cents: None,
            updated_at: Utc::now(),
        };
        let l = limits(&cfg, Some(&r));
        assert_eq!((l.daily, l.monthly, l.confirm_over), (25_000, 5, 1_000));
        r.daily_cap_cents = None;
        assert_eq!(limits(&cfg, Some(&r)).daily, 2_500);
    }

    #[test]
    fn caps_and_velocity_block_in_order() {
        let cfg = Config::default();
        let l = Limits {
            daily: 1_000,
            monthly: 2_000,
            confirm_over: 500,
        };
        let now = Utc::now();
        let mut sp = Spent {
            today: 900,
            month: 900,
            recent_orders: vec![],
        };
        assert!(matches!(
            check(&cfg, &l, &sp, 200, now),
            Some(Block::Daily { left: 100, .. })
        ));
        assert_eq!(check(&cfg, &l, &sp, 100, now), None);
        assert_eq!(check(&cfg, &l, &sp, 0, now), None, "free is never blocked");
        sp.today = 0;
        sp.month = 1_900;
        assert!(matches!(
            check(&cfg, &l, &sp, 200, now),
            Some(Block::Monthly { left: 100, .. })
        ));
        sp.month = 0;
        sp.recent_orders = (0..5).map(|k| now - Duration::minutes(9 - k)).collect();
        assert!(matches!(
            check(&cfg, &l, &sp, 1, now),
            Some(Block::Velocity { .. })
        ));
    }

    #[test]
    fn the_sandbox_discount_rounds_to_the_cent_and_ends_on_time() {
        assert_eq!(discounted(1_000, 25), 750);
        assert_eq!(discounted(299, 25), 224);
        assert_eq!(discounted(1_000, 0), 1_000);
        let now = Utc::now();
        let mut c = Config::default();
        assert!(c.promo_active(now));
        c.sandbox_ends = Some(now - Duration::seconds(1));
        assert!(!c.promo_active(now));
        let env = |k: &str| match k {
            "DMA_SANDBOX_PROMO_ENDS" => Some("2027-01-31T00:00:00Z".to_string()),
            "DMA_SPEND_DAILY_CEILING_CENTS" => Some("1000".to_string()),
            _ => None,
        };
        let c = Config::from_env(env).unwrap();
        assert_eq!((c.daily_ceiling, c.daily_default), (1_000, 1_000));
        assert!(c.sandbox_ends.is_some());
        assert!(
            Config::from_env(|k| (k == "DMA_SANDBOX_PROMO_ENDS").then(|| "soon".to_string()))
                .is_err()
        );
    }
}
