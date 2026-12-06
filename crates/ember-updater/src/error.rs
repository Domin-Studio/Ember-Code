use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("updates are disabled in this build: {0}")]
    Disabled(&'static str),
    #[error("network error: {0}")]
    Network(String),
    #[error("GitHub API rate limit reached, try again later")]
    RateLimited,
    #[error("unexpected HTTP status {status} from {url}")]
    Status { status: u16, url: String },
    #[error("invalid update data: {0}")]
    Invalid(String),
    #[error("the update manifest for {0} is not signed by the Ember Code release key")]
    BadSignature(String),
    #[error("the downloaded file does not match the signed checksum")]
    ChecksumMismatch,
    #[error("{action} {path}: {source}")]
    Io { action: &'static str, path: PathBuf, source: std::io::Error },
    #[error("cancelled")]
    Cancelled,
}

impl UpdateError {
    pub(crate) fn io(action: &'static str, path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| UpdateError::Io { action, path, source }
    }
}

pub type Result<T, E = UpdateError> = std::result::Result<T, E>;
