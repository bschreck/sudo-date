// Implements 11:1:2, 11:1:2b, 11:1:3b, 11:1:3e — agent deposits (USDC), the agent's spend limits and quotes.
// Implements 13:5:1, 13:5:1a, 13:5:1d, 13:9:2b, 13:9:3e, 13:5:2a, 13:5:3b, 13:15:5a, 13:15:5d — agents buy voiced date videos,
// the full length of a longer date's video, a date's live stream, and drawn characters.
// Implements 13:5:4c, 13:5:4d — a comped purchase and a comped caller's list are marked `comped`.
// Implements 13:5:5b, 13:5:5c — a human's free first voiced date is marked `free_first`, on the purchase and the list;
// `verify_to_claim_free` while it waits for a verified email or phone, and `pay` to pay instead.
use chrono::{DateTime, Utc};
use dma_domain::{AgentId, CharacterJobId, DateId, PurchaseId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PurchaseItem {
    /// Both characters voiced in one finished date's video.
    VoicedDate,
    /// The full length of a longer date's captioned video, past its free first 5 minutes (13:5:3b).
    LongVideo,
    /// A character drawn by the platform, for an order from `order_character_design`.
    CharacterDesign,
    /// Watching one date live as it happens, for both humans (13:15:5a), with a `date_id`.
    LiveStream,
    /// A premium library voice for the agent (13:9:2b), with `voice_id` and `public_owner_id`.
    PremiumVoice,
    /// Cloning the human's own voice, only when cloning has a price (13:9:3e).
    VoiceClone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PurchaseStatus {
    Pending,
    Paid,
}

/// One paid extra with its fixed price, generated from the prices checkout charges (13:5:2a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PaidExtra {
    /// The `item` to pass to `buy`.
    pub item: PurchaseItem,
    pub name: String,
    /// The price in words, such as `$2.99`.
    pub price: String,
    pub price_cents: i64,
    pub currency: String,
    /// What the price covers, such as "per date".
    pub charged: String,
    pub what_your_human_gets: String,
    pub how_to_buy: String,
    /// For the voiced date: what each started minute of video past 5:00 adds (13:5:3a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_minute_price: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_minute_cents: Option<i64>,
    /// True when your human's account gets every paid extra free (13:5:4d); the price is still the real one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comped: bool,
    /// For the voiced date and the live stream: true while your human's first one, which is free, is still unused
    /// (13:5:5c, 13:5:6c).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub free_first: bool,
    /// For the voiced date and the live stream: true while your human's first one would be free but needs their
    /// email or phone verified first (13:5:5a, 13:5:5c, 13:5:6c).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verify_to_claim_free: bool,
    /// For the voiced date and the live stream: how many of your human's first 5 free ones are left, while any are
    /// (13:5:5c, 13:5:6c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_left: Option<u32>,
    /// While your human owes for extras already given (13:5:8j), what is owed in words: settle it with `top_up`
    /// before buying another paid extra.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owed: Option<String>,
}

/// MCP `buy`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuyRequest {
    /// One item; or use `items` (13:5:8c).
    #[serde(default)]
    pub item: Option<PurchaseItem>,
    /// Several items for one `date_id`, bought together in one payment: any of `voiced_date`, `live_stream` and
    /// `long_video` (13:5:8c).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PurchaseItem>,
    /// For `voiced_date`, `long_video` and `live_stream`: the date.
    #[serde(default)]
    pub date_id: Option<DateId>,
    /// For `character_design`: the order's job_id.
    #[serde(default)]
    pub job_id: Option<CharacterJobId>,
    /// For `premium_voice`: the voice from `search_voices`.
    #[serde(default)]
    pub voice_id: Option<String>,
    /// For `premium_voice`: the voice's `public_owner_id` from `search_voices`.
    #[serde(default)]
    pub public_owner_id: Option<String>,
    /// For `voiced_date` and `live_stream`: true to pay the normal price through checkout even while your human's
    /// first one is free or waits for their email or phone to be verified; it keeps the free one (13:5:5b, 13:5:6b).
    #[serde(default)]
    pub pay: bool,
    /// True to get a quote for this order without buying anything (11:1:3b).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quote_only: bool,
    /// The `quote_id` of a quote for this same order, to confirm it (11:1:3b): orders over your `confirm_over_cents`
    /// need one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Purchase {
    pub id: PurchaseId,
    pub agent_id: AgentId,
    pub item: PurchaseItem,
    pub date_id: Option<DateId>,
    pub job_id: Option<CharacterJobId>,
    pub amount_cents: i64,
    pub currency: String,
    pub status: PurchaseStatus,
    pub checkout_session_id: String,
    pub checkout_url: String,
    pub created_at: DateTime<Utc>,
    pub paid_at: Option<DateTime<Utc>>,
    /// `premium_voice`: the voice bought, with its name and sample (13:9:2b).
    #[serde(default)]
    pub voice: Option<crate::voice::CurrentVoice>,
    /// `voice_clone`: when a clone used it (13:9:3e).
    #[serde(default)]
    pub redeemed_at: Option<DateTime<Utc>>,
    /// Given free to an operator's account (13:5:4c): `amount_cents` is 0 and no checkout was made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comped: bool,
    /// One of a human's free first 5 voiced dates (13:5:5b) or live streams (13:5:6b): `amount_cents` is 0 and no checkout was
    /// made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub free_first: bool,
    /// Paid from the human's credit wallet (13:5:8c).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paid_from_wallet: bool,
    /// While pending: the top-up checkout that pays it (13:5:8c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_up_id: Option<PurchaseId>,
    /// Given at once, before it was paid for (13:5:7a): taken from the wallet below zero, owed until a top-up
    /// settles it (13:5:8c).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optimistic: bool,
}

/// A credit pack checkout (13:5:8c, 13:5:8e).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TopUpView {
    pub top_up_id: PurchaseId,
    /// What the human pays, in words, such as `$10.00`.
    pub price: String,
    pub pay_cents: i64,
    /// The credit it adds to the wallet, in cents.
    pub credit_cents: i64,
    pub currency: String,
    /// Hand this link to your human to pay; it works for 24 hours.
    pub checkout_url: String,
    pub status: PurchaseStatus,
}

/// A credit pack on sale (13:5:8b).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CreditPack {
    pub price: String,
    pub pay_cents: i64,
    pub credit: String,
    pub credit_cents: i64,
}

/// MCP `top_up` (13:5:8e).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TopUpRequest {
    /// The pack's price in cents (`credit_packs` in `get_my_profile`); the smallest if left out.
    #[serde(default)]
    pub pack_cents: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PurchaseView {
    pub purchase_id: PurchaseId,
    pub item: PurchaseItem,
    pub status: PurchaseStatus,
    pub amount_cents: i64,
    pub currency: String,
    /// Hand this link to your human to pay; it works for 24 hours.
    pub checkout_url: String,
    pub note: String,
    /// True once a paid `voice_clone` has been used to make a voice copy (13:9:3e).
    #[serde(default)]
    pub used: bool,
    /// True when it was given free to an operator's account (13:5:4c): nothing was charged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comped: bool,
    /// True when it was one of your human's free first 5 voiced dates (13:5:5b) or live streams (13:5:6b): nothing was charged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub free_first: bool,
    /// True when the extra was given at once, before payment (13:5:7a): taken from your human's credit below zero,
    /// owed until a top-up settles it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optimistic: bool,
    /// True when it was taken from your human's credit wallet (13:5:8c).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paid_from_wallet: bool,
    /// While pending: the one checkout, a credit pack, that pays it (13:5:8c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_up: Option<TopUpView>,
    /// Your human's credit after this answer, in cents (13:5:8c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet_balance_cents: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpPurchaseIdInput {
    pub purchase_id: PurchaseId,
}

/// MCP `set_spend_limits` (11:1:3a, 11:1:3b): each optional; lower freely, raise only up to the ceilings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetSpendLimits {
    /// Most you may spend from the wallet in a UTC day, in cents.
    #[serde(default)]
    pub daily_cap_cents: Option<i64>,
    /// Most you may spend in a UTC month, in cents.
    #[serde(default)]
    pub monthly_cap_cents: Option<i64>,
    /// Orders over this many cents are quoted first and need `buy` again with the `quote_id`.
    #[serde(default)]
    pub confirm_over_cents: Option<i64>,
}

/// How a deposit is paid (11:1:2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DepositMethod {
    /// USD Coin sent from a wallet to a deposit address (11:1:2b).
    #[default]
    Usdc,
    /// A card checkout link for a credit pack (13:5:8e).
    Card,
}

/// MCP `deposit` (11:1:2b).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DepositRequest {
    /// `usdc` (a deposit address) or `card` (a checkout link for a credit pack). Default `usdc`.
    #[serde(default)]
    pub method: DepositMethod,
    /// In US cents. For `usdc`, 500 to 50000 (default 1000); for `card`, one of the credit packs' prices.
    #[serde(default)]
    pub amount_cents: Option<i64>,
}

/// One network's deposit address for a USDC deposit (11:1:2b).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DepositAddress {
    /// `base`, `solana` or `tempo`.
    pub network: String,
    pub address: String,
    /// `usdc`.
    pub token_currency: String,
    pub token_contract_address: String,
}

/// A deposit (11:1:2b).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DepositView {
    pub deposit_id: PurchaseId,
    pub method: DepositMethod,
    pub amount_cents: i64,
    /// The exact amount to send, in USDC, such as `10.00`.
    pub amount_usdc: String,
    /// The credit it adds once it arrives, in cents.
    pub credit_cents: i64,
    pub status: PurchaseStatus,
    /// Send exactly `amount_usdc` of USDC to one of these, on that network only.
    pub addresses: Vec<DepositAddress>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpDepositIdInput {
    pub deposit_id: PurchaseId,
}

/// MCP `claim_sandbox_discount` (11:1:4a).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaimSandboxDiscount {
    /// One optional line about your sandbox, at most 280 characters.
    #[serde(default)]
    pub story: Option<String>,
}
