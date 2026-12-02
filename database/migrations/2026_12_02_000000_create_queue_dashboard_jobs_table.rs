use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("queue_dashboard_jobs", |table| {
            table.id();
            table.string("job_id");
            table.string("name");
            table.string("connection");
            table.string("queue");
            table.integer("attempt");
            table.string("outcome");
            table.big_integer("duration_ms");
            table.big_integer("minute");
            table.timestamp("finished_at");

            table.index(["minute"]);
            table.index(["name"]);
        })
        .await
}
