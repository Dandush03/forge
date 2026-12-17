//! Two small guards shared by the per-slot and batched workers.
//!
//! - [`caught`] runs a handler's future and turns a panic inside it into
//!   a `Failed` outcome, so the row is finalized (and retried) like any
//!   other failure instead of staying `in_progress` while its heartbeat
//!   keeps it fresh.
//! - [`bounded`] caps one heartbeat statement, so a query that never
//!   returns (a half-open connection) cannot stall the loop that runs it.

use std::any::Any;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use super::JobOutcome;
use crate::storage::error::{Result, StorageError};
use crate::storage::types::JobRecord;

/// The longest one heartbeat statement may take.
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(5);

/// Polls the inner future inside `catch_unwind`.
struct CatchUnwind<F> {
    fut: Pin<Box<F>>,
}

impl<F: Future> Future for CatchUnwind<F> {
    type Output = std::result::Result<F::Output, Box<dyn Any + Send>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let fut = self.fut.as_mut();
        match catch_unwind(AssertUnwindSafe(|| fut.poll(cx))) {
            Ok(Poll::Ready(out)) => Poll::Ready(Ok(out)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(panic) => Poll::Ready(Err(panic)),
        }
    }
}

/// Run one handler future; a panic becomes `JobOutcome::Failed`.
pub(super) async fn caught<F>(fut: F, job: &JobRecord) -> JobOutcome
where
    F: Future<Output = JobOutcome>,
{
    match (CatchUnwind { fut: Box::pin(fut) }).await {
        Ok(outcome) => outcome,
        Err(panic) => {
            let what = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a panic".to_owned());
            let message = format!("handler panicked: {what}");
            tracing::error!(
                job_id = %job.id.as_str(),
                queue = %job.queue_name,
                kind = %job.kind,
                "{message}"
            );
            JobOutcome::Failed(message)
        }
    }
}

/// Run one heartbeat statement, giving up after [`HEARTBEAT_TIMEOUT`].
pub(super) async fn bounded<T>(fut: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(HEARTBEAT_TIMEOUT, fut)
        .await
        .unwrap_or_else(|_| Err(StorageError::Backend("heartbeat timed out".to_owned())))
}
