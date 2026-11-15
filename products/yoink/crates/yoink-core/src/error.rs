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
}

pub type Result<T> = std::result::Result<T, Error>;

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
