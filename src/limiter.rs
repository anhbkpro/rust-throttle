//! The token-bucket rate limiter.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::clock::{Clock, SystemClock};
use crate::error::{AcquireError, BuildError};

/// A thread-safe token-bucket rate limiter.
///
/// The bucket holds up to `capacity` tokens and gains `refill_tokens` every
/// `refill_period`, accrued continuously. Each call to
/// [`try_acquire`](Self::try_acquire) consumes tokens or fails fast with how
/// long to wait.
///
/// Construct one with [`RateLimiter::builder`].
#[derive(Debug)]
pub struct RateLimiter<C = SystemClock> {
    capacity: u32,
    refill_tokens: u32,
    refill_period: Duration,
    clock: C,
    state: Mutex<State>,
}

#[derive(Debug)]
struct State {
    tokens: u32,
    /// Instant up to which elapsed time has already been converted into tokens.
    last_refill: Instant,
}

impl RateLimiter<SystemClock> {
    /// Starts building a limiter backed by the [`SystemClock`].
    pub fn builder() -> RateLimiterBuilder<SystemClock> {
        RateLimiterBuilder::new()
    }
}

impl<C: Clock> RateLimiter<C> {
    /// Attempts to take `tokens` from the bucket without blocking.
    ///
    /// Requesting `0` tokens always succeeds.
    ///
    /// # Errors
    ///
    /// - [`AcquireError::ExceedsCapacity`] if `tokens` is larger than the
    ///   capacity; such a request can never succeed.
    /// - [`AcquireError::Exhausted`] if not enough tokens are available yet;
    ///   the error says how long to wait.
    pub fn try_acquire(&self, tokens: u32) -> Result<(), AcquireError> {
        if tokens > self.capacity {
            return Err(AcquireError::ExceedsCapacity {
                requested: tokens,
                capacity: self.capacity,
            });
        }

        let now = self.clock.now();
        let mut state = self.lock();
        self.refill(&mut state, now);

        if state.tokens >= tokens {
            state.tokens -= tokens;
            Ok(())
        } else {
            let missing = tokens - state.tokens;
            Err(AcquireError::Exhausted {
                retry_after: self.wait_for(&state, missing, now),
            })
        }
    }

    /// Returns the number of tokens available right now.
    ///
    /// The value may be stale as soon as it is returned if other threads share
    /// this limiter; use it for metrics, not for admission decisions.
    pub fn available(&self) -> u32 {
        let now = self.clock.now();
        let mut state = self.lock();
        self.refill(&mut state, now);
        state.tokens
    }

    /// Returns the maximum number of tokens the bucket can hold.
    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    /// The state is updated atomically under the lock, so it is always
    /// consistent even if a previous holder panicked; recover from poisoning.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn refill(&self, state: &mut State, now: Instant) {
        if state.tokens >= self.capacity {
            state.last_refill = now;
            return;
        }

        let elapsed = now.saturating_duration_since(state.last_refill).as_nanos();
        let period = self.refill_period.as_nanos();
        let earned = elapsed * u128::from(self.refill_tokens) / period;
        if earned == 0 {
            return;
        }

        let total = u128::from(state.tokens) + earned;
        if total >= u128::from(self.capacity) {
            state.tokens = self.capacity;
            state.last_refill = now;
        } else {
            // `total < capacity <= u32::MAX`, so the conversion cannot fail.
            state.tokens = u32::try_from(total).unwrap_or(self.capacity);
            // Advance only by the time "spent" on whole tokens, keeping the
            // fractional remainder so no accrued time is lost.
            let spent = (earned * period).div_ceil(u128::from(self.refill_tokens));
            state.last_refill += nanos(spent);
        }
    }

    fn wait_for(&self, state: &State, missing: u32, now: Instant) -> Duration {
        let needed = (u128::from(missing) * self.refill_period.as_nanos())
            .div_ceil(u128::from(self.refill_tokens));
        let progressed = now.saturating_duration_since(state.last_refill).as_nanos();
        nanos(needed.saturating_sub(progressed))
    }
}

/// Builder for [`RateLimiter`].
///
/// Defaults: capacity `1`, refill `1` token per second, bucket starts full.
#[derive(Debug, Clone)]
#[must_use = "a builder does nothing until `build` is called"]
pub struct RateLimiterBuilder<C = SystemClock> {
    capacity: u32,
    refill_tokens: u32,
    refill_period: Duration,
    initial_tokens: Option<u32>,
    clock: C,
}

impl RateLimiterBuilder<SystemClock> {
    fn new() -> Self {
        Self {
            capacity: 1,
            refill_tokens: 1,
            refill_period: Duration::from_secs(1),
            initial_tokens: None,
            clock: SystemClock,
        }
    }
}

impl<C: Clock> RateLimiterBuilder<C> {
    /// Sets the maximum burst size.
    pub fn capacity(mut self, capacity: u32) -> Self {
        self.capacity = capacity;
        self
    }

    /// Sets the refill rate: `tokens` are added every `period`.
    pub fn refill(mut self, tokens: u32, period: Duration) -> Self {
        self.refill_tokens = tokens;
        self.refill_period = period;
        self
    }

    /// Sets how many tokens the bucket starts with (clamped to capacity).
    /// Defaults to a full bucket.
    pub fn initial_tokens(mut self, tokens: u32) -> Self {
        self.initial_tokens = Some(tokens);
        self
    }

    /// Replaces the time source, e.g. with a [`ManualClock`](crate::ManualClock)
    /// in tests.
    pub fn clock<C2: Clock>(self, clock: C2) -> RateLimiterBuilder<C2> {
        RateLimiterBuilder {
            capacity: self.capacity,
            refill_tokens: self.refill_tokens,
            refill_period: self.refill_period,
            initial_tokens: self.initial_tokens,
            clock,
        }
    }

    /// Validates the configuration and builds the limiter.
    ///
    /// # Errors
    ///
    /// Returns a [`BuildError`] if the capacity, refill token count or refill
    /// period is zero.
    pub fn build(self) -> Result<RateLimiter<C>, BuildError> {
        if self.capacity == 0 {
            return Err(BuildError::ZeroCapacity);
        }
        if self.refill_tokens == 0 {
            return Err(BuildError::ZeroRefillTokens);
        }
        if self.refill_period.is_zero() {
            return Err(BuildError::ZeroRefillPeriod);
        }

        let tokens = self
            .initial_tokens
            .map_or(self.capacity, |t| t.min(self.capacity));
        let last_refill = self.clock.now();

        Ok(RateLimiter {
            capacity: self.capacity,
            refill_tokens: self.refill_tokens,
            refill_period: self.refill_period,
            clock: self.clock,
            state: Mutex::new(State {
                tokens,
                last_refill,
            }),
        })
    }
}

fn nanos(n: u128) -> Duration {
    Duration::from_nanos(u64::try_from(n).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ManualClock;

    fn limiter(
        capacity: u32,
        tokens: u32,
        period: Duration,
    ) -> (RateLimiter<ManualClock>, ManualClock) {
        let clock = ManualClock::new();
        let limiter = RateLimiter::builder()
            .capacity(capacity)
            .refill(tokens, period)
            .clock(clock.clone())
            .build()
            .expect("valid config");
        (limiter, clock)
    }

    #[test]
    fn fractional_progress_is_not_lost() {
        // 1 token per 3s; advancing 1s three times must yield exactly 1 token.
        let (l, clock) = limiter(5, 1, Duration::from_secs(3));
        l.try_acquire(5).unwrap();
        for _ in 0..3 {
            clock.advance(Duration::from_secs(1));
            let _ = l.available(); // force intermediate refills
        }
        assert_eq!(l.available(), 1);
    }

    #[test]
    fn idle_time_while_full_does_not_bank_extra_tokens() {
        let (l, clock) = limiter(2, 1, Duration::from_secs(1));
        clock.advance(Duration::from_secs(60));
        assert_eq!(l.available(), 2);
        l.try_acquire(2).unwrap();
        clock.advance(Duration::from_millis(999));
        assert_eq!(l.available(), 0);
    }

    #[test]
    fn retry_after_accounts_for_partial_progress() {
        let (l, clock) = limiter(1, 1, Duration::from_secs(1));
        l.try_acquire(1).unwrap();
        clock.advance(Duration::from_millis(400));
        assert_eq!(
            l.try_acquire(1),
            Err(AcquireError::Exhausted {
                retry_after: Duration::from_millis(600)
            })
        );
    }
}
