use laravel::config::Section;

/// The dashboard's settings, read from the environment.
#[derive(Debug, Clone, Section)]
pub struct QueueDashboardConfig {
    /// Whether the dashboard records jobs and serves its pages.
    #[env("QUEUE_DASHBOARD_ENABLED", default = true)]
    pub enabled: bool,

    /// The path the dashboard is served under.
    #[env("QUEUE_DASHBOARD_PATH", default = "/queue-dashboard")]
    pub path: String,

    /// More queues to show, as `connection:queue`, besides the default connection's queue and the
    /// queues that workers and recorded jobs use.
    #[env("QUEUE_DASHBOARD_QUEUES", separator = ",")]
    pub queues: Vec<String>,

    /// How many hours of recorded jobs to keep.
    #[env("QUEUE_DASHBOARD_KEEP_HOURS", default = 24)]
    pub keep_hours: u32,
}
