//! Notifications under SessionScope's own name (see platform::notify);
//! clicking one can open a session.

use std::sync::Mutex;

pub use crate::platform::notify::{register, show};

/// Session a clicked notification asked to open, for a window that is still
/// being built (the frontend takes it once it has loaded).
pub(crate) static PENDING_OPEN: Mutex<Option<i64>> = Mutex::new(None);

pub fn take_pending_open() -> Option<i64> {
    PENDING_OPEN.lock().ok().and_then(|mut p| p.take())
}
