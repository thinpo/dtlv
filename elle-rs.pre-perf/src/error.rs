//! q error vocabulary (FR-LANG-05, §11 of the requirements spec).

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QError {
    /// Error word: type, length, rank, domain, nyi, wsfull, ...
    pub word: String,
    /// Optional message payload.
    pub msg: String,
}

impl QError {
    pub fn new(word: impl Into<String>) -> Self {
        QError { word: word.into(), msg: String::new() }
    }

    pub fn with_msg(word: impl Into<String>, msg: impl Into<String>) -> Self {
        QError { word: word.into(), msg: msg.into() }
    }

    pub fn is(&self, word: &str) -> bool {
        self.word == word
    }
}

impl fmt::Display for QError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.msg.is_empty() {
            write!(f, "'{}", self.word)
        } else {
            write!(f, "'{} {}", self.word, self.msg)
        }
    }
}

impl std::error::Error for QError {}

pub type Result<T> = std::result::Result<T, QError>;

/// Convert an error into the q value (`err;msg) used by `.h.ev` / `.z.ph`.
pub fn error_value(e: &QError) -> crate::value::Value {
    crate::value::Value::List(vec![
        crate::value::Value::Sym(e.word.clone()),
        crate::value::Value::VecC(e.msg.chars().collect()),
    ])
}
