//! Explicit compile-time registration; no runtime directory scanning or code loading.
#[cfg(feature = "contributed-harnesses")]
pub mod contributed;
pub mod core;

use crate::native_v2_runner::RetryHint;

impl RetryHint {
    pub(crate) fn from_http(status: u16) -> Self {
        match status {
            429 => Self::Throttled,
            408 | 500 | 502 | 503 | 504 => Self::Transient,
            _ => Self::Permanent,
        }
    }
}

#[cfg(test)]
mod tests;
