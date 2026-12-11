mod auth;
mod books;
mod calculations;
mod calculator;
mod football;
mod ledger;
mod maintenance;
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
    books::seed_defaults(&store)?;
    ledger::repair_open_estimates(&store)?;
    let secrets = secrets::Secrets::open(&data_dir)?;
    let local_settings = std::env::var_os("APP_LOCAL_SETTINGS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("local-settings"));
    let secure = std::env::var("APP_SECURE_COOKIE").is_ok_and(|value| value == "true");
    let local_address = std::env::var_os("APP_LOCAL_BIND");
    let auth = auth::Auth::new(&secrets, &local_settings, secure, local_address.is_some())?;
    let app = Arc::new(server::App {
        store,
        secrets,
        auth,
        refresh: odds::refresh::Refresh::new()?,
        maintenance: maintenance::Maintenance::from_env()?,
    });
    let _timer = maintenance::spawn_timer(app.clone());
    let address = std::env::var("APP_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(address).await?;

    let routes = server::routes(app);
    let primary = async {
        axum::serve(listener, routes.clone())
            .with_graceful_shutdown(shutdown())
            .await
    };
    if let Some(address) = local_address {
        let local = tokio::net::TcpListener::bind(
            address.to_str().ok_or("Invalid local listener address.")?,
        )
        .await?;
        let local_routes = routes
            .clone()
            .layer(axum::middleware::from_fn(auth::local_only));
        println!("DockOdds is ready.");
        tokio::try_join!(primary, async {
            axum::serve(local, local_routes)
                .with_graceful_shutdown(shutdown())
                .await
        })?;
    } else {
        println!("DockOdds is ready.");
        primary.await?;
    }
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
