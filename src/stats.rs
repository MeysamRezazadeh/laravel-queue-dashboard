use std::collections::BTreeSet;

use laravel::config::queue::FailedJobs;
use laravel::db::{self, col};
use laravel::time::Timestamp;
use serde::Serialize;
use serde_json::Value;

use crate::QueueDashboardConfig;

pub(crate) const JOBS: &str = "queue_dashboard_jobs";
pub(crate) const WORKERS: &str = "queue_dashboard_workers";

/// A worker that hasn't reported for this many seconds counts as gone.
const ALIVE_FOR: i64 = 60;

/// The time window the overview covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) enum Period {
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "6h")]
    SixHours,
    #[serde(rename = "24h")]
    Day,
}

impl Period {
    pub(crate) fn parse(value: Option<&str>) -> Self {
        match value {
            Some("6h") => Self::SixHours,
            Some("24h") => Self::Day,
            _ => Self::Hour,
        }
    }

    const fn minutes(self) -> i64 {
        match self {
            Self::Hour => 60,
            Self::SixHours => 360,
            Self::Day => 1440,
        }
    }

    /// Minutes per bar on the chart, so every period draws 60 to 72 bars.
    const fn bucket(self) -> i64 {
        match self {
            Self::Hour => 1,
            Self::SixHours => 5,
            Self::Day => 20,
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct Totals {
    pub jobs: u64,
    pub failed: u64,
    pub retried: u64,
    pub per_minute: String,
    pub avg_ms: i64,
    pub max_ms: i64,
}

#[derive(Debug, Serialize)]
pub(crate) struct Bar {
    pub x: f64,
    pub width: f64,
    pub ok_y: f64,
    pub ok_height: f64,
    pub failed_y: f64,
    pub failed_height: f64,
    pub jobs: i64,
    pub failed: i64,
    pub label: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct Chart {
    pub bars: Vec<Bar>,
    pub peak: i64,
}

#[derive(Debug, Serialize)]
pub(crate) struct QueueRow {
    pub connection: String,
    pub queue: String,
    pub pending: Option<u64>,
    pub delayed: Option<u64>,
    pub reserved: Option<u64>,
    pub paused: bool,
}

#[derive(Debug, Serialize, db::FromRow)]
pub(crate) struct WorkerRow {
    pub id: String,
    pub host: String,
    pub pid: i64,
    pub connection: String,
    pub queues: String,
    pub started_at: Timestamp,
    pub last_seen_at: Timestamp,
}

#[derive(Debug, Serialize)]
pub(crate) struct Worker {
    pub host: String,
    pub pid: i64,
    pub connection: String,
    pub queues: String,
    pub alive: bool,
    pub uptime: String,
    pub last_seen: String,
}

#[derive(Debug, Serialize, db::FromRow)]
pub(crate) struct JobStat {
    pub name: String,
    pub total: i64,
    pub failed: Option<i64>,
    pub avg_ms: Option<f64>,
    pub max_ms: Option<i64>,
}

#[derive(Debug, db::FromRow)]
struct RecentRow {
    job_id: String,
    name: String,
    connection: String,
    queue: String,
    attempt: i64,
    outcome: String,
    duration_ms: i64,
    finished_at: Timestamp,
}

#[derive(Debug, Serialize)]
pub(crate) struct Recent {
    pub job_id: String,
    pub name: String,
    pub connection: String,
    pub queue: String,
    pub attempt: i64,
    pub outcome: String,
    pub duration: String,
    pub finished: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct Overview {
    pub period: Period,
    pub totals: Totals,
    pub chart: Chart,
    pub queues: Vec<QueueRow>,
    pub workers: Vec<Worker>,
    pub jobs: Vec<JobStat>,
    pub recent: Vec<Recent>,
    pub failed_total: Option<u64>,
    pub all_paused: bool,
}

fn current_minute() -> i64 {
    laravel::now().timestamp().as_second().div_euclid(60)
}

pub(crate) async fn overview(period: Period) -> laravel::Result<Overview> {
    let now = current_minute();
    let from = now - period.minutes() + 1;
    let window = db::table(JOBS).filter(col("minute").ge(from));

    let jobs = window.count().await?;
    let failed = window.clone().filter(col("outcome").eq("failed")).count().await?;
    let retried = window.clone().filter(col("outcome").eq("retrying")).count().await?;
    let avg_ms = window.avg("duration_ms").await?.unwrap_or_default();
    let max_ms: i64 = window.max("duration_ms").await?.unwrap_or_default();

    #[allow(clippy::cast_precision_loss)]
    let totals = Totals {
        jobs,
        failed,
        retried,
        per_minute: format!("{:.1}", jobs as f64 / period.minutes() as f64),
        #[allow(clippy::cast_possible_truncation)]
        avg_ms: avg_ms.round() as i64,
        max_ms,
    };

    Ok(Overview {
        period,
        totals,
        chart: chart(period, from, now).await?,
        queues: queues(from).await?,
        workers: workers().await?,
        jobs: job_stats(from).await?,
        recent: recent().await?,
        failed_total: failed_total().await.ok().flatten(),
        all_paused: laravel::cache::has(crate::actions::ALL_PAUSED).await.unwrap_or(false),
    })
}

async fn chart(period: Period, from: i64, now: i64) -> laravel::Result<Chart> {
    let bucket = period.bucket();
    let rows: Vec<(i64, i64, Option<i64>)> = db::table(JOBS)
        .select((
            col("minute").alias("minute"),
            col("*").count().alias("jobs"),
            failed_sum().alias("failed"),
        ))
        .filter(col("minute").ge(from))
        .group_by(["minute"])
        .get()
        .await?;

    let slots = usize::try_from(period.minutes() / bucket).unwrap_or(60);
    let mut counts = vec![(0_i64, 0_i64); slots];
    for (minute, jobs, failed) in rows {
        let slot = usize::try_from((minute - from) / bucket).unwrap_or(0).min(slots - 1);
        counts[slot].0 += jobs;
        counts[slot].1 += failed.unwrap_or(0);
    }

    let peak = counts.iter().map(|(jobs, _)| *jobs).max().unwrap_or(0).max(1);
    #[allow(clippy::cast_precision_loss)]
    let (width, height, peak_f) = (600.0 / slots as f64, 120.0, peak as f64);

    let bars = counts
        .iter()
        .enumerate()
        .map(|(slot, (jobs, failed))| {
            #[allow(clippy::cast_precision_loss)]
            let (total_height, failed_height) = (*jobs as f64 / peak_f * height, *failed as f64 / peak_f * height);
            let start = from + i64::try_from(slot).unwrap_or(0) * bucket;
            #[allow(clippy::cast_precision_loss)]
            Bar {
                x: slot as f64 * width,
                width: (width - 1.0).max(1.0),
                ok_y: height - total_height,
                ok_height: total_height - failed_height,
                failed_y: height - failed_height,
                failed_height,
                jobs: *jobs,
                failed: *failed,
                label: minutes_ago(now - start),
            }
        })
        .collect();

    Ok(Chart { bars, peak })
}

fn failed_sum() -> db::Expr {
    db::raw!("sum(case when outcome = 'failed' then 1 else 0 end)").into()
}

/// The queues worth showing: the default connection's own queue, every queue a worker works or a
/// job ran on, and the ones listed in `QUEUE_DASHBOARD_QUEUES`.
async fn queues(from: i64) -> laravel::Result<Vec<QueueRow>> {
    let config = laravel::config();
    let manager = laravel::queue::manager();
    let mut names = BTreeSet::new();

    let default = manager.default_connection();
    if let Some(connection) = config.queue.connections.get(default)
        && !matches!(connection.driver(), "sync" | "discard")
    {
        names.insert((default.to_owned(), connection.queue().to_owned()));
    }

    let seen: Vec<(String, String)> = db::table(JOBS)
        .select(["connection", "queue"])
        .distinct()
        .filter(col("minute").ge(from))
        .get()
        .await?;
    names.extend(seen);

    let workers: Vec<(String, String)> = db::table(WORKERS).select(["connection", "queues"]).get().await?;
    for (connection, queues) in workers {
        names.extend(
            queues
                .split(',')
                .filter(|queue| !queue.is_empty())
                .map(|queue| (connection.clone(), queue.to_owned())),
        );
    }

    let extra = &config.section::<QueueDashboardConfig>().queues;
    names.extend(extra.iter().filter_map(|entry| {
        let (connection, queue) = entry.trim().split_once(':')?;
        Some((connection.to_owned(), queue.to_owned()))
    }));

    let mut rows = Vec::with_capacity(names.len());
    for (connection, queue) in names {
        if !config.queue.connections.contains_key(&connection) {
            continue;
        }
        let sizes = manager.sizes(&connection, &queue).await.ok().flatten();
        let paused = laravel::cache::has(&crate::actions::paused_key(&connection, &queue))
            .await
            .unwrap_or(false);

        rows.push(QueueRow {
            pending: sizes.as_ref().map(|sizes| sizes.pending),
            delayed: sizes.as_ref().map(|sizes| sizes.delayed),
            reserved: sizes.as_ref().map(|sizes| sizes.reserved),
            connection,
            queue,
            paused,
        });
    }

    Ok(rows)
}

async fn workers() -> laravel::Result<Vec<Worker>> {
    let now = laravel::now().timestamp().as_second();
    let rows: Vec<WorkerRow> = db::table(WORKERS)
        .order_by(col("last_seen_at").desc())
        .limit(50)
        .get()
        .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let seen = now - row.last_seen_at.as_second();
            Worker {
                alive: seen <= ALIVE_FOR,
                uptime: duration_words(row.last_seen_at.as_second() - row.started_at.as_second()),
                last_seen: format!("{} ago", duration_words(seen)),
                host: row.host,
                pid: row.pid,
                connection: row.connection,
                queues: row.queues.replace(',', ", "),
            }
        })
        .collect())
}

async fn job_stats(from: i64) -> laravel::Result<Vec<JobStat>> {
    let stats: Vec<JobStat> = db::table(JOBS)
        .select((
            col("name").alias("name"),
            col("*").count().alias("total"),
            failed_sum().alias("failed"),
            col("duration_ms").avg().alias("avg_ms"),
            col("duration_ms").max().alias("max_ms"),
        ))
        .filter(col("minute").ge(from))
        .group_by(["name"])
        .order_by(db::raw!("count(*)").desc())
        .limit(25)
        .get()
        .await?;

    Ok(stats
        .into_iter()
        .map(|stat| JobStat {
            name: short_name(&stat.name),
            ..stat
        })
        .collect())
}

async fn recent() -> laravel::Result<Vec<Recent>> {
    let now = laravel::now().timestamp().as_second();
    let rows: Vec<RecentRow> = db::table(JOBS).order_by(col("id").desc()).limit(15).get().await?;

    Ok(rows
        .into_iter()
        .map(|row| Recent {
            job_id: row.job_id,
            name: short_name(&row.name),
            connection: row.connection,
            queue: row.queue,
            attempt: row.attempt,
            outcome: row.outcome.replace('_', " "),
            duration: milliseconds(row.duration_ms),
            finished: format!("{} ago", duration_words(now - row.finished_at.as_second())),
        })
        .collect())
}

/// Where failed jobs are kept, or `None` when the application discards them.
pub(crate) fn failed_table() -> Option<(Option<String>, String)> {
    match &laravel::config().queue.failed {
        FailedJobs::Database(table) => Some((table.connection.clone(), table.table.clone())),
        _ => None,
    }
}

pub(crate) fn failed_query() -> Option<db::Builder> {
    let (connection, table) = failed_table()?;
    let query = db::table(table);

    Some(match connection {
        Some(connection) => query.connection(connection),
        None => query,
    })
}

async fn failed_total() -> laravel::Result<Option<u64>> {
    match failed_query() {
        Some(query) => Ok(Some(query.count().await?)),
        None => Ok(None),
    }
}

#[derive(Debug, db::FromRow)]
struct FailedRow {
    job_id: String,
    connection: String,
    queue: String,
    payload: String,
    error: String,
    failed_at: Timestamp,
}

#[derive(Debug, Serialize)]
pub(crate) struct FailedJob {
    pub id: String,
    pub name: String,
    pub connection: String,
    pub queue: String,
    pub summary: String,
    pub error: String,
    pub payload: String,
    pub failed_at: String,
    pub failed_ago: String,
}

impl From<FailedRow> for FailedJob {
    fn from(row: FailedRow) -> Self {
        let payload: Option<Value> = serde_json::from_str(&row.payload).ok();
        let name = payload
            .as_ref()
            .and_then(|payload| payload.get("display_name").or_else(|| payload.get("job")))
            .and_then(Value::as_str)
            .map_or_else(|| "Unknown job".to_owned(), short_name);
        let pretty = payload
            .as_ref()
            .and_then(|payload| serde_json::to_string_pretty(payload).ok())
            .unwrap_or_else(|| row.payload.clone());
        let now = laravel::now().timestamp().as_second();

        Self {
            id: row.job_id,
            name,
            connection: row.connection,
            queue: row.queue,
            summary: row.error.lines().next().unwrap_or_default().chars().take(160).collect(),
            error: row.error,
            payload: pretty,
            failed_at: row.failed_at.strftime("%Y-%m-%d %H:%M:%S UTC").to_string(),
            failed_ago: format!("{} ago", duration_words(now - row.failed_at.as_second())),
        }
    }
}

pub(crate) const FAILED_PER_PAGE: u64 = 25;

pub(crate) async fn failed_jobs(page: u64) -> laravel::Result<Option<(Vec<FailedJob>, u64)>> {
    let Some(query) = failed_query() else {
        return Ok(None);
    };
    let total = query.count().await?;
    let rows: Vec<FailedRow> = query
        .select(["job_id", "connection", "queue", "payload", "error", "failed_at"])
        .order_by(col("failed_at").desc())
        .for_page(page.max(1), FAILED_PER_PAGE)
        .get()
        .await?;

    Ok(Some((rows.into_iter().map(FailedJob::from).collect(), total)))
}

pub(crate) async fn failed_job(id: &str) -> laravel::Result<Option<FailedJob>> {
    let Some(query) = failed_query() else {
        return Ok(None);
    };
    let row: Option<FailedRow> = query
        .select(["job_id", "connection", "queue", "payload", "error", "failed_at"])
        .filter(col("job_id").eq(id))
        .first()
        .await?;

    Ok(row.map(FailedJob::from))
}

/// A job's name without the leading `app::`, as the worker prints it.
pub(crate) fn short_name(name: &str) -> String {
    name.strip_prefix("app::").unwrap_or(name).to_owned()
}

pub(crate) fn milliseconds(ms: i64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        #[allow(clippy::cast_precision_loss)]
        let seconds = ms as f64 / 1000.0;
        format!("{seconds:.2} s")
    }
}

pub(crate) fn duration_words(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{}d {}h", seconds / 86_400, seconds % 86_400 / 3600),
    }
}

fn minutes_ago(minutes: i64) -> String {
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        _ => format!("{}h {}m ago", minutes / 60, minutes % 60),
    }
}
