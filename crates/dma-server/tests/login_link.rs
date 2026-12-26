// Implements 13:7:3h, 13:7:3m, 13:7:6a, 13:7:6b, 13:7:6d — the account page's emailed sign-in link and code: a match, no
// match with the same answer and an email saying there is no account, a suspended person's address with nothing sent, the honeypot, the rate limits, single use, erasure, the one-time backfill, the
// code typed where the human asked (once, hashed, five tries, limited) and a link that a page view never uses.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::intros::RecordingMailer;
use dma_server::store::{BannedIdentityRecord, LoginCodeRecord, LoginEmailRecord, SiteLoginRecord, StoreExt};
use dma_server::{AppState, build_router, login_link, testkit};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn call(app: &Router, path: &str, addr: &str, body: Value, bearer: Option<&str>) -> (StatusCode, Value) {
    let mut req = Request::post(path)
        .header("content-type", "application/json")
        .header("x-forwarded-for", format!("203.0.113.9, {addr}"));
    if let Some(k) = bearer {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let res = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let (_, v) = call(app, "/mcp", "198.51.100.200", body, Some(key)).await;
    assert_eq!(v["result"]["isError"], false, "{tool}: {v}");
    v["result"]["structuredContent"].clone()
}
async fn onboard(app: &Router, user: &str, email: &str) -> String {
    let key = mcp(app, "none", "start_onboarding", json!({})).await["api_key"].as_str().unwrap().to_string();
    mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":"Ada","agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Ada","age":31,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Ada","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    }))
    .await;
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    key
}
async fn world() -> (AppState, Router, Arc<RecordingMailer>) {
    let mut s = testkit::fresh_state().await;
    let mailer = Arc::new(RecordingMailer::default());
    s.mailer = Some(mailer.clone());
    s.public_origin = "https://sudo.date".into();
    let app = build_router(s.clone());
    (s, app, mailer)
}
fn sent(m: &RecordingMailer) -> Vec<(String, String, String, String)> {
    m.0.lock().unwrap().clone()
}
/// The email goes out after the answer; wait until `n` have been sent, or a little while when expecting none.
async fn settle(m: &RecordingMailer, n: usize) {
    for _ in 0..100 {
        if sent(m).len() >= n {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}
/// The 6-digit code in a sign-in email (13:7:6a).
fn email_code(text: &str) -> String {
    let code = text.split("Your sign-in code is ").nth(1).expect("a code in the email")[..6].to_string();
    assert!(code.chars().all(|c| c.is_ascii_digit()), "{code}");
    code
}
async fn get_page(app: &Router, path: &str) -> StatusCode {
    let req = Request::get(path).header("x-forwarded-for", "203.0.113.9, 198.51.100.60").body(Body::empty()).unwrap();
    app.clone().oneshot(req).await.unwrap().status()
}
/// Asks for a sign-in email for Ada's address and returns its text.
async fn ask_for_email(app: &Router, mailer: &RecordingMailer, from: &str) -> String {
    let before = sent(mailer).len();
    let (st, _) = call(app, "/api/v1/site/login-link", from, json!({"email":"ada@example.com","website":""}), None).await;
    assert_eq!(st, StatusCode::OK);
    settle(mailer, before + 1).await;
    sent(mailer).last().unwrap().2.clone()
}
fn link_token(text: &str) -> String {
    text.split("#login=").nth(1).unwrap().split_whitespace().next().unwrap().to_string()
}

#[tokio::test]
async fn a_known_address_gets_a_single_use_link_and_an_unknown_one_the_same_answer_and_a_no_account_email() {
    let (_, app, mailer) = world().await;
    onboard(&app, "ada", "Ada.Person@Example.com").await;
    let ask = |email: &str, addr: &str| {
        let app = app.clone();
        let body = json!({"email": email, "website": ""});
        let addr = addr.to_string();
        async move { call(&app, "/api/v1/site/login-link", &addr, body, None).await }
    };

    // A match, typed differently from the card: the card's own address gets the link.
    let (st, known) = ask("  ada.person@example.com ", "198.51.100.1").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(known["message"], login_link::SENT);
    settle(&mailer, 1).await;
    let mails = sent(&mailer);
    assert_eq!(mails.len(), 1);
    let (to, subject, text, html) = &mails[0];
    assert_eq!(to, "Ada.Person@Example.com", "only ever the address on file");
    let code = email_code(text);
    assert_eq!(subject, &format!("Your sudo.date sign-in code: {code}"));
    assert!(text.contains("https://sudo.date/account#login=dma_login_"), "{text}");
    assert!(html.contains("Sign in to your account") && html.contains(">sudo.date</a>"), "brand template");
    assert!(text.ends_with("-- \n$ sudo.date \u{2665}\n"), "the one-line footer: {text}");

    // No match (13:7:12c): the very same answer, and one email saying there is no account, whose code and button lead
    // into creating one with an invite, never into signing in.
    let (st, unknown) = ask(" Nobody@Example.com", "198.51.100.2").await;
    assert_eq!((st, &unknown), (StatusCode::OK, &known));
    settle(&mailer, 2).await;
    let mails = sent(&mailer);
    assert_eq!(mails.len(), 2, "one sign-up email");
    let (to, subject, none_text, none_html) = &mails[1];
    assert_eq!(to, "nobody@example.com");
    assert!(subject.starts_with("Your sudo.date code: "), "{subject}");
    assert!(none_text.contains("no sudo.date account for it yet") && none_text.contains("No invite code is needed"), "{none_text}");
    assert!(none_text.contains("https://sudo.date/account#signup=dma_signup_"), "{none_text}");
    assert!(!none_text.contains("waitlist"), "13:6:3f: no waitlist: {none_text}");
    assert!(none_text.contains("If you didn't ask for this"), "{none_text}");
    assert!(!none_text.contains("#login=") && !none_text.contains("sign-in code is"), "nothing to sign in with: {none_text}");
    assert!(none_html.contains("No account for this address yet") && none_html.contains(">sudo.date</a>"), "brand template");
    // The honeypot: the same answer, nothing sent.
    let (st, trap) =
        call(&app, "/api/v1/site/login-link", "198.51.100.3", json!({"email":"ada.person@example.com","website":"spam"}), None).await;
    assert_eq!((st, &trap), (StatusCode::OK, &known));
    settle(&mailer, 3).await;
    assert_eq!(sent(&mailer).len(), 2, "no email for a bot");
    // A malformed address is refused.
    assert_eq!(ask("not-an-address", "198.51.100.4").await.0, StatusCode::BAD_REQUEST);

    // The link works once, as get_account_link's does.
    let token = link_token(text);
    let (st, session) = call(&app, "/api/v1/site/login", "198.51.100.5", json!({"token": token}), None).await;
    assert_eq!(st, StatusCode::OK, "{session}");
    assert!(session["session_token"].as_str().unwrap().starts_with("dma_site_"));
    let (st, again) = call(&app, "/api/v1/site/login", "198.51.100.5", json!({"token": token}), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{again}");
}

#[tokio::test]
async fn requests_are_limited_per_client_and_per_address() {
    let (_, app, mailer) = world().await;
    onboard(&app, "ada", "ada@example.com").await;
    // Per address: 3 an hour, from any client.
    for i in 0..login_link::PER_ADDRESS {
        let (st, _) = call(&app, "/api/v1/site/login-link", &format!("192.0.2.{i}"), json!({"email":"ada@example.com"}), None).await;
        assert_eq!(st, StatusCode::OK);
    }
    let (st, _) = call(&app, "/api/v1/site/login-link", "192.0.2.99", json!({"email":"ADA@example.com"}), None).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    settle(&mailer, 3).await;
    assert_eq!(sent(&mailer).len(), 3);
    // Per client: 5 an hour, whatever the address.
    for i in 0..login_link::PER_CLIENT {
        let (st, _) = call(&app, "/api/v1/site/login-link", "198.51.100.77", json!({"email": format!("x{i}@example.com")}), None).await;
        assert_eq!(st, StatusCode::OK);
    }
    let (st, _) = call(&app, "/api/v1/site/login-link", "198.51.100.77", json!({"email":"y@example.com"}), None).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    // Each allowed unknown address got its no-account email (13:7:3m); the refused one got nothing.
    let total = 3 + login_link::PER_CLIENT as usize;
    settle(&mailer, total + 1).await;
    let mails = sent(&mailer);
    assert_eq!(mails.len(), total);
    assert!(mails[3..].iter().all(|m| m.1.starts_with("Your sudo.date code: ")), "13:7:12c");
    assert!(!mails.iter().any(|m| m.0 == "y@example.com"));
    // An unknown address is limited like a known one: 3 an hour.
    for i in 0..login_link::PER_ADDRESS {
        let (st, _) = call(&app, "/api/v1/site/login-link", &format!("192.0.2.{}", 50 + i), json!({"email":"new@example.com"}), None).await;
        assert_eq!(st, StatusCode::OK);
    }
    let (st, _) = call(&app, "/api/v1/site/login-link", "192.0.2.99", json!({"email":"new@example.com"}), None).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    settle(&mailer, total + login_link::PER_ADDRESS as usize + 1).await;
    assert_eq!(sent(&mailer).iter().filter(|m| m.0 == "new@example.com").count(), login_link::PER_ADDRESS as usize);
}

#[tokio::test]
async fn a_suspended_persons_address_gets_nothing_with_or_without_an_account() {
    let (s, app, mailer) = world().await;
    onboard(&app, "ada", "ada@example.com").await;
    let found: LoginEmailRecord = s.store.load(&login_link::email_hash(&s, "ada@example.com").unwrap()).await.unwrap().unwrap();
    let agent = dma_server::db::agent_of_human(&s, found.human_id).await.unwrap().unwrap().profile.agent_id;
    assert!(dma_server::strikes::record_strike(&s, agent, &[], true).await.unwrap(), "a critical strike suspends");
    let mailed = sent(&mailer).len();
    let (st, r) = call(&app, "/api/v1/site/login-link", "198.51.100.1", json!({"email":"ada@example.com"}), None).await;
    assert_eq!((st, r["message"].as_str()), (StatusCode::OK, Some(login_link::SENT)));
    // A banned address with no account left gets no no-account email either.
    let hash = s.ban_key.hash("gone@example.com").unwrap();
    s.store
        .save(&BannedIdentityRecord { email_hash: hash, agent_id: None, human_id: None, categories: vec![], banned_at: chrono::Utc::now() })
        .await
        .unwrap();
    let (st, r) = call(&app, "/api/v1/site/login-link", "198.51.100.2", json!({"email":"gone@example.com"}), None).await;
    assert_eq!((st, r["message"].as_str()), (StatusCode::OK, Some(login_link::SENT)));
    settle(&mailer, mailed + 1).await;
    assert_eq!(sent(&mailer).len(), mailed, "nothing to a suspended person's address");
}

#[tokio::test]
async fn the_lookup_is_written_at_activation_erased_with_the_account_and_backfilled_once() {
    let (s, app, mailer) = world().await;
    let key = onboard(&app, "ada", "ada@example.com").await;
    let hash = login_link::email_hash(&s, "ada@example.com").unwrap();
    assert_ne!(Some(hash.clone()), s.ban_key.hash("ada@example.com"), "never the ban hash");
    let r: LoginEmailRecord = s.store.load(&hash).await.unwrap().expect("written at activation");

    // Humans activated before the lookup existed get it once.
    s.store.remove::<LoginEmailRecord>(&hash).await.unwrap();
    assert_eq!(login_link::backfill_once(&s).await.unwrap().written, 1);
    assert_eq!(s.store.load::<LoginEmailRecord>(&hash).await.unwrap(), Some(r.clone()));
    s.store.remove::<LoginEmailRecord>(&hash).await.unwrap();
    assert_eq!(login_link::backfill_once(&s).await.unwrap().written, 0, "the marker stops a second run");
    login_link::backfill_once(&s).await.unwrap();
    assert!(s.store.load::<LoginEmailRecord>(&hash).await.unwrap().is_none());
    s.store.save(&login_link::record(&s, r.human_id, "ada@example.com").unwrap()).await.unwrap();

    // Erasing the account removes it, and the address then gets no link, only the sign-up email (13:7:12c).
    mcp(&app, &key, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await;
    assert!(s.store.load::<LoginEmailRecord>(&hash).await.unwrap().is_none());
    let (st, _) = call(&app, "/api/v1/site/login-link", "198.51.100.9", json!({"email":"ada@example.com"}), None).await;
    assert_eq!(st, StatusCode::OK);
    settle(&mailer, 1).await;
    let mails = sent(&mailer);
    assert_eq!(mails.len(), 1);
    assert!(mails[0].1.starts_with("Your sudo.date code: "));
    assert!(!mails[0].2.contains("#login="));
}

#[tokio::test]
async fn the_emailed_code_signs_in_where_it_was_asked_once_and_uses_up_the_link() {
    let (s, app, mailer) = world().await;
    onboard(&app, "ada", "ada@example.com").await;
    let text = ask_for_email(&app, &mailer, "198.51.100.30").await;
    let (code, token) = (email_code(&text), link_token(&text));

    // Stored only as a keyed hash, bound to the address and the link it came with.
    let hash = login_link::email_hash(&s, "ada@example.com").unwrap();
    let stored: LoginCodeRecord = s.store.load(&hash).await.unwrap().expect("the code is kept");
    assert!(!stored.code_hash.contains(&code) && stored.code_hash.len() == 64, "hashed");
    assert_eq!(stored.tries, 0);
    let left = stored.expires_at - chrono::Utc::now();
    assert!(left > chrono::Duration::minutes(14) && left <= chrono::Duration::minutes(15), "15 minutes");

    // Typed with a space, from another client: signs in.
    let spaced = format!("{} {}", &code[..3], &code[3..]);
    let (st, session) = call(&app, "/api/v1/site/login-code", "198.51.100.31", json!({"email":"ADA@example.com","code":spaced}), None).await;
    assert_eq!(st, StatusCode::OK, "{session}");
    let session = session["session_token"].as_str().unwrap().to_string();
    assert!(session.starts_with("dma_site_"));
    let req = Request::get("/api/v1/site/account").header("x-human-session", &session).body(Body::empty()).unwrap();
    assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::OK, "a working session");

    // Once: the code again fails, and the link it came with is used up too.
    let (st, again) = call(&app, "/api/v1/site/login-code", "198.51.100.31", json!({"email":"ada@example.com","code":code}), None).await;
    assert_eq!((st, again["error"].as_str()), (StatusCode::UNAUTHORIZED, Some(login_link::CODE_WRONG)));
    assert!(s.store.load::<LoginCodeRecord>(&hash).await.unwrap().is_none());
    let (st, _) = call(&app, "/api/v1/site/login", "198.51.100.31", json!({"token": token}), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // An unknown address answers exactly as a wrong code does; a malformed one is refused.
    let (st, unknown) = call(&app, "/api/v1/site/login-code", "198.51.100.32", json!({"email":"nobody@example.com","code":"123456"}), None).await;
    assert_eq!((st, unknown["error"].as_str()), (StatusCode::UNAUTHORIZED, Some(login_link::CODE_WRONG)));
    let (st, _) = call(&app, "/api/v1/site/login-code", "198.51.100.32", json!({"email":"nope","code":"123456"}), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn five_wrong_tries_kill_the_code_and_an_expired_one_never_works() {
    let (s, app, mailer) = world().await;
    onboard(&app, "ada", "ada@example.com").await;
    let hash = login_link::email_hash(&s, "ada@example.com").unwrap();
    let text = ask_for_email(&app, &mailer, "198.51.100.40").await;
    let code = email_code(&text);
    let wrong = format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000);
    for i in 1..login_link::CODE_TRIES {
        let (st, _) = call(&app, "/api/v1/site/login-code", &format!("192.0.2.{i}"), json!({"email":"ada@example.com","code":wrong}), None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        assert_eq!(s.store.load::<LoginCodeRecord>(&hash).await.unwrap().unwrap().tries, i, "counted in the store");
    }
    let (st, _) = call(&app, "/api/v1/site/login-code", "192.0.2.50", json!({"email":"ada@example.com","code":wrong}), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert!(s.store.load::<LoginCodeRecord>(&hash).await.unwrap().is_none(), "the fifth wrong try removes it");
    let (st, _) = call(&app, "/api/v1/site/login-code", "192.0.2.51", json!({"email":"ada@example.com","code":code}), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "the right code no longer works");
    // The link from the same email still does, once.
    let (st, _) = call(&app, "/api/v1/site/login", "192.0.2.51", json!({"token": link_token(&text)}), None).await;
    assert_eq!(st, StatusCode::OK);

    // A newer email replaces the code; past its 15 minutes it fails and is removed.
    let text = ask_for_email(&app, &mailer, "198.51.100.41").await;
    let code = email_code(&text);
    let mut r: LoginCodeRecord = s.store.load(&hash).await.unwrap().unwrap();
    assert_eq!(r.tries, 0);
    r.expires_at = chrono::Utc::now() - chrono::Duration::seconds(1);
    s.store.save(&r).await.unwrap();
    let (st, _) = call(&app, "/api/v1/site/login-code", "192.0.2.52", json!({"email":"ada@example.com","code":code}), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert!(s.store.load::<LoginCodeRecord>(&hash).await.unwrap().is_none());
}

#[tokio::test]
async fn code_checks_are_limited_per_client() {
    let (_, app, _) = world().await;
    for _ in 0..login_link::CODE_CHECKS_PER_CLIENT {
        let (st, _) = call(&app, "/api/v1/site/login-code", "198.51.100.88", json!({"email":"x@example.com","code":"000000"}), None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }
    let (st, _) = call(&app, "/api/v1/site/login-code", "198.51.100.88", json!({"email":"x@example.com","code":"000000"}), None).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn opening_the_page_never_uses_a_link_only_its_post_does() {
    let (s, app, mailer) = world().await;
    onboard(&app, "ada", "ada@example.com").await;
    let text = ask_for_email(&app, &mailer, "198.51.100.70").await;
    let token = link_token(&text);
    let hash = dma_server::security::token_hash(&token);
    // A preview, a scanner or a long-press fetches the page; the token is in the fragment and is never sent, and
    // even a URL carrying it in the query uses nothing.
    for path in ["/account", &format!("/account?login={token}"), "/oauth/consent"] {
        get_page(&app, path).await;
        assert!(s.store.load::<SiteLoginRecord>(&hash).await.unwrap().is_some(), "{path} left the link unused");
    }
    let (st, _) = call(&app, "/api/v1/site/login", "198.51.100.71", json!({"token": token}), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(s.store.load::<SiteLoginRecord>(&hash).await.unwrap().is_none());
}

#[tokio::test]
async fn erasure_removes_a_pending_code() {
    let (s, app, mailer) = world().await;
    let key = onboard(&app, "ada", "ada@example.com").await;
    let text = ask_for_email(&app, &mailer, "198.51.100.80").await;
    let hash = login_link::email_hash(&s, "ada@example.com").unwrap();
    assert!(s.store.load::<LoginCodeRecord>(&hash).await.unwrap().is_some());
    mcp(&app, &key, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await;
    assert!(s.store.load::<LoginCodeRecord>(&hash).await.unwrap().is_none());
    let (st, _) = call(&app, "/api/v1/site/login-code", "198.51.100.81", json!({"email":"ada@example.com","code":email_code(&text)}), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}
