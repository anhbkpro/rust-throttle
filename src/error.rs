//! Error types.

use std::error::Error;
use std::fmt;
use std::time::Duration;

/// Returned by [`RateLimiterBuilder::build`](crate::RateLimiterBuilder::build)
/// when the configuration is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BuildError {
    /// The bucket capacity must be at least 1.
    ZeroCapacity,
    /// The refill amount must be at least 1 token.
    ZeroRefillTokens,
    /// The refill period must be non-zero.
    ZeroRefillPeriod,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroCapacity => f.write_str("capacity must be greater than zero"),
            Self::ZeroRefillTokens => f.write_str("refill token count must be greater than zero"),
            Self::ZeroRefillPeriod => f.write_str("refill period must be greater than zero"),
        }
    }
}

impl Error for BuildError {}

/// Returned by [`RateLimiter::try_acquire`](crate::RateLimiter::try_acquire)
/// when tokens cannot be granted right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AcquireError {
    /// Not enough tokens are available. Retrying after `retry_after` will succeed,
    /// provided no other caller consumes tokens in the meantime.
    Exhausted {
        /// Minimum time to wait before the request can be satisfied.
        retry_after: Duration,
    },
    /// The request is larger than the bucket capacity and can never succeed.
    ExceedsCapacity {
        /// Tokens requested.
        requested: u32,
        /// Bucket capacity.
        capacity: u32,
    },
}

impl fmt::Display for AcquireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exhausted { retry_after } => {
                write!(f, "rate limit exhausted; retry after {retry_after:?}")
            }
            Self::ExceedsCapacity {
                requested,
                capacity,
            } => write!(
                f,
                "requested {requested} tokens but bucket capacity is {capacity}"
            ),
        }
    }
}

impl Error for AcquireError {}
