// Implements 13:5:4, 13:5:4a, 13:5:4b, 13:5:4c, 13:5:4d, 13:5:4e, 13:5:4f, 13:5:4g, 13:5:4h, 13:7:6e — the operator's
// own accounts get every paid extra free, without a card; everyone else still pays through checkout, and no one can
// comp themselves. An agent-onboarded human's proven sign-in address becomes the account email the list is matched
// against; the operator can comp by sign-in email or human id; and comped humans' captioned dates are never capped.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::comp::{self, CompList, Target};
use dma_server::intros::RecordingMailer;
use dma_server::purchases::Prices;
use dma_server::store::{AgentRecord, CharacterJobRecord, DateRecord, HumanRecord, Query, RenderJobRecord, StoreExt};
use dma_server::voices::MockVoiceLibrary;
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const WORKER: &str = "worker-secret-0123456789abcdef0123456789";
const LINE: &str = "I love how the light falls across these old shelves in the evening, and I keep wondering which of these books you would pick up first.";
const LIST: &str = "owner@example.com; owner+*@example.com";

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
async fn http(app: &Router, method: &str, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(t) = token {
        r = r.header("authorization", format!("Bearer {t}"));
    }
    let res = app.clone().oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let st = res.status().as_u16();
    let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}
/// An active agent whose contact card gives `card_email` (which is not the account's email).
async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str, card_email: &str) -> String {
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
        "contact_card":{"full_name":"Test Person","email":card_email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(
        app,
        &key,
        "activate",
        json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true}),
    )
    .await);
    key
}
/// Gives the human behind `username` this account email, as a sign-in would.
async fn set_account_email(s: &AppState, username: &str, email: &str) -> dma_domain::HumanId {
    let a: Vec<AgentRecord> = s.store.find(Query::of::<AgentRecord>().eq("username", username)).await.unwrap();
    let human = a[0].human;
    let mut h: HumanRecord = s.store.load(&human.to_string()).await.unwrap().unwrap();
    h.email = email.into();
    s.store.save(&h).await.unwrap();
    human
}
async fn state() -> AppState {
    let mut s = dma_server::testkit::fresh_state().await;
    s.worker_token = Some(WORKER.into());
    s.prices = Prices::default();
    s.voice_library = Some(Arc::new(MockVoiceLibrary::default()));
    s.comp_emails = CompList::parse(LIST);
    s
}
fn assert_comped(p: &Value, item: &str) {
    assert_eq!(
        (
            p["item"].as_str(),
            p["status"].as_str(),
            p["amount_cents"].as_i64(),
            p["comped"].as_bool(),
            p["checkout_url"].as_str()
        ),
        (Some(item), Some("paid"), Some(0), Some(true), Some("")),
        "{p}"
    );
    assert!(p["note"].as_str().unwrap().starts_with("Comped: nothing was charged. Paid."), "{p}");
}

#[tokio::test]
async fn a_comped_account_gets_every_extra_free_and_each_unlocks() {
    let s = state().await;
    let app = build_router(s.clone());
    // The same store (13:15:5a).
    let film_app = build_router(s.clone());
    let ada = onboard(&app, "ada", "Ada", "woman", "man", "t@example.com").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman", "u@example.com").await;
    set_account_email(&s, "ada", "Owner+twin1@example.com").await;
    set_account_email(&s, "bram", "bram@example.com").await;

    // 13:5:4d: the real prices, marked for Ada only.
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    let extras = me["paid_extras"].as_array().unwrap();
    assert_eq!(extras.len(), 6);
    assert!(extras.iter().all(|e| e["comped"] == true), "{extras:?}");
    assert_eq!(extras[0]["price"], "$2.99");
    let theirs = ok(mcp(&app, &bram, "get_my_profile", json!({})).await);
    assert!(theirs["paid_extras"].as_array().unwrap().iter().all(|e| e.get("comped").is_none()));

    // A 10-minute date: the stream while it is live.
    let req = ok(mcp(&app, &ada, "request_date", json!({"target_username":"bram","minutes":10})).await);
    let acc =
        ok(mcp(&app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let date = acc["date_id"].as_str().unwrap().to_string();
    // Checks still run first: someone else's date, or none, is refused.
    assert!(err(mcp(&film_app, &ada, "buy", json!({"item":"live_stream"})).await).contains("date_id"));
    let p = ok(mcp(&film_app, &ada, "buy", json!({"item":"live_stream","date_id":date})).await);
    assert_comped(&p, "live_stream");
    let t: DateRecord = s.store.load(&date).await.unwrap().unwrap();
    assert!(t.stream.is_some(), "the stream is on for both");
    assert_eq!(
        ok(mcp(&film_app, &bram, "buy", json!({"item":"live_stream","date_id":date})).await)["already_paid"],
        true
    );

    // 42 lines of 10.5 s: a 7:21 video, ended by both saying goodbye.
    for i in 0..42 {
        let end = i >= 40;
        ok(mcp(
            &app,
            [&ada, &bram][i % 2],
            "submit_date_line",
            json!({"date_id":date,"say":LINE,"tone":"warm","wants_to_end":end}),
        )
        .await);
    }
    // The full-length captioned video, then voiced.
    let p = ok(mcp(&app, &ada, "buy", json!({"item":"long_video","date_id":date})).await);
    assert_comped(&p, "long_video");
    let t: DateRecord = s.store.load(&date).await.unwrap().unwrap();
    assert!(t.long_video_paid);
    let p = ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":date})).await);
    assert_comped(&p, "voiced_date");
    let t: DateRecord = s.store.load(&date).await.unwrap().unwrap();
    let job: RenderJobRecord = s.store.load(&date).await.unwrap().unwrap();
    assert!(t.narrated && job.voiced, "the video is made voiced");
    assert_eq!(ok(mcp(&app, &bram, "buy", json!({"item":"voiced_date","date_id":date})).await)["already_paid"], true);

    // A drawn character: the order is queued at once.
    let order =
        ok(mcp(&app, &ada, "order_character_design", json!({"description":"Short silver hair, a yellow raincoat"}))
            .await);
    let jid = order["job_id"].as_str().unwrap();
    let p = ok(mcp(&app, &ada, "buy", json!({"item":"character_design","job_id":jid})).await);
    assert_comped(&p, "character_design");
    let j: CharacterJobRecord = s.store.load(jid).await.unwrap().unwrap();
    assert_eq!(j.status, dma_proto::CharacterJobStatus::Queued);

    // A premium voice: switched on at once.
    let p = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"premium_voice","voice_id":"libBrightUk03","public_owner_id":"owner-libBrightUk03"}),
    )
    .await);
    assert_comped(&p, "premium_voice");
    assert_eq!(ok(mcp(&app, &ada, "get_my_voice", json!({})).await)["current"]["voice_id"], "libBrightUk03");

    // One's own voice: a paid, unused purchase for clone_my_voice.
    let p = ok(mcp(&app, &ada, "buy", json!({"item":"voice_clone"})).await);
    assert_comped(&p, "voice_clone");
    let again = ok(mcp(&app, &ada, "get_purchase", json!({"purchase_id":p["purchase_id"]})).await);
    assert_eq!(
        (again["status"].as_str(), again["used"].as_bool(), again["comped"].as_bool()),
        (Some("paid"), Some(false), Some(true))
    );

    // Every extra was bought, none charged, none left pending.
    let mine: Vec<dma_server::store::PurchaseRecord> =
        s.store.find(Query::of::<dma_server::store::PurchaseRecord>().eq("comped", true)).await.unwrap();
    let mut items: Vec<String> =
        mine.iter().map(|p| serde_json::to_value(p.item).unwrap().as_str().unwrap().to_string()).collect();
    items.sort();
    assert_eq!(items, ["character_design", "live_stream", "long_video", "premium_voice", "voice_clone", "voiced_date"]);
    assert!(mine.iter().all(|p| p.amount_cents == 0 && p.status == dma_proto::PurchaseStatus::Paid));
}

#[tokio::test]
async fn everyone_else_still_pays_through_checkout_and_no_one_can_comp_themselves() {
    let s = state().await;
    let app = build_router(s.clone());
    // Carol's contact card names the listed address, but her account email is her own: not comped.
    let carol = onboard(&app, "carol", "Carol", "woman", "man", "owner@example.com").await;
    let dan = onboard(&app, "dan", "Dan", "man", "woman", "u@example.com").await;
    set_account_email(&s, "dan", "ownerx@example.com").await;
    for key in [&carol, &dan] {
        let p = ok(mcp(&app, key, "buy", json!({"item":"voice_clone"})).await);
        // 13:5:8c: charged to the human's credit, in effect at once, owed until the top-up it hands back is paid.
        assert_eq!((p["status"].as_str(), p["amount_cents"].as_i64(), p["owed_cents"].as_i64()), (Some("paid"), Some(499), Some(499)), "{p}");
        assert!(p["top_up"]["checkout_url"].as_str().unwrap().starts_with("https://checkout.stripe.com/"), "{p}");
        assert!(p.get("comped").is_none());
        let me = ok(mcp(&app, key, "get_my_profile", json!({})).await);
        assert!(me["paid_extras"].as_array().unwrap().iter().all(|e| e.get("comped").is_none()));
    }
    // Asking for it is refused, by MCP and by the API; nothing else names it.
    let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"buy","arguments":{"item":"voice_clone","comped":true}}});
    let (_, r) = http(&app, "POST", "/mcp", Some(&carol), call).await;
    assert!(r["result"]["isError"] != false && r.to_string().contains("comped"), "refused: {r}");
    let (st, _) =
        http(&app, "POST", "/api/v1/agent/purchases", Some(&carol), json!({"item":"voice_clone","comped":true})).await;
    assert!((400..500).contains(&st), "{st}");
    let (_, tools) = http(&app, "POST", "/mcp", None, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
    for t in tools["result"]["tools"].as_array().unwrap() {
        assert!(!t["name"].as_str().unwrap().contains("comp"), "{}", t["name"]);
    }
    let p = ok(mcp(&app, &carol, "buy", json!({"item":"voice_clone"})).await);
    // 13:5:8j: owed for one already, so this one waits for its payment.
    assert!(p["status"] == "pending" && p["top_up"].is_object() && p.get("comped").is_none(), "still not comped, and waiting: {p}");

    // Without checkout configured, only a comped account can buy.
    let mut bare = s.clone();
    bare.checkout = None;
    let bare_app = build_router(bare);
    let eve = onboard(&app, "eve", "Eve", "woman", "man", "eve@example.com").await;
    let r = mcp(&bare_app, &eve, "buy", json!({"item":"voice_clone"})).await;
    assert!(err(r).contains("not available"));
    set_account_email(&s, "dan", "owner@example.com").await;
    assert_comped(&ok(mcp(&bare_app, &dan, "buy", json!({"item":"voice_clone"})).await), "voice_clone");
}

/// Signs in by emailed link (development answers with the token), returning the human id.
async fn login(app: &Router, email: &str) -> String {
    let (st, start) = http(app, "POST", "/api/v1/auth/magic-link", None, json!({"email":email})).await;
    assert_eq!(st, 200, "{start}");
    let token = start["development_magic_token"].as_str().unwrap();
    let (st, v) = http(app, "POST", "/api/v1/auth/verify", None, json!({"token":token})).await;
    assert_eq!(st, 200, "{v}");
    v["human_id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn the_operator_cli_flags_and_unflags_an_account() {
    let mut s = state().await;
    s.comp_emails = CompList::default();
    let app = build_router(s.clone());
    let human: dma_domain::HumanId = login(&app, "operator@example.com").await.parse().unwrap();
    assert!(!comp::is_comped(&s, human).await.unwrap());
    let nobody = Target::Email("nobody@example.com".into());
    assert!(comp::set(&*s.store, Some(&s.ban_key), &nobody, true).await.unwrap().is_empty(), "no such account");
    assert!(comp::describe_set(&nobody, true, &[], true).contains("no account"));
    let cmd = comp::parse(&["add".into(), "Operator@Example.com".into()]).unwrap();
    let comp::Command::Set(email, on) = cmd else { panic!("{cmd:?}") };
    assert_eq!(comp::set(&*s.store, Some(&s.ban_key), &email, on).await.unwrap(), [human]);
    assert!(comp::is_comped(&s, human).await.unwrap());
    // Signing in again keeps the flag.
    assert_eq!(login(&app, "operator@example.com").await, human.to_string());
    assert!(comp::is_comped(&s, human).await.unwrap());
    let listed = comp::list(&*s.store, &CompList::parse(LIST)).await.unwrap();
    assert_eq!(
        listed,
        [
            "flag\toperator@example.com",
            "DMA_COMP_EMAILS\towner@example.com",
            "DMA_COMP_EMAILS\towner+*@example.com"
        ]
    );
    assert_eq!(comp::set(&*s.store, None, &email, false).await.unwrap(), [human]);
    assert!(!comp::is_comped(&s, human).await.unwrap());
    assert!(comp::list(&*s.store, &CompList::default()).await.unwrap().is_empty());
}

// ---------------------------------------------------------------- 13:5:4h: agent-onboarded humans (2026-12-10)

mod film_kit;

/// The agent and human behind `username`.
async fn who(s: &AppState, username: &str) -> (dma_domain::AgentId, dma_domain::HumanId) {
    let a: Vec<AgentRecord> = s.store.find(Query::of::<AgentRecord>().eq("username", username)).await.unwrap();
    (a[0].agent_id(), a[0].human)
}
async fn account_email(s: &AppState, human: dma_domain::HumanId) -> String {
    s.store.load::<HumanRecord>(&human.to_string()).await.unwrap().unwrap().email
}
fn sent(m: &RecordingMailer) -> Vec<(String, String, String, String)> {
    m.0.lock().unwrap().clone()
}
/// Asks the account page for a sign-in email at `typed` and returns its text, once sent (after the answer).
async fn ask_for_email(app: &Router, mail: &RecordingMailer, typed: &str) -> String {
    let before = sent(mail).len();
    let (st, v) = http(app, "POST", "/api/v1/site/login-link", None, json!({"email":typed,"website":""})).await;
    assert_eq!(st, 200, "{v}");
    for _ in 0..300 {
        if sent(mail).len() > before {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    sent(mail).last().expect("an email").2.clone()
}
fn email_code(text: &str) -> String {
    text.split("Your sign-in code is ").nth(1).expect("a code")[..6].to_string()
}
fn link_token(text: &str) -> String {
    text.split("#login=").nth(1).unwrap().split_whitespace().next().unwrap().to_string()
}
async fn sign_in_by_code(app: &Router, mail: &RecordingMailer, typed: &str) {
    let text = ask_for_email(app, mail, typed).await;
    let (st, v) =
        http(app, "POST", "/api/v1/site/login-code", None, json!({"email":typed,"code":email_code(&text)})).await;
    assert_eq!(st, 200, "{v}");
}

#[tokio::test]
async fn an_agent_onboarded_human_who_signs_in_by_code_or_link_gets_the_address_recorded_and_is_comped() {
    let mut s = state().await;
    let mail = Arc::new(RecordingMailer::default());
    s.mailer = Some(mail.clone());
    s.comp_emails = CompList::parse(&format!("{LIST}; op@example.com"));
    let app = build_router(s.clone());
    // A test agent: its card has a listed plus-address, its account email the placeholder.
    let ten = onboard(&app, "ten", "Ten", "woman", "man", "Owner+twin10@example.com").await;
    let (_, human) = who(&s, "ten").await;
    assert_eq!(account_email(&s, human).await, comp::placeholder(human));
    assert!(!comp::is_comped(&s, human).await.unwrap(), "the card alone comps no one");
    assert_eq!(ok(mcp(&app, &ten, "buy", json!({"item":"voice_clone"})).await)["paid_from_wallet"], true, "charged, not comped");

    // 13:7:6e: signing in by emailed code, typed in other letter case, records the card's address (13:7:3n: the same
    // exact address; another spelling of the mailbox would be another account).
    let before = dma_server::free_first::claims(&s, human).await.unwrap();
    sign_in_by_code(&app, &mail, "OWNER+TWIN10@example.com").await;
    assert_eq!(account_email(&s, human).await, "owner+twin10@example.com");
    // 13:5:5a: the recorded address is the card's, so the free-voiced claims stay the same ones, never one more.
    assert_eq!(dma_server::free_first::claims(&s, human).await.unwrap(), before);
    assert!(comp::is_comped(&s, human).await.unwrap());
    assert_comped(&ok(mcp(&app, &ten, "buy", json!({"item":"voice_clone"})).await), "voice_clone");

    // The emailed link records it too.
    onboard(&app, "oper", "Op", "woman", "man", "op@example.com").await;
    let (_, op) = who(&s, "oper").await;
    let text = ask_for_email(&app, &mail, "op@example.com").await;
    let (st, v) = http(&app, "POST", "/api/v1/site/login", None, json!({"token":link_token(&text)})).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(account_email(&s, op).await, "op@example.com");
    assert!(comp::is_comped(&s, op).await.unwrap());

    // An agent's own account link proves no mailbox: nothing is recorded.
    let gal_key = onboard(&app, "gal", "Gal", "woman", "man", "gal@example.com").await;
    let (_, gal) = who(&s, "gal").await;
    let link = ok(mcp(&app, &gal_key, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, _) = http(&app, "POST", "/api/v1/site/login", None, json!({"token":token})).await;
    assert_eq!(st, 200);
    assert_eq!(account_email(&s, gal).await, comp::placeholder(gal));

    // An address another human already has as their account email is not recorded twice.
    set_account_email(&s, "gal", "taken@example.com").await;
    onboard(&app, "dup", "Dup", "woman", "man", "taken@example.com").await;
    let (_, dup) = who(&s, "dup").await;
    sign_in_by_code(&app, &mail, "taken@example.com").await;
    assert_eq!(account_email(&s, dup).await, comp::placeholder(dup), "the sign-in works, the address stays gal's");
}

#[tokio::test]
async fn the_operator_comps_a_human_by_sign_in_email_or_id_and_a_placeholder_is_never_matched() {
    let mut s = state().await;
    let app = build_router(s.clone());
    onboard(&app, "eve", "Eve", "woman", "man", "Eve@Example.com").await;
    let (_, eve) = who(&s, "eve").await;
    let placeholder = comp::placeholder(eve);
    assert_eq!(account_email(&s, eve).await, placeholder);

    // 13:5:4a: no list matches a placeholder, even one naming it or its domain.
    s.comp_emails = CompList::parse(&format!("{placeholder}; agent-only+*@agent-only.invalid; {LIST}"));
    assert!(!comp::is_comped(&s, eve).await.unwrap());
    assert!(comp::parse(&["add".into(), placeholder.clone()]).is_err());
    assert!(comp::set(&*s.store, Some(&s.ban_key), &Target::Email(placeholder), true).await.unwrap().is_empty());

    // 13:5:4b: by the address she signs in with, through the hashed lookup; without the key only account emails.
    let by_email = Target::Email("eve@example.com".into());
    assert!(comp::set(&*s.store, None, &by_email, true).await.unwrap().is_empty());
    assert!(comp::describe_set(&by_email, true, &[], false).contains("DMA_BAN_HASH_KEY_HEX"));
    let found = comp::set(&*s.store, Some(&s.ban_key), &by_email, true).await.unwrap();
    assert_eq!(found, [eve]);
    assert!(comp::describe_set(&by_email, true, &found, true).contains(&eve.to_string()));
    assert!(comp::is_comped(&s, eve).await.unwrap());
    let listed = comp::list(&*s.store, &CompList::default()).await.unwrap();
    assert_eq!(listed, [format!("flag\thuman {eve}")]);

    // By human id.
    let cmd = comp::parse(&["remove".into(), eve.to_string()]).unwrap();
    let comp::Command::Set(target, on) = cmd else { panic!("{cmd:?}") };
    assert_eq!(target, Target::Human(eve));
    assert_eq!(comp::set(&*s.store, None, &target, on).await.unwrap(), [eve]);
    assert!(!comp::is_comped(&s, eve).await.unwrap());
    assert_eq!(comp::set(&*s.store, None, &Target::Human(eve), true).await.unwrap(), [eve]);
    assert!(comp::is_comped(&s, eve).await.unwrap());
    let nobody = Target::Human(dma_domain::HumanId::new());
    assert!(comp::set(&*s.store, None, &nobody, true).await.unwrap().is_empty());
}

/// A finished date requested by `a` of `b_user` (whose key is `b`); returns its id.
async fn finished_date(app: &Router, a: &str, b: &str, b_user: &str) -> String {
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(app, a, "request_date", json!({"target_username":b_user,"proposed_setting_id":setting})).await);
    let acc = ok(mcp(app, b, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let date = acc["date_id"].as_str().unwrap().to_string();
    for (key, end) in [(a, false), (b, true), (a, true)] {
        ok(mcp(app, key, "submit_date_line", json!({"date_id":date,"say":LINE,"tone":"warm","wants_to_end":end})).await);
    }
    date
}
/// Three captioned videos this week for `agent`: the whole free allowance (13:5:1b).
async fn use_up_free_dates(s: &AppState, agent: dma_domain::AgentId, human: dma_domain::HumanId) {
    for _ in 0..3 {
        let job = dma_proto::turn::RenderJob {
            date_id: dma_domain::DateId::new(),
            status: dma_proto::turn::RenderStatus::Done,
            voiced: false,
            agents: [agent, dma_domain::AgentId::new()],
            created_at: chrono::Utc::now() - chrono::Duration::hours(1),
            claimed_at: None,
            finished_at: None,
            attempts: 1,
            error: None,
            video_object: None,
            video_token: None,
            video_expires_at: None,
            failures: 0,
            video_secs: None,
            progress: None,
            renderer: None,
        };
        let r = RenderJobRecord {
            humans: [human, dma_domain::HumanId::new()],
            job,
            featuring: [None, None],
            featured_at: None,
            reel_files: vec![],
        };
        s.store.save(&r).await.unwrap();
    }
}

#[tokio::test]
async fn a_comped_humans_captioned_dates_are_never_over_the_free_limit() {
    let s = state().await;
    let app = build_router(s.clone());
    let ten = onboard(&app, "ten", "Ten", "woman", "man", "t@example.com").await;
    let carol = onboard(&app, "carol", "Carol", "woman", "man", "c@example.com").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman", "b@example.com").await;
    let (ten_agent, ten_human) = who(&s, "ten").await;
    let (carol_agent, carol_human) = who(&s, "carol").await;
    comp::set(&*s.store, None, &Target::Human(ten_human), true).await.unwrap();
    use_up_free_dates(&s, ten_agent, ten_human).await;
    use_up_free_dates(&s, carol_agent, carol_human).await;

    // 13:5:4f: the comped human's fourth captioned date this week is queued...
    let date = finished_date(&app, &ten, &bram, "bram").await;
    let job: RenderJobRecord = s.store.load(&date).await.unwrap().unwrap();
    assert_eq!(job.job.status, dma_proto::turn::RenderStatus::Queued);
    // ...while everyone else's is over the free limit, as before (13:5:1c).
    let date = finished_date(&app, &carol, &bram, "bram").await;
    let job: RenderJobRecord = s.store.load(&date).await.unwrap().unwrap();
    assert_eq!(job.job.status, dma_proto::turn::RenderStatus::OverFreeLimit);
}

