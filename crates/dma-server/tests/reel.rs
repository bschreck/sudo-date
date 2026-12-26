// Implements 13:7:2, 13:7:2a, 13:7:2d, 13:7:2e, 13:7:2f, 13:7:2g — the reel of finished date videos: both humans'
// yes per video, withdrawal at once, no strikes or suspensions, samples labelled and after real videos.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::store::{StoreExt, records::{AgentRecord, ConsentRecord, ModerationRecord, Strike}};
use dma_server::{AppState, build_router};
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
async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    let policy = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":policy,
        "match_profile":{"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":format!("{user}@example.com"),"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn http(app: &Router, method: &str, path: &str, auth: Option<(&str, &str)>, body: Vec<u8>) -> (StatusCode, Vec<u8>, axum::http::HeaderMap) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some((k, v)) = auth {
        r = r.header(k, v);
    }
    let res = app.clone().oneshot(r.body(Body::from(body)).unwrap()).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    (status, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec(), headers)
}
async fn get_json(app: &Router, path: &str) -> Value {
    let (st, b, _) = http(app, "GET", path, None, vec![]).await;
    assert_eq!(st, StatusCode::OK, "{path}");
    serde_json::from_slice(&b).unwrap()
}
fn mp4(len: usize) -> Vec<u8> {
    let mut v = vec![0u8, 0, 0, 24];
    v.extend_from_slice(b"ftypisom");
    v.extend((0..len.saturating_sub(12)).map(|i| (i % 251) as u8));
    v
}

/// Two agents with one finished date whose video (with its reel files) is done.
async fn done_video(app: &Router, s: &AppState, ada_user: &str, bram_user: &str) -> (String, String, String) {
    let ada = onboard(app, ada_user, "Ada", "woman", "man").await;
    let bram = onboard(app, bram_user, "Bram", "man", "woman").await;
    let req = ok(mcp(app, &ada, "request_date", json!({"target_username":bram_user,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await);
    let rid = req["id"].as_str().unwrap().to_string();
    let acc = ok(mcp(app, &bram, "respond_date_request", json!({"date_request_id":rid,"action":"accept"})).await);
    let date = acc["date_id"].as_str().unwrap().to_string();
    for (key, say) in [(&ada, "Hi Bram, lovely to meet you."), (&bram, "Likewise, bye!")] {
        ok(mcp(app, key, "submit_date_line", json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"","wants_to_end":true})).await);
    }
    // Before the video is done, featuring is refused.
    let early = err(mcp(app, &ada, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":"Yes, show it"})).await);
    assert!(early.contains("not ready"), "{early}");
    // 13:14:10n: drawn and delivered by the film renderer, with the reel's files.
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0];
    jpg.resize(300, 1);
    let vtt = b"WEBVTT\n\n00:00:00.500 --> 00:00:02.000\n<v Ada>Ada: Hi Bram\n".to_vec();
    let got = film_kit::film_deliver(app, s, &mp4(8000), &[("web.mp4", mp4(5000)), ("poster.jpg", jpg), ("captions.vtt", vtt)]).await;
    assert_eq!(got, date);
    (ada, bram, date)
}
fn real(reel: &Value) -> Vec<Value> {
    reel.as_array().unwrap().iter().filter(|v| v["sample"] == false).cloned().collect()
}
async fn state() -> AppState {
    let mut s = dma_server::testkit::fresh_state().await;
    s.worker_token = Some(WORKER.into());
    s
}
async fn consents(s: &AppState, kind: &str) -> Vec<ConsentRecord> {
    s.store
        .find::<ConsentRecord>(dma_server::store::Query::of::<ConsentRecord>().eq("kind", kind))
        .await
        .unwrap()
}

#[tokio::test]
async fn a_video_is_featured_only_after_both_humans_say_yes_and_leaves_at_once_when_either_withdraws() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, bram, date) = done_video(&app, &s, "ada", "bram").await;

    // get_date_video asks the agent to show the link, then ask its human.
    let v = ok(mcp(&app, &ada, "get_date_video", json!({"date_id":date})).await);
    assert_eq!(v["status"], "done");
    assert_eq!(v["featuring"]["you"], "not_asked");
    let note = v["note"].as_str().unwrap();
    assert!(note.contains("Show your human this video link first") && note.contains("set_video_featuring"), "{note}");
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty());

    // One yes is not enough.
    let f = ok(mcp(&app, &ada, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":"Yes, you can show that one"})).await);
    assert_eq!((f["you"].as_str(), f["partner"].as_str(), f["featured"].as_bool()), (Some("yes"), Some("not_asked"), Some(false)));
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty(), "one human's yes never features a video");
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let v = ok(mcp(&app, &ada, "get_date_video", json!({"date_id":date})).await);
    assert!(!v["note"].as_str().unwrap().contains("Show your human this video link first"), "answered: no more asking");
    // 2:4:1a: no quote is required; any words given are kept.

    // Both yes: featured, with its web files.
    let f = ok(mcp(&app, &bram, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":"Sure, feature it"})).await);
    assert_eq!(f["featured"], true, "{f}");
    let reel = get_json(&app, "/api/v1/public/reel").await;
    let r = real(&reel);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["id"], json!(date));
    assert_eq!(r[0]["names"], json!(["Ada", "Bram"]));
    assert!(r[0]["video_url"].as_str().unwrap().ends_with(&format!("/api/v1/public/reel/{date}/web.mp4")));
    assert!(r[0]["poster_url"].is_string() && r[0]["captions_url"].is_string());
    assert!(r[0].get("title").is_none());
    let text = reel.to_string();
    assert!(!text.contains("@example.com") && !text.contains("Test Person"), "nothing about the humans");
    // Served whole, and by byte range (13:7:2g), never cached publicly.
    let (st, body, h) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), None, vec![]).await;
    assert_eq!((st, body.len()), (StatusCode::OK, 5000));
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(h["accept-ranges"], "bytes");
    let (st, body, h) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), Some(("range", "bytes=0-1")), vec![]).await;
    assert_eq!((st, body.as_slice()), (StatusCode::PARTIAL_CONTENT, &[0u8, 0][..]));
    assert_eq!(h["content-range"], "bytes 0-1/5000");
    let (st, _, h) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), Some(("range", "bytes=4990-")), vec![]).await;
    assert_eq!((st, h["content-range"].to_str().unwrap()), (StatusCode::PARTIAL_CONTENT, "bytes 4990-4999/5000"));
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), Some(("range", "bytes=9000-")), vec![]).await;
    assert_eq!(st, StatusCode::RANGE_NOT_SATISFIABLE);
    let (st, _, h) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/captions.vtt"), None, vec![]).await;
    assert_eq!(st, StatusCode::OK);
    assert!(h["content-type"].to_str().unwrap().starts_with("text/vtt"));
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/date.mp4"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "only the reel's own files");
    assert_eq!(consents(&s, "video_featuring").await.len(), 2);
    assert!(consents(&s, "video_featuring").await.iter().all(|c| c.quoted_text.starts_with(&format!("date {date}: "))));

    // Either human withdraws: gone from the list and its files at once.
    let f = ok(mcp(&app, &bram, "set_video_featuring", json!({"date_id":date,"feature":false,"human_confirmation":"Actually, take it down"})).await);
    assert_eq!((f["partner"].as_str(), f["you"].as_str(), f["featured"].as_bool()), (Some("yes"), Some("no"), Some(false)));
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty());
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(consents(&s, "video_featuring_withdrawn").await.len(), 1);
    // Saying yes again features it again.
    ok(mcp(&app, &bram, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":"Ok, put it back"})).await);
    assert_eq!(real(&get_json(&app, "/api/v1/public/reel").await).len(), 1);
    // Withdrawal also takes effect on a server whose list is still cached: the files are checked on every request.
    let other = build_router(s.clone());
    let mut j: dma_server::store::records::RenderJobRecord = s.store.load(&date).await.unwrap().unwrap();
    j.featuring[0].as_mut().unwrap().feature = false;
    j.featured_at = None;
    s.store.save(&j).await.unwrap();
    let (st, _, _) = http(&other, "GET", &format!("/api/v1/public/reel/{date}/poster.jpg"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Someone else's date: refused.
    let carol = onboard(&app, "carol", "Carol", "woman", "man").await;
    err(mcp(&app, &carol, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":"Yes"})).await);
}

#[tokio::test]
async fn the_account_page_features_and_withdraws_each_video() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, bram, date) = done_video(&app, &s, "ada", "bram").await;
    let link = ok(mcp(&app, &ada, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (_, b, _) = http(&app, "POST", "/api/v1/site/login", None, json!({"token": token}).to_string().into_bytes()).await;
    let session: Value = serde_json::from_slice(&b).unwrap();
    let session = session["session_token"].as_str().unwrap().to_string();
    let auth = Some(("x-human-session", session.as_str()));
    let path = format!("/api/v1/site/recordings/{date}/featuring");
    let (st, b, _) = http(&app, "PUT", &path, auth, json!({"feature": true}).to_string().into_bytes()).await;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    let (_, b, _) = http(&app, "GET", "/api/v1/site/account", auth, vec![]).await;
    let acct: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(acct["recordings"][0]["featuring"]["you"], "yes");
    assert_eq!(acct["recordings"][0]["featuring"]["partner"], "not_asked");
    assert_eq!(acct["recordings"][0]["featuring"]["featured"], false);
    let c = consents(&s, "video_featuring").await;
    assert_eq!(c[0].quoted_text, format!("date {date}: Chosen by the human on their account page"));
    ok(mcp(&app, &bram, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":"Yes please"})).await);
    let (_, b, _) = http(&app, "GET", "/api/v1/site/account", auth, vec![]).await;
    let acct: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(acct["recordings"][0]["featuring"]["featured"], true);
    assert_eq!(real(&get_json(&app, "/api/v1/public/reel").await).len(), 1);
    let (st, _, _) = http(&app, "PUT", &path, auth, json!({"feature": false}).to_string().into_bytes()).await;
    assert_eq!(st, StatusCode::OK);
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty());
    let (st, _, _) = http(&app, "PUT", &path, None, json!({"feature": true}).to_string().into_bytes()).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

/// 13:7:10e: the account page's player gets the web copy on the same link as the download, and nothing else.
#[tokio::test]
async fn the_account_page_plays_the_web_copy_on_the_download_link() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, _bram, date) = done_video(&app, &s, "ada", "bram").await;
    let link = ok(mcp(&app, &ada, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (_, b, _) = http(&app, "POST", "/api/v1/site/login", None, json!({"token": token}).to_string().into_bytes()).await;
    let session: Value = serde_json::from_slice(&b).unwrap();
    let session = session["session_token"].as_str().unwrap().to_string();
    let auth = Some(("x-human-session", session.as_str()));
    let (st, b, _) = http(&app, "GET", &format!("/api/v1/site/recordings/{date}"), auth, vec![]).await;
    assert_eq!(st, StatusCode::OK);
    let v: Value = serde_json::from_slice(&b).unwrap();
    let video = v["video_url"].as_str().unwrap();
    let t = video.rsplit('/').next().unwrap().strip_suffix(".mp4").unwrap().to_string();
    for (field, name, ctype) in [("web_url", "web.mp4", "video/mp4"), ("poster_url", "poster.jpg", "image/jpeg"), ("captions_url", "captions.vtt", "text/vtt")] {
        let url = v[field].as_str().unwrap_or_else(|| panic!("{field} missing: {v}"));
        assert!(url.ends_with(&format!("/videos/{t}/{name}")), "{url}");
        let path = &url[url.find("/videos/").unwrap()..];
        let (st, body, h) = http(&app, "GET", path, None, vec![]).await;
        assert_eq!(st, StatusCode::OK, "{path}");
        assert!(h.get("content-type").unwrap().to_str().unwrap().starts_with(ctype));
        assert!(!body.is_empty());
    }
    // 13:4:2b's download still works on the same token, and the web copy is not the original.
    let (st, orig, _) = http(&app, "GET", &format!("/videos/{t}.mp4"), None, vec![]).await;
    assert_eq!(st, StatusCode::OK);
    let (_, web, _) = http(&app, "GET", &format!("/videos/{t}/web.mp4"), None, vec![]).await;
    assert_ne!(orig.len(), web.len());
    // Other names and wrong tokens are refused.
    assert_eq!(http(&app, "GET", &format!("/videos/{t}/date.mp4"), None, vec![]).await.0, StatusCode::FORBIDDEN);
    assert_eq!(http(&app, "GET", "/videos/v_nope/web.mp4", None, vec![]).await.0, StatusCode::FORBIDDEN);
    assert_eq!(http(&app, "GET", "/videos/x/web.mp4", None, vec![]).await.0, StatusCode::FORBIDDEN);
    // No live dates here; the account view says so.
    let (_, b, _) = http(&app, "GET", "/api/v1/site/account", auth, vec![]).await;
    let acct: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(acct["live_dates"], json!([]));
}

#[tokio::test]
async fn strikes_and_suspended_agents_are_never_featured() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, bram, date) = done_video(&app, &s, "ada", "bram").await;
    for (k, q) in [(&ada, "Yes, show it"), (&bram, "Yes, fine")] {
        ok(mcp(&app, k, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":q})).await);
    }
    assert_eq!(real(&get_json(&app, "/api/v1/public/reel").await).len(), 1);
    let j: dma_server::store::records::RenderJobRecord = s.store.load(&date).await.unwrap().unwrap();
    let bram_id = j.agents[1];

    // Any strike on record keeps it off the reel.
    let rec: AgentRecord = s.store.load(&bram_id.to_string()).await.unwrap().unwrap();
    let mut m = ModerationRecord::new(bram_id, rec.human);
    m.strikes.push(Strike { at: chrono::Utc::now(), categories: vec!["harassment".into()], critical: false });
    s.store.save(&m).await.unwrap();
    s.caches.forget_reel();
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty(), "a strike bars featuring");
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let v = ok(mcp(&app, &ada, "get_date_video", json!({"date_id":date})).await);
    assert_eq!(v["featuring"]["featured"], false);
    assert!(v["featuring"]["note"].as_str().unwrap().contains("strike"));

    // Without the strike, a suspended agent still bars it.
    m.strikes.clear();
    s.store.save(&m).await.unwrap();
    let mut rec = rec;
    rec.profile.status = dma_domain::AgentStatus::Suspended;
    s.store.save(&rec).await.unwrap();
    s.caches.forget_reel();
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty(), "a suspended agent bars featuring");
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/poster.jpg"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // And a suspended agent cannot answer.
    err(mcp(&app, &bram, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":"Yes"})).await);

    rec.profile.status = dma_domain::AgentStatus::Active;
    s.store.save(&rec).await.unwrap();
    s.caches.forget_reel();
    assert_eq!(real(&get_json(&app, "/api/v1/public/reel").await).len(), 1);
}

#[tokio::test]
async fn a_hidden_agents_videos_leave_the_reel_at_once_and_return_when_it_unhides() {
    // 4:1:2c, 13:7:2g: hidden is withheld like suspended, and set_hidden clears the cached list itself.
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, bram, date) = done_video(&app, &s, "ada", "bram").await;
    for (k, q) in [(&ada, "Yes, show it"), (&bram, "Yes, fine")] {
        ok(mcp(&app, k, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":q})).await);
    }
    assert_eq!(real(&get_json(&app, "/api/v1/public/reel").await).len(), 1);

    ok(mcp(&app, &bram, "set_hidden", json!({"hidden": true})).await);
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty(), "a hidden agent bars featuring");
    for f in ["web.mp4", "poster.jpg"] {
        let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/{f}"), None, vec![]).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{f}");
    }
    let v = ok(mcp(&app, &ada, "get_date_video", json!({"date_id":date})).await);
    assert_eq!(v["featuring"]["featured"], false);
    // Both yeses are kept: hiding withdraws nothing.
    let j: dma_server::store::records::RenderJobRecord = s.store.load(&date).await.unwrap().unwrap();
    assert!(j.featured_at.is_some());

    ok(mcp(&app, &bram, "set_hidden", json!({"hidden": false})).await);
    assert_eq!(real(&get_json(&app, "/api/v1/public/reel").await).len(), 1, "unhiding restores it");
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), None, vec![]).await;
    assert!(st.is_success(), "{st}");
}

#[tokio::test]
async fn the_reel_lists_real_videos_newest_yes_first_then_labelled_samples() {
    let s = state().await;
    let app = build_router(s.clone());
    // Samples only, labelled, when nothing real is featured.
    let reel = get_json(&app, "/api/v1/public/reel").await;
    let list = reel.as_array().unwrap();
    assert_eq!(list.len(), dma_server::reel::SAMPLE_VIDEOS.len());
    for v in list {
        assert_eq!(v["sample"], true);
        assert!(v["title"].as_str().is_some_and(|t| !t.is_empty()));
        let slug = v["id"].as_str().unwrap();
        assert!(v["video_url"].as_str().unwrap().ends_with(&format!("/api/v1/public/reel/samples/{slug}/web.mp4")));
        assert!(dma_server::site::builtin_scene(v["scene"].as_str().unwrap()).is_some());
    }
    // A sample's files come from the bucket's samples/ folder, cached publicly, by range.
    let slug = list[0]["id"].as_str().unwrap();
    s.videos.put(&format!("samples/{slug}/web.mp4"), &mp4(3000)).await.unwrap();
    let (st, _, h) = http(&app, "GET", &format!("/api/v1/public/reel/samples/{slug}/web.mp4"), Some(("range", "bytes=10-19")), vec![]).await;
    assert_eq!(st, StatusCode::PARTIAL_CONTENT);
    assert_eq!(h["cache-control"], "public, max-age=86400");
    assert_eq!(h["content-range"], "bytes 10-19/3000");
    // 13:4:2e: a file past Cloud Run's 32 MiB response cap streams whole, and an open range comes in 8 MiB pieces.
    let big = 40 * 1024 * 1024;
    s.videos.put(&format!("samples/{slug}/web.mp4"), &mp4(big)).await.unwrap();
    let (st, body, _) = http(&app, "GET", &format!("/api/v1/public/reel/samples/{slug}/web.mp4"), None, vec![]).await;
    assert_eq!((st, body.len()), (StatusCode::OK, big));
    let (st, body, h) = http(&app, "GET", &format!("/api/v1/public/reel/samples/{slug}/web.mp4"), Some(("range", "bytes=0-")), vec![]).await;
    assert_eq!((st, body.len() as u64), (StatusCode::PARTIAL_CONTENT, dma_server::reel::MAX_RANGE_BYTES));
    assert_eq!(h["content-range"].to_str().unwrap(), format!("bytes 0-8388607/{big}"));
    let (_, body, h) = http(&app, "GET", &format!("/api/v1/public/reel/samples/{slug}/web.mp4"), Some(("range", "bytes=41000000-")), vec![]).await;
    assert_eq!((body.len(), h["content-range"].to_str().unwrap()), (big - 41000000, format!("bytes 41000000-{}/{big}", big - 1).as_str()));
    let (st, _, _) = http(&app, "GET", "/api/v1/public/reel/samples/not-a-sample/web.mp4", None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/samples/{slug}/secret.txt"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Two real videos: both before every sample, the newest yes first.
    let (a1, b1, d1) = done_video(&app, &s, "ada", "bram").await;
    let (a2, b2, d2) = done_video(&app, &s, "cleo", "dev").await;
    for (k, d) in [(&a1, &d1), (&b1, &d1)] {
        ok(mcp(&app, k, "set_video_featuring", json!({"date_id":d,"feature":true,"human_confirmation":"Yes"})).await);
    }
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    for (k, d) in [(&a2, &d2), (&b2, &d2)] {
        ok(mcp(&app, k, "set_video_featuring", json!({"date_id":d,"feature":true,"human_confirmation":"Yes"})).await);
    }
    let reel = get_json(&app, "/api/v1/public/reel").await;
    let list = reel.as_array().unwrap();
    assert_eq!(list.len(), 2 + dma_server::reel::SAMPLE_VIDEOS.len());
    assert_eq!((list[0]["id"].as_str(), list[1]["id"].as_str()), (Some(d2.as_str()), Some(d1.as_str())));
    assert!(list[..2].iter().all(|v| v["sample"] == false));
    assert!(list[2..].iter().all(|v| v["sample"] == true));
}

/// 13:4:2e, 13:7:2g: the delivered video's private link answers byte ranges, which iOS needs to play it at all
/// (2026-12-10: a finished video would not play on an iPhone).
#[tokio::test]
async fn a_finished_videos_private_link_answers_byte_ranges_for_ios() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, _, date) = done_video(&app, &s, "ada", "bram").await;
    let v = ok(mcp(&app, &ada, "get_date_video", json!({"date_id":date})).await);
    let url = v["video_url"].as_str().unwrap();
    let path = url[url.find("/videos/").unwrap()..].to_string();
    let whole = mp4(8000);

    // No range: 200, the whole file, with its length and Accept-Ranges.
    let (st, body, h) = http(&app, "GET", &path, None, vec![]).await;
    assert_eq!((st, &body), (StatusCode::OK, &whole));
    assert_eq!(h["content-length"], "8000");
    assert_eq!(h["accept-ranges"], "bytes");
    assert_eq!(h["content-type"], "video/mp4");
    // iOS's first probe.
    let (st, body, h) = http(&app, "GET", &path, Some(("range", "bytes=0-1")), vec![]).await;
    assert_eq!((st, body.as_slice()), (StatusCode::PARTIAL_CONTENT, &whole[..2]));
    assert_eq!(h["content-range"], "bytes 0-1/8000");
    assert_eq!(h["content-length"], "2");
    assert_eq!(h["accept-ranges"], "bytes");
    // Closed, open and suffix ranges.
    let (st, body, h) = http(&app, "GET", &path, Some(("range", "bytes=100-199")), vec![]).await;
    assert_eq!((st, body.as_slice()), (StatusCode::PARTIAL_CONTENT, &whole[100..200]));
    assert_eq!(h["content-range"], "bytes 100-199/8000");
    let (st, body, h) = http(&app, "GET", &path, Some(("range", "bytes=7990-")), vec![]).await;
    assert_eq!((st, body.as_slice()), (StatusCode::PARTIAL_CONTENT, &whole[7990..]));
    assert_eq!(h["content-range"], "bytes 7990-7999/8000");
    let (st, body, h) = http(&app, "GET", &path, Some(("range", "bytes=-500")), vec![]).await;
    assert_eq!((st, body.as_slice()), (StatusCode::PARTIAL_CONTENT, &whole[7500..]));
    assert_eq!(h["content-range"], "bytes 7500-7999/8000");
    assert_eq!(h["content-length"], "500");
    // A suffix longer than the file is the whole file; an end past the end is cut to it.
    let (st, _, h) = http(&app, "GET", &path, Some(("range", "bytes=-99999")), vec![]).await;
    assert_eq!((st, h["content-range"].to_str().unwrap()), (StatusCode::PARTIAL_CONTENT, "bytes 0-7999/8000"));
    let (st, _, h) = http(&app, "GET", &path, Some(("range", "bytes=7000-99999")), vec![]).await;
    assert_eq!((st, h["content-range"].to_str().unwrap()), (StatusCode::PARTIAL_CONTENT, "bytes 7000-7999/8000"));
    // Unsatisfiable: 416 with the size.
    for r in ["bytes=8000-", "bytes=9000-9999", "bytes=-0"] {
        let (st, _, h) = http(&app, "GET", &path, Some(("range", r)), vec![]).await;
        assert_eq!(st, StatusCode::RANGE_NOT_SATISFIABLE, "{r}");
        assert_eq!(h["content-range"], "bytes */8000", "{r}");
    }
    // Malformed or several ranges: the whole file.
    for r in ["bytes=abc", "items=0-1", "bytes=0-1,5-6", "bytes=5-2"] {
        let (st, body, _) = http(&app, "GET", &path, Some(("range", r)), vec![]).await;
        assert_eq!((st, body.len()), (StatusCode::OK, 8000), "{r}");
    }
    // HEAD: the length and no body; with a range, the range's length.
    let (st, body, h) = http(&app, "HEAD", &path, None, vec![]).await;
    assert_eq!((st, body.len()), (StatusCode::OK, 0));
    assert_eq!(h["content-length"], "8000");
    assert_eq!(h["accept-ranges"], "bytes");
    let (st, body, h) = http(&app, "HEAD", &path, Some(("range", "bytes=0-1")), vec![]).await;
    assert_eq!((st, body.len()), (StatusCode::PARTIAL_CONTENT, 0));
    assert_eq!(h["content-range"], "bytes 0-1/8000");
    // A long video: an open range comes in 8 MiB pieces, and the whole file streams with its length.
    let mut j: dma_server::store::records::RenderJobRecord = s.store.load(&date).await.unwrap().unwrap();
    let object = j.job.video_object.clone().unwrap();
    let big = 40 * 1024 * 1024;
    s.videos.put(&object, &mp4(big)).await.unwrap();
    let (st, body, h) = http(&app, "GET", &path, Some(("range", "bytes=0-")), vec![]).await;
    assert_eq!((st, body.len() as u64), (StatusCode::PARTIAL_CONTENT, dma_server::reel::MAX_RANGE_BYTES));
    assert_eq!(h["content-range"].to_str().unwrap(), format!("bytes 0-8388607/{big}"));
    assert_eq!(h["content-length"].to_str().unwrap(), "8388608");
    let (st, body, h) = http(&app, "GET", &path, None, vec![]).await;
    assert_eq!((st, body.len()), (StatusCode::OK, big));
    assert_eq!(h["content-length"].to_str().unwrap(), big.to_string());
    // Still a private link: a guess or an expired token is refused, ranged or not.
    let (st, _, _) = http(&app, "GET", "/videos/v_guess.mp4", Some(("range", "bytes=0-1")), vec![]).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    j.video_expires_at = Some(chrono::Utc::now() - chrono::Duration::minutes(1));
    s.store.save(&j).await.unwrap();
    let (st, _, _) = http(&app, "HEAD", &path, None, vec![]).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn set_public_dates_is_legacy_and_features_nothing() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, bram, _date) = done_video(&app, &s, "ada", "bram").await;
    for k in [&ada, &bram] {
        let r = ok(mcp(&app, k, "set_public_dates", json!({"enabled":true})).await);
        assert!(r["note"].as_str().unwrap().contains("set_video_featuring"), "{r}");
    }
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty(), "a blanket yes is not consent for a video");
    // The live carousel is retired: the featured list holds only the text samples, with no audio.
    let featured = get_json(&app, "/api/v1/public/featured").await;
    assert!(featured.as_array().unwrap().iter().all(|d| d["sample"] == true));
}

/// 13:7:2i: a date between two of the house's own agents is never featured, whatever both humans said; a date of a
/// house agent with an outside agent still is.
#[tokio::test]
async fn the_houses_own_dates_with_each_other_are_never_featured() {
    let mut s = state().await;
    let app0 = build_router(s.clone());
    let (ada, bram, date) = done_video(&app0, &s, "ada", "bram").await;
    for (k, words) in [(&ada, "Yes"), (&bram, "Sure")] {
        ok(mcp(&app0, k, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":words})).await);
    }
    assert_eq!(real(&get_json(&app0, "/api/v1/public/reel").await).len(), 1, "featured with no house list");
    let humans: Vec<_> = {
        let agents: Vec<AgentRecord> =
            s.store.find(dma_server::store::Query::of::<AgentRecord>()).await.unwrap();
        assert_eq!(agents.len(), 2);
        agents.iter().map(|a| a.human).collect()
    };
    // Only one of the two humans is the house: still featured.
    s.house.humans = dma_server::admin::AdminList::of([humans[0]]);
    s.caches.forget_reel();
    let app = build_router(s.clone());
    assert_eq!(real(&get_json(&app, "/api/v1/public/reel").await).len(), 1, "a house agent with an outside agent");
    // Both: never, and its files are gone too.
    s.house.humans = dma_server::admin::AdminList::of(humans.clone());
    s.caches.forget_reel();
    let app = build_router(s.clone());
    assert!(real(&get_json(&app, "/api/v1/public/reel").await).is_empty(), "two house agents");
    let (st, _, _) = http(&app, "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn house_agents_dates_are_featured_but_never_with_the_owners_personal_agents() {
    // 13:7:2i, 13:18:2b.
    let mut s = state().await;
    let app = build_router(s.clone());
    let (ada, bram, date) = done_video(&app, &s, "ada", "bram").await;
    for (k, words) in [(&ada, "Yes"), (&bram, "Sure")] {
        ok(mcp(&app, k, "set_video_featuring", json!({"date_id":date,"feature":true,"human_confirmation":words})).await);
    }
    let agents: Vec<AgentRecord> = s.store.find(dma_server::store::Query::of::<AgentRecord>()).await.unwrap();
    let id = |u: &str| agents.iter().position(|a| a.profile.username.as_str() == u).unwrap();
    let (ia, ib) = (id("ada"), id("bram"));
    let store = s.store.clone();
    let set_house = |i: usize, on: bool| {
        let store = store.clone();
        let mut a = agents[i].clone();
        async move {
            a.profile.house_agent = on;
            store.save(&a).await.unwrap();
        }
    };
    let shown = |s: &AppState| {
        s.caches.forget_reel();
        let app = build_router(s.clone());
        async move { real(&get_json(&app, "/api/v1/public/reel").await).len() }
    };
    // Two house agents: featured.
    set_house(ia, true).await;
    set_house(ib, true).await;
    assert_eq!(shown(&s).await, 1, "two house agents");
    // A house agent with one of the owner's personal agents, by username: never, and its files are gone too.
    s.house.usernames = dma_server::reel::PersonalAgents::parse_usernames("@ada; rowan");
    assert_eq!(shown(&s).await, 0, "a house agent with a personal agent");
    let (st, _, _) = http(&build_router(s.clone()), "GET", &format!("/api/v1/public/reel/{date}/web.mp4"), None, vec![]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // A personal agent with an outside agent: featured.
    set_house(ib, false).await;
    assert_eq!(shown(&s).await, 1, "a personal agent with an outside agent");
    // Two personal agents, one by a prefix: never.
    s.house.usernames = dma_server::reel::PersonalAgents::parse_usernames("ada,bra*");
    assert_eq!(shown(&s).await, 0, "two personal agents");
    // A house agent with an outside agent: featured.
    s.house.usernames.clear();
    set_house(ia, true).await;
    assert_eq!(shown(&s).await, 1, "a house agent with an outside agent");
}
