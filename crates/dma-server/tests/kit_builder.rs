// Implements 13:14:10s, 13:14:10u: kit jobs go to the worker their builder names; a Rust try that fails for any reason but a
// rejection, or is left interrupted, falls to the Python worker; the sweep starts each worker's job for its own jobs.
use axum::body::{Body, to_bytes};
use axum::http::Request;
use dma_proto::{CharacterJob, CharacterJobKind, CharacterJobStatus, KitBuilder};
use dma_server::store::{CharacterJobRecord, StoreExt};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

const WORKER: &str = "worker-secret-0123456789abcdef0123456789";

#[derive(Default)]
struct Counting(AtomicUsize);

/// Records each Rust kit worker it is asked to start, with its ticket; fails every start when `down`.
#[derive(Default)]
struct Tickets {
    started: std::sync::Mutex<Vec<(dma_domain::CharacterJobId, String)>>,
    down: bool,
}
#[async_trait::async_trait]
impl dma_server::kit_dispatch::KitDispatch for Tickets {
    fn name(&self) -> &str {
        "test"
    }
    async fn start(&self, job: dma_domain::CharacterJobId, ticket: &str) -> dma_server::Result<()> {
        if self.down {
            return Err(dma_server::ApiError::unavailable("down"));
        }
        self.started.lock().unwrap().push((job, ticket.to_string()));
        Ok(())
    }
}
#[async_trait::async_trait]
impl dma_server::workers::WorkerStarter for Counting {
    async fn start(&self) -> dma_server::Result<()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

async fn post(app: &axum::Router, path: &str, body: Value) -> (u16, Value) {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("authorization", format!("Bearer {WORKER}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = res.status().as_u16();
    let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn job(builder: KitBuilder) -> CharacterJobRecord {
    CharacterJobRecord {
        human: dma_domain::HumanId::new(),
        job: CharacterJob {
            id: dma_domain::CharacterJobId::new(),
            agent_id: dma_domain::AgentId::new(),
            kind: CharacterJobKind::Upload,
            status: CharacterJobStatus::Queued,
            description: "a fox".into(),
            design_object: None,
            reference_object: None,
            kit_object: None,
            reason: None,
            attempts: 0,
            created_at: chrono::Utc::now(),
            claimed_at: None,
            finished_at: None,
            builder,
            ticket: None,
            lookalike: None,
            lookalike_retried: false,
            tries_from: 0,
        },
    }
}

#[tokio::test]
async fn rust_kit_jobs_fall_back_to_the_python_worker() {
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    let py = Arc::new(Counting::default());
    state.worker_starter = Some(py.clone());
    let rs = Arc::new(Tickets::default());
    state.kit_dispatch = Some(rs.clone());
    state.kit_builder = KitBuilder::Rust;
    let store = state.store.clone();
    let app = dma_server::build_router(state);
    let a = job(KitBuilder::Rust);
    store.save(&a).await.unwrap();
    let load = |id: dma_domain::CharacterJobId| {
        let store = store.clone();
        async move {
            store
                .load::<CharacterJobRecord>(&id.to_string())
                .await
                .unwrap()
                .unwrap()
                .job
        }
    };

    // the sweep starts only a Rust worker, and only the Rust worker is offered the job
    let (st, sw) = post(&app, "/api/v1/worker/sweep", json!({})).await;
    assert_eq!(
        (st, &sw["worker_started"], &sw["rust_workers_started"]),
        (200, &json!(false), &json!(1)),
        "{sw}"
    );
    assert_eq!(
        (
            py.0.load(Ordering::SeqCst),
            rs.started.lock().unwrap().len()
        ),
        (0, 1)
    );
    assert_eq!(
        post(&app, "/api/v1/worker/kits/claim", json!({})).await.0,
        204
    );
    let (st, k) = post(&app, "/api/v1/worker/kits/claim?builder=rust", json!({})).await;
    assert_eq!((st, &k["attempt"]), (200, &json!(1)), "{k}");

    // a Rust failure hands it to the Python worker, which then takes it
    let fail = format!("/api/v1/worker/kits/{}/fail?attempt=1", a.job.id);
    let (st, f) = post(
        &app,
        &fail,
        json!({"error": "fal timed out", "rejected": false}),
    )
    .await;
    assert_eq!((st, &f["status"]), (200, &json!("queued")), "{f}");
    assert_eq!(load(a.job.id).await.builder, KitBuilder::Python);
    assert_eq!(
        post(&app, "/api/v1/worker/kits/claim?builder=rust", json!({}))
            .await
            .0,
        204
    );
    let (st, k) = post(&app, "/api/v1/worker/kits/claim", json!({})).await;
    assert_eq!((st, &k["attempt"]), (200, &json!(2)), "{k}");

    // a rejection by the Rust worker stands
    let b = job(KitBuilder::Rust);
    store.save(&b).await.unwrap();
    let (st, k) = post(&app, "/api/v1/worker/kits/claim?builder=rust", json!({})).await;
    assert_eq!((st, &k["job_id"]), (200, &json!(b.job.id)), "{k}");
    let fail = format!("/api/v1/worker/kits/{}/fail?attempt=1", b.job.id);
    let (st, f) = post(
        &app,
        &fail,
        json!({"error": "no table band", "rejected": true}),
    )
    .await;
    assert_eq!((st, &f["status"]), (200, &json!("rejected")), "{f}");

    // an interrupted Rust claim is the Python worker's once it is old enough
    let mut c = job(KitBuilder::Rust);
    c.job.status = CharacterJobStatus::Building;
    c.job.attempts = 1;
    c.job.claimed_at = Some(chrono::Utc::now() - chrono::Duration::hours(1));
    store.save(&c).await.unwrap();
    assert_eq!(
        post(&app, "/api/v1/worker/kits/claim?builder=rust", json!({}))
            .await
            .0,
        204
    );
    c.job.claimed_at = Some(chrono::Utc::now() - chrono::Duration::hours(48));
    store.save(&c).await.unwrap();
    let (st, k) = post(&app, "/api/v1/worker/kits/claim", json!({})).await;
    assert_eq!(
        (st, &k["job_id"], &k["attempt"]),
        (200, &json!(c.job.id), &json!(2)),
        "{k}"
    );
    assert_eq!(load(c.job.id).await.builder, KitBuilder::Python);
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    bearer: &str,
    body: Vec<u8>,
) -> (u16, Vec<u8>) {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = res.status().as_u16();
    (
        st,
        to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
}
fn js(b: &[u8]) -> Value {
    serde_json::from_slice(b).unwrap_or(Value::Null)
}

#[tokio::test]
async fn each_rust_kit_gets_its_own_ticketed_worker() {
    use dma_server::kit_dispatch::{LEDGER, STYLE_REF};
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    let rs = Arc::new(Tickets::default());
    state.kit_dispatch = Some(rs.clone());
    state.kit_fal_key = Some("fal-test-key".into());
    state.kit_builder = KitBuilder::Rust;
    let (store, videos) = (state.store.clone(), state.videos.clone());
    videos.put(STYLE_REF, b"\x89PNG style").await.unwrap();
    let app = dma_server::build_router(state);
    let load = |id: dma_domain::CharacterJobId| {
        let store = store.clone();
        async move {
            store
                .load::<CharacterJobRecord>(&id.to_string())
                .await
                .unwrap()
                .unwrap()
                .job
        }
    };

    // two kits queued together each get a worker at once: no window to wait for
    let (a, b) = (job(KitBuilder::Rust), job(KitBuilder::Rust));
    store.save(&a).await.unwrap();
    store.save(&b).await.unwrap();
    let (_, sw) = post(&app, "/api/v1/worker/sweep", json!({})).await;
    assert_eq!(sw["rust_workers_started"], json!(2), "{sw}");
    let (_, sw) = post(&app, "/api/v1/worker/sweep", json!({})).await;
    assert_eq!(
        sw["rust_workers_started"],
        json!(0),
        "a dispatched job is not dispatched again"
    );
    let ticket = |id| {
        rs.started
            .lock()
            .unwrap()
            .iter()
            .find(|(j, _)| *j == id)
            .unwrap()
            .1
            .clone()
    };
    let (ta, tb) = (ticket(a.job.id), ticket(b.job.id));
    assert!(ta.starts_with(&format!("kt_{}_", a.job.id)));

    // a ticket claims its own job alone, once, and carries the fal.ai key
    let (st, k) = send(&app, "POST", "/api/v1/worker/kits/claim", &ta, vec![]).await;
    let k = js(&k);
    assert_eq!(
        (st, &k["job_id"], &k["attempt"], &k["fal_key"]),
        (200, &json!(a.job.id), &json!(1), &json!("fal-test-key")),
        "{k}"
    );
    assert_eq!(
        send(&app, "POST", "/api/v1/worker/kits/claim", &ta, vec![])
            .await
            .0,
        409
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/v1/worker/kits/claim",
            &format!("{ta}x"),
            vec![]
        )
        .await
        .0,
        401
    );
    let id = a.job.id;
    let (st, style) = send(
        &app,
        "GET",
        &format!("/api/v1/worker/kits/{id}/style"),
        &ta,
        vec![],
    )
    .await;
    assert_eq!((st, &style[..4]), (200, &b"\x89PNG"[..]));
    // another kit's ticket acts for nothing of this one
    assert_eq!(
        send(
            &app,
            "GET",
            &format!("/api/v1/worker/kits/{id}/style"),
            &tb,
            vec![]
        )
        .await
        .0,
        401
    );

    // spend is reserved through the server, in the ledger's own rows, under the cap
    let book = |name: String, usd: f64| {
        json!({"name": name, "est_usd": usd})
            .to_string()
            .into_bytes()
    };
    let path = format!("/api/v1/worker/kits/{id}/book?attempt=1");
    let (st, r) = send(
        &app,
        "POST",
        &path,
        &ta,
        book(format!("kit_{id}/rest"), 0.15),
    )
    .await;
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&r));
    let ledger = String::from_utf8(videos.get(LEDGER).await.unwrap()).unwrap();
    assert!(ledger.contains(&format!("\"cache_key\": \"kit_{id}/rest\", \"element\": \"kit:kit_{id}/rest\", \"est_usd\": 0.15")), "{ledger}");
    assert_eq!(
        send(
            &app,
            "POST",
            &path,
            &ta,
            book(format!("kit_{}/rest", b.job.id), 0.15)
        )
        .await
        .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            &path,
            &tb,
            book(format!("kit_{id}/seg"), 0.15)
        )
        .await
        .0,
        401
    );
    videos
        .put(
            LEDGER,
            format!(
                "{ledger}{}",
                dma_server::kit_dispatch::ledger_row("old", 29.8, "t")
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let (st, r) = send(
        &app,
        "POST",
        &path,
        &ta,
        book(format!("kit_{id}/seg"), 0.15),
    )
    .await;
    assert_eq!(st, 402, "{}", String::from_utf8_lossy(&r));

    // its atlases and their pointer first: a Rust kit is not ready without them (13:14:10v)
    let mut zip0 = b"PK\x03\x04".to_vec();
    zip0.resize(64, 0);
    let (st, r) = send(
        &app,
        "PUT",
        &format!("/api/v1/worker/kits/{id}/kit?attempt=1"),
        &ta,
        zip0,
    )
    .await;
    assert_eq!(st, 409, "{}", String::from_utf8_lossy(&r));
    let key = "ab".repeat(32);
    let zst = b"\x28\xb5\x2f\xfd atlas".to_vec();
    for f in ["right", "left"] {
        let p = format!("/api/v1/worker/kits/{id}/atlas/{key}-{f}?attempt=1");
        assert_eq!(send(&app, "PUT", &p, &ta, zst.clone()).await.0, 200);
    }
    assert_eq!(
        send(
            &app,
            "PUT",
            &format!("/api/v1/worker/kits/{id}/atlas/..%2Fx-left?attempt=1"),
            &ta,
            zst
        )
        .await
        .0,
        400
    );
    let refp = format!("/api/v1/worker/kits/{id}/atlas-ref?attempt=1");
    let body = json!({"right": format!("{key}-right"), "left": format!("{key}-left")})
        .to_string()
        .into_bytes();
    assert_eq!(send(&app, "POST", &refp, &tb, body.clone()).await.0, 401);
    assert_eq!(send(&app, "POST", &refp, &ta, body).await.0, 200);
    let pointer = String::from_utf8(
        videos
            .get(&format!("film/ref/atlas-1/kit-{id}.json"))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer,
        dma_server::kit_dispatch::pointer(&format!("{key}-right"), &format!("{key}-left"))
    );
    assert_eq!(load(id).await.status, CharacterJobStatus::Building);
    // 13:14:10v: the kit is refused until its pointer exists, then makes it ready
    let mut zip = b"PK\x03\x04".to_vec();
    zip.resize(64, 0);
    let (st, r) = send(
        &app,
        "PUT",
        &format!("/api/v1/worker/kits/{id}/kit?attempt=1"),
        &ta,
        zip,
    )
    .await;
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&r));
    assert_eq!(load(id).await.status, CharacterJobStatus::Ready);

    // a ticket nobody claims gives its job to the Python worker
    let mut c = load(b.job.id).await;
    c.ticket.as_mut().unwrap().dispatched_at = chrono::Utc::now() - chrono::Duration::minutes(11);
    let human = store
        .load::<CharacterJobRecord>(&b.job.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .human;
    store
        .save(&CharacterJobRecord { human, job: c })
        .await
        .unwrap();
    post(&app, "/api/v1/worker/sweep", json!({})).await;
    let c = load(b.job.id).await;
    assert_eq!(
        (c.builder, c.ticket.is_none(), c.status),
        (KitBuilder::Python, true, CharacterJobStatus::Queued)
    );
    assert_eq!(
        send(&app, "POST", "/api/v1/worker/kits/claim", &tb, vec![])
            .await
            .0,
        401
    );
}

#[tokio::test]
async fn a_kit_no_dispatcher_can_start_goes_to_the_python_worker() {
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    state.kit_dispatch = Some(Arc::new(Tickets {
        down: true,
        ..Default::default()
    }));
    state.kit_builder = KitBuilder::Rust;
    let store = state.store.clone();
    let app = dma_server::build_router(state);
    let a = job(KitBuilder::Rust);
    store.save(&a).await.unwrap();
    let (_, sw) = post(&app, "/api/v1/worker/sweep", json!({})).await;
    assert_eq!(sw["rust_workers_started"], json!(0));
    let j = store
        .load::<CharacterJobRecord>(&a.job.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .job;
    assert_eq!((j.builder, j.ticket.is_none()), (KitBuilder::Python, true));
    let (st, k) = post(&app, "/api/v1/worker/kits/claim", json!({})).await;
    assert_eq!((st, &k["job_id"]), (200, &json!(a.job.id)));
}

/// 13:3:1j: the operator's rebuild queues a finished character afresh, and the sweep starts its worker.
#[tokio::test]
async fn a_rebuilt_character_is_queued_afresh_and_dispatched() {
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    let rs = Arc::new(Tickets::default());
    state.kit_dispatch = Some(rs.clone());
    state.kit_builder = KitBuilder::Rust;
    let store = state.store.clone();
    let app = dma_server::build_router(state);
    let mut a = job(KitBuilder::Rust);
    a.job.status = CharacterJobStatus::Ready;
    a.job.attempts = 1;
    store.save(&a).await.unwrap();
    let j = dma_server::characters::rebuild(&*store, a.job.id, KitBuilder::Rust)
        .await
        .unwrap()
        .unwrap();
    // 13:3:1n: tries keep counting, so the rebuilt kit's first try is its second and draws with new seeds
    assert_eq!(
        (j.status, j.attempts, j.tries_from, j.ticket.is_none()),
        (CharacterJobStatus::Queued, 1, 1, true)
    );
    let (_, sw) = post(&app, "/api/v1/worker/sweep", json!({})).await;
    assert_eq!(sw["rust_workers_started"], json!(1), "{sw}");
    let ticket = rs.started.lock().unwrap().last().cloned().expect("a dispatched ticket").1;
    let (st, k) = send(&app, "POST", "/api/v1/worker/kits/claim", &ticket, vec![]).await;
    let k: Value = serde_json::from_slice(&k).unwrap_or(Value::Null);
    assert_eq!((st, &k["attempt"]), (200, &json!(2)), "{k}");
    // a job still being built is left as it is
    let again = dma_server::characters::rebuild(&*store, a.job.id, KitBuilder::Rust).await.unwrap();
    assert!(again.is_err());
}
