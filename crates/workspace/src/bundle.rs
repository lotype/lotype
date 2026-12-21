//! Self-contained workspace bundle directory (`.lotypews/`):
//! `workspace.db` (SQLite), `assets/` (attachments), and `markdown/` (optional mirror).

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{Result, WorkspaceError};

/// Default directory extension for a Lotype workspace bundle.
pub const BUNDLE_EXTENSION: &str = "lotypews";

/// URI scheme prefix used for workspace-local asset references inside documents.
pub const ASSET_URI_PREFIX: &str = "lotype://asset/";

/// Layout of a `.lotypews/` folder on disk.
#[derive(Debug, Clone)]
pub struct WorkspaceBundle {
    root: PathBuf,
}

impl WorkspaceBundle {
    /// Opens an existing workspace bundle or initializes its directory layout.
    pub fn open_or_create(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        let bundle = Self { root };
        fs::create_dir_all(bundle.assets_dir())?;
        Ok(bundle)
    }

    /// Opens an existing workspace bundle, failing if `workspace.db` is missing.
    pub fn open_existing(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let bundle = Self { root };
        if !bundle.db_path().exists() {
            return Err(WorkspaceError::InvalidBundle(format!(
                "missing workspace.db in {}",
                bundle.root.display()
            )));
        }
        fs::create_dir_all(bundle.assets_dir())?;
        Ok(bundle)
    }

    /// Root directory of the bundle.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Human-readable workspace name derived from the workspace folder name.
    pub fn name(&self) -> String {
        let raw = self
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Workspace");
        raw.strip_suffix(".lotypews").unwrap_or(raw).to_owned()
    }

    /// Path to `workspace.db` inside the bundle.
    pub fn db_path(&self) -> PathBuf {
        self.root.join("workspace.db")
    }

    /// Directory holding content-addressed attachment files.
    pub fn assets_dir(&self) -> PathBuf {
        self.root.join("assets")
    }

    /// Default directory for the optional one-way `.md` mirror.
    pub fn markdown_dir(&self) -> PathBuf {
        self.root.join("markdown")
    }

    /// Copies a local file into `assets/` under a SHA-256 content-addressed name
    /// and returns its `lotype://asset/<filename>` URI reference.
    pub fn import_asset(&self, source: &Path) -> Result<String> {
        let bytes = fs::read(source)?;
        let ext = source
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()));
        self.store_asset_bytes(&bytes, ext.as_deref())
    }

    /// Writes raw attachment bytes into `assets/` under a SHA-256 name and
    /// returns its `lotype://asset/<filename>` URI reference.
    pub fn store_asset_bytes(&self, bytes: &[u8], ext: Option<&str>) -> Result<String> {
        fs::create_dir_all(self.assets_dir())?;
        let digest = Sha256::digest(bytes);
        let hash = hex::encode(&digest[..16]);
        let filename = match ext {
            Some(ext) if !ext.is_empty() => format!("{hash}.{ext}"),
            _ => hash,
        };
        let target = self.assets_dir().join(&filename);
        if !target.exists() {
            fs::write(&target, bytes)?;
        }
        Ok(format!("{ASSET_URI_PREFIX}{filename}"))
    }

    /// Resolves a `lotype://asset/<filename>` reference to a safe local path
    /// inside `assets/`, rejecting traversal attempts.
    pub fn resolve_asset(&self, reference: &str) -> Option<PathBuf> {
        let name = reference.strip_prefix(ASSET_URI_PREFIX)?;
        if name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name == "."
            || name == ".."
        {
            return None;
        }
        let path = self.assets_dir().join(name);
        path.exists().then_some(path)
    }
}
