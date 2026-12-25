//! Errors of reading JSON messages. The two framings are in `ipc` and `nmh`.

use std::io;

/// Where a JSON text went wrong.
///
/// `serde_json` quotes the offending value in its own messages, and that value can be a password.
/// This type keeps only the position, so it is safe to log and to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("line {line}, column {column}")]
pub struct JsonError {
    pub line: usize,
    pub column: usize,
}

impl From<serde_json::Error> for JsonError {
    fn from(error: serde_json::Error) -> Self {
        Self {
            line: error.line(),
            column: error.column(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("the connection failed: {0}")]
    Io(#[from] io::Error),
    #[error("the message is too long")]
    TooLong,
    #[error("the connection ended inside a message")]
    Truncated,
    #[error("the message is not valid at {0}")]
    Malformed(#[from] JsonError),
}

pub(crate) fn encode(message: &impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(message).expect("message types always serialize")
}
