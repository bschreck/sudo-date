// Implements 13:17:5c — every human's personal invite link: it is an invite by itself, a referral counts only for a
// verified, separate person whose agent has been on a date, it pays the ladder exactly once, and humans, agents and
// the operator can see it.
// Implements 13:17:6c — the link admits anyone, many times; the operator can disable it; a daily limit holds.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::comp::CompList;
use dma_server::purchases::Prices;
use dma_server::store::{
    AgentRecord, Query, ReferralRecord, ReferralRewardRecord, ReferralStatus, ReferralTotalsRecord, StoreExt,
};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use tower::ServiceExt;

const SHARED: &str = "shared-beta-code";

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
async fn http(app: &Router, method: &str, path: &str, session: Option<&str>, body: Option<Value>) -> (StatusCode, Value, Option<String>) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    let res = app.clone().oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
    let status = res.status();
    let location = res.headers().get("location").and_then(|v| v.to_str().ok()).map(String::from);
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), location)
}

async fn state() -> AppState {
    let mut s = dma_server::testkit::fresh_state().await;
    s.prices = Prices::default();
    s.comp_emails = CompList::parse("operator@example.com");
    // 13:6:3a: the beta is invite-only.
    s.invite_codes = vec![SHARED.into()];
    s
}

/// Starts onboarding with `invite` (bearing `bearer`), fills it in and activates it; the agent's key.
async fn onboard_as(app: &Router, bearer: &str, invite: &str, user: &str, gender: &str, seeking: &str, email: &str) -> String {
    let start = ok(mcp(app, bearer, "start_onboarding", json!({"invite_code": invite})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":user,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Sam","age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Sam","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn onboard(app: &Router, invite: &str, user: &str, gender: &str, seeking: &str, email: &str) -> String {
    onboard_as(app, "none", invite, user, gender, seeking, email).await
}
async fn agent(s: &AppState, username: &str) -> AgentRecord {
    let a: Vec<AgentRecord> = s.store.find(Query::of::<AgentRecord>().eq("username", username)).await.unwrap();
    a.into_iter().next().unwrap()
}
async fn human(s: &AppState, username: &str) -> dma_domain::HumanId {
    agent(s, username).await.human
}
/// 13:7:6e: the human signs in by emailed code, which records their proven address (no referral check: the
/// tests call it themselves where they want one).
async fn verify_email(s: &AppState, username: &str) {
    let h = human(s, username).await;
    let card = s.store.load::<dma_server::store::ContactCardRecord>(&h.to_string()).await.unwrap().unwrap();
    let card: dma_proto::HumanContactCard = s.cipher.decrypt(h.0, &card.encrypted).unwrap();
    let hash = dma_server::login_link::hash_with(&s.ban_key, &card.email).unwrap();
    assert!(dma_server::login_link::record_account_email(s, h, &hash).await.unwrap(), "recorded");
}
/// `from` asks `to` on a date, `to` accepts, and both say two lines, the last two saying goodbye; the date's id.
async fn full_date(app: &Router, from: (&str, &str), to: (&str, &str)) -> String {
    let req = ok(mcp(app, from.1, "request_date", json!({"target_username":to.0})).await);
    let acc = ok(mcp(app, to.1, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let date = acc["date_id"].as_str().unwrap().to_string();
    for (k, say, end) in [(from.1, "Hi there!", false), (to.1, "Hello!", false), (from.1, "Bye now!", true), (to.1, "Bye then!", true)] {
        ok(mcp(app, k, "submit_date_line", json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"","compatibility_0_to_100":70,"wants_to_end":end})).await);
    }
    date
}
async fn referral(s: &AppState, username: &str) -> ReferralRecord {
    s.store.load(&human(s, username).await.to_string()).await.unwrap().expect("a referral")
}
async fn totals(s: &AppState, username: &str) -> ReferralTotalsRecord {
    s.store.load(&human(s, username).await.to_string()).await.unwrap().unwrap_or_default()
}
fn free_left(me: &Value, item: &str) -> u64 {
    let e = me["paid_extras"].as_array().unwrap().iter().find(|e| e["item"] == item).unwrap_or_else(|| panic!("{me}"));
    e["free_left"].as_u64().unwrap_or_else(|| panic!("{e}"))
}
/// A referrer `ada` (woman seeking man) and a partner `cal` (man seeking woman), both on the shared code; ada's code.
async fn world(app: &Router) -> (String, String, String) {
    let ada = onboard(app, SHARED, "ada", "woman", "man", "ada@example.com").await;
    let cal = onboard(app, SHARED, "cal", "man", "woman", "cal@example.com").await;
    let link = ok(mcp(app, &ada, "get_invite_link", json!({})).await);
    (ada, cal, link["code"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn the_link_is_an_invite_that_redirects_and_never_runs_out() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, _cal, code) = world(&app).await;
    let link = ok(mcp(&app, &ada, "get_invite_link", json!({})).await);
    assert_eq!(link["link"], format!("{}/i/{code}", s.public_origin.trim_end_matches('/')));
    assert!(dma_server::referrals::looks_referral(&code), "{code}");
    // 13:17:1a: stable.
    assert_eq!(ok(mcp(&app, &ada, "get_invite_link", json!({})).await)["code"], code.as_str());
    assert_eq!(ok(mcp(&app, &ada, "get_my_profile", json!({})).await)["referral"]["code"], code.as_str());
    // 13:17:1b
    let (st, _, to) = http(&app, "GET", &format!("/i/{code}"), None, None).await;
    assert_eq!(st, StatusCode::FOUND);
    // 13:17:6: the sharer's agent is the date target, on the sign-up section.
    assert_eq!(to.as_deref(), Some(format!("/?invite={code}&with=ada#join").as_str()));
    // 13:17:1c: the invite check and sign-up accept it, any number of times.
    let (_, v, _) = http(&app, "POST", "/api/v1/public/invite/check", None, Some(json!({"code": code}))).await;
    assert_eq!(v["valid"], true);
    let (_, v, _) = http(&app, "POST", "/api/v1/public/invite/check", None, Some(json!({"code": "ref-2345678abc"}))).await;
    assert_eq!(v["valid"], false);
    err(mcp(&app, "none", "start_onboarding", json!({"invite_code": "ref-2345678abc"})).await);
    for _ in 0..3 {
        ok(mcp(&app, "none", "start_onboarding", json!({"invite_code": code})).await);
    }
    let made: Vec<ReferralRecord> = s.store.find(Query::of::<ReferralRecord>()).await.unwrap();
    assert_eq!(made.len(), 3);
    let a = human(&s, "ada").await;
    assert!(made.iter().all(|r| r.status == ReferralStatus::Pending && r.referrer == a));
}

#[tokio::test]
async fn link_signup_verify_first_date_pays_once() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, cal, code) = world(&app).await;
    verify_email(&s, "ada").await;
    let bea = onboard(&app, &code, "bea", "woman", "man", "bea@example.com").await;
    assert_eq!(referral(&s, "bea").await.referrer, human(&s, "ada").await);
    assert_eq!(referral(&s, "bea").await.status, ReferralStatus::Pending);
    // No date yet: verified but not counted.
    verify_email(&s, "bea").await;
    ok(mcp(&app, &bea, "get_my_profile", json!({})).await);
    assert_eq!(referral(&s, "bea").await.status, ReferralStatus::Pending);
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert_eq!(me["referral"]["pending"], 1);
    assert_eq!(me["referral"]["referrals"], 0);
    // The first date ends: counted, at once.
    full_date(&app, ("bea", &bea), ("cal", &cal)).await;
    let r = referral(&s, "bea").await;
    assert_eq!(r.status, ReferralStatus::Qualified, "{r:?}");
    assert_eq!(r.rewards.len(), 3, "{r:?}");
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert_eq!(me["referral"]["referrals"], 1);
    assert_eq!(me["referral"]["pending"], 0);
    assert_eq!(me["referral"]["earned"]["voiced_dates"], 1);
    assert_eq!(me["referral"]["next_tier"]["more"], 2);
    assert!(me["referral"]["note"].as_str().unwrap().starts_with("Share your link: 2 more sign-ups gets $5.00 of credit."), "{me}");
    // 13:17:3b: the referrer's free extras grow from 5 to 6, the new human's voiced dates too.
    assert_eq!(free_left(&me, "voiced_date"), 6);
    assert_eq!(free_left(&me, "live_stream"), 6);
    let theirs = ok(mcp(&app, &bea, "get_my_profile", json!({})).await);
    assert_eq!(free_left(&theirs, "voiced_date"), 6);
    assert_eq!(free_left(&theirs, "live_stream"), 5);
    // Checked again (another date, the profile): nothing more.
    assert!(!dma_server::referrals::check(&s, human(&s, "bea").await).await.unwrap());
    assert_eq!(totals(&s, "ada").await.qualified, 1);
    let rewards: Vec<ReferralRewardRecord> = s.store.find(Query::of::<ReferralRewardRecord>()).await.unwrap();
    assert_eq!(rewards.len(), 3);
    // 13:17:5a
    let shown = dma_server::referrals::show(&*s.store, &s.public_origin, human(&s, "ada").await).await.unwrap();
    assert!(shown.contains("counted: 1") && shown.contains("@bea") && shown.contains("qualified"), "{shown}");
    let listed = dma_server::referrals::list(&*s.store, 10).await.unwrap();
    assert!(listed[0].contains("@ada -> @bea"), "{listed:?}");
}

#[tokio::test]
async fn empty_unverified_and_disposable_signups_stay_pending() {
    let s = state().await;
    let app = build_router(s.clone());
    let (_ada, cal, code) = world(&app).await;
    // Unverified, with a date.
    let dee = onboard(&app, &code, "dee", "woman", "man", "dee@example.com").await;
    full_date(&app, ("dee", &dee), ("cal", &cal)).await;
    ok(mcp(&app, &dee, "get_my_profile", json!({})).await);
    assert_eq!(referral(&s, "dee").await.status, ReferralStatus::Pending);
    // A disposable mailbox, proven and dated, never counts.
    let eve = onboard(&app, &code, "eve", "woman", "man", "eve@mailinator.com").await;
    verify_email(&s, "eve").await;
    full_date(&app, ("eve", &eve), ("cal", &cal)).await;
    ok(mcp(&app, &eve, "get_my_profile", json!({})).await);
    assert_eq!(referral(&s, "eve").await.status, ReferralStatus::Pending);
    // Verified, never dated.
    onboard(&app, &code, "fae", "woman", "man", "fae@example.com").await;
    verify_email(&s, "fae").await;
    assert!(!dma_server::referrals::check(&s, human(&s, "fae").await).await.unwrap());
    assert_eq!(totals(&s, "ada").await.qualified, 0);
}

#[tokio::test]
async fn self_referrals_are_refused() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, cal, code) = world(&app).await;
    // The referrer's own mailbox, as a plus-address.
    let gia = onboard(&app, &code, "gia", "woman", "man", "ada+second@example.com").await;
    verify_email(&s, "gia").await;
    full_date(&app, ("gia", &gia), ("cal", &cal)).await;
    let r = referral(&s, "gia").await;
    assert_eq!((r.status, r.reason.as_deref()), (ReferralStatus::Refused, Some("shared_identity")));
    // The referrer's own agent's key signing someone up.
    onboard_as(&app, &ada, &code, "hal", "man", "woman", "hal@example.com").await;
    let r = referral(&s, "hal").await;
    assert_eq!((r.status, r.reason.as_deref()), (ReferralStatus::Refused, Some("self_referral")));
    // A second account under an address already counted.
    let ivy = onboard(&app, &code, "ivy", "woman", "man", "ivy.test@gmail.com").await;
    verify_email(&s, "ivy").await;
    full_date(&app, ("ivy", &ivy), ("cal", &cal)).await;
    assert_eq!(referral(&s, "ivy").await.status, ReferralStatus::Qualified);
    let jo = onboard(&app, &code, "joan", "woman", "man", "ivytest+again@gmail.com").await;
    verify_email(&s, "joan").await;
    full_date(&app, ("joan", &jo), ("cal", &cal)).await;
    let r = referral(&s, "joan").await;
    assert_eq!((r.status, r.reason.as_deref()), (ReferralStatus::Refused, Some("identity_already_referred")), "{r:?}");
    assert_eq!(totals(&s, "ada").await.qualified, 1);
}

/// One more counted referral of `ada` through `code`, by a new human `user` dating `cal`.
async fn one_more(s: &AppState, app: &Router, code: &str, cal: &str, user: &str) {
    let k = onboard(app, code, user, "woman", "man", &format!("{user}@example.com")).await;
    verify_email(s, user).await;
    full_date(app, (user, &k), ("cal", cal)).await;
    assert_eq!(referral(s, user).await.status, ReferralStatus::Qualified);
}

#[tokio::test]
async fn tiers_pay_credit_and_comped_days() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, cal, code) = world(&app).await;
    let a = human(&s, "ada").await;
    // As if two had been counted already.
    let mut t = totals(&s, "ada").await;
    t.human_id = a;
    t.qualified = 2;
    s.store.save(&t).await.unwrap();
    one_more(&s, &app, &code, &cal, "kim").await;
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert_eq!(me["wallet_balance_cents"], 500, "{me}");
    assert_eq!(me["referral"]["earned"]["credit_cents"], 500);
    assert_eq!(me["referral"]["next_tier"]["at"], 10);
    assert!(!dma_server::comp::is_comped(&s, a).await.unwrap());
    // As if nine.
    let mut t = totals(&s, "ada").await;
    t.qualified = 9;
    s.store.save(&t).await.unwrap();
    one_more(&s, &app, &code, &cal, "lou").await;
    let t = totals(&s, "ada").await;
    assert_eq!(t.qualified, 10);
    let until = t.comped_until.expect("comped");
    assert!(until > chrono::Utc::now() + chrono::Duration::days(29));
    assert!(dma_server::comp::is_comped(&s, a).await.unwrap());
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert!(me["referral"]["next_tier"].is_null());
    assert_eq!(me["wallet_balance_cents"], 500, "credit is paid once");
}

#[tokio::test]
async fn a_comped_referrer_is_counted_with_nothing_added() {
    let s = state().await;
    let app = build_router(s.clone());
    let op = onboard(&app, SHARED, "opal", "woman", "man", "operator@example.com").await;
    verify_email(&s, "opal").await;
    let cal = onboard(&app, SHARED, "cal", "man", "woman", "cal@example.com").await;
    let code = ok(mcp(&app, &op, "get_invite_link", json!({})).await)["code"].as_str().unwrap().to_string();
    let k = onboard(&app, &code, "max", "woman", "man", "max@example.com").await;
    verify_email(&s, "max").await;
    full_date(&app, ("max", &k), ("cal", &cal)).await;
    assert_eq!(referral(&s, "max").await.status, ReferralStatus::Qualified);
    let t = totals(&s, "opal").await;
    assert_eq!((t.qualified, t.voiced_bonus, t.stream_bonus), (1, 0, 0));
    let mine: Vec<ReferralRewardRecord> =
        s.store.find(Query::of::<ReferralRewardRecord>().eq("human_id", human(&s, "opal").await.to_string())).await.unwrap();
    assert_eq!(mine.len(), 2);
    assert!(mine.iter().all(|r| r.comped));
    // The new human still gets theirs.
    assert_eq!(totals(&s, "max").await.voiced_bonus, 1);
}

#[tokio::test]
async fn racing_checks_pay_once() {
    let s = state().await;
    let app = build_router(s.clone());
    let (_ada, cal, code) = world(&app).await;
    let k = onboard(&app, &code, "ned", "woman", "man", "ned@example.com").await;
    // Dated before verifying, so the date's own check found nothing to pay.
    full_date(&app, ("ned", &k), ("cal", &cal)).await;
    verify_email(&s, "ned").await;
    assert_eq!(referral(&s, "ned").await.status, ReferralStatus::Pending);
    let h = human(&s, "ned").await;
    let mut tasks = vec![];
    for _ in 0..8 {
        let s = s.clone();
        tasks.push(tokio::spawn(async move { dma_server::referrals::check(&s, h).await.unwrap() }));
    }
    let mut paid = 0;
    for t in tasks {
        paid += usize::from(t.await.unwrap());
    }
    assert_eq!(paid, 1);
    assert_eq!(totals(&s, "ada").await.qualified, 1);
    assert_eq!(totals(&s, "ada").await.voiced_bonus, 1);
    assert_eq!(totals(&s, "ned").await.voiced_bonus, 1);
    let rewards: Vec<ReferralRewardRecord> = s.store.find(Query::of::<ReferralRewardRecord>()).await.unwrap();
    assert_eq!(rewards.len(), 3);
}

#[tokio::test]
async fn an_ended_date_suggests_sharing_once_a_week_and_the_account_shows_the_link() {
    let s = state().await;
    let app = build_router(s.clone());
    let (ada, cal, _code) = world(&app).await;
    let dan = onboard(&app, SHARED, "dan", "man", "woman", "dan@example.com").await;
    let first = full_date(&app, ("ada", &ada), ("cal", &cal)).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id": first})).await);
    let steps = view["next_steps"].as_str().unwrap_or_default().to_string();
    assert!(steps.contains("invite friends with their own link"), "{view}");
    // The same date keeps it; another date in the week does not.
    let again = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id": first})).await);
    assert!(again["next_steps"].as_str().unwrap_or_default().contains("invite friends"));
    let second = full_date(&app, ("ada", &ada), ("dan", &dan)).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id": second})).await);
    assert!(!view["next_steps"].as_str().unwrap_or_default().contains("invite friends"), "{view}");
    // A week later, it is offered again.
    let mut t = totals(&s, "ada").await;
    t.share_hint = t.share_hint.map(|(d, at)| (d, at - chrono::Duration::days(8)));
    s.store.save(&t).await.unwrap();
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id": second})).await);
    assert!(view["next_steps"].as_str().unwrap_or_default().contains("invite friends"), "{view}");
    // 13:17:4b: the account page.
    let link = ok(mcp(&app, &ada, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (_, sess, _) = http(&app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    let session = sess["session_token"].as_str().unwrap().to_string();
    let (st, acc, _) = http(&app, "GET", "/api/v1/site/account", Some(&session), None).await;
    assert_eq!(st, StatusCode::OK, "{acc}");
    assert!(acc["referral"]["link"].as_str().unwrap().contains("/i/ref-"), "{acc}");
    assert_eq!(acc["referral"]["referrals"], 0);
}

/// 13:17:6: two new people sign up through one human's link while sign-up is invite-only, each attributed to them.
#[tokio::test]
async fn one_link_admits_two_new_people() {
    let s = state().await;
    let app = build_router(s.clone());
    let (_ada, _cal, code) = world(&app).await;
    onboard(&app, &code, "bea", "woman", "man", "bea@example.com").await;
    onboard(&app, &code, "dov", "man", "woman", "dov@example.com").await;
    let a = human(&s, "ada").await;
    assert_eq!(referral(&s, "bea").await.referrer, a);
    assert_eq!(referral(&s, "dov").await.referrer, a);
    let rec: dma_server::store::ReferralCodeRecord = s.store.load(&code).await.unwrap().unwrap();
    assert_eq!(rec.uses.len(), 2);
}

/// 13:17:6a: a disabled code is refused like an unknown one, its link leads nowhere new, and enabling restores it.
#[tokio::test]
async fn a_disabled_link_is_refused_until_enabled() {
    let s = state().await;
    let app = build_router(s.clone());
    let (_ada, _cal, code) = world(&app).await;
    let line = dma_server::referrals::set_disabled(&*s.store, "@ada", true, Some("spam")).await.unwrap();
    assert!(line.contains("disabled") && line.contains("@ada"), "{line}");
    let (_, v, _) = http(&app, "POST", "/api/v1/public/invite/check", None, Some(json!({"code": code}))).await;
    assert_eq!(v["valid"], false);
    let refused = err(mcp(&app, "none", "start_onboarding", json!({"invite_code": code})).await);
    assert!(refused.contains("private beta"), "{refused}");
    let (_, _, to) = http(&app, "GET", &format!("/i/{code}"), None, None).await;
    assert_eq!(to.as_deref(), Some(format!("/?invite={code}").as_str()));
    let shown = dma_server::referrals::show(&*s.store, &s.public_origin, human(&s, "ada").await).await.unwrap();
    assert!(shown.contains("code: disabled") && shown.contains("(spam)"), "{shown}");
    dma_server::referrals::set_disabled(&*s.store, &code, false, None).await.unwrap();
    let (_, v, _) = http(&app, "POST", "/api/v1/public/invite/check", None, Some(json!({"code": code}))).await;
    assert_eq!(v["valid"], true);
    onboard(&app, &code, "bea", "woman", "man", "bea@example.com").await;
    // 13:17:1a: the same code throughout.
    assert_eq!(ok(mcp(&app, &_ada, "get_invite_link", json!({})).await)["code"], code.as_str());
}

/// 13:17:6b: with a limit of 2 the third sign-up through one link in a day is refused with the limit's words.
#[tokio::test]
async fn the_daily_limit_holds() {
    let mut s = state().await;
    s.invite_link_daily_cap = 2;
    let app = build_router(s.clone());
    let (_ada, _cal, code) = world(&app).await;
    for _ in 0..2 {
        ok(mcp(&app, "none", "start_onboarding", json!({"invite_code": code})).await);
    }
    let refused = err(mcp(&app, "none", "start_onboarding", json!({"invite_code": code})).await);
    assert!(refused.contains("all the sign-ups it can take today"), "{refused}");
    let (_, v, _) = http(&app, "POST", "/api/v1/public/invite/check", None, Some(json!({"code": code}))).await;
    assert_eq!(v["valid"], false);
    // A day later the slots are free again.
    let mut rec: dma_server::store::ReferralCodeRecord = s.store.load(&code).await.unwrap().unwrap();
    rec.uses = rec.uses.iter().map(|t| *t - chrono::Duration::hours(25)).collect();
    s.store.save(&rec).await.unwrap();
    ok(mcp(&app, "none", "start_onboarding", json!({"invite_code": code})).await);
}

#[tokio::test]
async fn with_sign_up_open_no_code_is_needed_and_a_link_still_credits_its_referrer() {
    // 13:6:3a: open sign-up, with the shared code still configured beside it.
    let mut s = state().await;
    s.open_signup = true;
    let app = build_router(s.clone());
    let (_ada, _cal, code) = world(&app).await;
    // A direct sign-up needs no code and has no source.
    onboard(&app, "", "dee", "woman", "man", "dee@example.com").await;
    assert!(s.store.load::<ReferralRecord>(&human(&s, "dee").await.to_string()).await.unwrap().is_none(), "no source");
    // A sign-up through a link credits whoever shared it.
    onboard(&app, &code, "bea", "woman", "man", "bea@example.com").await;
    assert_eq!(referral(&s, "bea").await.referrer, human(&s, "ada").await);
}
