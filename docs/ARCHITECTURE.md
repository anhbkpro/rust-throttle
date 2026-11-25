# throttle: Technical Design

| | |
|---|---|
| **Crate** | `throttle` 0.1.0 |
| **Scope** | In-process, thread-safe token-bucket rate limiting |
| **Dependencies** | None (std only) |
| **MSRV** | 1.85 (edition 2024) |

## 1. Goals and non-goals

**Goals**

- Admit or reject work in constant time with no background threads or timers.
- Never grant more than the configured rate, under any thread interleaving.
- Never drift: after any amount of uptime, tokens issued = ⌊elapsed × rate⌋ (capped by capacity).
- Tell rejected callers *exactly* how long to wait (`retry_after`).
- Be testable without real time passing.

**Non-goals (for 0.1)**

- Distributed rate limiting (Redis, etc.); this limiter guards a single process.
- Blocking or async `acquire().await`; callers decide how to wait (see §9).
- Fairness or queuing between waiting callers.

## 2. The token-bucket model

A bucket holds at most `capacity` tokens. Tokens drip in continuously at
`refill_tokens / refill_period`. A request for `n` tokens succeeds only if `n`
tokens are in the bucket, and removes them.

```mermaid
flowchart LR
    R["Refill<br/>refill_tokens per refill_period"] -->|drip| B[("Bucket<br/>0 ≤ tokens ≤ capacity")]
    B -->|"try_acquire(n)<br/>tokens ≥ n"| OK["Ok(()) — tokens -= n"]
    B -->|"tokens < n"| EX["Err(Exhausted { retry_after })"]
    B -.->|"overflow discarded"| X(("∅"))
```

So there are two knobs:

- **`capacity`** sets the largest *burst* the bucket can absorb after being idle.
- **`refill`** sets the *sustained* rate over the long run.

For example, `capacity(10).refill(100, 1s)` lets through 10 requests instantly, then 100 per second.

## 3. Architecture

```mermaid
classDiagram
    direction LR
    class Clock {
        <<trait>>
        +now() Instant
    }
    class SystemClock
    class ManualClock {
        -now: Arc~Mutex~Instant~~
        +new() ManualClock
        +advance(Duration)
    }
    class RateLimiterBuilder~C~ {
        -capacity: u32
        -refill_tokens: u32
        -refill_period: Duration
        -initial_tokens: Option~u32~
        -clock: C
        +capacity(u32) Self
        +refill(u32, Duration) Self
        +initial_tokens(u32) Self
        +clock(C2) RateLimiterBuilder~C2~
        +build() Result#lt;RateLimiter#lt;C#gt;, BuildError#gt;
    }
    class RateLimiter~C~ {
        -capacity: u32
        -refill_tokens: u32
        -refill_period: Duration
        -clock: C
        -state: Mutex~State~
        +builder() RateLimiterBuilder
        +try_acquire(u32) Result#lt;#40;#41;, AcquireError#gt;
        +available() u32
        +capacity() u32
    }
    class State {
        tokens: u32
        last_refill: Instant
    }
    class BuildError {
        <<enum>>
        ZeroCapacity
        ZeroRefillTokens
        ZeroRefillPeriod
    }
    class AcquireError {
        <<enum>>
        Exhausted(retry_after)
        ExceedsCapacity(requested, capacity)
    }

    Clock <|.. SystemClock
    Clock <|.. ManualClock
    RateLimiterBuilder ..> RateLimiter : build()
    RateLimiterBuilder ..> BuildError
    RateLimiter *-- State
    RateLimiter o-- Clock
    RateLimiter ..> AcquireError
```

| Module | Responsibility |
|---|---|
| `lib.rs` | Crate docs and public re-exports; the only public surface |
| `clock.rs` | `Clock` trait, the real `SystemClock`, the test `ManualClock`, blanket `impl Clock for Arc<C>` |
| `error.rs` | `BuildError`, `AcquireError`: `#[non_exhaustive]`, implement `Display` + `std::error::Error` |
| `limiter.rs` | `RateLimiter`, `RateLimiterBuilder`, refill math, and unit tests for internals |

**Immutable configuration, mutable state.** `capacity`, `refill_tokens` and
`refill_period` are fixed after `build()` and read without locking. Only
`State` (two words) lives behind the `Mutex`.

**The clock is a generic parameter, not `dyn Clock`.** `RateLimiter<C = SystemClock>`
is monomorphised, so production code pays no vtable cost, and the default type
parameter keeps signatures short (`RateLimiter` means `RateLimiter<SystemClock>`).

## 4. State and invariants

```text
State {
    tokens:      u32,      // whole tokens currently in the bucket
    last_refill: Instant,  // time up to which elapsed time has been converted into tokens
}
```

These hold whenever the lock is released:

1. `0 ≤ tokens ≤ capacity`
2. `last_refill ≤ clock.now()`
3. Time in `[last_refill, now)` has **not yet** been credited. It is
   "partial progress" toward the next whole token, and it is never thrown away
   except when the bucket is full.

Invariant 3 is what makes the limiter drift-free. Unlike a float accumulator,
the fractional token lives in the *timestamp*, not in the token count.

## 5. `try_acquire` flow

```mermaid
flowchart TD
    A(["try_acquire(n)"]) --> B{"n > capacity?"}
    B -- yes --> E1["Err(ExceedsCapacity)<br/>(no lock taken, nothing consumed)"]
    B -- no --> C["now = clock.now()"]
    C --> D["lock state"]
    D --> F["refill(state, now)  — §6"]
    F --> G{"tokens ≥ n?"}
    G -- yes --> H["tokens -= n"] --> OK(["Ok(())"])
    G -- no --> I["missing = n - tokens"]
    I --> J["retry_after = wait_for(missing)  — §7"]
    J --> E2(["Err(Exhausted { retry_after })"])
```

`available()` follows the same path up to `refill` and returns `tokens` without
consuming anything.

## 6. Refill algorithm (integer, drift-free)

All arithmetic is done in **`u128` nanoseconds**, so it can't overflow:
`u64::MAX` ns (about 584 years) × `u32::MAX` tokens is still well below `u128::MAX`.

```text
refill(state, now):
    if tokens >= capacity:                  # full: nothing to earn
        last_refill = now                   # don't bank idle time
        return

    elapsed = now - last_refill             # ns, saturating at 0
    earned  = ⌊elapsed × refill_tokens / period⌋
    if earned == 0: return                  # keep partial progress

    if tokens + earned >= capacity:
        tokens      = capacity
        last_refill = now                   # overflow discarded
    else:
        tokens      += earned
        spent        = ⌈earned × period / refill_tokens⌉
        last_refill += spent                # advance only by time actually converted
```

```mermaid
flowchart TD
    S(["refill(state, now)"]) --> F{"tokens ≥ capacity?"}
    F -- yes --> F1["last_refill = now"] --> R(["return"])
    F -- no --> E["earned = ⌊elapsed·rate / period⌋"]
    E --> Z{"earned == 0?"}
    Z -- yes --> R2(["return — partial progress kept"])
    Z -- no --> C{"tokens + earned ≥ capacity?"}
    C -- yes --> C1["tokens = capacity<br/>last_refill = now"] --> R3(["return"])
    C -- no --> C2["tokens += earned<br/>last_refill += ⌈earned·period / rate⌉"] --> R4(["return"])
```

### Why advance `last_refill` by `spent` and not by `now`?

If we set `last_refill = now`, every call would throw away the fractional
token. A caller polling every 0.7 s on a "1 token / s" limiter would earn
nothing at 0.7 s and would reset the clock each time, so it would **starve
forever**. Advancing by `spent` keeps the remainder.

### Why does `⌈⌉` keep the limiter safe?

Rounding `spent` *up* moves `last_refill` slightly further forward than the
exact value, which can only delay the next token by under 1 ns. It can never
grant early. Since `earned × period / rate ≤ elapsed` and `elapsed` is a whole
number of ns, `spent ≤ elapsed` always holds, so `last_refill` never passes `now`
(invariant 2).

### Worked example

`capacity = 4`, `refill = 2 tokens / 1 s` (one token every 500 ms). The bucket is drained at t = 0.

```text
time ─────────────────────────────────────────────────────────────▶
      0ms            500ms   700ms             1000ms
      │               │       │                  │
      ●───────────────┼───────●                  │   call @700ms
      last_refill=0   │       elapsed=700ms      │   earned=⌊700·2/1000⌋=1
                      │                          │   tokens 0→1
                      ●═══════╪──────────────────●   last_refill += ⌈1·1000/2⌉ = 500ms
                      │  200ms partial progress  │   (200ms is kept, not lost)
                      │                          │
                      └──────────────────────────●   call @1000ms
                                                     elapsed=500ms → earned=1
                                                     tokens 1→2, last_refill=1000ms
```

| t | call | elapsed since `last_refill` | earned | tokens after | `last_refill` after |
|---|---|---|---|---|---|
| 0 ms | `try_acquire(4)` | – | – | 0 | 0 ms |
| 700 ms | `available()` | 700 ms | 1 | 1 | **500 ms** (not 700) |
| 1000 ms | `available()` | 500 ms | 1 | 2 | 1000 ms |
| 1000 ms | `try_acquire(3)` | 0 | 0 | 2, rejected | 1000 ms |

The last row returns `retry_after = 500 ms`; see the next section.

## 7. Computing `retry_after`

After a refill, the bucket holds `tokens` whole tokens plus partial progress
`now − last_refill`. To earn `missing` more tokens we need a total of
`⌈missing × period / refill_tokens⌉` since `last_refill`:

```text
needed      = ⌈missing × period / refill_tokens⌉
progressed  = now − last_refill
retry_after = needed − progressed      (saturating at 0)
```

```mermaid
sequenceDiagram
    autonumber
    participant C as Caller
    participant L as RateLimiter
    participant K as Clock
    C->>L: try_acquire(3)
    L->>K: now()
    K-->>L: t = 1000ms
    Note over L: refill → tokens = 2<br/>missing = 1, needed = 500ms<br/>progressed = 0
    L-->>C: Err(Exhausted { retry_after: 500ms })
    Note over C: sleep / schedule / return HTTP 429<br/>Retry-After: 1
    C->>L: try_acquire(3)
    L->>K: now()
    K-->>L: t = 1500ms
    Note over L: refill → tokens = 3
    L-->>C: Ok(())
```

The guarantee is precise. The integration test `retry_after_is_accurate`
checks that waiting `retry_after − 1 ns` still fails and waiting
`retry_after` succeeds. The one caveat: if other callers take tokens in
between, the retry can fail again. `retry_after` is a lower bound, not a reservation.

## 8. Concurrency model

- `RateLimiter<C>` is `Send + Sync` whenever `C: Clock`, and `Clock: Send + Sync`
  is a supertrait. Share it with `Arc<RateLimiter>`.
- Each `try_acquire` takes the lock once and does refill, check and decrement
  as one atomic step. A check-then-act race between threads is therefore impossible.
- The clock is read **before** taking the lock, which keeps the critical section
  to a few integer operations. If a thread reads `now` and is then pre-empted
  while another thread advances `last_refill` past it, `saturating_duration_since`
  returns 0 and that call earns nothing. That is safe: it errs toward rejecting,
  never toward over-granting.

```mermaid
sequenceDiagram
    participant T1 as Thread 1
    participant M as Mutex<State>
    participant T2 as Thread 2
    Note over M: tokens = 1
    T1->>M: lock()
    T2->>M: lock() (blocks)
    Note over T1,M: refill · 1 ≥ 1 · tokens = 0
    T1->>M: unlock → Ok(())
    M-->>T2: acquired
    Note over T2,M: refill · 0 < 1
    T2->>M: unlock → Err(Exhausted)
```

**Poisoning.** If a thread panics while holding the lock, the state is still
valid, because every mutation is a complete, panic-free integer update. So
`lock()` recovers with `PoisonError::into_inner` instead of turning one panic
into a crash for every later caller.

**Why a `Mutex` and not atomics?** `State` is two fields that must change
together. A lock-free version would need to pack `(tokens, last_refill)` into one
`AtomicU128`, which isn't stable, or run a CAS retry loop on an `AtomicU64` with a
lossy timestamp. An uncontended `std::sync::Mutex` (futex-based) costs about
20 ns. That's negligible next to the I/O a rate limiter normally guards, and much
easier to verify.

## 9. Error model

| Error | When | Retryable? | Typical mapping |
|---|---|---|---|
| `BuildError::ZeroCapacity` | `capacity(0)` | No (config bug) | Fail at startup |
| `BuildError::ZeroRefillTokens` | `refill(0, _)` | No | Fail at startup |
| `BuildError::ZeroRefillPeriod` | `refill(_, Duration::ZERO)` | No | Fail at startup |
| `AcquireError::Exhausted { retry_after }` | not enough tokens yet | **Yes**, after `retry_after` | HTTP 429 + `Retry-After`, gRPC `RESOURCE_EXHAUSTED` |
| `AcquireError::ExceedsCapacity { .. }` | `n > capacity` | **Never** | HTTP 413 / 400, or split the request |

Both enums are `#[non_exhaustive]`, so new variants can be added in a minor
release. Downstream `match` statements must include a `_` arm.

The API is **fail-fast on purpose**: the limiter never sleeps. Callers choose
the right wait for their runtime (`thread::sleep`, `tokio::time::sleep`,
rescheduling a job, or returning 429 to the client).

## 10. Testing strategy

```mermaid
flowchart LR
    subgraph Unit["src/limiter.rs #[cfg(test)]"]
        U1["fractional progress kept"]
        U2["idle time while full not banked"]
        U3["retry_after with partial progress"]
    end
    subgraph Integ["tests/ (public API only)"]
        I1["limiter.rs<br/>burst · refill · cap · retry_after<br/>config validation · errors · 24h drift"]
        I2["concurrency.rs<br/>Send+Sync · 16 threads never exceed capacity"]
    end
    subgraph Doc["doctests"]
        D1["lib.rs example"]
        D2["ManualClock example"]
    end
    MC(["ManualClock"]) -.drives.-> Unit
    MC -.drives.-> Integ
```

- **No test sleeps.** `ManualClock` clones share one `Arc<Mutex<Instant>>`.
  The limiter gets one clone and the test calls `advance()` on another, so
  time-dependent behaviour is deterministic and fast.
- **Drift test.** The test simulates 24 h with odd 1,337 ms steps against a
  7-tokens-per-3s rate and asserts the exact integer count. A float version fails this test.
- **Concurrency test.** Time is frozen with capacity 1,000, and 16 threads make
  8,000 attempts. Exactly 1,000 must succeed.
- **CI** runs `fmt`, `clippy -D warnings` (pedantic) and `doc -D warnings`, then
  tests on {Linux, macOS, Windows} × {stable, MSRV 1.85}.

## 11. Complexity and performance

| Operation | Time | Allocations | Lock hold |
|---|---|---|---|
| `try_acquire` | O(1) | 0 | a few u128 mul/div |
| `available` | O(1) | 0 | same |
| `capacity` | O(1) | 0 | none |
| `build` | O(1) | 0 | none |

Memory: 56 bytes per limiter with `SystemClock` (64 with `ManualClock`), measured on x86-64 Linux. There are no background
tasks or timers, so an idle limiter costs nothing.

## 12. Usage patterns

**Per-key limiting** (for example, per API key) composes outside the crate:

```rust
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use throttle::RateLimiter;

struct PerKey {
    limiters: Mutex<HashMap<String, Arc<RateLimiter>>>,
}
// look up or insert under the map lock, then call try_acquire outside it.
```

**Weighted requests**: charge by cost, for example `try_acquire(bytes / 1024)`
for bandwidth. Make sure `capacity` is at least the largest single cost, or
those requests get `ExceedsCapacity`.

## 13. Future work

- `acquire(n)` / `acquire(n).await` behind `blocking` / `tokio` features.
- A `reserve(n) -> Reservation` that lets callers queue fairly.
- A keyed limiter with idle eviction (`throttle::keyed`).
- Optional `metrics` / `tracing` hooks for grants and rejections.
