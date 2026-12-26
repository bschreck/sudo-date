// Implements 12:1:1c, 12:1:2b, 12:1:2c, 12:1:2e, 12:1:3a, 12:1:3c, 12:3:1c — the store contract, written once
// against `dyn Store`: `cargo test` runs it on `InMemoryStore`, `deploy/firestore-emulator.sh` on `FirestoreStore`
// (`DMA_TEST_STORE=firestore`).
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{Duration, Utc};
use dma_domain::{AgentId, HumanId};
use dma_server::store::{
    self, Doc, Entity, Field, Key, Query, Store, StoreExt, TxExt, Write, records::*, schema,
};
use dma_server::{build_router, testkit, txn};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

fn doc(collection: &'static str, id: &str, fields: &[(&str, Field)], humans: &[&str]) -> Doc {
    Doc {
        key: Key::new(collection, id),
        fields: fields.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        humans: humans.iter().map(|h| h.to_string()).collect(),
        body: format!("{{\"id\":\"{id}\"}}"),
        updated_at: Utc::now(),
        expires_at: None,
    }
}
fn ids(docs: &[Doc]) -> Vec<String> {
    docs.iter().map(|d| d.key.id.clone()).collect()
}

#[tokio::test]
async fn documents_round_trip_with_every_field_kind() {
    let s = testkit::fresh_store().await;
    let t = Utc::now() + Duration::hours(1);
    let mut d = doc(
        "turn_dates",
        "d1",
        &[
            ("agents", Field::Strs(vec!["a".into(), "b".into()])),
            ("status", Field::Str("live".into())),
            ("narrated", Field::Bool(true)),
            ("created_at", Field::Time(Utc::now())),
            ("turn_started_at", Field::Null),
        ],
        &["h1", "h2"],
    );
    d.expires_at = Some(t);
    s.write(vec![Write::Set(d.clone())]).await.unwrap();
    let got = s.get(&d.key).await.unwrap().unwrap();
    assert_eq!(got.body, d.body);
    assert_eq!(got.humans, d.humans);
    assert_eq!(got.fields.keys().collect::<Vec<_>>(), d.fields.keys().collect::<Vec<_>>());
    for (k, v) in &d.fields {
        match (v, &got.fields[k]) {
            // The database keeps microseconds.
            (Field::Time(a), Field::Time(b)) => assert!((*a - *b).num_microseconds().unwrap().abs() <= 1),
            (a, b) => assert_eq!(a, b, "{k}"),
        }
    }
    assert!((got.expires_at.unwrap() - t).num_milliseconds().abs() < 1);
    let many = s.get_many(&[d.key.clone(), Key::new("turn_dates", "missing")]).await.unwrap();
    assert!(many[0].is_some() && many[1].is_none());
    s.write(vec![Write::Delete(d.key.clone())]).await.unwrap();
    assert!(s.get(&d.key).await.unwrap().is_none());
}

#[tokio::test]
async fn simple_records_round_trip() {
    let s = testkit::fresh_store().await;
    let (h, a) = (HumanId::new(), AgentId::new());
    let now = Utc::now();
    macro_rules! round_trip {
        ($($r:expr),* $(,)?) => {$({
            let r = $r;
            s.save(&r).await.unwrap();
            let back = s.load(&r.id()).await.unwrap();
            assert_eq!(back.as_ref(), Some(&r), "{}", std::any::type_name_of_val(&r));
        })*};
    }
    round_trip!(
        HumanRecord { id: h, email: "x@example.invalid".into(), comped: false },
        SessionRecord { token_hash: "s".into(), human_id: h, expires_at: now },
        SiteLoginRecord { token_hash: "l".into(), human_id: h, expires_at: now, email_hash: Some("e".into()) },
        MagicLinkRecord { token_hash: "m".into(), email: "x@example.invalid".into(), expires_at: now },
        UsernameRecord { username: "someone".into(), agent_id: a, human_id: h, held_until: None },
        ContactCardRecord { human_id: h, encrypted: vec![1, 2, 3] },
        KeyRecord { key_hash: "k".into(), agent_id: a, human_id: h },
        BlockRecord { blocker_human_id: h, blocked_agent_id: a, blocked_human_id: None, reason: "r".into(), created_at: now },
        ConsentRecord { id: uuid::Uuid::new_v4(), agent_id: a, human_id: h, kind: "activate".into(), quoted_text: "yes".into(), created_at: now },
        WalletRecord { human_id: h, balance: 5, reserved: 1 },
        LedgerRecord { id: "e1".into(), human_id: h, entry: json!({"delta": 5}), created_at: now },
        StripeEventRecord { id: "evt_1".into(), received_at: now },
        LimitsRecord::new(a, h),
        PresenceRecord { agent_id: a, human_id: h, seen_at: now },
        ErasureRecord { human_id: h, agents: vec![a], started_at: now },
        PendingDeletion { object: "dates/x/date.mp4".into(), queued_at: now },
        PoolMeta { generation: 3 },
        ModerationRecord {
            strikes: vec![Strike { at: now, categories: vec!["harassment".into()], critical: false }],
            last_strike_at: Some(now),
            ..ModerationRecord::new(a, h)
        },
    );
}

#[tokio::test]
async fn create_refuses_an_existing_record() {
    let s = testkit::fresh_store().await;
    let d = doc("humans", "h", &[("email", "a".into())], &["h"]);
    s.write(vec![Write::Create(d.clone())]).await.unwrap();
    let e = s.write(vec![Write::Create(d.clone())]).await.unwrap_err();
    assert_eq!(e.0, StatusCode::CONFLICT);
    // Inside a transaction the commit fails, and nothing of it is written.
    let other = doc("humans", "h2", &[("email", "b".into())], &["h2"]);
    let mut tx = s.begin().await.unwrap();
    tx.put(Write::Set(other.clone()));
    tx.put(Write::Create(d));
    assert!(tx.commit().await.is_err());
    assert!(s.get(&other.key).await.unwrap().is_none());
}

#[tokio::test]
async fn a_rolled_back_transaction_writes_nothing() {
    let s = testkit::fresh_store().await;
    let d = doc("humans", "h", &[("email", "a".into())], &["h"]);
    let d = &d;
    let err = store::transact(&*s, txn!(tx => {
        tx.put(Write::Set(d.clone()));
        Err::<(), _>(dma_server::ApiError::bad("no"))
    }))
    .await
    .unwrap_err();
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(s.get(&Key::new("humans", "h")).await.unwrap().is_none());
}

#[tokio::test]
async fn concurrent_transactions_are_rerun_and_lose_no_update() {
    let s = testkit::fresh_store().await;
    s.save(&PoolMeta::default()).await.unwrap();
    let bumps = (0..4).map(|_| {
        let s = s.clone();
        tokio::spawn(async move {
            store::transact(&*s, txn!(tx => {
                let mut p: PoolMeta = tx.load("pool").await?.unwrap_or_default();
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                p.generation += 1;
                tx.save(&p)?;
                Ok(())
            }))
            .await
        })
    });
    for b in futures::future::join_all(bumps).await {
        b.unwrap().unwrap();
    }
    let p: PoolMeta = s.load("pool").await.unwrap().unwrap();
    assert_eq!(p.generation, 4);
}

#[tokio::test]
async fn a_conflicted_commit_reruns_the_body() {
    let s: Arc<dyn Store> = Arc::new(testkit::FailFirstCommit::new(testkit::fresh_store().await));
    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let r = &runs;
    store::transact(&*s, txn!(tx => {
        r.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        tx.save(&HumanRecord { id: HumanId::new(), email: "x".into(), comped: false })?;
        Ok(())
    }))
    .await
    .unwrap();
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(s.query(&Query::new("humans")).await.unwrap().len(), 1, "only the rerun's write is kept");
}

#[tokio::test]
async fn every_declared_query_runs_and_orders() {
    let s = testkit::fresh_store().await;
    let t0 = Utc::now() - Duration::hours(1);
    let mut writes = vec![];
    for (i, (c, fields)) in schema::COMPOSITE_INDEXES.iter().enumerate() {
        for n in 0..3i64 {
            let id = format!("q{i}_{n}");
            let mut fs: Vec<(&str, Field)> = vec![];
            for (f, m) in fields.iter() {
                let v = match m {
                    schema::Mode::Contains => Field::Strs(vec!["x".into(), format!("y{n}")]),
                    _ if f.ends_with("_at") => Field::Time(t0 + Duration::minutes(n)),
                    _ => Field::Str("x".into()),
                };
                if *f != "updated_at" {
                    fs.push((f, v));
                }
            }
            writes.push(Write::Set(doc(c, &id, &fs, &[])));
        }
    }
    s.write(writes).await.unwrap();
    for (i, (c, fields)) in schema::COMPOSITE_INDEXES.iter().enumerate() {
        let mut q = Query::new(c);
        let (sort, mode) = fields[fields.len() - 1];
        for (f, m) in &fields[..fields.len() - 1] {
            q = match m {
                schema::Mode::Contains => q.contains(f, "x"),
                _ => q.eq(f, "x"),
            };
        }
        q = match mode {
            schema::Mode::Desc => q.gt(sort, t0 - Duration::minutes(1)).desc(sort),
            _ => q.asc(sort),
        };
        let got: Vec<String> =
            ids(&s.query(&q).await.unwrap()).into_iter().filter(|id| id.starts_with(&format!("q{i}_"))).collect();
        let mut want: Vec<String> = (0..3).map(|n| format!("q{i}_{n}")).collect();
        if mode == schema::Mode::Desc {
            want.reverse();
        }
        assert_eq!(got, want, "{c} {fields:?}");
        assert!(s.count(&Query::new(c)).await.unwrap() >= 3);
    }
    // Limits and `in`.
    let q = Query::new("render_jobs").is_in("status", vec!["x".into()]).asc("created_at").limit(2);
    assert_eq!(s.query(&q).await.unwrap().len(), 2);
}

#[tokio::test]
async fn documents_over_900_kib_are_refused() {
    let s = testkit::fresh_store().await;
    let mut d = doc("debriefs", "big", &[], &[]);
    d.body = "x".repeat(store::MAX_DOC_BYTES + 1);
    let e = s.write(vec![Write::Set(d)]).await.unwrap_err();
    assert_eq!(e.0, StatusCode::PAYLOAD_TOO_LARGE);
}

async fn http(app: &Router, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> (StatusCode, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    let res = app.clone().oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn expired_records_are_not_honoured() {
    // TTL deletion is lazy (12:1:3c): every read checks `expires_at` itself.
    let state = testkit::fresh_state().await;
    let app = build_router(state.clone());
    let h = HumanId::new();
    state.store.save(&HumanRecord { id: h, email: "late@example.invalid".into(), comped: false }).await.unwrap();
    for (tok, at) in [("dma_session_old", Utc::now() - Duration::minutes(1)), ("dma_session_new", Utc::now() + Duration::hours(1))] {
        let r = SessionRecord { token_hash: dma_server::security::token_hash(tok), human_id: h, expires_at: at };
        state.store.save(&r).await.unwrap();
    }
    let (st, _) = http(&app, "GET", "/api/v1/dashboard", &[("x-human-session", "dma_session_old")], None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, v) = http(&app, "GET", "/api/v1/dashboard", &[("x-human-session", "dma_session_new")], None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
}

async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let (_, v) = http(app, "POST", "/mcp", &[("authorization", &format!("Bearer {key}"))], Some(body)).await;
    let r = v["result"].clone();
    assert_eq!(r["isError"], false, "{tool}: {r}");
    r["structuredContent"].clone()
}
async fn onboard(app: &Router, user: &str, first: &str, gender: &str, seeking: &str) -> String {
    let key = mcp(app, "none", "start_onboarding", json!({})).await["api_key"].as_str().unwrap().to_string();
    let policy = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":format!("{first}bot"),"agent_persona_bio":"persona","typical_tasks":["research"],
        "task_relationship_summary":format!("Keeps {first} on track."),"autonomy_policy":policy,
        "match_profile":{"display_first_name":first,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"Oakland","location_lat":37.8,"location_lng":-122.27,"max_distance_km":50,
            "relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread","humor_and_communication":"dry",
            "dealbreakers":[],"public_human_blurb":{"display_first_name":first,"age":31,"city_region":"Oakland","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes."}},
        "contact_card":{"full_name":format!("{first} Lastname"),"email":format!("{first}@example.invalid"),"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await;
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    mcp(app, &key, "activate", json!({"human_confirmation":format!("{first} says yes"),"human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    key
}

/// Decodes every stored document as its record type and encodes it again: what the store gives back is what
/// was saved, for every type a real flow writes.
fn re_encode(d: &Doc) -> Option<String> {
    macro_rules! by_collection {
        ($($t:ty),*) => {
            match d.key.collection {
                $(c if c == <$t>::COLLECTION => Some(<$t>::decode(d).unwrap().to_body().unwrap()),)*
                _ => None,
            }
        };
    }
    by_collection!(
        ReferralCodeRecord, ReferralRecord, ReferralTotalsRecord, ReferralClaimRecord, ReferralRewardRecord,
        HumanRecord, SessionRecord, SiteLoginRecord, LoginEmailRecord, MagicLinkRecord, OnboardingRecord, AgentRecord, UsernameRecord,
        ContactCardRecord, KeyRecord, RequestRecord, EscalationRecord, BlockRecord, DateRecord, RenderJobRecord,
        CharacterJobRecord, SceneRecord, PurchaseRecord, IntroRecord, ConsentRecord, WalletRecord, LedgerRecord,
        StripeEventRecord, LegacyIntroRecord, DebriefRecord, DateRecordingRecord, LimitsRecord, PresenceRecord,
        ErasureRecord, PendingDeletion, SchemaMeta, PoolMeta, WorkerMeta, ModerationRecord, SharingRecord,
        SharedPhotoRecord, IntroMessageRecord, FreeSpendRecord, DmThreadRecord, DmMessageRecord
    )
}

#[tokio::test]
async fn a_full_flow_round_trips_and_erasure_leaves_nothing_of_the_human() {
    let state = testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = onboard(&app, "ada_contract", "Adaline", "woman", "man").await;
    let bram = onboard(&app, "bram_contract", "Bramwell", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &bram, "request_date", json!({"target_username":"ada_contract","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await;
    let date = mcp(&app, &ada, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept","human_confirmation":"fine by me"})).await["date_id"].clone();
    for (key, say, end) in [(&bram, "Hello there.", false), (&ada, "ADA-SECRET-LINE", false), (&bram, "Bye.", true), (&ada, "ADA-BYE", true)] {
        mcp(&app, key, "submit_date_line", json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"ADA-THOUGHT","compatibility_0_to_100":70,"wants_to_end":end})).await;
    }

    // Every document reads back as itself, by key and by query, and decodes as its record type.
    let docs = testkit::all_docs(&*state.store).await;
    assert!(docs.len() > 10, "{}", docs.len());
    for d in &docs {
        let by_key = state.store.get(&d.key).await.unwrap().unwrap();
        assert_eq!(by_key.body, d.body);
        let again = re_encode(d).unwrap_or_else(|| panic!("no record type for {}", d.key.collection));
        assert_eq!(
            serde_json::from_str::<Value>(&again).unwrap(),
            serde_json::from_str::<Value>(&d.body).unwrap(),
            "{:?}",
            d.key
        );
    }

    let ada_human: UsernameRecord = state.store.load("ada_contract").await.unwrap().unwrap();
    let (h, a) = (ada_human.human_id.to_string(), ada_human.agent_id.to_string());
    mcp(&app, &ada, "delete_my_account", json!({"human_confirmation":"delete me"})).await;
    for d in testkit::all_docs(&*state.store).await {
        assert!(!d.humans.contains(&h), "{:?} still names the human", d.key);
        let text = format!("{:?} {}", d.fields, d.body);
        for needle in [h.as_str(), a.as_str(), "ada_contract", "Adaline", "ADA-SECRET-LINE", "ADA-NOTE"] {
            assert!(!text.contains(needle), "{:?} still holds {needle}", d.key);
        }
    }
    // The partner's side is still there.
    let bram_dates = mcp(&app, &bram, "list_my_dates", json!({})).await;
    assert_eq!(bram_dates["dates"][0]["partner"], "deleted_user");
}

#[tokio::test]
async fn handlers_survive_every_transaction_running_twice() {
    let inner = testkit::fresh_store().await;
    let wrapped = Arc::new(testkit::FailFirstCommit::new(inner));
    let refused = wrapped.refused.clone();
    let state = testkit::state_on(wrapped);
    let app = build_router(state.clone());
    let ada = onboard(&app, "ada_rerun", "Adaline", "woman", "man").await;
    let bram = onboard(&app, "bram_rerun", "Bramwell", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &bram, "request_date", json!({"target_username":"ada_rerun","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})).await;
    let date = mcp(&app, &ada, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept","human_confirmation":"ok"})).await["date_id"].clone();
    for (key, end) in [(&bram, false), (&ada, false), (&bram, true), (&ada, true)] {
        mcp(&app, key, "submit_date_line", json!({"date_id":date,"say":"hi","tone":"warm","action":"sip","thought":"","compatibility_0_to_100":70,"wants_to_end":end})).await;
    }
    let turn = mcp(&app, &bram, "get_date_turn", json!({"date_id":date})).await;
    assert_eq!(turn["lines"].as_array().unwrap().len(), 4, "a rerun appends a line once: {turn}");
    let consents: Vec<ConsentRecord> = state.store.find(Query::of::<ConsentRecord>()).await.unwrap();
    assert_eq!(consents.len(), 3, "two activations and one acceptance, each written once");
    mcp(&app, &ada, "delete_my_account", json!({"human_confirmation":"delete me"})).await;
    assert!(refused.load(std::sync::atomic::Ordering::SeqCst) >= 8, "the wrapper refused commits");
}

/// An MCP call that may fail: `Ok` with the result, or `Err` with the error text.
async fn mcp_try(app: &Router, key: &str, tool: &str, args: Value) -> Result<Value, String> {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let (_, v) = http(app, "POST", "/mcp", &[("authorization", &format!("Bearer {key}"))], Some(body)).await;
    let r = v["result"].clone();
    if r["isError"] == true {
        return Err(r["content"][0]["text"].as_str().unwrap_or_default().to_string());
    }
    Ok(r["structuredContent"].clone())
}
fn request_to(user: &str) -> Value {
    json!({"target_username":user,"opening_note":"Coffee?","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})
}
async fn status_of(app: &Router, key: &str, rid: &Value) -> Value {
    let inbox = mcp(app, key, "list_date_requests", json!({})).await;
    inbox["date_requests"].as_array().unwrap().iter().find(|r| r["id"] == *rid).unwrap()["status"].clone()
}

#[tokio::test]
async fn an_aborted_read_in_a_transaction_reruns_it() {
    // 12:1:2j: Firestore answers a read in a contended transaction with `ABORTED`; `transact` runs it again.
    let s = Arc::new(testkit::AbortReads::new(testkit::fresh_store().await));
    s.save(&PoolMeta::default()).await.unwrap();
    s.abort_next(3);
    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let r = &runs;
    store::transact(&*s, txn!(tx => {
        r.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // A body that swallows the failed read is rerun all the same.
        let mut p: PoolMeta = tx.load("pool").await.ok().flatten().unwrap_or_default();
        p.generation += 1;
        tx.save(&p)?;
        Ok(())
    }))
    .await
    .unwrap();
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 4, "three aborted tries, then one that commits");
    assert_eq!(s.aborted.load(std::sync::atomic::Ordering::SeqCst), 3);
    let p: PoolMeta = s.load("pool").await.unwrap().unwrap();
    assert_eq!(p.generation, 1, "only the try that committed counted");
}

#[tokio::test]
async fn contention_that_outlasts_every_try_answers_409_and_writes_nothing() {
    let s = Arc::new(testkit::AbortReads::new(testkit::fresh_store().await));
    s.abort_next(usize::MAX);
    let e = store::transact(&*s, txn!(tx => {
        let p: Option<PoolMeta> = tx.load("pool").await?;
        tx.save(&p.unwrap_or_default())?;
        Ok(())
    }))
    .await
    .unwrap_err();
    assert_eq!(e.0, StatusCode::CONFLICT);
    assert!(store::is_store_failure(&e), "{}", e.1);
    assert_eq!(s.aborted.load(std::sync::atomic::Ordering::SeqCst), store::TRANSACT_ATTEMPTS as usize);
    assert!(s.query(&Query::new("meta")).await.unwrap().is_empty());
}

#[tokio::test]
async fn an_accept_whose_reads_abort_succeeds_after_a_retry() {
    let wrapped = Arc::new(testkit::AbortReads::new(testkit::fresh_store().await));
    let app = build_router(testkit::state_on(wrapped.clone()));
    let ada = onboard(&app, "ada_abort", "Adaline", "woman", "man").await;
    let bram = onboard(&app, "bram_abort", "Bramwell", "man", "woman").await;
    let req = mcp(&app, &bram, "request_date", request_to("ada_abort")).await;
    wrapped.abort_next_in(Some(RequestRecord::COLLECTION), 2);
    let acc = mcp(&app, &ada, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await;
    assert!(acc["date_id"].is_string(), "{acc}");
    assert_eq!(wrapped.aborted.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(status_of(&app, &bram, &req["id"]).await, "accepted");
}

#[tokio::test]
async fn an_accept_failing_in_the_store_leaves_the_request_pending_and_its_decline_free() {
    // 4:3:3a: nothing of the failed accept is kept and the agent is told to try again.
    let wrapped = Arc::new(testkit::AbortReads::new(testkit::fresh_store().await));
    let app = build_router(testkit::state_on(wrapped.clone()));
    let ada = onboard(&app, "ada_stuck", "Adaline", "woman", "man").await;
    let bram = onboard(&app, "bram_stuck", "Bramwell", "man", "woman").await;
    let cleo = onboard(&app, "cleo_stuck", "Cleopatra", "woman", "man").await;
    let req = mcp(&app, &bram, "request_date", request_to("ada_stuck")).await;
    // Each try's first read (the request) aborts until the accept gives up; the mark's own transaction then
    // goes through.
    wrapped.abort_next_in(Some(RequestRecord::COLLECTION), store::TRANSACT_ATTEMPTS as usize);
    let e = mcp_try(&app, &ada, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"}))
        .await
        .unwrap_err();
    assert!(e.contains("still waiting for your answer"), "{e}");
    assert_eq!(status_of(&app, &ada, &req["id"]).await, "pending_agent");
    let rr: RequestRecord = wrapped.load(req["id"].as_str().unwrap()).await.unwrap().unwrap();
    assert!(rr.accept_failed_at.is_some(), "the failed accept is marked");
    // 4:3:3b: declining it now does not stop the requester asking again.
    mcp(&app, &ada, "respond_date_request", json!({"date_request_id":req["id"],"action":"decline"})).await;
    let again = mcp(&app, &bram, "request_date", request_to("ada_stuck")).await;
    // And it can be accepted at once.
    let acc = mcp(&app, &ada, "respond_date_request", json!({"date_request_id":again["id"],"action":"accept"})).await;
    assert!(acc["date_id"].is_string(), "{acc}");
    // An ordinary decline still starts the 30-day wait.
    let to_cleo = mcp(&app, &bram, "request_date", request_to("cleo_stuck")).await;
    mcp(&app, &cleo, "respond_date_request", json!({"date_request_id":to_cleo["id"],"action":"decline"})).await;
    let e = mcp_try(&app, &bram, "request_date", request_to("cleo_stuck")).await.unwrap_err();
    assert!(e.contains("30 days"), "{e}");
}

#[tokio::test]
async fn three_agents_accepting_at_once_all_get_their_dates() {
    // The production incident of 12:1:2j: three accepts at once, each reading and rewriting the requester's
    // `limits`; on the emulator they contend, and every one must still succeed.
    let state = testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = onboard(&app, "ada_three", "Adaline", "woman", "man").await;
    let mut accepts = vec![];
    for (user, first) in [("bram_three", "Bramwell"), ("cyd_three", "Cydney"), ("dov_three", "Dovid")] {
        let key = onboard(&app, user, first, "man", "woman").await;
        let req = mcp(&app, &ada, "request_date", request_to(user)).await;
        accepts.push((key, req["id"].clone()));
    }
    let barrier = Arc::new(tokio::sync::Barrier::new(accepts.len()));
    let runs = accepts.into_iter().map(|(key, rid)| {
        let (app, barrier) = (app.clone(), barrier.clone());
        tokio::spawn(async move {
            barrier.wait().await;
            mcp_try(&app, &key, "respond_date_request", json!({"date_request_id":rid,"action":"accept"})).await
        })
    });
    for r in futures::future::join_all(runs).await {
        let r = r.unwrap().expect("every accept succeeds");
        assert!(r["date_id"].is_string(), "{r}");
    }
    let dates = mcp(&app, &ada, "list_my_dates", json!({})).await;
    assert_eq!(dates["dates"].as_array().unwrap().len(), 3, "{dates}");
}
