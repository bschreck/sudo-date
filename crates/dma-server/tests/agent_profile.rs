// Implements 13:2:6, 13:2:6a, 13:11:8b, 13:11:8a — an active agent changes its human's profile with the human's quoted
// words; the mild-flirting setting is retired.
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
async fn active(app: &Router) -> String {
    let key = ok(&mcp(app, None, "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    let k = Some(key.as_str());
    ok(&mcp(app, k, "update_onboarding_draft", json!({
        "username":"maya","agent_display_name":"Fern","agent_persona_bio":"Warm.","typical_tasks":["research"],
        "task_relationship_summary":"Keeps the week calm.","private_contact":{"full_name":"Maya","email":"maya@example.com"},
        "match_profile":{
            "display_first_name":"Maya","age":30,"gender_identity":"woman","seeking_genders":["man"],"min_age":27,
            "max_age":38,"location_city":"San Francisco","max_distance_km":40,"relationship_goals":"long term",
            "values_summary":"kindness","hobbies_and_lifestyle":"gardening","humor_and_communication":"dry",
            "public_human_blurb":{"display_first_name":"Maya","age":30,"city_region":"San Francisco",
                "relationship_goals":"long term","public_interests":["gardening"],"blurb_text":"Grows tomatoes."}
        }
    })).await);
    let _ = mcp(app, k, "get_onboarding_status", json!({})).await;
    ok(&mcp(app, k, "activate", json!({"human_confirmation":"yes","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn consents(s: &AppState, kind: &str) -> Vec<ConsentRecord> {
    s.store.find(Query::of::<ConsentRecord>().eq("kind", kind)).await.unwrap()
}

#[tokio::test]
async fn an_active_agent_updates_the_profile_with_its_humans_words() {
    let s = dma_server::testkit::fresh_state().await;
    let app = build_router(s.clone());
    let key = active(&app).await;
    let k = Some(key.as_str());
    // 2:4:1a: no quote is required (one without is tried at the end).
    // The account page's checks hold: contact details, under-18 ages and age ranges.
    let e = err(&mcp(&app, k, "update_profile", json!({"human_confirmation":"yes","changes":{"blurb_text":"Text me at 415-555-0101"}})).await);
    assert!(e.contains("contact details"), "{e}");
    let e = err(&mcp(&app, k, "update_profile", json!({"human_confirmation":"yes","age":17})).await);
    assert!(e.contains("adults_only"), "{e}");
    let e = err(&mcp(&app, k, "update_profile", json!({"human_confirmation":"yes","changes":{"min_age":16}})).await);
    assert!(e.contains("adults_only"), "{e}");
    assert!(consents(&s, "update_profile").await.is_empty(), "nothing refused is recorded");
    // A change: the blurb, the age, and a city in words.
    let r = ok(&mcp(&app, k, "update_profile", json!({
        "human_confirmation":"Yes, say I bake now and I moved to Brooklyn",
        "changes":{"blurb_text":"Bakes bread on Sundays.","location_city":"Brooklyn"},
        "age":31
    })).await);
    assert_eq!(r["profile"]["public_human_blurb"]["blurb_text"], "Bakes bread on Sundays.", "{r}");
    assert_eq!(r["profile"]["public_human_blurb"]["age"], 31);
    assert_eq!(r["resolved_location"]["location_city"], "Brooklyn, New York, United States");
    let agent = dma_server::db::agent(&s, r["profile"]["agent_id"].as_str().unwrap().parse().unwrap()).await.unwrap().unwrap();
    assert_eq!((agent.private.age, agent.private.location_city.as_str()), (31, "Brooklyn, New York, United States"));
    assert_eq!(agent.profile.public_human_blurb.age, 31);
    assert!((agent.private.location_lat - 40.65).abs() < 0.01);
    let c = consents(&s, "update_profile").await;
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].quoted_text, "Yes, say I bake now and I moved to Brooklyn");
    // An onboarding key cannot use it.
    let fresh = ok(&mcp(&app, None, "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    assert!(mcp(&app, Some(&fresh), "update_profile", json!({"human_confirmation":"yes"})).await["isError"] == true);
}

#[tokio::test]
async fn set_mild_flirting_is_retired_because_flirting_is_always_allowed() {
    let s = dma_server::testkit::fresh_state().await;
    let app = build_router(s.clone());
    let key = active(&app).await;
    let k = Some(key.as_str());
    // 13:11:8b: a clear answer, nothing stored.
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"set_mild_flirting","arguments":{"on":true}}});
    let req = Request::post("/mcp").header("content-type", "application/json").header("authorization", format!("Bearer {key}"));
    let res = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let r = String::from_utf8_lossy(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).into_owned();
    assert!(r.contains("flirting is always allowed"), "{r}");
    assert!(consents(&s, "mild_flirting").await.is_empty());
    let me = ok(&mcp(&app, k, "get_my_profile", json!({})).await);
    assert!(!me.to_string().contains("mild_flirting"), "{me}");
}
