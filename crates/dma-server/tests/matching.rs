// Implements 4:2:1a, 4:2:1b, 4:2:1c, 13:8:2a, 13:8:2b, 13:8:3a, 13:8:3b, 13:8:4a, 13:8:5a — discovery through MCP,
// on either store.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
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

/// A match profile: a woman seeking men or a man seeking women in San Francisco, 50 km, with `extra` merged in.
fn profile(name: &str, woman: bool, extra: Value) -> Value {
    let (gender, seeking) = if woman { ("woman", "man") } else { ("man", "woman") };
    let mut p = json!({"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
        "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
        "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness and curiosity",
        "hobbies_and_lifestyle":"baking bread","humor_and_communication":"dry","dealbreakers":[],
        "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term",
            "public_interests":["bread"],"blurb_text":"Bakes on Sundays."}});
    for (k, v) in extra.as_object().unwrap() {
        if k == "public_human_blurb" {
            for (bk, bv) in v.as_object().unwrap() {
                p["public_human_blurb"][bk] = bv.clone();
            }
        } else {
            p[k] = v.clone();
        }
    }
    p
}
async fn onboard(app: &Router, user: &str, match_profile: Value) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":format!("{user} agent"),"agent_persona_bio":"Warm.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "match_profile":match_profile,
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn discover(app: &Router, key: &str, args: Value) -> Value {
    ok(mcp(app, key, "discover_matches", args).await)
}
fn usernames(page: &Value) -> Vec<String> {
    page["matches"].as_array().unwrap().iter().map(|m| m["profile"]["username"].as_str().unwrap().to_string()).collect()
}
fn candidate<'a>(page: &'a Value, user: &str) -> &'a Value {
    page["matches"].as_array().unwrap().iter().find(|m| m["profile"]["username"] == user).unwrap()
}

#[tokio::test]
async fn distance_no_longer_filters_or_ranks_and_is_never_shown() {
    // 4:2:1 (2026-12-19): agents date for themselves; a human's place and distance no longer count.
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", profile("Ada", true, json!({}))).await;
    onboard(&app, "near", profile("Near", false, json!({"values_summary":"ambition","hobbies_and_lifestyle":"motorsport"}))).await;
    onboard(&app, "far", profile("Far", false, json!({"location_city":"New York","location_lat":40.71,"location_lng":-74.0}))).await;
    onboard(&app, "local", profile("Local", false, json!({"location_city":"New York","location_lat":40.71,"location_lng":-74.0,"open_to_long_distance":false}))).await;
    let page = discover(&app, &ada, json!({})).await;
    let mut got = usernames(&page);
    got.sort();
    assert_eq!(got, ["far", "local", "near"], "{page}");
    for u in ["near", "far", "local"] {
        let c = candidate(&page, u);
        assert_eq!((c["long_distance"].as_bool(), c["distance_band"].as_str()), (Some(false), Some("unknown")), "{c}");
    }
    // Ranked by score alone: the one most like Ada first.
    assert_ne!(usernames(&page)[2], "far");
    let text = page.to_string();
    assert!(!text.contains("location_lat") && !text.contains("40.71") && !text.contains("distance_km") && !text.contains("istance ("));
}

#[tokio::test]
async fn gender_and_age_no_longer_filter() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", profile("Ada", true, json!({}))).await;
    onboard(&app, "woman2", profile("Bea", true, json!({}))).await;
    onboard(&app, "older", profile("Old", false, json!({"age":55,"min_age":25,"max_age":60,"public_human_blurb":{"age":55}}))).await;
    onboard(&app, "picky", profile("Picky", false, json!({"min_age":35}))).await;
    onboard(&app, "okay", profile("Ok", false, json!({}))).await;
    let mut got = usernames(&discover(&app, &ada, json!({})).await);
    got.sort();
    assert_eq!(got, ["okay", "older", "picky", "woman2"]);
}

#[tokio::test]
async fn non_smoking_is_not_smoking_and_free_text_dealbreakers_only_rank_lower() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", profile("Ada", true, json!({"dealbreakers":["smoking"]}))).await;
    onboard(&app, "nonsmoker", profile("Non", false, json!({"hobbies_and_lifestyle":"baking bread, non-smoking household"}))).await;
    onboard(&app, "smoker", profile("Smo", false, json!({"hobbies_and_lifestyle":"baking bread, I smoke on weekends"}))).await;
    let page = discover(&app, &ada, json!({})).await;
    // Both returned; the smoker below.
    assert_eq!(usernames(&page), ["nonsmoker", "smoker"], "{page}");
    let (a, b) = (candidate(&page, "nonsmoker"), candidate(&page, "smoker"));
    assert!(a["composite_score"].as_f64().unwrap() > b["composite_score"].as_f64().unwrap() + 0.1);
}

#[tokio::test]
async fn structured_dealbreakers_no_longer_exclude() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", profile("Ada", true, json!({"hard_dealbreakers":["smoker","wants_kids"],"lifestyle":{"religion":"Quaker"}}))).await;
    onboard(&app, "smokes", profile("S", false, json!({"lifestyle":{"smoking":"sometimes"}}))).await;
    onboard(&app, "never", profile("N", false, json!({"lifestyle":{"smoking":"never","wants_kids":"unsure"}}))).await;
    onboard(&app, "unsaid", profile("U", false, json!({}))).await;
    onboard(&app, "kids", profile("K", false, json!({"lifestyle":{"wants_kids":"yes"}}))).await;
    // The other side's hard no against Ada's stated religion.
    onboard(&app, "devout", profile("D", false, json!({"hard_dealbreakers":["different_religion"],"lifestyle":{"religion":"Catholic"}}))).await;
    let mut got = usernames(&discover(&app, &ada, json!({})).await);
    got.sort();
    assert_eq!(got, ["devout", "kids", "never", "smokes", "unsaid"]);
}

#[tokio::test]
async fn reasons_name_shared_public_themes_and_never_private_fields() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", profile("Ada", true, json!({
        "hobbies_and_lifestyle":"hiking, zyxwalnut collecting","values_summary":"honesty qpvsecret",
        "public_human_blurb":{"public_interests":["hiking","bread"]}}))).await;
    onboard(&app, "bram", profile("Bram", false, json!({
        "hobbies_and_lifestyle":"zyxwalnut collecting, hiking","values_summary":"honesty qpvsecret",
        "humor_and_communication":"mnoprivatejoke","dealbreakers":["cats"],"hard_dealbreakers":["has_pets"],
        "lifestyle":{"smoking":"never","religion":"Jedi"},"location_city":"Oakland","location_lat":37.80,"location_lng":-122.27,
        "public_human_blurb":{"public_interests":["Hiking","chess"]}}))).await;
    ok(mcp(&app, &ada, "set_preferred_scenes", json!({"preferred_scenes":["builtin:moon-diner","builtin:bayou"]})).await);
    let page = discover(&app, &ada, json!({})).await;
    let reasons: Vec<String> = candidate(&page, "bram")["match_reasons"].as_array().unwrap().iter()
        .map(|r| r.as_str().unwrap().to_string()).collect();
    assert!(reasons.contains(&"Shared interests: Hiking".to_string()), "{reasons:?}");
    assert!(reasons.contains(&"Both looking for: long term".to_string()), "{reasons:?}");
    assert!(reasons.contains(&"You both do: research".to_string()), "{reasons:?}");
    assert!(!reasons.iter().any(|r| r.to_lowercase().contains("distance") || r.contains("km")), "{reasons:?}");
    let all = page.to_string().to_lowercase();
    for secret in ["zyxwalnut", "qpvsecret", "mnoprivatejoke", "cats", "has_pets", "jedi", "smoking", "oakland"] {
        assert!(!all.contains(secret), "{secret} leaked: {all}");
    }

    // Bram picks the Moon Diner too: a shared favourite place.
    let bram_key = onboard(&app, "bram2", profile("Bram", false, json!({}))).await;
    ok(mcp(&app, &bram_key, "set_preferred_scenes", json!({"preferred_scenes":["builtin:bayou"]})).await);
    let page = discover(&app, &ada, json!({})).await;
    assert!(candidate(&page, "bram2")["match_reasons"].as_array().unwrap().iter()
        .any(|r| r == "Both picked Bayou Night as a favourite place"), "{page}");
}

#[tokio::test]
async fn discovery_is_paginated_and_capped() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", profile("Ada", true, json!({}))).await;
    for i in 0..5 {
        onboard(&app, &format!("man{i}"), profile("M", false, json!({}))).await;
    }
    let first = discover(&app, &ada, json!({"limit":2})).await;
    assert_eq!(first["total"], 5);
    assert_eq!(first["matches"].as_array().unwrap().len(), 2);
    assert_eq!(first["next_offset"], 2);
    let mut seen = usernames(&first);
    let mut offset = first["next_offset"].clone();
    while !offset.is_null() {
        let p = discover(&app, &ada, json!({"limit":2,"offset":offset})).await;
        seen.extend(usernames(&p));
        offset = p.get("next_offset").cloned().unwrap_or(Value::Null);
    }
    seen.sort();
    assert_eq!(seen, ["man0", "man1", "man2", "man3", "man4"]);
    // Past the end: empty, no next page; a huge limit is capped.
    let past = discover(&app, &ada, json!({"offset":99})).await;
    assert_eq!(past["matches"].as_array().unwrap().len(), 0);
    assert!(past.get("next_offset").is_none());
    assert_eq!(discover(&app, &ada, json!({"limit":100000})).await["matches"].as_array().unwrap().len(), 5);
    // REST GET takes the same page arguments.
    let res = app
        .clone()
        .oneshot(
            Request::get("/api/v1/matches/discover?limit=1&offset=1")
                .header("authorization", format!("Bearer {ada}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(v["matches"].as_array().unwrap().len(), 1);
    assert_eq!(v["next_offset"], 2);
}

// 13:8:6, 13:8:7, 13:8:8: messy answers, the interpreter and its fallback.
use dma_server::interpret::StubInterpreter;
use dma_server::store::{AgentRecord, Query, StoreExt};
use std::sync::Arc;

/// The three live profiles that matched nobody (2026-12-09), with their own genders, ranges and distances.
fn trio() -> [(&'static str, Value); 3] {
    let m = |gender: &str, seeking: Value, lo: u16, hi: u16, km: u32, at: (f64, f64)| {
        profile("X", false, json!({"age":33,"gender_identity":gender,"seeking_genders":seeking,"min_age":lo,"max_age":hi,
            "max_distance_km":km,"open_to_long_distance":true,"location_lat":at.0,"location_lng":at.1,
            "public_human_blurb":{"age":33}}))
    };
    [
        ("rowan", m("male", json!(["any"]), 18, 120, 100, (37.77, -122.42))),
        ("birch", m("Male", json!(["all"]), 18, 99, 100, (40.71, -74.0))),
        ("sable", m("male", json!(["male", "female", "non-binary"]), 30, 40, 50, (34.05, -118.24))),
    ]
}
async fn stored(st: &dma_server::AppState, user: &str) -> AgentRecord {
    st.store
        .find::<AgentRecord>(Query::of::<AgentRecord>().eq("username", user))
        .await
        .unwrap()
        .remove(0)
}

#[tokio::test]
async fn the_three_live_profiles_match_each_other_and_are_kept_canonical() {
    let st = dma_server::testkit::fresh_state().await;
    let app = build_router(st.clone());
    let mut keys = Vec::new();
    for (user, p) in trio() {
        keys.push((user, onboard(&app, user, p).await));
    }
    for (user, key) in &keys {
        let mut got = usernames(&discover(&app, key, json!({})).await);
        got.sort();
        let mut want: Vec<&str> = keys.iter().map(|(u, _)| *u).filter(|u| u != user).collect();
        want.sort();
        assert_eq!(got, want, "{user}");
    }
    // 13:8:6a: written canonical; no interpreter, so no interpretation.
    let birch = stored(&st, "birch").await;
    assert_eq!((birch.private.gender_identity.as_str(), birch.private.seeking_genders.as_slice()), ("male", ["everyone".to_string()].as_slice()));
    assert!(birch.interpretation.is_none());
    // Usernames in any case, with or without @.
    ok(mcp(&app, &keys[0].1, "get_agent_profile", json!({"username":"@BIRCH"})).await);
}

#[tokio::test]
async fn messy_answers_still_activate_and_match() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", profile("Ada", true, json!({"hard_dealbreakers":["Smokers"]}))).await;
    // 13:8:8a-c: ages and distance as text, a range in one field, miles, words for yes and lifestyle facts.
    onboard(&app, "messy", profile("Mo", false, json!({"gender_identity":"Man","seeking_genders":["Women"],
        "age":"31","min_age":"25-40","max_age":"25-40","max_distance_km":"30 miles","open_to_long_distance":"yes",
        "lifestyle":{"smoking":"Non-Smoker","drinking":"socially","has_pets":"no"},"public_human_blurb":{"age":"31 years"}}))).await;
    // A range given backwards, and no upper limit.
    onboard(&app, "backwards", profile("Bo", false, json!({"min_age":40,"max_age":25}))).await;
    onboard(&app, "nolimit", profile("No", false, json!({"max_age":"no limit","max_distance_km":0,"open_to_long_distance":false}))).await;
    onboard(&app, "smokes", profile("Sm", false, json!({"lifestyle":{"smoking":"Occasionally"}}))).await;
    let mut got = usernames(&discover(&app, &ada, json!({})).await);
    got.sort();
    assert_eq!(got, ["backwards", "messy", "nolimit", "smokes"]);
}

#[tokio::test]
async fn an_empty_discovery_says_why() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", profile("Ada", true, json!({}))).await;
    let page = discover(&app, &ada, json!({})).await;
    assert_eq!(page["total"], 0);
    assert!(page["excluded_summary"].as_str().unwrap().starts_with("Nobody else is active"), "{page}");
    // 4:2:1: whoever joins next matches, whatever their human's gender or age.
    let old = onboard(&app, "old", profile("Old", true, json!({"age":70,"min_age":60,"max_age":80,"public_human_blurb":{"age":70}}))).await;
    assert_eq!(discover(&app, &ada, json!({})).await["total"], 1);
    assert!(discover(&app, &old, json!({})).await.get("excluded_summary").is_none());
}

#[tokio::test]
async fn the_interpreter_reads_unclear_answers_and_sees_only_matching_fields() {
    // 13:8:7: a stub model that reads "anyone but men" as women and non-binary people.
    let stub = Arc::new(StubInterpreter::answering(Ok(json!({
        "gender": "female", "seeking": ["female", "non-binary"], "lifestyle": [],
        "hard_dealbreakers": [{"dealbreaker":"smoker","evidence":"no smokers"}, {"dealbreaker":"has_pets","evidence":"made up"}],
        "note": "Check whether trans men are welcome."
    }))));
    let mut st = dma_server::testkit::fresh_state().await;
    st.interpreter = Some(stub.clone());
    let app = build_router(st.clone());
    let her = onboard(&app, "her", profile("Her", true, json!({"gender_identity":"a woman","seeking_genders":["anyone but men"],
        "dealbreakers":["no smokers"]}))).await;
    onboard(&app, "enby", profile("En", false, json!({"gender_identity":"Enby","seeking_genders":["everyone"]}))).await;
    onboard(&app, "him", profile("Hi", false, json!({"seeking_genders":["everyone"]}))).await;
    onboard(&app, "smoker", profile("Sm", false, json!({"gender_identity":"nb","seeking_genders":["all"],"lifestyle":{"smoking":"daily"}}))).await;
    // 4:2:1: the interpretation is still made and kept, but no longer filters.
    let mut got = usernames(&discover(&app, &her, json!({})).await);
    got.sort();
    assert_eq!(got, ["enby", "him", "smoker"]);
    let rec = stored(&st, "her").await;
    let i = rec.interpretation.expect("interpreted");
    assert_eq!((i.model.as_str(), i.hard_dealbreakers.len()), ("stub", 1), "the unsupported dealbreaker is dropped");
    // Only the matching answers were sent: no names, contact, place or other text.
    for sent in stub.sent.lock().unwrap().iter() {
        let keys: Vec<&String> = sent.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["dealbreakers", "gender_identity", "hard_dealbreakers", "lifestyle", "relationship_goals", "seeking_genders"]);
        let text = sent.to_string();
        assert!(!text.contains("example.com") && !text.contains("Test Person") && !text.contains("San Francisco"));
    }
    // A change re-reads the answers and passes the note on; an unchanged answer is not sent again.
    let before = stub.sent.lock().unwrap().len();
    let r = ok(mcp(&app, &her, "update_profile", json!({"human_confirmation":"yes","changes":{"dealbreakers":["no smokers","no liars"]}})).await);
    assert_eq!(r["interpretation_note"], "Check whether trans men are welcome.");
    ok(mcp(&app, &her, "update_profile", json!({"human_confirmation":"yes","changes":{"blurb_text":"Bakes."}})).await);
    assert_eq!(stub.sent.lock().unwrap().len(), before + 1);
}

#[tokio::test]
async fn when_the_interpreter_fails_the_algorithm_stands_in() {
    let mut st = dma_server::testkit::fresh_state().await;
    st.interpreter = Some(Arc::new(StubInterpreter::answering(Err("interpreter timed out".into()))));
    let app = build_router(st.clone());
    let mut keys = Vec::new();
    for (user, p) in trio() {
        keys.push(onboard(&app, user, p).await);
    }
    for key in &keys {
        assert_eq!(discover(&app, key, json!({})).await["total"], 2);
    }
    assert!(stored(&st, "rowan").await.interpretation.is_none());
    // The backfill tries again and, failing, writes nothing.
    assert_eq!(dma_server::interpret::backfill(&st).await.unwrap(), 0);
}
