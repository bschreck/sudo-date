// Implements 13:6:1b, 13:4:2e — videos, designs and kits in a private Cloud Storage bucket, through the JSON API with the
// service account token from the metadata server (Cloud Run).
use crate::*;
use tokio::sync::Mutex;

/// The service account's access token from the metadata server, cached until a minute before it expires.
pub struct MetadataToken {
    client: reqwest::Client,
    token: Mutex<Option<(String, std::time::Instant)>>,
}
impl Default for MetadataToken {
    fn default() -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .unwrap_or_default(),
            token: Mutex::new(None),
        }
    }
}
impl MetadataToken {
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }
    pub async fn get(&self) -> Result<String> {
        // 13:14:7i: a server run off Google Cloud (the film renderer's cloud test) is handed a token instead.
        if let Ok(tok) = std::env::var("DMA_GCP_ACCESS_TOKEN") {
            return Ok(tok);
        }
        let mut t = self.token.lock().await;
        if let Some((tok, until)) = t.as_ref()
            && std::time::Instant::now() < *until
        {
            return Ok(tok.clone());
        }
        let v: Value = self
            .client
            .get("http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token")
            .header("Metadata-Flavor", "Google")
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage credentials unavailable"))?
            .json()
            .await
            .map_err(|_| ApiError::unavailable("storage credentials unreadable"))?;
        let tok = v["access_token"]
            .as_str()
            .ok_or_else(|| ApiError::unavailable("storage credentials missing"))?
            .to_string();
        let secs = v["expires_in"].as_u64().unwrap_or(300).saturating_sub(60);
        *t = Some((
            tok.clone(),
            std::time::Instant::now() + std::time::Duration::from_secs(secs),
        ));
        Ok(tok)
    }
}

pub struct GcsStore {
    bucket: String,
    client: reqwest::Client,
    token: MetadataToken,
}
impl GcsStore {
    pub fn new(bucket: String) -> Self {
        let token = MetadataToken::default();
        Self {
            bucket,
            client: token.client().clone(),
            token,
        }
    }
    async fn token(&self) -> Result<String> {
        self.token.get().await
    }
    /// Every object name under `prefix` (none of them ending in `/`).
    async fn list_names(&self, prefix: &str) -> Result<Vec<String>> {
        let mut out = vec![];
        let mut page: Option<String> = None;
        loop {
            let mut q = vec![
                ("prefix", prefix.to_string()),
                ("fields", "items(name),nextPageToken".to_string()),
            ];
            if let Some(p) = &page {
                q.push(("pageToken", p.clone()));
            }
            let r = self
                .client
                .get(format!(
                    "https://storage.googleapis.com/storage/v1/b/{}/o",
                    self.bucket
                ))
                .query(&q)
                .bearer_auth(self.token().await?)
                .send()
                .await
                .map_err(|_| ApiError::unavailable("storage unavailable"))?;
            if !r.status().is_success() {
                return Err(ApiError::unavailable("storage list failed"));
            }
            let v: Value = r
                .json()
                .await
                .map_err(|_| ApiError::unavailable("storage list failed"))?;
            out.extend(
                v["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i["name"].as_str())
                    .filter(|n| !n.ends_with('/'))
                    .map(String::from),
            );
            match v["nextPageToken"].as_str() {
                Some(p) => page = Some(p.to_string()),
                None => return Ok(out),
            }
        }
    }
    fn name(object: &str) -> String {
        object
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect()
    }
}
#[async_trait::async_trait]
impl render_queue::VideoStore for GcsStore {
    /// The object and its generation (13:14:10u).
    async fn get_versioned(&self, object: &str) -> Result<Option<(Vec<u8>, String)>> {
        let url = format!(
            "https://storage.googleapis.com/storage/v1/b/{}/o/{}?alt=media",
            self.bucket,
            Self::name(object)
        );
        let r = self
            .client
            .get(url)
            .bearer_auth(self.token().await?)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !r.status().is_success() {
            return Err(ApiError::unavailable("storage read failed"));
        }
        let generation = r
            .headers()
            .get("x-goog-generation")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("0")
            .to_string();
        let b = r
            .bytes()
            .await
            .map_err(|_| ApiError::unavailable("storage read failed"))?
            .to_vec();
        Ok(Some((b, generation)))
    }
    /// Writes the object only over that generation (`ifGenerationMatch`; "0" only when there is none).
    async fn put_if(&self, object: &str, bytes: &[u8], version: &str) -> Result<bool> {
        if !version.bytes().all(|b| b.is_ascii_digit()) || version.is_empty() {
            return Err(ApiError::bad("not a generation"));
        }
        let url = format!(
            "https://storage.googleapis.com/upload/storage/v1/b/{}/o?uploadType=media&name={}&ifGenerationMatch={version}",
            self.bucket,
            Self::name(object)
        );
        let r = self
            .client
            .post(url)
            .bearer_auth(self.token().await?)
            .header("content-type", "application/x-ndjson")
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        match r.status() {
            st if st.is_success() => Ok(true),
            reqwest::StatusCode::PRECONDITION_FAILED => Ok(false),
            _ => Err(ApiError::unavailable("storage rejected the write")),
        }
    }
    async fn put(&self, object: &str, bytes: &[u8]) -> Result<()> {
        let url = format!(
            "https://storage.googleapis.com/upload/storage/v1/b/{}/o?uploadType=media&name={}",
            self.bucket,
            Self::name(object)
        );
        let r = self
            .client
            .post(url)
            .bearer_auth(self.token().await?)
            .header("content-type", "application/octet-stream")
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        if !r.status().is_success() {
            return Err(ApiError::unavailable("storage rejected the upload"));
        }
        Ok(())
    }
    async fn get(&self, object: &str) -> Result<Vec<u8>> {
        let url = format!(
            "https://storage.googleapis.com/storage/v1/b/{}/o/{}?alt=media",
            self.bucket,
            Self::name(object)
        );
        let r = self
            .client
            .get(url)
            .bearer_auth(self.token().await?)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(ApiError::forbidden());
        }
        if !r.status().is_success() {
            return Err(ApiError::unavailable("storage read failed"));
        }
        Ok(r.bytes()
            .await
            .map_err(|_| ApiError::unavailable("storage read failed"))?
            .to_vec())
    }
    /// A byte range read by the bucket itself (13:7:2g), so a video is never fetched whole for one range.
    async fn get_range(
        &self,
        object: &str,
        start: u64,
        end: Option<u64>,
    ) -> Result<(Vec<u8>, u64)> {
        let url = format!(
            "https://storage.googleapis.com/storage/v1/b/{}/o/{}?alt=media",
            self.bucket,
            Self::name(object)
        );
        let range = match end {
            Some(e) => format!("bytes={start}-{e}"),
            None => format!("bytes={start}-"),
        };
        let r = self
            .client
            .get(url)
            .bearer_auth(self.token().await?)
            .header("range", range)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        match r.status() {
            reqwest::StatusCode::NOT_FOUND => Err(ApiError::forbidden()),
            reqwest::StatusCode::RANGE_NOT_SATISFIABLE => {
                let total = r
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.rsplit('/').next())
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                Ok((vec![], total))
            }
            st if st == reqwest::StatusCode::PARTIAL_CONTENT => {
                let total = r
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.rsplit('/').next())
                    .and_then(|v| v.parse().ok());
                let bytes = r
                    .bytes()
                    .await
                    .map_err(|_| ApiError::unavailable("storage read failed"))?
                    .to_vec();
                let total = total.unwrap_or(start + bytes.len() as u64);
                Ok((bytes, total))
            }
            st if st.is_success() => {
                // the whole object: slice it here
                let all = r
                    .bytes()
                    .await
                    .map_err(|_| ApiError::unavailable("storage read failed"))?
                    .to_vec();
                let total = all.len() as u64;
                if start >= total {
                    return Ok((vec![], total));
                }
                let end = end.map_or(total - 1, |e| e.min(total - 1));
                Ok((all[start as usize..=end as usize].to_vec(), total))
            }
            _ => Err(ApiError::unavailable("storage read failed")),
        }
    }
    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        self.list_names(prefix).await
    }
    async fn delete(&self, object: &str) -> Result<()> {
        if object.ends_with('/') {
            // 13:4:2c: a name ending in `/` deletes every object under it (a render's checkpoints)
            for name in self.list_names(object).await? {
                Box::pin(self.delete(&name)).await?;
            }
            return Ok(());
        }
        let url = format!(
            "https://storage.googleapis.com/storage/v1/b/{}/o/{}",
            self.bucket,
            Self::name(object)
        );
        let r = self
            .client
            .delete(url)
            .bearer_auth(self.token().await?)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        if !r.status().is_success() && r.status() != reqwest::StatusCode::NOT_FOUND {
            return Err(ApiError::unavailable("storage delete failed"));
        }
        Ok(())
    }
    /// 13:4:2e: a resumable upload session opened with the server's own token; its URL alone lets the holder upload
    /// exactly `size` bytes of `object` for a week, so the worker needs no key and no bucket role.
    async fn start_upload(
        &self,
        object: &str,
        content_type: &str,
        size: u64,
    ) -> Result<Option<String>> {
        let url = format!(
            "https://storage.googleapis.com/upload/storage/v1/b/{}/o?uploadType=resumable&name={}",
            self.bucket,
            Self::name(object)
        );
        let r = self
            .client
            .post(url)
            .bearer_auth(self.token().await?)
            .header("x-upload-content-type", content_type)
            .header("x-upload-content-length", size.to_string())
            .header("content-type", "application/json; charset=UTF-8")
            .body("{}")
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        if !r.status().is_success() {
            tracing::warn!(status = %r.status(), "storage refused an upload session");
            return Err(ApiError::unavailable("storage refused the upload session"));
        }
        let session = r
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .filter(|l| l.starts_with("https://storage.googleapis.com/"))
            .ok_or_else(|| ApiError::unavailable("storage gave no upload session"))?;
        Ok(Some(session.to_string()))
    }
    async fn size(&self, object: &str) -> Result<Option<u64>> {
        let url = format!(
            "https://storage.googleapis.com/storage/v1/b/{}/o/{}?fields=size",
            self.bucket,
            Self::name(object)
        );
        let r = self
            .client
            .get(url)
            .bearer_auth(self.token().await?)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !r.status().is_success() {
            return Err(ApiError::unavailable("storage read failed"));
        }
        let v: Value = r
            .json()
            .await
            .map_err(|_| ApiError::unavailable("storage read failed"))?;
        // The JSON API gives `size` as a decimal string.
        Ok(v["size"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .or_else(|| v["size"].as_u64()))
    }
    async fn read_prefix(&self, object: &str, n: usize) -> Result<Vec<u8>> {
        let url = format!(
            "https://storage.googleapis.com/storage/v1/b/{}/o/{}?alt=media",
            self.bucket,
            Self::name(object)
        );
        let r = self
            .client
            .get(url)
            .bearer_auth(self.token().await?)
            .header(reqwest::header::RANGE, format!("bytes=0-{}", n.max(1) - 1))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(ApiError::forbidden());
        }
        if !r.status().is_success() {
            return Err(ApiError::unavailable("storage read failed"));
        }
        let mut b = r
            .bytes()
            .await
            .map_err(|_| ApiError::unavailable("storage read failed"))?
            .to_vec();
        b.truncate(n);
        Ok(b)
    }
    /// A rewrite inside the bucket: the bytes never pass through the server.
    async fn copy(&self, from: &str, to: &str) -> Result<()> {
        let mut token: Option<String> = None;
        for _ in 0..100 {
            let mut url = format!(
                "https://storage.googleapis.com/storage/v1/b/{b}/o/{}/rewriteTo/b/{b}/o/{}",
                Self::name(from),
                Self::name(to),
                b = self.bucket
            );
            if let Some(t) = &token {
                url.push_str(&format!("?rewriteToken={}", Self::name(t)));
            }
            let r = self
                .client
                .post(url)
                .bearer_auth(self.token().await?)
                .header("content-type", "application/json; charset=UTF-8")
                .body("{}")
                .send()
                .await
                .map_err(|_| ApiError::unavailable("storage unavailable"))?;
            if !r.status().is_success() {
                tracing::warn!(status = %r.status(), "storage refused a copy");
                return Err(ApiError::unavailable("storage copy failed"));
            }
            let v: Value = r
                .json()
                .await
                .map_err(|_| ApiError::unavailable("storage copy failed"))?;
            if v["done"].as_bool() == Some(true) {
                return Ok(());
            }
            token = v["rewriteToken"].as_str().map(String::from);
            if token.is_none() {
                return Err(ApiError::unavailable("storage copy failed"));
            }
        }
        Err(ApiError::unavailable("storage copy did not finish"))
    }
    /// 13:4:2e: streamed from the bucket, never held whole, so a long date's video passes Cloud Run's 32 MiB cap on
    /// buffered responses.
    async fn stream(&self, object: &str) -> Result<axum::body::Body> {
        let url = format!(
            "https://storage.googleapis.com/storage/v1/b/{}/o/{}?alt=media",
            self.bucket,
            Self::name(object)
        );
        // No overall timeout: a long video to a slow viewer takes as long as it takes.
        let r = reqwest::Client::new()
            .get(url)
            .bearer_auth(self.token().await?)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("storage unavailable"))?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(ApiError::forbidden());
        }
        if !r.status().is_success() {
            return Err(ApiError::unavailable("storage read failed"));
        }
        Ok(axum::body::Body::from_stream(r.bytes_stream()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn object_names_are_fully_escaped() {
        assert_eq!(
            super::GcsStore::name("dates/a b/date.mp4"),
            "dates%2Fa%20b%2Fdate.mp4"
        );
    }
}
