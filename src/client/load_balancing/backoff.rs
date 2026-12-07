use std::time::Duration;

pub(crate) fn exponential_backoff(retries: u32, base: Duration, max: Option<Duration>) -> Duration {
    let delay = base.saturating_mul(2u32.saturating_pow(retries));
    match max {
        Some(max) => delay.min(max),
        None => delay,
    }
}
