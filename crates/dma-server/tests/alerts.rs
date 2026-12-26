// Implements 13:6:7d, 13:10:1b, 13:10:1c, 13:10:1d, 13:10:1e, 13:10:1f — operator alerts: the once-a-day throttle (on the
// emulator too), the threshold maths, scrubbing, the unset-address no-op, and the triggers.
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::alerts::{self, KINDS};
use dma_server::intros::RecordingMailer;
use dma_server::store::{StoreExt, records::{AlertRecord, PendingDeletion, WaitlistRecord}};
use dma_server::voices::MockVoiceLibrary;
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const OPERATOR: &str = "operator@example.com";
const WORKER: &str = "worker-token-for-alert-tests-0123456789";

struct World {
    state: AppState,
    mail: Arc<RecordingMailer>,
    lib: Arc<MockVoiceLibrary>,
}
async fn world(address: bool) -> World {
    let mut state = dma_server::testkit::fresh_state().await;
    let mail = Arc::new(RecordingMailer::default());
    state.mailer = Some(mail.clone());
    let lib = Arc::new(MockVoiceLibrary::default());
    state.voice_library = Some(lib.clone());
    state.worker_token = Some(WORKER.into());
    state.stripe_secret = Some("whsec_alert_tests".into());
    state.alert_email = address.then(|| OPERATOR.to_string());
    World { state, mail, lib }
}
fn sent(w: &World) -> Vec<(String, String, String)> {
    w.mail.0.lock().unwrap().iter().map(|(to, subject, text, _)| (to.clone(), subject.clone(), text.clone())).collect()
}
fn subjects(w: &World) -> Vec<String> {
    sent(w).into_iter().map(|(_, s, _)| s).collect()
}

#[test]
fn thresholds_pick_the_highest_level_reached() {
    assert_eq!(alerts::slot_level(26, 30), None);
    assert_eq!(alerts::slot_level(27, 30), Some(alerts::VOICE_SLOTS_90));
    assert_eq!(alerts::slot_level(30, 30), Some(alerts::VOICE_SLOTS_FULL));
    assert_eq!(alerts::slot_level(5, 0), None, "no limit reported, no alert");
    assert_eq!(alerts::credit_level(79_999, 100_000), None);
    assert_eq!(alerts::credit_level(80_000, 100_000), Some(alerts::CREDITS_80));
    assert_eq!(alerts::credit_level(94_999, 100_000), Some(alerts::CREDITS_80));
    assert_eq!(alerts::credit_level(95_000, 100_000), Some(alerts::CREDITS_95));
    assert_eq!(alerts::credit_level(100_000, 100_000), Some(alerts::CREDITS_EXHAUSTED));
    assert_eq!(alerts::credit_level(130_000, 100_000), Some(alerts::CREDITS_EXHAUSTED));
}

#[test]
fn details_never_carry_addresses_or_keys() {
    let s = alerts::scrub("failed for ada@example.com with key sk_abcdef1234567890 and Bearer dma_site_0123456789 ok");
    assert!(!s.contains('@') && !s.contains("sk_abc") && !s.contains("dma_site_"), "{s}");
    assert!(s.contains("[email]") && s.contains("[secret]") && s.ends_with("ok"));
    assert!(alerts::scrub(&"x".repeat(5000)).len() <= 1500);
    assert!(KINDS.iter().all(|k| k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')));
}

#[tokio::test]
async fn without_an_address_alerts_are_only_logged() {
    let w = world(false).await;
    alerts::notify(&w.state, alerts::RENDER_FAILED, "render x failed").await;
    assert!(sent(&w).is_empty());
    assert!(w.state.store.load::<AlertRecord>(alerts::RENDER_FAILED).await.unwrap().is_none(), "nothing is claimed");
    alerts::check_waitlist(&w.state).await;
    assert!(sent(&w).is_empty());
}

#[tokio::test]
async fn one_email_per_kind_a_day_however_many_servers_notice() {
    let w = world(true).await;
    // Five servers notice at once: one email.
    let calls = (0..5).map(|_| {
        let s = w.state.clone();
        tokio::spawn(async move { alerts::notify(&s, alerts::SWEEP_FAILING, "sweeps failing").await })
    });
    for c in futures::future::join_all(calls).await {
        c.unwrap();
    }
    let mails = sent(&w);
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert_eq!(mails[0].0, OPERATOR);
    assert_eq!(mails[0].1, "sudo.date alert: sweep_failing");
    assert!(mails[0].2.contains("No more sweep_failing alerts will be emailed for 24 hours"));
    let r: AlertRecord = w.state.store.load(alerts::SWEEP_FAILING).await.unwrap().unwrap();
    assert_eq!(r.suppressed, 4);
    // Another kind is not held back.
    alerts::notify(&w.state, alerts::KIT_FAILED, "kit x").await;
    assert_eq!(sent(&w).len(), 2);
    // A day later the kind may be sent again, saying how many were held back.
    let mut r = r;
    r.last_sent_at = Some(chrono::Utc::now() - chrono::Duration::hours(25));
    w.state.store.save(&r).await.unwrap();
    alerts::notify(&w.state, alerts::SWEEP_FAILING, "still failing").await;
    let last = sent(&w).pop().unwrap();
    assert!(last.2.contains("still failing") && last.2.contains("4 more sweep_failing alert(s) were held back"), "{}", last.2);
    assert_eq!(w.state.store.load::<AlertRecord>(alerts::SWEEP_FAILING).await.unwrap().unwrap().suppressed, 0);
}

#[tokio::test]
async fn the_voice_plan_is_watched_for_slots_and_credits() {
    let w = world(true).await;
    {
        let mut l = w.lib.lock();
        l.other_slots = 27;
        l.characters_used = 96_000;
        l.character_limit = 100_000;
    }
    alerts::check_voice_plan(&w.state, true).await;
    let s = subjects(&w);
    assert!(s.contains(&"sudo.date alert: elevenlabs_voice_slots_90".to_string()), "{s:?}");
    assert!(s.contains(&"sudo.date alert: elevenlabs_credits_95".to_string()), "{s:?}");
    assert!(!s.iter().any(|x| x.ends_with("credits_80")), "only the highest level");
    // The sweep reads the plan at most every 30 minutes per server.
    w.lib.lock().characters_used = 100_000;
    alerts::check_voice_plan(&w.state, false).await;
    assert!(!subjects(&w).iter().any(|x| x.ends_with("credits_exhausted")));
    alerts::check_voice_plan(&w.state, true).await;
    assert!(subjects(&w).iter().any(|x| x.ends_with("credits_exhausted")));
}

#[tokio::test]
async fn provider_refusals_alert() {
    let w = world(true).await;
    // A search the provider answers with quota_exceeded, through the site's search route.
    w.lib.lock().search_error = Some(dma_server::voices::QUOTA);
    let app = build_router(w.state.clone());
    let key = onboard(&app).await;
    let res = mcp(&app, &key, "search_voices", json!({"query":"warm"})).await;
    assert_eq!(res["isError"], true, "{res}");
    assert_eq!(subjects(&w), vec!["sudo.date alert: elevenlabs_quota"]);
    // A refused key (only when a library is configured).
    alerts::on_voice_error(&w.state, &dma_server::ApiError::unavailable(dma_server::voices::QUOTA)).await;
    alerts::on_voice_error(&w.state, &dma_server::ApiError::unavailable(dma_server::voices::NO_LIBRARY)).await;
    let s = subjects(&w);
    assert!(s.contains(&"sudo.date alert: elevenlabs_quota".to_string()) && s.contains(&"sudo.date alert: elevenlabs_auth".to_string()), "{s:?}");
    // A worker's speech quota error alerts too, and a final failure alerts as render_failed.
    alerts::on_job_failed(&w.state, alerts::RENDER_FAILED, "render d1", 1, false, "ElevenLabs HTTP 401: quota_exceeded").await;
    assert!(!subjects(&w).iter().any(|x| x.ends_with("render_failed")), "a retry is still left");
    alerts::on_job_failed(&w.state, alerts::RENDER_FAILED, "render d1", 3, true, "ffmpeg exited 1").await;
    let last = sent(&w).pop().unwrap();
    assert_eq!(last.1, "sudo.date alert: render_failed");
    assert!(last.2.contains("render d1 failed after 3 attempt(s): ffmpeg exited 1"));
}

#[tokio::test]
async fn sweeps_erasures_and_the_waitlist_digest() {
    let w = world(true).await;
    alerts::on_sweep(&w.state, true).await;
    alerts::on_sweep(&w.state, true).await;
    alerts::on_sweep(&w.state, false).await;
    alerts::on_sweep(&w.state, true).await;
    alerts::on_sweep(&w.state, true).await;
    assert!(subjects(&w).is_empty(), "two in a row, a success, then two: no alert");
    alerts::on_sweep(&w.state, true).await;
    assert_eq!(subjects(&w), vec!["sudo.date alert: sweep_failing"]);

    let p = PendingDeletion { object: "elevenlabs-voice/abc123".into(), queued_at: chrono::Utc::now() - chrono::Duration::hours(30) };
    w.state.store.save(&p).await.unwrap();
    alerts::check_erasures(&w.state).await;
    let last = sent(&w).pop().unwrap();
    assert_eq!(last.1, "sudo.date alert: erasure_stuck");
    assert!(last.2.contains("stored elevenlabs-voice of a deleted account") && !last.2.contains("abc123"));

    for (i, email) in ["first@example.com", "second@example.com"].iter().enumerate() {
        let r = WaitlistRecord { email: email.to_string(), token_hash: format!("hash{i}"), created_at: chrono::Utc::now() - chrono::Duration::minutes(5) };
        w.state.store.save(&r).await.unwrap();
    }
    alerts::check_waitlist(&w.state).await;
    let last = sent(&w).pop().unwrap();
    assert_eq!(last.1, "sudo.date alert: waitlist_digest");
    assert!(last.2.contains("2 new waitlist sign-up(s)") && last.2.contains("2 on the list") && !last.2.contains('@'), "{}", last.2);
    let n = sent(&w).len();
    alerts::check_waitlist(&w.state).await;
    assert_eq!(sent(&w).len(), n, "at most hourly, and once a day");
}

async fn mcp(app: &axum::Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app
        .clone()
        .oneshot(Request::post("/mcp").header("content-type", "application/json").header("authorization", format!("Bearer {key}")).body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}
async fn onboard(app: &axum::Router) -> String {
    let ok = |r: Value| {
        assert_eq!(r["isError"], false, "{r}");
        r["structuredContent"].clone()
    };
    let key = ok(mcp(app, "none", "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    let policy = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":"ada","agent_display_name":"Ada","agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":policy,
        "match_profile":{"display_first_name":"Ada","age":31,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Ada","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn post(app: &axum::Router, path: &str, headers: &[(&str, &str)], body: String) -> StatusCode {
    let mut r = Request::post(path).header("content-type", "application/json");
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    app.clone().oneshot(r.body(Body::from(body)).unwrap()).await.unwrap().status()
}

#[tokio::test]
async fn the_worker_and_stripe_routes_alert() {
    let w = world(true).await;
    let app = build_router(w.state.clone());
    let auth = format!("Bearer {WORKER}");
    let body = json!({"kind":"generation_cap_reached","detail":"a run was refused at its 1.00 USD cap (fal)"}).to_string();
    assert_eq!(post(&app, "/api/v1/worker/alert", &[], body.clone()).await, StatusCode::UNAUTHORIZED);
    assert_eq!(post(&app, "/api/v1/worker/alert", &[("authorization", &auth)], json!({"kind":"render_failed","detail":"x"}).to_string()).await, StatusCode::BAD_REQUEST, "the worker cannot send other kinds");
    assert_eq!(post(&app, "/api/v1/worker/alert", &[("authorization", &auth)], body).await, StatusCode::OK);
    assert_eq!(subjects(&w), vec!["sudo.date alert: generation_cap_reached"]);
    let st = post(&app, "/api/v1/webhooks/stripe", &[("stripe-signature", "t=1,v1=bad")], json!({"id":"evt_1"}).to_string()).await;
    assert!(st.is_client_error());
    assert_eq!(subjects(&w).last().unwrap(), "sudo.date alert: stripe_webhook_signature");
}

/// 13:6:7d: the sweep records that it ran, and the watch, on its own schedule, alerts once no sweep has run for 30
/// minutes (as when a deploy left `dma-sweep` paused for 8 hours on 2026-12-11).
#[tokio::test]
async fn the_sweep_watch_alerts_when_no_sweep_has_run_for_30_minutes() {
    use dma_server::store::records::SweepMeta;
    let now = chrono::Utc::now();
    assert!(alerts::stalled(Some(now - chrono::Duration::minutes(29)), now).is_none());
    let d = alerts::stalled(Some(now - chrono::Duration::minutes(31)), now).unwrap();
    assert!(d.contains("31 minutes") && d.contains("gcloud scheduler jobs resume dma-sweep"), "{d}");
    assert!(alerts::stalled(None, now).is_some());
    assert!(KINDS.contains(&alerts::SWEEP_STALLED));

    let w = world(true).await;
    let app = build_router(w.state.clone());
    let auth = format!("Bearer {WORKER}");
    assert_eq!(post(&app, "/api/v1/worker/sweep-watch", &[], String::new()).await, StatusCode::UNAUTHORIZED);
    // A sweep records itself; the watch is then quiet.
    assert_eq!(post(&app, "/api/v1/worker/sweep", &[("authorization", &auth)], String::new()).await, StatusCode::OK);
    let beat = w.state.store.load::<SweepMeta>("sweep").await.unwrap().expect("the sweep recorded itself");
    assert!(now - beat.last_at < chrono::Duration::minutes(1));
    assert_eq!(post(&app, "/api/v1/worker/sweep-watch", &[("authorization", &auth)], String::new()).await, StatusCode::OK);
    assert!(subjects(&w).iter().all(|s| !s.contains("sweep_stalled")), "{:?}", subjects(&w));
    // Forty minutes without one: the operator hears, once a day.
    w.state.store.save(&SweepMeta { last_at: now - chrono::Duration::minutes(40) }).await.unwrap();
    for _ in 0..2 {
        assert_eq!(post(&app, "/api/v1/worker/sweep-watch", &[("authorization", &auth)], String::new()).await, StatusCode::OK);
    }
    let stalled: Vec<_> = subjects(&w).into_iter().filter(|s| s == "sudo.date alert: sweep_stalled").collect();
    assert_eq!(stalled.len(), 1);
    let text = sent(&w).into_iter().find(|(_, s, _)| s.ends_with("sweep_stalled")).unwrap().2;
    assert!(text.contains("40 minutes"), "{text}");
}
