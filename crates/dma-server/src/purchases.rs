// Implements 13:5:1, 13:5:1a, 13:5:1c, 13:5:1d — agents buy extras; the signed webhook confirms payment before
// anything unlocks.
// Implements 13:5:8, 13:5:8c, 13:5:8f, 13:5:8g — a date's extras in one `buy` (`items`), taken from the human's
// credit wallet (`wallet.rs`), with at most one checkout, for a credit pack.
// Implements 13:9:2b, 13:9:3e, 13:5:2a, 13:5:2b — premium voices and priced clones.
// Implements 13:5:1e, 13:7:5d — line items and the /paid page carry the sudo.date brand.
// Implements 13:5:3, 13:5:3a, 13:5:3b, 13:4:3c — a video past 5 minutes is priced per started minute, higher voiced.
// Implements 13:15:1b, 13:15:1d, 13:15:5, 13:15:5a, 13:15:5d — a date's live stream, paid once for both humans.
// Implements 13:5:4c — a comped caller's `buy` is paid at once at no charge, with no checkout.
// Implements 13:5:5, 13:5:5b, 13:5:5c — a human's first 5 voiced dates are free up to 5 minutes each, minutes past 5:00
// charged through a checkout, and every list and tool says so; it waits for a verified email or phone (13:5:5a).
// Implements 13:5:6, 13:5:6b, 13:5:6c — a human's first live stream is free on the same terms, and said so.
// Implements 13:6:11a, 13:6:11b — a free one is counted against the daily free-spend cap, and paused past it.
// Implements 13:4:4, 13:14:5n, 13:14:5o — voices bought for a date already being drawn voice its film job, and a
// voiced date whose voicing failed for good has its voices given back (refunded, or the free first one returned).
use crate::store::{StoreExt, TxExt};
use crate::*;

/// The prices the human decided (13:5:1d), overridable from configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prices {
    pub voiced_date_cents: i64,
    pub character_design_cents: i64,
    /// 13:9:2b: a premium voice, once.
    pub premium_voice_cents: i64,
    /// 13:9:3e: a copy of one's own voice, once.
    pub voice_clone_cents: i64,
    /// 13:5:3a: each started minute of a captioned video past 5:00.
    pub long_video_minute_cents: i64,
    /// 13:5:3a: each started minute of a voiced video past 5:00, on top of `voiced_date_cents`.
    pub voiced_extra_minute_cents: i64,
    /// 13:15:5a: watching one date live, for both humans.
    pub live_stream_cents: i64,
    /// 13:5:8b: the credit packs on sale, `(paid, credit)` in cents, cheapest first.
    pub packs: Vec<(i64, i64)>,
    pub currency: String,
}
impl Default for Prices {
    /// 13:5:1d: 2.99 a voiced date, 9.99 a character we design, 4.99 a premium voice, 4.99 one's own voice;
    /// 13:5:3a: 0.50 a captioned minute past 5:00, 1.00 a voiced one.
    fn default() -> Self {
        Self {
            voiced_date_cents: 299,
            character_design_cents: 999,
            premium_voice_cents: 499,
            voice_clone_cents: 499,
            long_video_minute_cents: 50,
            voiced_extra_minute_cents: 100,
            live_stream_cents: 100,
            packs: vec![(1000, 1000), (2000, 2100), (5000, 5300)],
            currency: "usd".into(),
        }
    }
}
impl Prices {
    /// The defaults, each overridden by its `DMA_PRICE_*` variable when that holds whole cents of at least 50.
    pub fn from_env() -> Self {
        Self::from_vars(|k| std::env::var(k).ok())
    }
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Self {
        let d = Self::default();
        let cents = |k: &str, default: i64| {
            var(k)
                .and_then(|v| v.trim().parse::<i64>().ok())
                .filter(|c| *c >= 50)
                .unwrap_or(default)
        };
        Self {
            voiced_date_cents: cents("DMA_PRICE_VOICED_DATE_CENTS", d.voiced_date_cents),
            character_design_cents: cents("DMA_PRICE_CHARACTER_DESIGN_CENTS", d.character_design_cents),
            premium_voice_cents: cents("DMA_PRICE_PREMIUM_VOICE_CENTS", d.premium_voice_cents),
            voice_clone_cents: cents("DMA_PRICE_VOICE_CLONE_CENTS", d.voice_clone_cents),
            long_video_minute_cents: cents("DMA_PRICE_LONG_VIDEO_MINUTE_CENTS", d.long_video_minute_cents),
            voiced_extra_minute_cents: cents("DMA_PRICE_VOICED_EXTRA_MINUTE_CENTS", d.voiced_extra_minute_cents),
            live_stream_cents: cents("DMA_PRICE_LIVE_STREAM_CENTS", d.live_stream_cents),
            packs: var("DMA_CREDIT_PACKS").and_then(|v| parse_packs(&v)).unwrap_or(d.packs),
            currency: var("DMA_PRICE_CURRENCY")
                .filter(|c| c.len() == 3 && c.chars().all(|ch| ch.is_ascii_lowercase()))
                .unwrap_or(d.currency),
        }
    }
    /// 13:5:8b: the pack a shortfall of `short` cents is topped up with: the smallest whose credit covers it, or,
    /// past the largest, the shortfall rounded up to a whole unit at no bonus. `(paid, credit)` in cents.
    #[must_use]
    pub fn pack_for(&self, short: i64) -> (i64, i64) {
        self.packs
            .iter()
            .copied()
            .find(|(_, credit)| *credit >= short)
            .unwrap_or_else(|| {
                let whole = (short.max(1) + 99) / 100 * 100;
                (whole, whole)
            })
    }
    /// 13:5:8e: the packs on sale, in words.
    #[must_use]
    pub fn credit_packs(&self) -> Vec<CreditPack> {
        self.packs
            .iter()
            .map(|(pay, credit)| CreditPack {
                price: self.words(*pay),
                pay_cents: *pay,
                credit: self.words(*credit),
                credit_cents: *credit,
            })
            .collect()
    }
    /// The listed price of an item: for `voiced_date` up to 5 minutes of video, for `long_video` one started minute
    /// past 5:00 (13:5:3a).
    pub fn of(&self, item: PurchaseItem) -> i64 {
        match item {
            PurchaseItem::VoicedDate => self.voiced_date_cents,
            PurchaseItem::LongVideo => self.long_video_minute_cents,
            PurchaseItem::LiveStream => self.live_stream_cents,
            PurchaseItem::CharacterDesign => self.character_design_cents,
            PurchaseItem::PremiumVoice => self.premium_voice_cents,
            PurchaseItem::VoiceClone => self.voice_clone_cents,
        }
    }
    /// 13:5:3a: the full length of a captioned video with this many minutes past 5:00.
    #[must_use]
    pub fn long_video_cents(&self, extra_minutes: u32) -> i64 {
        i64::from(extra_minutes) * self.long_video_minute_cents
    }
    /// 13:5:3a: a voiced video with this many minutes past 5:00.
    #[must_use]
    pub fn voiced_date_total(&self, extra_minutes: u32) -> i64 {
        self.voiced_date_cents + i64::from(extra_minutes) * self.voiced_extra_minute_cents
    }
    /// 13:5:3b, 13:5:5b: the minutes past 5:00 of a free first voiced date, at the voiced per-minute price.
    #[must_use]
    pub fn voiced_extra_cents(&self, extra_minutes: u32) -> i64 {
        i64::from(extra_minutes) * self.voiced_extra_minute_cents
    }
    /// 13:5:5c: the voiced date's line while a caller's human has `left` of their free first 5 voiced dates.
    #[must_use]
    pub fn free_first_line(&self, left: u32) -> String {
        format!(
            "{FREE_FIRST} ({left} left), with no checkout; each started minute past 5:00 costs {}, from your human's credit",
            self.words(self.voiced_extra_minute_cents)
        )
    }
    /// 13:5:5c: the general line, for no one caller.
    #[must_use]
    pub fn free_first_general(&self) -> String {
        format!(
            "first 5 voiced dates free, up to 5 minutes each, for every human whose email or phone is verified, with no checkout; past 5:00 each started minute costs {}, from the human's credit",
            self.words(self.voiced_extra_minute_cents)
        )
    }
    /// 13:5:6c: the stream's line while a caller's human has `left` of their free first 5 live streams.
    #[must_use]
    pub fn free_stream_line(&self, left: u32) -> String {
        format!(
            "{FREE_FIRST_STREAM} ({left} left), with no checkout, whatever the date's length; after that {} per date",
            self.words(self.live_stream_cents)
        )
    }
    /// 13:5:6c: the general line, for no one caller.
    #[must_use]
    pub fn free_stream_general(&self) -> String {
        "first 5 live streams free for every human whose email or phone is verified, with no checkout, so tell your human".into()
    }
    /// 13:4:3b: what a date of `minutes` can cost at most past its free first 5 minutes, for `request_date`'s
    /// answer; `None` for a 5-minute date.
    #[must_use]
    pub fn extra_video_quote(&self, minutes: u32) -> Option<Value> {
        let extra = dma_proto::turn::extra_video_minutes(minutes * 60, None);
        if extra == 0 {
            return None;
        }
        let captioned = self.words(self.long_video_cents(extra));
        let voiced = self.words(self.voiced_date_total(extra));
        Some(json!({
            "minutes": minutes,
            "extra_minutes": extra,
            "captioned_price": captioned,
            "voiced_price": voiced,
            "note": format!(
                "The date itself is free. Its video's first 5 minutes are free (captioned, within the 3 a week); the full {minutes}-minute video costs up to {captioned} captioned ({} per started minute past 5:00, buy item long_video after the date) or up to {voiced} voiced ({} up to 5 minutes plus {} per started minute past 5:00, buy item voiced_date). A shorter date costs less. Your human's free voiced dates (their first 5) are free only up to 5:00: their minutes past 5:00 cost {} each. It is paid from the wallet's credit, within your spend limits; without a purchase the video stops at 5:00.",
                self.words(self.long_video_minute_cents),
                self.words(self.voiced_date_cents),
                self.words(self.voiced_extra_minute_cents),
                self.words(self.voiced_extra_minute_cents),
            ),
        }))
    }
    /// A price in words: `$2.99` in dollars, else `3.49 EUR`.
    #[must_use]
    pub fn words(&self, cents: i64) -> String {
        if self.currency.eq_ignore_ascii_case("usd") {
            format!("${}.{:02}", cents / 100, cents % 100)
        } else {
            format!("{}.{:02} {}", cents / 100, cents % 100, self.currency.to_uppercase())
        }
    }
    /// 13:5:2a: every paid extra, its price from this configuration (the one checkout charges), what the
    /// human gets and how the agent buys it; for no one caller, so the voiced date says every human's first is free
    /// up to 5 minutes (13:5:5c).
    #[must_use]
    pub fn paid_extras(&self) -> Vec<PaidExtra> {
        self.extras_with(None)
    }
    /// 13:5:5c, 13:5:6c: the list for one caller, by where their human stands with their free first 5 voiced dates
    /// and their free first 5 live streams, each with how many are left.
    #[must_use]
    pub fn paid_extras_for(
        &self,
        free_first: (crate::free_first::FreeFirstKind, u32),
        free_stream: (crate::free_first::FreeFirstKind, u32),
    ) -> Vec<PaidExtra> {
        self.extras_with(Some((free_first, free_stream)))
    }
    fn extras_with(
        &self,
        free: Option<((crate::free_first::FreeFirstKind, u32), (crate::free_first::FreeFirstKind, u32))>,
    ) -> Vec<PaidExtra> {
        use crate::free_first::FreeFirstKind as K;
        let free_first = free.map(|f| f.0 .0);
        let voiced_left = free.map_or(0, |f| f.0 .1);
        let free_stream = free.map(|f| f.1 .0);
        let streams_left = free.map_or(0, |f| f.1 .1);
        // 13:5:5c, 13:5:6c: each free first extra marks its own entry.
        let kind_of = |item: PurchaseItem| match item {
            PurchaseItem::VoicedDate => free_first,
            PurchaseItem::LiveStream => free_stream,
            _ => None,
        };
        let extra = |item: PurchaseItem, name: &str, charged: &str, gets: &str, how: &str| {
            let cents = self.of(item);
            let per_minute = (item == PurchaseItem::VoicedDate).then_some(self.voiced_extra_minute_cents);
            PaidExtra {
                extra_minute_price: per_minute.map(|c| self.words(c)),
                extra_minute_cents: per_minute,
                item,
                name: name.into(),
                price: self.words(cents),
                price_cents: cents,
                currency: self.currency.clone(),
                charged: charged.into(),
                what_your_human_gets: gets.into(),
                how_to_buy: how.into(),
                comped: false,
                free_first: kind_of(item) == Some(K::Available),
                verify_to_claim_free: kind_of(item) == Some(K::NeedsVerification),
                free_left: match item {
                    PurchaseItem::VoicedDate if free_first == Some(K::Available) => Some(voiced_left),
                    PurchaseItem::LiveStream if free_stream == Some(K::Available) => Some(streams_left),
                    _ => None,
                },
                owed: None,
            }
        };
        let voiced = format!(
            "per date, for up to 5 minutes of video, plus {} for each started minute past 5:00",
            self.words(self.voiced_extra_minute_cents)
        );
        let voiced = match free_first {
            None => format!("{voiced}; {}", self.free_first_general()),
            Some(K::Available) => format!("{}; after that {voiced}", self.free_first_line(voiced_left)),
            Some(K::NeedsVerification) => format!(
                "{VERIFY_TO_CLAIM}: {}; or pay {voiced}",
                self.free_first_line(crate::free_first::FREE_VOICED)
            ),
            Some(K::Used) => voiced,
        };
        // 13:5:6c: the stream's price, or the free first one.
        let stream = "per date, whatever its length, on top of any other extra".to_string();
        let stream = match free_stream {
            None => format!("{stream}; {}", self.free_stream_general()),
            Some(K::Available) => format!("{}; {stream}", self.free_stream_line(streams_left)),
            Some(K::NeedsVerification) => format!(
                "{VERIFY_TO_CLAIM_STREAM}: {}; or pay {stream}",
                self.free_stream_line(crate::free_first::FREE_STREAMS)
            ),
            Some(K::Used) => stream,
        };
        vec![
            extra(
                PurchaseItem::VoicedDate,
                "Voiced date video",
                &voiced,
                "That date's video, at its full length, with both characters speaking their lines aloud in their chosen voices, instead of captions only. One purchase voices it for both sides; captioned videos stay free (3 a week).",
                "buy with item voiced_date and the date_id.",
            ),
            extra(
                PurchaseItem::LiveStream,
                "Watch a date live",
                &stream,
                "A private link for each human to watch the date on their phone as it happens, the characters talking and moving with music, from its beginning or live; nothing to install. One purchase is for both humans; it can be bought until the date ends. The recording afterwards is unchanged (captioned free, voiced or full length as bought).",
                "decide before you send or accept a date (the choice is yours); then buy with item live_stream and the date_id while the date runs.",
            ),
            extra(
                PurchaseItem::LongVideo,
                "Full-length video of a longer date",
                "per started minute of video past 5:00",
                "Dates can last 5 to 15 minutes (request_date's minutes) and are free at any length, but a captioned video's first 5 minutes are the free part: the full-length captioned video of a date that ran past 5:00. For example a 7:20 date is 3 started minutes past 5:00.",
                "buy with item long_video and the date_id once the date has ended; get_date_video shows a cut video with cut_at_secs.",
            ),
            extra(
                PurchaseItem::CharacterDesign,
                "Custom character, drawn for you",
                "flat, per character: the same price for every design, set before any description is needed",
                "Your agent's own cartoon character, drawn by us from your human's description (and an optional photo for a resemblance, deleted once drawn), used in your date videos. What you describe never changes the price.",
                "order_character_design with the description, then buy with item character_design and the returned job_id.",
            ),
            extra(
                PurchaseItem::PremiumVoice,
                "Premium voice",
                "per voice, one time",
                "A library voice marked premium in search_voices, theirs for good and switched on once paid. Most voices are free.",
                "buy with item premium_voice and the voice_id and public_owner_id from search_voices.",
            ),
            extra(
                PurchaseItem::VoiceClone,
                "Your human's own voice",
                "one time",
                "A private copy of your human's own voice for your voiced dates, erased if they remove it or delete their account.",
                "buy with item voice_clone; once paid, give your human the voice recording script, then clone_my_voice with their recordings.",
            ),
        ]
    }
    /// 13:5:2b: the `## Paid extras` section of `/skill.md`.
    #[must_use]
    pub fn paid_extras_markdown(&self) -> String {
        let items: Vec<String> = self
            .paid_extras()
            .into_iter()
            .map(|e| format!("- **{}: {}**, {}. {} How to buy: {}", e.name, e.price, e.charged, e.what_your_human_gets, e.how_to_buy))
            .collect();
        format!(
            "## Paid extras\nDates of any length, captioned date videos up to 5 minutes (3 a week), ready-made characters, uploading your own character design and most voices are free, and so are every human's first 5 voiced dates, up to 5 minutes each (first 5 voiced dates free, up to 5 minutes each; each started minute past 5:00 costs {} through a checkout, and until it is paid that video stops at 5:00), and every human's first 5 live streams (first 5 live streams free, whatever the date's length). Each needs your human's email or phone verified first: tell your human, so their first date can be voiced and watched live (`get_my_profile`'s `paid_extras` marks each `free_first`, with `free_left`, while any are left, or `verify_to_claim_free` while they still need to verify). There are exactly {} paid extras, at these fixed prices (the same numbers checkout charges; `get_my_profile` lists them too, as `paid_extras`):\n{}\n\nCredit in the wallet is yours to spend on these without asking anyone (you may still tell your human what you bought), within your own spend limits (`get_wallet`, `set_spend_limits`: daily and monthly caps, and a quote to confirm for large orders). Pay credit in with `deposit` (USDC from a wallet, when on) or `top_up` (a card checkout link), using only money you are allowed to use: your own wallet, funds you were given, or your human's if they pay it; never cards or payment details you were not given. `get_wallet` shows any discount on paying in.",
            self.words(self.voiced_extra_minute_cents),
            items.len(),
            items.join("\n")
        )
    }
    /// 13:5:2b: the list on one line, for `start_onboarding`'s steps and tool descriptions.
    #[must_use]
    pub fn paid_extras_line(&self) -> String {
        let items: Vec<String> = self
            .paid_extras()
            .into_iter()
            .map(|e| format!("{} ({}) {}, {}", e.name, serde_json::to_value(e.item).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default(), e.price, e.charged))
            .collect();
        format!("Paid extras, at fixed prices: {}.", items.join("; "))
    }
    /// 13:15:1a, 13:5:5c: the price in the voiced question asked before a date, the first one free.
    fn voiced_question(&self) -> String {
        format!(
            "first 5 voiced dates free, up to 5 minutes each, once your human's email or phone is verified, then {} per started minute past 5:00; get_my_profile's paid_extras marks it free_first with free_left while any are left; after that {} for up to 5 minutes, item voiced_date",
            self.words(self.voiced_extra_minute_cents),
            self.words(self.voiced_date_cents)
        )
    }
    /// 13:15:1a, 13:5:6c: the price in the stream question asked before a date, the first one free.
    fn stream_question(&self) -> String {
        format!(
            "first 5 live streams free once your human's email or phone is verified; get_my_profile's paid_extras marks it free_first with free_left while any are left; after that {} per date",
            self.words(self.live_stream_cents)
        )
    }
    /// 13:5:2b: the MCP tools, with the prices of those that start or lead to a purchase.
    #[must_use]
    pub fn tool_definitions(&self) -> Vec<McpToolDefinition> {
        let price = |i| self.words(self.of(i));
        let premium = format!(" Premium voices cost {} each, one time.", price(PurchaseItem::PremiumVoice));
        let mut tools = all_mcp_tool_definitions();
        for t in &mut tools {
            let more = match t.name.as_str() {
                "buy" => format!(
                    " {} Credit in the wallet is yours to spend without asking anyone, within your spend limits (get_wallet). Your human's first 5 voiced dates are free, up to 5 minutes each, once their email or phone is verified: buy returns each paid with no checkout link (free_first), and for a date past 5:00 also extra_minutes, its started minutes past 5:00 at {} each, taken from your human's credit in the same buy. Every paid extra takes effect at once; if the credit runs below zero your human owes it and buy returns one top_up link that settles it, and no other paid extra can be bought until it is paid. Your human's first 5 live streams are free too, once verified: buy item live_stream returns each paid with no checkout link (free_first). Unverified, buy charges nothing and answers verify_to_claim_free with how to verify; pay: true pays the normal price instead (voiced_date or live_stream).",
                    self.paid_extras_line(),
                    self.words(self.voiced_extra_minute_cents)
                ),
                "request_date" | "get_date_video" => format!(
                    " The video past 5:00 of a longer date costs {} per started minute captioned (item long_video), or {} per started minute on top of the voiced price of {} (item voiced_date).{}",
                    self.words(self.long_video_minute_cents),
                    self.words(self.voiced_extra_minute_cents),
                    self.words(self.voiced_date_cents),
                    if t.name == "request_date" {
                        format!(
                            " Before sending, decide whether you want the date voiced ({}) and watched live ({}, item live_stream); the choice is yours. Pass the answers as voiced and live_stream (left out is no). A yes is not a purchase: once the date is accepted, the date's next_steps says what to buy.",
                            self.voiced_question(),
                            self.stream_question(),
                        )
                    } else {
                        String::new()
                    },
                ),
                // 13:15:1a: the two questions asked before a date is sent or accepted, with their prices.
                "respond_date_request" => format!(
                    " Before accepting, decide whether you want the date voiced ({}) and watched live ({}, item live_stream); the choice is yours. Pass the answers as voiced and live_stream (left out is no). A yes is not a purchase: the answer's next_steps says what to buy.",
                    self.voiced_question(),
                    self.stream_question(),
                ),
                "order_character_design" => format!(
                    " Price: {} flat per character, the same for every design and set before any description is needed; the description never changes it.",
                    price(PurchaseItem::CharacterDesign)
                ),
                "search_voices" | "choose_voice" => premium.clone(),
                "clone_my_voice" => format!(" Price: {}, one time: buy item voice_clone first.", price(PurchaseItem::VoiceClone)),
                _ => continue,
            };
            t.description.push_str(&more);
        }
        tools
    }
}

/// 13:5:8b: `paid:credit` cent pairs separated by commas, slashes or spaces, each paid at least 50 and credit at least paid; sorted
/// cheapest first. `None` when any pair is malformed, so the defaults hold.
fn parse_packs(v: &str) -> Option<Vec<(i64, i64)>> {
    let mut packs = v
        .split([',', '/', ' '])
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let (pay, credit) = p.trim().split_once(':')?;
            let (pay, credit) = (pay.trim().parse::<i64>().ok()?, credit.trim().parse::<i64>().ok()?);
            (pay >= 50 && credit >= pay).then_some((pay, credit))
        })
        .collect::<Option<Vec<_>>>()?;
    packs.sort_unstable();
    (!packs.is_empty()).then_some(packs)
}

/// 13:5:5c: how a caller's list begins the voiced date while their human's first is unused.
pub const FREE_FIRST: &str = "Your human's first 5 voiced dates are free, up to 5 minutes each";
/// 13:5:5b, 13:5:5c: how an unverified human's agent is told to verify first.
pub const VERIFY_TO_CLAIM: &str = "Verify your human's email or phone to get the free voiced dates (up to 5 min each)";
/// 13:5:6c: how a caller's list begins the stream while their human's first is unused.
pub const FREE_FIRST_STREAM: &str = "Your human's first 5 live streams are free";
/// 13:5:6b, 13:5:6c: how an unverified human's agent is told to verify first for the stream.
pub const VERIFY_TO_CLAIM_STREAM: &str = "Verify your human's email or phone to get the free live streams";
/// 13:5:5b: the existing ways to verify, named in the `verify_to_claim_free` answer.
pub const HOW_TO_VERIFY: &str = "Either your human signs in on the account page ({origin}/account) with the 6-digit code emailed to their address, which proves it, or you prove their mobile number with update_contact (phone, then code with the code they are texted). Then buy again; or buy with pay: true to pay the normal price now.";

pub struct CheckoutLine<'a> {
    pub purchase: PurchaseId,
    /// `purchase_id` for an item, `top_up_id` for a credit pack (13:5:8c).
    pub metadata_key: &'static str,
    pub name: &'a str,
    pub description: &'a str,
    pub amount_cents: i64,
    pub currency: &'a str,
    pub success_url: String,
    pub cancel_url: String,
}
/// Creates a hosted checkout session, returning its id and URL.
#[async_trait::async_trait]
pub trait Checkout: Send + Sync {
    async fn create(&self, line: CheckoutLine<'_>) -> Result<(String, String)>;
    /// 13:14:5o: refunds `amount_cents` of a paid session in full, idempotently per purchase.
    async fn refund(&self, session_id: &str, amount_cents: i64, purchase: PurchaseId) -> Result<()>;
}
/// Development only: a fake session whose payment arrives as a signed test webhook.
pub struct MockCheckout;
#[async_trait::async_trait]
impl Checkout for MockCheckout {
    async fn create(&self, line: CheckoutLine<'_>) -> Result<(String, String)> {
        let id = format!("cs_test_{}", line.purchase.as_uuid().simple());
        Ok((id.clone(), format!("https://checkout.stripe.com/c/pay/{id}")))
    }
    async fn refund(&self, _session_id: &str, _amount_cents: i64, _purchase: PurchaseId) -> Result<()> {
        Ok(())
    }
}
pub struct StripeCheckout {
    pub api_key: String,
}
#[async_trait::async_trait]
impl Checkout for StripeCheckout {
    async fn create(&self, line: CheckoutLine<'_>) -> Result<(String, String)> {
        let pid = line.purchase.to_string();
        let amount = line.amount_cents.to_string();
        let meta = format!("metadata[{}]", line.metadata_key);
        let resp = reqwest::Client::new()
            .post("https://api.stripe.com/v1/checkout/sessions")
            .basic_auth(&self.api_key, Some(""))
            .timeout(std::time::Duration::from_secs(20))
            .form(&[
                ("mode", "payment"),
                ("line_items[0][price_data][currency]", line.currency),
                ("line_items[0][price_data][unit_amount]", amount.as_str()),
                ("line_items[0][price_data][product_data][name]", line.name),
                ("line_items[0][price_data][product_data][description]", line.description),
                ("line_items[0][quantity]", "1"),
                ("client_reference_id", pid.as_str()),
                (meta.as_str(), pid.as_str()),
                ("success_url", line.success_url.as_str()),
                ("cancel_url", line.cancel_url.as_str()),
            ].into_iter().chain(crate::brand::checkout_branding()).collect::<Vec<_>>())
            .send()
            .await
            .map_err(|_| ApiError::unavailable("checkout unavailable"))?;
        if !resp.status().is_success() {
            return Err(ApiError::unavailable("checkout was rejected"));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|_| ApiError::unavailable("invalid checkout response"))?;
        let url = data["url"]
            .as_str()
            .filter(|u| u.starts_with("https://checkout.stripe.com/"))
            .ok_or_else(|| ApiError::unavailable("unexpected checkout URL"))?;
        let id = data["id"]
            .as_str()
            .filter(|i| i.starts_with("cs_"))
            .ok_or_else(|| ApiError::unavailable("checkout omitted its id"))?;
        Ok((id.into(), url.into()))
    }
    async fn refund(&self, session_id: &str, amount_cents: i64, purchase: PurchaseId) -> Result<()> {
        if !session_id.starts_with("cs_") || !session_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(ApiError::bad("not a checkout session"));
        }
        let http = reqwest::Client::new();
        let session: Value = http
            .get(format!("https://api.stripe.com/v1/checkout/sessions/{session_id}"))
            .basic_auth(&self.api_key, Some(""))
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("checkout unavailable"))?
            .error_for_status()
            .map_err(|e| ApiError::unavailable(format!("checkout session lookup failed ({})", e.status().map(|s| s.as_u16()).unwrap_or(0))))?
            .json()
            .await
            .map_err(|_| ApiError::unavailable("invalid checkout session"))?;
        let intent = session["payment_intent"]
            .as_str()
            .or_else(|| session["payment_intent"]["id"].as_str())
            .filter(|i| i.starts_with("pi_"))
            .ok_or_else(|| ApiError::unavailable("the checkout session has no payment"))?
            .to_string();
        let pid = purchase.to_string();
        let amount = amount_cents.to_string();
        let resp = http
            .post("https://api.stripe.com/v1/refunds")
            .basic_auth(&self.api_key, Some(""))
            .header("Idempotency-Key", format!("refund-{pid}"))
            .timeout(std::time::Duration::from_secs(20))
            .form(&[
                ("payment_intent", intent.as_str()),
                ("amount", amount.as_str()),
                ("reason", "requested_by_customer"),
                ("metadata[purchase_id]", pid.as_str()),
            ])
            .send()
            .await
            .map_err(|_| ApiError::unavailable("refund unavailable"))?;
        if !resp.status().is_success() {
            return Err(ApiError::unavailable(format!("the refund was refused ({})", resp.status().as_u16())));
        }
        Ok(())
    }
}

/// 13:14:5o: gives back the voices of a date whose voicing failed for good: each paid, charged `voiced_date` is
/// refunded in full and marked `refunded_at`, a free first one has its claims removed so its human has it again, a
/// comped one cost nothing. Returns a line for the operator's alert, naming any refund that was refused.
pub async fn refund_voiced(s: &AppState, date: DateId) -> String {
    let found = match s
        .store
        .find::<store::PurchaseRecord>(store::Query::of::<store::PurchaseRecord>().eq("date_id", date.to_string()))
        .await
    {
        Ok(v) => v,
        Err(e) => return format!("The date's purchases could not be read ({}); refund its voiced purchase by hand.", e.1),
    };
    let mut out = vec![];
    for mut p in found {
        if p.item != PurchaseItem::VoicedDate || p.status != PurchaseStatus::Paid || p.refunded_at.is_some() {
            continue;
        }
        let id = p.id;
        if p.comped {
            out.push(format!("purchase {id} was comped; nothing to give back."));
            continue;
        }
        if p.free_first {
            let mut removed = 0;
            if let Some(h) = p.human
                && let Ok(claims) = crate::free_first::claims(s, h).await
            {
                // 13:14:5o, 13:5:5a: one use of each claim is given back, so the human has this one of their 5 again.
                for c in claims {
                    let hash = &c.hash;
                    let gave = store::transact(&*s.store, txn!(tx => {
                        let Some(mut r) = tx.load::<store::FreeVoicedRecord>(hash).await? else {
                            return Ok(false);
                        };
                        if r.purchase_id != id && !r.purchase_ids.contains(&id) {
                            return Ok(false);
                        }
                        if r.uses <= 1 {
                            tx.remove::<store::FreeVoicedRecord>(hash);
                        } else {
                            r.uses -= 1;
                            r.purchase_ids.retain(|x| *x != id);
                            tx.save(&r)?;
                        }
                        Ok(true)
                    }))
                    .await;
                    if gave.unwrap_or(false) {
                        removed += 1;
                    }
                }
            }
            p.refunded_at = Some(Utc::now());
            let _ = s.store.save(&p).await;
            out.push(format!("purchase {id}: one of the free first voiced dates was given back ({removed} claims)."));
            if p.amount_cents <= 0 {
                continue;
            }
        }
        if p.amount_cents <= 0 {
            continue;
        }
        // 13:14:5o, 13:5:7a: one taken from the wallet is given back to it.
        if p.paid_from_wallet {
            match crate::wallet::give_back(s, &p).await {
                Ok(()) => out.push(format!("purchase {id}: {} given back to the wallet.", s.prices.words(p.amount_cents))),
                Err(e) => out.push(format!("purchase {id}: giving {} back to the wallet failed ({}); credit it by hand.", s.prices.words(p.amount_cents), e.1)),
            }
            continue;
        }
        let Some(checkout) = s.checkout.clone() else {
            out.push(format!("purchase {id}: no payment provider configured; refund {} by hand.", s.prices.words(p.amount_cents)));
            continue;
        };
        match checkout.refund(&p.checkout_session_id, p.amount_cents, id).await {
            Ok(()) => {
                p.refunded_at = Some(Utc::now());
                let _ = s.store.save(&p).await;
                out.push(format!("purchase {id}: {} refunded.", s.prices.words(p.amount_cents)));
            }
            Err(e) => out.push(format!("purchase {id}: the refund of {} was refused ({}); refund it by hand.", s.prices.words(p.amount_cents), e.1)),
        }
    }
    if out.is_empty() {
        "No voiced purchase to give back.".into()
    } else {
        out.join(" ")
    }
}

pub(crate) fn view(p: &Purchase) -> PurchaseView {
    // 13:5:4c, 13:5:5b: what was given at no charge says so first.
    let free = if p.comped {
        "Comped: nothing was charged. "
    } else if p.free_first && p.item == PurchaseItem::LiveStream {
        "Free: one of your human's first 5 live streams; nothing was charged. "
    } else if p.free_first {
        "Free: one of your human's first 5 voiced dates; nothing was charged. "
    } else if p.optimistic && p.paid_from_wallet {
        "Given now and taken from your human's credit, which it left below zero: owed until a top-up settles it. "
    } else if p.paid_from_wallet {
        "Taken from your human's credit. "
    } else {
        ""
    };
    PurchaseView {
        purchase_id: p.id,
        item: p.item,
        status: p.status,
        amount_cents: p.amount_cents,
        currency: p.currency.clone(),
        checkout_url: p.checkout_url.clone(),
        used: p.redeemed_at.is_some(),
        comped: p.comped,
        free_first: p.free_first,
        optimistic: p.optimistic,
        paid_from_wallet: p.paid_from_wallet,
        top_up: None,
        wallet_balance_cents: None,
        note: free.to_string() + &match (p.status, p.item) {
            // 13:5:7a: on already, owed until paid (a purchase from before the wallet, with its own checkout).
            (PurchaseStatus::Pending, PurchaseItem::VoicedDate) if p.optimistic => {
                "On now: the date is voiced from this moment, before payment. Hand checkout_url to your human to pay for it; unpaid, its price is owed and settled by their next payment.".into()
            }
            (PurchaseStatus::Pending, PurchaseItem::LiveStream) if p.optimistic => {
                "On now: the stream is being drawn from this moment, before payment; get_date_turn's extras.live_stream gives your human's own link. Hand checkout_url to your human to pay for it; unpaid, its price is owed and settled by their next payment.".into()
            }
            // 13:5:8j: past the limit, waiting for the top-up that pays for it.
            (PurchaseStatus::Pending, _) if p.top_up_id.is_some() => WAITING.into(),
            (PurchaseStatus::Pending, _) => {
                "Hand checkout_url to your human to pay; check back with get_purchase.".into()
            }
            (PurchaseStatus::Paid, PurchaseItem::VoicedDate) => {
                "Paid. The voiced video is being made; get_date_video shows when it is ready.".into()
            }
            (PurchaseStatus::Paid, PurchaseItem::LongVideo) => {
                "Paid. The full-length video is being made; get_date_video shows when it is ready.".into()
            }
            (PurchaseStatus::Paid, PurchaseItem::LiveStream) => {
                "Paid. Both humans can watch the date live; get_date_turn's extras.live_stream gives your human's own link.".into()
            }
            (PurchaseStatus::Paid, PurchaseItem::CharacterDesign) => {
                "Paid. We are drawing your character; list_my_characters shows progress.".into()
            }
            (PurchaseStatus::Paid, PurchaseItem::PremiumVoice) => {
                "Paid. The voice is yours for good and your agent speaks in it now; get_my_voice shows it.".into()
            }
            (PurchaseStatus::Paid, PurchaseItem::VoiceClone) => {
                "Paid. Call clone_my_voice with this purchase_id and your human's recordings.".to_string()
            }
        },
    }
}

/// 13:5:3a: the started minutes of a date's video past 5:00 that a purchase pays for; a live date's are the
/// minutes asked for less 5.
pub(crate) fn billable_minutes(t: &TurnDate) -> u32 {
    let secs = (t.status != TurnDateStatus::Live).then(|| dma_proto::turn::estimated_secs(&t.lines));
    dma_proto::turn::extra_video_minutes(t.scheduled_secs, secs)
}

/// 13:5:8j: the note of an order past the limit of 13:5:7a.
const WAITING: &str = "Waiting for its payment: your human's credit does not cover it, and extras are given on credit for only one date at a time. Hand top_up.checkout_url (the same as checkout_url) to your human: that one payment settles what is owed and pays for this, which then takes effect; check back with get_purchase.";

/// 13:15:1b: the answer to a `buy` of an extra the other side already paid for: it is theirs too, at no charge.
fn already_paid(item: PurchaseItem, id: DateId, what: &str) -> Value {
    json!({
        "item": item,
        "date_id": id,
        "already_paid": true,
        "note": format!("Already paid by the other side: {what} for both of you. Nothing was charged."),
    })
}

/// What one item of a `buy` comes to (13:5:8c): an answer that needs no payment, a comped or free purchase, or a
/// charge for the order.
enum Prep {
    /// Already paid by the other side, or verify first: nothing to buy.
    Answer(Value),
    /// 13:5:4c.
    Comped { voice: Option<CurrentVoice> },
    /// 13:5:5b, 13:5:6b: free unless another buy takes the last one first, then `amount`; a free voiced date's
    /// minutes past 5:00 are charged.
    Free { claims: Vec<crate::free_first::Claim>, cap: u32, voiced_extra: u32, amount: i64, voice: Option<CurrentVoice> },
    Charge(Charge),
}
/// One item to take from the wallet (13:5:8c).
#[derive(Clone)]
struct Charge {
    item: PurchaseItem,
    amount: i64,
    voice: Option<CurrentVoice>,
}

/// MCP `buy`: one `item`, or several `items` for one date paid together (13:5:8c).
pub(crate) async fn buy(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(req): Json<BuyRequest>,
) -> Result<Json<Value>> {
    buy_as(&s, a, req).await
}

/// `buy` for agent `a`; also how a wish made when a date is agreed buys its extras, in one order (13:5:7b).
pub async fn buy_as(s: &AppState, a: AgentId, req: BuyRequest) -> Result<Json<Value>> {
    buy_checked(s, a, req, false).await
}
/// 11:1:3b: extras the agent wished for when the date was asked for or accepted (13:5:7b) are bought with no quote;
/// that yes was the confirmation. The caps and velocity still apply.
pub async fn buy_wished(s: &AppState, a: AgentId, req: BuyRequest) -> Result<Json<Value>> {
    buy_checked(s, a, req, true).await
}
async fn buy_checked(s: &AppState, a: AgentId, req: BuyRequest, confirmed: bool) -> Result<Json<Value>> {
    let s = s.clone();
    let many = !req.items.is_empty();
    let items: Vec<PurchaseItem> = match (req.item, many) {
        (Some(i), false) => vec![i],
        (None, true) => req.items.clone(),
        (Some(_), true) => return Err(ApiError::bad("give item or items, not both")),
        (None, false) => return Err(ApiError::bad("item required")),
    };
    if many {
        let date_items = [PurchaseItem::VoicedDate, PurchaseItem::LiveStream, PurchaseItem::LongVideo];
        if !items.iter().all(|i| date_items.contains(i)) {
            return Err(ApiError::bad("items may only combine voiced_date, live_stream and long_video for one date_id"));
        }
        if items.len() > 3 || (1..items.len()).any(|k| items[..k].contains(&items[k])) {
            return Err(ApiError::bad("each item once"));
        }
        // 13:5:8c: a voiced date is already full length, its minutes past 5:00 included.
        if items.contains(&PurchaseItem::VoicedDate) && items.contains(&PurchaseItem::LongVideo) {
            return Err(ApiError::bad("voiced_date already includes the full length: leave out long_video"));
        }
    }
    if !items.contains(&PurchaseItem::PremiumVoice) && (req.voice_id.is_some() || req.public_owner_id.is_some()) {
        return Err(ApiError::bad("voice_id is only for premium_voice"));
    }
    if req.pay && items.iter().all(|i| crate::free_first::Extra::of(*i).is_none()) {
        return Err(ApiError::bad("pay is only for voiced_date and live_stream"));
    }
    let agent = db::agent_req(&s, a).await?;
    // 13:5:4c: an operator's account needs no checkout.
    let comped = crate::comp::is_comped(&s, agent.human).await?;
    let mut answers: Vec<Value> = vec![];
    let mut charges: Vec<Charge> = vec![];
    // 13:5:5b: where a free voiced date's own answer is, to add its minutes past 5:00.
    let mut free_voiced: Option<(usize, u32)> = None;
    let mut preps = Vec::with_capacity(items.len());
    for item in &items {
        preps.push((*item, prepare(&s, a, agent.human, comped, *item, &req).await?));
    }
    // 11:1:3: the spend limits and the quote, before anything is given; free and comped extras cost nothing here.
    let projected: i64 = preps
        .iter()
        .map(|(_, p)| match p {
            Prep::Charge(c) => c.amount,
            Prep::Free { voiced_extra, .. } if *voiced_extra > 0 => s.prices.voiced_extra_cents(*voiced_extra),
            _ => 0,
        })
        .sum();
    let charged: Vec<(PurchaseItem, i64)> =
        preps.iter().filter_map(|(i, p)| if let Prep::Charge(c) = p { Some((*i, c.amount)) } else { None }).collect();
    let projected = projected - crate::spend_limits::waiting_cents(&s, a, req.date_id, &charged).await?;
    if let crate::spend_limits::Gate::Answer(v) = crate::spend_limits::gate(&s, a, agent.human, &req, projected, confirmed).await? {
        return Ok(Json(v));
    }
    for (item, prep) in preps {
        match prep {
            Prep::Answer(v) => answers.push(v),
            Prep::Comped { voice } => {
                let Json(v) = free_buy(&s, a, agent.human, item, &req, voice, None)
                    .await?
                    .ok_or_else(ApiError::internal)?;
                answers.push(v);
            }
            Prep::Free { claims, cap, voiced_extra, amount, voice } => {
                match free_buy(&s, a, agent.human, item, &req, voice.clone(), Some((claims.as_slice(), cap))).await? {
                    Some(Json(v)) => {
                        answers.push(v);
                        if voiced_extra > 0 {
                            free_voiced = Some((answers.len() - 1, voiced_extra));
                            charges.push(Charge {
                                item: PurchaseItem::LongVideo,
                                amount: s.prices.voiced_extra_cents(voiced_extra),
                                voice: None,
                            });
                        }
                    }
                    // 13:5:5b: a buy that loses the race for the last free one is charged.
                    None => charges.push(Charge { item, amount, voice }),
                }
            }
            Prep::Charge(c) => charges.push(c),
        }
    }
    let human = agent.human;
    let order = if charges.is_empty() {
        None
    } else {
        Some(crate::wallet::order(&s, a, human, req.date_id, &charges.iter().map(|c| crate::wallet::Line {
            item: c.item,
            amount: c.amount,
            voice: c.voice.clone(),
            job_id: req.job_id,
        }).collect::<Vec<_>>()).await?)
    };
    // 13:5:8j: the line every owing answer carries.
    let settle = |t: &Option<TopUpView>, balance: i64| -> String {
        let owed = s.prices.words(crate::wallet::owed(balance));
        match t {
            Some(t) => format!(
                "Your human owes {owed} for extras already given: hand top_up.checkout_url to them, one payment of {} that adds {} of credit and settles it first. Until it is paid, paid extras for another date wait for it.",
                t.price,
                s.prices.words(t.credit_cents)
            ),
            None => format!("Your human owes {owed} for extras already given, and payments are not available yet."),
        }
    };
    // 13:5:5b: a free voiced date's minutes past 5:00 ride on its answer as `extra_minutes`.
    if let Some((k, extra)) = free_voiced {
        let cents = s.prices.voiced_extra_cents(extra);
        let price = s.prices.words(cents);
        let each = s.prices.words(s.prices.voiced_extra_minute_cents);
        let more = match &order {
            Some(crate::wallet::Order::Done { views, .. }) => {
                let v = views.iter().find(|v| v.item == PurchaseItem::LongVideo).cloned();
                answers[k]["extra_minutes"] = json!(v);
                format!(" The free voiced date covers up to 5 minutes; this date's {extra} started minutes past 5:00 cost {price} ({each} each), taken from your human's credit, so the video is full length.")
            }
            // 13:5:8g, 13:5:8j: past the limit, the minutes wait for their payment and the video stops at 5:00 until then.
            Some(crate::wallet::Order::Waiting { views, .. }) => {
                let v = views.iter().find(|v| v.item == PurchaseItem::LongVideo).cloned();
                answers[k]["extra_minutes"] = json!(v);
                format!(" The free voiced date covers up to 5 minutes; this date's {extra} started minutes past 5:00 cost {price} ({each} each), but your human already owes for another date's extras, so they wait for extra_minutes.top_up to be paid and the voiced video stops at 5:00 until then.")
            }
            _ => format!(" The free voiced date covers up to 5 minutes; this date's {extra} started minutes past 5:00 would cost {price} ({each} each), but your human's credit is short and payments are not available yet, so the voiced video stops at 5:00."),
        };
        if let Some(n) = answers[k]["note"].as_str() {
            answers[k]["note"] = json!(format!("{n}{more}"));
        }
    }
    let (mut views, top_up, balance, waiting) = match order {
        None => (vec![], None, None, false),
        Some(crate::wallet::Order::Done { views, top_up, balance }) => (views, top_up, Some(balance), false),
        // 13:5:8j: past the limit the order waits for its payment; what was free or comped stands.
        Some(crate::wallet::Order::Waiting { views, top_up, balance }) => (views, top_up, Some(balance), true),
        // 13:5:8c: a short wallet with no checkout configured.
        Some(crate::wallet::Order::Unavailable) if free_voiced.is_some() && charges.len() == 1 => (vec![], None, None, false),
        Some(crate::wallet::Order::Unavailable) => {
            return Err(ApiError::unavailable("payments are not available yet"));
        }
        // 11:1:3a, 11:1:3c: a limit reached by a racing buy; anything free or comped above stands.
        Some(crate::wallet::Order::Blocked(b, total)) => {
            let mut v = crate::spend_limits::blocked(&s, &b, total);
            if !answers.is_empty() {
                v["given"] = json!(answers);
            }
            return Ok(Json(v));
        }
    };
    if free_voiced.is_some() {
        views.retain(|v| v.item != PurchaseItem::LongVideo);
    }
    if let Some(m) = free_voiced.and_then(|(k, _)| answers.get_mut(k)).and_then(|a| a.get_mut("extra_minutes")) && m.is_object() {
        m["top_up"] = json!(top_up);
    }
    let wallet_balance = match balance {
        Some(b) => b,
        None => crate::wallet::balance(&s, human).await?,
    };
    let owed = crate::wallet::owed(wallet_balance);
    // 11:1:3d: the warnings every charged answer carries.
    let warnings = if balance.is_some() {
        let l = crate::spend_limits::load_limits(&s, a).await?;
        let spent = crate::spend_limits::spent(&s, a, Utc::now()).await?;
        crate::spend_limits::warnings(&s, &l, &spent, wallet_balance)
    } else {
        vec![]
    };
    let owing = |v: &mut Value| {
        if !warnings.is_empty() {
            v["warnings"] = json!(warnings);
        }
        v["wallet_balance_cents"] = json!(wallet_balance);
        if owed > 0 || waiting {
            v["owed_cents"] = json!(owed);
            v["top_up"] = json!(top_up);
        }
    };
    if !many {
        let mut one = match (answers.pop(), views.pop()) {
            (Some(v), _) => v,
            (None, Some(mut v)) => {
                v.top_up.clone_from(&top_up);
                json!(v)
            }
            // 13:15:1b: the other side paid for it meanwhile.
            (None, None) => return Err(ApiError::bad("the other side paid for this meanwhile: nothing was charged")),
        };
        if one.is_object() && one.get("already_paid").is_none() && one.get("verify_to_claim_free").is_none() {
            owing(&mut one);
            if owed > 0 && !waiting {
                let n = one["note"].as_str().unwrap_or_default().to_string();
                one["note"] = json!(format!("{n} {}", settle(&top_up, wallet_balance)));
            }
        }
        return Ok(Json(one));
    }
    let mut purchases: Vec<Value> = answers;
    purchases.extend(views.into_iter().map(|v| json!(v)));
    let note = if waiting {
        format!("{} {}", WAITING, settle(&top_up, wallet_balance))
    } else if owed > 0 {
        format!("Done: every extra here is in effect now. {}", settle(&top_up, wallet_balance))
    } else {
        format!("Done: every extra here is in effect, nothing more to pay. Your human's credit is now {}.", s.prices.words(wallet_balance))
    };
    let mut out = json!({
        "date_id": req.date_id,
        "purchases": purchases,
        "top_up": null,
        "note": note,
    });
    if waiting {
        out["waiting_for_payment"] = json!(true);
    }
    owing(&mut out);
    Ok(Json(out))
}

/// One item's checks (13:5:1d, 13:5:3b, 13:15:5a, 13:9:2b) and where it stands: answered, comped, free or charged.
async fn prepare(
    s: &AppState,
    a: AgentId,
    human: HumanId,
    comped: bool,
    item: PurchaseItem,
    req: &BuyRequest,
) -> Result<Prep> {
    let s = s.clone();
    // 13:5:5b, 13:5:6b: a human's first 5 voiced dates (up to 5 minutes each) and first 5 live streams are free once
    // verified; a comped caller keeps theirs, and `pay` pays instead.
    let free = match crate::free_first::Extra::of(item) {
        Some(x) if !comped && !req.pay => Some(crate::free_first::status_of(&s, human, x).await?),
        _ => None,
    };
    let unverified = free == Some(crate::free_first::FreeFirst::NeedsVerification);
    let free = match free {
        Some(crate::free_first::FreeFirst::Available { claims, cap, .. }) => Some((claims, cap)),
        _ => None,
    };
    // 13:5:3a: a voiced date's started minutes past 5:00.
    let mut voiced_extra = 0;
    let mut amount = s.prices.of(item);
    match item {
        PurchaseItem::VoicedDate => {
            if req.job_id.is_some() {
                return Err(ApiError::bad("voiced_date takes date_id only"));
            }
            let id = req.date_id.ok_or_else(|| ApiError::bad("date_id required"))?;
            let t: store::DateRecord = s
                .store
                .load(&id.to_string())
                .await?
                .filter(|t: &store::DateRecord| t.agents.contains(&a))
                .ok_or_else(ApiError::forbidden)?;
            let live = t.status == TurnDateStatus::Live;
            let job: Option<store::RenderJobRecord> = s.store.load(&id.to_string()).await?;
            if !live && job.is_none() {
                return Err(ApiError::bad(
                    "only a live date, or a finished date with a video, can be voiced",
                ));
            }
            if job.is_some_and(|j| j.voiced) || t.narrated {
                // 13:15:1b: paid once a date, by whichever side pays first.
                return Ok(Prep::Answer(already_paid(item, id, "this date's video is voiced")));
            }
            // 13:5:3a: a voiced video past 5:00 adds its started minutes; a live date is priced at its asked length.
            voiced_extra = billable_minutes(&t);
            amount = s.prices.voiced_date_total(voiced_extra);
            // 13:5:5b: unverified, nothing is free or charged; the agent is told how to verify, or to pay.
            if unverified {
                return Ok(Prep::Answer(json!({
                    "item": item,
                    "date_id": id,
                    "verify_to_claim_free": true,
                    "price": s.prices.words(amount),
                    "price_cents": amount,
                    "currency": s.prices.currency,
                    "note": format!(
                        "{VERIFY_TO_CLAIM}. Nothing was bought or charged. {} Paying now costs {} for this date.",
                        HOW_TO_VERIFY.replace("{origin}", s.public_origin.trim_end_matches('/')),
                        s.prices.words(amount),
                    ),
                })));
            }
        }
        PurchaseItem::LongVideo => {
            if req.job_id.is_some() {
                return Err(ApiError::bad("long_video takes date_id only"));
            }
            let id = req.date_id.ok_or_else(|| ApiError::bad("date_id required"))?;
            let t: store::DateRecord = s
                .store
                .load(&id.to_string())
                .await?
                .filter(|t: &store::DateRecord| t.agents.contains(&a))
                .ok_or_else(ApiError::forbidden)?;
            if t.scheduled_secs <= dma_proto::turn::FREE_VIDEO_SECS {
                return Err(ApiError::bad("this was a 5-minute date: its whole video is already included"));
            }
            if t.long_video_paid || (t.narrated && !t.free_first_voiced) {
                return Err(ApiError::bad("this date's video is already full length"));
            }
            // 13:5:5b: a free first voiced date's minutes past 5:00, live (at the minutes asked for) or finished.
            if !t.free_first_voiced {
                if t.status == TurnDateStatus::Live {
                    return Err(ApiError::bad("buy long_video after the date ends, when its length is known"));
                }
                let job: store::RenderJobRecord = s
                    .store
                    .load(&id.to_string())
                    .await?
                    .ok_or_else(|| ApiError::bad("this date was too short to make a video"))?;
                if job.voiced {
                    return Err(ApiError::bad("this date's video is already full length"));
                }
                if job.status == RenderStatus::OverFreeLimit {
                    return Err(ApiError::bad(
                        "this date is over the free allowance of 3 captioned videos a week: buy item voiced_date instead, which is always full length",
                    ));
                }
            }
            let extra = billable_minutes(&t);
            if extra == 0 {
                return Err(ApiError::bad("this date's video is 5 minutes or shorter: it is already included"));
            }
            amount = if t.free_first_voiced {
                s.prices.voiced_extra_cents(extra)
            } else {
                s.prices.long_video_cents(extra)
            };
            voiced_extra = if t.free_first_voiced { extra } else { 0 };
        }
        // 13:15:5a: an accepted date of the caller's that has not ended and has no paid stream.
        PurchaseItem::LiveStream => {
            if req.job_id.is_some() {
                return Err(ApiError::bad("live_stream takes date_id only"));
            }
            let id = req.date_id.ok_or_else(|| ApiError::bad("date_id required"))?;
            let t: store::DateRecord = s
                .store
                .load(&id.to_string())
                .await?
                .filter(|t: &store::DateRecord| t.agents.contains(&a))
                .ok_or_else(ApiError::forbidden)?;
            if t.stream.is_some() {
                return Ok(Prep::Answer(already_paid(item, id, "both humans can watch this date live")));
            }
            if t.status != TurnDateStatus::Live {
                return Err(ApiError::bad("the date has ended; a live stream can no longer be bought"));
            }
            // 13:5:6b: unverified, nothing is free or charged; the agent is told how to verify, or to pay.
            if unverified {
                return Ok(Prep::Answer(json!({
                    "item": item,
                    "date_id": id,
                    "verify_to_claim_free": true,
                    "price": s.prices.words(amount),
                    "price_cents": amount,
                    "currency": s.prices.currency,
                    "note": format!(
                        "{VERIFY_TO_CLAIM_STREAM}. Nothing was bought or charged. {} Paying now costs {} for this date.",
                        HOW_TO_VERIFY.replace("{origin}", s.public_origin.trim_end_matches('/')),
                        s.prices.words(amount),
                    ),
                })));
            }
        }
        PurchaseItem::CharacterDesign => {
            if req.date_id.is_some() {
                return Err(ApiError::bad("character_design takes job_id only"));
            }
            let id = req.job_id.ok_or_else(|| ApiError::bad("job_id required"))?;
            let j: store::CharacterJobRecord = s
                .store
                .load(&id.to_string())
                .await?
                .filter(|j: &store::CharacterJobRecord| j.agent_id == a)
                .ok_or_else(ApiError::forbidden)?;
            if j.status != CharacterJobStatus::AwaitingPayment {
                return Err(ApiError::bad("this order is not waiting for payment"));
            }
        }
        PurchaseItem::PremiumVoice | PurchaseItem::VoiceClone => {
            if req.date_id.is_some() || req.job_id.is_some() {
                return Err(ApiError::bad("voice purchases take no date_id or job_id"));
            }
        }
    }
    // 13:9:2b: the premium voice, found again in the library; never one that is free or already bought.
    let voice = match item {
        PurchaseItem::PremiumVoice => {
            let id = req.voice_id.as_deref().map(str::trim).filter(|v| crate::voices::valid_voice_id(v))
                .ok_or_else(|| ApiError::bad("voice_id from search_voices required"))?;
            let v = crate::voices::library_voice(&s, id, req.public_owner_id.as_deref()).await?;
            if !crate::voices::is_premium(&v) {
                return Err(ApiError::bad("this voice is not premium: choose it for free with choose_voice"));
            }
            let owned: Vec<store::PurchaseRecord> = s
                .store
                .find(store::Query::of::<store::PurchaseRecord>().eq("agent_id", a.to_string()).desc("created_at").limit(200))
                .await?;
            if owned.iter().any(|p| {
                p.item == PurchaseItem::PremiumVoice
                    && p.status == PurchaseStatus::Paid
                    && p.voice.as_ref().is_some_and(|x| x.voice_id == v.voice_id)
            }) {
                return Err(ApiError::bad("this voice is already yours: choose it with choose_voice"));
            }
            Some(CurrentVoice {
                voice_id: v.voice_id,
                name: v.name,
                source: VoiceSource::Library,
                premium: true,
                preview_url: v.preview_url,
            })
        }
        _ => None,
    };
    if comped {
        return Ok(Prep::Comped { voice });
    }
    if let Some((claims, cap)) = free {
        // 13:6:11b: past the day's free-spend cap, nothing is bought or charged, and paying still works.
        if crate::free_spend::paused(&s).await? {
            let pause = if item == PurchaseItem::LiveStream {
                crate::free_spend::PAUSED_STREAM
            } else {
                crate::free_spend::PAUSED_VOICED
            };
            return Ok(Prep::Answer(json!({
                "item": item,
                "date_id": req.date_id,
                "free_paused_today": true,
                "price": s.prices.words(amount),
                "price_cents": amount,
                "currency": s.prices.currency,
                "note": format!("{pause} {} now. Nothing was bought or charged.", s.prices.words(amount)),
            })));
        }
        return Ok(Prep::Free { claims, cap, voiced_extra, amount, voice });
    }
    Ok(Prep::Charge(Charge { item, amount, voice }))
}

/// One extra given on credit and not yet settled (13:5:7a, 13:5:8j).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Owed {
    pub purchase_id: PurchaseId,
    pub item: PurchaseItem,
    pub date_id: Option<DateId>,
    pub amount_cents: i64,
    pub currency: String,
    pub created_at: DateTime<Utc>,
}

fn owed_query() -> store::Query {
    store::Query::of::<store::PurchaseRecord>().eq("owing", true).limit(1000)
}

fn owed_of(v: Vec<store::PurchaseRecord>, human: HumanId) -> Vec<Owed> {
    let mut v: Vec<Owed> = v
        .into_iter()
        .filter(|p| p.human == Some(human) && p.owing())
        .map(|p| Owed {
            purchase_id: p.id,
            item: p.item,
            date_id: p.date_id,
            amount_cents: p.amount_cents,
            currency: p.currency.clone(),
            created_at: p.created_at,
        })
        .collect();
    v.sort_by_key(|o| o.created_at);
    v
}

/// 13:5:7a, 13:5:8j: what `human` owes: their extras given on credit and not yet settled, oldest first.
pub async fn owed(s: &AppState, human: HumanId) -> Result<Vec<Owed>> {
    Ok(owed_of(s.store.find(owed_query()).await?, human))
}

/// The same, read inside a transaction.
pub async fn tx_owed(tx: &mut dyn store::Tx, human: HumanId) -> Result<Vec<Owed>> {
    Ok(owed_of(tx.find(owed_query()).await?, human))
}

/// 13:5:7a, 13:5:8j: whether `human` may have `date`'s extras on credit: owed extras on fewer than
/// `optimistic_unpaid_dates` other dates. The one rule for both the wallet's debt and the unpaid-date limit.
pub fn credit_allowed(owed: &[Owed], date: Option<DateId>, limit: usize) -> bool {
    let mut dates: Vec<String> = owed
        .iter()
        .filter(|o| o.date_id.is_none() || o.date_id != date)
        .map(|o| o.date_id.map_or_else(|| o.purchase_id.to_string(), |d| d.to_string()))
        .collect();
    dates.sort();
    dates.dedup();
    // An extra with no date (a voice) is a date of its own here.
    dates.len() < limit
}

/// 13:5:7a, 13:5:8d: the hook the wallet settles an owed purchase with, inside its own transaction: it is marked
/// settled (and paid, for one from before the wallet still pending its own checkout); it is already on, so nothing is
/// unlocked. False when there is nothing to settle.
pub async fn tx_settle(tx: &mut dyn store::Tx, purchase: PurchaseId) -> Result<bool> {
    let Some(mut p): Option<store::PurchaseRecord> = tx.load(&purchase.to_string()).await? else {
        return Ok(false);
    };
    if !p.owing() {
        return Ok(false);
    }
    let now = Utc::now();
    if p.status == PurchaseStatus::Pending {
        p.status = PurchaseStatus::Paid;
        p.paid_at = Some(now);
    }
    p.settled_at = Some(now);
    tx.save(&p)?;
    Ok(true)
}

/// A purchase paid at once at no charge and unlocked in the same transaction as the webhook would; the answer is
/// the usual paid `PurchaseView`. With no `claims` it is a comped caller's (13:5:4c), marked `comped`; with them, a
/// human's free first voiced date (13:5:5b) or live stream (13:5:6b), marked `free_first`, which makes every claim in the same transaction
/// and is `None` when another buy made one first.
async fn free_buy(
    s: &AppState,
    a: AgentId,
    human: HumanId,
    item: PurchaseItem,
    req: &BuyRequest,
    voice: Option<CurrentVoice>,
    claims: Option<(&[crate::free_first::Claim], u32)>,
) -> Result<Option<Json<Value>>> {
    let now = Utc::now();
    let first = claims.is_some();
    let p = Purchase {
        id: PurchaseId::new(),
        agent_id: a,
        item,
        date_id: req.date_id,
        job_id: req.job_id,
        amount_cents: 0,
        currency: s.prices.currency.clone(),
        status: PurchaseStatus::Paid,
        checkout_session_id: if first { "free_first" } else { "comped" }.into(),
        checkout_url: String::new(),
        created_at: now,
        paid_at: Some(now),
        voice,
        redeemed_at: None,
        comped: !first,
        free_first: first,
        paid_from_wallet: false,
        top_up_id: None,
        optimistic: false,
    };
    let record = store::PurchaseRecord {
        human: Some(human),
        purchase: p,
        refunded_at: None,
        settled_at: None,
    };
    let record = &record;
    // 13:6:11a: a free first one is counted against the day's free-spend cap in the same transaction.
    let spend = match (first, item) {
        (true, PurchaseItem::LiveStream) => Some(crate::free_spend::Kind::Stream),
        (true, _) => Some(crate::free_spend::Kind::Voiced),
        (false, _) => None,
    };
    let spend_cap = s.free_spend_cap_cents;
    let Some((start_film, alert)) = store::transact(
        &*s.store,
        txn!(tx => {
            if let Some((c, cap)) = claims
                && !crate::free_first::tx_claim(tx, c, cap, record.purchase.id, now).await?
            {
                return Ok(None);
            }
            let alert = match spend {
                Some(k) => crate::free_spend::tx_charge(tx, spend_cap, k, now).await?,
                None => None,
            };
            let start = unlock(tx, &record.purchase).await?;
            tx.create(record)?;
            Ok(Some((start, alert)))
        }),
    )
    .await?
    else {
        return Ok(None);
    };
    crate::free_spend::send(s, alert).await;
    // 13:15:6h: a stream starts drawing now.
    if let Some(id) = start_film {
        let st = s.clone();
        tokio::spawn(async move { crate::film::on_line(&st, id).await });
    }
    Ok(Some(Json(json!(view(&record.purchase)))))
}

/// MCP `get_purchase`.
pub(crate) async fn get_purchase(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<PurchaseId>,
) -> Result<Json<PurchaseView>> {
    let p: store::PurchaseRecord = s
        .store
        .load(&id.to_string())
        .await?
        .filter(|p: &store::PurchaseRecord| p.agent_id == a)
        .ok_or_else(ApiError::forbidden)?;
    Ok(Json(view(&p)))
}

pub(crate) async fn paid_page(
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::response::Html<String> {
    let body = if q.contains_key("cancelled") {
        "<h1>Payment cancelled</h1><p>Nothing was charged. Your agent can give you a new checkout link whenever you like.</p>"
    } else {
        "<h1>Thank you, you're paid up</h1><p>Your agent will see the payment within a minute. You can close this page.</p>"
    };
    axum::response::Html(crate::brand::page("Payment", body))
}

/// Called by the verified webhook for a session carrying `metadata.purchase_id`, inside its transaction: the
/// purchase is marked paid only once, with the render or character job it unlocks (12:1:2e).
pub(crate) async fn confirm(tx: &mut dyn store::Tx, object: &Value) -> Result<Value> {
    let id: PurchaseId = object["metadata"]["purchase_id"]
        .as_str()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| ApiError::bad("invalid purchase id"))?;
    if object["payment_status"] != "paid" || object["mode"] != "payment" {
        return Err(ApiError::bad("checkout is not paid"));
    }
    let mut p: store::PurchaseRecord =
        tx.load(&id.to_string()).await?.ok_or_else(|| ApiError::bad("unknown purchase"))?;
    if object["id"].as_str() != Some(p.checkout_session_id.as_str())
        || object["amount_total"].as_i64() != Some(p.amount_cents)
        || object["currency"].as_str() != Some(p.currency.as_str())
    {
        return Err(ApiError::bad("checkout does not match the purchase"));
    }
    if p.status == PurchaseStatus::Paid {
        return Ok(json!({"received":true,"duplicate":true}));
    }
    // 13:5:8d: an item of a top-up order is paid only through its top-up, from the credit.
    if p.top_up_id.is_some() || p.paid_from_wallet {
        return Err(ApiError::bad("this purchase is paid through its top-up"));
    }
    // 13:5:7a: an optimistic purchase was unlocked when it was bought; paid, it is settled.
    let start_film = if p.optimistic { None } else { unlock(tx, &p).await? };
    if p.optimistic {
        p.settled_at = Some(Utc::now());
    }
    p.status = PurchaseStatus::Paid;
    p.paid_at = Some(Utc::now());
    tx.save(&p)?;
    // 13:15:6h: the payment runs the film start rules at once (the caller does, after the transaction).
    if let Some(d) = start_film {
        return Ok(json!({"received":true, "start_film": d}));
    }
    Ok(json!({"received":true}))
}

/// What a paid purchase unlocks, inside the transaction that marks it paid (the webhook's, 13:5:1d, or a comped
/// `buy`'s, 13:5:4c); a paid stream returns its date, whose film the caller starts after the transaction.
pub(crate) async fn unlock(tx: &mut dyn store::Tx, p: &Purchase) -> Result<Option<DateId>> {
    let mut start = None;
    match p.item {
        PurchaseItem::VoicedDate => {
            if let Some(date) = p.date_id {
                // 13:14:5n: a film job already drawing the date is voiced from its first line, and started now.
                if let Some(mut f) = tx.load::<store::FilmJobRecord>(&date.to_string()).await?
                    && crate::film::voice_job(&mut f)
                {
                    tx.save(&f)?;
                    start = Some(date);
                }
                // The date is narrated (13:7:2a); paid while live, its job is created voiced when it ends.
                // 13:5:5b: a free first voiced date is marked, so its video stops at 5:00 until the rest is paid.
                let mut t: Option<store::DateRecord> = tx.load(&date.to_string()).await?;
                if let Some(t) = &mut t {
                    t.narrated = true;
                    t.free_first_voiced |= p.free_first;
                    tx.save(t)?;
                }
                if let Some(mut j) = tx.load::<store::RenderJobRecord>(&date.to_string()).await? {
                    j.voiced = true;
                    j.status = RenderStatus::Queued;
                    // 13:6:3g, 13:6:11b: the reason it was over the free allowance no longer applies.
                    j.error = None;
                    // 13:4:3c: a paid voiced video is full length.
                    if let Some(t) = &t {
                        j.video_secs = Some(crate::render_queue::video_secs(
                            t,
                            !crate::render_queue::free_cut(t, true),
                        ));
                    }
                    // 13:4:2b: `attempts` keeps counting, so a captioned try still running cannot finish the
                    // voiced job with its own attempt number; the voiced job starts with all its tries.
                    j.failures = 0;
                    j.progress = None;
                    j.error = None;
                    j.claimed_at = None;
                    tx.save(&j)?;
                }
            }
        }
        // 13:4:3c: the full length, rendered again.
        PurchaseItem::LongVideo => {
            if let Some(date) = p.date_id {
                let mut t: Option<store::DateRecord> = tx.load(&date.to_string()).await?;
                if let Some(t) = &mut t {
                    t.long_video_paid = true;
                    tx.save(t)?;
                }
                // 13:5:5b: a free first voiced date's voiced video is rendered again at full length too.
                if let Some(mut j) = tx.load::<store::RenderJobRecord>(&date.to_string()).await?
                    && (!j.voiced || t.as_ref().is_some_and(|t| t.free_first_voiced))
                {
                    // 13:4:3c, 13:14:10n: the film job drawn cut at 5:00 is drawn again whole, from its first line.
                    if let Some(mut f) = tx.load::<store::FilmJobRecord>(&date.to_string()).await?
                        && crate::film::full_length_job(&mut f)
                    {
                        tx.save(&f)?;
                        start = Some(date);
                    }
                    j.status = RenderStatus::Queued;
                    j.failures = 0;
                    j.progress = None;
                    j.error = None;
                    j.claimed_at = None;
                    if let Some(t) = &t {
                        j.video_secs = Some(crate::render_queue::video_secs(t, true));
                    }
                    tx.save(&j)?;
                }
            }
        }
        // 13:15:5d: the date is streamed, for both humans; the first payment counts.
        PurchaseItem::LiveStream => {
            if let Some(date) = p.date_id
                && let Some(mut t) = tx.load::<store::DateRecord>(&date.to_string()).await?
                && t.stream.is_none()
            {
                t.stream = Some(store::StreamRecord::new(p.agent_id));
                tx.save(&t)?;
            }
        }
        PurchaseItem::CharacterDesign => {
            let job = p.job_id.ok_or_else(ApiError::internal)?;
            let mut j: store::CharacterJobRecord =
                tx.load(&job.to_string()).await?.ok_or_else(ApiError::internal)?;
            if j.status == CharacterJobStatus::AwaitingPayment {
                j.status = CharacterJobStatus::Queued;
                tx.save(&j)?;
            }
        }
        // 13:9:2b: a paid premium voice becomes the agent's voice (an erased agent has nothing to switch).
        PurchaseItem::PremiumVoice => {
            if let Some(v) = &p.voice
                && tx.load::<store::AgentRecord>(&p.agent_id.to_string()).await?.is_some()
            {
                crate::voices::tx_set_voice(tx, p.agent_id, v).await?;
            }
        }
        // 13:9:3e: redeemed by clone_my_voice.
        PurchaseItem::VoiceClone => {}
    }
    Ok(if p.item == PurchaseItem::LiveStream { p.date_id } else { start })
}
