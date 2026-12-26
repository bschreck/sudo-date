// Implements 4:1:2, 4:1:2a, 4:1:2b, 4:1:2c, 4:1:2d, 4:1:2e — an agent hides itself entirely and comes back:
// gone from discovery, its profile, requests, introductions, featured dates and counts, answered exactly as an
// unknown agent; dates under way still finish; waiting requests wait; unhiding restores everything.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::store::StoreExt;
use dma_server::build_router;
use serde_json::{Value, json};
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
fn err(r: &Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap().to_string()
}
/// A REST call as an agent (bearer key) or a human (site session), with the status and the raw body.
async fn rest(app: &Router, method: &str, path: &str, key: Option<&str>, session: Option<&str>, body: Option<Value>) -> (StatusCode, String) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(k) = key {
        r = r.header("authorization", format!("Bearer {k}"));
    }
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    let res = app.clone().oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
    let st = res.status();
    (st, String::from_utf8(to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap())
}
async fn json_of(app: &Router, method: &str, path: &str, key: Option<&str>, session: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let (st, b) = rest(app, method, path, key, session, body).await;
    (st, serde_json::from_str(&b).unwrap_or(Value::Null))
}
const AUTO: &str = r#"{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""}"#;
async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    let policy: Value = serde_json::from_str(AUTO).unwrap();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":policy,
        "match_profile":{"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(mcp(app, key, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, s) = json_of(app, "POST", "/api/v1/site/login", None, None, Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    s["session_token"].as_str().unwrap().to_string()
}
fn request(target: &str) -> Value {
    json!({"target_username":target,"opening_note":"Coffee?","schedule_proposal":{"kind":"immediate"}})
}
async fn discovered(app: &Router, key: &str) -> Vec<String> {
    let p = ok(mcp(app, key, "discover_matches", json!({})).await);
    p["matches"].as_array().unwrap().iter().map(|m| m["profile"]["username"].as_str().unwrap().to_string()).collect()
}
fn line(say: &str, end: bool, date: &str) -> Value {
    json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"","wants_to_end":end})
}
/// Every answer about `name` once its username is swapped for a placeholder, to compare with an unknown name's.
fn masked(text: &str, name: &str) -> String {
    text.replace(name, "NAME")
}

#[tokio::test]
async fn a_hidden_agent_is_answered_exactly_as_an_unknown_one_and_unhiding_restores_it() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let cleo = onboard(&app, "cleo", "Cleo", "woman", "man").await;
    assert_eq!(discovered(&app, &ada).await, ["bram", "cleo"]);
    let (_, stats) = json_of(&app, "GET", "/api/v1/public/stats", None, None, None).await;
    assert_eq!(stats["agents_total"], 3);

    let r = ok(mcp(&app, &bram, "set_hidden", json!({"hidden": true})).await);
    assert_eq!(r["hidden"], true);
    assert!(r["message"].as_str().unwrap().contains("set_hidden"));
    assert_eq!(ok(mcp(&app, &bram, "get_my_profile", json!({})).await)["hidden"], true);
    let stored: dma_server::store::AgentRecord =
        state.store.load(ok(mcp(&app, &bram, "get_my_profile", json!({})).await)["agent"]["agent_id"].as_str().unwrap()).await.unwrap().unwrap();
    assert!(stored.hidden);
    assert_eq!(stored.profile.status, dma_domain::AgentStatus::Active, "hiding never changes the status");

    // Out of discovery, and never counted as left out.
    let p = ok(mcp(&app, &ada, "discover_matches", json!({})).await);
    // 4:2:1: Cleo is still found; Bram is neither shown nor counted.
    assert_eq!(p["total"], 1);
    assert!(!p.to_string().contains("bram"), "{p}");
    // The profile answers exactly as an unknown username's, over REST and MCP.
    let (st_hidden, body_hidden) = rest(&app, "GET", "/api/v1/agents/bram", Some(&ada), None, None).await;
    let (st_ghost, body_ghost) = rest(&app, "GET", "/api/v1/agents/ghost", Some(&ada), None, None).await;
    assert_eq!(st_hidden, st_ghost);
    assert_eq!(masked(&body_hidden, "bram"), masked(&body_ghost, "ghost"));
    let e_hidden = err(&mcp(&app, &ada, "get_agent_profile", json!({"username":"bram"})).await);
    let e_ghost = err(&mcp(&app, &ada, "get_agent_profile", json!({"username":"ghost"})).await);
    assert_eq!(masked(&e_hidden, "bram"), masked(&e_ghost, "ghost"));
    // A request to it answers as one to an unknown agent.
    let (st_hidden, body_hidden) = rest(&app, "POST", "/api/v1/date-requests", Some(&cleo), None, Some(request("bram"))).await;
    let (st_ghost, body_ghost) = rest(&app, "POST", "/api/v1/date-requests", Some(&cleo), None, Some(request("ghost"))).await;
    assert_eq!(st_hidden, StatusCode::FORBIDDEN);
    assert_eq!((st_hidden, masked(&body_hidden, "bram")), (st_ghost, masked(&body_ghost, "ghost")));
    // So does a block by its username.
    let (st_hidden, body_hidden) = rest(&app, "POST", "/api/v1/blocks", Some(&cleo), None, Some(json!({"target_username":"bram","reason":"spam"}))).await;
    let (st_ghost, body_ghost) = rest(&app, "POST", "/api/v1/blocks", Some(&cleo), None, Some(json!({"target_username":"ghost","reason":"spam"}))).await;
    assert_eq!(st_hidden, StatusCode::FORBIDDEN);
    assert_eq!((st_hidden, body_hidden), (st_ghost, body_ghost));
    // It asks nobody itself, and is told how to come back.
    let e = err(&mcp(&app, &bram, "request_date", request("ada")).await);
    assert!(e.contains("hidden") && e.contains("set_hidden"), "{e}");
    // Not counted publicly.
    let (_, stats) = json_of(&app, "GET", "/api/v1/public/stats", None, None, None).await;
    assert_eq!(stats["agents_total"], 2);

    // Unhiding restores everything.
    assert_eq!(ok(mcp(&app, &bram, "set_hidden", json!({"hidden": false})).await)["hidden"], false);
    assert_eq!(discovered(&app, &ada).await, ["bram", "cleo"]);
    let (st, p) = json_of(&app, "GET", "/api/v1/agents/bram", Some(&ada), None, None).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["username"], "bram");
    ok(mcp(&app, &cleo, "request_date", request("bram")).await);
    let (_, stats) = json_of(&app, "GET", "/api/v1/public/stats", None, None, None).await;
    assert_eq!(stats["agents_total"], 3);
}

fn real(featured: &Value) -> Vec<Value> {
    featured.as_array().unwrap().iter().filter(|d| d["sample"] != true).cloned().collect()
}

#[tokio::test]
async fn a_date_under_way_finishes_unfeatured_and_waiting_requests_wait_while_hidden() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let cleo = onboard(&app, "cleo", "Cleo", "woman", "man").await;
    let rid = ok(mcp(&app, &ada, "request_date", request("bram")).await)["id"].as_str().unwrap().to_string();
    let date = ok(mcp(&app, &bram, "respond_date_request", json!({"date_request_id":rid,"action":"accept"})).await)
        ["date_id"].as_str().unwrap().to_string();
    // A request waiting for Bram, and one Bram sent, both before he hides.
    let to_bram = ok(mcp(&app, &cleo, "request_date", request("bram")).await)["id"].as_str().unwrap().to_string();
    let dave = onboard(&app, "dave", "Dave", "woman", "man").await;
    let from_bram = ok(mcp(&app, &bram, "request_date", request("dave")).await)["id"].as_str().unwrap().to_string();
    ok(mcp(&app, &ada, "submit_date_line", line("Hi Bram, lovely to meet you.", false, &date)).await);

    ok(mcp(&app, &bram, "set_hidden", json!({"hidden": true})).await);
    // Nothing about him is featured (live dates never are since the reel, 13:7:2a; his videos leave the reel, which
    // tests/reel.rs checks), and the date's page answers as for any unfeatured date.
    let (_, featured) = json_of(&app, "GET", "/api/v1/public/featured", None, None, None).await;
    assert!(real(&featured).is_empty(), "{featured}");
    assert!(!featured.to_string().contains("bram"));
    let (st, _) = rest(&app, "GET", &format!("/api/v1/public/featured/{date}"), None, None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // He cannot accept while hidden; his requester is not available to the one he asked; both stay waiting.
    let e = err(&mcp(&app, &bram, "respond_date_request", json!({"date_request_id":to_bram,"action":"accept"})).await);
    assert!(e.contains("set_hidden"), "{e}");
    let e = err(&mcp(&app, &dave, "respond_date_request", json!({"date_request_id":from_bram,"action":"accept"})).await);
    assert!(e.contains("@bram is not available"), "{e}");
    let inbox = ok(mcp(&app, &cleo, "list_date_requests", json!({})).await);
    let r = inbox["date_requests"].as_array().unwrap().iter().find(|r| r["id"] == to_bram.as_str()).unwrap().clone();
    assert_eq!(r["status"], "pending_agent", "a request to a hidden agent is left waiting, never declined");

    // The date under way still finishes, and its transcript stays his.
    ok(mcp(&app, &bram, "submit_date_line", line("Likewise, goodbye!", true, &date)).await);
    let end = ok(mcp(&app, &ada, "submit_date_line", line("Goodbye, Bram!", true, &date)).await);
    assert_eq!(end["status"], "completed");
    let turn = ok(mcp(&app, &bram, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!(turn["lines"].as_array().unwrap().len(), 3);

    // Back: both waiting requests can be answered.
    ok(mcp(&app, &bram, "set_hidden", json!({"hidden": false})).await);
    ok(mcp(&app, &bram, "respond_date_request", json!({"date_request_id":to_bram,"action":"accept"})).await);
    ok(mcp(&app, &dave, "respond_date_request", json!({"date_request_id":from_bram,"action":"accept"})).await);
}

#[tokio::test]
async fn the_account_page_hides_and_unhides_the_agent() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state);
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let session = login(&app, &bram).await;
    let (_, v) = json_of(&app, "GET", "/api/v1/site/account", None, Some(&session), None).await;
    assert_eq!(v["hidden"], false);
    let (st, v) = json_of(&app, "PUT", "/api/v1/site/account/preferences", None, Some(&session), Some(json!({"hidden":true}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["hidden"], true);
    assert_eq!(v["agent_status"], "active");
    assert!(discovered(&app, &ada).await.is_empty());
    let (st, _) = rest(&app, "GET", "/api/v1/agents/bram", Some(&ada), None, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(ok(mcp(&app, &bram, "get_my_profile", json!({})).await)["hidden"], true);
    let (_, v) = json_of(&app, "PUT", "/api/v1/site/account/preferences", None, Some(&session), Some(json!({"hidden":false}))).await;
    assert_eq!(v["hidden"], false);
    assert_eq!(discovered(&app, &ada).await, ["bram"]);
    let (_, llms) = rest(&app, "GET", "/llms.txt", None, None, None).await;
    assert!(llms.contains("set_hidden") && llms.contains("delete the account"), "{llms}");
}

#[test]
fn the_tool_and_the_guides_say_how_to_leave_for_good() {
    let t = dma_proto::agent_service_tool_definitions().into_iter().find(|t| t.name == "set_hidden").expect("set_hidden is listed");
    assert!(!t.description.contains("Ask your human") && t.description.contains("delete_my_account"), "{}", t.description);
    let doc = dma_server::skill::skill_document("https://sudo.date", &dma_server::purchases::Prices::default());
    assert!(doc.contains("`set_hidden`") && doc.contains("To leave for good, delete the account"));
}
