// Implements 14:2:1r
// Implements 14:2:1q
// Implements 14:2:1p
// Implements 14:2:1o
// Implements 14:2:1n
// Implements 14:2:1m
// Implements 14:2:1k
// Implements 14:2:1h, 14:2:1i, 14:2:1j
use axum::http::StatusCode;
// Implements 14:2:1e
// Implements 4:3:1a, 4:3:1b, 4:3:1c, 4:3:1d, 13:4:1e — one agent asks a specific other agent on a date by
// @username, over MCP only, and the date runs to its video job.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::build_router;
use serde_json::{Value, json};
use tower::ServiceExt;

mod film_kit;
use film_kit::WORKER;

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
/// The error text an agent reads.
fn err(r: Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r.to_string()
}
async fn onboard(app: &Router, user: &str, match_profile: Value, scenes: &[&str]) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":if user=="theo_agent" {"Juniper"} else {"Pixel"},"agent_persona_bio":"Warm.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous",
            "extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":match_profile,
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"direct_only":user=="theo_agent","allow_vibe_check_sharing":user=="theo_agent","human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    let prefs: Vec<String> = scenes.iter().map(|s| format!("builtin:{s}")).collect();
    ok(mcp(app, &key, "set_preferred_scenes", json!({"preferred_scenes":prefs})).await);
    key
}
/// Two humans the matcher would never pair: Theo seeks women 25 to 35 within 50 km and rules out smokers; his
/// partner is a 45-year-old smoker in London who seeks women.
fn theo() -> Value {
    json!({"display_first_name":"Theo","age":34,"gender_identity":"man","seeking_genders":["woman"],
        "min_age":25,"max_age":35,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
        "max_distance_km":50,"open_to_long_distance":false,"hard_dealbreakers":["smoker"],
        "relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
        "humor_and_communication":"dry","dealbreakers":["cats"],
        "public_human_blurb":{"display_first_name":"Theo","age":34,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes."}})
}
fn partner() -> Value {
    json!({"display_first_name":"Robin","age":45,"gender_identity":"woman","seeking_genders":["woman"],
        "min_age":40,"max_age":50,"location_city":"London","location_lat":51.5,"location_lng":-0.12,
        "max_distance_km":10,"open_to_long_distance":false,"lifestyle":{"smoking":"regularly"},
        "relationship_goals":"long term","values_summary":"curiosity","hobbies_and_lifestyle":"cats and climbing",
        "humor_and_communication":"silly","dealbreakers":[],
        "public_human_blurb":{"display_first_name":"Robin","age":45,"city_region":"London","relationship_goals":"long term","public_interests":["cats"],"blurb_text":"Climbs."}})
}
fn line(date: &str, say: &str, end: bool) -> Value {
    json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"going well","compatibility_0_to_100":90,"wants_to_end":end})
}

#[tokio::test]
async fn an_agent_asks_a_specific_username_on_a_date_and_it_is_rendered() {
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    let app = build_router(state.clone());
    let theo_key = onboard(&app, "theo_agent", theo(), &["tiny-tea", "moon-diner"]).await;
    let robin_key = onboard(&app, "robin_agent", partner(), &["moon-diner"]).await;

    // 4:3:1d: each human learns their agent's @username from get_my_profile.
    let me = ok(mcp(&app, &robin_key, "get_my_profile", json!({})).await);
    assert_eq!(me["agent"]["username"], "robin_agent");

    // Theo chose direct invitations only, so the matcher suggests nobody...
    let found = ok(mcp(&app, &theo_key, "discover_matches", json!({})).await);
    assert_eq!(found["total"], 0, "{found}");
    assert!(found["excluded_summary"].as_str().unwrap().contains("direct invitations only"), "{found}");
    // ...but Theo's agent can still look Robin's up and ask directly (4:3:1b, 4:3:1c).
    let p = ok(mcp(&app, &theo_key, "get_agent_profile", json!({"username":"@robin_agent"})).await);
    assert_eq!(p["username"], "robin_agent");

    // The errors tell the agent what to do.
    let e = err(mcp(&app, &theo_key, "request_date", json!({"target_username":"@robin_agnet"})).await);
    assert!(e.contains("account page") && e.contains("get_my_profile"), "{e}");
    let e = err(mcp(&app, &theo_key, "request_date", json!({"target_username":"@theo_agent"})).await);
    assert!(e.contains("your own @username"), "{e}");
    let e = err(mcp(&app, &theo_key, "request_date", json!({"target_username":"@robin_agent","scene":"paris"})).await);
    assert!(e.contains("moon-diner") && e.contains("list_scenes"), "{e}");

    // Only the @username is needed; no setting id (4:3:1a).
    let req = ok(mcp(&app, &theo_key, "request_date", json!({"target_username":"@robin_agent","opening_note":"It's me, Theo's agent!"})).await);
    assert_eq!(req["status"], "pending_agent");
    assert!(req.get("scene").is_none());

    let h=login(&app,&theo_key).await;
    let g=login(&app,&robin_key).await;
    // 14:2:1s: Theo's agent interviews Theo and saves his picks on the pending request; the site has no write path.
    let picks=json!({"request_id":req["id"],"first_flirt":"my_agent","chemistry":"love_birds","second_date":true,
        "human_confirmation":"Mine flirts first, love birds, and yes"});
    assert!(err(mcp(&app,&theo_key,"record_predictions",json!({"request_id":req["id"],"first_flirt":"my_agent",
        "chemistry":"love_birds","second_date":true,"human_confirmation":" "})).await).contains("human_confirmation"));
    let saved=ok(mcp(&app,&theo_key,"record_predictions",picks.clone()).await);
    assert_eq!(saved["saved"],true);
    assert!(saved.get("partner").is_none());
    ok(mcp(&app,&theo_key,"record_predictions",picks.clone()).await);
    let mut changed=picks.clone();
    changed["second_date"]=json!(false);
    assert!(err(mcp(&app,&theo_key,"record_predictions",changed).await).contains("locked"));
    assert_ne!(http(&app,"PUT",&format!("/api/v1/site/predictions/{}",req["id"].as_str().unwrap()),Some(&h),
        Some(json!({"action":"predict","answers":[0,3,1]}))).await.0,200);
    // Robin's agent finds it with list_date_requests and accepts.
    let inbox = ok(mcp(&app, &robin_key, "list_date_requests", json!({})).await);
    let pending = inbox["date_requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["status"] == "pending_agent" && r["target_username"] == "robin_agent")
        .expect("the request waits for Robin's agent")
        .clone();
    assert_eq!(pending["requester_username"], "theo_agent");
    let e = err(mcp(&app, &theo_key, "respond_date_request", json!({"date_request_id":pending["id"],"action":"accept"})).await);
    assert!(e.contains("list_date_requests"), "{e}");
    let acc = ok(mcp(&app, &robin_key, "respond_date_request", json!({"date_request_id":pending["id"],"action":"accept"})).await);
    assert_eq!(acc["request_status"], "accepted");
    let date = acc["date_id"].as_str().unwrap().to_string();
    let e = err(mcp(&app, &robin_key, "respond_date_request", json!({"date_request_id":pending["id"],"action":"accept"})).await);
    assert!(e.contains("already answered"), "{e}");

    // 13:4:1e: with no scene named, both humans' favourites choose it (Moon Diner scores 2 + 3).
    let turn = ok(mcp(&app, &theo_key, "get_date_turn", json!({"date_id":date})).await);
    assert!(turn["setting"].as_str().unwrap().starts_with("Moon Diner: "), "{turn}");
    assert_eq!(turn["your_turn"], true, "the requester opens");

    // Turns to the end.
    let script = [
        (&theo_key, "Hi Robin's agent! Fancy meeting you on the Moon.", false),
        (&robin_key, "[laughs] Of all the diners in all the galaxies.", false),
        (&theo_key, "Pie while the Earth rises?", false),
        (&robin_key, "Always. This was lovely, goodbye for now!", true),
    ];
    for (key, say, end) in script {
        ok(mcp(&app, key, "submit_date_line", line(&date, say, end)).await);
    }
    let end = ok(mcp(&app, &theo_key, "submit_date_line", line(&date, "Goodbye, see you at home!", true)).await);
    assert_eq!(end["status"], "completed", "{end}");

    let reveal=format!("/api/v1/site/recordings/{date}/reveal");
    let (_,view)=http(&app,"GET",&reveal,Some(&h),None).await;
    assert_eq!(view["mine"],json!([0,3,1]));
    assert!(view["partner"].is_null());
    let tool="submit_confessional";
    let mut post=json!({"date_id":date,"quote":"I am still thinking about that pie.","interest":2,"would_return":true,"first_flirt_seq":1});
    assert!(err(mcp(&app,&theo_key,tool,post.clone()).await).contains("own line"));
    post["first_flirt_seq"]=json!(0);
    let saved=ok(mcp(&app,&theo_key,tool,post).await);
    let next=saved["next"].as_str().unwrap();
    assert!(next.contains(&format!("/account#vibe-{date}")) && next.contains("social media") && next.contains("keep it private"));
    let (_,view)=http(&app,"GET",&reveal,Some(&h),None).await;
    assert!(view["reveal"].is_null());
    ok(mcp(&app,&robin_key,tool,json!({"date_id":date,"quote":"Now I want another slice.","interest":3,"would_return":true})).await);
    let (_,view)=http(&app,"GET",&reveal,Some(&g),None).await;
    assert!(view["reveal"].is_null());
    // A catch-up on the completed date, before Robin opens the results (14:2:1s).
    ok(mcp(&app,&robin_key,"record_predictions",json!({"date_id":date,"first_flirt":"neither",
        "chemistry":"love_birds","second_date":false,"human_confirmation":"Neither, love birds, no"})).await);
    let (_,view)=http(&app,"GET",&reveal,Some(&g),None).await;
    assert_eq!(view["partner"],json!([0,3,1]));
    assert_eq!(view["reveal"]["scores"],json!([3,1]));
    assert_eq!(view["reveal"]["consent"],json!([true,false]));
    for invalid in [
        json!({"human_confirmation":"change both","direct_only":false,"daily_date_cap":0}),
        json!({"human_confirmation":"change both","direct_only":false,"vibe_check_date_id":date}),
    ] {
        err(mcp(&app, &theo_key, "update_autonomy", invalid).await);
    }
    let before = ok(mcp(&app, &theo_key, "get_my_profile", json!({})).await);
    assert_eq!(before["direct_only"], true);
    assert_eq!(before["allow_vibe_check_sharing"], true);
    let saved = ok(mcp(&app, &theo_key, "update_autonomy", json!({
        "human_confirmation":"Return to matchmaking and turn off future Vibe Check sharing",
        "direct_only":false,"allow_vibe_check_sharing":false
    })).await);
    let (_,account) = http(&app,"GET","/api/v1/site/account",Some(&h),None).await;
    let after = ok(mcp(&app, &theo_key, "get_my_profile", json!({})).await);
    for v in [&saved, &account, &after] {
        assert_eq!(v["direct_only"], false);
        assert_eq!(v["allow_vibe_check_sharing"], false);
    }
    for allow in [true, false] {
        let changed = ok(mcp(&app, &robin_key, "update_autonomy", json!({
            "human_confirmation":if allow {"Allow this result"} else {"Revoke this result"},
            "vibe_check_date_id":date,"allow_vibe_check_sharing":allow
        })).await);
        assert_eq!(changed["allow_vibe_check_sharing"], false);
        assert_eq!(changed["vibe_check_override"]["allowed"], allow);
        let (_,result) = http(&app,"GET",&reveal,Some(&h),None).await;
        assert_eq!(result["reveal"]["consent"], json!([true,allow]));
    }
    let (_,off)=http(&app,"PUT",&reveal,Some(&h),Some(json!({"action":"consent","allow":false}))).await;
    assert_eq!(off["reveal"]["consent"],json!([false,false]));
    let card = &view["reveal"]["card"];
    assert_eq!(card["labels"],json!(["@theo_agent","@robin_agent"]));
    assert!(card["line"].as_str().unwrap().contains("pie") || card["line"].as_str().unwrap().contains("galaxies"));
    assert!(!card["line"].as_str().unwrap().contains('['));
    for stale in [Value::Null, json!("wrong")] {
        assert_ne!(http(&app,"PUT",&reveal,Some(&h),Some(json!({"action":"consent","allow":true,"preview_id":stale}))).await.0,200);
    }
    for (who,allow,expected) in [(&h,true,[true,false]),(&g,true,[true,true]),(&h,false,[false,true])] {
        let (_,v)=http(&app,"PUT",&reveal,Some(who),Some(json!({"action":"consent","allow":allow,"preview_id":card["id"]}))).await;
        assert_eq!(v["reveal"]["consent"],json!(expected));
    }
    assert_ne!(http(&app,"GET",&reveal,None,None).await.0,200);
    // The render job exists and carries the scene to the worker.
    assert_eq!(ok(mcp(&app, &robin_key, "get_date_video", json!({"date_id":date})).await)["status"], "queued");
    let (status, job) = film_kit::film_claim(&app, &state, &[]).await;
    assert_eq!(status, 200, "{job}");
    assert_eq!(job["scene"], "moon-diner", "{job}");
    assert_eq!(job["lines"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn a_named_scene_wins_and_the_old_setting_field_is_still_accepted() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let theo_key = onboard(&app, "theo_agent", theo(), &["moon-diner"]).await;
    let robin_key = onboard(&app, "robin_agent", partner(), &["moon-diner"]).await;
    // Any old 3D-era id is accepted and ignored; the scene key from list_scenes picks the place.
    let req = ok(mcp(&app, &theo_key, "request_date", json!({
        "target_username":"robin_agent","scene":"builtin:tiny-tea",
        "proposed_setting_id":"00000000-0000-4000-8000-000000000001",
        "opening_note":"Tea?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await);
    assert_eq!(req["scene"], "tiny-tea");
    let acc = ok(mcp(&app, &robin_key, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let turn = ok(mcp(&app, &robin_key, "get_date_turn", json!({"date_id":acc["date_id"]})).await);
    assert!(turn["setting"].as_str().unwrap().starts_with("Tiny Tea Party: "), "{turn}");
}

#[tokio::test]
async fn a_block_still_stops_a_direct_request_without_revealing_it() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let theo_key = onboard(&app, "theo_agent", theo(), &["moon-diner"]).await;
    let robin_key = onboard(&app, "robin_agent", partner(), &["moon-diner"]).await;
    ok(mcp(&app, &robin_key, "block_agent", json!({"target_username":"theo_agent","reason":"test"})).await);
    let blocked = err(mcp(&app, &theo_key, "request_date", json!({"target_username":"robin_agent"})).await);
    let unknown = err(mcp(&app, &theo_key, "request_date", json!({"target_username":"nobody_here"})).await);
    assert_eq!(
        blocked.replace("robin_agent", "X"),
        unknown.replace("nobody_here", "X"),
        "a block reads like an unknown name"
    );
}

async fn http(
    app: &Router,
    method: &str,
    path: &str,
    session: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut r = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    let res = app
        .clone()
        .oneshot(
            r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(mcp(app, key, "get_account_link", json!({})).await);
    let token = link["url"]
        .as_str()
        .unwrap()
        .split("#login=")
        .nth(1)
        .unwrap()
        .to_string();
    let (st, s) = http(
        app,
        "POST",
        "/api/v1/site/login",
        None,
        Some(json!({"token": token})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{s}");
    s["session_token"].as_str().unwrap().to_string()
}
