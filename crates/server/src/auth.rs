use std::fmt;
use std::future::Future;

use crate::DocId;

/// What a client may do with a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Access {
    /// Get the document and the changes to it.
    Read,
    /// Change it as well.
    Write,
}

/// The token is not one that opens the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthError;

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unauthorized to access document")
    }
}

impl std::error::Error for AuthError {}

/// Says what a client may do. Tokens are the application's: it issues them
/// and it knows them here.
pub trait Authorizer: Send + Sync + 'static {
    /// What the holder of `token` may do with `doc`, which need not exist yet.
    fn authorize(
        &self,
        token: &str,
        doc: &DocId,
    ) -> impl Future<Output = Result<Access, AuthError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::AuthError;

    #[test]
    fn auth_error_implements_display_and_std_error() {
        let err: &dyn std::error::Error = &AuthError;
        assert_eq!(err.to_string(), "unauthorized to access document");
    }
}
