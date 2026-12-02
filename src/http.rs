use laravel::config::Section;
use laravel::http::{Next, Request, Response, middleware};
use laravel::prelude::*;
use laravel::routing::Router;
use laravel::view::View;
use serde::Serialize;

use crate::stats::{self, FAILED_PER_PAGE, Period};
use crate::{QueueDashboardConfig, actions};

pub(crate) fn routes(route: &mut Router) {
    route.get("/", overview);
    route.get("/failed", failed);
    route.post("/failed/retry-all", retry_all);
    route.get("/failed/{id}", show_failed);
    route.post("/failed/{id}/retry", retry);
    route.post("/failed/{id}/forget", forget);
    route.post("/queues/pause", pause);
    route.post("/queues/resume", resume);
}

/// The default guard: the dashboard only opens in the `local` environment.
#[middleware]
pub(crate) async fn local_only(request: Request, next: Next) -> laravel::Result<Response> {
    if !laravel::config().app.env.is_local() {
        laravel::abort!(403);
    }

    Ok(next.run(request).await)
}

#[laravel::query]
pub(crate) struct OverviewQuery {
    period: Option<String>,
    fragment: Option<String>,
}

#[derive(Serialize)]
struct Page<T: Serialize> {
    base: String,
    nav: &'static str,
    #[serde(flatten)]
    data: T,
}

fn page<T: Serialize>(config: &QueueDashboardConfig, nav: &'static str, data: T) -> Page<T> {
    Page {
        base: config.path.trim_end_matches('/').to_owned(),
        nav,
        data,
    }
}

/// `GET /queue-dashboard`: throughput, queues, workers and recent jobs.
pub async fn overview(
    config: Section<QueueDashboardConfig>,
    Query(query): Query<OverviewQuery>,
) -> laravel::Result<View> {
    let period = Period::parse(query.period.as_deref());
    let overview = stats::overview(period).await?;
    let live = query.fragment.as_deref() == Some("live");

    Ok(view("queue-dashboard::overview", page(&config, "overview", overview)).fragment_if(live, "live"))
}

#[laravel::query]
pub(crate) struct FailedQuery {
    #[default = 1]
    page: u64,
}

#[derive(Serialize)]
struct FailedList {
    kept: bool,
    jobs: Vec<stats::FailedJob>,
    total: u64,
    page: u64,
    pages: u64,
}

/// `GET /queue-dashboard/failed`: jobs that failed for good, newest first.
pub async fn failed(config: Section<QueueDashboardConfig>, Query(query): Query<FailedQuery>) -> laravel::Result<View> {
    let list = match stats::failed_jobs(query.page).await? {
        Some((jobs, total)) => FailedList {
            kept: true,
            jobs,
            total,
            page: query.page.max(1),
            pages: total.div_ceil(FAILED_PER_PAGE).max(1),
        },
        None => FailedList {
            kept: false,
            jobs: Vec::new(),
            total: 0,
            page: 1,
            pages: 1,
        },
    };

    Ok(view("queue-dashboard::failed", page(&config, "failed", list)))
}

#[derive(Serialize)]
struct FailedDetail {
    job: stats::FailedJob,
}

/// `GET /queue-dashboard/failed/{id}`: one failed job's error and payload.
pub async fn show_failed(config: Section<QueueDashboardConfig>, Params(id): Params<String>) -> laravel::Result<View> {
    let job = stats::failed_job(&id).await?.or_abort(404)?;

    Ok(view(
        "queue-dashboard::failed_show",
        page(&config, "failed", FailedDetail { job }),
    ))
}

fn back_to_failed(config: &QueueDashboardConfig) -> Redirect {
    Redirect::to(format!("{}/failed", config.path.trim_end_matches('/')))
}

/// `POST /queue-dashboard/failed/{id}/retry`
pub async fn retry(config: Section<QueueDashboardConfig>, Params(id): Params<String>) -> laravel::Result<Redirect> {
    if !actions::valid_id(&id) {
        laravel::abort!(404);
    }
    let result = actions::retry(&[&id]).await?;
    let redirect = back_to_failed(&config);

    Ok(if result.successful() {
        redirect.with("status", format!("Job {id} was pushed back onto its queue."))
    } else {
        redirect.with("problem", command_problem(&result))
    })
}

/// `POST /queue-dashboard/failed/retry-all`
pub async fn retry_all(config: Section<QueueDashboardConfig>) -> laravel::Result<Redirect> {
    let result = actions::retry(&["all"]).await?;
    let redirect = back_to_failed(&config);

    Ok(if result.successful() {
        redirect.with("status", "Every failed job was pushed back onto its queue.")
    } else {
        redirect.with("problem", command_problem(&result))
    })
}

/// `POST /queue-dashboard/failed/{id}/forget`
pub async fn forget(config: Section<QueueDashboardConfig>, Params(id): Params<String>) -> laravel::Result<Redirect> {
    let deleted = actions::forget(&id).await?;
    let redirect = back_to_failed(&config);

    Ok(if deleted {
        redirect.with("status", format!("Job {id} was deleted."))
    } else {
        redirect.with("problem", format!("No failed job has the ID {id}."))
    })
}

fn command_problem(result: &laravel::process::ProcessResult) -> String {
    let output = result.error_output();
    let output = output.trim();
    if output.is_empty() {
        "The retry command failed without saying why. Check the application log.".to_owned()
    } else {
        output.lines().last().unwrap_or(output).to_owned()
    }
}

#[laravel::input]
pub(crate) struct QueueInput {
    connection: String,
    queue: String,
}

fn back_to_overview(config: &QueueDashboardConfig) -> Redirect {
    Redirect::to(config.path.clone())
}

fn known_connection(connection: &str) -> bool {
    laravel::config().queue.connections.contains_key(connection)
}

/// `POST /queue-dashboard/queues/pause`
pub async fn pause(config: Section<QueueDashboardConfig>, request: Request) -> laravel::Result<Redirect> {
    let input: QueueInput = request.parse()?;
    if !known_connection(&input.connection) {
        laravel::abort!(422);
    }
    actions::pause(&input.connection, &input.queue).await?;

    Ok(back_to_overview(&config).with(
        "status",
        format!(
            "{}:{} is paused. Workers finish the jobs they are running and leave the rest.",
            input.connection, input.queue
        ),
    ))
}

/// `POST /queue-dashboard/queues/resume`
pub async fn resume(config: Section<QueueDashboardConfig>, request: Request) -> laravel::Result<Redirect> {
    let input: QueueInput = request.parse()?;
    if !known_connection(&input.connection) {
        laravel::abort!(422);
    }
    actions::resume(&input.connection, &input.queue).await?;

    Ok(back_to_overview(&config).with(
        "status",
        format!("{}:{} is running again.", input.connection, input.queue),
    ))
}
