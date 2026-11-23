use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("vault file is corrupt or not a yoink vault")]
    BadFormat,

    #[error("unsupported vault version: {0}")]
    UnsupportedVersion(u16),

    #[error("wrong password or tampered vault")]
    BadPassword,

    #[error("serialization: {0}")]
    Serde(String),

    #[error("argon2: {0}")]
    Kdf(String),

    #[error("entry not found")]
    NotFound,

    #[error("clipboard: {0}")]
    Clipboard(String),

    #[error("{0}")]
    Msg(String),

    /// Not found with a reason (no vault, no such entry or field).
    #[error("{0}")]
    Missing(String),

    /// The arguments make no sense (exit 2).
    #[error("{0}")]
    Usage(String),

    /// The vault is there but its key is not to be had without someone at
    /// a terminal: no Keychain item, a refused or locked Keychain, a 1.x
    /// vault still to migrate (exit 3). The line names what to run.
    #[error("{0}")]
    Locked(String),

    /// The key given does not open the vault.
    #[error("the key does not open the vault")]
    WrongKey,

    /// The vault's database said no (SQLCipher / SQLite).
    #[error("store: {0}")]
    Store(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The CLI's exit status for this error: 1 not found (and any other
    /// failure), 2 usage, 3 locked or no key.
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::Usage(_) => 2,
            Error::Locked(_) => 3,
            _ => 1,
        }
    }
}

#[cfg(feature = "store")]
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Store(e.to_string())
    }
}

#[cfg(feature = "store")]
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Serde(e.to_string())
    }
}

impl From<bincode::Error> for Error {
    fn from(e: bincode::Error) -> Self {
        Error::Serde(e.to_string())
    }
}

impl From<rmp_serde::encode::Error> for Error {
    fn from(e: rmp_serde::encode::Error) -> Self {
        Error::Serde(e.to_string())
    }
}

impl From<rmp_serde::decode::Error> for Error {
    fn from(e: rmp_serde::decode::Error) -> Self {
        Error::Serde(e.to_string())
    }
}
