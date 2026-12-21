//! Loro-backed workspace manifest storing page hierarchy, ordering, Trash state,
//! and built-in page properties (`title`, `icon`, `tags`, `favorite`, timestamps).

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{SystemTime, UNIX_EPOCH};

use loro::{LoroDoc, LoroMap, LoroTree, LoroValue, TreeID, TreeParentId, VersionVector};
use lotype_storage::DocId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Result, WorkspaceError};

/// Document ID used to store the workspace manifest inside `workspace.db`.
pub const MANIFEST_DOC_ID: &str = "__manifest__";

const TREE_NAME: &str = "pages";
const KEY_PAGE_ID: &str = "page_id";
const KEY_TITLE: &str = "title";
const KEY_ICON: &str = "icon";
const KEY_TAGS: &str = "tags";
const KEY_FAVORITE: &str = "favorite";
const KEY_CREATED_AT: &str = "created_at";
const KEY_UPDATED_AT: &str = "updated_at";
const KEY_TRASHED_AT: &str = "trashed_at";

/// Stable identifier of a page across renames, moves, and sync.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PageId(String);

impl PageId {
    /// Generates a new random UUID v4 page identifier.
    pub fn generate() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    /// Wraps an existing page identifier string.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the identifier as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Maps this page to its [`DocId`] inside `lotype-storage`.
    pub fn doc_id(&self) -> DocId {
        DocId::new(format!("page:{}", self.0))
    }

    /// Returns a short 8-char prefix suitable for disambiguating filenames.
    pub fn short(&self) -> &str {
        let len = self.0.len().min(8);
        &self.0[..len]
    }
}

/// Built-in metadata stored per page in the workspace manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageMeta {
    /// Stable identifier.
    pub id: PageId,
    /// Display title.
    pub title: String,
    /// Optional emoji or icon identifier.
    pub icon: Option<String>,
    /// Flat tag names (without leading `#`).
    pub tags: Vec<String>,
    /// Whether the page appears in the sidebar Favorites section.
    pub favorite: bool,
    /// Creation timestamp (Unix epoch milliseconds).
    pub created_at: i64,
    /// Last modification timestamp (Unix epoch milliseconds).
    pub updated_at: i64,
    /// Timestamp when moved to Trash (Unix epoch milliseconds), or `None` if active.
    pub trashed_at: Option<i64>,
}

/// One node in the sidebar page tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    /// Metadata of this page.
    pub meta: PageMeta,
    /// Active child pages in display order.
    pub children: Vec<TreeNode>,
}

/// Current Unix epoch timestamp in milliseconds.
pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// CRDT-backed workspace page tree and metadata store.
pub struct Manifest {
    doc: LoroDoc,
    saved_version: VersionVector,
    nodes: HashMap<PageId, TreeID>,
}

impl Manifest {
    /// Creates an empty manifest.
    pub fn new() -> Self {
        let doc = LoroDoc::new();
        let tree = doc.get_tree(TREE_NAME);
        tree.enable_fractional_index(0);
        let saved_version = doc.oplog_vv();
        Self {
            doc,
            saved_version,
            nodes: HashMap::new(),
        }
    }

    /// Restores a manifest from raw Loro snapshots/updates stored in SQLite.
    pub fn restore<P: AsRef<[u8]>>(parts: impl IntoIterator<Item = P>) -> Result<Self> {
        let doc = LoroDoc::new();
        doc.get_tree(TREE_NAME).enable_fractional_index(0);
        for part in parts {
            let bytes = part.as_ref();
            let res = catch_unwind(AssertUnwindSafe(|| doc.import(bytes)));
            match res {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => return Err(WorkspaceError::Storage(Box::new(err))),
                Err(_) => {
                    std::mem::forget(doc);
                    return Err(WorkspaceError::Manifest(
                        "Loro panicked on manifest import".into(),
                    ));
                }
            }
        }
        doc.get_tree(TREE_NAME).enable_fractional_index(0);
        let saved_version = doc.oplog_vv();
        let mut manifest = Self {
            doc,
            saved_version,
            nodes: HashMap::new(),
        };
        manifest.rebuild_node_index();
        Ok(manifest)
    }

    fn tree(&self) -> LoroTree {
        self.doc.get_tree(TREE_NAME)
    }

    fn rebuild_node_index(&mut self) {
        self.nodes.clear();
        let tree = self.tree();
        for node_id in tree.nodes() {
            // `LoroTree::nodes()` includes deleted nodes; skip them so
            // permanently deleted pages never resurrect on reopen.
            if tree.is_node_deleted(&node_id).unwrap_or(true) {
                continue;
            }
            if let Ok(meta) = tree.get_meta(node_id)
                && let Some(id) = read_string(&meta, KEY_PAGE_ID)
            {
                self.nodes.insert(PageId::new(id), node_id);
            }
        }
    }

    /// Exports incremental manifest updates since the last call to [`Self::mark_saved`].
    pub fn export_pending_update(&self) -> Result<Option<Vec<u8>>> {
        if self.doc.oplog_vv() == self.saved_version {
            return Ok(None);
        }
        let bytes = self
            .doc
            .export(loro::ExportMode::updates(&self.saved_version))
            .map_err(|err| WorkspaceError::Storage(Box::new(err)))?;
        Ok((!bytes.is_empty()).then_some(bytes))
    }

    /// Records the current oplog version as persisted.
    pub fn mark_saved(&mut self) {
        self.saved_version = self.doc.oplog_vv();
    }

    /// Creates a new page under `parent` (or at root) and returns its [`PageMeta`].
    pub fn create_page(
        &mut self,
        parent: Option<&PageId>,
        title: impl Into<String>,
    ) -> Result<PageMeta> {
        let id = PageId::generate();
        self.create_page_with_id(id, parent, title)
    }

    /// Creates a new page with a predetermined [`PageId`].
    pub fn create_page_with_id(
        &mut self,
        id: PageId,
        parent: Option<&PageId>,
        title: impl Into<String>,
    ) -> Result<PageMeta> {
        let tree = self.tree();
        let parent_id = match parent {
            Some(pid) => TreeParentId::Node(self.node_of(pid)?),
            None => TreeParentId::Root,
        };
        let node = tree
            .create(parent_id)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        let now = now_millis();
        let title = title.into();
        let meta = tree
            .get_meta(node)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        meta.insert(KEY_PAGE_ID, id.as_str())
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        meta.insert(KEY_TITLE, title.as_str())
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        meta.insert(KEY_FAVORITE, false)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        meta.insert(KEY_CREATED_AT, now)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        meta.insert(KEY_UPDATED_AT, now)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        meta.insert(KEY_TAGS, LoroValue::List(Vec::new().into()))
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        self.doc.commit();
        self.nodes.insert(id.clone(), node);
        Ok(PageMeta {
            id,
            title,
            icon: None,
            tags: Vec::new(),
            favorite: false,
            created_at: now,
            updated_at: now,
            trashed_at: None,
        })
    }

    fn node_of(&self, id: &PageId) -> Result<TreeID> {
        self.nodes
            .get(id)
            .copied()
            .ok_or_else(|| WorkspaceError::PageNotFound(id.0.clone()))
    }

    /// Reads metadata for `id`.
    pub fn page(&self, id: &PageId) -> Option<PageMeta> {
        let node = *self.nodes.get(id)?;
        self.read_node_meta(node)
    }

    /// Returns metadata for all pages (active and trashed).
    pub fn all_pages(&self) -> Vec<PageMeta> {
        self.nodes
            .values()
            .filter_map(|node| self.read_node_meta(*node))
            .collect()
    }

    /// Finds an active page ID by exact case-insensitive title match.
    pub fn find_by_title(&self, title: &str) -> Option<PageMeta> {
        let needle = title.trim().to_lowercase();
        self.all_pages()
            .into_iter()
            .find(|p| p.trashed_at.is_none() && p.title.trim().to_lowercase() == needle)
    }

    /// Updates a page's title and `updated_at` timestamp.
    pub fn rename_page(&mut self, id: &PageId, title: impl Into<String>) -> Result<()> {
        let meta = self.meta_map(id)?;
        let title = title.into();
        meta.insert(KEY_TITLE, title.as_str())
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        touch(&meta)?;
        self.doc.commit();
        Ok(())
    }

    /// Updates a page's optional icon.
    pub fn set_icon(&mut self, id: &PageId, icon: Option<&str>) -> Result<()> {
        let meta = self.meta_map(id)?;
        match icon.filter(|s| !s.is_empty()) {
            Some(icon) => meta.insert(KEY_ICON, icon),
            None => meta.delete(KEY_ICON),
        }
        .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        touch(&meta)?;
        self.doc.commit();
        Ok(())
    }

    /// Replaces a page's tags (deduplicated, trimmed, empty stripped).
    pub fn set_tags(&mut self, id: &PageId, tags: Vec<String>) -> Result<Vec<String>> {
        let meta = self.meta_map(id)?;
        let mut clean = Vec::new();
        for tag in tags {
            let trimmed = tag.trim().trim_start_matches('#').to_owned();
            if !trimmed.is_empty()
                && !clean
                    .iter()
                    .any(|t: &String| t.eq_ignore_ascii_case(&trimmed))
            {
                clean.push(trimmed);
            }
        }
        let values: Vec<LoroValue> = clean.iter().map(|t| LoroValue::from(t.as_str())).collect();
        meta.insert(KEY_TAGS, LoroValue::List(values.into()))
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        touch(&meta)?;
        self.doc.commit();
        Ok(clean)
    }

    /// Toggles or sets whether a page is favorited.
    pub fn set_favorite(&mut self, id: &PageId, favorite: bool) -> Result<()> {
        let meta = self.meta_map(id)?;
        meta.insert(KEY_FAVORITE, favorite)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        touch(&meta)?;
        self.doc.commit();
        Ok(())
    }

    /// Bumps a page's `updated_at` timestamp (e.g. after content edits).
    pub fn touch_page(&mut self, id: &PageId) -> Result<()> {
        let meta = self.meta_map(id)?;
        touch(&meta)?;
        self.doc.commit();
        Ok(())
    }

    /// Moves `id` under `new_parent` (or root) at sibling position `index`.
    pub fn move_page(
        &mut self,
        id: &PageId,
        new_parent: Option<&PageId>,
        index: usize,
    ) -> Result<()> {
        let node = self.node_of(id)?;
        let parent_id = match new_parent {
            Some(pid) => TreeParentId::Node(self.node_of(pid)?),
            None => TreeParentId::Root,
        };
        self.tree()
            .mov_to(node, parent_id, index)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        self.doc.commit();
        Ok(())
    }

    /// Soft-deletes a page (and its active descendants) into Trash, returning all affected IDs.
    pub fn trash_page(&mut self, id: &PageId) -> Result<Vec<PageId>> {
        let root = self.node_of(id)?;
        let now = now_millis();
        let tree = self.tree();
        let mut stack = vec![root];
        let mut affected = Vec::new();
        while let Some(node) = stack.pop() {
            if let Ok(meta) = tree.get_meta(node) {
                let already_trashed = read_i64(&meta, KEY_TRASHED_AT).is_some();
                if node == root || !already_trashed {
                    meta.insert(KEY_TRASHED_AT, now)
                        .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
                    meta.insert(KEY_UPDATED_AT, now)
                        .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
                    if let Some(pid) = read_string(&meta, KEY_PAGE_ID) {
                        affected.push(PageId::new(pid));
                    }
                }
            }
            if let Some(children) = tree.children(Some(node)) {
                stack.extend(children);
            }
        }
        self.doc.commit();
        Ok(affected)
    }

    /// Restores a trashed page back to active status. If its parent is deleted
    /// or still trashed, the page is promoted to root so it stays visible.
    pub fn restore_page(&mut self, id: &PageId) -> Result<()> {
        let node = self.node_of(id)?;
        let tree = self.tree();
        let parent_blocked = match tree.parent(node) {
            Some(TreeParentId::Node(parent)) => {
                tree.is_node_deleted(&parent).unwrap_or(true)
                    || self
                        .read_node_meta(parent)
                        .is_some_and(|meta| meta.trashed_at.is_some())
            }
            _ => false,
        };
        if parent_blocked {
            tree.mov_to(node, TreeParentId::Root, 0)
                .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        }
        let meta = tree
            .get_meta(node)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        meta.delete(KEY_TRASHED_AT)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        touch(&meta)?;
        self.doc.commit();
        Ok(())
    }

    /// Permanently removes a page and its subtree from the manifest, returning removed IDs.
    pub fn delete_permanently(&mut self, id: &PageId) -> Result<Vec<PageId>> {
        let node = self.node_of(id)?;
        let mut removed = Vec::new();
        self.collect_subtree_ids(node, &mut removed);
        self.tree()
            .delete(node)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
        self.doc.commit();
        for rid in &removed {
            self.nodes.remove(rid);
        }
        Ok(removed)
    }

    /// Permanently deletes trashed pages older than `max_age_days`.
    pub fn purge_expired_trash(&mut self, max_age_days: i64) -> Result<Vec<PageId>> {
        let cutoff = now_millis().saturating_sub(max_age_days.saturating_mul(86_400_000));
        let expired: Vec<PageId> = self
            .all_pages()
            .into_iter()
            .filter(|p| p.trashed_at.is_some_and(|ts| ts <= cutoff))
            .map(|p| p.id)
            .collect();
        let mut removed = Vec::new();
        for id in expired {
            if self.nodes.contains_key(&id) {
                removed.extend(self.delete_permanently(&id)?);
            }
        }
        Ok(removed)
    }

    /// Returns active root-to-leaf page tree nodes in display order.
    pub fn active_tree(&self) -> Vec<TreeNode> {
        let tree = self.tree();
        tree.roots()
            .into_iter()
            .filter_map(|id| self.build_tree_node(id))
            .collect()
    }

    /// Returns active pages marked as favorite, sorted by title.
    pub fn favorites(&self) -> Vec<PageMeta> {
        let mut favs: Vec<_> = self
            .all_pages()
            .into_iter()
            .filter(|p| p.trashed_at.is_none() && p.favorite)
            .collect();
        favs.sort_by_key(|a| a.title.to_lowercase());
        favs
    }

    /// Returns trashed pages, most recently trashed first.
    pub fn trash(&self) -> Vec<PageMeta> {
        let mut items: Vec<_> = self
            .all_pages()
            .into_iter()
            .filter(|p| p.trashed_at.is_some())
            .collect();
        items.sort_by_key(|a| std::cmp::Reverse(a.trashed_at));
        items
    }

    /// Returns a page ID together with all active descendant page IDs in reading order.
    pub fn subtree_ids(&self, root: &PageId) -> Result<Vec<PageId>> {
        let node = self.node_of(root)?;
        let mut ids = Vec::new();
        let mut stack = vec![node];
        let tree = self.tree();
        while let Some(current) = stack.pop() {
            if let Some(meta) = self.read_node_meta(current)
                && meta.trashed_at.is_none()
            {
                ids.push(meta.id);
                if let Some(children) = tree.children(Some(current)) {
                    stack.extend(children.into_iter().rev());
                }
            }
        }
        Ok(ids)
    }

    fn build_tree_node(&self, node: TreeID) -> Option<TreeNode> {
        let meta = self.read_node_meta(node)?;
        if meta.trashed_at.is_some() {
            return None;
        }
        let children = self
            .tree()
            .children(Some(node))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|child| self.build_tree_node(child))
            .collect();
        Some(TreeNode { meta, children })
    }

    fn collect_subtree_ids(&self, root: TreeID, out: &mut Vec<PageId>) {
        let tree = self.tree();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if let Some(meta) = self.read_node_meta(node) {
                out.push(meta.id);
            }
            if let Some(children) = tree.children(Some(node)) {
                stack.extend(children);
            }
        }
    }

    fn meta_map(&self, id: &PageId) -> Result<LoroMap> {
        let node = self.node_of(id)?;
        self.tree()
            .get_meta(node)
            .map_err(|e| WorkspaceError::Manifest(e.to_string()))
    }

    fn read_node_meta(&self, node: TreeID) -> Option<PageMeta> {
        let map = self.tree().get_meta(node).ok()?;
        let id = PageId::new(read_string(&map, KEY_PAGE_ID)?);
        let title = read_string(&map, KEY_TITLE).unwrap_or_default();
        let icon = read_string(&map, KEY_ICON);
        let tags = read_tags(&map);
        let favorite = read_bool(&map, KEY_FAVORITE).unwrap_or(false);
        let created_at = read_i64(&map, KEY_CREATED_AT).unwrap_or(0);
        let updated_at = read_i64(&map, KEY_UPDATED_AT).unwrap_or(created_at);
        let trashed_at = read_i64(&map, KEY_TRASHED_AT);
        Some(PageMeta {
            id,
            title,
            icon,
            tags,
            favorite,
            created_at,
            updated_at,
            trashed_at,
        })
    }
}

impl Default for Manifest {
    fn default() -> Self {
        Self::new()
    }
}

fn touch(meta: &LoroMap) -> Result<()> {
    meta.insert(KEY_UPDATED_AT, now_millis())
        .map_err(|e| WorkspaceError::Manifest(e.to_string()))?;
    Ok(())
}

fn read_value(map: &LoroMap, key: &str) -> Option<LoroValue> {
    map.get(key).and_then(|v| v.into_value().ok())
}

fn read_string(map: &LoroMap, key: &str) -> Option<String> {
    match read_value(map, key)? {
        LoroValue::String(s) => Some(s.to_string()),
        _ => None,
    }
}

fn read_bool(map: &LoroMap, key: &str) -> Option<bool> {
    match read_value(map, key)? {
        LoroValue::Bool(b) => Some(b),
        _ => None,
    }
}

fn read_i64(map: &LoroMap, key: &str) -> Option<i64> {
    match read_value(map, key)? {
        LoroValue::I64(n) => Some(n),
        _ => None,
    }
}

fn read_tags(map: &LoroMap) -> Vec<String> {
    match read_value(map, KEY_TAGS) {
        Some(LoroValue::List(list)) => list
            .iter()
            .filter_map(|v| match v {
                LoroValue::String(s) => Some(s.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}
