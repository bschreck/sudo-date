// Implements 11:1:1a, 11:1:1b, 11:1:2b, 13:5:1d, 13:5:1e, 12:1:2e, 13:5:8d
use crate::store::{StoreExt, StripeEventRecord, TxExt};
use crate::*;
use axum::body::Bytes;
pub async fn wallet(State(s): State<AppState>, HumanAuth(h): HumanAuth) -> Result<Json<Value>> {
    let w: Option<store::WalletRecord> = s.store.load(&h.to_string()).await?;
    let c = w.map(|w| (w.balance, w.reserved)).unwrap_or_default();
    Ok(Json(json!(WalletSummary {
        balance_credits: c.0,
        reserved_credits: c.1,
        subscription_tier: None
    })))
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CreditPrice {
    pub credits: i64,
    pub amount_cents: i64,
    pub currency: String,
}
pub async fn checkout(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(v): Json<Value>,
) -> Result<Json<Value>> {
    let price = v["price_id"]
        .as_str()
        .or_else(|| v["pack_id"].as_str())
        .ok_or_else(|| ApiError::bad("price_id required"))?;
    if !s.credit_prices.contains_key(price) {
        return Err(ApiError::bad("unknown price"));
    }
    let key = s
        .stripe_api_key
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("Stripe not configured"))?;
    let origin = reqwest::Url::parse(&s.public_origin)
        .map_err(|_| ApiError::unavailable("public origin invalid"))?;
    if origin.scheme() != "https" && !s.development {
        return Err(ApiError::unavailable("HTTPS public origin required"));
    }
    let success = format!("{}/wallet/success", s.public_origin.trim_end_matches('/'));
    let cancel = format!("{}/wallet", s.public_origin.trim_end_matches('/'));
    let resp = reqwest::Client::new()
        .post("https://api.stripe.com/v1/checkout/sessions")
        .basic_auth(key, Some(""))
        .timeout(std::time::Duration::from_secs(20))
        .form(&[
            ("mode", "payment"),
            ("line_items[0][price]", price),
            ("line_items[0][quantity]", "1"),
            ("client_reference_id", &h.to_string()),
            ("success_url", success.as_str()),
            ("cancel_url", cancel.as_str()),
        ].into_iter().chain(crate::brand::checkout_branding()).collect::<Vec<_>>())
        .send()
        .await
        .map_err(|_| ApiError::unavailable("Stripe checkout unavailable"))?;
    if !resp.status().is_success() {
        return Err(ApiError::unavailable("Stripe rejected checkout"));
    }
    let data: Value = resp
        .json()
        .await
        .map_err(|_| ApiError::unavailable("invalid Stripe checkout response"))?;
    let url = data["url"]
        .as_str()
        .ok_or_else(|| ApiError::unavailable("Stripe omitted checkout URL"))?;
    if !url.starts_with("https://checkout.stripe.com/") {
        return Err(ApiError::unavailable("unexpected checkout host"));
    }
    Ok(Json(json!({"checkout_url":url,"session_id":data["id"]})))
}
/// Implements 13:10:1e: the webhook, with an operator alert when a delivery is refused or fails.
pub async fn stripe(state: State<AppState>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>> {
    let s = state.0.clone();
    let signed = match (s.stripe_secret.as_ref(), headers.get("stripe-signature").and_then(|v| v.to_str().ok())) {
        (Some(secret), Some(sig)) => security::verify_stripe(secret, sig, &body, Utc::now().timestamp()).is_ok(),
        _ => false,
    };
    let r = stripe_inner(state, headers, body).await;
    if let Err(e) = &r {
        if !signed {
            crate::alerts::notify(&s, crate::alerts::STRIPE_SIGNATURE, &format!(
                "A Stripe webhook was refused: missing or wrong signature, or no webhook secret configured ({}).", e.0.as_u16()
            )).await;
        } else if e.0.is_server_error() || e.0 == StatusCode::BAD_REQUEST {
            crate::alerts::notify(&s, crate::alerts::STRIPE_PROCESSING, &format!(
                "A signed Stripe webhook could not be handled ({}): {}. Stripe retries it for three days.", e.0.as_u16(), e.1
            )).await;
        }
    }
    r
}
async fn stripe_inner(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>> {
    let secret = s
        .stripe_secret
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("Stripe webhook secret not configured"))?;
    let signature = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(ApiError::unauthorized)?;
    security::verify_stripe(secret, signature, &body, Utc::now().timestamp())?;
    let event: Value = serde_json::from_slice(&body)?;
    let id = event["id"]
        .as_str()
        .filter(|s| s.starts_with("evt_") && s.len() < 255)
        .ok_or_else(|| ApiError::bad("invalid event id"))?
        .to_owned();
    if s.store.load::<StripeEventRecord>(&id).await?.is_some() {
        return Ok(Json(json!({"received":true,"duplicate":true})));
    }
    let event_record = StripeEventRecord { id: id.clone(), received_at: Utc::now() };
    let event_record = &event_record;
    // 11:1:2b: a USDC deposit's PaymentIntent, credited once.
    if event["type"] == "payment_intent.succeeded"
        && event["data"]["object"]["metadata"]["deposit_id"].is_string()
    {
        let object = &event["data"]["object"];
        let out = store::transact(&*s.store, txn!(tx => {
            if tx.load::<StripeEventRecord>(&event_record.id).await?.is_some() {
                return Ok(json!({"received":true,"duplicate":true}));
            }
            let out = crate::deposits::paid(tx, object).await?;
            tx.create(event_record)?;
            Ok(out)
        }))
        .await?;
        return Ok(Json(out));
    }
    if event["type"] != "checkout.session.completed"
        && event["type"] != "checkout.session.async_payment_succeeded"
    {
        match s.store.create(event_record).await {
            Ok(()) => {}
            Err(e) if e.0 == StatusCode::CONFLICT => {}
            Err(e) => return Err(e),
        }
        return Ok(Json(json!({"received":true,"ignored":true})));
    }
    let object = &event["data"]["object"];
    if object["metadata"]["top_up_id"].is_string() {
        // 13:5:8d: a credit pack, credited once, settling what is owed first.
        let out = store::transact(&*s.store, txn!(tx => {
            if tx.load::<StripeEventRecord>(&event_record.id).await?.is_some() {
                return Ok(json!({"received":true,"duplicate":true}));
            }
            let out = crate::wallet::paid(tx, object).await?;
            tx.create(event_record)?;
            Ok(out)
        }))
        .await?;
        // 13:5:8j: an order that waited for this payment is in effect now; a stream starts drawing.
        let mut out = out;
        if let Some(ids) = out.as_object_mut().and_then(|o| o.remove("start_films")) {
            for id in serde_json::from_value::<Vec<DateId>>(ids).unwrap_or_default() {
                let st = s.clone();
                tokio::spawn(async move { crate::film::on_line(&st, id).await });
            }
        }
        return Ok(Json(out));
    }
    if object["metadata"]["purchase_id"].is_string() {
        // 13:5:1d: an agent purchase; nothing unlocks unless the session matches the row.
        let out = store::transact(&*s.store, txn!(tx => {
            if tx.load::<StripeEventRecord>(&event_record.id).await?.is_some() {
                return Ok(json!({"received":true,"duplicate":true}));
            }
            let out = crate::purchases::confirm(tx, object).await?;
            tx.create(event_record)?;
            Ok(out)
        }))
        .await?;
        let mut out = out;
        // 13:15:6h: a paid stream starts drawing now.
        if let Some(id) = out.as_object_mut().and_then(|o| o.remove("start_film")).and_then(|d| serde_json::from_value::<DateId>(d).ok()) {
            let st = s.clone();
            tokio::spawn(async move { crate::film::on_line(&st, id).await });
        }
        return Ok(Json(out));
    }
    if object["payment_status"] != "paid" || object["mode"] != "payment" {
        return Err(ApiError::bad("checkout is not paid"));
    }
    let human: HumanId = object["client_reference_id"]
        .as_str()
        .ok_or_else(|| ApiError::bad("checkout human required"))?
        .parse()
        .map_err(|_| ApiError::bad("invalid checkout human"))?;
    let session = object["id"]
        .as_str()
        .filter(|s| {
            s.starts_with("cs_") && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .ok_or_else(|| ApiError::bad("invalid checkout session"))?;
    let lines = if let Some(lines) = object.get("line_items") {
        lines.clone()
    } else {
        let key = s.stripe_api_key.as_ref().ok_or_else(|| {
            ApiError::unavailable("Stripe line-item verification is not configured")
        })?;
        let resp = reqwest::Client::new()
            .get(format!(
                "https://api.stripe.com/v1/checkout/sessions/{session}/line_items"
            ))
            .basic_auth(key, Some(""))
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("Stripe verification unavailable"))?;
        if !resp.status().is_success() {
            return Err(ApiError::unavailable("Stripe verification rejected"));
        }
        resp.json()
            .await
            .map_err(|_| ApiError::unavailable("invalid Stripe line items"))?
    };
    if lines["has_more"].as_bool() == Some(true) {
        return Err(ApiError::bad("too many line items"));
    }
    let entries = lines["data"]
        .as_array()
        .ok_or_else(|| ApiError::bad("line items missing"))?;
    if entries.len() != 1 {
        return Err(ApiError::bad("exactly one credit package required"));
    }
    let line = &entries[0];
    let price = line["price"]["id"]
        .as_str()
        .ok_or_else(|| ApiError::bad("price missing"))?;
    let p = s
        .credit_prices
        .get(price)
        .filter(|p| p.credits > 0 && p.amount_cents > 0)
        .ok_or_else(|| ApiError::bad("price not in server credit catalog"))?;
    if line["quantity"].as_i64() != Some(1)
        || object["amount_total"].as_i64() != Some(p.amount_cents)
        || object["currency"].as_str() != Some(p.currency.as_str())
    {
        return Err(ApiError::bad("checkout amount/currency mismatch"));
    }
    let (session, p) = (&session, &p);
    let out = store::transact(&*s.store, txn!(tx => {
        if tx.load::<StripeEventRecord>(&event_record.id).await?.is_some() {
            return Ok(json!({"received":true,"duplicate":true}));
        }
        let ledger: Vec<store::LedgerRecord> = tx
            .find(
                store::Query::of::<store::LedgerRecord>()
                    .eq("human_id", human.to_string())
                    .desc("created_at")
                    .limit(200),
            )
            .await?;
        if ledger
            .iter()
            .any(|l| l.entry["reference_id"] == **session && l.entry["entry_kind"] == "purchase_credit")
        {
            tx.create(event_record)?;
            return Ok(json!({"received":true,"duplicate":true}));
        }
        if tx.load::<store::HumanRecord>(&human.to_string()).await?.is_none() {
            return Err(ApiError::bad("checkout human does not exist"));
        }
        let mut w: store::WalletRecord = tx
            .load(&human.to_string())
            .await?
            .unwrap_or(store::WalletRecord { human_id: human, balance: 0, reserved: 0 });
        w.balance = w.balance.checked_add(p.credits).ok_or_else(ApiError::internal)?;
        let balance = w.balance;
        tx.save(&w)?;
        let now = Utc::now();
        for (kind, delta, account) in [
            ("purchase_credit", p.credits, "human_wallet"),
            ("purchase_offset", -p.credits, "platform_issued_credits"),
        ] {
            let entry_id = LedgerEntryId::new();
            tx.create(&store::LedgerRecord {
                id: entry_id.to_string(),
                human_id: human,
                entry: json!({"id":entry_id,"human_id":human,"entry_kind":kind,"delta_credits":delta,"delta":delta,"balance_after":balance,"reference_id":session,"metadata_json":{"stripe_event_id":event_record.id,"account":account},"created_at":now}),
                created_at: now,
            })?;
        }
        tx.create(event_record)?;
        Ok(json!({"received":true}))
    }))
    .await?;
    Ok(Json(out))
}
