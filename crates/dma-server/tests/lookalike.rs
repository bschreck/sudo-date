// Implements 13:3:1l: an uploaded character's kit is checked against its upload before it is ready, with a fake model:
// a match is made ready; a mismatch is built once more and then fails with an alert; a check that cannot answer
// makes the character ready anyway, with an alert; an order (no design) is not checked.
use axum::body::{Body, to_bytes};
use axum::http::Request;
use dma_proto::{CharacterJob, CharacterJobKind, CharacterJobStatus, KitBuilder};
use dma_server::intros::RecordingMailer;
use dma_server::lookalike::{StubJudge, Verdict};
use dma_server::store::{CharacterJobRecord, StoreExt};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tower::ServiceExt;

const WORKER: &str = "worker-secret-lookalike-0123456789abcdef";
const OPERATOR: &str = "operator@example.com";

struct World {
    app: axum::Router,
    store: Arc<dyn dma_server::store::Store>,
    videos: Arc<dyn dma_server::render_queue::VideoStore>,
    judge: Arc<StubJudge>,
    mail: Arc<RecordingMailer>,
}

async fn world(answers: Vec<Result<Verdict, String>>) -> World {
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    let mail = Arc::new(RecordingMailer::default());
    state.mailer = Some(mail.clone());
    state.alert_email = Some(OPERATOR.into());
    let judge = Arc::new(StubJudge::answering(answers));
    state.lookalike = Some(judge.clone());
    let (store, videos) = (state.store.clone(), state.videos.clone());
    World {
        app: dma_server::build_router(state),
        store,
        videos,
        judge,
        mail,
    }
}

impl World {
    /// A queued Python-built job, an upload with its design stored unless `order`.
    async fn job(&self, order: bool, videos: bool) -> dma_domain::CharacterJobId {
        let id = dma_domain::CharacterJobId::new();
        let design = format!("characters/{id}/design.png");
        if videos {
            self.put(&design, png(64, 80)).await;
        }
        let j = CharacterJobRecord {
            human: dma_domain::HumanId::new(),
            job: CharacterJob {
                id,
                agent_id: dma_domain::AgentId::new(),
                kind: if order {
                    CharacterJobKind::Order
                } else {
                    CharacterJobKind::Upload
                },
                status: CharacterJobStatus::Queued,
                description: "a green kaiju".into(),
                design_object: (!order).then_some(design),
                reference_object: None,
                kit_object: None,
                reason: None,
                attempts: 0,
                created_at: chrono::Utc::now(),
                claimed_at: None,
                finished_at: None,
                builder: KitBuilder::Python,
                ticket: None,
                lookalike: None,
                lookalike_retried: false,
                tries_from: 0,
            },
        };
        self.store.save(&j).await.unwrap();
        id
    }
    async fn put(&self, object: &str, bytes: Vec<u8>) {
        self.videos.put(object, &bytes).await.unwrap();
    }
    async fn send(&self, method: &str, path: &str, body: Vec<u8>) -> (u16, Value) {
        let res = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("authorization", format!("Bearer {WORKER}"))
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        let st = res.status().as_u16();
        let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }
    /// The worker claims the job and uploads a kit; answers the upload's status and the job after it.
    async fn build(&self, id: dma_domain::CharacterJobId) -> (u16, Value, CharacterJob) {
        let (st, c) = self
            .send("POST", "/api/v1/worker/kits/claim", b"{}".to_vec())
            .await;
        assert_eq!(st, 200, "{c}");
        assert_eq!(c["job_id"], json!(id.to_string()), "{c}");
        let kit = dma_server::kit_preview::testing::test_kit(300, 400);
        let (st, r) = self
            .send(
                "PUT",
                &format!("/api/v1/worker/kits/{id}/kit?attempt={}", c["attempt"]),
                kit,
            )
            .await;
        (st, r, self.load(id).await)
    }
    async fn load(&self, id: dma_domain::CharacterJobId) -> CharacterJob {
        self.store
            .load::<CharacterJobRecord>(&id.to_string())
            .await
            .unwrap()
            .unwrap()
            .job
    }
    fn calls(&self) -> usize {
        self.judge.calls.load(Ordering::SeqCst)
    }
    fn alerts(&self) -> Vec<String> {
        self.mail
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|(_, subject, text, _)| format!("{subject} | {text}"))
            .collect()
    }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([90, 160, 80])))
        .write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png)
        .unwrap();
    b
}

fn yes() -> Result<Verdict, String> {
    Ok(Verdict {
        same_character: true,
        reason: "both a green spiky kaiju".into(),
    })
}
fn no() -> Result<Verdict, String> {
    Ok(Verdict {
        same_character: false,
        reason: "a bearded man, not a green kaiju".into(),
    })
}

#[tokio::test]
async fn lookalike_a_matching_kit_is_made_ready_with_its_verdict() {
    let w = world(vec![yes()]).await;
    let id = w.job(false, true).await;
    let (st, r, j) = w.build(id).await;
    assert_eq!((st, &r["status"]), (200, &json!("ready")), "{r}");
    assert_eq!(j.status, CharacterJobStatus::Ready);
    assert!(j.kit_object.is_some());
    let l = j.lookalike.expect("the verdict is kept");
    assert_eq!(
        (l.same_character, l.reason.as_str(), l.model.as_str()),
        (Some(true), "both a green spiky kaiju", "stub")
    );
    assert_eq!(w.calls(), 1);
    assert!(w.alerts().is_empty(), "{:?}", w.alerts());
}

#[tokio::test]
async fn lookalike_a_mismatch_is_built_once_more_then_fails_with_an_alert() {
    let w = world(vec![no(), no()]).await;
    let id = w.job(false, true).await;

    // the first mismatch: not kept, queued again for its builder with its tries counted (new seeds)
    let (st, r, j) = w.build(id).await;
    assert_eq!((st, &r["status"]), (200, &json!("queued")), "{r}");
    assert_eq!(
        (j.status, j.lookalike_retried, j.attempts, j.builder),
        (CharacterJobStatus::Queued, true, 1, KitBuilder::Python)
    );
    assert_eq!(
        (j.kit_object.as_deref(), j.ticket.is_none(), j.claimed_at),
        (None, true, None)
    );
    assert_eq!(
        j.reason.as_deref(),
        Some("the drawing did not look like the upload: a bearded man, not a green kaiju")
    );
    assert_eq!(j.lookalike.unwrap().same_character, Some(false));
    assert!(
        w.alerts().is_empty(),
        "no alert for the first: {:?}",
        w.alerts()
    );

    // the second: failed, with the operator told
    let (st, r, j) = w.build(id).await;
    assert_eq!((st, &r["status"]), (200, &json!("failed")), "{r}");
    assert_eq!(
        (j.status, j.attempts, j.kit_object.as_deref()),
        (CharacterJobStatus::Failed, 2, None)
    );
    assert!(j.finished_at.is_some());
    assert_eq!(w.calls(), 2);
    let a = w.alerts();
    assert_eq!(a.len(), 1, "{a:?}");
    assert!(
        a[0].contains("kit_failed") && a[0].contains("did not look like the upload"),
        "{a:?}"
    );

    // the operator's rebuild starts afresh, with one retry again
    let j = dma_server::characters::rebuild(&*w.store, id, KitBuilder::Python)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (j.status, j.lookalike_retried, j.lookalike),
        (CharacterJobStatus::Queued, false, None)
    );
    // 13:3:1n: its tries keep counting (new seeds), and the three-try limit counts from the rebuild
    assert_eq!((j.attempts, j.tries_from), (2, 2));
}

#[tokio::test]
async fn lookalike_a_check_that_cannot_answer_makes_the_character_ready_with_an_alert() {
    let w = world(vec![Err("look-alike check timed out".into())]).await;
    let id = w.job(false, true).await;
    let (st, r, j) = w.build(id).await;
    assert_eq!((st, &r["status"]), (200, &json!("ready")), "{r}");
    assert_eq!(j.status, CharacterJobStatus::Ready);
    let l = j.lookalike.expect("the failed check is kept");
    assert_eq!(
        (l.same_character, l.reason.as_str()),
        (None, "look-alike check timed out")
    );
    let a = w.alerts();
    assert_eq!(a.len(), 1, "{a:?}");
    assert!(
        a[0].contains("lookalike_check_failed") && a[0].contains("made ready unchecked"),
        "{a:?}"
    );

    // a design that cannot be loaded is the same: ready, unchecked, never stranded
    let w = world(vec![yes()]).await;
    let id = w.job(false, false).await;
    let (st, _, j) = w.build(id).await;
    assert_eq!((st, j.status), (200, CharacterJobStatus::Ready));
    assert_eq!(j.lookalike.unwrap().same_character, None);
    assert_eq!(w.calls(), 0, "no model call without both pictures");
}

#[tokio::test]
async fn lookalike_an_order_has_no_design_and_is_not_checked() {
    let w = world(vec![no()]).await;
    let id = w.job(true, true).await;
    let (st, _, j) = w.build(id).await;
    assert_eq!(
        (st, j.status, j.lookalike),
        (200, CharacterJobStatus::Ready, None)
    );
    assert_eq!(w.calls(), 0);
}
