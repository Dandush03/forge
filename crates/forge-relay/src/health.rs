//! Readiness: can this instance durably write to its own regional queue?
//!
//! The probe runs one short transaction on its own two-connection pool:
//! `BEGIN; SELECT pg_current_xact_id(); COMMIT`. Asking for a transaction id
//! makes it a write transaction, so it fails on a read-only or standby
//! server, and its commit writes and flushes a WAL commit record, so it fails
//! when WAL cannot be written. It touches no table, leaves no row behind, and
//! is bounded by `readiness_timeout`.
//!
//! No destination is part of readiness: an unreachable destination must not
//! take ingress out of rotation.

use std::time::Duration;

use sqlx::postgres::{PgPool, PgPoolOptions};

/// Why the instance is not ready. Carries no connection details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NotReady {
    /// The probe did not finish within the readiness timeout.
    #[error("readiness probe timed out")]
    Timeout,
    /// The database refused or failed the write transaction.
    #[error("regional database did not accept a write")]
    Database,
}

/// The readiness probe and its dedicated pool.
#[derive(Debug, Clone)]
pub struct Readiness {
    pool: PgPool,
    timeout: Duration,
}

impl Readiness {
    /// A probe against `database_url`. Connects lazily, so a database that
    /// is down at startup only makes the instance unready.
    pub fn new(database_url: &str, timeout: Duration) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .min_connections(0)
            .acquire_timeout(timeout)
            .connect_lazy(database_url)?;
        Ok(Self { pool, timeout })
    }

    /// Run the probe once.
    pub async fn check(&self) -> Result<(), NotReady> {
        let probe = async {
            let mut tx = self.pool.begin().await?;
            sqlx::query("SELECT pg_current_xact_id()")
                .execute(&mut *tx)
                .await?;
            tx.commit().await
        };
        match tokio::time::timeout(self.timeout, probe).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(NotReady::Database),
            Err(_) => Err(NotReady::Timeout),
        }
    }
}
