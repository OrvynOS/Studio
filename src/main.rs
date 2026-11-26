//! Orvyn Studio worker. See crates/studio/README.md.

use orvyn_studio::{config, pipeline, server};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    config::set(config::Config::from_env()?);
    let c = config::get();
    let caps = config::capabilities(c);
    eprintln!("[studio] {} worker on :{}, sandbox {}; renderers: {}", caps.worker_class, c.port, caps.sandbox, caps.available.join(", "));
    for (id, why) in &caps.missing {
        eprintln!("[studio]   {id}: {why}");
    }
    tokio::spawn(async {
        loop {
            let _ = tokio::task::spawn_blocking(pipeline::sweep).await;
            tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
        }
    });
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", c.port)).await?;
    axum::serve(listener, server::router()).with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
