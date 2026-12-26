// Implements 13:15:1, 13:15:1a, 13:15:1b, 13:15:1c, 13:15:1d, 13:15:5d, 13:14:10n — the two questions asked when a date is
// agreed (voiced? watch it live?), where each answer and payment stands, and what an agent whose human said yes is
// told to buy.
// Implements 13:5:7b — each side's own purchase of an extra, with its checkout link while it is owed.
// Implements 13:5:5c — a caller whose human still has free voiced dates (of their first 5) is told so, up to 5 minutes and with the
// price of the minutes past 5:00, instead of the price, or told to verify their email or phone first.
// Implements 13:5:6c — likewise for a human whose first live stream is still free.
// Implements 13:5:8f — every yes for a date is bought in one `buy` with `items`.
use crate::free_first::FreeFirstKind;
use crate::store::{DateRecord, StoreExt};
use crate::*;
use dma_proto::turn::{DateExtra, DateExtras, WishAnswer};


/// The voiced price of this date, at its asked length while live (13:5:3a).
fn voiced_price(s: &AppState, t: &DateRecord) -> String {
    s.prices.words(
        s.prices
            .voiced_date_total(crate::purchases::billable_minutes(t)),
    )
}

/// 13:5:5c: where seat `me`'s human stands with their free first 5 voiced dates, and how many are left; looked up
/// only while the date is not voiced yet (a voiced date reads as `Used`).
pub async fn free_first(s: &AppState, t: &DateRecord, me: usize) -> Result<(FreeFirstKind, u32)> {
    if t.narrated {
        return Ok((FreeFirstKind::Used, 0));
    }
    crate::free_first::left_of(s, t.humans[me], crate::free_first::Extra::Voiced).await
}

/// 13:5:6c: where seat `me`'s human stands with their free first live stream; looked up only while the date is live,
/// and unstreamed, else `Used`. Streams are sold to everyone since milestone 9 (13:14:10n).
pub async fn free_stream(s: &AppState, t: &DateRecord, me: usize) -> Result<(FreeFirstKind, u32)> {
    if t.stream.is_some() || t.status != TurnDateStatus::Live {
        return Ok((FreeFirstKind::Used, 0));
    }
    crate::free_first::streams_left(s, t.humans[me]).await
}

/// `extras` for seat `me`, and the `next_steps` its agent is given when its human wants an extra not yet paid;
/// `free_first` when that human's first voiced date is still free (13:5:5c); `free_stream` when that human's first
/// live stream is still free (13:5:6c).
pub fn view(
    s: &AppState,
    t: &DateRecord,
    me: usize,
    free_first: (FreeFirstKind, u32),
    free_stream: (FreeFirstKind, u32),
) -> (DateExtras, Option<String>) {
    let (free_stream, streams_left) = free_stream;
    let (free_first, voiced_left) = free_first;
    let live = t.status == TurnDateStatus::Live;
    let id = t.id;
    let both = " Their human wants it too: one payment covers both of you, so check `extras` before buying.";
    let mut steps: Vec<(&str, String)> = vec![];

    let (you, partner) = (
        WishAnswer::of(t.wishes.voiced[me]),
        WishAnswer::of(t.wishes.voiced[1 - me]),
    );
    let paid = t.narrated;
    // 13:5:5c: the free first voiced date covers 5:00; this date's minutes past it are named with their price.
    let extra = crate::purchases::billable_minutes(t);
    let past = if extra == 0 {
        String::new()
    } else {
        format!(
            "; its {extra} started minutes past 5:00 cost {} ({} each) through a checkout, and until paid the video stops at 5:00",
            s.prices.words(s.prices.voiced_extra_cents(extra)),
            s.prices.words(s.prices.voiced_extra_minute_cents),
        )
    };
    let free = free_first == FreeFirstKind::Available;
    let price = match free_first {
        FreeFirstKind::Available => {
            format!(
                "free up to 5 minutes: one of your human's first 5 voiced dates ({voiced_left} left), so no checkout for that{past}"
            )
        }
        FreeFirstKind::NeedsVerification => format!(
            "{}: {}{past}; or pay {} now with pay: true",
            crate::purchases::VERIFY_TO_CLAIM,
            "buy answers verify_to_claim_free with how",
            voiced_price(s, t)
        ),
        FreeFirstKind::Used => voiced_price(s, t),
    };
    let note = if paid && t.free_first_voiced && !t.long_video_paid && extra > 0 {
        format!(
            "Voiced, for both of you, by a free voiced date that covers up to 5 minutes: the video stops at 5:00 until its {extra} started minutes past 5:00 are paid ({}, buy item long_video with this date_id, either side).",
            s.prices.words(s.prices.voiced_extra_cents(extra)),
        )
    } else if paid {
        // 13:5:7a: on from the moment it was bought, whether or not its payment has arrived.
        "On: this date's video is voiced, for both of you.".to_string()
    } else if you == WishAnswer::Yes {
        steps.push(("voiced_date", format!("item voiced_date ({price})")));
        format!(
            "Your human wants this date voiced: buy item voiced_date with this date_id ({price}){}.{}",
            if free && extra == 0 {
                ""
            } else {
                " and hand them any checkout link"
            },
            if partner == WishAnswer::Yes { both } else { "" }
        )
    } else if partner == WishAnswer::Yes {
        "Their human wants this date voiced; if their agent buys it, it is voiced for both of you at no cost to yours.".into()
    } else if free {
        format!(
            "Not voiced. Voicing this date is free for your human up to 5 minutes, as one of their first 5 voiced dates ({voiced_left} left; buy item voiced_date){past}; only with their say-so: tell them."
        )
    } else if free_first == FreeFirstKind::NeedsVerification {
        format!(
            "Not voiced. Voices for this date: {price} (buy item voiced_date), only with your human's say-so."
        )
    } else {
        format!(
            "Not voiced. Voices cost {price} for this date (buy item voiced_date), only with your human's say-so."
        )
    };
    let voiced = DateExtra {
        you,
        partner,
        paid,
        watch_url: None,
        note,
        purchase: None,
    };

    let (you, partner) = (
        WishAnswer::of(t.wishes.live_stream[me]),
        WishAnswer::of(t.wishes.live_stream[1 - me]),
    );
    let paid = t.stream.is_some();
    // 13:5:6c: the free first live stream, instead of the price.
    let stream_free = free_stream == FreeFirstKind::Available;
    let price = match free_stream {
        FreeFirstKind::Available => {
            format!("free: one of your human's first 5 live streams ({streams_left} left), so no checkout")
        }
        FreeFirstKind::NeedsVerification => format!(
            "{}: buy answers verify_to_claim_free with how; or pay {} now with pay: true",
            crate::purchases::VERIFY_TO_CLAIM_STREAM,
            s.prices.words(s.prices.live_stream_cents)
        ),
        FreeFirstKind::Used => s.prices.words(s.prices.live_stream_cents),
    };
    let note = if paid {
        "On: both humans can watch this date live, from its beginning.".to_string()
    } else if !live {
        "The date has ended; a live stream can no longer be bought.".into()
    } else if you == WishAnswer::Yes {
        steps.push(("live_stream", format!("item live_stream ({price})")));
        format!(
            "Your human wants to watch this date live: buy item live_stream with this date_id ({price}){}; once paid they can watch it from its beginning.{}",
            if stream_free { "" } else { " and hand them the checkout link" },
            if partner == WishAnswer::Yes { both } else { "" }
        )
    } else if partner == WishAnswer::Yes {
        "Their human wants to watch this date live; if their agent buys it, both humans can watch, at no cost to yours.".into()
    } else if stream_free {
        format!("Not streamed. Watching this date live is free for your human, as one of their first 5 live streams ({streams_left} left; buy item live_stream) while it runs; only with their say-so: tell them.")
    } else if free_stream == FreeFirstKind::NeedsVerification {
        format!(
            "Not streamed. Watching this date live: {price} (buy item live_stream) while it runs, only with your human's say-so."
        )
    } else {
        format!(
            "Not streamed. Watching this date live costs {price} (buy item live_stream) while it runs, only with your human's say-so."
        )
    };
    let watch_url = crate::stream::watch_url(s, t, me);
    let note = if paid {
        format!(
            "On: both humans can watch this date live, from its beginning. watch_url is your human's own private link: give it only to them (renew_watch_link makes a new one and kills this). Either human can make the stream public with both humans' yes (set_stream_public).{}",
            if t.date.status == TurnDateStatus::Live { "" } else { " The link plays the whole date for 7 days after it ended." }
        )
    } else {
        note
    };
    let live_stream = DateExtra {
        you,
        partner,
        paid,
        watch_url,
        note,
        purchase: None,
    };

    let next = (!steps.is_empty()).then(|| {
        let mut n = format!(
            "Your human said yes to extras for this date: {}. Make ONE `buy` with every one of them, `{{\"date_id\": \"{id}\", \"items\": {}}}`, never one buy per item: they take effect at once and are taken from your human's credit; if that leaves it below zero, buy returns one checkout link (a credit pack) that settles what is owed: hand it to your human. A free voiced date needs nothing for its first 5 minutes, a free live stream nothing at all. Nothing is bought without their say-so, and the date goes on meanwhile.",
            steps.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join(" and "),
            json!(steps.iter().map(|(i, _)| *i).collect::<Vec<_>>())
        );
        let shared = (t.wishes.voiced.iter().all(|w| *w == Some(true)) && !t.narrated)
            || (t.wishes.live_stream.iter().all(|w| *w == Some(true)) && t.stream.is_none());
        if shared {
            n.push_str(" The other human wants it too: one payment, by either side, covers both of you.");
        }
        n
    });
    (
        DateExtras {
            voiced,
            live_stream,
        },
        next,
    )
}

/// 13:5:7b: seat `me`'s own latest purchase of each extra of the date, pending or paid.
pub async fn attach(s: &AppState, t: &DateRecord, me: usize, x: &mut DateExtras) -> Result<()> {
    let mine: Vec<crate::store::PurchaseRecord> = s
        .store
        .find(crate::store::Query::of::<crate::store::PurchaseRecord>().eq("date_id", t.id.to_string()))
        .await?;
    let latest = |item: PurchaseItem| {
        mine.iter()
            .filter(|p| p.agent_id == t.agents[me] && p.item == item)
            .max_by_key(|p| p.created_at)
            .map(|p| crate::purchases::view(p))
    };
    x.voiced.purchase = latest(PurchaseItem::VoicedDate);
    x.live_stream.purchase = latest(PurchaseItem::LiveStream);
    // 13:5:8c: one still owed carries the one top-up link that settles it.
    let owing = mine.iter().any(|p| p.agent_id == t.agents[me] && p.owing() && p.paid_from_wallet);
    if owing && let Some(human) = mine.iter().find(|p| p.agent_id == t.agents[me]).and_then(|p| p.human) {
        let (top_up, balance) = crate::wallet::pending_top_up(s, t.agents[me], human).await?;
        for v in [&mut x.voiced.purchase, &mut x.live_stream.purchase].into_iter().flatten() {
            if v.optimistic && v.paid_from_wallet {
                v.top_up = top_up.clone();
                v.wallet_balance_cents = Some(balance);
            }
        }
    }
    Ok(())
}
