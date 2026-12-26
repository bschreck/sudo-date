// Implements 12:1:1c, 12:3:1c — the store of development mode and of `cargo test`: the same documents in ordered
// maps, transactions run one at a time, and the database's rules that matter kept (declared indexes only, the
// size limit, `Create` failing on an existing record).
use super::*;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Data {
    docs: BTreeMap<(&'static str, String), (Doc, u64)>,
    clock: u64,
}
impl Data {
    fn query(&self, q: &Query) -> Result<Vec<Doc>> {
        schema::check(q).map_err(|e| {
            tracing::error!("refused query: {e}");
            ApiError::internal()
        })?;
        let mut out: Vec<Doc> = self
            .docs
            .range((q.collection, String::new())..)
            .take_while(|((c, _), _)| *c == q.collection)
            .map(|(_, (d, _))| d)
            .filter(|d| q.matches(d))
            .cloned()
            .collect();
        if let Some((f, dir)) = q.order {
            out.retain(|d| d.field(f).is_some_and(|v| v != Field::Null));
            out.sort_by(|a, b| {
                let o = a.field(f).unwrap().compare(&b.field(f).unwrap()).unwrap_or(std::cmp::Ordering::Equal);
                let o = if dir == Dir::Desc { o.reverse() } else { o };
                o.then_with(|| a.key.id.cmp(&b.key.id))
            });
        }
        if let Some(n) = q.limit {
            out.truncate(n);
        }
        Ok(out)
    }
    fn version(&self, k: &Key) -> u64 {
        self.docs.get(&(k.collection, k.id.clone())).map(|(_, v)| *v).unwrap_or(0)
    }
    fn apply(&mut self, writes: Vec<Write>) -> Result<()> {
        for w in &writes {
            if let Write::Set(d) | Write::Create(d) = w {
                d.check_size()?;
            }
            if let Write::Create(d) = w
                && self.docs.contains_key(&(d.key.collection, d.key.id.clone()))
            {
                return Err(already_exists());
            }
        }
        for w in writes {
            self.clock += 1;
            match w {
                Write::Set(d) | Write::Create(d) => {
                    self.docs.insert((d.key.collection, d.key.id.clone()), (d, self.clock));
                }
                Write::Delete(k) => {
                    // A reader of the old document sees its version drop to 0 and conflicts.
                    self.docs.remove(&(k.collection, k.id.clone()));
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct InMemoryStore {
    data: Arc<Mutex<Data>>,
    /// Held by a transaction from `begin` to its end, so transactions are serial.
    serial: Arc<tokio::sync::Mutex<()>>,
}
impl InMemoryStore {
    fn data(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Every document, for tests that look for traces of an erased human.
    pub fn all_docs(&self) -> Vec<Doc> {
        self.data().docs.values().map(|(d, _)| d.clone()).collect()
    }
}

#[async_trait::async_trait]
impl Store for InMemoryStore {
    async fn get(&self, key: &Key) -> Result<Option<Doc>> {
        Ok(self.data().docs.get(&(key.collection, key.id.clone())).map(|(d, _)| d.clone()))
    }
    async fn get_many(&self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        let d = self.data();
        Ok(keys.iter().map(|k| d.docs.get(&(k.collection, k.id.clone())).map(|(x, _)| x.clone())).collect())
    }
    async fn query(&self, q: &Query) -> Result<Vec<Doc>> {
        self.data().query(q)
    }
    async fn count(&self, q: &Query) -> Result<u64> {
        Ok(self.data().query(q)?.len() as u64)
    }
    async fn write(&self, writes: Vec<Write>) -> Result<()> {
        self.data().apply(writes)
    }
    async fn begin(&self) -> Result<TxBox> {
        let guard = self.serial.clone().lock_owned().await;
        Ok(Box::new(MemoryTx { data: self.data.clone(), _guard: guard, reads: vec![], writes: vec![] }))
    }
    async fn healthy(&self) -> Result<()> {
        Ok(())
    }
    fn kind(&self) -> &'static str {
        "memory"
    }
}

struct MemoryTx {
    data: Arc<Mutex<Data>>,
    _guard: tokio::sync::OwnedMutexGuard<()>,
    /// What was read and its version, checked at commit against blind writes made meanwhile.
    reads: Vec<(Key, u64)>,
    writes: Vec<Write>,
}
impl MemoryTx {
    fn data(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
}
#[async_trait::async_trait]
impl Tx for MemoryTx {
    async fn get(&mut self, key: &Key) -> Result<Option<Doc>> {
        let (doc, v) = {
            let d = self.data();
            (d.docs.get(&(key.collection, key.id.clone())).map(|(x, _)| x.clone()), d.version(key))
        };
        self.reads.push((key.clone(), v));
        Ok(doc)
    }
    async fn get_many(&mut self, keys: &[Key]) -> Result<Vec<Option<Doc>>> {
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            out.push(Tx::get(self, k).await?);
        }
        Ok(out)
    }
    async fn query(&mut self, q: &Query) -> Result<Vec<Doc>> {
        let (docs, versions) = {
            let d = self.data();
            let docs = d.query(q)?;
            let versions: Vec<(Key, u64)> = docs.iter().map(|x| (x.key.clone(), d.version(&x.key))).collect();
            (docs, versions)
        };
        self.reads.extend(versions);
        Ok(docs)
    }
    fn put(&mut self, write: Write) {
        self.writes.push(write);
    }
    async fn commit(self: Box<Self>) -> std::result::Result<(), CommitError> {
        let this = *self;
        let mut d = this.data.lock().unwrap_or_else(|e| e.into_inner());
        if this.reads.iter().any(|(k, v)| d.version(k) != *v) {
            return Err(CommitError::Conflict);
        }
        d.apply(this.writes).map_err(CommitError::Failed)
    }
    async fn rollback(self: Box<Self>) {}
}
