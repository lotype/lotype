//! Per-page collaboration relay link metadata stored inside the Loro workspace manifest
//! so links travel automatically when workspace-level sync is introduced later.

use serde::{Deserialize, Serialize};

use super::{Manifest, PageId, manifest_err, read_bool, read_string, touch};
use crate::Result;

const KEY_COLLAB_URL: &str = "collab_relay_url";
const KEY_COLLAB_DOC_ID: &str = "collab_doc_id";
const KEY_COLLAB_AUTO: &str = "collab_auto_connect";

/// Non-secret collaboration relay link attached to a workspace page.
///
/// The accompanying bearer token is stored separately in the OS secret store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollabLink {
    /// Base WebSocket relay URL (for example, `wss://relay.example.com/docs`).
    pub relay_url: String,
    /// Document identifier segment appended to `relay_url`.
    pub doc_id: String,
    /// Whether `lotype-app` automatically connects when opening this page.
    pub auto_connect: bool,
}

impl CollabLink {
    /// Creates a new link with `auto_connect` enabled by default.
    pub fn new(relay_url: impl Into<String>, doc_id: impl Into<String>) -> Self {
        Self {
            relay_url: relay_url.into(),
            doc_id: doc_id.into(),
            auto_connect: true,
        }
    }

    /// Combines `relay_url` and `doc_id` into the full WebSocket endpoint URL.
    pub fn endpoint_url(&self) -> String {
        let base = self.relay_url.trim().trim_end_matches('/');
        let doc = self.doc_id.trim().trim_start_matches('/');
        if doc.is_empty() {
            base.to_owned()
        } else {
            format!("{base}/{doc}")
        }
    }
}

impl Manifest {
    /// Returns the collaboration link configured for `page_id`, if any.
    pub fn collab_link(&self, page_id: &PageId) -> Option<CollabLink> {
        let map = self.meta_map(page_id).ok()?;
        let relay_url = read_string(&map, KEY_COLLAB_URL)?;
        let doc_id = read_string(&map, KEY_COLLAB_DOC_ID)?;
        if relay_url.trim().is_empty() || doc_id.trim().is_empty() {
            return None;
        }
        let auto_connect = read_bool(&map, KEY_COLLAB_AUTO).unwrap_or(true);
        Some(CollabLink {
            relay_url,
            doc_id,
            auto_connect,
        })
    }

    /// Sets or clears the collaboration link metadata for `page_id`.
    pub fn set_collab_link(&mut self, page_id: &PageId, link: Option<CollabLink>) -> Result<()> {
        let map = self.meta_map(page_id)?;
        match link {
            Some(link) => {
                map.insert(KEY_COLLAB_URL, link.relay_url.trim().to_owned())
                    .map_err(manifest_err)?;
                map.insert(KEY_COLLAB_DOC_ID, link.doc_id.trim().to_owned())
                    .map_err(manifest_err)?;
                map.insert(KEY_COLLAB_AUTO, link.auto_connect)
                    .map_err(manifest_err)?;
            }
            None => {
                map.delete(KEY_COLLAB_URL).map_err(manifest_err)?;
                map.delete(KEY_COLLAB_DOC_ID).map_err(manifest_err)?;
                map.delete(KEY_COLLAB_AUTO).map_err(manifest_err)?;
            }
        }
        touch(&map)?;
        self.doc.commit();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collab_link_round_trips_and_survives_manifest_restore() {
        let mut manifest = Manifest::new();
        let page = manifest.create_page(None, "Shared").unwrap().id;
        assert!(manifest.collab_link(&page).is_none());

        let link = CollabLink::new("wss://relay.example.com/docs/", "/page-1");
        assert_eq!(link.endpoint_url(), "wss://relay.example.com/docs/page-1");
        manifest.set_collab_link(&page, Some(link)).unwrap();
        let loaded = manifest.collab_link(&page).unwrap();
        assert_eq!(loaded.relay_url, "wss://relay.example.com/docs/");
        assert_eq!(loaded.doc_id, "/page-1");
        assert!(loaded.auto_connect);

        let update = manifest.export_pending_update().unwrap().unwrap();
        let restored = Manifest::restore([update]).unwrap();
        assert_eq!(restored.collab_link(&page), Some(loaded));

        manifest.set_collab_link(&page, None).unwrap();
        assert!(manifest.collab_link(&page).is_none());
    }
}
