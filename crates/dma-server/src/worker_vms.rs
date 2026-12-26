// Implements 13:6:10, 13:6:10b, 1:3:12 — the worker-VM sweeper: lists every instance in the project and deletes a
// worker VM past its deadline or stopped for more than a few minutes, and any unmarked VM older than six hours; emails
// the operator when it had to delete one still running past its deadline. `deploy/vm.sh` (13:6:10a) makes the VMs.
use crate::*;

/// The label every `deploy/vm.sh` VM carries, with value `1`.
pub const LABEL: &str = "dma-worker-vm";
/// The deadline label: Unix seconds.
pub const DEADLINE: &str = "deadline";
/// A VM so labelled is never swept.
pub const KEEP: &str = "dma-keep";
/// How long a worker VM may sit stopped before it is deleted.
pub const STOPPED_GRACE_MINUTES: i64 = 10;
/// How old an unmarked VM may get.
pub const UNMARKED_HOURS: i64 = 6;

/// One instance, as the aggregated list gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Vm {
    pub zone: String,
    pub name: String,
    pub status: String,
    pub created: DateTime<Utc>,
    pub last_stop: Option<DateTime<Utc>>,
    pub labels: HashMap<String, String>,
}

/// Why a VM is deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A worker VM past its `deadline` label.
    PastDeadline,
    /// A worker VM stopped for more than `STOPPED_GRACE_MINUTES`.
    Stopped,
    /// No worker or film label, no deadline, no keep label, and older than `UNMARKED_HOURS`.
    Unmarked,
}
impl Why {
    pub fn text(self) -> &'static str {
        match self {
            Why::PastDeadline => "past its deadline",
            Why::Stopped => "stopped for more than 10 minutes",
            Why::Unmarked => "no worker label and older than 6 hours",
        }
    }
}

fn stopped(status: &str) -> bool {
    matches!(status, "TERMINATED" | "STOPPED" | "SUSPENDED")
}

/// What the sweep does with `vm` at `now` (13:6:10b); `None` leaves it.
pub fn verdict(vm: &Vm, now: DateTime<Utc>) -> Option<Why> {
    if vm.labels.contains_key(KEEP) || vm.labels.contains_key(crate::film_gce::LABEL) {
        return None;
    }
    let deadline = vm.labels.get(DEADLINE).and_then(|d| d.parse::<i64>().ok());
    let worker = vm.labels.get(LABEL).map(String::as_str) == Some("1");
    if worker && let Some(d) = deadline {
        if now.timestamp() > d {
            return Some(Why::PastDeadline);
        }
        let since = vm.last_stop.unwrap_or(vm.created);
        if stopped(&vm.status) && now - since > Duration::minutes(STOPPED_GRACE_MINUTES) {
            return Some(Why::Stopped);
        }
        return None;
    }
    (now - vm.created > Duration::hours(UNMARKED_HOURS)).then_some(Why::Unmarked)
}

/// The instances of an aggregated list page.
pub fn parse_page(v: &Value) -> Vec<Vm> {
    let mut out = vec![];
    for (scope, list) in v["items"].as_object().into_iter().flatten() {
        let zone = scope.strip_prefix("zones/").unwrap_or(scope).to_string();
        for i in list["instances"].as_array().into_iter().flatten() {
            let time = |k: &str| i[k].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&Utc));
            let (Some(name), Some(created)) = (i["name"].as_str(), time("creationTimestamp")) else { continue };
            let labels = i["labels"]
                .as_object()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect())
                .unwrap_or_default();
            out.push(Vm {
                zone: zone.clone(),
                name: name.to_string(),
                status: i["status"].as_str().unwrap_or_default().to_string(),
                created,
                last_stop: time("lastStopTimestamp"),
                labels,
            });
        }
    }
    out
}

/// Where the sweep reads and deletes.
pub struct Compute {
    pub api: String,
    pub project: String,
    pub client: reqwest::Client,
    pub token: String,
}
impl Compute {
    async fn list(&self) -> Result<Vec<Vm>> {
        let mut out = vec![];
        let mut page: Option<String> = None;
        loop {
            let mut q = vec![("returnPartialSuccess", "true".to_string()), ("maxResults", "500".to_string())];
            if let Some(p) = &page {
                q.push(("pageToken", p.clone()));
            }
            let r = self
                .client
                .get(format!("{}/projects/{}/aggregated/instances", self.api, self.project))
                .query(&q)
                .bearer_auth(&self.token)
                .send()
                .await
                .map_err(|e| ApiError::unavailable(format!("instances could not be listed: {e}")))?;
            if !r.status().is_success() {
                let st = r.status();
                let text: String = r.text().await.unwrap_or_default().chars().take(300).collect();
                return Err(ApiError::unavailable(format!("instances could not be listed: HTTP {st}: {text}")));
            }
            let v: Value = r.json().await.unwrap_or_default();
            out.extend(parse_page(&v));
            match v["nextPageToken"].as_str() {
                Some(t) if !t.is_empty() => page = Some(t.to_string()),
                _ => return Ok(out),
            }
        }
    }
    async fn delete(&self, vm: &Vm) -> std::result::Result<(), String> {
        let r = self
            .client
            .delete(format!("{}/projects/{}/zones/{}/instances/{}", self.api, self.project, vm.zone, vm.name))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if r.status().is_success() || r.status() == reqwest::StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(format!("HTTP {}", r.status()))
        }
    }
}

/// One sweep's outcome.
#[derive(Debug, Default)]
pub struct Swept {
    pub seen: usize,
    /// (vm, why, deleted or the error)
    pub acted: Vec<(Vm, Why, std::result::Result<(), String>)>,
}
impl Swept {
    /// The VMs deleted while still running past their deadline (the alert's subject).
    pub fn stuck(&self) -> Vec<&Vm> {
        self.acted
            .iter()
            .filter(|(vm, why, done)| *why == Why::PastDeadline && vm.status == "RUNNING" && done.is_ok())
            .map(|(vm, _, _)| vm)
            .collect()
    }
}

/// Lists, judges and (unless `dry_run`) deletes; logs every deletion (13:6:10b).
pub async fn sweep(c: &Compute, now: DateTime<Utc>, dry_run: bool) -> Result<Swept> {
    let vms = c.list().await?;
    let mut out = Swept { seen: vms.len(), acted: vec![] };
    for vm in vms {
        let Some(why) = verdict(&vm, now) else { continue };
        let done = if dry_run { Ok(()) } else { c.delete(&vm).await };
        match &done {
            Ok(()) if !dry_run => tracing::warn!(vm = %vm.name, zone = %vm.zone, status = %vm.status,
                owner = vm.labels.get("owner").map(String::as_str).unwrap_or(""), reason = why.text(), "deleted a worker VM"),
            Ok(()) => {}
            Err(e) => tracing::error!(vm = %vm.name, zone = %vm.zone, error = %e, "could not delete a worker VM"),
        }
        out.acted.push((vm, why, done));
    }
    Ok(out)
}

/// The `worker_vm_stuck` alert's text for the VMs deleted while still running past their deadline.
pub fn stuck_detail(stuck: &[&Vm], now: DateTime<Utc>) -> String {
    let mut t = String::from(
        "The worker-VM sweeper deleted VMs that were still running past their deadline. Compute Engine should have \
         deleted them at the deadline (deploy/vm.sh sets --max-run-duration); check how they were made (Bible 13:6:10).\n",
    );
    for vm in stuck {
        let over = vm.labels.get(DEADLINE).and_then(|d| d.parse::<i64>().ok()).map(|d| (now.timestamp() - d) / 60);
        t += &format!(
            "\n{} in {} (owner {}), {} minutes past its deadline, made {}",
            vm.name,
            vm.zone,
            vm.labels.get("owner").map(String::as_str).unwrap_or("unknown"),
            over.unwrap_or(0),
            vm.created.format("%Y-%m-%d %H:%M UTC")
        );
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::State as AxState, routing::any};
    use std::sync::Mutex as StdMutex;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-12T12:00:00Z").unwrap().with_timezone(&Utc)
    }
    fn vm(status: &str, age_min: i64, labels: &[(&str, &str)]) -> Vm {
        Vm {
            zone: "us-central1-a".into(),
            name: "x".into(),
            status: status.into(),
            created: now() - Duration::minutes(age_min),
            last_stop: None,
            labels: labels.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    #[test]
    fn verdicts() {
        let past = (now() - Duration::minutes(1)).timestamp().to_string();
        let future = (now() + Duration::hours(1)).timestamp().to_string();
        let w = |status, age, d: &str| vm(status, age, &[(LABEL, "1"), (DEADLINE, d), ("owner", "w14")]);
        assert_eq!(verdict(&w("RUNNING", 30, &future), now()), None);
        assert_eq!(verdict(&w("RUNNING", 200, &past), now()), Some(Why::PastDeadline));
        assert_eq!(verdict(&w("TERMINATED", 200, &past), now()), Some(Why::PastDeadline));
        // Stopped: by lastStopTimestamp when there is one, else by age.
        let mut v = w("TERMINATED", 60, &future);
        v.last_stop = Some(now() - Duration::minutes(5));
        assert_eq!(verdict(&v, now()), None);
        v.last_stop = Some(now() - Duration::minutes(11));
        assert_eq!(verdict(&v, now()), Some(Why::Stopped));
        assert_eq!(verdict(&w("STOPPED", 20, &future), now()), Some(Why::Stopped));
        assert_eq!(verdict(&w("SUSPENDED", 20, &future), now()), Some(Why::Stopped));
        assert_eq!(verdict(&w("STAGING", 20, &future), now()), None);
        // Unmarked: only once older than 6 hours, running or not.
        assert_eq!(verdict(&vm("RUNNING", 5 * 60, &[]), now()), None);
        assert_eq!(verdict(&vm("RUNNING", 6 * 60 + 1, &[]), now()), Some(Why::Unmarked));
        assert_eq!(verdict(&vm("TERMINATED", 7 * 60, &[("team", "x")]), now()), Some(Why::Unmarked));
        // A worker label without a usable deadline is unmarked.
        assert_eq!(verdict(&vm("RUNNING", 7 * 60, &[(LABEL, "1"), (DEADLINE, "soon")]), now()), Some(Why::Unmarked));
        // Film VMs have their own sweep (13:14:7n); dma-keep is never touched.
        assert_eq!(verdict(&vm("RUNNING", 48 * 60, &[(crate::film_gce::LABEL, "worker")]), now()), None);
        assert_eq!(verdict(&vm("TERMINATED", 48 * 60, &[(KEEP, "1")]), now()), None);
        assert_eq!(verdict(&vm("RUNNING", 48 * 60, &[(KEEP, "1"), (LABEL, "1"), (DEADLINE, &past)]), now()), None);
    }

    #[derive(Default)]
    struct Fake {
        pages: StdMutex<Vec<Value>>,
        deleted: StdMutex<Vec<String>>,
        auth: StdMutex<Vec<String>>,
    }
    async fn fake(AxState(f): AxState<Arc<Fake>>, req: axum::extract::Request) -> axum::response::Response {
        let path = req.uri().path().to_string();
        let query = req.uri().query().unwrap_or_default().to_string();
        f.auth.lock().unwrap().push(req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").into());
        if req.method() == axum::http::Method::GET && path.ends_with("/projects/p/aggregated/instances") {
            let page = if query.contains("pageToken=next") { 1 } else { 0 };
            return Json(f.pages.lock().unwrap()[page].clone()).into_response();
        }
        if req.method() == axum::http::Method::DELETE && path.contains("/projects/p/zones/") {
            let name = path.rsplit('/').next().unwrap().to_string();
            if name == "refuses" {
                return StatusCode::FORBIDDEN.into_response();
            }
            f.deleted.lock().unwrap().push(format!("{}/{}", path.split("/zones/").nth(1).unwrap().split('/').next().unwrap(), name));
            return Json(json!({"name": "op"})).into_response();
        }
        StatusCode::NOT_FOUND.into_response()
    }
    fn inst(name: &str, status: &str, created: DateTime<Utc>, labels: Value) -> Value {
        json!({"name": name, "status": status, "creationTimestamp": created.to_rfc3339(), "labels": labels})
    }

    /// 13:6:10b: across zones and pages, only the VMs the rules name are deleted; a refused delete is reported; the
    /// alert names only a VM deleted while running past its deadline.
    #[tokio::test]
    async fn the_sweep_deletes_what_the_rules_name_and_reports_the_stuck() {
        let f = Arc::new(Fake::default());
        let t = now();
        let past = (t - Duration::hours(1)).timestamp().to_string();
        let future = (t + Duration::hours(2)).timestamp().to_string();
        let worker = |d: &str| json!({(LABEL): "1", (DEADLINE): d, "owner": "worker-14"});
        *f.pages.lock().unwrap() = vec![
            json!({"items": {
                "zones/us-central1-a": {"instances": [
                    inst("dma-wvm-kit-parity", "RUNNING", t - Duration::hours(4), worker(&past)),
                    inst("dma-wvm-fresh", "RUNNING", t - Duration::minutes(5), worker(&future)),
                    inst("dma-film-whole-abc", "RUNNING", t - Duration::hours(9), json!({"dma-film": "worker"})),
                ]},
                "zones/us-central1-b": {"warning": {"code": "NO_RESULTS_ON_PAGE"}}
              }, "nextPageToken": "next"}),
            json!({"items": {
                "zones/us-central1-c": {"instances": [
                    json!({"name": "dma-wvm-done", "status": "TERMINATED", "creationTimestamp": (t - Duration::hours(1)).to_rfc3339(),
                           "lastStopTimestamp": (t - Duration::minutes(30)).to_rfc3339(), "labels": worker(&future)}),
                    inst("someones-box", "RUNNING", t - Duration::hours(30), json!({})),
                    inst("refuses", "RUNNING", t - Duration::hours(30), Value::Null),
                    inst("kept", "RUNNING", t - Duration::hours(30), json!({"dma-keep": "1"})),
                ]}
            }}),
        ];
        let app = Router::new().fallback(any(fake)).with_state(f.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let c = Compute { api: format!("http://{addr}/compute/v1"), project: "p".into(), client: reqwest::Client::new(), token: "tok".into() };

        // A dry run deletes nothing but says what it would.
        let dry = sweep(&c, t, true).await.unwrap();
        assert_eq!(dry.seen, 7);
        assert_eq!(dry.acted.len(), 4);
        assert!(f.deleted.lock().unwrap().is_empty());

        let s = sweep(&c, t, false).await.unwrap();
        let mut deleted = f.deleted.lock().unwrap().clone();
        deleted.sort();
        assert_eq!(deleted, vec!["us-central1-a/dma-wvm-kit-parity", "us-central1-c/dma-wvm-done", "us-central1-c/someones-box"]);
        let refused: Vec<_> = s.acted.iter().filter(|(_, _, d)| d.is_err()).map(|(v, _, _)| v.name.clone()).collect();
        assert_eq!(refused, vec!["refuses"]);
        let stuck: Vec<_> = s.stuck().iter().map(|v| v.name.clone()).collect();
        assert_eq!(stuck, vec!["dma-wvm-kit-parity"]);
        let text = stuck_detail(&s.stuck(), t);
        assert!(text.contains("dma-wvm-kit-parity in us-central1-a (owner worker-14), 60 minutes past its deadline"), "{text}");
        assert!(f.auth.lock().unwrap().iter().all(|a| a == "Bearer tok"));
    }
}
