//! Integration tests: exercise the crate only through its public API.

use std::time::Duration;

use throttle::{AcquireError, BuildError, ManualClock, RateLimiter};

mod common {
    use super::{Duration, ManualClock, RateLimiter};

    /// Builds a limiter driven by a [`ManualClock`] and returns both.
    pub(crate) fn manual(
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
            .expect("valid configuration");
        (limiter, clock)
    }
}

#[test]
fn allows_burst_up_to_capacity_then_rejects() {
    let (limiter, _clock) = common::manual(3, 1, Duration::from_secs(1));

    for _ in 0..3 {
        assert_eq!(limiter.try_acquire(1), Ok(()));
    }
    assert!(matches!(
        limiter.try_acquire(1),
        Err(AcquireError::Exhausted { .. })
    ));
}

#[test]
fn refills_over_time_and_caps_at_capacity() {
    let (limiter, clock) = common::manual(4, 2, Duration::from_secs(1));
    limiter.try_acquire(4).unwrap();
    assert_eq!(limiter.available(), 0);

    clock.advance(Duration::from_millis(500));
    assert_eq!(limiter.available(), 1);

    clock.advance(Duration::from_secs(10));
    assert_eq!(limiter.available(), 4, "must not exceed capacity");
}

#[test]
fn retry_after_is_accurate() {
    let (limiter, clock) = common::manual(2, 1, Duration::from_secs(2));
    limiter.try_acquire(2).unwrap();

    let Err(AcquireError::Exhausted { retry_after }) = limiter.try_acquire(2) else {
        panic!("expected exhaustion");
    };
    assert_eq!(retry_after, Duration::from_secs(4));

    // Waiting slightly less is not enough; waiting exactly retry_after is.
    clock.advance(retry_after.checked_sub(Duration::from_nanos(1)).unwrap());
    assert!(limiter.try_acquire(2).is_err());
    clock.advance(Duration::from_nanos(1));
    assert_eq!(limiter.try_acquire(2), Ok(()));
}

#[test]
fn zero_token_request_always_succeeds() {
    let (limiter, _clock) = common::manual(1, 1, Duration::from_secs(1));
    limiter.try_acquire(1).unwrap();
    assert_eq!(limiter.try_acquire(0), Ok(()));
}

#[test]
fn request_larger_than_capacity_is_rejected_permanently() {
    let (limiter, _clock) = common::manual(5, 1, Duration::from_secs(1));
    assert_eq!(
        limiter.try_acquire(6),
        Err(AcquireError::ExceedsCapacity {
            requested: 6,
            capacity: 5
        })
    );
    // A rejected oversized request must not consume anything.
    assert_eq!(limiter.available(), 5);
}

#[test]
fn initial_tokens_is_respected_and_clamped() {
    let limiter = RateLimiter::builder()
        .capacity(10)
        .initial_tokens(3)
        .clock(ManualClock::new())
        .build()
        .unwrap();
    assert_eq!(limiter.available(), 3);

    let limiter = RateLimiter::builder()
        .capacity(10)
        .initial_tokens(99)
        .build()
        .unwrap();
    assert_eq!(limiter.available(), 10);
}

#[test]
fn invalid_configurations_are_rejected() {
    let cases = [
        (0, 1, Duration::from_secs(1), BuildError::ZeroCapacity),
        (1, 0, Duration::from_secs(1), BuildError::ZeroRefillTokens),
        (1, 1, Duration::ZERO, BuildError::ZeroRefillPeriod),
    ];
    for (capacity, tokens, period, expected) in cases {
        let err = RateLimiter::builder()
            .capacity(capacity)
            .refill(tokens, period)
            .build()
            .unwrap_err();
        assert_eq!(err, expected);
    }
}

#[test]
fn errors_render_human_readable_messages() {
    // Errors compose with `?` into `Box<dyn Error>`.
    fn build() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        RateLimiter::builder().capacity(0).build()?;
        Ok(())
    }
    let err = AcquireError::ExceedsCapacity {
        requested: 6,
        capacity: 5,
    };
    assert_eq!(
        err.to_string(),
        "requested 6 tokens but bucket capacity is 5"
    );
    assert_eq!(
        BuildError::ZeroCapacity.to_string(),
        "capacity must be greater than zero"
    );

    assert!(build().is_err());
}

#[test]
fn long_uptime_does_not_drift() {
    // 7 tokens every 3s, observed at odd intervals for a simulated day.
    let (limiter, clock) = common::manual(u32::MAX, 7, Duration::from_secs(3));
    limiter.try_acquire(u32::MAX).unwrap();

    let step = Duration::from_millis(1_337);
    let steps: u32 = 86_400_000 / 1_337;
    for _ in 0..steps {
        clock.advance(step);
        let _ = limiter.available();
    }
    let elapsed_ms = u64::from(steps) * 1_337;
    let expected = elapsed_ms * 7 / 3_000;
    assert_eq!(u64::from(limiter.available()), expected);
}
