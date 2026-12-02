use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "flybase-mcp", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the MCP endpoint (default).
    Serve,
    /// Apply migrations to the chado-mcp database (owner role).
    Migrate {
        #[arg(long)]
        diopt: Option<std::path::PathBuf>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    // Enforce an un-overridable INFO ceiling on dependencies whose DEBUG/TRACE logs can emit
    // raw caller arguments, SQL bind parameters, discovery query text, or BLAST job tokens.
    let privacy_ceiling = tracing_subscriber::filter::filter_fn(|meta| {
        if *meta.level() <= tracing::Level::INFO {
            return true;
        }
        let target = meta.target();
        !(target == "rmcp"
            || target.starts_with("rmcp::")
            || target == "tokio_postgres"
            || target.starts_with("tokio_postgres::")
            || target == "tokenizers"
            || target.starts_with("tokenizers::"))
    });
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_filter(env_filter)
                .with_filter(privacy_ceiling),
        )
        .init();
    let cli = Cli::parse();
    let cfg = flybase_mcp::config::Config::from_env()?;
    let _sentry_guard = flybase_mcp::telemetry::init_error_tracking(
        cfg.sentry_dsn.as_deref(),
        &cfg.sentry_environment,
        &cfg.release,
    );
    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::Serve => flybase_mcp::server::run(cfg).await,
        Cmd::Migrate { diopt } => flybase_mcp::migrate::run(&cfg, diopt).await,
    }
}
