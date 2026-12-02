#![allow(dead_code)]

use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::http::{Next, Request, Response, middleware};
use laravel::queue::{Queueable, job};
use laravel::testing::prelude::*;
use laravel_queue_dashboard::QueueDashboard;

/// Lets every request in, so tests can open the dashboard outside the `local` environment.
#[middleware]
pub async fn let_everyone_in(request: Request, next: Next) -> Response {
    next.run(request).await
}

/// A test application with the dashboard open to everyone.
pub fn configure() -> ApplicationBuilder {
    configure_with(QueueDashboard::new().middleware(let_everyone_in))
}

/// The database the tests run against. Set `TEST_DATABASE_URL` to use PostgreSQL or MySQL.
fn database_url() -> String {
    std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite://target/testing.sqlite?mode=rwc".to_owned())
}

fn connection_name(url: &str) -> &'static str {
    match url.split(':').next() {
        Some("postgres" | "postgresql") => "postgres",
        Some("mysql") => "mysql",
        Some("mariadb") => "mariadb",
        _ => "sqlite",
    }
}

pub fn configure_with(dashboard: QueueDashboard) -> ApplicationBuilder {
    let url = database_url();

    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("DB_CONNECTION", connection_name(&url)),
            ("DATABASE_URL", url.as_str()),
            ("CACHE_STORE", "memory"),
            ("SESSION_DRIVER", "memory"),
            ("QUEUE_CONNECTION", "database"),
        ])
        .with_migrations(laravel::db::migrations!("tests/migrations"))
        .with_providers(|providers| {
            providers.add(dashboard);
        })
        .refresh_database()
}

pub fn create() -> Application {
    configure().create()
}

/// A job that always works.
#[derive(Queueable)]
pub struct SendReport {
    pub id: i64,
}

#[job]
impl SendReport {
    async fn handle(self) -> laravel::Result<()> {
        Ok(())
    }
}

/// A job that always fails. Jobs get one try by default.
#[derive(Queueable)]
pub struct ChargeCard;

#[job]
impl ChargeCard {
    async fn handle(self) -> laravel::Result<()> {
        Err(laravel::Error::msg("the card was declined"))
    }
}

/// Run every queued job, then write what the dashboard recorded.
pub async fn work(app: &Application) {
    app.command("queue:work --stop-when-empty").await.assert_successful();
    app.tick(laravel_queue_dashboard::FLUSH_TICK)
        .await
        .expect("the flush tick runs");
}

pub async fn failed_id() -> String {
    db::table("failed_jobs")
        .value::<String>("job_id")
        .await
        .expect("the failed jobs table can be read")
        .expect("a job failed")
}
