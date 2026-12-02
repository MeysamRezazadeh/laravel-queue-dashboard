use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("queue_dashboard_workers", |table| {
            table.string("id").primary();
            table.string("host");
            table.big_integer("pid");
            table.string("connection");
            table.text("queues");
            table.timestamp("started_at");
            table.timestamp("last_seen_at");
        })
        .await
}
