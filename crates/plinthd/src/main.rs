//! Plinth without a window: runs the engine and serves the interface to a browser.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let r = plinth_engine::start(plinth_engine::data_dir(), plinth_engine::port()).await?;
    println!("Plinth is running. Open {}/#pair={}", r.url, r.token);
    tokio::signal::ctrl_c().await?;
    plinth_engine::stop(&r.app).await;
    Ok(())
}
