//! Integration tests for thread-safety guarantees.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use throttle::{ManualClock, RateLimiter, SystemClock};

#[test]
fn limiter_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<RateLimiter<SystemClock>>();
    assert_send_sync::<RateLimiter<ManualClock>>();
}

#[test]
fn concurrent_callers_never_exceed_capacity() {
    const CAPACITY: u32 = 1_000;
    const THREADS: u32 = 16;
    const ATTEMPTS_PER_THREAD: u32 = 500;

    // Time is frozen, so exactly CAPACITY acquisitions can ever succeed.
    let limiter = Arc::new(
        RateLimiter::builder()
            .capacity(CAPACITY)
            .refill(1, Duration::from_secs(3600))
            .clock(ManualClock::new())
            .build()
            .unwrap(),
    );
    let granted = Arc::new(AtomicU32::new(0));

    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let limiter = Arc::clone(&limiter);
            let granted = Arc::clone(&granted);
            thread::spawn(move || {
                for _ in 0..ATTEMPTS_PER_THREAD {
                    if limiter.try_acquire(1).is_ok() {
                        granted.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
        })
        .collect();

    for handle in handles {
        handle.join().expect("worker panicked");
    }

    assert_eq!(granted.load(Ordering::Relaxed), CAPACITY);
    assert_eq!(limiter.available(), 0);
}

#[test]
fn shared_clock_drives_limiter_across_threads() {
    let clock = ManualClock::new();
    let limiter = Arc::new(
        RateLimiter::builder()
            .capacity(1)
            .refill(1, Duration::from_secs(1))
            .clock(clock.clone())
            .build()
            .unwrap(),
    );
    limiter.try_acquire(1).unwrap();

    let ticker = {
        let clock = clock.clone();
        thread::spawn(move || clock.advance(Duration::from_secs(1)))
    };
    ticker.join().unwrap();

    assert_eq!(limiter.try_acquire(1), Ok(()));
}
