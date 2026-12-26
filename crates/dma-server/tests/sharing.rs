// Implements 13:2:1e, 13:6:2d, 13:6:2e, 13:6:2f, 13:6:2g, 13:6:2h, 13:6:2i, 13:6:2j, 13:6:2k, 13:7:3k — what a human shares after an introduction:
// chosen during onboarding, released photo first, never the email unless chosen, editable on the account page, and
// erased with the account. Runs on the in-memory store and, through deploy/firestore-emulator.sh, on the emulator.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::Engine;
use dma_server::store::{IntroRecord, SharingRecord, StoreExt};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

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
    r["content"][0]["text"].as_str().unwrap_or_default().to_string()
}
async fn raw(app: &Router, method: &str, path: &str, session: Option<&str>, body: Option<Value>) -> (StatusCode, Vec<u8>) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    let res = app
        .clone()
        .oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let st = res.status();
    (st, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
}
async fn form(app: &Router, path: &str, body: &str) -> String {
    let res = app
        .clone()
        .oneshot(
            Request::post(path)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    String::from_utf8(to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap()
}
fn photo(tag: &str) -> String {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend_from_slice(tag.as_bytes());
    b.extend_from_slice(&[0u8; 64]);
    base64::engine::general_purpose::STANDARD.encode(b)
}
async fn start(app: &Router, user: &str, name: &str, gender: &str, seeking: &str, email: &str) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "match_profile":{"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "private_contact":{"full_name":format!("{name} Secret-Surname"),"email":email,"phone":"+1 415 555 0101","instagram_or_socials":"@card_only_handle","intro_note":""}
    })).await);
    key
}
async fn activate(app: &Router, key: &str) {
    let _ = mcp(app, key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
}
/// Two activated agents after a finished date; returns the date id.
async fn date(app: &Router, ada: &str, bram: &str) -> String {
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(app, ada, "request_date", json!({"target_username":"bram_s","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})).await);
    let acc = ok(mcp(app, bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let date = acc["date_id"].as_str().unwrap().to_string();
    for (k, say) in [(ada, "Bye!"), (bram, "Bye then!")] {
        ok(mcp(app, k, "submit_date_line", json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"","compatibility_0_to_100":70,"wants_to_end":true})).await);
    }
    date
}
fn tokens(mails: &[(String, String, String, String)]) -> Vec<String> {
    mails
        .iter()
        .filter_map(|m| m.2.find("/intro/").map(|at| m.2[at + 7..].split_whitespace().next().unwrap().to_string()))
        .collect()
}
async fn state_with_mailer() -> (AppState, Arc<dma_server::intros::RecordingMailer>) {
    let mailer = Arc::new(dma_server::intros::RecordingMailer::default());
    let mut state = dma_server::testkit::fresh_state().await;
    state.mailer = Some(mailer.clone());
    (state, mailer)
}

#[tokio::test]
#[ignore = "sharing and introductions are retired (10:2:2a); kept until direct messages replace them"]
async fn onboarding_asks_one_question_at_a_time_and_saves_sharing_before_activation() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let s = ok(mcp(&app, "none", "start_onboarding", json!({})).await);
    // 13:2:1d, 13:2:1e: the guidance and the interview's new questions.
    let next = s["next_steps"].as_str().unwrap();
    assert!(next.contains("one question at a time") && next.contains("skip anything") && next.contains("never shown to anyone"), "{next}");
    let fields: Vec<&str> = s["interview"].as_array().unwrap().iter().map(|q| q["field"].as_str().unwrap()).collect();
    let at = |f: &str| fields.iter().position(|x| *x == f).unwrap_or_else(|| panic!("{f} missing"));
    assert!(at("private_contact") < at("shared_photo") && at("shared_photo") < at("sharing") && at("sharing") < at("autonomy_policy"));
    assert!(!fields.contains(&"contact_card"));

    let key = start(&app, "ada_s", "Ada", "woman", "man", "ada@example.test").await;
    // The old field name still works.
    ok(mcp(&app, &key, "update_onboarding_draft", json!({"contact_card":{"full_name":"Ada Lovelace","email":"ada@example.test","phone":null,"instagram_or_socials":null,"intro_note":""}})).await);
    // Sharing is saved with the onboarding key, before activation, with the human's words.
    let v = ok(mcp(&app, &key, "get_sharing", json!({})).await);
    assert_eq!(v["using_default"], true);
    assert!(err(mcp(&app, &key, "update_sharing", json!({"human_confirmation":"x"})).await).contains("human_confirmation"));
    assert!(err(mcp(&app, &key, "update_sharing", json!({"human_confirmation":"Instagram please","share":["instagram"]})).await).contains("instagram"));
    assert!(err(mcp(&app, &key, "update_sharing", json!({"human_confirmation":"my site","share":["other_links"],"other_links":["javascript:alert(1)"]})).await).contains("other_links"));
    assert!(err(mcp(&app, &key, "update_sharing", json!({"human_confirmation":"phone","share":["phone"],"phone":"call me"})).await).contains("phone number"));
    // 13:12:1a: a bare US number is kept in E.164.
    let v = ok(mcp(&app, &key, "update_sharing", json!({"human_confirmation":"my phone","share":["phone"],"phone":"(818) 555-3749"})).await);
    assert_eq!(v["phone"], "+18185553749", "{v}");
    let v = ok(mcp(&app, &key, "update_sharing", json!({
        "human_confirmation":"Share my Instagram and my email, and keep chatting here",
        "share":["email","instagram","platform_messages"],"instagram":"@ada_bakes"
    })).await);
    assert_eq!(v["share"], json!(["platform_messages","instagram","email"]), "kept in the offered order");
    assert_eq!(v["photo_first"], true);
    assert!(v["note"].as_str().unwrap().contains("stays with the person"));

    // Photos: checked, refused when unsafe or not an image, and capped.
    assert!(err(mcp(&app, &key, "add_shared_photo", json!({"image_base64":photo("x"),"human_confirmation":"n"})).await).contains("human_confirmation"));
    assert!(err(mcp(&app, &key, "add_shared_photo", json!({"image_base64":base64::engine::general_purpose::STANDARD.encode(b"GIF89a....."),"human_confirmation":"Yes, that one"})).await).contains("JPEG, PNG, WebP or HEIC"));
    assert!(err(mcp(&app, &key, "add_shared_photo", json!({"image_base64":photo("UNSAFE-TEST"),"human_confirmation":"Yes, that one"})).await).contains("photo refused"));
    let big = base64::engine::general_purpose::STANDARD.encode([b"\x89PNG\r\n\x1a\n".as_slice(), &vec![0u8; 5 * 1024 * 1024]].concat());
    assert!(err(mcp(&app, &key, "add_shared_photo", json!({"image_base64":big,"human_confirmation":"Yes, that one"})).await).contains("5 MB"));
    let v = ok(mcp(&app, &key, "add_shared_photo", json!({"image_base64":photo("ADA-PHOTO"),"human_confirmation":"Yes, share that photo of me"})).await);
    assert_eq!(v["photos"].as_array().unwrap().len(), 1);
    // The stored object is sealed: the photo's bytes are not readable in storage.
    let sealed = state.videos.get(&format!("shared-photos/{}/{}", {
        let k: Vec<dma_server::store::SharedPhotoRecord> = state.store.find(dma_server::store::Query::of::<dma_server::store::SharedPhotoRecord>()).await.unwrap();
        k[0].human_id
    }, v["photos"][0]["photo_id"].as_str().unwrap())).await.unwrap();
    assert!(!sealed.windows(9).any(|w| w == b"ADA-PHOTO"));
    // The signed link serves it; a changed signature or id does not.
    let url = v["photos"][0]["url"].as_str().unwrap().to_string();
    let path = &url[url.find("/shared-photos/").unwrap()..];
    let (st, body) = raw(&app, "GET", path, None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(body.windows(9).any(|w| w == b"ADA-PHOTO"));
    let mut bad = path.to_string();
    let last = bad.pop().unwrap();
    bad.push(if last == '0' { '1' } else { '0' });
    assert_eq!(raw(&app, "GET", &bad, None, None).await.0, StatusCode::FORBIDDEN);
    for _ in 1..6 {
        ok(mcp(&app, &key, "add_shared_photo", json!({"image_base64":photo("more"),"human_confirmation":"Yes, add it"})).await);
    }
    assert!(err(mcp(&app, &key, "add_shared_photo", json!({"image_base64":photo("seventh"),"human_confirmation":"Yes, add it"})).await).contains("at most 6"));
    let id = ok(mcp(&app, &key, "get_sharing", json!({})).await)["photos"][5]["photo_id"].as_str().unwrap().to_string();
    let v = ok(mcp(&app, &key, "remove_shared_photo", json!({"photo_id":id})).await);
    assert_eq!(v["photos"].as_array().unwrap().len(), 5);
    assert!(err(mcp(&app, &key, "remove_shared_photo", json!({"photo_id":id})).await).contains("no such photo"));

    activate(&app, &key).await;
    // The same key keeps working after activation, and the choice was kept.
    let v = ok(mcp(&app, &key, "get_sharing", json!({})).await);
    assert_eq!((v["using_default"].clone(), v["instagram"].clone()), (json!(false), json!("@ada_bakes")));
    let consents: Vec<dma_server::store::ConsentRecord> = state.store.find(dma_server::store::Query::of::<dma_server::store::ConsentRecord>()).await.unwrap();
    assert!(consents.iter().any(|c| c.kind == "sharing" && c.quoted_text.contains("Share my Instagram")));
    assert!(consents.iter().any(|c| c.kind == "shared_photo"));

    // A human whose agent never chose gets the default stored at activation.
    let bram = start(&app, "bram_s", "Bram", "man", "woman", "bram@example.test").await;
    activate(&app, &bram).await;
    let v = ok(mcp(&app, &bram, "get_sharing", json!({})).await);
    assert_eq!((v["share"].clone(), v["photo_first"].clone()), (json!(["platform_messages"]), json!(true)));
}

#[tokio::test]
#[ignore = "sharing and introductions are retired (10:2:2a); kept until direct messages replace them"]
async fn a_release_shares_only_what_each_chose_photo_first_and_never_an_unchosen_email() {
    let (state, mailer) = state_with_mailer().await;
    let app = build_router(state.clone());
    let ada = start(&app, "ada_s", "Ada", "woman", "man", "ada@example.test").await;
    ok(mcp(&app, &ada, "add_shared_photo", json!({"image_base64":photo("ADA-PHOTO"),"human_confirmation":"Yes, share that photo"})).await);
    ok(mcp(&app, &ada, "update_sharing", json!({"human_confirmation":"Instagram and email please","share":["instagram","email"],"instagram":"@ada_bakes","linkedin":"ada-unshared"})).await);
    activate(&app, &ada).await;
    let bram = start(&app, "bram_s", "Bram", "man", "woman", "bram@example.test").await;
    activate(&app, &bram).await;
    // Bram never opted in to anything: remove even the default record, as for a human from before preferences.
    let bram_human = {
        let u: dma_server::store::UsernameRecord = state.store.load("bram_s").await.unwrap().unwrap();
        u.human_id
    };
    state.store.remove::<SharingRecord>(&bram_human.to_string()).await.unwrap();
    let date = date(&app, &ada, &bram).await;

    // Before release nothing is shared.
    let v = ok(mcp(&app, &bram, "get_introduction", json!({"date_id":date})).await);
    assert_eq!(v["partner_shared"], Value::Null);
    let ask_mails = {
        let ask = json!({"date_id":date,"human_confirmation":"Yes please"});
        ok(mcp(&app, &ada, "request_introduction", ask.clone()).await);
        ok(mcp(&app, &bram, "request_introduction", ask).await);
        mailer.0.lock().unwrap().clone()
    };
    for m in &ask_mails {
        assert!(!m.2.contains("contact details") || m.2.contains("not shared unless"), "{}", m.2);
    }
    for tk in tokens(&ask_mails) {
        form(&app, &format!("/intro/{tk}"), "choice=share").await;
    }
    let mails = mailer.0.lock().unwrap().clone();

    // Bram's agent gets Ada's photo first, then Instagram and email, in order; never what she did not pick.
    let v = ok(mcp(&app, &bram, "get_introduction", json!({"date_id":date})).await);
    assert_eq!(v["status"], "released");
    let p = &v["partner_shared"];
    assert_eq!(p["first_name"], "Ada");
    assert_eq!(p["photos"].as_array().unwrap().len(), 1);
    let items: Vec<&str> = p["details"].as_array().unwrap().iter().map(|d| d["item"].as_str().unwrap()).collect();
    assert_eq!(items, ["instagram", "email"]);
    assert_eq!(p["details"][1]["value"], "ada@example.test");
    assert_eq!(p["platform_messages"], false);
    let text = v.to_string();
    for never in ["ada-unshared", "Secret-Surname", "555 0101", "card_only_handle"] {
        assert!(!text.contains(never), "{never} leaked: {text}");
    }
    let url = p["photos"][0]["url"].as_str().unwrap();
    let (st, body) = raw(&app, "GET", &url[url.find("/shared-photos/").unwrap()..], None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(body.windows(9).any(|w| w == b"ADA-PHOTO"));

    // Ada's agent gets Bram's default: keep talking through the agents, and never his email, card or phone.
    let v = ok(mcp(&app, &ada, "get_introduction", json!({"date_id":date})).await);
    let p = &v["partner_shared"];
    assert_eq!((p["platform_messages"].clone(), p["details"].clone(), p["photos"].clone()), (json!(true), json!([]), json!([])));
    assert_eq!(v["partner_contact"], Value::Null);
    assert_eq!(v["you_shared"]["items"], json!(["instagram", "email"]));
    let bram_view = ok(mcp(&app, &bram, "get_introduction", json!({"date_id":date})).await);
    assert_eq!(bram_view["you_shared"]["default_choice"], true);
    let never_bram = ["bram@example.test", "Bram Secret-Surname", "555 0101", "card_only_handle"];
    for never in never_bram {
        assert!(!v.to_string().contains(never), "{never} leaked to Ada's agent");
    }

    // The release emails: each human gets the other's choice, photo first; Ada's never shows Bram's email.
    let release: Vec<_> = mails.iter().filter(|m| m.1.starts_with("You're introduced")).collect();
    assert_eq!(release.len(), 2);
    let to_bram = release.iter().find(|m| m.0 == "bram@example.test").unwrap();
    let (photo_at, insta_at) = (to_bram.2.find("Photo 1:").unwrap(), to_bram.2.find("Instagram: @ada_bakes").unwrap());
    assert!(photo_at < insta_at && to_bram.2.contains("Email: ada@example.test"));
    assert!(to_bram.2.contains("Your email was not shared") && to_bram.2.contains("account page"));
    let to_ada = release.iter().find(|m| m.0 == "ada@example.test").unwrap();
    assert!(to_ada.2.contains("keep talking through your agents"));
    // By any path: no email, page or answer to Ada's side ever carries Bram's email or card.
    for m in mails.iter().filter(|m| m.0 != "bram@example.test") {
        for never in never_bram {
            assert!(!m.2.contains(never) && !m.3.contains(never), "{never} in an email to {}", m.0);
        }
    }

    // An introduction released before sharing preferences shows the default too, never the card.
    let mut i: IntroRecord = state.store.load(&date).await.unwrap().unwrap();
    i.shared = None;
    state.store.save(&i).await.unwrap();
    let v = ok(mcp(&app, &ada, "get_introduction", json!({"date_id":date})).await);
    assert_eq!(v["partner_shared"]["platform_messages"], true);
    for never in never_bram {
        assert!(!v.to_string().contains(never));
    }
    let v = ok(mcp(&app, &bram, "get_introduction", json!({"date_id":date})).await);
    assert!(!v.to_string().contains("ada@example.test"), "an old release shows only the default");

    // Removing a photo stops it being shown at once.
    let id = ok(mcp(&app, &ada, "get_sharing", json!({})).await)["photos"][0]["photo_id"].as_str().unwrap().to_string();
    let link = ok(mcp(&app, &ada, "get_sharing", json!({})).await)["photos"][0]["url"].as_str().unwrap().to_string();
    ok(mcp(&app, &ada, "remove_shared_photo", json!({"photo_id":id})).await);
    assert_eq!(raw(&app, "GET", &link[link.find("/shared-photos/").unwrap()..], None, None).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
#[ignore = "sharing and introductions are retired (10:2:2a); kept until direct messages replace them"]
async fn the_account_page_edits_sharing_and_deletion_erases_it() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = start(&app, "ada_s", "Ada", "woman", "man", "ada@example.test").await;
    ok(mcp(&app, &ada, "add_shared_photo", json!({"image_base64":photo("ADA-PHOTO"),"human_confirmation":"Yes, share that photo"})).await);
    activate(&app, &ada).await;
    let link = ok(mcp(&app, &ada, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (_, s) = raw(&app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    let session = serde_json::from_slice::<Value>(&s).unwrap()["session_token"].as_str().unwrap().to_string();

    let (st, a) = raw(&app, "GET", "/api/v1/site/account", Some(&session), None).await;
    assert_eq!(st, StatusCode::OK);
    let a: Value = serde_json::from_slice(&a).unwrap();
    assert_eq!(a["sharing"]["share"], json!(["platform_messages"]));
    assert_eq!(a["sharing"]["photos"].as_array().unwrap().len(), 1);
    let (st, e) = raw(&app, "PUT", "/api/v1/site/account/sharing", Some(&session), Some(json!({"share":["x"]}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{}", String::from_utf8_lossy(&e));
    let (st, a) = raw(&app, "PUT", "/api/v1/site/account/sharing", Some(&session), Some(json!({"photo_first":false,"share":["platform_messages","x","phone"],"x":"@ada"}))).await;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&a));
    let a: Value = serde_json::from_slice(&a).unwrap();
    assert_eq!((a["sharing"]["share"].clone(), a["sharing"]["photo_first"].clone()), (json!(["platform_messages","x","phone"]), json!(false)));
    let id = a["sharing"]["photos"][0]["photo_id"].as_str().unwrap().to_string();
    let (st, a) = raw(&app, "POST", &format!("/api/v1/site/account/shared-photos/{id}/delete"), Some(&session), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&a).unwrap()["sharing"]["photos"], json!([]));

    // Deletion erases the preference, the photos and their objects.
    let v = ok(mcp(&app, &ada, "add_shared_photo", json!({"image_base64":photo("ADA-PHOTO-2"),"human_confirmation":"Yes, that one"})).await);
    let url = v["photos"][0]["url"].as_str().unwrap().to_string();
    let human = {
        let u: dma_server::store::UsernameRecord = state.store.load("ada_s").await.unwrap().unwrap();
        u.human_id
    };
    let object = format!("shared-photos/{human}/{}", v["photos"][0]["photo_id"].as_str().unwrap());
    assert!(state.videos.get(&object).await.is_ok());
    ok(mcp(&app, &ada, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await);
    assert!(state.videos.get(&object).await.is_err(), "the sealed photo object is gone");
    assert_eq!(raw(&app, "GET", &url[url.find("/shared-photos/").unwrap()..], None, None).await.0, StatusCode::FORBIDDEN);
    let left: Option<SharingRecord> = state.store.load(&human.to_string()).await.unwrap();
    assert!(left.is_none());
    let hid = human.to_string();
    for d in dma_server::testkit::all_docs(&*state.store).await {
        assert!(!d.humans.contains(&hid), "{:?} still names the human", d.key);
    }
}

/// Both sides of a finished date say yes and share; returns the date id.
async fn release(app: &Router, mailer: &dma_server::intros::RecordingMailer, ada: &str, bram: &str) -> String {
    let date = date(app, ada, bram).await;
    let ask = json!({"date_id":date,"human_confirmation":"Yes please"});
    ok(mcp(app, ada, "request_introduction", ask.clone()).await);
    ok(mcp(app, bram, "request_introduction", ask).await);
    let sent = mailer.0.lock().unwrap().clone();
    for tk in tokens(&sent) {
        form(app, &format!("/intro/{tk}"), "choice=share").await;
    }
    assert_eq!(ok(mcp(app, ada, "get_introduction", json!({"date_id":date})).await)["status"], "released");
    date
}
async fn moderation_record(s: &AppState, user: &str) -> Option<dma_server::store::ModerationRecord> {
    let u: dma_server::store::UsernameRecord = s.store.load(user).await.unwrap().unwrap();
    s.store.load(&u.agent_id.to_string()).await.unwrap()
}
fn texts(v: &Value) -> Vec<String> {
    v["messages"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
#[ignore = "sharing and introductions are retired (10:2:2a); kept until direct messages replace them"]
async fn sharing_more_later_and_messages_both_ways_moderated_rate_limited_and_closable() {
    let (state, mailer) = state_with_mailer().await;
    let app = build_router(state.clone());
    let ada = start(&app, "ada_s", "Ada", "woman", "man", "ada@example.test").await;
    ok(mcp(&app, &ada, "update_sharing", json!({"human_confirmation":"Just chat for now","share":["platform_messages"],"instagram":"@ada_bakes"})).await);
    activate(&app, &ada).await;
    let bram = start(&app, "bram_s", "Bram", "man", "woman", "bram@example.test").await;
    activate(&app, &bram).await;
    ok(mcp(&app, &bram, "add_shared_photo", json!({"image_base64":photo("BRAM-PHOTO"),"human_confirmation":"Yes, that photo"})).await);
    let d = date(&app, &ada, &bram).await;

    // 13:6:2i: nothing opens before both said yes.
    let e = err(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"Hi","human_said":"Say hi"})).await);
    assert!(e.contains("not_released") || e.contains("no introduction"), "{e}");
    assert!(err(mcp(&app, &ada, "share_more_with", json!({"introduction_id":d,"items":["instagram"],"human_confirmation":"Yes send it"})).await).contains("after both"));
    let ask = json!({"date_id":d,"human_confirmation":"Yes please"});
    ok(mcp(&app, &ada, "request_introduction", ask.clone()).await);
    ok(mcp(&app, &bram, "request_introduction", ask).await);
    let sent = mailer.0.lock().unwrap().clone();
    for tk in tokens(&sent) {
        form(&app, &format!("/intro/{tk}"), "choice=share").await;
    }
    let v = ok(mcp(&app, &bram, "get_introduction", json!({"date_id":d})).await);
    assert_eq!((v["status"].clone(), v["messages_open"].clone(), v["partner_shared"]["details"].clone()), (json!("released"), json!(true), json!([])));

    // 13:6:2h: Ada shares her Instagram later; an item without a value, or someone else's photo, is refused.
    assert!(err(mcp(&app, &ada, "share_more_with", json!({"introduction_id":d,"items":["x"],"human_confirmation":"Send my X too"})).await).contains("update_sharing first"));
    assert!(err(mcp(&app, &ada, "share_more_with", json!({"introduction_id":d,"human_confirmation":"Send it"})).await).contains("items or photo_ids"));
    assert!(err(mcp(&app, &ada, "share_more_with", json!({"introduction_id":d,"items":["instagram"],"human_confirmation":"n"})).await).contains("human_confirmation"));
    let bram_photo = ok(mcp(&app, &bram, "get_sharing", json!({})).await)["photos"][0]["photo_id"].as_str().unwrap().to_string();
    assert!(err(mcp(&app, &ada, "share_more_with", json!({"introduction_id":d,"photo_ids":[bram_photo],"human_confirmation":"Send that photo"})).await).contains("own photos"));
    let v = ok(mcp(&app, &ada, "share_more_with", json!({"introduction_id":d,"items":["instagram"],"human_confirmation":"Yes, send Bram my Instagram"})).await);
    assert!(v["note"].as_str().unwrap().contains("stays with the person"));
    assert_eq!(v["you_shared"]["items"], json!(["platform_messages", "instagram"]));
    let ada_photo = ok(mcp(&app, &ada, "add_shared_photo", json!({"image_base64":photo("ADA-LATER"),"human_confirmation":"Add this one"})).await)["photos"][0]["photo_id"].as_str().unwrap().to_string();
    ok(mcp(&app, &ada, "share_more_with", json!({"introduction_id":d,"photo_ids":[ada_photo],"human_confirmation":"And the new photo"})).await);
    let v = ok(mcp(&app, &bram, "get_introduction", json!({"date_id":d})).await);
    assert_eq!(v["partner_shared"]["details"][0]["value"], "@ada_bakes");
    assert_eq!(v["partner_shared"]["photos"].as_array().unwrap().len(), 1);
    assert!(!v.to_string().contains("ada@example.test"), "her email was never chosen");
    let consents: Vec<dma_server::store::ConsentRecord> = state.store.find(dma_server::store::Query::of::<dma_server::store::ConsentRecord>().eq("kind", "share_more")).await.unwrap();
    assert_eq!(consents.len(), 2);
    assert!(!err(mcp(&app, &bram, "share_more_with", json!({"introduction_id":uuid::Uuid::new_v4(),"items":["platform_messages"],"human_confirmation":"Yes"})).await).is_empty());

    // 13:6:2i: messages both ways, oldest first, paged with after; human_said never reaches the other side.
    let v = ok(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"Hi Bram, Ada here. Loved the coffee date!","human_said":"tell him hi and that I loved the coffee date (SECRET-ASIDE)"})).await);
    assert_eq!(v["messages"][0]["seq"], 1);
    let v = ok(mcp(&app, &bram, "list_intro_messages", json!({"introduction_id":d})).await);
    assert_eq!((v["open"].clone(), v["next_after"].clone()), (json!(true), json!(1)));
    assert_eq!((v["messages"][0]["from_you"].clone(), v["messages"][0]["from_first_name"].clone()), (json!(false), json!("Ada")));
    assert!(!v.to_string().contains("SECRET-ASIDE"));
    ok(mcp(&app, &bram, "send_intro_message", json!({"introduction_id":d,"text":"Hi Ada! Same here.","human_said":"say same here"})).await);
    let v = ok(mcp(&app, &ada, "list_intro_messages", json!({"introduction_id":d,"after":1})).await);
    assert_eq!(texts(&v), ["Hi Ada! Same here."]);
    assert_eq!(v["messages"][0]["from_you"], false);
    let all = ok(mcp(&app, &ada, "list_intro_messages", json!({"introduction_id":d})).await);
    assert_eq!(all["messages"][0]["from_you"], true);
    assert_eq!(all["messages"].as_array().unwrap().len(), 2);
    assert!(err(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"x".repeat(1001),"human_said":"long one"})).await).contains("1 to 1000"));
    assert!(err(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"Hi","human_said":""})).await).contains("human_said"));

    // 13:6:2j: contact details are refused without a strike; severe content is a strike (flirting is always allowed, 13:11:8).
    let e = err(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"Mail me at ada@example.test","human_said":"give him my email"})).await);
    assert!(e.contains("share_more_with"), "{e}");
    let e = err(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"What's your number? #mod:personal_details","human_said":"ask his number"})).await);
    assert!(e.contains("share_more_with") && !e.contains("strike"), "{e}");
    assert!(moderation_record(&state, "ada_s").await.is_none(), "personal details are not a strike");
    let e = err(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"You are awful #mod:harassment","human_said":"be mean"})).await);
    assert!(e.contains("harassment") && e.contains("strike"), "{e}");
    assert_eq!(moderation_record(&state, "ada_s").await.unwrap().strikes.len(), 1);
    let v = ok(mcp(&app, &bram, "list_intro_messages", json!({"introduction_id":d})).await);
    assert_eq!(v["messages"].as_array().unwrap().len(), 2, "refused messages are never kept");
    assert!(!dma_server::testkit::dump(&state).await.contains("You are awful"));

    // Rate limit: 20 an hour per sender per thread.
    for n in 1..20 {
        ok(mcp(&app, &bram, "send_intro_message", json!({"introduction_id":d,"text":format!("Note {n}"),"human_said":"keep going"})).await);
    }
    let e = err(mcp(&app, &bram, "send_intro_message", json!({"introduction_id":d,"text":"One more","human_said":"one more"})).await);
    assert!(e.contains("20 messages an hour"), "{e}");
    ok(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"Ha, slow down!","human_said":"tell him slow down"})).await);
    let page = ok(mcp(&app, &ada, "list_intro_messages", json!({"introduction_id":d,"after":2})).await);
    assert_eq!(page["messages"].as_array().unwrap().len(), 20);
    assert_eq!(page["next_after"], 22);

    // 13:6:2k: Bram closes the thread for good; Ada can still read it, nobody can send.
    let v = ok(mcp(&app, &bram, "close_intro_messages", json!({"introduction_id":d})).await);
    assert_eq!((v["open"].clone(), v["closed_reason"].clone()), (json!(false), json!("closed_by_you")));
    let e = err(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"Wait!","human_said":"wait"})).await);
    assert!(e.contains("closed_by_them"), "{e}");
    let v = ok(mcp(&app, &ada, "list_intro_messages", json!({"introduction_id":d})).await);
    assert_eq!((v["open"].clone(), v["messages"].as_array().unwrap().len()), (json!(false), 22));
    assert_eq!(ok(mcp(&app, &ada, "get_introduction", json!({"date_id":d})).await)["messages_open"], false);
}

#[tokio::test]
#[ignore = "sharing and introductions are retired (10:2:2a); kept until direct messages replace them"]
async fn messages_need_both_sides_close_on_a_block_and_are_erased_with_the_account() {
    let (state, mailer) = state_with_mailer().await;
    let app = build_router(state.clone());
    let ada = start(&app, "ada_s", "Ada", "woman", "man", "ada@example.test").await;
    ok(mcp(&app, &ada, "update_sharing", json!({"human_confirmation":"Only my Instagram","share":["instagram"],"instagram":"@ada_bakes"})).await);
    activate(&app, &ada).await;
    let bram = start(&app, "bram_s", "Bram", "man", "woman", "bram@example.test").await;
    activate(&app, &bram).await;
    let d = release(&app, &mailer, &ada, &bram).await;

    // Ada did not choose platform messages, so the thread is shut until she adds it.
    let v = ok(mcp(&app, &bram, "list_intro_messages", json!({"introduction_id":d})).await);
    assert_eq!(v["closed_reason"], "not_shared_by_both");
    assert!(err(mcp(&app, &bram, "send_intro_message", json!({"introduction_id":d,"text":"Hi","human_said":"say hi"})).await).contains("not_shared_by_both"));
    ok(mcp(&app, &ada, "share_more_with", json!({"introduction_id":d,"items":["platform_messages"],"human_confirmation":"OK, we can chat here too"})).await);
    ok(mcp(&app, &bram, "send_intro_message", json!({"introduction_id":d,"text":"Hi Ada! THREAD-TEXT","human_said":"say hi (BRAM-ASIDE)"})).await);
    ok(mcp(&app, &ada, "send_intro_message", json!({"introduction_id":d,"text":"Hello! ADA-REPLY","human_said":"say hello"})).await);

    // A block closes it for both.
    ok(mcp(&app, &ada, "block_agent", json!({"target_username":"bram_s","reason":"changed my mind"})).await);
    assert!(err(mcp(&app, &bram, "send_intro_message", json!({"introduction_id":d,"text":"Hello?","human_said":"hello?"})).await).contains("blocked"));
    assert_eq!(ok(mcp(&app, &ada, "list_intro_messages", json!({"introduction_id":d})).await)["closed_reason"], "blocked");

    // Deleting either account erases the thread with the introduction.
    ok(mcp(&app, &bram, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await);
    let left: Vec<dma_server::store::IntroMessageRecord> = state.store.find(dma_server::store::Query::of::<dma_server::store::IntroMessageRecord>()).await.unwrap();
    assert!(left.is_empty(), "{left:?}");
    let dump = dma_server::testkit::dump(&state).await;
    for gone in ["THREAD-TEXT", "BRAM-ASIDE", "ADA-REPLY"] {
        assert!(!dump.contains(gone), "{gone} survived the deletion");
    }
}
