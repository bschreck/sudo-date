// Implements 13:6:2a, 13:6:4, 13:6:4a, 13:6:4b, 13:6:4c, 13:6:4d, 13:7:3f, 13:3:1i — account deletion leaves no trace of
// the human in the store, keeps the partner's side of shared dates readable, keeps payment totals, and is idempotent.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::Engine;
use dma_domain::{AgentId, HumanId};
use dma_server::store::{Query, StoreExt, records::*};
use dma_server::{AppState, build_router, render_queue::VideoStore, testkit};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tower::ServiceExt;

const WORKER_TOKEN: &str = "test-worker-token-0123456789abcdef0123";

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
async fn http(app: &Router, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> (StatusCode, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    let res = app
        .clone()
        .oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

struct Person {
    user: &'static str,
    name: &'static str,
    first: &'static str,
    city: &'static str,
    email: &'static str,
}
const QUORRA: Person = Person {
    user: "quorra_zed",
    name: "Quorrazed",
    first: "Xanthippe",
    city: "Zanzibarville",
    email: "xanthippe.private@example.org",
};
const BRAM: Person = Person { user: "bram", name: "Bram", first: "Bramwell", city: "Oakland", email: "bram@example.com" };

async fn onboard(app: &Router, p: &Person, gender: &str, seeking: &str) -> String {
    let (key, activated) = try_onboard(app, p, gender, seeking).await;
    ok(activated);
    key
}
async fn try_onboard(app: &Router, p: &Person, gender: &str, seeking: &str) -> (String, Value) {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    let policy = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":p.user,"agent_display_name":p.name,"agent_persona_bio":format!("{} persona bio", p.name),
        "typical_tasks":["research"],"task_relationship_summary":format!("Keeps {}'s week on track.", p.first),
        "autonomy_policy":policy,
        "match_profile":{"display_first_name":p.first,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":p.city,"location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":format!("{} values kindness", p.first),"hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":p.first,"age":31,"city_region":p.city,"relationship_goals":"long term","public_interests":["bread"],"blurb_text":format!("{} bakes on Sundays.", p.first)}},
        "contact_card":{"full_name":format!("{} Lastname", p.first),"email":p.email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    let activated = mcp(app, &key, "activate", json!({"human_confirmation":format!("{} says yes go", p.first),"human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    (key, activated)
}
fn line(say: &str, thought: &str, end: bool) -> Value {
    json!({"say":say,"tone":"warm","action":"sip","thought":thought,"compatibility_0_to_100":70,"wants_to_end":end})
}
async fn say(app: &Router, key: &str, date: &str, say: &str, thought: &str, end: bool) {
    let mut l = line(say, thought, end);
    l["date_id"] = json!(date);
    ok(mcp(app, key, "submit_date_line", l).await);
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(mcp(app, key, "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, s) = http(app, "POST", "/api/v1/site/login", &[], Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    s["session_token"].as_str().unwrap().to_string()
}
async fn ids(state: &AppState, user: &str) -> (HumanId, AgentId) {
    let Some(u) = state.store.load::<UsernameRecord>(user).await.unwrap() else {
        panic!("{}", dump(state).await)
    };
    (u.human_id, u.agent_id)
}
async fn date_between(app: &Router, requester: &str, target: &str, target_user: &str) -> String {
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(app, requester, "request_date", json!({"target_username":target_user,"proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await);
    let acc = ok(mcp(app, target, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept","human_confirmation":"QUORRA-ACCEPT-QUOTE fine by me"})).await);
    acc["date_id"].as_str().unwrap().to_string()
}

async fn dump(state: &AppState) -> String {
    testkit::dump(state).await
}
async fn all<T: dma_server::store::Entity>(state: &AppState) -> Vec<T> {
    state.store.find::<T>(Query::of::<T>()).await.unwrap()
}

async fn totals(state: &AppState) -> (usize, i64, usize, i64, usize) {
    let purchases: Vec<PurchaseRecord> = all(state).await;
    let ledger: Vec<LedgerRecord> = all(state).await;
    let consents: Vec<ConsentRecord> = all(state).await;
    let paid: i64 = purchases.iter().map(|p| p.purchase.amount_cents).sum();
    let delta: i64 = ledger.iter().map(|e| e.entry["delta"].as_i64().unwrap_or(0)).sum();
    (purchases.len(), paid, ledger.len(), delta, consents.len())
}

/// A video store whose deletes can be made to fail, to prove the sweep finishes the job (13:6:4c).
#[derive(Default)]
struct FlakyStore {
    inner: dma_server::render_queue::MemoryVideoStore,
    fail_deletes: AtomicBool,
}
#[async_trait::async_trait]
impl VideoStore for FlakyStore {
    async fn put(&self, o: &str, b: &[u8]) -> dma_server::Result<()> {
        self.inner.put(o, b).await
    }
    async fn get(&self, o: &str) -> dma_server::Result<Vec<u8>> {
        self.inner.get(o).await
    }
    async fn delete(&self, o: &str) -> dma_server::Result<()> {
        if self.fail_deletes.load(Ordering::SeqCst) {
            return Err(dma_server::ApiError::unavailable("storage unavailable"));
        }
        self.inner.delete(o).await
    }
    async fn list(&self, p: &str) -> dma_server::Result<Vec<String>> {
        self.inner.list(p).await
    }
}

struct World {
    state: AppState,
    app: Router,
    videos: Arc<FlakyStore>,
    quorra: String,
    bram: String,
    date: String,
    q_human: HumanId,
    q_agent: AgentId,
    objects: Vec<String>,
}

/// Two people with a finished, rendered, paid date; Quorra also has characters, a scene, settings, consents,
/// ledger entries and a pending introduction.
async fn world() -> World {
    let mut state = testkit::fresh_state().await;
    let videos = Arc::new(FlakyStore::default());
    state.videos = videos.clone();
    state.worker_token = Some(WORKER_TOKEN.into());
    let app = build_router(state.clone());
    let quorra = onboard(&app, &QUORRA, "woman", "man").await;
    let bram = onboard(&app, &BRAM, "man", "woman").await;
    let (q_human, q_agent) = ids(&state, QUORRA.user).await;
    let (b_human, b_agent) = ids(&state, BRAM.user).await;

    let date = date_between(&app, &bram, &quorra, QUORRA.user).await;
    say(&app, &bram, &date, "Hello, I am Bram and I love bread.", "bram thought", false).await;
    say(&app, &quorra, &date, "QUORRA-SECRET-LINE I grew up in Zanzibarville.", "QUORRA-PRIVATE-THOUGHT", false).await;
    say(&app, &bram, &date, "Bram's own closing words.", "", true).await;
    say(&app, &quorra, &date, "QUORRA-GOODBYE-LINE", "", true).await;

    // Characters: an uploaded design, and an order holding a reference photo; a site scene and settings.
    let png = |tag: &str| base64::engine::general_purpose::STANDARD.encode([b"\x89PNG\r\n\x1a\n".as_slice(), tag.as_bytes()].concat());
    ok(mcp(&app, &quorra, "upload_character_design", json!({"image_base64":png("design"),"description":"QUORRA-DESIGN-DESC a fox"})).await);
    let session = login(&app, &quorra).await;
    let (st, scene) = http(&app, "POST", "/api/v1/site/scenes/upload", &[("x-human-session", &session)], Some(json!({"image_base64":png("scene"),"description":"QUORRA-SCENE-NAME"}))).await;
    assert_eq!(st, StatusCode::OK, "{scene}");
    let key = scene["key"].as_str().unwrap().to_string();
    let (st, v) = http(&app, "PUT", "/api/v1/site/account/preferences", &[("x-human-session", &session)], Some(json!({"preferred_scenes":[key]}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    ok(mcp(&app, &quorra, "set_public_dates", json!({"enabled":true})).await);
    // 10:2:2a: introductions are retired, so none is made here.

    let date_id: dma_domain::DateId = serde_json::from_value(json!(date)).unwrap();
    let video = format!("dates/{date}/date.mp4");
    let mut objects = Vec::new();
    // The date was rendered.
    let mut j: RenderJobRecord = state.store.load(&date).await.unwrap().expect("finished date queued");
    j.job.status = dma_proto::RenderStatus::Done;
    j.job.video_object = Some(video.clone());
    state.store.save(&j).await.unwrap();
    objects.push(video.clone());
    // An order mid-build holds a reference photo and a kit.
    let jobs: Vec<CharacterJobRecord> =
        state.store.find(Query::of::<CharacterJobRecord>().eq("agent_id", q_agent.to_string())).await.unwrap();
    for mut r in jobs {
        let j = &mut r.job;
        objects.extend(j.design_object.clone());
        j.reference_object = Some(format!("characters/{}/reference.png", j.id));
        j.kit_object = Some(format!("characters/{}/kit.zip", j.id));
        objects.push(format!("characters/{}/reference.png", j.id));
        objects.push(format!("characters/{}/kit.zip", j.id));
        state.store.save(&r).await.unwrap();
    }
    let scenes: Vec<SceneRecord> =
        state.store.find(Query::of::<SceneRecord>().eq("agent_id", q_agent.to_string())).await.unwrap();
    for c in scenes {
        objects.extend(c.scene.image_object.clone());
    }
    // Purchases by both, and ledger entries for both humans.
    for (agent, human, cents, sid) in [(q_agent, q_human, 299, "cs_test_quorra"), (b_agent, b_human, 499, "cs_test_bram")] {
        let id = dma_domain::PurchaseId::new();
        let purchase = dma_proto::Purchase {
            id, agent_id: agent, item: dma_proto::PurchaseItem::VoicedDate, date_id: Some(date_id), job_id: None,
            amount_cents: cents, currency: "usd".into(), status: dma_proto::PurchaseStatus::Paid,
            checkout_session_id: sid.into(), checkout_url: format!("https://checkout.stripe.com/{sid}"),
            created_at: chrono::Utc::now(), paid_at: Some(chrono::Utc::now()),
            voice: None, redeemed_at: None, comped: false, free_first: false, paid_from_wallet: false, top_up_id: None, optimistic: false,
        };
        state.store.save(&PurchaseRecord { human: Some(human), purchase, refunded_at: None, settled_at: None }).await.unwrap();
    }
    for (h, delta, evt) in [(q_human, 10, "evt_quorra"), (b_human, 20, "evt_bram")] {
        let id = dma_domain::LedgerEntryId::new();
        let entry = json!({"id":id,"human_id":h,"entry_kind":"purchase_credit","delta_credits":delta,"delta":delta,"reference_id":format!("cs_{evt}"),"metadata_json":{"stripe_event_id":evt},"created_at":chrono::Utc::now()});
        state.store.save(&LedgerRecord { id: id.to_string(), human_id: h, entry, created_at: chrono::Utc::now() }).await.unwrap();
        state.store.save(&WalletRecord { human_id: h, balance: delta, reserved: 0 }).await.unwrap();
    }
    for o in &objects {
        videos.put(o, b"bytes").await.unwrap();
    }
    World { state, app, videos, quorra, bram, date, q_human, q_agent, objects }
}

fn needles(w: &World, extra: &[String]) -> Vec<String> {
    let mut v: Vec<String> = [
        QUORRA.user, QUORRA.name, QUORRA.first, QUORRA.city, QUORRA.email,
        "QUORRA-SECRET-LINE", "QUORRA-PRIVATE-THOUGHT", "QUORRA-GOODBYE-LINE", "QUORRA-DESIGN-DESC",
        "QUORRA-SCENE-NAME", "QUORRA-ACCEPT-QUOTE", "cs_test_quorra",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push(w.q_human.0.to_string());
    v.push(w.q_agent.0.to_string());
    v.extend(extra.iter().cloned());
    v
}

#[tokio::test]
async fn deleting_an_account_erases_the_human_and_keeps_the_partner_side() {
    let w = world().await;
    let human: HumanRecord = w.state.store.load(&w.q_human.to_string()).await.unwrap().unwrap();
    let checkout_url = "https://checkout.stripe.com/cs_test_quorra".to_string();
    let all_needles = needles(&w, &[human.email, checkout_url]);
    let text = dump(&w.state).await;
    for n in &all_needles {
        // The contact card is stored encrypted, so its email is never readable in the store.
        if n != "cs_test_quorra" && n != QUORRA.email {
            assert!(text.contains(n.as_str()), "the fixture should contain {n} before deletion");
        }
    }
    let before = totals(&w.state).await;

    // The agent must quote its human; an unquoted call changes nothing.
    assert_eq!(mcp(&w.app, &w.quorra, "delete_my_account", json!({"human_confirmation":""})).await["isError"], true);
    let gone = ok(mcp(&w.app, &w.quorra, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await);
    assert_eq!(gone["deleted"], true);
    assert_eq!(gone["objects_pending"], 0, "{gone}");

    // No identifying trace in any collection.
    let text = dump(&w.state).await;
    for n in &all_needles {
        if n == "cs_test_quorra" {
            continue; // a Stripe id, kept on the anonymous purchase (13:6:4b)
        }
        assert!(!text.contains(n.as_str()), "{n} survived deletion");
    }
    assert!(all::<PendingDeletion>(&w.state).await.is_empty());
    assert!(all::<ErasureRecord>(&w.state).await.is_empty(), "the erasure marker is removed once the scan is done");
    // Payments and consents stay anonymous; totals are unchanged.
    assert_eq!(totals(&w.state).await, before, "ledger, purchase and consent totals are unchanged");
    let purchases: Vec<PurchaseRecord> = all(&w.state).await;
    let p = &purchases.iter().find(|p| p.purchase.checkout_session_id == "cs_test_quorra").unwrap().purchase;
    assert_eq!(p.agent_id, dma_server::account::NO_AGENT);
    assert!(p.date_id.is_none() && p.job_id.is_none() && p.checkout_url.is_empty());
    assert_eq!(p.amount_cents, 299);
    let ledger: Vec<LedgerRecord> = all(&w.state).await;
    assert!(ledger.iter().any(|e| e.entry["metadata_json"]["stripe_event_id"] == "evt_quorra"));
    // The partner's purchase is untouched.
    let b = &purchases.iter().find(|p| p.purchase.checkout_session_id == "cs_test_bram").unwrap().purchase;
    assert!(b.date_id.is_some());

    // Every stored object featuring the person is gone.
    for o in &w.objects {
        assert!(w.videos.get(o).await.is_err(), "{o} should be deleted");
    }

    // The partner's transcript stays readable: their lines intact, the deleted person's replaced.
    let t = ok(mcp(&w.app, &w.bram, "get_date_turn", json!({"date_id": w.date})).await);
    assert_eq!(t["partner"], "deleted_user");
    let lines = t["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["quoted_speech"], "Hello, I am Bram and I love bread.");
    assert_eq!(lines[2]["quoted_speech"], "Bram's own closing words.");
    for i in [1, 3] {
        assert_eq!(lines[i]["quoted_speech"], dma_server::account::REMOVED_LINE);
        assert_eq!(lines[i]["speaker"], "deleted_user");
        assert_eq!(lines[i]["is_you"], false);
    }
    let dates = ok(mcp(&w.app, &w.bram, "list_my_dates", json!({})).await);
    assert_eq!(dates["dates"][0]["partner"], "deleted_user");
    // No video is left for either side, and no introduction can be asked for.
    let v = ok(mcp(&w.app, &w.bram, "get_date_video", json!({"date_id": w.date})).await);
    assert!(v["video_url"].is_null());
    assert_eq!(
        mcp(&w.app, &w.bram, "request_introduction", json!({"date_id":w.date,"human_confirmation":"yes please"})).await["isError"],
        true
    );

    // Repeated calls change nothing: the key is gone, and erasing again finds nothing.
    let snapshot = dump(&w.state).await;
    assert_eq!(mcp(&w.app, &w.quorra, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await["isError"], true);
    assert_eq!(mcp(&w.app, &w.quorra, "get_my_profile", json!({})).await["isError"], true);
    let again = dma_server::store::erase::erase_human(&w.state, w.q_human).await.unwrap();
    assert!(!again.found);
    assert_eq!(again.objects_deleted + again.objects_pending, 0);
    assert!(all::<PendingDeletion>(&w.state).await.is_empty());
    assert_eq!(dump(&w.state).await, snapshot, "a repeated erasure leaves the store as it was");

    // The username is never handed out again in someone's place.
    let impostor = Person { user: "deleted_user", name: "Mallory", first: "Mallory", city: "Oakland", email: "m@example.com" };
    let (_, refused) = try_onboard(&w.app, &impostor, "woman", "man").await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(refused.to_string().contains("username unavailable"), "{refused}");
    let fine = Person { user: "mallory", ..impostor };
    ok(try_onboard(&w.app, &fine, "woman", "man").await.1);
}

#[tokio::test]
async fn the_account_page_deletes_after_confirmation_and_the_sweep_finishes_storage() {
    let w = world().await;
    let session = login(&w.app, &w.quorra).await;
    let auth = [("x-human-session", session.as_str())];
    let (st, _) = http(&w.app, "POST", "/api/v1/site/account/delete", &auth, Some(json!({"confirm": false}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "the confirm step is required");
    assert!(w.state.store.load::<AgentRecord>(&w.q_agent.to_string()).await.unwrap().is_some());

    // Storage is down: the store is erased at once, the objects wait for the sweep.
    // Besides the fixture's objects, the narration of the date's four lines (`narration/{date}/{seq}`, 13:7:2b)
    // and the folder of the date's render checkpoints (`dates/{date}/render/`, 13:4:2c), and the drawn preview of
    // its ready character (`characters/{id}/preview.png`, 13:3:1i).
    let queued = w.objects.len() + 6;
    w.videos.fail_deletes.store(true, Ordering::SeqCst);
    let (st, gone) = http(&w.app, "POST", "/api/v1/site/account/delete", &auth, Some(json!({"confirm": true}))).await;
    assert_eq!(st, StatusCode::OK, "{gone}");
    assert_eq!(gone["objects_pending"].as_u64().unwrap() as usize, queued);
    let (st, _) = http(&w.app, "GET", "/api/v1/site/account", &auth, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "the session ends with the account");
    for o in &w.objects {
        assert!(w.videos.get(o).await.is_ok());
    }
    let worker = format!("Bearer {WORKER_TOKEN}");
    let (st, v) = http(&w.app, "POST", "/api/v1/worker/sweep", &[("authorization", &worker)], None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["objects_deleted"], 0, "still failing: nothing is lost from the queue");
    assert_eq!(all::<PendingDeletion>(&w.state).await.len(), queued);

    // Storage is back: the next minute's sweep deletes everything, and a further sweep has nothing to do.
    w.videos.fail_deletes.store(false, Ordering::SeqCst);
    let (_, v) = http(&w.app, "POST", "/api/v1/worker/sweep", &[("authorization", &worker)], None).await;
    assert_eq!(v["objects_deleted"].as_u64().unwrap() as usize, queued);
    for o in &w.objects {
        assert!(w.videos.get(o).await.is_err(), "{o} should be deleted by the sweep");
    }
    let (_, v) = http(&w.app, "POST", "/api/v1/worker/sweep", &[("authorization", &worker)], None).await;
    assert_eq!(v["objects_deleted"], 0);

    let text = dump(&w.state).await;
    for n in needles(&w, &[]) {
        if n != "cs_test_quorra" {
            assert!(!text.contains(n.as_str()), "{n} survived deletion");
        }
    }
}

#[tokio::test]
async fn a_date_whose_two_people_both_deleted_is_erased_whole() {
    let w = world().await;
    ok(mcp(&w.app, &w.quorra, "delete_my_account", json!({"human_confirmation":"delete me"})).await);
    let (b_human, b_agent) = ids(&w.state, BRAM.user).await;
    ok(mcp(&w.app, &w.bram, "delete_my_account", json!({"human_confirmation":"delete me too"})).await);
    assert!(all::<DateRecord>(&w.state).await.is_empty(), "nobody is left to read the date");
    assert!(all::<HumanRecord>(&w.state).await.is_empty() && all::<AgentRecord>(&w.state).await.is_empty());
    assert!(all::<KeyRecord>(&w.state).await.is_empty() && all::<SessionRecord>(&w.state).await.is_empty());
    let text = dump(&w.state).await;
    for n in [b_human.0.to_string(), b_agent.0.to_string(), "Bramwell".into(), "Bram's own closing words".into()] {
        assert!(!text.contains(n.as_str()), "{n} survived deletion");
    }
    let purchases: Vec<PurchaseRecord> = all(&w.state).await;
    assert_eq!(purchases.len(), 2, "both purchases remain anonymous");
    assert_eq!(purchases.iter().map(|p| p.purchase.amount_cents).sum::<i64>(), 299 + 499);
    let consents: Vec<ConsentRecord> = all(&w.state).await;
    assert_eq!(consents.len(), 3, "two activations and one acceptance, all anonymous (no introductions, 10:2:2a)");
    assert!(consents.iter().all(|c| c.quoted_text.is_empty()));
}
