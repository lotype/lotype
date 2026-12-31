//! High-level `Workspace` facade combining the `.lotypews/` bundle, SQLite store,
//! Loro manifest, FTS5/backlink index, and one-way Markdown mirror.

use std::path::Path;

use lotype_core::{Document, Schema};
use lotype_storage::{DocId, DocStore, SqliteStore, restore_with_schema};

use crate::{
    Backlink, MANIFEST_DOC_ID, Manifest, PageId, PageMeta, Result, SearchHit, TreeNode,
    WorkspaceBundle, WorkspaceIndex, markdown_io, wikilink,
};

const META_AUTO_MIRROR: &str = "auto_mirror_md";
const META_TRASH_PURGE_DAYS: &str = "trash_purge_days";

/// A local Lotype workspace backed by a `.lotypews/` bundle folder.
pub struct Workspace {
    bundle: WorkspaceBundle,
    store: SqliteStore,
    manifest: Manifest,
    index: WorkspaceIndex,
    schema: Schema,
}

impl Workspace {
    /// Opens an existing workspace bundle or initializes a new one at `root`.
    pub async fn open_or_create(root: impl AsRef<Path>, schema: Schema) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let bundle = run_blocking(move || WorkspaceBundle::open_or_create(root)).await?;
        Self::init(bundle, schema).await
    }

    /// Opens an existing workspace bundle at `root`, failing if `workspace.db` is missing.
    pub async fn open_existing(root: impl AsRef<Path>, schema: Schema) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let bundle = run_blocking(move || WorkspaceBundle::open_existing(root)).await?;
        Self::init(bundle, schema).await
    }

    async fn init(bundle: WorkspaceBundle, schema: Schema) -> Result<Self> {
        let db_path = bundle.db_path();
        let (store, index, purge_days) = run_blocking(move || {
            let store = SqliteStore::open(&db_path)?;
            let index = WorkspaceIndex::open(&db_path)?;
            let purge_days = index
                .get_meta(META_TRASH_PURGE_DAYS)
                .ok()
                .flatten()
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|&d| d > 0);
            Ok((store, index, purge_days))
        })
        .await?;
        let parts = store.load(&DocId::new(MANIFEST_DOC_ID)).await?;
        let manifest = if parts.is_empty() {
            Manifest::new()
        } else {
            Manifest::restore(parts)?
        };
        let mut workspace = Self {
            bundle,
            store,
            manifest,
            index,
            schema,
        };
        if let Some(days) = purge_days {
            let expired = workspace.manifest.purge_expired_trash(days)?;
            if !expired.is_empty() {
                workspace.save_manifest().await?;
                let index = workspace.index.clone();
                let vault = workspace.bundle.markdown_dir();
                run_blocking(move || {
                    for id in &expired {
                        index.remove_page(id)?;
                        markdown_io::remove_mirrored_page(&vault, id)?;
                    }
                    Ok(())
                })
                .await?;
            }
        }
        Ok(workspace)
    }

    /// Bundle paths and asset storage helpers.
    pub fn bundle(&self) -> &WorkspaceBundle {
        &self.bundle
    }

    /// Underlying SQLite [`SqliteStore`] (safe to clone into `AutoSaver`).
    pub fn store(&self) -> &SqliteStore {
        &self.store
    }

    /// Read-only access to the workspace manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Derived FTS5/backlink index.
    pub fn index(&self) -> &WorkspaceIndex {
        &self.index
    }

    /// Document schema used when opening or creating pages.
    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    /// Whether automatic one-way `.md` mirroring is enabled for this workspace.
    pub fn auto_mirror_enabled(&self) -> bool {
        self.index
            .get_meta(META_AUTO_MIRROR)
            .ok()
            .flatten()
            .is_some_and(|v| v == "true")
    }

    /// Enables or disables automatic one-way `.md` mirroring.
    pub fn set_auto_mirror_enabled(&self, enabled: bool) -> Result<()> {
        self.index
            .set_meta(META_AUTO_MIRROR, if enabled { "true" } else { "false" })
    }

    /// Returns optional Trash auto-purge age in days (`None` disables auto-purge).
    pub fn trash_purge_days(&self) -> Option<i64> {
        self.index
            .get_meta(META_TRASH_PURGE_DAYS)
            .ok()
            .flatten()
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|&d| d > 0)
    }

    /// Sets the Trash auto-purge age in days (`None` disables auto-purge).
    pub fn set_trash_purge_days(&self, days: Option<i64>) -> Result<()> {
        let value = days
            .filter(|&d| d > 0)
            .map(|d| d.to_string())
            .unwrap_or_default();
        self.index.set_meta(META_TRASH_PURGE_DAYS, &value)
    }

    /// Persists pending manifest changes into SQLite.
    pub async fn save_manifest(&mut self) -> Result<()> {
        if let Some(update) = self.manifest.export_pending_update()? {
            self.store
                .append_update(&DocId::new(MANIFEST_DOC_ID), &update)
                .await?;
            self.manifest.mark_saved();
        }
        Ok(())
    }

    /// Returns the collaboration link configured for `page_id`, if any.
    pub fn collab_link(&self, page_id: &PageId) -> Option<crate::CollabLink> {
        self.manifest.collab_link(page_id)
    }

    /// Updates or clears the collaboration link for `page_id` and persists the manifest.
    pub async fn set_collab_link(
        &mut self,
        page_id: &PageId,
        link: Option<crate::CollabLink>,
    ) -> Result<()> {
        self.manifest.set_collab_link(page_id, link)?;
        self.save_manifest().await
    }

    /// Creates a new page with an optional initial Markdown body, persists both
    /// the document and manifest, and updates the search/backlink index.
    pub async fn create_page(
        &mut self,
        parent: Option<&PageId>,
        title: impl Into<String>,
        initial_markdown: Option<&str>,
    ) -> Result<(PageMeta, Document)> {
        self.create_page_with_id(PageId::generate(), parent, title, initial_markdown)
            .await
    }

    /// Creates a new page with a predetermined [`PageId`] and optional initial Markdown body.
    pub async fn create_page_with_id(
        &mut self,
        id: PageId,
        parent: Option<&PageId>,
        title: impl Into<String>,
        initial_markdown: Option<&str>,
    ) -> Result<(PageMeta, Document)> {
        let mut doc = Document::new(self.schema.clone());
        if let Some(md) = initial_markdown
            && !md.trim().is_empty()
        {
            doc.insert_markdown(None, 0, md)?;
        }
        let snapshot = doc.export_snapshot()?;
        let meta = self.manifest.create_page_with_id(id, parent, title)?;
        self.store
            .replace_parts(&meta.id.doc_id(), &[snapshot])
            .await?;
        self.save_manifest().await?;
        self.index_and_mirror_doc(&meta, &doc, false).await?;
        Ok((meta, doc))
    }

    /// Loads a page's Loro [`Document`] from SQLite.
    pub async fn load_page(&self, page_id: &PageId) -> Result<Document> {
        let parts = self.store.load(&page_id.doc_id()).await?;
        if parts.is_empty() {
            return Ok(Document::new(self.schema.clone()));
        }
        Ok(restore_with_schema(self.schema.clone(), parts)?)
    }

    /// Saves a compacted snapshot of `doc` for `page_id`, updates `updated_at`,
    /// re-indexes FTS5/backlinks, and mirrors `.md` if enabled.
    pub async fn save_page_snapshot(&mut self, page_id: &PageId, doc: &Document) -> Result<()> {
        let mut parts = vec![doc.export_snapshot()?];
        if let Some(waiting) = doc.export_waiting()? {
            parts.push(waiting);
        }
        self.store.replace_parts(&page_id.doc_id(), &parts).await?;
        self.manifest.touch_page(page_id)?;
        self.save_manifest().await?;
        if let Some(meta) = self.manifest.page(page_id) {
            self.index_and_mirror_doc(&meta, doc, false).await?;
        }
        Ok(())
    }

    /// Renames a page in the manifest (never mutating other pages' documents).
    pub async fn rename_page(&mut self, page_id: &PageId, title: impl Into<String>) -> Result<()> {
        self.manifest.rename_page(page_id, title)?;
        self.save_manifest().await?;
        self.sync_meta_and_mirror(page_id, true, true).await
    }

    /// Updates a page's icon.
    pub async fn set_icon(&mut self, page_id: &PageId, icon: Option<&str>) -> Result<()> {
        self.manifest.set_icon(page_id, icon)?;
        self.save_manifest().await?;
        self.sync_meta_and_mirror(page_id, false, false).await
    }

    /// Updates a page's tags.
    pub async fn set_tags(&mut self, page_id: &PageId, tags: Vec<String>) -> Result<Vec<String>> {
        let clean = self.manifest.set_tags(page_id, tags)?;
        self.save_manifest().await?;
        self.sync_meta_and_mirror(page_id, true, false).await?;
        Ok(clean)
    }

    /// Sets a page's favorite flag.
    pub async fn set_favorite(&mut self, page_id: &PageId, favorite: bool) -> Result<()> {
        self.manifest.set_favorite(page_id, favorite)?;
        self.save_manifest().await?;
        self.sync_meta_and_mirror(page_id, false, false).await
    }

    /// Moves a page under `new_parent` (or root) at sibling `index`.
    pub async fn move_page(
        &mut self,
        page_id: &PageId,
        new_parent: Option<&PageId>,
        index: usize,
    ) -> Result<()> {
        self.manifest.move_page(page_id, new_parent, index)?;
        self.save_manifest().await
    }

    /// Moves a page (and its active descendants) to Trash.
    pub async fn trash_page(&mut self, page_id: &PageId) -> Result<Vec<PageId>> {
        let affected = self.manifest.trash_page(page_id)?;
        self.save_manifest().await?;
        let updates: Vec<(PageId, Option<PageMeta>)> = affected
            .iter()
            .map(|id| (id.clone(), self.manifest.page(id)))
            .collect();
        let index = self.index.clone();
        let vault = self.bundle.markdown_dir();
        run_blocking(move || {
            for (id, meta) in &updates {
                if let Some(meta) = meta {
                    index.update_page_meta(meta)?;
                }
                markdown_io::remove_mirrored_page(&vault, id)?;
            }
            Ok(())
        })
        .await?;
        Ok(affected)
    }

    /// Restores a page from Trash.
    pub async fn restore_page(&mut self, page_id: &PageId) -> Result<()> {
        self.manifest.restore_page(page_id)?;
        self.save_manifest().await?;
        if let Some(meta) = self.manifest.page(page_id) {
            let doc = self.load_page(page_id).await?;
            self.index_and_mirror_doc(&meta, &doc, true).await?;
        }
        Ok(())
    }

    /// Permanently deletes a page and its descendants from manifest and index.
    pub async fn delete_permanently(&mut self, page_id: &PageId) -> Result<Vec<PageId>> {
        let removed = self.manifest.delete_permanently(page_id)?;
        self.save_manifest().await?;
        let index = self.index.clone();
        let vault = self.bundle.markdown_dir();
        let removed_for_task = removed.clone();
        run_blocking(move || {
            for id in &removed_for_task {
                index.remove_page(id)?;
                markdown_io::remove_mirrored_page(&vault, id)?;
            }
            Ok(())
        })
        .await?;
        Ok(removed)
    }

    /// Mirrors every active page into `<ws>/markdown/`.
    pub async fn mirror_all_markdown(&self) -> Result<usize> {
        let vault = self.bundle.markdown_dir();
        let mut rendered = Vec::new();
        for meta in self.manifest.all_pages() {
            if meta.trashed_at.is_some() {
                continue;
            }
            let doc = self.load_page(&meta.id).await?;
            let md = markdown_io::render_page_markdown(&meta, &doc, &self.manifest);
            rendered.push((meta, md));
        }
        let count = rendered.len();
        run_blocking(move || {
            for (meta, md) in &rendered {
                markdown_io::remove_mirrored_page(&vault, &meta.id)?;
                markdown_io::write_mirrored_markdown(&vault, meta, md)?;
            }
            Ok(())
        })
        .await?;
        Ok(count)
    }

    /// Imports a `.md` file from disk as a new page under `parent`.
    pub async fn import_markdown_file(
        &mut self,
        path: &Path,
        parent: Option<&PageId>,
    ) -> Result<PageMeta> {
        let path = path.to_path_buf();
        let (fm, title, body) =
            run_blocking(move || markdown_io::read_markdown_file(&path)).await?;
        let (meta, _) = self.create_page(parent, title, Some(&body)).await?;
        if fm.icon.is_some() {
            self.set_icon(&meta.id, fm.icon.as_deref()).await?;
        }
        if !fm.tags.is_empty() {
            self.set_tags(&meta.id, fm.tags).await?;
        }
        if fm.favorite {
            self.set_favorite(&meta.id, true).await?;
        }
        Ok(self.manifest.page(&meta.id).unwrap_or(meta))
    }

    async fn auto_mirror_flag(&self) -> bool {
        let index = self.index.clone();
        run_blocking(move || {
            Ok(index
                .get_meta(META_AUTO_MIRROR)
                .ok()
                .flatten()
                .is_some_and(|v| v == "true"))
        })
        .await
        .unwrap_or(false)
    }

    async fn index_and_mirror_doc(
        &self,
        meta: &PageMeta,
        doc: &Document,
        clean_stale: bool,
    ) -> Result<()> {
        let (body, links) = WorkspaceIndex::extract_doc_payload(doc);
        let mirror_md = self
            .auto_mirror_flag()
            .await
            .then(|| markdown_io::render_page_markdown(meta, doc, &self.manifest));
        let index = self.index.clone();
        let vault = self.bundle.markdown_dir();
        let meta = meta.clone();
        run_blocking(move || {
            index.write_page_index(&meta, &body, &links)?;
            if let Some(md) = mirror_md {
                if clean_stale {
                    markdown_io::remove_mirrored_page(&vault, &meta.id)?;
                }
                markdown_io::write_mirrored_markdown(&vault, &meta, &md)?;
            }
            Ok(())
        })
        .await
    }

    async fn sync_meta_and_mirror(
        &self,
        page_id: &PageId,
        update_index: bool,
        clean_stale: bool,
    ) -> Result<()> {
        let Some(meta) = self.manifest.page(page_id) else {
            return Ok(());
        };
        let mirror_md = if self.auto_mirror_flag().await && meta.trashed_at.is_none() {
            let doc = self.load_page(page_id).await?;
            Some(markdown_io::render_page_markdown(
                &meta,
                &doc,
                &self.manifest,
            ))
        } else {
            None
        };
        let index = self.index.clone();
        let vault = self.bundle.markdown_dir();
        run_blocking(move || {
            if update_index {
                index.update_page_meta(&meta)?;
            }
            if let Some(md) = mirror_md {
                if clean_stale {
                    markdown_io::remove_mirrored_page(&vault, &meta.id)?;
                }
                markdown_io::write_mirrored_markdown(&vault, &meta, &md)?;
            }
            Ok(())
        })
        .await
    }

    /// Resolves an existing page by ID or title, or creates a new one if missing.
    pub async fn resolve_or_create_page(
        &mut self,
        page_id: Option<&PageId>,
        title: &str,
    ) -> Result<PageMeta> {
        if let Some(id) = page_id {
            if let Some(meta) = self.manifest.page(id) {
                if meta.trashed_at.is_none() {
                    return Ok(meta);
                }
            } else {
                if let Some(existing) = self.manifest.find_by_title(title) {
                    return Ok(existing);
                }
                let (meta, _) = self
                    .create_page_with_id(id.clone(), None, title, None)
                    .await?;
                return Ok(meta);
            }
        }
        if let Some(existing) = self.manifest.find_by_title(title) {
            return Ok(existing);
        }
        let (meta, _) = self.create_page(None, title, None).await?;
        Ok(meta)
    }

    /// Re-indexes outgoing wikilinks and full-text content for an already-loaded document.
    pub fn reindex_doc(&self, page_id: &PageId, doc: &Document) -> Result<()> {
        if let Some(meta) = self.manifest.page(page_id) {
            self.index.reindex_page(&meta, doc)?;
        }
        Ok(())
    }

    /// Returns the active sidebar page tree.
    pub fn active_tree(&self) -> Vec<TreeNode> {
        self.manifest.active_tree()
    }

    /// Searches active pages using FTS5 and optional tag filter.
    pub fn search(
        &self,
        query: &str,
        tag_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        self.index.search(query, tag_filter, limit)
    }

    /// Lists incoming wikilinks to `page_id`.
    pub fn backlinks_to(&self, page_id: &PageId) -> Result<Vec<Backlink>> {
        self.index.backlinks_to(page_id)
    }

    /// Seeds a welcome workspace when the manifest is empty.
    pub async fn seed_welcome_if_empty(&mut self) -> Result<Option<PageMeta>> {
        if !self.manifest.all_pages().is_empty() {
            return Ok(None);
        }
        let (welcome, mut doc) = self
            .create_page(None, "Welcome to Lotype", Some(WELCOME_MARKDOWN))
            .await?;
        self.set_icon(&welcome.id, Some("📘")).await?;
        self.set_tags(&welcome.id, vec!["guide".into(), "getting-started".into()])
            .await?;
        self.set_favorite(&welcome.id, true).await?;

        let (tips, _) = self
            .create_page(Some(&welcome.id), "Shortcuts & Tips", Some(TIPS_MARKDOWN))
            .await?;
        self.set_icon(&tips.id, Some("⌨️")).await?;

        // Insert a live wikilink pointing to the child page.
        let count = doc.children(None)?.len();
        if let Ok(p) = doc.insert_block(None, count, lotype_core::block::PARAGRAPH) {
            doc.insert_text(p, 0, "Next step: ").ok();
            let atom = wikilink::make_atom(tips.id.as_str(), &tips.title);
            doc.insert_spans(p, 11, &[lotype_core::Span::atom(atom, Default::default())])
                .ok();
            self.save_page_snapshot(&welcome.id, &doc).await?;
        }
        Ok(Some(self.manifest.page(&welcome.id).unwrap_or(welcome)))
    }
}

async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| crate::WorkspaceError::Index(format!("blocking task failed: {err}")))?
}

const WELCOME_MARKDOWN: &str = r#"# Welcome to Lotype

A native block-based notes app built on **Loro CRDT** and **GPUI** — no browser, no WebView.

- Type `/` at the start of a line for blocks (headings, lists, tables, code, math, Mermaid diagrams).
- Type `[[` to link another page or create a new one on the fly.
- Press `⌘K` to search pages and run quick commands.
- Press `⌘J` to open the AI panel once configured in Settings (`⌘,`).

> [!TIP]
> All pages live inside your workspace folder (`workspace.db` + `assets/`). You can also enable one-way `.md` mirroring from Settings.
"#;

const TIPS_MARKDOWN: &str = r#"# Shortcuts & Tips

| Action | Shortcut |
| --- | --- |
| Command Palette | `⌘K` (`Ctrl+K`) |
| Search Full Text | `⇧⌘F` (`Ctrl+Shift+F`) |
| Toggle Sidebar | `⌘B` (`Ctrl+B`) |
| Toggle Inspector | `⌥⌘B` (`Ctrl+Alt+B`) |
| Outline Tab | `⇧⌘O` (`Ctrl+Shift+O`) |
| Properties Tab | `⌘;` (`Ctrl+;`) |
| Backlinks Tab | `⌥⌘L` (`Ctrl+Alt+L`) |
| AI Chat Tab | `⌘J` (`Ctrl+J`) |
| Focus Mode | `⇧⌘\` (`Ctrl+Shift+\`) |
| Export PDF / DOCX | `⇧⌘E` (`Ctrl+Shift+E`) |
| Settings | `⌘,` (`Ctrl+,`) |
"#;
