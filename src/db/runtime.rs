//! The Tokio runtime that database work runs on.
//!
//! GPUI schedules futures on its own thread pools, which have no Tokio reactor,
//! so SQLx futures must be spawned onto a runtime of their own. Keeping that
//! runtime here means the UI never learns about Tokio.

use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::{Handle, Runtime};

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

fn handle() -> &'static Handle {
    RUNTIME
        .get_or_init(|| {
            Runtime::new().expect("failed to start the Tokio runtime for database work")
        })
        .handle()
}

/// Runs a database future on the database runtime.
///
/// Await the returned future from a GPUI task: it resolves when the work is
/// done and never blocks the UI thread.
pub async fn run<T>(future: impl Future<Output = T> + Send + 'static) -> T
where
    T: Send + 'static,
{
    handle()
        .spawn(future)
        .await
        .expect("database task panicked")
}

/// Starts a database future without waiting for it.
///
/// Used when there is no GPUI context to await on, such as releasing a
/// connection while the form is being dropped.
pub fn spawn(future: impl Future<Output = ()> + Send + 'static) {
    handle().spawn(future);
}

/// Enters the database runtime, for building a pool outside a task in tests.
#[cfg(test)]
pub(crate) fn enter() -> tokio::runtime::EnterGuard<'static> {
    handle().enter()
}
