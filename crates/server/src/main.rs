use std::env;

use anyhow::{Context, ensure};
use server::{Config, router};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let password = env::var("ADMIN_PASSWORD").context("set ADMIN_PASSWORD")?;
    ensure!(password.len() >= 16, "ADMIN_PASSWORD must have at least 16 characters");
    ensure!(password.bytes().all(|b| b.is_ascii_graphic()), "ADMIN_PASSWORD must be ASCII without spaces");
    let config = Config {
        data: env::var("DATA_DIR").unwrap_or_else(|_| "data".into()).into(),
        web: env::var("WEB_DIR").unwrap_or_else(|_| "crates/web/dist".into()).into(),
        password,
    };
    let address = env::var("BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    tracing::info!("listening on http://{address}");
    axum::serve(listener, router(config)?).with_graceful_shutdown(stopped()).await?;
    Ok(())
}

#[cfg(unix)]
async fn stopped() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).expect("SIGTERM handler");
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[cfg(not(unix))]
async fn stopped() {
    let _ = tokio::signal::ctrl_c().await;
}
