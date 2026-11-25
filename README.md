# throttle

A small, dependency-free, thread-safe **token-bucket rate limiter** for Rust.

- **Integer arithmetic only**: no floating-point drift, even after long uptimes.
- **Pluggable clock**: test time-dependent code deterministically with `ManualClock`, with no `sleep`.
- **`Send + Sync`**: share one limiter across threads with `Arc`.
- **Fail-fast API**: a rejection tells you exactly how long to wait (`retry_after`).

## Documentation

- **[Technical design (docs/ARCHITECTURE.md)](docs/ARCHITECTURE.md)**: the model, refill math, concurrency and error model, with diagrams.
- API reference: `cargo doc --no-deps --open`

## Usage

```rust
use std::time::Duration;
use throttle::{AcquireError, RateLimiter};

let limiter = RateLimiter::builder()
    .capacity(10)                          // burst size
    .refill(100, Duration::from_secs(1))   // sustained 100 req/s
    .build()?;

match limiter.try_acquire(1) {
    Ok(()) => { /* handle request */ }
    Err(AcquireError::Exhausted { retry_after }) => { /* 429 + Retry-After */ }
    Err(e) => return Err(e.into()),
}
```

### Deterministic tests

```rust
use std::time::Duration;
use throttle::{ManualClock, RateLimiter};

let clock = ManualClock::new();
let limiter = RateLimiter::builder()
    .capacity(1)
    .refill(1, Duration::from_secs(1))
    .clock(clock.clone())
    .build()?;

limiter.try_acquire(1)?;
assert!(limiter.try_acquire(1).is_err());
clock.advance(Duration::from_secs(1));
assert!(limiter.try_acquire(1).is_ok());
```

## Layout

```
src/
  lib.rs        crate docs + public re-exports (the API surface)
  clock.rs      Clock trait, SystemClock, ManualClock
  error.rs      BuildError, AcquireError (#[non_exhaustive], impl Error)
  limiter.rs    RateLimiter + builder, with unit tests for internals
tests/
  limiter.rs    integration tests: behaviour through the public API
  concurrency.rs  Send/Sync and multi-threaded invariants
examples/
  basic.rs      client backing off with retry_after
docs/
  ARCHITECTURE.md  technical design + diagrams
```

## Development

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test                      # unit + integration + doc tests
cargo test --test concurrency   # a single integration test file
cargo doc --no-deps --open
cargo run --example basic
```

The MSRV is **1.85** (edition 2024). CI tests stable and MSRV on Linux, macOS and Windows.

## License

Licensed under either of MIT or Apache-2.0, at your option.
