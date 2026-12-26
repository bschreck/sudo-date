// Implements 14:2:1r
// Implements 13:2:7, 13:2:7b, 13:2:7c, 13:2:7d, 13:2:7e, 13:2:7f — everything set at onboarding can be changed after
// activation: the public region apart from the city, a new city found on the map from the account page too, a new
// email or phone proven by a code first, one's own character picked, featured dates on the account page, and a
// changed match answer that reaches matching at once.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::intros::RecordingMailer;
use dma_server::store::{
    CharacterJobRecord, ConsentRecord, ContactCardRecord, ContactChangeRecord, LoginEmailRecord,
    LoginPhoneRecord, Query, StoreExt,
};
use dma_server::twilio::MockSms;
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let mut req = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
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
/// A fresh state whose emails can be read.
async fn world() -> (AppState, Arc<RecordingMailer>, Arc<MockSms>) {
    let mut s = dma_server::testkit::fresh_state().await;
    let mail = Arc::new(RecordingMailer::default());
    s.mailer = Some(mail.clone());
    let sms = Arc::new(MockSms::default());
    s.sms = Some(sms.clone());
    (s, mail, sms)
}
async fn active(app: &Router, user: &str, gender: &str, seeking: &str) -> String {
    let key = ok(&mcp(app, None, "start_onboarding", json!({})).await)["api_key"]
        .as_str()
        .unwrap()
        .to_string();
    let k = Some(key.as_str());
    ok(&mcp(app, k, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":user,"agent_persona_bio":"Warm.","typical_tasks":["research"],
        "task_relationship_summary":"Keeps the week calm.","private_contact":{"full_name":user,"email":format!("{user}@example.com")},
        "match_profile":{
            "display_first_name":user,"age":30,"gender_identity":gender,"seeking_genders":[seeking],"min_age":25,
            "max_age":45,"location_city":"San Francisco","max_distance_km":40,"relationship_goals":"long term",
            "values_summary":"kindness","hobbies_and_lifestyle":"gardening","humor_and_communication":"dry",
            "public_human_blurb":{"display_first_name":user,"age":30,"city_region":"Bay Area",
                "relationship_goals":"long term","public_interests":["gardening"],"blurb_text":"Grows tomatoes."}
        }
    })).await);
    let _ = mcp(app, k, "get_onboarding_status", json!({})).await;
    ok(&mcp(
        app,
        k,
        "activate",
        json!({"human_confirmation":"yes","human_age_confirmed_18_plus":true,"terms_shown":true}),
    )
    .await);
    key
}
async fn consents(s: &AppState, kind: &str) -> Vec<ConsentRecord> {
    s.store
        .find(Query::of::<ConsentRecord>().eq("kind", kind))
        .await
        .unwrap()
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(&mcp(app, Some(key), "get_account_link", json!({})).await);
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
async fn record(app: &Router, s: &AppState, key: &str) -> dma_server::store::AgentRecord {
    let me = ok(&mcp(app, Some(key), "get_my_profile", json!({})).await);
    let id = me["agent"]["agent_id"].as_str().unwrap().parse().unwrap();
    dma_server::db::agent(s, id).await.unwrap().unwrap()
}
async fn card(s: &AppState, r: &dma_server::store::AgentRecord) -> dma_proto::HumanContactCard {
    let c: ContactCardRecord = s.store.load(&r.human.to_string()).await.unwrap().unwrap();
    s.cipher.decrypt(r.human.0, &c.encrypted).unwrap()
}
/// The 6-digit code in the last email to `to`.
fn emailed_code(mail: &RecordingMailer, to: &str) -> String {
    let m = mail.0.lock().unwrap();
    let (_, subject, _, _) = m
        .iter()
        .rev()
        .find(|m| m.0 == to)
        .expect("an email to that address");
    subject.rsplit(' ').next().unwrap().to_string()
}

#[tokio::test]
async fn the_public_region_is_its_own_and_a_city_moves_on_the_map_from_either_side() {
    let (s, _, _) = world().await;
    let app = build_router(s.clone());
    let key = active(&app, "maya", "woman", "man").await;
    let k = Some(key.as_str());
    // A blurb edit no longer overwrites the onboarding region with the private city.
    let r = ok(&mcp(
        &app,
        k,
        "update_profile",
        json!({"human_confirmation":"yes, new blurb","changes":{"blurb_text":"Bakes bread."}}),
    )
    .await);
    assert_eq!(
        r["profile"]["public_human_blurb"]["city_region"], "Bay Area",
        "{r}"
    );
    // The region is set on its own, with the sanitizer.
    let e = err(&mcp(&app, k, "update_profile", json!({"human_confirmation":"yes","changes":{"city_region":"12 Main Street, call 415-555-0101"}})).await);
    assert!(
        e.contains("contact details") && e.contains("city_region"),
        "{e}"
    );
    let r = ok(&mcp(
        &app,
        k,
        "update_profile",
        json!({"human_confirmation":"yes, say Mission","changes":{"city_region":"Mission"}}),
    )
    .await);
    assert_eq!(r["profile"]["public_human_blurb"]["city_region"], "Mission");
    // A new city with no region: the region follows it.
    let r = ok(&mcp(
        &app,
        k,
        "update_profile",
        json!({"human_confirmation":"I moved to Oakland","changes":{"location_city":"Oakland"}}),
    )
    .await);
    assert_eq!(
        r["profile"]["public_human_blurb"]["city_region"], "Oakland, California, United States",
        "{r}"
    );
    // The account page: the same city sent back is not looked up again, a new one is found on the map.
    let session = login(&app, &key).await;
    let (st, v) = http(
        &app,
        "PUT",
        "/api/v1/site/account/answers",
        Some(&session),
        Some(
            json!({"location_city":"Oakland, California, United States","city_region":"East Bay"}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["answers"]["city_region"], "East Bay");
    let (st, v) = http(
        &app,
        "PUT",
        "/api/v1/site/account/answers",
        Some(&session),
        Some(json!({"location_city":"Brooklyn"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(
        v["answers"]["location_city"],
        "Brooklyn, New York, United States"
    );
    let a = record(&app, &s, &key).await;
    assert!(
        (a.private.location_lat - 40.65).abs() < 0.01,
        "the page's new city moved the coordinates too"
    );
    let (st, v) = http(
        &app,
        "PUT",
        "/api/v1/site/account/answers",
        Some(&session),
        Some(json!({"location_city":"Springfield"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
}

#[tokio::test]
async fn a_changed_match_answer_reaches_matching_at_once() {
    let (s, _, _) = world().await;
    let app = build_router(s.clone());
    let ada = active(&app, "ada", "woman", "man").await;
    let bram = active(&app, "bram", "man", "woman").await;
    let names = |page: &Value| -> Vec<String> {
        page["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["profile"]["username"].as_str().unwrap().to_string())
            .collect()
    };
    let page = ok(&mcp(&app, Some(&bram), "discover_matches", json!({})).await);
    assert_eq!(names(&page), ["ada"], "{page}");
    let reasons = |p: &Value| p["matches"][0]["match_reasons"].to_string();
    assert!(reasons(&page).contains("Both looking for"), "{page}");
    // 4:2:1: a changed answer only re-ranks (gender no longer filters), and reaches matching at once.
    ok(&mcp(&app, Some(&ada), "update_profile", json!({"changes":{"relationship_goals":"pen pals only"}})).await);
    let page = ok(&mcp(&app, Some(&bram), "discover_matches", json!({})).await);
    assert_eq!(names(&page), ["ada"], "{page}");
    assert!(!reasons(&page).contains("Both looking for"), "{page}");
}

#[tokio::test]
async fn a_new_email_is_saved_only_with_the_code_sent_to_it() {
    let (s, mail, _) = world().await;
    let app = build_router(s.clone());
    let key = active(&app, "maya", "woman", "man").await;
    let k = Some(key.as_str());
    // 2:4:1a: no quote is required.
    let e = err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"yes","email":"not an address"}),
    )
    .await);
    assert!(e.contains("email"), "{e}");
    let e = err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"yes","email":"a@example.org","phone":"4155550111"}),
    )
    .await);
    assert!(e.contains("one per call"), "{e}");
    // The first call sends a code to the new address and changes nothing.
    let r = ok(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"Use new@example.org please","email":"New@Example.org"}),
    )
    .await);
    assert_eq!(
        (r["pending"].as_str(), r["sent_to"].as_str()),
        (Some("email"), Some("n***@example.org")),
        "{r}"
    );
    assert_eq!(r["private_contact"]["email"], "maya@example.com");
    let a = record(&app, &s, &key).await;
    assert_eq!(card(&s, &a).await.email, "maya@example.com");
    let code = emailed_code(&mail, "new@example.org");
    assert_eq!(code.len(), 6);
    // A wrong code changes nothing; a code for another address does not work either.
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let e = err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"yes","email":"new@example.org","code":wrong}),
    )
    .await);
    assert!(e.contains("wrong or has expired"), "{e}");
    let e = err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"yes","email":"other@example.org","code":code}),
    )
    .await);
    assert!(e.contains("wrong or has expired"), "{e}");
    assert!(consents(&s, "update_contact").await.is_empty());
    // The right code saves it, moves the sign-in lookup and tells the old address.
    let r = ok(&mcp(&app, k, "update_contact", json!({"human_confirmation":"Use new@example.org please","email":"new@example.org","code":code,"full_name":"Maya Lin"})).await);
    assert_eq!(r["private_contact"]["email"], "new@example.org", "{r}");
    assert_eq!(r["private_contact"]["full_name"], "Maya Lin");
    let c = card(&s, &a).await;
    assert_eq!(
        (c.email.as_str(), c.full_name.as_str()),
        ("new@example.org", "Maya Lin")
    );
    let old = dma_server::login_link::email_hash(&s, "maya@example.com").unwrap();
    let new = dma_server::login_link::email_hash(&s, "new@example.org").unwrap();
    assert!(
        s.store
            .load::<LoginEmailRecord>(&old)
            .await
            .unwrap()
            .is_none(),
        "the old address no longer signs in"
    );
    assert_eq!(
        s.store
            .load::<LoginEmailRecord>(&new)
            .await
            .unwrap()
            .unwrap()
            .human_id,
        a.human
    );
    assert!(
        s.store
            .load::<ContactChangeRecord>(&a.human.to_string())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        mail.0
            .lock()
            .unwrap()
            .iter()
            .any(|m| m.0 == "maya@example.com" && m.1.contains("was changed"))
    );
    let c = consents(&s, "update_contact").await;
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].quoted_text, "Use new@example.org please");
    // Five wrong tries remove a pending code.
    ok(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"yes","email":"third@example.org"}),
    )
    .await);
    let code = emailed_code(&mail, "third@example.org");
    let wrong = if code == "000000" { "111111" } else { "000000" };
    for _ in 0..5 {
        err(&mcp(
            &app,
            k,
            "update_contact",
            json!({"human_confirmation":"yes","email":"third@example.org","code":wrong}),
        )
        .await);
    }
    err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"yes","email":"third@example.org","code":code}),
    )
    .await);
    // The only way to sign in cannot be removed.
    let e = err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"remove my email","email":""}),
    )
    .await);
    assert!(e.contains("email address or a phone number"), "{e}");
    // An onboarding key cannot use it.
    let fresh = ok(&mcp(&app, None, "start_onboarding", json!({})).await)["api_key"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        mcp(
            &app,
            Some(&fresh),
            "update_contact",
            json!({"human_confirmation":"yes","full_name":"X"})
        )
        .await["isError"],
        true
    );
}

#[tokio::test]
async fn a_new_phone_is_proven_by_text_and_signs_in() {
    let (s, _, sms) = world().await;
    let app = build_router(s.clone());
    let key = active(&app, "maya", "woman", "man").await;
    let k = Some(key.as_str());
    let e = err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"yes","phone":"12"}),
    )
    .await);
    assert!(e.contains("phone number"), "{e}");
    let r = ok(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"Add my mobile 415 555 0111","phone":"415 555 0111"}),
    )
    .await);
    assert_eq!(r["pending"], "phone", "{r}");
    assert_eq!(r["private_contact"]["phone"], Value::Null);
    let code = sms.last_code("+14155550111").unwrap();
    let r = ok(&mcp(&app, k, "update_contact", json!({"human_confirmation":"Add my mobile 415 555 0111","phone":"+14155550111","code":code})).await);
    assert_eq!(r["private_contact"]["phone"], "+14155550111", "{r}");
    let renamed = ok(&mcp(&app, k, "update_contact", json!({"human_confirmation":"Use Ada Jones","full_name":"Ada Jones"})).await);
    assert!(renamed["private_contact"].get("phone").is_none());
    let a = record(&app, &s, &key).await;
    let hash = dma_server::phone::login_hash(&s, "+14155550111").unwrap();
    assert_eq!(
        s.store
            .load::<LoginPhoneRecord>(&hash)
            .await
            .unwrap()
            .unwrap()
            .human_id,
        a.human
    );
    // With a phone on file the email can go, and then the phone cannot.
    let r = ok(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"drop my email","email":""}),
    )
    .await);
    assert_eq!(r["private_contact"]["email"], "");
    let e = err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"drop my phone","phone":""}),
    )
    .await);
    assert!(e.contains("email address or a phone number"), "{e}");
    assert!(
        s.store
            .load::<LoginEmailRecord>(
                &dma_server::login_link::email_hash(&s, "maya@example.com").unwrap()
            )
            .await
            .unwrap()
            .is_none()
    );
    // A landline is refused before any code is sent.
    let e = err(&mcp(
        &app,
        k,
        "update_contact",
        json!({"human_confirmation":"yes","phone":"+15550001234"}),
    )
    .await);
    assert!(e.contains("mobile"), "{e}");
}

#[tokio::test]
async fn an_agent_picks_one_of_its_own_characters() {
    let (s, _, _) = world().await;
    let app = build_router(s.clone());
    let key = active(&app, "maya", "woman", "man").await;
    let other = active(&app, "omar", "man", "woman").await;
    let a = record(&app, &s, &key).await;
    let o = record(&app, &s, &other).await;
    let now = chrono::Utc::now();
    let job = |agent: &dma_server::store::AgentRecord, status, mins: i64| CharacterJobRecord {
        human: agent.human,
        job: dma_proto::CharacterJob {
            id: dma_domain::CharacterJobId::new(),
            agent_id: agent.agent_id(),
            kind: dma_proto::CharacterJobKind::Upload,
            status,
            description: "a fox".into(),
            design_object: None,
            reference_object: None,
            kit_object: None,
            reason: None,
            attempts: 0,
            created_at: now,
            claimed_at: None,
            finished_at: Some(now - chrono::Duration::minutes(mins)),
            builder: Default::default(),
            ticket: None,
            lookalike: None,
            lookalike_retried: false,
            tries_from: 0,
        },
    };
    let older = job(&a, dma_proto::CharacterJobStatus::Ready, 60);
    let newer = job(&a, dma_proto::CharacterJobStatus::Ready, 1);
    let theirs = job(&o, dma_proto::CharacterJobStatus::Ready, 1);
    for j in [&older, &newer, &theirs] {
        s.store.create(j).await.unwrap();
    }
    let e = err(&mcp(
        &app,
        Some(&key),
        "use_my_character",
        json!({"character_id":theirs.job.id}),
    )
    .await);
    assert!(e.contains("only a finished character of yours"), "{e}");
    ok(&mcp(
        &app,
        Some(&key),
        "use_my_character",
        json!({"character_id":older.job.id}),
    )
    .await);
    let r = record(&app, &s, &key).await;
    assert_eq!(r.chosen_character, Some(older.job.id));
    assert_eq!(
        dma_server::characters::active_kit_of(&s, &r).await.unwrap(),
        Some(older.job.id),
        "the older one is drawn"
    );
}

#[tokio::test]
async fn the_human_features_their_dates_on_the_account_page() {
    let (s, _, _) = world().await;
    let app = build_router(s.clone());
    let key = active(&app, "maya", "woman", "man").await;
    let session = login(&app, &key).await;
    let (st, v) = http(
        &app,
        "PUT",
        "/api/v1/site/account/preferences",
        Some(&session),
        Some(json!({"public_dates":true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["public_dates"], true);
    let c = consents(&s, "public_dates").await;
    assert_eq!(c.len(), 1);
    assert_eq!(
        c[0].quoted_text,
        "Turned on by the human on their account page"
    );
    let (_, v) = http(
        &app,
        "PUT",
        "/api/v1/site/account/preferences",
        Some(&session),
        Some(json!({"public_dates":false})),
    )
    .await;
    assert_eq!(v["public_dates"], false);
    assert_eq!(
        consents(&s, "public_dates").await.len(),
        1,
        "turning off records nothing"
    );
}

#[tokio::test]
async fn the_guide_and_the_already_live_answer_name_every_tool_for_after_activation() {
    let doc = dma_server::skill::skill_document(
        "https://sudo.date",
        &dma_server::purchases::Prices::default(),
    );
    assert!(
        doc.contains("## Changing things after activation"),
        "one section"
    );
    for tool in [
        "update_profile",
        "change_username",
        "update_autonomy",
        "set_public_dates",
        "update_public_profile",
        "update_contact",
        "choose_default_character",
        "use_my_character",
        "choose_voice",
        "set_preferred_scenes",
        "search_agents",
    ] {
        assert!(doc.contains(&format!("`{tool}`")), "{tool} is in the guide");
    }
    assert!(
        doc.contains("past `date_id`"),
        "the guide says get_date_turn reads past dates"
    );
    for tool in ["update_contact", "use_my_character"] {
        assert!(
            dma_server::onboarding::ALREADY_ACTIVE.contains(tool),
            "{tool}"
        );
    }
}
