use std::sync::atomic::{AtomicI64, Ordering};

static CURRENT_CONNECTIONS: AtomicI64 = AtomicI64::new(0);

pub fn add_connection() {
    CURRENT_CONNECTIONS.fetch_add(1, Ordering::SeqCst);
}

pub fn remove_connection() {
    CURRENT_CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
}

pub fn current_connections() -> i64 {
    CURRENT_CONNECTIONS.load(Ordering::SeqCst)
}
