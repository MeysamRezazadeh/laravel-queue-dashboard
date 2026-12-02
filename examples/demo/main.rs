//! A small application that keeps a few queues busy, so you can watch the dashboard work.
//!
//! ```shell
//! cargo run --example demo -- migrate
//! cargo run --example demo -- serve
//! cargo run --example demo -- queue:work --queue=default,emails
//! ```
//!
//! Then open <http://127.0.0.1:8000/queue-dashboard>.

use std::process::ExitCode;
use std::time::Duration;

use laravel::Application;
use laravel::lottery::Lottery;
use laravel::prelude::*;
use laravel::queue::{self, Queueable, job};
use laravel_queue_dashboard::QueueDashboard;

/// Sends an invoice email. Quick, and almost always fine.
#[derive(Queueable)]
pub struct SendInvoice {
    pub invoice_id: i64,
}

#[job(queue = "emails")]
impl SendInvoice {
    async fn handle(self) -> laravel::Result<()> {
        pause_for(40, 180).await;
        Ok(())
    }
}

/// Resizes an uploaded image. Slower.
#[derive(Queueable)]
pub struct ResizeImage {
    pub upload_id: i64,
}

#[job]
impl ResizeImage {
    async fn handle(self) -> laravel::Result<()> {
        pause_for(250, 900).await;
        Ok(())
    }
}

/// Pushes a contact to a CRM that times out now and then.
#[derive(Queueable)]
pub struct SyncContact {
    pub contact_id: i64,
}

#[job(tries = 2)]
impl SyncContact {
    async fn handle(self) -> laravel::Result<()> {
        pause_for(100, 400).await;
        if Lottery::odds(1, 4).draw() {
            return Err(laravel::Error::msg("the CRM did not answer within 5 seconds"));
        }
        Ok(())
    }
}

async fn pause_for(min_ms: u64, max_ms: u64) {
    let spread = u64::try_from(laravel::now().timestamp().subsec_nanosecond()).unwrap_or(0) % (max_ms - min_ms);
    tokio::time::sleep(Duration::from_millis(min_ms + spread)).await;
}

/// Dispatches a handful of jobs every second while the server runs.
async fn make_traffic() -> laravel::Result<()> {
    let id = laravel::now().timestamp().as_second();
    queue::dispatch(SendInvoice { invoice_id: id }).await?;
    if Lottery::odds(2, 3).draw() {
        queue::dispatch(ResizeImage { upload_id: id }).await?;
    }
    if Lottery::odds(1, 2).draw() {
        queue::dispatch(SyncContact { contact_id: id }).await?;
    }
    Ok(())
}

fn main() -> ExitCode {
    Application::configure()
        .with_envs([
            ("APP_ENV", "local"),
            ("APP_DEBUG", "true"),
            // A key for this demo only. Real applications set APP_KEY with key:generate.
            ("APP_KEY", "base64:VzwnhSOe+XY3q3WklDWppgwe/A5uSr0ZrhpfQdsnpq4="),
            ("DB_CONNECTION", "sqlite"),
            ("DATABASE_URL", "sqlite://target/demo.sqlite?mode=rwc"),
            ("QUEUE_CONNECTION", "database"),
            ("CACHE_STORE", "database"),
            ("SESSION_DRIVER", "memory"),
        ])
        .with_migrations(laravel::db::migrations!("examples/demo/migrations"))
        .with_providers(|providers| {
            providers.add(QueueDashboard::new());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || Redirect::to("/queue-dashboard"));
            });
        })
        .with_ticks(|ticks, _| {
            ticks
                .every(1.seconds(), make_traffic)
                .name("demo-traffic")
                .when(laravel::foundation::Host::is_server);
        })
        .run()
}
