//! Passes the current `libsqlite3-sys` on to `rusqlite` 0.37, which asks for
//! 0.35. Its [`Error`] is the only thing that `rusqlite` uses and that has
//! changed since.

use std::{error, ffi::c_int, fmt};

pub use current::*;

/// The error of 0.35, whose `extended_code` is a plain number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: ErrorCode,
    pub extended_code: c_int,
}

impl Error {
    #[must_use]
    pub fn new(result_code: c_int) -> Self {
        let code = match result_code {
            // The current release panics on it.
            SQLITE_OK => ErrorCode::Unknown,
            code => current::Error::new(code).code,
        };
        Self {
            code,
            extended_code: result_code,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.extended_code;
        write!(f, "Error code {code}: {}", code_to_str(code))
    }
}

impl error::Error for Error {}
