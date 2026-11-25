//! Run with: `cargo run --example basic`
//!
//! Simulates a client making requests faster than the allowed rate and
//! backing off using the limiter's `retry_after` hint.

use std::thread;
use std::time::{Duration, Instant};

use throttle::{AcquireError, RateLimiter};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Burst of 3, sustained 5 requests per second.
    let limiter = RateLimiter::builder()
        .capacity(3)
        .refill(5, Duration::from_secs(1))
        .build()?;

    let start = Instant::now();
    let mut sent = 0;
    while sent < 10 {
        match limiter.try_acquire(1) {
            Ok(()) => {
                sent += 1;
                println!("{:>6.0?}  request #{sent} sent", start.elapsed());
            }
            Err(AcquireError::Exhausted { retry_after }) => {
                println!(
                    "{:>6.0?}  throttled, sleeping {retry_after:?}",
                    start.elapsed()
                );
                thread::sleep(retry_after);
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
