use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use laravel::console::{Console, clap};
use laravel::container::Inject;
use laravel::db::{self, col, values};
use laravel::event::Event;
use laravel::prelude::*;
use laravel::queue::events::{JobOutcome, JobProcessed};
use laravel::time::Timestamp;

use crate::QueueDashboardConfig;

/// Jobs kept in memory at most while the database can't be reached. Older ones are dropped.
const MAX_BUFFERED: usize = 10_000;

/// Rows written in one insert.
const CHUNK: usize = 500;

/// Holds the jobs this process finished until the flush tick writes them to the database.
///
/// Writing on a tick keeps the database off the path of every job: a worker that runs a thousand
/// jobs a second does a few inserts a second instead of a thousand.
#[derive(Clone)]
pub struct Recorder(pub(crate) Arc<Mutex<VecDeque<Entry>>>);

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    job_id: String,
    name: String,
    connection: String,
    queue: String,
    attempt: i64,
    outcome: &'static str,
    duration_ms: i64,
    finished_at: Timestamp,
}

impl Recorder {
    /// How many finished jobs are waiting to be written.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.entries().len()
    }

    fn push(&self, entry: Entry) {
        let mut entries = self.entries();
        if entries.len() == MAX_BUFFERED {
            entries.pop_front();
        }
        entries.push_back(entry);
    }

    fn take(&self) -> Vec<Entry> {
        self.entries().drain(..).collect()
    }

    fn put_back(&self, failed: Vec<Entry>) {
        let mut entries = self.entries();
        for entry in failed.into_iter().rev() {
            if entries.len() == MAX_BUFFERED {
                break;
            }
            entries.push_front(entry);
        }
    }

    fn entries(&self) -> MutexGuard<'_, VecDeque<Entry>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) const fn outcome(outcome: JobOutcome) -> &'static str {
    match outcome {
        JobOutcome::Succeeded => "succeeded",
        JobOutcome::Released => "released",
        JobOutcome::Deleted => "deleted",
        JobOutcome::Debounced => "debounced",
        JobOutcome::MissingModels => "missing_models",
        JobOutcome::Retrying => "retrying",
        JobOutcome::Failed => "failed",
        _ => "other",
    }
}

/// Remember a job a worker just finished.
pub(crate) async fn record(event: Event<JobProcessed>, recorder: Inject<Recorder>) {
    recorder.push(Entry {
        job_id: event.job.id.to_string(),
        name: event.job.name.clone(),
        connection: event.job.connection.clone(),
        queue: event.job.queue.clone(),
        attempt: i64::from(event.job.attempt),
        outcome: outcome(event.outcome),
        duration_ms: i64::try_from(event.duration.as_millis()).unwrap_or(i64::MAX),
        finished_at: laravel::now().timestamp(),
    });
}

/// Write the jobs this process finished since the last tick.
pub(crate) async fn flush(recorder: Inject<Recorder>) -> laravel::Result<()> {
    let entries = recorder.take();

    for (index, chunk) in entries.chunks(CHUNK).enumerate() {
        let rows: Vec<_> = chunk
            .iter()
            .map(|entry| {
                values! {
                    job_id: entry.job_id.as_str(),
                    name: entry.name.as_str(),
                    connection: entry.connection.as_str(),
                    queue: entry.queue.as_str(),
                    attempt: entry.attempt,
                    outcome: entry.outcome,
                    duration_ms: entry.duration_ms,
                    minute: entry.finished_at.as_second().div_euclid(60),
                    finished_at: entry.finished_at,
                }
            })
            .collect();

        if let Err(error) = db::table("queue_dashboard_jobs").insert(rows).await {
            recorder.put_back(entries[index * CHUNK..].to_vec());
            return Err(error);
        }
    }

    Ok(())
}

/// Tell the dashboard this worker is alive and which queues it works.
pub(crate) async fn heartbeat() -> laravel::Result<()> {
    static STARTED_AT: OnceLock<Timestamp> = OnceLock::new();

    let Some(laravel::foundation::Host::Worker { connection, queues }) = laravel::foundation::host() else {
        return Ok(());
    };
    let host = host_name();
    let pid = std::process::id();
    let now = laravel::now().timestamp();
    let started_at = *STARTED_AT.get_or_init(|| now);

    db::table("queue_dashboard_workers")
        .upsert(
            values! {
                id: format!("{host}:{pid}"),
                host: host.as_str(),
                pid: i64::from(pid),
                connection: connection.as_str(),
                queues: queues.join(","),
                started_at: started_at,
                last_seen_at: now,
            },
            ["id"],
            ["connection", "queues", "last_seen_at"],
        )
        .await?;

    Ok(())
}

fn host_name() -> String {
    ["HOSTNAME", "COMPUTERNAME"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "worker".to_owned())
}

/// Delete recorded jobs older than the dashboard keeps them, and workers gone for a day.
#[derive(clap::Parser)]
#[command(name = "queue-dashboard:prune")]
pub(crate) struct Prune {
    /// Keep this many hours of jobs instead of `QUEUE_DASHBOARD_KEEP_HOURS`.
    #[arg(long, value_name = "HOURS")]
    hours: Option<u32>,
}

#[laravel::console::command]
impl Prune {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let hours = self
            .hours
            .unwrap_or_else(|| laravel::config().section::<QueueDashboardConfig>().keep_hours);
        let now = laravel::now();
        let oldest_minute = now.timestamp().as_second().div_euclid(60) - i64::from(hours) * 60;

        let jobs = db::table("queue_dashboard_jobs")
            .filter(col("minute").lt(oldest_minute))
            .delete()
            .await?;
        let workers = db::table("queue_dashboard_workers")
            .filter(col("last_seen_at").lt(now.minus(1.days()).timestamp()))
            .delete()
            .await?;

        console.success(format!("Pruned {jobs} recorded jobs and {workers} old workers."));
        Ok(())
    }
}
