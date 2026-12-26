// Implements 12:1:2a, 12:1:2b, 12:1:2d, 12:1:2j — `FirestoreStore`: the production store. Everything the `firestore`
// crate touches is in this file; it reads and writes raw documents (the envelope of 12:1:2b) through the crate's
// gRPC client, so a later move to Google's SDK or to REST changes one file.
use super::*;
use ::firestore::gcloud_sdk::google::firestore::v1 as pb;
use ::firestore::gcloud_sdk::prost_types::Timestamp;
use ::firestore::gcloud_sdk::tonic::{Code, Status};
use pb::structured_query as sq;
use std::collections::HashMap;
use std::time::Duration;

/// Every call's deadline (12:1:2d).
const DEADLINE: Duration = Duration::from_secs(10);

type Client = pb::firestore_client::FirestoreClient<::firestore::gcloud_sdk::GoogleAuthMiddleware>;

pub struct FirestoreStore {
    db: ::firestore::FirestoreDb,
    database: String,
    documents: String,
}

impl FirestoreStore {
    /// Connects to `(default)` in `project`, or to the emulator when `FIRESTORE_EMULATOR_HOST` is set. Signs in
    /// with the metadata server on Cloud Run or application-default credentials on a laptop.
    pub async fn connect(project: &str) -> anyhow::Result<Self> {
        let db = ::firestore::FirestoreDb::with_options(::firestore::FirestoreDbOptions::new(project.to_string()))
            .await
            .map_err(|e| anyhow::anyhow!("firestore: {e}"))?;
        let database = db.get_database_path().clone();
        let documents = db.get_documents_path().clone();
        Ok(Self { db, database, documents })
    }
    fn client(&self) -> Client {
        self.db.client().get()
    }
    fn name(&self, k: &Key) -> String {
        format!("{}/{}/{}", self.documents, k.collection, k.id)
    }
    fn key_of(&self, name: &str) -> Option<Key> {
        let rest = name.strip_prefix(&self.documents)?.strip_prefix('/')?;
        let (c, id) = rest.split_once('/')?;
        let c = schema::COLLECTIONS.iter().find(|(x, _)| *x == c)?.0;
        Some(Key::new(c, id))
    }
}

fn ts(t: DateTime<Utc>) -> Timestamp {
    Timestamp { seconds: t.timestamp(), nanos: t.timestamp_subsec_nanos() as i32 }
}
fn from_ts(t: &Timestamp) -> DateTime<Utc> {
    DateTime::from_timestamp(t.seconds, t.nanos.max(0) as u32).unwrap_or_default()
}
fn value(f: &Field) -> pb::Value {
    use pb::value::ValueType as V;
    let v = match f {
        Field::Null => V::NullValue(0),
        Field::Bool(b) => V::BooleanValue(*b),
        Field::Int(i) => V::IntegerValue(*i),
        Field::Str(s) => V::StringValue(s.clone()),
        Field::Time(t) => V::TimestampValue(ts(*t)),
        Field::Strs(v) => V::ArrayValue(pb::ArrayValue {
            values: v.iter().map(|s| pb::Value { value_type: Some(V::StringValue(s.clone())) }).collect(),
        }),
    };
    pb::Value { value_type: Some(v) }
}
fn field(v: &pb::Value) -> Field {
    use pb::value::ValueType as V;
    match &v.value_type {
        Some(V::BooleanValue(b)) => Field::Bool(*b),
        Some(V::IntegerValue(i)) => Field::Int(*i),
        Some(V::StringValue(s)) => Field::Str(s.clone()),
        Some(V::TimestampValue(t)) => Field::Time(from_ts(t)),
        Some(V::ArrayValue(a)) => Field::Strs(
            a.values
                .iter()
                .filter_map(|x| match &x.value_type {
                    Some(V::StringValue(s)) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
        ),
        _ => Field::Null,
    }
}
impl FirestoreStore {
    fn encode(&self, d: &Doc) -> pb::Document {
        let mut fields: HashMap<String, pb::Value> =
            d.fields.iter().map(|(k, v)| (k.clone(), value(v))).collect();
        fields.insert("body".into(), value(&Field::Str(d.body.clone())));
        fields.insert("humans".into(), value(&Field::Strs(d.humans.clone())));
        fields.insert("updated_at".into(), value(&Field::Time(d.updated_at)));
        if let Some(e) = d.expires_at {
            fields.insert("expires_at".into(), value(&Field::Time(e)));
        }
        pb::Document { name: self.name(&d.key), fields, ..Default::default() }
    }
    fn decode(&self, d: &pb::Document) -> Result<Doc> {
        let key = self.key_of(&d.name).ok_or_else(store_unavailable)?;
        let mut fields = BTreeMap::new();
        let (mut body, mut humans, mut updated_at, mut expires_at) = (String::new(), vec![], Utc::now(), None);
        for (k, v) in &d.fields {
            match (k.as_str(), field(v)) {
                ("body", Field::Str(s)) => body = s,
                ("humans", Field::Strs(h)) => humans = h,
                ("updated_at", Field::Time(t)) => updated_at = t,
                ("expires_at", Field::Time(t)) => expires_at = Some(t),
                (_, f) => {
                    fields.insert(k.clone(), f);
                }
            }
        }
        Ok(Doc { key, fields, humans, body, updated_at, expires_at })
    }
    fn structured(&self, q: &Query) -> pb::StructuredQuery {
        let fref = |f: &str| Some(sq::FieldReference { field_path: f.to_string() });
        let filters: Vec<sq::Filter> = q
            .filters
            .iter()
            .map(|f| {
                use sq::field_filter::Operator as O;
                let op = match f.op {
                    Op::Eq => O::Equal,
                    Op::In => O::In,
                    Op::Contains => O::ArrayContains,
                    Op::Lt => O::LessThan,
                    Op::Le => O::LessThanOrEqual,
                    Op::Gt => O::GreaterThan,
                    Op::Ge => O::GreaterThanOrEqual,
                };
                sq::Filter {
                    filter_type: Some(sq::filter::FilterType::FieldFilter(sq::FieldFilter {
                        field: fref(f.field),
                        op: op as i32,
                        value: Some(value(&f.value)),
                    })),
                }
            })
            .collect();
        let r#where = match filters.len() {
            0 => None,
            1 => filters.into_iter().next(),
            _ => Some(sq::Filter {
                filter_type: Some(sq::filter::FilterType::CompositeFilter(sq::CompositeFilter {
                    op: sq::composite_filter::Operator::And as i32,
                    filters,
                })),
            }),
        };
        pb::StructuredQuery {
            from: vec![sq::CollectionSelector { collection_id: q.collection.to_string(), all_descendants: false }],
            r#where,
            order_by: q
                .order
                .map(|(f, d)| sq::Order {
                    field: fref(f),
                    direction: match d {
                        Dir::Asc => sq::Direction::Ascending,
                        Dir::Desc => sq::Direction::Descending,
                    } as i32,
                })
                .into_iter()
                .collect(),
            limit: q.limit.map(|n| n.min(i32::MAX as usize) as i32),
            ..Default::default()
        }
    }
    fn write(&self, w: &Write) -> pb::Write {
        match w {
            Write::Set(d) => pb::Write { operation: Some(pb::write::Operation::Update(self.encode(d))), ..Default::default() },
            Write::Create(d) => pb::Write {
                operation: Some(pb::write::Operation::Update(self.encode(d))),
                current_document: Some(pb::Precondition {
                    condition_type: Some(pb::precondition::ConditionType::Exists(false)),
                }),
                ..Default::default()
            },
            Write::Delete(k) => pb::Write { operation: Some(pb::write::Operation::Delete(self.name(k))), ..Default::default() },
        }
    }
}

fn failed(op: &str, s: &Status) -> ApiError {
    tracing::warn!(op, code = ?s.code(), "firestore call failed");
    if s.code() == Code::AlreadyExists || s.code() == Code::FailedPrecondition && s.message().contains("exists") {
        return already_exists();
    }
    store_unavailable()
}
/// Which failures of a call are tried again (12:1:2j).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Retry {
    /// Never: a transaction's own reads (the transaction is rerun instead) and its commit.
    Never,
    /// Only `ABORTED`, which promises nothing was applied: a blind write that is not idempotent.
    Aborted,
    /// `ABORTED`, `UNAVAILABLE` and timeouts: reads, `begin`, and blind writes that give the same result twice.
    Transient,
}
/// Tries a retried call gets in all (12:1:2j).
const CALL_ATTEMPTS: u32 = 4;
/// Contention or a passing outage: what 12:1:2j retries.
fn transient(code: Code) -> bool {
    matches!(code, Code::Aborted | Code::Unavailable | Code::DeadlineExceeded)
}
/// A read on its own is retried; a read in a transaction is not, the transaction is (12:1:2j).
fn read_retry(tx: Option<&[u8]>) -> Retry {
    if tx.is_some() { Retry::Never } else { Retry::Transient }
}
/// A blind write is retried after an unknown outcome only when sending it twice gives the same result (12:1:2j).
fn write_retry(writes: &[Write]) -> Retry {
    if writes.iter().any(|w| matches!(w, Write::Create(_))) { Retry::Aborted } else { Retry::Transient }
}
/// One call with the deadline, tried again under `retry` with `store::backoff` (12:1:2d, 12:1:2j).
async fn call<T, Fut>(op: &str, retry: Retry, mut f: impl FnMut() -> Fut) -> std::result::Result<T, Status>
where
    Fut: std::future::Future<Output = std::result::Result<T, Status>>,
{
    let mut tries = 0;
    loop {
        tries += 1;
        let out = match tokio::time::timeout(DEADLINE, f()).await {
            Ok(r) => r,
            Err(_) => Err(Status::deadline_exceeded(format!("{op} timed out"))),
        };
        let again = |s: &Status| match retry {
            Retry::Never => false,
            Retry::Aborted => s.code() == Code::Aborted,
            Retry::Transient => transient(s.code()),
        };
        match out {
            Err(s) if tries < CALL_ATTEMPTS && again(&s) => {
                tracing::info!(op, code = ?s.code(), tries, "retrying a store call");
                tokio::time::sleep(super::backoff(tries)).await;
            }
            other => return other,
        }
    }
}

impl FirestoreStore {
    /// A document the store gave back that this server cannot read, as a call failure.
    fn decode_all<'a>(
        &self,
        docs: impl Iterator<Item = Option<&'a pb::Document>>,
    ) -> std::result::Result<Vec<Option<Doc>>, Status> {
        docs.map(|d| d.map(|d| self.decode(d)).transpose())
            .collect::<Result<_>>()
            .map_err(|_| Status::internal("undecodable document"))
    }
    /// Outside a transaction the call is retried (12:1:2j); inside one a failure goes back to the transaction.
    async fn batch_get(&self, keys: &[Key], tx: Option<&[u8]>) -> std::result::Result<Vec<Option<Doc>>, Status> {
        if keys.is_empty() {
            return Ok(vec![]);
        }
        let names: Vec<String> = keys.iter().map(|k| self.name(k)).collect();
        let req = pb::BatchGetDocumentsRequest {
            database: self.database.clone(),
            documents: names.clone(),
            consistency_selector: tx.map(|t| pb::batch_get_documents_request::ConsistencySelector::Transaction(t.to_vec())),
            ..Default::default()
        };
        let found: HashMap<String, pb::Document> = call("get", read_retry(tx), || {
            let mut c = self.client();
            let req = req.clone();
            async move {
                let mut stream = c.batch_get_documents(req).await?.into_inner();
                let mut out = HashMap::new();
                while let Some(r) = stream.message().await? {
                    if let Some(pb::batch_get_documents_response::Result::Found(d)) = r.result {
                        out.insert(d.name.clone(), d);
                    }
                }
                Ok(out)
            }
        })
        .await?;
        self.decode_all(names.iter().map(|n| found.get(n)))
    }
    async fn run_query(&self, q: &Query, tx: Option<&[u8]>) -> std::result::Result<Vec<Doc>, Status> {
        let req = pb::RunQueryRequest {
            parent: self.documents.clone(),
            query_type: Some(pb::run_query_request::QueryType::StructuredQuery(self.structured(q))),
            consistency_selector: tx.map(|t| pb::run_query_request::ConsistencySelector::Transaction(t.to_vec())),
            ..Default::default()
        };
        let docs = call("query", read_retry(tx), || {
            let mut c = self.client();
            let req = req.clone();
            async move {
                let mut stream = c.run_query(req).await?.into_inner();
                let mut out = vec![];
                while let Some(r) = stream.message().await? {
                    if let Some(d) = r.document {
                        out.push(d);
                    }
                }
                Ok(out)
            }
        })
        .await?;
        Ok(self.decode_all(docs.iter().map(Some))?.into_iter().flatten().collect())
    }
    async fn commit_writes(&self, writes: &[Write], tx: Vec<u8>, retry: Retry) -> std::result::Result<(), Status> {
        for w in writes {
            if let Write::Set(d) | Write::Create(d) = w {
                d.check_size().map_err(|_| Status::invalid_argument("record too large"))?;
            }
        }
        let req = pb::CommitRequest {
            database: self.database.clone(),
            writes: writes.iter().map(|w| self.write(w)).collect(),
            transaction: tx,
            ..Default::default()
        };
        call("commit", retry, || {
            let mut c = self.client();
            let req = req.clone();
            async move { c.commit(req).await.map(|_| ()) }
        })
        .await
    }
}

#[async_trait::async_trait]
impl Store for FirestoreStore {
    async fn get(&self, key: &Key) -> Result<Option<Doc>> {
        let mut found = self.batch_get(std::slice::from_ref(key), None).await.map_err(|s| failed("get", &s))?;
        Ok(found.pop().flatten())
    }
    async fn get_many(&self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        self.batch_get(keys, None).await.map_err(|s| failed("get", &s))
    }
    async fn query(&self, q: &Query) -> Result<Vec<Doc>> {
        self.run_query(q, None).await.map_err(|s| failed("query", &s))
    }
    async fn count(&self, q: &Query) -> Result<u64> {
        use pb::structured_aggregation_query as saq;
        let req = pb::RunAggregationQueryRequest {
            parent: self.documents.clone(),
            query_type: Some(pb::run_aggregation_query_request::QueryType::StructuredAggregationQuery(
                pb::StructuredAggregationQuery {
                    aggregations: vec![saq::Aggregation {
                        alias: "n".into(),
                        operator: Some(saq::aggregation::Operator::Count(saq::aggregation::Count { up_to: None })),
                    }],
                    query_type: Some(saq::QueryType::StructuredQuery(self.structured(q))),
                },
            )),
            ..Default::default()
        };
        call("count", Retry::Transient, || {
            let mut c = self.client();
            let req = req.clone();
            async move {
                let mut stream = c.run_aggregation_query(req).await?.into_inner();
                let mut n = 0u64;
                while let Some(r) = stream.message().await? {
                    if let Some(Field::Int(i)) = r.result.and_then(|a| a.aggregate_fields.get("n").map(field)) {
                        n = i.max(0) as u64;
                    }
                }
                Ok(n)
            }
        })
        .await
        .map_err(|s| failed("count", &s))
    }
    async fn write(&self, writes: Vec<Write>) -> Result<()> {
        for w in &writes {
            if let Write::Set(d) | Write::Create(d) = w {
                d.check_size()?;
            }
        }
        if writes.is_empty() {
            return Ok(());
        }
        self.commit_writes(&writes, vec![], write_retry(&writes)).await.map_err(|s| failed("write", &s))
    }
    async fn begin(&self) -> Result<TxBox> {
        let req = pb::BeginTransactionRequest {
            database: self.database.clone(),
            options: Some(pb::TransactionOptions {
                mode: Some(pb::transaction_options::Mode::ReadWrite(pb::transaction_options::ReadWrite {
                    retry_transaction: vec![],
                    ..Default::default()
                })),
            }),
            ..Default::default()
        };
        let id = call("begin", Retry::Transient, || {
            let mut c = self.client();
            let req = req.clone();
            async move { c.begin_transaction(req).await.map(|r| r.into_inner().transaction) }
        })
        .await
        .map_err(|s| failed("begin", &s))?;
        Ok(Box::new(FirestoreTx { store: self.clone_handle(), id, writes: vec![], contended: false }))
    }
    async fn healthy(&self) -> Result<()> {
        self.get(&Key::new("meta", "schema")).await.map(|_| ())
    }
    fn kind(&self) -> &'static str {
        "firestore"
    }
}
impl FirestoreStore {
    fn clone_handle(&self) -> Self {
        Self { db: self.db.clone(), database: self.database.clone(), documents: self.documents.clone() }
    }
}

struct FirestoreTx {
    store: FirestoreStore,
    id: Vec<u8>,
    writes: Vec<Write>,
    /// A read met contention or a passing outage; `transact` reruns the transaction (12:1:2j).
    contended: bool,
}
impl FirestoreTx {
    fn read<T>(&mut self, op: &str, r: std::result::Result<T, Status>) -> Result<T> {
        r.map_err(|s| {
            if transient(s.code()) {
                self.contended = true;
            }
            failed(op, &s)
        })
    }
}
#[async_trait::async_trait]
impl Tx for FirestoreTx {
    async fn get(&mut self, key: &Key) -> Result<Option<Doc>> {
        let r = self.store.batch_get(std::slice::from_ref(key), Some(&self.id)).await;
        Ok(self.read("get", r)?.pop().flatten())
    }
    async fn get_many(&mut self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        let r = self.store.batch_get(keys, Some(&self.id)).await;
        self.read("get", r)
    }
    async fn query(&mut self, q: &Query) -> Result<Vec<Doc>> {
        let r = self.store.run_query(q, Some(&self.id)).await;
        self.read("query", r)
    }
    fn contended(&self) -> bool {
        self.contended
    }
    fn put(&mut self, write: Write) {
        self.writes.push(write);
    }
    async fn commit(self: Box<Self>) -> std::result::Result<(), CommitError> {
        // Never retried here: an `ABORTED` commit is rerun whole by `transact`, and one whose outcome is unknown
        // (`UNAVAILABLE`, a timeout) is not sent again, so it can never apply twice (12:1:2j).
        match self.store.commit_writes(&self.writes, self.id.clone(), Retry::Never).await {
            Ok(()) => Ok(()),
            // A competing writer held a lock this transaction needed; `transact` runs it again (12:1:2e).
            Err(s) if s.code() == Code::Aborted => Err(CommitError::Conflict),
            Err(s) if s.code() == Code::InvalidArgument && s.message() == "record too large" => {
                Err(CommitError::Failed(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "record too large".into())))
            }
            Err(s) => Err(CommitError::Failed(failed("commit", &s))),
        }
    }
    async fn rollback(self: Box<Self>) {
        let req = pb::RollbackRequest { database: self.store.database.clone(), transaction: self.id.clone(), ..Default::default() };
        let mut c = self.store.client();
        let _ = tokio::time::timeout(DEADLINE, c.rollback(req)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    /// Runs `call` against a fake that fails with `code` `fails` times, then answers: whether it answered, and
    /// how many tries it took.
    async fn tried(retry: Retry, code: Code, fails: u32) -> (bool, u32) {
        let n = AtomicU32::new(0);
        let out = call("test", retry, || {
            let i = n.fetch_add(1, SeqCst);
            async move { if i < fails { Err(Status::new(code, "no")) } else { Ok(()) } }
        })
        .await;
        (out.is_ok(), n.load(SeqCst))
    }

    #[tokio::test]
    async fn reads_are_retried_through_contention_and_passing_outages() {
        for code in [Code::Aborted, Code::Unavailable, Code::DeadlineExceeded] {
            assert_eq!(tried(Retry::Transient, code, 2).await, (true, 3), "{code:?}");
        }
        // Bounded: the last failure is returned.
        assert_eq!(tried(Retry::Transient, Code::Aborted, 10).await, (false, CALL_ATTEMPTS));
        // Other failures are not retried.
        assert_eq!(tried(Retry::Transient, Code::PermissionDenied, 1).await, (false, 1));
    }

    #[tokio::test]
    async fn a_write_that_may_have_applied_is_not_sent_twice() {
        // `ABORTED` promises nothing was written, so even a `Create` is sent again.
        assert_eq!(tried(Retry::Aborted, Code::Aborted, 1).await, (true, 2));
        // An unknown outcome is not.
        assert_eq!(tried(Retry::Aborted, Code::Unavailable, 1).await, (false, 1));
        assert_eq!(tried(Retry::Aborted, Code::DeadlineExceeded, 1).await, (false, 1));
        // A transaction's own calls are never retried here; `transact` reruns the transaction.
        assert_eq!(tried(Retry::Never, Code::Aborted, 1).await, (false, 1));
    }

    #[test]
    fn only_idempotent_blind_writes_are_retried_after_an_unknown_outcome() {
        let d = Doc {
            key: Key::new("humans", "h"),
            fields: BTreeMap::new(),
            humans: vec![],
            body: String::new(),
            updated_at: Utc::now(),
            expires_at: None,
        };
        assert_eq!(write_retry(&[Write::Set(d.clone()), Write::Delete(d.key.clone())]), Retry::Transient);
        assert_eq!(write_retry(&[Write::Set(d.clone()), Write::Create(d)]), Retry::Aborted);
        assert_eq!(read_retry(None), Retry::Transient);
        assert_eq!(read_retry(Some(b"tx")), Retry::Never);
    }

    #[test]
    fn backoff_doubles_with_jitter_and_is_bounded() {
        for n in 1..=12u32 {
            let base = (50u64 << (n - 1).min(6)).min(2000);
            let w = crate::store::backoff(n).as_millis() as u64;
            assert!((base / 2..=base).contains(&w), "try {n}: {w} ms");
        }
    }
}
