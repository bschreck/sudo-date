// Implements 13:14:7m, 13:14:7n, 13:14:7g — `film::Dispatch` on Compute Engine (`DMA_FILM_DISPATCH=gce`): one VM a
// try, made from Container-Optimized OS with the ticket in its metadata, running the `dma-film` image's `work` once
// and deleting itself; spot for whole dates, on demand for stretches and streams; a 503 when no VM can be had, so a
// chain (13:14:7g) tries its next dispatcher or the job waits for the sweep; and the sweep's part, which deletes any
// film VM that outlived its try.
use crate::film::Dispatch;
use crate::gcs::MetadataToken;
use crate::*;

/// The startup script every film VM runs (13:14:7n).
pub const STARTUP_SCRIPT: &str = include_str!("film_vm.sh");
/// The label every film VM carries, and its value; the sweep lists by it.
pub const LABEL: &str = "dma-film";
const LABEL_VALUE: &str = "worker";
/// A film VM's name starts with this; the server's and the VM's delete rights are limited to it (13:14:7n).
pub const NAME_PREFIX: &str = "dma-film-";
/// How long the server waits on Compute Engine to make a VM before taking it as made.
const CREATE_WAIT: std::time::Duration = std::time::Duration::from_secs(90);
/// A VM whose date's job has ended is deleted once it is this old (it deletes itself well before).
const ENDED_GRACE_MINUTES: i64 = 10;

/// Why Compute Engine would not make a VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The region's CPU quota is used up: no other zone helps.
    Quota,
    /// The zone has no machine of this kind (for spot, or at all) right now: another zone or model may.
    Stockout,
    /// Compute Engine or the network failed: worth another dispatcher, as a quota is.
    Unavailable,
    /// Anything else (a bad setting, a missing right): stops the chain (13:14:7g).
    Other,
}

/// What a refusal's text says it is.
pub fn classify(text: &str) -> Refusal {
    let t = text.to_ascii_lowercase();
    if t.contains("quota") {
        Refusal::Quota
    } else if t.contains("resource_pool_exhausted")
        || t.contains("does not have enough resources")
        || t.contains("stockout")
        || t.contains("resource_availability")
    {
        Refusal::Stockout
    } else {
        Refusal::Other
    }
}

/// Whether `kind`'s try may run on a spot VM (13:14:7m): a whole date drawn after it ends may wait out a
/// preemption; a stretch or a stream (`stay`) is being waited for.
pub fn spot_first(kind: &str) -> bool {
    kind == crate::film::WHOLE
}

/// The Container-Optimized OS family for a machine type: Arm for Axion (c4a) and the other Arm series.
pub fn default_boot_image(machine: &str) -> &'static str {
    let series = machine.split('-').next().unwrap_or_default();
    if matches!(series, "c4a" | "t2a" | "n4a") {
        "projects/cos-cloud/global/images/family/cos-arm64-stable"
    } else {
        "projects/cos-cloud/global/images/family/cos-stable"
    }
}

/// The settings of the `gce` dispatcher (13:14:7n).
#[derive(Clone, Debug)]
pub struct GceConfig {
    pub project: String,
    /// Tried in order when one has no machine to give.
    pub zones: Vec<String>,
    pub machine: String,
    /// The `dma-film` image the VM runs (13:14:7j), for the VM's architecture.
    pub image: String,
    /// The VM's boot image: Container-Optimized OS, or an image made from it with the film image already pulled.
    pub boot_image: String,
    pub disk_type: String,
    pub disk_gb: u32,
    /// The account the VM runs as (`dma-film-vm`).
    pub service_account: String,
    /// The server's address the worker calls (13:6:1c: the service's own run.app URL).
    pub server_url: String,
    /// The ElevenLabs key's secret version, read by the VM with its own account.
    pub secret: Option<String>,
    /// Compute Engine deletes a VM this long after it starts, whatever it is doing.
    pub max_run_secs: u64,
    /// Compute Engine's API root (a test points it elsewhere).
    pub api: String,
}
impl GceConfig {
    /// From `DMA_FILM_*` (13:14:7n); the error names what is missing.
    pub fn from_env() -> std::result::Result<Self, String> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let need = |k: &str| {
            var(k).ok_or_else(|| format!("DMA_FILM_DISPATCH=gce needs {k} (Bible 13:14:7n)"))
        };
        let machine = var("DMA_FILM_GCE_MACHINE").unwrap_or_else(|| "c4a-highcpu-16".into());
        Ok(Self {
            project: var("DMA_FILM_GCE_PROJECT")
                .or_else(|| var("DMA_FIRESTORE_PROJECT"))
                .ok_or("DMA_FILM_DISPATCH=gce needs DMA_FILM_GCE_PROJECT (Bible 13:14:7n)")?,
            zones: var("DMA_FILM_GCE_ZONES")
                .unwrap_or_else(|| "us-central1-a us-central1-b us-central1-c us-central1-f".into())
                .split([' ', ',', ';'])
                .filter(|z| !z.is_empty())
                .map(String::from)
                .collect(),
            boot_image: var("DMA_FILM_GCE_BOOT_IMAGE")
                .unwrap_or_else(|| default_boot_image(&machine).into()),
            machine,
            image: need("DMA_FILM_IMAGE")?,
            disk_type: var("DMA_FILM_GCE_DISK_TYPE").unwrap_or_else(|| "hyperdisk-balanced".into()),
            disk_gb: var("DMA_FILM_GCE_DISK_GB")
                .and_then(|v| v.parse().ok())
                .unwrap_or(10),
            service_account: need("DMA_FILM_GCE_SERVICE_ACCOUNT")?,
            server_url: need("DMA_FILM_SERVER_URL")?,
            secret: var("DMA_FILM_ELEVENLABS_SECRET"),
            max_run_secs: var("DMA_FILM_GCE_MAX_RUN_SECS")
                .and_then(|v| v.parse().ok())
                .unwrap_or(crate::film::TICKET_HOURS as u64 * 3600),
            api: "https://compute.googleapis.com/compute/v1".into(),
        })
    }

    /// The region of the first zone (`us-central1-a` is in `us-central1`).
    fn region(zone: &str) -> &str {
        zone.rsplit_once('-').map_or(zone, |(r, _)| r)
    }

    /// The instance Compute Engine is asked to make (13:14:7n). The ticket goes only into its metadata.
    pub fn instance(
        &self,
        name: &str,
        zone: &str,
        kind: &str,
        date_id: DateId,
        ticket: &str,
        spot: bool,
    ) -> Value {
        let mut md = vec![
            json!({"key": "startup-script", "value": STARTUP_SCRIPT}),
            json!({"key": "dma-film-ticket", "value": ticket}),
            json!({"key": "dma-film-kind", "value": kind}),
            json!({"key": "dma-server-url", "value": self.server_url}),
            json!({"key": "dma-film-image", "value": self.image}),
            json!({"key": "google-logging-enabled", "value": "true"}),
            json!({"key": "enable-oslogin", "value": "true"}),
            json!({"key": "block-project-ssh-keys", "value": "true"}),
        ];
        if let Some(s) = &self.secret {
            md.push(json!({"key": "dma-film-secret", "value": s}));
        }
        json!({
            "name": name,
            "machineType": format!("zones/{zone}/machineTypes/{}", self.machine),
            "labels": {LABEL: LABEL_VALUE, "dma-kind": kind, "dma-date": date_id.to_string()},
            "tags": {"items": ["dma-film"]},
            "disks": [{
                "boot": true,
                "autoDelete": true,
                "initializeParams": {
                    "sourceImage": self.boot_image,
                    "diskSizeGb": self.disk_gb.to_string(),
                    "diskType": format!("zones/{zone}/diskTypes/{}", self.disk_type),
                },
            }],
            "networkInterfaces": [{
                "subnetwork": format!("regions/{}/subnetworks/default", Self::region(zone)),
                "accessConfigs": [{"type": "ONE_TO_ONE_NAT", "name": "External NAT"}],
            }],
            "serviceAccounts": [{
                "email": self.service_account,
                "scopes": ["https://www.googleapis.com/auth/cloud-platform"],
            }],
            "scheduling": {
                "provisioningModel": if spot { "SPOT" } else { "STANDARD" },
                "instanceTerminationAction": "DELETE",
                "maxRunDuration": {"seconds": self.max_run_secs.to_string()},
                "automaticRestart": false,
                "onHostMaintenance": "TERMINATE",
            },
            "shieldedInstanceConfig": {"enableSecureBoot": true, "enableVtpm": true, "enableIntegrityMonitoring": true},
            "metadata": {"items": md},
        })
    }
}

/// A VM's name: `dma-film-<kind>-<first 8 of the date id>-<6 random hex>`.
pub fn vm_name(kind: &str, date_id: DateId) -> String {
    let id: String = date_id
        .to_string()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let r = crate::security::random_token("");
    format!(
        "{NAME_PREFIX}{kind}-{}-{}",
        id.to_ascii_lowercase(),
        &r[..6]
    )
}

/// `gce`: a VM a try (13:14:7m, 13:14:7n).
pub struct Gce {
    pub config: GceConfig,
    token: MetadataToken,
    /// A test's token in place of the metadata server's.
    static_token: Option<String>,
}
impl Gce {
    pub fn new(config: GceConfig) -> Self {
        Self {
            config,
            token: MetadataToken::default(),
            static_token: None,
        }
    }
    /// For tests: a fixed bearer token.
    pub fn with_token(mut self, t: &str) -> Self {
        self.static_token = Some(t.into());
        self
    }
    async fn bearer(&self) -> Result<String> {
        match &self.static_token {
            Some(t) => Ok(t.clone()),
            None => self.token.get().await,
        }
    }
    fn zone_url(&self, zone: &str) -> String {
        format!(
            "{}/projects/{}/zones/{zone}",
            self.config.api, self.config.project
        )
    }

    /// Makes one VM; `Err` says why Compute Engine would not.
    async fn create(
        &self,
        zone: &str,
        kind: &str,
        date_id: DateId,
        ticket: &str,
        spot: bool,
    ) -> std::result::Result<String, Refusal> {
        let name = vm_name(kind, date_id);
        let body = self
            .config
            .instance(&name, zone, kind, date_id, ticket, spot);
        let tok = self.bearer().await.map_err(|_| Refusal::Unavailable)?;
        let c = self.token.client();
        let r = c
            .post(format!("{}/instances", self.zone_url(zone)))
            .bearer_auth(&tok)
            .json(&body)
            .send()
            .await
            .map_err(|_| Refusal::Unavailable)?;
        let status = r.status();
        // The answer never holds the metadata, so it may be logged; the request is never logged.
        let text = r.text().await.unwrap_or_default();
        if !status.is_success() {
            let why = match classify(&text) {
                Refusal::Other if status.is_server_error() => Refusal::Unavailable,
                why => why,
            };
            tracing::warn!(%date_id, zone, spot, %status, ?why, error = %first_message(&text), "no film VM");
            return Err(why);
        }
        let op: Value = serde_json::from_str(&text).unwrap_or_default();
        let Some(op_name) = op["name"].as_str().map(String::from) else {
            return Ok(name);
        };
        // Stock-outs come back on the operation, so wait for it (a few seconds), but not past CREATE_WAIT.
        let until = std::time::Instant::now() + CREATE_WAIT;
        let mut op = op;
        while op["status"].as_str() != Some("DONE") && std::time::Instant::now() < until {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let r = c
                .get(format!("{}/operations/{op_name}", self.zone_url(zone)))
                .bearer_auth(&tok)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await;
            if let Ok(r) = r
                && r.status().is_success()
            {
                op = r.json().await.unwrap_or_default();
            }
        }
        if let Some(errs) = op.get("error") {
            let text = errs.to_string();
            let why = classify(&text);
            tracing::warn!(%date_id, zone, spot, ?why, error = %first_message(&text), "no film VM");
            return Err(why);
        }
        Ok(name)
    }

    /// Every film VM in the configured zones: (zone, name, status, created, date label).
    async fn list(&self) -> Result<Vec<(String, String, String, DateTime<Utc>, Option<String>)>> {
        let tok = self.bearer().await?;
        let mut out = vec![];
        for zone in &self.config.zones {
            let r = self
                .token
                .client()
                .get(format!("{}/instances", self.zone_url(zone)))
                .query(&[("filter", format!("labels.{LABEL}={LABEL_VALUE}"))])
                .bearer_auth(&tok)
                .send()
                .await
                .map_err(|_| ApiError::unavailable("film VMs could not be listed"))?;
            if !r.status().is_success() {
                tracing::warn!(zone, status = %r.status(), "film VMs could not be listed");
                continue;
            }
            let v: Value = r.json().await.unwrap_or_default();
            for i in v["items"].as_array().into_iter().flatten() {
                let (Some(name), Some(created)) =
                    (i["name"].as_str(), i["creationTimestamp"].as_str())
                else {
                    continue;
                };
                if !name.starts_with(NAME_PREFIX) {
                    continue;
                }
                let Ok(created) = DateTime::parse_from_rfc3339(created) else {
                    continue;
                };
                out.push((
                    zone.clone(),
                    name.to_string(),
                    i["status"].as_str().unwrap_or_default().to_string(),
                    created.with_timezone(&Utc),
                    i["labels"]["dma-date"].as_str().map(String::from),
                ));
            }
        }
        Ok(out)
    }

    async fn delete(&self, zone: &str, name: &str) -> bool {
        let Ok(tok) = self.bearer().await else {
            return false;
        };
        let r = self
            .token
            .client()
            .delete(format!("{}/instances/{name}", self.zone_url(zone)))
            .bearer_auth(tok)
            .send()
            .await;
        matches!(r, Ok(r) if r.status().is_success() || r.status() == reqwest::StatusCode::NOT_FOUND)
    }
}

/// Whether a film VM should be gone (13:14:7n): stopped (its try ended and it could not delete itself), past its
/// longest run, or its date's film job over and the VM older than a few minutes.
pub fn orphaned(
    status: &str,
    created: DateTime<Utc>,
    job: Option<FilmStatus>,
    max_run_secs: u64,
    now: DateTime<Utc>,
) -> bool {
    let age = now - created;
    matches!(status, "TERMINATED" | "STOPPED" | "SUSPENDED")
        || age > Duration::seconds(max_run_secs as i64) + Duration::minutes(ENDED_GRACE_MINUTES)
        || (age > Duration::minutes(ENDED_GRACE_MINUTES)
            && !matches!(job, Some(FilmStatus::Queued | FilmStatus::Running)))
}

fn first_message(text: &str) -> String {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    let m = v["error"]["message"]
        .as_str()
        .or_else(|| v["errors"][0]["message"].as_str())
        .unwrap_or(text);
    m.chars().take(300).collect()
}

#[async_trait::async_trait]
impl Dispatch for Gce {
    fn name(&self) -> &str {
        "gce"
    }
    async fn start(&self, kind: &str, date_id: DateId, ticket: &str) -> Result<()> {
        let models: &[bool] = if spot_first(kind) {
            &[true, false]
        } else {
            &[false]
        };
        let mut quota = false;
        let mut down = false;
        'models: for &spot in models {
            for zone in &self.config.zones {
                match self.create(zone, kind, date_id, ticket, spot).await {
                    Ok(name) => {
                        tracing::info!(%date_id, kind, zone, spot, vm = %name, "film VM made");
                        return Ok(());
                    }
                    Err(Refusal::Stockout) => continue,
                    Err(Refusal::Quota) => {
                        quota = true;
                        break 'models;
                    }
                    Err(Refusal::Unavailable) => {
                        down = true;
                        break 'models;
                    }
                    Err(Refusal::Other) => {
                        return Err(ApiError(
                            StatusCode::BAD_GATEWAY,
                            "film VM could not be made".into(),
                        ));
                    }
                }
            }
        }
        // No VM: a 503, so a chain tries its next dispatcher, or the job stays queued for the sweep to retry.
        Err(ApiError::unavailable(if quota {
            "no film VM quota"
        } else if down {
            "Compute Engine unavailable"
        } else {
            "no film VM in stock"
        }))
    }

    async fn sweep(&self, s: &AppState, now: DateTime<Utc>) -> usize {
        let Ok(vms) = self.list().await else { return 0 };
        let mut deleted = 0;
        for (zone, name, status, created, date) in vms {
            let job = match date.as_deref().and_then(|d| d.parse().ok()) {
                Some(id) => crate::film::load(&*s.store, DateId(id))
                    .await
                    .ok()
                    .flatten()
                    .map(|j| j.status),
                None => None,
            };
            if orphaned(&status, created, job, self.config.max_run_secs, now)
                && self.delete(&zone, &name).await
            {
                tracing::warn!(vm = %name, zone, status, "deleted a film VM that outlived its try");
                deleted += 1;
            }
        }
        deleted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::{Chain, Poll, dispatch_from_env, falls_through};
    use axum::{Router, extract::State as AxState, routing::any};
    use std::sync::Mutex as StdMutex;

    fn config(api: String) -> GceConfig {
        GceConfig {
            project: "p".into(),
            zones: vec!["us-central1-a".into(), "us-central1-b".into()],
            machine: "c4a-highcpu-16".into(),
            image: "us-central1-docker.pkg.dev/p/dma/dma-film:t".into(),
            boot_image: default_boot_image("c4a-highcpu-16").into(),
            disk_type: "hyperdisk-balanced".into(),
            disk_gb: 10,
            service_account: "dma-film-vm@p.iam.gserviceaccount.com".into(),
            server_url: "https://server.example".into(),
            secret: Some("projects/p/secrets/k/versions/latest".into()),
            max_run_secs: 14400,
            api,
        }
    }
    fn date() -> DateId {
        DateId("6f1e2d3c-0000-4000-8000-000000000001".parse().unwrap())
    }

    /// A fake Compute Engine: answers each insert from `script` (zone, spot) -> outcome, and records the calls.
    #[derive(Default)]
    struct Fake {
        calls: StdMutex<Vec<(String, String, Value)>>,
        /// "ok", "stockout", "quota", "denied" by (zone suffix, spot).
        script: StdMutex<HashMap<(String, bool), &'static str>>,
        instances: StdMutex<Vec<Value>>,
        deleted: StdMutex<Vec<String>>,
    }
    async fn fake(
        AxState(f): AxState<Arc<Fake>>,
        req: axum::extract::Request,
    ) -> axum::response::Response {
        let (parts, body) = req.into_parts();
        let path = parts.uri.path().to_string();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap_or_default();
        f.calls
            .lock()
            .unwrap()
            .push((parts.method.to_string(), path.clone(), v.clone()));
        let zone = path
            .split("/zones/")
            .nth(1)
            .and_then(|r| r.split('/').next())
            .unwrap_or_default()
            .to_string();
        if parts.method == axum::http::Method::POST && path.ends_with("/instances") {
            let spot = v["scheduling"]["provisioningModel"] == "SPOT";
            let outcome = f
                .script
                .lock()
                .unwrap()
                .get(&(zone, spot))
                .copied()
                .unwrap_or("ok");
            return match outcome {
                "quota" => (StatusCode::FORBIDDEN, Json(json!({"error": {"code": 403, "message": "Quota 'C4A_CPUS' exceeded.  Limit: 24.0 in region us-central1.", "errors": [{"reason": "quotaExceeded"}]}}))).into_response(),
                "denied" => (StatusCode::FORBIDDEN, Json(json!({"error": {"code": 403, "message": "Required 'compute.instances.create' permission"}}))).into_response(),
                "stockout" => Json(json!({"name": "op-1", "status": "DONE", "error": {"errors": [{"code": "ZONE_RESOURCE_POOL_EXHAUSTED", "message": "The zone does not have enough resources available to fulfill the request."}]}})).into_response(),
                _ => Json(json!({"name": "op-1", "status": "RUNNING"})).into_response(),
            };
        }
        if parts.method == axum::http::Method::GET && path.contains("/operations/") {
            return Json(json!({"name": "op-1", "status": "DONE"})).into_response();
        }
        if parts.method == axum::http::Method::GET && path.ends_with("/instances") {
            let items: Vec<Value> = if zone == "us-central1-a" {
                f.instances.lock().unwrap().clone()
            } else {
                vec![]
            };
            return Json(json!({"items": items})).into_response();
        }
        if parts.method == axum::http::Method::DELETE {
            f.deleted
                .lock()
                .unwrap()
                .push(path.rsplit('/').next().unwrap().to_string());
            return Json(json!({"name": "op-2"})).into_response();
        }
        StatusCode::NOT_FOUND.into_response()
    }
    async fn serve() -> (Arc<Fake>, String) {
        let f = Arc::new(Fake::default());
        let app = Router::new().fallback(any(fake)).with_state(f.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (f, format!("http://{addr}/compute/v1"))
    }
    fn inserts(f: &Fake) -> Vec<(String, bool)> {
        f.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "POST" && p.ends_with("/instances"))
            .map(|(_, p, v)| {
                let zone = p
                    .split("/zones/")
                    .nth(1)
                    .unwrap()
                    .split('/')
                    .next()
                    .unwrap()
                    .to_string();
                (zone, v["scheduling"]["provisioningModel"] == "SPOT")
            })
            .collect()
    }

    #[test]
    fn the_instance_is_a_spot_or_on_demand_arm_vm_that_deletes_itself_and_holds_the_ticket_only_in_metadata()
     {
        let c = config("x".into());
        let v = c.instance(
            "dma-film-whole-6f1e2d3c-abcdef",
            "us-central1-a",
            "whole",
            date(),
            "ft_secret",
            true,
        );
        assert_eq!(
            v["machineType"],
            "zones/us-central1-a/machineTypes/c4a-highcpu-16"
        );
        assert_eq!(v["scheduling"]["provisioningModel"], "SPOT");
        assert_eq!(v["scheduling"]["instanceTerminationAction"], "DELETE");
        assert_eq!(v["scheduling"]["maxRunDuration"]["seconds"], "14400");
        assert_eq!(
            v["disks"][0]["initializeParams"]["sourceImage"],
            "projects/cos-cloud/global/images/family/cos-arm64-stable"
        );
        assert_eq!(
            v["networkInterfaces"][0]["subnetwork"],
            "regions/us-central1/subnetworks/default"
        );
        assert_eq!(v["tags"]["items"][0], "dma-film");
        assert_eq!(v["labels"]["dma-film"], "worker");
        assert_eq!(
            v["serviceAccounts"][0]["email"],
            "dma-film-vm@p.iam.gserviceaccount.com"
        );
        let md = v["metadata"]["items"].as_array().unwrap();
        let get = |k: &str| {
            md.iter()
                .find(|i| i["key"] == k)
                .map(|i| i["value"].clone())
        };
        assert_eq!(get("dma-film-ticket").unwrap(), "ft_secret");
        assert_eq!(get("startup-script").unwrap(), STARTUP_SCRIPT);
        let mut without = v.clone();
        without["metadata"] = Value::Null;
        assert!(
            !without.to_string().contains("ft_secret"),
            "the ticket is only in the metadata"
        );
        let od = c.instance("n", "us-central1-b", "stay", date(), "t", false);
        assert_eq!(od["scheduling"]["provisioningModel"], "STANDARD");
        assert_eq!(
            default_boot_image("c4d-highcpu-16"),
            "projects/cos-cloud/global/images/family/cos-stable"
        );
        let n = vm_name("stretch", date());
        assert!(
            n.starts_with("dma-film-stretch-6f1e2d3c-") && n.len() <= 63,
            "{n}"
        );
        assert!(STARTUP_SCRIPT.contains("trap bye EXIT") && !STARTUP_SCRIPT.contains("set -x"));
    }

    #[test]
    fn refusals_are_told_apart() {
        assert_eq!(classify("Quota 'C4A_CPUS' exceeded"), Refusal::Quota);
        assert_eq!(
            classify(r#"{"code":"ZONE_RESOURCE_POOL_EXHAUSTED"}"#),
            Refusal::Stockout
        );
        assert_eq!(
            classify("The zone 'x' does not have enough resources available"),
            Refusal::Stockout
        );
        assert_eq!(
            classify("Required 'compute.instances.create' permission"),
            Refusal::Other
        );
    }

    #[test]
    fn a_vm_is_orphaned_once_stopped_too_old_or_its_job_over() {
        let now = Utc::now();
        let m = |mins| now - Duration::minutes(mins);
        assert!(!orphaned(
            "RUNNING",
            m(30),
            Some(FilmStatus::Running),
            14400,
            now
        ));
        assert!(!orphaned(
            "RUNNING",
            m(2),
            Some(FilmStatus::Done),
            14400,
            now
        ));
        assert!(orphaned(
            "RUNNING",
            m(11),
            Some(FilmStatus::Done),
            14400,
            now
        ));
        assert!(orphaned("RUNNING", m(11), None, 14400, now));
        assert!(orphaned(
            "TERMINATED",
            m(1),
            Some(FilmStatus::Running),
            14400,
            now
        ));
        assert!(orphaned(
            "RUNNING",
            m(251),
            Some(FilmStatus::Running),
            14400,
            now
        ));
    }

    #[tokio::test]
    async fn a_whole_date_tries_spot_in_every_zone_then_on_demand_and_a_stretch_never_spot() {
        let (f, api) = serve().await;
        for z in ["us-central1-a", "us-central1-b"] {
            f.script
                .lock()
                .unwrap()
                .insert((z.into(), true), "stockout");
        }
        let g = Gce::new(config(api)).with_token("tok");
        g.start("whole", date(), "ft_x").await.unwrap();
        assert_eq!(
            inserts(&f),
            vec![
                ("us-central1-a".into(), true),
                ("us-central1-b".into(), true),
                ("us-central1-a".into(), false)
            ]
        );
        f.calls.lock().unwrap().clear();
        g.start("stretch", date(), "ft_y").await.unwrap();
        assert_eq!(inserts(&f), vec![("us-central1-a".into(), false)]);
    }

    #[tokio::test]
    async fn quota_falls_through_and_a_refused_right_stops_the_chain() {
        let (f, api) = serve().await;
        f.script
            .lock()
            .unwrap()
            .insert(("us-central1-a".into(), false), "quota");
        let g = Gce::new(config(api.clone())).with_token("tok");
        let e = g.start("stay", date(), "ft_x").await.unwrap_err();
        assert!(falls_through(&e), "{e:?}");
        assert_eq!(
            inserts(&f).len(),
            1,
            "quota is regional: no other zone is tried"
        );

        // In a chain, the next dispatcher runs the try.
        let next = Arc::new(Recorder::default());
        let chain = Chain {
            links: vec![
                Arc::new(Gce::new(config(api.clone())).with_token("tok")),
                next.clone(),
            ],
        };
        chain.start("stay", date(), "ft_x").await.unwrap();
        assert_eq!(next.0.lock().unwrap().len(), 1);

        let (f2, api2) = serve().await;
        f2.script
            .lock()
            .unwrap()
            .insert(("us-central1-a".into(), false), "denied");
        let next = Arc::new(Recorder::default());
        let chain = Chain {
            links: vec![
                Arc::new(Gce::new(config(api2)).with_token("tok")),
                next.clone(),
            ],
        };
        let e = chain.start("stay", date(), "ft_x").await.unwrap_err();
        assert!(!falls_through(&e));
        assert!(
            next.0.lock().unwrap().is_empty(),
            "a refused right is not covered up"
        );
    }

    #[tokio::test]
    async fn the_sweep_deletes_film_vms_that_outlived_their_try() {
        let (f, api) = serve().await;
        let old = (Utc::now() - Duration::minutes(30)).to_rfc3339();
        let new = Utc::now().to_rfc3339();
        *f.instances.lock().unwrap() = vec![
            json!({"name": "dma-film-whole-a-1", "status": "TERMINATED", "creationTimestamp": new}),
            json!({"name": "dma-film-whole-b-2", "status": "RUNNING", "creationTimestamp": old, "labels": {"dma-date": date().to_string()}}),
            json!({"name": "dma-film-whole-c-3", "status": "RUNNING", "creationTimestamp": new, "labels": {"dma-date": date().to_string()}}),
            json!({"name": "dma-ci-other", "status": "TERMINATED", "creationTimestamp": old}),
        ];
        let s = crate::testkit::fresh_state().await;
        let g = Gce::new(config(api)).with_token("tok");
        assert_eq!(g.sweep(&s, Utc::now()).await, 2);
        assert_eq!(
            *f.deleted.lock().unwrap(),
            vec!["dma-film-whole-a-1", "dma-film-whole-b-2"]
        );
        let listed = f
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _, _)| m == "GET")
            .count();
        assert_eq!(listed, 2, "one list a zone");
    }

    /// Records the tries it is asked to start.
    #[derive(Default)]
    struct Recorder(StdMutex<Vec<String>>, bool);
    #[async_trait::async_trait]
    impl Dispatch for Recorder {
        fn gpu(&self) -> bool {
            self.1
        }
        async fn start(&self, kind: &str, _d: DateId, _t: &str) -> Result<()> {
            self.0.lock().unwrap().push(kind.into());
            Ok(())
        }
    }

    /// Always unavailable.
    #[derive(Default)]
    struct Full(StdMutex<u32>);
    #[async_trait::async_trait]
    impl Dispatch for Full {
        async fn start(&self, _k: &str, _d: DateId, _t: &str) -> Result<()> {
            *self.0.lock().unwrap() += 1;
            Err(ApiError::unavailable("no capacity"))
        }
    }

    #[tokio::test]
    async fn a_chain_fails_only_when_every_link_falls_through() {
        let (a, b) = (Arc::new(Full::default()), Arc::new(Full::default()));
        let chain = Chain {
            links: vec![a.clone(), b.clone()],
        };
        let e = chain.start("whole", date(), "ft_x").await.unwrap_err();
        assert!(falls_through(&e));
        assert_eq!((*a.0.lock().unwrap(), *b.0.lock().unwrap()), (1, 1));
        let ok = Arc::new(Recorder::default());
        let chain = Chain {
            links: vec![a.clone(), ok.clone()],
        };
        chain.start("whole", date(), "ft_x").await.unwrap();
        assert_eq!(ok.0.lock().unwrap().len(), 1, "the second link ran the try");
    }

    #[test]
    fn a_chain_prefers_the_gpu_for_what_is_watched_and_the_cpu_for_whole_dates() {
        let cpu1: Arc<dyn Dispatch> = Arc::new(Recorder(Default::default(), false));
        let gpu1: Arc<dyn Dispatch> = Arc::new(Recorder(Default::default(), true));
        let cpu2: Arc<dyn Dispatch> = Arc::new(Recorder(Default::default(), false));
        let gpu2: Arc<dyn Dispatch> = Arc::new(Recorder(Default::default(), true));
        let c = Chain {
            links: vec![cpu1.clone(), gpu1.clone(), cpu2.clone(), gpu2.clone()],
        };
        let ptrs = |v: Vec<&Arc<dyn Dispatch>>| {
            v.into_iter()
                .map(|d| Arc::as_ptr(d) as *const u8)
                .collect::<Vec<_>>()
        };
        let p = |d: &Arc<dyn Dispatch>| Arc::as_ptr(d) as *const u8;
        assert_eq!(
            ptrs(c.order("stay")),
            vec![p(&gpu1), p(&gpu2), p(&cpu1), p(&cpu2)]
        );
        assert_eq!(
            ptrs(c.order("stretch")),
            vec![p(&gpu1), p(&gpu2), p(&cpu1), p(&cpu2)]
        );
        assert_eq!(
            ptrs(c.order("whole")),
            vec![p(&cpu1), p(&cpu2), p(&gpu1), p(&gpu2)]
        );
    }

    #[test]
    fn dispatch_is_read_as_a_chain() {
        assert!(!dispatch_from_env("").unwrap().starts());
        assert!(!dispatch_from_env("poll").unwrap().starts());
        assert!(dispatch_from_env("gce,poll").is_err());
        // 13:14:7q: `modal` is built and reads its own settings.
        assert!(
            dispatch_from_env("modal,gce")
                .err()
                .unwrap()
                .contains("DMA_FILM_MODAL_URL")
        );
        assert!(dispatch_from_env("nope").err().unwrap().contains("unknown"));
        let _ = Poll;
    }
}
