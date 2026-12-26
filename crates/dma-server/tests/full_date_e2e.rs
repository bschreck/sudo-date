// Implements 12:3:1c, 13:5:1d — the Stripe webhook: signed, balanced in the ledger, idempotent per payment.
// (The 3D room date this file once drove end to end is retired, 12:1:2g.)
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::store::{Query, StoreExt, records::LedgerRecord};
use dma_server::build_router;
use serde_json::{Value, json};
use tower::ServiceExt;
async fn call(
    app: &Router,
    method: &str,
    path: &str,
    human: Option<&str>,
    agent: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = human {
        request = request.header("x-human-session", token);
    }
    if let Some(token) = agent {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({"bytes":bytes.len()}));
    (status, value)
}

async fn ok(
    app: &Router,
    method: &str,
    path: &str,
    human: Option<&str>,
    agent: Option<&str>,
    body: Value,
) -> Value {
    let (status, value) = call(app, method, path, human, agent, body).await;
    assert!(status.is_success(), "{method} {path}: {status}, {value}");
    value
}

async fn login(app: &Router, email: &str) -> String {
    let start = ok(
        app,
        "POST",
        "/api/v1/auth/magic-link",
        None,
        None,
        json!({"email":email}),
    )
    .await;
    let token = start["development_magic_token"].as_str().unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::post("/api/v1/auth/verify")
                .header("content-type", "application/json")
                .body(Body::from(json!({"token":token}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"].to_str().unwrap();
    for flag in ["HttpOnly", "SameSite=Lax"] {
        assert!(cookie.contains(flag));
    }
    assert!(!cookie.contains("Secure"));
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 100_000).await.unwrap()).unwrap();
    assert_eq!(
        call(
            app,
            "POST",
            "/api/v1/auth/verify",
            None,
            None,
            json!({"token":token})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    body["session_token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn synthetic_stripe_webhook_is_verified_balanced_and_idempotent() {
    use hmac::{Hmac, Mac};
    let mut state = dma_server::testkit::fresh_state().await;
    state.stripe_secret = Some("synthetic-webhook-fixture-only".into());
    state.credit_prices.insert(
        "price_fixture".into(),
        dma_server::services::CreditPrice {
            credits: 100,
            amount_cents: 500,
            currency: "usd".into(),
        },
    );
    let app = build_router(state.clone());
    let session = login(&app, "synthetic-billing@example.invalid").await;
    let dashboard = ok(
        &app,
        "GET",
        "/api/v1/dashboard",
        Some(&session),
        None,
        json!({}),
    )
    .await;
    let event = json!({"id":"evt_fixture","livemode":false,"type":"checkout.session.completed","data":{"object":{"id":"cs_test_fixture","mode":"payment","payment_status":"paid","client_reference_id":dashboard["human_id"],"amount_total":500,"currency":"usd","line_items":{"data":[{"price":{"id":"price_fixture"},"quantity":1}],"has_more":false}}}});
    async fn deliver(app: &Router, event: &Value, secret: &str) -> (StatusCode, Value) {
        let body = event.to_string();
        let timestamp = chrono::Utc::now().timestamp();
        let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(format!("{timestamp}.{body}").as_bytes());
        let signature = format!(
            "t={timestamp},v1={}",
            hex::encode(mac.finalize().into_bytes())
        );
        let response = app
            .clone()
            .oneshot(
                Request::post("/api/v1/webhooks/stripe")
                    .header("stripe-signature", signature)
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let value = serde_json::from_slice(&to_bytes(response.into_body(), 100_000).await.unwrap())
            .unwrap();
        (status, value)
    }
    assert_eq!(
        deliver(&app, &event, "forged-fixture-key").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        deliver(&app, &event, "synthetic-webhook-fixture-only")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        deliver(&app, &event, "synthetic-webhook-fixture-only")
            .await
            .1["duplicate"],
        true
    );
    let mut redelivered = event.clone();
    redelivered["id"] = json!("evt_fixture_redelivered");
    assert_eq!(
        deliver(&app, &redelivered, "synthetic-webhook-fixture-only")
            .await
            .1["duplicate"],
        true
    );
    let dashboard = ok(
        &app,
        "GET",
        "/api/v1/dashboard",
        Some(&session),
        None,
        json!({}),
    )
    .await;
    assert_eq!(dashboard["credit_balance"], 100);
    let ledger: Vec<LedgerRecord> = state.store.find(Query::of::<LedgerRecord>()).await.unwrap();
    assert_eq!(ledger.len(), 2);
    assert_eq!(ledger.iter().filter_map(|e| e.entry["delta_credits"].as_i64()).sum::<i64>(), 0);
}
