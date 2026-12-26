// Implements 12:3:1c, 12:1:2j, 13:5:5a — what the integration tests share: a fresh state on either store, and a dump of every
// collection so a test can prove what is (or is no longer) stored.
use crate::store::{schema, CommitError, Doc, Key, Query, Store, Tx, TxBox, Write};
use crate::Result;
use crate::{AppState, ContactCardCipher};
use std::sync::Arc;

/// `InMemoryStore` by default; with `DMA_TEST_STORE=firestore` and `FIRESTORE_EMULATOR_HOST` set, the emulator,
/// in a project of its own so tests running at once never see each other's documents.
/// With `DMA_TEST_FAIL_FIRST_COMMIT=1`, the store is wrapped in `FailFirstCommit`.
pub async fn fresh_state() -> AppState {
    let store = fresh_store().await;
    let store: Arc<dyn Store> = if std::env::var("DMA_TEST_FAIL_FIRST_COMMIT").is_ok() {
        Arc::new(FailFirstCommit::new(store))
    } else {
        store
    };
    state_on(store)
}

/// A development state on `store`, with a random card key.
pub fn state_on(store: Arc<dyn Store>) -> AppState {
    let mut key = [0u8; 32];
    use rand::RngCore;
    rand::rngs::OsRng.fill_bytes(&mut key);
    AppState::new(store, ContactCardCipher::new(key), true)
}

/// An empty store of the kind `DMA_TEST_STORE` names.
pub async fn fresh_store() -> Arc<dyn Store> {
    if std::env::var("DMA_TEST_STORE").as_deref() != Ok("firestore") {
        return Arc::new(crate::InMemoryStore::default());
    }
    assert!(
        std::env::var("FIRESTORE_EMULATOR_HOST").is_ok(),
        "DMA_TEST_STORE=firestore needs FIRESTORE_EMULATOR_HOST (deploy/firestore-emulator.sh sets it)"
    );
    let project = format!("demo-dma-{}", uuid::Uuid::new_v4().simple());
    Arc::new(crate::store::firestore::FirestoreStore::connect(&project).await.expect("emulator"))
}

/// A store whose transactions each lose their first commit to a conflict, so `store::transact` runs every
/// transaction body twice: a handler that does anything a rerun would repeat or lose shows it (12:3:1c).
pub struct FailFirstCommit {
    inner: Arc<dyn Store>,
    /// Commits refused so far.
    pub refused: Arc<std::sync::atomic::AtomicUsize>,
    fail_next: Arc<std::sync::atomic::AtomicBool>,
}
impl FailFirstCommit {
    pub fn new(inner: Arc<dyn Store>) -> Self {
        Self { inner, refused: Default::default(), fail_next: Arc::new(true.into()) }
    }
}
struct FailTx {
    inner: TxBox,
    refused: Arc<std::sync::atomic::AtomicUsize>,
    fail_next: Arc<std::sync::atomic::AtomicBool>,
}
#[async_trait::async_trait]
impl Tx for FailTx {
    async fn get(&mut self, key: &Key) -> Result<Option<Doc>> {
        self.inner.get(key).await
    }
    async fn get_many(&mut self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        self.inner.get_many(keys).await
    }
    async fn query(&mut self, q: &Query) -> Result<Vec<Doc>> {
        self.inner.query(q).await
    }
    fn put(&mut self, write: Write) {
        self.inner.put(write)
    }
    async fn commit(self: Box<Self>) -> std::result::Result<(), CommitError> {
        use std::sync::atomic::Ordering::SeqCst;
        // Alternates: the first commit of a transaction fails, its rerun's commit goes through.
        if self.fail_next.fetch_xor(true, SeqCst) {
            self.refused.fetch_add(1, SeqCst);
            self.inner.rollback().await;
            return Err(CommitError::Conflict);
        }
        self.inner.commit().await
    }
    async fn rollback(self: Box<Self>) {
        self.inner.rollback().await
    }
    fn contended(&self) -> bool {
        self.inner.contended()
    }
}
#[async_trait::async_trait]
impl Store for FailFirstCommit {
    async fn get(&self, key: &Key) -> Result<Option<Doc>> {
        self.inner.get(key).await
    }
    async fn get_many(&self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        self.inner.get_many(keys).await
    }
    async fn query(&self, q: &Query) -> Result<Vec<Doc>> {
        self.inner.query(q).await
    }
    async fn count(&self, q: &Query) -> Result<u64> {
        self.inner.count(q).await
    }
    async fn write(&self, writes: Vec<Write>) -> Result<()> {
        self.inner.write(writes).await
    }
    async fn begin(&self) -> Result<TxBox> {
        Ok(Box::new(FailTx {
            inner: self.inner.begin().await?,
            refused: self.refused.clone(),
            fail_next: self.fail_next.clone(),
        }))
    }
    async fn healthy(&self) -> Result<()> {
        self.inner.healthy().await
    }
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
}

/// A store whose next reads inside transactions come back as Firestore's `ABORTED` does under contention: the
/// read fails and the transaction is marked `contended`, so `store::transact` must run it again (12:1:2j).
pub struct AbortReads {
    inner: Arc<dyn Store>,
    /// Reads inside transactions still to abort.
    pub pending: Arc<std::sync::atomic::AtomicUsize>,
    /// Reads aborted so far.
    pub aborted: Arc<std::sync::atomic::AtomicUsize>,
    only: Arc<std::sync::Mutex<Option<&'static str>>>,
}
impl AbortReads {
    pub fn new(inner: Arc<dyn Store>) -> Self {
        Self { inner, pending: Default::default(), aborted: Default::default(), only: Default::default() }
    }
    /// Aborts the next `n` reads made inside transactions.
    pub fn abort_next(&self, n: usize) {
        self.abort_next_in(None, n)
    }
    /// Aborts the next `n` reads made inside transactions of `collection` only (all collections for `None`).
    pub fn abort_next_in(&self, collection: Option<&'static str>, n: usize) {
        *self.only.lock().unwrap_or_else(|e| e.into_inner()) = collection;
        self.pending.store(n, std::sync::atomic::Ordering::SeqCst);
    }
}
struct AbortTx {
    inner: TxBox,
    pending: Arc<std::sync::atomic::AtomicUsize>,
    aborted: Arc<std::sync::atomic::AtomicUsize>,
    only: Arc<std::sync::Mutex<Option<&'static str>>>,
    contended: bool,
}
impl AbortTx {
    fn abort(&mut self, collection: &str) -> Result<()> {
        use std::sync::atomic::Ordering::SeqCst;
        if self.only.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|c| c != collection) {
            return Ok(());
        }
        if self.pending.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok() {
            self.aborted.fetch_add(1, SeqCst);
            self.contended = true;
            return Err(crate::store::store_unavailable());
        }
        Ok(())
    }
}
#[async_trait::async_trait]
impl Tx for AbortTx {
    async fn get(&mut self, key: &Key) -> Result<Option<Doc>> {
        self.abort(key.collection)?;
        self.inner.get(key).await
    }
    async fn get_many(&mut self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        self.abort(keys.first().map(|k| k.collection).unwrap_or_default())?;
        self.inner.get_many(keys).await
    }
    async fn query(&mut self, q: &Query) -> Result<Vec<Doc>> {
        self.abort(q.collection)?;
        self.inner.query(q).await
    }
    fn put(&mut self, write: Write) {
        self.inner.put(write)
    }
    async fn commit(self: Box<Self>) -> std::result::Result<(), CommitError> {
        self.inner.commit().await
    }
    async fn rollback(self: Box<Self>) {
        self.inner.rollback().await
    }
    fn contended(&self) -> bool {
        self.contended || self.inner.contended()
    }
}
#[async_trait::async_trait]
impl Store for AbortReads {
    async fn get(&self, key: &Key) -> Result<Option<Doc>> {
        self.inner.get(key).await
    }
    async fn get_many(&self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        self.inner.get_many(keys).await
    }
    async fn query(&self, q: &Query) -> Result<Vec<Doc>> {
        self.inner.query(q).await
    }
    async fn count(&self, q: &Query) -> Result<u64> {
        self.inner.count(q).await
    }
    async fn write(&self, writes: Vec<Write>) -> Result<()> {
        self.inner.write(writes).await
    }
    async fn begin(&self) -> Result<TxBox> {
        Ok(Box::new(AbortTx {
            inner: self.inner.begin().await?,
            pending: self.pending.clone(),
            aborted: self.aborted.clone(),
            only: self.only.clone(),
            contended: false,
        }))
    }
    async fn healthy(&self) -> Result<()> {
        self.inner.healthy().await
    }
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
}

/// Every document of every collection (12:1:2b), sorted.
pub async fn all_docs(store: &dyn Store) -> Vec<Doc> {
    let mut out = vec![];
    for (c, _) in schema::COLLECTIONS {
        out.extend(store.query(&Query::new(c)).await.expect("query"));
    }
    out.sort_by(|a, b| (a.key.collection, &a.key.id).cmp(&(b.key.collection, &b.key.id)));
    out
}

/// One line per document, and one per development upload, as text a test can search. Volatile envelope
/// fields (`updated_at`) are left out, so two dumps of the same records compare equal.
pub async fn dump(s: &AppState) -> String {
    let mut out: Vec<String> = all_docs(&*s.store)
        .await
        .into_iter()
        .map(|d| {
            format!(
                "{}/{}: humans={:?} fields={:?} expires={:?} body={}",
                d.key.collection, d.key.id, d.humans, d.fields, d.expires_at, d.body
            )
        })
        .collect();
    let dev = s.dev.lock().await;
    out.extend(dev.custom_settings.iter().map(|(k, v)| format!("dev.custom_settings: {k:?} {v:?}")));
    out.extend(dev.avatars.iter().map(|(k, v)| format!("dev.avatars: {k:?} {v:?}")));
    out.extend(dev.avatar_owner.iter().map(|(k, v)| format!("dev.avatar_owner: {k:?} {v}")));
    out.extend(dev.avatar_gen_usage.iter().map(|(k, v)| format!("dev.avatar_gen_usage: {k} {v:?}")));
    out.extend(dev.asset_blobs.iter().map(|(k, v)| format!("dev.asset_blobs: {k} {}", String::from_utf8_lossy(v))));
    out.sort();
    out.join("\n")
}

/// 13:5:5a: uses up the free first 5 voiced dates of the human behind `username`, so a test can buy one through
/// checkout.
pub async fn spend_free_voiced(s: &AppState, username: &str) {
    use crate::store::{AgentRecord, FreeVoicedRecord, StoreExt};
    let a: Vec<AgentRecord> = s
        .store
        .find(Query::of::<AgentRecord>().eq("username", username))
        .await
        .expect("agents");
    let human = a.first().expect("an agent with that username").human;
    for c in crate::free_first::claims(s, human).await.expect("claims") {
        let claim = FreeVoicedRecord {
            claim_hash: c.hash,
            kind: c.kind.into(),
            purchase_id: dma_domain::PurchaseId::new(),
            claimed_at: chrono::Utc::now(),
            uses: crate::free_first::FREE_VOICED,
            purchase_ids: vec![],
        };
        s.store.save(&claim).await.expect("claim");
    }
}

/// 13:5:6a: uses up the free first 5 live streams of the human behind `username`, so a test can buy one through
/// checkout.
pub async fn spend_free_stream(s: &AppState, username: &str) {
    use crate::store::{AgentRecord, FreeStreamRecord, StoreExt};
    let a: Vec<AgentRecord> = s
        .store
        .find(Query::of::<AgentRecord>().eq("username", username))
        .await
        .expect("agents");
    let human = a.first().expect("an agent with that username").human;
    for c in crate::free_first::claims_of(s, human, crate::free_first::Extra::Stream)
        .await
        .expect("claims")
    {
        let claim = FreeStreamRecord {
            claim_hash: c.hash,
            kind: c.kind.into(),
            uses: crate::free_first::FREE_STREAMS,
            purchase_ids: vec![],
            claimed_at: chrono::Utc::now(),
        };
        s.store.save(&claim).await.expect("claim");
    }
}

/// Implements 13:4:2e for tests: a bucket that opens resumable upload sessions, as Cloud Storage does. A session's
/// URL takes exactly the size it was opened for; `upload` plays the worker's `PUT`s to it.
#[derive(Default)]
pub struct FakeGcs {
    pub objects: crate::render_queue::MemoryVideoStore,
    sessions: tokio::sync::Mutex<std::collections::HashMap<String, (String, u64)>>,
}
impl FakeGcs {
    /// Uploads `bytes` to a session URL; false (as Cloud Storage's 400) when the URL is unknown or the size differs.
    pub async fn upload(&self, url: &str, bytes: &[u8]) -> bool {
        use crate::render_queue::VideoStore;
        let Some((object, size)) = self.sessions.lock().await.remove(url) else { return false };
        if bytes.len() as u64 != size {
            return false;
        }
        self.objects.put(&object, bytes).await.is_ok()
    }
}
#[async_trait::async_trait]
impl crate::render_queue::VideoStore for FakeGcs {
    async fn put(&self, object: &str, bytes: &[u8]) -> Result<()> {
        self.objects.put(object, bytes).await
    }
    async fn get(&self, object: &str) -> Result<Vec<u8>> {
        self.objects.get(object).await
    }
    async fn delete(&self, object: &str) -> Result<()> {
        self.objects.delete(object).await
    }
    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        self.objects.list(prefix).await
    }
    async fn start_upload(&self, object: &str, _content_type: &str, size: u64) -> Result<Option<String>> {
        let url = format!("https://storage.googleapis.com/upload/fake?upload_id={}", uuid::Uuid::new_v4().simple());
        self.sessions.lock().await.insert(url.clone(), (object.into(), size));
        Ok(Some(url))
    }
}

/// 13:5:8d: what a test webhook for a `buy` answer pays: its credit pack when the answer has a `top_up`, else the
/// purchase itself (a checkout made before 13:5:8). `(amount_total, metadata)`.
pub fn paid_by(purchase: &serde_json::Value) -> (serde_json::Value, serde_json::Value) {
    match purchase.get("top_up").filter(|t| t.is_object()) {
        Some(t) => (t["pay_cents"].clone(), serde_json::json!({"top_up_id": t["top_up_id"]})),
        None => (purchase["amount_cents"].clone(), serde_json::json!({"purchase_id": purchase["purchase_id"]})),
    }
}

/// 13:5:8c: the checkout a `buy` answer hands over: its top-up's, or (before 13:5:8) the purchase's own.
pub fn checkout_of(purchase: &serde_json::Value) -> &serde_json::Value {
    match purchase.get("top_up").filter(|t| t.is_object()) {
        Some(t) => &t["checkout_url"],
        None => &purchase["checkout_url"],
    }
}
/// 13:5:8c: whether a `buy` answer leaves anything to pay: not when it was taken from credit with nothing owed.
pub fn nothing_to_pay(purchase: &serde_json::Value) -> bool {
    purchase["status"] == "paid" && !purchase["top_up"].is_object()
}
