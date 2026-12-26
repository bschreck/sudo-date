// Implements 13:9:1b, 13:9:1c, 13:9:1d, 13:9:2a, 13:9:2b, 13:9:3a, 13:9:3b, 13:9:3c, 13:9:3d, 13:9:3e, 13:9:5a, 13:9:5c,
// 13:9:6a — voice search, choice, premium voices and cloning, against a mocked ElevenLabs.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::Engine;
use dma_server::store::{StoreExt, records::{ConsentRecord, PendingDeletion, PurchaseRecord, VoiceCloneRecord}};
use dma_server::voices::{self, MockVoiceLibrary};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const SECRET: &str = "whsec_test_voices";
mod film_kit;
use film_kit::WORKER;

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
    r["content"][0]["text"].as_str().unwrap().to_string()
}
async fn http(app: &Router, method: &str, path: &str, auth: Option<(&str, &str)>, body: Option<Value>) -> (StatusCode, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some((h, v)) = auth {
        r = r.header(h, v);
    }
    let res = app.clone().oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    assert!(start["next_steps"].as_str().unwrap().contains("ElevenLabs"), "13:9:4a");
    let policy = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":policy,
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
async fn login(app: &Router, key: &str) -> String {
    let link = ok(mcp(app, key, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, s) = http(app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    s["session_token"].as_str().unwrap().to_string()
}

/// A mono 16-bit WAV of `seconds` of a quiet tone, optionally carrying `marker` bytes in an extra chunk.
fn wav(seconds: f64, marker: &[u8]) -> Vec<u8> {
    let sr = 8000u32;
    let n = (seconds * sr as f64) as u32;
    let mut data = Vec::with_capacity(n as usize * 2);
    for i in 0..n {
        let v = ((i as f64 * 0.05).sin() * 3000.0) as i16;
        data.extend(v.to_le_bytes());
    }
    let extra = if marker.is_empty() { vec![] } else {
        let mut c = b"note".to_vec();
        c.extend((marker.len() as u32).to_le_bytes());
        c.extend(marker);
        if marker.len() % 2 == 1 { c.push(0); }
        c
    };
    let mut out = b"RIFF".to_vec();
    out.extend((36 + extra.len() as u32 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(sr.to_le_bytes());
    out.extend((sr * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(extra);
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}
fn sample(seconds: f64) -> Value {
    json!({"audio_base64": base64::engine::general_purpose::STANDARD.encode(wav(seconds, b"")), "filename": "me.wav"})
}
fn clone_args(samples: Vec<Value>) -> Value {
    json!({"samples": samples, "human_attestation": "Yes, that's my own voice, please copy it for my dates", "voice_is_my_humans_own": true})
}

struct World {
    state: AppState,
    app: Router,
    lib: Arc<MockVoiceLibrary>,
    ada: String,
    bram: String,
}
async fn world(configure: impl FnOnce(&mut AppState)) -> World {
    let mut state = dma_server::testkit::fresh_state().await;
    let lib = Arc::new(MockVoiceLibrary::default());
    state.voice_library = Some(lib.clone());
    state.stripe_secret = Some(SECRET.into());
    state.worker_token = Some(WORKER.into());
    configure(&mut state);
    let app = build_router(state.clone());
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    World { state, app, lib, ada, bram }
}
async fn agent(w: &World, user: &str) -> dma_server::store::AgentRecord {
    dma_server::db::agent_by_username(&w.state, user).await.unwrap().unwrap()
}
async fn stripe_paid(app: &Router, purchase: &Value) -> u16 {
    // 13:5:8c: taken from credit with nothing owed: there is no checkout to pay.
    if dma_server::testkit::nothing_to_pay(purchase) {
        return 200;
    }
    use hmac::{Hmac, Mac};
    let session = dma_server::testkit::checkout_of(purchase).as_str().unwrap().rsplit('/').next().unwrap().to_string();
    let paid = dma_server::testkit::paid_by(purchase);
    let event = json!({"id":format!("evt_{session}"),"type":"checkout.session.completed","data":{"object":{"id":session,"mode":"payment",
        "payment_status":"paid","amount_total":paid.0,"currency":"usd","metadata":paid.1}}});
    let body = event.to_string();
    let ts = chrono::Utc::now().timestamp();
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(format!("{ts}.{body}").as_bytes());
    let sig = format!("t={ts},v1={}", hex::encode(mac.finalize().into_bytes()));
    app.clone()
        .oneshot(Request::post("/api/v1/webhooks/stripe").header("stripe-signature", sig).header("content-type", "application/json").body(Body::from(body)).unwrap())
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// 13:9:3e: a copy of one's own voice is always bought first; this buys and pays `n` of them for `key`.
async fn paid_clones(w: &World, key: &str, n: usize) {
    for _ in 0..n {
        let p = ok(mcp(&w.app, key, "buy", json!({"item":"voice_clone"})).await);
        assert_eq!(stripe_paid(&w.app, &p).await, 200);
    }
}

#[tokio::test]
async fn search_lists_starters_then_offered_library_voices_with_samples_and_premium_marked() {
    let w = world(|_| {}).await;
    let r = ok(mcp(&w.app, &w.ada, "search_voices", json!({})).await);
    let voices = r["voices"].as_array().unwrap();
    let starters = voices.iter().filter(|v| v["source"] == "starter").count();
    assert_eq!(starters, dma_server::site::voice_catalog().len(), "a blank first page starts with our starter voices");
    assert!(voices.iter().all(|v| v["preview_url"].as_str().is_some_and(|u| u.starts_with("https://"))), "every voice has a sample");
    let ids: Vec<&str> = voices.iter().map(|v| v["voice_id"].as_str().unwrap()).collect();
    assert!(!ids.contains(&"libFamous05"), "famous voices are never offered");
    assert!(!ids.contains(&"libPricey06"), "voices above MAX_VOICE_RATE are not offered");
    let by = |id: &str| voices.iter().find(|v| v["voice_id"] == id).unwrap().clone();
    assert_eq!(by("libWarmScot01")["premium"], false);
    assert_eq!(by("libDeepBari02")["premium"], false, "a rate of exactly 1 is standard");
    assert_eq!(by("libBrightUk03")["premium"], true, "a 2x credit multiplier is premium");
    assert_eq!(by("libBrightUk03")["rate_multiplier"], 2.0);
    assert_eq!(by("libVelvetFr04")["premium"], true, "an owner's fiat rate is premium");
    assert_eq!(by("libWarmScot01")["public_owner_id"], "owner-libWarmScot01");
    assert_eq!(r["current"]["source"], "starter");
    // 13:9:1b: the provider's default voices follow the starters, without repeating one (Rachel is both).
    let premade: Vec<&str> = voices.iter().filter(|v| v["source"] == "premade").map(|v| v["name"].as_str().unwrap()).collect();
    assert_eq!(premade, ["Bella", "Roger"]);
    assert_eq!(voices.iter().filter(|v| v["voice_id"] == "21m00Tcm4TlvDq8ikWAM").count(), 1);
    assert!(voices.iter().filter(|v| v["source"] == "premade").all(|v| v["premium"] == false && v["public_owner_id"].is_null()));
    let library = voices.iter().filter(|v| v["source"] == "library").count() as u64;
    assert_eq!(r["total"].as_u64(), Some(6 + voices.len() as u64 - library), "the provider counts all six library voices, plus those listed above them");
    // Pages far past the old limit of 50 are asked for, not cut short.
    ok(mcp(&w.app, &w.ada, "search_voices", json!({"page":400,"page_size":20})).await);
    assert_eq!(w.lib.lock().searches.last().unwrap().page, 400);

    let f = ok(mcp(&w.app, &w.ada, "search_voices", json!({"query":"scottish warm","gender":"female","language":"en","page_size":3})).await);
    let all = f["voices"].as_array().unwrap();
    assert!(all.iter().all(|v| v["source"] != "starter"), "a filtered search lists no starter voices");
    // 13:9:1b: the provider's default voices that match come first, by their labels and name or description.
    let premade: Vec<&str> = all.iter().filter(|v| v["source"] == "premade").map(|v| v["name"].as_str().unwrap()).collect();
    assert_eq!(premade, ["Bella"]);
    let fv: Vec<&Value> = all.iter().filter(|v| v["source"] == "library").collect();
    assert_eq!(fv.len(), 1);
    assert_eq!(fv[0]["name"], "Isla");
    assert_eq!(f["total"], 2, "the library's count plus the voices above it");
    let q = w.lib.lock().searches.last().unwrap().clone();
    assert_eq!((q.gender.as_deref(), q.language.as_deref(), q.page_size), (Some("female"), Some("en"), 3));
    let np = ok(mcp(&w.app, &w.ada, "search_voices", json!({"include_premium":false,"language":"en"})).await);
    assert!(np["voices"].as_array().unwrap().iter().all(|v| v["premium"] == false));
    assert!(err(mcp(&w.app, &w.ada, "search_voices", json!({"query":"x".repeat(101)})).await).contains("at most 100"));
}

#[tokio::test]
async fn choose_accepts_starters_own_clone_and_found_library_voices_only() {
    let w = world(|_| {}).await;
    paid_clones(&w, &w.bram, 1).await;
    let v = ok(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"JBFqnCBsd6RMkjVDRZzb"})).await);
    assert_eq!((v["current"]["name"].as_str(), v["current"]["source"].as_str()), (Some("George"), Some("starter")));
    let v = ok(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"libWarmScot01","public_owner_id":"owner-libWarmScot01"})).await);
    assert_eq!(v["current"]["name"], "Isla");
    assert_eq!(agent(&w, "ada").await.voice.voice_id, "libWarmScot01");
    assert!(err(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"libWarmScot01"})).await).contains("public_owner_id"));
    assert!(err(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"libWarmScot01","public_owner_id":"someone-else"})).await).contains("not in the voice library"));
    assert!(err(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"libFamous05","public_owner_id":"owner-libFamous05"})).await).contains("not in the voice library"));
    assert!(err(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"../x"})).await).contains("unknown voice"));
    // Bram's own clone can never become Ada's voice.
    ok(mcp(&w.app, &w.bram, "clone_my_voice", clone_args(vec![sample(35.0)])).await);
    let bram_clone = agent(&w, "bram").await.voice.voice_id;
    assert!(bram_clone.starts_with("clone"));
    // 13:9:1b: the human's own clone tops a blank search, for them only.
    let mine = ok(mcp(&w.app, &w.bram, "search_voices", json!({})).await);
    assert_eq!((mine["voices"][0]["voice_id"].as_str(), mine["voices"][0]["source"].as_str()), (Some(bram_clone.as_str()), Some("clone")));
    let theirs = ok(mcp(&w.app, &w.ada, "search_voices", json!({})).await);
    assert!(theirs["voices"].as_array().unwrap().iter().all(|v| v["source"] != "clone"));
    // A provider default voice may be chosen without an owner.
    let v = ok(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"premadeBella01"})).await);
    assert_eq!((v["current"]["name"].as_str(), v["current"]["source"].as_str()), (Some("Bella"), Some("premade")));
    ok(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"libWarmScot01","public_owner_id":"owner-libWarmScot01"})).await);
    assert!(err(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":bram_clone,"public_owner_id":"owner-libWarmScot01"})).await).contains("not in the voice library"));
    // A premium voice needs a purchase (402).
    let (st, body) = http(&w.app, "POST", "/api/v1/agent/voice", Some(("authorization", &format!("Bearer {}", w.ada))),
        Some(json!({"voice_id":"libBrightUk03","public_owner_id":"owner-libBrightUk03"}))).await;
    assert_eq!(st, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert!(body["error"].as_str().unwrap().contains("premium_voice"));
    let mine = ok(mcp(&w.app, &w.ada, "get_my_voice", json!({})).await);
    assert_eq!(mine["current"]["voice_id"], "libWarmScot01");
    assert_eq!(mine["voice_clone_cents"], 499, "a copy of one's own voice costs 4.99 by default (13:9:3e)");
}

#[tokio::test]
async fn premium_voice_is_bought_once_through_checkout_and_switched_on_when_paid() {
    let w = world(|_| {}).await;
    let args = json!({"item":"premium_voice","voice_id":"libBrightUk03","public_owner_id":"owner-libBrightUk03"});
    let mut state = w.state.clone();
    state.prices.premium_voice_cents = 499;
    let app = build_router(state.clone());
    assert!(err(mcp(&app, &w.ada, "buy", json!({"item":"premium_voice","voice_id":"libWarmScot01","public_owner_id":"owner-libWarmScot01"})).await).contains("not premium"));
    assert!(err(mcp(&app, &w.ada, "buy", json!({"item":"premium_voice"})).await).contains("voice_id"));
    let p = ok(mcp(&app, &w.ada, "buy", args.clone()).await);
    // 13:5:8c: in effect at once, owed until the top-up it hands back is paid.
    assert_eq!((p["item"].as_str(), p["amount_cents"].as_i64(), p["status"].as_str()), (Some("premium_voice"), Some(499), Some("paid")));
    assert_eq!(p["owed_cents"], 499, "{p}");
    assert_eq!(agent(&w, "ada").await.voice.voice_id, "libBrightUk03", "switched on at once");
    let stored: PurchaseRecord = state.store.load(p["purchase_id"].as_str().unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.voice.as_ref().unwrap().name, "Poppy");
    assert_eq!(stripe_paid(&app, &p).await, 200);
    let a = agent(&w, "ada").await;
    assert_eq!(a.voice.voice_id, "libBrightUk03", "paying switches the voice on");
    assert!(a.voice_choice.as_ref().unwrap().premium);
    assert!(err(mcp(&app, &w.ada, "buy", args).await).contains("already yours"));
    ok(mcp(&app, &w.ada, "choose_voice", json!({"voice_id":"JBFqnCBsd6RMkjVDRZzb"})).await);
    let back = ok(mcp(&app, &w.ada, "choose_voice", json!({"voice_id":"libBrightUk03","public_owner_id":"owner-libBrightUk03"})).await);
    assert_eq!(back["current"]["premium"], true, "a bought voice can be chosen again for free");
    let s = ok(mcp(&app, &w.ada, "search_voices", json!({"accent":"british"})).await);
    assert!(s["voices"].as_array().unwrap().iter().any(|v| v["voice_id"] == "libBrightUk03" && v["owned"] == true));
    // Bram has not bought it.
    let (st, _) = http(&app, "POST", "/api/v1/agent/voice", Some(("authorization", &format!("Bearer {}", w.bram))),
        Some(json!({"voice_id":"libBrightUk03","public_owner_id":"owner-libBrightUk03"}))).await;
    assert_eq!(st, StatusCode::PAYMENT_REQUIRED);
}

#[tokio::test]
async fn cloning_checks_recordings_records_consent_and_replaces_the_old_copy() {
    let w = world(|_| {}).await;
    paid_clones(&w, &w.ada, 4).await;
    let mut no_flag = clone_args(vec![sample(35.0)]);
    no_flag["voice_is_my_humans_own"] = json!(false);
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", no_flag).await).contains("own voice"));
    let mut short_quote = clone_args(vec![sample(35.0)]);
    short_quote["human_attestation"] = json!("ok");
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", short_quote).await).contains("human_attestation"));
    let png = json!({"audio_base64": base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nnot audio at all")});
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![png])).await).contains("MP3, WAV"));
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(3.0), sample(40.0)])).await).contains("shorter than 5 seconds"));
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(12.0)])).await).contains("at least 30 seconds"));
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(160.0), sample(160.0)])).await).contains("at most 5 minutes"));
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(6.0); 6])).await).contains("1 to 5"));
    assert!(w.lib.lock().clones.is_empty(), "nothing invalid reaches the provider");

    let v = ok(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(20.0), sample(25.0)])).await);
    assert_eq!(v["current"]["source"], "clone");
    let first = v["clone"]["voice_id"].as_str().unwrap().to_string();
    assert_eq!(v["clone"]["samples"], 2);
    assert_eq!(v["clone"]["total_seconds"], 45.0);
    assert_eq!(v["clone"]["in_use"], true);
    let a = agent(&w, "ada").await;
    assert_eq!(a.voice.voice_id, first);
    let rec: VoiceCloneRecord = w.state.store.load(&a.human.to_string()).await.unwrap().unwrap();
    let consent: ConsentRecord = w.state.store.load(&rec.consent_id.to_string()).await.unwrap().unwrap();
    assert_eq!((consent.kind.as_str(), consent.quoted_text.as_str()), ("voice_clone", "Yes, that's my own voice, please copy it for my dates"));
    assert!(!dma_server::testkit::dump(&w.state).await.contains("RIFF"), "recordings are never stored");
    // Search never lists anyone's clone.
    let s = ok(mcp(&w.app, &w.bram, "search_voices", json!({})).await);
    assert!(s["voices"].as_array().unwrap().iter().all(|x| x["voice_id"] != first.as_str()));

    let v2 = ok(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(40.0)])).await);
    let second = v2["clone"]["voice_id"].as_str().unwrap().to_string();
    assert_ne!(first, second);
    assert_eq!(w.lib.lock().clones, vec![second.clone()], "the old copy is deleted from the provider");
    assert!(w.lib.lock().deleted.contains(&first));
    // A third attempt today is the last; a fourth is refused.
    ok(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(40.0)])).await);
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(40.0)])).await).contains("3 voice copies a day"));
}

#[tokio::test]
async fn someone_elses_voice_is_refused_and_deleted_at_once() {
    let w = world(|_| {}).await;
    paid_clones(&w, &w.ada, 1).await;
    let theirs = json!({"audio_base64": base64::engine::general_purpose::STANDARD.encode(wav(35.0, b"NOT-MY-VOICE")) });
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![theirs])).await).contains("not yours"));
    {
        let lib = w.lib.lock();
        assert!(lib.clones.is_empty() && lib.deleted.len() == 1, "the provider's copy is deleted");
    }
    let a = agent(&w, "ada").await;
    assert!(w.state.store.load::<VoiceCloneRecord>(&a.human.to_string()).await.unwrap().is_none());
    assert_ne!(a.voice_choice.map(|c| c.source), Some(dma_proto::VoiceSource::Clone));
}

#[tokio::test]
async fn full_voice_slots_give_a_clear_error_unless_the_human_replaces_their_own() {
    let w = world(|_| {}).await;
    paid_clones(&w, &w.ada, 2).await;
    paid_clones(&w, &w.bram, 1).await;
    ok(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(35.0)])).await);
    {
        let mut l = w.lib.lock();
        l.slot_limit = 1;
    }
    let e = err(mcp(&w.app, &w.bram, "clone_my_voice", clone_args(vec![sample(35.0)])).await);
    assert!(e.contains("voice_slots_full") && e.contains("pick a voice from the library"), "{e}");
    let old = agent(&w, "ada").await.voice.voice_id;
    let v = ok(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(35.0)])).await);
    assert_ne!(v["clone"]["voice_id"].as_str().unwrap(), old, "a replacement frees its own slot first");
    assert_eq!(w.lib.lock().clones.len(), 1);
}

#[tokio::test]
async fn a_priced_clone_needs_a_paid_unused_purchase() {
    let w = world(|_| {}).await;
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(35.0)])).await).contains("buys item voice_clone first"));
    let p = ok(mcp(&w.app, &w.ada, "buy", json!({"item":"voice_clone"})).await);
    let mut args = clone_args(vec![sample(35.0)]);
    args["purchase_id"] = p["purchase_id"].clone();
    // 13:5:8c: usable at once, owed until the top-up it hands back is paid.
    assert_eq!(stripe_paid(&w.app, &p).await, 200);
    ok(mcp(&w.app, &w.ada, "clone_my_voice", args.clone()).await);
    let stored: PurchaseRecord = w.state.store.load(p["purchase_id"].as_str().unwrap()).await.unwrap().unwrap();
    assert!(stored.redeemed_at.is_some());
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", args).await).contains("not a paid, unused"), "a purchase is used once");
    assert!(err(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(35.0)])).await).contains("buys item voice_clone first"), "a used purchase is not picked");
    // Without a purchase_id, the agent's own paid, unused purchase is used; the account page relies on it.
    let p2 = ok(mcp(&w.app, &w.ada, "buy", json!({"item":"voice_clone"})).await);
    assert_eq!(stripe_paid(&w.app, &p2).await, 200);
    let session = login(&w.app, &w.ada).await;
    let auth = Some(("x-human-session", session.as_str()));
    let (_, a) = http(&w.app, "GET", "/api/v1/site/account", auth, None).await;
    let mine = |a: &Value, id: &Value| a["purchases"].as_array().unwrap().iter().find(|x| x["purchase_id"] == *id).unwrap()["used"].clone();
    assert_eq!((mine(&a, &p["purchase_id"]), mine(&a, &p2["purchase_id"])), (json!(true), json!(false)));
    let (st, a) = http(&w.app, "POST", "/api/v1/site/voice/clone", auth, Some(json!({"samples":[sample(35.0)],"attest_own_voice":true}))).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_eq!(mine(&a, &p2["purchase_id"]), json!(true));
}

#[tokio::test]
async fn removing_the_copy_or_the_account_erases_it_from_the_provider_with_retries() {
    let w = world(|_| {}).await;
    paid_clones(&w, &w.ada, 1).await;
    paid_clones(&w, &w.bram, 1).await;
    ok(mcp(&w.app, &w.ada, "clone_my_voice", clone_args(vec![sample(35.0)])).await);
    let id = agent(&w, "ada").await.voice.voice_id;
    let v = ok(mcp(&w.app, &w.ada, "delete_my_voice_clone", json!({})).await);
    assert!(v["clone"].is_null());
    assert_eq!(v["current"]["voice_id"], dma_proto::VoiceConfig::default().voice_id, "back to the default voice");
    assert!(w.lib.lock().deleted.contains(&id));
    assert!(err(mcp(&w.app, &w.ada, "delete_my_voice_clone", json!({})).await).contains("no voice copy"));

    // Account erasure while the provider is down: queued, then deleted by the sweep.
    ok(mcp(&w.app, &w.bram, "clone_my_voice", clone_args(vec![sample(35.0)])).await);
    let bram = agent(&w, "bram").await;
    let clone = bram.voice.voice_id.clone();
    w.lib.lock().fail_deletes = true;
    ok(mcp(&w.app, &w.bram, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await);
    assert!(w.state.store.load::<VoiceCloneRecord>(&bram.human.to_string()).await.unwrap().is_none());
    let name = format!("{}{clone}", voices::PROVIDER_VOICE_PREFIX);
    let pending: Vec<PendingDeletion> = w.state.store.find(dma_server::store::Query::of::<PendingDeletion>()).await.unwrap();
    assert!(pending.iter().any(|p| p.object == name), "a failed provider deletion waits for the sweep");
    w.lib.lock().fail_deletes = false;
    dma_server::store::erase::sweep(&w.state).await;
    assert!(w.lib.lock().deleted.contains(&clone));
    let pending: Vec<PendingDeletion> = w.state.store.find(dma_server::store::Query::of::<PendingDeletion>()).await.unwrap();
    assert!(pending.is_empty());
}

#[tokio::test]
async fn the_account_page_searches_chooses_uploads_and_removes() {
    let w = world(|_| {}).await;
    paid_clones(&w, &w.ada, 1).await;
    let session = login(&w.app, &w.ada).await;
    let auth = Some(("x-human-session", session.as_str()));
    let (st, a) = http(&w.app, "GET", "/api/v1/site/account", auth, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(a["voice"]["source"], "starter");
    assert!(a["voice_clone"].is_null());
    assert_eq!(a["prices"]["voice_clone_cents"], 499);
    let (st, s) = http(&w.app, "POST", "/api/v1/site/voices/search", auth, Some(json!({"accent":"scottish"}))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    assert_eq!(s["voices"][0]["name"], "Isla");
    let (st, a) = http(&w.app, "PUT", "/api/v1/site/account/voice", auth, Some(json!({"voice_id":"libWarmScot01","public_owner_id":"owner-libWarmScot01"}))).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_eq!(a["voice"]["name"], "Isla");
    // The older preferences path takes starters only (no public_owner_id there).
    let (st, _) = http(&w.app, "PUT", "/api/v1/site/account/preferences", auth, Some(json!({"voice_id":"libWarmScot01"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, a) = http(&w.app, "PUT", "/api/v1/site/account/preferences", auth, Some(json!({"voice_id":"EXAVITQu4vr4xnSDxMaL"}))).await;
    assert_eq!((st, a["voice"]["name"].as_str()), (StatusCode::OK, Some("Sarah")));
    let (st, e) = http(&w.app, "POST", "/api/v1/site/voice/clone", auth, Some(json!({"samples":[sample(35.0)],"attest_own_voice":false}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{e}");
    let (st, a) = http(&w.app, "POST", "/api/v1/site/voice/clone", auth, Some(json!({"samples":[sample(35.0)],"attest_own_voice":true}))).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_eq!((a["voice"]["source"].as_str(), a["voice_clone"]["in_use"].as_bool()), (Some("clone"), Some(true)));
    let h = agent(&w, "ada").await.human;
    let rec: VoiceCloneRecord = w.state.store.load(&h.to_string()).await.unwrap().unwrap();
    let consent: ConsentRecord = w.state.store.load(&rec.consent_id.to_string()).await.unwrap().unwrap();
    assert_eq!(consent.quoted_text, voices::SITE_CLONE_ATTESTATION);
    let (st, a) = http(&w.app, "POST", "/api/v1/site/voice/clone/delete", auth, Some(json!({}))).await;
    assert_eq!(st, StatusCode::OK);
    assert!(a["voice_clone"].is_null());
    let (st, _) = http(&w.app, "POST", "/api/v1/site/voices/search", None, Some(json!({}))).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_render_job_carries_each_sides_chosen_voice() {
    let w = world(|_| {}).await;
    ok(mcp(&w.app, &w.ada, "choose_voice", json!({"voice_id":"libWarmScot01","public_owner_id":"owner-libWarmScot01"})).await);
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(&w.app, &w.ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await);
    let acc = ok(mcp(&w.app, &w.bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let date = acc["date_id"].as_str().unwrap().to_string();
    for (key, end) in [(&w.ada, true), (&w.bram, true)] {
        ok(mcp(&w.app, key, "submit_date_line", json!({"date_id":date,"say":"Lovely to meet you.","tone":"warm","action":"nod","thought":"","wants_to_end":end})).await);
    }
    let (st, job) = film_kit::film_claim(&w.app, &w.state, &[]).await;
    assert_eq!(st, 200, "{job}");
    assert_eq!(job["voices"], json!(["libWarmScot01", null]), "Ada chose a voice; Bram keeps his slot's cast voice");
}

/// The ElevenLabs client against a local stand-in of its API (13:9:1b, 13:9:3a, 13:9:3d).
#[tokio::test]
async fn the_elevenlabs_client_speaks_the_providers_api() {
    use axum::{extract::{Multipart, Path, Query}, http::HeaderMap, routing::{delete, get, post}};
    use std::collections::HashMap;
    let seen: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let s1 = seen.clone();
    let s2 = seen.clone();
    let s3 = seen.clone();
    let s4 = seen.clone();
    let mock = Router::new()
        .route("/v1/shared-voices", get(move |h: HeaderMap, Query(q): Query<HashMap<String, String>>| {
            let seen = s1.clone();
            async move {
                if h.get("xi-api-key").and_then(|v| v.to_str().ok()) == Some("busy-key") {
                    return (StatusCode::TOO_MANY_REQUESTS, axum::Json(json!({"detail":{"code":"rate_limited"}})));
                }
                if h.get("xi-api-key").and_then(|v| v.to_str().ok()) != Some("test-key") {
                    return (StatusCode::UNAUTHORIZED, axum::Json(json!({"detail":{"status":"missing_permissions"}})));
                }
                let mut keys: Vec<_> = q.iter().map(|(k, v)| format!("{k}={v}")).collect();
                keys.sort();
                seen.lock().unwrap().push(keys.join("&"));
                let voices = json!([
                    {"public_owner_id":"own1","voice_id":"aaaaaaaa1111","name":"Wren","accent":"irish","gender":"female","age":"young","descriptive":"warm","use_case":"conversational","category":"professional","language":"en","description":"Soft Irish lilt","preview_url":"https://storage.example/wren.mp3","rate":1.0,"fiat_rate":null,"notice_period":30,"free_users_allowed":true,"live_moderation_enabled":false,"featured":false,"usage_character_count_1y":1,"usage_character_count_7d":1,"play_api_usage_character_count_1y":1,"cloned_by_count":1,"date_unix":1},
                    {"public_owner_id":"own2","voice_id":"bbbbbbbb2222","name":"Rex","accent":"american","gender":"male","age":"old","descriptive":"gravelly","use_case":"narrative_story","category":"famous","language":"en","description":"A star","preview_url":null,"rate":null,"fiat_rate":null},
                    {"public_owner_id":"own3","voice_id":"cccccccc3333","name":"Lux","accent":"british","gender":"female","age":"middle_aged","descriptive":"rich","use_case":"conversational","category":"high_quality","language":"en","description":"Rich","preview_url":"https://storage.example/lux.mp3","rate":1.5,"fiat_rate":null}
                ]);
                (StatusCode::OK, axum::Json(json!({"voices":voices,"has_more":true,"total_count":3})))
            }
        }))
        .route("/v2/voices", get(|Query(q): Query<HashMap<String, String>>| async move {
            assert_eq!(q.get("voice_type").map(String::as_str), Some("default"));
            axum::Json(json!({"voices":[
                {"voice_id":"premadeBella01","name":"Bella - Professional, Bright, Warm","category":"premade","description":"","preview_url":"https://storage.example/bella.mp3",
                 "labels":{"gender":"female","age":"middle_aged","accent":"american","language":"en","use_case":"informative_educational"}}
            ],"has_more":false,"total_count":1}))
        }))
        .route("/v1/user/subscription", get(|| async { axum::Json(json!({"tier":"creator","voice_slots_used":7,"voice_limit":30})) }))
        .route("/v1/voices/add", post(move |mut m: Multipart| {
            let seen = s2.clone();
            async move {
                let mut files = 0;
                while let Some(f) = m.next_field().await.unwrap() {
                    let name = f.name().unwrap_or_default().to_string();
                    let ct = f.content_type().map(str::to_owned);
                    let bytes = f.bytes().await.unwrap();
                    if name == "files" {
                        files += 1;
                        assert_eq!(ct.as_deref(), Some("audio/wav"));
                        assert!(bytes.starts_with(b"RIFF"));
                    } else {
                        seen.lock().unwrap().push(format!("{name}={}", String::from_utf8_lossy(&bytes)));
                    }
                }
                seen.lock().unwrap().push(format!("files={files}"));
                axum::Json(json!({"voice_id":"newClone1234","requires_verification":false}))
            }
        }))
        .route("/v1/voices/{id}", delete(move |Path(id): Path<String>| {
            let seen = s3.clone();
            async move {
                seen.lock().unwrap().push(format!("delete={id}"));
                if id == "goneVoice123" { StatusCode::NOT_FOUND } else { StatusCode::OK }
            }
        }))
        .route("/v1/text-to-speech/{id}", post(move |Path(id): Path<String>, Query(q): Query<HashMap<String, String>>, axum::Json(b): axum::Json<Value>| {
            let seen = s4.clone();
            async move {
                seen.lock().unwrap().push(format!("speak={id}&format={}&model={}&stability={}&text={}", q["output_format"], b["model_id"], b["voice_settings"]["stability"], b["text"]));
                b"ID3-real-ish-mp3".to_vec()
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let base = format!("http://{addr}");
    use dma_server::voices::VoiceLibrary;
    let lib = voices::ElevenLabsVoiceLibrary::with_base("test-key".into(), &base).unwrap();
    let page = lib
        .search(&voices::LibraryQuery { query: Some("warm".into()), gender: Some("female".into()), use_case: Some("conversational".into()), include_premium: false, page: 1, page_size: 8, ..Default::default() })
        .await
        .unwrap();
    assert!(page.has_more);
    assert_eq!(page.voices.len(), 3);
    assert_eq!(page.total, Some(3), "the provider's total_count is passed on (13:9:1b)");
    let premade = lib.premade().await.unwrap();
    assert_eq!((premade[0].voice_id.as_str(), premade[0].gender.as_deref(), premade[0].use_case.as_deref()), ("premadeBella01", Some("female"), Some("informative_educational")));
    assert_eq!(seen.lock().unwrap()[0], "gender=female&include_custom_rates=false&page=1&page_size=8&search=warm&use_cases=conversational");
    let offered: Vec<_> = page.voices.iter().filter(|v| voices::offered(v)).collect();
    assert_eq!(offered.len(), 2, "the famous voice is dropped");
    assert!(!voices::is_premium(offered[0]) && voices::is_premium(offered[1]));
    assert_eq!(offered[0].preview_url.as_deref(), Some("https://storage.example/wren.mp3"));
    let found = lib.find("own3", "cccccccc3333").await.unwrap().unwrap();
    assert_eq!(found.name, "Lux");
    assert!(seen.lock().unwrap().iter().any(|q| q.contains("owner_id=own3")));
    assert!(lib.find("own3", "zzzzzzzz9999").await.unwrap().is_none());
    assert_eq!(lib.slots().await.unwrap(), voices::VoiceSlots { used: 7, limit: 30, characters_used: 0, character_limit: 0 });
    let samples = vec![voices::CloneSample { bytes: wav(6.0, b""), filename: "sample-1.wav".into(), media_type: "audio/wav" }; 2];
    let out = lib.clone_voice("sudo.date clone", "sudo.date agent x", &samples).await.unwrap();
    assert_eq!(out, voices::CloneOutcome { voice_id: "newClone1234".into(), requires_verification: false, library_voice_match: false });
    {
        let seen = seen.lock().unwrap();
        assert!(seen.contains(&"files=2".to_string()));
        assert!(seen.contains(&"name=sudo.date clone".to_string()));
        assert!(seen.contains(&"remove_background_noise=false".to_string()));
    }
    lib.delete_voice("newClone1234").await.unwrap();
    lib.delete_voice("goneVoice123").await.unwrap(); // already gone counts as deleted
    // 13:9:5c: a sample is spoken through the call dates use.
    assert_eq!((voices::TTS_MODEL, voices::TTS_FORMAT, voices::TTS_STABILITY), (dma_film::voice::MODEL, dma_film::voice::OUTPUT_FORMAT, dma_film::voice::STABILITY));
    assert_eq!(lib.speak("newClone1234", voices::CLONE_SAMPLE_LINE).await.unwrap(), b"ID3-real-ish-mp3");
    let spoke = seen.lock().unwrap().iter().find(|x| x.starts_with("speak=")).cloned().unwrap();
    assert!(spoke.starts_with("speak=newClone1234&format=mp3_44100_128&model=\"eleven_v3\"&stability=0.5&text=\"Hi, it's me!"), "{spoke}");
    let bad = voices::ElevenLabsVoiceLibrary::with_base("wrong".into(), &base).unwrap();
    let e = bad.search(&voices::LibraryQuery { page_size: 8, include_premium: true, ..Default::default() }).await.unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (StatusCode::SERVICE_UNAVAILABLE, voices::NO_LIBRARY), "a key without voices_read is reported as unavailable");
    let busy = voices::ElevenLabsVoiceLibrary::with_base("busy-key".into(), &base).unwrap();
    let e = busy.search(&voices::LibraryQuery { page_size: 8, include_premium: true, ..Default::default() }).await.unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (StatusCode::SERVICE_UNAVAILABLE, voices::BUSY), "429 says the library is busy");
}

#[test]
fn audio_is_sniffed_and_measured() {
    assert_eq!(voices::sniff_audio(b"ID3\x04rest"), Some("audio/mpeg"));
    assert_eq!(voices::sniff_audio(&[0xFF, 0xFB, 0x90, 0x00]), Some("audio/mpeg"));
    assert_eq!(voices::sniff_audio(b"fLaC...."), Some("audio/flac"));
    assert_eq!(voices::sniff_audio(b"OggS...."), Some("audio/ogg"));
    assert_eq!(voices::sniff_audio(b"\0\0\0\x20ftypM4A "), Some("audio/mp4"));
    assert_eq!(voices::sniff_audio(b"\x89PNG\r\n\x1a\n"), None);
    let w = wav(7.5, b"");
    assert_eq!(voices::sniff_audio(&w), Some("audio/wav"));
    let secs = voices::audio_seconds(&w, "audio/wav").unwrap();
    assert!((secs - 7.5).abs() < 0.01, "{secs}");
    assert!(voices::audio_seconds(b"RIFF\0\0\0\0WAVEjunk", "audio/wav").is_none());
}

#[test]
fn premium_means_a_custom_rate() {
    let v = |rate: Option<f64>, fiat: Option<f64>, cat: &str| voices::LibraryVoice { rate, fiat_rate: fiat, category: cat.into(), ..Default::default() };
    assert!(!voices::is_premium(&v(None, None, "professional")));
    assert!(!voices::is_premium(&v(Some(1.0), None, "high_quality")));
    assert!(voices::is_premium(&v(Some(1.5), None, "professional")));
    assert!(voices::is_premium(&v(None, Some(0.03), "professional")));
    assert!(voices::offered(&v(Some(3.0), None, "professional")));
    assert!(!voices::offered(&v(Some(3.5), None, "professional")));
    assert!(!voices::offered(&v(None, None, "famous")));
}

#[tokio::test]
async fn voice_prices_come_from_configuration_everywhere_they_are_said() {
    let w = world(|s| {
        s.prices.premium_voice_cents = 499;
        s.prices.voice_clone_cents = 499;
    })
    .await;
    let (_, site) = http(&w.app, "GET", "/api/v1/public/site", None, None).await;
    assert_eq!((site["prices"]["premium_voice_cents"].as_i64(), site["prices"]["voice_clone_cents"].as_i64()), (Some(499), Some(499)));
    let res = w.app.clone().oneshot(Request::get("/skill.md").body(Body::empty()).unwrap()).await.unwrap();
    let skill = String::from_utf8(to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
    assert!(skill.contains("premium voices cost $4.99 each") && skill.contains("own voice for $4.99, one time"), "13:9:4a");
    assert!(!skill.contains('{'), "no placeholder is left");
    let start = ok(mcp(&w.app, "none", "start_onboarding", json!({})).await);
    let steps = start["next_steps"].as_str().unwrap();
    assert!(steps.contains("premium cost $4.99") && steps.contains("costs $4.99, one time: buy voice_clone"), "{steps}");
}

async fn raw(app: &Router, path: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let res = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    let (st, h) = (res.status(), res.headers().clone());
    (st, h, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
}
fn path_of(url: &str) -> String {
    url[url.find("/voice-samples/").unwrap()..].to_string()
}

#[tokio::test]
async fn the_voice_copys_sample_is_made_once_and_heard_only_by_its_owner() {
    let w = world(|_| {}).await;
    paid_clones(&w, &w.ada, 2).await;
    paid_clones(&w, &w.bram, 1).await;
    let ada_s = login(&w.app, &w.ada).await;
    let ada_auth = Some(("x-human-session", ada_s.as_str()));
    let (_, a) = http(&w.app, "GET", "/api/v1/site/account", ada_auth, None).await;
    assert!(a["voice_clone"].is_null(), "no copy, so no sample");

    // Made once, right after the copy is saved.
    let (st, a) = http(&w.app, "POST", "/api/v1/site/voice/clone", ada_auth, Some(json!({"samples":[sample(35.0)],"attest_own_voice":true}))).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    let voice = a["voice_clone"]["voice_id"].as_str().unwrap().to_string();
    assert_eq!(w.lib.lock().spoken, vec![voice.clone()]);
    let url = a["voice_clone"]["sample_url"].as_str().unwrap().to_string();
    assert_eq!(a["voice"]["preview_url"].as_str(), Some(url.as_str()), "the current voice plays it too");

    // Served to the link: private, MP3, and never made again, however many plays at once.
    let p = path_of(&url);
    let plays = futures::future::join_all((0..4).map(|_| raw(&w.app, &p))).await;
    for (st, h, body) in plays {
        assert_eq!(st, StatusCode::OK);
        assert_eq!(h["content-type"], "audio/mpeg");
        assert!(h["cache-control"].to_str().unwrap().starts_with("private"));
        assert_eq!(body, format!("ID3 mock sample in {voice}").into_bytes());
    }
    let (_, a) = http(&w.app, "GET", "/api/v1/site/account", ada_auth, None).await;
    raw(&w.app, &path_of(a["voice_clone"]["sample_url"].as_str().unwrap())).await;
    assert_eq!(w.lib.lock().spoken.len(), 1, "one paid call in all");

    // Stored sealed.
    let ada = agent(&w, "ada").await;
    let rec: VoiceCloneRecord = w.state.store.load(&ada.human.to_string()).await.unwrap().unwrap();
    let object = rec.sample_object.clone().unwrap();
    let sealed = w.state.videos.get(&object).await.unwrap();
    assert!(!sealed.windows(11).any(|x| x == b"mock sample"));

    // Owner only: the agent's view, other humans and altered, borrowed or expired links get nothing.
    assert!(ok(mcp(&w.app, &w.ada, "get_my_voice", json!({})).await)["clone"]["sample_url"].is_null());
    let bram_s = login(&w.app, &w.bram).await;
    let (_, b) = http(&w.app, "GET", "/api/v1/site/account", Some(("x-human-session", bram_s.as_str())), None).await;
    assert!(b["voice_clone"].is_null() && !b.to_string().contains(&voice));
    let bram_h = agent(&w, "bram").await.human;
    let parts: Vec<&str> = p.trim_start_matches("/voice-samples/").splitn(4, '.').collect();
    let borrowed = format!("/voice-samples/{bram_h}.{}.{}.{}", parts[1], parts[2], parts[3]);
    let mut altered = p.clone();
    let last = altered.pop().unwrap();
    altered.push(if last == '0' { '1' } else { '0' });
    let past = chrono::Utc::now().timestamp() - 60;
    let expired = format!("/voice-samples/{}.{voice}.{past}.{}", ada.human, w.state.cipher.sign(&format!("voice-sample:{}:{voice}:{past}", ada.human)));
    for bad in [borrowed, altered, expired, format!("/voice-samples/{}.{voice}", ada.human)] {
        assert_eq!(raw(&w.app, &bad).await.0, StatusCode::FORBIDDEN, "{bad}");
    }

    // A first try that fails is made on the first play instead, once.
    w.lib.lock().fail_speak = true;
    ok(mcp(&w.app, &w.bram, "clone_my_voice", clone_args(vec![sample(35.0)])).await);
    w.lib.lock().fail_speak = false;
    let bram_voice = agent(&w, "bram").await.voice.voice_id;
    let rec: VoiceCloneRecord = w.state.store.load(&bram_h.to_string()).await.unwrap().unwrap();
    assert!(rec.sample_object.is_none());
    let (_, b) = http(&w.app, "GET", "/api/v1/site/account", Some(("x-human-session", bram_s.as_str())), None).await;
    let bp = path_of(b["voice_clone"]["sample_url"].as_str().unwrap());
    assert_eq!(raw(&w.app, &bp).await.0, StatusCode::OK);
    assert_eq!(raw(&w.app, &bp).await.0, StatusCode::OK);
    assert_eq!(w.lib.lock().spoken.iter().filter(|v| **v == bram_voice).count(), 2, "the failed try and one made on play");

    // Replacing the copy deletes the old sample and its links stop working; removing it deletes the new one.
    let (st, a) = http(&w.app, "POST", "/api/v1/site/voice/clone", ada_auth, Some(json!({"samples":[sample(35.0)],"attest_own_voice":true}))).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert!(w.state.videos.get(&object).await.is_err(), "the old sample is deleted");
    assert_eq!(raw(&w.app, &p).await.0, StatusCode::FORBIDDEN);
    let rec: VoiceCloneRecord = w.state.store.load(&ada.human.to_string()).await.unwrap().unwrap();
    let new_object = rec.sample_object.clone().unwrap();
    let (st, _) = http(&w.app, "POST", "/api/v1/site/voice/clone/delete", ada_auth, Some(json!({}))).await;
    assert_eq!(st, StatusCode::OK);
    assert!(w.state.videos.get(&new_object).await.is_err(), "removing the copy deletes its sample");
}
