mod secret_cli;
mod secrets;
mod store;

use std::path::PathBuf;

use axum::{Router, http::StatusCode, routing::get};

type StartupResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::main]
async fn main() -> StartupResult<()> {
    let data_dir = std::env::var_os("APP_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "data".into());
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "secret") {
        return secret_cli::run(&data_dir, &args[1..]);
    }
    if !args.is_empty() {
        return Err("Usage: dockodds [secret status]".into());
    }
    store::Store::new(&data_dir)?;

    let address = std::env::var("APP_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(address).await?;
    let app = Router::new().route("/healthz", get(|| async { StatusCode::NO_CONTENT }));

    println!("DockOdds is ready.");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate()).expect("listen for SIGTERM");
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
