//! Where lotype documents are kept: the store a server saves to, debounced
//! auto-save tracking, and a SQLite store.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(feature = "autosave")]
mod autosave;
#[cfg(feature = "sqlite")]
mod sqlite;
mod tracker;

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};

use lotype_core::{Document, Schema};

#[cfg(feature = "autosave")]
pub use autosave::AutoSaver;
#[cfg(feature = "sqlite")]
pub use sqlite::SqliteStore;
pub use tracker::{
    AutoSaveConfig, DEFAULT_DEBOUNCE, DEFAULT_MAX_WAIT, SaveBatch, SaveStatus, SaveTracker,
};

/// What a store could not do.
pub type StoreError = Box<dyn std::error::Error + Send + Sync>;

/// The name an application gives a document.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DocId(String);

impl DocId {
    /// The document named `id`.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DocId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for DocId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for DocId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<&str> for DocId {
    fn from(id: &str) -> Self {
        Self::new(id)
    }
}

impl From<String> for DocId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

/// Keeps documents for a server, as the bytes peers exchange.
pub trait DocStore: Send + Sync + 'static {
    /// Everything stored of the document, as snapshots and updates to
    /// import in any order, and none when nothing is. A store need not
    /// keep each update apart: [`merge`] makes one snapshot of them.
    ///
    /// A server takes bytes that are no document for a failure, and a load
    /// that fails for a document it cannot open.
    fn load(&self, doc: &DocId) -> impl Future<Output = Result<Vec<Vec<u8>>, StoreError>> + Send;

    /// Keeps an update with what is stored of the document. A server has
    /// checked that it is one.
    fn append_update(
        &self,
        doc: &DocId,
        update: &[u8],
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Keeps a batch of updates with what is stored of the document.
    ///
    /// Defaults to calling [`Self::append_update`] for each item in order;
    /// stores such as `SqliteStore` can override this to commit the batch
    /// in a single transaction.
    fn append_updates(
        &self,
        doc: &DocId,
        updates: &[Vec<u8>],
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        async move {
            for update in updates {
                self.append_update(doc, update).await?;
            }
            Ok(())
        }
    }
}

/// Loro checks what it imports, but bytes can be made that it panics on,
/// and it panics again when a document it panicked in is dropped. That is
/// an error here, and the document is left where it is, never dropped.
fn guarded<T>(
    mut doc: Document,
    work: impl FnOnce(&mut Document) -> lotype_core::Result<T>,
) -> Result<(Document, T), StoreError> {
    match catch_unwind(AssertUnwindSafe(|| work(&mut doc))) {
        Ok(done) => Ok((doc, done?)),
        Err(_) => {
            std::mem::forget(doc);
            Err("Loro panicked on what is stored".into())
        }
    }
}

/// The document that the snapshots and updates in `parts` make together,
/// in any order. Bytes that are none, or that Loro panics on, are an error.
pub fn restore<P: AsRef<[u8]>>(parts: impl IntoIterator<Item = P>) -> Result<Document, StoreError> {
    restore_with_schema(Schema::new(), parts)
}

/// Restores snapshots and updates into an editable document with the given schema.
///
/// Use the same schema as the editor to interpret built-in and custom blocks.
/// Like [`restore`], returns an error if Loro rejects a part or panics while importing it.
pub fn restore_with_schema<P: AsRef<[u8]>>(
    schema: Schema,
    parts: impl IntoIterator<Item = P>,
) -> Result<Document, StoreError> {
    let mut doc = Document::new(schema);
    // Only the import is guarded, not what gives the parts.
    for part in parts {
        let bytes = part.as_ref();
        (doc, ()) = guarded(doc, |doc| doc.import(bytes))?;
    }
    Ok(doc)
}

/// The fewest bytes that hold what the snapshots and updates in `parts`
/// do: one snapshot, and after it, if any, the changes among them that wait
/// for others not among them, which are in no snapshot.
pub fn merge<P: AsRef<[u8]>>(
    parts: impl IntoIterator<Item = P>,
) -> Result<Vec<Vec<u8>>, StoreError> {
    let export = |doc: &mut Document| Ok([Some(doc.export_snapshot()?), doc.export_waiting()?]);
    let (_, merged) = guarded(restore(parts)?, export)?;
    Ok(merged.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use lotype_core::{BlockSpec, Content, Document, Schema};

    #[test]
    fn a_restored_document_uses_the_supplied_schema() {
        let schema = Schema::builtin().block(BlockSpec::new("note", Content::Inline));
        let mut original = Document::new(schema.clone());
        let note = original.insert_block(None, 0, "note").unwrap();
        original.insert_text(note, 0, "custom text").unwrap();
        let snapshot = original.export_snapshot().unwrap();
        let mut restored = super::restore_with_schema(schema, [snapshot]).unwrap();
        restored.insert_text(note, 11, "!").unwrap();
        assert_eq!(restored.plain_text(note).unwrap(), "custom text!");
    }

    #[test]
    fn doc_id_supports_standard_string_traits() {
        use std::collections::HashSet;

        use super::DocId;

        let from_str = DocId::from("notes/1");
        let from_string = DocId::from(String::from("notes/1"));
        assert_eq!(from_str, from_string);
        assert_eq!(from_str.to_string(), "notes/1");
        assert_eq!(from_str.as_ref(), "notes/1");

        let mut set = HashSet::new();
        set.insert(from_str);
        assert!(set.contains("notes/1"));
    }
}
