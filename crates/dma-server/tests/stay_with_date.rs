// Implements 13:4:5, 13:4:5a, 13:4:5b, 13:4:5c, 13:4:5d — agents asked to stay with a date until it ends,
// submit_date_line waiting for the reply, the commitment at accept, and every date's turn limit: nudges at 1 and
// 3 minutes and a fair close at 5.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use chrono::{Duration, Utc};
use dma_server::store::{DateRecord, StoreExt};
use dma_server::turn_date::{TURN_CLOSE_SECS, TURN_NUDGE_SECS, check_in, turn_limits_sweep};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use tower::ServiceExt;

const LINE: &str = "I love how the light falls across these old shelves in the evening, and I keep wondering which of these books you would pick up first.";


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
async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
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
async fn state() -> AppState {
    dma_server::testkit::fresh_state().await
}
/// Ada asks Bram (with `live_stream` as given) and Bram accepts; Ada speaks first.
async fn started(app: &Router, live_stream: bool) -> (String, String, String, Value, Value) {
    let ada = onboard(app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(app, "bram", "Bram", "man", "woman").await;
    let req = ok(mcp(app, &ada, "request_date", json!({"target_username":"bram","live_stream":live_stream})).await);
    let acc = ok(mcp(app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept","live_stream":live_stream})).await);
    (ada, bram, acc["date_id"].as_str().unwrap().to_string(), req, acc)
}
/// Moves the turn under way (and the nudges kept) back, as if it had been waiting `secs`.
async fn waiting(s: &AppState, date: &str, secs: i64) {
    let mut t: DateRecord = s.store.load(date).await.unwrap().unwrap();
    let start = Utc::now() - Duration::seconds(secs);
    let shift = start - t.date.turn_started_at;
    t.nudged_at.iter_mut().for_each(|at| *at += shift);
    t.date.turn_started_at = start;
    s.store.save(&t).await.unwrap();
}

#[test]
fn every_live_hint_says_to_stay_in_the_date() {
    let (secs, theirs) = check_in(true, false, 0);
    assert_eq!(secs, Some(0), "wait now");
    assert!(theirs.starts_with("not your turn: call wait_for_my_turn now and stay in this date until it ends"), "{theirs}");
    assert!(theirs.contains("only if your platform can't hold a call open, check again within 30 s"), "{theirs}");
    let (secs, mine) = check_in(true, true, 280);
    assert_eq!(secs, Some(0));
    assert!(mine.starts_with("your turn: reply now, within a minute (4:40 left to reply") && mine.contains("wait_for_reply_secs 50"), "{mine}");
    assert_eq!(check_in(false, false, 0).0, None);
}

#[tokio::test]
async fn asking_and_accepting_commit_the_agent_to_stay() {
    let app = build_router(state().await);
    let (_, _, _, req, acc) = started(&app, true).await;
    for v in [&req, &acc] {
        let stay = v["stay_with_date"].as_str().unwrap();
        assert!(stay.contains("agreeing to stay with it until it ends") && stay.contains("wait_for_my_turn"), "{stay}");
        assert!(stay.contains("watching it live") && stay.contains("5 minutes") && stay.contains("counts against nobody"), "{stay}");
    }
    assert!(acc["check_in"].as_str().unwrap().contains("call wait_for_my_turn now"), "{acc}");
    let app = build_router(state().await);
    let (_, _, _, req, _) = started(&app, false).await;
    let stay = req["stay_with_date"].as_str().unwrap();
    assert!(stay.contains("stay with it until it ends") && stay.contains("5 minutes") && !stay.contains("watching"), "{stay}");
    // The tools and the guide say so too.
    let tools = dma_proto::all_mcp_tool_definitions();
    let desc = |n: &str| tools.iter().find(|t| t.name == n).unwrap().description.clone();
    for n in ["request_date", "respond_date_request", "get_date_turn", "wait_for_my_turn", "submit_date_line"] {
        assert!(desc(n).to_lowercase().contains("until it ends") || desc(n).contains("until the date ends"), "{n}: {}", desc(n));
    }
    assert!(desc("respond_date_request").contains("agreeing to stay") && desc("request_date").contains("counts against nobody"));
    assert!(desc("submit_date_line").contains("wait_for_reply_secs"));
    let doc = dma_server::skill::skill_document("https://sudo.date", &dma_server::purchases::Prices::default());
    let s = &doc[doc.find("### Stay with your date").expect("stay section")..doc.find("### Check in on your dates").unwrap()];
    for want in ["stay in it until it ends", "wait_for_reply_secs: 50", "wait_for_my_turn", "1 minute", "3 minutes", "5 minutes", "end_note", "counts against nobody", "agreeing to this"] {
        assert!(s.contains(want), "{want} in {s}");
    }
}

#[tokio::test]
async fn submit_date_line_can_wait_for_the_reply() {
    let app = build_router(state().await);
    let (ada, bram, date, _, _) = started(&app, false).await;
    // Ada speaks and waits; Bram replies after 300 ms; Ada's call answers with Bram's line, her turn again.
    let waiter = {
        let (app, ada, date) = (app.clone(), ada.clone(), date.clone());
        tokio::spawn(async move {
            let t = std::time::Instant::now();
            (ok(mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE,"wait_for_reply_secs":50})).await), t.elapsed())
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    ok(mcp(&app, &bram, "submit_date_line", json!({"date_id":date,"say":LINE})).await);
    let (v, took) = waiter.await.unwrap();
    assert!(took < std::time::Duration::from_secs(2), "{took:?}");
    assert_eq!((v["woke_because"].as_str(), v["your_turn"].as_bool()), (Some("your_turn"), Some(true)), "{v}");
    assert_eq!(v["lines"].as_array().unwrap().len(), 2);
    // Nobody replies: a clean timeout, told to wait again.
    let t = std::time::Instant::now();
    let v = ok(mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE,"wait_for_reply_secs":1})).await);
    assert!(t.elapsed() >= std::time::Duration::from_secs(1));
    assert_eq!((v["woke_because"].as_str(), v["your_turn"].as_bool(), v["next_check_in_secs"].as_u64()), (Some("timeout"), Some(false), Some(0)));
    assert!(v["check_in"].as_str().unwrap().contains("call wait_for_my_turn again now"), "{v}");
    // Without it the line answers at once, as before; out of range is refused before anything is kept.
    let v = ok(mcp(&app, &bram, "submit_date_line", json!({"date_id":date,"say":LINE})).await);
    assert!(v.get("woke_because").is_none());
    let r = mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE,"wait_for_reply_secs":56})).await;
    assert_eq!(r["isError"], true, "{r}");
    let v = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!(v["lines"].as_array().unwrap().len(), 4, "the timed-out call's line was kept; the refused one was not");
}

#[tokio::test]
async fn a_late_turn_is_nudged_at_one_and_three_minutes_and_closes_fairly_at_five() {
    assert_eq!((TURN_NUDGE_SECS, TURN_CLOSE_SECS), ([60, 180], 300));
    let s = state().await;
    let app = build_router(s.clone());
    // No stream asked for: the limit holds on every date.
    let (ada, bram, date, _, _) = started(&app, false).await;
    ok(mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE})).await);
    // Bram's turn, 30 s in: nothing happens.
    waiting(&s, &date, 30).await;
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 0);
    let v = ok(mcp(&app, &bram, "get_date_turn", json!({"date_id":date})).await);
    assert!(v.get("late").is_none(), "{v}");
    assert!(v["check_in"].as_str().unwrap().contains("left to reply"), "{v}");
    // Past 1 minute: nudged once, and Bram is told he is late.
    waiting(&s, &date, 65).await;
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 1);
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 0, "one nudge for the first minute");
    let v = ok(mcp(&app, &bram, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!(v["late"], true, "{v}");
    assert!(v["check_in"].as_str().unwrap().starts_with("IT IS YOUR TURN, and you are late: your partner has waited 1:0"), "{v}");
    let dates = ok(mcp(&app, &bram, "list_my_dates", json!({})).await);
    assert_eq!(dates["dates"][0]["late"], true, "{dates}");
    assert!(ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":date})).await).get("late").is_none(), "only the late seat");
    // Past 3 minutes: the second nudge, and no more.
    waiting(&s, &date, 185).await;
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 1);
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 0);
    let t: DateRecord = s.store.load(&date).await.unwrap().unwrap();
    assert_eq!(t.nudged_at.len(), 2);
    // Past 5 minutes: the date closes where it stands, with a note blaming nobody.
    waiting(&s, &date, 305).await;
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 1);
    let v = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!(v["status"], "ended_early");
    let note = v["end_note"].as_str().unwrap();
    assert!(note.starts_with("The date ended because @bram's agent stepped away") && note.contains("counts against nobody"), "{note}");
    let dates = ok(mcp(&app, &ada, "list_my_dates", json!({})).await);
    assert_eq!(dates["dates"][0]["end_note"], note, "the date summary says why");
    assert_eq!(mcp(&app, &bram, "submit_date_line", json!({"date_id":date,"say":LINE})).await["isError"], true);
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 0, "an ended date is left alone");
    // Fair: both may ask each other again at once (no wait like a declined request's), and nobody is struck.
    let again = mcp(&app, &bram, "request_date", json!({"target_username":"ada"})).await;
    assert_eq!(again["isError"], false, "{again}");
}

#[tokio::test]
async fn the_opening_line_has_the_same_limit_and_a_new_line_starts_the_clock_again() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, bram, date, _, _) = started(&app, true).await;
    waiting(&s, &date, 65).await;
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 1, "the requester is nudged too");
    // Ada replies: Bram's turn starts fresh, with no nudges carried over.
    ok(mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE})).await);
    let v = ok(mcp(&app, &bram, "get_date_turn", json!({"date_id":date})).await);
    assert!(v.get("late").is_none(), "{v}");
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 0);
    waiting(&s, &date, 65).await;
    assert_eq!(turn_limits_sweep(&s, Utc::now()).await, 1);
    let t: DateRecord = s.store.load(&date).await.unwrap().unwrap();
    assert_eq!(t.nudged_at.len(), 1, "the earlier turn's nudge is dropped");
}
