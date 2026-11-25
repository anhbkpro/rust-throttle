//! # throttle
//!
//! A small, dependency-free, thread-safe **token-bucket rate limiter**.
//!
//! - Integer arithmetic only: no floating-point drift over long uptimes.
//! - Pluggable [`Clock`], so you can test time-dependent code deterministically
//!   with [`ManualClock`] instead of sleeping.
//! - `Send + Sync`: share one limiter across threads with an [`Arc`](std::sync::Arc).
//!
//! For the algorithm, invariants and concurrency model, see the
//! [technical design](https://github.com/OWNER/throttle/blob/main/docs/ARCHITECTURE.md)
//! (`docs/ARCHITECTURE.md` in the repository).
//!
//! ## Example
//!
//! ```
//! use std::time::Duration;
//! use throttle::{AcquireError, RateLimiter};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // A burst of 2, refilled at 2 tokens per second.
//! let limiter = RateLimiter::builder()
//!     .capacity(2)
//!     .refill(2, Duration::from_secs(1))
//!     .build()?;
//!
//! assert!(limiter.try_acquire(1).is_ok());
//! assert!(limiter.try_acquire(1).is_ok());
//!
//! match limiter.try_acquire(1) {
//!     Err(AcquireError::Exhausted { retry_after }) => {
//!         assert!(retry_after <= Duration::from_millis(500));
//!     }
//!     other => panic!("expected exhaustion, got {other:?}"),
//! }
//! # Ok(())
//! # }
//! ```

mod clock;
mod error;
mod limiter;

pub use clock::{Clock, ManualClock, SystemClock};
pub use error::{AcquireError, BuildError};
pub use limiter::{RateLimiter, RateLimiterBuilder};
