use std::fmt;
use std::io;

pub type Result<T> = std::result::Result<T, SnapError>;

#[derive(Debug)]
pub enum SnapError {
    Io(io::Error),
    Json(serde_json::Error),
    NotFound(String),
    InvalidInput(String),
    CorruptData(String),
}

impl fmt::Display for SnapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SnapError::Io(e) => write!(f, "I/O error: {e}"),
            SnapError::Json(e) => write!(f, "JSON error: {e}"),
            SnapError::NotFound(msg) => write!(f, "Not found: {msg}"),
            SnapError::InvalidInput(msg) => write!(f, "Invalid input: {msg}"),
            SnapError::CorruptData(msg) => write!(f, "Corrupt data: {msg}"),
        }
    }
}

impl std::error::Error for SnapError {}

impl From<io::Error> for SnapError {
    fn from(value: io::Error) -> Self {
        SnapError::Io(value)
    }
}

impl From<serde_json::Error> for SnapError {
    fn from(value: serde_json::Error) -> Self {
        SnapError::Json(value)
    }
}
