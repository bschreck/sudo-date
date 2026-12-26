// Implements 12:1:1c, 12:1:2b — typed records on top of the document store.
use super::{Doc, Field, Key, Query, Store, Tx, Write};
use crate::{ApiError, Result};
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;

/// A record type kept as one document per record.
pub trait Entity: Sized + Send + Sync + 'static {
    const COLLECTION: &'static str;
    /// The document id: the record's own id, a token's SHA-256, or two ids joined by `_`.
    fn id(&self) -> String;
    /// The plain fields queries need (each declared in `schema::COLLECTIONS`).
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![]
    }
    /// Every human the record belongs to, as lowercase UUID text (how erasure finds it, 12:1:3a).
    fn humans(&self) -> Vec<String>;
    /// When the record lapses (12:1:3c); reads check it themselves.
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        None
    }
    fn to_body(&self) -> serde_json::Result<String>;
    fn from_doc(doc: &Doc) -> serde_json::Result<Self>;

    fn key_of(id: &str) -> Key {
        Key::new(Self::COLLECTION, id)
    }
    fn to_doc(&self) -> Result<Doc> {
        let body = self.to_body().map_err(|_| ApiError::internal())?;
        let mut humans = self.humans();
        humans.sort();
        humans.dedup();
        let doc = Doc {
            key: Self::key_of(&self.id()),
            fields: self.fields().into_iter().map(|(k, v)| (k.to_string(), v)).collect::<BTreeMap<_, _>>(),
            humans,
            body,
            updated_at: Utc::now(),
            expires_at: self.expires_at(),
        };
        doc.check_size()?;
        Ok(doc)
    }
    fn decode(doc: &Doc) -> Result<Self> {
        Self::from_doc(doc).map_err(|_| ApiError::unavailable("stored record is incompatible"))
    }
}

/// Implements `to_body` and `from_doc` for a record that is itself the body.
#[macro_export]
macro_rules! plain_body {
    () => {
        fn to_body(&self) -> serde_json::Result<String> {
            serde_json::to_string(self)
        }
        fn from_doc(doc: &$crate::store::Doc) -> serde_json::Result<Self> {
            serde_json::from_str(&doc.body)
        }
    };
}

/// Typed reads and blind writes on a store.
#[async_trait::async_trait]
pub trait StoreExt {
    async fn load<T: Entity>(&self, id: &str) -> Result<Option<T>>;
    async fn load_many<T: Entity>(&self, ids: &[String]) -> Result<Vec<Option<T>>>;
    async fn find<T: Entity>(&self, q: Query) -> Result<Vec<T>>;
    async fn save<T: Entity>(&self, t: &T) -> Result<()>;
    async fn create<T: Entity>(&self, t: &T) -> Result<()>;
    async fn remove<T: Entity>(&self, id: &str) -> Result<()>;
}
#[async_trait::async_trait]
impl<S: Store + ?Sized> StoreExt for S {
    async fn load<T: Entity>(&self, id: &str) -> Result<Option<T>> {
        self.get(&T::key_of(id)).await?.as_ref().map(T::decode).transpose()
    }
    async fn load_many<T: Entity>(&self, ids: &[String]) -> Result<Vec<Option<T>>> {
        let keys: Vec<Key> = ids.iter().map(|i| T::key_of(i)).collect();
        self.get_many(&keys).await?.iter().map(|d| d.as_ref().map(T::decode).transpose()).collect()
    }
    async fn find<T: Entity>(&self, q: Query) -> Result<Vec<T>> {
        self.query(&q).await?.iter().map(T::decode).collect()
    }
    async fn save<T: Entity>(&self, t: &T) -> Result<()> {
        let doc = t.to_doc()?;
        self.write(vec![Write::Set(doc)]).await
    }
    async fn create<T: Entity>(&self, t: &T) -> Result<()> {
        let doc = t.to_doc()?;
        self.write(vec![Write::Create(doc)]).await
    }
    async fn remove<T: Entity>(&self, id: &str) -> Result<()> {
        self.write(vec![Write::Delete(T::key_of(id))]).await
    }
}

/// Typed reads and buffered writes inside a transaction.
#[async_trait::async_trait]
pub trait TxExt {
    async fn load<T: Entity>(&mut self, id: &str) -> Result<Option<T>>;
    async fn load_many<T: Entity>(&mut self, ids: &[String]) -> Result<Vec<Option<T>>>;
    async fn find<T: Entity>(&mut self, q: Query) -> Result<Vec<T>>;
    fn save<T: Entity>(&mut self, t: &T) -> Result<()>;
    fn create<T: Entity>(&mut self, t: &T) -> Result<()>;
    fn remove<T: Entity>(&mut self, id: &str);
}
#[async_trait::async_trait]
impl<X: Tx + ?Sized> TxExt for X {
    async fn load<T: Entity>(&mut self, id: &str) -> Result<Option<T>> {
        self.get(&T::key_of(id)).await?.as_ref().map(T::decode).transpose()
    }
    async fn load_many<T: Entity>(&mut self, ids: &[String]) -> Result<Vec<Option<T>>> {
        let keys: Vec<Key> = ids.iter().map(|i| T::key_of(i)).collect();
        self.get_many(&keys).await?.iter().map(|d| d.as_ref().map(T::decode).transpose()).collect()
    }
    async fn find<T: Entity>(&mut self, q: Query) -> Result<Vec<T>> {
        self.query(&q).await?.iter().map(T::decode).collect()
    }
    fn save<T: Entity>(&mut self, t: &T) -> Result<()> {
        let doc = t.to_doc()?;
        self.put(Write::Set(doc));
        Ok(())
    }
    fn create<T: Entity>(&mut self, t: &T) -> Result<()> {
        let doc = t.to_doc()?;
        self.put(Write::Create(doc));
        Ok(())
    }
    fn remove<T: Entity>(&mut self, id: &str) {
        self.put(Write::Delete(T::key_of(id)));
    }
}
