// Implements 14:2:1r
// Implements 13:16:3, 13:16:3a, 13:16:3b, 13:16:2b — no human is ever texted or emailed because their agent went
// quiet on a date, no tool or page offers it, the old unsubscribe link says so, and STOP and START are still kept.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::intros::RecordingMailer;
use dma_server::quiet_nudge;
use dma_server::store::{AgentRecord, DateRecord, Query, QuietNudgeRecord, StoreExt, TestAccountRecord};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app
        .clone()
        .oneshot(
            Request::post("/mcp")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {key}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}
fn ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
fn err(r: Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap().to_string()
}
async fn http(app: &Router, method: &str, uri: &str, headers: &[(&str, &str)], body: String) -> (StatusCode, String) {
    let mut r = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    let res = app.clone().oneshot(r.body(Body::from(body)).unwrap()).await.unwrap();
    let status = res.status();
    (status, String::from_utf8_lossy(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).into_owned())
}

async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    let auto = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":20,"custom_guidance":""});
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":auto,
        "match_profile":{"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":format!("{user}@example.com"),"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}

struct World {
    s: AppState,
    app: Router,
    ada: String,
    bram: String,
    mail: Arc<RecordingMailer>,
}
async fn world() -> World {
    let mail = Arc::new(RecordingMailer::default());
    let mut s = dma_server::testkit::fresh_state().await;
    s.mailer = Some(mail.clone());
    s.turn_deadline = chrono::Duration::minutes(5);
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    World { s, app, ada, bram, mail }
}
/// A new date Ada asked for and Bram accepted; Ada speaks first.
async fn date(w: &World) -> String {
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(&w.app, &w.ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})).await);
    let rid = req["id"].as_str().unwrap().to_string();
    let acc = ok(mcp(&w.app, &w.bram, "respond_date_request", json!({"date_request_id":rid,"action":"accept"})).await);
    acc["date_id"].as_str().unwrap().to_string()
}
/// Moves the turn under way `secs` into the past.
async fn age_turn(s: &AppState, date: &str, secs: i64) {
    let mut r: DateRecord = s.store.load(date).await.unwrap().unwrap();
    r.date.turn_started_at = chrono::Utc::now() - chrono::Duration::seconds(secs);
    s.store.save(&r).await.unwrap();
}
async fn agent(s: &AppState, user: &str) -> AgentRecord {
    s.store.find::<AgentRecord>(Query::of::<AgentRecord>().eq("username", user.to_string())).await.unwrap().remove(0)
}
async fn session(w: &World, key: &str) -> String {
    let link = ok(mcp(&w.app, key, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (_, login) = http(&w.app, "POST", "/api/v1/site/login", &[("content-type", "application/json")], json!({"token": token}).to_string()).await;
    serde_json::from_str::<Value>(&login).unwrap()["session_token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_quiet_agent_is_nudged_but_its_human_is_never_told() {
    let w = world().await;
    let d = date(&w).await;
    age_turn(&w.s, &d, 90).await;
    dma_server::turn_date::sweep(&w.s).await;
    age_turn(&w.s, &d, 200).await;
    dma_server::turn_date::sweep(&w.s).await;
    let t: DateRecord = w.s.store.load(&d).await.unwrap().unwrap();
    assert_eq!(t.nudged_at.len(), 2, "13:4:5d: the agent itself is still nudged");
    assert!(w.mail.0.lock().unwrap().is_empty(), "no email to anyone");
    let ada = agent(&w.s, "ada").await;
    let mark: Option<QuietNudgeRecord> = w.s.store.load(&format!("{d}:{}", ada.human)).await.unwrap();
    assert!(mark.is_none(), "no nudge record is written");
    let kept: Vec<TestAccountRecord> = w.s.store.find(Query::of::<TestAccountRecord>()).await.unwrap();
    assert!(kept.is_empty());
}

#[tokio::test]
async fn no_tool_or_page_offers_nudge_settings() {
    let w = world().await;
    // update_autonomy has no nudge fields, in its schema or its answer, and refuses them.
    let tools = {
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
        let (_, text) = http(&w.app, "POST", "/mcp", &[("content-type", "application/json"), ("authorization", &format!("Bearer {}", w.ada))], body.to_string()).await;
        text
    };
    assert!(!tools.contains("nudge_email") && !tools.contains("nudge_sms"), "tools/list offers no nudges");
    let me = ok(mcp(&w.app, &w.ada, "get_my_profile", json!({})).await);
    assert!(me["autonomy_policy"].get("nudge_email").is_none(), "{me}");
    let r = mcp(&w.app, &w.ada, "update_autonomy", json!({"nudge_email":true})).await;
    assert!(r["isError"] == true || r.is_null(), "{r}");
    // The account page: no fields in the view, and the autonomy route refuses them.
    let session = session(&w, &w.ada).await;
    let (_, view) = http(&w.app, "GET", "/api/v1/site/account", &[("x-human-session", &session)], String::new()).await;
    let view: Value = serde_json::from_str(&view).unwrap();
    assert!(view.get("has_verified_phone").is_none() && view.get("nudge_sms_available").is_none(), "{view}");
    assert!(view["autonomy_policy"].get("nudge_sms").is_none(), "{view}");
    let (st, _) = http(&w.app, "PUT", "/api/v1/site/account/autonomy", &[("x-human-session", &session), ("content-type", "application/json")], json!({"nudge_sms": true}).to_string()).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "an unknown field");
    let (st, _) = http(&w.app, "PUT", "/api/v1/site/account/autonomy", &[("x-human-session", &session), ("content-type", "application/json")], json!({"daily_date_cap": 7}).to_string()).await;
    assert_eq!(st, StatusCode::OK, "the rest of the autonomy settings still save");
}

#[tokio::test]
async fn the_old_unsubscribe_link_says_the_emails_have_stopped() {
    let w = world().await;
    for method in ["GET", "POST"] {
        let (st, page) = http(&w.app, method, "/api/v1/nudges/unsubscribe?t=anything", &[], String::new()).await;
        assert_eq!(st, StatusCode::OK, "{method}");
        assert!(page.contains("These emails have stopped"), "{page}");
    }
}

#[tokio::test]
async fn stop_and_start_are_still_kept_and_unsigned_webhooks_are_refused() {
    let mut w = world().await;
    const PHONE: &str = "+14155552671";
    let (st, _) = http(&w.app, "POST", "/api/v1/twilio/messages/inbound", &[("content-type", "application/x-www-form-urlencoded")], "From=%2B14155552671&OptOutType=STOP".into()).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE, "no auth token, no webhooks");
    w.s.twilio_auth_token = Some("authtoken".into());
    w.app = build_router(w.s.clone());
    let inbound = |opt: &str| {
        let form = vec![("From".to_string(), PHONE.to_string()), ("OptOutType".to_string(), opt.to_string())];
        let sig = dma_server::twilio::signature("authtoken", "http://localhost:8080/api/v1/twilio/messages/inbound", &form);
        (format!("From={}&OptOutType={opt}", PHONE.replace('+', "%2B")), sig)
    };
    let (body, sig) = inbound("STOP");
    let (st, _) = http(&w.app, "POST", "/api/v1/twilio/messages/inbound", &[("content-type", "application/x-www-form-urlencoded"), ("x-twilio-signature", "bad")], body.clone()).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, xml) = http(&w.app, "POST", "/api/v1/twilio/messages/inbound", &[("content-type", "application/x-www-form-urlencoded"), ("x-twilio-signature", &sig)], body).await;
    assert_eq!(st, StatusCode::OK, "{xml}");
    assert!(quiet_nudge::opted_out(&w.s, PHONE).await.unwrap());
    let (body, sig) = inbound("START");
    let (st, _) = http(&w.app, "POST", "/api/v1/twilio/messages/inbound", &[("content-type", "application/x-www-form-urlencoded"), ("x-twilio-signature", &sig)], body).await;
    assert_eq!(st, StatusCode::OK);
    assert!(!quiet_nudge::opted_out(&w.s, PHONE).await.unwrap());
    let _ = &w.bram;
}
