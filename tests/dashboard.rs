mod common;

use laravel::db::{self, col, values};
use laravel::process;
use laravel::queue;
use laravel::testing::prelude::*;
use laravel_queue_dashboard::QueueDashboard;

use common::{ChargeCard, SendReport};

#[laravel::test]
async fn the_dashboard_is_closed_outside_the_local_environment() {
    common::configure_with(QueueDashboard::new())
        .create()
        .get("/queue-dashboard")
        .await
        .assert_forbidden();
}

#[laravel::test(app = common::create)]
async fn your_own_middleware_decides_who_gets_in(app: Application) {
    app.get("/queue-dashboard").await.assert_ok();
}

#[laravel::test(app = common::create)]
async fn an_empty_dashboard_says_so(app: Application) {
    app.get("/queue-dashboard")
        .await
        .assert_ok()
        .assert_see("No jobs have run in this period.")
        .assert_see("No workers have reported yet.");
}

#[laravel::test]
async fn the_path_can_be_changed() {
    let app = common::configure()
        .with_env("QUEUE_DASHBOARD_PATH", "/ops/queues")
        .create();

    app.get("/ops/queues").await.assert_ok();
    app.get("/queue-dashboard").await.assert_not_found();
}

#[laravel::test]
async fn a_disabled_dashboard_serves_nothing() {
    common::configure()
        .with_env("QUEUE_DASHBOARD_ENABLED", "false")
        .create()
        .get("/queue-dashboard")
        .await
        .assert_not_found();
}

#[laravel::test(app = common::create)]
async fn jobs_a_worker_runs_show_up(app: Application) -> laravel::Result<()> {
    queue::dispatch(SendReport { id: 1 }).await?;
    queue::dispatch(SendReport { id: 2 }).await?;
    queue::dispatch(ChargeCard).await?;

    common::work(&app).await;

    app.assert_database_count("queue_dashboard_jobs", 3).await;
    app.assert_database_has(
        "queue_dashboard_jobs",
        json!({ "outcome": "failed", "queue": "default" }),
    )
    .await;

    app.get("/queue-dashboard")
        .await
        .assert_ok()
        .assert_see("SendReport")
        .assert_see("ChargeCard");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_live_part_refreshes_on_its_own(app: Application) -> laravel::Result<()> {
    queue::dispatch(SendReport { id: 1 }).await?;
    common::work(&app).await;

    app.get("/queue-dashboard?period=6h&fragment=live")
        .await
        .assert_ok()
        .assert_see("SendReport")
        .assert_dont_see("<html");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn failed_jobs_can_be_read(app: Application) -> laravel::Result<()> {
    queue::dispatch(ChargeCard).await?;
    common::work(&app).await;
    let id = common::failed_id().await;

    app.get("/queue-dashboard/failed")
        .await
        .assert_ok()
        .assert_see("ChargeCard")
        .assert_see("the card was declined");

    app.get(format!("/queue-dashboard/failed/{id}"))
        .await
        .assert_ok()
        .assert_see(&id)
        .assert_see("the card was declined");

    app.get("/queue-dashboard/failed/0199f3c2-5b8d-7f3e-9a16-2d4b8e0c7f53")
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test(app = common::create)]
async fn retrying_runs_the_retry_command(app: Application) -> laravel::Result<()> {
    queue::dispatch(ChargeCard).await?;
    common::work(&app).await;
    let id = common::failed_id().await;
    let processes = process::fake();

    app.post(format!("/queue-dashboard/failed/{id}/retry"))
        .await
        .assert_redirect_to("/queue-dashboard/failed");

    processes.assert_ran_where(|process| process.command().ends_with(&format!(" queue:retry {id}")));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn retrying_everything_runs_the_command_once(app: Application) {
    let processes = process::fake();

    app.post("/queue-dashboard/failed/retry-all")
        .await
        .assert_redirect_to("/queue-dashboard/failed");

    processes.assert_ran_where(|process| process.command().ends_with(" queue:retry all"));
}

#[laravel::test(app = common::create)]
async fn a_bad_id_never_reaches_the_command(app: Application) {
    let processes = process::fake();

    app.post("/queue-dashboard/failed/not-a-uuid!/retry")
        .await
        .assert_not_found();

    processes.assert_nothing_ran();
}

#[laravel::test(app = common::create)]
async fn a_failed_job_can_be_deleted(app: Application) -> laravel::Result<()> {
    queue::dispatch(ChargeCard).await?;
    common::work(&app).await;
    let id = common::failed_id().await;

    app.post(format!("/queue-dashboard/failed/{id}/forget"))
        .await
        .assert_redirect_to("/queue-dashboard/failed");

    app.assert_database_empty("failed_jobs").await;

    Ok(())
}

#[laravel::test(app = common::create)]
async fn queues_can_be_paused_and_resumed(app: Application) -> laravel::Result<()> {
    app.post("/queue-dashboard/queues/pause")
        .form([("connection", "database"), ("queue", "default")])
        .await
        .assert_redirect_to("/queue-dashboard");

    assert!(laravel::cache::has("laravel:queue-paused:database:default").await?);
    app.get("/queue-dashboard")
        .await
        .assert_see("paused")
        .assert_see("Resume");

    app.post("/queue-dashboard/queues/resume")
        .form([("connection", "database"), ("queue", "default")])
        .await
        .assert_redirect_to("/queue-dashboard");

    assert!(!laravel::cache::has("laravel:queue-paused:database:default").await?);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_unknown_connection_cant_be_paused(app: Application) {
    app.post("/queue-dashboard/queues/pause")
        .form([("connection", "nope"), ("queue", "default")])
        .await
        .assert_unprocessable();
}

#[laravel::test(app = common::create)]
async fn workers_that_report_are_listed(app: Application) -> laravel::Result<()> {
    let now = laravel::now();
    db::table("queue_dashboard_workers")
        .insert(values! {
            id: "box-1:4242",
            host: "box-1",
            pid: 4242,
            connection: "database",
            queues: "high,default",
            started_at: now.minus(2.hours()).timestamp(),
            last_seen_at: now.timestamp(),
        })
        .await?;

    app.get("/queue-dashboard")
        .await
        .assert_ok()
        .assert_see("box-1")
        .assert_see("high, default");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn pruning_keeps_only_recent_jobs(app: Application) -> laravel::Result<()> {
    let minute = laravel::now().timestamp().as_second() / 60;
    for (job_id, age) in [("old", 60 * 48), ("new", 5)] {
        db::table("queue_dashboard_jobs")
            .insert(values! {
                job_id: job_id,
                name: "SendReport",
                connection: "database",
                queue: "default",
                attempt: 1,
                outcome: "succeeded",
                duration_ms: 12,
                minute: minute - age,
                finished_at: laravel::now().timestamp(),
            })
            .await?;
    }

    app.command("queue-dashboard:prune").await.assert_successful();

    app.assert_database_missing("queue_dashboard_jobs", json!({ "job_id": "old" }))
        .await;
    let left = db::table("queue_dashboard_jobs")
        .filter(col("job_id").eq("new"))
        .count()
        .await?;
    assert_eq!(left, 1);

    Ok(())
}
