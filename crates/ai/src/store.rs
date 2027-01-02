//! Where the application keeps a chat, which is no part of the document.

use std::future::Future;

use lotype_storage::{DocId, StoreError};

use crate::Message;

/// The name an application gives a chat about a document.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionId(pub String);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for SessionId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for SessionId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SessionId {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

impl From<String> for SessionId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

/// What was said in a chat: what the user asked and what the model
/// answered, without the documents sent with each request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiTranscript {
    /// In the order said.
    pub messages: Vec<Message>,
}

/// Keeps chats for the application, apart from the documents: a chat is
/// one person's, and is not sent to the other peers.
pub trait AiSessionStore: Send + Sync {
    /// The chat, or `None` when there is none of that name.
    fn load(
        &self,
        doc: &DocId,
        session: &SessionId,
    ) -> impl Future<Output = Result<Option<AiTranscript>, StoreError>> + Send;

    /// Keeps the chat in place of what was kept of it.
    fn save(
        &self,
        doc: &DocId,
        session: &SessionId,
        transcript: &AiTranscript,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::SessionId;

    #[test]
    fn session_id_supports_standard_string_traits() {
        let from_str = SessionId::from("chat-1");
        let from_string = SessionId::from(String::from("chat-1"));
        assert_eq!(from_str, from_string);
        assert_eq!(from_str.to_string(), "chat-1");
        assert_eq!(from_str.as_ref(), "chat-1");

        let mut set = HashSet::new();
        set.insert(from_str);
        assert!(set.contains("chat-1"));
    }
}
