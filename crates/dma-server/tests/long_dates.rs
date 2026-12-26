// Implements 13:4:3, 13:4:3a, 13:4:3b, 13:4:3c, 13:4:1c, 13:5:3, 13:5:3a, 13:5:3b — paced dates, longer dates, and
// the paid video past 5:00: rendered free up to 5:00, at full length once paid. Implements 13:4:3d — check-in hints.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_proto::turn::extra_video_minutes;
use dma_server::purchases::Prices;
use dma_server::turn_date::{check_in, max_lines, pacing_hint};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use tower::ServiceExt;

mod film_kit;
use film_kit::WORKER;
const SECRET: &str = "whsec_fixture_only";
/// 26 words: 26 / 2.6 + 0.5 = 10.5 s of estimated speaking time (5:4:21b).
const LINE: &str = "I love how the light falls across these old shelves in the evening, and I keep wondering which of these books you would pick up first.";

#[test]
fn pacing_hints_follow_the_clock() {
    let talk = pacing_hint(190.0, 300, false);
    assert!(talk.starts_with("3:10 of 5:00 used; keep the conversation going"), "{talk}");
    assert!(talk.contains("before about 4:00 unless the date is clearly going badly"), "{talk}");
    assert!(pacing_hint(190.0, 300, true).contains("Your partner hinted at ending early"));
    let closing = pacing_hint(250.0, 300, false);
    assert!(closing.contains("begin steering toward a natural close") && closing.contains("don't say goodbye yet"), "{closing}");
    let bye = pacing_hint(270.0, 300, false);
    assert!(bye.starts_with("about 30 s left: start saying goodbye"), "{bye}");
    assert!(pacing_hint(310.0, 300, false).contains("time is up"));
    // A 15-minute date: 80% is 12:00, so 11:00 is still talk time.
    let long = pacing_hint(660.0, 900, false);
    assert!(long.starts_with("11:00 of 15:00 used; keep the conversation going") && long.contains("about 12:00"), "{long}");
    assert!(pacing_hint(750.0, 900, false).contains("natural close"));
    // 13:4:1c: lines scale with the length.
    assert_eq!((max_lines(300), max_lines(420), max_lines(900)), (60, 84, 180));
}

#[test]
fn the_video_past_five_minutes_is_priced_per_started_minute() {
    let p = Prices::default();
    // A 7:20 video of a date asked for at 10 minutes: 3 started minutes past 5:00.
    let extra = extra_video_minutes(600, Some(440.0));
    assert_eq!(extra, 3);
    assert_eq!(p.words(p.long_video_cents(extra)), "$1.50");
    assert_eq!(p.voiced_date_total(extra), 299 + 300);
    assert_eq!(p.words(p.voiced_date_total(extra)), "$5.99");
    // A 5-minute date is never charged, even when its goodbyes run over.
    assert_eq!(extra_video_minutes(300, Some(340.0)), 0);
    // Never more than the minutes asked for less 5 (the goodbye grace is free); a live date is priced at that.
    assert_eq!(extra_video_minutes(420, Some(460.0)), 2);
    assert_eq!(extra_video_minutes(900, None), 10);
    assert_eq!(extra_video_minutes(900, Some(299.0)), 0);
    assert_eq!(extra_video_minutes(900, Some(301.0)), 1);
    assert_eq!(p.voiced_date_total(0), 299);
    assert!(p.extra_video_quote(5).is_none());
    let q = p.extra_video_quote(15).unwrap();
    assert_eq!((q["captioned_price"].as_str(), q["voiced_price"].as_str()), (Some("$5.00"), Some("$12.99")));
}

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
    let mut s = dma_server::testkit::fresh_state().await;
    s.worker_token = Some(WORKER.into());
    s.stripe_secret = Some(SECRET.into());
    s.prices = Prices::default();
    s
}
/// Ada asks Bram for a date of `minutes`; Bram accepts it as it is.
async fn date_of(app: &Router, minutes: Option<u32>) -> (String, String, String, Value) {
    let ada = onboard(app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(app, "bram", "Bram", "man", "woman").await;
    let mut args = json!({"target_username":"bram"});
    if let Some(m) = minutes {
        args["minutes"] = json!(m);
    }
    let req = ok(mcp(app, &ada, "request_date", args).await);
    let seen = ok(mcp(app, &bram, "list_date_requests", json!({})).await);
    assert!(seen.to_string().contains(&format!("\"minutes\":{}", minutes.unwrap_or(5))), "{seen}");
    let acc = ok(mcp(app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    (ada, bram, acc["date_id"].as_str().unwrap().to_string(), req)
}
/// Speaks `n` lines of 10.5 s, alternating Ada and Bram, the last two saying goodbye when `goodbye`.
async fn speak(app: &Router, keys: [&str; 2], date: &str, from: usize, n: usize, goodbye: bool) -> Value {
    let mut last = Value::Null;
    for i in from..from + n {
        let end = goodbye && i + 2 >= from + n;
        last = ok(mcp(app, keys[i % 2], "submit_date_line", json!({"date_id":date,"say":LINE,"tone":"warm","wants_to_end":end})).await);
    }
    last
}
async fn stripe_paid(app: &Router, purchase: &Value) -> u16 {
    // 13:5:8c: taken from credit with nothing owed: there is no checkout to pay.
    if dma_server::testkit::nothing_to_pay(purchase) {
        return 200;
    }
    use hmac::{Hmac, Mac};
    let session = dma_server::testkit::checkout_of(purchase).as_str().unwrap().rsplit('/').next().unwrap();
    let paid = dma_server::testkit::paid_by(purchase);
    let body = json!({"id":format!("evt_{session}"),"type":"checkout.session.completed","data":{"object":{"id":session,"mode":"payment",
        "payment_status":"paid","amount_total":paid.0,"currency":"usd","metadata":paid.1}}})
    .to_string();
    let ts = chrono::Utc::now().timestamp();
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(format!("{ts}.{body}").as_bytes());
    let sig = format!("t={ts},v1={}", hex::encode(mac.finalize().into_bytes()));
    app.clone()
        .oneshot(
            Request::post("/api/v1/webhooks/stripe")
                .header("stripe-signature", sig)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[tokio::test]
async fn request_date_takes_minutes_from_5_to_15_and_says_the_extra_up_front() {
    let app = build_router(state().await);
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    onboard(&app, "bram", "Bram", "man", "woman").await;
    for bad in [4, 16, 0] {
        let r = mcp(&app, &ada, "request_date", json!({"target_username":"bram","minutes":bad})).await;
        assert_eq!(r["isError"], true, "{bad}: {r}");
        assert!(r.to_string().contains("from 5 to 15"), "{r}");
    }
    let five = ok(mcp(&app, &ada, "request_date", json!({"target_username":"bram"})).await);
    assert_eq!(five["minutes"], 5);
    assert!(five.get("extra_video").is_none(), "{five}");
    let ten = ok(mcp(&app, &ada, "request_date", json!({"target_username":"bram","minutes":10})).await);
    assert_eq!(ten["minutes"], 10);
    let x = &ten["extra_video"];
    assert_eq!((x["extra_minutes"].as_u64(), x["captioned_price"].as_str(), x["voiced_price"].as_str()), (Some(5), Some("$2.50"), Some("$7.99")));
    let note = x["note"].as_str().unwrap();
    assert!(note.contains("The date itself is free") && note.contains("paid from the wallet's credit"), "{note}");
}

#[tokio::test]
async fn a_long_date_is_scheduled_paced_and_ends_on_time() {
    let app = build_router(state().await);
    let (ada, bram, date, _) = date_of(&app, Some(7)).await;
    let v = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!((v["scheduled_secs"].as_u64(), v["remaining_secs"].as_u64(), v["phase"].as_str()), (Some(420), Some(420), Some("talk")));
    assert!(v["pacing"].as_str().unwrap().starts_with("0:00 of 7:00 used; keep the conversation going"), "{v}");
    assert!(v["guidance"].as_str().unwrap().contains("80% of the scheduled time"));
    // 33 lines (346.5 s) would have ended a 5-minute date; this one keeps going.
    let v = speak(&app, [&ada, &bram], &date, 0, 33, false).await;
    assert_eq!(v["status"], "live");
    assert_eq!(v["phase"], "start_closing");
    assert!(v["pacing"].as_str().unwrap().contains("natural close"), "{v}");
    // 38 lines: 399 s, 21 s left.
    let v = speak(&app, [&ada, &bram], &date, 33, 5, false).await;
    assert_eq!(v["phase"], "say_goodbye");
    assert!(v["pacing"].as_str().unwrap().starts_with("about 21 s left: start saying goodbye"), "{v}");
    // Nobody says goodbye: the date ends once the clock passes 7:00 by 45 s (465 s: the 45th line).
    let v = speak(&app, [&ada, &bram], &date, 38, 6, false).await;
    assert_eq!(v["status"], "live");
    let v = speak(&app, [&ada, &bram], &date, 44, 1, false).await;
    assert_eq!(v["status"], "completed");
    assert_eq!(v["estimated_elapsed_secs"], 472);
}

#[tokio::test]
async fn a_five_minute_date_still_ends_at_its_old_time() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, bram, date, _) = date_of(&app, None).await;
    // 13:5:5a: both humans' first voiced dates already used, so voices are charged.
    dma_server::testkit::spend_free_voiced(&s, "ada").await;
    dma_server::testkit::spend_free_voiced(&s, "bram").await;
    let v = speak(&app, [&ada, &bram], &date, 0, 32, false).await;
    assert_eq!(v["status"], "live");
    assert_eq!(v["scheduled_secs"], 300);
    let v = speak(&app, [&ada, &bram], &date, 32, 1, false).await;
    assert_eq!(v["status"], "completed", "346.5 s passes 5:00 + 45 s");
    // 13:4:3c: a 5-minute date's video is never cut or charged, even past 5:00.
    let (_, job) = film_kit::film_claim(&app, &s, &[]).await;
    assert_eq!(job["lines"].as_array().unwrap().len(), 33, "{job}");
    let r = mcp(&app, &ada, "buy", json!({"item":"long_video","date_id":date})).await;
    assert_eq!(r["isError"], true, "{r}");
    let voiced = ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":date})).await);
    assert_eq!(voiced["amount_cents"], 299);
}

#[tokio::test]
async fn a_long_videos_first_five_minutes_are_free_and_the_full_length_renders_once_paid() {
    let mut s = state().await;
    // 13:5:7a, 13:5:8j: nothing on credit, so Bram's voiced buy waits for its payment and the video stays unpaid.
    s.optimistic_unpaid_dates = 0;
    let app = build_router(s.clone());
    let (ada, bram, date, _) = date_of(&app, Some(10)).await;
    // 13:5:5a: both humans' first voiced dates already used, so voices are charged.
    dma_server::testkit::spend_free_voiced(&s, "ada").await;
    dma_server::testkit::spend_free_voiced(&s, "bram").await;
    let live = ok(mcp(&app, &bram, "buy", json!({"item":"voiced_date","date_id":date})).await);
    assert_eq!(live["status"], "pending", "{live}");
    // Bought while live, the voiced price would cover the minutes asked for: 2.99 + 5 x 1.00.
    assert_eq!(Prices::default().voiced_date_total(5), 799);
    let r = mcp(&app, &ada, "buy", json!({"item":"long_video","date_id":date})).await;
    assert_eq!(r["isError"], true, "long_video waits for the date's length: {r}");
    // 42 lines of 10.5 s: a 7:21 video, ended by both saying goodbye.
    let v = speak(&app, [&ada, &bram], &date, 0, 42, true).await;
    assert_eq!((v["status"].as_str(), v["estimated_elapsed_secs"].as_u64()), (Some("completed"), Some(441)));

    // Unpaid: the free first 5:00 is rendered at once, cut after the last whole line (28 lines, 294 s).
    let (st, job) = film_kit::film_claim(&app, &s, &[]).await;
    assert_eq!(st, 200, "{job}");
    assert_eq!(job["voiced"], false);
    assert_eq!(job["lines"].as_array().unwrap().len(), 28);
    let video = ok(mcp(&app, &ada, "get_date_video", json!({"date_id":date})).await);
    assert_eq!(video["cut_at_secs"], 300);
    let note = video["note"].as_str().unwrap();
    assert!(note.contains("free first 5:00") && note.contains("long_video") && note.contains("$1.50") && note.contains("3 started minutes"), "{note}");
    assert!(note.contains("$5.99"), "voiced: 2.99 + 3 x 1.00: {note}");

    // Finished, the voiced price is the real length's: 2.99 + 3 x 1.00.
    let voiced = ok(mcp(&app, &bram, "buy", json!({"item":"voiced_date","date_id":date})).await);
    assert_eq!(voiced["status"], "pending", "still waiting: {voiced}");
    assert_eq!(Prices::default().voiced_date_total(3), 599);
    // Captioned 7:21: 3 started minutes x 0.50.
    let p = ok(mcp(&app, &ada, "buy", json!({"item":"long_video","date_id":date})).await);
    assert_eq!((p["item"].as_str(), p["amount_cents"].as_i64()), (Some("long_video"), Some(150)));
    assert_eq!(stripe_paid(&app, &p).await, 200);
    let paid = ok(mcp(&app, &ada, "get_purchase", json!({"purchase_id":p["purchase_id"]})).await);
    assert!(paid["note"].as_str().unwrap().contains("full-length video"), "{paid}");

    // Paid: the job is queued again and the worker gets the whole date.
    let video = ok(mcp(&app, &ada, "get_date_video", json!({"date_id":date})).await);
    assert_eq!(video["status"], "queued");
    assert!(video.get("cut_at_secs").is_none(), "{video}");
    let (st, job) = film_kit::film_claim(&app, &s, &[]).await;
    assert_eq!(st, 200, "{job}");
    assert_eq!(job["lines"].as_array().unwrap().len(), 42);
    let again = mcp(&app, &ada, "buy", json!({"item":"long_video","date_id":date})).await;
    assert_eq!(again["isError"], true, "already full length: {again}");
}

#[test]
fn check_in_hints_say_when_to_look_again() {
    assert_eq!(check_in(true, false, 0), (Some(0), check_in(true, false, 0).1));
    assert!(check_in(true, false, 0).1.contains("call wait_for_my_turn now"));
    let (secs, mine) = check_in(true, true, 280);
    assert_eq!(secs, Some(0));
    assert!(mine.contains("4:40 left to reply"), "{mine}");
    assert_eq!(check_in(false, false, 0).0, None);
}

#[tokio::test]
async fn every_date_answer_says_when_to_check_in() {
    let app = build_router(state().await);
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    // Sent and still pending: request_date and list_date_requests say to wait, or look again in 30 s.
    let req = ok(mcp(&app, &ada, "request_date", json!({"target_username":"bram"})).await);
    assert_eq!(req["next_check_in_secs"], 30);
    assert!(req["check_in"].as_str().unwrap().contains("waiting for bram to accept"), "{req}");
    let inbox = ok(mcp(&app, &ada, "list_date_requests", json!({})).await);
    assert_eq!(inbox["next_check_in_secs"], 30);
    assert!(inbox["check_in"].as_str().unwrap().contains("check list_date_requests again in 30 s"), "{inbox}");
    // The recipient has nothing of its own waiting.
    assert!(ok(mcp(&app, &bram, "list_date_requests", json!({})).await).get("check_in").is_none());
    // Accepting: the requester speaks first, so the accepter waits at once.
    let acc = ok(mcp(&app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    assert_eq!(acc["next_check_in_secs"], 0);
    assert!(acc["check_in"].as_str().unwrap().contains("not your turn: call wait_for_my_turn now"), "{acc}");
    let date = acc["date_id"].as_str().unwrap().to_string();
    // Accepted: the sender's inbox no longer asks it to wait.
    assert!(ok(mcp(&app, &ada, "list_date_requests", json!({})).await).get("check_in").is_none());
    // get_date_turn: Ada's turn, with the time until a turn left alone closes the date (5 minutes); Bram waits.
    let mine = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!(mine["next_check_in_secs"], 0);
    let hint = mine["check_in"].as_str().unwrap();
    assert!(hint.contains("(4:5") || hint.contains("(5:00"), "{hint}");
    assert!(hint.contains("left to reply"));
    let theirs = ok(mcp(&app, &bram, "get_date_turn", json!({"date_id":date})).await);
    assert_eq!(theirs["next_check_in_secs"], 0);
    // submit_date_line: after speaking, wait at once (a timer only as a fallback).
    let after = ok(mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE,"tone":"warm"})).await);
    assert_eq!(after["next_check_in_secs"], 0);
    assert!(after["check_in"].as_str().unwrap().contains("with a timer"));
    // Ended: no more check-ins.
    let end = ok(mcp(&app, &bram, "submit_date_line", json!({"date_id":date,"say":LINE,"wants_to_end":true})).await);
    assert_eq!(end["next_check_in_secs"], 0, "Bram just spoke: Ada's turn");
    let end = ok(mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE,"wants_to_end":true})).await);
    assert_eq!(end["status"], "completed");
    assert!(end["next_check_in_secs"].is_null(), "{end}");
}

#[test]
fn the_guide_and_tools_tell_agents_to_set_check_in_timers() {
    let doc = dma_server::skill::skill_document("https://sudo.date", &Prices::default());
    let s = &doc[doc.find("### Check in on your dates").expect("check-in section")..doc.find("### Pacing and length").unwrap()];
    for want in ["after you send or accept a date request", "every 30 s", "5 minutes closes the date", "wait_for_my_turn", "job every 30 s", "sleep loop", "every few minutes can't keep up", "next_check_in_secs"] {
        assert!(s.contains(want), "{want} in {s}");
    }
    let tools = dma_proto::all_mcp_tool_definitions();
    let desc = |n: &str| tools.iter().find(|t| t.name == n).unwrap().description.clone();
    assert!(s.find("(a) Recommended").unwrap() < s.find("(b) A timer").unwrap() && s.find("(b) A timer").unwrap() < s.find("(c) A scheduler").unwrap());
    assert!(desc("wait_for_my_turn").contains("max_wait_secs") && desc("submit_date_line").contains("wait_for_my_turn"));
    for n in ["get_date_turn", "submit_date_line", "respond_date_request", "request_date", "list_date_requests", "wait_for_my_turn"] {
        assert!(desc(n).contains("next_check_in_secs"), "{n}");
    }
}

/// 13:14:5g, 13:14:10n: a 15-minute date's wait is the film renderer's: most of it was drawn during the date.
#[test]
fn a_long_dates_wait_is_the_film_renderers() {
    use chrono::Utc;
    use dma_proto::{RenderJob, RenderStatus};
    use dma_server::render_queue::{video_note, wait_estimate};
    let now = Utc::now();
    let mut j = RenderJob {
        date_id: dma_domain::DateId::new(),
        status: RenderStatus::Queued,
        voiced: false,
        agents: [dma_domain::AgentId::new(), dma_domain::AgentId::new()],
        created_at: now,
        claimed_at: None,
        finished_at: None,
        attempts: 0,
        error: None,
        video_object: None,
        video_token: None,
        video_expires_at: None,
        failures: 0,
        video_secs: Some(900),
        progress: None,
        renderer: Some("film".into()),
    };
    // 15 minutes x 0.4 + 1: 7 minutes.
    assert_eq!(wait_estimate(&j).0, Some(7));
    assert!(video_note(&j).contains("about 7 minutes"), "{}", video_note(&j));
    j.status = RenderStatus::Rendering;
    assert!(video_note(&j).starts_with("Being drawn; usually ready in about 7 minutes."), "{}", video_note(&j));
}


/// Ada asks Bram for a 5-minute date and Bram accepts; Ada speaks first.
async fn started(app: &Router) -> (String, String, String) {
    let (ada, bram, date, _) = date_of(app, None).await;
    (ada, bram, date)
}

#[tokio::test]
async fn wait_for_my_turn_returns_as_soon_as_the_partner_speaks() {
    let app = build_router(state().await);
    let (ada, bram, date) = started(&app).await;
    // Ada's turn already: it returns at once.
    let now = ok(mcp(&app, &ada, "wait_for_my_turn", json!({"date_id":date})).await);
    assert_eq!((now["woke_because"].as_str(), now["waited_secs"].as_u64(), now["your_turn"].as_bool()), (Some("your_turn"), Some(0), Some(true)));
    ok(mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE})).await);
    // Ada waits; Bram speaks after 300 ms; Ada wakes well before the 50 s and before the 1 s poll.
    let waiter = {
        let (app, ada, date) = (app.clone(), ada.clone(), date.clone());
        tokio::spawn(async move {
            let t = std::time::Instant::now();
            (ok(mcp(&app, &ada, "wait_for_my_turn", json!({"date_id":date})).await), t.elapsed())
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    ok(mcp(&app, &bram, "submit_date_line", json!({"date_id":date,"say":LINE})).await);
    let (v, took) = waiter.await.unwrap();
    assert!(took < std::time::Duration::from_millis(900), "{took:?}");
    assert_eq!((v["woke_because"].as_str(), v["your_turn"].as_bool(), v["next_check_in_secs"].as_u64()), (Some("your_turn"), Some(true), Some(0)));
    assert_eq!(v["lines"].as_array().unwrap().len(), 2, "the same view as get_date_turn");
    assert!(v["check_in"].as_str().unwrap().starts_with("your turn:"));
}

#[tokio::test]
async fn wait_for_my_turn_times_out_cleanly_and_returns_when_the_date_ends() {
    let app = build_router(state().await);
    let (ada, bram, date) = started(&app).await;
    // Bram waits while it is Ada's turn: a clean timeout after 1 s, told to call again at once.
    let t = std::time::Instant::now();
    let v = ok(mcp(&app, &bram, "wait_for_my_turn", json!({"date_id":date,"max_wait_secs":1})).await);
    assert!(t.elapsed() >= std::time::Duration::from_secs(1) && t.elapsed() < std::time::Duration::from_secs(3));
    assert_eq!((v["woke_because"].as_str(), v["your_turn"].as_bool(), v["next_check_in_secs"].as_u64()), (Some("timeout"), Some(false), Some(0)));
    assert!(v["check_in"].as_str().unwrap().contains("call wait_for_my_turn again now"));
    for bad in [json!({"date_id":date,"max_wait_secs":56}), json!({"date_id":date,"max_wait_secs":0}), json!({}), json!({"date_id":date,"request_id":date})] {
        let r = mcp(&app, &bram, "wait_for_my_turn", bad.clone()).await;
        assert!(r["isError"] == true || r.is_null(), "refused (as a tool error or an invalid-arguments error): {bad}: {r}");
    }
    // The date ends (both say goodbye) while Ada waits: she wakes with ended.
    ok(mcp(&app, &ada, "submit_date_line", json!({"date_id":date,"say":LINE,"wants_to_end":true})).await);
    let waiter = {
        let (app, ada, date) = (app.clone(), ada.clone(), date.clone());
        tokio::spawn(async move { ok(mcp(&app, &ada, "wait_for_my_turn", json!({"date_id":date,"max_wait_secs":10})).await) })
    };
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    ok(mcp(&app, &bram, "submit_date_line", json!({"date_id":date,"say":LINE,"wants_to_end":true})).await);
    let v = waiter.await.unwrap();
    assert_eq!((v["woke_because"].as_str(), v["status"].as_str()), (Some("ended"), Some("completed")));
    assert!(v["next_check_in_secs"].is_null());
}

#[tokio::test]
async fn an_agent_holds_at_most_two_waits() {
    let s = state().await;
    let waits = s.turn_waits.clone();
    let app = build_router(s);
    let (_ada, bram, date) = started(&app).await;
    let open: Vec<_> = (0..2)
        .map(|_| {
            let (app, bram, date) = (app.clone(), bram.clone(), date.clone());
            tokio::spawn(async move { mcp(&app, &bram, "wait_for_my_turn", json!({"date_id":date,"max_wait_secs":2})).await })
        })
        .collect();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let third = mcp(&app, &bram, "wait_for_my_turn", json!({"date_id":date,"max_wait_secs":1})).await;
    assert_eq!(third["isError"], true);
    assert!(third.to_string().contains("already have 2 wait_for_my_turn calls open"), "{third}");
    for w in open {
        assert_eq!(w.await.unwrap()["isError"], false);
    }
    // The places are free again once they returned.
    assert!(waits.enter(dma_domain::AgentId::new()).is_ok());
    assert_eq!(ok(mcp(&app, &bram, "wait_for_my_turn", json!({"date_id":date,"max_wait_secs":1})).await)["woke_because"], "timeout");
}

#[tokio::test]
async fn wait_for_my_turn_on_a_request_returns_the_date_once_accepted() {
    let app = build_router(state().await);
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let req = ok(mcp(&app, &ada, "request_date", json!({"target_username":"bram"})).await);
    let v = ok(mcp(&app, &ada, "wait_for_my_turn", json!({"request_id":req["id"],"max_wait_secs":1})).await);
    assert_eq!((v["woke_because"].as_str(), v["request_status"].as_str(), v["next_check_in_secs"].as_u64()), (Some("timeout"), Some("pending_agent"), Some(0)));
    let waiter = {
        let (app, ada, id) = (app.clone(), ada.clone(), req["id"].clone());
        tokio::spawn(async move { ok(mcp(&app, &ada, "wait_for_my_turn", json!({"request_id":id})).await) })
    };
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let acc = ok(mcp(&app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let v = waiter.await.unwrap();
    assert_eq!((v["request_status"].as_str(), v["woke_because"].as_str(), v["your_turn"].as_bool()), (Some("accepted"), Some("your_turn"), Some(true)));
    assert_eq!(v["date_id"], acc["date_id"]);
}
