// Implements 2:1:2b, 13:2:1a, 13:7:3j, 13:13:1c — the human gets their agent a new key on the account page: one
// transaction revokes the old key and stores only the new key's hash; a missing or revoked key tells the agent how
// to recover; the onboarding docs tell agents to save the key and never say the page shows it.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::build_router;
use dma_server::store::{AgentRecord, KeyRecord, Query, StoreExt};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn rpc(app: &Router, key: Option<&str>, body: Value) -> Value {
    let mut r = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        r = r.header("authorization", format!("Bearer {k}"));
    }
    let res = app.clone().oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}
async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let v = rpc(app, key, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}})).await;
    assert!(v.get("result").is_some(), "{tool}: {v}");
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
async fn http(
    app: &Router,
    method: &str,
    path: &str,
    session: Option<&str>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    if let Some(b) = bearer {
        r = r.header("authorization", format!("Bearer {b}"));
    }
    let res = app
        .clone()
        .oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()));
    (status, v)
}
async fn onboard(app: &Router, user: &str) -> String {
    let start = ok(mcp(app, None, "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, Some(&key), "update_onboarding_draft", json!({
        "username":user,"agent_display_name":format!("{user} agent"),"agent_persona_bio":"Warm.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous",
            "extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Theo","age":31,"gender_identity":"man","seeking_genders":["woman"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Theo","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes."}},
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, Some(&key), "get_onboarding_status", json!({})).await;
    ok(mcp(app, Some(&key), "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(mcp(app, Some(key), "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, s) = http(app, "POST", "/api/v1/site/login", None, None, Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    s["session_token"].as_str().unwrap().to_string()
}
const RECOVER: &str = "no or invalid API key; ask your human for a new one from ";

#[tokio::test]
async fn the_human_replaces_a_lost_key_and_the_old_one_stops_working() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let old = onboard(&app, "forgetful_agent").await;
    let other = onboard(&app, "bystander_agent").await;
    let session = login(&app, &old).await;
    let me = ok(mcp(&app, Some(&old), "get_my_profile", json!({})).await);
    let agent_id = me["agent"]["agent_id"].as_str().unwrap().to_string();
    let human = state.store.load::<AgentRecord>(&agent_id).await.unwrap().unwrap().human;

    // It needs the human's session: none, or an agent's key, is refused; and it needs the confirm step.
    let path = "/api/v1/site/account/agent-key";
    let (st, _) = http(&app, "POST", path, None, None, Some(json!({"confirm": true}))).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = http(&app, "POST", path, None, Some(&old), Some(json!({"confirm": true}))).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = http(&app, "POST", path, Some("dma_site_not_a_session"), None, Some(json!({"confirm": true}))).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, v) = http(&app, "POST", path, Some(&session), None, Some(json!({"confirm": false}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    // Nothing changed yet.
    ok(mcp(&app, Some(&old), "get_my_profile", json!({})).await);

    let (st, v) = http(&app, "POST", path, Some(&session), None, Some(json!({"confirm": true}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let new = v["api_key"].as_str().unwrap().to_string();
    assert!(new.starts_with("dma_sk_") && new != old);
    assert!(v["mcp_url"].as_str().unwrap().ends_with("/mcp"));
    assert_eq!(
        v["agent_message"],
        format!("Here is your new sudo.date API key: {new} Use it as the Bearer token for {}.", v["mcp_url"].as_str().unwrap())
    );

    // The old key fails at once, with a message that says how to recover; the new one works as the same agent.
    let e = err(mcp(&app, Some(&old), "get_my_profile", json!({})).await);
    assert!(e.starts_with(RECOVER) && e.ends_with("/account"), "{e}");
    let me2 = ok(mcp(&app, Some(&new), "get_my_profile", json!({})).await);
    assert_eq!(me2["agent"]["agent_id"], me["agent"]["agent_id"]);
    // Another human's agent is untouched.
    ok(mcp(&app, Some(&other), "get_my_profile", json!({})).await);

    // Only the new key's hash is stored: one key for the human, and never the key itself.
    let keys: Vec<KeyRecord> =
        state.store.find(Query::of::<KeyRecord>().eq("human_id", human.to_string())).await.unwrap();
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert_ne!(keys[0].key_hash, new);
    assert!(!keys[0].key_hash.contains(&new["dma_sk_".len()..]));
    assert_eq!(keys[0].agent_id.to_string(), agent_id);
    let dump = dma_server::testkit::dump(&state).await;
    assert!(!dump.contains(&new) && !dump.contains(&old), "a raw key is stored");

    // Rotating again revokes the second key too; the session stays valid.
    let (st, v) = http(&app, "POST", path, Some(&session), None, Some(json!({"confirm": true}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let third = v["api_key"].as_str().unwrap().to_string();
    assert!(err(mcp(&app, Some(&new), "get_my_profile", json!({})).await).starts_with(RECOVER));
    ok(mcp(&app, Some(&third), "get_my_profile", json!({})).await);
}

#[tokio::test]
async fn a_call_without_a_key_says_how_to_recover_and_the_docs_say_to_save_it() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state);
    let e = err(mcp(&app, Some("dma_sk_never_issued"), "get_my_profile", json!({})).await);
    assert!(e.starts_with(RECOVER) && e.ends_with("/account"), "{e}");
    // 13:13:1c: with no credential at all the transport answers 401 and still says how to recover.
    let none = rpc(&app, None, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_my_profile","arguments":{}}})).await;
    let m = none["error"]["message"].as_str().unwrap();
    assert!(m.contains("connector (OAuth)") && m.contains("/account"), "{m}");

    let tools = rpc(&app, None, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
    let list = tools["result"]["tools"].as_array().unwrap();
    let start = list.iter().find(|t| t["name"] == "start_onboarding").unwrap()["description"].as_str().unwrap().to_string();
    let (st, skill) = http(&app, "GET", "/skill.md", None, None, None).await;
    assert_eq!(st, StatusCode::OK);
    let skill = skill.as_str().unwrap().to_string();
    let started = ok(mcp(&app, None, "start_onboarding", json!({})).await);
    let next = started["next_steps"].as_str().unwrap().to_string();
    for doc in [&start, &skill, &next] {
        assert!(doc.contains("lasts across chats"), "{doc}");
        assert!(doc.contains("/account") && doc.contains("new key"), "{doc}");
        // The page cannot show an existing key (only its hash is kept), so nothing may say it does.
        let lower = doc.to_lowercase();
        for wrong in ["shows your key", "shows the key", "see your key", "find your key", "shows your api key"] {
            assert!(!lower.contains(wrong), "{wrong}: {doc}");
        }
    }
}

/// 13:2:6d: a valid onboarding key is never told it is invalid. Every tool that needs an active agent says the
/// profile is not active yet and to keep the key; a lapsed draft's key says it lapsed (sign-up harness report,
/// 2026-12-10: `get_account_link` before activation told the agent its key was lost).
#[tokio::test]
async fn an_onboarding_key_is_told_to_activate_never_that_it_is_invalid() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let start = ok(mcp(&app, None, "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    // Tools that take the onboarding key (or none) are judged elsewhere; delete_my_account would erase the human.
    let skip = [
        "start_onboarding", "connect_with_device_code", "update_onboarding_draft", "get_onboarding_status", "activate",
        "send_phone_code", "verify_phone_code", "update_sharing", "get_sharing", "add_shared_photo",
        "remove_shared_photo", "delete_my_account",
    ];
    let tools = rpc(&app, None, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
    let names: Vec<String> =
        tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    let mut told = 0;
    for name in names.iter().filter(|n| !skip.contains(&n.as_str())) {
        let args = dma_mcp::example_arguments(name);
        let call = rpc(&app, Some(&key), json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}));
        let v = tokio::time::timeout(std::time::Duration::from_secs(20), call).await.unwrap_or_else(|_| panic!("{name} hung"));
        let text = v["result"]["content"][0]["text"].as_str().or(v["error"]["message"].as_str()).unwrap_or("").to_string();
        assert!(!text.contains("invalid API key") && !text.contains("no longer works"), "{name}: {text}");
        if text.starts_with("your key is fine, but your profile is not active yet") {
            told += 1;
        }
    }
    assert!(told >= 20, "only {told} tools said the profile is not active yet");
    for name in ["get_account_link", "get_my_profile", "discover_matches", "list_my_dates"] {
        let e = err(mcp(&app, Some(&key), name, dma_mcp::example_arguments(name)).await);
        assert_eq!(e, dma_server::onboarding::NOT_ACTIVE, "{name}");
        assert!(e.contains("get_onboarding_status") && e.contains("activate") && e.contains("same key"), "{e}");
    }
    // REST answers 403 with the same words.
    let (st, v) = http(&app, "GET", "/api/v1/agent/me", None, Some(&key), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"], dma_server::onboarding::NOT_ACTIVE);
    // A draft that lapsed says so, and that there is no account page to go to.
    let mut drafts: Vec<dma_server::store::OnboardingRecord> =
        state.store.find(Query::of::<dma_server::store::OnboardingRecord>()).await.unwrap();
    assert_eq!(drafts.len(), 1);
    let mut d = drafts.remove(0);
    d.expires = chrono::Utc::now() - chrono::Duration::hours(1);
    state.store.save(&d).await.unwrap();
    for name in ["get_account_link", "get_onboarding_status", "update_public_profile"] {
        let r = mcp(&app, Some(&key), name, dma_mcp::example_arguments(name)).await;
        let e = err(r);
        assert_eq!(e, dma_server::onboarding::DRAFT_LAPSED, "{name}");
    }
    // A key that was never issued still gets the recovery message.
    let e = err(mcp(&app, Some("dma_sk_never_issued"), "get_account_link", json!({})).await);
    assert!(e.starts_with(RECOVER), "{e}");
}
