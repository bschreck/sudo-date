// Implements 13:12:1, 13:12:1b, 13:12:1c, 13:12:1d, 13:12:2a, 13:12:3a, 13:12:3b, 13:12:4, 13:12:5b, 13:12:5c — phone
// sign-up with a texted code, wrong and expired codes, the send limits, the text sign-in that answers every number
// alike, a ban by phone, an introduction answered on the account page, and erasure. Twilio is `MockSms`. Runs on the
// in-memory store and, through deploy/firestore-emulator.sh, on the emulator.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::store::{BannedIdentityRecord, LoginPhoneRecord, PhoneVerificationRecord, StoreExt};
use dma_server::twilio::MockSms;
use dma_server::{AppState, build_router, phone, testkit};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const ADA: &str = "+14155550101";

async fn call(app: &Router, path: &str, addr: &str, body: Value, auth: Option<(&str, &str)>) -> (StatusCode, Value) {
    let mut req = Request::post(path)
        .header("content-type", "application/json")
        .header("x-forwarded-for", format!("203.0.113.9, {addr}"));
    if let Some((h, v)) = auth {
        req = req.header(h, v);
    }
    let res = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
async fn get(app: &Router, path: &str, session: &str) -> (StatusCode, Value) {
    let req = Request::get(path).header("x-human-session", session).body(Body::empty()).unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    (status, serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap_or(Value::Null))
}
async fn mcp_raw(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let bearer = format!("Bearer {key}");
    call(app, "/mcp", "198.51.100.200", body, Some(("authorization", &bearer))).await.1["result"].clone()
}
async fn ok(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let r = mcp_raw(app, key, tool, args).await;
    assert_eq!(r["isError"], false, "{tool}: {r}");
    r["structuredContent"].clone()
}
async fn err(app: &Router, key: &str, tool: &str, args: Value) -> String {
    let r = mcp_raw(app, key, tool, args).await;
    assert_eq!(r["isError"], true, "{tool}: {r}");
    r["content"][0]["text"].as_str().unwrap_or_default().to_string()
}
fn profile(user: &str, name: &str, gender: &str, seeking: &str) -> Value {
    json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "match_profile":{"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}}
    })
}
async fn start(app: &Router) -> String {
    ok(app, "none", "start_onboarding", json!({})).await["api_key"].as_str().unwrap().to_string()
}
async fn activate(app: &Router, key: &str) -> Value {
    let _ = mcp_raw(app, key, "get_onboarding_status", json!({})).await;
    mcp_raw(app, key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await
}
/// A phone-only human, verified and activated.
async fn phone_only(app: &Router, sms: &MockSms, user: &str, name: &str, gender: &str, seeking: &str, number: &str) -> String {
    let key = start(app).await;
    ok(app, &key, "update_onboarding_draft", profile(user, name, gender, seeking)).await;
    ok(app, &key, "update_onboarding_draft", json!({"private_contact":{"full_name":name,"email":null,"phone":null,"instagram_or_socials":null,"intro_note":""}})).await;
    ok(app, &key, "send_phone_code", json!({"phone": number})).await;
    let code = sms.last_code(number).unwrap();
    ok(app, &key, "verify_phone_code", json!({"phone": number, "code": code})).await;
    let r = activate(app, &key).await;
    assert_eq!(r["isError"], false, "{r}");
    key
}
async fn world() -> (AppState, Router, Arc<MockSms>, Arc<dma_server::intros::RecordingMailer>) {
    let mut s = testkit::fresh_state().await;
    let sms = Arc::new(MockSms::default());
    s.sms = Some(sms.clone());
    let mailer = Arc::new(dma_server::intros::RecordingMailer::default());
    s.mailer = Some(mailer.clone());
    s.public_origin = "https://sudo.date".into();
    (s.clone(), build_router(s), sms, mailer)
}
/// Codes go out after the answer; wait until `n` have been texted, or a little while when expecting none.
async fn settle(sms: &MockSms, n: usize) {
    for _ in 0..100 {
        if sms.sent().len() >= n {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}

#[tokio::test]
async fn a_human_signs_up_with_a_phone_alone_after_a_texted_code() {
    let (s, app, sms, _) = world().await;
    let key = start(&app).await;
    ok(&app, &key, "update_onboarding_draft", profile("ada", "Ada", "woman", "man")).await;
    // A card with a phone and no email: the number must be verified first.
    ok(&app, &key, "update_onboarding_draft", json!({"private_contact":{"full_name":"Ada","email":null,"phone":"+1 (415) 555-0101","instagram_or_socials":null,"intro_note":""}})).await;
    let status = ok(&app, &key, "get_onboarding_status", json!({})).await;
    assert_eq!(status["missing_required"], json!(["phone_verification"]), "{status}");
    let _ = ok(&app, &key, "get_onboarding_status", json!({})).await;
    let e = err(&app, &key, "activate", json!({"human_confirmation":"yes","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    assert!(e.contains("verify your human's phone number first"), "{e}");
    // Formats (13:12:1a): a number that is neither a US number nor in international form is refused clearly.
    let e = err(&app, &key, "send_phone_code", json!({"phone":"555 0101"})).await;
    assert!(e.contains("a US number like") && e.contains("international form"), "{e}");
    let e = err(&app, &key, "send_phone_code", json!({"phone":"020 7946 0958"})).await;
    assert!(e.contains("international form"), "{e}");
    assert!(sms.sent().is_empty());

    // A bare US number, as an agent might pass it, is the same number as its E.164 form.
    let sent = ok(&app, &key, "send_phone_code", json!({"phone":"(415) 555-0101"})).await;
    assert_eq!(sent["phone"], "+1••••••••01");
    assert!(sent["message"].as_str().unwrap().contains("verify_phone_code"));
    assert_eq!(sms.sent().len(), 1);
    assert_eq!(sms.sent()[0].0, ADA, "texted in E.164");
    let code = sms.last_code(ADA).unwrap();
    let v = ok(&app, &key, "verify_phone_code", json!({"phone": "415.555.0101", "code": format!(" {code} ")})).await;
    assert_eq!((v["phone"].as_str(), v["saved_on_contact_card"].as_bool()), (Some(ADA), Some(true)));
    let status = ok(&app, &key, "get_onboarding_status", json!({})).await;
    assert_eq!(status["ready_to_activate"], true, "{status}");
    // 13:2:4c: the key holder's own view shows the verified number.
    assert_eq!(status["draft"]["private_contact"]["phone"], ADA, "{status}");
    let r = activate(&app, &key).await;
    assert_eq!(r["isError"], false, "{r}");

    // The number is kept only inside the encrypted card; the lookup is a keyed hash.
    let hash = phone::login_hash(&s, ADA).unwrap();
    let found: LoginPhoneRecord = s.store.load(&hash).await.unwrap().expect("sign-in lookup");
    assert!(s.store.load::<PhoneVerificationRecord>(&found.human_id.to_string()).await.unwrap().is_none(), "used up");
    let dump = testkit::dump(&s).await;
    assert!(!dump.contains("4155550101") && !dump.contains("555-0101"), "no readable number stored");

    // 2:2:1d: no contact is required any more; an email alone is fine without any text.
    let key = start(&app).await;
    ok(&app, &key, "update_onboarding_draft", profile("bram", "Bram", "man", "woman")).await;
    ok(&app, &key, "update_onboarding_draft", json!({"private_contact":{"full_name":"Bram","email":"","phone":null,"instagram_or_socials":null,"intro_note":""}})).await;
    let status = ok(&app, &key, "get_onboarding_status", json!({})).await;
    assert_eq!(status["missing_required"], json!([]), "{status}");
    let e = err(&app, &key, "update_onboarding_draft", json!({"private_contact":{"full_name":"Bram","email":"","phone":"call me maybe","instagram_or_socials":null,"intro_note":""}})).await;
    assert!(e.contains("international form"), "{e}");
    ok(&app, &key, "update_onboarding_draft", json!({"private_contact":{"full_name":"Bram","email":"not-an-address","phone":null,"instagram_or_socials":null,"intro_note":""}})).await;
    let _ = ok(&app, &key, "get_onboarding_status", json!({})).await;
    let e = err(&app, &key, "activate", json!({"human_confirmation":"yes","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    assert!(e.contains("must be an email address"), "{e}");
    // An unverified number beside an email stays on the card but never signs in.
    ok(&app, &key, "update_onboarding_draft", json!({"private_contact":{"full_name":"Bram","email":"bram@example.com","phone":"+14155550102","instagram_or_socials":null,"intro_note":""}})).await;
    assert_eq!(activate(&app, &key).await["isError"], false);
    assert!(s.store.load::<LoginPhoneRecord>(&phone::login_hash(&s, "+14155550102").unwrap()).await.unwrap().is_none());
    assert_eq!(sms.sent().len(), 1, "an email sign-up texts nobody");
}

#[tokio::test]
async fn wrong_expired_and_overused_codes_are_refused() {
    let (_, app, sms, _) = world().await;
    let key = start(&app).await;
    ok(&app, &key, "send_phone_code", json!({"phone": ADA})).await;
    let code = sms.last_code(ADA).unwrap();
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let e = err(&app, &key, "verify_phone_code", json!({"phone": ADA, "code": wrong})).await;
    assert!(e.contains("wrong or has expired"), "{e}");
    let e = err(&app, &key, "verify_phone_code", json!({"phone": ADA, "code": "abc"})).await;
    assert!(e.contains("wrong or has expired"), "{e}");
    // The right code for another number does not count.
    let e = err(&app, &key, "verify_phone_code", json!({"phone": "+14155550199", "code": code})).await;
    assert!(e.contains("wrong or has expired"), "{e}");
    // Expired (Twilio's 10 minutes).
    sms.expire(ADA);
    let e = err(&app, &key, "verify_phone_code", json!({"phone": ADA, "code": code})).await;
    assert!(e.contains("wrong or has expired"), "{e}");
    // Too many wrong tries on one code.
    ok(&app, &key, "send_phone_code", json!({"phone": ADA})).await;
    for _ in 0..4 {
        err(&app, &key, "verify_phone_code", json!({"phone": ADA, "code": "999999"})).await;
    }
    let e = err(&app, &key, "verify_phone_code", json!({"phone": ADA, "code": "999999"})).await;
    assert!(e.contains("too many wrong codes"), "{e}");
    let e = err(&app, &key, "verify_phone_code", json!({"phone": ADA, "code": sms.last_code(ADA).unwrap()})).await;
    assert!(e.contains("too many wrong codes"), "{e}");
    // Premium, landline and unknown numbers are not texted.
    for n in ["+19005550100", "+15550001234", "+9991234567"] {
        let before = sms.sent().len();
        let e = err(&app, &key, "send_phone_code", json!({"phone": n})).await;
        assert!(e.contains("only text a mobile number"), "{n}: {e}");
        assert_eq!(sms.sent().len(), before);
    }
    // Only an onboarding key may ask.
    let (st, _) = call(&app, "/api/v1/onboarding/agent/phone/send", "198.51.100.1", json!({"phone": ADA}), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sends_are_limited_per_number_and_per_human() {
    let (_, app, sms, _) = world().await;
    // Per number: 3 an hour, whoever asks.
    for _ in 0..phone::PER_NUMBER_HOUR {
        let key = start(&app).await;
        ok(&app, &key, "send_phone_code", json!({"phone": ADA})).await;
    }
    let key = start(&app).await;
    let e = err(&app, &key, "send_phone_code", json!({"phone": ADA})).await;
    assert!(e.contains("too many codes sent"), "{e}");
    assert_eq!(sms.sent().len(), phone::PER_NUMBER_HOUR);
    // Per human: 5 an hour, whatever the numbers.
    for i in 0..phone::PER_HUMAN_HOUR {
        ok(&app, &key, "send_phone_code", json!({"phone": format!("+1415555020{i}")})).await;
    }
    let e = err(&app, &key, "send_phone_code", json!({"phone": "+14155550299"})).await;
    assert!(e.contains("too many codes sent"), "{e}");
    // Without Twilio (production with no keys), phone sign-up is refused plainly.
    let mut s = testkit::fresh_state().await;
    s.sms = None;
    let app = build_router(s);
    let key = start(&app).await;
    let e = err(&app, &key, "send_phone_code", json!({"phone": ADA})).await;
    assert_eq!(e, dma_server::twilio::UNAVAILABLE);
    let (st, _) = call(&app, "/api/v1/site/login-phone", "198.51.100.1", json!({"phone": ADA}), None).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn text_sign_in_answers_every_number_alike_and_signs_in_only_with_the_right_code() {
    let (_, app, sms, _) = world().await;
    phone_only(&app, &sms, "ada", "Ada", "woman", "man", ADA).await;
    let texted = sms.sent().len();
    let ask = |number: &str, addr: &str| {
        let (app, body, addr) = (app.clone(), json!({"phone": number, "website": ""}), addr.to_string());
        async move { call(&app, "/api/v1/site/login-phone", &addr, body, None).await }
    };
    let (st, known) = ask("+1 415 555 0101", "198.51.100.1").await;
    assert_eq!((st, known["message"].as_str()), (StatusCode::OK, Some(phone::SENT)));
    settle(&sms, texted + 1).await;
    assert_eq!(sms.sent().len(), texted + 1);
    assert_eq!(sms.sent().last().unwrap().0, ADA, "only the number on the card");
    // An unknown number, and the honeypot: the same answer, nothing texted.
    let (st, unknown) = ask("+14155550177", "198.51.100.2").await;
    assert_eq!((st, &unknown), (StatusCode::OK, &known));
    let (st, trap) = call(&app, "/api/v1/site/login-phone", "198.51.100.3", json!({"phone": ADA, "website": "x"}), None).await;
    assert_eq!((st, &trap), (StatusCode::OK, &known));
    settle(&sms, texted + 2).await;
    assert_eq!(sms.sent().len(), texted + 1);
    assert_eq!(ask("not a number", "198.51.100.4").await.0, StatusCode::BAD_REQUEST);

    // The code step: one refusal for a wrong code and an unknown number; the right code signs in once.
    let check = |number: &str, code: &str| {
        let (app, body) = (app.clone(), json!({"phone": number, "code": code}));
        async move { call(&app, "/api/v1/site/login-phone/verify", "198.51.100.5", body, None).await }
    };
    let code = sms.last_code(ADA).unwrap();
    let (st, wrong) = check(ADA, if code == "000000" { "111111" } else { "000000" }).await;
    let (st2, nobody) = check("+14155550177", &code).await;
    assert_eq!((st, st2), (StatusCode::UNAUTHORIZED, StatusCode::UNAUTHORIZED));
    assert_eq!(wrong, nobody, "an unknown number reads like a wrong code");
    let (st, session) = check(ADA, &code).await;
    assert_eq!(st, StatusCode::OK, "{session}");
    let token = session["session_token"].as_str().unwrap();
    assert!(token.starts_with("dma_site_"));
    let (st, account) = get(&app, "/api/v1/site/account", token).await;
    assert_eq!(st, StatusCode::OK, "{account}");
    assert_eq!((account["username"].as_str(), account["has_email"].as_bool()), (Some("ada"), Some(false)));
    assert_eq!(check(ADA, &code).await.0, StatusCode::UNAUTHORIZED, "a code works once");

    // Limits: 3 requests an hour per number on a server, 5 per client.
    for i in 0..2 {
        assert_eq!(ask(ADA, &format!("192.0.2.{i}")).await.0, StatusCode::OK);
    }
    assert_eq!(ask(ADA, "192.0.2.50").await.0, StatusCode::TOO_MANY_REQUESTS);
    for i in 0..phone::LOGIN_PER_CLIENT {
        assert_eq!(ask(&format!("+1415555030{i}"), "198.51.100.77").await.0, StatusCode::OK);
    }
    assert_eq!(ask("+14155550399", "198.51.100.77").await.0, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_suspended_persons_number_is_banned_and_can_be_unbanned() {
    let (s, app, sms, _) = world().await;
    let key = phone_only(&app, &sms, "ada", "Ada", "woman", "man", ADA).await;
    let found: LoginPhoneRecord = s.store.load(&phone::login_hash(&s, ADA).unwrap()).await.unwrap().unwrap();
    let agent = dma_server::db::agent_of_human(&s, found.human_id).await.unwrap().unwrap().profile.agent_id;
    assert!(dma_server::strikes::record_strike(&s, agent, &[], true).await.unwrap(), "a critical strike suspends");
    let hash = phone::ban_hash(&s.ban_key, ADA).unwrap();
    let ban: BannedIdentityRecord = s.store.load(&hash).await.unwrap().expect("the number is banned");
    assert_eq!(ban.agent_id, Some(agent));

    // The text sign-in sends nothing to a banned number, with the usual answer.
    let texted = sms.sent().len();
    let (st, r) = call(&app, "/api/v1/site/login-phone", "198.51.100.1", json!({"phone": ADA}), None).await;
    assert_eq!((st, r["message"].as_str()), (StatusCode::OK, Some(phone::SENT)));
    settle(&sms, texted + 1).await;
    assert_eq!(sms.sent().len(), texted);

    // Erasure keeps the ban but not its link to the person; a fresh sign-up with the number is refused.
    ok(&app, &key, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await;
    let ban: BannedIdentityRecord = s.store.load(&hash).await.unwrap().expect("kept through erasure");
    assert_eq!((ban.agent_id, ban.human_id), (None, None));
    let key = start(&app).await;
    let e = err(&app, &key, "send_phone_code", json!({"phone": "+1 415 555 0101"})).await;
    assert_eq!(e, phone::BANNED_PHONE);
    let e = err(&app, &key, "update_onboarding_draft", json!({"private_contact":{"full_name":"A","email":"new@example.com","phone":ADA,"instagram_or_socials":null,"intro_note":""}})).await;
    assert_eq!(e, phone::BANNED_PHONE);
    assert_eq!(sms.sent().len(), texted);

    // The operator lifts it by number.
    assert!(dma_server::strikes::unban(&*s.store, &s.ban_key, "+1 415 555 0101").await.unwrap());
    ok(&app, &key, "send_phone_code", json!({"phone": ADA})).await;
}

#[tokio::test]
#[ignore = "introductions are retired (10:2:2a)"]
async fn a_human_without_email_answers_an_introduction_on_the_account_page() {
    let (s, app, sms, mailer) = world().await;
    let ada = phone_only(&app, &sms, "ada", "Ada", "woman", "man", ADA).await;
    let bram = start(&app).await;
    ok(&app, &bram, "update_onboarding_draft", profile("bram_s", "Bram", "man", "woman")).await;
    ok(&app, &bram, "update_onboarding_draft", json!({"private_contact":{"full_name":"Bram","email":"bram@example.com","phone":null,"instagram_or_socials":null,"intro_note":""}})).await;
    assert_eq!(activate(&app, &bram).await["isError"], false);
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(&app, &ada, "request_date", json!({"target_username":"bram_s","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})).await;
    let acc = ok(&app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await;
    let date = acc["date_id"].as_str().unwrap().to_string();
    for (k, say) in [(&ada, "Bye!"), (&bram, "Bye then!")] {
        ok(&app, k, "submit_date_line", json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"","compatibility_0_to_100":70,"wants_to_end":true})).await;
    }
    ok(&app, &ada, "request_introduction", json!({"date_id":date,"human_confirmation":"Yes, introduce us"})).await;
    ok(&app, &bram, "request_introduction", json!({"date_id":date,"human_confirmation":"Sure"})).await;
    // Only Bram, who has an address, is emailed; Ada's agent is told to send her to the account page.
    let mails = mailer.0.lock().unwrap().clone();
    assert_eq!(mails.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["bram@example.com"]);
    let v = ok(&app, &ada, "get_introduction", json!({"date_id":date})).await;
    assert!(v["note"].as_str().unwrap().contains("https://sudo.date/account"), "{v}");

    // Ada signs in by text and says yes on the account page; Bram presses yes in his email.
    let texted = sms.sent().len();
    call(&app, "/api/v1/site/login-phone", "198.51.100.1", json!({"phone": ADA}), None).await;
    settle(&sms, texted + 1).await;
    let (_, session) =
        call(&app, "/api/v1/site/login-phone/verify", "198.51.100.1", json!({"phone": ADA, "code": sms.last_code(ADA).unwrap()}), None).await;
    let session = session["session_token"].as_str().unwrap().to_string();
    let (_, account) = get(&app, "/api/v1/site/account", &session).await;
    assert_eq!(account["introductions"][0]["awaiting_your_answer"], true, "{account}");
    assert_eq!(account["introductions"][0]["partner_first_name"], "Bram");
    let path = format!("/api/v1/site/account/introductions/{date}");
    let (st, list) = call(&app, &path, "198.51.100.1", json!({"share": true}), Some(("x-human-session", &session))).await;
    assert_eq!(st, StatusCode::OK, "{list}");
    assert_eq!(list[0]["you_said_yes"], true);
    let (st, _) = call(&app, &path, "198.51.100.1", json!({"share": true}), Some(("x-human-session", &session))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "answered once");
    // Someone else's session cannot answer it.
    let token = mails[0].2.split("/intro/").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    let res = app
        .clone()
        .oneshot(
            Request::post(format!("/intro/{token}"))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from("choice=share"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    // Released: Ada's notice is on the account page and with her agent, never by text or email.
    let (_, account) = get(&app, "/api/v1/site/account", &session).await;
    assert_eq!(account["introductions"][0]["status"], "released", "{account}");
    assert!(account["introductions"][0]["partner_shared"]["first_name"] == "Bram");
    let v = ok(&app, &ada, "get_introduction", json!({"date_id":date})).await;
    assert!(v["note"].as_str().unwrap().contains("no email on file"), "{v}");
    let mails = mailer.0.lock().unwrap().clone();
    assert!(mails.iter().all(|m| m.0 == "bram@example.com"), "nothing emailed to a human without an address");
    assert_eq!(sms.sent().len(), texted + 1, "no text notices (13:12:4)");
    let _ = s;
}

#[tokio::test]
async fn deleting_the_account_erases_the_number() {
    let (s, app, sms, _) = world().await;
    let key = phone_only(&app, &sms, "ada", "Ada", "woman", "man", ADA).await;
    let hash = phone::login_hash(&s, ADA).unwrap();
    let found: LoginPhoneRecord = s.store.load(&hash).await.unwrap().unwrap();
    let human = found.human_id.to_string();
    assert!(testkit::dump(&s).await.contains("sms_limits/"), "the limits name the human");
    ok(&app, &key, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await;
    let dump = testkit::dump(&s).await;
    assert!(!dump.contains(&hash), "the sign-in lookup is gone");
    assert!(!dump.contains(&human), "nothing names the person: {dump}");
    assert!(!dump.contains("login_phones/") && !dump.contains("phone_verifications/") && !dump.contains("sms_limits/"), "{dump}");
    // The number no longer signs in.
    let texted = sms.sent().len();
    call(&app, "/api/v1/site/login-phone", "198.51.100.9", json!({"phone": ADA}), None).await;
    settle(&sms, texted + 1).await;
    assert_eq!(sms.sent().len(), texted);
}

/// 13:2:4c: verifying before any contact was saved still puts the number on the card, and the human's own view shows
/// it; the public profile never does.
#[tokio::test]
async fn a_number_verified_before_any_contact_shows_in_the_humans_own_view() {
    let (_, app, sms, _) = world().await;
    let key = start(&app).await;
    ok(&app, &key, "update_onboarding_draft", profile("zoe", "Zoe", "woman", "man")).await;
    ok(&app, &key, "send_phone_code", json!({"phone":"4155550109"})).await;
    let code = sms.last_code("+14155550109").unwrap();
    let v = ok(&app, &key, "verify_phone_code", json!({"phone":"4155550109","code":code})).await;
    assert_eq!(v["saved_on_contact_card"], true, "{v}");
    let status = ok(&app, &key, "get_onboarding_status", json!({})).await;
    assert_eq!(status["draft"]["private_contact"]["phone"], "+14155550109", "{status}");
    assert_eq!(status["missing_required"], json!([]), "{status}");
    // The email path: a later email is merged beside the number, and shown too.
    let d = ok(&app, &key, "update_onboarding_draft", json!({"private_contact":{"email":"zoe@example.com"}})).await;
    assert_eq!(d["draft"]["private_contact"]["email"], "zoe@example.com", "{d}");
    assert_eq!(d["draft"]["private_contact"]["phone"], "+14155550109", "the number survives: {d}");
    let r = activate(&app, &key).await;
    assert_eq!(r["isError"], false, "{r}");
    let me = ok(&app, &key, "get_agent_profile", json!({"username":"zoe"})).await;
    assert!(!me.to_string().contains("555") && !me.to_string().contains("zoe@example.com"), "never public: {me}");
}
