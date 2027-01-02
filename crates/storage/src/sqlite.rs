use std::path::Path;
use std::sync::Arc;

use rusqlite::{Connection, TransactionBehavior, params};
use tokio::sync::Mutex;

use crate::{DocId, DocStore, StoreError, merge};

/// Documents in a SQLite database: every update as a row, and the rows of a
/// document made one snapshot whenever it is loaded. Clones share the
/// database.
#[derive(Debug, Clone)]
pub struct SqliteStore(Arc<Mutex<Connection>>);

impl SqliteStore {
    /// Opens the database at `path`, and makes it when there is none.
    /// `":memory:"` is one that goes with the store.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        let db = Connection::open(path)?;
        if path != Path::new(":memory:") {
            // Set busy_timeout before switching journal_mode so concurrent opens
            // wait for the lock instead of failing immediately with SQLITE_BUSY.
            // WAL lets a workspace open a second read/index connection on the
            // same database file without blocking writers.
            db.execute_batch(
                "PRAGMA busy_timeout = 5000;
                 PRAGMA journal_mode = WAL;
                 PRAGMA synchronous = NORMAL;",
            )?;
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS lotype_updates (
                id INTEGER PRIMARY KEY,
                doc TEXT NOT NULL,
                bytes BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS lotype_updates_doc ON lotype_updates (doc);",
        )?;
        Ok(Self(Arc::new(Mutex::new(db))))
    }

    /// Atomically replaces all stored rows of `doc` with `parts` inside a single
    /// `IMMEDIATE` transaction.
    pub async fn replace_parts(&self, doc: &DocId, parts: &[Vec<u8>]) -> Result<(), StoreError> {
        let (doc, parts) = (doc.as_str().to_owned(), parts.to_vec());
        self.run(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("DELETE FROM lotype_updates WHERE doc = ?1", [&doc])?;
            {
                let mut stmt =
                    tx.prepare("INSERT INTO lotype_updates (doc, bytes) VALUES (?1, ?2)")?;
                for part in &parts {
                    stmt.execute(params![&doc, part])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// SQLite blocks, so it runs where blocking is allowed.
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        // Wait on the executor. The worker owns the guard until the operation
        // ends, including when its caller cancels the wait for the result.
        let mut db = Arc::clone(&self.0).lock_owned().await;
        tokio::task::spawn_blocking(move || work(&mut db)).await?
    }
}

impl DocStore for SqliteStore {
    async fn load(&self, doc: &DocId) -> Result<Vec<Vec<u8>>, StoreError> {
        let doc = doc.as_str().to_owned();
        self.run(move |db| {
            let rows = read_rows(db, &doc)?;
            if rows.len() < 2 {
                return Ok(rows);
            }
            // Take a write lock before re-reading so another connection writing
            // concurrently cannot cause compaction to overwrite newer rows.
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let rows = read_rows(&tx, &doc)?;
            if rows.len() < 2 {
                return Ok(rows);
            }
            let merged = merge(&rows)?;
            if merged == rows {
                return Ok(merged);
            }
            tx.execute("DELETE FROM lotype_updates WHERE doc = ?1", [&doc])?;
            {
                let mut stmt =
                    tx.prepare("INSERT INTO lotype_updates (doc, bytes) VALUES (?1, ?2)")?;
                for bytes in &merged {
                    stmt.execute(params![&doc, bytes])?;
                }
            }
            tx.commit()?;
            Ok(merged)
        })
        .await
    }

    async fn append_update(&self, doc: &DocId, update: &[u8]) -> Result<(), StoreError> {
        let (doc, update) = (doc.as_str().to_owned(), update.to_vec());
        self.run(move |db| {
            db.execute(
                "INSERT INTO lotype_updates (doc, bytes) VALUES (?1, ?2)",
                params![doc, update],
            )?;
            Ok(())
        })
        .await
    }

    async fn append_updates(&self, doc: &DocId, updates: &[Vec<u8>]) -> Result<(), StoreError> {
        if updates.is_empty() {
            return Ok(());
        }
        let (doc, updates) = (doc.as_str().to_owned(), updates.to_vec());
        self.run(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            {
                let mut stmt =
                    tx.prepare("INSERT INTO lotype_updates (doc, bytes) VALUES (?1, ?2)")?;
                for update in &updates {
                    stmt.execute(params![&doc, update])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }
}

fn read_rows(db: &Connection, doc: &str) -> Result<Vec<Vec<u8>>, rusqlite::Error> {
    db.prepare("SELECT bytes FROM lotype_updates WHERE doc = ?1 ORDER BY id")?
        .query_map([doc], |row| row.get(0))?
        .collect()
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::sync::mpsc;
    use std::task::Poll;
    use std::time::Duration;

    use super::SqliteStore;

    #[test]
    fn waiting_for_sqlite_leaves_a_worker_free_after_the_caller_cancels() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(2)
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let deadline = Duration::from_secs(2);
            let store = SqliteStore::open(":memory:").unwrap();
            let (entered, running) = tokio::sync::oneshot::channel();
            let (release, wait) = mpsc::channel();
            let first_store = store.clone();
            let first = tokio::spawn(async move {
                first_store
                    .run(move |_| {
                        entered.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(10))
                            .expect("SQLite worker was not released");
                        Ok(())
                    })
                    .await
            });
            tokio::time::timeout(deadline, running)
                .await
                .expect("SQLite worker did not start")
                .unwrap();
            first.abort();
            assert!(first.await.unwrap_err().is_cancelled());

            let mut queued = std::pin::pin!(store.run(|_| Ok(())));
            let waiting = poll_fn(|cx| Poll::Ready(queued.as_mut().poll(cx).is_pending())).await;
            let spare = tokio::time::timeout(deadline, tokio::task::spawn_blocking(|| ())).await;
            release.send(()).unwrap();

            assert!(waiting);
            assert!(matches!(spare, Ok(Ok(()))));
            tokio::time::timeout(deadline, queued)
                .await
                .expect("queued SQLite operation did not finish after releasing the first worker")
                .unwrap();
        });
    }

    #[test]
    fn replace_parts_atomically_replaces_prior_updates() {
        use crate::{DocId, DocStore};

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let store = SqliteStore::open(":memory:").unwrap();
            let doc = DocId::new("page:1");
            store.append_update(&doc, b"old-1").await.unwrap();
            store.append_update(&doc, b"old-2").await.unwrap();
            store.append_update(&doc, b"old-3").await.unwrap();

            let replacement = vec![b"snap-1".to_vec(), b"wait-1".to_vec()];
            store.replace_parts(&doc, &replacement).await.unwrap();

            let guard = store.0.lock().await;
            let rows: Vec<Vec<u8>> = guard
                .prepare("SELECT bytes FROM lotype_updates WHERE doc = ?1 ORDER BY id")
                .unwrap()
                .query_map([doc.as_str()], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(rows, replacement);
            drop(guard);

            // Empty replacement removes all stored rows for the doc.
            store.replace_parts(&doc, &[]).await.unwrap();
            assert!(store.load(&doc).await.unwrap().is_empty());
        });
    }

    #[test]
    fn load_skips_rewrite_when_already_compacted_and_reads_single_row_in_query_only_mode() {
        use lotype_core::test_support::build;
        use lotype_core::{blocks, p};

        use crate::{DocId, DocStore};

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let store = SqliteStore::open(":memory:").unwrap();
            let single = DocId::new("single");
            let (mut doc, _) = build(blocks![p!["base"]]);
            let snap = doc.export_snapshot().unwrap();
            store.append_update(&single, &snap).await.unwrap();

            // Single-row load must succeed even when SQLite forbids writes.
            store
                .0
                .lock()
                .await
                .execute_batch("PRAGMA query_only = ON;")
                .unwrap();
            assert_eq!(store.load(&single).await.unwrap(), vec![snap]);
            store
                .0
                .lock()
                .await
                .execute_batch("PRAGMA query_only = OFF;")
                .unwrap();

            // `[snapshot, waiting]` rows that merge to identical bytes must not be rewritten.
            let waiting_id = DocId::new("waiting");
            let block = doc.blocks()[0];
            doc.insert_text(block, 4, " one").unwrap();
            let v1 = doc.version();
            doc.insert_text(block, 8, " two").unwrap();
            let second = doc.export_updates(&v1).unwrap();
            let (base, _) = build(blocks![p!["base"]]);
            store
                .replace_parts(&waiting_id, &[base.export_snapshot().unwrap(), second])
                .await
                .unwrap();
            let merged_once = store.load(&waiting_id).await.unwrap();
            assert_eq!(merged_once.len(), 2);

            let row_ids = |conn: &rusqlite::Connection| -> Vec<i64> {
                conn.prepare("SELECT id FROM lotype_updates WHERE doc = ?1 ORDER BY id")
                    .unwrap()
                    .query_map([waiting_id.as_str()], |r| r.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap()
            };
            let ids_before = row_ids(&*store.0.lock().await);
            let merged_twice = store.load(&waiting_id).await.unwrap();
            let ids_after = row_ids(&*store.0.lock().await);
            assert_eq!(merged_twice, merged_once);
            assert_eq!(ids_after, ids_before);
        });
    }
}
