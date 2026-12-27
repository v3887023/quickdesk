use clap::Parser as _;
use tracing::metadata::LevelFilter;
use tracing_subscriber::EnvFilter;

use quickrdp::cli::Args;
use quickrdp::{app, screenshot};

fn main() -> anyhow::Result<()> {
    if quickrdp::sidecar::enabled() {
        return quickrdp::sidecar::run();
    }
    let args = Args::parse();
    init_logging(&args.log)?;

    match &args.screenshot {
        Some(path) => screenshot::run(&args, path),
        None => app::run(&args),
    }
}

fn init_logging(filter: &str) -> anyhow::Result<()> {
    let env_filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .parse_lossy(filter);

    tracing_subscriber::fmt()
        .compact()
        .with_env_filter(env_filter)
        .with_target(false)
        .try_init()
        .map_err(|error| anyhow::anyhow!("初始化日志失败: {error}"))
}
