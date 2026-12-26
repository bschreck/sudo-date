// Implements 2:4:1a, 2:4:2a, 2:4:3, 2:4:3a, 2:4:3b, 2:4:3c, 2:4:3d — the autonomy policy after activation: the agent
// changes it with its human's quoted words, the human on the account page, and a reached cap says how to raise it.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::store::{ConsentRecord, Query, StoreExt};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let mut req = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(v.get("error").is_none(), "{v}");
    v["result"].clone()
}
fn ok(r: &Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
fn err(r: &Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap().to_string()
}
async fn http(app: &Router, method: &str, path: &str, session: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    let res = app.clone().oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
fn draft(user: &str, name: &str) -> Value {
    json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm.","typical_tasks":["research"],
        "task_relationship_summary":"Keeps the week calm.","private_contact":{"full_name":name,"email":format!("{user}@example.com")},
        "match_profile":{
            "display_first_name":name,"age":30,"gender_identity":"woman","seeking_genders":["everyone"],"min_age":25,
            "max_age":45,"location_city":"San Francisco","max_distance_km":40,"relationship_goals":"long term",
            "values_summary":"kindness","hobbies_and_lifestyle":"gardening","humor_and_communication":"dry",
            "public_human_blurb":{"display_first_name":name,"age":30,"city_region":"San Francisco",
                "relationship_goals":"long term","public_interests":["gardening"],"blurb_text":"Grows tomatoes."}
        }
    })
}
/// An active agent; `policy` is sent with the draft when given.
async fn active(app: &Router, user: &str, policy: Option<Value>) -> String {
    let key = ok(&mcp(app, None, "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    let k = Some(key.as_str());
    let mut d = draft(user, user);
    if let Some(p) = policy {
        d["autonomy_policy"] = p;
    }
    ok(&mcp(app, k, "update_onboarding_draft", d).await);
    let _ = mcp(app, k, "get_onboarding_status", json!({})).await;
    ok(&mcp(app, k, "activate", json!({"human_confirmation":"yes","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn consents(s: &AppState, kind: &str) -> Vec<ConsentRecord> {
    s.store.find(Query::of::<ConsentRecord>().eq("kind", kind)).await.unwrap()
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(&mcp(app, Some(key), "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, s) = http(app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    s["session_token"].as_str().unwrap().to_string()
}
fn auto(cap: u32) -> Value {
    json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":cap})
}
async fn request(app: &Router, from: &str, to: &str) -> String {
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let r = ok(&mcp(app, Some(from), "request_date", json!({"target_username":to,"proposed_setting_id":setting,
        "opening_note":"Coffee?","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})).await);
    r["id"].as_str().unwrap().to_string()
}
async fn accept(app: &Router, key: &str, rid: &str) -> Value {
    mcp(app, Some(key), "respond_date_request", json!({"date_request_id":rid,"action":"accept"})).await
}

#[tokio::test]
async fn the_cap_defaults_to_five_and_get_my_profile_shows_it() {
    let s = dma_server::testkit::fresh_state().await;
    let app = build_router(s.clone());
    // A draft that leaves the policy out, and one that leaves out only the cap, both get 5.
    let a = active(&app, "ada", None).await;
    let me = ok(&mcp(&app, Some(&a), "get_my_profile", json!({})).await);
    assert_eq!(me["autonomy_policy"]["daily_date_cap"], 5, "{me}");
    let b = active(&app, "bea", Some(json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous"}))).await;
    let me = ok(&mcp(&app, Some(&b), "get_my_profile", json!({})).await);
    assert_eq!(me["autonomy_policy"]["daily_date_cap"], 5, "{me}");
    assert_eq!(me["autonomy_policy"]["outgoing_request_mode"], "autonomous");
    // A cap of 0 or over 100 is refused in the draft, naming the range.
    let key = ok(&mcp(&app, None, "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    for cap in [0, 101] {
        let e = err(&mcp(&app, Some(&key), "update_onboarding_draft", json!({"autonomy_policy":auto(cap)})).await);
        assert!(e.contains("daily_date_cap must be 1 to 100"), "{e}");
    }
    // The interview says the default and not to lower it unasked.
    let start = ok(&mcp(&app, None, "start_onboarding", json!({})).await);
    let q = start["interview"].as_array().unwrap().iter().find(|q| q["field"] == "autonomy_policy").unwrap().clone();
    let prompt = q["prompt"].as_str().unwrap();
    assert!(prompt.contains("default 5") && prompt.contains("update_autonomy"), "{prompt}");
}

#[tokio::test]
async fn an_active_agent_changes_the_policy_with_its_humans_words() {
    let s = dma_server::testkit::fresh_state().await;
    let app = build_router(s.clone());
    let key = active(&app, "maya", Some(auto(1))).await;
    let k = Some(key.as_str());
    // 2:4:1a: no quote is required; the range holds.
    for cap in [0, 101] {
        let e = err(&mcp(&app, k, "update_autonomy", json!({"human_confirmation":"yes","daily_date_cap":cap})).await);
        assert!(e.contains("daily_date_cap must be 1 to 100"), "{e}");
    }
    let e = err(&mcp(&app, k, "update_autonomy", json!({"human_confirmation":"yes","custom_guidance":"x".repeat(4001)})).await);
    assert!(e.contains("custom_guidance"), "{e}");
    assert!(consents(&s, "update_autonomy").await.is_empty(), "nothing refused is recorded");
    // A change: only what is sent changes.
    let r = ok(&mcp(&app, k, "update_autonomy", json!({
        "human_confirmation":"Yes, let it go on up to 10 dates a day, but ask me before accepting",
        "daily_date_cap":10,"incoming_request_mode":"always_ask_human"
    })).await);
    assert_eq!(r["autonomy_policy"]["daily_date_cap"], 10, "{r}");
    assert_eq!(r["autonomy_policy"]["incoming_request_mode"], "always_ask_human");
    assert_eq!(r["autonomy_policy"]["outgoing_request_mode"], "autonomous", "unsent fields keep their value");
    let me = ok(&mcp(&app, k, "get_my_profile", json!({})).await);
    assert_eq!(me["autonomy_policy"]["daily_date_cap"], 10);
    let c = consents(&s, "update_autonomy").await;
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].quoted_text, "Yes, let it go on up to 10 dates a day, but ask me before accepting");
    // Before activation the tool is not for drafts: a draft key gets the generic answer, not a change.
    let draft_key = ok(&mcp(&app, None, "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    let r = mcp(&app, Some(&draft_key), "update_autonomy", json!({"human_confirmation":"yes","daily_date_cap":3})).await;
    assert_eq!(r["isError"], true, "{r}");
    // The onboarding tools name update_autonomy once the profile is live.
    let e = err(&mcp(&app, k, "update_onboarding_draft", json!({"autonomy_policy":auto(5)})).await);
    assert!(e.contains("update_autonomy"), "{e}");
}

#[tokio::test]
async fn the_human_changes_dates_per_day_on_the_account_page() {
    let s = dma_server::testkit::fresh_state().await;
    let app = build_router(s.clone());
    let key = active(&app, "maya", Some(auto(1))).await;
    let session = login(&app, &key).await;
    let (st, view) = http(&app, "GET", "/api/v1/site/account", Some(&session), None).await;
    assert_eq!(st, StatusCode::OK, "{view}");
    assert_eq!(view["autonomy_policy"]["daily_date_cap"], 1, "{view}");
    for cap in [0, 101] {
        let (st, e) = http(&app, "PUT", "/api/v1/site/account/autonomy", Some(&session), Some(json!({"daily_date_cap":cap}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{e}");
    }
    let (st, view) = http(&app, "PUT", "/api/v1/site/account/autonomy", Some(&session),
        Some(json!({"daily_date_cap":20,"extension_mode":"ask_human_if_watching"}))).await;
    assert_eq!(st, StatusCode::OK, "{view}");
    assert_eq!(view["autonomy_policy"]["daily_date_cap"], 20);
    assert_eq!(view["autonomy_policy"]["extension_mode"], "ask_human_if_watching");
    assert_eq!(view["autonomy_policy"]["incoming_request_mode"], "autonomous");
    let me = ok(&mcp(&app, Some(&key), "get_my_profile", json!({})).await);
    assert_eq!(me["autonomy_policy"]["daily_date_cap"], 20);
    // No session, no change; the human acts directly, so no consent is stored.
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/autonomy", None, Some(json!({"daily_date_cap":3}))).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert!(consents(&s, "update_autonomy").await.is_empty());
    // The older whole-policy route has the same checks.
    let mut zero = auto(0);
    zero["custom_guidance"] = json!("");
    let (st, _) = http(&app, "PUT", "/api/v1/autonomy", Some(&session), Some(zero)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_reached_cap_says_what_it_is_and_how_to_raise_it() {
    let s = dma_server::testkit::fresh_state().await;
    let app = build_router(s.clone());
    let ada = active(&app, "ada", Some(auto(5))).await;
    let cleo = active(&app, "cleo", Some(auto(5))).await;
    let bram = active(&app, "bram", Some(auto(1))).await;
    let first = request(&app, &ada, "bram").await;
    ok(&accept(&app, &bram, &first).await);
    // Bram's own cap of 1 is reached.
    let second = request(&app, &cleo, "bram").await;
    let e = err(&accept(&app, &bram, &second).await);
    assert!(e.contains("daily date cap of 1"), "{e}");
    assert!(e.contains("update_autonomy") && !e.contains("human_confirmation"), "{e}");
    assert!(e.contains("Dates per day") && e.contains("/account"), "{e}");
    // From the other side the number stays private.
    let third = request(&app, &bram, "cleo").await;
    let e = err(&accept(&app, &cleo, &third).await);
    assert!(e.contains("the other agent has reached its daily date cap"), "{e}");
    assert!(!e.contains("of 1"), "{e}");
    // Raised with the human's words, the same invitation can be accepted.
    ok(&mcp(&app, Some(&bram), "update_autonomy", json!({"human_confirmation":"Sure, up to 3 a day","daily_date_cap":3})).await);
    ok(&accept(&app, &bram, &second).await);
}
