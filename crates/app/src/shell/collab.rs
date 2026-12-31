//! Per-page realtime collaboration state and `lotype-client` session wiring for `AppWindow`.
//!
//! Only the currently active page holds an open WebSocket connection. Switching pages
//! disconnects the previous session cleanly (sending leave presence) and automatically
//! connects to the next page when its manifest `CollabLink` has `auto_connect` enabled
//! and a bearer token exists in the OS secret store.

use gpui::{Context, Entity, Focusable, Task, Window};
use gpui_component::input::InputState;
use lotype_client::{ClientCommand, ClientConfig, ClientEvent, SyncHandle, SyncStatus, connect};
use lotype_core::{Presence, SyncMessage, Version};
use lotype_ui::EditorView;
use lotype_workspace::{CollabLink, PageId};

use super::app_workspace::snapshot_workspace;
use super::collab_helpers::{collab_secret_account, random_session_color, status_detail};
use super::{AppWindow, InspectorTab};
use crate::prefs::AppPrefs;

/// Active WebSocket sync session for the currently focused page.
pub(crate) struct ActiveCollab {
    pub(crate) page_id: PageId,
    pub(crate) handle: SyncHandle,
    pub(crate) presence: Presence,
    pub(crate) last_sent_version: Version,
    pub(crate) color: u32,
    pub(crate) _pump: Task<()>,
}

/// UI inputs and live connection state for the `Collab` inspector tab.
pub struct CollabState {
    pub(crate) name_input: Entity<InputState>,
    pub(crate) url_input: Entity<InputState>,
    pub(crate) doc_id_input: Entity<InputState>,
    pub(crate) token_input: Entity<InputState>,
    pub(crate) auto_connect: bool,
    pub(crate) join_mode: bool,
    pub(crate) status: SyncStatus,
    pub(crate) last_error: Option<String>,
    pub(crate) peer_names: Vec<(String, u32)>,
    pub(crate) active: Option<ActiveCollab>,
    pub(crate) form_page: Option<PageId>,
    pub(crate) session_seq: u64,
}

impl CollabState {
    /// Initializes collaboration input controllers seeded with any saved display name.
    pub fn new(prefs: &AppPrefs, window: &mut Window, cx: &mut Context<AppWindow>) -> Self {
        let name_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Your display name");
            if let Some(name) = &prefs.collab_display_name {
                input.set_value(name.clone(), window, cx);
            }
            input
        });
        let url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("wss://relay.example.com/docs"));
        let doc_id_input = cx.new(|cx| InputState::new(window, cx).placeholder("my-shared-page"));
        let token_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Bearer token (OS Keychain)");
            input.set_masked(true, window, cx);
            input
        });
        Self {
            name_input,
            url_input,
            doc_id_input,
            token_input,
            auto_connect: true,
            join_mode: false,
            status: SyncStatus::Disconnected,
            last_error: None,
            peer_names: Vec::new(),
            active: None,
            form_page: None,
            session_seq: 0,
        }
    }

    /// Returns whether the active page currently has a live WebSocket connection.
    pub fn is_connected(&self) -> bool {
        self.status == SyncStatus::Connected
    }

    /// Returns the active link target page ID, if a session is running.
    pub fn active_page_id(&self) -> Option<&PageId> {
        self.active.as_ref().map(|a| &a.page_id)
    }
}

impl AppWindow {
    /// Opens the right Inspector on the `Collab` tab in Join Shared Page mode.
    pub(crate) fn open_join_collab_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_mode = false;
        self.inspector_visible = true;
        self.inspector_tab = InspectorTab::Collab;
        self.collab.join_mode = true;
        self.collab.last_error = None;
        self.collab
            .url_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    /// Opens the right Inspector on the `Collab` tab for the active page.
    pub(crate) fn open_collab_tab(&mut self, cx: &mut Context<Self>) {
        self.focus_mode = false;
        self.inspector_visible = true;
        self.inspector_tab = InspectorTab::Collab;
        self.collab.join_mode = false;
        cx.notify();
    }

    /// Stops any running collaboration session and clears peer presence from the active editor.
    pub(crate) fn disconnect_collab(&mut self, cx: &mut Context<Self>) {
        self.collab.session_seq = self.collab.session_seq.wrapping_add(1);
        if let Some(active) = self.collab.active.take() {
            if let Some(editor) = &self.active_editor {
                editor.update(cx, |ed, cx| {
                    ed.clear_presence_publisher();
                    ed.set_presence(None, cx);
                });
            }
            active.handle.disconnect();
        }
        self.collab.status = SyncStatus::Disconnected;
        self.collab.peer_names.clear();
        cx.notify();
    }

    /// Syncs the Collab form and active WebSocket connection when switching pages.
    pub(crate) fn sync_collab_on_page_change(
        &mut self,
        page_id: &PageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.collab.active_page_id() == Some(page_id) {
            return;
        }
        self.disconnect_collab(cx);
        self.collab.join_mode = false;
        self.collab.last_error = None;
        self.load_collab_form_for_page(page_id, window, cx);

        let link = self.collab_link_for_page(page_id, cx);
        if let Some(link) = link.filter(|l| l.auto_connect) {
            let token = self.load_collab_token(page_id);
            let name = self.prefs.collab_display_name.clone().unwrap_or_default();
            if let Some(token) = token.filter(|t| !t.trim().is_empty())
                && !name.trim().is_empty()
                && let Some(editor) = self.active_editor.clone()
            {
                self.start_collab_session(page_id.clone(), link, token, name, editor, cx);
            }
        }
    }

    /// Deletes stored OS Keychain collaboration tokens for permanently removed pages.
    pub(crate) fn cleanup_collab_secrets(&self, page_ids: &[PageId]) {
        let Some(root) = &self.workspace_root else {
            return;
        };
        for id in page_ids {
            let _ = self.secrets.delete(&collab_secret_account(root, id));
        }
    }

    /// Reads the `CollabLink` metadata for `page_id` from the open workspace manifest.
    pub(crate) fn collab_link_for_page(
        &self,
        page_id: &PageId,
        _cx: &Context<Self>,
    ) -> Option<CollabLink> {
        let ws = self.workspace.as_ref()?;
        ws.try_lock().ok()?.collab_link(page_id)
    }

    fn load_collab_token(&self, page_id: &PageId) -> Option<String> {
        let root = self.workspace_root.as_ref()?;
        self.secrets
            .get(&collab_secret_account(root, page_id))
            .ok()
            .flatten()
    }

    fn load_collab_form_for_page(
        &mut self,
        page_id: &PageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collab.form_page = Some(page_id.clone());
        let link = self.collab_link_for_page(page_id, cx);
        let token = self.load_collab_token(page_id).unwrap_or_default();
        self.collab.auto_connect = link.as_ref().is_none_or(|l| l.auto_connect);
        let (url, doc_id) = link.map_or_else(Default::default, |l| (l.relay_url, l.doc_id));
        self.collab
            .url_input
            .update(cx, |i, cx| i.set_value(url, window, cx));
        self.collab
            .doc_id_input
            .update(cx, |i, cx| i.set_value(doc_id, window, cx));
        self.collab
            .token_input
            .update(cx, |i, cx| i.set_value(token, window, cx));
    }

    /// Validates form inputs, persists link + token + display name, and connects the active page.
    pub(crate) fn connect_active_collab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.collab.join_mode {
            self.join_shared_page(window, cx);
            return;
        }
        let Some(page_id) = self.active_page_id.clone() else {
            self.collab.last_error = Some("Open a page first or use Join shared page.".to_owned());
            cx.notify();
            return;
        };
        let Some(editor) = self.active_editor.clone() else {
            return;
        };
        let Some((link, token, name)) = self.validate_collab_form(cx) else {
            cx.notify();
            return;
        };
        self.persist_display_name(&name);
        self.persist_collab_link_and_token(&page_id, Some(link.clone()), Some(&token), cx);
        self.start_collab_session(page_id, link, token, name, editor, cx);
    }

    /// Creates a new local page, attaches the relay link + token, opens it, and pulls updates.
    pub(crate) fn join_shared_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.clone() else {
            self.collab.last_error = Some("Open a workspace first.".to_owned());
            cx.notify();
            return;
        };
        let Some((link, token, name)) = self.validate_collab_form(cx) else {
            cx.notify();
            return;
        };
        self.persist_display_name(&name);
        let title = link.doc_id.trim().trim_start_matches('/').to_owned();
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let link_for_save = link.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    let (page, _) = ws.create_page(None, &title, None).await?;
                    ws.set_collab_link(&page.id, Some(link_for_save)).await?;
                    let snap = snapshot_workspace(&ws);
                    Ok::<_, lotype_workspace::WorkspaceError>((page.id, snap))
                })
                .await;
            let Ok(Ok((page_id, snap))) = res else {
                let _ = this.update(cx, |view, cx| {
                    view.collab.last_error = Some("Could not create local page.".to_owned());
                    cx.notify();
                });
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                if let Some(root) = &view.workspace_root {
                    let _ = view
                        .secrets
                        .set(&collab_secret_account(root, &page_id), &token);
                }
                view.collab.join_mode = false;
                view.apply_snapshot(snap);
                view.open_page(page_id, window, cx);
            });
        })
        .detach();
    }

    /// Disconnects the active page and removes its saved relay link and Keychain token.
    pub(crate) fn unlink_active_collab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page_id) = self.active_page_id.clone() else {
            return;
        };
        self.disconnect_collab(cx);
        self.persist_collab_link_and_token(&page_id, None, None, cx);
        self.collab.last_error = None;
        self.load_collab_form_for_page(&page_id, window, cx);
        cx.notify();
    }

    /// Toggles `auto_connect` on the active page's saved `CollabLink`, if present.
    pub(crate) fn toggle_collab_auto_connect(&mut self, cx: &mut Context<Self>) {
        self.collab.auto_connect = !self.collab.auto_connect;
        if let Some(page_id) = self.active_page_id.clone()
            && let Some(mut link) = self.collab_link_for_page(&page_id, cx)
        {
            link.auto_connect = self.collab.auto_connect;
            self.persist_collab_link_and_token(&page_id, Some(link), None, cx);
        }
        cx.notify();
    }

    /// Sends local edits made after `last_sent_version` to the active relay connection.
    pub(crate) fn push_collab_local_updates(
        &mut self,
        page_id: &PageId,
        editor: &Entity<EditorView>,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.collab.active.as_mut() else {
            return;
        };
        if &active.page_id != page_id {
            return;
        }
        let doc = editor.read(cx).editor().document();
        let current = doc.version();
        if current == active.last_sent_version {
            return;
        }
        if let Ok(update) = doc.export_updates(&active.last_sent_version) {
            active.last_sent_version = current;
            if !update.is_empty() {
                active.handle.send(ClientCommand::Update(update));
            }
        }
    }

    fn validate_collab_form(&mut self, cx: &Context<Self>) -> Option<(CollabLink, String, String)> {
        let name = self.collab.name_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.collab.last_error = Some("Enter a display name before connecting.".to_owned());
            return None;
        }
        let relay_url = self.collab.url_input.read(cx).value().trim().to_owned();
        if !relay_url.starts_with("ws://") && !relay_url.starts_with("wss://") {
            self.collab.last_error = Some("Relay URL must start with ws:// or wss://.".to_owned());
            return None;
        }
        let doc_id = self.collab.doc_id_input.read(cx).value().trim().to_owned();
        if doc_id.is_empty() {
            self.collab.last_error = Some("Document ID is required.".to_owned());
            return None;
        }
        let token = self.collab.token_input.read(cx).value().trim().to_owned();
        if token.is_empty() {
            self.collab.last_error = Some("Bearer token is required.".to_owned());
            return None;
        }
        self.collab.last_error = None;
        let mut link = CollabLink::new(relay_url, doc_id);
        link.auto_connect = self.collab.auto_connect;
        Some((link, token, name))
    }

    fn persist_display_name(&mut self, name: &str) {
        if self.prefs.collab_display_name.as_deref() != Some(name) {
            self.prefs.collab_display_name = Some(name.to_owned());
            let _ = self.prefs.save();
        }
    }

    fn persist_collab_link_and_token(
        &self,
        page_id: &PageId,
        link: Option<CollabLink>,
        token: Option<&str>,
        cx: &Context<Self>,
    ) {
        if let Some(root) = &self.workspace_root {
            let account = collab_secret_account(root, page_id);
            match (&link, token) {
                (None, _) => {
                    let _ = self.secrets.delete(&account);
                }
                (Some(_), Some(tok)) => {
                    let _ = self.secrets.set(&account, tok);
                }
                (Some(_), None) => {}
            }
        }
        if let Some(ws) = self.workspace.clone() {
            let pid = page_id.clone();
            let rt = self.runtime.clone();
            let _ = rt.spawn(async move {
                let mut ws = ws.lock().await;
                let _ = ws.set_collab_link(&pid, link).await;
            });
            let _ = cx;
        }
    }

    fn start_collab_session(
        &mut self,
        page_id: PageId,
        link: CollabLink,
        token: String,
        display_name: String,
        editor: Entity<EditorView>,
        cx: &mut Context<Self>,
    ) {
        self.disconnect_collab(cx);
        self.collab.session_seq = self.collab.session_seq.wrapping_add(1);
        let seq = self.collab.session_seq;
        let color = random_session_color();
        let manifest = editor.read(cx).editor().document().schema_manifest();
        let cfg = ClientConfig::new(link.endpoint_url(), token).with_manifest(manifest);
        let _guard = self.runtime.enter();
        let mut handle = connect(cfg);
        let rx = {
            // Take events via a fresh forwarding loop inside the Tokio runtime.
            let (tx, rx) = async_channel::unbounded();
            let mut events =
                std::mem::replace(&mut handle.events, tokio::sync::mpsc::unbounded_channel().1);
            self.runtime.spawn(async move {
                while let Some(evt) = events.recv().await {
                    if tx.send(evt).await.is_err() {
                        break;
                    }
                }
            });
            rx
        };
        let last_sent_version = editor.read(cx).editor().document().version();
        let presence = Presence::new();
        let sender = handle.sender();

        let pump = cx.spawn(async move |this, cx| {
            while let Ok(evt) = rx.recv().await {
                let keep = this
                    .update(cx, |view, cx| {
                        view.handle_collab_event(seq, evt, cx);
                    })
                    .is_ok();
                if !keep {
                    break;
                }
            }
        });

        let pres_clone = presence.clone();
        editor.update(cx, |ed, cx| {
            ed.set_presence(Some(pres_clone), cx);
            ed.set_presence_publisher(
                display_name,
                color,
                move |msg| {
                    if let SyncMessage::Presence(bytes) = msg {
                        let _ = sender.send(ClientCommand::Presence(bytes));
                    }
                },
                cx,
            );
        });

        self.collab.status = SyncStatus::Connecting;
        self.collab.last_error = None;
        self.collab.active = Some(ActiveCollab {
            page_id,
            handle,
            presence,
            last_sent_version,
            color,
            _pump: pump,
        });
        cx.notify();
    }

    fn handle_collab_event(&mut self, seq: u64, event: ClientEvent, cx: &mut Context<Self>) {
        if self.collab.session_seq != seq {
            return;
        }
        let Some(editor) = self.active_editor.clone() else {
            return;
        };
        match event {
            ClientEvent::Status(status) => {
                if let Some(detail) = status_detail(&status) {
                    self.collab.last_error = Some(detail.to_owned());
                }
                self.collab.status = status;
            }
            ClientEvent::Connected { .. } => {
                if let Some(active) = self.collab.active.as_mut() {
                    let version = editor.read(cx).editor().document().version();
                    active.last_sent_version = version.clone();
                    active.handle.send(ClientCommand::Version(version));
                    self.collab.last_error = None;
                }
            }
            ClientEvent::ServerVersion(version) => {
                if let Some(active) = self.collab.active.as_ref()
                    && let Ok(update) = editor.read(cx).editor().document().export_updates(&version)
                {
                    active.handle.send(ClientCommand::Update(update));
                }
            }
            ClientEvent::RemoteUpdate(bytes) => {
                let page_id = self.collab.active.as_ref().map(|a| a.page_id.clone());
                let res = editor.update(cx, |ed, cx| {
                    ed.update_editor(cx, |editor| editor.import(&bytes))
                });
                if res.is_ok() {
                    let version = editor.read(cx).editor().document().version();
                    if let Some(active) = self.collab.active.as_mut() {
                        active.last_sent_version = version.clone();
                    }
                    self.save_state.last_version = Some(version);
                    if let Some(pid) = page_id {
                        self.schedule_debounced_save(pid, editor, cx);
                    }
                }
            }
            ClientEvent::RemotePresence(bytes) => {
                if let Some(active) = self.collab.active.as_ref() {
                    let _ = active.presence.apply(&bytes);
                    let doc = editor.read(cx).editor().document();
                    self.collab.peer_names = active
                        .presence
                        .collaborators(doc)
                        .into_iter()
                        .map(|c| (c.name, c.color))
                        .collect();
                    editor.update(cx, |_, cx| cx.notify());
                }
            }
            ClientEvent::RemoteManifest(manifest) => {
                editor.update(cx, |ed, cx| {
                    ed.update_editor(cx, |editor| editor.merge_foreign_marks(&manifest));
                });
            }
            ClientEvent::Error(err) => {
                self.collab.last_error = Some(err);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collab_secret_account_is_scoped_per_page_and_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("Notes");
        std::fs::create_dir_all(&ws).unwrap();
        let a = collab_secret_account(&ws, &PageId::new("page-a"));
        let b = collab_secret_account(&ws, &PageId::new("page-b"));
        assert!(a.starts_with("collab-token-"));
        assert_ne!(a, b);
    }

    #[test]
    fn status_helpers_return_clear_labels_and_details() {
        assert_eq!(status_label(&SyncStatus::Connected), "Live");
        assert!(status_detail(&SyncStatus::PolicyClosed).is_some());
        assert!(status_detail(&SyncStatus::Unauthorized).is_some());
        assert!(status_detail(&SyncStatus::Connected).is_none());
    }
}
