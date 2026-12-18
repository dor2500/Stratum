use std::path::PathBuf;

/// Errors reported by the engine. The UI matches on `PasswordRequired` / `WrongPassword`
/// to prompt for a password and retry, and on `Cancelled` to stay quiet.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("This archive is password protected.")]
    PasswordRequired,
    #[error("The password is incorrect.")]
    WrongPassword,
    #[error("The operation was cancelled.")]
    Cancelled,
    #[error("{0}")]
    Unsupported(String),
    #[error("The archive is corrupt or in an unknown format: {0}")]
    Corrupt(String),
    #[error("{path}: {source}")]
    File {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn is_password(&self) -> bool {
        matches!(self, Error::PasswordRequired | Error::WrongPassword)
    }
}
