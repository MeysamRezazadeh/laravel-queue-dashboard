//! What the dashboard's buttons do.
//!
//! Pausing writes the same cache keys as `queue:pause` and `queue:continue`, which workers check
//! before they reserve a job. Retrying runs the application's own `queue:retry` command, so a
//! retried job goes through exactly the code path the command uses.

use std::time::Duration;

use laravel::db::col;
use laravel::process;

use crate::stats;

/// The key `queue:pause --all` sets.
pub(crate) const ALL_PAUSED: &str = "laravel:queues-paused";

/// How long a pause lasts: until someone resumes the queue.
const KEPT_FOR: Duration = Duration::from_hours(10 * 365 * 24);

/// The key `queue:pause connection:queue` sets.
pub(crate) fn paused_key(connection: &str, queue: &str) -> String {
    format!("laravel:queue-paused:{connection}:{queue}")
}

pub(crate) async fn pause(connection: &str, queue: &str) -> laravel::Result<()> {
    laravel::cache::put(&paused_key(connection, queue), true, KEPT_FOR).await
}

pub(crate) async fn resume(connection: &str, queue: &str) -> laravel::Result<()> {
    laravel::cache::forget(&paused_key(connection, queue)).await.map(drop)
}

/// Whether a failed job ID is safe to hand to a command: a UUID, as the queue writes them.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Push failed jobs back onto their queues with `queue:retry`.
pub(crate) async fn retry(ids: &[&str]) -> laravel::Result<process::ProcessResult> {
    let program = std::env::current_exe()?;
    let mut command = vec![program.to_string_lossy().into_owned(), "queue:retry".to_owned()];
    command.extend(ids.iter().map(|id| (*id).to_owned()));

    process::run(command).await
}

/// Delete a failed job without retrying it.
pub(crate) async fn forget(id: &str) -> laravel::Result<bool> {
    let Some(query) = stats::failed_query() else {
        return Ok(false);
    };

    Ok(query.filter(col("job_id").eq(id)).delete().await? > 0)
}
