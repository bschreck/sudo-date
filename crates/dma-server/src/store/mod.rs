// Implements 12:1:1, 12:1:1c, 12:1:2b, 12:1:2e, 12:1:2j — the record store: one small document per thing remembered,
// read and changed on its own, with atomic multi-document transactions.
pub mod entity;
pub mod erase;
pub mod firestore;
pub mod memory;
pub mod records;
pub mod schema;

pub use entity::{Entity, StoreExt, TxExt};
pub use memory::InMemoryStore;
pub use records::*;

use crate::{ApiError, Result};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use std::collections::BTreeMap;

/// A write whose document would pass this many bytes is refused before it is sent (the database allows 1 MiB).
pub const MAX_DOC_BYTES: usize = 900 * 1024;

/// A document's address: a top-level collection and the record's own id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub collection: &'static str,
    pub id: String,
}
impl Key {
    pub fn new(collection: &'static str, id: impl Into<String>) -> Self {
        Self { collection, id: id.into() }
    }
}

/// A plain top-level field a query can filter or sort on (12:1:2b).
#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Time(DateTime<Utc>),
    Strs(Vec<String>),
}
impl Field {
    /// Orders two values of the same kind; values of different kinds never compare (as in the database).
    pub fn compare(&self, other: &Field) -> Option<std::cmp::Ordering> {
        use Field::*;
        match (self, other) {
            (Bool(a), Bool(b)) => Some(a.cmp(b)),
            (Int(a), Int(b)) => Some(a.cmp(b)),
            (Str(a), Str(b)) => Some(a.cmp(b)),
            (Time(a), Time(b)) => Some(a.cmp(b)),
            (Null, Null) => Some(std::cmp::Ordering::Equal),
            _ => None,
        }
    }
    fn approx_size(&self) -> usize {
        match self {
            Field::Str(s) => s.len() + 1,
            Field::Strs(v) => v.iter().map(|s| s.len() + 1).sum(),
            _ => 8,
        }
    }
}
macro_rules! field_from {
    ($($t:ty => $v:ident $(as $cast:ty)?),*) => {$(
        impl From<$t> for Field {
            fn from(x: $t) -> Self { Field::$v(x $(as $cast)?) }
        }
    )*};
}
field_from!(bool => Bool, i64 => Int, u32 => Int as i64, u64 => Int as i64, String => Str, DateTime<Utc> => Time, Vec<String> => Strs);
impl From<&str> for Field {
    fn from(x: &str) -> Self {
        Field::Str(x.into())
    }
}
impl From<&String> for Field {
    fn from(x: &String) -> Self {
        Field::Str(x.clone())
    }
}
impl<T: Into<Field>> From<Option<T>> for Field {
    fn from(x: Option<T>) -> Self {
        x.map(Into::into).unwrap_or(Field::Null)
    }
}
/// A value's `serde` name as a plain string, for enums and ids stored as indexed fields.
pub fn tag<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => String::new(),
    }
}

/// The envelope every document shares (12:1:2b).
#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    pub key: Key,
    pub fields: BTreeMap<String, Field>,
    pub humans: Vec<String>,
    pub body: String,
    pub updated_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}
impl Doc {
    /// A top-level field, the envelope's own included.
    pub fn field(&self, name: &str) -> Option<Field> {
        match name {
            "humans" => Some(Field::Strs(self.humans.clone())),
            "updated_at" => Some(Field::Time(self.updated_at)),
            "expires_at" => self.expires_at.map(Field::Time),
            "body" => Some(Field::Str(self.body.clone())),
            _ => self.fields.get(name).cloned(),
        }
    }
    /// About what the database counts: names and values (its 1 MiB limit is measured the same way).
    pub fn approx_size(&self) -> usize {
        self.key.collection.len()
            + self.key.id.len()
            + 32
            + self.body.len()
            + self.humans.iter().map(|h| h.len() + 1).sum::<usize>()
            + self.fields.iter().map(|(k, v)| k.len() + 1 + v.approx_size()).sum::<usize>()
            + 64
    }
    pub fn check_size(&self) -> Result<()> {
        if self.approx_size() > MAX_DOC_BYTES {
            return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "record too large".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Eq,
    In,
    Contains,
    Lt,
    Le,
    Gt,
    Ge,
}
impl Op {
    pub fn is_range(&self) -> bool {
        matches!(self, Op::Lt | Op::Le | Op::Gt | Op::Ge)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub field: &'static str,
    pub op: Op,
    /// For `In`, a `Field::Strs` of the allowed values; for `Contains`, the element as `Field::Str`.
    pub value: Field,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Asc,
    Desc,
}
/// One collection, equality, `in`, array-contains and at most one range filter, one sort field and a limit:
/// the shapes the database serves from an index (12:1:1c).
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub collection: &'static str,
    pub filters: Vec<Filter>,
    pub order: Option<(&'static str, Dir)>,
    pub limit: Option<usize>,
}
impl Query {
    pub fn new(collection: &'static str) -> Self {
        Self { collection, filters: vec![], order: None, limit: None }
    }
    pub fn of<T: Entity>() -> Self {
        Self::new(T::COLLECTION)
    }
    fn with(mut self, field: &'static str, op: Op, value: Field) -> Self {
        self.filters.push(Filter { field, op, value });
        self
    }
    pub fn eq(self, f: &'static str, v: impl Into<Field>) -> Self {
        self.with(f, Op::Eq, v.into())
    }
    pub fn is_in(self, f: &'static str, v: Vec<String>) -> Self {
        self.with(f, Op::In, Field::Strs(v))
    }
    pub fn contains(self, f: &'static str, v: impl Into<String>) -> Self {
        self.with(f, Op::Contains, Field::Str(v.into()))
    }
    pub fn lt(self, f: &'static str, v: impl Into<Field>) -> Self {
        self.with(f, Op::Lt, v.into())
    }
    pub fn le(self, f: &'static str, v: impl Into<Field>) -> Self {
        self.with(f, Op::Le, v.into())
    }
    pub fn gt(self, f: &'static str, v: impl Into<Field>) -> Self {
        self.with(f, Op::Gt, v.into())
    }
    pub fn ge(self, f: &'static str, v: impl Into<Field>) -> Self {
        self.with(f, Op::Ge, v.into())
    }
    pub fn asc(mut self, f: &'static str) -> Self {
        self.order = Some((f, Dir::Asc));
        self
    }
    pub fn desc(mut self, f: &'static str) -> Self {
        self.order = Some((f, Dir::Desc));
        self
    }
    pub fn limit(mut self, n: usize) -> Self {
        self.limit = Some(n);
        self
    }
    /// Whether a document matches every filter, with the database's semantics: a missing or differently
    /// typed field never matches.
    pub fn matches(&self, d: &Doc) -> bool {
        use std::cmp::Ordering::*;
        self.filters.iter().all(|f| {
            let Some(v) = d.field(f.field) else { return false };
            match f.op {
                Op::Eq => v == f.value,
                Op::In => matches!((&f.value, &v), (Field::Strs(set), Field::Str(x)) if set.contains(x)),
                Op::Contains => matches!((&v, &f.value), (Field::Strs(set), Field::Str(x)) if set.contains(x)),
                Op::Lt => v.compare(&f.value) == Some(Less),
                Op::Le => matches!(v.compare(&f.value), Some(Less | Equal)),
                Op::Gt => v.compare(&f.value) == Some(Greater),
                Op::Ge => matches!(v.compare(&f.value), Some(Greater | Equal)),
            }
        })
    }
}

/// Blind writes; `Create` fails if the record exists.
#[derive(Clone, Debug, PartialEq)]
pub enum Write {
    Set(Doc),
    Create(Doc),
    Delete(Key),
}
impl Write {
    pub fn key(&self) -> &Key {
        match self {
            Write::Set(d) | Write::Create(d) => &d.key,
            Write::Delete(k) => k,
        }
    }
}

/// Why a commit did not happen.
#[derive(Debug)]
pub enum CommitError {
    /// Another writer changed what this transaction read; run it again.
    Conflict,
    Failed(ApiError),
}
impl From<ApiError> for CommitError {
    fn from(e: ApiError) -> Self {
        CommitError::Failed(e)
    }
}

pub fn already_exists() -> ApiError {
    ApiError(StatusCode::CONFLICT, "record already exists".into())
}
pub fn store_unavailable() -> ApiError {
    ApiError::unavailable("database operation failed")
}
const CONTENTION: &str = "too many concurrent changes; try again";
/// What a caller gets when contention outlasts every try (12:1:2j).
pub fn too_much_contention() -> ApiError {
    ApiError(StatusCode::CONFLICT, CONTENTION.into())
}
/// Whether an error is the store's own failure rather than an answer about the records: a 5xx, or contention
/// that outlasted every try (4:3:3a).
pub fn is_store_failure(e: &ApiError) -> bool {
    e.0.is_server_error() || (e.0 == StatusCode::CONFLICT && e.1 == CONTENTION)
}

/// The wait after `n` failed tries (`n` from 1): a random wait between half and all of 50 ms doubled per try, at
/// most 2 s, so competing writers spread out (12:1:2j).
pub fn backoff(n: u32) -> std::time::Duration {
    let base = (50u64 << n.saturating_sub(1).min(6)).min(2000);
    let wait = {
        use rand::Rng;
        rand::thread_rng().gen_range(base / 2..=base)
    };
    std::time::Duration::from_millis(wait)
}

#[async_trait::async_trait]
pub trait Store: Send + Sync {
    async fn get(&self, key: &Key) -> Result<Option<Doc>>;
    async fn get_many(&self, keys: &[Key]) -> Result<Vec<Option<Doc>>>;
    async fn query(&self, q: &Query) -> Result<Vec<Doc>>;
    async fn count(&self, q: &Query) -> Result<u64>;
    /// One atomic commit of blind writes.
    async fn write(&self, writes: Vec<Write>) -> Result<()>;
    async fn begin(&self) -> Result<TxBox>;
    async fn healthy(&self) -> Result<()>;
    /// `firestore` or `memory`, as `GET /health` reports it.
    fn kind(&self) -> &'static str;
}

/// A read-write transaction: the database locks what it read until the commit (12:1:2e).
#[async_trait::async_trait]
pub trait Tx: Send {
    async fn get(&mut self, key: &Key) -> Result<Option<Doc>>;
    async fn get_many(&mut self, keys: &[Key]) -> Result<Vec<Option<Doc>>>;
    async fn query(&mut self, q: &Query) -> Result<Vec<Doc>>;
    fn put(&mut self, write: Write);
    async fn commit(self: Box<Self>) -> std::result::Result<(), CommitError>;
    async fn rollback(self: Box<Self>);
    /// A read in this transaction met contention (`ABORTED`) or a passing outage, so the transaction cannot
    /// commit what it read and `transact` runs it again from the start, whatever the body did with the error
    /// (12:1:2j).
    fn contended(&self) -> bool {
        false
    }
}
pub type TxBox = Box<dyn Tx>;

/// The body of one transaction attempt: it gets the transaction and gives it back with its result.
pub type TxFuture<'a, R> = BoxFuture<'a, (TxBox, Result<R>)>;

pub const TRANSACT_ATTEMPTS: u32 = 8;

/// Runs `f` in a transaction and runs it again, up to 8 times with `backoff`, when the commit reports a
/// conflict or a read inside it met contention (`Tx::contended`) (12:1:1c, 12:1:2j). `f` reads and writes only
/// through its transaction and does nothing that cannot be repeated. When `f` fails otherwise, the transaction
/// is rolled back and its error returned. Bodies are written with `txn!`.
pub async fn transact<'a, R, F>(store: &dyn Store, mut f: F) -> Result<R>
where
    F: FnMut(TxBox) -> TxFuture<'a, R> + Send,
    R: Send,
{
    let mut attempt = 0;
    loop {
        attempt += 1;
        let tx = store.begin().await?;
        let (tx, out) = f(tx).await;
        // A read met contention: what the body saw, its answer and its writes alike, cannot be trusted.
        if tx.contended() {
            tx.rollback().await;
            if attempt >= TRANSACT_ATTEMPTS {
                return Err(too_much_contention());
            }
            tracing::info!(attempt, "a read in the transaction met contention; running it again");
            tokio::time::sleep(backoff(attempt)).await;
            continue;
        }
        match out {
            Err(e) => {
                tx.rollback().await;
                return Err(e);
            }
            Ok(r) => match tx.commit().await {
                Ok(()) => return Ok(r),
                Err(CommitError::Failed(e)) => return Err(e),
                Err(CommitError::Conflict) if attempt < TRANSACT_ATTEMPTS => {
                    tracing::info!(attempt, "the transaction's commit was aborted; running it again");
                    tokio::time::sleep(backoff(attempt)).await;
                }
                Err(CommitError::Conflict) => return Err(too_much_contention()),
            },
        }
    }
}

/// `txn!(tx => { ...; Ok(value) })`: a transaction body for `store::transact`. The closure is `move` and is
/// called again on a conflict, so it captures only `Copy` values: bind references (`let x = &x;`) to
/// anything else before it. Inside, `tx` is a `&mut dyn Tx`.
#[macro_export]
macro_rules! txn {
    ($tx:ident => $body:block) => {
        move |mut __tx: $crate::store::TxBox| {
            ::std::boxed::Box::pin(async move {
                let out: $crate::Result<_> = {
                    let $tx: &mut dyn $crate::store::Tx = &mut *__tx;
                    async move { $body }.await
                };
                (__tx, out)
            })
        }
    };
}
