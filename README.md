# Laravel Queue Dashboard

A dashboard for [Laravel Rust](https://github.com/laravel/rust) queues. See how many jobs ran, how long they took, which ones failed, how much is waiting on each queue and which workers are alive. Retry or delete failed jobs and pause queues from the browser.

It works with every queue driver: `database`, `redis`, `sqs` and Laravel Cloud.

![The overview page](https://raw.githubusercontent.com/MeysamRezazadeh/laravel-queue-dashboard/main/docs/overview.png)

## What you get

- Jobs run, jobs per minute, failures, retries and run times, with a chart for the last hour, 6 hours or 24 hours
- Waiting, delayed and running jobs on each queue, and a button to pause or resume it
- Every `queue:work` process, the queues it works and when it last reported
- Runs, failures and timings per job, and the latest jobs with their result
- Failed jobs with their error and payload, and buttons to retry or delete them

The overview refreshes itself every few seconds.

## Installation

```shell
cargo add laravel-queue-dashboard
```

Register the provider in `src/app.rs`:

```rust
use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel_queue_dashboard::QueueDashboard;

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(QueueDashboard::new());
        })
        // ...
}
```

Then create the dashboard's two tables:

```shell
laravel migrate
```

Open `/queue-dashboard` in your browser. Jobs show up a couple of seconds after a worker finishes them.

## Who can see it

Out of the box the dashboard only opens when `APP_ENV` is `local`. Everywhere else it answers with a `403`.

To open it in production, pass your own middleware. It replaces the default rule, so whoever your middleware lets through gets in:

```rust
use laravel::auth::Auth;
use laravel::http::{Next, Request, Response, middleware};

use crate::models::User;

#[middleware]
pub async fn admins_only(auth: Auth<User>, request: Request, next: Next) -> laravel::Result<Response> {
    match auth.user().await? {
        Some(user) if user.is_admin => Ok(next.run(request).await),
        _ => laravel::abort!(403),
    }
}
```

```rust
providers.add(QueueDashboard::new().middleware(admins_only));
```

## Configuration

| Variable | Default | What it does |
| --- | --- | --- |
| `QUEUE_DASHBOARD_ENABLED` | `true` | Set to `false` to stop recording and remove the pages |
| `QUEUE_DASHBOARD_PATH` | `/queue-dashboard` | Where the dashboard is served |
| `QUEUE_DASHBOARD_KEEP_HOURS` | `24` | How many hours of recorded jobs to keep |
| `QUEUE_DASHBOARD_QUEUES` | | More queues to show, as `connection:queue` separated by commas |

Recorded jobs are pruned by the `queue-dashboard:prune` command, which the package schedules every hour. Make sure your scheduler runs (`laravel schedule:work`, or `schedule:run` from cron).

## How it works

Workers fire a `JobProcessed` event after every attempt. The dashboard keeps those in memory and writes them to `queue_dashboard_jobs` every 2 seconds in one insert, so a busy worker doesn't do a database write per job.

Each worker also writes a heartbeat to `queue_dashboard_workers` every 15 seconds. If a worker goes quiet for a minute, it's shown as gone.

Queue sizes come from the queue manager. SQS only gives estimates.

Pause sets the same flag as `queue:pause`, in your default cache store. Use a shared store like `database` or `redis` so every worker sees it. Retry runs your app's own `queue:retry` command.

## Requirements

- Laravel Rust 0.1.3 or newer
- A database driver feature on `laravel-rust`: `database-postgres`, `database-mysql` or `database-sqlite`
- Failed jobs kept in a table (the default) for the failed jobs pages

## Try it

The repository has a small demo application that keeps a few queues busy:

```shell
cargo run --example demo -- migrate
cargo run --example demo -- serve
cargo run --example demo -- queue:work --queue=default,emails --concurrency=4
```

Then open <http://127.0.0.1:8000/queue-dashboard>.

## Testing

```shell
cargo test
```

The tests use SQLite by default. To run them against PostgreSQL or MySQL, set `TEST_DATABASE_URL`:

```shell
TEST_DATABASE_URL=postgres://postgres:secret@127.0.0.1:5432/queue_dashboard cargo test
```

On Windows, Laravel Rust 0.1.4 can't refresh a SQLite test database ([laravel/rust-framework#425](https://github.com/laravel/rust-framework/issues/425)), so use PostgreSQL or MySQL there until that is fixed.

## License

MIT. See [LICENSE](LICENSE).
