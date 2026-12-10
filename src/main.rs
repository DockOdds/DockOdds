mod auth;
mod books;
mod calculator;
mod football;
mod ledger;
mod odds;
mod secret_cli;
mod secrets;
mod server;
mod settings;
mod store;
mod tasks;
mod web;

use std::{path::PathBuf, sync::Arc};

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
    let store = store::Store::new(&data_dir)?;
    let secrets = secrets::Secrets::open(&data_dir)?;
    let local_settings = std::env::var_os("APP_LOCAL_SETTINGS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("local-settings"));
    let secure = std::env::var("APP_SECURE_COOKIE").is_ok_and(|value| value == "true");
    let auth = auth::Auth::new(&secrets, &local_settings, secure)?;
    let app = Arc::new(server::App {
        store,
        secrets,
        auth,
        refresh: odds::refresh::Refresh::new()?,
    });
    let address = std::env::var("APP_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(address).await?;

    println!("DockOdds is ready.");
    axum::serve(listener, server::routes(app))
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
