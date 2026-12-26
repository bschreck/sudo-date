// Implements 11:1:2, 11:1:2a, 11:1:2b, 11:1:4b — agents pay into the wallet themselves: USDC sent from a wallet to a
// Stripe deposit address (a PaymentIntent in deposit mode), credited once by its `payment_intent.succeeded` webhook;
// or a card checkout link for a credit pack (13:5:8e). The sandbox discount lowers what is sent, not the credit.
use crate::store::{StoreExt, Tx, TxExt};
use crate::*;
use dma_proto::{DepositAddress, DepositMethod, DepositRequest, DepositView};
use store::DepositRecord;

/// The Stripe API version deposit mode needs.
pub const STRIPE_VERSION: &str = "2026-03-25.preview";
pub const MIN_CENTS: i64 = 500;
pub const MAX_CENTS: i64 = 50_000;
pub const DEFAULT_CENTS: i64 = 1_000;

/// A confirmed deposit-mode PaymentIntent: its id and an address on each network.
#[derive(Clone, Debug, PartialEq)]
pub struct CryptoIntent {
    pub payment_intent_id: String,
    pub addresses: Vec<DepositAddress>,
}

/// Makes the PaymentIntent a USDC deposit is paid to (11:1:2b).
#[async_trait::async_trait]
pub trait CryptoDeposits: Send + Sync {
    async fn create(
        &self,
        deposit: PurchaseId,
        amount_cents: i64,
        networks: &[String],
    ) -> Result<CryptoIntent>;
}

/// The networks' addresses in a PaymentIntent's `next_action.crypto_display_details`.
pub fn addresses_of(pi: &Value) -> Vec<DepositAddress> {
    let mut out = vec![];
    if let Some(m) = pi["next_action"]["crypto_display_details"]["deposit_addresses"].as_object() {
        for (network, a) in m {
            let Some(address) = a["address"].as_str() else {
                continue;
            };
            for t in a["supported_tokens"].as_array().into_iter().flatten() {
                if t["token_currency"] == "usdc" {
                    out.push(DepositAddress {
                        network: network.clone(),
                        address: address.into(),
                        token_currency: "usdc".into(),
                        token_contract_address: t["token_contract_address"]
                            .as_str()
                            .unwrap_or_default()
                            .into(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.network.cmp(&b.network));
    out
}

pub struct StripeDeposits {
    pub api_key: String,
    /// Where Stripe would send a browser back to; deposit mode needs one though agents never use it.
    pub return_url: String,
}
#[async_trait::async_trait]
impl CryptoDeposits for StripeDeposits {
    async fn create(
        &self,
        deposit: PurchaseId,
        amount_cents: i64,
        networks: &[String],
    ) -> Result<CryptoIntent> {
        let id = deposit.to_string();
        let amount = amount_cents.to_string();
        let mut form: Vec<(&str, &str)> = vec![
            ("amount", amount.as_str()),
            ("currency", "usd"),
            ("automatic_payment_methods[enabled]", "true"),
            ("payment_method_data[type]", "crypto"),
            ("return_url", self.return_url.as_str()),
            ("payment_method_options[crypto][mode]", "deposit"),
            ("confirm", "true"),
            ("metadata[deposit_id]", id.as_str()),
            ("description", "sudo.date credit (USDC deposit)"),
        ];
        for n in networks {
            form.push((
                "payment_method_options[crypto][deposit_options][networks][]",
                n.as_str(),
            ));
        }
        let resp = reqwest::Client::new()
            .post("https://api.stripe.com/v1/payment_intents")
            .basic_auth(&self.api_key, Some(""))
            .header("Stripe-Version", STRIPE_VERSION)
            .header("Idempotency-Key", format!("deposit-{id}"))
            .timeout(std::time::Duration::from_secs(20))
            .form(&form)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("USDC deposits are unavailable"))?;
        let status = resp.status();
        let pi: Value = resp
            .json()
            .await
            .map_err(|_| ApiError::unavailable("invalid deposit response"))?;
        if !status.is_success() {
            tracing::warn!(code = %status, error = %pi["error"]["message"], "Stripe refused a USDC deposit");
            return Err(ApiError::unavailable(
                "USDC deposits were refused by the payment provider",
            ));
        }
        let pid = pi["id"]
            .as_str()
            .filter(|i| i.starts_with("pi_"))
            .ok_or_else(|| ApiError::unavailable("deposit omitted its id"))?;
        let addresses = addresses_of(&pi);
        if addresses.is_empty() {
            return Err(ApiError::unavailable(
                "the payment provider gave no deposit address",
            ));
        }
        Ok(CryptoIntent {
            payment_intent_id: pid.into(),
            addresses,
        })
    }
}

/// Tests and development: fixed addresses on each network asked for.
#[derive(Default)]
pub struct MockDeposits;
#[async_trait::async_trait]
impl CryptoDeposits for MockDeposits {
    async fn create(
        &self,
        deposit: PurchaseId,
        _amount_cents: i64,
        networks: &[String],
    ) -> Result<CryptoIntent> {
        Ok(CryptoIntent {
            payment_intent_id: format!("pi_test_{}", deposit.as_uuid().simple()),
            addresses: networks
                .iter()
                .map(|n| DepositAddress {
                    network: n.clone(),
                    address: format!("{n}_test_address"),
                    token_currency: "usdc".into(),
                    token_contract_address: match n.as_str() {
                        "base" => "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
                        "solana" => "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                        _ => "0x20c000000000000000000000b9537d11c60e8b50",
                    }
                    .into(),
                })
                .collect(),
        })
    }
}

/// `DMA_USDC_NETWORKS`: comma-separated, each of `base`, `solana`, `tempo`; default `base,solana`.
pub fn networks_from(v: Option<String>) -> std::result::Result<Vec<String>, String> {
    let raw = v
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "base,solana".into());
    let mut out = vec![];
    for n in raw
        .split([',', ' ', '/'])
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        if !["base", "solana", "tempo"].contains(&n) {
            return Err(format!(
                "DMA_USDC_NETWORKS: unknown network {n:?} (base, solana or tempo)"
            ));
        }
        if !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    Ok(out)
}

fn usdc(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn view(d: &DepositRecord) -> DepositView {
    DepositView {
        deposit_id: d.id,
        method: DepositMethod::Usdc,
        amount_cents: d.pay_cents,
        amount_usdc: usdc(d.pay_cents),
        credit_cents: d.credit_cents,
        status: d.status,
        addresses: d.addresses.clone(),
        created_at: d.created_at,
        paid_at: d.paid_at,
    }
}

/// MCP `deposit` (11:1:2b): a USDC deposit address, or a card checkout for a pack (as `top_up`).
pub(crate) async fn deposit(
    st: State<AppState>,
    auth: AgentAuth,
    Json(req): Json<DepositRequest>,
) -> Result<Json<Value>> {
    if req.method == DepositMethod::Card {
        return crate::wallet::top_up(
            st,
            auth,
            Json(dma_proto::TopUpRequest {
                pack_cents: req.amount_cents,
            }),
        )
        .await;
    }
    let State(s) = st;
    let AgentAuth(a) = auth;
    let agent = db::agent_req(&s, a).await?;
    let Some(maker) = s.usdc_deposits.clone() else {
        return Err(ApiError::unavailable(
            "USDC deposits are not on yet: use deposit with method card (a checkout link) or top_up",
        ));
    };
    let credit = req.amount_cents.unwrap_or(DEFAULT_CENTS);
    if !(MIN_CENTS..=MAX_CENTS).contains(&credit) {
        return Err(ApiError::bad(format!(
            "amount_cents must be {MIN_CENTS} to {MAX_CENTS} for usdc"
        )));
    }
    // 11:1:4b: the sandbox discount lowers what is sent, never the credit.
    let pay = crate::spend_limits::discounted(
        credit,
        crate::spend_limits::discount_percent(&s, a).await?,
    );
    let id = PurchaseId::new();
    let intent = maker.create(id, pay, &s.usdc_networks).await?;
    let d = DepositRecord {
        id,
        human_id: agent.human,
        agent_id: a,
        pay_cents: pay,
        credit_cents: credit,
        currency: "usd".into(),
        payment_intent_id: intent.payment_intent_id,
        addresses: intent.addresses,
        status: PurchaseStatus::Pending,
        created_at: Utc::now(),
        paid_at: None,
    };
    s.store.create(&d).await?;
    let nets: Vec<&str> = d.addresses.iter().map(|x| x.network.as_str()).collect();
    Ok(Json(json!({
        "deposit": view(&d),
        "full_price_cents": credit,
        "discount_cents": credit - pay,
        "note": format!(
            "Send exactly {} USDC to one of these addresses, on that address's network only ({}), from a wallet you may use. When it settles (usually a few minutes), {} of credit is added to the wallet; check with get_deposit or get_wallet. USDC on another network or token, less than the amount, or sent after the deposit expires is not credited automatically. {}",
            usdc(pay), nets.join(", "), s.prices.words(credit), crate::wallet::FUNDING_RULE
        ),
    })))
}

/// MCP `get_deposit`: one of the agent's deposits.
pub(crate) async fn get_deposit(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<PurchaseId>,
) -> Result<Json<Value>> {
    let d: DepositRecord = s
        .store
        .load(&id.to_string())
        .await?
        .filter(|d: &DepositRecord| d.agent_id == a)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such deposit".into()))?;
    let balance = crate::wallet::balance(&s, d.human_id).await?;
    Ok(Json(
        json!({"deposit": view(&d), "wallet_balance_cents": balance, "wallet_balance": s.prices.words(balance)}),
    ))
}

/// 11:1:2b: the verified `payment_intent.succeeded` webhook of a deposit, inside its transaction: checked against the
/// record, credited once, settling what is owed first (13:5:8d).
pub(crate) async fn paid(tx: &mut dyn Tx, pi: &Value) -> Result<Value> {
    let id: PurchaseId = pi["metadata"]["deposit_id"]
        .as_str()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| ApiError::bad("invalid deposit id"))?;
    let mut d: DepositRecord = tx
        .load(&id.to_string())
        .await?
        .ok_or_else(|| ApiError::bad("unknown deposit"))?;
    if pi["id"].as_str() != Some(d.payment_intent_id.as_str())
        || pi["status"] != "succeeded"
        || pi["currency"].as_str() != Some(d.currency.as_str())
        || pi["amount_received"].as_i64() != Some(d.pay_cents)
    {
        return Err(ApiError::bad("payment does not match the deposit"));
    }
    if d.status == PurchaseStatus::Paid {
        return Ok(json!({"received": true, "duplicate": true}));
    }
    let now = Utc::now();
    let mut w = crate::wallet::wallet_of(tx, d.human_id).await?;
    w.balance = w
        .balance
        .checked_add(d.credit_cents)
        .ok_or_else(ApiError::internal)?;
    let meta = json!({"pay_cents": d.pay_cents, "payment_intent_id": d.payment_intent_id, "method": "usdc"});
    crate::wallet::ledger_pair(
        tx,
        d.human_id,
        ("deposit_credit", "deposit_offset"),
        d.credit_cents,
        "platform_issued_credits",
        w.balance,
        d.id,
        meta,
        now,
    )?;
    crate::wallet::settle(tx, d.human_id, w.balance).await?;
    tx.save(&w)?;
    d.status = PurchaseStatus::Paid;
    d.paid_at = Some(now);
    tx.save(&d)?;
    Ok(json!({"received": true, "deposit_id": d.id}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_from_the_payment_intent() {
        let pi = json!({"next_action": {"type": "crypto_display_details", "crypto_display_details": {"deposit_addresses": {
            "solana": {"address": "So1", "supported_tokens": [{"token_currency": "usdc", "token_contract_address": "EPj"}]},
            "base": {"address": "0xb", "supported_tokens": [{"token_currency": "usdc", "token_contract_address": "0x83"}, {"token_currency": "usdp", "token_contract_address": "0x0"}]}
        }}}});
        let a = addresses_of(&pi);
        assert_eq!(a.len(), 2);
        assert_eq!(
            (
                a[0].network.as_str(),
                a[0].address.as_str(),
                a[0].token_contract_address.as_str()
            ),
            ("base", "0xb", "0x83")
        );
        assert_eq!(a[1].network, "solana");
    }

    #[test]
    fn networks_are_checked() {
        assert_eq!(networks_from(None).unwrap(), ["base", "solana"]);
        assert_eq!(
            networks_from(Some("tempo, base,base".into())).unwrap(),
            ["tempo", "base"]
        );
        assert!(networks_from(Some("ethereum".into())).is_err());
        assert_eq!(usdc(750), "7.50");
    }
}
