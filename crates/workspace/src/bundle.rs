//! Self-contained workspace bundle directory (`.lotypews/`):
//! `workspace.db` (SQLite), `assets/` (attachments), and `markdown/` (optional mirror).

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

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
        let ext = sanitize_ext(source.extension().and_then(|e| e.to_str()));
        self.store_asset_bytes(&bytes, ext.as_deref())
    }

    /// Writes raw attachment bytes into `assets/` under a SHA-256 name and
    /// returns its `lotype://asset/<filename>` URI reference.
    pub fn store_asset_bytes(&self, bytes: &[u8], ext: Option<&str>) -> Result<String> {
        let assets_dir = self.assets_dir();
        if let Ok(meta) = fs::symlink_metadata(&assets_dir)
            && meta.file_type().is_symlink()
        {
            return Err(WorkspaceError::InvalidBundle(
                "assets directory must not be a symlink".into(),
            ));
        }
        fs::create_dir_all(&assets_dir)?;
        if fs::symlink_metadata(&assets_dir)?.file_type().is_symlink() {
            return Err(WorkspaceError::InvalidBundle(
                "assets directory must not be a symlink".into(),
            ));
        }
        let digest = Sha256::digest(bytes);
        let hash = hex::encode(&digest[..16]);
        let filename = match sanitize_ext(ext) {
            Some(clean_ext) => format!("{hash}.{clean_ext}"),
            None => hash,
        };
        let target = assets_dir.join(&filename);
        match fs::symlink_metadata(&target) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(WorkspaceError::InvalidBundle(
                    "refusing to write through symlink in assets".into(),
                ));
            }
            Ok(meta) if meta.is_file() => {}
            Ok(_) => {
                return Err(WorkspaceError::InvalidBundle(
                    "asset path exists and is not a regular file".into(),
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                {
                    Ok(mut file) => file.write_all(bytes)?,
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        let meta = fs::symlink_metadata(&target)?;
                        if meta.file_type().is_symlink() || !meta.is_file() {
                            return Err(WorkspaceError::InvalidBundle(
                                "refusing to use non-regular file in assets".into(),
                            ));
                        }
                    }
                    Err(err) => return Err(err.into()),
                }
            }
            Err(err) => return Err(err.into()),
        }
        Ok(format!("{ASSET_URI_PREFIX}{filename}"))
    }

    /// Resolves a `lotype://asset/<filename>` reference to a safe local path
    /// inside `assets/`, rejecting traversal attempts, drive prefixes, and symlinks.
    pub fn resolve_asset(&self, reference: &str) -> Option<PathBuf> {
        let name = reference.strip_prefix(ASSET_URI_PREFIX)?;
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':', '\0']) {
            return None;
        }
        let mut components = Path::new(name).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => return None,
        }
        let assets_dir = self.assets_dir();
        if fs::symlink_metadata(&assets_dir)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
        let candidate = assets_dir.join(name);
        let meta = fs::symlink_metadata(&candidate).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        let canon_dir = fs::canonicalize(&assets_dir).ok()?;
        let canon_candidate = fs::canonicalize(&candidate).ok()?;
        (canon_candidate.parent() == Some(canon_dir.as_path())).then_some(candidate)
    }
}

fn sanitize_ext(ext: Option<&str>) -> Option<String> {
    let raw = ext?.trim().to_ascii_lowercase();
    (!raw.is_empty() && raw.len() <= 16 && raw.chars().all(|c| c.is_ascii_alphanumeric()))
        .then_some(raw)
}
