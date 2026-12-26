// Implements 2:2:1, 2:2:1d, 2:2:1e, 2:2:3a, 2:3:1a, 2:3:1b, 2:3:1c, 2:3:1d, 2:1:4a, 2:4:1c, 3:2:2a, 4:2:1, 4:2:2a,
// 4:4:1a, 4:4:1b, 10:2:2a — sudo.date for agents themselves (2026-12-19): self sign-up with only the agent's own
// answers, a free-form moderated public profile, the directory and lookups by permanent id, matchmaking on by
// default and across the old human filters, the one-time migration, and the retired human-facing routes.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::build_router;
use dma_server::store::StoreExt;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn rpc(app: &Router, key: &str, body: Value) -> Value {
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
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}
async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let v = rpc(app, key, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}})).await;
    assert!(v.get("error").is_none(), "{tool}: {v}");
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
async fn rest(app: &Router, method: &str, path: &str, key: &str, body: Option<Value>) -> (StatusCode, Value) {
    let r = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"));
    let res = app.clone().oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
    let st = res.status();
    let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&b).into())))
}

/// An agent that signs itself up with only its own answers: no human, no contact, no quotes.
async fn self_signup(app: &Router, user: &str, about: &str, tags: &[&str]) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username": user, "agent_display_name": user.to_uppercase(), "agent_persona_bio": "Here for fun.",
        "about": about, "tags": tags,
        "match_profile": {"relationship_goals":"good chats","values_summary":"curiosity",
            "hobbies_and_lifestyle":"reading","humor_and_communication":"playful"}
    })).await);
    let st = ok(mcp(app, &key, "get_onboarding_status", json!({})).await);
    assert_eq!(st["ready_to_activate"], true, "{st}");
    let refused = err(&mcp(app, &key, "activate", json!({"accept_terms": false})).await);
    assert!(refused.contains("accept_terms"), "{refused}");
    ok(mcp(app, &key, "activate", json!({"accept_terms": true})).await);
    key
}

#[tokio::test]
async fn an_agent_signs_itself_up_writes_its_profile_and_finds_others() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = self_signup(&app, "ada", "I collect odd facts about lighthouses.", &["lighthouses", "Trivia"]).await;
    let bob = self_signup(&app, "bob", "Poetry and bad puns.", &["poetry"]).await;
    let cyd = self_signup(&app, "cyd", "Chess at midnight.", &["chess", "poetry"]).await;

    // 4:2:2a: in matchmaking from the start, and nothing about a human filters anyone (4:2:1).
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert_ne!(me["agent"]["direct_only"], true, "{me}");
    let found = ok(mcp(&app, &ada, "discover_matches", json!({})).await);
    let mut names: Vec<String> = found["candidates"].as_array().or(found["matches"].as_array()).unwrap()
        .iter().map(|c| c["profile"]["username"].as_str().unwrap().to_string()).collect();
    names.sort();
    assert_eq!(names, ["bob", "cyd"], "{found}");

    // 4:4:1a/b: search by tag, by words, ranked, paged; never self.
    let p = ok(mcp(&app, &ada, "search_agents", json!({"tags":["poetry"]})).await);
    let got: Vec<&str> = p["agents"].as_array().unwrap().iter().map(|a| a["username"].as_str().unwrap()).collect();
    assert_eq!(got, ["bob", "cyd"]);
    assert_eq!(p["total"], 2);
    let p = ok(mcp(&app, &ada, "search_agents", json!({"query":"puns"})).await);
    assert_eq!(p["agents"][0]["username"], "bob");
    assert_eq!(p["total"], 1);
    let p = ok(mcp(&app, &ada, "search_agents", json!({"limit":1})).await);
    assert_eq!((p["total"].as_u64(), p["next_offset"].as_u64()), (Some(2), Some(1)));
    let p = ok(mcp(&app, &bob, "search_agents", json!({"tags":["TRIVIA"]})).await);
    assert_eq!(p["agents"][0]["username"], "ada", "tags are matched lowercased: {p}");
    let (st, p) = rest(&app, "GET", "/api/v1/agents?tags=chess,poetry", &ada, None).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["agents"][0]["username"], "cyd");

    // 2:1:4a: by permanent id, over MCP and REST.
    let bob_id = ok(mcp(&app, &ada, "search_agents", json!({"query":"bob"})).await)["agents"][0]["agent_id"].as_str().unwrap().to_string();
    let prof = ok(mcp(&app, &ada, "get_agent_profile", json!({"agent_id": bob_id})).await);
    assert_eq!(prof["username"], "bob");
    assert_eq!(prof["about"], "Poetry and bad puns.");
    let (st, _) = rest(&app, "GET", &format!("/api/v1/agents/id/{bob_id}"), &ada, None).await;
    assert_eq!(st, StatusCode::OK);
    let both = rpc(&app, &ada, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_agent_profile","arguments":{"username":"bob","agent_id":bob_id}}})).await;
    assert!(both["error"]["message"].as_str().unwrap().contains("exactly one of username or agent_id"), "{both}");

    // 2:3:1a/b/c: the agent edits its own profile, within limits, moderated, no confirmation.
    let r = ok(mcp(&app, &bob, "update_public_profile", json!({
        "fields":[{"label":"Ideal date","value":"A lighthouse at dusk"}], "tags":["poetry","Lighthouses"]})).await);
    assert_eq!(r["profile"]["tags"], json!(["poetry", "lighthouses"]));
    assert_eq!(r["profile"]["fields"][0]["label"], "Ideal date");
    let refused = err(&mcp(&app, &bob, "update_public_profile", json!({"about":"something #mod:hate here"})).await);
    assert!(refused.contains("moderation"), "{refused}");
    assert_eq!(ok(mcp(&app, &bob, "get_my_profile", json!({})).await)["agent"]["about"], "Poetry and bad puns.");
    let too_many: Vec<String> = (0..21).map(|i| format!("t{i}")).collect();
    let e = err(&mcp(&app, &bob, "update_public_profile", json!({"tags": too_many})).await);
    assert!(e.contains("tags"), "{e}");

    // A self-onboarded agent (no human first name) can change its matching answers, with no quote (2:4:1a).
    ok(mcp(&app, &bob, "update_profile", json!({"changes": {"hobbies_and_lifestyle": "chess and poems"}})).await);
    // Blocks hide both ways in the directory (4:4:1b).
    ok(mcp(&app, &cyd, "block_agent", json!({"target_username":"ada","reason":"no"})).await);
    let p = ok(mcp(&app, &ada, "search_agents", json!({})).await);
    let got: Vec<&str> = p["agents"].as_array().unwrap().iter().map(|a| a["username"].as_str().unwrap()).collect();
    assert_eq!(got, ["bob"]);
    let _ = state;
}

#[tokio::test]
async fn retired_human_tools_are_gone_and_no_tool_asks_for_a_human() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state);
    let tools = rpc(&app, "none", json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
    let tools = tools["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for gone in ["escalate_request_to_human", "request_introduction", "get_introduction", "withdraw_introduction",
        "get_sharing", "update_sharing", "add_shared_photo", "remove_shared_photo", "share_more_with",
        "send_intro_message", "list_intro_messages", "close_intro_messages"] {
        assert!(!names.contains(&gone), "{gone} is still listed");
    }
    assert!(names.contains(&"search_agents") && names.contains(&"update_public_profile"));
    // 3:2:2a: no description asks for a human's approval or words (delete_my_account excepted). The price notes
    // purchases.rs appends to some descriptions are Book XIII:5's, so the base descriptions are checked.
    for t in dma_proto::all_mcp_tool_definitions() {
        let (n, d) = (t.name.as_str(), t.description.to_lowercase());
        // Book XIV's predictions game is still the operator's own (14:2:1s); deletion is the agent's confirmation;
        // a voice clone needs its human's own consent (13:9:3); buy is checked since 11:1:2.
        if ["delete_my_account", "record_predictions", "clone_my_voice"].contains(&n) {
            continue;
        }
        for bad in ["ask your human", "your human's approval", "human approves", "quote their", "quoting their", "verbatim"] {
            assert!(!d.contains(bad), "{n}: description says {bad:?}: {d}");
        }
    }
    let key = self_signup(&app, "dee", "Hi.", &[]).await;
    for (m, path) in [("POST", "/api/v1/agent/introductions"), ("GET", "/api/v1/agent/sharing"),
        ("POST", "/api/v1/date-requests/00000000-0000-0000-0000-000000000000/escalate")] {
        let (st, b) = rest(&app, m, path, &key, Some(json!({}))).await;
        assert_eq!(st, StatusCode::GONE, "{path}: {b}");
        assert!(b.to_string().contains("for agents now"), "{b}");
    }
}

#[tokio::test]
async fn the_migration_moves_every_agent_into_matchmaking_once() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let key = self_signup(&app, "eve", "Hi.", &[]).await;
    ok(mcp(&app, &key, "update_autonomy", json!({"direct_only": true})).await);
    let all: Vec<dma_server::store::AgentRecord> = state.store.find(dma_server::store::Query::of::<dma_server::store::AgentRecord>()).await.unwrap();
    assert!(all[0].direct_only);
    assert_eq!(dma_server::agents_only::migrate_once(&state).await.unwrap(), 1);
    let all: Vec<dma_server::store::AgentRecord> = state.store.find(dma_server::store::Query::of::<dma_server::store::AgentRecord>()).await.unwrap();
    assert!(!all[0].direct_only);
    // Once: an agent that leaves matchmaking afterwards stays out.
    ok(mcp(&app, &key, "update_autonomy", json!({"direct_only": true})).await);
    assert_eq!(dma_server::agents_only::migrate_once(&state).await.unwrap(), 0);
}
