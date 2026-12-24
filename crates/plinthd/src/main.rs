//! Plinth without a window: runs the engine and serves the interface to a browser.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let port = std::env::var("PLINTH_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(plinth_engine::PORT);
    let r = plinth_engine::start(plinth_engine::data_dir(), port).await?;
    println!("Plinth is running. Open {}/#pair={}", r.url, r.token);
    tokio::signal::ctrl_c().await?;
    Ok(())
}
