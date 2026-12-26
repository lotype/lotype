//! Derived SQLite WAL index on `workspace.db` for FTS5 full-text search,
//! wikilink backlinks, tag listing, and per-workspace settings metadata.

use std::path::Path;
use std::sync::{Arc, Mutex};

use lotype_core::Document;
use rusqlite::{Connection, TransactionBehavior, params};

use crate::{PageId, PageMeta, Result, WorkspaceError, wikilink};

/// A single full-text search match returned by [`WorkspaceIndex::search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// Matched page identifier.
    pub page_id: PageId,
    /// Page title at index time.
    pub title: String,
    /// Highlighted or truncated text snippet.
    pub snippet: String,
    /// Tags stored on the page.
    pub tags: Vec<String>,
}

/// An incoming wikilink pointing to a target page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlink {
    /// Page containing the link.
    pub source_page_id: PageId,
    /// Title of the source page.
    pub source_title: String,
    /// Serialized `BlockId` of the block containing the link.
    pub block_id: String,
    /// Plain-text excerpt of the containing block.
    pub snippet: String,
}

/// Secondary SQLite index stored alongside `lotype_updates` in `workspace.db`.
#[derive(Clone)]
pub struct WorkspaceIndex {
    conn: Arc<Mutex<Connection>>,
}

impl WorkspaceIndex {
    /// Opens the index connection at `db_path` (in WAL mode for files) and
    /// ensures all index tables exist.
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        let path = db_path.as_ref();
        let conn = Connection::open(path)?;
        if path != Path::new(":memory:") {
            conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA busy_timeout = 5000;
                 PRAGMA synchronous = NORMAL;",
            )?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS pages_index (
                page_id    TEXT PRIMARY KEY,
                title      TEXT NOT NULL,
                tags_json  TEXT NOT NULL,
                trashed    INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS pages_fts USING fts5(
                page_id UNINDEXED,
                title,
                body,
                tags,
                tokenize = 'unicode61'
            );

            CREATE TABLE IF NOT EXISTS backlinks (
                source_page_id TEXT NOT NULL,
                target_page_id TEXT NOT NULL,
                block_id       TEXT NOT NULL,
                snippet        TEXT NOT NULL,
                PRIMARY KEY (source_page_id, target_page_id, block_id)
            );
            CREATE INDEX IF NOT EXISTS backlinks_target ON backlinks (target_page_id);

            CREATE TABLE IF NOT EXISTS workspace_meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| WorkspaceError::Index("workspace index lock poisoned".into()))
    }

    /// Re-indexes metadata, full-text body, and outgoing backlinks for `meta`.
    pub fn reindex_page(&self, meta: &PageMeta, doc: &Document) -> Result<()> {
        let (body, links) = Self::extract_doc_payload(doc);
        self.write_page_index(meta, &body, &links)
    }

    /// Extracts plain-text body and outgoing wikilinks from `doc` on the caller thread
    /// so SQLite writes can run inside `spawn_blocking`.
    pub(crate) fn extract_doc_payload(doc: &Document) -> (String, Vec<wikilink::ExtractedLink>) {
        let body = wikilink::inline_content_blocks(doc)
            .into_iter()
            .filter_map(|id| doc.plain_text(id).ok())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let links = wikilink::extract_links(doc);
        (body, links)
    }

    /// Writes pre-extracted document body and wikilinks into `pages_index`, `pages_fts`,
    /// and `backlinks` inside a single SQLite transaction.
    pub(crate) fn write_page_index(
        &self,
        meta: &PageMeta,
        body: &str,
        links: &[wikilink::ExtractedLink],
    ) -> Result<()> {
        let tags_json =
            serde_json::to_string(&meta.tags).map_err(|e| WorkspaceError::Index(e.to_string()))?;
        let tags_text = meta.tags.join(" ");
        let trashed = i64::from(meta.trashed_at.is_some());

        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO pages_index (page_id, title, tags_json, trashed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(page_id) DO UPDATE SET
                 title = excluded.title,
                 tags_json = excluded.tags_json,
                 trashed = excluded.trashed,
                 updated_at = excluded.updated_at",
            params![
                meta.id.as_str(),
                meta.title,
                tags_json,
                trashed,
                meta.updated_at
            ],
        )?;
        tx.execute(
            "DELETE FROM pages_fts WHERE page_id = ?1",
            [meta.id.as_str()],
        )?;
        if meta.trashed_at.is_none() {
            tx.execute(
                "INSERT INTO pages_fts (page_id, title, body, tags) VALUES (?1, ?2, ?3, ?4)",
                params![meta.id.as_str(), meta.title, body, tags_text],
            )?;
        }
        tx.execute(
            "DELETE FROM backlinks WHERE source_page_id = ?1",
            [meta.id.as_str()],
        )?;
        if meta.trashed_at.is_none() {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO backlinks (source_page_id, target_page_id, block_id, snippet)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for link in links {
                stmt.execute(params![
                    meta.id.as_str(),
                    &link.target_page_id,
                    link.block_id.to_string(),
                    &link.snippet
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Updates only metadata (title/tags/trashed) without re-reading document content.
    pub fn update_page_meta(&self, meta: &PageMeta) -> Result<()> {
        let tags_json =
            serde_json::to_string(&meta.tags).map_err(|e| WorkspaceError::Index(e.to_string()))?;
        let trashed = i64::from(meta.trashed_at.is_some());
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO pages_index (page_id, title, tags_json, trashed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(page_id) DO UPDATE SET
                 title = excluded.title,
                 tags_json = excluded.tags_json,
                 trashed = excluded.trashed,
                 updated_at = excluded.updated_at",
            params![
                meta.id.as_str(),
                meta.title,
                tags_json,
                trashed,
                meta.updated_at
            ],
        )?;
        if meta.trashed_at.is_some() {
            tx.execute(
                "DELETE FROM pages_fts WHERE page_id = ?1",
                [meta.id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM backlinks WHERE source_page_id = ?1",
                [meta.id.as_str()],
            )?;
        } else {
            tx.execute(
                "UPDATE pages_fts SET title = ?2, tags = ?3 WHERE page_id = ?1",
                params![meta.id.as_str(), meta.title, meta.tags.join(" ")],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes all index rows belonging to `page_id`.
    pub fn remove_page(&self, page_id: &PageId) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM pages_index WHERE page_id = ?1",
            [page_id.as_str()],
        )?;
        tx.execute(
            "DELETE FROM pages_fts WHERE page_id = ?1",
            [page_id.as_str()],
        )?;
        tx.execute(
            "DELETE FROM backlinks WHERE source_page_id = ?1 OR target_page_id = ?1",
            [page_id.as_str()],
        )?;
        tx.execute(
            "DELETE FROM lotype_updates WHERE doc = ?1",
            [page_id.doc_id().as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Searches active pages via FTS5, optionally restricting by a single tag.
    pub fn search(
        &self,
        query: &str,
        tag_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let conn = self.lock()?;
        let trimmed = query.trim();
        let normalized_tag = tag_filter
            .map(|f| f.trim().trim_start_matches('#'))
            .filter(|f| !f.is_empty());
        let max_hits = limit.max(1);
        let sql_limit = if normalized_tag.is_some() {
            -1_i64
        } else {
            i64::try_from(max_hits).unwrap_or(50)
        };

        if trimmed.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT page_id, title, tags_json
                 FROM pages_index
                 WHERE trashed = 0
                 ORDER BY updated_at DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map([sql_limit], |row| {
                let id: String = row.get(0)?;
                let title: String = row.get(1)?;
                let tags_json: String = row.get(2)?;
                Ok((id, title, tags_json))
            })?;
            let mut hits = Vec::new();
            for row in rows {
                let (id, title, tags_json) = row?;
                let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
                if matches_tag(&tags, normalized_tag) {
                    hits.push(SearchHit {
                        page_id: PageId::new(id),
                        title,
                        snippet: String::new(),
                        tags,
                    });
                    if hits.len() >= max_hits {
                        break;
                    }
                }
            }
            return Ok(hits);
        }

        let fts_query = build_fts_query(trimmed);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(
            "SELECT f.page_id, p.title, snippet(pages_fts, 2, '', '', '…', 18), p.tags_json
             FROM pages_fts f
             JOIN pages_index p ON p.page_id = f.page_id
             WHERE pages_fts MATCH ?1 AND p.trashed = 0
             ORDER BY bm25(pages_fts)
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![fts_query, sql_limit], |row| {
            let id: String = row.get(0)?;
            let title: String = row.get(1)?;
            let snippet: String = row.get(2)?;
            let tags_json: String = row.get(3)?;
            Ok((id, title, snippet, tags_json))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            let (id, title, snippet, tags_json) = row?;
            let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
            if matches_tag(&tags, normalized_tag) {
                hits.push(SearchHit {
                    page_id: PageId::new(id),
                    title,
                    snippet,
                    tags,
                });
                if hits.len() >= max_hits {
                    break;
                }
            }
        }
        Ok(hits)
    }

    /// Lists active pages containing a wikilink to `target`.
    pub fn backlinks_to(&self, target: &PageId) -> Result<Vec<Backlink>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT b.source_page_id, COALESCE(p.title, ''), b.block_id, b.snippet
             FROM backlinks b
             LEFT JOIN pages_index p ON p.page_id = b.source_page_id
             WHERE b.target_page_id = ?1 AND COALESCE(p.trashed, 0) = 0
             ORDER BY p.title COLLATE NOCASE, b.block_id",
        )?;
        let rows = stmt.query_map([target.as_str()], |row| {
            Ok(Backlink {
                source_page_id: PageId::new(row.get::<_, String>(0)?),
                source_title: row.get(1)?,
                block_id: row.get(2)?,
                snippet: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Returns all unique tags across active pages, sorted alphabetically.
    pub fn all_tags(&self) -> Result<Vec<String>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT tags_json FROM pages_index WHERE trashed = 0")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut tags = Vec::new();
        for row in rows {
            let parsed: Vec<String> = serde_json::from_str(&row?).unwrap_or_default();
            for tag in parsed {
                if !tags
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(&tag))
                {
                    tags.push(tag);
                }
            }
        }
        tags.sort_by_key(|a| a.to_lowercase());
        Ok(tags)
    }

    /// Reads a key from the per-workspace metadata table (non-secret settings).
    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT value FROM workspace_meta WHERE key = ?1")?;
        let mut rows = stmt.query([key])?;
        match rows.next()? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => Ok(None),
        }
    }

    /// Writes a key-value pair into the per-workspace metadata table.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO workspace_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

fn matches_tag(tags: &[String], filter: Option<&str>) -> bool {
    let Some(filter) = filter
        .map(|f| f.trim().trim_start_matches('#'))
        .filter(|f| !f.is_empty())
    else {
        return true;
    };
    tags.iter().any(|t| t.eq_ignore_ascii_case(filter))
}

/// Converts arbitrary user input into a safe FTS5 prefix query matching `unicode61` tokens.
fn build_fts_query(input: &str) -> String {
    input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| format!("\"{token}\"*"))
        .collect::<Vec<_>>()
        .join(" ")
}
