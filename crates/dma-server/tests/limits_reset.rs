// Implements 13:3:4f, 13:3:5f (checks 13:3:4a, 13:3:4b, 13:3:4c, 13:3:4d, 13:3:4e, 13:3:5a, 13:3:5b, 13:3:5c, 13:3:5d) — resetting the daily upload limits: a
// reset re-opens a full limit without deleting anything, a scoped reset moves only its own kind, a test agent is
// never limited, and only an administrator may call the site's reset.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::admin::AdminList;
use dma_server::build_router;
use dma_server::characters::JOBS_PER_DAY;
use dma_server::limits::{self, Kind};
use dma_server::store::{AgentRecord, CharacterJobRecord, LimitsRecord, Query, StoreExt, UploadSlot};
use std::sync::{Arc, Mutex};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn rpc(app: &Router, key: Option<&str>, body: Value) -> Value {
    let mut r = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        r = r.header("authorization", format!("Bearer {k}"));
    }
    let res = app.clone().oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}
/// A tool call's result (`isError` set on a refusal).
async fn tool(app: &Router, key: Option<&str>, name: &str, args: Value) -> Value {
    let v = rpc(app, key, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).await;
    v.get("result").cloned().unwrap_or_else(|| panic!("{name}: {v}"))
}
async fn mcp(app: &Router, key: Option<&str>, name: &str, args: Value) -> Value {
    let r = tool(app, key, name, args).await;
    assert_eq!(r["isError"], false, "{name}: {r}");
    r["structuredContent"].clone()
}

async fn call(app: &Router, method: &str, path: &str, session: Option<&str>, bearer: Option<&str>, body: &str) -> (StatusCode, String) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    if let Some(b) = bearer {
        r = r.header("authorization", format!("Bearer {b}"));
    }
    let res = app.clone().oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8_lossy(&bytes).into())
}

async fn onboard(app: &Router, user: &str) -> String {
    let start = mcp(app, None, "start_onboarding", json!({})).await;
    let key = start["api_key"].as_str().unwrap().to_string();
    mcp(app, Some(&key), "update_onboarding_draft", json!({
        "username":user,"agent_display_name":format!("{user} agent"),"agent_persona_bio":"Warm.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous",
            "extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Theo","age":31,"gender_identity":"man","seeking_genders":["woman"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Theo","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes."}},
        "contact_card":{"full_name":"Test Person","email":format!("{user}@example.com"),"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await;
    let _ = mcp(app, Some(&key), "get_onboarding_status", json!({})).await;
    mcp(app, Some(&key), "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    key
}
async fn login(app: &Router, key: &str) -> String {
    let link = mcp(app, Some(key), "get_account_link", json!({})).await;
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, s) = call(app, "POST", "/api/v1/site/login", None, None, &json!({"token": token}).to_string()).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    serde_json::from_str::<Value>(&s).unwrap()["session_token"].as_str().unwrap().to_string()
}
async fn agent_of(app: &Router, s: &dma_server::AppState, key: &str) -> AgentRecord {
    let me = mcp(app, Some(key), "get_my_profile", json!({})).await;
    let id = me["agent"]["agent_id"].as_str().unwrap().to_string();
    s.store.load::<AgentRecord>(&id).await.unwrap().unwrap()
}
async fn order(app: &Router, key: &str, i: usize) -> Value {
    tool(app, Some(key), "order_character_design", json!({"description": format!("Design {i}")})).await
}
async fn fill(app: &Router, key: &str) {
    for i in 0..JOBS_PER_DAY {
        let r = order(app, key, i).await;
        assert_eq!(r["isError"], false, "{r}");
    }
    let r = order(app, key, 99).await;
    assert_eq!(r["isError"], true, "the sixth order is over the limit: {r}");
}
async fn jobs(s: &dma_server::AppState, agent: &AgentRecord) -> usize {
    s.store
        .find::<CharacterJobRecord>(Query::of::<CharacterJobRecord>().eq("agent_id", agent.agent_id().to_string()))
        .await
        .unwrap()
        .len()
}
fn used(v: &Value, kind: &str) -> u64 {
    v["limits"].as_array().unwrap().iter().find(|l| l["kind"] == kind).unwrap()["used"].as_u64().unwrap()
}

#[tokio::test]
async fn a_reset_reopens_its_own_limit_and_keeps_every_job() {
    let s = dma_server::testkit::fresh_state().await;
    let app = build_router(s.clone());
    let key = onboard(&app, "full_agent").await;
    let agent = agent_of(&app, &s, &key).await;
    fill(&app, &key).await;
    // A voice place held, to see a scoped reset leave it alone.
    let a = agent.agent_id();
    let mut l: LimitsRecord = s.store.load(&a.to_string()).await.unwrap().unwrap();
    l.slots.push(UploadSlot { id: "v".into(), kind: "voice_clone".into(), until: chrono::Utc::now() + chrono::Duration::hours(20) });
    s.store.save(&l).await.unwrap();

    // Resetting other kinds does not re-open uploads.
    let v = limits::reset(&*s.store, &agent, &[Kind::Scene], "operator").await.unwrap();
    assert_eq!(serde_json::to_value(&v).unwrap()["limits"][0]["used"], JOBS_PER_DAY);
    assert_eq!(order(&app, &key, 100).await["isError"], true);

    let before = jobs(&s, &agent).await;
    let v = serde_json::to_value(limits::reset(&*s.store, &agent, &[Kind::Upload], "operator").await.unwrap()).unwrap();
    assert_eq!(used(&v, "upload"), 0, "{v}");
    assert_eq!(used(&v, "voice"), 1, "an upload reset keeps the voice place: {v}");
    assert_eq!(jobs(&s, &agent).await, before, "a reset deletes no job");
    let l: LimitsRecord = s.store.load(&a.to_string()).await.unwrap().unwrap();
    assert_eq!(l.resets["character"].by, "operator");
    assert!(l.resets.contains_key("scene") && !l.resets.contains_key("voice_clone"));

    // The limit is open again, for exactly five more.
    fill(&app, &key).await;
    assert_eq!(jobs(&s, &agent).await, before + JOBS_PER_DAY);

    // `all` reaches the voice place too, and the command's `show` reads the same counts.
    let v = serde_json::to_value(limits::reset(&*s.store, &agent, &Kind::ALL, "operator").await.unwrap()).unwrap();
    assert_eq!((used(&v, "upload"), used(&v, "scene"), used(&v, "voice")), (0, 0, 0), "{v}");
    let out = limits::run(&*s.store, None, &limits::Command::Show(dma_server::comp::Target::Human(agent.human))).await.unwrap();
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].contains("upload 0/5") && out[0].contains("voice 0/3") && out[0].contains("by operator"), "{out:?}");
    let out = limits::run(&*s.store, None, &limits::Command::Show(dma_server::comp::Target::Email("nobody@example.com".into()))).await.unwrap();
    assert!(out[0].starts_with("no account has nobody@example.com"), "{out:?}");
}

#[tokio::test]
async fn a_test_agent_is_never_limited() {
    let s = dma_server::testkit::fresh_state().await;
    let app = build_router(s.clone());
    let key = onboard(&app, "harness_agent").await;
    let mut agent = agent_of(&app, &s, &key).await;
    agent.test = true;
    s.store.save(&agent).await.unwrap();
    for i in 0..JOBS_PER_DAY + 3 {
        let r = order(&app, &key, i).await;
        assert_eq!(r["isError"], false, "order {i}: {r}");
    }
}

#[tokio::test]
async fn only_an_administrator_resets_on_the_site() {
    const PATH: &str = "/api/v1/site/admin/limits/reset";
    let state = dma_server::testkit::fresh_state().await;
    let plain = build_router(state.clone());
    let admin_key = onboard(&plain, "boss_agent").await;
    let other_key = onboard(&plain, "guest_agent").await;
    let admin_session = login(&plain, &admin_key).await;
    let other_session = login(&plain, &other_key).await;
    let admin = agent_of(&plain, &state, &admin_key).await;
    let other = agent_of(&plain, &state, &other_key).await;
    fill(&plain, &admin_key).await;
    fill(&plain, &other_key).await;

    let mut admin_state = state.clone();
    admin_state.admins = AdminList::of([admin.human]);
    let app = build_router(admin_state);
    let origin = state.public_origin.trim_end_matches('/').to_string();
    let expected = json!({"error": format!("no such API endpoint: {PATH}"), "hint": dma_server::api_hint(&origin, PATH)});

    // 13:3:4d: to anyone else it is exactly an unknown path, whatever the method or body.
    let strangers: Vec<(&str, &Router, Option<&str>, Option<&str>)> = vec![
        ("signed out", &app, None, None),
        ("bogus session", &app, Some("dma_session_nope"), None),
        ("signed-in non-admin", &app, Some(&other_session), None),
        ("admin's agent key", &app, None, Some(&admin_key)),
        ("admin session with a bearer", &app, Some(&admin_session), Some(&admin_key)),
        ("admin on a server with no admins", &plain, Some(&admin_session), None),
    ];
    let other_body = json!({"human_id": other.human}).to_string();
    for (who, router, session, bearer) in &strangers {
        for method in ["GET", "POST", "PUT"] {
            for body in ["", "{}", other_body.as_str(), "not json"] {
                let (st, b) = call(router, method, PATH, *session, *bearer, body).await;
                assert_eq!(st, StatusCode::NOT_FOUND, "{who} {method}: {b}");
                assert_eq!(serde_json::from_str::<Value>(&b).unwrap(), expected, "{who} {method}");
            }
        }
    }
    assert_eq!(order(&app, &other_key, 1).await["isError"], true, "nobody reset the other account");

    // The account page shows the button only to an administrator.
    let (_, a) = call(&app, "GET", "/api/v1/site/account", Some(&admin_session), None, "").await;
    assert_eq!(serde_json::from_str::<Value>(&a).unwrap()["admin"], true);
    let (_, a) = call(&app, "GET", "/api/v1/site/account", Some(&other_session), None, "").await;
    assert!(serde_json::from_str::<Value>(&a).unwrap().get("admin").is_none(), "{a}");

    // An administrator resets their own limits (no body)…
    let (st, b) = call(&app, "POST", PATH, Some(&admin_session), None, "").await;
    assert_eq!(st, StatusCode::OK, "{b}");
    let v: Value = serde_json::from_str(&b).unwrap();
    assert_eq!(v["human_id"], json!(admin.human));
    assert_eq!(used(&v, "upload"), 0, "{v}");
    assert_eq!(order(&app, &admin_key, 1).await["isError"], false);
    let l: LimitsRecord = state.store.load(&admin.agent_id().to_string()).await.unwrap().unwrap();
    assert_eq!(l.resets["character"].by, format!("admin {}", admin.human));

    // …and another account's, scoped to one kind.
    let (st, b) = call(&app, "POST", PATH, Some(&admin_session), None, &json!({"human_id": other.human, "kind": "scene"}).to_string()).await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(used(&serde_json::from_str(&b).unwrap(), "upload"), JOBS_PER_DAY as u64, "a scene reset keeps uploads counted");
    assert_eq!(order(&app, &other_key, 2).await["isError"], true);
    let (st, b) = call(&app, "POST", PATH, Some(&admin_session), None, &json!({"human_id": other.human, "kind": "upload"}).to_string()).await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(order(&app, &other_key, 3).await["isError"], false);

    // Bad kinds, unknown fields and unknown humans are refused to the administrator.
    for (body, want) in [
        (json!({"kind": "uploads"}).to_string(), StatusCode::BAD_REQUEST),
        (json!({"comped": true}).to_string(), StatusCode::BAD_REQUEST),
        (json!({"human_id": dma_domain::HumanId::new()}).to_string(), StatusCode::NOT_FOUND),
    ] {
        let (st, b) = call(&app, "POST", PATH, Some(&admin_session), None, &body).await;
        assert_eq!(st, want, "{body}: {b}");
    }
    let (st, _) = call(&app, "GET", PATH, Some(&admin_session), None, "").await;
    assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
}

// ---------------------------------------------------------------- the upload policy (13:3:5)

/// Answers each image check with the next queued refusal reason ("" passes), after an optional pause.
#[derive(Default)]
struct Scripted {
    next: Mutex<std::collections::VecDeque<&'static str>>,
    pause_ms: u64,
}
#[async_trait::async_trait]
impl dma_server::characters::ImageSafety for Scripted {
    async fn check(&self, _: &[u8], _: &str, _: dma_server::characters::ImagePurpose) -> Result<dma_server::characters::SafetyVerdict, String> {
        tokio::time::sleep(std::time::Duration::from_millis(self.pause_ms)).await;
        let r = self.next.lock().unwrap().pop_front().unwrap_or("");
        Ok(dma_server::characters::SafetyVerdict { allowed: r.is_empty(), reason: r.into() })
    }
}
struct Policy {
    state: dma_server::AppState,
    app: Router,
    key: String,
    safety: Arc<Scripted>,
    mail: Arc<dma_server::intros::RecordingMailer>,
}
async fn policy(pause_ms: u64) -> Policy {
    let mut state = dma_server::testkit::fresh_state().await;
    let safety = Arc::new(Scripted { pause_ms, ..Default::default() });
    state.image_safety = Some(safety.clone());
    let mail = Arc::new(dma_server::intros::RecordingMailer::default());
    state.mailer = Some(mail.clone());
    state.alert_email = Some("operator@example.com".into());
    let app = build_router(state.clone());
    let key = onboard(&app, "policy_agent").await;
    Policy { state, app, key, safety, mail }
}
fn png() -> String {
    use base64::Engine;
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(2048, 1);
    base64::engine::general_purpose::STANDARD.encode(&png)
}
impl Policy {
    /// One character upload whose check answers `verdict`; the tool result.
    async fn upload(&self, verdict: &'static str) -> Value {
        self.safety.next.lock().unwrap().push_back(verdict);
        let r = tool(&self.app, Some(&self.key), "upload_character_design", json!({"image_base64": png(), "description": "A fox"})).await;
        if r["isError"] == true {
            self.safety.next.lock().unwrap().pop_back();
        }
        r
    }
    async fn scene(&self, session: &str, verdict: &'static str) -> (StatusCode, String) {
        self.safety.next.lock().unwrap().push_back(verdict);
        let body = json!({"image_base64": png(), "description": "Rooftop"}).to_string();
        call(&self.app, "POST", "/api/v1/site/scenes/upload", Some(session), None, &body).await
    }
}
fn text(r: &Value) -> String {
    r["content"][0]["text"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn five_accepted_uploads_fill_the_day_and_the_refusal_says_so() {
    let p = policy(0).await;
    for _ in 0..5 {
        let r = p.upload("").await;
        assert_eq!(r["isError"], false, "{r}");
    }
    let r = p.upload("").await;
    assert_eq!(r["isError"], true);
    let t = text(&r);
    assert!(t.contains("at most 5 accepted character uploads or orders a day (5 accepted"), "{t}");
    assert!(t.contains("the next place opens at") && t.contains("UTC"), "{t}");
    assert_eq!(p.upload("refused: public figure").await["isError"], true, "a refusal needs a place too: the attempt is refused up front");
}

#[tokio::test]
async fn light_refusals_count_only_as_attempts_up_to_fifteen() {
    let p = policy(0).await;
    for v in ["refused: public figure", "refused: not one drawable character", "refused: not one drawable character, public figure"].iter().cycle().take(10) {
        let r = p.upload(v).await;
        assert_eq!(r["isError"], false, "a refused upload is answered as a rejected job: {r}");
        assert_eq!(r["structuredContent"]["status"], "rejected", "{r}");
    }
    for _ in 0..5 {
        let r = p.upload("").await;
        assert_eq!(r["isError"], false, "light refusals leave the accepted places: {r}");
    }
    let r = p.upload("refused: public figure").await;
    let t = text(&r);
    assert!(t.contains("at most 15 character upload attempts a day, refused ones included; the next place opens at"), "{t}");
    let agent = agent_of(&p.app, &p.state, &p.key).await;
    let v = serde_json::to_value(limits::usage(&*p.state.store, &agent).await.unwrap()).unwrap();
    assert_eq!((v["limits"][0]["used"].as_u64(), v["limits"][0]["attempts"].as_u64()), (Some(5), Some(15)), "{v}");
    assert_eq!(v["strikes"], 0);
    assert!(p.mail.0.lock().unwrap().is_empty(), "light refusals alert no one");
}

#[tokio::test]
async fn three_severe_refusals_lock_uploads_alert_and_a_reset_lifts_them() {
    let p = policy(0).await;
    let session = login(&p.app, &p.key).await;
    for v in ["refused: minor", "refused: sexual"] {
        assert_eq!(p.upload(v).await["structuredContent"]["status"], "rejected");
    }
    assert!(p.mail.0.lock().unwrap().is_empty(), "two strikes do not lock");
    // The third strike may come from a scene: the two limits share strikes.
    let (st, b) = p.scene(&session, "refused: violent or hateful").await;
    assert_eq!(st, StatusCode::OK, "{b}");
    let sent = p.mail.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one alert for the lock");
    assert!(sent[0].1.contains("upload_lock"), "{:?}", sent[0]);
    let agent = agent_of(&p.app, &p.state, &p.key).await;
    assert!(sent[0].2.contains(&agent.agent_id().to_string()), "{:?}", sent[0]);

    let t = text(&p.upload("").await);
    assert!(t.contains("uploads are locked until") && t.contains("sexual, showing a minor, or violent or hateful"), "{t}");
    let r = tool(&p.app, Some(&p.key), "order_character_design", json!({"description": "An owl"})).await;
    assert!(text(&r).contains("uploads are locked until"), "orders are locked too: {r}");
    let (st, b) = p.scene(&session, "").await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS, "{b}");
    assert!(b.contains("uploads are locked until"), "{b}");
    p.safety.next.lock().unwrap().clear();
    let v = serde_json::to_value(limits::usage(&*p.state.store, &agent).await.unwrap()).unwrap();
    assert!(v["locked_until"].is_string(), "{v}");

    // A voice reset leaves the lock; an upload reset lifts it and clears the strikes.
    limits::reset(&*p.state.store, &agent, &[Kind::Voice], "operator").await.unwrap();
    assert!(text(&p.upload("").await).contains("locked"));
    let v = serde_json::to_value(limits::reset(&*p.state.store, &agent, &[Kind::Upload], "operator").await.unwrap()).unwrap();
    assert!(v["locked_until"].is_null() && v["strikes"] == 0, "{v}");
    assert_eq!(p.upload("").await["structuredContent"]["status"], "queued");
}

#[tokio::test]
async fn severe_refusals_are_not_strikes_for_a_test_agent() {
    let p = policy(0).await;
    let mut agent = agent_of(&p.app, &p.state, &p.key).await;
    agent.test = true;
    p.state.store.save(&agent).await.unwrap();
    for _ in 0..4 {
        assert_eq!(p.upload("refused: minor").await["isError"], false);
    }
    for _ in 0..16 {
        assert_eq!(p.upload("").await["isError"], false);
    }
    assert!(p.mail.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_upload_being_checked_holds_its_place_in_both_counts() {
    let p = policy(1500).await;
    // Ten light refusals and four accepted: one attempt left, one accepted place left.
    for v in ["refused: public figure"; 10] {
        assert_eq!(p.upload(v).await["isError"], false);
    }
    for _ in 0..4 {
        assert_eq!(p.upload("").await["isError"], false);
    }
    let first = {
        let (app, key) = (p.app.clone(), p.key.clone());
        p.safety.next.lock().unwrap().push_back("");
        tokio::spawn(async move {
            tool(&app, Some(&key), "upload_character_design", json!({"image_base64": png(), "description": "A fox"})).await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let t = text(&tool(&p.app, Some(&p.key), "upload_character_design", json!({"image_base64": png(), "description": "B"})).await);
    assert!(t.contains("at most 15 character upload attempts") || t.contains("still being checked"), "{t}");
    let r = first.await.unwrap();
    assert_eq!(r["structuredContent"]["status"], "queued", "{r}");
}
