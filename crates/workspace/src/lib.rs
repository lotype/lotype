//! Headless multi-workspace manager, manifest, wikilink/FTS5 index, and
//! one-way Markdown mirror for Lotype.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod bundle;
mod index;
mod manifest;
pub mod markdown_io;
pub mod wikilink;
mod workspace;

use std::fmt;

pub use bundle::{ASSET_URI_PREFIX, BUNDLE_EXTENSION, WorkspaceBundle};
pub use index::{Backlink, SearchHit, WorkspaceIndex};
pub use manifest::{CollabLink, MANIFEST_DOC_ID, Manifest, PageId, PageMeta, TreeNode, now_millis};
pub use workspace::Workspace;

/// Result alias for workspace operations.
pub type Result<T> = std::result::Result<T, WorkspaceError>;

/// Errors produced by `lotype-workspace`.
#[derive(Debug)]
pub enum WorkspaceError {
    /// Filesystem I/O failure.
    Io(std::io::Error),
    /// SQLite index failure.
    Sqlite(rusqlite::Error),
    /// `lotype-storage` or Loro failure.
    Storage(lotype_storage::StoreError),
    /// `lotype-core` document failure.
    Core(lotype_core::Error),
    /// Invalid or missing `.lotypews` bundle layout.
    InvalidBundle(String),
    /// Manifest CRDT operation failure.
    Manifest(String),
    /// Requested page does not exist in the manifest.
    PageNotFound(String),
    /// Index operation error.
    Index(String),
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "io error: {err}"),
            Self::Sqlite(err) => write!(f, "sqlite error: {err}"),
            Self::Storage(err) => write!(f, "storage error: {err}"),
            Self::Core(err) => write!(f, "document error: {err}"),
            Self::InvalidBundle(msg) => write!(f, "invalid workspace bundle: {msg}"),
            Self::Manifest(msg) => write!(f, "manifest error: {msg}"),
            Self::PageNotFound(id) => write!(f, "page not found: {id}"),
            Self::Index(msg) => write!(f, "index error: {msg}"),
        }
    }
}

impl std::error::Error for WorkspaceError {}

impl From<std::io::Error> for WorkspaceError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<rusqlite::Error> for WorkspaceError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sqlite(value)
    }
}

impl From<lotype_storage::StoreError> for WorkspaceError {
    fn from(value: lotype_storage::StoreError) -> Self {
        Self::Storage(value)
    }
}

impl From<lotype_core::Error> for WorkspaceError {
    fn from(value: lotype_core::Error) -> Self {
        Self::Core(value)
    }
}
