// Implements 13:6:1a, 12:1:2g — the worker job runs only when work waits: the minute sweep starts it through the Cloud Run
// API when a kit job is queued, at most once every 15 minutes, instead of a fixed schedule (renders are the film
// renderer's since milestone 9, 13:14:10n).
use crate::store::{StoreExt, TxExt};
use crate::*;

/// Starts one run of the kit worker.
#[async_trait::async_trait]
pub trait WorkerStarter: Send + Sync {
    async fn start(&self) -> Result<()>;
}

/// Runs a Cloud Run job (`projects/P/locations/R/jobs/NAME`) with the service account's token.
pub struct CloudRunJobStarter {
    job: String,
    token: gcs::MetadataToken,
}
impl CloudRunJobStarter {
    pub fn new(job: String) -> Self {
        Self {
            job,
            token: gcs::MetadataToken::default(),
        }
    }
}
#[async_trait::async_trait]
impl WorkerStarter for CloudRunJobStarter {
    async fn start(&self) -> Result<()> {
        let tok = self.token.get().await?;
        let r = self
            .token
            .client()
            .post(format!("https://run.googleapis.com/v2/{}:run", self.job))
            .bearer_auth(tok)
            .json(&json!({}))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("worker job could not be started"))?;
        if !r.status().is_success() {
            return Err(ApiError::unavailable("worker job could not be started"));
        }
        Ok(())
    }
}

const RESTART_AFTER_MINUTES: i64 = 15;

/// Whether any kit job waits for the Python worker: queued, or a claim old enough to be taken again (the same rule as
/// the claim route, so an interrupted run recovers without new work arriving).
pub async fn work_waiting(s: &AppState) -> Result<bool> {
    waiting_for(s, dma_proto::KitBuilder::Python).await
}

/// Whether any kit job waits for the worker `by` (13:14:10s).
pub async fn waiting_for(s: &AppState, by: dma_proto::KitBuilder) -> Result<bool> {
    let now = Utc::now();
    let kits = s
        .store
        .find::<store::CharacterJobRecord>(characters::claimable_kits())
        .await?;
    Ok(kits
        .iter()
        .any(|j| characters::kit_claimable_by(j, by, now)))
}

/// Starts the worker when work waits and it was not started in the last 15 minutes, by any server
/// (`meta/worker.last_started_at`, 12:1:2g). True when started.
pub async fn start_if_waiting(s: &AppState, waiting: bool) -> bool {
    let Some(starter) = s.worker_starter.clone() else {
        return false;
    };
    if !waiting {
        return false;
    }
    let claimed = store::transact(&*s.store, txn!(tx => {
        let mut w: store::WorkerMeta = tx.load("worker").await?.unwrap_or_default();
        let now = Utc::now();
        if w.last_started_at.is_some_and(|t| t + Duration::minutes(RESTART_AFTER_MINUTES) > now) {
            return Ok(None);
        }
        let before = w.last_started_at;
        w.last_started_at = Some(now);
        tx.save(&w)?;
        Ok(Some(before))
    }))
    .await;
    let Ok(Some(before)) = claimed else {
        return false;
    };
    match starter.start().await {
        Ok(()) => true,
        Err(_) => {
            // Try again at the next sweep.
            let _ = s
                .store
                .save(&store::WorkerMeta {
                    last_started_at: before,
                })
                .await;
            tracing::warn!("worker job could not be started");
            false
        }
    }
}
