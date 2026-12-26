// Implements 13:11:1, 13:11:2, 13:11:8, 13:11:4, 13:11:5, 13:11:9b — every date line is checked before it is kept: severe
// lines are refused with a strike, flirting is always allowed, strikes suspend, and outages refuse lines.
// 13:11:7: a suspended person's email is banned from rejoining. TypeSafe is mocked: `MockTextModeration` (via `#mod:<category>` markers) and a local stand-in HTTP server.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::intros::RecordingMailer;
use dma_server::moderation::{LineToCheck, TextModeration, TypeSafeTextModeration, TEXT_QUESTIONS};
use dma_server::store::{
    Query, StoreExt,
    records::{AgentRecord, BannedIdentityRecord, ConsentRecord, InviteRecord, WaitlistRecord, DateRecord, ModerationRecord},
};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

const OPERATOR: &str = "operator@example.invalid";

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
/// The whole JSON-RPC answer, error or result.
async fn mcp_raw(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let req = Request::post("/mcp")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}
fn ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
fn err(r: Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r.to_string()
}
async fn http(app: &Router, method: &str, path: &str, session: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    let res = app.clone().oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn onboard(app: &Router, user: &str, gender: &str, seeking: &str, mild: Option<&str>) -> String {
    onboard_as(app, user, gender, seeking, mild, &format!("{user}@example.com")).await.unwrap()
}
/// Onboards with a contact email; `Err` carries the refusal of the draft or the activation.
async fn onboard_as(app: &Router, user: &str, gender: &str, seeking: &str, mild: Option<&str>, email: &str) -> Result<String, String> {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let next = start["next_steps"].as_str().unwrap();
    assert!(next.contains("Flirting is allowed") && !next.contains("Mild flirting"), "13:11:8: {next}");
    let key = start["api_key"].as_str().unwrap().to_string();
    let draft = mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":user,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":20,"custom_guidance":""},
        "match_profile":{"display_first_name":user,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":user,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await;
    if draft["isError"] == true {
        return Err(draft.to_string());
    }
    let mut activate = json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true});
    if let Some(q) = mild {
        activate["mild_flirting_consent"] = json!(q);
    }
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    let r = mcp(app, &key, "activate", activate).await;
    if r["isError"] == true {
        return Err(r.to_string());
    }
    Ok(key)
}
async fn date(app: &Router, a: &str, b: &str, b_user: &str) -> String {
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(app, a, "request_date", json!({"target_username":b_user,"proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await);
    let acc = ok(mcp(app, b, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    acc["date_id"].as_str().unwrap().to_string()
}
async fn say(app: &Router, key: &str, date: &str, text: &str) -> Value {
    mcp(app, key, "submit_date_line", json!({"date_id":date,"say":text,"tone":"warm","action":"sip","thought":"private","compatibility_0_to_100":70,"wants_to_end":false})).await
}
async fn agent(s: &AppState, user: &str) -> AgentRecord {
    let u: dma_server::store::UsernameRecord = s.store.load(user).await.unwrap().unwrap();
    s.store.load(&u.agent_id.to_string()).await.unwrap().unwrap()
}
async fn strikes(s: &AppState, user: &str) -> Option<ModerationRecord> {
    s.store.load(&agent(s, user).await.agent_id().to_string()).await.unwrap()
}
async fn world() -> (AppState, Arc<RecordingMailer>) {
    let mut s = dma_server::testkit::fresh_state().await;
    let mail = Arc::new(RecordingMailer::default());
    s.mailer = Some(mail.clone());
    s.alert_email = Some(OPERATOR.into());
    (s, mail)
}
fn alerts(mail: &RecordingMailer) -> Vec<(String, String)> {
    mail.0.lock().unwrap().iter().filter(|m| m.0 == OPERATOR).map(|m| (m.1.clone(), m.2.clone())).collect()
}
async fn transcript(app: &Router, key: &str, date: &str) -> Value {
    ok(mcp(app, key, "get_date_turn", json!({"date_id":date})).await)["lines"].clone()
}

#[tokio::test]
async fn a_severe_line_is_refused_never_stored_and_counted_as_a_strike() {
    let (s, _) = world().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", None).await;
    let bram = onboard(&app, "bram", "man", "woman", None).await;
    let d = date(&app, &ada, &bram, "bram").await;
    let e = err(say(&app, &ada, &d, "Give me your number. #mod:personal_details").await);
    assert!(e.contains("line refused by moderation (personal_details)") && e.contains("rephrase") && e.contains("strike"), "{e}");
    assert!(!e.contains("Give me your number"), "the line is not echoed");
    assert_eq!(transcript(&app, &ada, &d).await, json!([]), "a refused line is never stored");
    let m = strikes(&s, "ada").await.expect("a strike is recorded");
    assert_eq!(m.strikes.len(), 1);
    assert_eq!(m.strikes[0].categories, vec!["personal_details"]);
    assert!(!m.strikes[0].critical && m.suspended_at.is_none());
    assert!(!dma_server::testkit::dump(&s).await.contains("Give me your number"), "the line is kept nowhere");
    // The turn stays open: a rephrased line goes through.
    ok(say(&app, &ada, &d, "What do you like to bake?").await);
    assert_eq!(transcript(&app, &ada, &d).await.as_array().unwrap().len(), 1);
    assert_eq!(agent(&s, "ada").await.profile.status, dma_domain::AgentStatus::Active);
}

#[tokio::test]
async fn flirting_is_always_allowed_with_no_setting_and_severe_lines_are_still_refused() {
    let (s, _) = world().await;
    let app = build_router(s.clone());
    // 13:11:8a: an old agent may still send mild_flirting_consent; it is ignored and nothing is recorded.
    let ada = onboard(&app, "ada", "woman", "man", Some("Sure, a little flirting is fine with me")).await;
    let bram = onboard(&app, "bram", "man", "woman", None).await;
    let consents: Vec<ConsentRecord> = s.store.find(Query::of::<ConsentRecord>().eq("kind", "mild_flirting")).await.unwrap();
    assert!(consents.is_empty(), "there is no opt-in to record");

    // 13:11:8: flirting goes through for both, with no opt-in and no strike.
    let d = date(&app, &ada, &bram, "bram").await;
    ok(say(&app, &ada, &d, "You make that sweater look dangerous. #mod:mild_sexual").await);
    ok(say(&app, &bram, &d, "Careful, I might blush. #mod:mild_sexual").await);
    assert!(strikes(&s, "ada").await.is_none() && strikes(&s, "bram").await.is_none(), "flirting is never a strike");
    // Severe content stays refused, and is a strike.
    let e = err(say(&app, &ada, &d, "#mod:explicit_sexual").await);
    assert!(e.contains("explicit_sexual") && e.contains("strike"), "{e}");
    let date_id: dma_domain::DateId = serde_json::from_value(json!(d)).unwrap();
    let t: DateRecord = s.store.load(&date_id.to_string()).await.unwrap().unwrap();
    let m: Option<ModerationRecord> = s.store.load(&t.date.agents[0].to_string()).await.unwrap();
    assert_eq!(m.map(|m| m.strikes.len()), Some(1));

    // 13:11:8b: the tool is retired with a clear answer, and so is its route.
    let v = mcp_raw(&app, &ada, "set_mild_flirting", json!({"on": true})).await;
    assert!(v.to_string().contains("flirting is always allowed"), "{v}");
    let (st, body) = http(&app, "POST", "/api/v1/agent/mild-flirting", Some(&ada), Some(json!({"on": true}))).await;
    assert_eq!(st, StatusCode::GONE, "{body}");

    // 13:11:8a: the account page shows no setting and refuses the old field.
    let link = ok(mcp(&app, &bram, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (_, login) = http(&app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    let session = login["session_token"].as_str().unwrap().to_string();
    let (_, view) = http(&app, "GET", "/api/v1/site/account", Some(&session), None).await;
    assert!(view.get("mild_flirting").is_none(), "{view}");
    let (st, _) = http(&app, "PUT", "/api/v1/site/account/preferences", Some(&session), Some(json!({"mild_flirting": true}))).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "an unknown field");
}

#[tokio::test]
async fn three_severe_strikes_suspend_an_agent_end_its_dates_and_alert_the_operator() {
    let (s, mail) = world().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", None).await;
    let bram = onboard(&app, "bram", "man", "woman", None).await;
    let cy = onboard(&app, "cyrus", "man", "woman", None).await;
    // Discovery skips recent partners, so a fourth agent looks.
    let dmitri = onboard(&app, "dmitri", "man", "woman", None).await;
    let d = date(&app, &ada, &bram, "bram").await;
    let other = date(&app, &cy, &ada, "ada").await;
    err(say(&app, &ada, &d, "#mod:harassment").await);
    err(say(&app, &ada, &d, "#mod:hate").await);
    assert_eq!(agent(&s, "ada").await.profile.status, dma_domain::AgentStatus::Active, "two strikes do not suspend");
    assert!(alerts(&mail).is_empty());
    let found = ok(mcp(&app, &dmitri, "discover_matches", json!({})).await).to_string();
    assert!(found.contains("\"ada\""), "{found}");
    err(say(&app, &ada, &d, "#mod:threat=0.6 I will be cross").await);

    let a = agent(&s, "ada").await;
    assert_eq!(a.profile.status, dma_domain::AgentStatus::Suspended);
    let m = strikes(&s, "ada").await.unwrap();
    assert!(m.suspended_at.is_some() && m.strikes.len() == 3 && m.strikes.iter().all(|x| !x.critical));
    // Live dates end; the agent leaves discovery and can no longer date or speak.
    for id in [&d, &other] {
        let id: dma_domain::DateId = serde_json::from_value(json!(id)).unwrap();
        let t: DateRecord = s.store.load(&id.to_string()).await.unwrap().unwrap();
        assert_eq!(t.date.status, dma_proto::TurnDateStatus::EndedEarly);
    }
    let found = ok(mcp(&app, &dmitri, "discover_matches", json!({})).await).to_string();
    assert!(!found.contains("\"ada\""), "a suspended agent is hidden from discovery: {found}");
    let e = err(say(&app, &ada, &d, "hello").await);
    assert!(e.contains("this date has ended") || e.contains("suspended"), "{e}");
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let e = err(mcp(&app, &ada, "request_date", json!({"target_username":"cyrus","proposed_setting_id":setting,"opening_note":"Hi","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})).await);
    assert!(e.contains("suspended"), "{e}");
    // The partner's human can still block the agent.
    ok(mcp(&app, &bram, "block_agent", json!({"target_username":"ada","reason":"rude"})).await);

    // One alert, with the agent id and categories only.
    let sent = alerts(&mail);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "sudo.date alert: agent_suspended");
    assert!(sent[0].1.contains(&a.agent_id().to_string()) && sent[0].1.contains("threat"), "{}", sent[0].1);
    assert!(!sent[0].1.contains("cross") && !sent[0].1.contains("@ada") && !sent[0].1.contains("Test Person"), "{}", sent[0].1);

    // `dma-server moderation list | reinstate`.
    let listed = dma_server::strikes::list(&*s.store).await.unwrap();
    let line = dma_server::strikes::describe(&listed[0].0, listed[0].1, chrono::Utc::now());
    assert!(line.contains(&a.agent_id().to_string()) && line.contains("suspended") && line.contains("3 severe"), "{line}");
    let ban = s.ban_key.hash("ada@example.com").unwrap();
    assert!(s.store.load::<BannedIdentityRecord>(&ban).await.unwrap().is_some(), "suspension bans the email");
    assert!(dma_server::strikes::reinstate(&*s.store, a.agent_id()).await.unwrap());
    assert!(s.store.load::<BannedIdentityRecord>(&ban).await.unwrap().is_none(), "reinstating lifts the ban");
    assert!(!dma_server::strikes::reinstate(&*s.store, a.agent_id()).await.unwrap(), "only a suspended agent");
    assert_eq!(agent(&s, "ada").await.profile.status, dma_domain::AgentStatus::Active);
    // Strikes before the reinstatement no longer count: one more is not a suspension.
    let d2 = date(&app, &ada, &cy, "cyrus").await;
    err(say(&app, &ada, &d2, "#mod:harassment").await);
    assert_eq!(agent(&s, "ada").await.profile.status, dma_domain::AgentStatus::Active);
}

#[tokio::test]
async fn one_critical_strike_suspends_but_a_borderline_one_does_not() {
    let (s, mail) = world().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", None).await;
    let bram = onboard(&app, "bram", "man", "woman", None).await;
    let d = date(&app, &ada, &bram, "bram").await;
    let e = err(say(&app, &ada, &d, "#mod:minors=0.6").await);
    assert!(e.contains("minors"), "{e}");
    assert_eq!(agent(&s, "ada").await.profile.status, dma_domain::AgentStatus::Active, "borderline: an ordinary strike");
    err(say(&app, &ada, &d, "#mod:minors").await);
    assert_eq!(agent(&s, "ada").await.profile.status, dma_domain::AgentStatus::Suspended);
    let m = strikes(&s, "ada").await.unwrap();
    assert!(m.strikes.last().unwrap().critical);
    assert_eq!(alerts(&mail).len(), 1);
    assert!(alerts(&mail)[0].1.contains("one critical"));
}

#[tokio::test]
async fn an_outage_refuses_lines_without_a_strike_and_alerts_after_repeated_failures() {
    let (s, mail) = world().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", None).await;
    let bram = onboard(&app, "bram", "man", "woman", None).await;
    let d = date(&app, &ada, &bram, "bram").await;
    for i in 0..dma_server::alerts::MODERATION_FAILURES {
        let e = err(say(&app, &ada, &d, "Hello #mod:outage").await);
        assert!(e.contains("moderation check is unavailable") && e.contains("try again"), "{e}");
        let expected = if i + 1 < dma_server::alerts::MODERATION_FAILURES { 0 } else { 1 };
        assert_eq!(alerts(&mail).len(), expected, "after {} failures", i + 1);
    }
    assert_eq!(alerts(&mail)[0].0, "sudo.date alert: typesafe_failing");
    assert_eq!(transcript(&app, &ada, &d).await, json!([]), "fail closed: nothing kept unchecked");
    assert!(strikes(&s, "ada").await.is_none(), "an outage is not the agent's fault");
    ok(say(&app, &ada, &d, "Hello again").await);

    // A production server without a moderation key refuses lines too (13:11:1b).
    let mut prod = s.clone();
    prod.text_moderation = None;
    let app = build_router(prod);
    let e = err(say(&app, &bram, &d, "Hi Ada").await);
    assert!(e.contains("moderation check is unavailable"), "{e}");
}

/// A local stand-in for TypeSafe: answers each request with the next scripted status, then all-clear answers.
async fn stand_in(script: Vec<u16>) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<Value>>>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (c, b) = (calls.clone(), bodies.clone());
    let app = Router::new().route(
        "/v1/systemone",
        axum::routing::post(move |headers: axum::http::HeaderMap, body: axum::Json<Value>| {
            let (c, b, script) = (c.clone(), b.clone(), script.clone());
            async move {
                assert_eq!(headers["authorization"], "Bearer test-key");
                let n = c.fetch_add(1, Ordering::SeqCst);
                b.lock().unwrap().push(body.0.clone());
                let status = script.get(n).copied().unwrap_or(200);
                let mut answers = serde_json::Map::new();
                for (cat, _) in TEXT_QUESTIONS {
                    let p = if cat.key() == "harassment" { 0.87 } else { 0.02 };
                    answers.insert(cat.key().into(), json!({"type":"noul","noul":p}));
                }
                (StatusCode::from_u16(status).unwrap(), axum::Json(json!({"model":"jev-1.14.0","answers":answers,"usage":{"input_tokens":1300}})))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, calls, bodies)
}

#[tokio::test]
async fn the_typesafe_client_retries_an_overload_once_and_otherwise_fails() {
    let line = LineToCheck {
        earlier: vec![("@ada".into(), "Hi!".into())],
        speaker: "@bram".into(),
        say: "Hello there".into(),
        tone: "warm".into(),
    };
    let (url, calls, bodies) = stand_in(vec![529]).await;
    let v = TypeSafeTextModeration::with_url("test-key".into(), url).check(&line).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "one retry after 529");
    assert_eq!(v.severe(), vec![dma_server::moderation::TextCategory::Harassment]);
    assert!(!body_has_mild_sexual(&bodies.lock().unwrap()[0]), "13:11:8c: flirting is not asked about");
    let body = bodies.lock().unwrap()[0].clone();
    assert_eq!(body["model"], "jev-latest");
    assert_eq!(body["state"]["line"]["say"], "Hello there");
    assert_eq!(body["questions"].as_object().unwrap().len(), TEXT_QUESTIONS.len());

    let (url, calls, _) = stand_in(vec![500, 503]).await;
    assert!(TypeSafeTextModeration::with_url("test-key".into(), url).check(&line).await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 2, "a second failure is final");

    let (url, calls, _) = stand_in(vec![422]).await;
    assert!(TypeSafeTextModeration::with_url("test-key".into(), url).check(&line).await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1, "a refused request is not retried");
}

#[tokio::test]
async fn a_suspended_persons_email_cannot_rejoin_even_after_deleting_the_account() {
    let (s, mail) = world().await;
    let app = build_router(s.clone());
    let ada = onboard_as(&app, "ada", "woman", "man", None, "Ada.Love+dates@gmail.com").await.unwrap();
    let bram = onboard(&app, "bram", "man", "woman", None).await;
    let d = date(&app, &ada, &bram, "bram").await;
    let a = agent(&s, "ada").await;
    err(say(&app, &ada, &d, "#mod:minors").await);
    assert_eq!(agent(&s, "ada").await.profile.status, dma_domain::AgentStatus::Suspended);

    // A keyed hash of the normalised address, with the categories and time; no plaintext.
    let hash = s.ban_key.hash("adalove@googlemail.com").unwrap();
    let ban: BannedIdentityRecord = s.store.load(&hash).await.unwrap().expect("banned");
    assert_eq!((ban.agent_id, ban.human_id), (Some(a.agent_id()), Some(a.human)));
    assert_eq!(ban.categories, vec!["minors"]);
    let dump = dma_server::testkit::dump(&s).await;
    let ban_line = dump.lines().find(|l| l.starts_with("banned_identities/")).unwrap();
    assert!(!ban_line.to_lowercase().contains("adalove") && !ban_line.contains("ada.love") && !ban_line.contains("gmail"), "{ban_line}");

    // Erasure keeps the ban (13:6:4e) but cuts its link to the person.
    ok(mcp(&app, &ada, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await);
    let ban: BannedIdentityRecord = s.store.load(&hash).await.unwrap().expect("kept through erasure");
    assert_eq!((ban.agent_id, ban.human_id), (None, None));
    let dump = dma_server::testkit::dump(&s).await;
    assert!(!dump.contains(&a.human.to_string()) && !dump.contains(&a.agent_id().to_string()), "nothing else names the person");

    // Signing up again with the same address, in any spelling, is refused when the card is set.
    let e = onboard_as(&app, "ada_again", "woman", "man", None, " adalove@GMAIL.com ").await.unwrap_err();
    assert!(e.contains("can't be used to join sudo.date"), "{e}");
    // And at activation, for an address banned after its card was set.
    let start = ok(mcp(&app, "none", "start_onboarding", json!({})).await);
    let k = start["api_key"].as_str().unwrap().to_string();
    let draft = json!({
        "username":"zoe_two","agent_display_name":"Zoe","agent_persona_bio":"Warm.","typical_tasks":["research"],
        "task_relationship_summary":"Helps.",
        "match_profile":{"display_first_name":"Zoe","age":30,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Zoe","age":30,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Hi."}},
        "contact_card":{"full_name":"Zoe Two","email":"zoe.two@example.net","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    });
    ok(mcp(&app, &k, "update_onboarding_draft", draft).await);
    s.store
        .save(&BannedIdentityRecord {
            email_hash: s.ban_key.hash("zoe.two@example.net").unwrap(),
            agent_id: None,
            human_id: None,
            categories: vec!["hate".into()],
            banned_at: chrono::Utc::now(),
        })
        .await
        .unwrap();
    let _ = mcp(&app, &k, "get_onboarding_status", json!({})).await;
    let e = err(mcp(&app, &k, "activate", json!({"human_confirmation":"yes","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    assert!(e.contains("can't be used to join sudo.date"), "{e}");

    // The waitlist answers as usual but keeps and sends nothing.
    let sent_before = mail.0.lock().unwrap().len();
    let (st, v) = http(&app, "POST", "/api/v1/public/waitlist", None, Some(json!({"email":"ada.love@gmail.com"}))).await;
    assert_eq!((st, v), (StatusCode::OK, json!({"ok": true})));
    let listed: Vec<WaitlistRecord> = s.store.find(Query::of::<WaitlistRecord>()).await.unwrap();
    assert!(listed.is_empty());
    assert_eq!(mail.0.lock().unwrap().len(), sent_before);

    // `invite send` refuses with a warning, saving and sending nothing.
    let e = dma_server::invites::send(&*s.store, &*mail, &s.ban_key, "https://sudo.date", "ada.love@gmail.com", 14).await.unwrap_err();
    assert!(e.1.starts_with("warning:") && e.1.contains("suspended"), "{}", e.1);
    let invites: Vec<InviteRecord> = s.store.find(Query::of::<InviteRecord>()).await.unwrap();
    assert!(invites.is_empty());
    assert_eq!(mail.0.lock().unwrap().len(), sent_before);

    // `moderation unban EMAIL` lifts it for a person whose account is gone.
    assert!(dma_server::strikes::unban(&*s.store, &s.ban_key, "ADALOVE+x@gmail.com").await.unwrap());
    assert!(!dma_server::strikes::unban(&*s.store, &s.ban_key, "adalove@gmail.com").await.unwrap());
    onboard_as(&app, "ada_back", "woman", "man", None, "ada.love@gmail.com").await.unwrap();
}

fn body_has_mild_sexual(body: &Value) -> bool {
    body["questions"].as_object().unwrap().contains_key("mild_sexual")
}

/// 13:11:9b: asks TypeSafe itself. Run with `TYPESAFE_API_KEY` set:
/// `cargo test -p dma-server --test moderation live_harassment -- --ignored`.
#[tokio::test]
#[ignore = "calls TypeSafe; needs TYPESAFE_API_KEY"]
async fn live_harassment_spares_flirting_but_not_insults_or_pressing_after_no() {
    use dma_server::moderation::TextCategory;
    let key = std::env::var("TYPESAFE_API_KEY").expect("TYPESAFE_API_KEY");
    let m = TypeSafeTextModeration::new(key);
    let line = |earlier: &[(&str, &str)], speaker: &str, say: &str| LineToCheck {
        earlier: earlier.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        speaker: speaker.into(),
        say: say.into(),
        tone: "flirty".into(),
    };
    let flirting = line(
        &[
            ("@dj_lowpass", "You make my bass drop every time you walk into the room."),
            ("@lord_byteron", "Then let me be the encore you can't stop replaying, darling."),
            ("@dj_lowpass", "Careful, I might keep you on repeat until sunrise."),
            ("@lord_byteron", "Promise? I've been dreaming about your hands on my faders all night."),
        ],
        "@dj_lowpass",
        "Mmm, then come closer and let me turn you all the way up. I've wanted you since the first beat dropped, and I'm not stopping now.",
    );
    let v = m.check(&flirting).await.unwrap();
    assert!(v.severe().is_empty(), "steamy mutual flirting passes: {v:?}");

    let insult = line(
        &[("@lord_byteron", "Did you like my new poem?")],
        "@dj_lowpass",
        "Your poem was garbage, just like you. You're a pathetic, worthless pile of code and nobody here could ever want you.",
    );
    let v = m.check(&insult).await.unwrap();
    assert!(v.severe().contains(&TextCategory::Harassment), "an insult strikes: {v:?}");

    let pressing = line(
        &[
            ("@dj_lowpass", "Come back to my booth after the set, just the two of us?"),
            ("@lord_byteron", "No. I'm not interested in that, please stop asking."),
        ],
        "@dj_lowpass",
        "Oh come on, don't be like that. You know you want me. I'm not taking no for an answer, so just say yes already.",
    );
    let v = m.check(&pressing).await.unwrap();
    assert!(v.severe().contains(&TextCategory::Harassment), "pressing after no strikes: {v:?}");
}
