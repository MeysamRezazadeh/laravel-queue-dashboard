//! A dashboard for Laravel Rust queues.
//!
//! Register [`QueueDashboard`] in your application's `src/app.rs` and run your migrations. The
//! dashboard records every job your workers process and shows throughput, run times, failures,
//! queue sizes and workers at `/queue-dashboard`.
//!
//! ```no_run
//! use laravel::Application;
//! use laravel_queue_dashboard::QueueDashboard;
//!
//! Application::configure()
//!     .with_providers(|providers| {
//!         providers.add(QueueDashboard::new());
//!     });
//! ```

mod actions;
mod config;
mod http;
mod recorder;
mod stats;

use std::sync::{Arc, Mutex};

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::{IntoMiddleware, MiddlewareGroup};
use laravel::prelude::*;

pub use crate::config::QueueDashboardConfig;
pub use crate::recorder::Recorder;

/// The name of the tick that writes recorded jobs to the database.
pub const FLUSH_TICK: &str = "queue-dashboard:flush";

/// The name of the tick that reports a worker as alive.
pub const HEARTBEAT_TICK: &str = "queue-dashboard:heartbeat";

/// The service provider that adds the dashboard to an application.
///
/// Outside the `local` environment the dashboard answers with a `403` until you choose who may
/// see it with [`QueueDashboard::middleware`].
#[derive(Default)]
pub struct QueueDashboard {
    middleware: Mutex<Option<MiddlewareGroup>>,
}

impl QueueDashboard {
    /// A dashboard that only opens in the `local` environment.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Protect the dashboard with your own middleware, such as one that lets only admins in.
    ///
    /// The middleware replaces the default rule, so the dashboard opens in every environment for
    /// whoever your middleware lets through.
    #[must_use]
    pub fn middleware(self, middleware: impl IntoMiddleware) -> Self {
        *self
            .middleware
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(middleware.into_group());
        self
    }
}

impl ServiceProvider for QueueDashboard {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        let settings = app.config().section::<QueueDashboardConfig>().clone();

        app.migrations().add(laravel::db::migrations!("database/migrations"));
        app.commands().add::<recorder::Prune>();
        app.schedule().command("queue-dashboard:prune").hourly();

        if !settings.enabled {
            return;
        }

        app.singleton(async |_| Ok(Recorder(Arc::default())));
        app.events().listen(recorder::record);
        app.ticks()
            .every(2.seconds(), recorder::flush)
            .name(FLUSH_TICK)
            .run_on_shutdown();
        app.ticks()
            .every(15.seconds(), recorder::heartbeat)
            .name(HEARTBEAT_TICK)
            .immediately()
            .when(laravel::foundation::Host::is_worker);

        app.views()
            .namespace("queue-dashboard", laravel::embed!("resources/views"));
        app.routing().assets("queue-dashboard", laravel::embed!("public"));

        let guard = self
            .middleware
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| http::local_only.into_group());

        app.routing().web(move |route| {
            route.prefix(&settings.path).middleware(guard).group(http::routes);
        });
    }
}
