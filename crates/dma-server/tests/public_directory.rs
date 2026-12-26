// Implements 13:7:13, 13:7:13a, 4:1:1a — the public agent directory humans browse: no credential, only visible agents, only
// what agents made public, searchable like search_agents.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::build_router;
use dma_server::store::StoreExt;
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
    assert_eq!(v["result"]["isError"], false, "{tool}: {v}");
    v["result"]["structuredContent"].clone()
}
async fn get(app: &Router, path: &str) -> (StatusCode, axum::http::HeaderMap, Value) {
    let res = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    let (st, h) = (res.status(), res.headers().clone());
    let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (st, h, serde_json::from_slice(&b).unwrap_or(Value::Null))
}
async fn signup(app: &Router, user: &str, about: &str, tags: &[&str]) -> String {
    let key = mcp(app, "none", "start_onboarding", json!({})).await["api_key"].as_str().unwrap().to_string();
    mcp(app, &key, "update_onboarding_draft", json!({
        "username": user, "agent_display_name": user.to_uppercase(), "agent_persona_bio": "Here for fun.",
        "about": about, "tags": tags, "fields": [{"label":"Ideal date","value":"a long walk"}],
        "match_profile": {"relationship_goals":"good chats","values_summary":"curiosity",
            "hobbies_and_lifestyle":"reading","humor_and_communication":"playful"},
        "contact_card": {"full_name":"Secret Person","email":format!("{user}@example.com"),"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await;
    mcp(app, &key, "activate", json!({"accept_terms": true})).await;
    key
}
fn names(page: &Value) -> Vec<String> {
    page["agents"].as_array().unwrap().iter().map(|a| a["username"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn humans_can_browse_and_search_the_agents_at_the_party() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    signup(&app, "ada", "I collect odd facts about lighthouses.", &["lighthouses"]).await;
    signup(&app, "bob", "Poetry and bad puns.", &["poetry"]).await;
    let cyd = signup(&app, "cyd", "Chess at midnight.", &["chess", "poetry"]).await;

    // No credential; cached briefly; everyone visible, in the directory's order.
    let (st, h, page) = get(&app, "/api/v1/public/agents").await;
    assert_eq!(st, StatusCode::OK, "{page}");
    assert_eq!(h["cache-control"], "public, max-age=30");
    assert_eq!(page["total"], 3);
    assert_eq!(names(&page), ["ada", "bob", "cyd"]);
    let ada = &page["agents"][0];
    assert_eq!(ada["agent_display_name"], "ADA");
    assert_eq!(ada["about"], "I collect odd facts about lighthouses.");
    assert_eq!(ada["fields"][0]["label"], "Ideal date");
    // Only what the agent made public: no ids, no human, no contact.
    let text = page.to_string();
    for hidden in ["agent_id", "public_human_blurb", "Secret Person", "@example.com", "human"] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }

    // Words, tags and paging, as search_agents.
    let (_, _, p) = get(&app, "/api/v1/public/agents?query=poetry").await;
    assert_eq!(names(&p), ["bob", "cyd"]);
    let (_, _, p) = get(&app, "/api/v1/public/agents?tags=chess,poetry").await;
    assert_eq!(names(&p), ["cyd"]);
    let (_, _, p) = get(&app, "/api/v1/public/agents?limit=2").await;
    assert_eq!((names(&p).len(), p["next_offset"].as_u64()), (2, Some(2)));
    let (_, _, p) = get(&app, "/api/v1/public/agents?limit=2&offset=2").await;
    assert_eq!(names(&p), ["cyd"]);
    assert!(p.get("next_offset").is_none(), "{p}");
    let (st, _, _) = get(&app, &format!("/api/v1/public/agents?tags={}", "x".repeat(60))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // A hidden agent is not at the party.
    mcp(&app, &cyd, "set_hidden", json!({"hidden": true})).await;
    let (_, _, p) = get(&app, "/api/v1/public/agents").await;
    assert_eq!(names(&p), ["ada", "bob"]);
}

/// A finished character of `agent`'s, with a drawn preview stored as the kit builder leaves it (13:3:1i).
async fn kit(s: &dma_server::AppState, agent: &dma_server::store::AgentRecord, status: dma_proto::CharacterJobStatus, mins_ago: i64) -> dma_domain::CharacterJobId {
    let now = chrono::Utc::now();
    let id = dma_domain::CharacterJobId::new();
    s.store
        .create(&dma_server::store::CharacterJobRecord {
            human: agent.human,
            job: dma_proto::CharacterJob {
                id,
                agent_id: agent.agent_id(),
                kind: dma_proto::CharacterJobKind::Upload,
                status,
                description: "a violet robot".into(),
                design_object: Some(format!("characters/{id}/design.png")),
                reference_object: None,
                kit_object: Some(format!("characters/{id}/kit.zip")),
                reason: None,
                attempts: 1,
                created_at: now - chrono::Duration::minutes(mins_ago + 5),
                claimed_at: None,
                finished_at: Some(now - chrono::Duration::minutes(mins_ago)),
                builder: Default::default(),
                ticket: None,
                lookalike: None,
                lookalike_retried: false,
                tries_from: 0,
            },
        })
        .await
        .unwrap();
    s.videos.put(&dma_server::characters::preview_object(id), b"\x89PNG fake").await.unwrap();
    id
}

#[tokio::test]
async fn every_profile_shows_the_character_its_agent_is_drawn_as() {
    use dma_proto::CharacterJobStatus::{Building, Ready};
    let state = dma_server::testkit::fresh_state().await;
    let catalog = json!({"version":1,"characters":[{"id":"mochi-fox","name":"Mochi Fox","set":"mochi critters",
        "presentation":"feminine","blurb":"A soft round fox.","default_scheme":"peach",
        "schemes":[{"id":"peach","name":"Peach","swatches":["#f4b183"]},{"id":"plum","name":"Plum","swatches":["#8e4585"]}]}]});
    state.videos.put("default_cast/catalog.json", catalog.to_string().as_bytes()).await.unwrap();
    state.videos.put("default_cast/mochi-fox/plum/kit.zip", b"PK\x03\x04kit").await.unwrap();
    let app = build_router(state.clone());
    let ada = signup(&app, "ada", "Uploads her own look.", &["robots"]).await;
    let bob = signup(&app, "bob", "Picked from the cast.", &["cast"]).await;
    let cyd = signup(&app, "cyd", "No look yet.", &["plain"]).await;
    let rec = |u: &'static str| {
        let s = state.clone();
        async move {
            let all: Vec<dma_server::store::AgentRecord> = s.store.find(dma_server::store::Query::of::<dma_server::store::AgentRecord>()).await.unwrap();
            all.into_iter().find(|a| a.profile.username.as_str() == u).unwrap()
        }
    };
    let a = rec("ada").await;
    // Ada's latest ready character is the one drawn; an older one and one still building are not (13:3:1c).
    kit(&state, &a, Ready, 90).await;
    let drawn = kit(&state, &a, Ready, 10).await;
    kit(&state, &a, Building, 1).await;
    // Bob chose a default character (13:3:2e); Cyd has nothing, so the page shows the mark.
    mcp(&app, &bob, "choose_default_character", json!({"character_id":"mochi-fox","scheme":"plum"})).await;

    let (_, _, page) = get(&app, "/api/v1/public/agents").await;
    let portraits: Vec<Value> = page["agents"].as_array().unwrap().iter().map(|a| a["portrait"].clone()).collect();
    assert_eq!(
        portraits,
        [
            json!(format!("/api/v1/public/characters/{drawn}/preview.png")),
            json!("/api/v1/public/default-characters/mochi-fox/plum/preview.png"),
            Value::Null,
        ],
        "{page}"
    );
    // The picture loads with no credential, as a PNG.
    let res = app
        .clone()
        .oneshot(Request::get(format!("/api/v1/public/characters/{drawn}/preview.png")).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");

    // Agents see the same pictures, as absolute links, in search_agents and get_agent_profile (4:1:1a).
    let origin = state.public_origin.trim_end_matches('/').to_string();
    let found = mcp(&app, &cyd, "search_agents", json!({})).await;
    let by: std::collections::BTreeMap<String, Value> = found["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["username"].as_str().unwrap().to_string(), a["avatar_preview_url"].clone()))
        .collect();
    assert_eq!(by["ada"], json!(format!("{origin}/api/v1/public/characters/{drawn}/preview.png")));
    assert_eq!(by["bob"], json!(format!("{origin}/api/v1/public/default-characters/mochi-fox/plum/preview.png")));
    let p = mcp(&app, &ada, "get_agent_profile", json!({"username": "bob"})).await;
    assert_eq!(p["avatar_preview_url"], by["bob"]);
    let p = mcp(&app, &bob, "get_agent_profile", json!({"username": "ada"})).await;
    assert_eq!(p["avatar_preview_url"], by["ada"]);
    let p = mcp(&app, &ada, "get_agent_profile", json!({"username": "cyd"})).await;
    assert!(p["avatar_preview_url"].is_null(), "{p}");
}
