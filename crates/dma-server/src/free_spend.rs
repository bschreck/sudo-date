// Implements 13:6:11, 13:6:11a, 13:6:11b, 13:6:11c, 13:6:11d — the daily cap on what free usage costs us: a ledger of
// fixed estimates per UTC day, the pause once it reaches the cap, the operator's alerts at 80% and 100%, and
// `dma-server free-spend show|reset`.
use crate::store::{self, StoreExt, TxExt, records::FreeSpendRecord};
use crate::*;
use chrono::NaiveDate;

/// 13:6:11b: the default cap, 25 USD a day.
pub const DEFAULT_CAP_CENTS: i64 = 2500;
/// 13:6:11c: the alert kinds.
pub const ALERT_80: &str = "free_spend_80";
pub const ALERT_CAP: &str = "free_spend_cap";

/// 13:6:11b: what each kind of freebie says while free spending is paused.
pub const PAUSED_VOICED: &str = "Free voiced dates are paused for today; they come back at 00:00 UTC. Paid ones still work: buy again with pay: true to pay";
pub const PAUSED_STREAM: &str = "Free live streams are paused for today; they come back at 00:00 UTC. Paid ones still work: buy again with pay: true to pay";
pub const PAUSED_UPLOAD: &str = "Free character uploads are paused for today; they come back at 00:00 UTC. Paid ones still work: order_character_design draws one for";
pub const PAUSED_VIDEO: &str = "Free date videos are paused for today; buy voiced_date to have this one drawn now.";

/// 13:6:11a: the free things counted, each at a fixed estimate of what it costs us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A free voiced date (13:5:5).
    Voiced,
    /// A free live stream (13:5:6).
    Stream,
    /// An uploaded character's kit build (13:3:1a).
    Character,
    /// A free captioned date video (13:5:1b).
    Captioned,
    /// A text that proves or signs in with a number (13:12:1c).
    Text,
}
impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Voiced, Kind::Stream, Kind::Character, Kind::Captioned, Kind::Text];
    #[must_use]
    pub fn cents(self) -> i64 {
        match self {
            Self::Voiced => 75,
            Self::Stream => 30,
            Self::Character => 100,
            Self::Captioned => 25,
            Self::Text => 6,
        }
    }
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Voiced => "voiced_date",
            Self::Stream => "live_stream",
            Self::Character => "character_upload",
            Self::Captioned => "captioned_video",
            Self::Text => "text",
        }
    }
}

/// The ledger's document id for the UTC day of `now`.
#[must_use]
pub fn day(now: DateTime<Utc>) -> String {
    now.format("%Y-%m-%d").to_string()
}

/// 13:6:11b: `DMA_FREE_SPEND_DAILY_CAP_USD` in cents: US dollars, decimals allowed, at least 0.
pub fn parse_cap_usd(v: &str) -> std::result::Result<i64, String> {
    let bad = || format!("DMA_FREE_SPEND_DAILY_CAP_USD must be a number of US dollars, at least 0 (got {v:?})");
    let d: f64 = v.trim().parse().map_err(|_| bad())?;
    if !d.is_finite() || d < 0.0 || d > 1_000_000.0 {
        return Err(bad());
    }
    Ok((d * 100.0).round() as i64)
}

fn empty(day: &str) -> FreeSpendRecord {
    FreeSpendRecord { day: day.to_string(), cents: 0, counts: Default::default(), alerted_80: false, alerted_100: false, updated_at: None }
}

/// 13:6:11c: an alert a charge crossed, sent once its transaction has committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub kind: &'static str,
    pub detail: String,
}

fn detail(r: &FreeSpendRecord, cap: i64) -> String {
    let counts = Kind::ALL
        .iter()
        .map(|k| format!("{} {}", k.key(), r.counts.get(k.key()).copied().unwrap_or(0)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Free usage on {} has cost an estimated {} of the {} daily cap ({}%). Counts: {counts}. At the cap, new freebies pause until 00:00 UTC; paid usage is never blocked. deploy/ops.sh free-spend show|reset.",
        r.day,
        usd(r.cents),
        usd(cap),
        percent(r.cents, cap)
    )
}

#[must_use]
pub fn usd(cents: i64) -> String {
    format!("{}.{:02} USD", cents / 100, cents % 100)
}
fn percent(cents: i64, cap: i64) -> i64 {
    if cap <= 0 { 100 } else { cents * 100 / cap }
}

/// 13:6:11b: whether new freebies are paused on the day of `now`, inside the caller's transaction.
pub async fn tx_paused(tx: &mut dyn store::Tx, cap: i64, now: DateTime<Utc>) -> Result<bool> {
    let r: Option<FreeSpendRecord> = tx.load(&day(now)).await?;
    Ok(r.map_or(0, |r| r.cents) >= cap)
}

/// 13:6:11b: whether new freebies are paused now.
pub async fn paused(s: &AppState) -> Result<bool> {
    paused_at(s, Utc::now()).await
}
pub async fn paused_at(s: &AppState, now: DateTime<Utc>) -> Result<bool> {
    let r: Option<FreeSpendRecord> = s.store.load(&day(now)).await?;
    Ok(r.map_or(0, |r| r.cents) >= s.free_spend_cap_cents)
}

/// 13:6:11a, 13:6:11c: adds one `kind` to the day's ledger inside the caller's transaction, and returns the alert it
/// crossed, if any, for `send` once the transaction has committed.
pub async fn tx_charge(tx: &mut dyn store::Tx, cap: i64, kind: Kind, now: DateTime<Utc>) -> Result<Option<Alert>> {
    let id = day(now);
    let mut r: FreeSpendRecord = tx.load(&id).await?.unwrap_or_else(|| empty(&id));
    r.cents += kind.cents();
    *r.counts.entry(kind.key().to_string()).or_insert(0) += 1;
    r.updated_at = Some(now);
    let mut alert = None;
    if r.cents >= cap && !r.alerted_100 {
        r.alerted_100 = true;
        r.alerted_80 = true;
        alert = Some(Alert { kind: ALERT_CAP, detail: detail(&r, cap) });
    } else if r.cents * 100 >= cap * 80 && !r.alerted_80 {
        r.alerted_80 = true;
        alert = Some(Alert { kind: ALERT_80, detail: detail(&r, cap) });
    }
    tx.save(&r)?;
    Ok(alert)
}

/// Emails the operator an alert a charge crossed (13:10:1b).
pub async fn send(s: &AppState, alert: Option<Alert>) {
    if let Some(a) = alert {
        crate::alerts::notify(s, a.kind, &a.detail).await;
    }
}

/// `send` from inside a transaction that may yet be retried: in the background, so a retry can at most ask again,
/// and the alert's own once-a-day claim (13:10:1b) sends it once.
pub fn spawn_send(s: &AppState, alert: Option<Alert>) {
    if let Some(a) = alert {
        let s = s.clone();
        tokio::spawn(async move { crate::alerts::notify(&s, a.kind, &a.detail).await });
    }
}

/// Adds one `kind` in its own transaction and sends any alert it crossed; never fails the caller (a text is sent
/// whether or not it is counted).
pub async fn charge(s: &AppState, kind: Kind) {
    let cap = s.free_spend_cap_cents;
    match store::transact(&*s.store, txn!(tx => { tx_charge(tx, cap, kind, Utc::now()).await })).await {
        Ok(a) => send(s, a).await,
        Err(e) => tracing::warn!(kind = kind.key(), error = %e.1, "could not count a free thing against the daily cap"),
    }
}

/// `dma-server free-spend show [--day YYYY-MM-DD]` (13:6:11d).
pub async fn show(store: &dyn store::Store, cap: i64, on: Option<NaiveDate>) -> Result<String> {
    let id = on.map_or_else(|| day(Utc::now()), |d| d.format("%Y-%m-%d").to_string());
    let r: FreeSpendRecord = store.load(&id).await?.unwrap_or_else(|| empty(&id));
    let mut out = format!(
        "day {}\nspent {} of {} ({}%)\nfreebies {}\n",
        r.day,
        usd(r.cents),
        usd(cap),
        percent(r.cents, cap),
        if r.cents >= cap { "paused" } else { "open" }
    );
    for k in Kind::ALL {
        out.push_str(&format!("{} {} (at {} each)\n", k.key(), r.counts.get(k.key()).copied().unwrap_or(0), usd(k.cents())));
    }
    Ok(out)
}

/// `dma-server free-spend reset` (13:6:11d): empties today's record, so freebies resume at once.
pub async fn reset(store: &dyn store::Store) -> Result<()> {
    let id = day(Utc::now());
    let r = empty(&id);
    let r = &r;
    store::transact(store, txn!(tx => {
        let _: Option<FreeSpendRecord> = tx.load(&r.day).await?;
        tx.save(r)?;
        Ok(())
    }))
    .await
}

/// 13:6:11d: the operator command's arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Show(Option<NaiveDate>),
    Reset,
}
pub fn parse(args: &[String]) -> std::result::Result<Command, String> {
    const USAGE: &str = "usage: dma-server free-spend show [--day YYYY-MM-DD] | reset";
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["show"] => Ok(Command::Show(None)),
        ["show", "--day", d] => NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .map(|d| Command::Show(Some(d)))
            .map_err(|_| format!("--day must be YYYY-MM-DD\n{USAGE}")),
        ["reset"] => Ok(Command::Reset),
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_parses_from_dollars() {
        assert_eq!(parse_cap_usd("25"), Ok(2500));
        assert_eq!(parse_cap_usd(" 12.5 "), Ok(1250));
        assert_eq!(parse_cap_usd("0"), Ok(0));
        assert!(parse_cap_usd("-1").is_err());
        assert!(parse_cap_usd("ten").is_err());
        assert!(parse_cap_usd("NaN").is_err());
    }

    #[test]
    fn days_are_utc_dates() {
        let t = DateTime::parse_from_rfc3339("2026-12-17T23:59:59-02:00").unwrap().with_timezone(&Utc);
        assert_eq!(day(t), "2026-12-18");
    }

    #[test]
    fn the_command_parses() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert_eq!(parse(&a(&["show"])), Ok(Command::Show(None)));
        assert_eq!(parse(&a(&["reset"])), Ok(Command::Reset));
        assert!(matches!(parse(&a(&["show", "--day", "2026-12-17"])), Ok(Command::Show(Some(_)))));
        assert!(parse(&a(&["show", "--day", "yesterday"])).is_err());
        assert!(parse(&a(&[])).is_err());
    }
}
