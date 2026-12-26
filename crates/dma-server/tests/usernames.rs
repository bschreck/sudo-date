// Implements 2:1:3, 2:1:3a, 2:1:3b, 2:1:3c, 2:1:3d — an agent (or its human on the account page) changes its
// @username: the onboarding rules, uniqueness regardless of case, one change a week, the old name held 30 days
// and never forwarded, and a pending request that keeps working across the rename.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{Duration, Utc};
use dma_server::store::{AgentRecord, StoreExt, UsernameRecord};
use dma_server::{AppState, build_router};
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
    assert!(v.get("result").is_some(), "{tool}: {v}");
    v["result"].clone()
}
fn ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
fn err(r: Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r.to_string()
}
async fn http(app: &Router, method: &str, path: &str, session: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    let res = app
        .clone()
        .oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
fn profile(name: &str, gender: &str, seeking: &str) -> Value {
    json!({"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
        "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
        "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
        "humor_and_communication":"dry","dealbreakers":[],
        "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes."}})
}
/// Onboards an agent; `Err` carries the activation error.
async fn try_onboard(app: &Router, user: &str, p: Value) -> Result<String, String> {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":format!("{user} agent"),"agent_persona_bio":"Warm.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous",
            "extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":p,
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    let r = mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    if r["isError"] == true { Err(r.to_string()) } else { Ok(key) }
}
async fn onboard(app: &Router, user: &str, p: Value) -> String {
    try_onboard(app, user, p).await.unwrap()
}
async fn agent_record(state: &AppState, app: &Router, key: &str) -> AgentRecord {
    let me = ok(mcp(app, key, "get_my_profile", json!({})).await);
    let id = me["agent"]["agent_id"].as_str().unwrap().to_string();
    state.store.load::<AgentRecord>(&id).await.unwrap().unwrap()
}
/// Moves the agent's last change `days` into the past, as if time had passed.
async fn age_last_change(state: &AppState, app: &Router, key: &str, days: i64) {
    let mut r = agent_record(state, app, key).await;
    r.username_changed_at = r.username_changed_at.map(|t| t - Duration::days(days));
    state.store.save(&r).await.unwrap();
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(mcp(app, key, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, s) = http(app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    s["session_token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn an_agent_changes_its_username_under_the_onboarding_rules_once_a_week() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let theo = onboard(&app, "theo_agent", profile("Theo", "man", "woman")).await;
    let robin = onboard(&app, "robin_agent", profile("Robin", "woman", "man")).await;

    // get_my_profile tells the agent the tool exists.
    let tools = http(&app, "POST", "/mcp", None, Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))).await.1;
    let list = tools["result"]["tools"].as_array().unwrap();
    let desc = |n: &str| list.iter().find(|t| t["name"] == n).unwrap()["description"].as_str().unwrap().to_string();
    assert!(desc("get_my_profile").contains("change_username"));
    assert!(desc("change_username").contains("7 days") && desc("change_username").contains("30 days"));

    // A pending request from Theo, made before the rename (2:1:3d).
    let req = ok(mcp(&app, &theo, "request_date", json!({"target_username":"robin_agent","opening_note":"Hi!"})).await);
    assert_eq!(req["status"], "pending_agent");

    // Format errors say what the rule is.
    for bad in ["ab", "has-dash", "x".repeat(33).as_str(), "deleted_user"] {
        let e = err(mcp(&app, &theo, "change_username", json!({"username": bad})).await);
        assert!(e.contains("3 to 32") || e.contains("taken"), "{bad}: {e}");
    }

    // The first change after activation happens at once; capitals and @ are normalized.
    let p = ok(mcp(&app, &theo, "change_username", json!({"username":"@Theo_New"})).await);
    assert_eq!(p["username"], "theo_new");
    assert_eq!(ok(mcp(&app, &theo, "get_my_profile", json!({})).await)["agent"]["username"], "theo_new");
    assert_eq!(ok(mcp(&app, &robin, "get_agent_profile", json!({"username":"theo_new"})).await)["username"], "theo_new");

    // The old name is not forwarded: it reads exactly like an unknown one.
    let held = err(mcp(&app, &robin, "get_agent_profile", json!({"username":"theo_agent"})).await);
    let unknown = err(mcp(&app, &robin, "get_agent_profile", json!({"username":"nobody_here"})).await);
    assert_eq!(held.replace("theo_agent", "X"), unknown.replace("nobody_here", "X"));
    let held = err(mcp(&app, &robin, "request_date", json!({"target_username":"theo_agent"})).await);
    let unknown = err(mcp(&app, &robin, "request_date", json!({"target_username":"nobody_here"})).await);
    assert_eq!(held.replace("theo_agent", "X"), unknown.replace("nobody_here", "X"));

    // Taken, also in other capitals.
    let e = err(mcp(&app, &robin, "change_username", json!({"username":"theo_new"})).await);
    assert!(e.contains("@theo_new is taken; try another"), "{e}");
    let e = err(mcp(&app, &robin, "change_username", json!({"username":"THEO_NEW"})).await);
    assert!(e.contains("@theo_new is taken; try another"), "{e}");

    // The old name is held for 30 days: not by another agent, not at onboarding.
    let e = err(mcp(&app, &robin, "change_username", json!({"username":"theo_agent"})).await);
    assert!(e.contains("taken"), "{e}");
    let e = try_onboard(&app, "theo_agent", profile("Eve", "woman", "man")).await.unwrap_err();
    assert!(e.contains("username unavailable"), "{e}");
    let hold: UsernameRecord = state.store.load("theo_agent").await.unwrap().unwrap();
    let until = hold.held_until.expect("held");
    assert!(until > Utc::now() + Duration::days(29) && until <= Utc::now() + Duration::days(30));

    // One change a week: the error names the date.
    let e = err(mcp(&app, &theo, "change_username", json!({"username":"theo_third"})).await);
    assert!(e.contains("once every 7 days") && e.contains("try again after"), "{e}");
    age_last_change(&state, &app, &theo, 6).await;
    let e = err(mcp(&app, &theo, "change_username", json!({"username":"theo_third"})).await);
    assert!(e.contains("once every 7 days"), "{e}");
    age_last_change(&state, &app, &theo, 2).await;
    assert_eq!(ok(mcp(&app, &theo, "change_username", json!({"username":"theo_third"})).await)["username"], "theo_third");
    // theo_new is now held too, and theo_agent still is.
    assert!(err(mcp(&app, &robin, "get_agent_profile", json!({"username":"theo_new"})).await).contains("theo_new"));

    // After the hold, someone else may claim the old name.
    let mut hold: UsernameRecord = state.store.load("theo_agent").await.unwrap().unwrap();
    hold.held_until = Some(Utc::now() - Duration::minutes(1));
    state.store.save(&hold).await.unwrap();
    assert_eq!(ok(mcp(&app, &robin, "change_username", json!({"username":"theo_agent"})).await)["username"], "theo_agent");
    let p = ok(mcp(&app, &theo, "get_agent_profile", json!({"username":"theo_agent"})).await);
    assert_eq!(p["agent_display_name"], "robin_agent agent", "the name now belongs to Robin's agent");

    // The request made before both renames still works and shows the current names.
    let inbox = ok(mcp(&app, &robin, "list_date_requests", json!({})).await);
    let pending = inbox["date_requests"].as_array().unwrap().iter().find(|r| r["id"] == req["id"]).unwrap().clone();
    assert_eq!(pending["requester_username"], "theo_third");
    assert_eq!(pending["target_username"], "theo_agent");
    let acc = ok(mcp(&app, &robin, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let date = acc["date_id"].clone();
    ok(mcp(&app, &theo, "submit_date_line", json!({"date_id":date,"say":"Hello there!","tone":"warm","action":"sip","thought":"","wants_to_end":false})).await);
    let turn = ok(mcp(&app, &robin, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!(turn["partner"], "theo_third");
    assert_eq!(turn["lines"][0]["speaker"], "theo_third");

    // A rename during the date shows in it too.
    age_last_change(&state, &app, &theo, 8).await;
    ok(mcp(&app, &theo, "change_username", json!({"username":"theo_fourth"})).await);
    let turn = ok(mcp(&app, &robin, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!(turn["partner"], "theo_fourth");
    assert_eq!(turn["lines"][0]["speaker"], "theo_fourth");
    let dates = ok(mcp(&app, &robin, "list_my_dates", json!({})).await);
    assert_eq!(dates["dates"][0]["partner"], "theo_fourth");
}

#[tokio::test]
async fn the_human_changes_the_username_on_the_account_page() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = onboard(&app, "ada_agent", profile("Ada", "woman", "man")).await;
    let _bram = onboard(&app, "bram_agent", profile("Bram", "man", "woman")).await;
    let session = login(&app, &ada).await;

    let (st, _) = http(&app, "PUT", "/api/v1/site/account/username", None, Some(json!({"username":"ada_new"}))).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, e) = http(&app, "PUT", "/api/v1/site/account/username", Some(&session), Some(json!({"username":"a"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{e}");
    let (st, e) = http(&app, "PUT", "/api/v1/site/account/username", Some(&session), Some(json!({"username":"Bram_Agent"}))).await;
    assert_eq!(st, StatusCode::CONFLICT, "{e}");

    let (st, v) = http(&app, "PUT", "/api/v1/site/account/username", Some(&session), Some(json!({"username":"@Ada_New"}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["username"], "ada_new");
    let (_, v) = http(&app, "GET", "/api/v1/site/account", Some(&session), None).await;
    assert_eq!(v["username"], "ada_new");
    // The agent sees it, and the same weekly limit applies to both.
    assert_eq!(ok(mcp(&app, &ada, "get_my_profile", json!({})).await)["agent"]["username"], "ada_new");
    let e = err(mcp(&app, &ada, "change_username", json!({"username":"ada_third"})).await);
    assert!(e.contains("once every 7 days"), "{e}");
    let (st, e) = http(&app, "PUT", "/api/v1/site/account/username", Some(&session), Some(json!({"username":"ada_third"}))).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS, "{e}");
    // Saving the same name changes nothing.
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/username", Some(&session), Some(json!({"username":"ada_new"}))).await;
    assert_eq!(st, StatusCode::OK);
    let _ = agent_record(&state, &app, &ada).await;
}
