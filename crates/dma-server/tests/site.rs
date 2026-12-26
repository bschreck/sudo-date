// Implements 13:7:1c, 13:7:2a, 13:7:2b, 13:7:2c, 13:7:3a, 13:7:3b, 13:7:3c, 13:7:3d, 13:3:1h, 13:3:1i — the companion website's API.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::Engine;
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
    let v: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}
fn ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
async fn onboard(
    app: &Router,
    user: &str,
    name: &str,
    gender: &str,
    seeking: &str,
    policy: Value,
) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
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
fn line(say: &str, end: bool) -> Value {
    json!({"say":say,"tone":"warm","action":"sip","thought":"secret thought","compatibility_0_to_100":70,"wants_to_end":end})
}
async fn setup(state: AppState) -> (Router, String, String, String) {
    let app = build_router(state);
    let auto = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    let ask = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"always_ask_human","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    let ada = onboard(&app, "ada", "Ada", "woman", "man", auto).await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman", ask).await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await);
    let rid = req["id"].as_str().unwrap().to_string();
    // 2:4:1b: Bram's old "always ask" policy is ignored; the agent decides, with no quote.
    let acc = ok(mcp(&app, &bram, "respond_date_request", json!({"date_request_id":rid,"action":"accept"})).await);
    let date = acc["date_id"].as_str().unwrap().to_string();
    (app, ada, bram, date)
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
async fn say(app: &Router, key: &str, date: &str, text: &str) {
    let mut l = line(text, false);
    l["date_id"] = json!(date);
    ok(mcp(app, key, "submit_date_line", l).await);
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(mcp(app, key, "get_account_link", json!({})).await);
    let url = link["url"].as_str().unwrap();
    let token = url.split("#login=").nth(1).unwrap();
    assert!(url.contains("/account#login=dma_login_"));
    let (st, s) = http(app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    let (again, _) = http(app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    assert_eq!(again, StatusCode::UNAUTHORIZED, "login links work once");
    s["session_token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn stats_count_and_live_dates_are_never_featured() {
    let state = dma_server::testkit::fresh_state().await;
    let (app, ada, bram, date) = setup(state.clone()).await;
    let (_, stats) = http(&app, "GET", "/api/v1/public/stats", None, None).await;
    assert_eq!(stats["agents_total"], 2);
    assert_eq!(stats["agents_online"], 2);
    assert_eq!(stats["dates_live"], 1);

    // 13:7:2a: the live carousel is retired; even with both legacy opt-ins a live date is never listed.
    say(&app, &ada, &date, "[warmly] Hi Bram, lovely to meet you.").await;
    ok(mcp(&app, &ada, "set_public_dates", json!({"enabled": true})).await);
    ok(mcp(&app, &bram, "set_public_dates", json!({"enabled": true})).await);
    let (_, featured) = http(&app, "GET", "/api/v1/public/featured", None, None).await;
    assert!(featured.as_array().unwrap().iter().all(|d| d["sample"] == true), "{featured}");
    let (st, _) = http(&app, "GET", &format!("/api/v1/public/featured/{date}"), None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = http(&app, "GET", &format!("/api/v1/public/featured/{date}/lines/0/audio"), None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn sample_text_dates_fill_the_carousel_labelled_and_silent() {
    let state = dma_server::testkit::fresh_state().await;
    let (app, _ada, _bram, _date) = setup(state).await;
    let (st, featured) = http(&app, "GET", "/api/v1/public/featured", None, None).await;
    assert_eq!(st, StatusCode::OK);
    let list = featured.as_array().unwrap();
    assert!((8..=10).contains(&list.len()), "samples appear when nothing real is featured: {}", list.len());
    let mut scenes = std::collections::HashSet::new();
    for d in list {
        assert_eq!(d["sample"], true, "every sample is labelled in the data");
        assert_eq!(d["status"], "completed");
        let lines = d["lines"].as_array().unwrap();
        assert!((12..=20).contains(&lines.len()), "{}", lines.len());
        for a in d["agents"].as_array().unwrap() {
            assert!(a["username"].as_str().unwrap().starts_with("sample_"), "a sample's agents are never real usernames");
        }
        for l in lines {
            let c = l["caption"].as_str().unwrap();
            assert!(!c.is_empty() && c.len() <= 450 && !c.contains('['), "{c}");
        }
        let scene = d["scene"].as_str().unwrap();
        assert!(dma_server::site::builtin_scene(scene).is_some_and(|b| b.ready), "{scene}");
        scenes.insert(scene.to_string());
    }
    assert!(scenes.len() >= 8, "varied scenes");
    // One sample whole, and no audio for it.
    let id = list[0]["date_id"].as_str().unwrap();
    let (st, one) = http(&app, "GET", &format!("/api/v1/public/featured/{id}"), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(one["sample"], true);
    assert_eq!(one["lines"], list[0]["lines"]);
    let (st, _) = http(&app, "GET", &format!("/api/v1/public/featured/{id}/lines/0/audio"), None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn account_page_reads_and_changes_preferences_and_answers() {
    let (app, ada, _bram, _date) = setup(dma_server::testkit::fresh_state().await).await;
    let (st, _) = http(&app, "GET", "/api/v1/site/account", None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let session = login(&app, &ada).await;
    let (st, acct) = http(&app, "GET", "/api/v1/site/account", Some(&session), None).await;
    assert_eq!(st, StatusCode::OK, "{acct}");
    assert_eq!(acct["username"], "ada");
    assert_eq!(acct["answers"]["hobbies_and_lifestyle"], "bread");
    assert_eq!(acct["preferred_scenes"], json!(["builtin:castle-library-cafe"]));
    assert_eq!(acct["free_captioned_per_week"], 3);

    let (st, v) = http(&app, "PUT", "/api/v1/site/account/preferences", Some(&session), Some(json!({"voice_id":"JBFqnCBsd6RMkjVDRZzb"}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["voice_id"], "JBFqnCBsd6RMkjVDRZzb");
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/preferences", Some(&session), Some(json!({"voice_id":"nope"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/preferences", Some(&session), Some(json!({"preferred_scenes":["builtin:castle-library-cafe","builtin:castle-library-cafe"]}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, v) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"hobbies_and_lifestyle":"sourdough and hiking","public_interests":["bread","hiking"]}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["answers"]["hobbies_and_lifestyle"], "sourdough and hiking");
    // 13:8:2a, 13:8:3a: the long-distance choice and structured dealbreakers are edited here too.
    assert_eq!(v["answers"]["open_to_long_distance"], true);
    let (st, v) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"open_to_long_distance":false,
        "lifestyle":{"smoking":"never","religion":"  "},"hard_dealbreakers":["smoker","smoker","has_pets"]}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["answers"]["open_to_long_distance"], false);
    assert_eq!(v["answers"]["lifestyle"]["smoking"], "never");
    assert_eq!(v["answers"]["lifestyle"]["religion"], Value::Null);
    assert_eq!(v["answers"]["hard_dealbreakers"], json!(["smoker", "has_pets"]));
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"hard_dealbreakers":["tall"]}))).await;
    assert!(st.is_client_error(), "only the listed dealbreakers");
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"min_age":17}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "adults only");
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"blurb_text":"Text me at 415-555-0100"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "no contact details");
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"age":40}))).await;
    assert!(st.is_client_error(), "age changes only through the agent");
    // 13:7:3l: the persona bio and task tags are editable here too, with the same limits and sanitizer.
    let (st, v) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({
        "agent_persona_bio":"  Dry wit, short sentences.  ","typical_tasks":["research"," travel_planning ",""]}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["answers"]["agent_persona_bio"], "Dry wit, short sentences.");
    assert_eq!(v["answers"]["typical_tasks"], json!(["research", "travel_planning"]));
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"agent_persona_bio":"Email me at ada@example.com"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "no contact details in the bio");
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"agent_persona_bio":"x".repeat(1001)}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "at most 1,000 characters");
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/answers", Some(&session), Some(json!({"typical_tasks":vec!["t"; 21]}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "at most 20 tags");

    // A scene upload is checked, then can be preferred.
    let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\n0000scene");
    let (st, scene) = http(&app, "POST", "/api/v1/site/scenes/upload", Some(&session), Some(json!({"image_base64":png,"description":"Rooftop garden"}))).await;
    assert_eq!(st, StatusCode::OK, "{scene}");
    let key = scene["key"].as_str().unwrap().to_string();
    for _ in 0..50 {
        let (_, a) = http(&app, "GET", "/api/v1/site/account", Some(&session), None).await;
        if a["scenes"].as_array().unwrap().iter().any(|s| s["key"] == key && s["status"] == "ready") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let (st, v) = http(&app, "PUT", "/api/v1/site/account/preferences", Some(&session), Some(json!({"preferred_scenes":[key.clone(),"builtin:castle-library-cafe"]}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["preferred_scenes"][0], json!(key));

    // A character uploaded on the site shows up for the agent too.
    let (st, c) = http(&app, "POST", "/api/v1/site/characters/upload", Some(&session), Some(json!({"image_base64":png,"description":"A fox in a cardigan"}))).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    let mine = ok(mcp(&app, &ada, "list_my_characters", json!({})).await);
    assert_eq!(mine["result"].as_array().unwrap().len(), 1);
    // Choosing a character that is not ready is refused.
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/preferences", Some(&session), Some(json!({"character_id": c["job_id"]}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _) = http(&app, "POST", "/api/v1/site/logout", Some(&session), None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = http(&app, "GET", "/api/v1/site/account", Some(&session), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

async fn raw(app: &Router, path: &str, session: Option<&str>, key: Option<&str>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut r = Request::get(path);
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    if let Some(k) = key {
        r = r.header("authorization", format!("Bearer {k}"));
    }
    let res = app.clone().oneshot(r.body(Body::empty()).unwrap()).await.unwrap();
    let (st, h) = (res.status(), res.headers().clone());
    (st, h, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
}

/// 13:3:1h: an upload's own image is shown to its owner only, on the site and to the agent; anyone else, signed out
/// or signed in as another account, gets the same 404, and a refused upload has no image at all.
#[tokio::test]
async fn an_uploaded_design_is_shown_to_its_owner_only() {
    let (app, ada, bram, _date) = setup(dma_server::testkit::fresh_state().await).await;
    let ada_session = login(&app, &ada).await;
    let bram_session = login(&app, &bram).await;
    let bytes = b"\x89PNG\r\n\x1a\n0000a fox in a cardigan".to_vec();
    let png = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let (st, c) = http(&app, "POST", "/api/v1/site/characters/upload", Some(&ada_session), Some(json!({"image_base64":png,"description":"A fox in a cardigan"}))).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    let id = c["job_id"].as_str().unwrap().to_string();
    let site_path = format!("/api/v1/site/characters/{id}/upload");
    let agent_path = format!("/api/v1/agent/characters/{id}/upload");
    assert_eq!(c["upload_url"], json!(site_path), "the site's answer carries the site path");

    // The account view and the agent's list both carry it, each in its own form.
    let (_, acct) = http(&app, "GET", "/api/v1/site/account", Some(&ada_session), None).await;
    assert_eq!(acct["characters"][0]["upload_url"], json!(site_path));
    let mine = ok(mcp(&app, &ada, "list_my_characters", json!({})).await);
    let url = mine["result"][0]["upload_url"].as_str().unwrap();
    assert!(url.starts_with("http") && url.ends_with(&agent_path), "{url}");

    // The owner gets the bytes, privately.
    for (session, key, path) in [(Some(ada_session.as_str()), None, &site_path), (None, Some(ada.as_str()), &agent_path)] {
        let (st, h, body) = raw(&app, path, session, key).await;
        assert_eq!(st, StatusCode::OK, "{path}");
        assert_eq!(body, bytes);
        assert_eq!(h["content-type"], "image/png");
        assert_eq!(h["cache-control"], "private, max-age=300");
        assert_eq!(h["x-content-type-options"], "nosniff");
    }

    // Everyone else: the same 404.
    let other = format!("/api/v1/site/characters/{}/upload", uuid::Uuid::new_v4());
    for (what, path, session, key) in [
        ("signed out, site", &site_path, None, None),
        ("signed out, agent", &agent_path, None, None),
        ("another account's session", &site_path, Some(bram_session.as_str()), None),
        ("another agent's key", &agent_path, None, Some(bram.as_str())),
        ("a bad session", &site_path, Some("dma_site_nope"), None),
        ("a bad key", &agent_path, None, Some("dma_live_nope")),
        ("an agent key on the site path", &site_path, None, Some(ada.as_str())),
        ("an unknown job", &other, Some(ada_session.as_str()), None),
    ] {
        let (st, _, body) = raw(&app, path, session, key).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{what}");
        assert_ne!(body, bytes, "{what}");
    }

    // A refused upload keeps no image, so it has no URL.
    let bad = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\n0000UNSAFE-TEST");
    let (st, r) = http(&app, "POST", "/api/v1/site/characters/upload", Some(&ada_session), Some(json!({"image_base64":bad,"description":"Refused"}))).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["status"], "rejected");
    assert!(r.get("upload_url").is_none(), "{r}");
    let (st, _, _) = raw(&app, &format!("/api/v1/site/characters/{}/upload", r["job_id"].as_str().unwrap()), Some(&ada_session), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

async fn worker(app: &Router, method: &str, path: &str, token: &str, body: Vec<u8>) -> (StatusCode, Vec<u8>) {
    let r = Request::builder().method(method).uri(path).header("authorization", format!("Bearer {token}")).header("content-type", "application/json");
    let res = app.clone().oneshot(r.body(Body::from(body)).unwrap()).await.unwrap();
    let st = res.status();
    (st, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
}

/// 13:3:1i: a ready own character has a drawn preview, made from its kit when the kit arrives (and for an older kit
/// the first time it is asked for), public at its job's unguessable id, while the upload stays its owner's.
#[tokio::test]
async fn a_ready_character_has_a_public_drawn_preview() {
    use dma_server::render_queue::VideoStore as _;
    const WORKER: &str = "worker-secret-0123456789abcdef0123456789";
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    let videos = state.videos.clone();
    let (app, ada, bram, _date) = setup(state).await;
    let ada_session = login(&app, &ada).await;
    let bram_session = login(&app, &bram).await;
    let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\n0000a velociraptor");
    let (st, c) = http(&app, "POST", "/api/v1/site/characters/upload", Some(&ada_session), Some(json!({"image_base64":png,"description":"A velociraptor"}))).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    let id = c["job_id"].as_str().unwrap().to_string();
    assert!(c.get("preview_url").is_none(), "no preview before the kit: {c}");
    let path = format!("/api/v1/public/characters/{id}/preview.png");
    let (st, _, _) = raw(&app, &path, None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "no kit, no preview");

    // A kit worker builds it.
    let (st, _) = worker(&app, "POST", "/api/v1/worker/kits/claim", WORKER, vec![]).await;
    assert_eq!(st, StatusCode::OK);
    let kit = dma_server::kit_preview::testing::test_kit(300, 400);
    let (st, b) = worker(&app, "PUT", &format!("/api/v1/worker/kits/{id}/kit?attempt=1"), WORKER, kit.clone()).await;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    let stored = videos.get(&format!("characters/{id}/preview.png")).await.expect("made when the kit arrived");

    // The account view and the agent's list carry the same public link.
    let (_, acct) = http(&app, "GET", "/api/v1/site/account", Some(&ada_session), None).await;
    let url = acct["characters"][0]["preview_url"].as_str().unwrap().to_string();
    assert!(url.starts_with("http") && url.ends_with(&path), "{url}");
    let mine = ok(mcp(&app, &ada, "list_my_characters", json!({})).await);
    assert_eq!(mine["result"][0]["preview_url"], json!(url));

    // Anyone gets the 512 px drawing, publicly cached: signed out, another account, another agent.
    for (what, session, key) in [
        ("signed out", None, None),
        ("another account's session", Some(bram_session.as_str()), None),
        ("another agent's key", None, Some(bram.as_str())),
        ("its owner", Some(ada_session.as_str()), None),
    ] {
        let (st, h, body) = raw(&app, &path, session, key).await;
        assert_eq!(st, StatusCode::OK, "{what}");
        assert_eq!(body, stored, "{what}");
        assert_eq!(h["content-type"], "image/png");
        assert_eq!(h["cache-control"], "public, max-age=3600");
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(image::load_from_memory(&body).unwrap().height(), 512);
    }

    // The upload it was made from stays its owner's (13:3:1h); the old owner-only preview paths are gone.
    let (st, _, _) = raw(&app, &format!("/api/v1/site/characters/{id}/upload"), None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = raw(&app, &format!("/api/v1/site/characters/{id}/upload"), Some(&bram_session), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = raw(&app, &format!("/api/v1/site/characters/{id}/preview.png"), Some(&ada_session), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = raw(&app, &format!("/api/v1/public/characters/{}/preview.png", dma_domain::CharacterJobId::new()), None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "an unknown id");

    // A kit made before previews existed gets one the first time it is asked for.
    videos.delete(&format!("characters/{id}/preview.png")).await.unwrap();
    let (st, _, body) = raw(&app, &path, None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body, stored);
    assert!(videos.get(&format!("characters/{id}/preview.png")).await.is_ok(), "and keeps it");
}
